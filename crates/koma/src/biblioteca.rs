//! Biblioteca, obras, capítulos e marcas de leitura, com as mesmas regras da versão anterior do KOMA
//! (`works/repository.ts`, `sections.repository.ts`, `library-preferences.ts`, `read-progress`).
//! As respostas saem com a mesma ordem de chaves e os mesmos números que o JavaScript produz.

use std::path::Path;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, named_params, params};
use serde_json::{Map, Value, json};

use crate::banco::{agora_ms, iso};
use crate::kv;

/// Qualquer falha inesperada (banco, JSON salvo quebrado): quem chama devolve o pedido à ponte.
#[derive(Debug)]
pub struct Falha(pub String);

impl From<rusqlite::Error> for Falha {
    fn from(e: rusqlite::Error) -> Self {
        Falha(e.to_string())
    }
}

impl From<serde_json::Error> for Falha {
    fn from(e: serde_json::Error) -> Self {
        Falha(e.to_string())
    }
}

pub type Res<T> = Result<T, Falha>;

// ---------- O jeito do JavaScript ----------

/// Número como o `JSON.stringify` escreve: `1.0` sai `1`.
pub fn numero(f: f64) -> Value {
    if !f.is_finite() {
        return Value::Null;
    }
    if f.fract() == 0.0 && f.abs() < 9.0e15 {
        return Value::from(f as i64);
    }
    Value::from(f)
}

/// Coluna do SQLite como o better-sqlite3 entrega.
fn coluna(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::from(i),
        ValueRef::Real(f) => numero(f),
        ValueRef::Text(t) => Value::from(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(_) => Value::Null,
    }
}

fn col(r: &Row<'_>, nome: &str) -> rusqlite::Result<Value> {
    Ok(coluna(r.get_ref(nome)?))
}

/// A linha inteira como objeto, na ordem das colunas.
fn objeto(r: &Row<'_>) -> rusqlite::Result<Value> {
    let mut m = Map::new();
    for (i, nome) in r.as_ref().column_names().enumerate() {
        m.insert(nome.to_string(), coluna(r.get_ref(i)?));
    }
    Ok(Value::Object(m))
}

/// Verdade do JavaScript (`Boolean(x)`, `x ? a : b`, `a || b`).
pub fn verdade(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// O valor dentro de um texto `${x}`.
fn em_texto(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        outro => outro.to_string(),
    }
}

/// `encodeURIComponent`.
pub fn codificar(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `numericId` de `works/_shared.ts`: só dígitos, inteiro seguro e maior que zero; senão 0.
pub fn id_numerico(s: &str) -> i64 {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    match s.parse::<f64>() {
        Ok(n) if n > 0.0 && n <= 9_007_199_254_740_991.0 => n as i64,
        _ => 0,
    }
}

/// `Number(texto)` do JavaScript (espaços nas pontas, `0x`, `1e2`, vazio vale 0).
pub fn numero_js(s: &str) -> f64 {
    let t = s.trim();
    if t.is_empty() {
        return 0.0;
    }
    let base = |p: &str, r| {
        t.get(2..)
            .filter(|d| t[..2].eq_ignore_ascii_case(p) && !d.is_empty())
            .and_then(|d| u64::from_str_radix(d, r).ok())
            .map(|n| n as f64)
    };
    if let Some(n) = base("0x", 16)
        .or_else(|| base("0o", 8))
        .or_else(|| base("0b", 2))
    {
        return n;
    }
    match t.trim_start_matches(['+', '-']) {
        "Infinity" => {
            return if t.starts_with('-') {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            };
        }
        _ if !t
            .bytes()
            .all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b)) =>
        {
            return f64::NAN;
        }
        _ => {}
    }
    t.parse().unwrap_or(f64::NAN)
}

// ---------- Idioma e sinopse ----------

/// `getLanguageSettings(db).ui`, lido direto (sem apagar vencidos), como o original.
pub fn idioma(c: &Connection) -> Res<String> {
    let v =
        kv::ler_direto(c, "koma:language:v1")?.and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let ui = v.as_ref().and_then(|v| v.get("ui")).and_then(Value::as_str);
    Ok(match ui {
        Some(u @ ("pt-BR" | "en" | "es")) => u.to_string(),
        _ => "pt-BR".into(),
    })
}

/// `{...m, chave: valor}`: chave que já existe fica no lugar; `None` é `undefined` (some do JSON).
fn pôr(m: &mut Map<String, Value>, chave: &str, valor: Option<Value>) {
    match valor {
        Some(v) => {
            m.insert(chave.to_string(), v);
        }
        None => {
            m.shift_remove(chave);
        }
    }
}

fn mesma_lingua(lingua: &str, queria: &str) -> bool {
    let (l, q) = (lingua.to_lowercase(), queria.to_lowercase());
    l == q || (!q.contains('-') && l.starts_with(&format!("{q}-")))
}

/// `localizeMetadata` (`works/synopsis.ts`): sinopse e gêneros no idioma da interface.
pub fn localizar(meta: Value, ui: &str) -> Res<Value> {
    let Value::Object(mut m) = meta else {
        return Ok(meta);
    };
    let queria = if ui == "pt-BR" { "pt-br" } else { ui };
    let local = m.get("localized").and_then(|l| l.get(queria)).cloned();
    let da_fonte = match m.get("descriptions") {
        Some(Value::Object(d)) => d
            .iter()
            .find(|(l, _)| mesma_lingua(l, queria) || (queria == "pt-br" && *l == "pt"))
            .map(|(l, t)| (l.clone(), t.clone())),
        _ => None,
    };
    if let Some(local) = local.filter(verdade) {
        let descricao = [
            da_fonte.as_ref().map(|f| f.1.clone()),
            local.get("description").cloned(),
        ]
        .into_iter()
        .flatten()
        .find(verdade)
        .or_else(|| m.get("description").cloned());
        let tem_generos = match local.get("genres") {
            None | Some(Value::Null) => {
                return Err(Falha("localized.genres ausente".into()));
            }
            Some(Value::Array(a)) => !a.is_empty(),
            Some(Value::String(s)) => !s.is_empty(),
            _ => false,
        };
        let generos = if tem_generos {
            local.get("genres").cloned()
        } else {
            m.get("genres").cloned()
        };
        pôr(&mut m, "description", descricao);
        pôr(&mut m, "descriptionLanguage", Some(queria.into()));
        pôr(&mut m, "genres", generos);
    } else if let Some((lingua, texto)) = da_fonte {
        pôr(&mut m, "description", Some(texto));
        pôr(&mut m, "descriptionLanguage", Some(lingua.into()));
    }
    Ok(Value::Object(m))
}

// ---------- Obras ----------

const MANUAIS: [&str; 4] = [
    "user_denied",
    "permission_revoked",
    "provider_http_error",
    "unsupported_operation",
];

/// `cooldown()`: a espera da tradução, se ainda vale.
fn espera(c: &Connection) -> Res<Value> {
    Ok(c.query_row(
        "SELECT retry_after AS retryAt,code,message FROM translation_cooldown WHERE id=1 AND retry_after>?",
        [agora_ms()],
        |r| {
            let code = col(r, "code")?;
            let manual = code.as_str().is_some_and(|c| MANUAIS.contains(&c));
            Ok(json!({ "retryAt": col(r, "retryAt")?, "code": code, "message": col(r, "message")?, "manual": manual }))
        },
    )
    .optional()?
    .unwrap_or(Value::Null))
}

