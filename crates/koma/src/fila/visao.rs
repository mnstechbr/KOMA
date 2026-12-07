//! Releitura pela IA das falas de leitura duvidosa (`works/vision.ts`): letra borrada,
//! estilizada ou cortada ("LOUR LAA") vai recortada ao modelo, que lê e traduz de novo. Cada
//! fala é lida uma vez só (`seen`).

use image::imageops::{self, FilterType};
use image::{DynamicImage, Rgb, RgbImage};
use rusqlite::{Connection, params};

use super::divididos::{Pagina, abrir, capitulo_info, marca, marcar, paginas, png, sobreposicao};
use crate::fontes::Cancelar;
use crate::leitura::filtros::{Retangulo, round_js};
use crate::leitura::saida::ocr_json;
use crate::traducao::Tradutor;
use crate::traducao::json_js::trim;
use crate::traducao::motor::{LidoNaImagem, Recorte};
use crate::traducao::nomes::glossario_da_obra;

/// Uma fala para a IA: página, item, o PNG e a outra metade (fala cortada entre imagens).
struct Pendente {
    p: usize,
    i: usize,
    png: Vec<u8>,
    par: Option<(usize, usize)>,
}

/// `partnerOf`: a outra metade da fala cortada, que recebe a mesma tradução.
fn par(pags: &[Pagina], p: usize, i: usize) -> Option<(usize, usize)> {
    let d = &pags[p].itens[i];
    let continua = marca(d, "continues");
    let outra = if continua {
        p.checked_sub(1)?
    } else if marca(d, "continued") {
        Some(p + 1).filter(|&q| q < pags.len())?
    } else {
        return None;
    };
    let chave = if continua { "continued" } else { "continues" };
    pags[outra]
        .itens
        .iter()
        .position(|e| marca(e, chave) && sobreposicao(&e.caixa, &d.caixa) >= 0.4)
        .map(|j| (outra, j))
}

/// `crop`: a caixa com folga, dentro da imagem: `[left, top, width, height]`.
fn recorte(img: &DynamicImage, caixa: &Retangulo) -> [f64; 4] {
    let [x1, y1, x2, y2] = *caixa;
    let margem = 16f64.max(round_js((x2 - x1).max(y2 - y1) * 0.1));
    let esq = (x1 - margem).max(0.0);
    let topo = (y1 - margem).max(0.0);
    let fim = f64::from(img.height()).min(y2 + margem);
    [
        esq,
        topo,
        f64::from(img.width()).min(x2 + margem) - esq,
        fim - topo,
    ]
}

// shortcut: coordenadas com fração são truncadas (o sharp recusaria); o `ocr_json` guarda caixas
// inteiras.
fn cortar(img: &DynamicImage, [l, t, w, h]: [f64; 4]) -> RgbImage {
    img.crop_imm(l as u32, t as u32, w as u32, h as u32)
        .to_rgb8()
}

/// `resize({width: 768, height: 768, fit: 'inside', withoutEnlargement: true})`.
fn caber(img: RgbImage) -> RgbImage {
    if img.width() > 768 || img.height() > 768 {
        DynamicImage::ImageRgb8(img)
            .resize(768, 768, FilterType::Lanczos3)
            .to_rgb8()
    } else {
        img
    }
}

