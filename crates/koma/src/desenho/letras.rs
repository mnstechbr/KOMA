//! Peça L: quebra de linha, tamanho, centro, cores e desenho da tradução (D-017, D-019).
//!
//! Como funciona, em ordem:
//! 1. O espaço de escrita vira uma lista de trechos livres, um por linha de pixels (o miolo
//!    do balão, ou o retângulo).
//! 2. Procura-se o maior tamanho inteiro em que o texto cabe: para cada tamanho, número de
//!    linhas e centro candidato, mede-se a largura que cada linha do bloco tem no balão
//!    (a menor largura livre entre as linhas de pixels que a tinta da linha cobre, menos uma
//!    margem que cresce com o tamanho), quebra-se o texto nessas larguras e equilibram-se as
//!    linhas. Entre os encaixes do maior tamanho vale o mais perto do centro do balão e de
//!    forma parecida com a dele.
//! 3. O texto é desenhado num pixmap do `tiny-skia` (contorno e preenchimento com
//!    antialias) e a tinta que cair fora do espaço faz o tamanho cair um passo e tudo
//!    recomeçar.

use super::fonte::{Fonte, fonte};
use super::{Caixa, Lugar, Tela};
use ab_glyph::{OutlineCurve, Point};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};

/// O que foi desenhado, para o diagnóstico.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Escrita {
    /// Tamanho da letra em pixels (0 quando nada coube).
    pub tamanho: f64,
    pub linhas: usize,
    /// Fração da tinta que caiu fora do lugar (`overflow` do diagnóstico).
    pub fora: f64,
}

/// Menor tamanho que ainda se tenta, abaixo do piso, antes de desistir de caber.
const TAMANHO_MINIMO: f64 = 6.0;
/// O teto do tamanho é este tanto da altura da linha original. Com 1,05 a altura da letra em
/// caixa alta fica igual à da letra original, que é o que combina com a página; o atual limita
/// em 0,85 e deixa o texto miúdo mesmo com balão sobrando. Palavra curta em balão grande
/// não passa disto, então não vira palavra gigante.
const TETO_RELATIVO: f64 = 1.05;
/// Espaçamento entre linhas (distância entre linhas de base) em frações do tamanho:
/// justo para caixa alta, que não tem descendentes, e folgado para texto misto.
const ENTRELINHA_ALTA: f64 = 1.10;
const ENTRELINHA_MISTA: f64 = 1.20;
/// Largura do contorno em frações do tamanho (o atual usa 0,18).
const CONTORNO: f64 = 0.18;
/// Em fala solta sobre arte o teto é um pouco menor: texto que passa muito do tamanho do
/// original cobre arte demais (efeitos sonoros como "DIM" chegavam a 1,4 vez o original).
const TETO_SOLTA: f64 = 0.95;
/// Fala solta: o texto procura primeiro caber na pegada do original crescida em 5% (mais
/// 0,05 da altura da linha), como o atual faz com a largura do original. Só se a letra ficar
/// menor que `max(1,6 × piso, 0,3 × altura da linha)` é que o retângulo todo entra, e vale se
/// render pelo menos 30% mais de letra. A altura da linha de texto inclinado é inflada, por
/// isso a exigência em função dela é pequena.
const CRESCIMENTO_PEGADA: f64 = 1.05;
const CONFORTO_PEGADA: f64 = 0.3;
/// Margem entre a tinta e o contorno do balão, em frações do tamanho.
const MARGEM_MIOLO: f64 = 0.4;
/// O bloco fica centrado na vertical: o centro dele pode se afastar do centro do miolo no
/// máximo esta fração da altura do miolo (o tamanho cai até caber centrado). Só sem nenhum
/// encaixe centrado é que vale qualquer altura.
const DESVIO_VERTICAL: f64 = 0.06;
/// Tinta mais fraca que isto (10% de opacidade) não conta para "fora do lugar".
const ALFA_TINTA: u8 = 26;

// ---------------------------------------------------------------------------------------
// Espaço
// ---------------------------------------------------------------------------------------

/// O espaço de escrita: para cada linha de pixels a partir de `y1`, o trecho livre `[a, b)`.
struct Espaco {
    y1: i32,
    corridas: Vec<(i32, i32)>,
    retangulo: bool,
}

impl Espaco {
    fn corrida(&self, y: i32) -> (i32, i32) {
        usize::try_from(y - self.y1)
            .ok()
            .and_then(|i| self.corridas.get(i).copied())
            .unwrap_or((0, 0))
    }

    fn dentro(&self, x: i32, y: i32) -> bool {
        let (a, b) = self.corrida(y);
        x >= a && x < b
    }

    /// Maior trecho livre e quantidade de linhas com espaço.
    fn medidas(&self) -> (i32, usize) {
        let larg = self.corridas.iter().map(|&(a, b)| b - a).max().unwrap_or(0);
        let n = self.corridas.iter().filter(|&&(a, b)| b > a).count();
        (larg, n)
    }

    /// Soma das larguras livres (a "área" do espaço).
    fn area(&self) -> f64 {
        self.corridas
            .iter()
            .map(|&(a, b)| f64::from((b - a).max(0)))
            .sum()
    }

    /// Centro de massa do espaço livre.
    fn centroide(&self) -> Option<(f64, f64)> {
        let (mut sx, mut sy, mut n) = (0.0, 0.0, 0.0);
        for (i, &(a, b)) in self.corridas.iter().enumerate() {
            if b > a {
                let w = f64::from(b - a);
                sx += w * f64::from(a + b) / 2.0;
                sy += w * (f64::from(self.y1) + i as f64 + 0.5);
                n += w;
            }
        }
        (n > 0.0).then(|| (sx / n, sy / n))
    }

    /// Proporção largura/altura da caixa do espaço livre.
    fn proporcao(&self) -> f64 {
        let (larg, n) = self.medidas();
        if n == 0 {
            1.0
        } else {
            f64::from(larg) / n as f64
        }
    }
}

fn montar_espaco(tela: &Tela, lugar: &Lugar) -> Espaco {
    let (w, h) = (tela.largura as i32, tela.altura as i32);
    // O atual mantém o texto a 4 px das bordas da página.
    let (lo, hi) = if w > 8 { (4, w - 4) } else { (0, w) };
    let mut esp = Espaco {
        y1: lugar.y1,
        corridas: Vec::new(),
        retangulo: lugar.livre.is_none(),
    };
    for i in 0..(lugar.y2 - lugar.y1).max(0) {
        let y = lugar.y1 + i;
        // Fala dividida pode sair da página na vertical de propósito.
        let fora_da_pagina = !lugar.juntado && (y < 0 || y >= h);
        let (a, b) = match &lugar.livre {
            Some(v) => v.get(i as usize).copied().unwrap_or((0, 0)),
            None => (lugar.x1, lugar.x2),
        };
        let (a, b) = (a.max(lo), b.min(hi));
        esp.corridas.push(if fora_da_pagina || b <= a {
            (0, 0)
        } else {
            (a, b)
        });
    }
    if esp.medidas().1 == 0 {
        // Sem espaço utilizável: usa o retângulo do texto original, com folga.
        let [x1, y1, x2, y2] = lugar.original;
        let folga = lugar.altura_linha.max(8.0) * 0.5;
        esp.y1 = (y1 - folga).floor() as i32;
        let a = ((x1 - folga).floor() as i32).max(lo);
        let b = ((x2 + folga).ceil() as i32).min(hi).max(a);
        let n = ((y2 + folga).ceil() as i32 - esp.y1).max(1);
        esp.corridas = vec![(a, b); n as usize];
        esp.retangulo = true;
    }
    esp
}

// ---------------------------------------------------------------------------------------
// Texto e quebra de linha
// ---------------------------------------------------------------------------------------

struct Texto {
    palavras: Vec<String>,
    /// Largura de cada palavra e do espaço, em frações do tamanho.
    larguras: Vec<f64>,
    espaco: f64,
    /// Maior palavra, em frações do tamanho.
    maior_palavra: f64,
    /// Quanto a tinta sobe e desce da linha de base, em frações do tamanho.
    sobe: f64,
    desce: f64,
    entrelinha: f64,
}

impl Texto {
    fn novo(f: &Fonte, rotulo: &str) -> Option<Texto> {
        // Uma tradução absurda (vinda da rede) não pode pedir uma tela de centenas de MB.
        let rotulo: String = rotulo.chars().take(2000).collect();
        let limpo = f.limpar(&rotulo);
        if limpo.is_empty() {
            return None;
        }
        let palavras = juntar_pontuacao(&limpo);
        let larguras: Vec<f64> = palavras.iter().map(|p| f.largura(p, 1.0)).collect();
        // Palavra composta ("ADMINISTRADOR-CHEFE") pode quebrar no próprio hífen: conta o
        // maior pedaço.
        let maior_palavra = palavras
            .iter()
            .flat_map(|p| p.split_inclusive('-'))
            .map(|p| f.largura(p, 1.0))
            .fold(0.0, f64::max);
        let (mut sobe, mut desce) = (0.0f32, 0.0f32);
        for c in limpo.chars() {
            let t = f.tinta(c);
            sobe = sobe.max(t.topo);
            desce = desce.max(-t.baixo);
        }
        let mista = limpo.chars().any(|c| c.is_lowercase());
        Some(Texto {
            palavras,
            larguras,
            espaco: f.largura(" ", 1.0),
            maior_palavra,
            sobe: f64::from(sobe),
            desce: f64::from(desce),
            entrelinha: if mista {
                ENTRELINHA_MISTA
            } else {
                ENTRELINHA_ALTA
            },
        })
    }
}

/// Separa em palavras, mas pontuação solta não fica sozinha numa linha: "!" e parentes
/// colam na palavra de antes (sem espaço), travessões e semelhantes colam com espaço.
fn juntar_pontuacao(limpo: &str) -> Vec<String> {
    let mut palavras: Vec<String> = Vec::new();
    for token in limpo.split(' ') {
        match palavras.last_mut() {
            Some(anterior) if !token.chars().any(char::is_alphanumeric) => {
                if token.chars().all(|c| "!?.,…:;)]}»”’'\"".contains(c)) {
                    anterior.push_str(token);
                } else {
                    anterior.push(' ');
                    anterior.push_str(token);
                }
            }
            _ => palavras.push(token.to_string()),
        }
    }
    palavras
}

fn vogal(c: char) -> bool {
    "aeiouáàâãéêíóôõúüAEIOUÁÀÂÃÉÊÍÓÔÕÚÜ".contains(c)
}

/// Pares de consoantes que começam sílaba em português (não se separam).
fn inicio_de_silaba(a: char, b: char) -> bool {
    let par: String = [a, b].iter().collect::<String>().to_lowercase();
    matches!(
        par.as_str(),
        "br" | "cr"
            | "dr"
            | "fr"
            | "gr"
            | "pr"
            | "tr"
            | "vr"
            | "bl"
            | "cl"
            | "fl"
            | "gl"
            | "pl"
            | "lh"
            | "nh"
            | "ch"
            | "qu"
            | "gu"
    )
}

/// Nota de um corte antes da posição `k` de `cs`: 2 quando respeita a sílaba (vogal|consoante
/// vogal, ou vogal consoante|consoante vogal), 1 entre vogais, 0 nos demais casos.
fn nota_do_corte(cs: &[char], k: usize) -> u8 {
    let (a, b) = (cs[k - 1], cs[k]);
    if inicio_de_silaba(a, b) {
        return 0;
    }
    // "lh", "nh" e "ch" valem uma consoante só.
    let digrafo = cs.get(k + 1).is_some_and(|&h| h.eq_ignore_ascii_case(&'h'))
        && matches!(b.to_ascii_lowercase(), 'l' | 'n' | 'c');
    let depois_vogal = cs
        .get(k + 1 + usize::from(digrafo))
        .is_some_and(|&c| vogal(c));
    match (vogal(a), vogal(b)) {
        (true, false) if depois_vogal => 2,
        (false, false) if depois_vogal && k >= 2 && vogal(cs[k - 2]) => 2,
        (true, true) => 1,
        _ => 0,
    }
}

/// Onde cortar `palavra` com hífen para que o pedaço caiba em `limite`: nunca menos de 3
/// letras de cada lado (sem "TE" ou "TA-" sozinho numa linha) e só na fronteira de sílaba (o corte mais à direita que cabe); sem
/// fronteira que caiba, não corta. Devolve o pedaço (com hífen) e o resto.
fn cortar(f: &Fonte, palavra: &str, s: f64, limite: f64) -> Option<(String, String)> {
    let cs: Vec<char> = palavra.chars().collect();
    let letras = |r: &[char]| r.iter().filter(|c| c.is_alphabetic()).count();
    let cabe = |k: usize| {
        let mut p: String = cs[..k].iter().collect();
        p.push('-');
        f.largura(&p, s) <= limite
    };
    let k = (2..cs.len().saturating_sub(1)).rfind(|&k| {
        cs[k - 1].is_alphabetic()
            && cs[k].is_alphabetic()
            && letras(&cs[..k]) >= 3
            && letras(&cs[k..]) >= 3
            && nota_do_corte(&cs, k) == 2
            && cabe(k)
    })?;
    let mut p: String = cs[..k].iter().collect();
    p.push('-');
    Some((p, cs[k..].iter().collect()))
}

/// Quebra `palavra` no hífen que ela já tem (o mais à direita cujo pedaço cabe em `limite`),
/// com ao menos 2 letras de cada lado. Devolve o pedaço (terminado no hífen) e o resto.
fn cortar_no_hifen(f: &Fonte, palavra: &str, s: f64, limite: f64) -> Option<(String, String)> {
    let letras = |r: &str| r.chars().filter(|c| c.is_alphabetic()).count();
    palavra
        .match_indices('-')
        .map(|(i, _)| palavra.split_at(i + 1))
        .rfind(|(a, b)| letras(a) >= 2 && letras(b) >= 2 && f.largura(a, s) <= limite)
        .map(|(a, b)| (a.to_string(), b.to_string()))
}

