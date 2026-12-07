//! Peça A: regiões em f32, estatísticas de cor (`dominant`, `textColor`), luminância,
//! distância, dilatação e desfoque (spec-render §2, §4.11, §4.12), mais o preenchimento
//! suave que troca a difusão com desfoque da versão anterior do KOMA (D-018).

#![allow(clippy::needless_range_loop)]

use super::{Caixa, Tela};

/// Pedaço da página em f32 (0–255, três canais entrelaçados). Todo cálculo de cor sai daqui.
#[derive(Clone, Debug)]
pub struct Regiao {
    pub esq: i32,
    pub topo: i32,
    pub larg: usize,
    pub alt: usize,
    pub dados: Vec<f32>,
}

impl Regiao {
    /// `readRegion`. O retângulo tem de caber na tela.
    pub fn ler(tela: &Tela, esq: i32, topo: i32, larg: usize, alt: usize) -> Regiao {
        let tw = tela.largura as usize;
        let mut dados = Vec::with_capacity(larg * alt * 3);
        for y in 0..alt {
            let o = ((topo as usize + y) * tw + esq as usize) * 3;
            dados.extend(tela.rgb[o..o + larg * 3].iter().map(|&v| f32::from(v)));
        }
        Regiao {
            esq,
            topo,
            larg,
            alt,
            dados,
        }
    }

    /// `writeRegion`: arredonda (meio para cima, como `Math.round`) e prende em 0–255.
    pub fn gravar(&self, tela: &mut Tela) {
        let tw = tela.largura as usize;
        for y in 0..self.alt {
            let o = ((self.topo as usize + y) * tw + self.esq as usize) * 3;
            let d = &self.dados[y * self.larg * 3..(y + 1) * self.larg * 3];
            for (dst, &v) in tela.rgb[o..o + self.larg * 3].iter_mut().zip(d) {
                *dst = (f64::from(v) + 0.5).floor().clamp(0.0, 255.0) as u8;
            }
        }
    }

    pub fn rgb(&self, i: usize) -> [f64; 3] {
        [
            f64::from(self.dados[i * 3]),
            f64::from(self.dados[i * 3 + 1]),
            f64::from(self.dados[i * 3 + 2]),
        ]
    }

    pub fn lum(&self, i: usize) -> f64 {
        let c = self.rgb(i);
        lum(c[0], c[1], c[2])
    }

    /// Distância L1 do pixel `i` a uma cor.
    pub fn dist(&self, i: usize, cor: &[f64; 3]) -> f64 {
        let c = self.rgb(i);
        (c[0] - cor[0]).abs() + (c[1] - cor[1]).abs() + (c[2] - cor[2]).abs()
    }
}

pub fn lum(r: f64, g: f64, b: f64) -> f64 {
    r * 0.299 + g * 0.587 + b * 0.114
}

/// `Math.round` do JavaScript: meio para cima.
pub fn arredonda(v: f64) -> f64 {
    (v + 0.5).floor()
}

pub fn prende(v: f64, min: f64, max: f64) -> f64 {
    v.max(min).min(max)
}

/// Mapa "o pixel está em alguma das caixas, com folga `pad`?" (`boxTest`), caixas inclusivas.
pub fn mapa_caixas(
    caixas: &[Caixa],
    pad: f64,
    esq: i32,
    topo: i32,
    larg: usize,
    alt: usize,
) -> Vec<bool> {
    let mut m = vec![false; larg * alt];
    for c in caixas {
        let ax = (c[0] - pad - f64::from(esq)).ceil().max(0.0);
        let bx = (c[2] + pad - f64::from(esq)).floor().min(larg as f64 - 1.0);
        let ay = (c[1] - pad - f64::from(topo)).ceil().max(0.0);
        let by = (c[3] + pad - f64::from(topo)).floor().min(alt as f64 - 1.0);
        if ax > bx || ay > by {
            continue;
        }
        for y in ay as usize..=by as usize {
            m[y * larg + ax as usize..=y * larg + bx as usize].fill(true);
        }
    }
    m
}

