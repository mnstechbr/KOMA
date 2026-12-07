//! Linhas de texto do DBNet (§5.3–5.5) e a geometria de fileiras e blocos (§6).

use super::filtros::{max_js, max_lista, min_js, min_lista};
use super::ordem::ordenar_js;

/// `TextBox` da versão anterior do KOMA, em pixels da página (f64, sem arredondar).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaixaTexto {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
    pub score: f64,
}

const LIMIAR_BINARIO: f64 = 0.3;
const LIMIAR_CAIXA: f64 = 0.6;
const UNCLIP: f64 = 1.6;

/// Componentes do mapa de probabilidade (`detectTextLines` depois do modelo). `mapa` é a saída
/// `w×h` do DBNet; `largura` e `altura` são as da página. Linhas na ordem da semente.
pub fn componentes(mapa: &[f32], w: usize, h: usize, largura: f64, altura: f64) -> Vec<CaixaTexto> {
    let plano = w * h;
    // Leitura fora do mapa é `undefined` no JS: nunca passa de 0,3.
    let v = |i: usize| mapa.get(i).map_or(f64::NAN, |&x| x as f64);
    let mut visto = vec![false; plano];
    let mut fila: Vec<usize> = Vec::with_capacity(plano);
    let mut caixas = Vec::new();
    for inicio in 0..plano {
        // `map[start] <= 0.3` é falso para NaN: NaN semeia, mas não é vizinho de ninguém.
        if visto[inicio] || v(inicio) <= LIMIAR_BINARIO {
            continue;
        }
        fila.clear();
        fila.push(inicio);
        visto[inicio] = true;
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (w, h, 0usize, 0usize);
        let (mut soma, mut n) = (0.0f64, 0usize);
        let mut cabeca = 0;
        while cabeca < fila.len() {
            let i = fila[cabeca];
            cabeca += 1;
            let (x, y) = (i % w, i / w);
            soma += v(i);
            n += 1;
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
            let vizinhos = [
                (x > 0).then(|| i - 1),
                (x + 1 < w).then(|| i + 1),
                (y > 0).then(|| i - w),
                (y + 1 < h).then(|| i + w),
            ];
            for j in vizinhos.into_iter().flatten() {
                if !visto[j] && v(j) > LIMIAR_BINARIO {
                    visto[j] = true;
                    fila.push(j);
                }
            }
        }
        let (bw, bh) = ((max_x - min_x + 1) as f64, (max_y - min_y + 1) as f64);
        let media = soma / n as f64;
        if bw < 3.0 || bh < 3.0 || media < LIMIAR_CAIXA {
            continue;
        }
        // "Unclip": o mapa do DBNet encolhe o texto; expandir proporcionalmente.
        let d = (bw * bh * UNCLIP) / (2.0 * (bw + bh));
        let (rx, ry) = (w as f64 / largura, h as f64 / altura);
        caixas.push(CaixaTexto {
            x1: max_js(0.0, (min_x as f64 - d) / rx),
            y1: max_js(0.0, (min_y as f64 - d) / ry),
            x2: min_js(largura, (max_x as f64 + 1.0 + d) / rx),
            y2: min_js(altura, (max_y as f64 + 1.0 + d) / ry),
            score: media,
        });
    }
    caixas
}

/// Tamanho da entrada do DBNet (§5.1): lado maior até `limite`, múltiplos de 32, mínimo 32.
pub fn tamanho_dbnet(largura: f64, altura: f64, limite: f64) -> (f64, f64) {
    let escala = min_js(1.0, limite / max_js(largura, altura));
    let lado = |v: f64| max_js(32.0, super::filtros::round_js(v * escala / 32.0) * 32.0);
    (lado(largura), lado(altura))
}

fn altura(l: &CaixaTexto) -> f64 {
    l.y2 - l.y1
}

