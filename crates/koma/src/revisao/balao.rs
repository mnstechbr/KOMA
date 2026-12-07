//! O editor de balões do leitor (`balloon-edit.ts`): troca a tradução de um balão (e da outra
//! metade, numa fala cortada entre imagens) e guarda a correção no glossário da obra. Desenhar
//! as páginas de novo fica com quem chama (`desenho::pagina::render_work_page`).

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};

use super::fatiar;
use crate::traducao::json_js::{stringify, trim};
use crate::traducao::nomes::{correcoes_da_obra, termo_trocado};

/// O que mudou: as imagens para desenhar de novo e o termo guardado (`{ images, term }`).
pub struct Edicao {
    pub imagens: Vec<i64>,
    pub termo: Option<(String, String)>,
}

fn fala(c: &Connection, imagem: i64, det: f64) -> rusqlite::Result<Option<(String, String)>> {
    c.query_row(
        "SELECT ocr_text, translated_text FROM section_image_ocr_items WHERE section_image_id=? AND det_id=?",
        params![imagem, det as i64],
        |r| {
            Ok((
                r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
            ))
        },
    )
    .optional()
}

fn trocar(c: &Connection, imagem: i64, det: f64, valor: &str) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE section_image_ocr_items SET translated_text=? WHERE section_image_id=? AND det_id=?",
        params![valor, imagem, det as i64],
    )?;
    Ok(())
}

fn deteccoes(ocr: Option<String>) -> Vec<Value> {
    match serde_json::from_str::<Value>(ocr.as_deref().filter(|s| !s.is_empty()).unwrap_or("[]")) {
        Ok(Value::Array(l)) => l,
        _ => Vec::new(),
    }
}

fn caixa(d: &Value) -> Option<[f64; 4]> {
    let b = d.get("box")?.as_array()?;
    let n = |i: usize| b.get(i).and_then(Value::as_f64).unwrap_or(f64::NAN);
    Some([n(0), n(1), n(2), n(3)])
}

fn marcado(d: &Value, chave: &str) -> bool {
    crate::traducao::json_js::verdadeiro(d.get(chave))
}

/// `rememberCorrection(database, workId, source, before, after)`.
pub fn lembrar_correcao(
    c: &Connection,
    obra: i64,
    origem: &str,
    antes: &str,
    depois: &str,
) -> rusqlite::Result<Option<(String, String)>> {
    let (termos, falas) = correcoes_da_obra(c, obra)?;
    let termo = if trim(antes).is_empty() {
        None
    } else {
        termo_trocado(antes, depois)
    };
    let mut termos: Vec<(String, Value)> = termos.into_iter().collect();
    if let Some((a, d)) = &termo {
        termos.retain(|(k, _)| k != a);
        termos.push((a.clone(), json!(d)));
        let sobra = termos.len().saturating_sub(60);
        termos.drain(..sobra);
    }
    let mut falas = falas;
    let origem = trim(origem);
    if !origem.is_empty() && !trim(depois).is_empty() {
        falas.retain(|l| l.get("source").and_then(Value::as_str) != Some(origem));
        falas.push(json!({ "source": fatiar(origem, 300), "after": fatiar(trim(depois), 300) }));
        let sobra = falas.len().saturating_sub(20);
        falas.drain(..sobra);
    }
    let valor = json!({ "terms": Value::Object(termos.into_iter().collect::<Map<_, _>>()), "lines": falas });
    crate::kv::gravar(
        c,
        &format!("koma:work-corrections:v1:{obra}"),
        &stringify(&valor),
        Some(0),
    )?;
    Ok(termo)
}

