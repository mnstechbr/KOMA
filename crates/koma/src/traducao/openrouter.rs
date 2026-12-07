//! OpenRouter com a chave guardada no KOMA (sem KPassword). Contrato: `spec-translation.md` §2.3.

use std::time::Duration;

use serde_json::Value;

use super::ErroTraducao;
use super::provedores::{PedidoHttp, Rede, json_js, ler_json};

pub const URL: &str = "https://openrouter.ai/api/v1/chat/completions";
const PRAZO: Duration = Duration::from_secs(300);

pub fn pedido(corpo: &Value, chave: &str) -> PedidoHttp {
    PedidoHttp {
        url: URL.into(),
        cab: vec![
            ("Authorization", format!("Bearer {chave}")),
            ("Content-Type", "application/json".into()),
            ("Accept", "application/json".into()),
        ],
        corpo: json_js(corpo).into_bytes(),
        prazo: PRAZO,
    }
}

/// `runOpenRouter`: manda o corpo como está e devolve a resposta do OpenRouter.
pub fn traduzir(rede: &dyn Rede, corpo: &Value, chave: &str) -> Result<Value, ErroTraducao> {
    if chave.is_empty() {
        return Err(ErroTraducao::novo(
            "not_configured",
            "Cadastre a chave do OpenRouter nas Preferências.",
            400,
        ));
    }
    let Ok((status, resposta)) = rede.post(&pedido(corpo, chave)) else {
        return Err(ErroTraducao::novo(
            "provider_unavailable",
            "O OpenRouter não respondeu. A fila tenta de novo depois.",
            503,
        ));
    };
    let erro = |codigo, mensagem: &str, status| Err(ErroTraducao::novo(codigo, mensagem, status));
    match status {
        401 | 403 => erro(
            "not_configured",
            "O OpenRouter recusou a chave. Confira a chave nas Preferências.",
            401,
        ),
        402 => erro(
            "quota_exceeded",
            "Sem crédito no OpenRouter para esse modelo.",
            402,
        ),
        429 => erro(
            "quota_exceeded",
            "O OpenRouter limitou os pedidos por agora. A fila tenta de novo depois.",
            429,
        ),
        200..300 => ler_json(&resposta),
        _ => erro(
            "provider_unavailable",
            &format!("O OpenRouter respondeu com erro {status}."),
            502,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::super::google::tests::Falsa;
    use super::*;
    use serde_json::json;

    #[test]
    fn pedido_e_erros() {
        let corpo = json!({"model": "x/y", "temperature": 0.0, "messages": []});
        let rede = Falsa::nova(vec![Ok((200, r#"{"choices":[]}"#))]);
        assert_eq!(
            traduzir(&rede, &corpo, "k").unwrap(),
            json!({"choices": []})
        );
        let p = &rede.pedidos()[0];
        assert_eq!(p.url, URL);
        assert_eq!(p.cab[0], ("Authorization", "Bearer k".into()));
        assert_eq!(
            String::from_utf8_lossy(&p.corpo),
            r#"{"model":"x/y","temperature":0,"messages":[]}"#
        );
        assert_eq!(p.prazo, Duration::from_secs(300));
        assert_eq!(traduzir(&rede, &corpo, "").unwrap_err().status, 400);
        for (resposta, codigo, status) in [
            (Err(()), "provider_unavailable", 503),
            (Ok((401, "")), "not_configured", 401),
            (Ok((402, "")), "quota_exceeded", 402),
            (Ok((429, "")), "quota_exceeded", 429),
            (Ok((500, "")), "provider_unavailable", 502),
            (Ok((200, "x")), "provider_failed", 502),
        ] {
            let rede = Falsa::nova(vec![resposta]);
            let e = traduzir(&rede, &corpo, "k").unwrap_err();
            assert_eq!((e.codigo.as_str(), e.status), (codigo, status));
        }
    }
}
