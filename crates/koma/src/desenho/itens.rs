//! Peça P: as falas de uma página a partir do banco (`workPageItems`, spec-render §1.3).
//! Mesmas regras da versão anterior do KOMA: título da obra fora, balões cortados entre imagens juntados
//! (as duas metades desenham a fala inteira), tipo e linhas vindos do `ocr_json`.
//!
//! shortcut: `\p{L}` vira `is_alphanumeric()` na `similaridade` (conta também marcas
//! Other_Alphabetic, como sinais de vogal índicos); trocar por tabela Unicode se aparecer
//! título em escrita com essas marcas.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;

use super::{Caixa, ErroDesenho, Item, Res, Tipo};
use crate::traducao::json_js::{trim, verdadeiro};

/// Folga do corte da imagem em que a fala "encosta" (`EDGE`).
const BORDA: f64 = 8.0;

fn erro(e: impl std::fmt::Display) -> ErroDesenho {
    ErroDesenho(e.to_string())
}

/// Uma detecção do `ocr_json`, só com o que o desenho lê (`OcrDetection`).
#[derive(Clone, Debug, Default)]
struct Deteccao {
    det_id: Option<i64>,
    cls_name: Option<String>,
    caixa: Option<Caixa>,
    ocr_text: Option<String>,
    linhas: Option<Vec<Caixa>>,
    continued: bool,
    continues: bool,
}

fn caixa(v: Option<&Value>) -> Option<Caixa> {
    let l = v?.as_array()?;
    if l.len() < 4 {
        return None;
    }
    let mut r = [0.0; 4];
    for (i, x) in l.iter().take(4).enumerate() {
        r[i] = x.as_f64()?;
    }
    Some(r)
}

impl Deteccao {
    fn de_valor(v: &Value) -> Deteccao {
        let texto = |chave: &str| v.get(chave).and_then(Value::as_str).map(str::to_string);
        Deteccao {
            // O banco guarda `det_id` inteiro; um valor fracionário nunca casa com ele.
            det_id: v
                .get("det_id")
                .and_then(Value::as_f64)
                .filter(|f| f.fract() == 0.0)
                .map(|f| f as i64),
            cls_name: texto("cls_name"),
            caixa: caixa(v.get("box")),
            ocr_text: texto("ocr_text"),
            linhas: v
                .get("lines")
                .and_then(Value::as_array)
                .map(|l| l.iter().filter_map(|x| caixa(Some(x))).collect()),
            continued: verdadeiro(v.get("continued")),
            continues: verdadeiro(v.get("continues")),
        }
    }
}

/// `JSON.parse(texto) as OcrDetection[]`: uma lista (qualquer outra coisa derruba, como `.map`).
fn ler_deteccoes(texto: &str) -> Res<Vec<Deteccao>> {
    match serde_json::from_str::<Value>(texto).map_err(erro)? {
        Value::Array(l) => Ok(l.iter().map(Deteccao::de_valor).collect()),
        _ => Err(erro("ocr_json não é uma lista")),
    }
}

/// A página vizinha: detecções, altura (`height || 0`) e a imagem.
struct Vizinha {
    deteccoes: Vec<Deteccao>,
    altura: f64,
    imagem: Option<i64>,
}

fn sobreposicao_horizontal(a: &Caixa, b: &Caixa) -> f64 {
    (a[2].min(b[2]) - a[0].max(b[0])).max(0.0) / (a[2] - a[0]).min(b[2] - b[0]).max(1.0)
}

/// `touchesBottom`: a última linha (não a caixa do detector, que pode sobrar) chega a menos de
/// meia linha do corte.
fn encosta_embaixo(d: &Deteccao, altura: f64) -> bool {
    let Some(caixa) = d.caixa else { return false };
    // Ordenação estável por fim decrescente: em empate vale a primeira.
    let ultima = d.linhas.as_deref().unwrap_or_default().iter().fold(
        None::<&Caixa>,
        |melhor, l| match melhor {
            Some(m) if l[3] <= m[3] => Some(m),
            _ => Some(l),
        },
    );
    match ultima {
        Some(l) => l[3] >= altura - BORDA.max((l[3] - l[1]) * 0.4),
        None => caixa[3] >= altura - BORDA,
    }
}

