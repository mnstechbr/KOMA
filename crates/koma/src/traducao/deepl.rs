//! DeepL API Free com a chave guardada pelo `/api/deepl`. Traduz em pacotes, como o Google
//! grátis, dentro da franquia mensal; não serve como revisor. Contrato: `spec-translation.md` §2.2.

use std::time::Duration;

use serde_json::{Map, Value};

use super::ErroTraducao;
use super::provedores::{
    PedidoHttp, Rede, falhou, json_js, ler_json, linhas, pacotes, resposta_de_linhas, trim_js,
    verdadeiro,
};
use crate::chaves::DEEPL_API;

const MAX_LINHAS: usize = 50;
const MAX_LETRAS: usize = 30000;
pub const ESPERAS: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(20),
    Duration::from_secs(60),
];
const PRAZO: Duration = Duration::from_secs(30);

/// `deeplTarget`: o destino leva a variante (PT-BR, EN-US).
pub fn alvo(c: &str) -> String {
    let v = c.to_lowercase();
    match v.as_str() {
        "pt-br" | "pt" => "PT-BR".into(),
        "en" => "EN-US".into(),
        _ => v.split('-').next().unwrap_or("").to_uppercase(),
    }
}

/// `deeplSource`: só o idioma; `auto` (e vazio) não manda `source_lang`.
pub fn origem_deepl(c: &str) -> Option<String> {
    if c == "auto" {
        return None;
    }
    Some(c.split('-').next().unwrap_or("").to_uppercase()).filter(|s| !s.is_empty())
}

/// O POST de um pacote de falas, como a versão anterior do KOMA monta.
pub fn pedido(textos: &[String], origem: &str, destino: &str, chave: &str) -> PedidoHttp {
    let mut corpo = Map::new();
    corpo.insert(
        "text".into(),
        textos.iter().cloned().map(Value::String).collect(),
    );
    corpo.insert("target_lang".into(), Value::String(alvo(destino)));
    if let Some(o) = origem_deepl(origem) {
        corpo.insert("source_lang".into(), Value::String(o));
    }
    PedidoHttp {
        url: format!("{DEEPL_API}/translate"),
        cab: vec![
            ("Authorization", format!("DeepL-Auth-Key {chave}")),
            ("Content-Type", "application/json".into()),
        ],
        corpo: json_js(&Value::Object(corpo)).into_bytes(),
        prazo: PRAZO,
    }
}

/// `requestDeepl`.
fn pedir(
    rede: &dyn Rede,
    textos: &[String],
    origem: &str,
    destino: &str,
    chave: &str,
) -> Result<Vec<String>, ErroTraducao> {
    let Ok((status, corpo)) = rede.post(&pedido(textos, origem, destino, chave)) else {
        return Err(ErroTraducao::novo(
            "provider_unavailable",
            "O DeepL não respondeu. A fila tenta de novo depois.",
            503,
        ));
    };
    match status {
        456 => {
            return Err(ErroTraducao::novo(
                "quota_exceeded",
                "A franquia mensal do DeepL Free acabou. A fila espera a próxima.",
                429,
            ));
        }
        429 => {
            return Err(ErroTraducao::novo(
                "provider_unavailable",
                "O DeepL limitou os pedidos por agora. A fila tenta de novo depois.",
                503,
            ));
        }
        401 | 403 => {
            return Err(ErroTraducao::novo(
                "invalid_credentials",
                "O DeepL não aceitou a chave salva. Confira a chave do DeepL API Free nas Preferências.",
                401,
            ));
        }
        200..300 => {}
        _ => {
            return Err(ErroTraducao::novo(
                "provider_unavailable",
                &format!("O DeepL respondeu com erro {status}."),
                502,
            ));
        }
    }
    // `(data.translations || []).map(item => (item.text || '').replace(...).trim())`: o que
    // daria TypeError no JS (null, lista que não é lista, texto que não é texto) vira `falhou`.
    let dados = ler_json(&corpo)?;
    let itens: Vec<&Value> = match &dados {
        Value::Null => return Err(falhou()),
        Value::Object(o) => match o.get("translations") {
            Some(Value::Array(a)) => a.iter().collect(),
            v if !verdadeiro(v) => Vec::new(),
            _ => return Err(falhou()),
        },
        _ => Vec::new(),
    };
    let mut traduzidos = Vec::with_capacity(itens.len());
    for item in itens {
        let texto = match item {
            Value::Null => return Err(falhou()),
            Value::Object(o) => match o.get("text") {
                Some(Value::String(s)) => trim_js(&s.replace('\r', "")).to_string(),
                v if !verdadeiro(v) => String::new(),
                _ => return Err(falhou()),
            },
            _ => String::new(),
        };
        traduzidos.push(texto);
    }
    if traduzidos.len() != textos.len() || traduzidos.iter().any(String::is_empty) {
        return Err(ErroTraducao::novo(
            "invalid_response",
            "O DeepL devolveu uma resposta incompleta.",
            502,
        ));
    }
    Ok(traduzidos)
}

