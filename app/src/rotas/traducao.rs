//! `POST /api/translate/text-batch`: falas avulsas (teste das Preferências e importações) pelo
//! mesmo tradutor das obras. Contrato: `spec-translation.md` §5.6.

use std::sync::Arc;

use hyper::{Method, StatusCode};
use koma::chaves::trim_js;
use koma::traducao::Cancelar;
use serde_json::{Value, json as js};

use super::{Motor, Pedido, Resposta, json, mensagem, ok, usuario};

const MAX_FALAS: usize = 300;
const MAX_LETRAS: usize = 5000;

pub fn atender(m: &Arc<Motor>, p: &Pedido) -> Option<Resposta> {
    (p.metodo == Method::POST && p.caminho == "/api/translate/text-batch")
        .then(|| traduzir(m, p).unwrap_or_else(|e| e))
}

/// O `catch` da rota para o que não é `TranslationError`.
fn falha() -> Resposta {
    mensagem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Erro ao traduzir. Confira o tradutor nas Preferências.",
    )
}

/// `typeof v === 'string' && v.trim()`: o texto aparado, ou `None`.
fn texto_aparado(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(trim_js)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn traduzir(m: &Motor, p: &Pedido) -> Result<Resposta, Resposta> {
    let u = usuario(m, p).map_err(|r| {
        if r.status == StatusCode::UNAUTHORIZED {
            r
        } else {
            falha()
        }
    })?;
    if !p.origem_confiavel() {
        return Err(mensagem(StatusCode::FORBIDDEN, "Origem não autorizada."));
    }
    if u.role != 4 {
        return Err(mensagem(
            StatusCode::FORBIDDEN,
            "A tradução requer o perfil pessoal desktop.",
        ));
    }
    // `request.json()` que lança, ou `null.texts`: o `catch` genérico.
    let corpo = p.json().filter(|v| !v.is_null()).ok_or_else(falha)?;
    let textos: Option<Vec<String>> = corpo
        .get("texts")
        .and_then(Value::as_array)
        .filter(|t| !t.is_empty() && t.len() <= MAX_FALAS)
        .and_then(|t| {
            t.iter()
                .map(|v| {
                    v.as_str()
                        .filter(|s| {
                            !trim_js(s).is_empty() && s.encode_utf16().count() <= MAX_LETRAS
                        })
                        .map(String::from)
                })
                .collect()
        });
    let Some(textos) = textos else {
        return Err(mensagem(
            StatusCode::BAD_REQUEST,
            "Envie até 300 falas não vazias de até 5.000 caracteres, sem truncamento.",
        ));
    };
    let origem = texto_aparado(corpo.get("source_lang")).unwrap_or_else(|| "auto".into());
    let destino = match texto_aparado(corpo.get("target_lang")) {
        Some(d) => d,
        None => koma::configuracoes::idioma(&m.banco())
            .map_err(|_| falha())?
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    };
    // O banco fica livre enquanto o tradutor responde (ele abre a própria conexão).
    match m
        .tradutor
        .traduzir(&textos, &origem, &destino, None, &Cancelar::novo())
    {
        Ok(r) => Ok(ok(&js!({
            "translations": r.traducoes,
            "steps": r.etapas,
            "prompt_version": r.versao_prompt,
            "source_lang": origem,
            "target_lang": destino,
        }))),
        // O erro interno sai só com a mensagem, como na versão anterior do KOMA; os outros levam o código.
        Err(e) => Err(json(
            StatusCode::from_u16(e.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            &if e.codigo == "internal_error" {
                js!({ "message": e.mensagem })
            } else {
                js!({ "message": e.mensagem, "code": e.codigo })
            },
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use hyper::header::HeaderMap;

    fn motor(d: &std::path::Path) -> Arc<Motor> {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(include_str!("../../../crates/koma/testes/esquema-30.sql"))
            .unwrap();
        Arc::new(Motor {
            banco: std::sync::Mutex::new(c),
            cofre: koma::segredos::Cofre::abrir(d).unwrap(),
            tradutor: Arc::new(koma::traducao::Tradutor::novo(
                d,
                Arc::new(koma::traducao::Provedores::novo(d)),
            )),
            dados: d.to_path_buf(),
        })
    }

    fn pedido(token: Option<&str>, origem: bool, corpo: &str) -> Pedido {
        let mut cab = HeaderMap::new();
        cab.insert("host", "127.0.0.1:9".parse().unwrap());
        if origem {
            cab.insert("origin", "http://127.0.0.1:9".parse().unwrap());
        }
        if let Some(t) = token {
            cab.insert("cookie", format!("koma-session={t}").parse().unwrap());
        }
        Pedido {
            metodo: Method::POST,
            caminho: "/api/translate/text-batch".into(),
            consulta: String::new(),
            cab,
            corpo: Bytes::from(corpo.to_string()),
        }
    }

    /// Só os caminhos que falham antes do tradutor (o motor é da parte H).
    #[test]
    fn guardas_e_validacao() {
        let d = std::env::temp_dir().join(format!("koma-rotas-traducao-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let m = motor(&d);
        let (token, _) = koma::sessao::criar(&mut m.banco()).unwrap();
        let status_e_corpo = |p: Pedido| {
            let r = atender(&m, &p).unwrap();
            (r.status.as_u16(), String::from_utf8(r.corpo).unwrap())
        };
        assert!(
            atender(
                &m,
                &Pedido {
                    metodo: Method::GET,
                    ..pedido(None, true, "")
                }
            )
            .is_none()
        );
        assert_eq!(status_e_corpo(pedido(None, true, "{}")).0, 401);
        assert_eq!(status_e_corpo(pedido(Some("x"), true, "{}")).0, 401);
        assert_eq!(
            status_e_corpo(pedido(Some(&token), false, "{}")),
            (403, r#"{"message":"Origem não autorizada."}"#.into())
        );
        let erro_500 = r#"{"message":"Erro ao traduzir. Confira o tradutor nas Preferências."}"#;
        assert_eq!(
            status_e_corpo(pedido(Some(&token), true, "{")),
            (500, erro_500.into())
        );
        assert_eq!(
            status_e_corpo(pedido(Some(&token), true, "null")),
            (500, erro_500.into())
        );
        let invalido = r#"{"message":"Envie até 300 falas não vazias de até 5.000 caracteres, sem truncamento."}"#;
        let longa = format!(r#"{{"texts":["{}"]}}"#, "é".repeat(5001));
        let muitas = format!(r#"{{"texts":[{}]}}"#, vec![r#""a""#; 301].join(","));
        for corpo in [
            "{}",
            "[]",
            "\"x\"",
            r#"{"texts":[]}"#,
            r#"{"texts":["a"," \n"]}"#,
            r#"{"texts":["a",1]}"#,
            r#"{"texts":"a"}"#,
            &longa,
            &muitas,
        ] {
            assert_eq!(
                status_e_corpo(pedido(Some(&token), true, corpo)),
                (400, invalido.into()),
                "{corpo}"
            );
        }
        assert_eq!(
            texto_aparado(Some(&js!("  ja \u{feff}"))).as_deref(),
            Some("ja")
        );
        assert_eq!(texto_aparado(Some(&js!(" "))), None);
        assert_eq!(texto_aparado(Some(&js!(1))), None);
        drop(m);
        let _ = std::fs::remove_dir_all(&d);
    }
}