/// A cor dominante de uma máscara de pixels (`dominant`): histograma grosso, amostra a cada 2.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dominante {
    pub rgb: [f64; 3],
    pub parte: f64,
}

pub fn dominante(r: &Regiao, dentro: impl Fn(usize, usize) -> bool) -> Dominante {
    struct Bin {
        n: u32,
        s: [f64; 3],
    }
    let mut indice = [u16::MAX; 512];
    let mut bins: Vec<Bin> = Vec::new();
    let mut total = 0u32;
    for y in (0..r.alt).step_by(2) {
        for x in (0..r.larg).step_by(2) {
            if !dentro(x, y) {
                continue;
            }
            let c = r.rgb(y * r.larg + x);
            let chave = chave_bin(&c);
            if indice[chave] == u16::MAX {
                indice[chave] = bins.len() as u16;
                bins.push(Bin { n: 0, s: [0.0; 3] });
            }
            let b = &mut bins[indice[chave] as usize];
            b.n += 1;
            for k in 0..3 {
                b.s[k] += c[k];
            }
            total += 1;
        }
    }
    // Empate: vence o primeiro bin criado.
    let mut melhor: Option<&Bin> = None;
    for b in &bins {
        if melhor.is_none_or(|m| b.n > m.n) {
            melhor = Some(b);
        }
    }
    match melhor {
        Some(b) => Dominante {
            rgb: [
                b.s[0] / f64::from(b.n),
                b.s[1] / f64::from(b.n),
                b.s[2] / f64::from(b.n),
            ],
            parte: f64::from(b.n) / f64::from(total.max(1)),
        },
        None => Dominante {
            rgb: [255.0, 255.0, 255.0],
            parte: 0.0,
        },
    }
}

fn chave_bin(c: &[f64; 3]) -> usize {
    (((c[0] as i32) >> 5) * 64 + ((c[1] as i32) >> 5) * 8 + ((c[2] as i32) >> 5)) as usize & 511
}

/// `textColor`: a cor comum nas linhas e rara em volta delas, ou `None`.
pub fn cor_texto(
    r: &Regiao,
    nas_linhas: impl Fn(usize, usize) -> bool,
    em_volta: impl Fn(usize, usize) -> bool,
) -> Option<[f64; 3]> {
    let mut indice = [u16::MAX; 512];
    let mut bins: Vec<(u32, [f64; 3], usize)> = Vec::new();
    let mut anel = [0u32; 512];
    let (mut total_linhas, mut total_anel) = (0u32, 0u32);
    for y in (0..r.alt).step_by(2) {
        for x in (0..r.larg).step_by(2) {
            let c = r.rgb(y * r.larg + x);
            let chave = chave_bin(&c);
            if nas_linhas(x, y) {
                if indice[chave] == u16::MAX {
                    indice[chave] = bins.len() as u16;
                    bins.push((0, [0.0; 3], chave));
                }
                let b = &mut bins[indice[chave] as usize];
                b.0 += 1;
                for k in 0..3 {
                    b.1[k] += c[k];
                }
                total_linhas += 1;
            } else if em_volta(x, y) {
                anel[chave] += 1;
                total_anel += 1;
            }
        }
    }
    let mut melhor: Option<&(u32, [f64; 3], usize)> = None;
    for b in &bins {
        let parte = f64::from(b.0) / f64::from(total_linhas.max(1));
        let fora = f64::from(anel[b.2]) / f64::from(total_anel.max(1));
        if parte >= 0.03 && fora < parte * 0.3 && melhor.is_none_or(|m| b.0 > m.0) {
            melhor = Some(b);
        }
    }
    melhor.map(|b| {
        let n = f64::from(b.0);
        [b.1[0] / n, b.1[1] / n, b.1[2] / n]
    })
}