const LISTA: &str = "SELECT w.*, COALESCE(SUM(c.state<>'skipped'),0) AS total_chapters, COALESCE(SUM(c.phantom<>1),0) AS cataloged_chapters,
      COALESCE(SUM(c.state='error'),0) AS error_chapters,
      COALESCE(SUM(c.state NOT IN ('ready','partial','error','skipped') AND c.state<>'blocked' AND c.retry_after>@now),0) AS waiting_chapters,
      COALESCE(SUM(c.state NOT IN ('ready','partial','error','skipped') AND (c.state='blocked' OR c.retry_after<=@now)),0) AS active_chapters,
      COALESCE(SUM(c.state IN ('ready','partial')),0) AS ready_chapters, COALESCE(SUM(c.read_done),0) AS read_chapters,
      COALESCE(SUM(c.state IN ('ready','partial') AND c.read_done=0 AND c.position > (SELECT COALESCE(MAX(r.position),-1) FROM work_chapters r WHERE r.work_id=w.id AND r.read_done=1)),0) AS unread_ready,
      COALESCE(SUM(c.page_count),0) AS total_pages,
      (SELECT COUNT(*) FROM work_pages p JOIN work_chapters cp ON cp.id=p.chapter_id WHERE cp.work_id=w.id AND p.state='ready') AS prepared_pages,
      (SELECT COUNT(*) FROM work_pages p JOIN work_chapters cp ON cp.id=p.chapter_id WHERE cp.work_id=w.id AND p.image_id IS NOT NULL) AS downloaded_pages,
      (SELECT COUNT(*) FROM work_chapters cp WHERE cp.work_id=w.id AND cp.page_count>0 AND (SELECT COUNT(*) FROM work_pages p WHERE p.chapter_id=cp.id AND p.image_id IS NOT NULL)=cp.page_count) AS downloaded_chapters,
      (SELECT COUNT(*) FROM work_pages p JOIN work_chapters cp ON cp.id=p.chapter_id WHERE cp.work_id=w.id AND (p.upgrade_pending=1 OR p.render_stale=1)) AS revision_pending
      FROM works w LEFT JOIN work_chapters c ON c.work_id=w.id WHERE w.user_id=@userId GROUP BY w.id ORDER BY COALESCE(w.last_opened_at,w.created_at) DESC,w.id DESC";

const PROXIMO: &str = "SELECT id,number,title FROM work_chapters WHERE work_id=? AND read_done=0 AND state IN ('ready','partial')
      ORDER BY CASE WHEN position > COALESCE((SELECT MAX(position) FROM work_chapters WHERE work_id=? AND read_done=1),-1) THEN 0 ELSE 1 END, position, id LIMIT 1";

/// A primeira página da obra que está no computador; um capítulo guardado só no dispositivo externo
/// ou na nuvem fica por último, porque a página dele não abre até o capítulo voltar.
const CAPA: &str = "SELECT i.id,c.section_id FROM work_chapters c JOIN section_images i ON i.section_id=c.section_id
      LEFT JOIN work_chapter_cloud k ON k.chapter_id=c.id WHERE c.work_id=? ORDER BY COALESCE(k.evicted,0),c.position,i.order_index LIMIT 1";

/// `WorksRepository.list`: as obras do usuário, com contagens, próximo capítulo e capa.
pub fn obras(c: &Connection, usuario: i64) -> Res<Vec<Value>> {
    let mut st = c.prepare(LISTA)?;
    let linhas: Vec<Value> = st
        .query_map(
            named_params! { "@userId": usuario, "@now": agora_ms() },
            objeto,
        )?
        .collect::<Result<_, _>>()?;
    let ui = idioma(c)?;
    let mut proximo = c.prepare(PROXIMO)?;
    let mut capa = c.prepare(CAPA)?;
    let mut out = Vec::with_capacity(linhas.len());
    for w in linhas {
        let id = w["id"].as_i64().unwrap_or(0);
        let texto = w["metadata_json"].as_str().unwrap_or_default();
        let metadata = localizar(serde_json::from_str(texto)?, &ui)?;
        let imagem = capa
            .query_row([id], |r| Ok((col(r, "id")?, col(r, "section_id")?)))
            .optional()?;
        let next = proximo
            .query_row([id, id], objeto)
            .optional()?
            .unwrap_or(Value::Null);
        let pausada = verdade(&w["paused"]);
        let ativos = w["active_chapters"].as_f64().unwrap_or(0.0) > 0.0;
        let alvo = if verdade(&w["target_language"]) {
            w["target_language"].clone()
        } else {
            "pt-br".into()
        };
        let cover = if metadata.get("coverFile").is_some_and(verdade) {
            Value::from(format!(
                "/api/local/catalog/{}/cover",
                em_texto(&w["source_id"])
            ))
        } else if let Some((imagem, secao)) = imagem {
            Value::from(format!(
                "/api/sections/{}/images/{}/original/view",
                em_texto(&secao),
                em_texto(&imagem)
            ))
        } else {
            Value::Null
        };
        out.push(json!({
            "id": w["id"],
            "title": w["title"],
            "sourceId": w["source_id"],
            "metadata": metadata,
            "favorite": verdade(&w["favorite"]),
            "paused": pausada,
            "stage": if pausada { "paused".into() } else { w["stage"].clone() },
            "message": w["message"],
            "syncRequested": verdade(&w["sync_requested"]),
            "lastSyncedAt": w["last_synced_at"],
            "totalChapters": w["total_chapters"],
            "catalogedChapters": w["cataloged_chapters"],
            "errorChapters": w["error_chapters"],
            "waitingChapters": w["waiting_chapters"],
            "activeChapters": w["active_chapters"],
            "readyChapters": w["ready_chapters"],
            "readChapters": w["read_chapters"],
            "totalPages": w["total_pages"],
            "preparedPages": w["prepared_pages"],
            "downloadedPages": w["downloaded_pages"],
            "downloadedChapters": w["downloaded_chapters"],
            "lastOpenedAt": w["last_opened_at"],
            "unreadReady": w["unread_ready"],
            "nextChapter": next,
            "translationWait": if ativos { espera(c)? } else { Value::Null },
            "targetLanguage": alvo,
            "revisionPending": w["revision_pending"],
            "coverUrl": cover,
        }));
    }
    Ok(out)
}

/// `WorksRepository.detail`: `{work, chapters, sources}`, ou `None` se a obra não é do usuário.
pub fn detalhe(c: &Connection, id: i64, usuario: i64) -> Res<Option<Value>> {
    let Some(work) = obras(c, usuario)?
        .into_iter()
        .find(|w| w["id"].as_i64() == Some(id))
    else {
        return Ok(None);
    };
    let agora = agora_ms();
    let mut st = c.prepare(
        "SELECT c.*, (SELECT COUNT(*) FROM work_pages p WHERE p.chapter_id=c.id AND p.state='ready') AS ready_pages FROM work_chapters c WHERE c.work_id=? ORDER BY c.position,c.id",
    )?;
    let chapters: Vec<Value> = st
        .query_map([id], |r| {
            let estado = col(r, "state")?;
            let espera = col(r, "retry_after")?;
            let retry = if estado == "queued" && espera.as_f64().is_some_and(|f| f > agora as f64) {
                espera
            } else {
                Value::Null
            };
            Ok(json!({
                "id": col(r, "id")?,
                "key": col(r, "chapter_key")?,
                "sourceId": col(r, "source_id")?,
                "title": col(r, "title")?,
                "number": col(r, "number")?,
                "volume": col(r, "volume")?,
                "position": col(r, "position")?,
                "language": col(r, "language")?,
                "pageCount": col(r, "page_count")?,
                "state": estado,
                "message": col(r, "message")?,
                "sectionId": col(r, "section_id")?,
                "readyPages": col(r, "ready_pages")?,
                "read": verdade(&col(r, "read_done")?),
                "createdAt": col(r, "created_at")?,
                "phantom": col(r, "phantom")?.as_f64() == Some(1.0),
                "retryAt": retry,
            }))
        })?
        .collect::<Result<_, _>>()?;
    let mut st = c.prepare(
        "SELECT kind,url,status,message,checked_at AS checkedAt FROM work_source_checks WHERE work_id=? AND kind<>'identity' ORDER BY CASE kind WHEN 'original' THEN 0 ELSE 1 END",
    )?;
    let sources: Vec<Value> = st.query_map([id], objeto)?.collect::<Result<_, _>>()?;
    Ok(Some(
        json!({ "work": work, "chapters": chapters, "sources": sources }),
    ))
}

