//! Sincronizar uma obra: `synchronize` (§5.2), `syncChapters` (§5.3) e `dropWrongSource`
//! (§5.4). Parte F.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;

use super::descoberta::{self, Fontes, Rede};
use super::{Cancelar, Capitulo, ErroFonte, Ordem, fantasmas, registro};
use crate::banco::{agora_ms, iso};
use crate::biblioteca::{numero, numero_js, verdade};

/// A linha de `works` que a sincronização e a descoberta usam.
#[derive(Clone, Debug, Default)]
pub struct LinhaObra {
    pub id: i64,
    pub user_id: i64,
    pub source: String,
    pub source_id: String,
    pub title: String,
    pub metadata_json: String,
    pub target_language: Option<String>,
    /// Lido quando a tarefa começou (`syncFailed` usa este valor).
    pub sync_attempts: i64,
}

/// `SELECT * FROM works WHERE id=?`.
pub fn ler_obra(c: &Connection, id: i64) -> rusqlite::Result<Option<LinhaObra>> {
    c.query_row("SELECT * FROM works WHERE id=?", [id], |r| {
        Ok(LinhaObra {
            id: r.get("id")?,
            user_id: r.get("user_id")?,
            source: r.get("source")?,
            source_id: r.get("source_id")?,
            title: r.get("title")?,
            metadata_json: r.get("metadata_json")?,
            target_language: r.get("target_language")?,
            sync_attempts: r.get("sync_attempts")?,
        })
    })
    .optional()
}

/// O guarda do banco, mesmo depois de um pânico em outra thread.
pub(crate) fn travar(banco: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    banco.lock().unwrap_or_else(|e| e.into_inner())
}

/// `INSERT INTO work_source_checks ... ON CONFLICT DO UPDATE` (o `record` da descoberta).
pub(crate) fn registrar(
    c: &Connection,
    obra: i64,
    kind: &str,
    url: &str,
    status: &str,
    mensagem: &str,
) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO work_source_checks VALUES(?,?,?,?,?,?) ON CONFLICT(work_id,kind,url) DO UPDATE SET status=excluded.status,message=excluded.message,checked_at=excluded.checked_at",
        params![obra, kind, url, status, mensagem, iso(agora_ms())],
    )?;
    Ok(())
}

/// A mensagem de `synchronize` para um erro que não é da fonte (o banco, na prática).
pub(crate) const GENERICA: &str = "Não foi possível atualizar a lista de capítulos.";

/// `WorkAutomation.synchronize`: grava o estágio, os metadados, os capítulos ou o erro. Não
/// segura o banco durante a rede.
pub fn sincronizar(banco: &Mutex<Connection>, dados: &Path, obra: &LinhaObra, cancelar: &Cancelar) {
    sincronizar_com(&Rede, banco, dados, obra, cancelar);
}

/// `sincronizar` com as fontes dadas (os testes e o exemplo trocam a rede).
pub fn sincronizar_com(
    fontes: &dyn Fontes,
    banco: &Mutex<Connection>,
    dados: &Path,
    obra: &LinhaObra,
    cancelar: &Cancelar,
) {
    // Na ponte uma falha do banco aqui escapa da tarefa; aqui só não há a quem avisar.
    let _ = travar(banco).execute(
        "UPDATE works SET stage=?,message=?,updated_at=? WHERE id=?",
        params!["discovering", "", iso(agora_ms()), obra.id],
    );
    if metadados(fontes, banco, obra, cancelar).is_err() && cancelar.cancelado() {
        return;
    }
    let resultado =
        descoberta::descobrir_com(fontes, banco, dados, obra, cancelar).and_then(|caps| {
            gravar_capitulos(&mut travar(banco), obra.id, &caps)
                .map_err(|_| ErroFonte::novo(GENERICA))
        });
    if let Err(erro) = resultado {
        if cancelar.cancelado() {
            return;
        }
        let _ = falhou(&travar(banco), obra, &erro.mensagem, erro.retentavel);
    }
}

