//! Baixar as páginas de um capítulo: `prepare(chapter, signal, true)` (§5.6), o caminho de erro
//! (§5.7) e a troca de versão `alternate` (§4.4). Parte G.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Map, Value};

use super::rede::{self, Corpo, Opcoes};
use super::{Cancelar, Capitulo, Codigo, ErroFonte, Ordem, Pagina, Resultado, registro};
use crate::banco::{agora_ms, iso};

/// `PREFETCH_PAGES`: quantas páginas seguintes já vão sendo baixadas.
const ADIANTADAS: usize = 5;
/// `MAX_VERSION_ATTEMPTS`.
const MAX_VERSOES: i64 = 6;
/// `missingPage()`: o aviso que entra no lugar de uma página vazia, desenhado uma vez pela ponte
/// a partir do mesmo SVG, para os bytes serem os mesmos.
static INDISPONIVEL: &[u8] = include_bytes!("pagina-indisponivel.png");

/// `SAME_LANGUAGE_SQL` de `@/lib/languages`.
pub(crate) const MESMA_LINGUA_SQL: &str = "(lower(c.language)=w.target_language OR (instr(w.target_language,'-')=0 AND lower(c.language) LIKE w.target_language||'-%'))";

type Baixar = Arc<dyn Fn(&str, &Cancelar) -> Resultado<Corpo> + Send + Sync>;
type Listar<'a> = &'a dyn Fn(&str, &Cancelar) -> Resultado<Vec<Pagina>>;
type Buscas = HashMap<i64, Option<JoinHandle<Resultado<Corpo>>>>;

/// O que derruba a preparação: um `SourceError` ou qualquer outra coisa (banco, disco, imagem
/// ilegível), que vira a mensagem genérica.
#[derive(Debug)]
enum Falha {
    Fonte(ErroFonte),
    Outra,
}

impl From<ErroFonte> for Falha {
    fn from(e: ErroFonte) -> Self {
        Falha::Fonte(e)
    }
}
impl From<rusqlite::Error> for Falha {
    fn from(_: rusqlite::Error) -> Self {
        Falha::Outra
    }
}
impl From<std::io::Error> for Falha {
    fn from(_: std::io::Error) -> Self {
        Falha::Outra
    }
}

pub(crate) struct Cap {
    pub(crate) id: i64,
    pub(crate) work_id: i64,
    pub(crate) source_id: String,
    pub(crate) title: String,
    pub(crate) number: Option<String>,
    pub(crate) language: String,
    pub(crate) section_id: Option<i64>,
    pub(crate) attempts: i64,
}

pub(crate) struct Obra {
    pub(crate) id: i64,
    pub(crate) user_id: i64,
    pub(crate) title: String,
    pub(crate) paused: bool,
    pub(crate) alvo: String,
}

pub(crate) struct Pag {
    pub(crate) id: i64,
    pub(crate) page_index: i64,
    pub(crate) source_file: String,
    pub(crate) image_id: Option<i64>,
    pub(crate) state: String,
    pub(crate) ocr: bool,
}

pub(crate) fn trava(banco: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    banco.lock().unwrap_or_else(|e| e.into_inner())
}

/// `sameLanguage` de `@/lib/languages`.
pub(crate) fn mesma_lingua(lingua: &str, alvo: &str) -> bool {
    let (l, a) = (lingua.to_lowercase(), alvo.to_lowercase());
    l == a || (!a.contains('-') && l.starts_with(&format!("{a}-")))
}

/// `targetInfo(code).code`.
fn codigo_do_alvo(alvo: &str) -> &'static str {
    let n = alvo.to_lowercase();
    ["pt-br", "en", "es", "fr", "de", "it"]
        .into_iter()
        .find(|c| *c == n || (n == "pt" && *c == "pt-br"))
        .unwrap_or("pt-br")
}

pub(crate) fn ler_cap(c: &Connection, id: i64) -> rusqlite::Result<Option<Cap>> {
    c.query_row(
        "SELECT id,work_id,source_id,title,number,language,section_id,attempts FROM work_chapters WHERE id=?",
        [id],
        |r| {
            Ok(Cap {
                id: r.get(0)?,
                work_id: r.get(1)?,
                source_id: r.get(2)?,
                title: r.get(3)?,
                number: r.get(4)?,
                language: r.get(5)?,
                section_id: r.get(6)?,
                attempts: r.get(7)?,
            })
        },
    )
    .optional()
}

pub(crate) fn ler_obra(c: &Connection, id: i64) -> rusqlite::Result<Option<Obra>> {
    c.query_row(
        "SELECT id,user_id,title,paused,target_language FROM works WHERE id=?",
        [id],
        |r| {
            Ok(Obra {
                id: r.get(0)?,
                user_id: r.get(1)?,
                title: r.get(2)?,
                paused: r.get::<_, i64>(3)? != 0,
                alvo: r.get(4)?,
            })
        },
    )
    .optional()
}

pub(crate) fn ler_paginas(c: &Connection, capitulo: i64) -> rusqlite::Result<Vec<Pag>> {
    c.prepare(
        "SELECT id,page_index,source_file,image_id,state,ocr_json FROM work_pages WHERE chapter_id=? ORDER BY page_index",
    )?
    .query_map([capitulo], |r| {
        Ok(Pag {
            id: r.get(0)?,
            page_index: r.get(1)?,
            source_file: r.get(2)?,
            image_id: r.get(3)?,
            state: r.get(4)?,
            // `page.ocr_json` como verdade do JS: nulo e texto vazio são falsos.
            ocr: r.get::<_, Option<String>>(5)?.is_some_and(|s| !s.is_empty()),
        })
    })?
    .collect()
}

/// `repository.stage(workId, stage, message)`.
pub(crate) fn estagio(
    c: &Connection,
    obra: i64,
    estagio: &str,
    mensagem: &str,
) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE works SET stage=?,message=?,updated_at=? WHERE id=?",
        params![estagio, mensagem, iso(agora_ms()), obra],
    )
    .map(|_| ())
}

