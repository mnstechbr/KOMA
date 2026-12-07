//! As telas: a página única feita em Rust (`crates/telas/dist`, D-031), servida daqui. Todo
//! endereço de tela recebe o mesmo `index.html`, com o idioma do cookie `koma-lang` no
//! `<html lang>`; o wasm lê o endereço e monta a tela certa.

use std::fs;
use std::path::Path;

use hyper::{Method, StatusCode};

use crate::rotas::{self, Motor, Pedido, Resposta};

const IDIOMAS: [&str; 3] = ["pt-BR", "en", "es"];
const INICIO: &str = "/inicio/secoes";

/// `%xx` em bytes; `None` se a sequência for inválida ou o resultado não for UTF-8.
fn decodificar(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut saida = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            saida.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            saida.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(saida).ok()
}

/// Os pedaços do caminho. Recusa qualquer pedaço que suba de pasta ou esconda separador.
fn pedacos(caminho: &str) -> Option<Vec<String>> {
    let decodificado = decodificar(caminho)?;
    let mut p: Vec<String> = Vec::new();
    for s in decodificado.strip_prefix('/')?.split('/') {
        if s == "." || s == ".." || s.contains(['\\', '\0', ':']) {
            return None;
        }
        if !s.is_empty() {
            p.push(s.to_string());
        }
    }
    Some(p)
}

/// Endereço de tela (a página única decide qual), e não de arquivo.
fn e_tela(p: &[String]) -> bool {
    matches!(
        p.first().map(String::as_str),
        Some("inicio" | "movel" | "sem-sessao")
    )
}

/// A página única com o idioma e, sem sessão, a marca que leva à tela de entrada.
fn pagina(telas: &Path, idioma: &str, sem_sessao: bool) -> Option<Vec<u8>> {
    let html = fs::read_to_string(telas.join("index.html")).ok()?;
    let marca = if sem_sessao { " data-sem-sessao" } else { "" };
    let abre = format!("<html lang=\"{idioma}\"{marca}>");
    Some(
        html.replacen("<html lang=\"pt-BR\">", &abre, 1)
            .into_bytes(),
    )
}

fn tipo(arquivo: &Path) -> &'static str {
    match arquivo.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

fn responder(status: StatusCode, tipo: &str, corpo: Vec<u8>, cabeca: bool) -> Resposta {
    Resposta {
        status,
        cab: vec![
            ("content-type", tipo.into()),
            ("content-length", corpo.len().to_string()),
            ("cache-control", "no-cache".into()),
        ],
        corpo: if cabeca { Vec::new() } else { corpo },
    }
}

fn redirecionar(para: &str) -> Resposta {
    Resposta {
        status: StatusCode::TEMPORARY_REDIRECT,
        corpo: Vec::new(),
        cab: vec![("location", para.into())],
    }
}

/// Responde um pedido fora de `/api/`. A guarda de endereço e origem já passou.
pub fn servir(m: &Motor, telas: &Path, p: &Pedido) -> Resposta {
    let cabeca = p.metodo == Method::HEAD;
    if p.metodo != Method::GET && !cabeca {
        return rotas::mensagem(StatusCode::METHOD_NOT_ALLOWED, "Método não permitido.");
    }
    let idioma = p
        .cookie("koma-lang")
        .filter(|l| IDIOMAS.contains(&l.as_str()))
        .unwrap_or_else(|| IDIOMAS[0].into());
    let html = "text/html; charset=utf-8";
    let Some(pedacos) = pedacos(&p.caminho) else {
        return match pagina(telas, &idioma, false) {
            Some(c) => responder(StatusCode::NOT_FOUND, html, c, cabeca),
            None => rotas::erro_interno(),
        };
    };
    if matches!(
        pedacos.iter().map(String::as_str).collect::<Vec<_>>()[..],
        [] | ["inicio"]
    ) {
        return redirecionar(INICIO);
    }
    if e_tela(&pedacos) {
        // A sessão é conferida aqui; a página sem ela mostra a tela de entrada.
        let sem_sessao = pedacos[0] == "inicio" && rotas::usuario(m, p).is_err();
        return match pagina(telas, &idioma, sem_sessao) {
            Some(c) => responder(StatusCode::OK, html, c, cabeca),
            None => rotas::erro_interno(),
        };
    }
    let arquivo = pedacos.iter().fold(telas.to_path_buf(), |a, s| a.join(s));
    if arquivo.is_file() && pedacos.last().is_some_and(|s| s != "index.html") {
        return match fs::read(&arquivo) {
            Ok(c) => responder(StatusCode::OK, tipo(&arquivo), c, cabeca),
            Err(_) => rotas::erro_interno(),
        };
    }
    // Endereço desconhecido: a página única mostra "não encontrada".
    match pagina(telas, &idioma, false) {
        Some(c) => responder(StatusCode::NOT_FOUND, html, c, cabeca),
        None => rotas::erro_interno(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(c: &str) -> Option<Vec<String>> {
        pedacos(c)
    }

    #[test]
    fn separa_os_pedacos() {
        assert_eq!(p("/inicio/obras/12").unwrap(), ["inicio", "obras", "12"]);
        assert_eq!(p("/movel/ler/3/4/").unwrap(), ["movel", "ler", "3", "4"]);
        assert_eq!(p("/").unwrap(), Vec::<String>::new());
        assert!(e_tela(&p("/inicio/secoes").unwrap()));
        assert!(e_tela(&p("/sem-sessao").unwrap()));
        assert!(!e_tela(&p("/koma-telas.js").unwrap()));
    }

    #[test]
    fn recusa_subir_de_pasta() {
        for c in [
            "/../x",
            "/inicio/%2e%2e/x",
            "/estilo/..%2f..%2fx",
            "/a\\b",
            "/a%5cb",
            "/a%00b",
            "/c:/x",
            "/%zz",
            "relativo",
        ] {
            assert!(p(c).is_none(), "{c}");
        }
    }

    #[test]
    fn leitor_em_wasm_sai_com_o_tipo_certo() {
        // O navegador só compila o wasm em streaming com este tipo; o .js é um módulo.
        assert_eq!(
            tipo(Path::new("leitor/koma-telas_bg.wasm")),
            "application/wasm"
        );
        assert_eq!(
            tipo(Path::new("leitor/koma-telas.js")),
            "application/javascript; charset=utf-8"
        );
    }

    #[test]
    fn pagina_leva_idioma_e_marca_de_sessao() {
        let raiz = std::env::temp_dir().join(format!("koma-telas-{}", std::process::id()));
        fs::create_dir_all(&raiz).unwrap();
        fs::write(
            raiz.join("index.html"),
            "<html lang=\"pt-BR\"><body></body></html>",
        )
        .unwrap();
        let texto = |idioma, sem| String::from_utf8(pagina(&raiz, idioma, sem).unwrap()).unwrap();
        assert!(texto("en", false).starts_with("<html lang=\"en\">"));
        assert!(texto("pt-BR", true).starts_with("<html lang=\"pt-BR\" data-sem-sessao>"));
        let _ = fs::remove_dir_all(&raiz);
        assert!(pagina(&raiz, "en", false).is_none());
    }
}
