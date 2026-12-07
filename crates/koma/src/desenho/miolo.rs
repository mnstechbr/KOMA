//! Peça A: o miolo do balão (`balloonInterior`, `texturedInterior`) e os trechos livres
//! por linha que viram `Lugar::livre` (spec-render §4.4, §5.1).

#![allow(clippy::needless_range_loop)]

use super::fundo::{Regiao, desfoque, dominante, mapa_caixas};
use super::{Caixa, Item, Tela};

/// Miolo de um balão de fundo liso: a área da cor do fundo ligada às linhas de texto.
/// Coordenadas em pixels da região; `x2` e `y2` são exclusivos.
#[derive(Clone, Debug)]
pub struct Miolo {
    /// Letras dentro do balão (nem miolo, nem fora).
    pub buracos: Vec<bool>,
    /// O que se alcança a partir da borda sem atravessar o miolo.
    pub fora: Vec<bool>,
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
    pub larg: usize,
    pub alt: usize,
}

/// `balloonInterior`: inunda (4 vizinhos) a cor `rgb` a partir das sementes. Sem contorno
/// fechado (vaza até a borda da região) ou pequeno demais, devolve `None`. `clip` limita a
/// busca a um retângulo `[x1, y1, x2, y2)` (balão encostado em outro).
pub fn interior_balao(
    r: &Regiao,
    rgb: [f64; 3],
    semente: &[bool],
    clip: Option<[i32; 4]>,
) -> Option<Miolo> {
    let (l, a) = (r.larg, r.alt);
    let tam = l * a;
    let [cx1, cy1, cx2, cy2] = clip.unwrap_or([0, 0, l as i32, a as i32]);
    let perto = |i: usize| {
        let (x, y) = ((i % l) as i32, (i / l) as i32);
        x >= cx1 && x < cx2 && y >= cy1 && y < cy2 && r.dist(i, &rgb) <= 60.0
    };
    let mut dentro = vec![false; tam];
    let mut pilha: Vec<usize> = Vec::new();
    for i in 0..tam {
        if semente[i] && perto(i) {
            dentro[i] = true;
            pilha.push(i);
        }
    }
    if pilha.is_empty() {
        return None;
    }
    while let Some(i) = pilha.pop() {
        let (x, y) = (i % l, i / l);
        let mut cresce = |j: usize| {
            if !dentro[j] && perto(j) {
                dentro[j] = true;
                pilha.push(j);
            }
        };
        if x > 0 {
            cresce(i - 1);
        }
        if x + 1 < l {
            cresce(i + 1);
        }
        if y > 0 {
            cresce(i - l);
        }
        if y + 1 < a {
            cresce(i + l);
        }
    }
    let conta = |i: usize| usize::from(dentro[i]);
    let mut vaza = 0usize;
    for x in 0..l {
        vaza += conta(x) + conta((a - 1) * l + x);
    }
    for y in 0..a {
        vaza += conta(y * l) + conta(y * l + l - 1);
    }
    if vaza as f64 > (l + a) as f64 * 2.0 * 0.02 {
        return None;
    }
    if clip.is_some() {
        // Encostar no retângulo só é aceitável na passagem estreita para o balão vizinho.
        let mut borda = 0usize;
        for x in cx1..cx2 {
            borda +=
                conta(cy1 as usize * l + x as usize) + conta((cy2 - 1) as usize * l + x as usize);
        }
        for y in cy1..cy2 {
            borda +=
                conta(y as usize * l + cx1 as usize) + conta(y as usize * l + (cx2 - 1) as usize);
        }
        if borda as f64 > ((cx2 - cx1) + (cy2 - cy1)) as f64 * 2.0 * 0.12 {
            return None;
        }
    }
    // Fora: o que não é miolo e se alcança da borda da região ou de fora do retângulo.
    let mut fora = vec![false; tam];
    let empurra = |i: usize, fora: &mut Vec<bool>, pilha: &mut Vec<usize>| {
        if !dentro[i] && !fora[i] {
            fora[i] = true;
            pilha.push(i);
        }
    };
    for y in 0..a {
        for x in 0..l {
            let (xi, yi) = (x as i32, y as i32);
            if xi < cx1 || xi >= cx2 || yi < cy1 || yi >= cy2 {
                empurra(y * l + x, &mut fora, &mut pilha);
            }
        }
    }
    for x in 0..l {
        empurra(x, &mut fora, &mut pilha);
        empurra((a - 1) * l + x, &mut fora, &mut pilha);
    }
    for y in 0..a {
        empurra(y * l, &mut fora, &mut pilha);
        empurra(y * l + l - 1, &mut fora, &mut pilha);
    }
    while let Some(i) = pilha.pop() {
        let (x, y) = (i % l, i / l);
        if x > 0 {
            empurra(i - 1, &mut fora, &mut pilha);
        }
        if x + 1 < l {
            empurra(i + 1, &mut fora, &mut pilha);
        }
        if y > 0 {
            empurra(i - l, &mut fora, &mut pilha);
        }
        if y + 1 < a {
            empurra(i + l, &mut fora, &mut pilha);
        }
    }
    let mut buracos = vec![false; tam];
    let (mut x1, mut y1, mut x2, mut y2) = (l as i32, a as i32, 0i32, 0i32);
    let mut area = 0usize;
    for i in 0..tam {
        if !fora[i] && !dentro[i] {
            buracos[i] = true;
        }
        if dentro[i] {
            let (x, y) = ((i % l) as i32, (i / l) as i32);
            area += 1;
            x1 = x1.min(x);
            x2 = x2.max(x);
            y1 = y1.min(y);
            y2 = y2.max(y);
        }
    }
    // Miolo minúsculo não é balão (fundo liso entre letras grandes).
    if area < 400 || x2 - x1 < 30 || y2 - y1 < 20 {
        return None;
    }
    Some(Miolo {
        buracos,
        fora,
        x1,
        y1,
        x2: x2 + 1,
        y2: y2 + 1,
        larg: l,
        alt: a,
    })
}

