//! O que chega no envio: o `multipart/form-data` (o `request.formData()` do undici), o nome do
//! arquivo guardado e a imagem de `/api/translate/extract` (`parseUploadedImageRequest`).
//!
//! O envio é entrada de fora. Só o formato comum é aceito; qualquer caso duvidoso devolve `None`
//! e quem chama deixa a ponte responder, como sempre respondeu.

use base64::Engine;
use serde_json::Value;

use crate::traducao::json_js;

/// Uma parte do formulário. `arquivo` é o `filename` (presente, mesmo vazio, quando é `File`).
#[derive(Debug, Clone, PartialEq)]
pub struct Parte {
    pub nome: String,
    pub arquivo: Option<String>,
    /// `file.type`: o `Content-Type` da parte em minúsculas, ou `text/plain` quando falta.
    pub tipo: String,
    pub dados: Vec<u8>,
}

/// `split(';', 1)[0].trim().toLowerCase()`.
pub fn tipo_base(valor: &str) -> String {
    valor
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn achar(dados: &[u8], agulha: &[u8], de: usize) -> Option<usize> {
    dados
        .get(de..)?
        .windows(agulha.len())
        .position(|j| j == agulha)
        .map(|i| i + de)
}

/// Os parâmetros `a=b; c="d"` depois do primeiro `;`. `None` para o que não é simples: aspas com
/// `\` ou `%`, nome repetido, nome com `*` (RFC 5987) ou texto solto.
fn parametros(resto: &str) -> Option<Vec<(String, String)>> {
    let mut saida: Vec<(String, String)> = Vec::new();
    let mut s = resto;
    loop {
        s = s.trim_start_matches([' ', '\t', ';']);
        if s.is_empty() {
            return Some(saida);
        }
        let (nome, depois) = s.split_once('=')?;
        let nome = nome.trim().to_ascii_lowercase();
        if nome.is_empty()
            || !nome
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || saida.iter().any(|(n, _)| *n == nome)
        {
            return None;
        }
        let depois = depois.trim_start();
        let (valor, resto) = if let Some(d) = depois.strip_prefix('"') {
            let fim = d.find('"')?;
            let v = &d[..fim];
            if v.contains(['\\', '%']) {
                return None;
            }
            let resto = d[fim + 1..].trim_start();
            if !(resto.is_empty() || resto.starts_with(';')) {
                return None;
            }
            (v, resto)
        } else {
            let fim = depois.find(';').unwrap_or(depois.len());
            let v = depois[..fim].trim();
            if v.is_empty() || v.contains(['"', ' ', '\\', '%']) {
                return None;
            }
            (v, &depois[fim..])
        };
        saida.push((nome, valor.to_string()));
        s = resto;
    }
}

/// O `boundary` de `multipart/form-data; boundary=...`, ou `None` se o tipo for outro.
fn fronteira(tipo: &str) -> Option<String> {
    let (base, resto) = tipo.split_once(';')?;
    if !base.trim().eq_ignore_ascii_case("multipart/form-data") {
        return None;
    }
    let ps = parametros(resto)?;
    let b = ps.into_iter().find(|(n, _)| n == "boundary")?.1;
    (1..=70).contains(&b.len()).then_some(b)
}

/// `request.formData()` para `multipart/form-data`. `None` quando o tipo não é esse ou o corpo é
/// malformado ou duvidoso (a ponte responde o erro dela).
pub fn formulario(tipo: &str, corpo: &[u8]) -> Option<Vec<Parte>> {
    let b = fronteira(tipo)?;
    let abre = format!("--{b}");
    let meio = format!("\r\n--{b}");
    let mut pos = corpo.strip_prefix(abre.as_bytes()).map(|_| abre.len())?;
    let mut partes = Vec::new();
    loop {
        let resto = &corpo[pos..];
        if resto.starts_with(b"--") {
            return Some(partes);
        }
        if !resto.starts_with(b"\r\n") {
            return None;
        }
        let inicio = pos + 2;
        let fim_cab = achar(corpo, b"\r\n\r\n", inicio)?;
        let fim = achar(corpo, meio.as_bytes(), fim_cab + 4)?;
        partes.push(parte(&corpo[inicio..fim_cab], &corpo[fim_cab + 4..fim])?);
        pos = fim + meio.len();
    }
}

fn parte(cab: &[u8], dados: &[u8]) -> Option<Parte> {
    let cab = std::str::from_utf8(cab).ok()?;
    let (mut disposicao, mut tipo) = (None, None);
    for linha in cab.split("\r\n") {
        let (nome, valor) = linha.split_once(':')?;
        let alvo = match nome.trim().to_ascii_lowercase().as_str() {
            "content-disposition" => &mut disposicao,
            "content-type" => &mut tipo,
            "content-transfer-encoding" => return None,
            _ => continue,
        };
        if alvo.replace(valor.trim().to_string()).is_some() {
            return None;
        }
    }
    let disposicao = disposicao?;
    let resto = disposicao.strip_prefix("form-data")?;
    if !(resto.is_empty() || resto.starts_with([';', ' '])) {
        return None;
    }
    let ps = parametros(resto)?;
    let mut nome = None;
    let mut arquivo = None;
    for (n, v) in ps {
        match n.as_str() {
            "name" => nome = Some(v),
            "filename" => arquivo = Some(v),
            _ => return None,
        }
    }
    let tipo = match tipo {
        Some(t) if t.is_ascii() => t.to_ascii_lowercase(),
        Some(_) => return None,
        None => "text/plain".into(),
    };
    Some(Parte {
        nome: nome?,
        arquivo,
        tipo,
        dados: dados.to_vec(),
    })
}

/// `String(formData.get(nome))`: o primeiro com esse nome; um `File` vira `[object File]`.
pub fn campo(partes: &[Parte], nome: &str) -> Option<String> {
    partes
        .iter()
        .find(|p| p.nome == nome)
        .map(|p| match p.arquivo {
            Some(_) => "[object File]".to_string(),
            None => String::from_utf8_lossy(&p.dados).into_owned(),
        })
}

/// `formData.getAll(nome).filter(x => x instanceof File)`.
pub fn arquivos<'a>(partes: &'a [Parte], nome: &str) -> Vec<&'a Parte> {
    partes
        .iter()
        .filter(|p| p.nome == nome && p.arquivo.is_some())
        .collect()
}

