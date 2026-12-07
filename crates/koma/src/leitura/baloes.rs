//! Balões da página (§4.1): as manchas do canal "balão" do modelo de página viram caixas, e as
//! caixas passam pela união de balões partidos, pelo limite e pela margem antes da leitura.

use super::filtros::{clamp_js, max_js, min_js, ou_js};
use super::ordem::ordenar_js;

/// `Box` da versão anterior do KOMA: cantos em pixels da página (f64) e a confiança.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Caixa {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
    pub conf: f64,
}

/// As manchas do mapa de balões (`largura × altura`, chance 0–255): componentes de 4 vizinhos
/// com chance acima de 0,5 e pelo menos `area_minima` pixels. A caixa cobre os pixels da mancha;
/// a confiança é a chance média dentro dela. Em ordem de posição (y1, depois x1).
pub fn componentes(mapa: &[u8], largura: usize, altura: usize, area_minima: f64) -> Vec<Caixa> {
    let mut visto = vec![false; largura * altura];
    let mut pilha = Vec::new();
    let mut caixas = Vec::new();
    for inicio in 0..largura * altura {
        if visto[inicio] || mapa[inicio] < 128 {
            continue;
        }
        visto[inicio] = true;
        pilha.push(inicio);
        let (mut x1, mut y1, mut x2, mut y2) = (largura, altura, 0, 0);
        let (mut area, mut soma) = (0usize, 0u64);
        while let Some(i) = pilha.pop() {
            let (x, y) = (i % largura, i / largura);
            x1 = x1.min(x);
            y1 = y1.min(y);
            x2 = x2.max(x);
            y2 = y2.max(y);
            area += 1;
            soma += u64::from(mapa[i]);
            let vizinhos = [
                (x > 0).then(|| i - 1),
                (x + 1 < largura).then(|| i + 1),
                (y > 0).then(|| i - largura),
                (y + 1 < altura).then(|| i + largura),
            ];
            for j in vizinhos.into_iter().flatten() {
                if !visto[j] && mapa[j] >= 128 {
                    visto[j] = true;
                    pilha.push(j);
                }
            }
        }
        if (area as f64) < area_minima {
            continue;
        }
        caixas.push(Caixa {
            x1: x1 as f64,
            y1: y1 as f64,
            x2: (x2 + 1) as f64,
            y2: (y2 + 1) as f64,
            conf: soma as f64 / area as f64 / 255.0,
        });
    }
    por_posicao(&mut caixas);
    caixas
}

fn por_posicao(v: &mut Vec<Caixa>) {
    ordenar_js(v, |a, b| ou_js(a.y1 - b.y1, a.x1 - b.x1));
}

/// `mergeSplitBalloons`: une metades sobrepostas de um balão (lado a lado ou empilhadas).
pub fn unir_partidas(caixas: &[Caixa]) -> Vec<Caixa> {
    let mut v = caixas.to_vec();
    let mut mudou = true;
    while mudou {
        mudou = false;
        'fora: for i in 0..v.len() {
            for j in i + 1..v.len() {
                let (a, b) = (v[i], v[j]);
                let sx = min_js(a.x2, b.x2) - max_js(a.x1, b.x1);
                let sy = min_js(a.y2, b.y2) - max_js(a.y1, b.y1);
                if sx <= 0.0 || sy <= 0.0 {
                    continue;
                }
                let lado = sy >= 0.7 * min_js(a.y2 - a.y1, b.y2 - b.y1);
                let empilhadas = sx >= 0.7 * min_js(a.x2 - a.x1, b.x2 - b.x1);
                if !lado && !empilhadas {
                    continue;
                }
                v[i] = Caixa {
                    x1: min_js(a.x1, b.x1),
                    y1: min_js(a.y1, b.y1),
                    x2: max_js(a.x2, b.x2),
                    y2: max_js(a.y2, b.y2),
                    conf: max_js(a.conf, b.conf),
                };
                v.remove(j);
                mudou = true;
                break 'fora;
            }
        }
    }
    por_posicao(&mut v);
    v
}

/// `slice(0, NODE_OCR_DETECT_MAX_BOXES)` com as regras do JS: NaN vale 0, fração trunca e
/// negativo conta do fim.
pub fn limitar<T>(mut v: Vec<T>, maximo: f64) -> Vec<T> {
    let n = v.len() as f64;
    let fim = if maximo.is_nan() {
        0.0
    } else if maximo < 0.0 {
        max_js(0.0, n + maximo.trunc())
    } else {
        min_js(n, maximo.trunc())
    };
    v.truncate(fim as usize);
    v
}