/// `texturedInterior`: borra a região (some a textura), acha o fundo comum e o contorno
/// fechado. Só serve para posicionar o texto; a textura em si continua.
pub fn interior_textura(
    r: &Regiao,
    em_apagar: &[bool],
    nas_linhas: &[bool],
    altura_linha: f64,
) -> Option<Miolo> {
    let raio = (altura_linha * 0.12 + 0.5).floor().max(2.0) as usize;
    let mole = Regiao {
        dados: desfoque(&r.dados, r.larg, r.alt, 3, raio),
        ..r.clone()
    };
    let fundo = dominante(&mole, |x, y| {
        em_apagar[y * r.larg + x] && !nas_linhas[y * r.larg + x]
    });
    if fundo.parte < 0.4 {
        return None;
    }
    interior_balao(&mole, fundo.rgb, nas_linhas, None)
}

/// O espaço livre do miolo, linha a linha, em pixels da página: `(x1, y1, x2, y2, livre)`
/// com o maior trecho livre `[a, b)` de cada linha `y1..y2` (`a == b` sem espaço). Num
/// balão em L, vale o lado largo; num oval, o trecho estreita em cima e embaixo.
pub fn livre_por_linha(m: &Miolo, esq: i32, topo: i32) -> (i32, i32, i32, i32, Vec<(i32, i32)>) {
    let mut linhas = Vec::with_capacity((m.y2 - m.y1).max(0) as usize);
    for y in m.y1..m.y2 {
        let mut melhor = (m.x1, m.x1);
        let mut inicio: Option<i32> = None;
        for x in m.x1..=m.x2 {
            let livre = x < m.x2 && !m.fora[y as usize * m.larg + x as usize];
            match (livre, inicio) {
                (true, None) => inicio = Some(x),
                (false, Some(i)) => {
                    if x - i > melhor.1 - melhor.0 {
                        melhor = (i, x);
                    }
                    inicio = None;
                }
                _ => {}
            }
        }
        linhas.push((esq + melhor.0, esq + melhor.1));
    }
    (esq + m.x1, topo + m.y1, esq + m.x2, topo + m.y2, linhas)
}

/// Distância de chanfro (3 por passo reto, 4 na diagonal: divida por 3 para ter pixels) de cada
/// pixel até o mais próximo fora de `m`. Com `borda_parede`, fora da região também conta.
fn distancia(m: &[bool], l: usize, a: usize, borda_parede: bool) -> Vec<u32> {
    const LONGE: u32 = u32::MAX / 4;
    let fora_da_regiao = if borda_parede { 0 } else { LONGE };
    let mut d: Vec<u32> = m.iter().map(|&v| if v { LONGE } else { 0 }).collect();
    let em = |d: &[u32], x: isize, y: isize| -> u32 {
        if x < 0 || y < 0 || x >= l as isize || y >= a as isize {
            fora_da_regiao
        } else {
            d[y as usize * l + x as usize]
        }
    };
    for y in 0..a as isize {
        for x in 0..l as isize {
            let i = y as usize * l + x as usize;
            if d[i] == 0 {
                continue;
            }
            let v = (em(&d, x - 1, y) + 3)
                .min(em(&d, x - 1, y - 1) + 4)
                .min(em(&d, x, y - 1) + 3)
                .min(em(&d, x + 1, y - 1) + 4);
            d[i] = d[i].min(v);
        }
    }
    for y in (0..a as isize).rev() {
        for x in (0..l as isize).rev() {
            let i = y as usize * l + x as usize;
            if d[i] == 0 {
                continue;
            }
            let v = (em(&d, x + 1, y) + 3)
                .min(em(&d, x + 1, y + 1) + 4)
                .min(em(&d, x, y + 1) + 3)
                .min(em(&d, x - 1, y + 1) + 4);
            d[i] = d[i].min(v);
        }
    }
    d
}

/// Inunda (4 vizinhos) `pode` a partir de `i`, marcando em `marca` com `rotulo`; devolve os
/// pixels alcançados.
fn inundar(pode: &[bool], marca: &mut [u32], rotulo: u32, i: usize, l: usize) -> Vec<usize> {
    let a = pode.len() / l;
    let mut feitos = vec![i];
    let mut pilha = vec![i];
    marca[i] = rotulo;
    while let Some(i) = pilha.pop() {
        let (x, y) = (i % l, i / l);
        for (ok, j) in [
            (x > 0, i.wrapping_sub(1)),
            (x + 1 < l, i + 1),
            (y > 0, i.wrapping_sub(l)),
            (y + 1 < a, i + l),
        ] {
            if ok && pode[j] && marca[j] == 0 {
                marca[j] = rotulo;
                feitos.push(j);
                pilha.push(j);
            }
        }
    }
    feitos
}

/// `pode` sem o que fica mais perto, andando por dentro dele, das linhas de outra fala (`outra`)
/// que das desta (`semente`; o empate fica com esta). Dois textos no mesmo balão ou em balões
/// colados repartem o miolo no meio do caminho; o texto de outro balão, além do contorno, não
/// chega aqui. Com as letras do vizinho ainda na página, o resto do balão dele viraria pontas.
fn repartir(pode: &[bool], semente: &[bool], outra: &[bool], l: usize) -> Vec<bool> {
    let a = pode.len() / l;
    let mut dono = vec![0u8; pode.len()];
    let mut fila = std::collections::VecDeque::new();
    for (k, ini) in [(1u8, semente), (2, outra)] {
        for i in 0..pode.len() {
            if pode[i] && ini[i] && dono[i] == 0 {
                dono[i] = k;
                fila.push_back(i);
            }
        }
    }
    while let Some(i) = fila.pop_front() {
        let (x, y) = (i % l, i / l);
        for (ok, j) in [
            (x > 0, i.wrapping_sub(1)),
            (x + 1 < l, i + 1),
            (y > 0, i.wrapping_sub(l)),
            (y + 1 < a, i + l),
        ] {
            if ok && pode[j] && dono[j] == 0 {
                dono[j] = dono[i];
                fila.push_back(j);
            }
        }
    }
    pode.iter().zip(&dono).map(|(&p, &d)| p && d != 2).collect()
}

