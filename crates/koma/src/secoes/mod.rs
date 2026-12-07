//! Capítulos importados (seções): enviar páginas, ler e traduzir os balões, ver, renomear e apagar
//! (`lib/backend/sections/*`).

pub mod envio;
pub mod sobreposicao;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Map, Value, json};

use crate::banco::{agora_ms, iso};
use crate::biblioteca::{Res, numero, numero_js, verdade};
use crate::fontes::Cancelar;
use crate::leitura::saida::Deteccao;
use crate::traducao::json_js;

/// `SectionLangs`.
#[derive(Debug, Clone, PartialEq)]
pub struct Linguas {
    pub origem: String,
    pub destino: String,
    pub provedor: String,
}

fn agora() -> String {
    iso(agora_ms())
}

fn travar<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A pasta da seção (`sectionsRoot/<id>`).
pub fn pasta(dados: &Path, secao: i64) -> PathBuf {
    dados.join("sections").join(secao.to_string())
}

// ---------- Colunas como o better-sqlite3 entrega ----------

fn coluna(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null | ValueRef::Blob(_) => Value::Null,
        ValueRef::Integer(i) => Value::from(i),
        ValueRef::Real(f) => numero(f),
        ValueRef::Text(t) => Value::from(String::from_utf8_lossy(t).into_owned()),
    }
}

fn linha(r: &Row<'_>) -> rusqlite::Result<Map<String, Value>> {
    let mut o = Map::new();
    for (i, nome) in r.as_ref().column_names().enumerate() {
        o.insert(nome.to_string(), coluna(r.get_ref(i)?));
    }
    Ok(o)
}

/// `Number(v)`.
fn num(v: &Value) -> Value {
    match v {
        Value::Null => 0.into(),
        Value::Number(_) => v.clone(),
        Value::String(s) => numero(numero_js(s)),
        Value::Bool(b) => (*b as i64).into(),
        _ => Value::Null,
    }
}

/// `String(v)`.
fn texto(v: &Value) -> String {
    json_js::texto(Some(v))
}

/// `String(v ?? padrao)`.
fn texto_ou(v: &Value, padrao: &str) -> String {
    if v.is_null() { padrao.into() } else { texto(v) }
}

/// `String(v || padrao)`.
fn texto_se(v: &Value, padrao: &str) -> String {
    if verdade(v) { texto(v) } else { padrao.into() }
}

// ---------- Criar ----------

/// `Secao ${new Date().toLocaleString('pt-BR')}`, na hora local.
pub fn nome_padrao(c: &Connection) -> Res<String> {
    let quando: String = c.query_row(
        "SELECT strftime('%d/%m/%Y, %H:%M:%S','now','localtime')",
        [],
        |r| r.get(0),
    )?;
    Ok(format!("Secao {quando}"))
}

/// `createSectionWithImages` (com `writeSectionImages`). Um erro de disco desfaz a seção inteira.
pub fn criar(
    c: &Connection,
    dados: &Path,
    usuario: i64,
    nome: &str,
    l: &Linguas,
    arquivos: &[&envio::Parte],
) -> Res<i64> {
    let agora = agora();
    c.execute(
        "INSERT INTO sections (user_id, name, priority, status, internal_status, source_lang, target_lang, provider_lang, include_logs, created_at, updated_at)
         VALUES (?, ?, 10, 'processing', 'queued', ?, ?, ?, 0, ?, ?)",
        params![usuario, nome, l.origem, l.destino, l.provedor, agora, agora],
    )?;
    let secao = c.last_insert_rowid();
    let dir = pasta(dados, secao).join("images");
    let gravar = || -> Res<()> {
        std::fs::create_dir_all(&dir).map_err(|e| crate::biblioteca::Falha(e.to_string()))?;
        for (i, a) in arquivos.iter().enumerate() {
            // O nome vem só do número e da extensão saneada: nada do envio chega ao caminho.
            let nome = format!(
                "{:04}{}",
                i + 1,
                envio::extensao(a.arquivo.as_deref().unwrap_or(""))
            );
            let caminho = dir.join(&nome);
            std::fs::write(&caminho, &a.dados)
                .map_err(|e| crate::biblioteca::Falha(e.to_string()))?;
            let original = a
                .arquivo
                .as_deref()
                .filter(|n| !n.is_empty())
                .unwrap_or(&nome);
            let tipo = if a.tipo.is_empty() {
                "application/octet-stream"
            } else {
                &a.tipo
            };
            c.execute(
                "INSERT INTO section_images (section_id, order_index, original_name, mime, size_bytes, original_path, translated_path,
                 status, translation_status, selected_for_processing, source_lang, target_lang, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, NULL, 'queued', 'pending', 1, ?, ?, ?, ?)",
                params![
                    secao,
                    i as i64,
                    original,
                    tipo,
                    a.dados.len() as i64,
                    caminho.to_string_lossy(),
                    l.origem,
                    l.destino,
                    agora,
                    agora
                ],
            )?;
        }
        c.execute(
            "UPDATE sections SET updated_at = ? WHERE id = ?",
            params![agora, secao],
        )?;
        Ok(())
    };
    if let Err(e) = gravar() {
        let _ = c.execute("DELETE FROM sections WHERE id = ?", [secao]);
        let _ = std::fs::remove_dir_all(pasta(dados, secao));
        return Err(e);
    }
    Ok(secao)
}

