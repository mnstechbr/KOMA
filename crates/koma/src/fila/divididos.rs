//! Falas cortadas entre duas imagens vizinhas do capítulo (`works/split-balloons.ts`): o site às
//! vezes corta o capítulo em arquivos no meio de um balão; a metade de cima encosta no fim de uma
//! imagem e a de baixo no começo da seguinte. As duas são lidas coladas e recebem uma tradução só.

use std::collections::HashSet;
use std::io::Cursor;

use image::{DynamicImage, ImageFormat, Rgb, RgbImage, imageops};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use crate::banco::{agora_ms, iso};
use crate::fontes::Cancelar;
use crate::leitura::filtros::{Retangulo, round_js};
use crate::leitura::saida::{Deteccao, legivel, ocr_json};
use crate::traducao::Tradutor;
use crate::traducao::json_js::{trim, verdadeiro};
use crate::traducao::nomes::glossario_da_obra;

const BORDA: f64 = 8.0;

/// Uma página do capítulo com leitura gravada.
pub(crate) struct Pagina {
    pub id: i64,
    pub indice: i64,
    pub imagem: i64,
    pub caminho: String,
    pub itens: Vec<Deteccao>,
}

/// A língua do capítulo, a obra e a língua de destino (`target_language || 'pt-br'`).
pub(crate) fn capitulo_info(
    c: &Connection,
    capitulo: i64,
) -> Result<(String, i64, String), String> {
    c.query_row(
        "SELECT c.language, c.work_id, w.target_language FROM work_chapters c \
         JOIN works w ON w.id=c.work_id WHERE c.id=?",
        [capitulo],
        |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)),
    )
    .optional()
    .map_err(|e| e.to_string())?
    .map(|(l, o, d)| (l, o, if d.is_empty() { "pt-br".into() } else { d }))
    .ok_or_else(|| format!("capítulo {capitulo} não encontrado"))
}

/// As páginas com `ocr_json`, na ordem do capítulo, com as detecções já lidas.
pub(crate) fn paginas(c: &Connection, capitulo: i64) -> Result<Vec<Pagina>, String> {
    let mut st = c
        .prepare(
            "SELECT p.id, p.page_index, p.ocr_json, i.id, i.original_path FROM work_pages p \
             JOIN section_images i ON i.id=p.image_id WHERE p.chapter_id=? AND p.ocr_json IS NOT NULL \
             ORDER BY p.page_index",
        )
        .map_err(|e| e.to_string())?;
    let linhas = st
        .query_map([capitulo], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get::<_, String>(2)?,
                r.get(3)?,
                r.get(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut saida = Vec::new();
    for linha in linhas {
        let (id, indice, json, imagem, caminho) = linha.map_err(|e| e.to_string())?;
        let lista: Vec<Value> = serde_json::from_str(if json.is_empty() { "[]" } else { &json })
            .map_err(|e| format!("ocr_json da página {id}: {e}"))?;
        let itens = lista
            .iter()
            .map(Deteccao::de_valor)
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| format!("ocr_json da página {id}: detecção inválida"))?;
        saida.push(Pagina {
            id,
            indice,
            imagem,
            caminho,
            itens,
        });
    }
    Ok(saida)
}

/// `continued`, `continues`, `doubtful`, `seen`.
pub(crate) fn marca(d: &Deteccao, chave: &str) -> bool {
    verdadeiro(d.extras.get(chave))
}

pub(crate) fn marcar(d: &mut Deteccao, chave: &str) {
    d.extras.insert(chave.into(), Value::Bool(true));
}

/// Quanto as duas caixas se cobrem na horizontal, sobre a mais estreita.
pub(crate) fn sobreposicao(a: &Retangulo, b: &Retangulo) -> f64 {
    (a[2].min(b[2]) - a[0].max(b[0])).max(0.0) / (a[2] - a[0]).min(b[2] - b[0]).max(1.0)
}

/// Pelo conteúdo, não pelo nome: alguns sites mandam JPG com nome `.png`.
pub(crate) fn abrir(caminho: &str) -> Result<DynamicImage, String> {
    image::ImageReader::open(caminho)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| format!("{caminho}: {e}"))?
        .decode()
        .map_err(|e| format!("{caminho}: {e}"))
}

