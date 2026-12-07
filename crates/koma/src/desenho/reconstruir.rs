//! Peça M: o LaMa em resolução real (spec-render §3.3, D-018).
//!
//! A versão anterior do KOMA encolhe um quadrado em volta das letras para 512×512 e estica o resultado de
//! volta, o que borra a arte. Aqui o modelo vê os pixels como são: um recorte de 512×512 sem
//! mudar de escala, centrado nos buracos e com o desenho em volta; buracos maiores que 448 px
//! usam blocos de 512 com 128 px de sobreposição, misturados com peso que cai nas bordas do
//! bloco. Só no último caso (blocos demais) o recorte é encolhido. O resultado entra só nos
//! buracos, com o peso da máscara (0 não muda, 255 vira o reconstruído, o meio mistura).

/// Lado da entrada do LaMa.
pub const LADO: usize = 512;
/// Desenho em volta dos buracos que cada bloco leva, e também a faixa de borda do bloco em que o
/// peso da mistura sobe de 0 a 1.
const CONTEXTO: i64 = 64;
/// Distância entre blocos vizinhos: 512 menos 128 de sobreposição.
const PASSO: i64 = 384;
/// Até esta extensão dos buracos, um recorte só (512 menos o contexto dos dois lados).
const UM_BLOCO: i64 = 448;
/// Acima disto, o recorte é encolhido em vez de rodar tantos blocos.
const MAX_BLOCOS: usize = 12;

/// Rodar o modelo: `image` planar CHW em 0–1 e `mask` 0/1 (ambos 512×512), devolve a saída CHW
/// na escala 0–255. `None` quando o modelo falhou.
pub type Rodar<'a> = dyn FnMut(&[f32], &[f32]) -> Option<Vec<f32>> + 'a;

/// O que pôr nos pixels do buraco antes de o modelo ver a imagem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preencher {
    /// Os pixels originais (como a versão anterior do KOMA).
    Nada,
    /// Zero.
    Zero,
    /// A média dos pixels fora do buraco no bloco.
    Media,
}

/// Escolhas medidas nas imagens (ver o relatório da peça M).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opcoes {
    pub preencher: Preencher,
    /// Quantos pixels a máscara que o modelo vê cresce além dos buracos (a mistura do resultado
    /// continua pelo peso dos buracos).
    pub dilatar: usize,
}

pub const PADRAO: Opcoes = Opcoes {
    preencher: Preencher::Nada,
    dilatar: 0,
};

/// Como a região vai ao modelo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plano {
    /// Nenhum buraco.
    Vazio,
    /// Blocos de 512 sem mudar de escala: canto de cada um (pode sair da região quando ela é
    /// menor que 512, e o que sai é espelhado, máscara incluída).
    Blocos(Vec<(i64, i64)>),
    /// Último recurso: o retângulo `[x1, y1, x2, y2)` encolhido para 512×512.
    Encolhido([usize; 4]),
}

/// Os cantos dos blocos em um eixo, para buracos em `ini..fim` numa região de `n` pixels.
fn eixo(n: i64, ini: i64, fim: i64) -> Vec<i64> {
    let lado = LADO as i64;
    // Região maior que o bloco: o bloco fica inteiro dentro dela (mais desenho de verdade).
    let dentro = |o: i64| if n >= lado { o.clamp(0, n - lado) } else { o };
    let ext = fim - ini;
    if ext <= UM_BLOCO {
        return vec![dentro((ini + fim) / 2 - lado / 2)];
    }
    let total = ext + 2 * CONTEXTO;
    let k = (total - lado + PASSO - 1) / PASSO + 1;
    let mut v: Vec<i64> = (0..k).map(|i| dentro(ini - CONTEXTO + i * PASSO)).collect();
    v.dedup();
    v
}

/// Onde estão os buracos: `(x1, y1, x2, y2)` com `x2` e `y2` exclusivos.
fn caixa(largura: usize, buracos: &[u8]) -> Option<(usize, usize, usize, usize)> {
    let (mut x1, mut y1, mut x2, mut y2) = (usize::MAX, usize::MAX, 0, 0);
    for (y, linha) in buracos.chunks_exact(largura).enumerate() {
        if let Some(a) = linha.iter().position(|&v| v > 0) {
            let b = linha.iter().rposition(|&v| v > 0).unwrap_or(a);
            x1 = x1.min(a);
            x2 = x2.max(b + 1);
            y1 = y1.min(y);
            y2 = y2.max(y + 1);
        }
    }
    (x2 > 0).then_some((x1, y1, x2, y2))
}

