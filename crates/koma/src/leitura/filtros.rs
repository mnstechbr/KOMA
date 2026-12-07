//! O que a leitura das linhas filtra (spec-reading §8, §10.1): fala ou não, texto mantido, a
//! segunda leitura da letra estilizada e o texto fora dos balões. Também as contas do jeito do
//! JavaScript (min, max, round, ordem com `||`) e as caixas das linhas (§11, §A.4).

use std::sync::LazyLock;

use super::Res;
use super::ctc::normalizar;
use super::linhas::{CaixaTexto, fileiras_de_leitura};
use super::ordem::ordenar_js;
use super::promo::propaganda;
use crate::biblioteca::numero_js;
use crate::fontes::titulos::{letra, numero};
use crate::traducao::json_js::{tamanho, trim};

// ---------- Números do JavaScript ----------

/// `Math.max(a, b)`: NaN contamina; entre +0 e −0 fica +0.
pub fn max_js(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == b {
        if a.is_sign_positive() { a } else { b }
    } else if a > b {
        a
    } else {
        b
    }
}

/// `Math.min(a, b)`: NaN contamina; entre +0 e −0 fica −0.
pub fn min_js(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == b {
        if a.is_sign_negative() { a } else { b }
    } else if a < b {
        a
    } else {
        b
    }
}

/// `clamp` da versão anterior do KOMA: `Math.max(min, Math.min(max, valor))`.
pub fn clamp_js(valor: f64, min: f64, max: f64) -> f64 {
    max_js(min, min_js(max, valor))
}

/// `Math.round`: meio vai para +∞ (−2,5 dá −2) e 0,49999999999999994 dá 0.
pub fn round_js(x: f64) -> f64 {
    let r = x.ceil();
    if r - 0.5 > x { r - 1.0 } else { r }
}

/// `a || b` de um comparador: só o 0 exato (ou NaN) passa para o desempate.
pub fn ou_js(a: f64, b: f64) -> f64 {
    if a == 0.0 || a.is_nan() { b } else { a }
}

/// `Math.min(...lista)`.
pub fn min_lista(valores: impl IntoIterator<Item = f64>) -> f64 {
    valores.into_iter().fold(f64::INFINITY, min_js)
}

/// `Math.max(...lista)`.
pub fn max_lista(valores: impl IntoIterator<Item = f64>) -> f64 {
    valores.into_iter().fold(f64::NEG_INFINITY, max_js)
}

/// Mediana como a versão anterior do KOMA: lista ordenada, elemento `floor(n/2)` (`undefined` vira `None`).
pub fn mediana(mut valores: Vec<f64>) -> Option<f64> {
    ordenar_js(&mut valores, |a, b| a - b);
    valores.get(valores.len() / 2).copied()
}

// ---------- Variáveis de ambiente (§19) ----------

/// `Number(process.env.NOME || padrão)`: vazio ou ausente dá o padrão.
// peculiaridade: um valor que não é número vira NaN e segue assim, sem erro, como na versão anterior do KOMA:
// toda comparação com NaN é falsa (DETECT_CONF=abc deixa passar todas as caixas, por exemplo).
pub fn env_numero(nome: &str, padrao: f64) -> f64 {
    match std::env::var(nome) {
        Ok(v) if !v.is_empty() => numero_js(&v),
        _ => padrao,
    }
}

/// Constantes da leitura que o ambiente pode mudar, lidas uma vez como no carregamento dos módulos.
#[derive(Debug, Clone, PartialEq)]
pub struct Ambiente {
    /// `DETECT_MIN_BOX_AREA` (400): área mínima de um balão, em pixels da página.
    pub detect_min_box_area: f64,
    /// `NODE_OCR_DETECT_MAX_BOXES` (96).
    pub detect_max_boxes: f64,
    /// `DETECT_MARGIN` (12).
    pub detect_margin: f64,
    /// `NODE_OCR_DET_LIMIT_SIDE` (960).
    pub det_limit_side: f64,
    /// `NODE_OCR_LINE_HEIGHT` (48).
    pub line_height: f64,
    /// `NODE_OCR_MAX_LINE_WIDTH` (960).
    pub max_line_width: f64,
    /// `NODE_OCR_MIN_LINE_SCORE` (0,5).
    pub min_line_score: f64,
    /// `NODE_OCR_TILE_TASKS` (2).
    pub tile_tasks: f64,
}