/// `expandBox`: margem em volta, presa à página.
pub fn expandir(c: &Caixa, largura: f64, altura: f64, margem: f64) -> Caixa {
    Caixa {
        x1: clamp_js(c.x1 - margem, 0.0, largura - 1.0),
        y1: clamp_js(c.y1 - margem, 0.0, altura - 1.0),
        x2: clamp_js(c.x2 + margem, 1.0, largura),
        y2: clamp_js(c.y2 + margem, 1.0, altura),
        conf: c.conf,
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn c(v: [f64; 5]) -> Caixa {
        Caixa {
            x1: v[0],
            y1: v[1],
            x2: v[2],
            y2: v[3],
            conf: v[4],
        }
    }

    // tests/ocr-merge.test.ts
    #[test]
    fn une_metades_de_um_balao() {
        let r = unir_partidas(&[
            c([96.0, 187.0, 375.0, 556.0, 0.77]),
            c([344.0, 170.0, 635.0, 562.0, 0.83]),
            c([110.0, 2162.0, 475.0, 2429.0, 0.83]),
            c([500.0, 2162.0, 700.0, 2429.0, 0.8]),
        ]);
        assert_eq!(
            r,
            vec![
                c([96.0, 170.0, 635.0, 562.0, 0.83]),
                c([110.0, 2162.0, 475.0, 2429.0, 0.83]),
                c([500.0, 2162.0, 700.0, 2429.0, 0.8]),
            ]
        );
    }

    #[test]
    fn cantos_que_se_tocam_ficam_separados() {
        let r = unir_partidas(&[
            c([0.0, 0.0, 100.0, 100.0, 0.9]),
            c([90.0, 90.0, 200.0, 200.0, 0.9]),
        ]);
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn manchas_viram_caixas() {
        // Duas manchas: uma 30×20 (600 px) e uma 10×10 (100 px, pequena demais); e uma diagonal
        // que só se toca no canto, que não junta com 4 vizinhos.
        let (l, a) = (80, 60);
        let mut m = vec![0u8; l * a];
        for y in 5..25 {
            for x in 40..70 {
                m[y * l + x] = 200;
            }
        }
        m[5 * l + 40] = 255;
        for y in 40..50 {
            for x in 5..15 {
                m[y * l + x] = 255;
            }
        }
        // 127 é chance 0,498: fica de fora.
        for x in 0..80 {
            m[58 * l + x] = 127;
        }
        let c = componentes(&m, l, a, 400.0);
        assert_eq!(c.len(), 1);
        assert_eq!(
            [c[0].x1, c[0].y1, c[0].x2, c[0].y2],
            [40.0, 5.0, 70.0, 25.0]
        );
        assert!((c[0].conf - (599.0 * 200.0 + 255.0) / 600.0 / 255.0).abs() < 1e-12);
        assert_eq!(componentes(&m, l, a, 100.0).len(), 2);
        let mut d = vec![0u8; 4];
        d[0] = 255;
        d[3] = 255;
        assert_eq!(componentes(&d, 2, 2, 1.0).len(), 2);
    }

    #[test]
    fn limite_como_slice() {
        let v = vec![1, 2, 3];
        assert_eq!(limitar(v.clone(), 2.7), vec![1, 2]);
        assert_eq!(limitar(v.clone(), f64::NAN), Vec::<i32>::new());
        assert_eq!(limitar(v.clone(), -1.0), vec![1, 2]);
        assert_eq!(limitar(v, f64::INFINITY), vec![1, 2, 3]);
    }
}

#[cfg(test)]
mod goldens {
    use serde_json::Value;

    use super::*;
    use crate::leitura::filtros::golden::*;

    fn caixa(v: &Value) -> Caixa {
        let x = ns(v);
        Caixa {
            x1: x[0],
            y1: x[1],
            x2: x[2],
            y2: x[3],
            conf: x[4],
        }
    }

    fn mesmas(a: &[Caixa], b: &Value) -> bool {
        let b = lista(b);
        a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|(x, y)| iguais(&[x.x1, x.y1, x.x2, x.y2, x.conf], &ns(y)))
    }

    /// A união, a margem e o limite seguem iguais à versão anterior do KOMA.
    #[test]
    fn igual_ao_koma_atual() {
        let g = ler(include_str!("goldens/baloes.json"));
        for (i, c) in lista(&g["merge"]).iter().enumerate() {
            let caixas: Vec<Caixa> = lista(&c["boxes"]).iter().map(caixa).collect();
            assert!(mesmas(&unir_partidas(&caixas), &c["out"]), "unir {i}");
        }
        for (i, c) in lista(&g["expand"]).iter().enumerate() {
            let out = expandir(&caixa(&c["box"]), n(&c["w"]), n(&c["h"]), n(&c["m"]));
            assert!(
                mesmas(&[out], &Value::Array(vec![c["out"].clone()])),
                "expandir {i}"
            );
        }
        for (i, c) in lista(&g["slice"]).iter().enumerate() {
            let l: Vec<usize> = (0..u(&c["n"])).collect();
            assert_eq!(limitar(l, n(&c["m"])), us(&c["out"]), "limite {i}");
        }
    }
}
