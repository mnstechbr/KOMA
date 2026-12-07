//! Escritas das rotas: adicionar obra (§5.1), ligar fonte por link (§5.5) e atualizar todas
//! (§5.8 `refreshAll`). Parte E.

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

use super::{ErroFonte, Resultado, catalogo, oficial};
use crate::banco::{agora_ms, iso};

/// O que o `POST /api/local/works` pede além da ficha.
#[derive(Clone, Debug, Default)]
pub struct Pedido {
    /// `chapters`: `(key, number)` escolhidos.
    pub escolha: Vec<(String, Option<String>)>,
    /// `startFrom` já convertido.
    pub inicio: Option<f64>,
    /// `also`: ids válidos de outras fontes da mesma obra.
    pub tambem: Vec<String>,
}

const LIGAR: &str =
    "INSERT OR IGNORE INTO work_catalog_sources(work_id,provider,url) VALUES(?,?,?)";

fn texto<'a>(v: &'a Value, chave: &str) -> Option<&'a str> {
    v.get(chave).and_then(Value::as_str)
}

/// `/^[0-9a-f-]{36}$/`.
fn parece_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-')
}

fn sem_capitulos(c: &Connection, obra: i64) -> rusqlite::Result<bool> {
    Ok(c.query_row(
        "SELECT 1 FROM work_chapters WHERE work_id=? LIMIT 1",
        [obra],
        |_| Ok(()),
    )
    .optional()?
    .is_none())
}