impl Ambiente {
    /// Os valores sem nenhuma variável definida.
    pub fn padrao() -> Ambiente {
        Ambiente {
            detect_min_box_area: 400.0,
            detect_max_boxes: 96.0,
            detect_margin: 12.0,
            det_limit_side: 960.0,
            line_height: 48.0,
            max_line_width: 960.0,
            min_line_score: 0.5,
            tile_tasks: 2.0,
        }
    }

    fn do_ambiente() -> Ambiente {
        let p = Ambiente::padrao();
        Ambiente {
            detect_min_box_area: env_numero("DETECT_MIN_BOX_AREA", p.detect_min_box_area),
            detect_max_boxes: env_numero("NODE_OCR_DETECT_MAX_BOXES", p.detect_max_boxes),
            detect_margin: env_numero("DETECT_MARGIN", p.detect_margin),
            det_limit_side: env_numero("NODE_OCR_DET_LIMIT_SIDE", p.det_limit_side),
            line_height: env_numero("NODE_OCR_LINE_HEIGHT", p.line_height),
            max_line_width: env_numero("NODE_OCR_MAX_LINE_WIDTH", p.max_line_width),
            min_line_score: env_numero("NODE_OCR_MIN_LINE_SCORE", p.min_line_score),
            tile_tasks: env_numero("NODE_OCR_TILE_TASKS", p.tile_tasks),
        }
    }
}

static AMBIENTE: LazyLock<Ambiente> = LazyLock::new(Ambiente::do_ambiente);

/// As constantes do processo (lidas do ambiente na primeira chamada).
pub fn ambiente() -> &'static Ambiente {
    &AMBIENTE
}

// ---------- Contagens e alfabetos (§A.2) ----------

/// `(texto.match(/[\p{L}\p{N}]/gu) || []).length`: pontos de código.
pub fn letras_numeros(texto: &str) -> usize {
    texto.chars().filter(|&c| letra(c) || numero(c)).count()
}

/// `(texto.match(/[\p{L}]/gu) || []).length`.
pub fn letras(texto: &str) -> usize {
    texto.chars().filter(|&c| letra(c)).count()
}

fn latina_char(c: char) -> bool {
    c.is_ascii_alphabetic() || ('\u{C0}'..='\u{FF}').contains(&c)
}

/// `/[A-Za-zÀ-ÿ]/`.
pub fn tem_latina(texto: &str) -> bool {
    texto.chars().any(latina_char)
}

/// `/[A-Za-zÀ-ÿ]{3,}/`.
pub fn tem_corrida_latina3(texto: &str) -> bool {
    let mut seguidas = 0;
    texto.chars().any(|c| {
        seguidas = if latina_char(c) { seguidas + 1 } else { 0 };
        seguidas >= 3
    })
}

/// Letras coreanas, japonesas ou chinesas
/// (`[ᄀ-ᇿ぀-ヿ㄰-㆏㐀-鿿가-힯]`).
pub fn estrangeiras(texto: &str) -> usize {
    texto
        .chars()
        .filter(|c| {
            matches!(
                *c as u32,
                0x1100..=0x11FF | 0x3040..=0x30FF | 0x3130..=0x318F | 0x3400..=0x9FFF | 0xAC00..=0xD7AF
            )
        })
        .count()
}

fn prefixo_lingua(lingua: &str, codigos: &[&str]) -> bool {
    let b = lingua.as_bytes();
    codigos.iter().any(|c| {
        b.len() >= c.len()
            && b[..c.len()].eq_ignore_ascii_case(c.as_bytes())
            && matches!(b.get(c.len()), None | Some(b'-'))
    })
}

/// `/^(en|pt|id|vi|es|fr|de|it|tr)(-|$)/i`: capítulo de alfabeto latino.
pub fn latina(lingua: &str) -> bool {
    prefixo_lingua(
        lingua,
        &["en", "pt", "id", "vi", "es", "fr", "de", "it", "tr"],
    )
}