/// Abertura de raio `r` ligada às sementes: o núcleo (pixels com mais de `r` até a parede) que
/// tem mais sementes, crescido de volta `r`. Um gargalo mais estreito que `2r` (o vão no
/// contorno, a passagem para o balão vizinho) separa o miolo do que vazou. As pontas e os cantos
/// que a abertura arredonda voltam; o que tem núcleo próprio (outra câmara) fica de fora.
fn abrir(d: &[u32], l: usize, semente: &[bool], r: f64) -> Option<Vec<bool>> {
    let t = (3.0 * r).round() as u32;
    let nucleo: Vec<bool> = d.iter().map(|&v| v > t).collect();
    let mut marca = vec![0u32; d.len()];
    let mut melhor: (usize, Vec<usize>) = (0, Vec::new());
    let mut rotulo = 0;
    for i in 0..d.len() {
        if semente[i] && nucleo[i] && marca[i] == 0 {
            rotulo += 1;
            let feitos = inundar(&nucleo, &mut marca, rotulo, i, l);
            let n = feitos.iter().filter(|&&j| semente[j]).count();
            if n > melhor.0 {
                melhor = (n, feitos);
            }
        }
    }
    if melhor.0 == 0 {
        return None;
    }
    let mut longe = vec![true; d.len()];
    for &j in &melhor.1 {
        longe[j] = false;
    }
    let a = d.len() / l;
    let dn = distancia(&longe, l, a, false);
    let aberto: Vec<bool> = dn.iter().zip(d).map(|(&v, &p)| p > 0 && v <= t).collect();
    let resto: Vec<bool> = d.iter().zip(&aberto).map(|(&p, &o)| p > 0 && !o).collect();
    let mut dentro = aberto.clone();
    let mut marca = vec![0u32; d.len()];
    for i in 0..d.len() {
        if resto[i] && marca[i] == 0 {
            let feitos = inundar(&resto, &mut marca, 1, i, l);
            let encosta = |j: usize| {
                let (x, y) = (j % l, j / l);
                (x > 0 && aberto[j - 1])
                    || (x + 1 < l && aberto[j + 1])
                    || (y > 0 && aberto[j - l])
                    || (y + 1 < a && aberto[j + l])
            };
            if !feitos.iter().any(|&j| nucleo[j]) && feitos.iter().any(|&j| encosta(j)) {
                for j in feitos {
                    dentro[j] = true;
                }
            }
        }
    }
    Some(dentro)
}

/// Miolo a partir da máscara final `dentro`: `fora` é o que se alcança da borda da região sem
/// atravessá-lo, o resto que não é `dentro` são buracos. `None` quando fica vazio.
fn miolo_de(dentro: &[bool], l: usize, a: usize) -> Option<Miolo> {
    let mut marca = vec![0u32; l * a];
    let pode: Vec<bool> = dentro.iter().map(|&v| !v).collect();
    for x in 0..l {
        for i in [x, (a - 1) * l + x] {
            if pode[i] && marca[i] == 0 {
                inundar(&pode, &mut marca, 1, i, l);
            }
        }
    }
    for y in 0..a {
        for i in [y * l, y * l + l - 1] {
            if pode[i] && marca[i] == 0 {
                inundar(&pode, &mut marca, 1, i, l);
            }
        }
    }
    let fora: Vec<bool> = marca.iter().map(|&m| m == 1).collect();
    let buracos: Vec<bool> = (0..l * a).map(|i| !fora[i] && !dentro[i]).collect();
    let (mut x1, mut y1, mut x2, mut y2) = (l as i32, a as i32, -1i32, -1i32);
    for i in 0..l * a {
        if dentro[i] {
            let (x, y) = ((i % l) as i32, (i / l) as i32);
            x1 = x1.min(x);
            x2 = x2.max(x);
            y1 = y1.min(y);
            y2 = y2.max(y);
        }
    }
    (x2 >= x1).then_some(Miolo {
        buracos,
        fora,
        x1,
        y1,
        x2: x2 + 1,
        y2: y2 + 1,
        larg: l,
        alt: a,
    })
}

/// Manchas no miolo longe das linhas desta fala (`nossas`) não são letras dela: fala que a
/// detecção não viu ou desenho dentro do balão. Viram parede, senão a tradução passa por cima;
/// pontinhos menores que `lado` ficam, para não partir as linhas livres à toa.
fn alheios_viram_parede(mut m: Miolo, nossas: &[bool], lado: f64) -> Miolo {
    let l = m.larg;
    let mut marca = vec![0u32; m.buracos.len()];
    for i in 0..m.buracos.len() {
        if !m.buracos[i] || marca[i] != 0 {
            continue;
        }
        let feitos = inundar(&m.buracos, &mut marca, 1, i, l);
        if feitos.iter().any(|&j| nossas[j]) {
            continue;
        }
        let (mut x1, mut y1, mut x2, mut y2) = (usize::MAX, usize::MAX, 0, 0);
        for &j in &feitos {
            let (x, y) = (j % l, j / l);
            (x1, x2, y1, y2) = (x1.min(x), x2.max(x), y1.min(y), y2.max(y));
        }
        if ((x2 - x1).max(y2 - y1) + 1) as f64 >= lado {
            for j in feitos {
                m.buracos[j] = false;
                m.fora[j] = true;
            }
        }
    }
    m
}

/// O que a busca do lugar sabe da fala, em pixels da região `[esq, topo)` de `larg × alt`.
struct Alvo {
    esq: i32,
    topo: i32,
    larg: usize,
    alt: usize,
    pag_l: i32,
    pag_a: i32,
    /// Linhas desta fala (texto original) e o retângulo delas, na página.
    texto: Caixa,
    lh: f64,
    /// Linhas das outras falas, na página, e os centros delas na região.
    linhas_outras: Vec<Caixa>,
    outras: Vec<(i32, i32)>,
}

impl Alvo {
    /// Este miolo não é o do balão: encosta na borda da região que não é a da página (vazou),
    /// contém o texto de outra fala ou não cobre as linhas.
    fn defeito(&self, m: &Miolo, dentro: &[bool]) -> bool {
        let (l, a) = (self.larg, self.alt);
        let mut encosta = 0usize;
        let lados = [
            self.topo > 0,
            self.topo + (a as i32) < self.pag_a,
            self.esq > 0,
            self.esq + (l as i32) < self.pag_l,
        ];
        for x in 0..l {
            encosta += usize::from(lados[0] && dentro[x])
                + usize::from(lados[1] && dentro[(a - 1) * l + x]);
        }
        for y in 0..a {
            encosta += usize::from(lados[2] && dentro[y * l])
                + usize::from(lados[3] && dentro[y * l + l - 1]);
        }
        if encosta as f64 > (l + a) as f64 * 2.0 * 0.005 {
            return true;
        }
        let dentro_de = |x: i32, y: i32| {
            x >= 0
                && y >= 0
                && (x as usize) < l
                && (y as usize) < a
                && !m.fora[y as usize * l + x as usize]
        };
        if self.outras.iter().any(|&(x, y)| dentro_de(x, y)) {
            return true;
        }
        let folga = self.lh * 0.6;
        let (esq, topo) = (f64::from(self.esq), f64::from(self.topo));
        let t = self.texto;
        esq + f64::from(m.x1) > t[0] + folga
            || esq + f64::from(m.x2) < t[2] - folga
            || topo + f64::from(m.y1) > t[1] + folga
            || topo + f64::from(m.y2) < t[3] - folga
    }
}