/// Quebra gulosa nas larguras `lim` (uma por linha, `cap` limita todas). Devolve as linhas
/// e se alguma palavra foi cortada com hífen; `None` quando não cabe em `lim.len()` linhas.
fn quebrar(
    f: &Fonte,
    t: &Texto,
    s: f64,
    lim: &[f64],
    cap: f64,
    hifen: bool,
) -> Option<(Vec<String>, bool)> {
    let espaco = f.largura(" ", s);
    let mut linhas: Vec<String> = Vec::new();
    let mut atual = String::new();
    let mut larg = 0.0;
    let mut cortou = false;
    for palavra in &t.palavras {
        let mut resto = palavra.clone();
        let mut cortes_feitos = 0;
        loop {
            let j = linhas.len();
            let limite = lim.get(j)?.min(cap);
            let w = f.largura(&resto, s);
            if atual.is_empty() {
                if w <= limite {
                    atual = resto;
                    larg = w;
                    break;
                }
                // Palavra composta quebra primeiro no hífen que já tem, sem hífen novo.
                if let Some((peca, sobra)) = cortar_no_hifen(f, &resto, s, limite) {
                    linhas.push(peca);
                    cortou = true;
                    resto = sobra;
                    continue;
                }
                // Só se corta palavra comprida, e quanto mais comprida, mais cortes aguenta.
                let letras = palavra.chars().filter(|c| c.is_alphabetic()).count();
                let cortes_max = match letras {
                    0..=7 => 0,
                    8..=11 => 1,
                    12..=17 => 2,
                    _ => 3,
                };
                if !hifen || cortes_feitos >= cortes_max {
                    return None;
                }
                cortes_feitos += 1;
                let (peca, sobra) = cortar(f, &resto, s, limite)?;
                linhas.push(peca);
                cortou = true;
                resto = sobra;
            } else if larg + espaco + w <= limite {
                atual.push(' ');
                atual.push_str(&resto);
                larg += espaco + w;
                break;
            } else {
                linhas.push(std::mem::take(&mut atual));
            }
        }
    }
    if !atual.is_empty() {
        linhas.push(atual);
    }
    (linhas.len() <= lim.len()).then_some((linhas, cortou))
}

/// Penalidade de uma palavra curta (até 3 letras) sozinha numa linha: "Eu", "bem.", "ME".
const PALAVRA_SOZINHA: f64 = 0.25;

/// Quebra em `lim.len()` linhas que segue a forma do balão, como faz um letrista: entre todas
/// as quebras que cabem, a que deixa cada linha ocupando a mesma fração da sua largura livre
/// (o bloco toma a forma do miolo, sem linha de parede a parede ao lado de uma quase vazia), e
/// palavra curta sozinha numa linha só quando não há outro jeito. `None` quando não cabe.
fn moldar(t: &Texto, s: f64, lim: &[f64]) -> Option<Vec<String>> {
    let (k, n) = (t.palavras.len(), lim.len());
    if n == 0 || n > k {
        return None;
    }
    let mut soma = vec![0.0; k + 1];
    for (i, w) in t.larguras.iter().enumerate() {
        soma[i + 1] = soma[i] + w;
    }
    // Largura das palavras `i..j` numa linha.
    let largura = |i: usize, j: usize| (soma[j] - soma[i] + (j - i - 1) as f64 * t.espaco) * s;
    let alvo = (soma[k] + (k - n) as f64 * t.espaco) * s / lim.iter().sum::<f64>();
    let curta = |i: usize, j: usize| {
        n >= 2
            && j == i + 1
            && t.palavras[i]
                .chars()
                .filter(|c| c.is_alphanumeric())
                .count()
                <= 3
    };
    // custo[j][i]: o melhor com as primeiras `i` palavras nas primeiras `j` linhas.
    let mut custo = vec![vec![f64::INFINITY; k + 1]; n + 1];
    let mut de = vec![vec![0usize; k + 1]; n + 1];
    custo[0][0] = 0.0;
    for j in 1..=n {
        for i in j..=k - (n - j) {
            // Do começo mais tardio ao mais cedo: a linha só alarga, e parar quando não cabe.
            for a in (j - 1..i).rev() {
                let w = largura(a, i);
                if w > lim[j - 1] {
                    break;
                }
                let c0 = custo[j - 1][a];
                if !c0.is_finite() {
                    continue;
                }
                let c = c0
                    + (w / lim[j - 1] - alvo).powi(2)
                    + if curta(a, i) { PALAVRA_SOZINHA } else { 0.0 };
                if c < custo[j][i] {
                    custo[j][i] = c;
                    de[j][i] = a;
                }
            }
        }
    }
    if !custo[n][k].is_finite() {
        return None;
    }
    let mut linhas = vec![String::new(); n];
    let mut i = k;
    for j in (1..=n).rev() {
        let a = de[j][i];
        linhas[j - 1] = t.palavras[a..i].join(" ");
        i = a;
    }
    Some(linhas)
}

// ---------------------------------------------------------------------------------------
// Procura do tamanho e do centro
// ---------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Plano {
    tamanho: f64,
    linhas: Vec<String>,
    /// Centro das linhas e linha de base da primeira.
    cx: f64,
    b0: f64,
    passo: f64,
    nota: f64,
}

struct Ctx<'a> {
    f: &'a Fonte,
    esp: &'a Espaco,
    t: &'a Texto,
    pintura: Pintura,
    /// Centro preferido do bloco.
    pref: (f64, f64),
    proporcao_livre: f64,
    /// Quantas linhas o texto original tinha (preferência fraca por manter a forma).
    linhas_originais: f64,
    /// Fator de margem (cresce quando o desenho conferido acusou tinta fora).
    folga: f64,
    cys: Vec<f64>,
}

impl Ctx<'_> {
    /// Margem entre a tinta e a borda, em pixels, que cresce com o tamanho. No miolo do balão
    /// é a folga de um letrista (40% da letra, no mínimo 4 px) em cima, embaixo e dos lados de
    /// cada linha; no retângulo (sem contorno de balão para respirar) fica a margem curta.
    fn margem(&self, s: f64) -> f64 {
        let c = self.pintura.traco(s) / 2.0;
        let folga = if self.esp.retangulo {
            0.10 * s + 2.0
        } else {
            (MARGEM_MIOLO * s).max(4.0)
        };
        (c + folga) * self.folga
    }

    /// Menor distância livre de `cx` até a borda nas linhas de pixels `topo..=base`
    /// (dobrada, menos as margens); 0 quando alguma linha não contém `cx`.
    fn largura_livre(&self, cx: f64, topo: f64, base: f64, margem: f64) -> f64 {
        let mut meio = f64::INFINITY;
        for y in (topo.floor() as i32)..=(base.ceil() as i32) {
            let (a, b) = self.esp.corrida(y);
            meio = meio.min((cx - f64::from(a)).min(f64::from(b) - cx));
            if meio <= margem {
                return 0.0;
            }
        }
        2.0 * (meio - margem)
    }

    /// Posição da primeira linha de base de um bloco de `n` linhas com a tinta centrada em `cy`.
    fn primeira_base(&self, s: f64, n: usize, cy: f64) -> (f64, f64) {
        let passo = s * self.t.entrelinha;
        let b0 = cy - ((n - 1) as f64 * passo + (self.t.desce - self.t.sobe) * s) / 2.0;
        (b0, passo)
    }

    fn larguras_das_linhas(&self, s: f64, n: usize, cx: f64, cy: f64) -> Vec<f64> {
        let (b0, passo) = self.primeira_base(s, n, cy);
        let m = self.margem(s);
        (0..n)
            .map(|j| {
                let b = b0 + j as f64 * passo;
                self.largura_livre(cx, b - self.t.sobe * s - m, b + self.t.desce * s + m, m)
            })
            .collect()
    }

    /// Centro do trecho que todas as linhas de pixels do bloco têm em comum.
    fn centro_comum(&self, s: f64, n: usize, cy: f64) -> Option<f64> {
        let (b0, passo) = self.primeira_base(s, n, cy);
        let m = self.margem(s);
        let topo = (b0 - self.t.sobe * s - m).floor() as i32;
        let base = (b0 + (n - 1) as f64 * passo + self.t.desce * s + m).ceil() as i32;
        let (mut a, mut b) = (i32::MIN, i32::MAX);
        for y in topo..=base {
            let (ra, rb) = self.esp.corrida(y);
            a = a.max(ra);
            b = b.min(rb);
        }
        (b > a).then(|| f64::from(a + b) / 2.0)
    }

    /// O melhor encaixe do tamanho `s`, se houver.
    fn melhor_em(&self, s: f64, hifen: bool, max_linhas: usize) -> Option<Plano> {
        let f = self.f;
        let t = self.t;
        let (larg_max, linhas_livres) = self.esp.medidas();
        let margem = self.margem(s);
        let largura_util = f64::from(larg_max) - 2.0 * margem;
        if !hifen && t.maior_palavra * s > largura_util {
            return None;
        }
        let passo = s * t.entrelinha;
        // A tinta do texto não pode ser maior que a área livre.
        let total_em: f64 = t.palavras.iter().map(|p| f.largura(p, 1.0)).sum::<f64>()
            + 0.26 * (t.palavras.len() - 1) as f64;
        if total_em * s * passo * 0.7 > self.esp.area() {
            return None;
        }
        let n_max = (t.palavras.len() + if hifen { 4 } else { 0 })
            .min(max_linhas)
            .min(24)
            .min((linhas_livres as f64 / (passo * 0.8)).floor() as usize + 1)
            .max(1);
        let mut melhor: Option<Plano> = None;
        for n in 1..=n_max {
            for &cy in &self.cys {
                let mut cxs = vec![self.pref.0];
                if let Some(c) = self.centro_comum(s, n, cy)
                    && (c - self.pref.0).abs() > 0.5
                {
                    cxs.push(c);
                }
                for cx in cxs {
                    let lim = self.larguras_das_linhas(s, n, cx, cy);
                    if lim.iter().any(|&l| l <= 0.0) {
                        continue;
                    }
                    let Some((linhas, cortou)) = quebrar(f, t, s, &lim, f64::INFINITY, hifen)
                    else {
                        continue;
                    };
                    if linhas.len() != n {
                        continue;
                    }
                    let linhas = if cortou {
                        linhas
                    } else {
                        moldar(t, s, &lim).unwrap_or(linhas)
                    };
                    let larguras: Vec<f64> = linhas.iter().map(|l| f.largura(l, s)).collect();
                    if larguras.iter().zip(&lim).any(|(w, l)| *w > l + 1e-6) {
                        continue;
                    }
                    let (b0, _) = self.primeira_base(s, n, cy);
                    let largura_bloco = larguras.iter().copied().fold(0.0, f64::max);
                    let altura_bloco = (n - 1) as f64 * passo + (t.sobe + t.desce) * s;
                    let nota = (cx - self.pref.0).hypot(cy - self.pref.1) / s
                        + 0.1
                            * (largura_bloco / altura_bloco / self.proporcao_livre)
                                .ln()
                                .abs()
                        + 0.3 * (n as f64 - self.linhas_originais).abs();
                    if melhor.as_ref().is_none_or(|m| nota < m.nota) {
                        melhor = Some(Plano {
                            tamanho: s,
                            linhas,
                            cx,
                            b0,
                            passo,
                            nota,
                        });
                    }
                }
            }
        }
        melhor
    }

    /// O maior tamanho inteiro que cabe, até `teto`. Do teto até `piso` só sem hífen. Se nada
    /// couber assim, vale o maior tamanho com hífen, a não ser que a letra sem hífen, mesmo
    /// menor, fique a menos de 20% dele ou já seja confortável (40% acima do piso): um hífen
    /// custa leitura e só compensa com ganho claro.
    fn procurar(&self, teto: f64, piso: f64, piso_minimo: f64) -> Option<Plano> {
        let maior = self.procurar_maior(teto, piso, piso_minimo)?;
        // Letra um pouco menor (até 15%) pode dar um bloco menos apertado no balão e mais
        // parecido com o original: vale quando ganha na nota de conforto.
        let mut plano = maior.clone();
        let mut nota = self.conforto(&maior, maior.tamanho);
        let mut t = maior.tamanho - 1.0;
        while t >= (maior.tamanho * 0.85).ceil() && t >= TAMANHO_MINIMO {
            if let Some(q) = self.melhor_em(t, false, usize::MAX) {
                let n = self.conforto(&q, maior.tamanho);
                if n > nota {
                    (plano, nota) = (q, n);
                }
            }
            t -= 1.0;
        }
        // Frase de uma linha só no original que coube em duas ou mais por pouco: se uma linha
        // só cabe com até 13% menos de letra, fica uma linha (a forma do original).
        if self.linhas_originais <= 1.0 && plano.linhas.len() >= 2 && plano.tamanho >= piso {
            let mut s = plano.tamanho - 1.0;
            while s >= (plano.tamanho * 0.87).ceil() {
                if let Some(p) = self.melhor_em(s, false, 1) {
                    return Some(p);
                }
                s -= 1.0;
            }
        }
        Some(plano)
    }

    /// Nota de conforto de um plano, 1 para o maior tamanho achado sem defeito: perde pontos
    /// por ser menor, por ter mais ou menos linhas que o original, por ocupar mais de 70% da
    /// altura livre ou 82% da largura do balão (bloco que encosta nas curvas), por linha de uma
    /// palavra só e por usar hífen.
    fn conforto(&self, p: &Plano, tamanho_ref: f64) -> f64 {
        let n = p.linhas.len() as f64;
        let altura = (n - 1.0) * p.passo + (self.t.sobe + self.t.desce) * p.tamanho;
        let (larg_max, linhas_livres) = self.esp.medidas();
        let ocupado = altura / linhas_livres.max(1) as f64;
        let largura = p
            .linhas
            .iter()
            .map(|l| self.f.largura(l, p.tamanho))
            .fold(0.0, f64::max);
        let ocupado_lado = largura / f64::from(larg_max.max(1));
        // Só hífen novo pesa: quebra no hífen de uma palavra composta é natural.
        let hifen = p.linhas.windows(2).any(|par| {
            let fim = par[0].rsplit(' ').next().unwrap_or("");
            let inicio = par[1].split(' ').next().unwrap_or("");
            fim.ends_with('-')
                && !self
                    .t
                    .palavras
                    .iter()
                    .any(|w| w.contains(&format!("{fim}{inicio}")))
        });
        // Linha curta num bloco de várias parece sobra: nas pontas ("Mas", "Eu sei") pesa
        // mais; no meio, só a palavra curta sozinha deixa o texto em escada ("ERA/MESMO/UM").
        let mut forma = 0.0;
        if p.linhas.len() >= 2 {
            let ultima = p.linhas.len() - 1;
            for (i, l) in p.linhas.iter().enumerate() {
                let ponta = i == 0 || i == ultima;
                let curta = self.f.largura(l, p.tamanho) < 0.45 * largura;
                if ponta && curta {
                    forma += if l.contains(' ') { 0.05 } else { 0.10 };
                } else if !ponta && curta && !l.contains(' ') {
                    forma += 0.05;
                }
            }
        }
        p.tamanho / tamanho_ref
            - 0.05 * (n - self.linhas_originais).abs()
            - 2.0 * (ocupado - 0.70).max(0.0)
            - 1.0 * (ocupado_lado - 0.82).max(0.0)
            - forma
            - if hifen { 0.08 } else { 0.0 }
    }

    fn procurar_maior(&self, teto: f64, piso: f64, piso_minimo: f64) -> Option<Plano> {
        let mut s = teto.floor();
        while s >= piso {
            if let Some(p) = self.melhor_em(s, false, usize::MAX) {
                return Some(p);
            }
            s -= 1.0;
        }
        // Nem no piso cabe sem hífen: o hífen vem antes de encolher, então o maior tamanho
        // com hífen é procurado desde o teto; sem hífen, só abaixo do piso.
        let mut com = None;
        let mut s = teto.floor();
        while s >= TAMANHO_MINIMO && com.is_none() {
            com = self.melhor_em(s, true, usize::MAX);
            s -= 1.0;
        }
        let mut sem = None;
        let mut s = teto.min(piso).floor();
        while s >= TAMANHO_MINIMO
            && sem.is_none()
            && com.as_ref().is_none_or(|c| s * 1.2 >= c.tamanho)
        {
            sem = self.melhor_em(s, false, usize::MAX);
            s -= 1.0;
        }
        match (sem, com) {
            (Some(a), Some(b))
                if a.tamanho >= 1.4 * piso_minimo || a.tamanho * 1.2 >= b.tamanho =>
            {
                Some(a)
            }
            (a, b) => b.or(a),
        }
    }

    /// Quando nem no tamanho mínimo cabe: escreve no mínimo, quebrando na largura do espaço.
    fn emergencia(&self) -> Plano {
        let s = TAMANHO_MINIMO;
        let (larg_max, _) = self.esp.medidas();
        let limite = (f64::from(larg_max) * 0.9).max(s * 3.0);
        let linhas = quebrar(self.f, self.t, s, &vec![limite; 200], f64::INFINITY, true)
            .map_or_else(|| vec![self.t.palavras.join(" ")], |(l, _)| l);
        let (b0, passo) = self.primeira_base(s, linhas.len(), self.pref.1);
        Plano {
            tamanho: s,
            linhas,
            cx: self.pref.0,
            b0,
            passo,
            nota: f64::INFINITY,
        }
    }
}