/// `extFromName` (`sections.repository.ts`), mais estrita: só `.` e de 1 a 9 letras ou números
/// ASCII, do último pedaço depois de `/` ou `\`; o resto vira `.bin`. O nome enviado nunca entra
/// no caminho guardado, só essa extensão.
pub fn extensao(nome: &str) -> String {
    let base = nome.rsplit(['/', '\\']).next().unwrap_or("");
    let ext = match base.rfind('.') {
        Some(i) if i > 0 => json_js::trim(&base[i..]).to_ascii_lowercase(),
        _ => String::new(),
    };
    let corpo = ext.strip_prefix('.').unwrap_or("");
    if (1..=9).contains(&corpo.len()) && corpo.bytes().all(|b| b.is_ascii_alphanumeric()) {
        ext
    } else {
        ".bin".into()
    }
}

/// `Buffer.from(texto, 'base64')`: aceita `-_`, pula o que não é do alfabeto, para no primeiro
/// `=` e ignora os bits que sobram, como o Node.
pub fn base64_do_node(texto: &str) -> Vec<u8> {
    let mut limpo: String = texto
        .chars()
        .take_while(|c| *c != '=')
        .filter_map(|c| match c {
            '-' => Some('+'),
            '_' => Some('/'),
            c if c.is_ascii_alphanumeric() || c == '+' || c == '/' => Some(c),
            _ => None,
        })
        .collect();
    if limpo.len() % 4 == 1 {
        limpo.pop();
    }
    base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::RequireNone),
    )
    .decode(&limpo)
    .unwrap_or_default()
}

/// `/^data:(image\/[a-z0-9.+-]+);base64,([a-z0-9+/=\s]+)$/i` sobre o texto já sem bordas.
fn data_url(valor: &str) -> Option<(Vec<u8>, String)> {
    let v = json_js::trim(valor);
    let (cabeca, dados) = v.split_once(',')?;
    let cabeca = cabeca.to_ascii_lowercase();
    let mime = cabeca.strip_prefix("data:")?.strip_suffix(";base64")?;
    let sub = mime.strip_prefix("image/")?;
    let regex_ok = |c: char| c.is_ascii_alphanumeric() || "+/=".contains(c) || js_espaco(c);
    if sub.is_empty()
        || !sub
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
        || dados.is_empty()
        || !dados.chars().all(regex_ok)
    {
        return None;
    }
    Some((base64_do_node(dados), mime.to_string()))
}

/// `\s` do JavaScript.
fn js_espaco(c: char) -> bool {
    json_js::branco(c)
}