/// Decide blocos ou recorte encolhido para estes buracos.
pub fn planejar(largura: usize, altura: usize, buracos: &[u8]) -> Plano {
    let Some((x1, y1, x2, y2)) = caixa(largura, buracos) else {
        return Plano::Vazio;
    };
    let (l, a) = (largura as i64, altura as i64);
    let xs = eixo(l, x1 as i64, x2 as i64);
    let ys = eixo(a, y1 as i64, y2 as i64);
    let lado = LADO as i64;
    let mut blocos = Vec::new();
    for &oy in &ys {
        for &ox in &xs {
            // Só roda o bloco que tem buraco no seu miolo: o bloco vizinho cuida do resto.
            // Eixo de um bloco só: o bloco inteiro é o miolo (nenhum vizinho cobre as pontas).
            let (cx1, cx2) = if xs.len() == 1 {
                (i64::MIN, i64::MAX)
            } else {
                miolo(ox, l, lado)
            };
            let (cy1, cy2) = if ys.len() == 1 {
                (i64::MIN, i64::MAX)
            } else {
                miolo(oy, a, lado)
            };
            let (cx1, cx2) = (cx1.max(0) as usize, (cx2.min(l)) as usize);
            let (cy1, cy2) = (cy1.max(0) as usize, (cy2.min(a)) as usize);
            let tem = (cy1..cy2).any(|y| {
                buracos[y * largura + cx1..y * largura + cx2]
                    .iter()
                    .any(|&v| v > 0)
            });
            if tem {
                blocos.push((ox, oy));
            }
        }
    }
    if blocos.len() > MAX_BLOCOS {
        let x1 = x1.saturating_sub(CONTEXTO as usize);
        let y1 = y1.saturating_sub(CONTEXTO as usize);
        let x2 = (x2 + CONTEXTO as usize).min(largura);
        let y2 = (y2 + CONTEXTO as usize).min(altura);
        return Plano::Encolhido([x1, y1, x2, y2]);
    }
    Plano::Blocos(blocos)
}

/// O miolo de um bloco num eixo: o bloco sem a faixa de borda, menos nas pontas que encostam
/// na borda da região (lá não há vizinho que cubra).
fn miolo(origem: i64, n: i64, lado: i64) -> (i64, i64) {
    let a = if origem <= 0 {
        i64::MIN
    } else {
        origem + CONTEXTO
    };
    let b = if origem + lado >= n {
        i64::MAX
    } else {
        origem + lado - CONTEXTO
    };
    (a, b)
}

/// Índice espelhado (a borda não se repete): `-1 → 0`, `n → n-1`.
fn espelhar(i: i64, n: usize) -> usize {
    let n = n as i64;
    let m = i.rem_euclid(2 * n);
    (if m >= n { 2 * n - 1 - m } else { m }) as usize
}

/// Peso do bloco no pixel `(x, y)` da região: 1 no miolo, sobe de 0 a 1 na faixa de borda, e
/// vale 1 nas bordas que coincidem com a borda da região.
fn peso(x: i64, y: i64, ox: i64, oy: i64, l: i64, a: i64) -> f32 {
    let lado = LADO as i64;
    let d = [
        if ox <= 0 { i64::MAX } else { x - ox },
        if ox + lado >= l {
            i64::MAX
        } else {
            ox + lado - 1 - x
        },
        if oy <= 0 { i64::MAX } else { y - oy },
        if oy + lado >= a {
            i64::MAX
        } else {
            oy + lado - 1 - y
        },
    ]
    .into_iter()
    .min()
    .unwrap_or(i64::MAX);
    ((d as f32 + 0.5) / CONTEXTO as f32).clamp(0.01, 1.0)
}

