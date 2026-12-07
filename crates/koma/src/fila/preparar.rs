//! `WorkAutomation.prepare` no modo de tradução (work-automation.ts): lê o texto das páginas
//! baixadas, traduz em lotes e grava as falas; o `catch` fica em `erros`.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use rusqlite::{Connection, params, params_from_iter};
use serde_json::Value;

use super::erros::{Erro, REVISAO, autorizada, espera, falhou};
use super::marcas::marcas_repetidas;
use super::{Ocr, Traduz};
use crate::banco::agora_ms;
use crate::fontes::downloads::{
    Cap, MESMA_LINGUA_SQL, Obra, alternar, concluir, estado_secao, estagio, estagio_cap,
    imagem_pronta, ler_cap, ler_obra, ler_paginas, mesma_lingua, pagina_pronta, parar_capitulo,
    trava,
};
use crate::leitura::pagina::{gravar_ocr, marcar_recuperacao, substituir_itens};
use crate::leitura::saida::{Deteccao, legivel, mensagem_sem_fala, ocr_json};
use crate::traducao::json_js::trim;
use crate::traducao::nomes::{glossario_da_obra, lembrar_nomes};
use crate::traducao::{Cancelar, ErroTraducao};

/// `d.quantum`: páginas por vez antes de a fila passar para outra obra.
pub const QUANTUM: usize = 1000;
/// `BATCH_PAGES`.
const LOTE_PAGINAS: usize = 1000;
/// `BATCH_LINES`.
const LOTE_FALAS: usize = 250;

const SEM_AUTORIZACAO: &str = "Ative a tradução e autorize os provedores em Preferências. A fila continuará automaticamente depois disso.";

/// `PendingPage`: página lida esperando o lote; `legiveis` são índices em `todas`.
struct Pendente {
    pagina: i64,
    imagem: i64,
    indice: i64,
    altura: f64,
    todas: Vec<Deteccao>,
    legiveis: Vec<usize>,
    incerta: bool,
}

/// `repository.pageReview(id, message)`.
fn revisar(c: &Connection, pagina: i64, mensagem: &str) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE work_pages SET state='review',message=? WHERE id=?",
        params![mensagem, pagina],
    )
    .map(|_| ())
}

