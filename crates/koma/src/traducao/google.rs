//! Google Tradutor grátis (`translate_a/t`, sem conta nem chave). Muitas falas num pedido só,
//! um pedido de cada vez no app inteiro, 1 s entre pedidos e espera crescente ao ser limitado.
//! Contrato: `spec-translation.md` §2.1.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::ErroTraducao;
use super::provedores::{
    PedidoHttp, Rede, espaco_js, ler_json, linhas, pacotes, resposta_de_linhas, trim_js,
};

pub const URL: &str = "https://translate.googleapis.com/translate_a/t";
const MAX_LINHAS: usize = 120;
const MAX_LETRAS: usize = 9000;
pub const INTERVALO: Duration = Duration::from_millis(1000);
pub const ESPERAS: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(20),
    Duration::from_secs(60),
];
const PRAZO: Duration = Duration::from_secs(30);

/// A vez de cada pedido no app inteiro e a hora em que o último terminou (`slot`, `last`).
static VEZ: Mutex<Option<Instant>> = Mutex::new(None);

fn na_vez<T>(intervalo: Duration, tarefa: impl FnOnce() -> T) -> T {
    let mut ultimo = VEZ.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(espera) = ultimo.map(|u| (u + intervalo).saturating_duration_since(Instant::now()))
    {
        std::thread::sleep(espera);
    }
    let r = tarefa();
    *ultimo = Some(Instant::now());
    r
}

/// Letra (`\p{L}`). `is_alphabetic` também aceita números romanos, letras em círculo e a
/// ypogegrammeni, que têm maiúscula e o `\p{L}` não pega; o resto a mais não muda nada.
fn letra(c: char) -> bool {
    c.is_alphabetic() && !matches!(c, '\u{345}' | '\u{2160}'..='\u{2188}' | '\u{24b6}'..='\u{24e9}')
}