/// `touchesTop`.
fn encosta_em_cima(d: &Deteccao) -> bool {
    let Some(caixa) = d.caixa else { return false };
    let primeira = d.linhas.as_deref().unwrap_or_default().iter().fold(
        None::<&Caixa>,
        |melhor, l| match melhor {
            Some(m) if l[1] >= m[1] => Some(m),
            _ => Some(l),
        },
    );
    match primeira {
        Some(l) => l[1] <= BORDA.max((l[3] - l[1]) * 0.4),
        None => caixa[1] <= BORDA,
    }
}

/// `splitBalloons`: pares (índice em `cima`, índice em `baixo`).
fn juntar_baloes(cima: &[&Deteccao], altura_cima: f64, baixo: &[&Deteccao]) -> Vec<(usize, usize)> {
    let mut pares = Vec::new();
    let mut usados = vec![false; baixo.len()];
    for (i, topo) in cima.iter().enumerate() {
        let Some(tc) = topo.caixa else { continue };
        // Metades já juntadas antes ficam juntas.
        if !topo.continued && !encosta_embaixo(topo, altura_cima) {
            continue;
        }
        let mut melhor: Option<(usize, f64)> = None;
        for (j, item) in baixo.iter().enumerate() {
            let Some(ic) = item.caixa else { continue };
            let serve = if topo.continued {
                item.continues
            } else {
                encosta_em_cima(item)
            };
            if !serve || usados[j] {
                continue;
            }
            let sobra = sobreposicao_horizontal(&tc, &ic);
            if sobra < 0.4 {
                continue;
            }
            // Ordenação estável por sobreposição decrescente: em empate vale o primeiro.
            if melhor.is_none_or(|(_, m)| sobra > m) {
                melhor = Some((j, sobra));
            }
        }
        if let Some((j, _)) = melhor {
            usados[j] = true;
            pares.push((i, j));
        }
    }
    pares
}

/// O que `across` devolve: a fala vista dos dois lados do corte.
struct Atravessada {
    linhas: Vec<Caixa>,
    caixa: Caixa,
    texto: Option<String>,
    origem: String,
    tipo: Option<String>,
}

fn deslocar(linhas: Option<&[Caixa]>, dy: f64) -> Vec<Caixa> {
    linhas
        .unwrap_or_default()
        .iter()
        .map(|l| [l[0], l[1] + dy, l[2], l[3] + dy])
        .collect()
}

/// `similarity` (render.ts:226): 1 − Levenshtein / maior tamanho, em unidades UTF-16, sobre o
/// texto em maiúsculas só com letras e números.
pub fn similaridade(a: &str, b: &str) -> f64 {
    let limpo = |t: &str| -> Vec<u16> {
        t.to_uppercase()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
            .encode_utf16()
            .collect()
    };
    let (x, y) = (limpo(a), limpo(b));
    if x.is_empty() || y.is_empty() {
        return 0.0;
    }
    let mut anterior: Vec<usize> = (0..=y.len()).collect();
    for i in 1..=x.len() {
        let mut atual = vec![i];
        for j in 1..=y.len() {
            let v = (anterior[j] + 1)
                .min(atual[j - 1] + 1)
                .min(anterior[j - 1] + usize::from(x[i - 1] != y[j - 1]));
            atual.push(v);
        }
        anterior = atual;
    }
    1.0 - anterior[y.len()] as f64 / x.len().max(y.len()) as f64
}