// ---------------------------------------------------------------------------------------
// Cores e contorno
// ---------------------------------------------------------------------------------------

fn luminancia(c: [u8; 3]) -> f64 {
    f64::from(c[0]) * 0.299 + f64::from(c[1]) * 0.587 + f64::from(c[2]) * 0.114
}

/// Como a letra é pintada.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pintura {
    cor: [u8; 3],
    /// Cor do contorno (`None`: sem contorno).
    contorno: Option<[u8; 3]>,
    /// Largura do contorno em frações do tamanho.
    largura: f64,
    /// Largura mínima do contorno em pixels: em letra pequena o 0,18 do tamanho some.
    minimo: f64,
}

impl Pintura {
    /// Largura do contorno em pixels para o tamanho `s` (0 sem contorno).
    fn traco(&self, s: f64) -> f64 {
        if self.contorno.is_some() {
            // Em letra miúda o mínimo em pixels engolia a letra: nunca passa de 0,3 do tamanho.
            (self.largura * s).max(self.minimo.min(0.3 * s))
        } else {
            0.0
        }
    }
}

/// Quanto o fundo varia na área do texto mais uma margem: desvio padrão da luminância na
/// `Tela` (já apagada), amostrando um pixel em cada dois.
fn agitacao(tela: &Tela, lugar: &Lugar, altura_linha: f64) -> f64 {
    let [ox1, oy1, ox2, oy2] = lugar.original;
    let (x1, y1, x2, y2) = if lugar.livre.is_some() {
        (ox1, oy1, ox2, oy2)
    } else {
        (
            f64::from(lugar.x1).min(ox1),
            f64::from(lugar.y1).min(oy1),
            f64::from(lugar.x2).max(ox2),
            f64::from(lugar.y2).max(oy2),
        )
    };
    let m = 0.5 * altura_linha;
    let (w, h) = (tela.largura as i32, tela.altura as i32);
    let (a, b) = (
        ((x1 - m) as i32).clamp(0, w),
        ((x2 + m).ceil() as i32).clamp(0, w),
    );
    let (c, d) = (
        ((y1 - m) as i32).clamp(0, h),
        ((y2 + m).ceil() as i32).clamp(0, h),
    );
    let (mut n, mut soma, mut soma2) = (0.0f64, 0.0f64, 0.0f64);
    for y in (c..d).step_by(2) {
        for x in (a..b).step_by(2) {
            let i = (y as usize * tela.largura as usize + x as usize) * 3;
            let l = luminancia([tela.rgb[i], tela.rgb[i + 1], tela.rgb[i + 2]]);
            n += 1.0;
            soma += l;
            soma2 += l * l;
        }
    }
    if n < 2.0 {
        return 0.0;
    }
    (soma2 / n - (soma / n).powi(2)).max(0.0).sqrt()
}

/// Luminância média da tela (já apagada) dentro do espaço de escrita, um pixel em cada dois:
/// o fundo em que a letra vai de fato ficar.
fn luz_do_espaco(tela: &Tela, esp: &Espaco) -> Option<f64> {
    let (w, h) = (tela.largura as i32, tela.altura as i32);
    let (mut n, mut soma) = (0.0, 0.0);
    for (i, &(a, b)) in esp.corridas.iter().enumerate().step_by(2) {
        let y = esp.y1 + i as i32;
        if y < 0 || y >= h {
            continue;
        }
        for x in (a.max(0)..b.min(w)).step_by(2) {
            let d = (y as usize * tela.largura as usize + x as usize) * 3;
            soma += luminancia([tela.rgb[d], tela.rgb[d + 1], tela.rgb[d + 2]]);
            n += 1.0;
        }
    }
    (n > 0.0).then(|| soma / n)
}

/// Cor do preenchimento e contorno, contra `fundo` (a luminância medida onde o texto fica; a
/// cor média do `Lugar` pega arte em volta e já deu letra quase branca em balão branco). A cor
/// da letra original fica quando difere do fundo em pelo menos 100 de luminância; senão branco em fundo escuro e `#111111` em fundo claro. O
/// contorno (só fora de fundo liso) é preto ou branco, o que contrasta com a letra. Fundo
/// agitado (`agitacao`, o desvio da luminância) engrossa o contorno: até 0,22 do tamanho e no
/// mínimo 3 px em letra pequena. Um halo suave foi testado e borrava a retícula do mangá.
fn pintura(lugar: &Lugar, agitacao: f64, fundo: f64) -> Pintura {
    let cor = match lugar.tinta {
        Some(t) if (luminancia(t) - fundo).abs() >= 100.0 => t,
        _ if fundo < 140.0 => [255, 255, 255],
        _ => [17, 17, 17],
    };
    if lugar.liso {
        return Pintura {
            cor,
            contorno: None,
            largura: 0.0,
            minimo: 0.0,
        };
    }
    let busca = ((agitacao - 25.0) / 30.0).clamp(0.0, 1.0);
    Pintura {
        cor,
        contorno: Some(if luminancia(cor) > 128.0 {
            [0, 0, 0]
        } else {
            [255, 255, 255]
        }),
        largura: CONTORNO + 0.04 * busca,
        minimo: 2.8 + 0.6 * busca,
    }
}

// ---------------------------------------------------------------------------------------
// Desenho
// ---------------------------------------------------------------------------------------

/// A tinta desenhada: um pixmap com origem `(ox, oy)` em pixels da página.
struct Tinta {
    pixmap: Pixmap,
    ox: i32,
    oy: i32,
}

fn desenhar(f: &Fonte, p: &Plano, est: Pintura) -> Option<Tinta> {
    let s = p.tamanho;
    let k = (s / f64::from(f.em())) as f32;
    let larguras: Vec<f64> = p.linhas.iter().map(|l| f.largura(l, s)).collect();
    let maior = larguras.iter().copied().fold(0.0, f64::max);
    let pad = (est.traco(s) / 2.0).ceil() + 3.0 + 0.3 * s;
    let ox = (p.cx - maior / 2.0 - pad).floor() as i32;
    let oy = (p.b0 - 1.1 * s - pad).floor() as i32;
    let largura = (maior + 2.0 * pad).ceil() as u32 + 1;
    let altura = ((p.linhas.len() - 1) as f64 * p.passo + 1.6 * s + 2.0 * pad).ceil() as u32 + 1;
    let mut pixmap = Pixmap::new(largura.max(1), altura.max(1))?;

    let mut pb = PathBuilder::new();
    for (j, linha) in p.linhas.iter().enumerate() {
        let base = (p.b0 + j as f64 * p.passo - f64::from(oy)) as f32;
        let mut pena = (p.cx - larguras[j] / 2.0 - f64::from(ox)) as f32;
        let mut anterior: Option<char> = None;
        for c in linha.chars() {
            if let Some(a) = anterior {
                pena += f.kerning(a, c) * s as f32;
            }
            anterior = Some(c);
            let pt = |q: Point| (pena + q.x * k, base - q.y * k);
            let mut fim: Option<Point> = None;
            for curva in f.contorno(c) {
                let inicio = match curva {
                    OutlineCurve::Line(a, _)
                    | OutlineCurve::Quad(a, _, _)
                    | OutlineCurve::Cubic(a, _, _, _) => a,
                };
                if fim != Some(inicio) {
                    if fim.is_some() {
                        pb.close();
                    }
                    let (x, y) = pt(inicio);
                    pb.move_to(x, y);
                }
                match curva {
                    OutlineCurve::Line(_, b) => {
                        let (x, y) = pt(b);
                        pb.line_to(x, y);
                        fim = Some(b);
                    }
                    OutlineCurve::Quad(_, b, c2) => {
                        let ((x1, y1), (x, y)) = (pt(b), pt(c2));
                        pb.quad_to(x1, y1, x, y);
                        fim = Some(c2);
                    }
                    OutlineCurve::Cubic(_, b, c2, d) => {
                        let ((x1, y1), (x2, y2), (x, y)) = (pt(b), pt(c2), pt(d));
                        pb.cubic_to(x1, y1, x2, y2, x, y);
                        fim = Some(d);
                    }
                }
            }
            if fim.is_some() {
                pb.close();
            }
            pena += f.avanco(c) * s as f32;
        }
    }
    let Some(caminho) = pb.finish() else {
        return Some(Tinta { pixmap, ox, oy });
    };
    let tinta = |c: [u8; 3], alfa: u8| {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(c[0], c[1], c[2], alfa));
        paint.anti_alias = true;
        paint
    };
    if let Some(c) = est.contorno {
        let traco = Stroke {
            width: est.traco(s) as f32,
            line_join: LineJoin::Round,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(
            &caminho,
            &tinta(c, 255),
            &traco,
            Transform::identity(),
            None,
        );
    }
    pixmap.fill_path(
        &caminho,
        &tinta(est.cor, 255),
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    Some(Tinta { pixmap, ox, oy })
}

/// Pixels com tinta e quantos deles caem fora do espaço.
fn contar_fora(t: &Tinta, esp: &Espaco) -> (usize, usize) {
    let (mut total, mut fora) = (0, 0);
    let w = t.pixmap.width() as usize;
    for (i, px) in t.pixmap.data().as_chunks::<4>().0.iter().enumerate() {
        if px[3] > ALFA_TINTA {
            total += 1;
            let (x, y) = (t.ox + (i % w) as i32, t.oy + (i / w) as i32);
            if !esp.dentro(x, y) {
                fora += 1;
            }
        }
    }
    (total, fora)
}

fn misturar_camada(tela: &mut Tela, camada: &Pixmap, ox: i32, oy: i32) {
    let w = camada.width() as usize;
    let (tw, th) = (tela.largura as i32, tela.altura as i32);
    for (i, px) in camada.data().as_chunks::<4>().0.iter().enumerate() {
        let a = u32::from(px[3]);
        if a == 0 {
            continue;
        }
        let (x, y) = (ox + (i % w) as i32, oy + (i / w) as i32);
        if x < 0 || y < 0 || x >= tw || y >= th {
            continue;
        }
        let d = (y as usize * tela.largura as usize + x as usize) * 3;
        for c in 0..3 {
            // O pixmap guarda a cor já multiplicada pela opacidade.
            let fundo = u32::from(tela.rgb[d + c]);
            tela.rgb[d + c] = ((fundo * (255 - a) + 127) / 255 + u32::from(px[c])).min(255) as u8;
        }
    }
}

fn misturar(tela: &mut Tela, t: &Tinta) {
    misturar_camada(tela, &t.pixmap, t.ox, t.oy);
}

// ---------------------------------------------------------------------------------------
// Entrada
// ---------------------------------------------------------------------------------------

/// O que `colocar` devolve: o plano, a tinta, quanta tinta há e quanta caiu fora.
struct Colocado {
    plano: Plano,
    tinta: Tinta,
    total: usize,
    fora: usize,
}

/// Dados do lugar que não mudam entre as tentativas.
struct Pedido<'a> {
    f: &'a Fonte,
    texto: &'a Texto,
    est: Pintura,
    pref: (f64, f64),
    juntado: bool,
    linhas_originais: f64,
    largura_pagina: f64,
    piso: f64,
    piso_sem_hifen: f64,
    teto: f64,
}

