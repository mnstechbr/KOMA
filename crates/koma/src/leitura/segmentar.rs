//! `segmentTextLines` (§10.2): faixas de texto de um recorte em tons de cinza, pela contagem de
//! tinta por linha de pixels, e a largura da tinta em cada faixa.

use super::Pixels;

/// Uma faixa: `x1..x2` e `y1..y2` em pixels do recorte (inteiros).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Faixa {
    pub x1: u32,
    pub x2: u32,
    pub y1: u32,
    pub y2: u32,
}

/// As faixas de texto de `cinza` (a saída `greyscale().raw()` do recorte).
pub fn segmentar_linhas(cinza: &Pixels) -> Vec<Faixa> {
    let (w, h) = (cinza.largura as usize, cinza.altura as usize);
    if w == 0 || h == 0 {
        return vec![Faixa {
            x1: 0,
            x2: w as u32,
            y1: 0,
            y2: h as u32,
        }];
    }
    let dados = &cinza.dados;
    // peculiaridade: a versão anterior do KOMA lê `data[y*w + x]` como se houvesse um canal só, e a média
    // usa todos os bytes. Com alfa (2 canais) a varredura cai na metade de cima e mistura alfa
    // (§22.3); aqui fica igual.
    let media = dados.iter().map(|&v| v as f64).sum::<f64>() / dados.len().max(1) as f64;
    let escura = media >= 128.0;
    let limiar = if escura {
        (media - 34.0).max(0.0)
    } else {
        (media + 34.0).min(255.0)
    };
    let tinta = |x: usize, y: usize| {
        // Fora do buffer é `undefined` no JS: nunca é tinta.
        dados.get(y * w + x).is_some_and(|&v| {
            if escura {
                (v as f64) < limiar
            } else {
                v as f64 > limiar
            }
        })
    };
    let xi = (w as f64 * 0.1).floor() as usize;
    let xf = ((w as f64 * 0.9).ceil() as usize).min(w);
    let largura_scan = xf.saturating_sub(xi).max(1);
    let min_tinta = ((largura_scan as f64 * 0.018).floor() as usize).max(2);

    let mut faixas: Vec<(usize, usize)> = Vec::new();
    let mut inicio: Option<usize> = None;
    for y in 0..h {
        let n = (xi..xf).filter(|&x| tinta(x, y)).count();
        if n >= min_tinta {
            inicio.get_or_insert(y);
        } else if let Some(s) = inicio.take()
            && y - s >= 3
        {
            faixas.push((s, y - 1));
        }
    }
    if let Some(s) = inicio
        && h - s >= 3
    {
        faixas.push((s, h - 1));
    }

    // `mergeLineRanges(ranges, 2)`
    let mut unidas: Vec<(usize, usize)> = Vec::new();
    for f in faixas {
        match unidas.last_mut() {
            Some(p) if f.0 as isize - p.1 as isize <= 2 => p.1 = f.1,
            _ => unidas.push(f),
        }
    }
    let unidas: Vec<(usize, usize)> = unidas
        .into_iter()
        .map(|(a, b)| (a.saturating_sub(3), (b + 4).min(h)))
        .filter(|(a, b)| b - a >= 4)
        .collect();

    let mut alturas: Vec<usize> = unidas.iter().map(|(a, b)| b - a).collect();
    alturas.sort_unstable();
    let mediana = alturas.get(alturas.len() / 2).copied().unwrap_or(0) as f64;
    let mut usar: Vec<(usize, usize)> = unidas
        .into_iter()
        .filter(|&(a, b)| {
            let lh = (b - a) as f64;
            let borda = (a <= 2 || b + 2 >= h) && mediana > 0.0 && lh > mediana * 1.5;
            let alta = if mediana > 0.0 {
                lh > (mediana * 2.8).max(12.0)
            } else {
                lh > h as f64 * 0.55
            };
            !borda && !alta
        })
        .collect();
    if usar.is_empty() {
        usar.push((0, h));
    }
    usar.into_iter()
        .map(|(y1, y2)| {
            let (x1, x2) = limites_tinta(w, h, y1, y2, &tinta);
            Faixa {
                x1: x1 as u32,
                x2: x2 as u32,
                y1: y1 as u32,
                y2: y2 as u32,
            }
        })
        .collect()
}

/// `lineInkBounds`: de onde a onde há tinta na faixa (entre 8% e 92% da largura), com folga.
fn limites_tinta(
    w: usize,
    h: usize,
    y1: usize,
    y2: usize,
    tinta: &dyn Fn(usize, usize) -> bool,
) -> (usize, usize) {
    let min_y = y1.min(h);
    // `clamp(ceil(y2), minY + 1, height)` do JS: o mínimo vence o máximo.
    let max_y = y2.min(h).max(min_y + 1);
    let xi = (w as f64 * 0.08).floor() as usize;
    let xf = ((w as f64 * 0.92).ceil() as usize).min(w);
    let (mut esq, mut dir): (Option<usize>, Option<usize>) = (None, None);
    for y in min_y..max_y {
        for x in xi..xf {
            if tinta(x, y) {
                esq = Some(esq.map_or(x, |e| e.min(x)));
                dir = Some(dir.map_or(x, |d| d.max(x)));
            }
        }
    }
    let (Some(esq), Some(dir)) = (esq, dir) else {
        return (0, w);
    };
    let folga = ((w as f64 * 0.015).floor() as usize).max(2);
    (
        esq.saturating_sub(folga).min(w - 1),
        (dir + folga + 1).clamp(1, w),
    )
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn duas_linhas_de_texto() {
        // Fundo branco 100×60 com duas faixas pretas de 20..80 em x.
        let (w, h) = (100usize, 60usize);
        let mut dados = vec![255u8; w * h];
        for (a, b) in [(10, 20), (35, 45)] {
            for y in a..b {
                for x in 20..80 {
                    dados[y * w + x] = 0;
                }
            }
        }
        let f = segmentar_linhas(&Pixels {
            dados,
            largura: w as u32,
            altura: h as u32,
            canais: 1,
        });
        assert_eq!(
            f,
            vec![
                Faixa {
                    x1: 18,
                    x2: 82,
                    y1: 7,
                    y2: 23
                },
                Faixa {
                    x1: 18,
                    x2: 82,
                    y1: 32,
                    y2: 48
                }
            ]
        );
    }

    #[test]
    fn sem_tinta_vira_o_recorte_todo() {
        let f = segmentar_linhas(&Pixels {
            dados: vec![200; 40],
            largura: 8,
            altura: 5,
            canais: 1,
        });
        assert_eq!(
            f,
            vec![Faixa {
                x1: 0,
                x2: 8,
                y1: 0,
                y2: 5
            }]
        );
    }
}

#[cfg(test)]
mod goldens {
    use super::*;
    use crate::leitura::filtros::golden::*;

    #[test]
    fn igual_ao_koma_atual() {
        let g = ler(include_str!("goldens/segmentar.json"));
        for (i, c) in lista(&g["casos"]).iter().enumerate() {
            let p = Pixels {
                dados: bytes(&c["dados"]),
                largura: u(&c["w"]) as u32,
                altura: u(&c["h"]) as u32,
                canais: u(&c["canais"]) as u8,
            };
            let out: Vec<Vec<usize>> = segmentar_linhas(&p)
                .iter()
                .map(|f| [f.x1, f.x2, f.y1, f.y2].map(|v| v as usize).to_vec())
                .collect();
            let esperado: Vec<Vec<usize>> = lista(&c["out"]).iter().map(us).collect();
            assert_eq!(out, esperado, "segmentar {i} ({} canais)", p.canais);
        }
    }
}