// ---------- Ler, renomear, apagar ----------

fn existe(c: &Connection, secao: f64, usuario: i64) -> Res<bool> {
    Ok(c.query_row(
        "SELECT id FROM sections WHERE id = ? AND user_id = ?",
        params![secao, usuario],
        |_| Ok(()),
    )
    .optional()?
    .is_some())
}

/// `getSectionDetail`.
pub fn detalhe(c: &Connection, secao: i64, usuario: i64) -> Res<Option<Value>> {
    let s = c
        .query_row(
            "SELECT * FROM sections WHERE id = ? AND user_id = ?",
            [secao, usuario],
            linha,
        )
        .optional()?;
    let Some(s) = s else { return Ok(None) };
    let mut st =
        c.prepare("SELECT * FROM section_images WHERE section_id = ? ORDER BY order_index ASC")?;
    let imagens: Vec<Map<String, Value>> =
        st.query_map([secao], linha)?.collect::<Result<_, _>>()?;
    let mut itens_st = c.prepare(
        "SELECT id, det_id, cls_name, conf, x1, y1, x2, y2, ocr_text, translated_text
         FROM section_image_ocr_items WHERE section_image_id = ? ORDER BY id ASC",
    )?;
    let mut saida = Vec::new();
    for img in imagens {
        let itens: Vec<Map<String, Value>> = itens_st
            .query_map([&img["id"]].map(|v| v.as_i64().unwrap_or(0)), linha)?
            .collect::<Result<_, _>>()?;
        let itens: Vec<Value> = itens
            .iter()
            .map(|r| {
                json!({
                    "id": num(&r["id"]),
                    "det_id": num(&r["det_id"]),
                    "cls_name": if verdade(&r["cls_name"]) { Value::from(texto(&r["cls_name"])) } else { Value::Null },
                    "conf": if r["conf"].is_null() { Value::Null } else { num(&r["conf"]) },
                    "box": [num(&r["x1"]), num(&r["y1"]), num(&r["x2"]), num(&r["y2"])],
                    "ocr_text": texto_se(&r["ocr_text"], ""),
                    "translated_text": texto_se(&r["translated_text"], ""),
                })
            })
            .collect();
        let traduzidos = itens.iter().filter(|i| i["translated_text"] != "").count();
        let lingua = |k: &str| {
            if verdade(&img[k]) {
                Value::from(texto(&img[k]))
            } else {
                Value::Null
            }
        };
        let id = num(&img["id"]);
        saida.push(json!({
            "id": id,
            "order_index": num(&img["order_index"]),
            "original_name": texto(&img["original_name"]),
            "mime": texto_se(&img["mime"], "application/octet-stream"),
            "size_bytes": if verdade(&img["size_bytes"]) { num(&img["size_bytes"]) } else { 0.into() },
            "status": texto_se(&img["status"], "queued"),
            "translation_status": texto_se(&img["translation_status"], "pending"),
            "selected_for_processing": verdade(&img["selected_for_processing"]),
            "translation_error": null,
            "translated_mime": null,
            "translated_size_bytes": 0,
            "translated_width": null,
            "translated_height": null,
            "detections_count": itens.len(),
            "elapsed_ms": 0,
            "source_lang": lingua("source_lang"),
            "target_lang": lingua("target_lang"),
            "slowest_stage": null,
            "ocr_cache_url": null,
            "ocr": {
                "total_boxes": itens.len(),
                "translated_boxes": traduzidos,
                "has_boxes": !itens.is_empty(),
                "items": itens,
            },
            "original_url": format!("/api/sections/{secao}/images/{}/original/view", texto(&img["id"])),
            "translated_url": null,
        }));
    }
    Ok(Some(json!({
        "id": num(&s["id"]),
        "name": texto(&s["name"]),
        "status": texto_ou(&s["status"], "completed"),
        "internal_status": texto_ou(&s["internal_status"], "idle"),
        "source_lang": texto_ou(&s["source_lang"], "auto"),
        "target_lang": texto_ou(&s["target_lang"], "pt-BR"),
        "provider_lang": texto_ou(&s["provider_lang"], "google"),
        "include_logs": verdade(&s["include_logs"]),
        "queue": null,
        "public_access": null,
        "created_at": texto(&s["created_at"]),
        "updated_at": texto(&s["updated_at"]),
        "images": saida,
    })))
}