/// As páginas de um capítulo estão só na nuvem ou no disco externo (`ensureChapterLocal` traria).
pub fn guardado_fora(c: &Connection, capitulo: i64) -> Res<bool> {
    Ok(c.query_row(
        "SELECT evicted FROM work_chapter_cloud WHERE chapter_id=?",
        [capitulo],
        |r| Ok(verdade(&coluna(r.get_ref(0)?))),
    )
    .optional()?
    .unwrap_or(false))
}

/// As páginas do leitor (`GET .../chapters/[chapterId]`) para o capítulo já mapeado.
pub fn paginas(c: &Connection, capitulo: &Value) -> Res<Vec<Value>> {
    let secao = em_texto(&capitulo["sectionId"]);
    let mut st = c.prepare("SELECT * FROM work_pages WHERE chapter_id=? ORDER BY page_index")?;
    let linhas: Vec<Value> = st
        .query_map([capitulo["id"].as_i64()], objeto)?
        .collect::<Result<_, _>>()?;
    let mut itens = c.prepare(
        "SELECT det_id, x1,y1,x2,y2,translated_text FROM section_image_ocr_items WHERE section_image_id=? ORDER BY id",
    )?;
    let mut desenho = c.prepare("SELECT translated_path FROM section_images WHERE id=?")?;
    let mut out = Vec::with_capacity(linhas.len());
    for p in linhas {
        let ocr = match &p["ocr_json"] {
            Value::String(s) if !s.is_empty() => s.as_str(),
            _ => "[]",
        };
        let cores: Value = serde_json::from_str(ocr)?;
        let imagem = &p["image_id"];
        let caixas: Vec<Value> = itens
            .query_map([imagem.as_i64()], objeto)?
            .collect::<Result<_, _>>()?;
        let pintada = desenho
            .query_row([imagem.as_i64()], |r| col(r, "translated_path"))
            .optional()?
            .unwrap_or(Value::Null);
        let mut items = Vec::with_capacity(caixas.len());
        for i in caixas {
            let Value::Array(lista) = &cores else {
                return Err(Falha("ocr_json não é lista".into()));
            };
            let mut cor = None;
            for item in lista {
                if item.is_null() {
                    return Err(Falha("cor nula em ocr_json".into()));
                }
                if item.get("det_id").and_then(Value::as_f64).is_some()
                    && item["det_id"].as_f64() == i["det_id"].as_f64()
                {
                    cor = Some(item);
                    break;
                }
            }
            let mut m = Map::new();
            m.insert("id".into(), i["det_id"].clone());
            m.insert("box".into(), json!([i["x1"], i["y1"], i["x2"], i["y2"]]));
            m.insert("text".into(), i["translated_text"].clone());
            for chave in ["background", "foreground"] {
                if let Some(v) = cor.and_then(|c| c.get(chave)) {
                    m.insert(chave.into(), v.clone());
                }
            }
            items.push(Value::Object(m));
        }
        let mensagem = p["message"].as_str().unwrap_or_default();
        let note = if mensagem.starts_with("Página já disponível") || !verdade(&p["message"]) {
            Value::Null
        } else {
            p["message"].clone()
        };
        let traduzida = match pintada.as_str() {
            Some(t) if !t.is_empty() => Value::from(format!(
                "/api/sections/{secao}/images/{}/translated/view?v={}",
                em_texto(imagem),
                codificar(t.rsplit('/').next().unwrap_or_default())
            )),
            _ => Value::Null,
        };
        out.push(json!({
            "id": p["id"],
            "note": note,
            "width": p["width"],
            "height": p["height"],
            "originalUrl": format!("/api/sections/{secao}/images/{}/original/view", em_texto(imagem)),
            "translatedUrl": traduzida,
            "items": items,
        }));
    }
    Ok(out)
}

fn imediata(c: &mut Connection) -> rusqlite::Result<rusqlite::Transaction<'_>> {
    c.transaction_with_behavior(TransactionBehavior::Immediate)
}

fn da_pessoa(c: &Connection, obra: i64, usuario: i64) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT 1 FROM works WHERE id=? AND user_id=?",
        [obra, usuario],
        |_| Ok(()),
    )
    .optional()
    .map(|r| r.is_some())
}

/// `touch`: abrir um capítulo põe a obra no topo de "Continuar lendo".
pub fn tocar(c: &mut Connection, obra: i64, usuario: i64) -> Res<()> {
    let t = imediata(c)?;
    t.execute(
        "UPDATE works SET last_opened_at=? WHERE id=? AND user_id=?",
        params![iso(agora_ms()), obra, usuario],
    )?;
    t.commit()?;
    Ok(())
}

/// `markRead`.
pub fn marcar_lido(c: &mut Connection, obra: i64, capitulo: i64, usuario: i64) -> Res<bool> {
    let t = imediata(c)?;
    if !da_pessoa(&t, obra, usuario)? {
        return Ok(false);
    }
    let mudou = t.execute(
        "UPDATE work_chapters SET read_done=1,updated_at=? WHERE id=? AND work_id=?",
        params![iso(agora_ms()), capitulo, obra],
    )?;
    if mudou > 0 {
        t.execute(
            "UPDATE works SET last_opened_at=? WHERE id=?",
            params![iso(agora_ms()), obra],
        )?;
    }
    t.commit()?;
    Ok(mudou > 0)
}

const REVISAO: &str = "UPDATE work_pages SET state=CASE WHEN ocr_json IS NULL THEN 'ocr' ELSE 'translation' END,recovery_attempted=0 WHERE chapter_id IN (SELECT id FROM work_chapters WHERE work_id=?) AND state='review'";