/// Cresce a máscara `r` pixels (máximo em caixa, separável).
fn dilatar(m: &mut [f32], r: usize) {
    if r == 0 {
        return;
    }
    let mut tmp = m.to_vec();
    for y in 0..LADO {
        for x in 0..LADO {
            let (a, b) = (x.saturating_sub(r), (x + r).min(LADO - 1));
            tmp[y * LADO + x] = m[y * LADO + a..=y * LADO + b]
                .iter()
                .fold(0f32, |p, &v| p.max(v));
        }
    }
    for y in 0..LADO {
        for x in 0..LADO {
            let (a, b) = (y.saturating_sub(r), (y + r).min(LADO - 1));
            m[y * LADO + x] = (a..=b).fold(0f32, |p, yy| p.max(tmp[yy * LADO + x]));
        }
    }
}

/// A imagem e a máscara de um bloco com canto em `(ox, oy)`: os pixels como são (espelhados fora
/// da região, com a máscara espelhada junto), em planos 0–1.
fn montar(
    rgb: &[f32],
    buracos: &[u8],
    l: usize,
    a: usize,
    (ox, oy): (i64, i64),
    o: Opcoes,
) -> (Vec<f32>, Vec<f32>) {
    let plano = LADO * LADO;
    let mut img = vec![0f32; 3 * plano];
    let mut mascara = vec![0f32; plano];
    for y in 0..LADO {
        let sy = espelhar(oy + y as i64, a);
        for x in 0..LADO {
            let sx = espelhar(ox + x as i64, l);
            let i = sy * l + sx;
            let j = y * LADO + x;
            for c in 0..3 {
                img[c * plano + j] = rgb[i * 3 + c] / 255.0;
            }
            // O espelho também leva a máscara: sem isso o modelo copiaria a letra espelhada.
            if buracos[i] > 0 {
                mascara[j] = 1.0;
            }
        }
    }
    dilatar(&mut mascara, o.dilatar);
    match o.preencher {
        Preencher::Nada => {}
        Preencher::Zero => preencher(&mut img, &mascara, [0.0; 3]),
        Preencher::Media => {
            let mut soma = [0f64; 3];
            let mut n = 0f64;
            for j in (0..plano).filter(|&j| mascara[j] == 0.0) {
                for (c, s) in soma.iter_mut().enumerate() {
                    *s += f64::from(img[c * plano + j]);
                }
                n += 1.0;
            }
            let m = if n > 0.0 {
                soma.map(|s| (s / n) as f32)
            } else {
                [0.5; 3]
            };
            preencher(&mut img, &mascara, m);
        }
    }
    (img, mascara)
}

fn preencher(img: &mut [f32], mascara: &[f32], cor: [f32; 3]) {
    let plano = mascara.len();
    for j in (0..plano).filter(|&j| mascara[j] > 0.0) {
        for (c, v) in cor.iter().enumerate() {
            img[c * plano + j] = *v;
        }
    }
}

/// Reconstrói os pixels marcados em `buracos` (peso 0–255) numa região RGB f32 0–255. Devolve
/// `true` quando deu certo ou não havia buraco, e `false` quando o modelo falhou (a região
/// fica como estava).
pub fn reconstruir(
    rgb: &mut [f32],
    largura: usize,
    altura: usize,
    buracos: &[u8],
    opcoes: Opcoes,
    rodar: &mut Rodar,
) -> bool {
    match planejar(largura, altura, buracos) {
        Plano::Vazio => true,
        Plano::Blocos(blocos) => por_blocos(rgb, largura, altura, buracos, &blocos, opcoes, rodar),
        Plano::Encolhido(r) => encolhido(rgb, largura, altura, buracos, r, opcoes, rodar),
    }
}

fn por_blocos(
    rgb: &mut [f32],
    l: usize,
    a: usize,
    buracos: &[u8],
    blocos: &[(i64, i64)],
    opcoes: Opcoes,
    rodar: &mut Rodar,
) -> bool {
    let plano = LADO * LADO;
    let mut soma = vec![0f32; l * a * 3];
    let mut pesos = vec![0f32; l * a];
    for &(ox, oy) in blocos {
        let (img, mascara) = montar(rgb, buracos, l, a, (ox, oy), opcoes);
        let Some(saida) = rodar(&img, &mascara) else {
            return false;
        };
        if saida.len() < 3 * plano {
            return false;
        }
        for y in (oy.max(0)..(oy + LADO as i64).min(a as i64)).map(|y| y as usize) {
            for x in (ox.max(0)..(ox + LADO as i64).min(l as i64)).map(|x| x as usize) {
                let i = y * l + x;
                if buracos[i] == 0 {
                    continue;
                }
                let j = (y as i64 - oy) as usize * LADO + (x as i64 - ox) as usize;
                let w = peso(x as i64, y as i64, ox, oy, l as i64, a as i64);
                for c in 0..3 {
                    soma[i * 3 + c] += w * saida[c * plano + j];
                }
                pesos[i] += w;
            }
        }
    }
    for i in (0..l * a).filter(|&i| buracos[i] > 0 && pesos[i] > 0.0) {
        for c in 0..3 {
            colar(&mut rgb[i * 3 + c], soma[i * 3 + c] / pesos[i], buracos[i]);
        }
    }
    true
}