/// `deleteSection`, e a leitura em andamento para junto.
pub fn remover(c: &Connection, dados: &Path, secao: i64, usuario: i64) -> Res<bool> {
    if !existe(c, secao as f64, usuario)? {
        return Ok(false);
    }
    cancelar(secao);
    c.execute("DELETE FROM sections WHERE id = ?", [secao])?;
    let _ = std::fs::remove_dir_all(pasta(dados, secao));
    Ok(true)
}

/// `renameSection` (o id pode vir quebrado do `Number(id)` da rota, e aí não acha nada).
pub fn renomear(c: &Connection, secao: f64, usuario: i64, nome: &str) -> Res<bool> {
    if !existe(c, secao, usuario)? {
        return Ok(false);
    }
    c.execute(
        "UPDATE sections SET name = ?, updated_at = ? WHERE id = ?",
        params![nome, agora(), secao],
    )?;
    Ok(true)
}

/// `getSectionLangs`.
pub fn linguas(c: &Connection, secao: i64, usuario: i64) -> Res<Option<Linguas>> {
    let s = c
        .query_row(
            "SELECT id, source_lang, target_lang, provider_lang FROM sections WHERE id = ? AND user_id = ?",
            [secao, usuario],
            linha,
        )
        .optional()?;
    Ok(s.map(|s| Linguas {
        origem: texto_se(&s["source_lang"], "auto"),
        destino: texto_se(&s["target_lang"], "pt-BR"),
        provedor: texto_se(&s["provider_lang"], "google"),
    }))
}

/// `resetSectionForReprocess`.
pub fn zerar(c: &Connection, secao: i64) -> Res<()> {
    let agora = agora();
    c.execute(
        "UPDATE section_images SET translation_status = 'pending', status = 'queued', translated_path = NULL, updated_at = ? WHERE section_id = ?",
        params![agora, secao],
    )?;
    c.execute(
        "UPDATE sections SET status = 'processing', internal_status = 'queued', updated_at = ? WHERE id = ?",
        params![agora, secao],
    )?;
    Ok(())
}

/// `resolveImageFile`: o arquivo e o tipo, só para o dono e só se o arquivo existe.
pub fn arquivo_da_imagem(
    c: &Connection,
    secao: i64,
    imagem: i64,
    traduzida: bool,
    usuario: i64,
) -> Res<Option<(PathBuf, String)>> {
    let r = c
        .query_row(
            "SELECT i.*, s.user_id FROM section_images i JOIN sections s ON s.id = i.section_id
             WHERE i.id = ? AND i.section_id = ? LIMIT 1",
            [imagem, secao],
            linha,
        )
        .optional()?;
    let Some(r) = r else { return Ok(None) };
    if num(&r["user_id"]).as_f64() != Some(usuario as f64) {
        return Ok(None);
    }
    let traduzido = traduzida && verdade(&r["translated_path"]);
    let caminho = if traduzido {
        &r["translated_path"]
    } else {
        &r["original_path"]
    };
    if !verdade(caminho) {
        return Ok(None);
    }
    let caminho = PathBuf::from(texto(caminho));
    if !caminho.exists() {
        return Ok(None);
    }
    let tipo = if traduzido {
        "image/jpeg".into()
    } else {
        texto_se(&r["mime"], "application/octet-stream")
    };
    Ok(Some((caminho, tipo)))
}