/// A ficha nova, guardada no cache e na obra, e a conferência dos links de publicação. Qualquer
/// erro só interrompe este passo.
fn metadados(
    fontes: &dyn Fontes,
    banco: &Mutex<Connection>,
    obra: &LinhaObra,
    cancelar: &Cancelar,
) -> Result<(), ()> {
    let mut ficha = fontes
        .metadados(&obra.source_id, cancelar)
        .map_err(|_| ())?;
    {
        let c = travar(banco);
        fontes.guardar(&c, &ficha).map_err(|_| ())?;
        // Mantém a sinopse já traduzida enquanto o texto da fonte não mudar.
        let anterior: Value = match c
            .query_row(
                "SELECT metadata_json FROM works WHERE id=?",
                [obra.id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|_| ())?
        {
            Some(t) => serde_json::from_str(&t).map_err(|_| ())?,
            None => Value::Object(Default::default()),
        };
        let traduzida = anterior.get("localized").filter(|v| verdade(v));
        if let (Some(t), Some(m)) = (traduzida, ficha.as_object_mut())
            && anterior.get("description") == m.get("description")
        {
            m.insert("localized".into(), t.clone());
        }
        c.execute(
            "UPDATE works SET metadata_json=? WHERE id=?",
            params![ficha.to_string(), obra.id],
        )
        .map_err(|_| ())?;
    }
    let links = fontes.publicacoes(&ficha, cancelar).map_err(|_| ())?;
    let c = travar(banco);
    for link in links {
        let texto = |k: &str| match link.get(k) {
            Some(Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
            None => String::new(),
        };
        registrar(
            &c,
            obra.id,
            &texto("kind"),
            &texto("url"),
            &texto("status"),
            &texto("message"),
        )
        .map_err(|_| ())?;
    }
    Ok(())
}

/// `syncFailed(work, message, retryable)`: tenta de novo em 1 e 2 minutos, até a terceira vez.
fn falhou(
    c: &Connection,
    obra: &LinhaObra,
    mensagem: &str,
    retentavel: bool,
) -> rusqlite::Result<()> {
    let de_novo = retentavel && obra.sync_attempts < 2;
    c.execute(
        "UPDATE works SET stage='error',message=?,sync_requested=?,sync_attempts=sync_attempts+1,sync_retry_after=? WHERE id=?",
        params![
            mensagem,
            i64::from(de_novo),
            agora_ms() + 60000 * (obra.sync_attempts + 1),
            obra.id
        ],
    )?;
    Ok(())
}

/// Os capítulos como `detail` os mostra, por `(chave, sourceId)`: a ponte mescla esses objetos e
/// grava a versão deles com todos os campos da tela.
fn detalhados(c: &Connection, obra: i64) -> rusqlite::Result<HashMap<(String, String), Value>> {
    let Some(usuario) = c
        .query_row("SELECT user_id FROM works WHERE id=?", [obra], |r| {
            r.get::<_, i64>(0)
        })
        .optional()?
    else {
        return Ok(HashMap::new());
    };
    Ok(descoberta::capitulos_do_detalhe(c, obra, usuario)?
        .into_iter()
        .map(|c| {
            let texto = |k: &str| c[k].as_str().unwrap_or_default().to_string();
            ((texto("key"), texto("sourceId")), c)
        })
        .collect())
}

/// `syncChapters(workId, chapters)` (uma transação): quantos capítulos novos.
pub fn gravar_capitulos(
    c: &mut Connection,
    obra: i64,
    capitulos: &[Capitulo],
) -> rusqlite::Result<usize> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existentes = detalhados(&tx, obra)?;
    let escolha: Vec<Value> = tx
        .query_row("SELECT chapter_choice FROM works WHERE id=?", [obra], |r| {
            r.get::<_, Option<String>>(0)
        })
        .optional()?
        .flatten()
        .filter(|t| !t.is_empty())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    let inicio: Option<f64> = tx
        .query_row("SELECT start_number FROM works WHERE id=?", [obra], |r| {
            r.get(0)
        })
        .optional()?
        .flatten();
    let escolhido = |cap: &Capitulo| {
        escolha.is_empty()
            || escolha.iter().any(|item| {
                item.get("key").and_then(Value::as_str) == Some(cap.key.as_str())
                    || matches!(item.get("number"), Some(Value::String(n)) if cap.number.as_deref() == Some(n.as_str()))
            })
    };
    let mut novos = 0;
    {
        let mut inserir = tx.prepare(
            "INSERT OR IGNORE INTO work_chapters(work_id,chapter_key,source_id,title,number,volume,language,position,page_count,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)",
        )?;
        let mut versao = tx.prepare(
            "INSERT INTO work_source_versions VALUES(?,?,?,?) ON CONFLICT(work_id,chapter_key,source_id) DO UPDATE SET metadata_json=excluded.metadata_json",
        )?;
        let mut reordenar =
            tx.prepare("UPDATE work_chapters SET position=? WHERE work_id=? AND chapter_key=?")?;
        for cap in capitulos {
            let agora = iso(agora_ms());
            let inserido = inserir.execute(params![
                obra,
                cap.key,
                cap.source_id,
                cap.title,
                cap.number,
                cap.volume,
                cap.language,
                cap.position,
                cap.page_count,
                agora,
                agora
            ])?;
            if inserido > 0 && !escolhido(cap) {
                tx.execute(
                    "UPDATE work_chapters SET state='skipped' WHERE work_id=? AND chapter_key=?",
                    params![obra, cap.key],
                )?;
            }
            // Capítulos antes de onde a pessoa parou já foram lidos fora do KOMA.
            if let (true, Some(inicio), Some(n)) = (inserido > 0, inicio, cap.number.as_deref())
                && numero_js(n) < inicio
            {
                tx.execute(
                    "UPDATE work_chapters SET read_done=1 WHERE work_id=? AND chapter_key=?",
                    params![obra, cap.key],
                )?;
            }
            novos += inserido;
            reordenar.execute(params![cap.position, obra, cap.key])?;
            for candidato in std::iter::once(cap).chain(cap.alternatives.iter().flatten()) {
                let chave = (candidato.key.clone(), candidato.source_id.clone());
                let dados = match existentes.get(&chave) {
                    Some(detalhe) => {
                        let mut d = detalhe.clone();
                        d["position"] = numero(candidato.position);
                        d
                    }
                    None => candidato.json_do_banco(),
                };
                versao.execute(params![
                    obra,
                    cap.key,
                    candidato.source_id,
                    dados.to_string()
                ])?;
            }
        }
    }
    if !escolha.is_empty() && !capitulos.is_empty() {
        tx.execute("UPDATE works SET chapter_choice=NULL WHERE id=?", [obra])?;
    }
    fantasmas::marcar(&tx, obra)?;
    // Capítulo esperando a fonte voltar e que ganhou outra versão nesta busca: tenta já.
    tx.execute(
        "UPDATE work_chapters SET retry_after=0 WHERE work_id=? AND state='queued' AND retry_after>?
        AND EXISTS(SELECT 1 FROM work_source_versions v WHERE v.work_id=work_chapters.work_id AND v.chapter_key=work_chapters.chapter_key AND v.source_id<>work_chapters.source_id
          AND v.source_id NOT IN (SELECT source_id FROM work_chapter_attempts WHERE chapter_id=work_chapters.id))",
        params![obra, agora_ms()],
    )?;
    let mensagem = if capitulos.is_empty() {
        "A fonte não disponibiliza páginas para esta obra neste momento."
    } else {
        ""
    };
    let agora = iso(agora_ms());
    tx.execute(
        "UPDATE works SET sync_requested=0,sync_attempts=0,sync_retry_after=0,last_synced_at=?,stage=CASE WHEN EXISTS(SELECT 1 FROM work_chapters WHERE work_id=? AND state NOT IN ('ready','partial','error','skipped')) THEN 'queued' WHEN EXISTS(SELECT 1 FROM work_chapters WHERE work_id=? AND state IN ('partial','error')) THEN 'partial' ELSE 'ready' END,message=?,updated_at=? WHERE id=?",
        params![agora, obra, obra, mensagem, agora, obra],
    )?;
    tx.commit()?;
    Ok(novos)
}

/// Só o que `versionRank` olha: a fonte e o idioma.
fn para_rank(source_id: &str, language: &str) -> Capitulo {
    Capitulo {
        source_id: source_id.to_string(),
        key: String::new(),
        title: String::new(),
        number: None,
        volume: None,
        alternatives: None,
        language: language.to_string(),
        position: 0.0,
        page_count: 0,
        ordem: Ordem::Padrao,
    }
}

/// `dropWrongSource(workId, url, ids)` (uma transação): as seções cujas pastas o chamador apaga
/// depois.
pub fn tirar_fonte_errada(
    c: &mut Connection,
    obra: i64,
    url: &str,
    ids: &[String],
) -> rusqlite::Result<Vec<i64>> {
    let conjunto: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let versoes: Vec<(String, String, String)> = tx
        .prepare(
            "SELECT chapter_key,source_id,metadata_json FROM work_source_versions WHERE work_id=?",
        )?
        .query_map([obra], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let linhas: Vec<(i64, String, String, Option<i64>)> = tx
        .prepare("SELECT id,chapter_key,source_id,section_id FROM work_chapters WHERE work_id=?")?
        .query_map([obra], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut secoes: Vec<i64> = Vec::new();
    let mut juntar = |s: i64| {
        if !secoes.contains(&s) {
            secoes.push(s);
        }
    };
    for (id, chave, fonte, secao) in linhas {
        if !conjunto.contains(fonte.as_str()) {
            continue;
        }
        if let Some(s) = secao {
            juntar(s);
        }
        let tentativas: Vec<i64> = tx
            .prepare("SELECT section_id FROM work_chapter_attempts WHERE chapter_id=? AND section_id IS NOT NULL")?
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        tentativas.into_iter().for_each(&mut juntar);
        for tabela in ["work_pages", "work_chapter_attempts", "work_chapter_cloud"] {
            tx.execute(&format!("DELETE FROM {tabela} WHERE chapter_id=?"), [id])?;
        }
        let mut outras: Vec<(i64, &str, Value)> = versoes
            .iter()
            .filter(|(k, s, _)| *k == chave && !conjunto.contains(s.as_str()))
            .map(|(_, s, m)| {
                let v: Value = serde_json::from_str(m).unwrap_or(Value::Null);
                let lingua = v["language"].as_str().unwrap_or_default();
                (
                    registro::rank_da_versao(&para_rank(s, lingua), "pt-br"),
                    s.as_str(),
                    v,
                )
            })
            .collect();
        // Estável, como o `sort` da ponte.
        outras.sort_by_key(|o| o.0);
        let Some((_, fonte_nova, v)) = outras.first() else {
            tx.execute("DELETE FROM work_chapters WHERE id=?", [id])?;
            continue;
        };
        let titulo = match &v["title"] {
            Value::String(s) => s.clone(),
            x if verdade(x) => x.to_string(),
            _ => String::new(),
        };
        let lingua = match &v["language"] {
            Value::String(s) if !s.is_empty() => s.clone(),
            _ => "en".to_string(),
        };
        let paginas = v["pageCount"].as_i64().unwrap_or(0);
        tx.execute(
            "UPDATE work_chapters SET source_id=?,title=?,language=?,page_count=?,section_id=NULL,state=CASE WHEN state='skipped' THEN 'skipped' ELSE 'queued' END,message='',attempts=0,retry_after=0,version_attempts=0,updated_at=? WHERE id=?",
            params![fonte_nova, titulo, lingua, paginas, iso(agora_ms()), id],
        )?;
    }
    let mut vistos = HashSet::new();
    let unicos: Vec<&str> = ids
        .iter()
        .map(String::as_str)
        .filter(|s| vistos.insert(*s))
        .collect();
    for pedaco in unicos.chunks(500) {
        let marcas = vec!["?"; pedaco.len()].join(",");
        let mut valores: Vec<&dyn rusqlite::ToSql> = vec![&obra];
        valores.extend(pedaco.iter().map(|s| s as &dyn rusqlite::ToSql));
        tx.execute(
            &format!(
                "DELETE FROM work_source_versions WHERE work_id=? AND source_id IN ({marcas})"
            ),
            valores.as_slice(),
        )?;
    }
    tx.execute(
        "DELETE FROM work_catalog_sources WHERE work_id=? AND url=?",
        params![obra, url],
    )?;
    for s in &secoes {
        tx.execute(
            "DELETE FROM section_image_ocr_items WHERE section_image_id IN (SELECT id FROM section_images WHERE section_id=?)",
            [s],
        )?;
        tx.execute("DELETE FROM section_images WHERE section_id=?", [s])?;
        tx.execute("DELETE FROM sections WHERE id=?", [s])?;
    }
    tx.execute(
        "UPDATE works SET updated_at=? WHERE id=?",
        params![iso(agora_ms()), obra],
    )?;
    tx.commit()?;
    Ok(secoes)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::descoberta::falsas::*;
    use super::*;
    use crate::banco::teste::banco;

    fn obra_de(c: &Connection, campos: &str) -> (String, i64, i64, i64, String) {
        c.query_row(&format!("SELECT {campos} FROM works WHERE id=1"), [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .unwrap()
    }

    #[test]
    fn grava_capitulos_e_metadados() {
        let c = banco();
        let linha = obra(
            &c,
            &json!({"title": "Obra", "description": "a", "localized": {"description": "b"}}),
        );
        let banco = Mutex::new(c);
        let fontes = Falsas {
            ficha: json!({"title": "Obra Nova", "description": "a"}),
            catalogo: Ok(vec![cap("uuid-1", "1"), cap("uuid-2", "2")]),
            agregadores: Vec::new(),
        };
        sincronizar_com(&fontes, &banco, Path::new("/x"), &linha, &Cancelar::novo());
        let c = banco.lock().unwrap();
        let (estagio, pedido, tentativas, depois, msg) = obra_de(
            &c,
            "stage,sync_requested,sync_attempts,sync_retry_after,message",
        );
        assert_eq!(
            (estagio.as_str(), pedido, tentativas, depois, msg.as_str()),
            ("queued", 0, 0, 0, "")
        );
        let ficha: String = c
            .query_row("SELECT metadata_json FROM works", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            ficha, r#"{"title":"Obra Nova","description":"a","localized":{"description":"b"}}"#,
            "a sinopse traduzida fica enquanto o texto não muda"
        );
        let linhas: Vec<(String, String, f64)> = c
            .prepare("SELECT chapter_key,source_id,position FROM work_chapters ORDER BY position")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            linhas,
            [
                ("chapter:1".into(), "uuid-1".into(), 0.0),
                ("chapter:2".into(), "uuid-2".into(), 1.0)
            ],
            "a mescla numera as posições"
        );
        let versao: String = c
            .query_row(
                "SELECT metadata_json FROM work_source_versions WHERE source_id='uuid-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let mut esperado = cap("uuid-1", "1");
        esperado.position = 0.0;
        assert_eq!(versao, esperado.json_do_banco().to_string());
    }

    #[test]
    fn capitulo_existente_guarda_a_forma_do_detalhe() {
        let mut c = banco();
        obra(&c, &json!({"title": "Obra"}));
        assert_eq!(
            gravar_capitulos(&mut c, 1, &[cap("uuid-1", "1")]).unwrap(),
            1
        );
        let mut de_novo = cap("uuid-1", "1");
        de_novo.position = 4.0;
        assert_eq!(gravar_capitulos(&mut c, 1, &[de_novo]).unwrap(), 0);
        let versao: String = c
            .query_row("SELECT metadata_json FROM work_source_versions", [], |r| {
                r.get(0)
            })
            .unwrap();
        let v: Value = serde_json::from_str(&versao).unwrap();
        let chaves: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(&chaves[..4], ["id", "key", "sourceId", "title"]);
        assert!(
            chaves.contains(&"state") && chaves.contains(&"retryAt"),
            "{chaves:?}"
        );
        assert_eq!(v["position"], json!(4));
        let posicao: f64 = c
            .query_row("SELECT position FROM work_chapters", [], |r| r.get(0))
            .unwrap();
        assert_eq!(posicao, 4.0);
    }

    #[test]
    fn lista_vazia_avisa_que_a_fonte_nao_tem_paginas() {
        let mut c = banco();
        obra(&c, &json!({"title": "Obra"}));
        gravar_capitulos(&mut c, 1, &[]).unwrap();
        let (estagio, _, _, _, msg) = obra_de(&c, "stage,0,0,0,message");
        assert_eq!(estagio, "ready");
        assert_eq!(
            msg,
            "A fonte não disponibiliza páginas para esta obra neste momento."
        );
    }

    #[test]
    fn falha_agenda_nova_tentativa() {
        let c = banco();
        let mut linha = obra(&c, &json!({"title": "Obra"}));
        let banco = Mutex::new(c);
        let mut fontes = Falsas {
            ficha: json!({"title": "Obra"}),
            catalogo: Err(ErroFonte::retentavel("Fora do ar.")),
            agregadores: Vec::new(),
        };
        let rodar = |fontes: &Falsas, linha: &LinhaObra| {
            let antes = agora_ms();
            sincronizar_com(fontes, &banco, Path::new("/x"), linha, &Cancelar::novo());
            let (estagio, pedido, tentativas, depois, msg) = obra_de(
                &banco.lock().unwrap(),
                "stage,sync_requested,sync_attempts,sync_retry_after,message",
            );
            assert_eq!(estagio, "error");
            (pedido, tentativas, depois - antes, msg)
        };
        let (pedido, tentativas, espera, msg) = rodar(&fontes, &linha);
        assert_eq!((pedido, tentativas, msg.as_str()), (1, 1, "Fora do ar."));
        assert!((60_000..61_000).contains(&espera), "{espera}");

        linha.sync_attempts = 2;
        let (pedido, tentativas, espera, _) = rodar(&fontes, &linha);
        assert_eq!((pedido, tentativas), (0, 2), "a terceira falha desiste");
        assert!((180_000..181_000).contains(&espera), "{espera}");

        linha.sync_attempts = 0;
        fontes.catalogo = Err(ErroFonte::novo("A obra não existe mais."));
        let (pedido, _, _, msg) = rodar(&fontes, &linha);
        assert_eq!((pedido, msg.as_str()), (0, "A obra não existe mais."));
    }

    #[test]
    fn pausada_nao_grava_erro() {
        let c = banco();
        let linha = obra(&c, &json!({"title": "Obra"}));
        let banco = Mutex::new(c);
        let fontes = Falsas {
            ficha: json!({"title": "Obra"}),
            catalogo: Err(ErroFonte::pausado()),
            agregadores: Vec::new(),
        };
        let cancelar = Cancelar::novo();
        cancelar.cancelar();
        sincronizar_com(&fontes, &banco, Path::new("/x"), &linha, &cancelar);
        let (estagio, _, tentativas, _, _) =
            obra_de(&banco.lock().unwrap(), "stage,0,sync_attempts,0,message");
        assert_eq!((estagio.as_str(), tentativas), ("discovering", 0));
    }

    #[test]
    fn fonte_errada_troca_versao_e_apaga_secao() {
        let mut c = banco();
        obra(&c, &json!({"title": "Obra"}));
        let errada = "https://falso.example/obra/";
        c.execute_batch(&format!(
            "INSERT INTO sections(id,user_id,name,created_at,updated_at) VALUES (7,1,'s','now','now');
             INSERT INTO section_images(section_id,order_index,original_name,mime,size_bytes,original_path,created_at,updated_at) VALUES (7,0,'a','image/png',1,'a','now','now');
             INSERT INTO work_catalog_sources(work_id,provider,url) VALUES (1,'falso','{errada}');
             INSERT INTO work_chapters(work_id,chapter_key,source_id,title,language,position,page_count,section_id,state,created_at,updated_at) VALUES (1,'chapter:1','{errada}c1/','','en',1,3,7,'ready','now','now');
             INSERT INTO work_chapters(work_id,chapter_key,source_id,title,language,position,page_count,created_at,updated_at) VALUES (1,'chapter:2','{errada}c2/','','en',2,0,'now','now');
             INSERT INTO work_source_versions VALUES (1,'chapter:1','{errada}c1/','{{}}');
             INSERT INTO work_source_versions VALUES (1,'chapter:1','uuid-1','{{\"title\":\"Um\",\"language\":\"pt-br\",\"pageCount\":12}}');
             INSERT INTO work_source_versions VALUES (1,'chapter:2','{errada}c2/','{{}}');"
        ))
        .unwrap();
        let ids = [
            format!("{errada}c1/"),
            format!("{errada}c2/"),
            format!("{errada}c1/"),
        ];
        assert_eq!(tirar_fonte_errada(&mut c, 1, errada, &ids).unwrap(), [7]);
        let linhas: Vec<(String, String, String, i64, Option<i64>, String)> = c
            .prepare(
                "SELECT chapter_key,source_id,title,page_count,section_id,state FROM work_chapters",
            )
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            linhas,
            [(
                "chapter:1".into(),
                "uuid-1".into(),
                "Um".into(),
                12,
                None,
                "queued".into()
            )]
        );
        let contar = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(contar("SELECT COUNT(*) FROM work_source_versions"), 1);
        assert_eq!(contar("SELECT COUNT(*) FROM work_catalog_sources"), 0);
        assert_eq!(contar("SELECT COUNT(*) FROM sections"), 0);
        assert_eq!(contar("SELECT COUNT(*) FROM section_images"), 0);
    }

    #[test]
    fn fantasma_marcado_ao_gravar() {
        let mut c = banco();
        obra(&c, &json!({"title": "Obra"}));
        // Quatro sites com 1 a 10; só um deles tem o 5.5.
        let sites = [
            "https://um.example/o",
            "https://dois.example/o",
            "https://tres.example/o",
            "https://quatro.example/o",
        ];
        let mut caps: Vec<Capitulo> = (1..=10)
            .map(|n| {
                let mut principal = cap(&format!("{}/c{n}", sites[0]), &n.to_string());
                principal.alternatives = Some(
                    sites[1..]
                        .iter()
                        .map(|s| cap(&format!("{s}/c{n}"), &n.to_string()))
                        .collect(),
                );
                principal
            })
            .collect();
        caps.push(cap(&format!("{}/c5.5", sites[3]), "5.5"));
        gravar_capitulos(&mut c, 1, &caps).unwrap();
        let (estado, fantasma): (String, i64) = c
            .query_row(
                "SELECT state,phantom FROM work_chapters WHERE number='5.5'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((estado.as_str(), fantasma), ("skipped", 1));
    }
}
