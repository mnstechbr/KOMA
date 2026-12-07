//! Sinopse e gêneros no idioma da interface (`works/synopsis.ts`): sem a versão da própria
//! fonte, uma tradução feita uma vez pelo tradutor configurado e guardada na obra
//! (`metadata.localized[idioma]`).

use std::time::Duration;

use rusqlite::{Connection, OptionalExtension};
use serde_json::{Map, Value, json};

use crate::biblioteca::{localizar, verdade};
use crate::configuracoes::idioma_da_interface;
use crate::fontes::Cancelar;
use crate::traducao::Tradutor;
use crate::traducao::json_js::{stringify, trim};
use crate::traducao::linguas::mesma_lingua;

/// Nada para traduzir: tenta de novo em 1 minuto (`worker.ts:287`).
pub const ESPERA_SEM_NADA: Duration = Duration::from_secs(60);
/// Depois de uma falha: 10 minutos (`worker.ts:290`).
pub const ESPERA_DEPOIS_DE_FALHA: Duration = Duration::from_secs(600);

/// Quanto o laço espera antes da próxima sinopse, pelo resultado de `localizar_proxima_obra`.
/// O laço só chama sem tradução em espera (`cooldown`) e com a tradução ligada.
pub fn espera_da_sinopse(resultado: &Result<bool, String>) -> Duration {
    match resultado {
        Ok(true) => Duration::ZERO,
        Ok(false) => ESPERA_SEM_NADA,
        Err(_) => ESPERA_DEPOIS_DE_FALHA,
    }
}

/// `uiLanguageCode`.
fn codigo(ui: &str) -> &str {
    if ui == "pt-BR" { "pt-br" } else { ui }
}

fn combina(lingua: &str, queria: &str) -> bool {
    mesma_lingua(lingua, queria) || (queria == "pt-br" && lingua == "pt")
}

fn texto<'a>(v: &'a Value, chave: &str) -> &'a str {
    v.get(chave).and_then(Value::as_str).unwrap_or("")
}

/// Gêneros com texto, na ordem.
fn generos(meta: &Value) -> Vec<String> {
    meta.get("genres")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|g| !trim(g).is_empty())
        .map(String::from)
        .collect()
}

/// `needsLocalization`: gêneros da MangaDex vêm em inglês; só não precisam numa interface em inglês.
fn precisa(meta: &Value, ui: &str) -> bool {
    let queria = codigo(ui);
    if meta
        .get("localized")
        .and_then(|l| l.get(queria))
        .is_some_and(verdade)
    {
        return false;
    }
    let Ok(mostrada) = localizar(meta.clone(), ui) else {
        return false;
    };
    let sinopse = !trim(texto(&mostrada, "description")).is_empty()
        && !combina(texto(&mostrada, "descriptionLanguage"), queria);
    sinopse || (!generos(meta).is_empty() && queria != "en")
}

/// `synopsisParts`: parágrafos de até 4.000 caracteres para o tradutor.
// shortcut: o JS corta em unidades UTF-16 e aqui em caracteres; só muda com emoji num parágrafo
// de mais de 4.000.
fn partes(texto: &str) -> Vec<String> {
    texto
        .split('\n')
        .map(trim)
        .filter(|p| !p.is_empty())
        .flat_map(|p| {
            let c: Vec<char> = p.chars().collect();
            c.chunks(4000).map(String::from_iter).collect::<Vec<_>>()
        })
        .collect()
}

