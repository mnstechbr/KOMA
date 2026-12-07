//! As entradas dos modelos (spec-reading §4.1, §5.2, §9.1, §16.1): pixels da página viram `f32`
//! planares. A conta é feita em `f64` e só então vira `f32`, como o `Float32Array` do JavaScript
//! guarda o resultado; assim os bits saem iguais aos da versão anterior do KOMA.

use super::pixels::{self, Origem};
use super::{ErroLeitura, Pixels, Res, recursos};
use crate::traducao::json_js;

/// Tensor de entrada `[1, 3, altura, largura]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Entrada {
    pub forma: [i64; 4],
    pub dados: Vec<f32>,
}

const MEDIA: [f64; 3] = [0.485, 0.456, 0.406];
const DESVIO: [f64; 3] = [0.229, 0.224, 0.225];

/// A conferência do `resize()` do sharp: inteiro positivo, senão o erro dele.
pub fn medida(nome: &str, x: f64) -> Res<u32> {
    if x.is_finite() && x.fract() == 0.0 && x > 0.0 && x <= f64::from(u32::MAX) {
        return Ok(x as u32);
    }
    Err(ErroLeitura(format!(
        "Expected positive integer for {nome} but received {} of type number",
        texto_numero(x)
    )))
}

/// `String(x)` de um número do JavaScript, como as mensagens do sharp o mostram.
pub(crate) fn texto_numero(x: f64) -> String {
    if x.is_nan() {
        "NaN".to_owned()
    } else if x.is_infinite() {
        if x > 0.0 { "Infinity" } else { "-Infinity" }.to_owned()
    } else {
        json_js::numero(x)
    }
}

/// `Math.round` do JavaScript: o empate sobe.
fn arredondar_js(x: f64) -> f64 {
    let baixo = x.floor();
    if x - baixo >= 0.5 { baixo + 1.0 } else { baixo }
}