/// `beside`: lado a lado na mesma altura, com letra do mesmo tamanho.
pub fn ao_lado(a: &CaixaTexto, b: &CaixaTexto) -> bool {
    let comum = min_js(a.y2, b.y2) - max_js(a.y1, b.y1);
    let sobre_x = min_js(a.x2, b.x2) - max_js(a.x1, b.x1);
    let baixa = min_js(altura(a), altura(b));
    let alta = max_js(altura(a), altura(b));
    alta <= baixa * 1.5 && comum >= baixa * 0.6 && sobre_x <= min_js(a.x2 - a.x1, b.x2 - b.x1) * 0.3
}

/// `apart` de uma página (ou janela) de largura `largura`: letra menor que 7% da largura não
/// forma fileira.
pub fn separadas(a: &CaixaTexto, b: &CaixaTexto, largura: f64) -> bool {
    min_js(altura(a), altura(b)) < largura * 0.07
}

/// `sameRow`. `apart` é a largura da página para a regra `separadas`, ou `None` sem regra.
pub fn mesma_fileira(a: &CaixaTexto, b: &CaixaTexto, apart: Option<f64>) -> bool {
    ao_lado(a, b)
        && max_js(a.x1, b.x1) - min_js(a.x2, b.x2) <= min_js(altura(a), altura(b)) * 0.5
        && !apart.is_some_and(|w| separadas(a, b, w))
}

/// `readingRows`: índices de `linhas` por fileira, cada fileira da esquerda para a direita.
pub fn fileiras_de_leitura(linhas: &[CaixaTexto]) -> Vec<Vec<usize>> {
    let mut ordem: Vec<usize> = (0..linhas.len()).collect();
    ordenar_js(&mut ordem, |&a, &b| {
        linhas[a].y1 + linhas[a].y2 - (linhas[b].y1 + linhas[b].y2)
    });
    let mut fileiras: Vec<Vec<usize>> = Vec::new();
    for l in ordem {
        match fileiras
            .iter_mut()
            .find(|f| f.iter().all(|&i| ao_lado(&linhas[i], &linhas[l])))
        {
            Some(f) => f.push(l),
            None => fileiras.push(vec![l]),
        }
    }
    for f in &mut fileiras {
        ordenar_js(f, |&a, &b| linhas[a].x1 - linhas[b].x1);
    }
    let topo = |f: &Vec<usize>| min_lista(f.iter().map(|&i| linhas[i].y1));
    ordenar_js(&mut fileiras, |a, b| topo(a) - topo(b));
    fileiras
}

/// Um bloco de `groupLines`: a caixa da união (com o maior score) e os índices das linhas.
#[derive(Debug, Clone, PartialEq)]
pub struct Bloco {
    pub caixa: CaixaTexto,
    pub linhas: Vec<usize>,
}

/// `groupLines`: junta linhas empilhadas ou na mesma fileira em blocos, até nada mudar.
pub fn agrupar(linhas: &[CaixaTexto], apart: Option<f64>) -> Vec<Bloco> {
    let mut blocos: Vec<Bloco> = linhas
        .iter()
        .enumerate()
        .map(|(i, l)| Bloco {
            caixa: *l,
            linhas: vec![i],
        })
        .collect();
    let mut mudou = true;
    while mudou {
        mudou = false;
        'fora: for i in 0..blocos.len() {
            for j in i + 1..blocos.len() {
                let (a, b) = (&blocos[i], &blocos[j]);
                let (ca, cb) = (&a.caixa, &b.caixa);
                let altura_linha = min_lista(
                    a.linhas
                        .iter()
                        .chain(&b.linhas)
                        .map(|&k| altura(&linhas[k])),
                );
                let vao = max_js(ca.y1, cb.y1) - min_js(ca.y2, cb.y2);
                let sobre_x = min_js(ca.x2, cb.x2) - max_js(ca.x1, cb.x1);
                let empilhadas = vao <= altura_linha * 0.9
                    && sobre_x >= min_js(ca.x2 - ca.x1, cb.x2 - cb.x1) * 0.3;
                if !empilhadas
                    && !a.linhas.iter().any(|&p| {
                        b.linhas
                            .iter()
                            .any(|&q| mesma_fileira(&linhas[p], &linhas[q], apart))
                    })
                {
                    continue;
                }
                let mut juntas: Vec<usize> = a.linhas.iter().chain(&b.linhas).copied().collect();
                ordenar_js(&mut juntas, |&p, &q| linhas[p].y1 - linhas[q].y1);
                blocos[i] = Bloco {
                    caixa: CaixaTexto {
                        x1: min_js(ca.x1, cb.x1),
                        y1: min_js(ca.y1, cb.y1),
                        x2: max_js(ca.x2, cb.x2),
                        y2: max_js(ca.y2, cb.y2),
                        score: max_js(ca.score, cb.score),
                    },
                    linhas: juntas,
                };
                blocos.remove(j);
                mudou = true;
                break 'fora;
            }
        }
    }
    blocos
}