/// `SectionsStatsService.getSectionStats` (sem o `generated_at`, que a rota põe).
pub fn estatisticas(c: &Connection, secao: i64, usuario: i64) -> Res<Option<Value>> {
    let s = c
        .query_row(
            "SELECT id, provider_lang FROM sections WHERE id = ? AND user_id = ? LIMIT 1",
            [secao, usuario],
            linha,
        )
        .optional()?;
    let Some(s) = s.filter(|s| verdade(&s["id"])) else {
        return Ok(None);
    };
    let contas = c.query_row(
        "SELECT COUNT(*) AS total_pages,
           SUM(CASE WHEN selected_for_processing = 1 THEN 1 ELSE 0 END) AS selected_pages,
           SUM(CASE WHEN translation_status IN ('translated','extracted') THEN 1 ELSE 0 END) AS translated_pages,
           SUM(CASE WHEN status = 'completed' THEN 1 ELSE 0 END) AS completed_pages
         FROM section_images WHERE section_id = ?",
        [secao],
        linha,
    )?;
    let ocr = c.query_row(
        "SELECT COUNT(DISTINCT section_image_id) AS ocr_completed_pages, COUNT(*) AS total_detections,
           COALESCE(SUM(LENGTH(COALESCE(ocr_text, ''))), 0) AS total_input_chars,
           COALESCE(SUM(LENGTH(COALESCE(translated_text, ''))), 0) AS total_output_chars
         FROM section_image_ocr_items WHERE section_image_id IN (SELECT id FROM section_images WHERE section_id = ?)",
        [secao],
        linha,
    )?;
    // `Math.max(0, Math.floor(toNum(v)))`.
    let n = |v: &Value| {
        let f = num(v).as_f64().unwrap_or(0.0);
        if f.is_finite() {
            f.floor().max(0.0)
        } else {
            0.0
        }
    };
    let tokens = |v: &Value| numero((n(v) / 4.0 + 0.5).floor());
    Ok(Some(json!({
        "section_id": secao,
        "total_pages": numero(n(&contas["total_pages"])),
        "selected_pages": numero(n(&contas["selected_pages"])),
        "translated_pages": numero(n(&contas["translated_pages"])),
        "ocr_completed_pages": numero(n(&ocr["ocr_completed_pages"])),
        "completed_pages": numero(n(&contas["completed_pages"])),
        "pages_with_elapsed_ms": 0,
        "total_elapsed_minutes": 0,
        "avg_elapsed_seconds_per_page": 0,
        "total_detections": numero(n(&ocr["total_detections"])),
        "provider_lang": texto_ou(&s["provider_lang"], "google"),
        "cost_model": null,
        "estimated_input_tokens": tokens(&ocr["total_input_chars"]),
        "estimated_output_tokens": tokens(&ocr["total_output_chars"]),
        "estimated_input_cost_usd": null,
        "estimated_output_cost_usd": null,
        "estimated_total_cost_usd": null,
        "generated_at": agora(),
    })))
}

// ---------- Preferência e trabalho de OCR guardados ----------

/// `buildPreferenceKey`.
pub fn chave_preferencia(usuario: i64) -> String {
    format!("manga:user-preferences:v1:user:id:{usuario}")
}

/// `isAutoProcessingEnabled`: o valor guardado como está (`?? false`).
pub fn processamento_automatico(c: &Connection, usuario: i64) -> Res<Value> {
    let v = crate::kv::ler_json(c, &chave_preferencia(usuario))?;
    Ok(
        match v.as_ref().and_then(|v| v.get("auto_processing_enabled")) {
            None | Some(Value::Null) => false.into(),
            Some(x) => x.clone(),
        },
    )
}

/// `setAutoProcessingEnabled`.
pub fn gravar_processamento_automatico(c: &Connection, usuario: i64, ligado: bool) -> Res<()> {
    let v = json!({ "auto_processing_enabled": ligado, "updated_at": agora() });
    crate::kv::gravar(
        c,
        &chave_preferencia(usuario),
        &json_js::stringify(&v),
        Some(0),
    )?;
    Ok(())
}

/// `OcrJobsRepository.getJob`, só para as chaves que a fila de OCR cria.
pub fn trabalho(c: &Connection, chave: &str) -> Res<Option<Value>> {
    if !chave.starts_with("local:ocr-job:") {
        return Ok(None);
    }
    Ok(crate::kv::ler_json(c, chave)?)
}

/// `OcrJobsService.enqueueImage`: lê a área na hora (até 10 s) e guarda o trabalho pronto por 1 h.
pub fn enfileirar_ocr(c: &Connection, bytes: &[u8]) -> Result<(String, Value), String> {
    const FILA: &str = "local:ocr-queue";
    let inicio = std::time::Instant::now();
    let sessoes = crate::fila::leitura().sessoes().map_err(|e| e.0)?;
    let leitor = crate::leitura::pagina::Leitor::novo(&sessoes, "auto");
    let (texto, erros) = crate::desempenho::ritmo::VAGAS_OCR
        .com_vaga(crate::desempenho::ritmo::ritmo(), || {
            leitor.texto_de_bytes(bytes, 10.0)
        })
        .map_err(|e| e.0)?;
    let id = uuid4();
    let chave = format!("local:ocr-job:{id}");
    let job = json!({
        "job_id": id,
        "status": "done",
        "extracted_text": texto,
        "elapsed_ms": inicio.elapsed().as_millis() as u64,
        "timeout_sec": 10,
        "ocr_variant_best": "node-onnx-recognition",
        "ocr_error": erros,
        "created_at": iso(agora_ms()),
        "queue_key": FILA,
    });
    crate::kv::gravar(c, &chave, &json_js::stringify(&job), Some(3600))
        .map_err(|e| e.to_string())?;
    Ok((chave, job))
}