/// Engrossa a máscara em `alcance` pixels (núcleo quadrado). Onde `permitido` é falso, só
/// ficam os pixels que já estavam na máscara.
pub fn dilatar(
    mascara: &[bool],
    larg: usize,
    alt: usize,
    alcance: i32,
    permitido: Option<&[bool]>,
) -> Vec<bool> {
    if alcance <= 0 {
        return mascara.to_vec();
    }
    let r = alcance as usize;
    let mut h = vec![false; larg * alt];
    let mut soma = vec![0u32; larg.max(alt) + 1];
    for y in 0..alt {
        for x in 0..larg {
            soma[x + 1] = soma[x] + u32::from(mascara[y * larg + x]);
        }
        for x in 0..larg {
            let a = x.saturating_sub(r);
            let b = (x + r + 1).min(larg);
            h[y * larg + x] = soma[b] > soma[a];
        }
    }
    let mut saida = vec![false; larg * alt];
    for x in 0..larg {
        for y in 0..alt {
            soma[y + 1] = soma[y] + u32::from(h[y * larg + x]);
        }
        for y in 0..alt {
            let a = y.saturating_sub(r);
            let b = (y + r + 1).min(alt);
            let i = y * larg + x;
            saida[i] = mascara[i] || (soma[b] > soma[a] && permitido.is_none_or(|p| p[i]));
        }
    }
    saida
}

/// Desfoque de caixa separável, borda normalizada (`boxBlur`).
pub fn desfoque(fonte: &[f32], larg: usize, alt: usize, canais: usize, raio: usize) -> Vec<f32> {
    let mut temp = vec![0f32; fonte.len()];
    let mut saida = vec![0f32; fonte.len()];
    let raio_i = raio as i64;
    for y in 0..alt {
        for c in 0..canais {
            let (mut soma, mut n) = (0f64, 0i64);
            for x in -raio_i..larg as i64 {
                let entra = x + raio_i;
                let sai = x - raio_i - 1;
                if entra < larg as i64 {
                    soma += f64::from(fonte[(y * larg + entra as usize) * canais + c]);
                    n += 1;
                }
                if sai >= 0 {
                    soma -= f64::from(fonte[(y * larg + sai as usize) * canais + c]);
                    n -= 1;
                }
                if x >= 0 {
                    temp[(y * larg + x as usize) * canais + c] = (soma / n as f64) as f32;
                }
            }
        }
    }
    for x in 0..larg {
        for c in 0..canais {
            let (mut soma, mut n) = (0f64, 0i64);
            for y in -raio_i..alt as i64 {
                let entra = y + raio_i;
                let sai = y - raio_i - 1;
                if entra < alt as i64 {
                    soma += f64::from(temp[(entra as usize * larg + x) * canais + c]);
                    n += 1;
                }
                if sai >= 0 {
                    soma -= f64::from(temp[(sai as usize * larg + x) * canais + c]);
                    n -= 1;
                }
                if y >= 0 {
                    saida[(y as usize * larg + x) * canais + c] = (soma / n as f64) as f32;
                }
            }
        }
    }
    saida
}

/// Peso de mistura de cada pixel: 255 dentro da máscara e a borda suave que some em 2 px.
pub fn pesos_suaves(mascara: &[bool], larg: usize, alt: usize) -> Vec<u8> {
    let d1 = dilatar(mascara, larg, alt, 1, None);
    let d2 = dilatar(mascara, larg, alt, 2, None);
    (0..mascara.len())
        .map(|i| {
            if mascara[i] {
                255
            } else if d1[i] {
                160
            } else if d2[i] {
                70
            } else {
                0
            }
        })
        .collect()
}

/// Pinta os pixels com peso numa cor só, misturando nas bordas pelo peso.
pub fn pintar(r: &mut Regiao, pesos: &[u8], rgb: [f64; 3]) {
    for (i, &p) in pesos.iter().enumerate() {
        if p == 0 {
            continue;
        }
        let w = f64::from(p) / 255.0;
        for (k, &alvo) in rgb.iter().enumerate() {
            let v = f64::from(r.dados[i * 3 + k]);
            r.dados[i * 3 + k] = (v + (alvo - v) * w) as f32;
        }
    }
}