/// `control`: `refresh`, `pause`, `resume` ou `favorite`. `false` se a obra não é do usuário.
pub fn controlar(
    c: &mut Connection,
    obra: i64,
    usuario: i64,
    acao: &str,
    favorita: bool,
) -> Res<bool> {
    let t = imediata(c)?;
    if !da_pessoa(&t, obra, usuario)? {
        return Ok(false);
    }
    match acao {
        "refresh" => {
            t.execute(
                "UPDATE works SET sync_requested=1,sync_attempts=0,sync_retry_after=0,updated_at=? WHERE id=?",
                params![iso(agora_ms()), obra],
            )?;
            t.execute(
                "UPDATE work_chapters SET state='queued',retry_after=0,attempts=0,version_attempts=0 WHERE work_id=? AND state IN ('error','partial')",
                [obra],
            )?;
            t.execute(REVISAO, [obra])?;
        }
        "pause" => {
            t.execute(
                "UPDATE works SET paused=1,updated_at=? WHERE id=?",
                params![iso(agora_ms()), obra],
            )?;
        }
        "resume" => {
            t.execute(
                "DELETE FROM translation_cooldown WHERE code IN ('user_denied','permission_revoked','provider_http_error','unsupported_operation')",
                [],
            )?;
            t.execute(
                "UPDATE works SET paused=0,stage='queued',message='',updated_at=? WHERE id=?",
                params![iso(agora_ms()), obra],
            )?;
            t.execute(
                "UPDATE work_chapters SET state='queued',attempts=0,version_attempts=0,retry_after=0,message='' WHERE work_id=? AND state NOT IN ('ready','skipped')",
                [obra],
            )?;
            t.execute(REVISAO, [obra])?;
        }
        "favorite" => {
            t.execute(
                "UPDATE works SET favorite=?,updated_at=? WHERE id=?",
                params![i64::from(favorita), iso(agora_ms()), obra],
            )?;
        }
        _ => {}
    }
    t.commit()?;
    Ok(true)
}