/// A imagem enviada a `/api/translate/extract`: `Ok(Some((bytes, mime)))`, `Ok(None)` quando não
/// há imagem (400 da rota) ou `Err(())` quando o multipart é duvidoso (fica com a ponte).
#[allow(clippy::result_unit_err)]
pub fn imagem_enviada(tipo: &str, corpo: &[u8]) -> Result<Option<(Vec<u8>, String)>, ()> {
    let mime = tipo_base(tipo);
    if mime == "multipart/form-data" {
        let partes = formulario(tipo, corpo).ok_or(())?;
        // `formData.get('file')`: o primeiro, que tem de ser arquivo de imagem.
        return Ok(partes
            .into_iter()
            .find(|p| p.nome == "file")
            .filter(|p| p.arquivo.is_some() && p.tipo.starts_with("image/"))
            .map(|p| (p.dados, p.tipo)));
    }
    if mime == "application/json" {
        let Ok(corpo) = serde_json::from_slice::<Value>(corpo) else {
            return Ok(None);
        };
        let Some(o) = corpo.as_object() else {
            return Ok(None);
        };
        let texto = |k: &str| o.get(k).and_then(Value::as_str);
        let url = texto("dataUrl")
            .or_else(|| texto("imageDataUrl"))
            .unwrap_or("");
        if let Some(achada) = (!url.is_empty()).then(|| data_url(url)).flatten() {
            return Ok(Some(achada));
        }
        let b64 = json_js::trim(texto("base64").unwrap_or(""));
        let mime = tipo_base(texto("mime").unwrap_or(""));
        if b64.is_empty() || !mime.starts_with("image/") {
            return Ok(None);
        }
        return Ok(Some((base64_do_node(b64), mime)));
    }
    if (mime.starts_with("image/") || mime == "application/octet-stream") && !corpo.is_empty() {
        return Ok(Some((corpo.to_vec(), mime)));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIPO: &str = "multipart/form-data; boundary=XyZ";

    fn corpo(partes: &[&str]) -> Vec<u8> {
        let mut s = String::new();
        for p in partes {
            s.push_str("--XyZ\r\n");
            s.push_str(p);
            s.push_str("\r\n");
        }
        s.push_str("--XyZ--");
        s.into_bytes()
    }

    #[test]
    fn formulario_como_o_undici() {
        let c = corpo(&[
            "Content-Disposition: form-data; name=\"name\"\r\n\r\n Minha ",
            "content-disposition: form-data; name=\"files\"; filename=\"a.PNG\"\r\nContent-Type:  Image/PNG ; q=1\r\n\r\n\x7fPNG\r\n",
            "Content-Disposition: form-data; name=files; filename=\"\"\r\n\r\nxy",
            "Content-Disposition: form-data; name=\"x\"; filename=\"a;b.png\"\r\n\r\n",
        ]);
        let p = formulario(TIPO, &c).unwrap();
        assert_eq!(p.len(), 4);
        assert_eq!(campo(&p, "name").as_deref(), Some(" Minha "));
        assert_eq!(campo(&p, "files").as_deref(), Some("[object File]"));
        assert_eq!(p[1].tipo, "image/png ; q=1");
        assert_eq!(p[1].dados, b"\x7fPNG\r\n");
        assert_eq!(p[2].arquivo.as_deref(), Some(""));
        assert_eq!(p[2].tipo, "text/plain");
        assert_eq!(p[3].arquivo.as_deref(), Some("a;b.png"));
        assert!(p[3].dados.is_empty());
        assert_eq!(arquivos(&p, "files").len(), 2);
        // Fronteira entre aspas, parâmetro em maiúsculas, epílogo e nenhuma parte.
        let mut e = corpo(&["Content-Disposition: form-data; name=\"a\"\r\n\r\nAB"]);
        e.extend_from_slice(b"\r\nlixo");
        assert_eq!(
            formulario("Multipart/Form-Data; BOUNDARY=\"XyZ\"", &e).unwrap()[0].dados,
            b"AB"
        );
        assert_eq!(formulario(TIPO, b"--XyZ--"), Some(vec![]));
    }

    #[test]
    fn formulario_duvidoso_fica_com_a_ponte() {
        let ruins: [&[u8]; 9] = [
            b"",
            b"--XyZ\nContent-Disposition: form-data; name=\"a\"\n\nAB\n--XyZ--",
            b"--XyZ  \r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nAB\r\n--XyZ--",
            b"--XyZ\r\nContent-Disposition: attachment; name=\"a\"\r\n\r\nAB\r\n--XyZ--",
            b"--XyZ\r\nContent-Disposition: form-data; name=\"a\"; filename*=UTF-8''x\r\n\r\nAB\r\n--XyZ--",
            b"--XyZ\r\nContent-Disposition: form-data; name=\"a\"; name=\"b\"\r\n\r\nAB\r\n--XyZ--",
            b"--XyZ\r\nContent-Disposition: form-data; name=\"a\\\"b\"\r\n\r\nAB\r\n--XyZ--",
            b"--XyZ\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nAB sem fim",
            b"preambulo\r\n--XyZ\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nAB\r\n--XyZ--",
        ];
        for r in ruins {
            assert_eq!(formulario(TIPO, r), None, "{}", String::from_utf8_lossy(r));
        }
        assert_eq!(formulario("multipart/form-data", b"--XyZ--"), None);
        assert_eq!(
            formulario("application/json; boundary=XyZ", b"--XyZ--"),
            None
        );
    }

    #[test]
    fn extensao_nunca_sai_da_pasta() {
        assert_eq!(extensao("a.PNG"), ".png");
        assert_eq!(extensao("../../etc/passwd"), ".bin");
        assert_eq!(extensao("../../x.jpg"), ".jpg");
        assert_eq!(extensao("/etc/shadow"), ".bin");
        assert_eq!(extensao("C:\\Windows\\x.webp"), ".webp");
        assert_eq!(extensao("a.png\\..\\..\\b"), ".bin");
        assert_eq!(extensao(".bashrc"), ".bin");
        assert_eq!(extensao("a."), ".bin");
        assert_eq!(extensao("a.p/ng"), ".bin");
        assert_eq!(extensao("a.abcdefghij"), ".bin");
        assert_eq!(extensao(""), ".bin");
        for e in ["../../x.jpg", "a.png\\..", "x.p ng", "a.\0", "a.%2e"] {
            let x = extensao(e);
            assert!(!x.contains(['/', '\\', '\0', ' ', '%']) && x.starts_with('.'));
        }
    }

    #[test]
    fn imagem_de_extracao() {
        // Data URL com espaços, maiúsculas e sem `=` no fim.
        let j = br#"{"dataUrl":" DATA:Image/PNG;BASE64,iVBO Rw0K "}"#;
        let (b, m) = imagem_enviada("application/json", j).unwrap().unwrap();
        assert_eq!(
            (b.as_slice(), m.as_str()),
            (&b"\x89PNG\r\n"[..], "image/png")
        );
        let j = br#"{"base64":"aGk=","mime":"Image/Jpeg; x"}"#;
        assert_eq!(
            imagem_enviada("application/json; charset=utf-8", j).unwrap(),
            Some((b"hi".to_vec(), "image/jpeg".into()))
        );
        assert_eq!(
            imagem_enviada(
                "application/json",
                br#"{"base64":"aGk=","mime":"text/plain"}"#
            )
            .unwrap(),
            None
        );
        assert_eq!(imagem_enviada("application/json", b"[").unwrap(), None);
        assert_eq!(imagem_enviada("image/webp", b"").unwrap(), None);
        assert_eq!(
            imagem_enviada("application/octet-stream", b"x").unwrap(),
            Some((b"x".to_vec(), "application/octet-stream".into()))
        );
        assert_eq!(imagem_enviada("text/plain", b"x").unwrap(), None);
        let c = corpo(&[
            "Content-Disposition: form-data; name=\"file\"; filename=\"a\"\r\nContent-Type: text/plain\r\n\r\nAB",
        ]);
        assert_eq!(imagem_enviada(TIPO, &c).unwrap(), None);
        let c = corpo(&[
            "Content-Disposition: form-data; name=\"file\"; filename=\"a\"\r\nContent-Type: image/png\r\n\r\nAB",
        ]);
        assert_eq!(
            imagem_enviada(TIPO, &c).unwrap(),
            Some((b"AB".to_vec(), "image/png".into()))
        );
        assert!(imagem_enviada(TIPO, b"lixo").is_err());
        // O Node para no primeiro caractere estranho.
        for (t, b) in [
            ("aGk=lixo", &b"hi"[..]),
            ("aG!k", b"hi"),
            ("aGl", b"hi"),
            ("aGk-", b"hi>"),
            ("a", b""),
            ("YQ", b"a"),
        ] {
            assert_eq!(base64_do_node(t), b, "{t}");
        }
    }
}