/// O mapa de fileiras da página (`rowOf`): `de[i]` é o índice em `fileiras` da fileira atual da
/// linha `i`. Fileiras antigas ficam no vetor (o JS compara por identidade do array).
#[derive(Debug, Clone, PartialEq)]
pub struct MapaFileiras {
    pub de: Vec<usize>,
    pub fileiras: Vec<Vec<usize>>,
}

impl MapaFileiras {
    /// A fileira atual da linha `i`.
    pub fn fileira(&self, i: usize) -> &[usize] {
        &self.fileiras[self.de[i]]
    }
}

/// `rowOf`: para cada par ordenado (a, b) na mesma fileira, junta a fileira de `a` com a de `b`.
pub fn mapa_de_fileiras(linhas: &[CaixaTexto], apart: Option<f64>) -> MapaFileiras {
    let mut m = MapaFileiras {
        de: (0..linhas.len()).collect(),
        fileiras: (0..linhas.len()).map(|i| vec![i]).collect(),
    };
    for a in 0..linhas.len() {
        for b in 0..linhas.len() {
            if a == b || m.de[a] == m.de[b] || !mesma_fileira(&linhas[a], &linhas[b], apart) {
                continue;
            }
            let junta: Vec<usize> = m.fileira(a).iter().chain(m.fileira(b)).copied().collect();
            let k = m.fileiras.len();
            for &l in &junta {
                m.de[l] = k;
            }
            m.fileiras.push(junta);
        }
    }
    m
}

/// Caixa que envolve as linhas (`Math.min(...)`/`Math.max(...)`).
pub fn envolver(linhas: &[CaixaTexto], indices: &[usize]) -> [f64; 4] {
    [
        min_lista(indices.iter().map(|&i| linhas[i].x1)),
        min_lista(indices.iter().map(|&i| linhas[i].y1)),
        max_lista(indices.iter().map(|&i| linhas[i].x2)),
        max_lista(indices.iter().map(|&i| linhas[i].y2)),
    ]
}

#[cfg(test)]
mod testes {
    use super::*;

    fn c(x1: f64, y1: f64, x2: f64, y2: f64) -> CaixaTexto {
        CaixaTexto {
            x1,
            y1,
            x2,
            y2,
            score: 0.9,
        }
    }

    #[test]
    fn componente_simples() {
        // Um quadrado 4×4 de 0,9 num mapa 8×8; página do mesmo tamanho.
        let mut mapa = vec![0.0f32; 64];
        for y in 2..6 {
            for x in 1..5 {
                mapa[y * 8 + x] = 0.9;
            }
        }
        let cx = componentes(&mapa, 8, 8, 8.0, 8.0);
        assert_eq!(cx.len(), 1);
        let d = 16.0 * 1.6 / 16.0;
        assert_eq!(
            cx[0],
            CaixaTexto {
                x1: 0.0,
                y1: 2.0 - d,
                x2: 5.0 + d,
                y2: 6.0 + d,
                score: 0.9f32 as f64
            }
        );
    }