/// `/^ko(-|$)/i`.
pub fn coreana(lingua: &str) -> bool {
    prefixo_lingua(lingua, &["ko"])
}

fn exclama(texto: &str) -> bool {
    texto.contains(['!', '?'])
}

// ---------- Fala ou não (§8) ----------

/// `isSpeechLine`: duas letras ou mais (ou `!`/`?`), alfabeto certo e leitura confiável.
pub fn e_fala(raw: &str, score: f64, lingua: &str, amb: &Ambiente) -> bool {
    let texto = trim(raw);
    let latino = latina(lingua);
    if letras_numeros(texto) < 2 && !exclama(texto) {
        return false;
    }
    if latino && !tem_latina(texto) {
        return false;
    }
    if latino && score < amb.min_line_score {
        return false;
    }
    !propaganda(texto)
}

/// Uma linha lida: índice da linha, texto, confiança e fileira de leitura.
#[derive(Debug, Clone, PartialEq)]
pub struct Lida {
    pub linha: usize,
    pub texto: String,
    pub score: f64,
    pub fileira: usize,
}

/// `keptText`: palavras da mesma fileira na mesma linha.
pub fn texto_mantido(lidas: &[Lida]) -> String {
    let mut s = String::new();
    for (i, item) in lidas.iter().enumerate() {
        if i > 0 {
            s.push(if lidas[i - 1].fileira != item.fileira {
                '\n'
            } else {
                ' '
            });
        }
        s.push_str(&item.texto);
    }
    normalizar(&s)
}

/// Destino de uma linha lida (passos 4–10 de §8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destino {
    Descarta,
    Propaganda,
    /// Leitura incerta que volta se ficar no meio de uma fala segura.
    Fraca,
    Mantida,
}

/// O filtro de `readLines` sobre o texto já sem espaços nas pontas.
pub fn destino_linha(texto: &str, score: f64, latino: bool, amb: &Ambiente) -> Destino {
    if letras_numeros(texto) < 2 && !exclama(texto) {
        return Destino::Descarta;
    }
    if latino && !tem_latina(texto) {
        return Destino::Descarta;
    }
    if latino && estrangeiras(texto) >= 2 {
        return Destino::Descarta;
    }
    if propaganda(texto) {
        return Destino::Propaganda;
    }
    if latino && score < amb.min_line_score {
        return if score >= 0.35 && letras(texto) >= 3 {
            Destino::Fraca
        } else {
            Destino::Descarta
        };
    }
    Destino::Mantida
}

/// Retângulo do recorte de uma linha (`extract` de `readLines`): `[left, top, width, height]`.
pub fn recorte_linha(linha: &CaixaTexto, largura: f64, altura: f64) -> [f64; 4] {
    let left = linha.x1.floor();
    let top = linha.y1.floor();
    [
        left,
        top,
        max_js(1.0, min_js(largura - left, (linha.x2 - linha.x1).ceil())),
        max_js(1.0, min_js(altura - top, (linha.y2 - linha.y1).ceil())),
    ]
}

/// Letra estilizada: linha alta e larga lida com poucas letras pede a segunda leitura (§8.1).
pub fn precisa_estilizada(latino: bool, linha: &CaixaTexto, raw: &str) -> bool {
    let h = linha.y2 - linha.y1;
    latino
        && h >= 40.0
        && (letras_numeros(raw) as f64) < max_js(3.0, (linha.x2 - linha.x1) / max_js(1.0, h) * 1.2)
}

/// A segunda leitura vence quando tem mais letras que a primeira (e mais de duas).
pub fn estilizada_vence(retry: &str, raw: &str) -> bool {
    letras(retry) as f64 > max_js(letras_numeros(raw) as f64, 2.0)
}