/// Mistura o reconstruído `novo` no pixel pelo peso do buraco.
fn colar(v: &mut f32, novo: f32, peso: u8) {
    let w = f32::from(peso) / 255.0;
    *v = (*v * (1.0 - w) + novo.clamp(0.0, 255.0) * w).clamp(0.0, 255.0);
}

/// Último recurso: o retângulo `r` encolhido (média de caixa na imagem, "qualquer pixel" na
/// máscara) para 512×512, e a saída esticada de volta com interpolação bilinear.
fn encolhido(
    rgb: &mut [f32],
    l: usize,
    _a: usize,
    buracos: &[u8],
    [x1, y1, x2, y2]: [usize; 4],
    opcoes: Opcoes,
    rodar: &mut Rodar,
) -> bool {
    let plano = LADO * LADO;
    let (cw, ch) = (x2 - x1, y2 - y1);
    let (sx, sy) = (cw as f64 / LADO as f64, ch as f64 / LADO as f64);
    let faixa = |i: usize, s: f64, n: usize| {
        let a = (i as f64 * s).floor() as usize;
        (
            a.min(n - 1),
            (((i + 1) as f64 * s).ceil() as usize).clamp(a + 1, n),
        )
    };
    let mut img = vec![0f32; 3 * plano];
    let mut mascara = vec![0f32; plano];
    for y in 0..LADO {
        let (ya, yb) = faixa(y, sy, ch);
        for x in 0..LADO {
            let (xa, xb) = faixa(x, sx, cw);
            let mut soma = [0f32; 3];
            let mut n = 0f32;
            for yy in ya..yb {
                for xx in xa..xb {
                    let i = (y1 + yy) * l + x1 + xx;
                    for (c, s) in soma.iter_mut().enumerate() {
                        *s += rgb[i * 3 + c];
                    }
                    n += 1.0;
                    if buracos[i] > 0 {
                        mascara[y * LADO + x] = 1.0;
                    }
                }
            }
            for c in 0..3 {
                img[c * plano + y * LADO + x] = soma[c] / n / 255.0;
            }
        }
    }
    dilatar(&mut mascara, opcoes.dilatar);
    if opcoes.preencher != Preencher::Nada {
        preencher(&mut img, &mascara, [0.0; 3]);
    }
    let Some(saida) = rodar(&img, &mascara) else {
        return false;
    };
    if saida.len() < 3 * plano {
        return false;
    }
    let max = (LADO - 1) as f64;
    for y in 0..ch {
        let fy = ((y as f64 + 0.5) / sy - 0.5).clamp(0.0, max);
        let (ay, ty) = (fy.floor() as usize, (fy - fy.floor()) as f32);
        let by = (ay + 1).min(LADO - 1);
        for x in 0..cw {
            let i = (y1 + y) * l + x1 + x;
            if buracos[i] == 0 {
                continue;
            }
            let fx = ((x as f64 + 0.5) / sx - 0.5).clamp(0.0, max);
            let (ax, tx) = (fx.floor() as usize, (fx - fx.floor()) as f32);
            let bx = (ax + 1).min(LADO - 1);
            for c in 0..3 {
                let p = c * plano;
                let sup = saida[p + ay * LADO + ax] * (1.0 - tx) + saida[p + ay * LADO + bx] * tx;
                let inf = saida[p + by * LADO + ax] * (1.0 - tx) + saida[p + by * LADO + bx] * tx;
                colar(&mut rgb[i * 3 + c], sup * (1.0 - ty) + inf * ty, buracos[i]);
            }
        }
    }
    true
}