/// `visionReview`: manda à IA, em grupos de 20, o recorte de cada fala marcada `doubtful` e ainda
/// não `seen`; da fala cortada entre imagens vai só a metade maior, com a outra colada. Só faz algo
/// quando o tradutor lê imagem (`ler_imagens` devolve `None` no resto). Devolve quantas mudou.
pub fn revisar_com_visao(
    c: &Connection,
    tradutor: &Tradutor,
    capitulo: i64,
    cancelar: &Cancelar,
) -> Result<usize, String> {
    let (lingua, obra, destino) = capitulo_info(c, capitulo)?;
    let mut pags = paginas(c, capitulo)?;
    let mut pendentes = Vec::new();
    for p in 0..pags.len() {
        let duvidosas: Vec<usize> = (0..pags[p].itens.len())
            .filter(|&i| {
                let d = &pags[p].itens[i];
                if trim(&d.ocr_text).is_empty() {
                    return false;
                }
                if !(marca(d, "continued") || marca(d, "continues")) {
                    return marca(d, "doubtful") && !marca(d, "seen");
                }
                let Some((q, j)) = par(&pags, p, i) else {
                    return false;
                };
                let o = &pags[q].itens[j];
                !marca(d, "seen")
                    && !marca(o, "seen")
                    && (marca(d, "doubtful") || marca(o, "doubtful"))
                    && d.caixa[3] - d.caixa[1] >= o.caixa[3] - o.caixa[1]
            })
            .collect();
        if duvidosas.is_empty() || !std::path::Path::new(&pags[p].caminho).exists() {
            continue;
        }
        let img = abrir(&pags[p].caminho)?;
        for i in duvidosas {
            let outra = par(&pags, p, i);
            let propria = recorte(&img, &pags[p].itens[i].caixa);
            if propria[2] < 8.0 || propria[3] < 8.0 {
                continue;
            }
            let figura =
                match outra.filter(|&(q, _)| std::path::Path::new(&pags[q].caminho).exists()) {
                    // Fala cortada entre imagens: as duas metades coladas, para ler a frase inteira.
                    Some((q, j)) => {
                        let img_outra = abrir(&pags[q].caminho)?;
                        let da_outra = (recorte(&img_outra, &pags[q].itens[j].caixa), &img_outra);
                        let minha = (propria, &img);
                        let (cima, baixo) = if marca(&pags[p].itens[i], "continued") {
                            (minha, da_outra)
                        } else {
                            (da_outra, minha)
                        };
                        let esq = cima.0[0].min(baixo.0[0]);
                        let largura = (cima.0[0] + cima.0[2]).max(baixo.0[0] + baixo.0[2]) - esq;
                        let mut tela = RgbImage::from_pixel(
                            largura as u32,
                            (cima.0[3] + baixo.0[3]) as u32,
                            Rgb([255, 255, 255]),
                        );
                        let x = |r: [f64; 4]| (r[0] - esq) as i64;
                        imageops::replace(&mut tela, &cortar(cima.1, cima.0), x(cima.0), 0);
                        imageops::replace(
                            &mut tela,
                            &cortar(baixo.1, baixo.0),
                            x(baixo.0),
                            cima.0[3] as i64,
                        );
                        tela
                    }
                    None => cortar(&img, propria),
                };
            pendentes.push(Pendente {
                p,
                i,
                png: png(&caber(figura))?,
                par: outra,
            });
        }
    }
    let glossario = glossario_da_obra(c, obra).map_err(|e| e.to_string())?;
    let mut mudadas = 0;
    for grupo in pendentes.chunks(20) {
        cancelar.conferir().map_err(|e| e.to_string())?;
        let recortes: Vec<Recorte> = grupo
            .iter()
            .map(|x| Recorte {
                png: x.png.clone(),
                ocr: pags[x.p].itens[x.i].ocr_text.clone(),
            })
            .collect();
        let Some(lidos) = tradutor
            .ler_imagens(&recortes, &lingua, &destino, &glossario, cancelar)
            .map_err(|e| e.to_string())?
        else {
            return Ok(mudadas);
        };
        let t = c.unchecked_transaction().map_err(|e| e.to_string())?;
        mudadas += gravar(&t, &mut pags, grupo, &lidos).map_err(|e| e.to_string())?;
        t.commit().map_err(|e| e.to_string())?;
    }
    Ok(mudadas)
}

