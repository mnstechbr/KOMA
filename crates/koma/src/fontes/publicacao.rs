//! `publication-sources.ts`: confere os links de publicação da ficha. Parte B.

use std::time::Duration;

use serde_json::Value;
use url::Url;

use super::kuaikan::texto_js;
use super::{Cancelar, ErroFonte, Resultado, rede};

/// `SUPPORTED_PUBLICATION_HOSTS`: os sites que respondem a uma consulta pública.
const CONSULTAVEIS: [&str; 5] = [
    "comic.naver.com",
    "page.kakao.com",
    "comic-walker.com",
    "yenpress.com",
    "www.webtoons.com",
];

/// `inspectPublicationSources(work, signal)` -> `[{kind, url, status, message}]`.
pub fn inspecionar(obra: &Value, cancelar: &Cancelar) -> Resultado<Vec<Value>> {
    let links = obra.get("publicationLinks").and_then(Value::as_array);
    links
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|link| conferir(link, cancelar))
        .collect()
}

fn conferir(link: &Value, cancelar: &Cancelar) -> Resultado<Value> {
    let endereco = texto_js(link.get("url"));
    // Um link que nem é URL derruba a conferência inteira, como o `new URL` da ponte.
    let url = Url::parse(&endereco).map_err(|_| ErroFonte::novo("Invalid URL"))?;
    let (mut status, mut mensagem) = (
        "connector_required",
        "Publicação identificada. A coleta de páginas deste serviço ainda não tem conector; a alternativa disponível será consultada.",
    );
    if CONSULTAVEIS.contains(&url.host_str().unwrap_or("")) {
        let opcoes = rede::Opcoes {
            tempo: Some(Duration::from_secs(8)),
            ..Default::default()
        };
        // Qualquer falha, cancelamento incluído, só marca o link como sem resposta.
        if rede::bytes(&endereco, false, cancelar, &opcoes).is_err() {
            status = "unavailable";
            mensagem = "A publicação foi identificada, mas a consulta pública não respondeu. A alternativa disponível será consultada.";
        }
    }
    let mut saida = link.as_object().cloned().unwrap_or_default();
    saida.insert("status".into(), status.into());
    saida.insert("message".into(), mensagem.into());
    Ok(Value::Object(saida))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn links_sem_consulta() {
        let obra = json!({"publicationLinks": [
            {"kind": "original", "status": "x", "url": "https://gaugau.futabanet.jp/list/work/1"},
            {"kind": "licensed", "url": "https://tapas.io/series/x/info"}
        ]});
        let feitos = inspecionar(&obra, &Cancelar::novo()).unwrap();
        assert_eq!(feitos.len(), 2);
        // `{...reference, status, message}`: a chave que já existia fica no lugar dela.
        let chaves: Vec<&String> = feitos[0].as_object().unwrap().keys().collect();
        assert_eq!(chaves, ["kind", "status", "url", "message"]);
        assert_eq!(feitos[1]["status"], "connector_required");
        assert!(
            inspecionar(&json!({}), &Cancelar::novo())
                .unwrap()
                .is_empty()
        );
        let ruim = json!({"publicationLinks": [{"kind": "original", "url": "nada"}]});
        assert_eq!(
            inspecionar(&ruim, &Cancelar::novo()).unwrap_err().mensagem,
            "Invalid URL"
        );
    }

    #[test]
    fn consulta_cancelada_fica_sem_resposta() {
        let cancelar = Cancelar::novo();
        cancelar.cancelar();
        let obra = json!({"publicationLinks": [{"kind": "original", "url": "https://page.kakao.com/content/1"}]});
        let feito = &inspecionar(&obra, &cancelar).unwrap()[0];
        assert_eq!(feito["status"], "unavailable");
    }

    /// Obra 1 da biblioteca de teste: os dois links de publicação saem como a ponte gravou.
    #[test]
    #[ignore = "rede e biblioteca de teste"]
    fn ao_vivo_obra_da_biblioteca() {
        let banco = crate::fontes::mangadex::tests::banco_de_teste();
        let meta: String = banco
            .query_row("SELECT metadata_json FROM works WHERE id = 1", [], |l| {
                l.get(0)
            })
            .unwrap();
        let feitos = inspecionar(&serde_json::from_str(&meta).unwrap(), &Cancelar::novo()).unwrap();
        for feito in &feitos {
            let (status, mensagem): (String, String) = banco
                .query_row(
                    "SELECT status, message FROM work_source_checks WHERE work_id = 1 AND kind = ?1 AND url = ?2",
                    [feito["kind"].as_str().unwrap(), feito["url"].as_str().unwrap()],
                    |l| Ok((l.get(0)?, l.get(1)?)),
                )
                .unwrap();
            println!("{} {} -> {}", feito["kind"], feito["url"], feito["status"]);
            assert_eq!(
                (feito["status"].as_str(), feito["message"].as_str()),
                (Some(&*status), Some(&*mensagem))
            );
        }
        assert_eq!(feitos.len(), 2);
    }
}