/// Preenche os pixels com peso interpolando o redor (o que fica é a solução suave entre as
/// bordas: um degradê continua degradê e um fundo chapado continua exatamente chapado).
/// Substitui a difusão com desfoque de raio 6, que espalhava a arte (D-018). Os pesos
/// misturam o preenchido com o original na borda.
pub fn preencher(r: &mut Regiao, pesos: &[u8]) {
    let (l, a) = (r.larg, r.alt);
    let faltam: Vec<bool> = pesos.iter().map(|&p| p > 0).collect();
    if !faltam.iter().any(|&f| f) || faltam.iter().all(|&f| f) {
        return;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (l, a, 0, 0);
    for y in 0..a {
        for x in 0..l {
            if faltam[y * l + x] {
                x0 = x0.min(x);
                x1 = x1.max(x);
                y0 = y0.min(y);
                y1 = y1.max(y);
            }
        }
    }
    let velho = r.dados.clone();
    let mut conhecido: Vec<bool> = faltam.iter().map(|&f| !f).collect();
    // Casca por casca: cada pixel novo é a média dos vizinhos (8) já conhecidos.
    let mut camadas = 0usize;
    loop {
        let mut novos: Vec<(usize, [f32; 3])> = Vec::new();
        for y in y0..=y1 {
            for x in x0..=x1 {
                let i = y * l + x;
                if conhecido[i] {
                    continue;
                }
                let (mut s, mut n) = ([0f32; 3], 0f32);
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let (xx, yy) = (x as i32 + dx, y as i32 + dy);
                        if xx < 0 || yy < 0 || xx >= l as i32 || yy >= a as i32 {
                            continue;
                        }
                        let j = yy as usize * l + xx as usize;
                        if conhecido[j] {
                            for k in 0..3 {
                                s[k] += r.dados[j * 3 + k];
                            }
                            n += 1.0;
                        }
                    }
                }
                if n > 0.0 {
                    novos.push((i, [s[0] / n, s[1] / n, s[2] / n]));
                }
            }
        }
        if novos.is_empty() {
            break;
        }
        for (i, v) in novos {
            r.dados[i * 3..i * 3 + 3].copy_from_slice(&v);
            conhecido[i] = true;
        }
        camadas += 1;
    }
    // Relaxação (Gauss-Seidel, vizinhos 4): leva a casca à solução suave.
    let passadas = (8 + 4 * camadas).min(120);
    for passada in 0..passadas {
        for yy in y0..=y1 {
            let y = if passada % 2 == 0 { yy } else { y0 + y1 - yy };
            for xx in x0..=x1 {
                let x = if passada % 2 == 0 { xx } else { x0 + x1 - xx };
                let i = y * l + x;
                if !faltam[i] {
                    continue;
                }
                let (mut s, mut n) = ([0f32; 3], 0f32);
                let mut soma = |j: usize| {
                    for k in 0..3 {
                        s[k] += r.dados[j * 3 + k];
                    }
                    n += 1.0;
                };
                if x > 0 {
                    soma(i - 1);
                }
                if x + 1 < l {
                    soma(i + 1);
                }
                if y > 0 {
                    soma(i - l);
                }
                if y + 1 < a {
                    soma(i + l);
                }
                for k in 0..3 {
                    r.dados[i * 3 + k] = s[k] / n;
                }
            }
        }
    }
    for i in 0..l * a {
        if !faltam[i] {
            continue;
        }
        let w = f32::from(pesos[i]) / 255.0;
        for k in 0..3 {
            r.dados[i * 3 + k] = velho[i * 3 + k] + (r.dados[i * 3 + k] - velho[i * 3 + k]) * w;
        }
    }
}