/// `crypto.randomUUID()`.
fn uuid4() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("gerador aleatório do sistema");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

// ---------- Ler e traduzir as páginas ----------

static VEZES: LazyLock<Mutex<HashMap<i64, Cancelar>>> = LazyLock::new(Default::default);
static TRAVAS: LazyLock<Mutex<HashMap<i64, Arc<Mutex<()>>>>> = LazyLock::new(Default::default);

/// Uma nova vez de processar a seção: a anterior, se ainda roda, é cancelada.
pub fn vez(secao: i64) -> Cancelar {
    let novo = Cancelar::default();
    if let Some(velho) = travar(&VEZES).insert(secao, novo.clone()) {
        velho.cancelar();
    }
    novo
}

/// Para a leitura em andamento da seção (D-023).
pub fn cancelar(secao: i64) {
    if let Some(v) = travar(&VEZES).remove(&secao) {
        v.cancelar();
    }
}

fn soltar(secao: i64, sinal: &Cancelar) {
    let mut g = travar(&VEZES);
    if g.get(&secao).is_some_and(|v| Arc::ptr_eq(&v.0, &sinal.0)) {
        g.remove(&secao);
    }
}

fn marcar(c: &Connection, imagem: i64, status: &str, traducao: &str) -> rusqlite::Result<usize> {
    c.execute(
        "UPDATE section_images SET status = ?, translation_status = ?, updated_at = ? WHERE id = ?",
        params![status, traducao, agora(), imagem],
    )
}

fn estado(
    c: &Connection,
    secao: i64,
    status: Option<&str>,
    interno: &str,
) -> rusqlite::Result<usize> {
    match status {
        Some(s) => c.execute(
            "UPDATE sections SET status = ?, internal_status = ?, updated_at = ? WHERE id = ?",
            params![s, interno, agora(), secao],
        ),
        None => c.execute(
            "UPDATE sections SET internal_status = ?, updated_at = ? WHERE id = ?",
            params![interno, agora(), secao],
        ),
    }
}

/// `processSection`: até 10 páginas ao mesmo tempo; o banco só fica preso a cada comando.
/// Cancelada, para de pegar páginas e devolve à fila a que falhou por isso.
pub fn processar(
    banco: &Mutex<Connection>,
    secao: i64,
    l: &Linguas,
    sinal: &Cancelar,
    ocr: impl Fn(&[u8]) -> Result<Vec<Deteccao>, String> + Sync,
    traduzir: impl Fn(&[String], &str, &str) -> Result<Vec<String>, String> + Sync,
) {
    let tudo = || -> rusqlite::Result<()> {
        estado(&travar(banco), secao, None, "processing")?;
        let pendentes: Vec<(i64, String)> = {
            let c = travar(banco);
            let mut st = c.prepare(
                "SELECT id, original_path FROM section_images WHERE section_id = ? AND translation_status = 'pending' ORDER BY order_index ASC",
            )?;
            st.query_map([secao], |r| {
                Ok((
                    r.get(0)?,
                    r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                ))
            })?
            .collect::<Result<_, _>>()?
        };
        let proxima = AtomicUsize::new(0);
        let pagina = |imagem: i64, caminho: &str| -> Result<(), String> {
            marcar(&travar(banco), imagem, "processing", "translating")
                .map_err(|e| e.to_string())?;
            if caminho.is_empty() {
                return Err("Arquivo original não encontrado.".into());
            }
            let bytes = std::fs::read(caminho).map_err(|_| "Arquivo original não encontrado.")?;
            let deteccoes = ocr(&bytes)?;
            let textos: Vec<(usize, String)> = deteccoes
                .iter()
                .enumerate()
                .filter_map(|(i, d)| {
                    let t = json_js::trim(&d.ocr_text);
                    (!t.is_empty()).then(|| (i, t.to_string()))
                })
                .collect();
            let traducoes = if textos.is_empty() {
                vec![]
            } else {
                let so: Vec<String> = textos.iter().map(|(_, t)| t.clone()).collect();
                traduzir(&so, &l.origem, &l.destino)?
            };
            let mapa: HashMap<usize, String> = textos
                .into_iter()
                .enumerate()
                .map(|(pos, (i, t))| {
                    let tr = traducoes.get(pos).filter(|s| !s.is_empty()).cloned();
                    (i, tr.unwrap_or(t))
                })
                .collect();
            let c = travar(banco);
            crate::leitura::pagina::substituir_itens(&c, imagem, &deteccoes, &mapa)
                .map_err(|e| e.to_string())?;
            marcar(&c, imagem, "completed", "extracted").map_err(|e| e.to_string())?;
            Ok(())
        };
        std::thread::scope(|s| {
            for _ in 0..pendentes.len().clamp(1, 10) {
                s.spawn(|| {
                    while !sinal.cancelado() {
                        let Some((imagem, caminho)) =
                            pendentes.get(proxima.fetch_add(1, Ordering::Relaxed))
                        else {
                            break;
                        };
                        if pagina(*imagem, caminho).is_err() {
                            let c = travar(banco);
                            let _ = if sinal.cancelado() {
                                marcar(&c, *imagem, "queued", "pending")
                            } else {
                                marcar(&c, *imagem, "error", "failed")
                            };
                        }
                    }
                });
            }
        });
        // Cancelada por uma vez nova, quem escreve o fim é a nova.
        if sinal.cancelado() && travar(&VEZES).contains_key(&secao) {
            return Ok(());
        }
        let c = travar(banco);
        let faltam: i64 = c.query_row(
            "SELECT COUNT(*) FROM section_images WHERE section_id = ? AND translation_status NOT IN ('translated','extracted','failed')",
            [secao],
            |r| r.get(0),
        )?;
        estado(
            &c,
            secao,
            Some(if faltam == 0 { "completed" } else { "partial" }),
            "idle",
        )?;
        Ok(())
    };
    if tudo().is_err() {
        let _ = estado(&travar(banco), secao, None, "idle");
    }
}