/// Uma variante de `readStylizedLine`: as leituras das sublinhas (até 4) e o melhor texto até
/// agora. Devolve o texto novo quando ele passa a ser o melhor.
pub fn variante_estilizada(partes: &[(String, f64)], melhor: &str) -> Option<String> {
    let juntas: Vec<&str> = partes.iter().map(|(t, _)| t.as_str()).collect();
    let texto = normalizar(&juntas.join(" "));
    let n = letras(&texto);
    let soma = partes
        .iter()
        .fold(0.0, |s, (t, sc)| s + sc * tamanho(t) as f64);
    let tam = partes.iter().fold(0.0, |s, (t, _)| s + tamanho(t) as f64);
    let score = soma / max_js(1.0, tam);
    (n >= 4 && score >= 0.5 && tem_corrida_latina3(&texto) && n > letras(melhor)).then_some(texto)
}

/// Resultado de `readLines`: as linhas mantidas na ordem de leitura e as de propaganda.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Lidas {
    pub mantidas: Vec<Lida>,
    pub propaganda: Vec<usize>,
}

/// `readLines` (§8) sobre índices de `linhas`. `ler(i)` lê a linha `i` (texto cru e confiança);
/// `estilizada(i)` faz a segunda leitura da letra estilizada (§8.1).
// peculiaridade: um erro em qualquer leitura (modelo coreano ausente, recorte falho) descarta a
// linha em silêncio, como o `catch {}` da versão anterior do KOMA; no recorte inteiro o mesmo erro vira
// `ocr_error` (§22.7).
pub fn ler_linhas(
    linhas: &[CaixaTexto],
    lingua: &str,
    amb: &Ambiente,
    mut ler: impl FnMut(usize) -> Res<(String, f64)>,
    mut estilizada: impl FnMut(usize) -> Res<String>,
) -> Lidas {
    let latino = latina(lingua);
    let ordem: Vec<(usize, usize)> = fileiras_de_leitura(linhas)
        .into_iter()
        .enumerate()
        .flat_map(|(f, fileira)| fileira.into_iter().map(move |l| (l, f)))
        .collect();
    let mut lidas = Lidas::default();
    let mut fracas = Vec::new();
    for &(l, fileira) in &ordem {
        let Ok((mut raw, mut score)) = ler(l) else {
            continue;
        };
        if precisa_estilizada(latino, &linhas[l], &raw) {
            let Ok(retry) = estilizada(l) else { continue };
            if estilizada_vence(&retry, &raw) {
                raw = retry;
                score = 1.0;
            }
        }
        let item = Lida {
            linha: l,
            texto: trim(&raw).to_string(),
            score,
            fileira,
        };
        match destino_linha(&item.texto, score, latino, amb) {
            Destino::Descarta => {}
            Destino::Propaganda => lidas.propaganda.push(l),
            Destino::Fraca => fracas.push(item),
            Destino::Mantida => lidas.mantidas.push(item),
        }
    }
    let kept = &mut lidas.mantidas;
    if kept.iter().any(|i| i.score >= 0.8) {
        let alt = |i: &Lida| linhas[i.linha].y2 - linhas[i.linha].y1;
        let m = mediana(kept.iter().map(alt).collect()).unwrap_or(f64::NAN);
        let topo = min_lista(kept.iter().map(|i| linhas[i.linha].y1));
        let base = max_lista(kept.iter().map(|i| linhas[i.linha].y2));
        for item in fracas {
            let h = alt(&item);
            let l = &linhas[item.linha];
            if h >= m * 0.6 && h <= m * 1.6 && l.y1 <= base + m * 0.5 && l.y2 >= topo - m * 0.5 {
                kept.push(item);
            }
        }
        let pos = |i: &Lida| {
            ordem
                .iter()
                .position(|&(l, _)| l == i.linha)
                .map_or(-1.0, |p| p as f64)
        };
        ordenar_js(kept, |a, b| pos(a) - pos(b));
    }
    lidas
}

