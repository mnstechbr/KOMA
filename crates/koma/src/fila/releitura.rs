//! Releitura de páginas já traduzidas (`upgradeWorkPage`, work-automation.ts): lê de novo com o
//! OCR atual e só manda ao tradutor as falas que mudaram.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use rusqlite::{Connection, params, params_from_iter};

use super::erros::Erro;
use super::marcas::marcas_repetidas;
use super::preparar::{inalterada, ler_deteccoes};
use super::{Ocr, Traduz};
use crate::desenho::itens::similaridade;
use crate::fontes::downloads::trava;
use crate::leitura::pagina::substituir_itens;
use crate::leitura::saida::{Deteccao, legivel, ocr_json};
use crate::traducao::json_js::trim;
use crate::traducao::nomes::glossario_da_obra;
use crate::traducao::{Cancelar, ErroTraducao};

/// Chave do pedido de refazer leitura e desenho de obras inteiras.
const REFAZER: &str = "koma:reprocess-works:v1";

/// Uma página marcada para reler.
#[derive(Debug, Clone, PartialEq)]
pub struct Pagina {
    pub id: i64,
    pub imagem: i64,
    pub capitulo: i64,
    pub lingua: String,
    pub obra: i64,
    pub alvo: Option<String>,
}

/// `repository.nextPagesToUpgrade(excluded, limit)`.
pub fn proximas_paginas(
    c: &Connection,
    excluidas: &[i64],
    limite: usize,
) -> rusqlite::Result<Vec<Pagina>> {
    let filtro = if excluidas.is_empty() {
        String::new()
    } else {
        format!("AND p.id NOT IN ({})", vec!["?"; excluidas.len()].join(","))
    };
    let sql = format!(
        "SELECT p.id,p.image_id,p.chapter_id,c.language,c.work_id,w.target_language FROM work_pages p JOIN work_chapters c ON c.id=p.chapter_id JOIN works w ON w.id=c.work_id
      WHERE p.upgrade_pending=1 AND p.image_id IS NOT NULL AND w.paused=0 AND NOT EXISTS(SELECT 1 FROM work_chapter_cloud k WHERE k.chapter_id=c.id AND k.evicted=1)
      {filtro} ORDER BY c.work_id,c.position,p.page_index LIMIT ?"
    );
    let valores = excluidas.iter().copied().chain([limite as i64]);
    c.prepare(&sql)?
        .query_map(params_from_iter(valores), |r| {
            Ok(Pagina {
                id: r.get(0)?,
                imagem: r.get(1)?,
                capitulo: r.get(2)?,
                lingua: r.get(3)?,
                obra: r.get(4)?,
                alvo: r.get(5)?,
            })
        })?
        .collect()
}

/// `reprocessRequestedWorks` (worker.ts): marca as páginas das obras pedidas e apaga o pedido.
pub fn pedido_de_refazer(c: &Connection) -> rusqlite::Result<usize> {
    let texto: Option<String> = c
        .query_row("SELECT value FROM kv_store WHERE key=?", [REFAZER], |r| {
            r.get(0)
        })
        .ok();
    let obras: Vec<i64> = texto
        .and_then(|t| serde_json::from_str::<Vec<serde_json::Value>>(&t).ok())
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_i64())
        .collect();
    if obras.is_empty() {
        return Ok(0);
    }
    let tx = c.unchecked_transaction()?;
    let n = tx.execute(
        &format!(
            "UPDATE work_pages SET upgrade_pending=1 WHERE image_id IS NOT NULL AND state IN ('ready','review') AND chapter_id IN (SELECT id FROM work_chapters WHERE work_id IN ({}))",
            vec!["?"; obras.len()].join(",")
        ),
        params_from_iter(&obras),
    )?;
    tx.execute("DELETE FROM kv_store WHERE key=?", [REFAZER])?;
    tx.commit()?;
    eprintln!("[KOMA] Obras marcadas para refazer leitura e desenho");
    Ok(n)
}

fn area(b: &[f64; 4]) -> f64 {
    (b[2] - b[0]).max(0.0) * (b[3] - b[1]).max(0.0)
}

/// A parte em comum sobre a menor das duas caixas.
fn sobreposicao(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    let comum = area(&[
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]);
    comum / area(a).min(area(b)).max(1.0)
}