/// `pode` (o candidato a miolo, com as letras dentro) aberto com raios crescentes até sair o
/// miolo de um balão só (ver `abrir` e `Alvo::defeito`). O primeiro raio já tira as câmaras
/// presas por um gargalo; num balão inteiro ele devolve `pode` como estava.
fn podar(pode: &[bool], semente: &[bool], alvo: &Alvo) -> Option<Miolo> {
    let (l, a) = (alvo.larg, alvo.alt);
    let outra = mapa_caixas(&alvo.linhas_outras, 0.0, alvo.esq, alvo.topo, l, a);
    let pode = repartir(pode, semente, &outra, l);
    let pode = &pode[..];
    let d = distancia(pode, l, a, true);
    let folga_max = (0..l * a)
        .filter(|&i| semente[i])
        .map(|i| d[i])
        .max()
        .unwrap_or(0) as f64
        / 3.0;
    let mut r = (folga_max * 0.15).max(2.0);
    while r <= folga_max * 0.75 {
        let dentro = abrir(&d, l, semente, r)?;
        let m = miolo_de(&dentro, l, a)?;
        if !alvo.defeito(&m, &dentro) {
            return Some(m);
        }
        r *= 1.3;
    }
    None
}

/// Onde a tradução de um balão cabe. Confere o miolo já achado (`achado`, na região dele) e,
/// se ele vazou para fora do balão, corta-o nos gargalos; sem miolo (ou sem conserto), procura
/// o contorno na página já apagada, onde só sobra o balão. `None`: o lugar fica no retângulo.
pub fn livre_do_balao(
    tela: &Tela,
    item: &Item,
    todos: &[Item],
    achado: Option<(i32, i32, Miolo)>,
) -> Option<(i32, i32, Miolo)> {
    let linhas = &item.linhas;
    if linhas.is_empty() {
        return achado;
    }
    let mut alturas: Vec<f64> = linhas.iter().map(|l| l[3] - l[1]).collect();
    alturas.sort_by(f64::total_cmp);
    let lh = alturas[alturas.len() / 2];
    let texto = linhas.iter().fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        |t, l| {
            [
                t[0].min(l[0]),
                t[1].min(l[1]),
                t[2].max(l[2]),
                t[3].max(l[3]),
            ]
        },
    );
    let c = item.caixa;
    let uniao = [
        c[0].min(texto[0]),
        c[1].min(texto[1]),
        c[2].max(texto[2]),
        c[3].max(texto[3]),
    ];
    let vao = (uniao[2] - uniao[0]).max(uniao[3] - uniao[1]);
    // A mesma fala lida duas vezes (linhas por cima das nossas) não é outra fala; caixas de
    // falas vizinhas que só se encostam na quina são.
    let area = |c: &Caixa| (c[2] - c[0]) * (c[3] - c[1]);
    let cruza = |k: &Caixa| {
        linhas.iter().any(|m| {
            let w = k[2].min(m[2]) - k[0].max(m[0]);
            let h = k[3].min(m[3]) - k[1].max(m[1]);
            w > 0.0 && h > 0.0 && w * h >= 0.5 * area(k).min(area(m))
        })
    };
    let linhas_outras: Vec<Caixa> = todos
        .iter()
        .filter(|o| !(o.caixa == item.caixa && o.linhas == item.linhas))
        .filter(|o| !o.linhas.iter().any(cruza))
        .flat_map(|o| o.linhas.iter().copied())
        .collect();
    let (pw, ph) = (tela.largura as i32, tela.altura as i32);
    let alvo = |esq: i32, topo: i32, larg: usize, alt: usize| Alvo {
        esq,
        topo,
        larg,
        alt,
        pag_l: pw,
        pag_a: ph,
        texto,
        lh,
        outras: linhas_outras
            .iter()
            .map(|k| {
                let (x, y) = ((k[0] + k[2]) / 2.0, (k[1] + k[3]) / 2.0);
                ((x - f64::from(esq)) as i32, (y - f64::from(topo)) as i32)
            })
            .collect(),
        linhas_outras: linhas_outras.clone(),
    };
    let fecha = |(esq, topo, m): (i32, i32, Miolo)| {
        let nossas = mapa_caixas(linhas, lh * 0.25, esq, topo, m.larg, m.alt);
        (esq, topo, alheios_viram_parede(m, &nossas, lh * 0.5))
    };

    if let Some((esq, topo, m)) = &achado {
        let a = alvo(*esq, *topo, m.larg, m.alt);
        let pode: Vec<bool> = m.fora.iter().map(|&f| !f).collect();
        let semente = mapa_caixas(linhas, 0.0, *esq, *topo, m.larg, m.alt);
        if let Some(mut p) = podar(&pode, &semente, &a) {
            // A poda andou por cima das letras; dentro do que sobrou elas voltam a ser buracos.
            for (b, (&antes, &fora)) in p.buracos.iter_mut().zip(m.buracos.iter().zip(&p.fora)) {
                *b = antes && !fora;
            }
            return Some(fecha((*esq, *topo, p)));
        }
        if !a.defeito(m, &pode) {
            return achado.map(fecha);
        }
    }

    // Na página apagada: a região em volta, a cor do fundo junto ao texto e o contorno dela.
    let margem = 120f64.max(vao * 0.5);
    let esq = (uniao[0] - margem).floor().clamp(0.0, f64::from(pw - 1)) as i32;
    let topo = (uniao[1] - margem).floor().clamp(0.0, f64::from(ph - 1)) as i32;
    let dir = ((uniao[2] + margem).ceil() as i32).clamp(esq + 1, pw);
    let base = ((uniao[3] + margem).ceil() as i32).clamp(topo + 1, ph);
    let (larg, alt) = ((dir - esq) as usize, (base - topo) as usize);
    let reg = Regiao::ler(tela, esq, topo, larg, alt);
    let a = alvo(esq, topo, larg, alt);
    let semente = mapa_caixas(linhas, 0.0, esq, topo, larg, alt);
    let perto = mapa_caixas(linhas, 4f64.max(lh * 0.45), esq, topo, larg, alt);
    let achou = |r: &Regiao| {
        let fundo = dominante(r, |x, y| perto[y * larg + x]);
        if fundo.parte < 0.4 {
            return None;
        }
        let pode: Vec<bool> = (0..larg * alt)
            .map(|i| r.dist(i, &fundo.rgb) <= 60.0)
            .collect();
        podar(&pode, &semente, &a)
    };
    // Textura ou traços dentro do balão: borrados, viram a cor do fundo.
    let raio = (lh * 0.12 + 0.5).floor().max(2.0) as usize;
    let novo = achou(&reg).or_else(|| {
        achou(&Regiao {
            dados: desfoque(&reg.dados, larg, alt, 3, raio),
            ..reg.clone()
        })
    });
    match novo {
        Some(m) => Some(fecha((esq, topo, m))),
        None => achado.map(fecha),
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::desenho::Tela;

    /// Balão oval branco com contorno preto e uma "letra" dentro, sobre fundo cinza.
    fn oval() -> Regiao {
        let (l, a) = (200usize, 120usize);
        let mut rgb = Vec::new();
        for y in 0..a {
            for x in 0..l {
                let (dx, dy) = ((x as f64 - 100.0) / 80.0, (y as f64 - 60.0) / 45.0);
                let d = dx * dx + dy * dy;
                let letra = (90..110).contains(&x) && (50..70).contains(&y);
                let c = if letra {
                    [0, 0, 0]
                } else if d < 0.9 {
                    [255, 255, 255]
                } else if d < 1.0 {
                    [0, 0, 0]
                } else {
                    [128, 128, 128]
                };
                rgb.extend(c);
            }
        }
        Regiao::ler(
            &Tela {
                largura: l as u32,
                altura: a as u32,
                rgb,
            },
            0,
            0,
            l,
            a,
        )
    }

    #[test]
    fn acha_o_miolo_e_as_letras_como_buracos() {
        let r = oval();
        let mut semente = vec![false; r.larg * r.alt];
        for y in 50..70 {
            for x in 80..120 {
                semente[y * r.larg + x] = true;
            }
        }
        let m = interior_balao(&r, [255.0; 3], &semente, None).expect("miolo");
        assert!(m.x1 < 40 && m.x2 > 160 && m.y1 < 25 && m.y2 > 95, "{m:?}");
        assert!(m.buracos[60 * r.larg + 100], "a letra é um buraco");
        assert!(!m.buracos[60 * r.larg + 50]);
        assert!(m.fora[0]);
        let (x1, _, x2, _, livre) = livre_por_linha(&m, 10, 20);
        assert!(x1 >= 10 && x2 <= 210);
        let meio = livre[livre.len() / 2];
        let topo = livre[1];
        assert!(meio.1 - meio.0 > topo.1 - topo.0, "oval estreita no topo");
    }

    #[test]
    fn sem_contorno_fechado_nao_ha_miolo() {
        let (l, a) = (100usize, 80usize);
        let r = Regiao::ler(
            &Tela {
                largura: l as u32,
                altura: a as u32,
                rgb: vec![255; l * a * 3],
            },
            0,
            0,
            l,
            a,
        );
        let mut semente = vec![false; l * a];
        semente[40 * l + 50] = true;
        assert!(interior_balao(&r, [255.0; 3], &semente, None).is_none());
    }

    /// Página branca 400 × 300 com o contorno preto onde `contorno(x, y)`.
    fn pagina(contorno: impl Fn(f64, f64) -> bool) -> Tela {
        let (l, a) = (400usize, 300usize);
        let mut rgb = Vec::with_capacity(l * a * 3);
        for y in 0..a {
            for x in 0..l {
                let v = if contorno(x as f64, y as f64) { 0 } else { 255 };
                rgb.extend([v; 3]);
            }
        }
        Tela {
            largura: l as u32,
            altura: a as u32,
            rgb,
        }
    }

    fn fala(caixa: Caixa, linha: Caixa) -> Item {
        Item {
            caixa,
            texto: String::new(),
            origem: String::new(),
            tipo: super::super::Tipo::Balao,
            linhas: vec![linha],
            juntado: false,
        }
    }

    /// Valor de `q` (1 na borda) do oval de centro `(cx, cy)` e raios `(rx, ry)`.
    fn oval_q(x: f64, y: f64, (cx, cy, rx, ry): (f64, f64, f64, f64)) -> f64 {
        ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2)
    }

    /// Livre do balão na página (sem miolo achado antes) e um teste "está no miolo" em pixels
    /// da página. Antes confere que a inundação simples não acha o balão (o caso é de verdade).
    fn livre(tela: &Tela, it: &Item) -> impl Fn(i32, i32) -> bool + use<> {
        let (l, a) = (tela.largura as usize, tela.altura as usize);
        let semente = mapa_caixas(&it.linhas, 0.0, 0, 0, l, a);
        let r = Regiao::ler(tela, 0, 0, l, a);
        assert!(
            interior_balao(&r, [255.0; 3], &semente, None).is_none(),
            "não vaza"
        );
        let (esq, topo, m) =
            livre_do_balao(tela, it, std::slice::from_ref(it), None).expect("livre");
        move |x, y| {
            let (x, y) = (x - esq, y - topo);
            x >= 0
                && y >= 0
                && (x as usize) < m.larg
                && (y as usize) < m.alt
                && !m.fora[y as usize * m.larg + x as usize]
        }
    }

    #[test]
    fn vao_no_contorno_nao_deixa_o_livre_vazar() {
        let o = (200.0, 150.0, 120.0, 80.0);
        let tela = pagina(|x, y| {
            let q = oval_q(x, y, o);
            q > 0.88 && q < 1.0 && !(x < 120.0 && (y - 150.0).abs() < 7.0)
        });
        let dentro = livre(
            &tela,
            &fala([80.0, 70.0, 320.0, 230.0], [150.0, 135.0, 250.0, 165.0]),
        );
        assert!(dentro(200, 150) && dentro(300, 150) && dentro(200, 85));
        assert!(!dentro(40, 150), "vazou pelo vão");
        assert!(!dentro(10, 10) && !dentro(390, 290));
    }

    #[test]
    fn grito_com_pontas_e_uma_ponta_aberta() {
        let tela = pagina(|x, y| {
            let (dx, dy) = (x - 200.0, y - 150.0);
            let (rho, ang) = (dx.hypot(dy), dy.atan2(dx));
            let fase = (ang / std::f64::consts::TAU * 10.0).rem_euclid(1.0);
            let r = 85.0 + 40.0 * (1.0 - (2.0 * fase - 1.0).abs());
            // A ponta virada para a direita (fase 0,5 em ângulo 0,1π) fica aberta.
            let aberta = (ang - 0.1 * std::f64::consts::PI).abs() < 0.03 && rho > r - 30.0;
            rho > r - 5.0 && rho < r && !aberta
        });
        let dentro = livre(
            &tela,
            &fala([90.0, 40.0, 310.0, 260.0], [150.0, 135.0, 250.0, 165.0]),
        );
        assert!(dentro(200, 150) && dentro(270, 150) && dentro(200, 80));
        assert!(dentro(265, 240), "a ponta fechada fica no livre");
        assert!(
            !dentro(380, 150) && !dentro(10, 10),
            "vazou pela ponta aberta"
        );
    }

    #[test]
    fn rabicho_aberto_na_ponta_nao_vaza() {
        let o = (200.0, 120.0, 120.0, 80.0);
        let tela = pagina(|x, y| {
            let q = oval_q(x, y, o);
            let corpo = q > 0.88 && q < 1.0 && !(y > 180.0 && (x - 215.0).abs() < 12.0);
            // Rabicho: dois traços descendo do corpo até y = 275, sem fechar a ponta.
            let t = (y - 190.0) / 85.0;
            let lado = |x0: f64, x1: f64| (x - (x0 + (x1 - x0) * t)).abs() < 2.5;
            let rabicho = (0.0..=1.0).contains(&t) && (lado(205.0, 222.0) || lado(225.0, 238.0));
            corpo || rabicho
        });
        let dentro = livre(
            &tela,
            &fala([80.0, 40.0, 320.0, 200.0], [150.0, 105.0, 250.0, 135.0]),
        );
        assert!(dentro(200, 120) && dentro(300, 120) && dentro(200, 55));
        assert!(
            !dentro(230, 290) && !dentro(10, 290),
            "vazou pela ponta do rabicho"
        );
    }

    #[test]
    fn balao_cortado_pela_borda_da_pagina() {
        let o = (40.0, 150.0, 120.0, 80.0);
        let tela = pagina(|x, y| {
            let q = oval_q(x, y, o);
            q > 0.88 && q < 1.0
        });
        let dentro = livre(
            &tela,
            &fala([0.0, 70.0, 160.0, 230.0], [10.0, 135.0, 110.0, 165.0]),
        );
        assert!(dentro(2, 150) && dentro(100, 150) && dentro(40, 90));
        assert!(!dentro(300, 150) && !dentro(2, 20));
    }

    #[test]
    fn camara_atras_do_vao_fica_de_fora() {
        // Oval e um círculo fechado ao lado, ligados por um vão de 12 px nos dois contornos.
        let o = (200.0, 150.0, 120.0, 80.0);
        let tela = pagina(|x, y| {
            let q = oval_q(x, y, o);
            let rho = (x - 350.0).hypot(y - 150.0);
            let vao = (y - 150.0).abs() < 6.0 && (305.0..335.0).contains(&x);
            ((q > 0.88 && q < 1.0) || (rho > 31.0 && rho < 35.0)) && !vao
        });
        let it = fala([80.0, 70.0, 320.0, 230.0], [150.0, 135.0, 250.0, 165.0]);
        let r = Regiao::ler(&tela, 0, 0, 400, 300);
        let semente = mapa_caixas(&it.linhas, 0.0, 0, 0, 400, 300);
        let m = interior_balao(&r, [255.0; 3], &semente, None).expect("miolo");
        assert!(
            !m.fora[150 * 400 + 350],
            "a inundação simples entra na câmara"
        );
        let (_, _, p) =
            livre_do_balao(&tela, &it, std::slice::from_ref(&it), Some((0, 0, m))).expect("livre");
        assert!(p.fora[150 * 400 + 350], "a câmara fica de fora");
        assert!(!p.fora[150 * 400 + 200] && !p.fora[150 * 400 + 300] && !p.fora[85 * 400 + 200]);
    }

    #[test]
    fn letras_que_nao_sao_da_fala_viram_parede() {
        // Balão fechado com as nossas letras, um "WHA" que a detecção não viu e um pontinho.
        let o = (200.0, 150.0, 150.0, 100.0);
        let tela = pagina(|x, y| {
            let q = oval_q(x, y, o);
            let nossa = (130.0..190.0).contains(&x) && (142.0..158.0).contains(&y);
            let wha = (260.0..300.0).contains(&x) && (135.0..165.0).contains(&y);
            let ponto = (200.0..203.0).contains(&x) && (210.0..213.0).contains(&y);
            (q > 0.88 && q < 1.0) || nossa || wha || ponto
        });
        let it = fala([60.0, 60.0, 340.0, 240.0], [110.0, 135.0, 210.0, 165.0]);
        let r = Regiao::ler(&tela, 0, 0, 400, 300);
        let semente = mapa_caixas(&it.linhas, 0.0, 0, 0, 400, 300);
        let m = interior_balao(&r, [255.0; 3], &semente, None).expect("miolo");
        assert!(!m.fora[150 * 400 + 280], "a inundação cerca o WHA");
        let (esq, topo, p) =
            livre_do_balao(&tela, &it, std::slice::from_ref(&it), Some((0, 0, m))).expect("livre");
        let fora = |x: i32, y: i32| p.fora[(y - topo) as usize * p.larg + (x - esq) as usize];
        assert!(fora(280, 150), "o WHA vira parede");
        assert!(!fora(160, 150), "a nossa letra continua apagável");
        assert!(!fora(201, 211), "o pontinho não parte a linha");
        assert!(!fora(230, 150) && !fora(280, 100));
        let (_, y1, _, _, linhas) = livre_por_linha(&p, esq, topo);
        let (a, b) = linhas[(150 - y1) as usize];
        assert!(
            a < 130 && b <= 260,
            "a linha livre para antes do WHA: {a}..{b}"
        );
    }

    #[test]
    fn balao_duplo_reparte_entre_as_falas() {
        // Dois ovais fundidos num balão só, uma fala em cada lado. O texto do vizinho (direita)
        // já foi apagado, ou ainda está lá (uma palavra curta, que não racha o lado dele).
        // O pescoço é largo: só abrir não separa os dois lados.
        let (e, d) = ((140.0, 150.0, 90.0, 70.0), (240.0, 150.0, 90.0, 70.0));
        for palavra in [false, true] {
            let tela = pagina(|x, y| {
                let (qe, qd) = (oval_q(x, y, e), oval_q(x, y, d));
                let letra = palavra
                    && (145.0..155.0).contains(&y)
                    && (228.0..252.0).contains(&x)
                    && (x as i32 - 228) % 8 < 5;
                letra
                    || (qe > 0.88 && qe < 1.0 && qd >= 0.88)
                    || (qd > 0.88 && qd < 1.0 && qe >= 0.88)
            });
            let nossa = fala([90.0, 130.0, 190.0, 170.0], [100.0, 140.0, 180.0, 160.0]);
            // A caixa de uma linha do vizinho encosta na quina da nossa: ainda é outra fala.
            let mut vizinha = fala([175.0, 140.0, 260.0, 175.0], [225.0, 145.0, 255.0, 155.0]);
            vizinha.linhas.push([178.0, 158.0, 250.0, 172.0]);
            let r = Regiao::ler(&tela, 0, 0, 400, 300);
            let semente = mapa_caixas(&nossa.linhas, 0.0, 0, 0, 400, 300);
            let m = interior_balao(&r, [255.0; 3], &semente, None).expect("miolo");
            assert!(
                !m.fora[110 * 400 + 300],
                "a inundação simples pega os dois lados"
            );
            // A mesma fala lida de novo, com a linha por cima da nossa, não disputa o miolo.
            let dupla = fala([90.0, 130.0, 200.0, 180.0], [90.0, 140.0, 200.0, 175.0]);
            let todos = [nossa.clone(), vizinha, dupla];
            let (_, _, p) = livre_do_balao(&tela, &nossa, &todos, Some((0, 0, m))).expect("livre");
            let dentro = |x: usize, y: usize| !p.fora[y * 400 + x];
            assert!(
                dentro(140, 150) && dentro(70, 150) && dentro(140, 95),
                "{palavra}"
            );
            assert!(
                dentro(140, 200),
                "a leitura dupla tomou o lado de baixo ({palavra})"
            );
            let vizinho = [(240, 150), (270, 110), (300, 150), (240, 195)];
            assert!(
                vizinho.iter().all(|&(x, y)| !dentro(x, y)),
                "o lado do vizinho ({palavra})"
            );
        }
    }

    /// A caixa da fala é só a do texto, num balão bem maior: o miolo inteiro fica.
    #[test]
    fn miolo_certo_fica_como_estava() {
        let o = (200.0, 150.0, 120.0, 80.0);
        let tela = pagina(|x, y| {
            let q = oval_q(x, y, o);
            q > 0.88 && q < 1.0
        });
        let it = fala([170.0, 140.0, 230.0, 160.0], [170.0, 140.0, 230.0, 160.0]);
        let r = Regiao::ler(&tela, 0, 0, 400, 300);
        let semente = mapa_caixas(&it.linhas, 0.0, 0, 0, 400, 300);
        let m = interior_balao(&r, [255.0; 3], &semente, None).expect("miolo");
        let (_, _, volta) = livre_do_balao(
            &tela,
            &it,
            std::slice::from_ref(&it),
            Some((0, 0, m.clone())),
        )
        .expect("livre");
        assert_eq!(volta.fora, m.fora);
    }
}