/// `runDeeplFree`: só tenta de novo quando o DeepL não respondeu ou limitou (503).
pub fn traduzir(
    rede: &dyn Rede,
    corpo: &Value,
    origem: &str,
    destino: &str,
    esperas: &[Duration],
    chave: &str,
) -> Result<Value, ErroTraducao> {
    if chave.is_empty() {
        return Err(ErroTraducao::novo(
            "invalid_credentials",
            "Salve a chave do DeepL API Free nas Preferências.",
            401,
        ));
    }
    let falas = linhas(
        corpo,
        "O DeepL só traduz; escolha um modelo de IA para a revisão ou desligue a revisão.",
    )?;
    let mut textos = Vec::with_capacity(falas.len());
    for faixa in pacotes(&falas, MAX_LINHAS, MAX_LETRAS, 0) {
        let pacote: Vec<String> = falas[faixa].iter().map(|l| l.texto.clone()).collect();
        let mut tentativa = 0;
        loop {
            match pedir(rede, &pacote, origem, destino, chave) {
                Ok(v) => {
                    textos.extend(v);
                    break;
                }
                Err(e) if e.codigo == "provider_unavailable" && tentativa < esperas.len() => {
                    std::thread::sleep(esperas[tentativa]);
                    tentativa += 1;
                }
                Err(e) => return Err(e),
            }
        }
    }
    Ok(resposta_de_linhas("deepl-free", &falas, textos))
}

#[cfg(test)]
mod tests {
    use super::super::google::tests::{Falsa, corpo};
    use super::*;

    const ZERO: [Duration; 3] = [Duration::ZERO; 3];

    #[test]
    fn codigos() {
        assert_eq!(alvo("pt-br"), "PT-BR");
        assert_eq!(alvo("PT"), "PT-BR");
        assert_eq!(alvo("en"), "EN-US");
        assert_eq!(alvo("zh-hans"), "ZH");
        assert_eq!(origem_deepl("auto"), None);
        assert_eq!(origem_deepl(""), None);
        assert_eq!(origem_deepl("ja"), Some("JA".into()));
        assert_eq!(origem_deepl("pt-br"), Some("PT".into()));
    }

    #[test]
    fn pedido_e_resposta() {
        let rede = Falsa::nova(vec![Ok((
            200,
            r#"{"translations":[{"text":"Olá\r\n"},{"text":"Tchau"}]}"#,
        ))]);
        let r = traduzir(
            &rede,
            &corpo(&[(1, "HELLO"), (2, "bye")]),
            "auto",
            "pt-br",
            &ZERO,
            "k:fx",
        )
        .unwrap();
        let p = &rede.pedidos()[0];
        assert_eq!(p.url, "https://api-free.deepl.com/v2/translate");
        assert_eq!(p.cab[0], ("Authorization", "DeepL-Auth-Key k:fx".into()));
        assert_eq!(
            String::from_utf8_lossy(&p.corpo),
            r#"{"text":["Hello","bye"],"target_lang":"PT-BR"}"#
        );
        assert_eq!(
            r["choices"][0]["message"]["content"],
            r#"{"translations":[{"id":1,"text":"Olá","needsReview":false},{"id":2,"text":"Tchau","needsReview":false}]}"#
        );
        assert_eq!(r["model"], "deepl-free");
    }

    #[test]
    fn erros_e_tentativas() {
        let um = corpo(&[(1, "x")]);
        let chamar = |rede: &Falsa| traduzir(rede, &um, "ja", "en", &ZERO, "k");
        assert_eq!(
            traduzir(&Falsa::nova(vec![]), &um, "ja", "en", &ZERO, "").unwrap_err(),
            ErroTraducao::novo(
                "invalid_credentials",
                "Salve a chave do DeepL API Free nas Preferências.",
                401
            )
        );
        // 429 e rede caída tentam de novo; 456 não.
        let rede = Falsa::nova(vec![
            Ok((429, "")),
            Err(()),
            Ok((200, r#"{"translations":[{"text":"y"}]}"#)),
        ]);
        assert!(chamar(&rede).is_ok());
        assert_eq!(rede.pedidos().len(), 3);
        assert_eq!(
            String::from_utf8_lossy(&rede.pedidos()[0].corpo),
            r#"{"text":["x"],"target_lang":"EN-US","source_lang":"JA"}"#
        );
        let rede = Falsa::nova(vec![Ok((456, ""))]);
        assert_eq!(chamar(&rede).unwrap_err().status, 429);
        let rede = Falsa::nova(vec![Ok((403, ""))]);
        assert_eq!(chamar(&rede).unwrap_err().codigo, "invalid_credentials");
        let rede = Falsa::nova(vec![Ok((500, "")); 4]);
        assert_eq!(
            chamar(&rede).unwrap_err().mensagem,
            "O DeepL respondeu com erro 500."
        );
        assert_eq!(rede.pedidos().len(), 4);
        for (resposta, codigo) in [
            (r#"{"translations":[]}"#, "invalid_response"),
            (r#"{}"#, "invalid_response"),
            (r#"{"translations":[{"text":0}]}"#, "invalid_response"),
            (r#""texto""#, "invalid_response"),
            ("null", "provider_failed"),
            (r#"{"translations":{}}"#, "provider_failed"),
            (r#"{"translations":[null]}"#, "provider_failed"),
            (r#"{"translations":[{"text":5}]}"#, "provider_failed"),
        ] {
            let rede = Falsa::nova(vec![Ok((200, resposta))]);
            assert_eq!(chamar(&rede).unwrap_err().codigo, codigo, "{resposta}");
        }
    }
}
