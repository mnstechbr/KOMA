//! Tradução da interface. O texto em português é a própria chave; `mensagens/en.json` e
//! `mensagens/es.json` trazem as outras versões. Texto sem tradução aparece em português.
//! O idioma vem do `<html lang>`, que quem serve a página escreve pelo cookie `koma-lang`.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::fmt::Display;

thread_local! {
    static IDIOMA: OnceCell<&'static str> = const { OnceCell::new() };
    static TABELA: OnceCell<Option<HashMap<String, String>>> = const { OnceCell::new() };
}

/// "pt-BR", "en" ou "es".
pub fn idioma() -> &'static str {
    IDIOMA.with(|i| {
        *i.get_or_init(|| {
            let lang = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.document_element())
                .and_then(|e| e.get_attribute("lang"))
                .unwrap_or_default();
            match lang.as_str() {
                "en" => "en",
                "es" => "es",
                _ => "pt-BR",
            }
        })
    })
}

/// O idioma para datas e números (`toLocaleString`).
pub fn locale() -> &'static str {
    idioma()
}

fn traduzir(texto: &str) -> String {
    TABELA.with(|t| {
        t.get_or_init(|| {
            let json = match idioma() {
                "en" => include_str!("../mensagens/en.json"),
                "es" => include_str!("../mensagens/es.json"),
                _ => return None,
            };
            serde_json::from_str(json).ok()
        })
        .as_ref()
        .and_then(|m| m.get(texto).cloned())
        .unwrap_or_else(|| texto.to_string())
    })
}

/// O texto no idioma da interface.
pub fn t(texto: &str) -> String {
    traduzir(texto)
}

/// Troca `{nome}` pelo valor; chave desconhecida fica como está.
pub fn formatar(texto: &str, vars: &[(&str, &dyn Display)]) -> String {
    let mut saida = String::with_capacity(texto.len());
    let mut resto = texto;
    while let Some(i) = resto.find('{') {
        saida.push_str(&resto[..i]);
        let depois = &resto[i + 1..];
        match depois.find('}') {
            Some(f)
                if depois[..f]
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    && f > 0 =>
            {
                let nome = &depois[..f];
                match vars.iter().find(|(k, _)| *k == nome) {
                    Some((_, v)) => saida.push_str(&v.to_string()),
                    None => saida.push_str(&resto[i..i + f + 2]),
                }
                resto = &depois[f + 1..];
            }
            _ => {
                saida.push('{');
                resto = depois;
            }
        }
    }
    saida.push_str(resto);
    saida
}

/// `t` com valores: `tv("Cap. {n}", &[("n", &3)])`.
pub fn tv(texto: &str, vars: &[(&str, &dyn Display)]) -> String {
    formatar(&traduzir(texto), vars)
}

/// Mensagens embutidas: todas valem como JSON de texto para texto.
#[cfg(test)]
mod tests {
    use super::formatar;

    #[test]
    fn troca_so_as_chaves_conhecidas() {
        assert_eq!(formatar("Cap. {n}", &[("n", &"12")]), "Cap. 12");
        assert_eq!(
            formatar("{a} de {b} {x}", &[("a", &1), ("b", &2)]),
            "1 de 2 {x}"
        );
        assert_eq!(formatar("{ } {", &[]), "{ } {");
    }

    #[test]
    fn mensagens_sao_texto_para_texto() {
        for json in [
            include_str!("../mensagens/en.json"),
            include_str!("../mensagens/es.json"),
        ] {
            let m: std::collections::HashMap<String, String> = serde_json::from_str(json).unwrap();
            assert!(m.len() > 700);
        }
    }
}