    #[test]
    fn fileiras_e_blocos() {
        let l = [
            c(100.0, 0.0, 200.0, 40.0),
            c(0.0, 0.0, 90.0, 40.0),
            c(0.0, 50.0, 190.0, 90.0),
        ];
        assert_eq!(fileiras_de_leitura(&l), vec![vec![1, 0], vec![2]]);
        assert!(mesma_fileira(&l[0], &l[1], None));
        assert!(!mesma_fileira(&l[0], &l[1], Some(1000.0)));
        let b = agrupar(&l, None);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].linhas, vec![0, 1, 2]);
        let m = mapa_de_fileiras(&l, None);
        assert_eq!(m.fileira(0), m.fileira(1));
        assert_eq!(m.fileira(0), &[0, 1]);
    }
}

#[cfg(test)]
mod goldens {
    use serde_json::Value;

    use super::*;
    use crate::leitura::filtros::golden::*;

    fn caixa(v: &Value) -> CaixaTexto {
        let x = ns(v);
        CaixaTexto {
            x1: x[0],
            y1: x[1],
            x2: x[2],
            y2: x[3],
            score: x[4],
        }
    }

    fn vet(c: &CaixaTexto) -> [f64; 5] {
        [c.x1, c.y1, c.x2, c.y2, c.score]
    }

    fn indices(v: &Value) -> Vec<Vec<usize>> {
        lista(v).iter().map(us).collect()
    }

    #[test]
    fn igual_ao_koma_atual() {
        let g = ler(include_str!("goldens/linhas.json"));
        for (i, c) in lista(&g["detect"]).iter().enumerate() {
            let (largura, altura) = (n(&c["width"]), n(&c["height"]));
            let dims = us(&c["dims"]);
            let (w, h) = tamanho_dbnet(largura, altura, 960.0);
            assert_eq!((w as usize, h as usize), (dims[3], dims[2]), "tamanho {i}");
            let mapa = if c["map"].is_null() {
                vec![0.0; dims[2] * dims[3]]
            } else {
                f32s(&c["map"])
            };
            let out = componentes(&mapa, dims[3], dims[2], largura, altura);
            let esperado = lista(&c["out"]);
            assert_eq!(out.len(), esperado.len(), "componentes {i}");
            for (a, b) in out.iter().zip(esperado) {
                assert!(iguais(&vet(a), &ns(b)), "componentes {i}: {a:?} != {b}");
            }
        }
        for (i, c) in lista(&g["grupos"]).iter().enumerate() {
            let l: Vec<CaixaTexto> = lista(&c["lines"]).iter().map(caixa).collect();
            let apart = if c["apart"].is_null() {
                None
            } else {
                Some(n(&c["apart"]))
            };
            let mesma: String = l
                .iter()
                .flat_map(|a| {
                    l.iter()
                        .map(move |b| if mesma_fileira(a, b, apart) { '1' } else { '0' })
                })
                .collect();
            assert_eq!(mesma, s(&c["same"]), "sameRow {i}");
            assert_eq!(
                fileiras_de_leitura(&l),
                indices(&c["rows"]),
                "readingRows {i}"
            );
            let blocos = agrupar(&l, apart);
            let esperado = lista(&c["blocks"]);
            assert_eq!(blocos.len(), esperado.len(), "groupLines {i}");
            for (a, b) in blocos.iter().zip(esperado) {
                assert!(iguais(&vet(&a.caixa), &ns(&b["box"])), "groupLines {i}");
                assert_eq!(a.linhas, us(&b["lines"]), "groupLines {i}");
            }
            let m = mapa_de_fileiras(&l, apart);
            let fileiras: Vec<Vec<usize>> = (0..l.len()).map(|k| m.fileira(k).to_vec()).collect();
            assert_eq!(fileiras, indices(&c["rowOf"]), "rowOf {i}");
        }
    }
}