/// A verdade do JS para um campo de `extras` (`detection.continued`).
fn verdadeiro(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `unchanged(translation, source)` (worker-shared.ts).
pub(crate) fn inalterada(a: &str, b: &str) -> bool {
    let f = |s: &str| -> String {
        s.to_uppercase()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect()
    };
    f(a) == f(b)
}

/// `horizontalOverlap` (split-balloons.ts).
fn sobreposicao_horizontal(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    (a[2].min(b[2]) - a[0].max(b[0])).max(0.0) / (a[2] - a[0]).min(b[2] - b[0]).max(1.0)
}

/// O `ocr_json` guardado, como `JSON.parse`; texto que não é lista de detecções é erro.
pub(crate) fn ler_deteccoes(json: &str) -> Result<Vec<Deteccao>, Erro> {
    serde_json::from_str::<Value>(json)
        .ok()
        .and_then(|v| {
            v.as_array()
                .map(|l| l.iter().filter_map(Deteccao::de_valor).collect())
        })
        .ok_or(Erro::Outro)
}

/// `recognize(chapter, page, imageId)`: usa o OCR guardado ou lê a página, e tenta de novo uma
/// vez os balões ilegíveis. O banco fica livre durante a leitura.
pub fn reconhecer(
    banco: &Mutex<Connection>,
    ocr: &dyn Ocr,
    capitulo: i64,
    lingua: &str,
    pagina: i64,
    imagem: i64,
) -> Result<Vec<Deteccao>, Erro> {
    let (caminho, guardado, recuperada) = {
        let c = trava(banco);
        let caminho: String = c.query_row(
            "SELECT original_path FROM section_images WHERE id=?",
            [imagem],
            |r| r.get(0),
        )?;
        let (guardado, recuperada): (Option<String>, i64) = c.query_row(
            "SELECT ocr_json,recovery_attempted FROM work_pages WHERE id=?",
            [pagina],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        (caminho, guardado, recuperada)
    };
    let bytes = std::fs::read(caminho)?;
    let mut deteccoes = match guardado.filter(|s| !s.is_empty()) {
        Some(json) => ler_deteccoes(&json)?,
        None => {
            let d = ocr.ler(capitulo, lingua, &bytes)?;
            gravar_ocr(&trava(banco), pagina, &d)?;
            d
        }
    };
    if recuperada == 0 && deteccoes.iter().any(|d| !legivel(d)) {
        deteccoes = ocr.recuperar(lingua, &bytes, deteccoes)?;
        let c = trava(banco);
        gravar_ocr(&c, pagina, &deteccoes)?;
        marcar_recuperacao(&c, pagina)?;
    }
    Ok(deteccoes)
}

/// `repository.nextChapter(excluded, true, busy)`: capítulo baixado por inteiro e já lido (ou
/// no idioma de destino), devolvendo `(capítulo, obra)`.
pub fn proximo_capitulo(
    c: &Connection,
    excluidas: &[i64],
    ocupados: &[i64],
) -> rusqlite::Result<Option<(i64, i64)>> {
    let marcas = |n: usize| vec!["?"; n].join(",");
    let mut filtro = String::new();
    if !excluidas.is_empty() {
        filtro += &format!("AND w.id NOT IN ({}) ", marcas(excluidas.len()));
    }
    if !ocupados.is_empty() {
        filtro += &format!("AND c.id NOT IN ({})", marcas(ocupados.len()));
    }
    let valores = std::iter::once(agora_ms())
        .chain(excluidas.iter().copied())
        .chain(ocupados.iter().copied());
    let sql = format!(
        "SELECT c.id,c.work_id FROM work_chapters c JOIN works w ON w.id=c.work_id WHERE w.paused=0 AND w.sync_requested=0 AND c.state NOT IN ('ready','partial','error','rendering','skipped') AND c.retry_after<=?
      AND c.page_count>0 AND (SELECT COUNT(*) FROM work_pages p WHERE p.chapter_id=c.id AND p.image_id IS NOT NULL)=c.page_count
      AND ({MESMA_LINGUA_SQL} OR NOT EXISTS(SELECT 1 FROM work_pages p WHERE p.chapter_id=c.id AND p.ocr_json IS NULL AND p.state NOT IN ('ready','review')))
      {filtro}
      ORDER BY w.last_processed_at,CASE WHEN w.start_number IS NOT NULL AND (c.number IS NULL OR CAST(c.number AS REAL) < w.start_number) THEN 1 ELSE 0 END,c.position,c.id LIMIT 1"
    );
    match c.query_row(&sql, params_from_iter(valores), |r| {
        Ok((r.get(0)?, r.get(1)?))
    }) {
        Ok(v) => Ok(Some(v)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e),
    }
}

/// `prepare(chapter, signal)` no modo de tradução. Erros viram estado no banco.
pub fn preparar(
    banco: &Mutex<Connection>,
    capitulo: i64,
    cancelar: &Cancelar,
    ocr: &dyn Ocr,
    tradutor: &dyn Traduz,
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
    if !pt {
        let c = trava(banco);
        let bloqueou = (|| -> rusqlite::Result<bool> {
            let espera = espera(&c)?;
            if espera.is_none() && autorizada(&c)? {
                return Ok(false);
            }
            let (ate, mensagem) = match espera {
                Some((ate, _, m)) if !m.is_empty() => (ate, m),
                Some((ate, _, _)) => (ate, SEM_AUTORIZACAO.into()),
                None => (agora_ms() + 60_000, SEM_AUTORIZACAO.into()),
            };
            estagio_cap(&c, cap.id, "blocked", &mensagem, ate)?;
            estagio(&c, obra.id, "blocked", &mensagem)?;
            Ok(true)
        })();
        if !matches!(bloqueou, Ok(false)) {
            return;
        }
    }
    let tarefa = Tarefa {
        banco,
        cap: &cap,
        obra: &obra,
        alvo,
        pt,
        cancelar,
        ocr,
        tradutor,
    };
    if let Err(e) = tarefa.executar() {
        // Se o banco também falhar aqui não há a quem avisar; a próxima volta tenta de novo.
        let _ = falhou(
            &trava(banco),
            cap.id,
            obra.id,
            cap.section_id,
            cancelar.cancelado(),
            &e,
        );
    }
}

struct Tarefa<'a> {
    banco: &'a Mutex<Connection>,
    cap: &'a Cap,
    obra: &'a Obra,
    alvo: &'a str,
    pt: bool,
    cancelar: &'a Cancelar,
    ocr: &'a dyn Ocr,
    tradutor: &'a dyn Traduz,
}

impl Tarefa<'_> {
    /// O `guard()`: cancelada, obra pausada ou capítulo cancelado pela pessoa.
    fn guarda(&self) -> Result<(), Erro> {
        let parar = parar_capitulo(&trava(self.banco), self.obra.id, self.cap.id).unwrap_or(false);
        if self.cancelar.cancelado() || parar {
            Err(Erro::Pausado)
        } else {
            Ok(())
        }
    }

    fn traduzindo(&self) -> Result<(), Erro> {
        let c = trava(self.banco);
        estagio_cap(&c, self.cap.id, "translating", "", 0)?;
        estagio(&c, self.obra.id, "translating", "")?;
        Ok(())
    }

    fn executar(&self) -> Result<(), Erro> {
        let (cap, obra) = (self.cap, self.obra);
        self.guarda()?;
        let paginas = {
            let c = trava(self.banco);
            estagio(&c, obra.id, "downloading", "")?;
            estagio_cap(&c, cap.id, "downloading", "", 0)?;
            ler_paginas(&c, cap.id)?
        };
        let secao = cap.section_id.ok_or(Erro::Outro)?;
        let mut preparadas = 0;
        let mut lote: Vec<Pendente> = Vec::new();
        let mut ilegiveis = Vec::new();
        for p in &paginas {
            self.guarda()?;
            if p.state == "ready" || p.state == "review" {
                continue;
            }
            if preparadas >= QUANTUM {
                self.traduzir_lote(&mut lote)?;
                let c = trava(self.banco);
                estagio_cap(&c, cap.id, "queued", "", 0)?;
                estagio(
                    &c,
                    obra.id,
                    "queued",
                    "Preparação em andamento. A fila alterna entre suas obras.",
                )?;
                return Ok(());
            }
            preparadas += 1;
            trava(self.banco).execute(
                "UPDATE works SET last_processed_at=? WHERE id=?",
                params![agora_ms(), obra.id],
            )?;
            let Some(imagem) = p.image_id else {
                // shortcut: página sem imagem volta para a fila de downloads em vez de ser baixada
                // aqui; `nextChapter` só escolhe capítulos já baixados, então não acontece hoje.
                estagio_cap(&trava(self.banco), cap.id, "queued", "", 0)?;
                return Ok(());
            };
            if self.pt {
                let c = trava(self.banco);
                imagem_pronta(&c, imagem)?;
                pagina_pronta(&c, p.id, "")?;
                continue;
            }
            self.guarda()?;
            if !p.ocr {
                let c = trava(self.banco);
                estagio_cap(&c, cap.id, "ocr", "", 0)?;
                estagio(&c, obra.id, "ocr", "")?;
            }
            let todas = reconhecer(self.banco, self.ocr, cap.id, &cap.language, p.id, imagem)?;
            let incerta = todas.iter().any(|d| !legivel(d));
            let legiveis: Vec<usize> = (0..todas.len()).filter(|&i| legivel(&todas[i])).collect();
            if !legiveis.is_empty() {
                let altura: f64 = trava(self.banco).query_row(
                    "SELECT COALESCE(height,0) FROM work_pages WHERE id=?",
                    [p.id],
                    |r| r.get(0),
                )?;
                lote.push(Pendente {
                    pagina: p.id,
                    imagem,
                    indice: p.page_index,
                    altura,
                    todas,
                    legiveis,
                    incerta,
                });
                let falas: usize = lote.iter().map(|x| x.legiveis.len()).sum();
                if lote.len() >= LOTE_PAGINAS || falas >= LOTE_FALAS {
                    self.guarda()?;
                    self.traduzindo()?;
                    self.traduzir_lote(&mut lote)?;
                }
                continue;
            }
            // Balão sem texto legível não deixa o capítulo pendente; só o capítulo inteiro sem
            // fala legível vira pendência (abaixo).
            let c = trava(self.banco);
            imagem_pronta(&c, imagem)?;
            if incerta {
                ilegiveis.push(p.id);
            }
            pagina_pronta(&c, p.id, mensagem_sem_fala(&todas))?;
        }
        if !lote.is_empty() {
            self.guarda()?;
            self.traduzindo()?;
            self.traduzir_lote(&mut lote)?;
        }
        self.guarda()?;
        if !self.pt {
            super::revisar_capitulo(
                &trava(self.banco),
                self.tradutor,
                self.ocr,
                cap.id,
                &cap.language,
                self.cancelar,
            );
        }
        let mut c = trava(self.banco);
        let traduzidas: i64 = c.query_row(
            "SELECT COUNT(*) AS n FROM section_image_ocr_items o JOIN section_images i ON i.id=o.section_image_id WHERE i.section_id=? AND TRIM(o.translated_text)<>''",
            [secao],
            |r| r.get(0),
        )?;
        if !self.pt && traduzidas == 0 {
            for id in ilegiveis {
                revisar(
                    &c,
                    id,
                    "O OCR não conseguiu reconhecer o texto após nova tentativa. Original preservado; a preparação das demais páginas continua.",
                )?;
            }
            let guardados: Vec<(i64, Option<String>)> = c
                .prepare(
                    "SELECT id,ocr_json FROM work_pages WHERE chapter_id=? ORDER BY page_index",
                )?
                .query_map([cap.id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut nada = true;
            for (_, json) in &guardados {
                let v: Value = serde_json::from_str(json.as_deref().unwrap_or("[]"))
                    .map_err(|_| Erro::Outro)?;
                nada &= !matches!(v.as_array(), Some(l) if !l.is_empty());
            }
            if nada {
                for (id, _) in &guardados {
                    revisar(
                        &c,
                        *id,
                        "Não foi possível confirmar os diálogos deste capítulo. A ausência de detecção não comprova ausência de texto; originais preservados.",
                    )?;
                }
            }
        }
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
        estado_secao(&c, secao, if pendencia { "partial" } else { "completed" })?;
        concluir(&c, cap, &[])?;
        // shortcut: os tempos por etapa (`recordStageTimes`) não são gravados; só o painel de
        // desempenho os lê.
        Ok(())
    }

    /// `translateBatch(chapter, batch)`: traduz as falas do lote numa chamada e grava cada página.
    fn traduzir_lote(&self, lote: &mut Vec<Pendente>) -> Result<(), Erro> {
        if lote.is_empty() {
            return Ok(());
        }
        let cap = self.cap;
        // Metade de baixo de um balão cortado entre imagens usa a tradução da metade de cima.
        let mut parceiros: HashMap<(usize, usize), (usize, usize)> = HashMap::new();
        for i in 1..lote.len() {
            let (antes, item) = (&lote[i - 1], &lote[i]);
            if antes.indice != item.indice - 1 {
                continue;
            }
            let mut usadas = HashSet::new();
            for (a, &ia) in antes.legiveis.iter().enumerate() {
                let topo = &antes.todas[ia];
                if !verdadeiro(topo.extras.get("continued")) {
                    continue;
                }
                let mut melhor: Option<(usize, f64)> = None;
                for (b, &ib) in item.legiveis.iter().enumerate() {
                    let baixo = &item.todas[ib];
                    if usadas.contains(&b) || !verdadeiro(baixo.extras.get("continues")) {
                        continue;
                    }
                    let s = sobreposicao_horizontal(&topo.caixa, &baixo.caixa);
                    if s >= 0.4 && melhor.is_none_or(|(_, m)| s > m) {
                        melhor = Some((b, s));
                    }
                }
                if let Some((b, _)) = melhor {
                    usadas.insert(b);
                    parceiros.insert((i, b), (i - 1, a));
                }
            }
        }
        let marcas = marcas_repetidas(
            &lote
                .iter()
                .map(|x| (x.altura, x.legiveis.iter().map(|&k| &x.todas[k]).collect()))
                .collect::<Vec<_>>(),
        );
        let enviadas: Vec<(usize, usize)> = lote
            .iter()
            .enumerate()
            .flat_map(|(i, x)| (0..x.legiveis.len()).map(move |j| (i, j)))
            .filter(|k| !parceiros.contains_key(k) && !marcas.contains(k))
            .collect();
        let fala = |(i, j): (usize, usize)| &lote[i].todas[lote[i].legiveis[j]].ocr_text;
        let textos: Vec<String> = enviadas
            .iter()
            .map(|&k| trim(fala(k)).to_string())
            .collect();
        let glossario = glossario_da_obra(&trava(self.banco), cap.work_id)?;
        let resposta = self
            .tradutor
            .traduzir(
                &textos,
                &cap.language,
                self.alvo,
                Some(&glossario),
                self.cancelar,
            )
            .and_then(|r| {
                let puladas: HashSet<usize> = r.puladas.iter().copied().collect();
                let falta = r
                    .traducoes
                    .iter()
                    .enumerate()
                    .any(|(i, v)| trim(v).is_empty() && !puladas.contains(&i));
                if r.traducoes.len() != textos.len() || falta {
                    Err(ErroTraducao::novo(
                        "incomplete_response",
                        "A tradução não concluiu todos os balões.",
                        502,
                    ))
                } else {
                    Ok(r)
                }
            });
        let r = match resposta {
            Ok(r) => r,
            Err(e) if REVISAO.contains(&e.codigo.as_str()) => {
                let c = trava(self.banco);
                for item in lote.iter() {
                    revisar(&c, item.pagina, &e.mensagem)?;
                }
                lote.clear();
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        let marcadas: HashSet<usize> = r.marcadas.iter().copied().collect();
        // Fala ilegível devolvida sem traduzir ("ACIM") fica no original.
        let traduzidas: HashMap<(usize, usize), (String, bool)> = enviadas
            .iter()
            .enumerate()
            .map(|(n, &k)| {
                let duvidosa = marcadas.contains(&n);
                let v = &r.traducoes[n];
                let v = if duvidosa && inalterada(v, fala(k)) {
                    String::new()
                } else {
                    v.clone()
                };
                (k, (v, duvidosa))
            })
            .collect();
        let pares: Vec<(String, String)> = enviadas
            .iter()
            .map(|k| (fala(*k).clone(), traduzidas[k].0.clone()))
            .collect();
        let c = trava(self.banco);
        let tx = c.unchecked_transaction()?;
        for (i, item) in lote.iter_mut().enumerate() {
            let duvidosas: Vec<usize> = (0..item.legiveis.len())
                .filter(|&j| traduzidas.get(&(i, j)).is_some_and(|t| t.1))
                .collect();
            if !duvidosas.is_empty() {
                for &j in &duvidosas {
                    item.todas[item.legiveis[j]]
                        .extras
                        .insert("doubtful".into(), true.into());
                }
                tx.execute(
                    "UPDATE work_pages SET ocr_json=? WHERE id=?",
                    params![ocr_json(&item.todas), item.pagina],
                )?;
            }
            let legiveis: Vec<Deteccao> = item
                .legiveis
                .iter()
                .map(|&k| item.todas[k].clone())
                .collect();
            let valores: HashMap<usize, String> = (0..legiveis.len())
                .map(|j| {
                    let k = parceiros.get(&(i, j)).copied().unwrap_or((i, j));
                    (
                        j,
                        traduzidas.get(&k).map(|t| t.0.clone()).unwrap_or_default(),
                    )
                })
                .collect();
            substituir_itens(&tx, item.imagem, &legiveis, &valores)?;
            // Nova tradução: a imagem final será gerada de novo.
            tx.execute(
                "UPDATE section_images SET translated_path=NULL WHERE id=?",
                [item.imagem],
            )?;
            imagem_pronta(&tx, item.imagem)?;
            let mut notas = Vec::new();
            if item.incerta {
                notas.push("Alguns balões continuam ilegíveis após nova tentativa local e permanecem no original.".to_string());
            }
            if !duvidosas.is_empty() {
                notas.push(format!(
                    "{} fala(s) com contexto ou OCR incerto segundo o modelo; tradução aplicada.",
                    duvidosas.len()
                ));
            }
            pagina_pronta(&tx, item.pagina, &notas.join(" "))?;
        }
        lembrar_nomes(&tx, cap.work_id, &pares)?;
        tx.commit()?;
        lote.clear();
        Ok(())
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::fila::teste::{OcrFalso, Prefixo, Traducao, det};
    use crate::traducao::Resultado;
    use std::path::Path;

    /// Obra 1 em inglês, capítulo 1 com `n` páginas baixadas (imagens em disco com o índice
    /// como conteúdo) e a tradução ativada.
    fn base(n: i64) -> (Mutex<Connection>, crate::fila::teste::Pasta) {
        let dir = std::env::temp_dir().join(format!(
            "koma-fila-{}-{}",
            std::process::id(),
            crate::banco::agora_ms() as u64 ^ n as u64 ^ rand_sufixo()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let c = crate::banco::teste::banco();
        c.execute_batch(&format!(
            "INSERT INTO users(id,name,email,password_hash,created_at,updated_at) VALUES (1,'u','u@x','h','t','t');
             INSERT INTO works(id,user_id,source,source_id,title,metadata_json,target_language,sync_requested,created_at,updated_at) VALUES (1,1,'s','x','Obra','{{}}','pt-br',0,'t','t');
             INSERT INTO sections(id,user_id,name,priority,status,internal_status,source_lang,target_lang,provider_lang,include_logs,created_at,updated_at) VALUES (1,1,'s',10,'processing','queued','en','pt-br','en',0,'t','t');
             INSERT INTO work_chapters(id,work_id,chapter_key,source_id,title,language,position,page_count,section_id,state,created_at,updated_at) VALUES (1,1,'k','x','t','en',1,{n},1,'queued','t','t');"
        ))
        .unwrap();
        for i in 0..n {
            let arquivo = dir.join(format!("{i}.png"));
            std::fs::write(&arquivo, [i as u8]).unwrap();
            c.execute(
                "INSERT INTO section_images(id,section_id,order_index,original_name,mime,size_bytes,original_path,created_at,updated_at) VALUES (?,1,?,'p','image/png',1,?,'t','t')",
                params![100 + i, i, arquivo.to_string_lossy()],
            )
            .unwrap();
            c.execute(
                "INSERT INTO work_pages(id,chapter_id,page_index,source_file,image_id,height,state) VALUES (?,1,?,'p',?,1000,'ocr')",
                params![10 + i, i, 100 + i],
            )
            .unwrap();
        }
        let mut t = crate::configuracoes::traducao_padrao();
        t["enabled"] = true.into();
        crate::configuracoes::salvar_traducao(&c, &t).unwrap();
        (Mutex::new(c), crate::fila::teste::Pasta(dir))
    }

    fn rand_sufixo() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        N.fetch_add(1, Ordering::Relaxed) << 32
    }

    fn paginas(c: &Connection) -> Vec<(String, String)> {
        c.prepare("SELECT state,message FROM work_pages ORDER BY page_index")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn itens(c: &Connection) -> Vec<(i64, String)> {
        c.prepare("SELECT section_image_id,translated_text FROM section_image_ocr_items ORDER BY section_image_id,id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn capitulo(c: &Connection) -> (String, String) {
        c.query_row(
            "SELECT c.state,w.stage FROM work_chapters c JOIN works w ON w.id=c.work_id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    }

    /// Duas falas por página, no meio (nada de marca d'água).
    fn duas_falas(b: &[u8]) -> Vec<Deteccao> {
        let i = b[0] as f64;
        vec![
            det(&format!("hello {i}"), [100.0, 300.0, 300.0, 400.0]),
            det(&format!("world {i}"), [100.0, 500.0, 300.0, 600.0]),
        ]
    }

    #[test]
    fn le_traduz_e_conclui() {
        let (banco, _dir) = base(3);
        let ocr = OcrFalso(|b: &[u8]| if b[0] == 1 { vec![] } else { duas_falas(b) });
        preparar(&banco, 1, &Cancelar::novo(), &ocr, &Prefixo);
        let c = trava(&banco);
        let p = paginas(&c);
        assert!(p.iter().all(|x| x.0 == "ready"), "{p:?}");
        assert_eq!(
            p[1].1,
            "Nenhum diálogo foi detectado nesta página; original preservado."
        );
        assert_eq!(
            itens(&c),
            vec![
                (100, "[pt] hello 0".into()),
                (100, "[pt] world 0".into()),
                (102, "[pt] hello 2".into()),
                (102, "[pt] world 2".into()),
            ]
        );
        // As páginas lidas guardam o OCR; o capítulo espera o desenho.
        let lidas: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM work_pages WHERE ocr_json IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(lidas, 3);
        assert_eq!(capitulo(&c), ("rendering".into(), "queued".into()));
    }

    #[test]
    fn sem_autorizacao_bloqueia() {
        let (banco, _dir) = base(1);
        let mut t = crate::configuracoes::traducao_padrao();
        t["enabled"] = false.into();
        crate::configuracoes::salvar_traducao(&trava(&banco), &t).unwrap();
        preparar(
            &banco,
            1,
            &Cancelar::novo(),
            &OcrFalso(duas_falas),
            &Prefixo,
        );
        let c = trava(&banco);
        assert_eq!(capitulo(&c), ("blocked".into(), "blocked".into()));
        let ate: i64 = c
            .query_row("SELECT retry_after FROM work_chapters", [], |r| r.get(0))
            .unwrap();
        assert!(ate > agora_ms());
    }

    #[test]
    fn lote_fecha_em_250_falas() {
        // 130 falas por página: o lote fecha na segunda página e a terceira vai sozinha.
        let (banco, _dir) = base(3);
        let chamadas = Mutex::new(Vec::new());
        let tradutor = Traducao(|t: &[String]| {
            chamadas.lock().unwrap().push(t.len());
            Prefixo.traduzir(t, "", "", None, &Cancelar::novo())
        });
        let ocr = OcrFalso(|b: &[u8]| {
            (0..130)
                .map(|k| {
                    let y = 100.0 + k as f64;
                    det(&format!("fala {} {k}", b[0]), [100.0, y, 300.0, y + 1.0])
                })
                .collect()
        });
        preparar(&banco, 1, &Cancelar::novo(), &ocr, &tradutor);
        assert_eq!(*chamadas.lock().unwrap(), vec![260, 130]);
        assert!(paginas(&trava(&banco)).iter().all(|x| x.0 == "ready"));
    }

    #[test]
    fn metade_de_baixo_usa_a_traducao_de_cima() {
        let (banco, _dir) = base(2);
        let enviados = Mutex::new(Vec::new());
        let tradutor = Traducao(|t: &[String]| {
            enviados.lock().unwrap().extend(t.iter().cloned());
            Prefixo.traduzir(t, "", "", None, &Cancelar::novo())
        });
        let ocr = OcrFalso(|b: &[u8]| {
            let mut d = if b[0] == 0 {
                det("top half", [100.0, 900.0, 300.0, 1000.0])
            } else {
                det("bottom", [120.0, 0.0, 310.0, 50.0])
            };
            d.extras.insert(
                if b[0] == 0 { "continued" } else { "continues" }.into(),
                true.into(),
            );
            vec![d]
        });
        preparar(&banco, 1, &Cancelar::novo(), &ocr, &tradutor);
        assert_eq!(*enviados.lock().unwrap(), vec!["top half".to_string()]);
        assert_eq!(
            itens(&trava(&banco)),
            vec![(100, "[pt] top half".into()), (101, "[pt] top half".into())]
        );
    }

    #[test]
    fn duvidosa_inalterada_fica_no_original() {
        let (banco, _dir) = base(1);
        let tradutor = Traducao(|t: &[String]| {
            assert_eq!(t.len(), 2);
            Ok(Resultado {
                traducoes: vec!["ACIM".into(), "[pt] ok".into()],
                marcadas: vec![0, 1],
                puladas: vec![],
                etapas: vec![],
                versao_prompt: "teste",
            })
        });
        let ocr = OcrFalso(|_: &[u8]| {
            vec![
                det("acim", [100.0, 300.0, 300.0, 400.0]),
                det("ok", [100.0, 500.0, 300.0, 600.0]),
            ]
        });
        preparar(&banco, 1, &Cancelar::novo(), &ocr, &tradutor);
        let c = trava(&banco);
        assert_eq!(itens(&c), vec![(100, "".into()), (100, "[pt] ok".into())]);
        assert_eq!(
            paginas(&c)[0].1,
            "2 fala(s) com contexto ou OCR incerto segundo o modelo; tradução aplicada."
        );
        let json: String = c
            .query_row("SELECT ocr_json FROM work_pages", [], |r| r.get(0))
            .unwrap();
        assert_eq!(json.matches("\"doubtful\":true").count(), 2);
    }

    #[test]
    fn resposta_incompleta_manda_para_revisao() {
        let (banco, _dir) = base(1);
        let tradutor = Traducao(|_: &[String]| {
            Ok(Resultado {
                traducoes: vec!["".into(), "x".into()],
                marcadas: vec![],
                puladas: vec![],
                etapas: vec![],
                versao_prompt: "teste",
            })
        });
        preparar(
            &banco,
            1,
            &Cancelar::novo(),
            &OcrFalso(duas_falas),
            &tradutor,
        );
        let c = trava(&banco);
        assert_eq!(
            paginas(&c),
            vec![(
                "review".into(),
                "A tradução não concluiu todos os balões.".into()
            )]
        );
        // Sem nenhuma fala traduzida e sem outra versão: capítulo parcial.
        assert_eq!(capitulo(&c).0, "partial");
    }

    #[test]
    fn capitulo_sem_deteccao_vai_para_revisao() {
        let (banco, _dir) = base(2);
        preparar(
            &banco,
            1,
            &Cancelar::novo(),
            &OcrFalso(|_: &[u8]| vec![]),
            &Prefixo,
        );
        let c = trava(&banco);
        assert!(
            paginas(&c)
                .iter()
                .all(|p| p.0 == "review" && p.1.starts_with("Não foi possível confirmar"))
        );
        assert_eq!(capitulo(&c).0, "partial");
    }

    #[test]
    fn erro_do_tradutor_e_cancelamento() {
        let (banco, _dir) = base(1);
        let tradutor =
            Traducao(|_: &[String]| Err(ErroTraducao::novo("provider_failed", "caiu", 503)));
        preparar(
            &banco,
            1,
            &Cancelar::novo(),
            &OcrFalso(duas_falas),
            &tradutor,
        );
        {
            let c = trava(&banco);
            assert_eq!(capitulo(&c), ("queued".into(), "error".into()));
            // A leitura ficou guardada; a próxima vez só traduz.
            assert_eq!(paginas(&c)[0].0, "translation");
            c.execute("DELETE FROM translation_cooldown", []).unwrap();
        }
        // Cancelada no meio: volta para a fila sem contar tentativa.
        let cancelar = Cancelar::novo();
        cancelar.cancelar();
        preparar(&banco, 1, &cancelar, &OcrFalso(duas_falas), &Prefixo);
        let c = trava(&banco);
        let tentativas: i64 = c
            .query_row("SELECT attempts FROM work_chapters", [], |r| r.get(0))
            .unwrap();
        assert_eq!((capitulo(&c).0.as_str(), tentativas), ("queued", 1));
    }

    #[test]
    fn proximo_capitulo_so_baixado_e_lido() {
        let (banco, _dir) = base(2);
        let c = trava(&banco);
        // Páginas baixadas mas sem leitura: em inglês ainda falta o OCR.
        assert_eq!(proximo_capitulo(&c, &[], &[]).unwrap(), None);
        c.execute("UPDATE work_pages SET ocr_json='[]'", [])
            .unwrap();
        assert_eq!(proximo_capitulo(&c, &[], &[]).unwrap(), Some((1, 1)));
        assert_eq!(proximo_capitulo(&c, &[1], &[]).unwrap(), None);
        assert_eq!(proximo_capitulo(&c, &[], &[1]).unwrap(), None);
        // No idioma de destino não precisa de leitura.
        c.execute_batch(
            "UPDATE work_pages SET ocr_json=NULL; UPDATE work_chapters SET language='pt-BR';",
        )
        .unwrap();
        assert_eq!(proximo_capitulo(&c, &[], &[]).unwrap(), Some((1, 1)));
        c.execute("UPDATE work_pages SET image_id=NULL WHERE id=11", [])
            .unwrap();
        assert_eq!(proximo_capitulo(&c, &[], &[]).unwrap(), None);
    }

    #[test]
    fn ajudantes() {
        assert!(inalterada("ACIM!", "acim"));
        assert!(!inalterada("Acima", "acim"));
        assert!(verdadeiro(Some(&Value::from(1))));
        assert!(!verdadeiro(Some(&Value::from(""))));
        assert!(!verdadeiro(None));
        assert_eq!(
            sobreposicao_horizontal(&[0.0, 0.0, 100.0, 1.0], &[50.0, 0.0, 250.0, 1.0]),
            0.5
        );
    }

    /// Um capítulo em inglês da biblioteca de teste, numa cópia temporária: o OCR local lê, o
    /// tradutor falso traduz e o desenho gera a imagem final de cada página.
    #[test]
    #[ignore = "usa a biblioteca de teste e os modelos locais"]
    fn ponta_a_ponta_na_copia_da_biblioteca() {
        const CAPITULO: i64 = 27329;
        let pasta = std::env::temp_dir().join(format!("koma-fila-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&pasta);
        std::fs::create_dir_all(&pasta).unwrap();
        let copia = pasta.join("local.sqlite");
        crate::fontes::mangadex::tests::banco_de_teste()
            .execute("VACUUM INTO ?", [copia.to_string_lossy()])
            .unwrap();
        let c = Connection::open(&copia).unwrap();
        let imagens: Vec<(i64, String)> = c
            .prepare("SELECT i.id,i.original_path FROM section_images i JOIN work_chapters k ON k.section_id=i.section_id WHERE k.id=?")
            .unwrap()
            .query_map([CAPITULO], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(imagens.len(), 2);
        for (id, original) in &imagens {
            let destino = pasta.join(
                Path::new(original)
                    .strip_prefix(Path::new(original).ancestors().nth(4).unwrap())
                    .unwrap(),
            );
            std::fs::create_dir_all(destino.parent().unwrap()).unwrap();
            std::fs::copy(original, &destino).unwrap();
            c.execute(
                "UPDATE section_images SET original_path=?,translated_path=NULL WHERE id=?",
                params![destino.to_string_lossy(), id],
            )
            .unwrap();
        }
        c.execute_batch(&format!(
            "DELETE FROM section_image_ocr_items WHERE section_image_id IN (SELECT i.id FROM section_images i JOIN work_chapters k ON k.section_id=i.section_id WHERE k.id={CAPITULO});
             UPDATE work_pages SET ocr_json=NULL,state='ocr',message='',recovery_attempted=0,upgrade_pending=0,render_stale=0 WHERE chapter_id={CAPITULO};
             UPDATE work_chapters SET state='queued',retry_after=0 WHERE id={CAPITULO};
             UPDATE works SET paused=0 WHERE id=(SELECT work_id FROM work_chapters WHERE id={CAPITULO});
             DELETE FROM translation_cooldown;"
        ))
        .unwrap();
        let mut t = crate::configuracoes::traducao_padrao();
        t["enabled"] = true.into();
        crate::configuracoes::salvar_traducao(&c, &t).unwrap();
        let banco = Mutex::new(c);

        preparar(
            &banco,
            CAPITULO,
            &Cancelar::novo(),
            &crate::fila::OcrLocal,
            &Prefixo,
        );
        let c = trava(&banco);
        let estados: Vec<String> = c
            .prepare("SELECT state FROM work_pages WHERE chapter_id=? ORDER BY page_index")
            .unwrap()
            .query_map([CAPITULO], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(estados.iter().all(|e| e == "ready"), "{estados:?}");
        let falas: Vec<String> = c
            .prepare("SELECT o.translated_text FROM section_image_ocr_items o JOIN section_images i ON i.id=o.section_image_id JOIN work_chapters k ON k.section_id=i.section_id WHERE k.id=?")
            .unwrap()
            .query_map([CAPITULO], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(!falas.is_empty() && falas.iter().all(|f| f.is_empty() || f.starts_with("[pt] ")));
        eprintln!("falas: {falas:?}");
        assert_eq!(capitulo_de(&c, CAPITULO), "rendering");

        for (id, _) in &imagens {
            crate::desenho::pagina::render_work_page(&c, *id).unwrap();
            let final_: String = c
                .query_row(
                    "SELECT translated_path FROM section_images WHERE id=?",
                    [id],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(final_.starts_with(&*pasta.to_string_lossy()) && Path::new(&final_).exists());
            eprintln!("desenhada: {final_}");
        }
    }

    fn capitulo_de(c: &Connection, id: i64) -> String {
        c.query_row("SELECT state FROM work_chapters WHERE id=?", [id], |r| {
            r.get(0)
        })
        .unwrap()
    }
}