/// `removeWork` e depois `deleteSection` de cada seção (banco e pasta `<dados>/sections/<id>`).
/// `false` se a obra não é do usuário.
pub fn remover_obra(c: &mut Connection, dados: &Path, obra: i64, usuario: i64) -> Res<bool> {
    let t = imediata(c)?;
    if !da_pessoa(&t, obra, usuario)? {
        return Ok(false);
    }
    let secoes: Vec<i64> = t
        .prepare(
            "SELECT section_id FROM work_chapters WHERE work_id=? AND section_id IS NOT NULL UNION SELECT a.section_id FROM work_chapter_attempts a JOIN work_chapters c ON c.id=a.chapter_id WHERE c.work_id=? AND a.section_id IS NOT NULL",
        )?
        .query_map([obra, obra], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for tabela in ["work_pages", "work_chapter_attempts", "work_chapter_cloud"] {
        t.execute(
            &format!(
                "DELETE FROM {tabela} WHERE chapter_id IN (SELECT id FROM work_chapters WHERE work_id=?)"
            ),
            [obra],
        )?;
    }
    for tabela in [
        "work_chapters",
        "work_source_versions",
        "work_catalog_sources",
        "work_source_checks",
    ] {
        t.execute(&format!("DELETE FROM {tabela} WHERE work_id=?"), [obra])?;
    }
    for prefixo in [
        "koma:work-names:v1:",
        "koma:work-corrections:v1:",
        "koma:work-titles:v1:",
    ] {
        t.execute(
            "DELETE FROM kv_store WHERE key=?",
            [format!("{prefixo}{obra}")],
        )?;
    }
    t.execute("DELETE FROM works WHERE id=?", [obra])?;
    t.commit()?;
    apagar_secoes(c, dados, usuario, secoes)
}

/// Como o original: cada seção sai em separado, depois da obra ou do capítulo, e a pasta junto.
fn apagar_secoes(c: &mut Connection, dados: &Path, usuario: i64, secoes: Vec<i64>) -> Res<bool> {
    for secao in secoes {
        let t = imediata(c)?;
        let existe = t
            .query_row(
                "SELECT id FROM sections WHERE id = ? AND user_id = ?",
                [secao, usuario],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if existe {
            t.execute("DELETE FROM sections WHERE id = ?", [secao])?;
        }
        t.commit()?;
        if existe {
            // A obra já saiu do banco; uma pasta que não apaga só ocupa espaço.
            let _ = std::fs::remove_dir_all(dados.join("sections").join(secao.to_string()));
        }
    }
    Ok(true)
}

/// Sem nada a fazer na obra, ela fica pronta (o mesmo fim de `skip`).
fn fechar_se_parada(t: &Connection, obra: i64) -> rusqlite::Result<()> {
    let pendente = t
        .query_row(
            "SELECT 1 FROM work_chapters WHERE work_id=? AND state NOT IN ('ready','partial','error','skipped') LIMIT 1",
            [obra],
            |_| Ok(()),
        )
        .optional()?;
    if pendente.is_none() {
        t.execute(
            "UPDATE works SET stage='ready',message='',updated_at=? WHERE id=?",
            params![iso(agora_ms()), obra],
        )?;
    }
    Ok(())
}

/// Cancela ou exclui um capítulo só: as páginas e a pasta saem e ele volta a "não escolhido"
/// (`skipped`), de onde um clique baixa de novo. A fila larga o capítulo na próxima página,
/// porque o `guarda()` dela vê o `skipped`. `false` vira 404 na rota.
// shortcut: a cópia na nuvem do capítulo fica lá, como em `remover_obra`; apagar lá quando a nuvem souber apagar.
pub fn excluir_capitulo(
    c: &mut Connection,
    dados: &Path,
    obra: i64,
    capitulo: i64,
    usuario: i64,
) -> Res<bool> {
    let t = imediata(c)?;
    if !da_pessoa(&t, obra, usuario)? {
        return Ok(false);
    }
    let Some((estado, secao)) = t
        .query_row(
            "SELECT state, section_id FROM work_chapters WHERE id=? AND work_id=?",
            [capitulo, obra],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)),
        )
        .optional()?
    else {
        return Ok(false);
    };
    // Não escolhido e sem nada guardado: não há o que excluir.
    if estado == "skipped" && secao.is_none() {
        return Ok(false);
    }
    let secoes: Vec<i64> = t
        .prepare(
            "SELECT section_id FROM work_chapters WHERE id=? AND section_id IS NOT NULL UNION SELECT section_id FROM work_chapter_attempts WHERE chapter_id=? AND section_id IS NOT NULL",
        )?
        .query_map([capitulo, capitulo], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for tabela in ["work_pages", "work_chapter_attempts", "work_chapter_cloud"] {
        t.execute(
            &format!("DELETE FROM {tabela} WHERE chapter_id=?"),
            [capitulo],
        )?;
    }
    t.execute(
        "UPDATE work_chapters SET state='skipped',section_id=NULL,attempts=0,version_attempts=0,retry_after=0,message='',updated_at=? WHERE id=?",
        params![iso(agora_ms()), capitulo],
    )?;
    fechar_se_parada(&t, obra)?;
    t.commit()?;
    apagar_secoes(c, dados, usuario, secoes)
}

/// `chapterAction`: `redo`, `download`, `skip` ou `retry`. `false` vira 404 na rota.
pub fn acao_capitulo(
    c: &mut Connection,
    obra: i64,
    capitulo: i64,
    usuario: i64,
    acao: &str,
) -> Res<bool> {
    let t = imediata(c)?;
    if !da_pessoa(&t, obra, usuario)? {
        return Ok(false);
    }
    let Some(estado) = t
        .query_row(
            "SELECT state FROM work_chapters WHERE id=? AND work_id=?",
            [capitulo, obra],
            |r| col(r, "state"),
        )
        .optional()?
    else {
        return Ok(false);
    };
    let estado = estado.as_str().unwrap_or_default();
    let agora = iso(agora_ms());
    let parado = ["ready", "partial", "skipped"].contains(&estado);
    match acao {
        "skip" => {
            if parado {
                return Ok(false);
            }
            t.execute(
                "UPDATE work_chapters SET state='skipped',attempts=0,retry_after=0,message='',updated_at=? WHERE id=?",
                params![agora, capitulo],
            )?;
            fechar_se_parada(&t, obra)?;
            t.commit()?;
            return Ok(true);
        }
        "retry" => {
            if parado {
                return Ok(false);
            }
            t.execute(
                "UPDATE work_chapters SET state='queued',attempts=0,version_attempts=0,retry_after=0,message='',updated_at=? WHERE id=?",
                params![agora, capitulo],
            )?;
            t.execute(
                "UPDATE works SET sync_requested=1,sync_attempts=0,sync_retry_after=0 WHERE id=?",
                [obra],
            )?;
        }
        "download" => {
            if estado != "skipped" {
                return Ok(false);
            }
            t.execute(
                "UPDATE work_chapters SET state='queued',phantom=CASE WHEN phantom=1 THEN 2 ELSE phantom END,attempts=0,retry_after=0,message='',updated_at=? WHERE id=?",
                params![agora, capitulo],
            )?;
        }
        _ => {
            let imagens =
                "SELECT image_id FROM work_pages WHERE chapter_id=? AND image_id IS NOT NULL";
            t.execute(
                &format!(
                    "DELETE FROM section_image_ocr_items WHERE section_image_id IN ({imagens})"
                ),
                [capitulo],
            )?;
            t.execute(
                &format!("UPDATE section_images SET translated_path=NULL WHERE id IN ({imagens})"),
                [capitulo],
            )?;
            t.execute(
                "UPDATE work_pages SET ocr_json=NULL,state='translation',message='',recovery_attempted=0,upgrade_pending=0,render_stale=0 WHERE chapter_id=?",
                [capitulo],
            )?;
            t.execute(
                "UPDATE work_chapters SET state='queued',attempts=0,version_attempts=0,retry_after=0,message='',updated_at=? WHERE id=?",
                params![agora, capitulo],
            )?;
        }
    }
    t.execute(
        "UPDATE works SET stage='queued',paused=0,updated_at=? WHERE id=?",
        params![iso(agora_ms()), obra],
    )?;
    t.commit()?;
    Ok(true)
}

// ---------- Seções soltas (capítulos importados) ----------

/// `SectionsRepository.listSections`: as seções do usuário, da mais nova para a mais velha.
pub fn secoes(c: &Connection, usuario: i64) -> Res<Vec<Value>> {
    let mut capas: std::collections::HashMap<i64, (Value, Value)> = Default::default();
    let mut st = c.prepare(
        "SELECT i.section_id, i.id, i.mime FROM section_images i JOIN (SELECT section_id, MIN(order_index) AS min_order_index FROM section_images GROUP BY section_id) first_i ON first_i.section_id = i.section_id AND first_i.min_order_index = i.order_index",
    )?;
    let linhas = st.query_map([], |r| {
        Ok((r.get::<_, i64>(0)?, col(r, "id")?, col(r, "mime")?))
    })?;
    for l in linhas {
        let (secao, id, mime) = l?;
        let mime = match mime.as_str() {
            Some(m) if !m.trim().is_empty() => mime,
            _ => "application/octet-stream".into(),
        };
        capas.entry(secao).or_insert((id, mime));
    }
    let mut st = c.prepare(
        "SELECT s.*, COUNT(i.id) as images_count,
        SUM(CASE WHEN i.selected_for_processing = 1 THEN 1 ELSE 0 END) as selected_images_count,
        SUM(CASE WHEN i.status IN ('queued','processing') THEN 1 ELSE 0 END) as queued_images_count,
        SUM(CASE WHEN i.status = 'processing' THEN 1 ELSE 0 END) as processing_images_count
      FROM sections s LEFT JOIN section_images i ON i.section_id = s.id
      WHERE s.user_id = ? GROUP BY s.id ORDER BY s.id DESC",
    )?;
    let ou = |v: Value, padrao: Value| if v.is_null() { padrao } else { v };
    let linhas: Vec<Value> = st.query_map([usuario], objeto)?.collect::<Result<_, _>>()?;
    Ok(linhas
        .into_iter()
        .map(|s| {
            let id = s["id"].as_i64().unwrap_or(0);
            let cover = capas.get(&id).map_or(Value::Null, |(img, mime)| {
                let url = format!("/api/sections/{id}/images/{}/original/view", em_texto(img));
                json!({ "image_id": img, "mime": mime, "view_url": url, "download_url": url })
            });
            json!({
                "id": id,
                "name": em_texto(&s["name"]),
                "priority": ou(s["priority"].clone(), 10.into()),
                "status": ou(s["status"].clone(), "completed".into()),
                "internal_status": ou(s["internal_status"].clone(), "idle".into()),
                "source_lang": ou(s["source_lang"].clone(), "auto".into()),
                "target_lang": ou(s["target_lang"].clone(), "pt-BR".into()),
                "include_logs": verdade(&s["include_logs"]),
                "provider_lang": ou(s["provider_lang"].clone(), "google".into()),
                "images_count": ou(s["images_count"].clone(), 0.into()),
                "selected_images_count": ou(s["selected_images_count"].clone(), 0.into()),
                "queued_images_count": ou(s["queued_images_count"].clone(), 0.into()),
                "processing_images_count": ou(s["processing_images_count"].clone(), 0.into()),
                "cover": cover,
                "public_access": null,
                "created_at": em_texto(&s["created_at"]),
                "updated_at": em_texto(&s["updated_at"]),
            })
        })
        .collect())
}

fn chave_preferencias(usuario: i64) -> String {
    format!("koma:library:v1:user:{usuario}")
}

/// Inteiro positivo como `Number.isInteger(x) && x > 0`.
fn inteiro_positivo(v: &Value) -> Option<i64> {
    let f = v.as_f64()?;
    (f.fract() == 0.0 && f > 0.0 && f < 9.0e15).then_some(f as i64)
}

/// `readLibraryPreferences`: favoritos e o último aberto.
pub fn preferencias(c: &Connection, usuario: i64) -> Res<(Vec<i64>, Option<i64>)> {
    let texto = kv::ler_direto(c, &chave_preferencias(usuario))?;
    let texto = texto
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "{}".into());
    let Ok(dados) = serde_json::from_str::<Value>(&texto) else {
        return Ok((vec![], None));
    };
    if dados.is_null() {
        // `null.favorites` lança, e o original cai no padrão.
        return Ok((vec![], None));
    }
    let favoritos = match dados.get("favorites") {
        Some(Value::Array(a)) => a.iter().filter_map(inteiro_positivo).collect(),
        _ => vec![],
    };
    Ok((
        favoritos,
        dados.get("lastOpenedId").and_then(inteiro_positivo),
    ))
}