/// `workPageItems(db, imageId)`: as falas da página como o desenho as recebe.
pub fn work_page_items(banco: &Connection, imagem: i64) -> Res<Vec<Item>> {
    type Pagina = (Option<String>, i64, i64, Option<i64>);
    let pagina: Option<Pagina> = banco
        .query_row(
            "SELECT ocr_json, chapter_id, page_index, height FROM work_pages WHERE image_id=?",
            [imagem],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(erro)?;
    let deteccoes: HashMap<i64, Deteccao> = match pagina
        .as_ref()
        .and_then(|p| p.0.as_deref())
        .filter(|t| !t.is_empty())
    {
        Some(t) => ler_deteccoes(t)?
            .into_iter()
            .filter_map(|d| d.det_id.map(|id| (id, d)))
            .collect(),
        None => HashMap::new(),
    };
    let altura_pagina = pagina.as_ref().map_or(0.0, |p| p.3.unwrap_or(0) as f64);

    let vizinha = |deslocamento: i64| -> Res<Option<Vizinha>> {
        let Some(p) = &pagina else { return Ok(None) };
        let linha: Option<(Option<String>, Option<i64>, Option<i64>)> = banco
            .query_row(
                "SELECT ocr_json, height, image_id FROM work_pages WHERE chapter_id=? AND page_index=?",
                [p.1, p.2 + deslocamento],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(erro)?;
        match linha {
            Some((Some(json), altura, imagem)) if !json.is_empty() => Ok(Some(Vizinha {
                deteccoes: ler_deteccoes(&json)?,
                altura: altura.unwrap_or(0) as f64,
                imagem,
            })),
            _ => Ok(None),
        }
    };

    // Balão cortado entre esta imagem e a vizinha: as duas desenham a fala inteira sobre o
    // balão completo; cada uma mostra a parte que lhe cabe.
    let atravessa = |d: Option<&Deteccao>| -> Res<Option<Atravessada>> {
        let (Some(d), Some(_)) = (d, &pagina) else {
            return Ok(None);
        };
        let Some(propria) = d.caixa else {
            return Ok(None);
        };
        if d.continued {
            let Some(proxima) = vizinha(1)? else {
                return Ok(None);
            };
            let candidatas: Vec<&Deteccao> =
                proxima.deteccoes.iter().filter(|i| i.continues).collect();
            let Some(&(_, j)) = juntar_baloes(&[d], altura_pagina, &candidatas).first() else {
                return Ok(None);
            };
            let baixo = candidatas[j];
            let bc = baixo.caixa.unwrap_or_default();
            let mut linhas = d.linhas.clone().unwrap_or_default();
            linhas.extend(deslocar(baixo.linhas.as_deref(), altura_pagina));
            return Ok(Some(Atravessada {
                linhas,
                caixa: [
                    propria[0].min(bc[0]),
                    propria[1],
                    propria[2].max(bc[2]),
                    bc[3] + altura_pagina,
                ],
                texto: None,
                origem: d.ocr_text.clone().unwrap_or_default(),
                tipo: d.cls_name.clone(),
            }));
        }
        if d.continues {
            let Some(anterior) = vizinha(-1)? else {
                return Ok(None);
            };
            let cima: Vec<&Deteccao> = anterior.deteccoes.iter().filter(|i| i.continued).collect();
            let Some(&(i, _)) = juntar_baloes(&cima, anterior.altura, &[d]).first() else {
                return Ok(None);
            };
            let topo = cima[i];
            let tc = topo.caixa.unwrap_or_default();
            let texto: Option<String> = match (anterior.imagem, topo.det_id) {
                (Some(img), Some(det)) => banco
                    .query_row(
                        "SELECT translated_text FROM section_image_ocr_items WHERE section_image_id=? AND det_id=?",
                        [img, det],
                        |r| r.get::<_, Option<String>>(0),
                    )
                    .optional()
                    .map_err(erro)?
                    .flatten(),
                _ => None,
            };
            let mut linhas = deslocar(topo.linhas.as_deref(), -anterior.altura);
            linhas.extend(d.linhas.clone().unwrap_or_default());
            return Ok(Some(Atravessada {
                linhas,
                caixa: [
                    tc[0].min(propria[0]),
                    tc[1] - anterior.altura,
                    tc[2].max(propria[2]),
                    propria[3],
                ],
                texto: Some(trim(texto.as_deref().unwrap_or("")).to_string())
                    .filter(|t| !t.is_empty()),
                origem: topo.ocr_text.clone().unwrap_or_default(),
                tipo: topo.cls_name.clone(),
            }));
        }
        Ok(None)
    };

    type Linha = (i64, i64, i64, i64, i64, String, Option<String>);
    let linhas: Vec<Linha> = {
        let mut st = banco
            .prepare(
                "SELECT det_id,x1,y1,x2,y2,ocr_text,translated_text FROM section_image_ocr_items WHERE section_image_id=? ORDER BY id",
            )
            .map_err(erro)?;
        st.query_map([imagem], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .map_err(erro)?
        .collect::<Result<_, _>>()
        .map_err(erro)?
    };

    // O logotipo com o nome da obra (capa e créditos) não é fala: fica como está.
    let obra: Option<(String, String)> = banco
        .query_row(
            "SELECT w.title, w.metadata_json FROM works w JOIN work_chapters c ON c.work_id=w.id JOIN work_pages p ON p.chapter_id=c.id WHERE p.image_id=?",
            [imagem],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(erro)?;
    let mut titulos: Vec<String> = Vec::new();
    if let Some((titulo, metadados)) = obra {
        titulos.push(titulo);
        let json = if metadados.is_empty() {
            "{}"
        } else {
            &metadados
        };
        let v: Value = serde_json::from_str(json).map_err(erro)?;
        if let Some(Value::Array(apelidos)) = v.get("aliases") {
            titulos.extend(apelidos.iter().map(|a| {
                a.get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            }));
        }
    }
    let e_titulo = |texto: &str| titulos.iter().any(|t| similaridade(t, texto) >= 0.7);

    let mut itens = Vec::new();
    for (det_id, x1, y1, x2, y2, ocr_text, traduzido) in linhas {
        let traduzido = traduzido.unwrap_or_default();
        if trim(&traduzido).is_empty() || e_titulo(&ocr_text) {
            continue;
        }
        let deteccao = deteccoes.get(&det_id);
        let junta = atravessa(deteccao)?;
        // `joined?.kind ?? detection?.cls_name`
        let tipo = junta
            .as_ref()
            .and_then(|j| j.tipo.as_deref())
            .or_else(|| deteccao.and_then(|d| d.cls_name.as_deref()));
        itens.push(Item {
            caixa: junta
                .as_ref()
                .map_or([x1 as f64, y1 as f64, x2 as f64, y2 as f64], |j| j.caixa),
            texto: junta
                .as_ref()
                .and_then(|j| j.texto.clone())
                .unwrap_or_else(|| trim(&traduzido).to_string()),
            origem: junta
                .as_ref()
                .map(|j| j.origem.clone())
                .filter(|o| !o.is_empty())
                .unwrap_or(ocr_text),
            tipo: if tipo == Some("text") {
                Tipo::Texto
            } else {
                Tipo::Balao
            },
            linhas: match &junta {
                Some(j) => j.linhas.clone(),
                None => deteccao.and_then(|d| d.linhas.clone()).unwrap_or_default(),
            },
            juntado: junta.is_some(),
        });
    }
    Ok(itens)
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::banco::teste::banco;

    #[test]
    fn similaridade_do_atual() {
        assert_eq!(similaridade("One Piece", "ONE-PIECE!"), 1.0);
        assert_eq!(similaridade("", "x"), 0.0);
        assert_eq!(similaridade("ab", "cd"), 0.0);
        assert!((similaridade("Tower of God", "Tower of Gad") - 0.9).abs() < 1e-12);
        // Unidades UTF-16: a letra de fora do plano básico conta dois.
        assert_eq!(similaridade("A𝐀", "A𝐀"), 1.0);
        assert!((similaridade("𝐀", "B") - 0.0).abs() < 1e-12);
    }

    /// Uma obra com duas páginas: a 1 com a metade de cima de uma fala (continued), a 2 com a
    /// de baixo (continues) e um logotipo com o nome da obra.
    #[test]
    fn juntar_baloes_cortados() {
        let c = banco();
        c.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        c.execute_batch(
            "INSERT INTO works (id,user_id,source,source_id,title,metadata_json,created_at,updated_at)
               VALUES (1,1,'s','1','Tower of God','{\"aliases\":[{\"title\":\"Kami no Tou\"}]}','t','t');
             INSERT INTO work_chapters (id,work_id,chapter_key,source_id,title,language,position,page_count,created_at,updated_at)
               VALUES (1,1,'k','c','C','en',1,2,'t','t');",
        )
        .unwrap();
        let det = |id: i64, caixa: &str, texto: &str, extra: &str| {
            format!(
                "{{\"det_id\":{id},\"cls_name\":\"balloon\",\"box\":{caixa},\"ocr_text\":\"{texto}\",\"lines\":[{caixa}]{extra}}}"
            )
        };
        let p1 = format!(
            "[{}]",
            det(0, "[10,90,60,100]", "HELLO", ",\"continued\":true")
        );
        let p2 = format!(
            "[{},{}]",
            det(0, "[12,0,58,10]", "THERE", ",\"continues\":true"),
            det(1, "[0,50,30,70]", "Tower of God", "")
        );
        for (img, idx, json) in [(11, 0, &p1), (12, 1, &p2)] {
            c.execute(
                "INSERT INTO work_pages (chapter_id,page_index,source_file,image_id,state,ocr_json,height) VALUES (1,?,?,?,'ready',?,100)",
                rusqlite::params![idx, format!("{idx}.jpg"), img, json],
            )
            .unwrap();
        }
        for (img, det, x1, y1, x2, y2, o, t) in [
            (11, 0, 10, 90, 60, 100, "HELLO", "OLÁ"),
            (12, 0, 12, 0, 58, 10, "THERE", "ALI"),
            (12, 1, 0, 50, 30, 70, "Tower of God", "Torre de Deus"),
        ] {
            c.execute(
                "INSERT INTO section_image_ocr_items (section_image_id,det_id,cls_name,x1,y1,x2,y2,ocr_text,translated_text,created_at) VALUES (?,?,'balloon',?,?,?,?,?,?,'t')",
                rusqlite::params![img, det, x1, y1, x2, y2, o, t],
            )
            .unwrap();
        }
        let a = work_page_items(&c, 11).unwrap();
        assert_eq!(a.len(), 1);
        assert!(a[0].juntado);
        assert_eq!(a[0].texto, "OLÁ");
        assert_eq!(a[0].origem, "HELLO");
        assert_eq!(a[0].caixa, [10.0, 90.0, 60.0, 110.0]);
        assert_eq!(
            a[0].linhas,
            vec![[10.0, 90.0, 60.0, 100.0], [12.0, 100.0, 58.0, 110.0]]
        );
        // A metade de baixo usa a tradução da de cima; o logotipo com o título some.
        let b = work_page_items(&c, 12).unwrap();
        assert_eq!(b.len(), 1);
        assert!(b[0].juntado);
        assert_eq!(b[0].texto, "OLÁ");
        assert_eq!(b[0].origem, "HELLO");
        assert_eq!(b[0].caixa, [10.0, -10.0, 60.0, 10.0]);
        assert_eq!(
            b[0].linhas,
            vec![[10.0, -10.0, 60.0, 0.0], [12.0, 0.0, 58.0, 10.0]]
        );
    }

    /// Confere as falas contra as da versão anterior do KOMA (`box, text, source, kind, lines, joined`);
    /// devolve quantas são juntadas.
    fn conferir(obtidas: &[Item], esperadas: &[Value], pagina: &str) -> usize {
        assert_eq!(obtidas.len(), esperadas.len(), "{pagina}: quantidade");
        for (o, e) in obtidas.iter().zip(esperadas) {
            let ctx = format!("{pagina} {:?}", o.caixa);
            assert_eq!(Some(o.caixa), caixa(e.get("box")), "{ctx}: box");
            assert_eq!(Some(o.texto.as_str()), e["text"].as_str(), "{ctx}: text");
            assert_eq!(
                Some(o.origem.as_str()),
                e["source"].as_str(),
                "{ctx}: source"
            );
            assert_eq!(o.tipo == Tipo::Texto, e["kind"] == "text", "{ctx}: kind");
            let linhas: Vec<Caixa> = e
                .get("lines")
                .and_then(Value::as_array)
                .map(|l| l.iter().filter_map(|x| caixa(Some(x))).collect())
                .unwrap_or_default();
            assert_eq!(o.linhas, linhas, "{ctx}: lines");
            assert_eq!(Some(o.juntado), e["joined"].as_bool(), "{ctx}: joined");
        }
        obtidas.iter().filter(|o| o.juntado).count()
    }

    fn banco_de_teste() -> Connection {
        let casa = std::env::var("HOME").unwrap();
        Connection::open_with_flags(
            std::env::var("KOMA_DB_TESTE")
                .unwrap_or(format!("{casa}/.cache/koma-rust/f6/p/db/local.sqlite")),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap()
    }

    /// 146 páginas (118 falas juntadas) com as falas que a versão anterior do KOMA calcula, tiradas por um
    /// teste do vitest na cópia da referência (`itens-atual.json`).
    #[test]
    #[ignore = "precisa do despejo da versão anterior do KOMA e de uma cópia do banco de teste"]
    fn bate_com_o_atual_nas_juntadas() {
        let casa = std::env::var("HOME").unwrap();
        let c = banco_de_teste();
        let d: Value = serde_json::from_str(
            &std::fs::read_to_string(format!("{casa}/.cache/koma-rust/f6/p/itens-atual.json"))
                .unwrap(),
        )
        .unwrap();
        let (mut falas, mut juntadas) = (0, 0);
        for (id, esperadas) in d.as_object().unwrap() {
            let obtidas = work_page_items(&c, id.parse().unwrap()).unwrap();
            juntadas += conferir(&obtidas, esperadas.as_array().unwrap(), id);
            falas += obtidas.len();
        }
        eprintln!(
            "atual: {} páginas, {falas} falas ({juntadas} juntadas), tudo igual",
            d.as_object().unwrap().len()
        );
        assert!(juntadas > 100);
    }

    /// Prova nas páginas dos quatro conjuntos do bench: as falas saem iguais às da versão anterior do KOMA.
    /// Roda com `cargo test -p koma bench -- --ignored` e uma cópia do banco de teste em
    /// `KOMA_DB_TESTE` (ou `~/.cache/koma-rust/f6/p/db/local.sqlite`).
    #[test]
    #[ignore = "precisa do bench e de uma cópia do banco de teste"]
    fn bate_com_o_bench() {
        let casa = std::env::var("HOME").unwrap();
        let c = banco_de_teste();
        let (mut paginas, mut falas, mut juntadas) = (0, 0, 0);
        for conjunto in ["ingles", "chines", "manhwa", "texto"] {
            let m: Value = serde_json::from_str(
                &std::fs::read_to_string(format!(
                    "{casa}/.cache/koma-rust/bench/chapters/{conjunto}/manifest.json"
                ))
                .unwrap(),
            )
            .unwrap();
            for p in m["pages"].as_array().unwrap() {
                let id = p["imageId"].as_i64().unwrap();
                let esperadas = p["items"].as_array().unwrap();
                let obtidas = work_page_items(&c, id).unwrap();
                juntadas += conferir(&obtidas, esperadas, &format!("{conjunto} {id}"));
                paginas += 1;
                falas += obtidas.len();
            }
        }
        eprintln!("bench: {paginas} páginas, {falas} falas ({juntadas} juntadas), tudo igual");
        assert_eq!(paginas, 116);
    }
}