/// `repository.chapterStage(id, state, message, retryAfter)`.
pub(crate) fn estagio_cap(
    c: &Connection,
    capitulo: i64,
    estado: &str,
    mensagem: &str,
    depois: i64,
) -> rusqlite::Result<()> {
    c.execute(
        // Cancelado pela pessoa (`skipped`) no meio do trabalho: a fila não traz de volta.
        "UPDATE work_chapters SET state=?,message=?,retry_after=?,updated_at=? WHERE id=? AND state<>'skipped'",
        params![estado, mensagem, depois, iso(agora_ms()), capitulo],
    )
    .map(|_| ())
}

/// Obra pausada ou capítulo cancelado pela pessoa: o trabalho dele para na próxima página.
pub(crate) fn parar_capitulo(c: &Connection, obra: i64, capitulo: i64) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT w.paused<>0 OR ch.state='skipped' FROM works w JOIN work_chapters ch ON ch.work_id=w.id WHERE w.id=? AND ch.id=?",
        [obra, capitulo],
        |r| r.get(0),
    )
    .optional()
    .map(|p| p.unwrap_or(false))
}

/// `sections.setSectionStatus(id, {status, internalStatus: 'idle'})`.
pub(crate) fn estado_secao(c: &Connection, secao: i64, estado: &str) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE sections SET status = ?, internal_status = ?, updated_at = ? WHERE id = ?",
        params![estado, "idle", iso(agora_ms()), secao],
    )
    .map(|_| ())
}

/// `sections.markImageCompleted(id)`.
pub(crate) fn imagem_pronta(c: &Connection, imagem: i64) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE section_images SET status = 'completed', translation_status = 'extracted', updated_at = ? WHERE id = ?",
        params![iso(agora_ms()), imagem],
    )
    .map(|_| ())
}

/// `repository.pageReady(id, message)`.
pub(crate) fn pagina_pronta(c: &Connection, pagina: i64, mensagem: &str) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE work_pages SET state='ready',message=? WHERE id=?",
        params![mensagem, pagina],
    )
    .map(|_| ())
}

/// `repository.downloaded(pageId, imageId, width, height)`.
fn baixada(c: &Connection, pagina: i64, imagem: i64, w: i64, h: i64) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE work_pages SET image_id=?,width=?,height=?,state='ocr' WHERE id=?",
        params![imagem, w, h, pagina],
    )
    .map(|_| ())
}

fn imagem_da_ordem(
    c: &Connection,
    secao: i64,
    ordem: i64,
) -> rusqlite::Result<Option<(i64, String)>> {
    c.query_row(
        "SELECT id,original_path FROM section_images WHERE section_id=? AND order_index=?",
        params![secao, ordem],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

/// O `sharp(...).metadata()` que a ponte confere antes de guardar: só JPEG, PNG e WebP passam (o
/// AVIF chega como `heif` no sharp e cai fora). Devolve o formato e as medidas.
fn conferir_imagem(bytes: &[u8]) -> Result<(&'static str, i64, i64), Falha> {
    use imagesize::ImageType;
    let tipo = imagesize::image_type(bytes).map_err(|_| Falha::Outra)?;
    let medidas = imagesize::blob_size(bytes).map_err(|_| Falha::Outra)?;
    let formato = match tipo {
        ImageType::Jpeg => Some("jpeg"),
        ImageType::Png => Some("png"),
        ImageType::Webp => Some("webp"),
        _ => None,
    };
    match formato {
        Some(f) if medidas.width > 0 && medidas.height > 0 => {
            Ok((f, medidas.width as i64, medidas.height as i64))
        }
        _ => Err(ErroFonte::novo("A página recebida não é uma imagem compatível.").into()),
    }
}

/// `path.extname(name).trim().toLowerCase()`, ou `.bin` sem extensão ou com mais de 10 letras.
fn extensao(nome: &str) -> String {
    let base = nome.rsplit('/').next().unwrap_or(nome);
    let ext = match base.rfind('.') {
        Some(i) if base[..i].chars().any(|c| c != '.') => &base[i..],
        _ => "",
    };
    let ext = ext.trim().to_lowercase();
    // Diferente da ponte só em nomes estranhos: `\` ou `:` viram fluxos ou falhas no Windows.
    let estranho = ext[1.min(ext.len())..]
        .chars()
        .any(|c| !c.is_alphanumeric());
    if ext.is_empty() || estranho || ext.encode_utf16().count() > 10 {
        ".bin".into()
    } else {
        ext
    }
}

/// `sections.appendImagesToSection(userId, sectionId, [page])`: grava o arquivo e a linha. Não
/// faz nada quando a seção não é deste usuário (a releitura depois falha, como na ponte).
fn acrescentar(
    c: &Connection,
    dados: &Path,
    usuario: i64,
    secao: i64,
    nome: &str,
    mime: &str,
    bytes: &[u8],
) -> Result<(), Falha> {
    let linguas = c
        .query_row(
            "SELECT id, source_lang, target_lang, provider_lang FROM sections WHERE id = ? AND user_id = ?",
            params![secao, usuario],
            |r| Ok((r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?)),
        )
        .optional()?;
    let Some((origem, destino)) = linguas else {
        return Ok(());
    };
    let origem = origem
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "auto".into());
    let destino = destino
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "pt-BR".into());
    let inicio: i64 = c.query_row(
        "SELECT COUNT(*) as count FROM section_images WHERE section_id = ?",
        [secao],
        |r| r.get(0),
    )?;
    let agora = iso(agora_ms());
    let pasta = dados
        .join("sections")
        .join(secao.to_string())
        .join("images");
    std::fs::create_dir_all(&pasta)?;
    let arquivo = format!("{:04}{}", inicio + 1, extensao(nome));
    let caminho = pasta.join(&arquivo);
    std::fs::write(&caminho, bytes)?;
    c.execute(
        "INSERT INTO section_images (section_id, order_index, original_name, mime, size_bytes, original_path, translated_path, status, translation_status, selected_for_processing, source_lang, target_lang, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, NULL, 'queued', 'pending', 1, ?, ?, ?, ?)",
        params![
            secao,
            inicio,
            if nome.is_empty() { arquivo.as_str() } else { nome },
            mime,
            bytes.len() as i64,
            caminho.to_string_lossy(),
            origem,
            destino,
            agora,
            agora
        ],
    )?;
    c.execute(
        "UPDATE sections SET updated_at = ? WHERE id = ?",
        params![agora, secao],
    )?;
    Ok(())
}