/// Buraco que corta uma faixa lisa (calha branca entre quadros, borda reta de quadro, céu
/// chapado): em cada linha e coluna, se dos dois lados do buraco há um trecho liso da mesma cor,
/// o buraco vira a reta entre as duas pontas. Se as duas direções valem (fundo liso em volta,
/// ou uma linha de quadro cruza o buraco), o pixel fica como o modelo fez. Sem isso o modelo borra a calha
/// com a arte do quadro ao lado.
pub fn retas(base: &[f32], dados: &mut [f32], larg: usize, alt: usize, buracos: &[u8]) {
    // Cor da reta por pixel, uma por direção.
    let mut retas: [Vec<Option<[f32; 3]>>; 2] = [vec![None; larg * alt], vec![None; larg * alt]];
    // Pixel pintado por uma faixa grossa nas pontas: só vale se a volta vizinha também pintou.
    let mut soltas = [vec![false; larg * alt], vec![false; larg * alt]];
    for vertical in [false, true] {
        let (voltas, tam) = if vertical { (larg, alt) } else { (alt, larg) };
        let idx = |volta: usize, k: usize| {
            if vertical {
                k * larg + volta
            } else {
                volta * larg + k
            }
        };
        for volta in 0..voltas {
            let mut k = 0;
            while k < tam {
                if buracos[idx(volta, k)] == 0 {
                    k += 1;
                    continue;
                }
                let ini = k;
                while k < tam && buracos[idx(volta, k)] > 0 {
                    k += 1;
                }
                // Buraco em [ini, k). As pontas são os pixels logo fora.
                if ini == 0 || k == tam {
                    continue;
                }
                let lado = |de: usize, para_tras: bool| -> Option<[f32; 3]> {
                    let pega = |j: usize| {
                        let i = idx(volta, j) * 3;
                        [base[i], base[i + 1], base[i + 2]]
                    };
                    let p = pega(de);
                    let mut n = 0;
                    let mut j = de;
                    loop {
                        if buracos[idx(volta, j)] > 0 {
                            return None;
                        }
                        let q = pega(j);
                        if (p[0] - q[0]).abs() + (p[1] - q[1]).abs() + (p[2] - q[2]).abs() > 30.0 {
                            return None;
                        }
                        n += 1;
                        if n >= 24 {
                            return Some(p);
                        }
                        if para_tras {
                            if j == 0 {
                                break;
                            }
                            j -= 1;
                        } else {
                            j += 1;
                            if j == tam {
                                break;
                            }
                        }
                    }
                    // Encostou na beirada do recorte: basta um trecho menor.
                    (n >= 12).then_some(p)
                };
                let (Some(c0), Some(c1)) = (lado(ini - 1, true), lado(k, false)) else {
                    continue;
                };
                if (c0[0] - c1[0]).abs() + (c0[1] - c1[1]).abs() + (c0[2] - c1[2]).abs() > 40.0 {
                    continue;
                }
                let n = k - ini;
                // Calha ou linha de verdade tem a mesma largura nas duas pontas. Branco à
                // esquerda só abaixo de uma borda inclinada e branco à direita em toda a altura
                // não é faixa: a reta pintaria uma barra por cima da arte que o modelo refez.
                let banda = |ponta: usize, cor: [f32; 3]| {
                    let igual = |v: usize| {
                        let i = idx(v, ponta);
                        buracos[i] == 0
                            && (cor[0] - base[i * 3]).abs()
                                + (cor[1] - base[i * 3 + 1]).abs()
                                + (cor[2] - base[i * 3 + 2]).abs()
                                <= 30.0
                    };
                    let mut antes = 0;
                    while antes < 48 && volta > antes && igual(volta - antes - 1) {
                        antes += 1;
                    }
                    let mut depois = 0;
                    while depois < 48 && volta + depois + 1 < voltas && igual(volta + depois + 1) {
                        depois += 1;
                    }
                    (antes, depois)
                };
                let ((a0, d0), (a1, d1)) = (banda(ini - 1, c0), banda(k, c1));
                let folga = 3 + n / 16;
                if a0.abs_diff(a1) > folga || d0.abs_diff(d1) > folga {
                    continue;
                }
                // Faixa grossa nas pontas (calha) também cruza o buraco em várias voltas
                // vizinhas; só a linha fina de verdade cruza numa volta só.
                let fina = a0 + d0 < 3 && a1 + d1 < 3;
                for j in ini..k {
                    let t = (j - ini + 1) as f32 / (n + 1) as f32;
                    let cor = [0, 1, 2].map(|c| c0[c] + (c1[c] - c0[c]) * t);
                    retas[usize::from(vertical)][idx(volta, j)] = Some(cor);
                    soltas[usize::from(vertical)][idx(volta, j)] = !fina;
                }
            }
        }
    }
    // Faixa grossa que cruzou numa volta só é acaso de cor (barra riscada), não calha.
    for (d, vertical) in [(0, false), (1, true)] {
        let vizinho = |i: usize, r: &[Option<[f32; 3]>]| {
            let (x, y) = (i % larg, i / larg);
            if vertical {
                (x > 0 && r[i - 1].is_some()) || (x + 1 < larg && r[i + 1].is_some())
            } else {
                (y > 0 && r[i - larg].is_some()) || (y + 1 < alt && r[i + larg].is_some())
            }
        };
        let tirar: Vec<usize> = (0..larg * alt)
            .filter(|&i| soltas[d][i] && retas[d][i].is_some() && !vizinho(i, &retas[d]))
            .collect();
        for i in tirar {
            retas[d][i] = None;
        }
    }
    let [horiz, vert] = retas;
    for i in 0..larg * alt {
        // Só quando uma direção vale: o buraco corta uma faixa. Liso nas duas é fundo liso em
        // volta (degradê suave): o modelo já acerta, e as retas deixavam um retângulo riscado.
        let cor = match (horiz[i], vert[i]) {
            (Some(c), None) | (None, Some(c)) => Some(c),
            _ => None,
        };
        if let Some(cor) = cor {
            let w = f32::from(buracos[i]) / 255.0;
            for c in 0..3 {
                let v = &mut dados[i * 3 + c];
                *v = *v * (1.0 - w) + cor[c] * w;
            }
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn tela(l: u32, a: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Tela {
        let mut rgb = Vec::new();
        for y in 0..a {
            for x in 0..l {
                rgb.extend(f(x, y));
            }
        }
        Tela {
            largura: l,
            altura: a,
            rgb,
        }
    }

    #[test]
    fn ler_e_gravar_voltam_iguais() {
        let t = tela(9, 7, |x, y| [(x * 20) as u8, (y * 30) as u8, 7]);
        let r = Regiao::ler(&t, 2, 1, 5, 4);
        let mut copia = t.clone();
        r.gravar(&mut copia);
        assert_eq!(t, copia);
    }

    #[test]
    fn dominante_acha_a_cor_maior() {
        let t = tela(
            10,
            10,
            |x, _| {
                if x < 6 { [250, 250, 250] } else { [10, 10, 10] }
            },
        );
        let r = Regiao::ler(&t, 0, 0, 10, 10);
        let d = dominante(&r, |_, _| true);
        assert!(d.rgb[0] > 240.0 && d.parte > 0.5);
        assert_eq!(dominante(&r, |_, _| false).parte, 0.0);
    }

    #[test]
    fn dilatar_cresce_um_quadrado_e_respeita_o_permitido() {
        let mut m = vec![false; 25];
        m[12] = true;
        let g = dilatar(&m, 5, 5, 1, None);
        assert_eq!(g.iter().filter(|&&v| v).count(), 9);
        let mut perm = vec![true; 25];
        perm[6] = false;
        let g = dilatar(&m, 5, 5, 1, Some(&perm));
        assert_eq!(g.iter().filter(|&&v| v).count(), 8);
    }

    fn faixa(
        l: usize,
        a: usize,
        xs: std::ops::Range<usize>,
        ys: std::ops::Range<usize>,
    ) -> Vec<bool> {
        (0..l * a)
            .map(|i| xs.contains(&(i % l)) && ys.contains(&(i / l)))
            .collect()
    }

    #[test]
    fn preencher_mantem_fundo_chapado_e_continua_degrade() {
        let t = tela(30, 20, |x, y| {
            if (10..14).contains(&x) && (5..15).contains(&y) {
                [0, 0, 0]
            } else {
                [200, 180, 160]
            }
        });
        let mut r = Regiao::ler(&t, 0, 0, 30, 20);
        let mascara = faixa(30, 20, 10..14, 5..15);
        preencher(&mut r, &pesos_suaves(&mascara, 30, 20));
        for v in r.dados.chunks(3) {
            assert!((v[0] - 200.0).abs() < 0.01 && (v[1] - 180.0).abs() < 0.01);
        }
        let t = tela(40, 20, |x, y| {
            if (18..22).contains(&x) && (5..15).contains(&y) {
                [255, 0, 0]
            } else {
                [(x * 6) as u8, (x * 6) as u8, (x * 6) as u8]
            }
        });
        let mut r = Regiao::ler(&t, 0, 0, 40, 20);
        let mascara = faixa(40, 20, 18..22, 5..15);
        preencher(&mut r, &pesos_suaves(&mascara, 40, 20));
        for x in 18..22 {
            let v = r.dados[(10 * 40 + x) * 3];
            assert!((v - (x * 6) as f32).abs() < 8.0, "x={x} v={v}");
        }
    }

    #[test]
    fn retas_nao_mexe_em_fundo_liso_dos_dois_lados() {
        // Degradê suave em volta de um buraco no meio: o modelo fica, sem retângulo riscado.
        let (l, a) = (80, 80);
        let mut base = vec![0f32; l * a * 3];
        for y in 0..a {
            for x in 0..l {
                base[(y * l + x) * 3..(y * l + x) * 3 + 3].fill(200.0 + (x + y) as f32 * 0.1);
            }
        }
        let mut buracos = vec![0u8; l * a];
        for y in 30..50 {
            for x in 30..50 {
                buracos[y * l + x] = 255;
            }
        }
        let mut dados = base.clone();
        dados[(40 * l + 40) * 3..(40 * l + 40) * 3 + 3].fill(123.0);
        retas(&base, &mut dados, l, a, &buracos);
        assert_eq!(dados[(40 * l + 40) * 3], 123.0);
    }

    #[test]
    fn retas_refaz_a_calha_branca_e_respeita_linha_que_cruza() {
        // Calha branca vertical (x 10..20) entre dois quadros de arte; o buraco a atravessa.
        let (l, a) = (30, 60);
        let arte = |x: usize, y: usize| {
            if (x + y).is_multiple_of(2) {
                40.0
            } else {
                160.0
            }
        };
        let mut base = vec![0f32; l * a * 3];
        for y in 0..a {
            for x in 0..l {
                let v = if (10..20).contains(&x) {
                    255.0
                } else {
                    arte(x, y)
                };
                base[(y * l + x) * 3..(y * l + x) * 3 + 3].fill(v);
            }
        }
        let mut buracos = vec![0u8; l * a];
        for y in 25..35 {
            for x in 0..l {
                buracos[y * l + x] = 255;
            }
        }
        let mut dados = base.clone();
        for (i, b) in buracos.iter().enumerate() {
            if *b > 0 {
                dados[i * 3..i * 3 + 3].fill(100.0); // o "modelo" borrou
            }
        }
        retas(&base, &mut dados, l, a, &buracos);
        assert_eq!(dados[(30 * l + 15) * 3], 255.0, "calha volta a ser branca");
        assert_eq!(
            dados[(30 * l + 3) * 3],
            100.0,
            "arte fica como o modelo fez"
        );
    }

    #[test]
    fn retas_nao_risca_barra_onde_so_um_lado_e_faixa() {
        // Branco à esquerda só abaixo da borda rosa (y ≥ 20); à direita, branco do topo ao fim.
        // As linhas 20..30 têm branco nas duas pontas, mas não é uma calha: fica o modelo.
        let (l, a) = (80, 60);
        let mut base = vec![0f32; l * a * 3];
        for y in 0..a {
            for x in 0..l {
                let rosa = x < 60 && y < 20;
                let v = if rosa {
                    [240.0, 150.0, 170.0]
                } else {
                    [255.0; 3]
                };
                base[(y * l + x) * 3..(y * l + x) * 3 + 3].copy_from_slice(&v);
            }
        }
        let mut buracos = vec![0u8; l * a];
        for y in 10..30 {
            for x in 30..60 {
                buracos[y * l + x] = 255;
            }
        }
        let mut dados = base.clone();
        for (i, b) in buracos.iter().enumerate() {
            if *b > 0 {
                dados[i * 3..i * 3 + 3].copy_from_slice(&[240.0, 150.0, 170.0]);
            }
        }
        retas(&base, &mut dados, l, a, &buracos);
        assert_eq!(dados[(25 * l + 45) * 3 + 1], 150.0, "sem barra branca");
    }
}