/// `\w` do JS sem a flag `u`.
fn palavra(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `sentenceCase`: o OCR de mangá vem em maiúsculas (ou com caixas misturadas); o Google traduz
/// melhor em caixa normal. Texto com menos de 30% de maiúsculas e sem mistura fica como está.
pub fn caixa_de_frase(texto: &str) -> String {
    let letras: Vec<char> = texto.chars().filter(char::is_ascii_alphabetic).collect();
    // `\bMc(?=[A-Z])` sai antes de procurar `[a-z][A-Z]`.
    let c: Vec<char> = texto.chars().collect();
    let mut sem_mc = Vec::with_capacity(c.len());
    let mut i = 0;
    while i < c.len() {
        let inicio_palavra = i == 0 || !palavra(c[i - 1]);
        if inicio_palavra
            && c[i] == 'M'
            && c.get(i + 1) == Some(&'c')
            && c.get(i + 2).is_some_and(char::is_ascii_uppercase)
        {
            i += 2;
            continue;
        }
        sem_mc.push(c[i]);
        i += 1;
    }
    let misturado = sem_mc
        .windows(2)
        .any(|p| p[0].is_ascii_lowercase() && p[1].is_ascii_uppercase());
    let maiusculas = letras.iter().filter(|c| c.is_ascii_uppercase()).count();
    if letras.len() < 2 || (!misturado && (maiusculas as f64) / (letras.len() as f64) < 0.3) {
        return texto.to_string();
    }
    let baixo: Vec<char> = texto.to_lowercase().chars().collect();
    let mut saida = String::with_capacity(texto.len());
    let mut i = 0;
    // `^` e `^["'“(\s]+` só valem no começo; depois, `[.!?…]\s+` antes da letra.
    let mut j = 0;
    while j < baixo.len() && (matches!(baixo[j], '"' | '\'' | '“' | '(') || espaco_js(baixo[j])) {
        j += 1;
    }
    if baixo.first().copied().is_some_and(letra) {
        j = 0;
    }
    if baixo.get(j).copied().is_some_and(letra)
        && (j == 0 || !matches!(baixo[0], '.' | '!' | '?' | '…'))
    {
        saida.extend(baixo[..j].iter());
        saida.extend(baixo[j].to_uppercase());
        i = j + 1;
    }
    while i < baixo.len() {
        if matches!(baixo[i], '.' | '!' | '?' | '…') {
            let mut k = i + 1;
            while k < baixo.len() && espaco_js(baixo[k]) {
                k += 1;
            }
            if k > i + 1 && baixo.get(k).copied().is_some_and(letra) {
                saida.extend(baixo[i..k].iter());
                saida.extend(baixo[k].to_uppercase());
                i = k + 1;
                continue;
            }
        }
        saida.push(baixo[i]);
        i += 1;
    }
    // `\bi\b` vira `I`; a borda é a do ASCII (`ài` também vira `àI`).
    // shortcut: borda de palavra só ASCII, como o regex sem flag `u` da versão anterior do KOMA.
    let s: Vec<char> = saida.chars().collect();
    s.iter()
        .enumerate()
        .map(|(n, &ch)| {
            let antes = n > 0 && palavra(s[n - 1]);
            let depois = s.get(n + 1).copied().is_some_and(palavra);
            if ch == 'i' && !antes && !depois {
                'I'
            } else {
                ch
            }
        })
        .collect()
}

/// `prepare`: junta as linhas do balão numa frase (`\s*\n\s*` vira espaço), apara e passa por
/// [`caixa_de_frase`].
pub fn preparar(texto: &str) -> String {
    let c: Vec<char> = texto.chars().collect();
    let mut junto = String::with_capacity(texto.len());
    let mut i = 0;
    while i < c.len() {
        if espaco_js(c[i]) {
            let fim = c[i..]
                .iter()
                .position(|&x| !espaco_js(x))
                .map_or(c.len(), |p| i + p);
            if c[i..fim].contains(&'\n') {
                junto.push(' ');
            } else {
                junto.extend(c[i..fim].iter());
            }
            i = fim;
        } else {
            junto.push(c[i]);
            i += 1;
        }
    }
    caixa_de_frase(trim_js(&junto))
}

/// `googleCode`.
pub fn codigo(c: &str) -> &str {
    match c {
        "pt-br" => "pt",
        "auto" => "auto",
        _ => c.split('-').next().unwrap_or(c),
    }
}

/// O POST de um pacote de falas, como a versão anterior do KOMA monta.
pub fn pedido(textos: &[String], origem: &str, destino: &str) -> PedidoHttp {
    let consulta = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("client", "gtx")
        .append_pair("sl", codigo(origem))
        .append_pair("tl", codigo(destino))
        .append_pair("format", "text")
        .finish();
    let mut corpo = url::form_urlencoded::Serializer::new(String::new());
    for t in textos {
        corpo.append_pair("q", t);
    }
    PedidoHttp {
        url: format!("{URL}?{consulta}"),
        cab: vec![
            ("accept", "application/json".into()),
            (
                "content-type",
                "application/x-www-form-urlencoded;charset=UTF-8".into(),
            ),
        ],
        corpo: corpo.finish().into_bytes(),
        prazo: PRAZO,
    }
}

/// `requestGoogle`: várias falas num pedido; a resposta vem na mesma ordem.
fn pedir(
    rede: &dyn Rede,
    textos: &[String],
    origem: &str,
    destino: &str,
) -> Result<Vec<String>, ErroTraducao> {
    let Ok((status, corpo)) = rede.post(&pedido(textos, origem, destino)) else {
        return Err(ErroTraducao::novo(
            "provider_unavailable",
            "O Google Tradutor não respondeu. A fila tenta de novo depois.",
            503,
        ));
    };
    if status == 429 {
        return Err(ErroTraducao::novo(
            "quota_exceeded",
            "O Google Tradutor limitou os pedidos por agora. A fila tenta de novo depois.",
            429,
        ));
    }
    if !(200..300).contains(&status) {
        return Err(ErroTraducao::novo(
            "provider_unavailable",
            &format!("O Google Tradutor respondeu com erro {status}."),
            502,
        ));
    }
    let resposta = ler_json(&corpo)?;
    // Com origem automática, cada item vem como [tradução, idioma detectado].
    let itens = match &resposta {
        Value::Array(a) => a.iter().collect(),
        outro => vec![outro],
    };
    let traduzidos: Vec<String> = itens
        .into_iter()
        .map(|e| match e {
            Value::Array(a) => a.first(),
            outro => Some(outro),
        })
        .map(|i| match i {
            Some(Value::String(s)) => trim_js(&s.replace('\r', "")).to_string(),
            _ => String::new(),
        })
        .collect();
    if traduzidos.len() != textos.len() || traduzidos.iter().any(String::is_empty) {
        return Err(ErroTraducao::novo(
            "invalid_response",
            "O Google Tradutor devolveu uma resposta incompleta.",
            502,
        ));
    }
    Ok(traduzidos)
}

/// `withRetries`: cada tentativa espera a vez; só tenta de novo quando o Google não respondeu
/// ou limitou, esperando fora da vez.
fn com_tentativas<T>(
    esperas: &[Duration],
    intervalo: Duration,
    mut tarefa: impl FnMut() -> Result<T, ErroTraducao>,
) -> Result<T, ErroTraducao> {
    let mut tentativa = 0;
    loop {
        match na_vez(intervalo, &mut tarefa) {
            Ok(v) => return Ok(v),
            Err(e) => {
                let de_novo =
                    matches!(e.codigo.as_str(), "provider_unavailable" | "quota_exceeded");
                if !de_novo || tentativa >= esperas.len() {
                    return Err(e);
                }
                std::thread::sleep(esperas[tentativa]);
                tentativa += 1;
            }
        }
    }
}

/// `translateLineWithGoogle`: uma fala avulsa.
pub fn traduzir_fala(
    rede: &dyn Rede,
    texto: &str,
    origem: &str,
    destino: &str,
    esperas: &[Duration],
    intervalo: Duration,
) -> Result<String, ErroTraducao> {
    let textos = [preparar(texto)];
    com_tentativas(esperas, intervalo, || pedir(rede, &textos, origem, destino))
        .map(|mut v| v.remove(0))
}

/// `runGoogleFree`: traduz as falas do corpo em pacotes e devolve no formato chat/completions.
pub fn traduzir(
    rede: &dyn Rede,
    corpo: &Value,
    origem: &str,
    destino: &str,
    esperas: &[Duration],
    intervalo: Duration,
) -> Result<Value, ErroTraducao> {
    let falas = linhas(
        corpo,
        "O Google Tradutor só traduz; escolha um modelo de IA para a revisão ou desligue a revisão.",
    )?;
    let mut textos = Vec::with_capacity(falas.len());
    for faixa in pacotes(&falas, MAX_LINHAS, MAX_LETRAS, 1) {
        let pacote: Vec<String> = falas[faixa].iter().map(|l| l.texto.clone()).collect();
        textos.extend(com_tentativas(esperas, intervalo, || {
            pedir(rede, &pacote, origem, destino)
        })?);
    }
    Ok(resposta_de_linhas("google-translate", &falas, textos))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex as Trava;

    type Resposta = Result<(u16, Vec<u8>), ()>;

    /// Rede falsa: guarda os pedidos e responde em ordem.
    pub struct Falsa {
        pub pedidos: Trava<Vec<PedidoHttp>>,
        pub respostas: Trava<Vec<Resposta>>,
    }

    impl Falsa {
        pub fn nova(respostas: Vec<Result<(u16, &str), ()>>) -> Self {
            Self {
                pedidos: Trava::new(Vec::new()),
                respostas: Trava::new(
                    respostas
                        .into_iter()
                        .rev()
                        .map(|r| r.map(|(s, c)| (s, c.as_bytes().to_vec())))
                        .collect(),
                ),
            }
        }
        pub fn pedidos(&self) -> Vec<PedidoHttp> {
            self.pedidos.lock().unwrap().clone()
        }
    }

    impl Rede for Falsa {
        fn post(&self, p: &PedidoHttp) -> Result<(u16, Vec<u8>), ()> {
            self.pedidos.lock().unwrap().push(p.clone());
            self.respostas.lock().unwrap().pop().expect("resposta")
        }
    }

    pub fn corpo(linhas: &[(i64, &str)]) -> Value {
        let lines: Vec<Value> = linhas
            .iter()
            .map(|(id, t)| json!({"id": id, "text": t}))
            .collect();
        json!({"messages": [{"role": "user", "content": json!({"lines": lines}).to_string()}]})
    }

    const ZERO: [Duration; 3] = [Duration::ZERO; 3];

    #[test]
    fn caixa_como_o_js() {
        for (de, para) in [
            ("HELLO THERE. HOW ARE YOU?", "Hello there. How are you?"),
            ("troUBlEsoME", "Troublesome"),
            ("Hello world", "Hello world"),
            ("A", "A"),
            ("\"WHAT?! I SAID NO", "\"What?! I said no"),
            ("...WAIT! I KNOW", "...wait! I know"),
            ("McDonald is here", "McDonald is here"),
            ("McDONALD is here", "Mcdonald is here"),
            ("OK… FINE", "Ok… Fine"),
            ("ÉCOLE ET I", "École et I"),
            ("123 ABC", "123 abc"),
            ("  (OH NO", "  (Oh no"),
        ] {
            assert_eq!(caixa_de_frase(de), para, "{de}");
        }
    }

    #[test]
    fn prepara_como_o_js() {
        assert_eq!(preparar("  HELLO\n  THERE \n"), "Hello there");
        assert_eq!(preparar("a  b\u{a0}\nc"), "a  b c");
        assert_eq!(preparar("\u{feff}x"), "x");
    }

    #[test]
    fn codigos() {
        assert_eq!(codigo("pt-br"), "pt");
        assert_eq!(codigo("auto"), "auto");
        assert_eq!(codigo("zh-hans"), "zh");
        assert_eq!(codigo("ko"), "ko");
    }

    #[test]
    fn pedido_e_resposta() {
        let rede = Falsa::nova(vec![Ok((200, r#"[["Olá","en"],["Tchau\r\n","en"]]"#))]);
        let r = traduzir(
            &rede,
            &corpo(&[(1, "HELLO"), (2, "bye & see\nyou")]),
            "auto",
            "pt-br",
            &ZERO,
            Duration::ZERO,
        )
        .unwrap();
        let p = &rede.pedidos()[0];
        assert_eq!(p.url, format!("{URL}?client=gtx&sl=auto&tl=pt&format=text"));
        assert_eq!(
            String::from_utf8_lossy(&p.corpo),
            "q=Hello&q=bye+%26+see+you"
        );
        assert_eq!(
            r["choices"][0]["message"]["content"],
            r#"{"translations":[{"id":1,"text":"Olá","needsReview":false},{"id":2,"text":"Tchau","needsReview":false}]}"#
        );
        assert_eq!(r["model"], "google-translate");
    }

    #[test]
    fn erros_e_tentativas() {
        let um = corpo(&[(1, "x")]);
        let chamar = |rede: &Falsa| traduzir(rede, &um, "en", "pt-br", &ZERO, Duration::ZERO);
        // Três falhas de rede e um 429: tenta 4 vezes e devolve o último erro.
        let rede = Falsa::nova(vec![Err(()), Err(()), Err(()), Ok((429, ""))]);
        assert_eq!(chamar(&rede).unwrap_err().codigo, "quota_exceeded");
        assert_eq!(rede.pedidos().len(), 4);
        let rede = Falsa::nova(vec![Err(()), Ok((200, r#"["y"]"#))]);
        assert!(chamar(&rede).is_ok());
        let rede = Falsa::nova(vec![Ok((500, "")); 4]);
        assert_eq!(
            chamar(&rede).unwrap_err(),
            ErroTraducao::novo(
                "provider_unavailable",
                "O Google Tradutor respondeu com erro 500.",
                502
            )
        );
        let rede = Falsa::nova(vec![Ok((200, r#"["", "z"]"#))]);
        assert_eq!(chamar(&rede).unwrap_err().codigo, "invalid_response");
        assert_eq!(rede.pedidos().len(), 1);
        let rede = Falsa::nova(vec![Ok((200, "<html>"))]);
        assert_eq!(chamar(&rede).unwrap_err().codigo, "provider_failed");
        let revisao = json!({"messages": [{"content": r#"{"lines":[],"proposal":[1]}"#}]});
        assert_eq!(
            traduzir(
                &Falsa::nova(vec![]),
                &revisao,
                "en",
                "pt-br",
                &ZERO,
                Duration::ZERO
            )
            .unwrap_err()
            .codigo,
            "unsupported_operation"
        );
    }

    #[test]
    fn uma_fala() {
        let rede = Falsa::nova(vec![Ok((200, r#""Oi""#))]);
        let t = traduzir_fala(&rede, "HI\nYOU", "en", "pt-br", &ZERO, Duration::ZERO);
        assert_eq!(t.unwrap(), "Oi");
        assert_eq!(
            String::from_utf8_lossy(&rede.pedidos()[0].corpo),
            "q=Hi+you"
        );
    }

    /// Camada C (§6.4): o Google de verdade, só à mão, logo depois de `scripts/camada_c_google.mjs`
    /// (a versão anterior do KOMA no mesmo minuto): os mesmos 2 pedidos, 1 s entre eles, traduções iguais.
    #[test]
    #[ignore]
    fn google_ao_vivo() {
        use super::super::provedores::Ureq;
        let arquivo = std::env::var("KOMA_CAMADA_C")
            .expect("KOMA_CAMADA_C com o arquivo da versão anterior do KOMA");
        let ts: Value = serde_json::from_str(&std::fs::read_to_string(arquivo).unwrap()).unwrap();
        let agora = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        assert!(
            agora - ts["feito_em"].as_u64().unwrap() < 60_000,
            "rode no mesmo minuto"
        );
        for caso in ts["casos"].as_array().unwrap() {
            let (origem, destino) = (
                caso["origem"].as_str().unwrap(),
                caso["destino"].as_str().unwrap(),
            );
            let r = traduzir(&Ureq, &caso["corpo"], origem, destino, &ESPERAS, INTERVALO).unwrap();
            let conteudo: Value =
                serde_json::from_str(r["choices"][0]["message"]["content"].as_str().unwrap())
                    .unwrap();
            let mut iguais = 0;
            // A diferença para o fixture é só relatada: o Google muda com o tempo.
            for (t, f) in conteudo["translations"]
                .as_array()
                .unwrap()
                .iter()
                .zip(caso["fixture"].as_array().unwrap())
            {
                iguais += usize::from(t["text"] == *f);
            }
            println!(
                "{origem}->{destino}: {iguais}/{} iguais ao fixture",
                caso["fixture"].as_array().unwrap().len()
            );
            assert_eq!(
                conteudo["translations"], caso["traducoes"],
                "{origem}: versão anterior x Rust"
            );
        }
    }
}