/// `sections.createSectionWithImages(userId, {...}, [])` + `repository.section(chapter, id)`.
fn criar_secao(
    c: &Connection,
    dados: &Path,
    obra: &Obra,
    cap: &Cap,
    secao: &mut Option<i64>,
) -> Result<(), Falha> {
    let rotulo = match cap.number.as_deref().filter(|n| !n.is_empty()) {
        Some(n) => format!("Capítulo {n}"),
        None if !cap.title.is_empty() => cap.title.clone(),
        None => "Especial".into(),
    };
    let agora = iso(agora_ms());
    c.execute(
        "INSERT INTO sections (user_id, name, priority, status, internal_status, source_lang, target_lang, provider_lang, include_logs, created_at, updated_at) VALUES (?, ?, 10, 'processing', 'queued', ?, ?, ?, 0, ?, ?)",
        params![
            obra.user_id,
            format!("{} — {rotulo}", obra.title),
            cap.language,
            codigo_do_alvo(&obra.alvo),
            "kpassword",
            agora,
            agora
        ],
    )?;
    let id = c.last_insert_rowid();
    *secao = Some(id);
    std::fs::create_dir_all(dados.join("sections").join(id.to_string()).join("images"))?;
    c.execute(
        "UPDATE sections SET updated_at = ? WHERE id = ?",
        params![iso(agora_ms()), id],
    )?;
    c.execute(
        "UPDATE work_chapters SET section_id=? WHERE id=?",
        params![id, cap.id],
    )?;
    Ok(())
}

/// `WorkAutomation.prepare(chapter, signal, downloadOnly = true)`. Erros viram estado no banco.
/// Fora do idioma de destino, cada página baixada já passa pelo OCR (`recognize`).
pub fn preparar(
    banco: &Mutex<Connection>,
    dados: &Path,
    capitulo: i64,
    cancelar: &Cancelar,
    ocr: &dyn crate::fila::Ocr,
) {
    let baixar: Baixar = Arc::new(|url, c| rede::bytes(url, true, c, &Opcoes::default()));
    preparar_com(
        banco,
        dados,
        capitulo,
        cancelar,
        ocr,
        &registro::paginas,
        baixar,
    );
}

fn preparar_com(
    banco: &Mutex<Connection>,
    dados: &Path,
    capitulo: i64,
    cancelar: &Cancelar,
    ocr: &dyn crate::fila::Ocr,
    listar: Listar,
    baixar: Baixar,
) {
    let lidos = {
        let c = trava(banco);
        ler_cap(&c, capitulo).and_then(|cap| match cap {
            Some(cap) => Ok(ler_obra(&c, cap.work_id)?.map(|o| (cap, o))),
            None => Ok(None),
        })
    };
    let Ok(Some((cap, obra))) = lidos else {
        return;
    };
    if obra.paused {
        return;
    }
    let alvo = if obra.alvo.is_empty() {
        "pt-br"
    } else {
        obra.alvo.as_str()
    };
    let pt = mesma_lingua(&cap.language, alvo);
    let mut secao = cap.section_id;
    let tarefa = Tarefa {
        banco,
        dados,
        cap: &cap,
        obra: &obra,
        pt,
        cancelar,
        ocr,
    };
    if let Err(f) = tarefa.executar(listar, baixar, &mut secao) {
        // Se o banco também falhar aqui não há a quem avisar; a próxima volta tenta de novo.
        let _ = tarefa.falhou(secao, f);
    }
}

struct Tarefa<'a> {
    banco: &'a Mutex<Connection>,
    dados: &'a Path,
    cap: &'a Cap,
    obra: &'a Obra,
    pt: bool,
    cancelar: &'a Cancelar,
    ocr: &'a dyn crate::fila::Ocr,
}