/// `processSection` com os modelos de verdade: OCR nas vagas de leitura, tradução pelo tradutor
/// das obras. Uma vez nova espera a anterior (cancelada) terminar.
pub fn processar_de_verdade(
    banco: &Mutex<Connection>,
    tradutor: &crate::traducao::Tradutor,
    secao: i64,
    l: &Linguas,
    sinal: &Cancelar,
) {
    let trava = travar(&TRAVAS).entry(secao).or_default().clone();
    {
        let _vez = travar(&trava);
        let ocr = |bytes: &[u8]| -> Result<Vec<Deteccao>, String> {
            let sessoes = crate::fila::leitura().sessoes().map_err(|e| e.0)?;
            let leitor = crate::leitura::pagina::Leitor::novo(&sessoes, "auto");
            crate::desempenho::ritmo::VAGAS_OCR
                .com_vaga(crate::desempenho::ritmo::ritmo(), || {
                    leitor.ler_pagina(bytes)
                })
                .map_err(|e| e.0)
        };
        let traduzir = |textos: &[String], origem: &str, destino: &str| {
            tradutor
                .traduzir(textos, origem, destino, None, sinal)
                .map(|r| r.traducoes)
                .map_err(|e| e.to_string())
        };
        processar(banco, secao, l, sinal, ocr, traduzir);
    }
    soltar(secao, sinal);
    let mut travas = travar(&TRAVAS);
    if travas
        .get(&secao)
        .is_some_and(|t| Arc::strong_count(t) == 1)
    {
        travas.remove(&secao);
    }
}