/// `GET /api/local/library`: seções que não são capítulos de obra, com favorito e lido.
pub fn biblioteca(c: &Connection, usuario: i64) -> Res<Value> {
    let ligadas: std::collections::HashSet<i64> = c
        .prepare("SELECT section_id FROM work_chapters WHERE section_id IS NOT NULL UNION SELECT section_id FROM work_chapter_attempts WHERE section_id IS NOT NULL")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let secoes: Vec<Value> = secoes(c, usuario)?
        .into_iter()
        .filter(|s| !ligadas.contains(&s["id"].as_i64().unwrap_or(0)))
        .collect();
    let (favoritos, ultimo) = preferencias(c, usuario)?;
    if !secoes.is_empty() {
        // `redisMGetStrings` apaga os vencidos uma vez antes de ler (e nada quando não há chave).
        kv::ler(c, "")?;
    }
    let mut items = Vec::with_capacity(secoes.len());
    for s in secoes {
        let id = s["id"].as_i64().unwrap_or(0);
        let lido = kv::ler_direto(c, &chave_progresso(&id.to_string(), usuario))?
            .filter(|t| !t.is_empty())
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .is_some_and(|v| v.get("done") == Some(&Value::Bool(true)));
        let Value::Object(mut m) = s else { continue };
        m.insert("favorite".into(), favoritos.contains(&id).into());
        m.insert("read".into(), lido.into());
        items.push(Value::Object(m));
    }
    Ok(json!({ "items": items, "lastOpenedId": ultimo }))
}