impl Tarefa<'_> {
    /// O `guard()` da ponte: cancelada, obra pausada ou capítulo cancelado pela pessoa
    /// (obra apagada não conta como pausada).
    fn guarda(&self) -> Result<(), Falha> {
        let pausada = parar_capitulo(&trava(self.banco), self.obra.id, self.cap.id)?;
        if self.cancelar.cancelado() || pausada {
            Err(ErroFonte::pausado().into())
        } else {
            Ok(())
        }
    }

    fn executar(
        &self,
        listar: Listar,
        baixar: Baixar,
        secao: &mut Option<i64>,
    ) -> Result<(), Falha> {
        let (cap, obra) = (self.cap, self.obra);
        self.guarda()?;
        let guardadas = {
            let c = trava(self.banco);
            estagio(&c, obra.id, "downloading", "")?;
            estagio_cap(&c, cap.id, "downloading", "", 0)?;
            ler_paginas(&c, cap.id)?
        };
        let paginas: Vec<Pagina> =
            if !guardadas.is_empty() && guardadas.iter().all(|p| p.image_id.is_some()) {
                guardadas
                    .iter()
                    .map(|p| Pagina {
                        name: p.source_file.clone(),
                        url: String::new(),
                    })
                    .collect()
            } else {
                listar(&cap.source_id, self.cancelar)?
            };
        self.guarda()?;
        let mudou = guardadas.len() != paginas.len()
            || guardadas.iter().any(|p| {
                paginas.get(p.page_index as usize).map(|x| x.name.as_str())
                    != Some(p.source_file.as_str())
            });
        if !guardadas.is_empty() && mudou {
            return Err(ErroFonte::novo(
                "A fonte alterou as páginas deste capítulo. Os arquivos já obtidos foram preservados; confira a versão antes de continuar.",
            )
            .into());
        }
        let linhas = {
            let mut c = trava(self.banco);
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for (i, p) in paginas.iter().enumerate() {
                tx.execute(
                    "INSERT OR IGNORE INTO work_pages(chapter_id,page_index,source_file) VALUES (?,?,?)",
                    params![cap.id, i as i64, p.name],
                )?;
            }
            tx.execute(
                "UPDATE work_chapters SET page_count=? WHERE id=?",
                params![paginas.len() as i64, cap.id],
            )?;
            tx.commit()?;
            if secao.is_none() {
                criar_secao(&c, self.dados, obra, cap, secao)?;
            }
            ler_paginas(&c, cap.id)?
        };
        let id_secao = secao.ok_or(Falha::Outra)?;

        // As páginas seguintes sem imagem já vão sendo baixadas em paralelo (o limite por site
        // fica na rede); a gravação segue na ordem.
        let url_de = |i: i64| {
            paginas
                .get(i as usize)
                .map(|p| p.url.clone())
                .unwrap_or_default()
        };
        let mut buscas: Buscas = HashMap::new();
        let adiantar = |de: i64, buscas: &mut Buscas| {
            // Conta as que ainda estão baixando: no máximo ADIANTADAS ao mesmo tempo.
            let mut iniciadas = buscas
                .values()
                .filter(|h| h.as_ref().is_some_and(|h| !h.is_finished()))
                .count();
            for l in &linhas {
                let url = url_de(l.page_index);
                if l.page_index < de
                    || l.image_id.is_some()
                    || buscas.contains_key(&l.page_index)
                    || url.is_empty()
                {
                    continue;
                }
                iniciadas += 1;
                if iniciadas > ADIANTADAS {
                    break;
                }
                let (b, c) = (baixar.clone(), self.cancelar.clone());
                buscas.insert(l.page_index, Some(thread::spawn(move || b(&url, &c))));
            }
        };

        for p in &linhas {
            self.guarda()?;
            if p.state == "ready"
                || p.state == "review"
                || (p.image_id.is_some() && (p.ocr || self.pt))
            {
                continue;
            }
            trava(self.banco).execute(
                "UPDATE works SET last_processed_at=? WHERE id=?",
                params![agora_ms(), obra.id],
            )?;
            let imagem = match p.image_id {
                Some(id) => id,
                None => {
                    // Recupera também a janela entre gravar a imagem e marcar a página.
                    let achada = imagem_da_ordem(&trava(self.banco), id_secao, p.page_index)?;
                    if let Some((id, caminho)) = achada {
                        let m = imagesize::size(&caminho).map_err(|_| Falha::Outra)?;
                        baixada(
                            &trava(self.banco),
                            p.id,
                            id,
                            m.width as i64,
                            m.height as i64,
                        )?;
                        id
                    } else {
                        {
                            let c = trava(self.banco);
                            estagio_cap(&c, cap.id, "downloading", "", 0)?;
                            estagio(&c, obra.id, "downloading", "")?;
                        }
                        adiantar(p.page_index, &mut buscas);
                        let chegou = match buscas.get_mut(&p.page_index).and_then(Option::take) {
                            Some(h) => h.join().map_err(|_| Falha::Outra)?,
                            None => {
                                buscas.insert(p.page_index, None);
                                baixar(&url_de(p.page_index), self.cancelar)
                            }
                        };
                        let mut corpo = chegou?;
                        // Página publicada vazia: mais uma tentativa e, se continuar vazia, um
                        // aviso no lugar, para o capítulo não travar.
                        if corpo.bytes.is_empty() {
                            corpo = baixar(&url_de(p.page_index), self.cancelar)?;
                        }
                        let vazia = corpo.bytes.is_empty();
                        let bytes: &[u8] = if vazia { INDISPONIVEL } else { &corpo.bytes };
                        let (formato, w, h) = conferir_imagem(bytes)?;
                        let c = trava(self.banco);
                        acrescentar(
                            &c,
                            self.dados,
                            obra.user_id,
                            id_secao,
                            &p.source_file,
                            &format!("image/{formato}"),
                            bytes,
                        )?;
                        let (id, _) =
                            imagem_da_ordem(&c, id_secao, p.page_index)?.ok_or(Falha::Outra)?;
                        baixada(&c, p.id, id, w, h)?;
                        if vazia {
                            imagem_pronta(&c, id)?;
                            pagina_pronta(
                                &c,
                                p.id,
                                "A fonte publicou esta página vazia; ela foi substituída por um aviso.",
                            )?;
                            continue;
                        }
                        id
                    }
                }
            };
            if self.pt {
                let c = trava(self.banco);
                imagem_pronta(&c, imagem)?;
                pagina_pronta(&c, p.id, "")?;
                continue;
            }
            self.guarda()?;
            crate::fila::preparar::reconhecer(
                self.banco,
                self.ocr,
                cap.id,
                &cap.language,
                p.id,
                imagem,
            )
            .map_err(|_| Falha::Outra)?;
        }
        self.guarda()?;
        let mut c = trava(self.banco);
        if !self.pt {
            estagio_cap(&c, cap.id, "downloaded", "", 0)?;
            estagio(
                &c,
                obra.id,
                "downloaded",
                "Originais deste capítulo salvos. A tradução será retomada separadamente.",
            )?;
            return Ok(());
        }
        let traduzidas: i64 = c.query_row(
            "SELECT COUNT(*) AS n FROM section_image_ocr_items o JOIN section_images i ON i.id=o.section_image_id WHERE i.section_id=? AND TRIM(o.translated_text)<>''",
            [id_secao],
            |r| r.get(0),
        )?;
        let pendencia = ler_paginas(&c, cap.id)?.iter().any(|p| p.state == "review");
        if pendencia && traduzidas == 0 && alternar(&mut c, cap.id)? {
            estagio(
                &c,
                obra.id,
                "queued",
                "Tentando outra versão do mesmo capítulo.",
            )?;
            return Ok(());
        }
        estado_secao(
            &c,
            id_secao,
            if pendencia { "partial" } else { "completed" },
        )?;
        concluir(&c, cap, &[])?;
        // shortcut: os tempos por etapa (`recordStageTimes`) não são gravados; só o painel de
        // desempenho os lê, e ele ainda vem da ponte.
        Ok(())
    }

    /// O `catch` de `prepare` (§5.7), com `attempts` lido quando a tarefa começou.
    fn falhou(&self, secao: Option<i64>, falha: Falha) -> rusqlite::Result<()> {
        let (cap, obra) = (self.cap, self.obra);
        let mut c = trava(self.banco);
        if let Some(s) = secao {
            estado_secao(&c, s, "partial")?;
        }
        let erro = match falha {
            Falha::Fonte(e) => Some(e),
            Falha::Outra => None,
        };
        if self.cancelar.cancelado() || erro.as_ref().is_some_and(|e| e.codigo == Codigo::Pausado) {
            return estagio_cap(&c, cap.id, "queued", "", 0);
        }
        if let Some(e) = &erro {
            let indisponivel = e.codigo == Codigo::ConteudoIndisponivel;
            if (!e.retentavel || cap.attempts >= 2 || indisponivel) && alternar(&mut c, cap.id)? {
                return estagio(
                    &c,
                    obra.id,
                    "queued",
                    "A versão falhou; tentando outra publicação disponível do capítulo.",
                );
            }
            if (!e.retentavel || indisponivel)
                && cap.attempts < 2
                && e.codigo != Codigo::DestinoBloqueado
            {
                let nome = nome_da_fonte(&cap.source_id);
                let horas = if cap.attempts == 0 { 6 } else { 24 };
                let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
                tx.execute(
                    "DELETE FROM work_source_checks WHERE work_id=? AND url LIKE 'search:%' AND status='not_found'",
                    [obra.id],
                )?;
                tx.execute(
                    "UPDATE works SET sync_requested=1,sync_attempts=0,sync_retry_after=0 WHERE id=?",
                    [obra.id],
                )?;
                tx.execute(
                    "UPDATE work_chapters SET attempts=attempts+1 WHERE id=?",
                    [cap.id],
                )?;
                tx.commit()?;
                estagio_cap(
                    &c,
                    cap.id,
                    "queued",
                    &format!(
                        "Só {nome} tem este capítulo e ele não está disponível agora. O KOMA procura em outras fontes e tenta de novo em {horas} h."
                    ),
                    agora_ms() + horas * 3_600_000,
                )?;
                return estagio(&c, obra.id, "queued", "");
            }
        }
        let mensagem = erro.as_ref().map(|e| e.mensagem.clone()).unwrap_or_else(|| {
            "Não foi possível preparar o capítulo. Os arquivos e etapas concluídas foram preservados."
                .into()
        });
        let automatica = erro.as_ref().is_some_and(|e| e.retentavel) && cap.attempts < 2;
        c.execute(
            "UPDATE work_chapters SET attempts=attempts+1 WHERE id=?",
            [cap.id],
        )?;
        let depois = if automatica {
            agora_ms() + 60_000 * (cap.attempts + 1).min(30)
        } else {
            0
        };
        estagio_cap(
            &c,
            cap.id,
            if automatica { "queued" } else { "error" },
            &mensagem,
            depois,
        )?;
        estagio(&c, obra.id, "error", &mensagem)
    }
}