/// `extractText` de uma imagem solta (`/api/translate/extract`), com `recover=1` opcional.
pub fn extrair(
    bytes: &[u8],
    lingua: &str,
    recuperar: bool,
) -> Result<((usize, usize), Vec<Deteccao>), String> {
    let medidas = imagesize::blob_size(bytes).map_err(|e| e.to_string())?;
    let sessoes = crate::fila::leitura().sessoes().map_err(|e| e.0)?;
    let leitor = crate::leitura::pagina::Leitor::novo(&sessoes, lingua);
    crate::desempenho::ritmo::VAGAS_OCR
        .com_vaga(crate::desempenho::ritmo::ritmo(), || {
            let d = leitor.ler_pagina(bytes)?;
            if recuperar {
                leitor.recuperar(bytes, d)
            } else {
                Ok(d)
            }
        })
        .map(|d| ((medidas.width, medidas.height), d))
        .map_err(|e| e.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste::banco;

    /// Banco com dois usuários; a próxima seção ganha o id `primeiro` (o mapa de vezes é global).
    fn base(primeiro: i64) -> Connection {
        let c = banco();
        c.execute_batch(&format!(
            "INSERT INTO users(id,name,email,password_hash,created_at,updated_at) VALUES (1,'u','u@x','h','t','t'),(2,'v','v@x','h','t','t');
             INSERT INTO sections(id,user_id,name,created_at,updated_at) VALUES ({},2,'x','t','t');",
            primeiro - 1
        ))
        .unwrap();
        c
    }

    fn temporaria(nome: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("koma-secoes-{nome}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn parte(nome: &str, dados: &[u8]) -> envio::Parte {
        envio::Parte {
            nome: "files".into(),
            arquivo: Some(nome.into()),
            tipo: "image/png".into(),
            dados: dados.to_vec(),
        }
    }

    fn linguas() -> Linguas {
        Linguas {
            origem: "auto".into(),
            destino: "pt-BR".into(),
            provedor: "kpassword".into(),
        }
    }

    fn deteccao(texto: &str) -> Deteccao {
        Deteccao {
            det_id: 0,
            cls_name: "text_bubble".into(),
            conf: 0.9,
            caixa: [1.0, 2.0, 30.0, 40.0],
            ocr_text: texto.into(),
            ocr_error: String::new(),
            linhas: None,
            background: None,
            foreground: None,
            extras: Map::new(),
        }
    }

    #[test]
    fn criar_ver_renomear_apagar() {
        let c = base(100_000);
        let dados = temporaria("criar");
        let (a, b) = (
            parte("../../fora.PNG", b"um"),
            parte("/etc/passwd", b"dois"),
        );
        let id = criar(&c, &dados, 1, "Minha", &linguas(), &[&a, &b]).unwrap();
        let imagens = pasta(&dados, id).join("images");
        assert_eq!(std::fs::read(imagens.join("0001.png")).unwrap(), b"um");
        assert_eq!(std::fs::read(imagens.join("0002.bin")).unwrap(), b"dois");
        assert_eq!(std::fs::read_dir(&imagens).unwrap().count(), 2);
        assert!(!dados.join("fora.PNG").exists());

        let d = detalhe(&c, id, 1).unwrap().unwrap();
        assert_eq!(d["status"], "processing");
        assert_eq!(d["internal_status"], "queued");
        assert_eq!(d["images"][0]["original_name"], "../../fora.PNG");
        assert_eq!(d["images"][1]["size_bytes"], 4);
        assert_eq!(d["images"][1]["ocr"]["has_boxes"], false);
        assert_eq!(detalhe(&c, id, 2).unwrap(), None);

        let (caminho, tipo) =
            arquivo_da_imagem(&c, id, d["images"][0]["id"].as_i64().unwrap(), true, 1)
                .unwrap()
                .unwrap();
        assert_eq!(
            (caminho, tipo.as_str()),
            (imagens.join("0001.png"), "image/png")
        );
        assert_eq!(arquivo_da_imagem(&c, id, 1, false, 2).unwrap(), None);

        assert!(renomear(&c, id as f64, 1, "Outro").unwrap());
        assert!(!renomear(&c, id as f64 + 0.5, 1, "x").unwrap());
        assert!(!renomear(&c, id as f64, 2, "x").unwrap());
        assert_eq!(detalhe(&c, id, 1).unwrap().unwrap()["name"], "Outro");

        let e = estatisticas(&c, id, 1).unwrap().unwrap();
        assert_eq!(
            (e["total_pages"].as_i64(), e["provider_lang"].as_str()),
            (Some(2), Some("kpassword"))
        );
        assert_eq!(estatisticas(&c, id, 2).unwrap(), None);

        assert!(!remover(&c, &dados, id, 2).unwrap());
        assert!(remover(&c, &dados, id, 1).unwrap());
        assert!(!pasta(&dados, id).exists());
        assert_eq!(detalhe(&c, id, 1).unwrap(), None);
        let _ = std::fs::remove_dir_all(dados);
    }

    #[test]
    fn processar_le_traduz_e_marca() {
        let c = base(200_000);
        let dados = temporaria("processar");
        let partes: Vec<envio::Parte> = (0..3).map(|i| parte("p.png", &[i])).collect();
        let refs: Vec<&envio::Parte> = partes.iter().collect();
        let id = criar(&c, &dados, 1, "S", &linguas(), &refs).unwrap();
        let banco = Mutex::new(c);
        let sinal = vez(id);
        processar(
            &banco,
            id,
            &linguas(),
            &sinal,
            |b| match b[0] {
                0 => Ok(vec![deteccao("  Hello "), deteccao(" ")]),
                1 => Ok(vec![deteccao("Bye")]),
                _ => Err("ruim".into()),
            },
            |t, o, d| {
                assert_eq!((o, d), ("auto", "pt-BR"));
                Ok(t.iter()
                    .map(|x| {
                        if x == "Bye" {
                            String::new()
                        } else {
                            format!("[{x}]")
                        }
                    })
                    .collect())
            },
        );
        soltar(id, &sinal);
        let c = travar(&banco);
        let d = detalhe(&c, id, 1).unwrap().unwrap();
        assert_eq!(d["status"], "completed");
        assert_eq!(d["internal_status"], "idle");
        let img = &d["images"];
        assert_eq!(img[0]["translation_status"], "extracted");
        assert_eq!(img[0]["ocr"]["items"][0]["translated_text"], "[Hello]");
        assert_eq!(img[0]["ocr"]["items"][0]["box"], json!([1, 2, 30, 40]));
        assert_eq!(img[0]["ocr"]["items"][1]["translated_text"], "");
        assert_eq!(img[1]["ocr"]["items"][0]["translated_text"], "Bye");
        assert_eq!(
            (
                img[2]["status"].as_str(),
                img[2]["translation_status"].as_str()
            ),
            (Some("error"), Some("failed"))
        );
        let e = estatisticas(&c, id, 1).unwrap().unwrap();
        assert_eq!(e["total_detections"], 3);
        assert_eq!(e["estimated_output_tokens"], 3); // "[Hello]" + "Bye" = 10 letras, Math.round(2.5)
        let _ = std::fs::remove_dir_all(dados);
    }

    #[test]
    fn cancelar_para_e_devolve_a_fila() {
        let c = base(300_000);
        let dados = temporaria("cancelar");
        let partes: Vec<envio::Parte> = (0..30).map(|i| parte("p.png", &[i])).collect();
        let refs: Vec<&envio::Parte> = partes.iter().collect();
        let id = criar(&c, &dados, 1, "S", &linguas(), &refs).unwrap();
        let banco = Mutex::new(c);
        let sinal = vez(id);
        processar(
            &banco,
            id,
            &linguas(),
            &sinal,
            |_| Ok(vec![deteccao("a")]),
            |_, _, _| {
                cancelar(id);
                Err("cancelada".into())
            },
        );
        let c = travar(&banco);
        let (pendentes, falhas): (i64, i64) = c
            .query_row(
                "SELECT SUM(translation_status='pending'), SUM(translation_status='failed') FROM section_images WHERE section_id = ?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((pendentes, falhas), (30, 0));
        let d = detalhe(&c, id, 1).unwrap().unwrap();
        assert_eq!(
            (d["status"].as_str(), d["internal_status"].as_str()),
            (Some("partial"), Some("idle"))
        );
        assert!(!travar(&VEZES).contains_key(&id));
        let _ = std::fs::remove_dir_all(dados);
    }

    #[test]
    fn vez_nova_cancela_a_velha() {
        let a = vez(-7);
        let b = vez(-7);
        assert!(a.cancelado() && !b.cancelado());
        soltar(-7, &a);
        assert!(travar(&VEZES).contains_key(&-7));
        soltar(-7, &b);
        assert!(!travar(&VEZES).contains_key(&-7));
        cancelar(-7);
    }

    #[test]
    fn preferencia_e_trabalho() {
        let c = banco();
        assert_eq!(processamento_automatico(&c, 1).unwrap(), json!(false));
        gravar_processamento_automatico(&c, 1, true).unwrap();
        assert_eq!(processamento_automatico(&c, 1).unwrap(), json!(true));
        crate::kv::gravar(&c, "outra", r#"{"status":"done"}"#, Some(0)).unwrap();
        crate::kv::gravar(&c, "local:ocr-job:x", r#"{"status":"done"}"#, Some(0)).unwrap();
        assert_eq!(trabalho(&c, "outra").unwrap(), None);
        assert_eq!(
            trabalho(&c, "local:ocr-job:x").unwrap(),
            Some(json!({"status":"done"}))
        );
    }

    #[test]
    #[ignore = "precisa dos modelos de leitura instalados"]
    fn extrair_com_os_modelos() {
        let png =
            std::fs::read(std::env::var("KOMA_PAGINA").expect("KOMA_PAGINA=<página.png>")).unwrap();
        assert!(!extrair(&png, "auto", false).unwrap().1.is_empty());
    }

    #[test]
    #[ignore = "precisa dos modelos de leitura instalados"]
    fn ocr_da_area_guarda_o_trabalho() {
        let png = std::fs::read(std::env::var("KOMA_AREA").expect("KOMA_AREA=<área.png>")).unwrap();
        let c = banco();
        let (chave, job) = enfileirar_ocr(&c, &png).unwrap();
        assert!(!job["extracted_text"].as_str().unwrap().is_empty());
        assert_eq!(
            trabalho(&c, &chave).unwrap().unwrap()["job_id"],
            job["job_id"]
        );
    }
}