/// `repository.add` (uma transação): o id da obra.
pub fn adicionar(
    c: &mut Connection,
    usuario: i64,
    ficha: &Value,
    pedido: &Pedido,
) -> rusqlite::Result<i64> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    catalogo::guardar(&tx, ficha)?;
    let fonte = texto(ficha, "source");
    let source_id = texto(ficha, "sourceId");
    let propria = if fonte == Some("mangadex") {
        None
    } else {
        catalogo::url_da_obra(source_id.unwrap_or_default())
    };
    if let Some((_, _, url)) = &propria {
        // Obra de site do usuário já ligada a outra obra da biblioteca: é a mesma.
        let existente: Option<i64> = tx
            .query_row(
                "SELECT w.id FROM works w JOIN work_catalog_sources s ON s.work_id=w.id WHERE w.user_id=? AND s.url=?",
                params![usuario, url],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existente {
            tx.commit()?;
            return Ok(id);
        }
    }
    let alvo = crate::configuracoes::idioma(&tx)?["target"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let agora = iso(agora_ms());
    tx.execute(
        "INSERT OR IGNORE INTO works(user_id,source,source_id,title,metadata_json,target_language,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?)",
        params![usuario, fonte, source_id, texto(ficha, "title"), ficha.to_string(), alvo, agora, agora],
    )?;
    let id: i64 = tx.query_row(
        "SELECT id FROM works WHERE user_id=? AND source=? AND source_id=?",
        params![usuario, fonte, source_id],
        |r| r.get(0),
    )?;
    if !pedido.escolha.is_empty() && sem_capitulos(&tx, id)? {
        let escolha: Vec<Value> = pedido
            .escolha
            .iter()
            .map(|(key, number)| json!({ "key": key, "number": number }))
            .collect();
        tx.execute(
            "UPDATE works SET chapter_choice=? WHERE id=?",
            params![Value::Array(escolha).to_string(), id],
        )?;
    }
    if let Some(inicio) = pedido.inicio.filter(|n| n.is_finite())
        && sem_capitulos(&tx, id)?
    {
        tx.execute(
            "UPDATE works SET start_number=? WHERE id=?",
            params![inicio, id],
        )?;
    }
    if let Some((_, provedor, url)) = &propria {
        tx.execute(LIGAR, params![id, provedor, url])?;
    }
    // A mesma obra em outras fontes, vinda do cartão da busca.
    for outro in &pedido.tambem {
        if let Some((_, provedor, url)) = catalogo::url_da_obra(outro) {
            tx.execute(LIGAR, params![id, provedor, url])?;
        } else if parece_uuid(outro) && fonte != Some("mangadex") {
            tx.execute(
                LIGAR,
                params![
                    id,
                    "mangadex",
                    format!("https://mangadex.org/title/{outro}")
                ],
            )?;
        }
    }
    tx.commit()?;
    Ok(id)
}

/// `bindSource`: `Ok(false)` se a obra não é do usuário; erro com a mensagem da ponte.
pub fn ligar_fonte(c: &mut Connection, obra: i64, usuario: i64, url: &str) -> Resultado<bool> {
    let invalido = |_| ErroFonte::novo("Link de fonte inválido.");
    let dela = c
        .query_row(
            "SELECT 1 FROM works WHERE id=? AND user_id=?",
            [obra, usuario],
            |_| Ok(()),
        )
        .optional()
        .map_err(invalido)?
        .is_some();
    if !dela {
        return Ok(false);
    }
    let (provedor, url) = oficial::identificar(url)?;
    let mut gravar = || -> rusqlite::Result<()> {
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(LIGAR, params![obra, provedor, url])?;
        // Escolhido pela pessoa: a conferência automática de identidade não o desfaz.
        tx.execute(
            "INSERT INTO work_source_checks VALUES(?,'identity',?,'same','Escolhido pela pessoa.',?) ON CONFLICT(work_id,kind,url) DO NOTHING",
            params![obra, url, iso(agora_ms())],
        )?;
        tx.execute(
            "UPDATE works SET sync_requested=1,sync_attempts=0,sync_retry_after=0 WHERE id=?",
            [obra],
        )?;
        tx.commit()
    };
    gravar().map_err(invalido)?;
    Ok(true)
}

/// `refreshAll(userId)`: quantas obras.
pub fn atualizar_todas(c: &mut Connection, usuario: i64) -> rusqlite::Result<i64> {
    let ids: Vec<i64> = c
        .prepare("SELECT id FROM works WHERE user_id=?")?
        .query_map([usuario], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for id in &ids {
        tx.execute(
            "UPDATE works SET sync_requested=1,sync_attempts=0,sync_retry_after=0,updated_at=? WHERE id=?",
            params![iso(agora_ms()), id],
        )?;
        tx.execute(
            "UPDATE work_chapters SET state='queued',retry_after=0,attempts=0,version_attempts=0 WHERE work_id=? AND state IN ('error','partial')",
            [id],
        )?;
        tx.execute(
            "UPDATE work_pages SET state=CASE WHEN ocr_json IS NULL THEN 'ocr' ELSE 'translation' END,recovery_attempted=0 WHERE chapter_id IN (SELECT id FROM work_chapters WHERE work_id=?) AND state='review'",
            [id],
        )?;
    }
    tx.commit()?;
    Ok(ids.len() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste;

    const UUID: &str = "a1c7c817-4e59-43b7-9365-09675a149a6f";
    const OUTRO: &str = "b1c7c817-4e59-43b7-9365-09675a149a6f";

    fn banco() -> Connection {
        let c = teste::banco();
        c.execute_batch(
            "INSERT INTO users(id,name,email,password_hash,role,created_at,updated_at) VALUES (1,'a','a@x','h',4,'t','t');
             INSERT INTO users(id,name,email,password_hash,role,created_at,updated_at) VALUES (2,'b','b@x','h',4,'t','t');",
        )
        .unwrap();
        c
    }

    #[track_caller]
    fn um(c: &Connection, sql: &str) -> Value {
        c.query_row(sql, [], |r| {
            Ok(match r.get_ref(0)? {
                rusqlite::types::ValueRef::Null => Value::Null,
                rusqlite::types::ValueRef::Integer(i) => json!(i),
                rusqlite::types::ValueRef::Real(f) => json!(f),
                rusqlite::types::ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                rusqlite::types::ValueRef::Blob(_) => Value::Null,
            })
        })
        .unwrap()
    }

    #[test]
    fn adicionar_guarda_escolha_inicio_e_outras_fontes() {
        let mut c = banco();
        let ficha = json!({ "source": "mangadex", "sourceName": "MangaDex", "sourceId": UUID, "title": "Obra" });
        let pedido = Pedido {
            escolha: vec![("c1".into(), Some("1".into())), ("c2".into(), None)],
            inicio: Some(2.5),
            tambem: vec![OUTRO.into(), "site-x:obra".into()],
        };
        let id = adicionar(&mut c, 1, &ficha, &pedido).unwrap();
        assert_eq!(
            adicionar(&mut c, 1, &ficha, &Pedido::default()).unwrap(),
            id
        );
        assert_eq!(
            um(&c, "SELECT chapter_choice FROM works"),
            json!(r#"[{"key":"c1","number":"1"},{"key":"c2","number":null}]"#)
        );
        assert_eq!(um(&c, "SELECT start_number FROM works"), json!(2.5));
        assert_eq!(um(&c, "SELECT target_language FROM works"), json!("pt-br"));
        assert_eq!(
            um(&c, "SELECT metadata_json FROM works"),
            json!(ficha.to_string())
        );
        assert_eq!(um(&c, "SELECT count(*) FROM catalog_cache"), json!(1));
        // Obra do MangaDex: o outro uuid não vira fonte; o site que não existe também não.
        assert_eq!(
            um(&c, "SELECT count(*) FROM work_catalog_sources"),
            json!(0)
        );

        let site = json!({ "source": "site-x", "sourceId": "site-x:obra", "title": "Do site" });
        let pedido = Pedido {
            tambem: vec![OUTRO.into(), "B1C7C817-4E59-43B7-9365-09675A149A6F".into()],
            ..Pedido::default()
        };
        let novo = adicionar(&mut c, 1, &site, &pedido).unwrap();
        assert_ne!(novo, id);
        assert_eq!(
            um(
                &c,
                "SELECT provider || ' ' || url FROM work_catalog_sources"
            ),
            json!(format!("mangadex https://mangadex.org/title/{OUTRO}"))
        );
        assert_eq!(
            um(&c, "SELECT chapter_choice FROM works WHERE source='site-x'"),
            Value::Null
        );
    }

    #[test]
    fn ligar_fonte_so_na_obra_da_pessoa() {
        let mut c = banco();
        let ficha = json!({ "source": "mangadex", "sourceId": UUID, "title": "Obra" });
        let id = adicionar(&mut c, 1, &ficha, &Pedido::default()).unwrap();
        assert_eq!(
            ligar_fonte(&mut c, id, 2, "https://mangadex.org/title/x"),
            Ok(false)
        );
        assert_eq!(ligar_fonte(&mut c, 999, 1, "qualquer"), Ok(false));
        assert!(ligar_fonte(&mut c, id, 1, "nada").is_err());
        assert_eq!(um(&c, "SELECT count(*) FROM work_source_checks"), json!(0));
    }

    #[test]
    fn atualizar_todas_volta_erros_para_a_fila() {
        let mut c = banco();
        for (n, u) in [(UUID, 1), (OUTRO, 1)] {
            let ficha = json!({ "source": "mangadex", "sourceId": n, "title": "Obra" });
            adicionar(&mut c, u, &ficha, &Pedido::default()).unwrap();
        }
        c.execute_batch(
            "INSERT INTO works(user_id,source,source_id,title,metadata_json,created_at,updated_at) VALUES (2,'mangadex','z','Z','{}','t','t');
             UPDATE works SET sync_requested=0;
             INSERT INTO work_chapters(id,work_id,chapter_key,source_id,title,language,position,page_count,state,attempts,created_at,updated_at) VALUES (1,1,'k','s','T','en',1,2,'error',3,'t','t');
             INSERT INTO work_pages(chapter_id,page_index,source_file,state,ocr_json) VALUES (1,0,'a','review',NULL);
             INSERT INTO work_pages(chapter_id,page_index,source_file,state,ocr_json) VALUES (1,1,'b','review','[]');",
        )
        .unwrap();
        assert_eq!(atualizar_todas(&mut c, 1).unwrap(), 2);
        assert_eq!(um(&c, "SELECT sum(sync_requested) FROM works"), json!(2));
        assert_eq!(
            um(&c, "SELECT state || attempts FROM work_chapters"),
            json!("queued0")
        );
        assert_eq!(
            um(
                &c,
                "SELECT group_concat(state) FROM work_pages ORDER BY page_index"
            ),
            json!("ocr,translation")
        );
    }
}