/// `repository.completeChapter(chapter, renderBlocked)`.
pub(crate) fn concluir(c: &Connection, cap: &Cap, bloqueadas: &[i64]) -> rusqlite::Result<()> {
    let desenhar = crate::desenho::pagina::pending_render_pages(c, cap.id, bloqueadas)
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    if desenhar > 0 {
        estagio_cap(
            c,
            cap.id,
            "rendering",
            "Desenhando as páginas traduzidas.",
            0,
        )?;
        return estagio(c, cap.work_id, "queued", "");
    }
    let revisar: i64 = c.query_row(
        "SELECT COUNT(*) AS n FROM work_pages WHERE chapter_id=? AND state='review'",
        [cap.id],
        |r| r.get(0),
    )?;
    if revisar > 0 {
        estagio_cap(
            c,
            cap.id,
            "partial",
            &format!(
                "{revisar} página(s) com pendências. As demais foram preparadas; os trechos incertos permanecem no original."
            ),
            0,
        )?;
    } else {
        estagio_cap(c, cap.id, "ready", "", 0)?;
    }
    let (pendentes, erros, parciais): (i64, i64, i64) = c.query_row(
        "SELECT COALESCE(SUM(state NOT IN ('ready','partial','error','skipped')),0) AS pending,COALESCE(SUM(state='error'),0) AS errors,COALESCE(SUM(state='partial'),0) AS partial FROM work_chapters WHERE work_id=?",
        [cap.work_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let (estado, mensagem) = if pendentes > 0 {
        ("queued", String::new())
    } else if erros > 0 {
        (
            "partial",
            format!(
                "{erros} capítulo(s) precisam de atenção. As páginas concluídas estão preservadas."
            ),
        )
    } else if parciais > 0 {
        (
            "partial",
            format!(
                "{parciais} capítulo(s) têm páginas com texto não reconhecido, que ficaram no original. Todos podem ser lidos."
            ),
        )
    } else {
        ("ready", String::new())
    };
    estagio(c, cap.work_id, estado, &mensagem)
}

/// `aggregatorFor(id)?.name`, ou o host sem `www.`, ou `MangaDex` (o id não é URL).
fn nome_da_fonte(source_id: &str) -> String {
    if let Some(a) = registro::agregador_de(source_id).filter(|a| !a.nome().is_empty()) {
        return a.nome().to_string();
    }
    match url::Url::parse(source_id) {
        Ok(u) => {
            let host = u.host_str().unwrap_or("");
            host.strip_prefix("www.").unwrap_or(host).to_string()
        }
        Err(_) => "MangaDex".into(),
    }
}

/// Uma linha como o `better-sqlite3` a devolve em JSON, na ordem das colunas.
fn linha_json(r: &rusqlite::Row, colunas: &[String]) -> rusqlite::Result<Value> {
    let mut m = Map::new();
    for (i, nome) in colunas.iter().enumerate() {
        let v = match r.get_ref(i)? {
            ValueRef::Integer(n) => Value::from(n),
            ValueRef::Real(f) => crate::biblioteca::numero(f),
            ValueRef::Text(t) => Value::from(String::from_utf8_lossy(t).into_owned()),
            ValueRef::Null | ValueRef::Blob(_) => Value::Null,
        };
        m.insert(nome.clone(), v);
    }
    Ok(Value::Object(m))
}

/// O fim do desenho de um capítulo: `repository.completeChapter(chapter, renderFailed)`.
pub fn concluir_capitulo(
    c: &Connection,
    capitulo: i64,
    bloqueadas: &[i64],
) -> rusqlite::Result<()> {
    match ler_cap(c, capitulo)? {
        Some(cap) => concluir(c, &cap, bloqueadas),
        None => Ok(()),
    }
}

/// `repository.alternate(chapter)` (uma transação): `true` se trocou de versão.
pub fn alternar(c: &mut Connection, capitulo: i64) -> rusqlite::Result<bool> {
    let mut versoes: Vec<(String, Value)> = c
        .prepare(
            "SELECT v.source_id,v.metadata_json FROM work_source_versions v JOIN work_chapters c ON c.work_id=v.work_id AND c.chapter_key=v.chapter_key
      WHERE c.id=? AND v.source_id<>c.source_id AND v.source_id NOT IN (SELECT source_id FROM work_chapter_attempts WHERE chapter_id=c.id)",
        )?
        .query_map([capitulo], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .map(|r| {
            let (id, meta) = r?;
            let meta: Value = serde_json::from_str(&meta)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            Ok((id, meta))
        })
        .collect::<rusqlite::Result<_>>()?;
    let alvo = c
        .query_row(
            "SELECT w.target_language FROM works w JOIN work_chapters c ON c.work_id=w.id WHERE c.id=?",
            [capitulo],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "pt-br".into());
    let rank = |meta: &Value| {
        let texto = |k: &str| meta[k].as_str().unwrap_or("").to_string();
        registro::rank_da_versao(
            &Capitulo {
                source_id: texto("sourceId"),
                key: String::new(),
                title: String::new(),
                number: None,
                volume: None,
                alternatives: None,
                language: texto("language"),
                position: 0.0,
                page_count: 0,
                ordem: Ordem::Padrao,
            },
            &alvo,
        )
    };
    // shortcut: `localeCompare` vira comparação de bytes; dá o mesmo para UUIDs e URLs em
    // minúsculas, que é o que existe; trocar se aparecer id com maiúsculas ou acentos.
    versoes.sort_by_cached_key(|(id, meta)| (rank(meta), id.clone()));
    let atual = c
        .query_row(
            "SELECT source_id,section_id,version_attempts FROM work_chapters WHERE id=?",
            [capitulo],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()?;
    let (Some((_, escolhida)), Some((fonte, secao, usadas))) = (versoes.first(), atual) else {
        return Ok(false);
    };
    if usadas >= MAX_VERSOES {
        return Ok(false);
    }
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let paginas = {
        let mut st =
            tx.prepare("SELECT * FROM work_pages WHERE chapter_id=? ORDER BY page_index")?;
        let colunas: Vec<String> = st.column_names().map(String::from).collect();
        let linhas = st
            .query_map([capitulo], |r| linha_json(r, &colunas))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Value::Array(linhas).to_string()
    };
    tx.execute(
        "INSERT INTO work_chapter_attempts(chapter_id,source_id,section_id,pages_json,created_at) VALUES(?,?,?,?,?)",
        params![capitulo, fonte, secao, paginas, iso(agora_ms())],
    )?;
    tx.execute("DELETE FROM work_pages WHERE chapter_id=?", [capitulo])?;
    tx.execute(
        "UPDATE work_chapters SET source_id=?,language=?,page_count=?,section_id=NULL,state='queued',attempts=0,version_attempts=version_attempts+1,retry_after=0,message=? WHERE id=?",
        params![
            escolhida["sourceId"].as_str(),
            escolhida["language"].as_str(),
            escolhida["pageCount"].as_i64(),
            "Tentando outra versão disponível do mesmo capítulo. Os arquivos anteriores foram preservados.",
            capitulo
        ],
    )?;
    tx.commit()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste;
    use std::io::Cursor;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static PASTA: AtomicUsize = AtomicUsize::new(0);

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut v = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::new(w, h))
            .write_to(&mut Cursor::new(&mut v), image::ImageFormat::Png)
            .unwrap();
        v
    }

    /// Obra 1 (alvo pt-br) com o capítulo 1 na língua dada, fonte `https://www.exemplo.com/c/1`.
    fn base(lingua: &str) -> (Mutex<Connection>, PathBuf) {
        let c = teste::banco();
        c.execute_batch(
            "INSERT INTO users(id,name,email,password_hash,created_at,updated_at) VALUES (1,'u','u@x','h','t','t');
             INSERT INTO works(id,user_id,source,source_id,title,metadata_json,sync_requested,stage,created_at,updated_at) VALUES (1,1,'mangadex','x','Obra','{}',0,'ready','t','t');",
        )
        .unwrap();
        c.execute(
            "INSERT INTO work_chapters(id,work_id,chapter_key,source_id,title,number,language,position,page_count,created_at,updated_at) VALUES (1,1,'chapter:1','https://www.exemplo.com/c/1','Cap','1',?,1,0,'t','t')",
            [lingua],
        )
        .unwrap();
        let dados = std::env::temp_dir().join(format!(
            "koma-downloads-{}-{}",
            std::process::id(),
            PASTA.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dados);
        (Mutex::new(c), dados)
    }

    fn paginas(nomes: &[&str]) -> Vec<Pagina> {
        nomes
            .iter()
            .map(|n| Pagina {
                name: n.to_string(),
                url: format!("https://img.exemplo.com/{n}"),
            })
            .collect()
    }

    fn baixar_de(mapa: HashMap<String, Vec<u8>>) -> Baixar {
        Arc::new(move |url, _| {
            Ok(Corpo {
                bytes: mapa.get(url).cloned().unwrap_or_default(),
                mime: "image/png".into(),
            })
        })
    }

    fn estado(c: &Connection) -> (String, String, i64, String, String) {
        c.query_row(
            "SELECT c.state,c.message,c.attempts,w.stage,w.message FROM work_chapters c JOIN works w ON w.id=c.work_id WHERE c.id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap()
    }

    #[test]
    fn baixa_na_ordem_com_aviso_para_pagina_vazia() {
        let (banco, dados) = base("en");
        let (a, b) = (png(3, 4), png(5, 6));
        let lista = paginas(&["001.PNG", "002.png", "sem-extensao"]);
        let mut mapa = HashMap::new();
        mapa.insert(lista[0].url.clone(), a.clone());
        mapa.insert(lista[1].url.clone(), b.clone());
        let listar = move |_: &str, _: &Cancelar| Ok(lista.clone());
        preparar_com(
            &banco,
            &dados,
            1,
            &Cancelar::novo(),
            &crate::fila::teste::OcrFalso(|_: &[u8]| vec![]),
            &listar,
            baixar_de(mapa),
        );

        let c = trava(&banco);
        assert_eq!(
            estado(&c),
            (
                "downloaded".into(),
                String::new(),
                0,
                "downloaded".into(),
                "Originais deste capítulo salvos. A tradução será retomada separadamente.".into()
            )
        );
        let (secao, nome, origem, destino): (i64, String, String, String) = c
            .query_row(
                "SELECT s.id,s.name,s.source_lang,s.target_lang FROM sections s JOIN work_chapters c ON c.section_id=s.id",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            (nome.as_str(), origem.as_str(), destino.as_str()),
            ("Obra — Capítulo 1", "en", "pt-br")
        );
        let pasta = dados.join(format!("sections/{secao}/images"));
        assert_eq!(std::fs::read(pasta.join("0001.png")).unwrap(), a);
        assert_eq!(std::fs::read(pasta.join("0002.png")).unwrap(), b);
        assert_eq!(std::fs::read(pasta.join("0003.bin")).unwrap(), INDISPONIVEL);
        let imagens: Vec<(i64, String, String, String)> = c
            .prepare("SELECT order_index,original_name,mime,status FROM section_images ORDER BY order_index")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            imagens,
            vec![
                (0, "001.PNG".into(), "image/png".into(), "queued".into()),
                (1, "002.png".into(), "image/png".into(), "queued".into()),
                (
                    2,
                    "sem-extensao".into(),
                    "image/png".into(),
                    "completed".into()
                ),
            ]
        );
        let pags: Vec<(String, i64, i64, String)> = c
            .prepare("SELECT state,width,height,message FROM work_pages ORDER BY page_index")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(pags[0], ("translation".into(), 3, 4, String::new()));
        assert_eq!(pags[1], ("translation".into(), 5, 6, String::new()));
        assert_eq!(
            pags[2],
            (
                "ready".into(),
                800,
                240,
                "A fonte publicou esta página vazia; ela foi substituída por um aviso.".into()
            )
        );
        let contagem: i64 = c
            .query_row("SELECT page_count FROM work_chapters WHERE id=1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(contagem, 3);
        drop(c);
        let _ = std::fs::remove_dir_all(&dados);
    }

    #[test]
    fn capitulo_no_idioma_de_destino_fica_pronto() {
        let (banco, dados) = base("pt-br");
        let lista = paginas(&["1.png"]);
        let mut mapa = HashMap::new();
        mapa.insert(lista[0].url.clone(), png(2, 2));
        let listar = move |_: &str, _: &Cancelar| Ok(lista.clone());
        preparar_com(
            &banco,
            &dados,
            1,
            &Cancelar::novo(),
            &crate::fila::teste::OcrFalso(|_: &[u8]| vec![]),
            &listar,
            baixar_de(mapa),
        );
        let c = trava(&banco);
        assert_eq!(
            estado(&c),
            (
                "ready".into(),
                String::new(),
                0,
                "ready".into(),
                String::new()
            )
        );
        let (secao, pagina): (String, String) = c
            .query_row(
                "SELECT s.status||'/'||s.internal_status, p.state FROM sections s, work_pages p",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (secao.as_str(), pagina.as_str()),
            ("completed/idle", "ready")
        );
        drop(c);
        let _ = std::fs::remove_dir_all(&dados);
    }

    #[test]
    fn paginas_mudadas_procuram_outra_fonte_em_6_h() {
        let (banco, dados) = base("en");
        trava(&banco)
            .execute_batch(
                "INSERT INTO work_pages(chapter_id,page_index,source_file) VALUES (1,0,'velho.png');
                 INSERT INTO work_source_checks VALUES (1,'search','search:x','not_found','','t');",
            )
            .unwrap();
        let listar = |_: &str, _: &Cancelar| Ok(paginas(&["novo.png"]));
        let antes = agora_ms();
        preparar_com(
            &banco,
            &dados,
            1,
            &Cancelar::novo(),
            &crate::fila::teste::OcrFalso(|_: &[u8]| vec![]),
            &listar,
            baixar_de(HashMap::new()),
        );
        let c = trava(&banco);
        let (estado_cap, mensagem, tentativas, estagio_obra, _) = estado(&c);
        assert_eq!(estado_cap, "queued");
        assert_eq!(
            mensagem,
            "Só exemplo.com tem este capítulo e ele não está disponível agora. O KOMA procura em outras fontes e tenta de novo em 6 h."
        );
        assert_eq!((tentativas, estagio_obra.as_str()), (1, "queued"));
        let (depois, sync, checks): (i64, i64, i64) = c
            .query_row(
                "SELECT c.retry_after, w.sync_requested, (SELECT COUNT(*) FROM work_source_checks) FROM work_chapters c JOIN works w ON w.id=c.work_id",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert!(depois >= antes + 6 * 3_600_000);
        assert_eq!((sync, checks), (1, 0));
    }

    #[test]
    fn erro_passageiro_volta_em_um_minuto_e_imagem_ruim_vira_erro() {
        let (banco, dados) = base("en");
        let listar = |_: &str, _: &Cancelar| Err(ErroFonte::retentavel("Fora do ar."));
        let antes = agora_ms();
        preparar_com(
            &banco,
            &dados,
            1,
            &Cancelar::novo(),
            &crate::fila::teste::OcrFalso(|_: &[u8]| vec![]),
            &listar,
            baixar_de(HashMap::new()),
        );
        let depois: i64 = trava(&banco)
            .query_row(
                "SELECT retry_after FROM work_chapters WHERE id=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(depois >= antes + 60_000 && depois < antes + 120_000);
        assert_eq!(
            estado(&trava(&banco)),
            (
                "queued".into(),
                "Fora do ar.".into(),
                1,
                "error".into(),
                "Fora do ar.".into()
            )
        );

        // Segunda tentativa (attempts=1) com um GIF: não retentável, mas o atalho de 6/24 h
        // pega antes; com attempts=2 vira erro de vez.
        trava(&banco)
            .execute("UPDATE work_chapters SET attempts=2 WHERE id=1", [])
            .unwrap();
        let lista = paginas(&["1.gif"]);
        let mut mapa = HashMap::new();
        mapa.insert(
            lista[0].url.clone(),
            b"GIF89a\x01\x00\x01\x00\x00\x00\x00".to_vec(),
        );
        let listar = move |_: &str, _: &Cancelar| Ok(lista.clone());
        preparar_com(
            &banco,
            &dados,
            1,
            &Cancelar::novo(),
            &crate::fila::teste::OcrFalso(|_: &[u8]| vec![]),
            &listar,
            baixar_de(mapa),
        );
        let msg = "A página recebida não é uma imagem compatível.";
        assert_eq!(
            estado(&trava(&banco)),
            ("error".into(), msg.into(), 3, "error".into(), msg.into())
        );
        let secao: String = trava(&banco)
            .query_row(
                "SELECT status||'/'||internal_status FROM sections",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(secao, "partial/idle");
        let _ = std::fs::remove_dir_all(&dados);
    }

    #[test]
    fn cancelado_volta_para_a_fila() {
        let (banco, dados) = base("en");
        let cancelar = Cancelar::novo();
        cancelar.cancelar();
        let listar = |_: &str, _: &Cancelar| Ok(paginas(&["1.png"]));
        preparar_com(
            &banco,
            &dados,
            1,
            &cancelar,
            &crate::fila::teste::OcrFalso(|_: &[u8]| vec![]),
            &listar,
            baixar_de(HashMap::new()),
        );
        assert_eq!(estado(&trava(&banco)).0, "queued");
        let paginas: i64 = trava(&banco)
            .query_row("SELECT COUNT(*) FROM work_pages", [], |r| r.get(0))
            .unwrap();
        assert_eq!(paginas, 0);
    }

    #[test]
    fn alternar_prefere_o_idioma_de_destino_e_guarda_as_paginas() {
        let (banco, _) = base("en");
        let mut c = banco.into_inner().unwrap();
        c.execute_batch(
            r#"INSERT INTO work_source_versions VALUES
                 (1,'chapter:1','https://www.exemplo.com/c/1','{"sourceId":"https://www.exemplo.com/c/1","language":"en","pageCount":3}'),
                 (1,'chapter:1','https://b.exemplo.com/1','{"sourceId":"https://b.exemplo.com/1","language":"en","pageCount":4}'),
                 (1,'chapter:1','https://a.exemplo.com/1','{"sourceId":"https://a.exemplo.com/1","language":"pt-br","pageCount":7}');
               INSERT INTO work_pages(chapter_id,page_index,source_file,width) VALUES (1,0,'x.png',10);"#,
        )
        .unwrap();
        assert!(alternar(&mut c, 1).unwrap());
        let (fonte, lingua, total, tentativas, msg): (String, String, i64, i64, String) = c
            .query_row(
                "SELECT source_id,language,page_count,version_attempts,message FROM work_chapters WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(
            (fonte.as_str(), lingua.as_str(), total, tentativas),
            ("https://a.exemplo.com/1", "pt-br", 7, 1)
        );
        assert_eq!(
            msg,
            "Tentando outra versão disponível do mesmo capítulo. Os arquivos anteriores foram preservados."
        );
        let (antiga, json): (String, String) = c
            .query_row(
                "SELECT source_id,pages_json FROM work_chapter_attempts",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(antiga, "https://www.exemplo.com/c/1");
        assert!(json.starts_with(r#"[{"id":1,"chapter_id":1,"page_index":0,"source_file":"x.png","image_id":null,"state":"download","ocr_json":null,"width":10,"#));
        // A próxima troca pula a já tentada e a atual; depois do limite, não troca mais.
        assert!(alternar(&mut c, 1).unwrap());
        let fonte: String = c
            .query_row("SELECT source_id FROM work_chapters WHERE id=1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(fonte, "https://b.exemplo.com/1");
        c.execute("UPDATE work_chapters SET version_attempts=6", [])
            .unwrap();
        c.execute("DELETE FROM work_chapter_attempts", []).unwrap();
        assert!(!alternar(&mut c, 1).unwrap());
    }

    #[test]
    fn extensao_como_o_node() {
        assert_eq!(extensao("a.JPG"), ".jpg");
        assert_eq!(extensao("sem"), ".bin");
        assert_eq!(extensao(".oculto"), ".bin");
        assert_eq!(extensao("a.extensaolonga"), ".bin");
        assert_eq!(extensao("pasta.x/a.webp"), ".webp");
        assert_eq!(extensao("a.:x"), ".bin");
        assert_eq!(extensao("a.\\x"), ".bin");
        assert_eq!(codigo_do_alvo("PT"), "pt-br");
        assert_eq!(codigo_do_alvo("ja"), "pt-br");
        assert_eq!(nome_da_fonte("0b1c-uuid"), "MangaDex");
    }

    /// Baixa de verdade, numa cópia da biblioteca de teste, os capítulos dados:
    /// `KOMA_DADOS=<cópia> KOMA_CAPITULOS=1,2 cargo test -p koma -- --ignored ao_vivo_preparar`.
    #[test]
    #[ignore]
    fn ao_vivo_preparar() {
        let dados = PathBuf::from(std::env::var("KOMA_DADOS").unwrap());
        let banco = Mutex::new(crate::banco::abrir(&dados).unwrap());
        crate::fontes::usuario::garantir(&banco.lock().unwrap(), &dados, false);
        for id in std::env::var("KOMA_CAPITULOS").unwrap().split(',') {
            let id: i64 = id.parse().unwrap();
            preparar(
                &banco,
                &dados,
                id,
                &Cancelar::novo(),
                &crate::fila::OcrLocal,
            );
            let (estado, mensagem): (String, Option<String>) = banco
                .lock()
                .unwrap()
                .query_row(
                    "SELECT state, message FROM work_chapters WHERE id=?",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            eprintln!("{id} {estado} {mensagem:?}");
        }
    }
}