/// `editBalloon(database, chapterId, pageId, detId, text)` sem o desenho: `None` quando a página
/// ou o balão não existem.
pub fn editar_balao(
    c: &Connection,
    capitulo: i64,
    pagina: f64,
    det: f64,
    texto: &str,
) -> rusqlite::Result<Option<Edicao>> {
    let achada: Option<(i64, i64, i64, Option<String>, i64)> = c
        .query_row(
            "SELECT p.id, p.page_index, p.image_id, p.ocr_json, c.work_id FROM work_pages p JOIN work_chapters c ON c.id=p.chapter_id
             WHERE p.id=? AND p.chapter_id=? AND p.image_id IS NOT NULL",
            params![pagina as i64, capitulo],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((id_pagina, indice, imagem, ocr, obra)) = achada else {
        return Ok(None);
    };
    let Some((mut origem, mut antes)) = fala(c, imagem, det)? else {
        return Ok(None);
    };
    let valor = fatiar(trim(&texto.replace('\r', "")), 600).to_string();
    let mut imagens = vec![imagem];
    // Fala cortada entre imagens: as duas metades usam a mesma tradução.
    let mut lista = deteccoes(ocr);
    let minha = lista
        .iter()
        .position(|d| d.get("det_id").and_then(Value::as_f64) == Some(det));
    if let Some(propria) = minha.map(|i| &lista[i])
        && let Some(cx) = caixa(propria)
        && (marcado(propria, "continued") || marcado(propria, "continues"))
    {
        let continuada = marcado(propria, "continued");
        let continua = marcado(propria, "continues");
        let outra: Option<(i64, Option<String>)> = c
            .query_row(
                "SELECT image_id, ocr_json FROM work_pages WHERE chapter_id=? AND page_index=? AND image_id IS NOT NULL",
                params![capitulo, indice + if continuada { 1 } else { -1 }],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let sobreposto = |a: [f64; 4], b: [f64; 4]| {
            (a[2].min(b[2]) - a[0].max(b[0])).max(0.0) / (a[2] - a[0]).min(b[2] - b[0]).max(1.0)
        };
        if let Some((outra_imagem, outro_ocr)) = outra {
            let par = deteccoes(outro_ocr).into_iter().find(|e| {
                caixa(e).is_some_and(|b| {
                    marcado(e, if continuada { "continues" } else { "continued" })
                        && sobreposto(b, cx) >= 0.4
                })
            });
            if let Some(par) = par {
                let det_par = par
                    .get("det_id")
                    .and_then(Value::as_f64)
                    .unwrap_or(f64::NAN);
                if continua && let Some((o, a)) = fala(c, outra_imagem, det_par)? {
                    if !o.is_empty() {
                        origem = o;
                    }
                    if !a.is_empty() {
                        antes = a;
                    }
                }
                trocar(c, outra_imagem, det_par, &valor)?;
                imagens.push(outra_imagem);
            }
        }
    }
    trocar(c, imagem, det, &valor)?;
    // Fala corrigida pelo leitor: a releitura automática não a troca de novo.
    if let Some(i) = minha
        && let Some(d) = lista[i].as_object_mut()
    {
        d.insert("seen".into(), Value::Bool(true));
        c.execute(
            "UPDATE work_pages SET ocr_json=? WHERE id=?",
            params![stringify(&Value::Array(lista)), id_pagina],
        )?;
    }
    let termo = if !valor.is_empty() && valor != antes {
        lembrar_correcao(c, obra, &origem, &antes, &valor)?
    } else {
        None
    };
    Ok(Some(Edicao { imagens, termo }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste::banco;

    fn semear(c: &Connection) {
        c.execute_batch(
            r#"PRAGMA foreign_keys = OFF;
             INSERT INTO works (id,user_id,source,source_id,title,metadata_json,created_at,updated_at) VALUES (1,1,'s','1','Obra','{}','t','t');
             INSERT INTO work_chapters (id,work_id,chapter_key,source_id,title,language,position,page_count,created_at,updated_at) VALUES (2,1,'a','a','A','en',1,2,'t','t');
             INSERT INTO work_pages (id,chapter_id,page_index,source_file,image_id,state,ocr_json) VALUES
               (10,2,0,'1',7,'ready','[{"det_id":0,"box":[0,0,10,10],"continued":true},{"det_id":1,"box":[0,0,5,5]}]'),
               (11,2,1,'2',8,'ready','[{"det_id":4,"box":[2,0,12,10],"continues":true,"seen":false}]');
             INSERT INTO section_image_ocr_items (section_image_id,det_id,x1,y1,x2,y2,ocr_text,translated_text,created_at) VALUES
               (7,0,0,0,1,1,'Go to','Vá para','t'), (7,1,0,0,1,1,'Hi','Oi','t'), (8,4,0,0,1,1,'Tokyo Tower','a torre','t');"#,
        )
        .unwrap();
    }

    fn traducao(c: &Connection, imagem: i64, det: i64) -> String {
        c.query_row(
            "SELECT translated_text FROM section_image_ocr_items WHERE section_image_id=? AND det_id=?",
            [imagem, det],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn balao_cortado_troca_as_duas_metades() {
        let c = banco();
        semear(&c);
        assert!(editar_balao(&c, 2, 99.0, 0.0, "x").unwrap().is_none());
        assert!(editar_balao(&c, 2, 10.0, 9.0, "x").unwrap().is_none());
        let e = editar_balao(&c, 2, 11.0, 4.0, " a Torre de Tóquio\r ")
            .unwrap()
            .unwrap();
        assert_eq!(e.imagens, [8, 7]);
        assert_eq!(traducao(&c, 8, 4), "a Torre de Tóquio");
        assert_eq!(traducao(&c, 7, 0), "a Torre de Tóquio");
        assert_eq!(traducao(&c, 7, 1), "Oi");
        let ocr: String = c
            .query_row("SELECT ocr_json FROM work_pages WHERE id=11", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            ocr,
            r#"[{"det_id":4,"box":[2,0,12,10],"continues":true,"seen":true}]"#
        );
        let guardado = crate::kv::ler_direto(&c, "koma:work-corrections:v1:1")
            .unwrap()
            .unwrap();
        assert!(
            guardado.contains(r#""lines":[{"source":"Go to","after":"a Torre de Tóquio"}]"#),
            "{guardado}"
        );
    }

    #[test]
    fn balao_simples_guarda_o_termo() {
        let c = banco();
        semear(&c);
        let e = editar_balao(&c, 2, 10.0, 1.0, "Olá").unwrap().unwrap();
        assert_eq!(e.imagens, [7]);
        assert_eq!(e.termo, termo_trocado("Oi", "Olá"));
        let ocr: String = c
            .query_row("SELECT ocr_json FROM work_pages WHERE id=10", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(
            ocr.ends_with(r#"{"det_id":1,"box":[0,0,5,5],"seen":true}]"#),
            "{ocr}"
        );
        // O mesmo texto: nada a lembrar.
        let e = editar_balao(&c, 2, 10.0, 1.0, "Olá").unwrap().unwrap();
        assert!(e.termo.is_none());
    }
}