/// `localizeNextWork`: traduz a sinopse e os gêneros de uma obra que ainda não os tem no idioma da
/// interface, na ordem da última aberta. `true` quando tratou uma obra, `false` quando não havia.
pub fn localizar_proxima_obra(
    c: &Connection,
    tradutor: &Tradutor,
    cancelar: &Cancelar,
) -> Result<bool, String> {
    let ui = idioma_da_interface(c);
    let queria = codigo(&ui);
    let obras: Vec<(i64, String)> = c
        .prepare("SELECT id, metadata_json FROM works ORDER BY last_opened_at DESC, id")
        .and_then(|mut st| st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .map_err(|e| e.to_string())?;
    for (id, json) in obras {
        let meta: Value = serde_json::from_str(&json).map_err(|e| format!("obra {id}: {e}"))?;
        if !precisa(&meta, &ui) {
            continue;
        }
        let mostrada = localizar(meta.clone(), &ui).map_err(|f| f.0)?;
        let lingua = texto(&mostrada, "descriptionLanguage");
        let pedacos = if combina(lingua, queria) {
            Vec::new()
        } else {
            partes(texto(&mostrada, "description"))
        };
        let mut textos = pedacos.clone();
        if queria != "en" {
            textos.extend(generos(&meta));
        }
        let traducoes = if textos.is_empty() {
            Vec::new()
        } else {
            let origem = if lingua.is_empty() { "auto" } else { lingua };
            tradutor
                .traduzir(&textos, origem, queria, None, cancelar)
                .map_err(|e| e.to_string())?
                .traducoes
        };
        // Relê a obra: a lista de capítulos pode ter sido salva enquanto o modelo respondia.
        let atual: Option<String> = c
            .query_row("SELECT metadata_json FROM works WHERE id=?", [id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(atual) = atual else {
            return Ok(true);
        };
        let mut nova: Value =
            serde_json::from_str(&atual).map_err(|e| format!("obra {id}: {e}"))?;
        let n = pedacos.len().min(traducoes.len());
        let mut local = nova
            .get("localized")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_else(Map::new);
        local.insert(
            queria.into(),
            json!({ "description": traducoes[..n].join("\n\n"), "genres": traducoes[n..] }),
        );
        if let Some(m) = nova.as_object_mut() {
            m.insert("localized".into(), Value::Object(local));
        }
        c.execute(
            "UPDATE works SET metadata_json=? WHERE id=?",
            rusqlite::params![stringify(&nova), id],
        )
        .map_err(|e| e.to_string())?;
        return Ok(true);
    }
    Ok(false)
}

#[cfg(test)]
mod testes {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::fila::teste::{Falso, biblioteca, ligar_visao, obra};

    fn rodar(meta: &str) -> (Result<bool, String>, usize, Value, Result<bool, String>) {
        let (dir, c) = biblioteca();
        ligar_visao(&c);
        let id = obra(&c, meta);
        let falso = Arc::new(Falso::default());
        let tradutor = Tradutor::novo(&dir, falso.clone());
        let r = localizar_proxima_obra(&c, &tradutor, &Cancelar::novo());
        let feitas = falso.feitas.load(Ordering::SeqCst);
        let depois = localizar_proxima_obra(&c, &tradutor, &Cancelar::novo());
        let salva: String = c
            .query_row("SELECT metadata_json FROM works WHERE id=?", [id], |r| {
                r.get(0)
            })
            .unwrap();
        (r, feitas, serde_json::from_str(&salva).unwrap(), depois)
    }

    #[test]
    fn sinopse_ja_traduzida_fica() {
        let meta = r#"{"description":"A hero.","descriptionLanguage":"en","genres":["Action"],"localized":{"pt-br":{"description":"Um herói.","genres":["Ação"]}}}"#;
        let (r, feitas, salva, _) = rodar(meta);
        assert_eq!((r, feitas), (Ok(false), 0));
        assert_eq!(salva, serde_json::from_str::<Value>(meta).unwrap());
    }

    #[test]
    fn traduz_sinopse_e_generos_uma_vez() {
        let (r, feitas, salva, depois) = rodar(
            r#"{"description":"A hero rises.\n\n Again. ","descriptionLanguage":"en","genres":["Action"]}"#,
        );
        assert_eq!((r, feitas, depois), (Ok(true), 1, Ok(false)));
        assert_eq!(
            salva["localized"],
            json!({ "pt-br": { "description": "T:A hero rises.\n\nT:Again.", "genres": ["T:Action"] } })
        );
        assert_eq!(salva["description"], "A hero rises.\n\n Again. ");
    }

    #[test]
    fn cadencia() {
        assert_eq!(espera_da_sinopse(&Ok(true)), Duration::ZERO);
        assert_eq!(espera_da_sinopse(&Ok(false)), Duration::from_secs(60));
        assert_eq!(
            espera_da_sinopse(&Err("x".into())),
            Duration::from_secs(600)
        );
    }
}