/// Bloco de texto fora dos balões (§7.3): passa se tem letras de fala, não é propaganda e a
/// letra não é miúda. `scores` e `alturas` são das linhas mantidas do bloco.
// peculiaridade: o `conf` do bloco livre é o maior score do grupo antes da divisão, então as
// partes de um mesmo grupo saem com o mesmo `conf` (§22.5); quem monta a página mantém isso.
pub fn parte_livre_aceita(
    texto: &str,
    scores: &[f64],
    alturas: &[f64],
    largura_pagina: f64,
) -> bool {
    let n = letras(texto);
    let curta = n >= 2 && texto.contains(['!', '?', '.']) && scores.iter().all(|&s| s >= 0.8);
    if n < 3 && !curta {
        return false;
    }
    if propaganda(texto) {
        return false;
    }
    // `undefined < x` é falso: sem linhas o bloco não cai neste filtro.
    let altura = mediana(alturas.to_vec()).unwrap_or(f64::NAN);
    altura.partial_cmp(&(largura_pagina * 0.026)) != Some(std::cmp::Ordering::Less)
}

// ---------- Caixas das linhas (§11, §12) ----------

/// `[x1, y1, x2, y2]`.
pub type Retangulo = [f64; 4];

fn intersecao(a: &Retangulo, b: &Retangulo) -> f64 {
    max_js(0.0, min_js(a[2], b[2]) - max_js(a[0], b[0]))
        * max_js(0.0, min_js(a[3], b[3]) - max_js(a[1], b[1]))
}

/// `overlapRatio`: interseção sobre a menor das duas áreas (sem limitar a 0).
pub fn overlap_ratio(a: &Retangulo, b: &Retangulo) -> f64 {
    intersecao(a, b)
        / max_js(
            1.0,
            min_js((a[2] - a[0]) * (a[3] - a[1]), (b[2] - b[0]) * (b[3] - b[1])),
        )
}

/// `lineArea`.
pub fn area_linha(l: &Retangulo) -> f64 {
    max_js(0.0, l[2] - l[0]) * max_js(0.0, l[3] - l[1])
}

/// `lineIou`.
pub fn iou_linha(a: &Retangulo, b: &Retangulo) -> f64 {
    let inter = intersecao(a, b);
    inter / max_js(1.0, area_linha(a) + area_linha(b) - inter)
}

/// `mergeLines`: linhas vistas em duas janelas viram uma só (fica a maior).
pub fn unir_linhas(linhas: &[Retangulo]) -> Vec<Retangulo> {
    let mut todas = linhas.to_vec();
    ordenar_js(&mut todas, |a, b| area_linha(b) - area_linha(a));
    let mut kept: Vec<Retangulo> = Vec::new();
    for l in todas {
        if kept.iter().any(|o| {
            iou_linha(o, &l) > 0.4 || intersecao(o, &l) / max_js(1.0, area_linha(&l)) > 0.7
        }) {
            continue;
        }
        kept.push(l);
    }
    ordenar_js(&mut kept, |a, b| ou_js(a[1] - b[1], a[0] - b[0]));
    kept
}

/// `roundLine`.
pub fn arredondar_linha(l: &CaixaTexto) -> Retangulo {
    [
        round_js(l.x1),
        round_js(l.y1),
        round_js(l.x2),
        round_js(l.y2),
    ]
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn contas_do_js() {
        assert_eq!(round_js(0.49999999999999994), 0.0);
        assert_eq!(round_js(-2.5), -2.0);
        assert_eq!(round_js(2.5), 3.0);
        assert!(round_js(-0.4).is_sign_negative());
        assert!(max_js(-0.0, 0.0).is_sign_positive());
        assert!(min_js(0.0, -0.0).is_sign_negative());
        assert!(max_js(1.0, f64::NAN).is_nan());
        assert_eq!(ou_js(0.0, 5.0), 5.0);
        assert_eq!(ou_js(f64::NAN, 5.0), 5.0);
        assert_eq!(ou_js(-1.0, 5.0), -1.0);
    }

    #[test]
    fn linguas() {
        assert!(latina("en") && latina("PT-br") && latina("tr"));
        assert!(!latina("eng") && !latina("ko") && !latina("") && !latina("auto"));
        assert!(coreana("ko") && coreana("KO-kr") && !coreana("kor"));
    }
}

/// Leitura das tabelas de `goldens/`: números vêm como texto (`String(v)` do JS) e buffers em
/// base64.
#[cfg(test)]
pub(crate) mod golden {
    use base64::Engine;
    use serde_json::Value;