/// Procura o plano no espaço `esp` e desenha; tinta fora do espaço faz o tamanho cair um passo
/// e a margem crescer, até 8 vezes.
fn colocar(esp: &Espaco, ped: &Pedido) -> Option<Colocado> {
    let f = ped.f;
    let pref = ped.pref;
    let cys: Vec<f64> = if ped.juntado {
        vec![pref.1]
    } else {
        let passo = (esp.corridas.len() / 48).max(1) as f64;
        let mut v = vec![pref.1];
        let mut y = f64::from(esp.y1) + 0.5;
        let fim = f64::from(esp.y1) + esp.corridas.len() as f64;
        while y < fim {
            v.push(y);
            y += passo;
        }
        v.sort_by(|a, b| (a - pref.1).abs().total_cmp(&(b - pref.1).abs()));
        v
    };
    let tolerancia = (DESVIO_VERTICAL * esp.corridas.len() as f64).max(3.0);
    let centrados: Vec<f64> = if esp.retangulo {
        cys.clone()
    } else {
        cys.iter()
            .copied()
            .filter(|y| (y - pref.1).abs() <= tolerancia)
            .collect()
    };
    let mut ctx = Ctx {
        f,
        esp,
        t: ped.texto,
        pintura: ped.est,
        pref,
        proporcao_livre: esp.proporcao().max(0.1),
        linhas_originais: ped.linhas_originais,
        folga: 1.0,
        cys: centrados,
    };
    let mut teto = ped.teto;
    let mut resultado = None;
    for _ in 0..8 {
        let mut plano = match ctx.procurar(teto, ped.piso_sem_hifen, ped.piso) {
            Some(p) => p,
            None => {
                // Nem centrado no menor tamanho: vale qualquer altura do miolo.
                let centrados = std::mem::replace(&mut ctx.cys, cys.clone());
                let p = ctx.procurar(teto, ped.piso_sem_hifen, ped.piso);
                ctx.cys = centrados;
                p.unwrap_or_else(|| ctx.emergencia())
            }
        };
        if esp.retangulo {
            // O atual mantém o texto dentro da página na horizontal (§5.3).
            let maior = plano
                .linhas
                .iter()
                .map(|l| f.largura(l, plano.tamanho))
                .fold(0.0, f64::max);
            if maior < ped.largura_pagina - 8.0 {
                plano.cx = plano
                    .cx
                    .clamp(maior / 2.0 + 4.0, ped.largura_pagina - maior / 2.0 - 4.0);
            }
        }
        let tinta = desenhar(f, &plano, ped.est)?;
        let (total, fora) = contar_fora(&tinta, esp);
        let acabou = fora == 0 || plano.tamanho <= TAMANHO_MINIMO;
        let tamanho = plano.tamanho;
        resultado = Some(Colocado {
            plano,
            tinta,
            total,
            fora,
        });
        if acabou {
            break;
        }
        teto = tamanho - 1.0;
        ctx.folga *= 1.3;
    }
    resultado
}

/// O espaço restrito à pegada do texto original crescida (só para o retângulo).
fn espaco_da_pegada(esp: &Espaco, original: Caixa, altura_linha: f64) -> Option<Espaco> {
    let [x1, y1, x2, y2] = original;
    let (cx, cy) = ((x1 + x2) / 2.0, (y1 + y2) / 2.0);
    let hw = (x2 - x1) / 2.0 * CRESCIMENTO_PEGADA + 0.05 * altura_linha;
    let hh = (y2 - y1) / 2.0 * CRESCIMENTO_PEGADA + 0.05 * altura_linha;
    let (ty1, ty2) = ((cy - hh).floor() as i32, (cy + hh).ceil() as i32);
    let (tx1, tx2) = ((cx - hw).floor() as i32, (cx + hw).ceil() as i32);
    let corridas: Vec<(i32, i32)> = (0..esp.corridas.len())
        .map(|i| {
            let y = esp.y1 + i as i32;
            let (a, b) = esp.corridas[i];
            let (a, b) = (a.max(tx1), b.min(tx2));
            if y < ty1 || y >= ty2 || b <= a {
                (0, 0)
            } else {
                (a, b)
            }
        })
        .collect();
    let apertado = Espaco {
        y1: esp.y1,
        corridas,
        retangulo: true,
    };
    (apertado.medidas().1 > 0).then_some(apertado)
}