#[cfg(test)]
mod testes {
    use super::*;

    fn regiao(l: usize, a: usize) -> Vec<f32> {
        (0..l * a * 3).map(|i| (i % 251) as f32).collect()
    }

    fn retangulo(l: usize, a: usize, x1: usize, y1: usize, x2: usize, y2: usize) -> Vec<u8> {
        let mut m = vec![0u8; l * a];
        for y in y1..y2 {
            m[y * l + x1..y * l + x2].fill(255);
        }
        m
    }

    /// Um modelo falso: pinta tudo de 200 e conta as chamadas e os pixels de máscara.
    fn falso(chamadas: &mut Vec<usize>) -> impl FnMut(&[f32], &[f32]) -> Option<Vec<f32>> + '_ {
        move |img, m| {
            assert_eq!(img.len(), 3 * LADO * LADO);
            chamadas.push(m.iter().filter(|&&v| v > 0.0).count());
            Some(vec![200.0; 3 * LADO * LADO])
        }
    }

    #[test]
    fn sem_buraco_nao_roda() {
        let mut r = regiao(100, 100);
        let antes = r.clone();
        let mut c = vec![];
        assert!(reconstruir(
            &mut r,
            100,
            100,
            &vec![0; 10_000],
            PADRAO,
            &mut falso(&mut c)
        ));
        assert!(c.is_empty());
        assert_eq!(r, antes);
    }

    #[test]
    fn um_bloco_sem_mudar_de_escala_e_so_nos_buracos() {
        let (l, a) = (900, 700);
        let mut r = regiao(l, a);
        let antes = r.clone();
        let m = retangulo(l, a, 300, 200, 700, 300);
        assert_eq!(planejar(l, a, &m), Plano::Blocos(vec![(244, 0)]));
        let mut c = vec![];
        assert!(reconstruir(&mut r, l, a, &m, PADRAO, &mut falso(&mut c)));
        // Uma chamada, com os 400×100 pixels do buraco na máscara e nenhum a mais.
        assert_eq!(c, vec![400 * 100]);
        for y in 0..a {
            for x in 0..l {
                let i = (y * l + x) * 3;
                if m[y * l + x] > 0 {
                    assert_eq!(r[i], 200.0);
                } else {
                    assert_eq!(r[i..i + 3], antes[i..i + 3]);
                }
            }
        }
    }

    #[test]
    fn buracos_so_nas_pontas_de_um_bloco_ainda_rodam() {
        let (l, a) = (3000, 700);
        let mut m = retangulo(l, a, 1000, 300, 1010, 310);
        for (d, o) in m.iter_mut().zip(retangulo(l, a, 1438, 300, 1448, 310)) {
            *d |= o;
        }
        let Plano::Blocos(b) = planejar(l, a, &m) else {
            panic!("esperava blocos")
        };
        assert_eq!(b.len(), 1);
    }

    #[test]
    fn borda_suave_mistura() {
        let (l, a) = (600, 600);
        let mut r = vec![100.0; l * a * 3];
        let mut m = retangulo(l, a, 250, 250, 350, 350);
        m[300 * l + 300] = 0;
        m[300 * l + 301] = 51; // peso 20%
        let mut c = vec![];
        reconstruir(&mut r, l, a, &m, PADRAO, &mut falso(&mut c));
        assert_eq!(r[(300 * l + 300) * 3], 100.0);
        let v = r[(300 * l + 301) * 3];
        assert!((v - 120.0).abs() < 1e-3, "{v}");
        assert_eq!(r[(260 * l + 260) * 3], 200.0);
    }

    #[test]
    fn regiao_menor_que_o_bloco_espelha_e_nao_marca_o_espelho() {
        let (l, a) = (300, 200);
        let mut r = regiao(l, a);
        let m = retangulo(l, a, 100, 80, 200, 120);
        let mut c = vec![];
        assert!(reconstruir(&mut r, l, a, &m, PADRAO, &mut falso(&mut c)));
        // O buraco (100×40) mais os seus espelhos no resto do bloco de 512.
        assert!(c[0] > 100 * 40 && c[0] < 512 * 512 / 2, "{c:?}");
        assert_eq!(espelhar(-1, 10), 0);
        assert_eq!(espelhar(10, 10), 9);
        assert_eq!(espelhar(-3, 10), 2);
        assert_eq!(espelhar(25, 10), 5);
    }

    #[test]
    fn buraco_grande_usa_blocos_que_cobrem_tudo() {
        let (l, a) = (1400, 400);
        let mut r = regiao(l, a);
        let m = retangulo(l, a, 100, 150, 1200, 250);
        let Plano::Blocos(b) = planejar(l, a, &m) else {
            panic!("esperava blocos");
        };
        assert_eq!(b.len(), 3, "{b:?}");
        let mut c = vec![];
        assert!(reconstruir(&mut r, l, a, &m, PADRAO, &mut falso(&mut c)));
        assert_eq!(c.len(), 3);
        // Todo pixel do buraco foi coberto por algum bloco: nenhum sobrou como estava.
        for y in 150..250 {
            for x in 100..1200 {
                assert_eq!(r[(y * l + x) * 3], 200.0, "({x},{y})");
            }
        }
    }

    #[test]
    fn mistura_entre_blocos_nao_tem_degrau() {
        // Cada bloco devolve um valor diferente; na sobreposição a transição é gradual.
        let (l, a) = (1400, 300);
        let mut r = vec![0.0; l * a * 3];
        let m = retangulo(l, a, 100, 100, 1200, 200);
        let mut n = 0;
        let mut rodar = |_: &[f32], _: &[f32]| {
            n += 1;
            Some(vec![f32::from(n as u8) * 50.0; 3 * LADO * LADO])
        };
        assert!(reconstruir(&mut r, l, a, &m, PADRAO, &mut rodar));
        let linha: Vec<f32> = (100..1200).map(|x| r[(150 * l + x) * 3]).collect();
        let salto = linha
            .windows(2)
            .map(|p| (p[1] - p[0]).abs())
            .fold(0f32, f32::max);
        assert!(salto < 3.0, "salto {salto}");
        assert!(linha.first().unwrap() < &60.0 && linha.last().unwrap() > &140.0);
    }

    #[test]
    fn blocos_demais_encolhem_o_recorte() {
        let (l, a) = (3000, 3000);
        // Uma grade de buracos num quadrado enorme: blocos demais.
        let mut m = vec![0u8; l * a];
        for y in (100..2800).step_by(300) {
            for x in (100..2800).step_by(300) {
                for yy in y..y + 50 {
                    m[yy * l + x..yy * l + x + 50].fill(255);
                }
            }
        }
        assert!(matches!(planejar(l, a, &m), Plano::Encolhido(_)));
        let mut r = vec![50.0; l * a * 3];
        let mut c = vec![];
        assert!(reconstruir(&mut r, l, a, &m, PADRAO, &mut falso(&mut c)));
        assert_eq!(c.len(), 1);
        assert_eq!(r[(120 * l + 120) * 3], 200.0);
        assert_eq!(r[(200 * l + 200) * 3], 50.0);
    }

    #[test]
    fn falha_do_modelo_deixa_tudo_como_estava() {
        let (l, a) = (1400, 300);
        let mut r = regiao(l, a);
        let antes = r.clone();
        let m = retangulo(l, a, 100, 100, 1200, 200);
        let mut n = 0;
        let mut rodar = |_: &[f32], _: &[f32]| {
            n += 1;
            (n == 1).then(|| vec![9.0; 3 * LADO * LADO])
        };
        assert!(!reconstruir(&mut r, l, a, &m, PADRAO, &mut rodar));
        assert_eq!(r, antes);
    }

    #[test]
    fn dilatar_cresce_so_a_mascara_do_modelo() {
        let (l, a) = (600, 600);
        let mut r = regiao(l, a);
        let m = retangulo(l, a, 250, 250, 260, 260);
        let mut c = vec![];
        let o = Opcoes {
            dilatar: 2,
            ..PADRAO
        };
        reconstruir(&mut r, l, a, &m, o, &mut falso(&mut c));
        assert_eq!(c, vec![14 * 14]);
        // A máscara do modelo cresceu 2 px, mas só o buraco original é colado.
        assert_eq!(r[(255 * l + 255) * 3], 200.0);
        assert_eq!(r[(249 * l + 255) * 3], regiao(l, a)[(249 * l + 255) * 3]);
    }
}