    pub fn ler(texto: &str) -> Value {
        serde_json::from_str(texto).expect("tabela de referência")
    }

    pub fn lista(v: &Value) -> &Vec<Value> {
        v.as_array().unwrap_or_else(|| panic!("lista: {v}"))
    }

    pub fn n(v: &Value) -> f64 {
        let s = v.as_str().unwrap_or_else(|| panic!("número: {v}"));
        s.parse().unwrap_or_else(|_| panic!("número: {s}"))
    }

    pub fn ns(v: &Value) -> Vec<f64> {
        lista(v).iter().map(n).collect()
    }

    pub fn u(v: &Value) -> usize {
        n(v) as usize
    }

    pub fn us(v: &Value) -> Vec<usize> {
        lista(v).iter().map(u).collect()
    }

    pub fn s(v: &Value) -> &str {
        v.as_str().unwrap_or_else(|| panic!("texto: {v}"))
    }

    pub fn bytes(v: &Value) -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode(s(v))
            .expect("base64")
    }

    pub fn f32s(v: &Value) -> Vec<f32> {
        bytes(v)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect()
    }

    pub fn ret(v: &Value) -> [f64; 4] {
        let l = ns(v);
        [l[0], l[1], l[2], l[3]]
    }

    /// Mesmo número (NaN com NaN; `-0` e `0` são iguais, como no `String` do JS).
    pub fn igual(a: f64, b: f64) -> bool {
        a == b || (a.is_nan() && b.is_nan())
    }

    pub fn iguais(a: &[f64], b: &[f64]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| igual(*x, *y))
    }
}

#[cfg(test)]
mod goldens {
    use super::golden::*;
    use super::*;

    #[test]
    fn igual_ao_koma_atual() {
        let g = ler(include_str!("goldens/filtros.json"));
        let amb = Ambiente::padrao();
        for (i, c) in lista(&g["fala"]).iter().enumerate() {
            let out = e_fala(s(&c["raw"]), n(&c["score"]), s(&c["lang"]), &amb);
            assert_eq!(Some(out), c["out"].as_bool(), "fala {i}: {c}");
        }
        for (i, c) in lista(&g["mantido"]).iter().enumerate() {
            let lidas: Vec<Lida> = lista(&c["kept"])
                .iter()
                .map(|k| Lida {
                    linha: 0,
                    texto: s(&k["text"]).to_string(),
                    score: 0.0,
                    fileira: u(&k["row"]),
                })
                .collect();
            assert_eq!(texto_mantido(&lidas), s(&c["out"]), "mantido {i}");
        }
        for (i, c) in lista(&g["pares"]).iter().enumerate() {
            let (a, b) = (ret(&c["a"]), ret(&c["b"]));
            assert!(
                igual(overlap_ratio(&a, &b), n(&c["overlap"])),
                "overlap {i}"
            );
            assert!(igual(iou_linha(&a, &b), n(&c["iou"])), "iou {i}");
            assert!(igual(area_linha(&a), n(&c["area"])), "área {i}");
        }
        for (i, c) in lista(&g["unir"]).iter().enumerate() {
            let linhas: Vec<Retangulo> = lista(&c["lines"]).iter().map(ret).collect();
            let out: Vec<Vec<f64>> = unir_linhas(&linhas).iter().map(|l| l.to_vec()).collect();
            let esperado: Vec<Vec<f64>> = lista(&c["out"]).iter().map(ns).collect();
            assert!(
                out.len() == esperado.len() && out.iter().zip(&esperado).all(|(a, b)| iguais(a, b)),
                "unir {i}"
            );
        }
        for (i, c) in lista(&g["redondo"]).iter().enumerate() {
            let l = ns(&c["line"]);
            let caixa = CaixaTexto {
                x1: l[0],
                y1: l[1],
                x2: l[2],
                y2: l[3],
                score: l[4],
            };
            assert!(
                iguais(&arredondar_linha(&caixa), &ns(&c["out"])),
                "redondo {i}: {c}"
            );
        }
    }
}