/// Escreve `rotulo` (já em maiúsculas quando for o caso) no lugar, por cima da tela.
pub fn escrever(tela: &mut Tela, rotulo: &str, lugar: &Lugar) -> Escrita {
    let f = fonte();
    let Some(texto) = Texto::novo(f, rotulo) else {
        return Escrita::default();
    };
    let esp = montar_espaco(tela, lugar);
    let fundo = luz_do_espaco(tela, &esp).unwrap_or_else(|| luminancia(lugar.fundo));
    let est = pintura(
        lugar,
        agitacao(tela, lugar, lugar.altura_linha.max(8.0)),
        fundo,
    );

    let [ox1, oy1, ox2, oy2] = lugar.original;
    let centro_original = ((ox1 + ox2) / 2.0, (oy1 + oy2) / 2.0);
    let (_, linhas_livres) = esp.medidas();
    let altura_linha = if lugar.altura_linha > 1.0 {
        lugar.altura_linha
    } else {
        (oy2 - oy1).max(linhas_livres as f64 / 4.0).max(12.0)
    };
    let largura_pagina = f64::from(tela.largura);
    let piso = (largura_pagina / 80.0).round().clamp(12.0, 20.0);
    let relativo = if esp.retangulo && lugar.livre.is_none() && !lugar.juntado {
        TETO_SOLTA
    } else {
        TETO_RELATIVO
    };
    let teto = (relativo * altura_linha).round().max(piso);
    // Hífen só quando nem no piso o texto cabe sem ele: uma palavra cortada lê pior que a
    // letra um pouco menor.
    let piso_sem_hifen = piso;

    // Centro preferido: sem miolo, o do texto original (§5.1). Com miolo, na vertical o centro
    // do miolo (o bloco fica centrado no balão) e na horizontal a média entre o centro do miolo
    // e o do texto original (o que o desenhista escolheu), se esse cair dentro.
    let pref = if esp.retangulo || lugar.juntado {
        centro_original
    } else {
        match esp.centroide() {
            Some((mx, my)) if esp.dentro(centro_original.0 as i32, centro_original.1 as i32) => {
                ((mx + centro_original.0) / 2.0, my)
            }
            Some(c) => c,
            None => centro_original,
        }
    };
    let ped = Pedido {
        f,
        texto: &texto,
        est,
        pref,
        juntado: lugar.juntado,
        // As caixas das linhas originais se sobrepõem: o passo entre elas é uns 65% da altura.
        linhas_originais: (((oy2 - oy1 - altura_linha) / (0.65 * altura_linha)).round() + 1.0)
            .max(1.0),
        largura_pagina,
        piso,
        piso_sem_hifen,
        teto,
    };

    // Fala solta: primeiro na pegada do original; o retângulo todo só se a letra ficar miúda.
    let mut escolhido = None;
    let mut espaco = &esp;
    let apertado = (relativo == TETO_SOLTA)
        .then(|| espaco_da_pegada(&esp, lugar.original, altura_linha))
        .flatten();
    if let Some(ap) = &apertado
        && let Some(c) = colocar(ap, &ped)
    {
        let confortavel = (CONFORTO_PEGADA * altura_linha).max(1.6 * piso).min(teto);
        if c.plano.tamanho >= confortavel && c.fora == 0 {
            escolhido = Some(c);
            espaco = ap;
        } else {
            // O retângulo todo tem de render bem mais letra para valer.
            match colocar(&esp, &ped) {
                Some(g) if g.plano.tamanho >= 1.3 * c.plano.tamanho && g.fora == 0 => {
                    escolhido = Some(g);
                }
                _ => {
                    escolhido = Some(c);
                    espaco = ap;
                }
            }
        }
    }
    let Some(c) = escolhido.or_else(|| colocar(espaco, &ped)) else {
        return Escrita::default();
    };
    misturar(tela, &c.tinta);
    Escrita {
        tamanho: c.plano.tamanho,
        linhas: c.plano.linhas.len(),
        fora: if c.total == 0 {
            0.0
        } else {
            c.fora as f64 / c.total as f64
        },
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use image::{Rgb, RgbImage};
    use std::path::PathBuf;

    // ------------------------------------------------------------------ casos sintéticos

    #[derive(Clone, Copy, PartialEq)]
    enum Estilo {
        Branco,
        Escuro,
        Textura,
        EscuroClaro,
        Retangulo,
    }

    struct Caso {
        nome: &'static str,
        w: u32,
        h: u32,
        texto: &'static str,
        estilo: Estilo,
        /// Altura da linha do texto "original" (define o teto do tamanho).
        lh: f64,
    }

    const BORDA: i32 = 3;
    const FOLGA: u32 = 14;

    /// Balão oval (ou caixa) desenhado com o tiny-skia, e o `Lugar` correspondente.
    fn montar(c: &Caso) -> (Tela, Lugar) {
        // Página de largura realista (o piso e o limite do hífen dependem dela).
        let (tw, th) = ((c.w + 2 * FOLGA).max(1000), c.h + 2 * FOLGA);
        let mut pm = Pixmap::new(tw, th).unwrap();
        // Fundo "arte": listras diagonais para ver onde a tinta vaza.
        for (i, px) in pm.pixels_mut().iter_mut().enumerate() {
            let (x, y) = ((i as u32 % tw) as i32, (i as u32 / tw) as i32);
            let t = ((x + y) / 9) % 2 == 0;
            let v = if t {
                [120u8, 150, 190]
            } else {
                [150, 130, 170]
            };
            *px = tiny_skia::PremultipliedColorU8::from_rgba(v[0], v[1], v[2], 255).unwrap();
        }
        let ret =
            tiny_skia::Rect::from_xywh(FOLGA as f32, FOLGA as f32, c.w as f32, c.h as f32).unwrap();
        let forma = if c.estilo == Estilo::Retangulo {
            PathBuilder::from_rect(ret)
        } else {
            PathBuilder::from_oval(ret).unwrap()
        };
        let (fundo, tinta_cor) = match c.estilo {
            Estilo::Branco | Estilo::Retangulo => ([255u8, 255, 255], [0u8, 0, 0]),
            Estilo::Escuro | Estilo::EscuroClaro => ([28, 30, 44], [235, 235, 235]),
            Estilo::Textura => ([226, 210, 176], [0, 0, 0]),
        };
        let mut paint = Paint::default();
        paint.set_color_rgba8(fundo[0], fundo[1], fundo[2], 255);
        paint.anti_alias = true;
        pm.fill_path(
            &forma,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        paint.set_color_rgba8(tinta_cor[0], tinta_cor[1], tinta_cor[2], 255);
        let traco = Stroke {
            width: BORDA as f32,
            ..Stroke::default()
        };
        pm.stroke_path(&forma, &paint, &traco, Transform::identity(), None);

        let mut rgb: Vec<u8> = pm
            .data()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        let (cx, cy) = (
            FOLGA as f64 + c.w as f64 / 2.0,
            FOLGA as f64 + c.h as f64 / 2.0,
        );
        let (rx, ry) = (
            c.w as f64 / 2.0 - BORDA as f64 - 1.0,
            c.h as f64 / 2.0 - BORDA as f64 - 1.0,
        );
        let (y1, y2) = (FOLGA as i32, (FOLGA + c.h) as i32);
        let livre: Vec<(i32, i32)> = (y1..y2)
            .map(|y| {
                let dy = (y as f64 + 0.5 - cy) / ry;
                if c.estilo == Estilo::Retangulo {
                    (FOLGA as i32 + BORDA + 1, (FOLGA + c.w) as i32 - BORDA - 1)
                } else if dy.abs() >= 1.0 {
                    (0, 0)
                } else {
                    let m = rx * (1.0 - dy * dy).sqrt();
                    ((cx - m).round() as i32, (cx + m).round() as i32)
                }
            })
            .collect();
        if c.estilo == Estilo::Textura {
            // Textura dentro do balão: listras finas e ruído, como uma tela de retícula.
            for (i, &(a, b)) in livre.iter().enumerate() {
                let y = y1 + i as i32;
                for x in a..b {
                    let h = ((x.wrapping_mul(73856093)) ^ (y.wrapping_mul(19349663))) as u32 % 40;
                    let listra = if (x + 2 * y) % 6 < 2 { 22 } else { 0 };
                    let d = (y as usize * tw as usize + x as usize) * 3;
                    for k in 0..3 {
                        rgb[d + k] = (i32::from(fundo[k]) - h as i32 - listra).clamp(0, 255) as u8;
                    }
                }
            }
        }
        let lugar = Lugar {
            x1: FOLGA as i32,
            y1,
            x2: (FOLGA + c.w) as i32,
            y2,
            livre: (c.estilo != Estilo::Retangulo).then_some(livre),
            original: [
                cx - c.w as f64 * 0.3,
                cy - c.h as f64 * 0.15,
                cx + c.w as f64 * 0.3,
                cy + c.h as f64 * 0.15,
            ],
            altura_linha: c.lh,
            fundo,
            tinta: (c.estilo == Estilo::EscuroClaro).then_some([200, 215, 255]),
            liso: !matches!(c.estilo, Estilo::Textura),
            juntado: false,
        };
        let lugar = if c.estilo == Estilo::Retangulo {
            Lugar {
                x1: lugar.x1 + BORDA + 3,
                x2: lugar.x2 - BORDA - 3,
                y1: lugar.y1 + BORDA + 3,
                y2: lugar.y2 - BORDA - 3,
                ..lugar
            }
        } else {
            lugar
        };
        (
            Tela {
                largura: tw,
                altura: th,
                rgb,
            },
            lugar,
        )
    }

    fn imagem(t: &Tela) -> RgbImage {
        RgbImage::from_raw(t.largura, t.altura, t.rgb.clone()).unwrap()
    }

    /// Só a parte do caso (sem a largura extra da página).
    fn recorte_caso(c: &Caso, t: &Tela) -> RgbImage {
        image::imageops::crop_imm(&imagem(t), 0, 0, c.w + 2 * FOLGA, c.h + 2 * FOLGA).to_image()
    }

    fn pasta() -> PathBuf {
        let p = PathBuf::from(std::env::var("HOME").unwrap()).join(".cache/koma-rust/f6/l");
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    /// Faixa branca de legenda, escrita com a própria `escrever` (caminho do retângulo).
    fn legenda(texto: &str, largura: u32) -> RgbImage {
        let h = 20u32;
        let mut t = Tela {
            largura,
            altura: h,
            rgb: vec![255; (largura * h * 3) as usize],
        };
        let lugar = Lugar {
            x1: 4,
            y1: 1,
            x2: largura as i32 - 4,
            y2: h as i32 - 1,
            livre: None,
            original: [4.0, 1.0, largura as f64 - 4.0, h as f64 - 1.0],
            altura_linha: 12.0,
            fundo: [255; 3],
            tinta: None,
            liso: true,
            juntado: false,
        };
        escrever(&mut t, texto, &lugar);
        imagem(&t)
    }

    fn colar(dest: &mut RgbImage, src: &RgbImage, x: u32, y: u32) {
        image::imageops::replace(dest, src, i64::from(x), i64::from(y));
    }

    /// Quanto da tela mudou fora do espaço livre (soma L1 > 60 conta).
    fn mexido_fora(antes: &Tela, depois: &Tela, lugar: &Lugar) -> usize {
        let esp = montar_espaco(antes, lugar);
        let mut n = 0;
        for y in 0..antes.altura as i32 {
            for x in 0..antes.largura as i32 {
                let d = (y as usize * antes.largura as usize + x as usize) * 3;
                let l1: i32 = (0..3)
                    .map(|k| (i32::from(antes.rgb[d + k]) - i32::from(depois.rgb[d + k])).abs())
                    .sum();
                if l1 > 60 && !esp.dentro(x, y) {
                    n += 1;
                }
            }
        }
        n
    }

    fn casos() -> Vec<Caso> {
        use Estilo::*;
        let c = |nome, w, h, texto, estilo, lh| Caso {
            nome,
            w,
            h,
            texto,
            estilo,
            lh,
        };
        vec![
            c(
                "oval media, frase longa",
                260,
                180,
                "NÃO ACREDITO NISSO! COMO ELE FEZ ISSO SEM NINGUÉM PERCEBER?",
                Branco,
                26.0,
            ),
            c(
                "alta e estreita",
                120,
                170,
                "VOCÊ TEM CERTEZA DISSO?",
                Branco,
                24.0,
            ),
            c(
                "larga e achatada",
                400,
                110,
                "EU JÁ DISSE QUE NÃO VOU VOLTAR PARA CASA HOJE.",
                Branco,
                28.0,
            ),
            c("balão grande, palavra curta", 380, 300, "OI!", Branco, 34.0),
            c(
                "balão grande, palavra curta 2",
                300,
                260,
                "SIM",
                Branco,
                20.0,
            ),
            c(
                "texto misto longo",
                300,
                240,
                "Não sei o que dizer, mas tenho certeza de que ele não vai gostar nada dessa notícia que chegou hoje cedo.",
                Branco,
                22.0,
            ),
            c(
                "acentos e pontuação",
                260,
                190,
                "ÇÃÕÉÍ — ASSIM… É? SIM?! AH!",
                Branco,
                26.0,
            ),
            c(
                "palavra de 20 letras",
                170,
                130,
                "EXTRAORDINARIAMENTE",
                Branco,
                26.0,
            ),
            c(
                "palavra enorme, balão pequeno",
                150,
                100,
                "INCONSTITUCIONALISSIMAMENTE DIFÍCIL",
                Branco,
                24.0,
            ),
            c(
                "fundo escuro, tinta clara",
                280,
                200,
                "ELE NÃO PODE ESCAPAR DESTA VEZ. ESTAMOS CERCADOS!",
                Escuro,
                28.0,
            ),
            c(
                "textura com contorno",
                280,
                200,
                "VOCÊS SÃO TODOS IGUAIS! NINGUÉM ME ESCUTA NUNCA!",
                Textura,
                28.0,
            ),
            c("minúsculo", 96, 62, "ESPERA AÍ!", Branco, 18.0),
            c(
                "estreito e alto",
                100,
                210,
                "ACORDA, SEU PREGUIÇOSO! JÁ É TARDE!",
                Branco,
                24.0,
            ),
            c(
                "escuro com tinta azulada",
                300,
                170,
                "O poder que dorme dentro de você é maior do que imagina.",
                EscuroClaro,
                24.0,
            ),
            c(
                "caixa de narração",
                380,
                96,
                "ENQUANTO ISSO, NA CASA DO ZÉ, A NOITE CAIA DEVAGAR...",
                Retangulo,
                24.0,
            ),
            c(
                "balão grande, frase média",
                400,
                320,
                "Eu nunca quis que as coisas terminassem assim, mas agora não há mais volta.",
                Branco,
                30.0,
            ),
        ]
    }

    #[test]
    fn nada_vaza_do_balao_nos_casos_sinteticos() {
        for c in casos() {
            let (antes, lugar) = montar(&c);
            let mut depois = antes.clone();
            let e = escrever(&mut depois, c.texto, &lugar);
            assert!(e.tamanho >= 10.0, "{}: tamanho {}", c.nome, e.tamanho);
            assert_eq!(e.fora, 0.0, "{}: tinta fora do balão", c.nome);
            assert_eq!(mexido_fora(&antes, &depois, &lugar), 0, "{}", c.nome);
            assert_ne!(antes, depois, "{}: nada foi desenhado", c.nome);
        }
    }

    #[test]
    fn bloco_centrado_na_vertical_e_longe_do_contorno() {
        // Teto alto: o tamanho fica preso ao espaço, e é aí que a margem conta.
        for c in casos().iter_mut().filter(|c| c.estilo == Estilo::Branco) {
            c.lh = 200.0;
            let (antes, lugar) = montar(c);
            let mut depois = antes.clone();
            let e = escrever(&mut depois, c.texto, &lugar);
            // Folga de letrista: toda a tinta fica no oval encolhido em 35% da letra (≥ 4 px)
            // além do traço do contorno.
            let folga = (0.35 * e.tamanho).max(4.0) + f64::from(BORDA);
            let (cx, cy) = (
                f64::from(FOLGA) + f64::from(c.w) / 2.0,
                f64::from(FOLGA) + f64::from(c.h) / 2.0,
            );
            let (a, b) = (f64::from(c.w) / 2.0 - folga, f64::from(c.h) / 2.0 - folga);
            let (mut y1, mut y2) = (i32::MAX, i32::MIN);
            for y in 0..antes.altura as i32 {
                for x in 0..antes.largura as i32 {
                    let d = (y as usize * antes.largura as usize + x as usize) * 3;
                    let l1: i32 = (0..3)
                        .map(|k| (i32::from(antes.rgb[d + k]) - i32::from(depois.rgb[d + k])).abs())
                        .sum();
                    if l1 > 60 {
                        let (u, v) = ((f64::from(x) + 0.5 - cx) / a, (f64::from(y) + 0.5 - cy) / b);
                        assert!(
                            u * u + v * v <= 1.0,
                            "{}: tinta em ({x},{y}) perto do contorno",
                            c.nome
                        );
                        (y1, y2) = (y1.min(y), y2.max(y));
                    }
                }
            }
            // O meio do bloco fica perto do meio do balão.
            let desvio = f64::from(y1 + y2) / 2.0 - cy;
            assert!(
                desvio.abs() <= 0.08 * f64::from(c.h) + 2.0,
                "{}: desvio {desvio}",
                c.nome
            );
        }
    }

    #[test]
    fn palavra_curta_em_balao_grande_nao_vira_gigante() {
        let c = &casos()[3];
        let (mut t, lugar) = montar(c);
        let e = escrever(&mut t, c.texto, &lugar);
        assert!(e.tamanho <= (TETO_RELATIVO * c.lh).round(), "{}", e.tamanho);
        assert_eq!(e.linhas, 1);
    }

    #[test]
    fn texto_vazio_nao_desenha() {
        let c = &casos()[0];
        let (antes, lugar) = montar(c);
        let mut depois = antes.clone();
        assert_eq!(escrever(&mut depois, "  \n ", &lugar), Escrita::default());
        assert_eq!(antes, depois);
    }

    #[test]
    fn hifen_deixa_tres_letras_de_cada_lado() {
        let f = fonte();
        for k in [10.0, 20.0, 60.0, 150.0] {
            let Some((a, b)) = cortar(f, "EXTRAORDINARIAMENTE", 20.0, k) else {
                continue;
            };
            assert!(a.ends_with('-'));
            assert!(
                a.trim_end_matches('-').chars().count() >= 3 && b.chars().count() >= 3,
                "{a} {b}"
            );
            assert_eq!(
                format!("{}{b}", a.trim_end_matches('-')),
                "EXTRAORDINARIAMENTE"
            );
        }
        // Corta na sílaba e não separa "NH".
        let (a, _) = cortar(f, "PASSARINHO", 20.0, f.largura("PASSARIN-", 20.0) + 0.1).unwrap();
        assert_eq!(a, "PASSARI-");
        let (a, b) = cortar(
            f,
            "IMPORTUNANDO?",
            20.0,
            f.largura("IMPORTUNA-", 20.0) + 0.1,
        )
        .unwrap();
        assert_eq!((a.as_str(), b.as_str()), ("IMPORTU-", "NANDO?"));
        // Nunca fora da sílaba ("exter-name-nte"): sem fronteira que caiba, não corta.
        // Nem com sobra de 2 letras ("NAMEN-TE", "NA-MENTE"): uma linha só com "TE" é órfã.
        for limite in ["NAMEN-", "NAME-", "NAM-"] {
            assert!(cortar(f, "NAMENTE", 20.0, f.largura(limite, 20.0) + 0.1).is_none());
        }
        // Entre vogais também não ("SA-ÚDE" e "CA-IXA" se parecem demais para decidir).
        let (a, _) = cortar(f, "CAIXOTE", 20.0, f.largura("CAIX-", 20.0) + 0.1).unwrap();
        assert_eq!(a, "CAI-");
    }

    #[test]
    fn pontuacao_solta_cola_na_palavra_de_antes() {
        assert_eq!(
            juntar_pontuacao("SENHOR MORDRED ! ?"),
            ["SENHOR", "MORDRED!?"]
        );
        assert_eq!(
            juntar_pontuacao("SIM — NÃO … TALVEZ"),
            ["SIM —", "NÃO…", "TALVEZ"]
        );
        assert_eq!(juntar_pontuacao("... OI"), ["...", "OI"]);
    }

    #[test]
    fn palavra_curta_nao_leva_hifen_e_comprida_leva() {
        let f = fonte();
        let curta = Texto::novo(f, "ENTENDI.").unwrap();
        let estreito = vec![f.largura("ENT-", 20.0); 4];
        assert!(quebrar(f, &curta, 20.0, &estreito, f64::INFINITY, true).is_none());
        let longa = Texto::novo(f, "EXTRAORDINARIAMENTE").unwrap();
        let (linhas, cortou) =
            quebrar(f, &longa, 20.0, &estreito, f64::INFINITY, true).unwrap_or((vec![], false));
        // Com a largura de 4 letras nem a palavra comprida cabe; com 8 letras cabe em 3 linhas.
        assert!(linhas.is_empty() && !cortou);
        let largo = vec![f.largura("EXTRAORD-", 20.0); 4];
        let (linhas, cortou) = quebrar(f, &longa, 20.0, &largo, f64::INFINITY, true).unwrap();
        assert!(cortou && linhas.len() >= 2);
        assert_eq!(linhas.concat().replace('-', ""), "EXTRAORDINARIAMENTE");
    }

    #[test]
    fn palavra_composta_quebra_no_proprio_hifen_sem_hifenizar() {
        let f = fonte();
        let t = Texto::novo(f, "É O ADMINISTRADOR-CHEFE DO.").unwrap();
        let lim = vec![f.largura("ADMINISTRADOR-", 20.0) + 1.0; 4];
        // Sem hífen novo permitido, a palavra composta ainda quebra no hífen dela.
        let (linhas, _) = quebrar(f, &t, 20.0, &lim, f64::INFINITY, false).unwrap();
        assert!(linhas.contains(&"ADMINISTRADOR-".to_string()), "{linhas:?}");
        assert!(linhas.iter().any(|l| l.starts_with("CHEFE")), "{linhas:?}");
        assert!(t.maior_palavra * 20.0 <= lim[0]);
    }

    #[test]
    fn quebra_equilibrada_nao_deixa_linha_curta_no_fim() {
        let f = fonte();
        let t = Texto::novo(f, "EU NUNCA QUIS QUE AS COISAS TERMINASSEM ASSIM").unwrap();
        let lim = vec![f.largura("EU NUNCA QUIS QUE AS", 30.0); 3];
        let (g, _) = quebrar(f, &t, 30.0, &lim, f64::INFINITY, false).unwrap();
        let e = moldar(&t, 30.0, &lim).unwrap();
        let range = |l: &[String]| {
            let w: Vec<f64> = l.iter().map(|x| f.largura(x, 30.0)).collect();
            w.iter().copied().fold(0.0, f64::max) - w.iter().copied().fold(f64::MAX, f64::min)
        };
        assert_eq!(e.len(), g.len());
        assert!(range(&e) <= range(&g) + 1e-9);
    }

    #[test]
    fn quebra_toma_a_forma_do_balao_oval() {
        let f = fonte();
        // Balão oval: as linhas de cima e de baixo são mais estreitas que as do meio.
        let t = Texto::novo(
            f,
            "Eu sei qual é o meu lugar. Sei também que muitos membros da Seita me querem bem.",
        )
        .unwrap();
        let s = 30.0;
        let lim: Vec<f64> = [0.55, 0.8, 0.95, 0.95, 0.8, 0.55]
            .iter()
            .map(|k| k * 520.0)
            .collect();
        let l = moldar(&t, s, &lim).unwrap();
        assert_eq!(l.len(), 6);
        let fr: Vec<f64> = l
            .iter()
            .zip(&lim)
            .map(|(x, m)| f.largura(x, s) / m)
            .collect();
        // Cada linha ocupa parecido da sua largura livre: nenhuma de parede a parede ao lado
        // de outra quase vazia, e nada de "Eu sei" sozinho em cima nem "bem." sozinho embaixo.
        let (lo, hi) = (
            fr.iter().copied().fold(f64::MAX, f64::min),
            fr.iter().copied().fold(0.0, f64::max),
        );
        assert!(hi - lo < 0.35, "{l:?} {fr:?}");
        assert_ne!(l[5], "bem.");
        assert!(l.iter().zip(&lim).all(|(x, m)| f.largura(x, s) <= *m));
    }

    #[test]
    fn palavra_curta_nao_fica_sozinha_quando_ha_outro_jeito() {
        let f = fonte();
        let t = Texto::novo(f, "TENTATIVA DE ME TRANSFORMAR EM FANTOCHE").unwrap();
        let lim = vec![f.largura("TRANSFORMAR EM", 20.0); 4];
        let l = moldar(&t, 20.0, &lim).unwrap();
        assert!(
            !l.iter().any(|x| x == "ME" || x == "DE" || x == "EM"),
            "{l:?}"
        );
    }

    fn retangulo(
        w: u32,
        h: u32,
        y1: i32,
        y2: i32,
        original: [f64; 4],
        juntado: bool,
    ) -> (Tela, Lugar) {
        (
            Tela {
                largura: w,
                altura: h,
                rgb: vec![250; (w * h * 3) as usize],
            },
            Lugar {
                x1: 80,
                y1,
                x2: 320,
                y2,
                livre: None,
                original,
                altura_linha: 30.0,
                fundo: [250; 3],
                tinta: None,
                liso: true,
                juntado,
            },
        )
    }

    #[test]
    fn fala_dividida_desenha_o_mesmo_texto_nas_duas_metades() {
        let texto = "ESTA FALA ATRAVESSA A DOBRA ENTRE DUAS PÁGINAS";
        // Página alta de 600 px, e as duas metades de 300 px como páginas separadas.
        let (mut alta, lugar) = retangulo(400, 600, 240, 360, [90.0, 245.0, 310.0, 355.0], true);
        let e = escrever(&mut alta, texto, &lugar);
        let (mut cima, l1) = retangulo(400, 300, 240, 360, [90.0, 245.0, 310.0, 355.0], true);
        let (mut baixo, l2) = retangulo(400, 300, -60, 60, [90.0, -55.0, 310.0, 55.0], true);
        assert_eq!(escrever(&mut cima, texto, &l1), e);
        assert_eq!(escrever(&mut baixo, texto, &l2), e);
        let metade = 400 * 300 * 3;
        // A emenda tem de ser exata: as posições são calculadas em f64 relativas ao pixmap.
        assert_eq!(cima.rgb, alta.rgb[..metade]);
        assert_eq!(baixo.rgb, alta.rgb[metade..]);
        assert_ne!(
            cima.rgb,
            vec![250; metade],
            "a metade de cima ficou em branco"
        );
        assert_ne!(
            baixo.rgb,
            vec![250; metade],
            "a metade de baixo ficou em branco"
        );
    }

    #[test]
    fn sem_miolo_o_texto_fica_no_retangulo_e_na_pagina() {
        let (mut t, mut lugar) = retangulo(400, 200, 40, 120, [100.0, 60.0, 300.0, 100.0], false);
        lugar.x1 = -50;
        lugar.x2 = 450;
        let antes = t.clone();
        let e = escrever(
            &mut t,
            "NARRAÇÃO LONGA QUE ULTRAPASSA A LARGURA DA PÁGINA INTEIRA PARA TESTAR",
            &lugar,
        );
        assert_eq!(e.fora, 0.0);
        let esp = montar_espaco(&antes, &lugar);
        assert_eq!(mexido_fora(&antes, &t, &lugar), 0);
        assert!(
            esp.corridas
                .iter()
                .all(|&(a, b)| a == 0 || (a >= 4 && b <= 396))
        );
    }

    #[test]
    fn espaco_minusculo_nao_quebra_nem_vaza_muito() {
        let c = Caso {
            nome: "x",
            w: 34,
            h: 24,
            texto: "ABRACADABRA FANTASTICO DEMAIS",
            estilo: Estilo::Branco,
            lh: 20.0,
        };
        let (mut t, lugar) = montar(&c);
        let e = escrever(&mut t, c.texto, &lugar);
        assert!(e.tamanho >= TAMANHO_MINIMO && e.linhas >= 1);
    }

    /// Caixa dos pixels que mudaram (soma L1 > 60), ou `None`.
    fn caixa_mexida(antes: &Tela, depois: &Tela) -> Option<[i32; 4]> {
        let (mut x1, mut y1, mut x2, mut y2) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for y in 0..antes.altura as i32 {
            for x in 0..antes.largura as i32 {
                let d = (y as usize * antes.largura as usize + x as usize) * 3;
                let l1: i32 = (0..3)
                    .map(|k| (i32::from(antes.rgb[d + k]) - i32::from(depois.rgb[d + k])).abs())
                    .sum();
                if l1 > 60 {
                    (x1, y1, x2, y2) = (x1.min(x), y1.min(y), x2.max(x), y2.max(y));
                }
            }
        }
        (x1 <= x2).then_some([x1, y1, x2, y2])
    }

    fn fala_solta(original: Caixa, altura_linha: f64) -> (Tela, Lugar) {
        let (w, h) = (700u32, 360u32);
        // Arte listrada: fundo que varia.
        let rgb = (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                let v = if (x + y) / 7 % 2 == 0 { 150 } else { 205 };
                [v, v, v + 20]
            })
            .collect();
        (
            Tela {
                largura: w,
                altura: h,
                rgb,
            },
            Lugar {
                x1: 40,
                y1: 20,
                x2: 660,
                y2: 340,
                livre: None,
                original,
                altura_linha,
                fundo: [180, 180, 190],
                tinta: None,
                liso: false,
                juntado: false,
            },
        )
    }

    #[test]
    fn fala_solta_curta_fica_na_pegada_do_original() {
        // Efeito sonoro de 200 px de largura num retângulo bem maior: "DIM" não cresce além
        // do tamanho do original (antes chegava a 1,4 vez).
        let (mut t, lugar) = fala_solta([250.0, 130.0, 450.0, 230.0], 100.0);
        let antes = t.clone();
        let e = escrever(&mut t, "DIM", &lugar);
        assert_eq!(e.fora, 0.0);
        let [x1, _, x2, _] = caixa_mexida(&antes, &t).unwrap();
        assert!(
            f64::from(x2 - x1) <= 200.0 * 1.2,
            "largura {} passou da pegada",
            x2 - x1
        );
        assert!(e.tamanho <= (TETO_SOLTA * 100.0).round());
    }

    #[test]
    fn fala_solta_usa_o_retangulo_quando_a_pegada_nao_basta() {
        // Original miúdo (40 px de largura) e tradução longa: a pegada só dá letra minúscula,
        // então o texto toma o retângulo inteiro.
        let (mut t, lugar) = fala_solta([330.0, 170.0, 370.0, 190.0], 20.0);
        let antes = t.clone();
        let e = escrever(
            &mut t,
            "UM TEXTO BEM MAIS LONGO QUE O ORIGINAL, QUE PRECISA DE ESPAÇO",
            &lugar,
        );
        assert_eq!(e.fora, 0.0);
        assert!(e.tamanho >= 12.0);
        let [x1, _, x2, _] = caixa_mexida(&antes, &t).unwrap();
        assert!(x2 - x1 > 150, "ficou preso à pegada: {}", x2 - x1);
        assert!(x1 >= lugar.x1 && x2 <= lugar.x2);
    }

    #[test]
    fn contorno_engrossa_em_fundo_agitado_e_some_em_fundo_liso() {
        let base = Lugar {
            x1: 0,
            y1: 0,
            x2: 10,
            y2: 10,
            livre: None,
            original: [0.0; 4],
            altura_linha: 20.0,
            fundo: [128; 3],
            tinta: None,
            liso: false,
            juntado: false,
        };
        let calmo = pintura(&base, 5.0, luminancia(base.fundo));
        let agitado = pintura(&base, 80.0, luminancia(base.fundo));
        assert!((calmo.largura - CONTORNO).abs() < 1e-9);
        assert!(agitado.largura > calmo.largura && agitado.minimo > calmo.minimo);
        // Em letra pequena o contorno nunca fica abaixo do mínimo em pixels.
        assert!(calmo.traco(12.0) >= 2.8);
        let liso = pintura(
            &Lugar {
                liso: true,
                ..base.clone()
            },
            80.0,
            luminancia(base.fundo),
        );
        assert_eq!(liso.contorno, None);
        assert_eq!(liso.traco(30.0), 0.0);
    }

    #[test]
    fn cor_da_letra_original_fica_quando_contrasta() {
        let base = Lugar {
            x1: 0,
            y1: 0,
            x2: 10,
            y2: 10,
            livre: None,
            original: [0.0; 4],
            altura_linha: 20.0,
            fundo: [30, 30, 40],
            tinta: Some([240, 240, 240]),
            liso: false,
            juntado: false,
        };
        // Branca em fundo escuro: fica, com contorno escuro.
        let p = pintura(&base, 0.0, luminancia(base.fundo));
        assert_eq!((p.cor, p.contorno), ([240; 3], Some([0, 0, 0])));
        // A cor média do lugar diz escuro, mas onde o texto fica é branco: vale o medido.
        let p = pintura(&base, 0.0, 250.0);
        assert_eq!(p.cor, [17; 3]);
        // Branca em fundo claro: não contrasta, vira quase preta com contorno branco.
        let p = pintura(
            &Lugar {
                fundo: [250; 3],
                ..base.clone()
            },
            0.0,
            250.0,
        );
        assert_eq!((p.cor, p.contorno), ([17; 3], Some([255; 3])));
        // Colorida que contrasta fica.
        let p = pintura(
            &Lugar {
                tinta: Some([230, 200, 20]),
                ..base.clone()
            },
            0.0,
            luminancia(base.fundo),
        );
        assert_eq!(p.cor, [230, 200, 20]);
    }

    // ------------------------------------------------------------------ evidências (ignoradas)

    /// Folha de balões sintéticos desenhados com o tiny-skia.
    #[test]
    #[ignore = "gera imagens em ~/.cache/koma-rust/f6/l"]
    fn evidencia_folha_sintetica() {
        let cs = casos();
        let (colunas, cw, ch) = (4u32, 440u32, 390u32);
        let linhas = (cs.len() as u32).div_ceil(colunas);
        let mut folha = RgbImage::from_pixel(colunas * cw, linhas * ch, Rgb([238, 238, 238]));
        for (i, c) in cs.iter().enumerate() {
            let (mut t, lugar) = montar(c);
            let e = escrever(&mut t, c.texto, &lugar);
            let (col, lin) = (i as u32 % colunas, i as u32 / colunas);
            let (x, y) = (col * cw, lin * ch);
            colar(
                &mut folha,
                &legenda(
                    &format!("{} - tamanho {} em {} linhas", c.nome, e.tamanho, e.linhas),
                    cw - 8,
                ),
                x + 4,
                y + 2,
            );
            let img = recorte_caso(c, &t);
            colar(
                &mut folha,
                &img,
                x + (cw - img.width()) / 2,
                y + 26 + (ch - 26 - img.height()) / 2,
            );
        }
        folha.save(pasta().join("folha-sintetica.png")).unwrap();
    }

    fn char_width_atual(c: char) -> f64 {
        match c {
            ' ' => 0.26,
            'M' | 'W' | 'Æ' | 'Œ' | '@' => 0.9,
            'm' | 'w' => 0.86,
            'A'..='Z' | 'À'..='Ý' => 0.68,
            'i' | 'l' | 'j' | '.' | ',' | ':' | ';' | '\'' | '!' | '|' => 0.3,
            'f' | 't' | 'r' | '(' | ')' | '-' => 0.38,
            '0'..='9' => 0.57,
            _ => 0.56,
        }
    }

    /// Só letras latinas e pontuação: uma tradução de verdade, sem restos de OCR em outro alfabeto.
    fn t_ok(t: &str) -> bool {
        let f = fonte();
        t.chars().all(|c| f.mapear(c) == Some(c) || c == '\n')
            && !t.chars().any(|c| c.is_ascii_digit())
    }

    fn manifestos() -> Vec<(String, serde_json::Value)> {
        let base =
            PathBuf::from(std::env::var("HOME").unwrap()).join(".cache/koma-rust/bench/chapters");
        ["ingles", "chines", "manhwa", "texto"]
            .iter()
            .filter_map(|s| {
                let txt = std::fs::read_to_string(base.join(s).join("manifest.json")).ok()?;
                Some(((*s).to_string(), serde_json::from_str(&txt).ok()?))
            })
            .collect()
    }

    /// Tabela: largura estimada pelo `charWidth` atual contra a largura real da fonte.
    #[test]
    #[ignore = "gera tabela em ~/.cache/koma-rust/f6/l"]
    fn evidencia_tabela_de_larguras() {
        let f = fonte();
        let mut linhas = vec![
            "| # | conjunto | tradução (linha mais larga) | estimada (px a 100) | real (px a 100) | erro |".to_string(),
            "|---|---|---|---:|---:|---:|".to_string(),
        ];
        let (mut n, mut soma_abs, mut soma) = (0, 0.0, 0.0);
        'fora: for (nome, m) in manifestos() {
            for (pi, p) in m["pages"].as_array().unwrap().iter().enumerate() {
                if pi % 3 != 1 {
                    continue;
                }
                for it in p["items"].as_array().unwrap() {
                    let txt = it["text"].as_str().unwrap_or("");
                    let src = it["source"].as_str().unwrap_or("");
                    if txt.chars().count() < 12 || txt.chars().count() > 70 {
                        continue;
                    }
                    let so_latino = t_ok(txt);
                    if !so_latino || !txt.contains(' ') {
                        continue;
                    }
                    let maiusc =
                        src.contains(|c: char| c.is_ascii_uppercase()) && src == src.to_uppercase();
                    let t = if maiusc {
                        txt.to_uppercase()
                    } else {
                        txt.to_string()
                    };
                    // A linha mais larga das linhas originais do texto traduzido.
                    let (ee, rr) = t
                        .split('\n')
                        .map(|l| {
                            (
                                l.chars().map(char_width_atual).sum::<f64>() * 100.0,
                                f.largura(l, 100.0),
                            )
                        })
                        .fold((0.0, 0.0), |a: (f64, f64), b| if b.1 > a.1 { b } else { a });
                    let erro = (ee - rr) / rr * 100.0;
                    n += 1;
                    soma += erro;
                    soma_abs += erro.abs();
                    let linha = t
                        .split('\n')
                        .max_by(|a, b| f.largura(a, 1.0).total_cmp(&f.largura(b, 1.0)))
                        .unwrap();
                    linhas.push(format!(
                        "| {n} | {nome} | {} | {ee:.0} | {rr:.0} | {erro:+.1}% |",
                        linha.replace('|', "/")
                    ));
                    if n == 20 {
                        break 'fora;
                    }
                    break;
                }
            }
        }
        linhas.push(format!(
            "\nMédia do erro: {:+.1}%; média do erro absoluto: {:.1}%.",
            soma / n as f64,
            soma_abs / n as f64
        ));
        std::fs::write(pasta().join("larguras.md"), linhas.join("\n")).unwrap();
        assert_eq!(n, 20);
    }

    // ------------------------------------------------------------------ balões reais

    fn mediana(v: &mut [f64]) -> f64 {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    }

    fn caixa_json(v: &serde_json::Value) -> [f64; 4] {
        let a = v.as_array().unwrap();
        [0, 1, 2, 3].map(|i| a[i].as_f64().unwrap())
    }

    /// Miolo do balão por enchente a partir do texto apagado: pixels de cor parecida com o
    /// fundo ligados às linhas, sem as pontas finas (abertura). `None` quando não parece balão
    /// liso (pouco ou demais). Serve só para a evidência; quem faz isto de verdade é a peça A.
    fn livre_por_enchente(
        tela: &Tela,
        caixa: [f64; 4],
        uniao: [f64; 4],
        lh: f64,
    ) -> Option<(i32, Vec<(i32, i32)>)> {
        let (w, h) = (tela.largura as i32, tela.altura as i32);
        let [bx1, by1, bx2, by2] = caixa;
        let (mx, my) = ((bx2 - bx1) * 0.25, (by2 - by1) * 0.25);
        let (rx1, ry1) = (((bx1 - mx) as i32).max(0), ((by1 - my) as i32).max(0));
        let (rx2, ry2) = (((bx2 + mx) as i32).min(w), ((by2 + my) as i32).min(h));
        let (rw, rh) = ((rx2 - rx1) as usize, (ry2 - ry1) as usize);
        let lum = |x: i32, y: i32| {
            let d = (y as usize * w as usize + x as usize) * 3;
            luminancia([tela.rgb[d], tela.rgb[d + 1], tela.rgb[d + 2]])
        };
        // Fundo: a luminância mediana dentro das linhas (já apagadas).
        let mut v = Vec::new();
        for y in (uniao[1] as i32).max(0)..(uniao[3] as i32).min(h) {
            for x in (uniao[0] as i32).max(0)..(uniao[2] as i32).min(w) {
                v.push(lum(x, y));
            }
        }
        if v.is_empty() {
            return None;
        }
        let chao = mediana(&mut v);
        let perto = |x: i32, y: i32| (lum(x, y) - chao).abs() <= 40.0;
        let mut dentro = vec![false; rw * rh];
        let mut fila = Vec::new();
        for y in (uniao[1] as i32).max(ry1)..(uniao[3] as i32).min(ry2) {
            for x in (uniao[0] as i32).max(rx1)..(uniao[2] as i32).min(rx2) {
                if perto(x, y) {
                    dentro[(y - ry1) as usize * rw + (x - rx1) as usize] = true;
                    fila.push((x, y));
                }
            }
        }
        while let Some((x, y)) = fila.pop() {
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let (nx, ny) = (x + dx, y + dy);
                if nx < rx1 || ny < ry1 || nx >= rx2 || ny >= ry2 {
                    continue;
                }
                let i = (ny - ry1) as usize * rw + (nx - rx1) as usize;
                if !dentro[i] && perto(nx, ny) {
                    dentro[i] = true;
                    fila.push((nx, ny));
                }
            }
        }
        // Abertura com quadrado de raio r: tira pontas e rabichos.
        let r = ((lh * 0.18) as usize).max(3);
        let minimo = |m: &[bool], horizontal: bool| -> Vec<bool> {
            let mut o = vec![false; rw * rh];
            for y in 0..rh {
                for x in 0..rw {
                    let ok = (0..=2 * r).all(|d| {
                        let (xx, yy) = if horizontal {
                            (x + d, y + r)
                        } else {
                            (x + r, y + d)
                        };
                        xx >= r
                            && yy >= r
                            && xx - r < rw
                            && yy - r < rh
                            && m[(yy - r) * rw + xx - r]
                    });
                    o[y * rw + x] = ok;
                }
            }
            o
        };
        let maximo = |m: &[bool], horizontal: bool| -> Vec<bool> {
            let mut o = vec![false; rw * rh];
            for y in 0..rh {
                for x in 0..rw {
                    let ok = (0..=2 * r).any(|d| {
                        let (xx, yy) = if horizontal {
                            (x + d, y + r)
                        } else {
                            (x + r, y + d)
                        };
                        xx >= r
                            && yy >= r
                            && xx - r < rw
                            && yy - r < rh
                            && m[(yy - r) * rw + xx - r]
                    });
                    o[y * rw + x] = ok;
                }
            }
            o
        };
        let e = minimo(&minimo(&dentro, true), false);
        let aberto = maximo(&maximo(&e, true), false);
        // Só o pedaço ligado às linhas (a abertura pode ter soltado pedaços do lado de fora).
        let mut ligado = vec![false; rw * rh];
        let mut fila = Vec::new();
        for y in (uniao[1] as i32).max(ry1)..(uniao[3] as i32).min(ry2) {
            for x in (uniao[0] as i32).max(rx1)..(uniao[2] as i32).min(rx2) {
                let i = (y - ry1) as usize * rw + (x - rx1) as usize;
                if aberto[i] && !ligado[i] {
                    ligado[i] = true;
                    fila.push((x, y));
                }
            }
        }
        while let Some((x, y)) = fila.pop() {
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let (nx, ny) = (x + dx, y + dy);
                if nx < rx1 || ny < ry1 || nx >= rx2 || ny >= ry2 {
                    continue;
                }
                let i = (ny - ry1) as usize * rw + (nx - rx1) as usize;
                if aberto[i] && !ligado[i] {
                    ligado[i] = true;
                    fila.push((nx, ny));
                }
            }
        }
        let aberto = ligado;
        let area = aberto.iter().filter(|&&b| b).count() as f64;
        let area_elipse = std::f64::consts::PI / 4.0 * (bx2 - bx1) * (by2 - by1);
        if area < 0.5 * area_elipse || area > 3.0 * (bx2 - bx1) * (by2 - by1) {
            return None;
        }
        // O trecho mais largo de cada linha.
        let livre = (ry1..ry2)
            .map(|y| {
                let (mut melhor, mut ini) = ((0, 0), None);
                for x in rx1..=rx2 {
                    let ok = x < rx2 && aberto[(y - ry1) as usize * rw + (x - rx1) as usize];
                    match (ok, ini) {
                        (true, None) => ini = Some(x),
                        (false, Some(i)) => {
                            if x - i > melhor.1 - melhor.0 {
                                melhor = (i, x);
                            }
                            ini = None;
                        }
                        _ => {}
                    }
                }
                melhor
            })
            .collect();
        Some((ry1, livre))
    }

    /// Balões reais do banco de provas: a página apagada pela versão anterior do KOMA, com a tradução
    /// escrita aqui numa elipse inscrita na caixa, ao lado do que a versão anterior do KOMA escreve.
    #[test]
    #[ignore = "gera imagens em ~/.cache/koma-rust/f6/l"]
    fn evidencia_baloes_reais() {
        let home = PathBuf::from(std::env::var("HOME").unwrap());
        let ref_dir = home.join(".cache/koma-rust/f6/ref");
        let bench = home.join(".cache/koma-rust/bench/chapters");
        let por_conjunto: usize = std::env::var("KOMA_L_POR_CONJUNTO")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(8);
        let mut painéis: Vec<RgbImage> = Vec::new();
        let mut linhas_md = vec![
            "| conjunto | página | caixa | tamanho atual | overflow atual | tamanho novo | linhas | fora |".to_string(),
            "|---|---|---|---:|---:|---:|---:|---:|".to_string(),
        ];
        for (nome, m) in manifestos() {
            let mut cand = Vec::new();
            for (pi, p) in m["pages"].as_array().unwrap().iter().enumerate() {
                let stem = p["file"]
                    .as_str()
                    .unwrap()
                    .rsplit_once('.')
                    .unwrap()
                    .0
                    .to_string();
                if !ref_dir
                    .join(&nome)
                    .join(format!("{stem}.apagada.png"))
                    .exists()
                {
                    continue;
                }
                for (ii, it) in p["items"].as_array().unwrap().iter().enumerate() {
                    let txt = it["text"].as_str().unwrap_or("");
                    if txt.chars().count() >= 4 && t_ok(txt) {
                        cand.push((pi, ii, it["kind"] == "text"));
                    }
                }
            }
            // Balões com miolo e falas soltas (retângulo), como a peça A entregará.
            let escolher = |texto: bool, n: usize| -> Vec<(usize, usize, bool)> {
                let v: Vec<_> = cand.iter().copied().filter(|c| c.2 == texto).collect();
                let passo = (v.len() / n.max(1)).max(1);
                v.into_iter().step_by(passo).take(n).collect()
            };
            let mut escolhidos = escolher(false, por_conjunto);
            escolhidos.extend(escolher(true, 4));
            for (pi, ii, solto) in escolhidos {
                let p = &m["pages"][pi];
                let it = &p["items"][ii];
                let file = p["file"].as_str().unwrap();
                let stem = file.rsplit_once('.').unwrap().0;
                let original = image::open(bench.join(&nome).join(file)).unwrap().to_rgb8();
                let apagada = image::open(ref_dir.join(&nome).join(format!("{stem}.apagada.png")))
                    .unwrap()
                    .to_rgb8();
                let atual = image::open(ref_dir.join(&nome).join(format!("{stem}.png")))
                    .unwrap()
                    .to_rgb8();
                if apagada.dimensions() != original.dimensions() {
                    continue;
                }
                let diag: serde_json::Value = serde_json::from_str(
                    &std::fs::read_to_string(ref_dir.join(&nome).join(format!("{stem}.diag.json")))
                        .unwrap(),
                )
                .unwrap();
                let caixa = caixa_json(&it["box"]);
                let d = diag
                    .as_array()
                    .and_then(|a| a.iter().find(|d| caixa_json(&d["box"]) == caixa));
                let (tam_atual, over_atual) = d.map_or((f64::NAN, f64::NAN), |d| {
                    (
                        d["size"].as_f64().unwrap_or(f64::NAN),
                        d["overflow"].as_f64().unwrap_or(f64::NAN),
                    )
                });

                let (w, h) = apagada.dimensions();
                let mut tela = Tela {
                    largura: w,
                    altura: h,
                    rgb: apagada.clone().into_raw(),
                };
                let [bx1, by1, bx2, by2] = caixa;
                let (cx, cy) = ((bx1 + bx2) / 2.0, (by1 + by2) / 2.0);
                let (rx, ry) = ((bx2 - bx1) / 2.0 - 4.0, (by2 - by1) / 2.0 - 4.0);
                let (ey1, ey2) = (by1.floor() as i32, by2.ceil() as i32);
                let elipse: Vec<(i32, i32)> = (ey1..ey2)
                    .map(|y| {
                        let dy = (f64::from(y) + 0.5 - cy) / ry;
                        if dy.abs() >= 1.0 {
                            (0, 0)
                        } else {
                            let mm = rx * (1.0 - dy * dy).sqrt();
                            ((cx - mm).round() as i32, (cx + mm).round() as i32)
                        }
                    })
                    .collect();
                let linhas: Vec<[f64; 4]> = it["lines"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(caixa_json)
                    .collect();
                let uniao = linhas
                    .iter()
                    .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |a, l| {
                        [
                            a[0].min(l[0]),
                            a[1].min(l[1]),
                            a[2].max(l[2]),
                            a[3].max(l[3]),
                        ]
                    });
                let altura_linha =
                    mediana(&mut linhas.iter().map(|l| l[3] - l[1]).collect::<Vec<_>>());
                let (y1, livre, forma) = if solto {
                    // Fala solta: o retângulo das linhas com uma folga.
                    let pad = 0.4 * altura_linha;
                    let (a, b) = (
                        ((uniao[0] - pad).floor() as i32).max(0),
                        ((uniao[2] + pad).ceil() as i32).min(w as i32),
                    );
                    let (ya, yb) = (
                        ((uniao[1] - pad).floor() as i32).max(0),
                        ((uniao[3] + pad).ceil() as i32).min(h as i32),
                    );
                    (ya, vec![(a, b); (yb - ya).max(1) as usize], "retângulo")
                } else {
                    match livre_por_enchente(&tela, caixa, uniao, altura_linha) {
                        Some((yy, v)) => (yy, v, "miolo"),
                        None => (ey1, elipse, "elipse"),
                    }
                };
                let y2 = y1 + livre.len() as i32;
                // Cor média e desvio do fundo dentro da elipse.
                let (mut soma, mut soma2, mut n) = ([0.0f64; 3], 0.0f64, 0.0f64);
                for (i, &(a, b)) in livre.iter().enumerate() {
                    for x in a.max(0)..b.min(w as i32) {
                        let yy = y1 + i as i32;
                        if yy < 0 || yy >= h as i32 {
                            continue;
                        }
                        let px =
                            tela.rgb[(yy as usize * w as usize + x as usize) * 3..][..3].to_vec();
                        for k in 0..3 {
                            soma[k] += f64::from(px[k]);
                        }
                        soma2 += luminancia([px[0], px[1], px[2]]).powi(2);
                        n += 1.0;
                    }
                }
                let media = soma.map(|v| v / n.max(1.0));
                let desvio = (soma2 / n.max(1.0)
                    - luminancia([media[0] as u8, media[1] as u8, media[2] as u8]).powi(2))
                .max(0.0)
                .sqrt();
                let lugar = Lugar {
                    x1: livre
                        .iter()
                        .filter(|r| r.1 > r.0)
                        .map(|r| r.0)
                        .min()
                        .unwrap_or(0),
                    y1,
                    x2: livre.iter().map(|r| r.1).max().unwrap_or(0),
                    y2,
                    livre: (!solto).then_some(livre),
                    original: uniao,
                    altura_linha,
                    fundo: media.map(|v| v.round() as u8),
                    tinta: None,
                    liso: desvio < 12.0,
                    juntado: false,
                };
                let src = it["source"].as_str().unwrap_or("");
                let txt = it["text"].as_str().unwrap();
                let rotulo = if src.contains(|c: char| c.is_ascii_uppercase())
                    && src == src.to_uppercase()
                {
                    txt.to_uppercase()
                } else {
                    txt.to_string()
                };
                let mut com_miolo = imagem(&tela);
                if let Some(v) = &lugar.livre {
                    for (i, &(a, b)) in v.iter().enumerate() {
                        for x in a.max(0)..b.min(w as i32) {
                            let y = lugar.y1 + i as i32;
                            if y >= 0 && y < h as i32 {
                                let px = com_miolo.get_pixel_mut(x as u32, y as u32);
                                px.0 = [px.0[0] / 2, px.0[1], px.0[2] / 2];
                            }
                        }
                    }
                }
                let e = escrever(&mut tela, &rotulo, &lugar);
                let novo = imagem(&tela);

                let margem = 14.0;
                // A área recortada cobre a caixa e todo o miolo.
                let (lx1, lx2) = (lugar.x1 as f64, lugar.x2 as f64);
                let (cx1, cy1) = (
                    (bx1.min(lx1) - margem).max(0.0) as u32,
                    (by1.min(f64::from(lugar.y1)) - margem).max(0.0) as u32,
                );
                let (cx2, cy2) = (
                    ((bx2.max(lx2) + margem) as u32).min(w),
                    ((by2.max(f64::from(lugar.y2)) + margem) as u32).min(h),
                );
                let recorte = |im: &RgbImage| {
                    image::imageops::crop_imm(im, cx1, cy1, cx2 - cx1, cy2 - cy1).to_image()
                };
                let tres = [
                    recorte(&original),
                    recorte(&atual),
                    recorte(&novo),
                    recorte(&com_miolo),
                ];
                let esc = (470.0 / f64::from(tres[0].width()))
                    .min(1.6)
                    .min(520.0 / f64::from(tres[0].height()).max(1.0))
                    .max(0.2);
                let tres: Vec<RgbImage> = tres
                    .iter()
                    .map(|im| {
                        image::imageops::resize(
                            im,
                            (f64::from(im.width()) * esc) as u32,
                            (f64::from(im.height()) * esc) as u32,
                            image::imageops::FilterType::Lanczos3,
                        )
                    })
                    .collect();
                let (pw, ph) = (tres[0].width(), tres[0].height());
                let mut painel = RgbImage::from_pixel(4 * pw + 18, ph + 22, Rgb([90, 90, 90]));
                colar(
                    &mut painel,
                    &legenda(
                        &format!(
                            "{nome} {stem} [{forma}]: atual {tam_atual} (fora {over_atual:.2}) | novo {} em {} linhas (fora {:.2})",
                            e.tamanho, e.linhas, e.fora
                        ),
                        4 * pw + 18,
                    ),
                    0,
                    0,
                );
                for (i, im) in tres.iter().enumerate() {
                    colar(&mut painel, im, i as u32 * (pw + 6), 22);
                }
                painéis.push(painel);
                linhas_md.push(format!("| {nome} | {stem} | {caixa:?} | {tam_atual} | {over_atual:.2} | {} | {} | {:.3} |", e.tamanho, e.linhas, e.fora));
            }
        }
        // Folhas de até ~2000 px.
        let (mut folha_n, mut atual): (usize, Vec<&RgbImage>) = (0, Vec::new());
        let salvar = |ps: &[&RgbImage], n: usize| {
            let largura = ps.iter().map(|p| p.width()).max().unwrap_or(1);
            let altura: u32 = ps.iter().map(|p| p.height() + 6).sum();
            let mut folha = RgbImage::from_pixel(largura, altura, Rgb([40, 40, 40]));
            let mut y = 0;
            for p in ps {
                colar(&mut folha, p, 0, y);
                y += p.height() + 6;
            }
            folha
                .save(pasta().join(format!("baloes-{n:02}.png")))
                .unwrap();
        };
        let mut altura = 0;
        for p in &painéis {
            if altura + p.height() > 1950 && !atual.is_empty() {
                salvar(&atual, folha_n);
                folha_n += 1;
                atual.clear();
                altura = 0;
            }
            altura += p.height() + 6;
            atual.push(p);
        }
        if !atual.is_empty() {
            salvar(&atual, folha_n);
        }
        std::fs::write(pasta().join("baloes.md"), linhas_md.join("\n")).unwrap();
    }

    // ------------------------------------------------------------------ falas soltas reais

    /// Cor da letra original: mediana dos pixels que mudaram entre a página original e a
    /// apagada dentro das linhas (a peça A medirá isto de outro jeito, é só para a evidência).
    fn tinta_das_letras(
        original: &RgbImage,
        apagada: &RgbImage,
        caixa: [f64; 4],
    ) -> Option<[u8; 3]> {
        let (w, h) = original.dimensions();
        let mut v: Vec<[u8; 3]> = Vec::new();
        for y in (caixa[1] as u32).min(h)..(caixa[3] as u32).min(h) {
            for x in (caixa[0] as u32).min(w)..(caixa[2] as u32).min(w) {
                let (a, b) = (original.get_pixel(x, y).0, apagada.get_pixel(x, y).0);
                let d: i32 = (0..3)
                    .map(|k| (i32::from(a[k]) - i32::from(b[k])).abs())
                    .sum();
                if d > 150 {
                    v.push(a);
                }
            }
        }
        if v.len() < 30 {
            return None;
        }
        // Os mais distantes do fundo dentro do que mudou: ordena por luminância e pega o extremo
        // mais populoso, aproximado pela mediana do grupo escuro ou claro.
        v.sort_by(|a, b| luminancia(*a).total_cmp(&luminancia(*b)));
        let media: f64 = v.iter().map(|c| luminancia(*c)).sum::<f64>() / v.len() as f64;
        let (escuros, claros): (Vec<[u8; 3]>, Vec<[u8; 3]>) =
            v.iter().partition(|c| luminancia(**c) < media);
        let grupo = if escuros.len() >= claros.len() {
            escuros
        } else {
            claros
        };
        Some(grupo[grupo.len() / 2])
    }

    /// Falas soltas (`kind: text`) do banco de provas: o retângulo das linhas crescido (a peça
    /// A fará algo parecido), a página apagada pela versão anterior do KOMA e o resultado atual ao lado.
    #[test]
    #[ignore = "gera imagens em ~/.cache/koma-rust/f6/l"]
    fn evidencia_texto_solto() {
        let home = PathBuf::from(std::env::var("HOME").unwrap());
        let ref_dir = home.join(".cache/koma-rust/f6/ref");
        let bench = home.join(".cache/koma-rust/bench/chapters");
        let total: usize = std::env::var("KOMA_L_SOLTAS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(30);
        let crescer: f64 = std::env::var("KOMA_L_CRESCER")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.3);
        let mut cand = Vec::new();
        for (nome, m) in manifestos() {
            for (pi, p) in m["pages"].as_array().unwrap().iter().enumerate() {
                let stem = p["file"]
                    .as_str()
                    .unwrap()
                    .rsplit_once('.')
                    .unwrap()
                    .0
                    .to_string();
                if !ref_dir
                    .join(&nome)
                    .join(format!("{stem}.apagada.png"))
                    .exists()
                {
                    continue;
                }
                for (ii, it) in p["items"].as_array().unwrap().iter().enumerate() {
                    let txt = it["text"].as_str().unwrap_or("");
                    if it["kind"] == "text"
                        && txt.chars().count() >= 3
                        && t_ok(txt)
                        // Propaganda de scan não é desenhada (a peça P a pula).
                        && !crate::leitura::promo::propaganda(it["source"].as_str().unwrap_or(""))
                    {
                        cand.push((nome.clone(), pi, ii));
                    }
                }
            }
        }
        // Cotas por conjunto: mais do `texto` (onde a fala solta é um terço) e do `ingles`.
        let mut escolhidos: Vec<(String, usize, usize)> = Vec::new();
        for (conjunto, cota) in [
            ("texto", total * 2 / 5),
            ("ingles", total * 2 / 5),
            ("manhwa", total / 10),
            ("chines", total / 10),
        ] {
            let v: Vec<_> = cand.iter().filter(|c| c.0 == conjunto).cloned().collect();
            let passo = (v.len() / cota.max(1)).max(1);
            escolhidos.extend(v.into_iter().step_by(passo).take(cota));
        }
        let mut paineis: Vec<RgbImage> = Vec::new();
        let mut md = vec![
            "| # | conjunto | página | caixa | tamanho atual | overflow atual | tamanho novo | linhas | fora |".to_string(),
            "|---|---|---|---|---:|---:|---:|---:|---:|".to_string(),
        ];
        let manifs: std::collections::HashMap<_, _> = manifestos().into_iter().collect();
        for (k, (nome, pi, ii)) in escolhidos.iter().enumerate() {
            let p = &manifs[nome]["pages"][*pi];
            let it = &p["items"][*ii];
            let file = p["file"].as_str().unwrap();
            let stem = file.rsplit_once('.').unwrap().0;
            let original = image::open(bench.join(nome).join(file)).unwrap().to_rgb8();
            let apagada = image::open(ref_dir.join(nome).join(format!("{stem}.apagada.png")))
                .unwrap()
                .to_rgb8();
            let atual = image::open(ref_dir.join(nome).join(format!("{stem}.png")))
                .unwrap()
                .to_rgb8();
            if apagada.dimensions() != original.dimensions() {
                continue;
            }
            let diag: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(ref_dir.join(nome).join(format!("{stem}.diag.json")))
                    .unwrap(),
            )
            .unwrap();
            let caixa = caixa_json(&it["box"]);
            let d = diag
                .as_array()
                .and_then(|a| a.iter().find(|d| caixa_json(&d["box"]) == caixa));
            let (tam_atual, over_atual) = d.map_or((f64::NAN, f64::NAN), |d| {
                (
                    d["size"].as_f64().unwrap_or(f64::NAN),
                    d["overflow"].as_f64().unwrap_or(f64::NAN),
                )
            });
            let (w, h) = apagada.dimensions();
            let linhas: Vec<[f64; 4]> = it["lines"]
                .as_array()
                .unwrap()
                .iter()
                .map(caixa_json)
                .collect();
            let uniao = linhas
                .iter()
                .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |a, l| {
                    [
                        a[0].min(l[0]),
                        a[1].min(l[1]),
                        a[2].max(l[2]),
                        a[3].max(l[3]),
                    ]
                });
            let altura_linha = mediana(&mut linhas.iter().map(|l| l[3] - l[1]).collect::<Vec<_>>());
            let (cx, cy) = ((uniao[0] + uniao[2]) / 2.0, (uniao[1] + uniao[3]) / 2.0);
            let (hw, hh) = (
                (uniao[2] - uniao[0]) / 2.0 * crescer + 0.3 * altura_linha,
                (uniao[3] - uniao[1]) / 2.0 * crescer + 0.3 * altura_linha,
            );
            let (rx1, rx2) = (
                ((cx - hw).floor() as i32).max(0),
                ((cx + hw).ceil() as i32).min(w as i32),
            );
            let (ry1, ry2) = (
                ((cy - hh).floor() as i32).max(0),
                ((cy + hh).ceil() as i32).min(h as i32),
            );
            let mut tela = Tela {
                largura: w,
                altura: h,
                rgb: apagada.clone().into_raw(),
            };
            let (mut soma, mut n) = ([0.0f64; 3], 0.0f64);
            for y in ry1..ry2 {
                for x in rx1..rx2 {
                    let px = apagada.get_pixel(x as u32, y as u32).0;
                    for c in 0..3 {
                        soma[c] += f64::from(px[c]);
                    }
                    n += 1.0;
                }
            }
            let fundo = soma.map(|v| (v / n.max(1.0)).round() as u8);
            let mut lugar = Lugar {
                x1: rx1,
                y1: ry1,
                x2: rx2,
                y2: ry2,
                livre: None,
                original: uniao,
                altura_linha,
                fundo,
                tinta: tinta_das_letras(&original, &apagada, uniao),
                liso: false,
                juntado: false,
            };
            let src = it["source"].as_str().unwrap_or("");
            let txt = it["text"].as_str().unwrap();
            let rotulo =
                if src.contains(|c: char| c.is_ascii_uppercase()) && src == src.to_uppercase() {
                    txt.to_uppercase()
                } else {
                    txt.to_string()
                };
            let agit = agitacao(&tela, &lugar, altura_linha);
            // A peça A marca liso só quando o fundo é liso e sem textura.
            lugar.liso = agit < 14.0;
            let e = escrever(&mut tela, &rotulo, &lugar);
            let novo = imagem(&tela);
            let margem = 24.0;
            let (cx1, cy1) = (
                ((f64::from(rx1)).min(uniao[0]) - margem).max(0.0) as u32,
                ((f64::from(ry1)).min(uniao[1]) - margem).max(0.0) as u32,
            );
            let cx2 = (((f64::from(rx2)).max(uniao[2]) + margem) as u32)
                .min(w)
                .max(cx1 + 1);
            let cy2 = (((f64::from(ry2)).max(uniao[3]) + margem) as u32)
                .min(h)
                .max(cy1 + 1);
            let recorte = |im: &RgbImage| {
                image::imageops::crop_imm(im, cx1, cy1, cx2 - cx1, cy2 - cy1).to_image()
            };
            let tres = [recorte(&original), recorte(&atual), recorte(&novo)];
            let esc = (620.0 / f64::from(tres[0].width()))
                .min(2.0)
                .min(380.0 / f64::from(tres[0].height()).max(1.0))
                .max(0.2);
            let tres: Vec<RgbImage> = tres
                .iter()
                .map(|im| {
                    image::imageops::resize(
                        im,
                        ((f64::from(im.width()) * esc) as u32).max(1),
                        ((f64::from(im.height()) * esc) as u32).max(1),
                        image::imageops::FilterType::Lanczos3,
                    )
                })
                .collect();
            let (pw, ph) = (tres[0].width(), tres[0].height());
            let mut painel = RgbImage::from_pixel(3 * pw + 12, ph + 22, Rgb([90, 90, 90]));
            colar(
                &mut painel,
                &legenda(
                    &format!(
                        "#{} {nome} {stem}: atual {tam_atual} (fora {over_atual:.2}) | novo {} em {} linhas (fora {:.2}) agit {agit:.0}",
                        k + 1,
                        e.tamanho,
                        e.linhas,
                        e.fora
                    ),
                    (3 * pw + 12).max(300),
                ),
                0,
                0,
            );
            for (i, im) in tres.iter().enumerate() {
                colar(&mut painel, im, i as u32 * (pw + 6), 22);
            }
            paineis.push(painel);
            md.push(format!("| {} | {nome} | {stem} | {caixa:?} | {tam_atual} | {over_atual:.2} | {} | {} | {:.3} |", k + 1, e.tamanho, e.linhas, e.fora));
        }
        let mut folha_n = 0;
        let mut atual: Vec<&RgbImage> = Vec::new();
        let salvar = |ps: &[&RgbImage], n: usize| {
            let largura = ps.iter().map(|p| p.width()).max().unwrap_or(1);
            let altura: u32 = ps.iter().map(|p| p.height() + 6).sum();
            let mut folha = RgbImage::from_pixel(largura, altura, Rgb([40, 40, 40]));
            let mut y = 0;
            for p in ps {
                colar(&mut folha, p, 0, y);
                y += p.height() + 6;
            }
            folha
                .save(pasta().join(format!("solto-{n:02}.png")))
                .unwrap();
        };
        let mut altura = 0;
        for p in &paineis {
            if altura + p.height() > 1950 && !atual.is_empty() {
                salvar(&atual, folha_n);
                folha_n += 1;
                atual.clear();
                altura = 0;
            }
            altura += p.height() + 6;
            atual.push(p);
        }
        if !atual.is_empty() {
            salvar(&atual, folha_n);
        }
        std::fs::write(pasta().join("solto.md"), md.join("\n")).unwrap();
    }
}