pub(crate) fn png(img: &RgbImage) -> Result<Vec<u8>, String> {
    let mut saida = Cursor::new(Vec::new());
    img.write_to(&mut saida, ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(saida.into_inner())
}

/// A primeira linha com o menor `[1]` (ou o maior `[3]`), como o `sort` estável do JS.
fn extrema(d: &Deteccao, de_baixo: bool) -> Option<Retangulo> {
    d.linhas.as_ref()?.iter().copied().reduce(|m, l| {
        let melhor = if de_baixo { l[3] > m[3] } else { l[1] < m[1] };
        if melhor { l } else { m }
    })
}

/// `touchesBottom`: a última linha (não a caixa do detector) chega a menos de meia linha do corte.
pub fn toca_embaixo(d: &Deteccao, altura: f64) -> bool {
    match extrema(d, true) {
        Some(l) => l[3] >= altura - BORDA.max((l[3] - l[1]) * 0.4),
        None => d.caixa[3] >= altura - BORDA,
    }
}

/// `touchesTop`.
pub fn toca_em_cima(d: &Deteccao) -> bool {
    match extrema(d, false) {
        Some(l) => l[1] <= BORDA.max((l[3] - l[1]) * 0.4),
        None => d.caixa[1] <= BORDA,
    }
}

/// `splitBalloons` sem o caso `continued`, que `joinSplitBalloons` nunca passa: pares
/// (índice de cima, índice de baixo).
fn pares(cima: &[Deteccao], altura: f64, baixo: &[Deteccao]) -> Vec<(usize, usize)> {
    let mut usados = HashSet::new();
    let mut saida = Vec::new();
    for (i, topo) in cima.iter().enumerate() {
        if !legivel(topo) || marca(topo, "continued") || !toca_embaixo(topo, altura) {
            continue;
        }
        let mut achado: Option<(usize, f64)> = None;
        for (j, item) in baixo.iter().enumerate() {
            let s = sobreposicao(&topo.caixa, &item.caixa);
            if legivel(item)
                && !marca(item, "continues")
                && toca_em_cima(item)
                && !usados.contains(&j)
                && s >= 0.4
                && achado.is_none_or(|(_, m)| s > m)
            {
                achado = Some((j, s));
            }
        }
        if let Some((j, _)) = achado {
            usados.insert(j);
            saida.push((i, j));
        }
    }
    saida
}

/// A metade que a leitura não achou, com a caixa do lado do corte.
fn metade(d: &Deteccao, caixa: Retangulo) -> Deteccao {
    Deteccao {
        det_id: 0,
        cls_name: d.cls_name.clone(),
        conf: d.conf,
        caixa,
        ocr_text: String::new(),
        ocr_error: String::new(),
        linhas: Some(Vec::new()),
        background: None,
        foreground: None,
        extras: Default::default(),
    }
}

fn altura_da_linha(d: &Deteccao) -> f64 {
    d.linhas
        .iter()
        .flatten()
        .map(|l| l[3] - l[1])
        .fold(20.0, f64::max)
}

#[derive(Clone, Copy, PartialEq)]
enum Falta {
    Cima,
    Baixo,
}

/// A leitura de uma imagem PNG na língua do capítulo.
pub type Ler<'a> = &'a dyn Fn(&[u8]) -> Result<Vec<Deteccao>, String>;

/// Uma fala juntada: (página de cima, item, página de baixo, item, texto inteiro).
type Junta = (usize, usize, usize, usize, String);

/// `joinSplitBalloons`: lê de novo, numa imagem só, cada fala cortada entre duas imagens vizinhas
/// e traduz o texto inteiro uma vez. `ler` é a leitura de uma imagem PNG na língua do capítulo
/// (`extractTextBoxesNode`, com a vaga de OCR). Devolve quantas falas juntou.
pub fn juntar_divididos(
    c: &Connection,
    tradutor: &Tradutor,
    capitulo: i64,
    ler: Ler,
    cancelar: &Cancelar,
) -> Result<usize, String> {
    let (lingua, obra, destino) = capitulo_info(c, capitulo)?;
    let mut pags = paginas(c, capitulo)?;
    let mut achadas: Vec<Junta> = Vec::new();
    let mut novas: Vec<(usize, usize)> = Vec::new();
    for k in 1..pags.len() {
        let (antes, depois) = pags.split_at_mut(k);
        let (cima, baixo) = (&mut antes[k - 1], &mut depois[0]);
        if baixo.indice != cima.indice + 1
            || !std::path::Path::new(&cima.caminho).exists()
            || !std::path::Path::new(&baixo.caminho).exists()
        {
            continue;
        }
        let (lc, ac) = image::image_dimensions(&cima.caminho).map_err(|e| e.to_string())?;
        let (lb, ab) = image::image_dimensions(&baixo.caminho).map_err(|e| e.to_string())?;
        let altura = f64::from(ac);
        // (índice de cima, índice de baixo, a metade que falta).
        let mut lista: Vec<(Option<usize>, Option<usize>, Option<Falta>)> =
            pares(&cima.itens, altura, &baixo.itens)
                .into_iter()
                .map(|(a, b)| (Some(a), Some(b), None))
                .collect();
        // A outra metade não foi achada pela leitura (só o topo das letras ficou na imagem de
        // cima): a imagem colada mostra se há texto ali.
        let em_par = |lado: usize, i: usize| {
            lista.iter().any(|p| {
                if lado == 0 {
                    p.0 == Some(i)
                } else {
                    p.1 == Some(i)
                }
            })
        };
        let mut extras = Vec::new();
        for (j, item) in baixo.itens.iter().enumerate() {
            if legivel(item) && !marca(item, "continues") && !em_par(1, j) && toca_em_cima(item) {
                extras.push((None, Some(j), Some(Falta::Cima)));
            }
        }
        for (i, item) in cima.itens.iter().enumerate() {
            if legivel(item)
                && !marca(item, "continued")
                && !em_par(0, i)
                && toca_embaixo(item, altura)
            {
                extras.push((Some(i), None, Some(Falta::Baixo)));
            }
        }
        lista.extend(extras);
        if lista.is_empty() {
            continue;
        }
        let (img_cima, img_baixo) = (abrir(&cima.caminho)?, abrir(&baixo.caminho)?);
        for (i_cima, i_baixo, falta) in lista {
            let mut topo = match i_cima {
                Some(i) => cima.itens[i].clone(),
                None => {
                    let b = &baixo.itens[i_baixo.expect("par com um lado")];
                    let h = round_js(altura_da_linha(b) * 1.2);
                    metade(b, [b.caixa[0], (altura - h).max(0.0), b.caixa[2], altura])
                }
            };
            let mut fundo = match i_baixo {
                Some(j) => baixo.itens[j].clone(),
                None => {
                    let h = round_js(altura_da_linha(&topo) * 1.2);
                    let t = &topo;
                    metade(t, [t.caixa[0], 0.0, t.caixa[2], f64::from(ab).min(h)])
                }
            };
            let margem = 20.0;
            let x1 = (topo.caixa[0].min(fundo.caixa[0]) - margem).max(0.0);
            let x2 = f64::from(lc.min(lb)).min(topo.caixa[2].max(fundo.caixa[2]) + margem);
            let y1 = (topo.caixa[1] - margem).max(0.0);
            let y2 = f64::from(ab).min(fundo.caixa[3] + margem);
            // shortcut: caixas com fração são truncadas (o sharp recusaria o recorte); o
            // `ocr_json` guarda caixas inteiras.
            let (px, pw, py, ph, pb) = (
                x1 as u32,
                (x2 - x1) as u32,
                y1 as u32,
                ac - y1 as u32,
                y2 as u32,
            );
            let mut tela = RgbImage::from_pixel(pw, ph + pb, Rgb([255, 255, 255]));
            imageops::replace(
                &mut tela,
                &img_cima.crop_imm(px, py, pw, ph).to_rgb8(),
                0,
                0,
            );
            imageops::replace(
                &mut tela,
                &img_baixo.crop_imm(px, 0, pw, pb).to_rgb8(),
                0,
                i64::from(ph),
            );
            // Só o que atravessa o corte é a fala partida; outro balão no recorte fica de fora.
            let costura = altura - y1;
            let mut lidos: Vec<Deteccao> = ler(&png(&tela)?)?
                .into_iter()
                .filter(|d| {
                    legivel(d)
                        && d.linhas.iter().flatten().any(|l| {
                            let h = l[3] - l[1];
                            l[1] <= costura + h * 0.6 && l[3] >= costura - h * 0.6
                        })
                })
                .collect();
            lidos.sort_by(|a, b| a.caixa[1].total_cmp(&b.caixa[1]));
            let mut texto = lidos
                .iter()
                .map(|d| trim(&d.ocr_text))
                .collect::<Vec<_>>()
                .join("\n");
            if texto.is_empty() {
                texto = [&topo.ocr_text, &fundo.ocr_text]
                    .map(|t| trim(t))
                    .into_iter()
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            // Linhas lidas na imagem colada, de volta às coordenadas de cada metade.
            let linhas: Vec<Retangulo> = lidos
                .iter()
                .flat_map(|d| d.linhas.iter().flatten())
                .map(|l| [l[0] + x1, l[1] + y1, l[2] + x1, l[3] + y1])
                .collect();
            let mut de_cima: Vec<Retangulo> = linhas
                .iter()
                .filter(|l| l[1] < altura)
                .map(|l| [l[0], l[1], l[2], l[3].min(altura)])
                .collect();
            let mut de_baixo: Vec<Retangulo> = linhas
                .iter()
                .filter(|l| l[3] > altura)
                .map(|l| [l[0], (l[1] - altura).max(0.0), l[2], l[3] - altura])
                .collect();
            // A metade que faltava só existe se a imagem colada tiver letra do lado dela.
            let reais = |v: &[Retangulo]| -> Vec<Retangulo> {
                v.iter().copied().filter(|l| l[3] - l[1] >= 6.0).collect()
            };
            let (mut real_cima, mut real_baixo) = (reais(&de_cima), reais(&de_baixo));
            // Letra estilizada que o leitor não reconhece nem colada: a linha cortada é mais baixa
            // que as outras da fala; o que falta dela está do outro lado do corte.
            if let Some(f) = falta.filter(|_| lidos.is_empty()) {
                let conhecida = if f == Falta::Cima { &fundo } else { &topo };
                let mut ordem: Vec<Retangulo> = conhecida.linhas.clone().unwrap_or_default();
                if f == Falta::Cima {
                    ordem.sort_by(|a, b| a[1].total_cmp(&b[1]));
                } else {
                    ordem.sort_by(|a, b| b[3].total_cmp(&a[3]));
                }
                if let Some(corte) = ordem.first().copied() {
                    let hc = corte[3] - corte[1];
                    let mut alturas: Vec<f64> = ordem[1..]
                        .iter()
                        .map(|l| l[3] - l[1])
                        .filter(|&h| h >= hc * 0.5)
                        .collect();
                    alturas.sort_by(f64::total_cmp);
                    let cheia = alturas.get(alturas.len() / 2).copied().unwrap_or(0.0);
                    // No máximo quase a altura do que sobrou: uma letra não é cortada em mais.
                    let falta_px = (cheia - hc).min(hc) + 6.0;
                    if falta_px >= 14.0 {
                        if f == Falta::Cima {
                            real_cima = vec![[corte[0], altura - falta_px, corte[2], altura]];
                            de_cima.extend(&real_cima);
                        } else {
                            real_baixo = vec![[corte[0], 0.0, corte[2], falta_px]];
                            de_baixo.extend(&real_baixo);
                        }
                    }
                }
            }
            match falta {
                Some(Falta::Cima) if real_cima.is_empty() => continue,
                Some(Falta::Baixo) if real_baixo.is_empty() => continue,
                _ => {}
            }
            if let Some(f) = falta {
                let (criada, pag, proprias) = if f == Falta::Cima {
                    (&mut topo, &*cima, &real_cima)
                } else {
                    (&mut fundo, &*baixo, &real_baixo)
                };
                criada.det_id = pag.itens.iter().map(|d| d.det_id + 1).max().unwrap_or(0);
                criada.caixa = [
                    proprias.iter().map(|l| l[0]).fold(f64::INFINITY, f64::min),
                    proprias.iter().map(|l| l[1]).fold(f64::INFINITY, f64::min),
                    proprias
                        .iter()
                        .map(|l| l[2])
                        .fold(f64::NEG_INFINITY, f64::max),
                    proprias
                        .iter()
                        .map(|l| l[3])
                        .fold(f64::NEG_INFINITY, f64::max),
                ];
            }
            if !de_cima.is_empty() {
                topo.linhas = Some(de_cima);
            }
            if !de_baixo.is_empty() {
                fundo.linhas = Some(de_baixo);
            }
            topo.caixa[3] = altura;
            fundo.caixa[1] = 0.0;
            marcar(&mut topo, "continued");
            marcar(&mut fundo, "continues");
            let i = guardar(&mut cima.itens, i_cima, topo);
            let j = guardar(&mut baixo.itens, i_baixo, fundo);
            match falta {
                Some(Falta::Cima) => novas.push((k - 1, i)),
                Some(Falta::Baixo) => novas.push((k, j)),
                None => {}
            }
            achadas.push((k - 1, i, k, j, texto));
        }
    }
    if achadas.is_empty() {
        return Ok(0);
    }
    // As outras falas das duas imagens vão junto como contexto ("READ-" sozinho vira "lendo";
    // depois de "I'M TRYING!" é "READY"). Só as falas juntadas usam a resposta.
    let juntas: HashSet<(usize, usize)> = achadas
        .iter()
        .flat_map(|a| [(a.0, a.1), (a.2, a.3)])
        .collect();
    let mut envolvidas: Vec<usize> = Vec::new();
    for a in &achadas {
        for p in [a.0, a.2] {
            if !envolvidas.contains(&p) {
                envolvidas.push(p);
            }
        }
    }
    let mut textos: Vec<String> = achadas.iter().map(|a| a.4.clone()).collect();
    for &p in &envolvidas {
        for (i, d) in pags[p].itens.iter().enumerate() {
            if legivel(d) && !juntas.contains(&(p, i)) {
                textos.push(trim(&d.ocr_text).to_string());
            }
        }
    }
    let glossario = glossario_da_obra(c, obra).map_err(|e| e.to_string())?;
    let traducoes = tradutor
        .traduzir(&textos, &lingua, &destino, Some(&glossario), cancelar)
        .map_err(|e| e.to_string())?
        .traducoes;
    for (pc, i, _, _, texto) in &achadas {
        pags[*pc].itens[*i].ocr_text = texto.clone();
    }
    let t = c.unchecked_transaction().map_err(|e| e.to_string())?;
    let gravar = || -> rusqlite::Result<()> {
        for &(p, i) in &novas {
            let d = &pags[p].itens[i];
            let [x1, y1, x2, y2] = d.caixa.map(round_js);
            t.execute(
                "INSERT INTO section_image_ocr_items (section_image_id, det_id, cls_name, conf, x1, \
                 y1, x2, y2, ocr_text, translated_text, created_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    pags[p].imagem,
                    d.det_id as i64,
                    Some(&d.cls_name).filter(|s| !s.is_empty()),
                    d.conf,
                    x1,
                    y1,
                    x2,
                    y2,
                    "",
                    "",
                    iso(agora_ms())
                ],
            )?;
        }
        let mut atualizar = t.prepare(
            "UPDATE section_image_ocr_items SET ocr_text=COALESCE(?, ocr_text), \
             translated_text=COALESCE(?, translated_text) WHERE section_image_id=? AND det_id=?",
        )?;
        for (n, (pc, i, pb, j, texto)) in achadas.iter().enumerate() {
            let valor = traducoes.get(n).map(|v| trim(v)).filter(|v| !v.is_empty());
            let topo = &pags[*pc].itens[*i];
            atualizar.execute(params![texto, valor, pags[*pc].imagem, topo.det_id as i64])?;
            let fundo = &pags[*pb].itens[*j];
            atualizar.execute(params![
                None::<String>,
                valor,
                pags[*pb].imagem,
                fundo.det_id as i64
            ])?;
        }
        for &p in &envolvidas {
            t.execute(
                "UPDATE work_pages SET ocr_json=?, render_stale=1 WHERE id=?",
                params![ocr_json(&pags[p].itens), pags[p].id],
            )?;
        }
        Ok(())
    };
    gravar().map_err(|e| e.to_string())?;
    t.commit().map_err(|e| e.to_string())?;
    Ok(achadas.len())
}

/// Põe o item de volta no lugar, ou no fim da lista quando é a metade criada; devolve o índice.
fn guardar(itens: &mut Vec<Deteccao>, indice: Option<usize>, d: Deteccao) -> usize {
    match indice {
        Some(i) => {
            itens[i] = d;
            i
        }
        None => {
            itens.push(d);
            itens.len() - 1
        }
    }
}

#[cfg(test)]
mod testes {
    use std::cell::Cell;

    use serde_json::json;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::fila::teste::{Falso, biblioteca, capitulo, fala, itens, ligar_visao, paginas};

    #[test]
    fn abre_jpg_com_nome_png() {
        let caminho = std::env::temp_dir().join(format!("koma-jpg-{}.png", std::process::id()));
        let mut jpg = Cursor::new(Vec::new());
        RgbImage::new(4, 3)
            .write_to(&mut jpg, ImageFormat::Jpeg)
            .unwrap();
        std::fs::write(&caminho, jpg.into_inner()).unwrap();
        let img = abrir(caminho.to_str().unwrap()).unwrap();
        std::fs::remove_file(&caminho).unwrap();
        assert_eq!((img.width(), img.height()), (4, 3));
    }

    fn rodar(paginas_ocr: &[Value], lido: Option<Value>) -> (usize, usize, usize, Connection, i64) {
        let (dir, c) = biblioteca();
        ligar_visao(&c);
        let cap = capitulo(&c, &dir, paginas_ocr);
        let falso = Arc::new(Falso::default());
        let tradutor = Tradutor::novo(&dir, falso.clone());
        let leituras = Cell::new(0);
        let ler = |png: &[u8]| -> Result<Vec<Deteccao>, String> {
            leituras.set(leituras.get() + 1);
            assert!(image::load_from_memory(png).is_ok());
            Ok(lido.iter().filter_map(Deteccao::de_valor).collect())
        };
        let n = juntar_divididos(&c, &tradutor, cap, &ler, &Cancelar::novo()).unwrap();
        (
            n,
            leituras.get(),
            falso.feitas.load(Ordering::SeqCst),
            c,
            cap,
        )
    }

    #[test]
    fn sem_par_nao_le_nem_traduz() {
        let (n, leituras, chamadas, c, cap) = rodar(
            &[
                json!([fala(
                    0,
                    "HELLO",
                    [50, 50, 150, 100],
                    &[[55, 55, 145, 95]],
                    &[]
                )]),
                json!([fala(
                    0,
                    "WORLD",
                    [50, 100, 150, 150],
                    &[[55, 105, 145, 145]],
                    &[]
                )]),
            ],
            None,
        );
        assert_eq!((n, leituras, chamadas), (0, 0, 0));
        assert!(paginas(&c, cap).iter().all(|(_, sujo)| *sujo == 0));
    }

    #[test]
    fn junta_fala_cortada_entre_imagens() {
        let (n, leituras, chamadas, c, cap) = rodar(
            &[
                json!([fala(
                    0,
                    "HELLO",
                    [50, 250, 150, 300],
                    &[[55, 280, 145, 300]],
                    &[]
                )]),
                json!([fala(0, "WORLD", [50, 0, 150, 40], &[[55, 0, 145, 18]], &[])]),
            ],
            // A leitura da imagem colada: a linha atravessa o corte (y=70 no recorte).
            Some(fala(
                0,
                "HELLO WORLD",
                [10, 40, 110, 90],
                &[[10, 60, 110, 80]],
                &[],
            )),
        );
        assert_eq!((n, leituras, chamadas), (1, 1, 1));
        let p = paginas(&c, cap);
        assert_eq!(p[0].0[0]["continued"], true);
        assert_eq!(p[0].0[0]["ocr_text"], "HELLO WORLD");
        assert_eq!(p[0].0[0]["box"], json!([50, 250, 150, 300]));
        assert_eq!(p[0].0[0]["lines"], json!([[40, 290, 140, 300]]));
        assert_eq!(p[1].0[0]["continues"], true);
        assert_eq!(p[1].0[0]["lines"], json!([[40, 0, 140, 10]]));
        assert_eq!((p[0].1, p[1].1), (1, 1));
        assert_eq!(
            itens(&c),
            [
                ("HELLO WORLD".into(), "T:HELLO WORLD".into()),
                ("WORLD".into(), "T:HELLO WORLD".into())
            ]
        );
    }

    #[test]
    fn fala_ja_juntada_fica_como_esta() {
        let (n, leituras, chamadas, c, cap) = rodar(
            &[
                json!([fala(
                    0,
                    "HELLO WORLD",
                    [50, 250, 150, 300],
                    &[[55, 280, 145, 300]],
                    &["continued"]
                )]),
                json!([fala(
                    0,
                    "WORLD",
                    [50, 0, 150, 40],
                    &[[55, 0, 145, 18]],
                    &["continues"]
                )]),
            ],
            None,
        );
        assert_eq!((n, leituras, chamadas), (0, 0, 0));
        assert!(paginas(&c, cap).iter().all(|(_, sujo)| *sujo == 0));
    }
}