/// `Math.max`/`Math.min` do JavaScript: NaN contamina (o `f64::max` do Rust o ignora).
fn max_js(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

fn min_js(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

/// RGB intercalado → três planos, cada valor por `f`.
fn planos(rgb: &Pixels, ordem: [usize; 3], f: impl Fn(usize, f64) -> f64) -> Vec<f32> {
    debug_assert_eq!(rgb.canais, 3);
    let plano = rgb.largura as usize * rgb.altura as usize;
    let mut saida = vec![0f32; 3 * plano];
    for (i, px) in rgb.dados.as_chunks::<3>().0.iter().take(plano).enumerate() {
        for c in 0..3 {
            saida[c * plano + i] = f(c, f64::from(px[ordem[c]])) as f32;
        }
    }
    saida
}

fn forma(rgb: &Pixels) -> [i64; 4] {
    [1, 3, i64::from(rgb.altura), i64::from(rgb.largura)]
}

/// DBNet: planos BGR com a média e o desvio do ImageNet.
pub fn tensor_dbnet(rgb: &Pixels) -> Entrada {
    let dados = planos(rgb, [2, 1, 0], |c, v| (v / 255.0 - MEDIA[c]) / DESVIO[c]);
    Entrada {
        forma: forma(rgb),
        dados,
    }
}

/// Reconhecedor: (v/255 − 0,5)/0,5.
pub fn tensor_reconhecedor(rgb: &Pixels) -> Entrada {
    Entrada {
        forma: forma(rgb),
        dados: planos(rgb, [0, 1, 2], |_, v| (v / 255.0 - 0.5) / 0.5),
    }
}

/// Tamanho da entrada do DBNet (§5.1): o lado maior até `LIMIT_SIDE`, múltiplos de 32.
pub fn tamanho_dbnet(largura: u32, altura: u32) -> Res<(u32, u32)> {
    let (l, a) = (f64::from(largura), f64::from(altura));
    let escala = min_js(1.0, recursos::limite_dbnet() / max_js(l, a));
    let w = max_js(32.0, arredondar_js(l * escala / 32.0) * 32.0);
    let h = max_js(32.0, arredondar_js(a * escala / 32.0) * 32.0);
    Ok((medida("width", w)?, medida("height", h)?))
}

/// `detectTextLines`: a página no tamanho de [`tamanho_dbnet`]; `largura`/`altura` são as da página.
pub fn entrada_dbnet(origem: Origem<'_>, largura: u32, altura: u32) -> Res<Entrada> {
    let (w, h) = tamanho_dbnet(largura, altura)?;
    Ok(tensor_dbnet(&pixels::abrir_redimensionar(origem, w, h)?))
}

/// `prepareRecognitionInput`: a linha em `largura`×`OCR_LINE_HEIGHT`. A largura vem da regra de
/// §9.1.1 (parte K).
pub fn entrada_reconhecedor(origem: Origem<'_>, largura: f64) -> Res<Entrada> {
    let w = medida("width", largura)?;
    let h = medida("height", recursos::altura_linha())?;
    Ok(tensor_reconhecedor(&pixels::redimensionar_linha(
        origem, w, h,
    )?))
}

/// `probePattern`: faixas escuras sobre fundo claro, parecidas com linhas de texto.
pub fn padrao_sonda(forma: [usize; 4]) -> Vec<f32> {
    let [_, _, altura, largura] = forma;
    let total: usize = forma.iter().product();
    (0..total)
        .map(|i| {
            let (x, y) = (i % largura, (i / largura) % altura);
            if (x >> 3) % 3 == 0 && (y >> 4) % 2 == 0 {
                0.05
            } else {
                0.95
            }
        })
        .collect()
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn medida_como_o_sharp() {
        assert_eq!(medida("width", 640.0), Ok(640));
        for (x, texto) in [
            (f64::NAN, "NaN"),
            (0.0, "0"),
            (-32.0, "-32"),
            (1.5, "1.5"),
            (f64::INFINITY, "Infinity"),
        ] {
            assert_eq!(
                medida("width", x).unwrap_err().0,
                format!("Expected positive integer for width but received {texto} of type number")
            );
        }
    }

    #[test]
    fn tamanho_dbnet_multiplo_de_32() {
        // Sem NODE_OCR_DET_LIMIT_SIDE no ambiente dos testes: 960.
        assert_eq!(tamanho_dbnet(800, 1200), Ok((640, 960)));
        assert_eq!(tamanho_dbnet(10, 10), Ok((32, 32)));
        // Escala 960/1200 = 0,8: 1000 × 0,8 = 800.
        assert_eq!(tamanho_dbnet(1000, 1200), Ok((800, 960)));
        // 48/32 = 1,5 sobe para 2 (empate do Math.round).
        assert_eq!(tamanho_dbnet(48, 48), Ok((64, 64)));
        assert_eq!(arredondar_js(-0.5), 0.0);
        assert_eq!(arredondar_js(0.499_999_999_999_999_94), 0.0);
    }

    #[test]
    fn tensores_planares() {
        let rgb = Pixels {
            dados: vec![0, 51, 255, 255, 102, 0],
            largura: 2,
            altura: 1,
            canais: 3,
        };
        let d = tensor_dbnet(&rgb);
        assert_eq!(d.forma, [1, 3, 1, 2]);
        // Plano 0 é o azul.
        assert_eq!(d.dados[0], ((1.0 - 0.485) / 0.229) as f32);
        assert_eq!(d.dados[1], ((0.0 - 0.485) / 0.229) as f32);
        let r = tensor_reconhecedor(&rgb);
        assert_eq!(r.dados[..2], [-1.0, 1.0]);
    }

    #[test]
    fn padrao_da_sonda() {
        let p = padrao_sonda([1, 3, 48, 384]);
        assert_eq!(p.len(), 3 * 48 * 384);
        assert_eq!(p[0], 0.05);
        assert_eq!(p[8], 0.95);
        assert_eq!(p[24], 0.05);
        assert_eq!(p[16 * 384], 0.95);
        assert_eq!(p[48 * 384], 0.05);
    }
}

/// Paridade com a referência: lê o despejo de `~/.cache/koma-rust/f5/j/dump/` (feito por um teste
/// descartável do vitest numa cópia da referência). Os pixels saem de outra biblioteca, então eles
/// e os tensores são conferidos com tolerância; as saídas dos modelos, bit a bit. Roda com
/// `--ignored`.
#[cfg(test)]
pub(crate) mod paridade {
    use std::path::PathBuf;

    use serde_json::Value;

    use super::*;
    use crate::leitura::pixels::Imagem;

    pub fn pasta() -> PathBuf {
        let casa = std::env::var_os("HOME").unwrap_or_default();
        PathBuf::from(casa).join(".cache/koma-rust/f5/j/dump")
    }

    /// O índice do despejo, ou `None` (com aviso) quando ele não existe.
    pub fn indice() -> Option<Value> {
        let Ok(texto) = std::fs::read_to_string(pasta().join("indice.json")) else {
            eprintln!(
                "pulado: sem o despejo da referência em {}",
                pasta().display()
            );
            return None;
        };
        Some(serde_json::from_str(&texto).unwrap())
    }

    pub fn bytes(nome: &str) -> Vec<u8> {
        std::fs::read(pasta().join(nome)).unwrap()
    }

    pub fn f32s(nome: &str) -> Vec<f32> {
        bytes(nome)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect()
    }

    pub fn n(v: &Value) -> u32 {
        v.as_u64().unwrap() as u32
    }

    /// Bits iguais? E a maior diferença quando não.
    pub fn comparar(a: &[f32], b: &[f32]) -> (bool, f64) {
        if a.len() != b.len() {
            return (false, f64::INFINITY);
        }
        let iguais = a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits());
        let maior = a
            .iter()
            .zip(b)
            .map(|(x, y)| (f64::from(*x) - f64::from(*y)).abs())
            .fold(0.0, f64::max);
        (iguais, maior)
    }

    /// Média da diferença absoluta, em níveis de pixel (0–255): os pixels saem de outra
    /// biblioteca que a da referência, então a conferência é de tolerância, não de bits.
    fn media(a: impl Iterator<Item = (f64, f64)>) -> f64 {
        let (soma, n) = a.fold((0.0, 0usize), |(s, n), (x, y)| (s + (x - y).abs(), n + 1));
        soma / n.max(1) as f64
    }

    /// Sem redimensionar (decodificar, recortar, cinza, limiar), só bordas de limiar mudam.
    pub const SEM_REDIM: f64 = 4.0;
    /// Com redimensionamento o filtro muda bordas finas (medido: tensores até ~3 níveis; a
    /// recuperação, que ainda estica o contraste, até ~13 numa página); ainda pega canal trocado,
    /// página sem girar ou recorte fora do lugar, que dão dezenas de níveis.
    pub const REDIM: f64 = 16.0;

    /// Pixels de 8 bits perto da referência: média até `niveis`.
    pub fn comparar_u8(a: &[u8], b: &[u8], niveis: f64) -> (bool, f64) {
        if a.len() != b.len() {
            return (false, f64::INFINITY);
        }
        let m = media(a.iter().zip(b).map(|(x, y)| (f64::from(*x), f64::from(*y))));
        (m <= niveis, m)
    }

    /// Tensor perto da referência: a média volta para níveis de pixel pela escala do tensor
    /// (1/(255·0,224) no DBNet, 2/255 no reconhecedor).
    pub fn perto(item: &str, a: &[f32], b: &[f32]) -> (bool, f64) {
        if a.len() != b.len() {
            return (false, f64::INFINITY);
        }
        let unidade = match item {
            "dbnet" => 1.0 / (255.0 * 0.224),
            _ => 2.0 / 255.0,
        };
        let m = media(a.iter().zip(b).map(|(x, y)| (f64::from(*x), f64::from(*y)))) / unidade;
        (m <= REDIM, m)
    }

    /// Pixels e canais de um PNG.
    fn png(b: &[u8]) -> (Vec<u8>, u8, u32, u32) {
        let i = image::load_from_memory_with_format(b, image::ImageFormat::Png).unwrap();
        (
            i.as_bytes().to_vec(),
            i.color().channel_count(),
            i.width(),
            i.height(),
        )
    }

    /// Compara a saída de uma cadeia `png()` com o PNG da referência (pelos pixels: os bytes do
    /// PNG não importam para quem lê).
    pub fn comparar_imagem(rust: &Imagem, referencia: &[u8], niveis: f64) -> (bool, f64) {
        let (dados, canais, w, h) = png(referencia);
        let (rd, rc, rw, rh) = match rust {
            Imagem::Pixels(p) => (p.dados.clone(), p.canais, p.largura, p.altura),
            Imagem::Png(b) => png(b),
        };
        if (canais, w, h) != (rc, rw, rh) {
            return (false, f64::INFINITY);
        }
        comparar_u8(&rd, &dados, niveis)
    }

    /// Entrada de um caso: o arquivo ou os pixels crus.
    pub struct Caso {
        pub nome: String,
        bytes: Option<Vec<u8>>,
        cru: Option<Pixels>,
        pub largura: u32,
        pub altura: u32,
    }

    impl Caso {
        pub fn de(c: &Value) -> Caso {
            let nome = c["nome"].as_str().unwrap().to_owned();
            if let Some(arquivo) = c["arquivo"].as_str() {
                let r = &c["rgb"];
                Caso {
                    nome,
                    bytes: Some(std::fs::read(arquivo).unwrap()),
                    cru: None,
                    largura: n(&r["largura"]),
                    altura: n(&r["altura"]),
                }
            } else {
                let r = &c["cru"];
                let p = Pixels {
                    dados: bytes(r["arquivo"].as_str().unwrap()),
                    largura: n(&r["largura"]),
                    altura: n(&r["altura"]),
                    canais: n(&r["canais"]) as u8,
                };
                Caso {
                    nome,
                    bytes: None,
                    largura: p.largura,
                    altura: p.altura,
                    cru: Some(p),
                }
            }
        }

        pub fn bytes(&self) -> Option<&[u8]> {
            self.bytes.as_deref()
        }

        pub fn origem(&self) -> Origem<'_> {
            match (&self.bytes, &self.cru) {
                (Some(b), _) => Origem::Bytes(b),
                (None, Some(p)) => Origem::Pixels(p),
                _ => unreachable!(),
            }
        }

        /// Os tensores de Rust do caso, com o arquivo da referência de cada um.
        pub fn tensores(&self, c: &Value) -> Vec<(String, Entrada, String)> {
            let mut v = vec![(
                "dbnet".to_owned(),
                entrada_dbnet(self.origem(), self.largura, self.altura).unwrap(),
                c["dbnet"]["arquivo"].as_str().unwrap().to_owned(),
            )];
            for (i, l) in c["linhas"].as_array().unwrap().iter().enumerate() {
                let r: Vec<u32> = l["rect"].as_array().unwrap().iter().map(n).collect();
                let recorte =
                    pixels::recortar_pagina(self.origem(), r[0], r[1], r[2], r[3]).unwrap();
                let e =
                    entrada_reconhecedor(recorte.origem(), l["largura"].as_f64().unwrap()).unwrap();
                v.push((
                    format!("rec l{i}"),
                    e,
                    l["rec"].as_str().unwrap().to_owned(),
                ));
            }
            v
        }
    }

    /// Uma linha da tabela de paridade.
    pub fn linha(falhas: &mut Vec<String>, caso: &str, item: &str, (igual, maior): (bool, f64)) {
        let marca = if igual { "ok" } else { "FALHA" };
        println!("| {caso} | {item} | {marca} | {maior} |");
        if !igual {
            falhas.push(format!("{caso} {item}: diferença {maior}"));
        }
    }

    #[test]
    #[ignore = "precisa do despejo da referência"]
    fn tensores_e_pixels_perto_da_referencia() {
        let Some(indice) = indice() else { return };
        let mut falhas = Vec::new();
        println!("| caso | item | resultado | diferença média (níveis) |");
        for c in indice["casos"].as_array().unwrap() {
            let caso = Caso::de(c);
            let nome = caso.nome.as_str();
            if let Some(b) = caso.bytes() {
                let rgb = pixels::decodificar_rgb(b).unwrap();
                let tam = (rgb.largura, rgb.altura, rgb.canais) == (caso.largura, caso.altura, 3);
                let (igual, maior) = comparar_u8(
                    &rgb.dados,
                    &bytes(c["rgb"]["arquivo"].as_str().unwrap()),
                    SEM_REDIM,
                );
                linha(&mut falhas, nome, "decodeRgb", (igual && tam, maior));
            }
            for (item, e, arquivo) in caso.tensores(c) {
                let (igual, maior) = perto(&item, &e.dados, &f32s(&arquivo));
                let forma = item != "dbnet"
                    || e.forma.iter().map(|&x| x as u64).eq(c["dbnet"]["forma"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|x| x.as_u64().unwrap()));
                linha(
                    &mut falhas,
                    nome,
                    &format!("tensor {item}"),
                    (igual && forma, maior),
                );
            }
            for (i, l) in c["linhas"].as_array().unwrap().iter().enumerate() {
                let r: Vec<u32> = l["rect"].as_array().unwrap().iter().map(n).collect();
                let recorte =
                    pixels::recortar_pagina(caso.origem(), r[0], r[1], r[2], r[3]).unwrap();
                let ref_png = bytes(l["recorte"].as_str().unwrap());
                linha(
                    &mut falhas,
                    nome,
                    &format!("recorte l{i}"),
                    comparar_imagem(&recorte, &ref_png, SEM_REDIM),
                );
                if i > 0 {
                    continue;
                }
                let g = pixels::cinza(recorte.origem()).unwrap();
                let rg = &l["cinza"];
                let tam = (g.largura, g.altura, u32::from(g.canais))
                    == (n(&rg["largura"]), n(&rg["altura"]), n(&rg["canais"]));
                let (igual, maior) =
                    comparar_u8(&g.dados, &bytes(rg["arquivo"].as_str().unwrap()), SEM_REDIM);
                linha(&mut falhas, nome, "cinza l0", (igual && tam, maior));
                let a = pixels::estilizada_a(recorte.origem()).unwrap();
                let ra = bytes(l["estilo_a"].as_str().unwrap());
                linha(
                    &mut falhas,
                    nome,
                    "estilizada A l0",
                    comparar_imagem(&a, &ra, SEM_REDIM),
                );
                let b = pixels::estilizada_b(recorte.origem()).unwrap();
                let rb = bytes(l["estilo_b"].as_str().unwrap());
                linha(
                    &mut falhas,
                    nome,
                    "estilizada B l0",
                    comparar_imagem(&b, &rb, SEM_REDIM),
                );
                let s: Vec<u32> = l["sub"]["rect"].as_array().unwrap().iter().map(n).collect();
                let sub = pixels::recortar(recorte.origem(), s[0], s[1], s[2], s[3]).unwrap();
                let rs = bytes(l["sub"]["arquivo"].as_str().unwrap());
                linha(
                    &mut falhas,
                    nome,
                    "sublinha l0",
                    comparar_imagem(&sub, &rs, SEM_REDIM),
                );
            }
            if let (Some(b), Some(rec)) = (caso.bytes(), c.get("recuperacao")) {
                let r: Vec<u32> = rec["rect"].as_array().unwrap().iter().map(n).collect();
                let img =
                    pixels::recuperacao(b, r[0], r[1], r[2], r[3], n(&rec["largura"])).unwrap();
                let rr = bytes(rec["arquivo"].as_str().unwrap());
                linha(
                    &mut falhas,
                    nome,
                    "recuperação",
                    comparar_imagem(&img, &rr, REDIM),
                );
            }
            if let (Some(b), Some(cor)) = (caso.bytes(), c.get("cor")) {
                let r: Vec<u32> = cor["rect"].as_array().unwrap().iter().map(n).collect();
                let p = pixels::amostra_cor(b, r[0], r[1], r[2], r[3]).unwrap();
                let rc = bytes(cor["arquivo"].as_str().unwrap());
                linha(
                    &mut falhas,
                    nome,
                    "amostra de cor",
                    comparar_u8(&p.dados, &rc, REDIM),
                );
            }
        }
        assert!(falhas.is_empty(), "diferenças: {falhas:#?}");
    }
}