/// `updateLibraryPreference`. `None` quando a seção não é do usuário.
pub fn atualizar_preferencia(
    c: &mut Connection,
    usuario: i64,
    secao: i64,
    favorita: Option<bool>,
    aberta: bool,
) -> Res<Option<Value>> {
    let t = imediata(c)?;
    let existe = t
        .query_row(
            "SELECT id FROM sections WHERE id = ? AND user_id = ?",
            [secao, usuario],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if !existe {
        return Ok(None);
    }
    let (antes, ultimo) = preferencias(&t, usuario)?;
    let mut favoritos: Vec<i64> = Vec::new();
    for f in antes {
        if !favoritos.contains(&f) {
            favoritos.push(f);
        }
    }
    match favorita {
        Some(true) if !favoritos.contains(&secao) => favoritos.push(secao),
        Some(false) => favoritos.retain(|f| *f != secao),
        _ => {}
    }
    let proximo = json!({
        "favorites": favoritos,
        "lastOpenedId": if aberta { Some(secao) } else { ultimo },
    });
    t.execute(
        "INSERT INTO kv_store (key, value, expires_at) VALUES (?, ?, NULL) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![chave_preferencias(usuario), proximo.to_string()],
    )?;
    t.commit()?;
    Ok(Some(proximo))
}

// ---------- Marca de lido das seções ----------

fn chave_progresso(secao: &str, usuario: i64) -> String {
    format!("manga:read-progress:v1:section:{secao}:user:id:{usuario}")
}

/// `isDone`: o `done` salvo, cru (pode não ser booleano), ou `false`.
pub fn lido(c: &Connection, secao: &str, usuario: i64) -> Res<Value> {
    let dados = kv::ler(c, &chave_progresso(secao, usuario))?
        .filter(|t| !t.is_empty())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    Ok(match dados.as_ref().and_then(|d| d.get("done")) {
        Some(v) if !v.is_null() => v.clone(),
        _ => false.into(),
    })
}

/// `setDone`: `{done, updated_at}` sem validade.
pub fn marcar_secao(c: &mut Connection, secao: &str, usuario: i64, feito: bool) -> Res<()> {
    let t = imediata(c)?;
    let valor = json!({ "done": feito, "updated_at": iso(agora_ms()) });
    kv::gravar(
        &t,
        &chave_progresso(secao, usuario),
        &valor.to_string(),
        Some(0),
    )?;
    t.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste::banco;

    const AGORA: &str = "2026-01-01T00:00:00.000Z";

    fn semear(c: &Connection) {
        c.execute_batch(&format!(
            "INSERT INTO users(id,name,email,password_hash,role,created_at,updated_at) VALUES (1,'a','a@x','h',4,'{AGORA}','{AGORA}'),(2,'b','b@x','h',4,'{AGORA}','{AGORA}');
             INSERT INTO sections(id,user_id,name,created_at,updated_at) VALUES (10,1,'s10','{AGORA}','{AGORA}'),(11,1,'s11','{AGORA}','{AGORA}'),(12,1,'solta','{AGORA}','{AGORA}'),(20,2,'outra','{AGORA}','{AGORA}');
             INSERT INTO section_images(id,section_id,order_index,original_name,mime,size_bytes,original_path,translated_path,created_at,updated_at)
               VALUES (100,10,0,'a','image/png',1,'/x','/d/r/0001 a.png','{AGORA}','{AGORA}'),(101,10,1,'b','',1,'/y',NULL,'{AGORA}','{AGORA}'),(120,12,0,'c','',1,'/z',NULL,'{AGORA}','{AGORA}');
             INSERT INTO section_image_ocr_items(section_image_id,det_id,x1,y1,x2,y2,translated_text,created_at) VALUES (100,7,1,2,3,4,'oi','{AGORA}'),(100,8,5,6,7,8,'tchau','{AGORA}');
             INSERT INTO works(id,user_id,source,source_id,title,metadata_json,created_at,updated_at,last_opened_at)
               VALUES (1,1,'mangadex','md:1','Obra','{{\"title\":\"Obra\",\"description\":\"en\",\"descriptions\":{{\"pt-br\":\"pt\"}},\"genres\":[\"Action\"],\"localized\":{{\"en\":{{\"description\":\"\",\"genres\":[]}}}}}}','{AGORA}','{AGORA}',NULL),
                      (2,1,'mangadex','md:2','Capa','{{\"coverFile\":\"c.jpg\"}}','{AGORA}','{AGORA}','2027-01-01T00:00:00.000Z');
             INSERT INTO work_chapters(id,work_id,chapter_key,source_id,title,number,language,position,page_count,section_id,state,read_done,created_at,updated_at)
               VALUES (1,1,'k1','s1','Cap 1','1','pt-br',1.0,2,10,'ready',1,'{AGORA}','{AGORA}'),
                      (2,1,'k2','s2','Cap 2','2','pt-br',2.5,1,11,'partial',0,'{AGORA}','{AGORA}'),
                      (3,1,'k3','s3','Cap 3','3','pt-br',3.0,0,NULL,'queued',0,'{AGORA}','{AGORA}');
             INSERT INTO work_pages(id,chapter_id,page_index,source_file,image_id,state,ocr_json,message)
               VALUES (1,1,0,'a',100,'ready','[{{\"det_id\":7,\"background\":\"#fff\"}}]','Página já disponível'),(2,1,1,'b',101,'review',NULL,'aviso');
             INSERT INTO work_source_checks VALUES (1,'mirror','u2','same','',  '{AGORA}'),(1,'original','u1','same','','{AGORA}'),(1,'identity','u3','same','','{AGORA}');"
        ))
        .unwrap();
    }

    #[test]
    fn jeito_do_javascript() {
        assert_eq!(numero(1.0).to_string(), "1");
        assert_eq!(numero(2.5).to_string(), "2.5");
        assert_eq!(numero(-0.0).to_string(), "0");
        assert_eq!(codificar("0001 a+b/é.png"), "0001%20a%2Bb%2F%C3%A9.png");
        assert_eq!(id_numerico("007"), 7);
        for ruim in ["", "0", "-1", "1.0", "1e2", " 1", "99999999999999999"] {
            assert_eq!(id_numerico(ruim), 0, "{ruim}");
        }
        assert_eq!(numero_js(" 3 "), 3.0);
        assert_eq!(numero_js("0x10"), 16.0);
        assert_eq!(numero_js("1e2"), 100.0);
        assert_eq!(numero_js(""), 0.0);
        assert!(numero_js("inf").is_nan());
        assert!(numero_js("1_0").is_nan());
        assert!(numero_js("Infinity").is_infinite());
    }

    #[test]
    fn localiza_como_synopsis_ts() {
        let m: Value = serde_json::from_str(
            r#"{"description":"x","descriptions":{"pt":"pt","es-la":"es"},"genres":["A"],"localized":{"en":{"description":"en","genres":["B"]}}}"#,
        )
        .unwrap();
        // pt-BR: só a fonte (idioma `pt` vale), chave nova no fim.
        assert_eq!(
            localizar(m.clone(), "pt-BR").unwrap().to_string(),
            r#"{"description":"pt","descriptions":{"pt":"pt","es-la":"es"},"genres":["A"],"localized":{"en":{"description":"en","genres":["B"]}},"descriptionLanguage":"pt"}"#
        );
        // en: a tradução guardada, gêneros dela.
        let en = localizar(m.clone(), "en").unwrap();
        assert_eq!(en["description"], "en");
        assert_eq!(en["descriptionLanguage"], "en");
        assert_eq!(en["genres"], json!(["B"]));
        // es: `es-la` combina com `es`.
        assert_eq!(localizar(m, "es").unwrap()["description"], "es");
        // Sem nada: igual.
        let nada = json!({"a":1});
        assert_eq!(localizar(nada.clone(), "en").unwrap(), nada);
        // Tradução sem descrição e obra sem descrição: a chave some.
        let sem = json!({"genres":[],"localized":{"en":{"description":"","genres":[]}}});
        assert_eq!(
            localizar(sem, "en").unwrap().to_string(),
            r#"{"genres":[],"localized":{"en":{"description":"","genres":[]}},"descriptionLanguage":"en"}"#
        );
    }

    #[test]
    fn lista_e_detalhe_das_obras() {
        let c = banco();
        semear(&c);
        let lista = obras(&c, 1).unwrap();
        assert_eq!(lista.len(), 2);
        // A aberta por último primeiro.
        assert_eq!(lista[0]["id"], 2);
        assert_eq!(lista[0]["coverUrl"], "/api/local/catalog/md:2/cover");
        assert_eq!(lista[0]["nextChapter"], Value::Null);
        let w = &lista[1];
        let chaves: Vec<&str> = w.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(chaves.first(), Some(&"id"));
        assert_eq!(chaves.last(), Some(&"coverUrl"));
        assert_eq!(chaves.len(), 28);
        assert_eq!(w["totalChapters"], 3);
        assert_eq!(w["readyChapters"], 2);
        assert_eq!(w["readChapters"], 1);
        assert_eq!(w["activeChapters"], 1);
        assert_eq!(w["translationWait"], Value::Null);
        assert_eq!(w["unreadReady"], 1);
        assert_eq!(w["downloadedPages"], 2);
        assert_eq!(w["revisionPending"], 0);
        assert_eq!(w["metadata"]["description"], "pt");
        assert_eq!(
            w["nextChapter"],
            json!({"id":2,"number":"2","title":"Cap 2"})
        );
        assert_eq!(w["coverUrl"], "/api/sections/10/images/100/original/view");
        assert!(obras(&c, 2).unwrap().is_empty());

        let d = detalhe(&c, 1, 1).unwrap().unwrap();
        let caps = d["chapters"].as_array().unwrap();
        assert_eq!(caps[0]["position"].to_string(), "1");
        assert_eq!(caps[1]["position"].to_string(), "2.5");
        assert_eq!(caps[0]["readyPages"], 1);
        assert_eq!(caps[0]["read"], true);
        assert_eq!(caps[2]["retryAt"], Value::Null);
        assert_eq!(
            d["sources"],
            json!([{"kind":"original","url":"u1","status":"same","message":"","checkedAt":AGORA},{"kind":"mirror","url":"u2","status":"same","message":"","checkedAt":AGORA}])
        );
        assert!(detalhe(&c, 1, 2).unwrap().is_none());

        // Espera de tradução só aparece com capítulo ativo.
        c.execute(
            "INSERT INTO translation_cooldown VALUES (1, ?, 'user_denied', 'm')",
            [agora_ms() + 60_000],
        )
        .unwrap();
        assert_eq!(obras(&c, 1).unwrap()[1]["translationWait"]["manual"], true);
    }

    #[test]
    fn capa_prefere_capitulo_no_computador() {
        let c = banco();
        semear(&c);
        c.execute_batch(&format!(
            "INSERT INTO section_images(id,section_id,order_index,original_name,mime,size_bytes,original_path,created_at,updated_at)
               VALUES (110,11,0,'d','',1,'/w','{AGORA}','{AGORA}');
             INSERT INTO work_chapter_cloud(chapter_id,remote_path,signature,size_bytes,uploaded_at,evicted) VALUES (1,'r','s',1,'t',1);"
        ))
        .unwrap();
        let lista = obras(&c, 1).unwrap();
        let w = lista.iter().find(|w| w["id"] == 1).unwrap();
        assert_eq!(w["coverUrl"], "/api/sections/11/images/110/original/view");
    }

    #[test]
    fn paginas_do_leitor() {
        let c = banco();
        semear(&c);
        let d = detalhe(&c, 1, 1).unwrap().unwrap();
        let p = paginas(&c, &d["chapters"][0]).unwrap();
        assert_eq!(
            Value::from(p).to_string(),
            r##"[{"id":1,"note":null,"width":null,"height":null,"originalUrl":"/api/sections/10/images/100/original/view","translatedUrl":"/api/sections/10/images/100/translated/view?v=0001%20a.png","items":[{"id":7,"box":[1,2,3,4],"text":"oi","background":"#fff"},{"id":8,"box":[5,6,7,8],"text":"tchau"}]},{"id":2,"note":"aviso","width":null,"height":null,"originalUrl":"/api/sections/10/images/101/original/view","translatedUrl":null,"items":[]}]"##
        );
        c.execute("UPDATE work_pages SET ocr_json='{' WHERE id=1", [])
            .unwrap();
        assert!(paginas(&c, &d["chapters"][0]).is_err());
        assert!(!guardado_fora(&c, 1).unwrap());
        c.execute("INSERT INTO work_chapter_cloud(chapter_id,remote_path,signature,size_bytes,uploaded_at,evicted) VALUES (1,'r','s',1,'t',1)", []).unwrap();
        assert!(guardado_fora(&c, 1).unwrap());
    }

    #[test]
    fn escritas_das_obras() {
        let mut c = banco();
        semear(&c);
        assert!(!controlar(&mut c, 1, 2, "pause", false).unwrap());
        assert!(controlar(&mut c, 1, 1, "pause", false).unwrap());
        assert_eq!(obras(&c, 1).unwrap()[1]["stage"], "paused");
        assert!(controlar(&mut c, 1, 1, "resume", false).unwrap());
        let (p, s): (i64, String) = c
            .query_row(
                "SELECT paused, state FROM works w JOIN work_pages p ON p.id=2 WHERE w.id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((p, s.as_str()), (0, "ocr"));
        assert!(controlar(&mut c, 1, 1, "favorite", true).unwrap());
        assert_eq!(obras(&c, 1).unwrap()[1]["favorite"], true);

        // Pular capítulo pronto não vale; pular o último pendente fecha a obra (o 2 voltou à fila).
        let etapa = |c: &Connection| -> String {
            c.query_row("SELECT stage FROM works WHERE id=1", [], |r| r.get(0))
                .unwrap()
        };
        assert!(!acao_capitulo(&mut c, 1, 1, 1, "skip").unwrap());
        assert!(acao_capitulo(&mut c, 1, 3, 1, "skip").unwrap());
        assert_eq!(etapa(&c), "queued");
        assert!(acao_capitulo(&mut c, 1, 2, 1, "skip").unwrap());
        assert_eq!(etapa(&c), "ready");
        assert!(!acao_capitulo(&mut c, 1, 3, 1, "retry").unwrap());
        assert!(acao_capitulo(&mut c, 1, 3, 1, "download").unwrap());
        assert!(acao_capitulo(&mut c, 1, 1, 1, "redo").unwrap());
        let itens: i64 = c
            .query_row("SELECT COUNT(*) FROM section_image_ocr_items", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(itens, 0);
        assert!(!acao_capitulo(&mut c, 1, 99, 1, "redo").unwrap());

        assert!(marcar_lido(&mut c, 1, 2, 1).unwrap());
        assert!(!marcar_lido(&mut c, 1, 2, 2).unwrap());
        tocar(&mut c, 1, 1).unwrap();
        assert!(obras(&c, 1).unwrap()[1]["lastOpenedAt"].is_string());

        let dir = std::env::temp_dir().join(format!("koma-bib-{}", agora_ms()));
        std::fs::create_dir_all(dir.join("sections/10/images")).unwrap();
        kv::gravar(&c, "koma:work-names:v1:1", "{}", Some(0)).unwrap();
        assert!(!remover_obra(&mut c, &dir, 1, 2).unwrap());
        assert!(remover_obra(&mut c, &dir, 1, 1).unwrap());
        assert!(!dir.join("sections/10").exists());
        let resto: (i64, i64, i64, i64) = c
            .query_row(
                "SELECT (SELECT COUNT(*) FROM works),(SELECT COUNT(*) FROM work_chapters),(SELECT COUNT(*) FROM sections),(SELECT COUNT(*) FROM kv_store)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(resto, (1, 0, 2, 0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn excluir_um_capitulo() {
        use crate::fontes::downloads::{estagio_cap, parar_capitulo};
        let mut c = banco();
        semear(&c);
        let dir = std::env::temp_dir().join(format!("koma-cap-{}", agora_ms()));
        std::fs::create_dir_all(dir.join("sections/10/images")).unwrap();
        let estado = |c: &Connection, id: i64| -> (String, Option<i64>) {
            c.query_row(
                "SELECT state, section_id FROM work_chapters WHERE id=?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        let contar =
            |c: &Connection, sql: &str| -> i64 { c.query_row(sql, [], |r| r.get(0)).unwrap() };

        // Outra pessoa não exclui; o dono exclui o pronto, com páginas, imagens e pasta.
        assert!(!excluir_capitulo(&mut c, &dir, 1, 1, 2).unwrap());
        assert!(excluir_capitulo(&mut c, &dir, 1, 1, 1).unwrap());
        assert_eq!(estado(&c, 1), ("skipped".into(), None));
        assert_eq!(
            contar(&c, "SELECT COUNT(*) FROM work_pages WHERE chapter_id=1"),
            0
        );
        assert_eq!(contar(&c, "SELECT COUNT(*) FROM sections WHERE id=10"), 0);
        assert_eq!(
            contar(
                &c,
                "SELECT COUNT(*) FROM section_images WHERE section_id=10"
            ),
            0
        );
        assert_eq!(
            contar(&c, "SELECT COUNT(*) FROM section_image_ocr_items"),
            0
        );
        assert!(!dir.join("sections/10").exists());
        // As outras seções ficam; excluir de novo não tem o que fazer.
        assert_eq!(
            contar(&c, "SELECT COUNT(*) FROM sections WHERE id IN (11,12,20)"),
            3
        );
        assert!(!excluir_capitulo(&mut c, &dir, 1, 1, 1).unwrap());

        // Cancelar o que está na fila fecha a obra (o 2 está parcial, nada mais pendente)…
        assert!(excluir_capitulo(&mut c, &dir, 1, 3, 1).unwrap());
        assert_eq!(estado(&c, 3).0, "skipped");
        let etapa: String = c
            .query_row("SELECT stage FROM works WHERE id=1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(etapa, "ready");
        // …e a fila, no meio do trabalho, para e não traz o capítulo de volta.
        assert!(parar_capitulo(&c, 1, 3).unwrap());
        assert!(!parar_capitulo(&c, 1, 2).unwrap());
        estagio_cap(&c, 3, "queued", "", 0).unwrap();
        assert_eq!(estado(&c, 3).0, "skipped");
        // Baixar de novo continua valendo.
        assert!(acao_capitulo(&mut c, 1, 3, 1, "download").unwrap());
        assert_eq!(estado(&c, 3).0, "queued");
        assert!(!parar_capitulo(&c, 1, 3).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn biblioteca_e_preferencias() {
        let mut c = banco();
        semear(&c);
        let b = biblioteca(&c, 1).unwrap();
        assert_eq!(b["items"].as_array().unwrap().len(), 1);
        let s = &b["items"][0];
        assert_eq!(s["id"], 12);
        assert_eq!(s["cover"]["mime"], "application/octet-stream");
        assert_eq!(s["priority"], 10);
        assert_eq!(
            (s["favorite"].clone(), s["read"].clone()),
            (json!(false), json!(false))
        );
        assert_eq!(b["lastOpenedId"], Value::Null);

        assert_eq!(
            atualizar_preferencia(&mut c, 1, 20, Some(true), false).unwrap(),
            None
        );
        kv::gravar(
            &c,
            "koma:library:v1:user:1",
            r#"{"favorites":[3,3.0,-1,"x",12.5],"lastOpenedId":2}"#,
            Some(0),
        )
        .unwrap();
        let r = atualizar_preferencia(&mut c, 1, 12, Some(true), true)
            .unwrap()
            .unwrap();
        assert_eq!(r.to_string(), r#"{"favorites":[3,12],"lastOpenedId":12}"#);
        let r = atualizar_preferencia(&mut c, 1, 12, Some(false), false)
            .unwrap()
            .unwrap();
        assert_eq!(r.to_string(), r#"{"favorites":[3],"lastOpenedId":12}"#);

        assert_eq!(lido(&c, "12", 1).unwrap(), json!(false));
        marcar_secao(&mut c, "12", 1, true).unwrap();
        assert_eq!(lido(&c, "12", 1).unwrap(), json!(true));
        assert_eq!(biblioteca(&c, 1).unwrap()["items"][0]["read"], true);
        kv::gravar(&c, &chave_progresso("x", 1), r#"{"done":1}"#, Some(0)).unwrap();
        assert_eq!(lido(&c, "x", 1).unwrap(), json!(1));
        let valor: String = c
            .query_row(
                "SELECT value FROM kv_store WHERE key=?",
                [chave_progresso("12", 1)],
                |r| r.get(0),
            )
            .unwrap();
        assert!(valor.starts_with(r#"{"done":true,"updated_at":""#));
    }

    #[test]
    fn idioma_salvo() {
        let c = banco();
        assert_eq!(idioma(&c).unwrap(), "pt-BR");
        kv::gravar(
            &c,
            "koma:language:v1",
            r#"{"ui":"en","target":"pt-br"}"#,
            Some(0),
        )
        .unwrap();
        assert_eq!(idioma(&c).unwrap(), "en");
        kv::gravar(&c, "koma:language:v1", r#"{"ui":"fr"}"#, Some(0)).unwrap();
        assert_eq!(idioma(&c).unwrap(), "pt-BR");
    }
}