/// As respostas de um grupo: texto lido e tradução nos itens, `seen` e `render_stale` nas páginas.
fn gravar(
    c: &Connection,
    pags: &mut [Pagina],
    grupo: &[Pendente],
    lidos: &[LidoNaImagem],
) -> rusqlite::Result<usize> {
    let mut mudadas = 0;
    let pagina = |pags: &[Pagina], p: usize| {
        c.execute(
            "UPDATE work_pages SET ocr_json=?, render_stale=1 WHERE id=?",
            params![ocr_json(&pags[p].itens), pags[p].id],
        )
    };
    for (n, x) in grupo.iter().enumerate() {
        marcar(&mut pags[x.p].itens[x.i], "seen");
        // Fala cortada: o texto inteiro fica na metade de cima, como na junção.
        let dono = x.par.filter(|_| marca(&pags[x.p].itens[x.i], "continues"));
        let Some(r) = lidos.get(n).filter(|r| !r.origem.is_empty()) else {
            continue;
        };
        let ocr = match dono {
            Some((q, j)) => {
                pags[q].itens[j].ocr_text = r.origem.clone();
                pags[x.p].itens[x.i].ocr_text.clone()
            }
            None => {
                pags[x.p].itens[x.i].ocr_text = r.origem.clone();
                r.origem.clone()
            }
        };
        c.execute(
            "UPDATE section_image_ocr_items SET ocr_text=?, translated_text=? \
             WHERE section_image_id=? AND det_id=?",
            params![
                ocr,
                r.texto,
                pags[x.p].imagem,
                pags[x.p].itens[x.i].det_id as i64
            ],
        )?;
        if let Some((q, j)) = x.par {
            marcar(&mut pags[q].itens[j], "seen");
            c.execute(
                "UPDATE section_image_ocr_items SET translated_text=?, ocr_text=? \
                 WHERE section_image_id=? AND det_id=?",
                params![
                    r.texto,
                    pags[q].itens[j].ocr_text,
                    pags[q].imagem,
                    pags[q].itens[j].det_id as i64
                ],
            )?;
            pagina(pags, q)?;
        }
        mudadas += 1;
    }
    let mut feitas = Vec::new();
    for x in grupo {
        if !feitas.contains(&x.p) {
            feitas.push(x.p);
            pagina(pags, x.p)?;
        }
    }
    Ok(mudadas)
}

#[cfg(test)]
mod testes {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use serde_json::json;

    use super::*;
    use crate::fila::teste::{Falso, biblioteca, capitulo, fala, itens, ligar_visao, paginas};

    fn rodar(visao: bool, cancelado: bool) -> (Result<usize, String>, usize, Connection, i64) {
        let (dir, c) = biblioteca();
        if visao {
            ligar_visao(&c);
        }
        let cap = capitulo(
            &c,
            &dir,
            &[json!([
                fala(
                    0,
                    "LOUR LAA",
                    [50, 50, 150, 100],
                    &[[55, 55, 145, 95]],
                    &["doubtful"]
                ),
                fala(1, "OK", [50, 150, 150, 200], &[[55, 155, 145, 195]], &[]),
            ])],
        );
        let falso = Arc::new(Falso::default());
        let tradutor = Tradutor::novo(&dir, falso.clone());
        let cancelar = Cancelar::novo();
        if cancelado {
            cancelar.cancelar();
        }
        let r = revisar_com_visao(&c, &tradutor, cap, &cancelar);
        (r, falso.feitas.load(Ordering::SeqCst), c, cap)
    }

    #[test]
    fn tradutor_sem_imagem_nao_muda_nada() {
        let (r, chamadas, c, cap) = rodar(false, false);
        assert_eq!((r, chamadas), (Ok(0), 0));
        let p = paginas(&c, cap);
        assert_eq!(p[0].0[0].get("seen"), None);
        assert_eq!(p[0].1, 0);
    }

    #[test]
    fn le_de_novo_a_fala_duvidosa() {
        let (r, chamadas, c, cap) = rodar(true, false);
        assert_eq!((r, chamadas), (Ok(1), 1));
        let p = paginas(&c, cap);
        assert_eq!(p[0].0[0]["seen"], true);
        assert_eq!(p[0].0[0]["ocr_text"], "LIDO");
        assert_eq!(p[0].0[1].get("seen"), None);
        assert_eq!(p[0].1, 1);
        assert_eq!(
            itens(&c),
            [
                ("LIDO".into(), "V:LOUR LAA".into()),
                ("OK".into(), String::new())
            ]
        );
    }

    #[test]
    fn pausado_nao_chama_o_tradutor() {
        let (r, chamadas, c, cap) = rodar(true, true);
        assert_eq!((r, chamadas), (Err("Processamento pausado.".into()), 0));
        assert_eq!(paginas(&c, cap)[0].1, 0);
    }
}