/// `upgradeWorkPage(page, signal)`: devolve quantas falas foram ao tradutor.
pub fn reler_pagina(
    banco: &Mutex<Connection>,
    pagina: &Pagina,
    ocr: &dyn Ocr,
    tradutor: &dyn Traduz,
    cancelar: &Cancelar,
) -> Result<usize, Erro> {
    if cancelar.cancelado() {
        return Ok(0); // pausado antes da leitura: a página segue pendente
    }
    let (caminho, antigas) = {
        let c = trava(banco);
        let caminho: String = c.query_row(
            "SELECT original_path FROM section_images WHERE id=?",
            [pagina.imagem],
            |r| r.get(0),
        )?;
        let antigas: Vec<([f64; 4], String, String)> = c
            .prepare("SELECT x1,y1,x2,y2,ocr_text,translated_text FROM section_image_ocr_items WHERE section_image_id=?")?
            .query_map([pagina.imagem], |r| {
                Ok(([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?], r.get(4)?, r.get(5)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        (caminho, antigas)
    };
    let bytes = std::fs::read(caminho)?;
    let mut deteccoes: Vec<Deteccao> = ocr
        .reler(&pagina.lingua, &bytes)?
        .into_iter()
        .filter(legivel)
        .collect();
    // A marca d'água se reconhece comparando com as outras páginas do capítulo.
    let vizinhas: Vec<(f64, Vec<Deteccao>)> = {
        let c = trava(banco);
        let altura: f64 = c.query_row(
            "SELECT COALESCE(height,0) FROM work_pages WHERE id=?",
            [pagina.id],
            |r| r.get(0),
        )?;
        let mut v = vec![(altura, Vec::new())];
        let guardadas: Vec<(Option<f64>, String)> = c
            .prepare("SELECT height,ocr_json FROM work_pages WHERE chapter_id=? AND ocr_json IS NOT NULL AND id<>?")?
            .query_map(params![pagina.capitulo, pagina.id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        for (h, json) in guardadas {
            v.push((h.unwrap_or(0.0), ler_deteccoes(&json).unwrap_or_default()));
        }
        v
    };
    let marcas: HashSet<usize> = {
        let mut entrada: Vec<(f64, Vec<&Deteccao>)> = vizinhas
            .iter()
            .map(|(h, d)| (*h, d.iter().collect()))
            .collect();
        entrada[0].1 = deteccoes.iter().collect();
        marcas_repetidas(&entrada)
            .into_iter()
            .filter(|&(p, _)| p == 0)
            .map(|(_, i)| i)
            .collect()
    };
    let mut valores: HashMap<usize, String> = HashMap::new();
    let mut faltando = Vec::new();
    for (i, d) in deteccoes.iter().enumerate() {
        if marcas.contains(&i) {
            continue;
        }
        let antiga = antigas.iter().find(|(caixa, texto, traducao)| {
            !trim(traducao).is_empty()
                && sobreposicao(caixa, &d.caixa) > 0.5
                && similaridade(texto, &d.ocr_text) >= 0.85
        });
        match antiga {
            Some((_, _, traducao)) => {
                valores.insert(i, traducao.clone());
            }
            None => faltando.push(i),
        }
    }
    if !faltando.is_empty() {
        let textos: Vec<String> = faltando
            .iter()
            .map(|&i| trim(&deteccoes[i].ocr_text).to_string())
            .collect();
        let glossario = glossario_da_obra(&trava(banco), pagina.obra)?;
        let alvo = pagina
            .alvo
            .as_deref()
            .filter(|a| !a.is_empty())
            .unwrap_or("pt-br");
        let r = tradutor.traduzir(&textos, &pagina.lingua, alvo, Some(&glossario), cancelar)?;
        if r.traducoes.len() != textos.len() {
            return Err(ErroTraducao::novo(
                "incomplete_response",
                "A tradução não concluiu todos os balões.",
                502,
            )
            .into());
        }
        let marcadas: HashSet<usize> = r.marcadas.iter().copied().collect();
        for (n, &i) in faltando.iter().enumerate() {
            let v = trim(&r.traducoes[n]).to_string();
            let duvidosa = marcadas.contains(&n);
            if duvidosa {
                deteccoes[i].extras.insert("doubtful".into(), true.into());
            }
            if !v.is_empty() && !(duvidosa && inalterada(&v, &deteccoes[i].ocr_text)) {
                valores.insert(i, v);
            }
        }
    }
    let c = trava(banco);
    let tx = c.unchecked_transaction()?;
    substituir_itens(&tx, pagina.imagem, &deteccoes, &valores)?;
    tx.execute(
        "UPDATE work_pages SET ocr_json=?,upgrade_pending=0 WHERE id=?",
        params![ocr_json(&deteccoes), pagina.id],
    )?;
    if valores.is_empty() {
        tx.execute(
            "UPDATE work_pages SET render_stale=0 WHERE id=?",
            [pagina.id],
        )?;
        tx.execute(
            "UPDATE section_images SET translated_path=NULL WHERE id=?",
            [pagina.imagem],
        )?;
    } else {
        tx.execute(
            "UPDATE work_pages SET render_stale=1 WHERE id=?",
            [pagina.id],
        )?;
    }
    if !valores.is_empty() || deteccoes.is_empty() {
        let mensagem = if deteccoes.is_empty() {
            "Nenhum diálogo encontrado após nova leitura; original preservado."
        } else {
            ""
        };
        tx.execute(
            "UPDATE work_pages SET state='ready',message=? WHERE id=? AND state='review'",
            params![mensagem, pagina.id],
        )?;
        tx.execute(
            "UPDATE work_chapters SET state='ready',message='' WHERE state='partial' AND id=(SELECT chapter_id FROM work_pages WHERE id=?) AND NOT EXISTS(SELECT 1 FROM work_pages WHERE chapter_id=work_chapters.id AND state<>'ready')",
            [pagina.id],
        )?;
    }
    tx.commit()?;
    Ok(faltando.len())
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::fila::teste::{OcrFalso, Prefixo, Traducao, det};

    fn base() -> (Mutex<Connection>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "koma-releitura-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let arquivo = dir.join("0.png");
        std::fs::write(&arquivo, [0u8]).unwrap();
        let c = crate::banco::teste::banco();
        c.execute_batch(
            "INSERT INTO users(id,name,email,password_hash,created_at,updated_at) VALUES (1,'u','u@x','h','t','t');
             INSERT INTO works(id,user_id,source,source_id,title,metadata_json,target_language,created_at,updated_at) VALUES (1,1,'s','x','Obra','{}','pt-br','t','t');
             INSERT INTO sections(id,user_id,name,priority,status,internal_status,source_lang,target_lang,provider_lang,include_logs,created_at,updated_at) VALUES (1,1,'s',10,'processing','queued','en','pt-br','en',0,'t','t');
             INSERT INTO work_chapters(id,work_id,chapter_key,source_id,title,language,position,page_count,section_id,state,created_at,updated_at) VALUES (1,1,'k','x','t','en',1,1,1,'partial','t','t');",
        )
        .unwrap();
        c.execute(
            "INSERT INTO section_images(id,section_id,order_index,original_name,mime,size_bytes,original_path,created_at,updated_at) VALUES (100,1,0,'p','image/png',1,?,'t','t')",
            [arquivo.to_string_lossy()],
        )
        .unwrap();
        c.execute_batch(
            "INSERT INTO work_pages(id,chapter_id,page_index,source_file,image_id,height,state,ocr_json,upgrade_pending) VALUES (10,1,0,'p',100,1000,'review','[]',1);",
        )
        .unwrap();
        // Uma fala antiga já traduzida.
        let antiga = det("Hello there", [100.0, 300.0, 300.0, 400.0]);
        substituir_itens(
            &c,
            100,
            &[antiga],
            &HashMap::from([(0, "Olá aí".to_string())]),
        )
        .unwrap();
        (Mutex::new(c), dir)
    }

    #[test]
    fn so_traduz_o_que_mudou() {
        let (banco, _dir) = base();
        let paginas = proximas_paginas(&trava(&banco), &[], 10).unwrap();
        assert_eq!(paginas.len(), 1);
        assert!(
            proximas_paginas(&trava(&banco), &[10], 10)
                .unwrap()
                .is_empty()
        );
        let enviados = Mutex::new(Vec::new());
        let tradutor = Traducao(|t: &[String]| {
            enviados.lock().unwrap().extend(t.iter().cloned());
            Prefixo.traduzir(t, "", "", None, &Cancelar::novo())
        });
        let ocr = OcrFalso(|_: &[u8]| {
            vec![
                det("Hello there!", [102.0, 302.0, 300.0, 400.0]),
                det("New line", [100.0, 500.0, 300.0, 600.0]),
            ]
        });
        let n = reler_pagina(&banco, &paginas[0], &ocr, &tradutor, &Cancelar::novo()).unwrap();
        assert_eq!(n, 1);
        assert_eq!(*enviados.lock().unwrap(), vec!["New line".to_string()]);
        let c = trava(&banco);
        let itens: Vec<String> = c
            .prepare("SELECT translated_text FROM section_image_ocr_items ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(itens, vec!["Olá aí", "[pt] New line"]);
        let (estado, pendente, velha): (String, i64, i64) = c
            .query_row(
                "SELECT state,upgrade_pending,render_stale FROM work_pages",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((estado.as_str(), pendente, velha), ("ready", 0, 1));
        let cap: String = c
            .query_row("SELECT state FROM work_chapters", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cap, "ready");
    }

    #[test]
    fn pedido_de_refazer_marca_e_apaga() {
        let (banco, _dir) = base();
        let c = trava(&banco);
        c.execute("UPDATE work_pages SET upgrade_pending=0", [])
            .unwrap();
        c.execute(
            "INSERT INTO kv_store(key,value) VALUES (?,'[1,\"x\",99]')",
            [REFAZER],
        )
        .unwrap();
        assert_eq!(pedido_de_refazer(&c).unwrap(), 1);
        let pendente: i64 = c
            .query_row("SELECT upgrade_pending FROM work_pages", [], |r| r.get(0))
            .unwrap();
        assert_eq!(pendente, 1);
        // O pedido some e não roda de novo.
        assert_eq!(pedido_de_refazer(&c).unwrap(), 0);
        // Obra pausada não entra na releitura.
        c.execute("UPDATE works SET paused=1", []).unwrap();
        assert!(proximas_paginas(&c, &[], 10).unwrap().is_empty());
    }
}