/// Conferência do espaço livre com o desenho de verdade (`cargo test --release -p koma
/// desenho::miolo::ver -- --ignored --nocapture`): para cada fala, a página apagada com o
/// `livre` pintado de verde (sem miolo: o retângulo em magenta), as linhas em azul, e ao lado a
/// página final. `KOMA_LIVRE_MANIFESTO` (manifest.json com as páginas ao lado),
/// `KOMA_LIVRE_SAIDA`, `KOMA_LIVRE_PAGINAS` (opcional, `0001,0007`) e `KOMA_LIVRE_SEM_MODELOS`.
#[cfg(test)]
mod ver {
    use crate::desenho::apagar::apagar;
    use crate::desenho::letras::escrever;
    use crate::desenho::pagina::{Opcoes, decodificar, desenhar_com};
    use crate::desenho::sessoes::modelos_da_pagina;
    use crate::desenho::{Caixa, Item, Lugar, Modelos, Tela, Tipo};
    use std::path::{Path, PathBuf};

    fn recorte(t: &Tela, q: [i32; 4]) -> image::RgbImage {
        let mut img = image::RgbImage::new((q[2] - q[0]) as u32, (q[3] - q[1]) as u32);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let o = (((q[1] as u32 + y) * t.largura + q[0] as u32 + x) * 3) as usize;
            *p = image::Rgb([t.rgb[o], t.rgb[o + 1], t.rgb[o + 2]]);
        }
        img
    }

    fn pinta(img: &mut image::RgbImage, x: i32, y: i32, cor: [u8; 3], alfa: f32) {
        if x < 0 || y < 0 || x >= img.width() as i32 || y >= img.height() as i32 {
            return;
        }
        let p = img.get_pixel_mut(x as u32, y as u32);
        for k in 0..3 {
            p.0[k] = (f32::from(p.0[k]) * (1.0 - alfa) + f32::from(cor[k]) * alfa) as u8;
        }
    }

    fn moldura(img: &mut image::RgbImage, r: [i32; 4], cor: [u8; 3]) {
        for x in r[0]..r[2] {
            pinta(img, x, r[1], cor, 1.0);
            pinta(img, x, r[3] - 1, cor, 1.0);
        }
        for y in r[1]..r[3] {
            pinta(img, r[0], y, cor, 1.0);
            pinta(img, r[2] - 1, y, cor, 1.0);
        }
    }

    fn folha(apagada: &Tela, final_: &Tela, it: &Item, l: &Lugar) -> image::RgbImage {
        let (w, h) = (apagada.largura as i32, apagada.altura as i32);
        let [bx1, by1, bx2, by2] = it.caixa;
        let m = 24;
        let q = [
            ((bx1.min(l.original[0]) as i32).min(l.x1) - m).clamp(0, w - 1),
            ((by1.min(l.original[1]) as i32).min(l.y1) - m).clamp(0, h - 1),
            0,
            0,
        ];
        let q = [
            q[0],
            q[1],
            ((bx2.max(l.original[2]).ceil() as i32).max(l.x2) + m).clamp(q[0] + 1, w),
            ((by2.max(l.original[3]).ceil() as i32).max(l.y2) + m).clamp(q[1] + 1, h),
        ];
        let mut a = recorte(apagada, q);
        let d = |r: [i32; 4]| [r[0] - q[0], r[1] - q[1], r[2] - q[0], r[3] - q[1]];
        match &l.livre {
            Some(v) => {
                for (i, &(xa, xb)) in v.iter().enumerate() {
                    for x in xa..xb {
                        pinta(&mut a, x - q[0], l.y1 + i as i32 - q[1], [0, 200, 0], 0.35);
                    }
                }
            }
            None => moldura(&mut a, d([l.x1, l.y1, l.x2, l.y2]), [255, 0, 255]),
        }
        for k in &it.linhas {
            let r = k.map(|v| v.round() as i32);
            moldura(&mut a, d(r), [0, 90, 255]);
        }
        moldura(&mut a, d(it.caixa.map(|v| v.round() as i32)), [255, 160, 0]);
        let b = recorte(final_, q);
        let escala = if a.width() < 400 { 2 } else { 1 };
        let (cw, ch) = (a.width() * escala, a.height() * escala);
        let mut f = image::RgbImage::from_pixel(cw * 2 + 6, ch, image::Rgb([255, 0, 255]));
        for (n, im) in [&a, &b].into_iter().enumerate() {
            for y in 0..ch {
                for x in 0..cw {
                    f.put_pixel(
                        n as u32 * (cw + 6) + x,
                        y,
                        *im.get_pixel(x / escala, y / escala),
                    );
                }
            }
        }
        f
    }

    #[test]
    #[ignore = "conferência: precisa de KOMA_LIVRE_MANIFESTO e KOMA_LIVRE_SAIDA"]
    fn ver_livre() {
        let manifesto = PathBuf::from(std::env::var("KOMA_LIVRE_MANIFESTO").unwrap());
        let saida = PathBuf::from(std::env::var("KOMA_LIVRE_SAIDA").unwrap());
        let paginas: Option<Vec<String>> = std::env::var("KOMA_LIVRE_PAGINAS")
            .ok()
            .map(|s| s.split(',').map(str::to_string).collect());
        let sem_modelos = std::env::var("KOMA_LIVRE_SEM_MODELOS").is_ok();
        std::fs::create_dir_all(&saida).unwrap();
        let m: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&manifesto).unwrap()).unwrap();
        let pasta = manifesto.parent().unwrap_or(Path::new("."));
        for pg in m["pages"].as_array().unwrap() {
            let arquivo = pg["file"].as_str().unwrap();
            let nome = arquivo.split('.').next().unwrap();
            if paginas
                .as_ref()
                .is_some_and(|p| !p.iter().any(|x| x == nome))
            {
                continue;
            }
            let tela = decodificar(&std::fs::read(pasta.join(arquivo)).unwrap()).unwrap();
            let caixa = |c: &serde_json::Value| -> Caixa {
                let a = c.as_array().unwrap();
                [0, 1, 2, 3].map(|i| a[i].as_f64().unwrap())
            };
            let itens: Vec<Item> = pg["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| Item {
                    caixa: caixa(&v["box"]),
                    texto: v["text"].as_str().unwrap_or("").into(),
                    origem: v["source"].as_str().unwrap_or("").into(),
                    tipo: if v["kind"] == "text" {
                        Tipo::Texto
                    } else {
                        Tipo::Balao
                    },
                    linhas: v["lines"]
                        .as_array()
                        .map(|a| a.iter().map(caixa).collect())
                        .unwrap_or_default(),
                    juntado: v["joined"].as_bool().unwrap_or(false),
                })
                .collect();
            let original = tela.clone();
            let mut modelos = if sem_modelos {
                None
            } else {
                modelos_da_pagina(&original)
            };
            let mut lugares: Vec<(Item, Lugar)> = Vec::new();
            let opcoes = Opcoes {
                modelos: !sem_modelos,
                letras: true,
                guardar_apagada: true,
            };
            let d = desenhar_com(
                tela,
                &itens,
                &opcoes,
                &mut |t, i, todos| {
                    let mo: Option<&mut dyn Modelos> = match modelos.as_mut() {
                        Some(b) => Some(&mut **b),
                        None => None,
                    };
                    let (l, dg) = apagar(t, i, todos, mo);
                    lugares.push((i.clone(), l.clone()));
                    (l, dg)
                },
                &mut |t, r, l| escrever(t, r, l),
            );
            let apagada = d.apagada.unwrap();
            for (k, (it, l)) in lugares.iter().enumerate() {
                let n = d.desenhadas[k];
                println!(
                    "{nome} fala{n:02} livre {} lugar {:?} caixa {:?} tamanho {:.0} fora {:.2} linhas {:?}",
                    l.livre.is_some(),
                    [l.x1, l.y1, l.x2, l.y2],
                    it.caixa.map(|v| v as i32),
                    d.diagnosticos[k].size,
                    d.diagnosticos[k].overflow,
                    it.linhas
                        .iter()
                        .map(|c| c.map(|v| v as i32))
                        .collect::<Vec<_>>(),
                );
                folha(&apagada, &d.tela, it, l)
                    .save(saida.join(format!("{nome}-fala{n:02}.png")))
                    .unwrap();
            }
        }
    }
}
