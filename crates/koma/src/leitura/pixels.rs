//! Pixels em Rust puro (D-028): o `image` decodifica, o `moxcms` passa o perfil de cor para sRGB e o
//! `fast_image_resize` redimensiona (Lanczos3 para reduzir, Catmull-Rom para ampliar). Cada função pública é uma cadeia do sharp no KOMA
//! atual (o comentário diz qual) e guarda o que ela fazia: orientação EXIF, alfa pré-multiplicado
//! ao redimensionar, cinza em luz linear, limiar, normalização em Lab e a máscara de nitidez. Os
//! bytes não saem iguais aos do libvips; a leitura foi medida contra ele (ver D-028).

use std::borrow::Cow;
use std::io::Cursor;
use std::sync::OnceLock;

use fast_image_resize as fr;
use image::{DynamicImage, ImageDecoder, ImageReader};

use super::{ErroLeitura, Pixels, Res};

/// `limitInputPixels` padrão do sharp (0x3FFF²).
pub const LIMITE_PADRAO: u64 = 0x3FFF * 0x3FFF;
/// `limitInputPixels` que o KOMA passa ao abrir páginas.
pub const LIMITE_PAGINA: u64 = 50_000_000;

/// O que entra numa cadeia: arquivo de imagem (`Buffer`) ou pixels já decodificados (`raw`).
#[derive(Debug, Clone, Copy)]
pub enum Origem<'a> {
    Bytes(&'a [u8]),
    Pixels(&'a Pixels),
}

/// O que sai de uma cadeia que termina em `png()`: os pixels, sem codificar. `Png` é um arquivo
/// que veio de fora (a área enviada pelo leitor de seção) e é aberto como qualquer outro.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Imagem {
    Pixels(Pixels),
    Png(Vec<u8>),
}

impl Imagem {
    pub fn origem(&self) -> Origem<'_> {
        match self {
            Imagem::Pixels(p) => Origem::Pixels(p),
            Imagem::Png(b) => Origem::Bytes(b),
        }
    }

    /// Largura e altura (o arquivo é lido só no cabeçalho).
    pub fn tamanho(&self) -> Res<(u32, u32)> {
        match self {
            Imagem::Pixels(p) => Ok((p.largura, p.altura)),
            Imagem::Png(b) => tamanho(b, LIMITE_PADRAO),
        }
    }
}

fn erro(texto: impl Into<String>) -> ErroLeitura {
    ErroLeitura(texto.into())
}

/// Abre o cabeçalho com as mensagens de erro do sharp e confere o limite de pixels.
fn decodificador(bytes: &[u8], limite: u64) -> Res<impl ImageDecoder + '_> {
    if bytes.is_empty() {
        return Err(erro("Input Buffer is empty"));
    }
    let leitor = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| erro(format!("Input buffer has corrupt header: {e}")))?;
    if leitor.format().is_none() {
        return Err(erro("Input buffer contains unsupported image format"));
    }
    let dec = leitor.into_decoder().map_err(|e| match e {
        image::ImageError::Unsupported(_) => erro("Input buffer contains unsupported image format"),
        e => erro(format!("Input buffer has corrupt header: {e}")),
    })?;
    let (w, h) = dec.dimensions();
    if limite > 0 && u64::from(w) * u64::from(h) > limite {
        return Err(erro("Input image exceeds pixel limit"));
    }
    Ok(dec)
}

/// O perfil de cor embutido para sRGB (intenção perceptual). Perfil inválido ou de outro tipo
/// (cinza, CMYK) é ignorado, como o sharp fazia.
fn para_srgb(p: &mut Pixels, icc: &[u8]) {
    use moxcms::{ColorProfile, Layout, RenderingIntent, TransformOptions};
    let Ok(origem) = ColorProfile::new_from_slice(icc) else {
        return;
    };
    let layout = if p.canais == 4 {
        Layout::Rgba
    } else {
        Layout::Rgb
    };
    let opcoes = TransformOptions {
        rendering_intent: RenderingIntent::Perceptual,
        ..TransformOptions::default()
    };
    let Ok(t) = origem.create_transform_8bit(layout, &ColorProfile::new_srgb(), layout, opcoes)
    else {
        return;
    };
    let mut saida = vec![0; p.dados.len()];
    if t.transform(&p.dados, &mut saida).is_ok() {
        p.dados = saida;
    }
}

/// Decodifica para RGB ou RGBA de 8 bits em sRGB, com a orientação EXIF quando `girar`.
fn decodificar(bytes: &[u8], limite: u64, girar: bool) -> Res<Pixels> {
    let mut dec = decodificador(bytes, limite)?;
    let orientacao = if girar { dec.orientation().ok() } else { None };
    let icc = dec.icc_profile().ok().flatten();
    let mut img = DynamicImage::from_decoder(dec).map_err(|e| erro(e.to_string()))?;
    if let Some(o) = orientacao {
        img.apply_orientation(o);
    }
    let (largura, altura) = (img.width(), img.height());
    let (dados, canais) = if img.color().has_alpha() {
        (img.into_rgba8().into_raw(), 4)
    } else {
        (img.into_rgb8().into_raw(), 3)
    };
    let mut p = Pixels {
        dados,
        largura,
        altura,
        canais,
    };
    if let Some(icc) = icc {
        para_srgb(&mut p, &icc);
    }
    Ok(p)
}

/// Pixels crus conferidos como o sharp confere; emprestados, sem cópia.
fn conferir(p: &Pixels, limite: u64) -> Res<()> {
    let precisa = u64::from(p.largura) * u64::from(p.altura) * u64::from(p.canais);
    if p.largura == 0
        || p.altura == 0
        || !(1..=4).contains(&p.canais)
        || (p.dados.len() as u64) < precisa
    {
        return Err(erro(
            "Expected width, height and channels for raw pixel input",
        ));
    }
    if limite > 0 && u64::from(p.largura) * u64::from(p.altura) > limite {
        return Err(erro("Input image exceeds pixel limit"));
    }
    Ok(())
}

/// `sharp::OpenInput`: arquivo decodificado ou pixels crus emprestados.
fn abrir(origem: Origem<'_>, limite: u64, girar: bool) -> Res<Cow<'_, Pixels>> {
    match origem {
        Origem::Bytes(b) => Ok(Cow::Owned(decodificar(b, limite, girar)?)),
        Origem::Pixels(p) => {
            conferir(p, limite)?;
            Ok(Cow::Borrowed(p))
        }
    }
}

/// `extract`: copia só a área pedida.
fn recortar_px(p: &Pixels, l: u32, t: u32, w: u32, h: u32) -> Res<Pixels> {
    let cabe = |a: u32, b: u32, lado: u32| a.checked_add(b).is_some_and(|f| f <= lado);
    if w == 0 || h == 0 || !cabe(l, w, p.largura) || !cabe(t, h, p.altura) {
        return Err(erro("extract_area: bad extract area"));
    }
    let c = p.canais as usize;
    let linha = p.largura as usize * c;
    let mut dados = Vec::with_capacity(w as usize * h as usize * c);
    for y in t as usize..(t + h) as usize {
        let ini = y * linha + l as usize * c;
        dados.extend_from_slice(&p.dados[ini..ini + w as usize * c]);
    }
    Ok(Pixels {
        dados,
        largura: w,
        altura: h,
        canais: p.canais,
    })
}

/// Cinza e cinza com alfa (pixels crus de 1 ou 2 canais) viram RGB e RGBA, como o sRGB do sharp.
fn colorir(p: Cow<'_, Pixels>) -> Cow<'_, Pixels> {
    if p.canais >= 3 {
        return p;
    }
    let alfa = p.canais == 2;
    let dados = p
        .dados
        .chunks_exact(p.canais as usize)
        .take(p.largura as usize * p.altura as usize)
        .flat_map(|px| {
            let v = [px[0], px[0], px[0], px.get(1).copied().unwrap_or(255)];
            v.into_iter().take(if alfa { 4 } else { 3 })
        })
        .collect();
    Cow::Owned(Pixels {
        dados,
        largura: p.largura,
        altura: p.altura,
        canais: if alfa { 4 } else { 3 },
    })
}

/// `removeAlpha`: descarta o canal, sem aplicar.
fn sem_alfa(p: Cow<'_, Pixels>) -> Pixels {
    if p.canais != 4 {
        return p.into_owned();
    }
    let dados = p
        .dados
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[r, g, b, _]| [r, g, b])
        .collect();
    Pixels {
        dados,
        largura: p.largura,
        altura: p.altura,
        canais: 3,
    }
}

/// Reamostra para `w`×`h` (Lanczos3 para reduzir, Catmull-Rom para ampliar); com alfa, as cores são pré-multiplicadas durante a conta.
fn redimensionar(p: Cow<'_, Pixels>, w: u32, h: u32) -> Res<Cow<'_, Pixels>> {
    if w == 0 || h == 0 {
        return Err(erro("resize: bad size"));
    }
    if (w, h) == (p.largura, p.altura) {
        return Ok(p);
    }
    let tipo = if p.canais == 4 {
        fr::PixelType::U8x4
    } else {
        fr::PixelType::U8x3
    };
    let falha = |e: &dyn std::fmt::Display| erro(format!("resize: {e}"));
    let (sx, sy) = (
        f64::from(w) / f64::from(p.largura),
        f64::from(h) / f64::from(p.altura),
    );
    // Como o `vips_resize`: Lanczos3 para reduzir; para ampliar, o bicúbico (Catmull-Rom) com a
    // amostra meio pixel de saída antes do centro e a borda repetida (medido contra o libvips).
    // shortcut: um filtro só para os dois eixos; um eixo amplia e o outro reduz quase nunca acontece.
    let ampliar = sx > 1.0 || sy > 1.0;
    let filtro = if ampliar {
        fr::FilterType::CatmullRom
    } else {
        fr::FilterType::Lanczos3
    };
    let desvio = |s: f64| if s > 1.0 { -0.5 / s } else { 0.0 };
    let (dados, largura, altura, borda) = if ampliar {
        (
            Cow::Owned(borda_repetida(&p, BORDA)),
            p.largura + 2 * BORDA,
            p.altura + 2 * BORDA,
            BORDA,
        )
    } else {
        (Cow::Borrowed(&p.dados[..]), p.largura, p.altura, 0)
    };
    let fonte = fr::images::ImageRef::new(largura, altura, &dados, tipo).map_err(|e| falha(&e))?;
    let mut destino = fr::images::Image::new(w, h, tipo);
    let opcoes = fr::ResizeOptions::new()
        .resize_alg(fr::ResizeAlg::Convolution(filtro))
        .crop(
            f64::from(borda) + desvio(sx),
            f64::from(borda) + desvio(sy),
            f64::from(p.largura),
            f64::from(p.altura),
        );
    fr::Resizer::new()
        .resize(&fonte, &mut destino, &opcoes)
        .map_err(|e| falha(&e))?;
    Ok(Cow::Owned(Pixels {
        dados: destino.into_vec(),
        largura: w,
        altura: h,
        canais: p.canais,
    }))
}

/// Margem que o Catmull-Rom alcança fora da imagem.
const BORDA: u32 = 2;

/// A imagem com `b` pixels a mais de cada lado, repetindo a borda (o `extend: copy` do libvips).
fn borda_repetida(p: &Pixels, b: u32) -> Vec<u8> {
    let (w, h, c) = (p.largura as usize, p.altura as usize, usize::from(p.canais));
    let b = b as usize;
    let mut v = Vec::with_capacity((w + 2 * b) * (h + 2 * b) * c);
    for y in 0..h + 2 * b {
        let linha = &p.dados[y.saturating_sub(b).min(h - 1) * w * c..][..w * c];
        for x in 0..w + 2 * b {
            let i = x.saturating_sub(b).min(w - 1) * c;
            v.extend_from_slice(&linha[i..i + c]);
        }
    }
    v
}

/// `resize` só com a largura (`fit: 'cover'`): a altura segue a proporção.
fn por_largura(largura: u32, altura: u32, alvo: u32) -> (u32, u32) {
    let f = (f64::from(largura) / f64::from(alvo)).min(f64::from(largura));
    (
        (f64::from(largura) / f).round().max(1.0) as u32,
        (f64::from(altura) / f).round().max(1.0) as u32,
    )
}

/// `resize(w, h)` com `fit: 'cover'`: reduz pelo lado que sobra menos e corta o centro.
fn cobrir(p: Cow<'_, Pixels>, w: u32, h: u32) -> Res<Pixels> {
    let (lw, lh) = (f64::from(p.largura), f64::from(p.altura));
    let f = (lw / f64::from(w)).min(lh / f64::from(h)).min(lw).min(lh);
    let (rw, rh) = (
        (lw / f).round().max(1.0) as u32,
        (lh / f).round().max(1.0) as u32,
    );
    let r = redimensionar(p, rw, rh)?;
    let (bw, bh) = (w.min(rw), h.min(rh));
    recortar_px(&r, (rw - bw).div_ceil(2), (rh - bh).div_ceil(2), bw, bh)
}

/// sRGB de 8 bits para luz linear.
fn linear() -> &'static [f32; 256] {
    static T: OnceLock<[f32; 256]> = OnceLock::new();
    T.get_or_init(|| {
        std::array::from_fn(|i| {
            let v = i as f32 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        })
    })
}

/// Luz linear para sRGB de 8 bits, arredondado e cortado.
fn srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let e = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (e * 255.0).round() as u8
}

/// O cinza do libvips (`colourspace b-w`): a luminância Rec. 709 em luz linear, de volta em sRGB.
fn luminancia(r: u8, g: u8, b: u8) -> u8 {
    static T: OnceLock<Vec<u8>> = OnceLock::new();
    // Tabela de 4096 degraus de luz linear: a volta ao sRGB fica sem `powf` por pixel.
    let tabela = T.get_or_init(|| (0..4096).map(|i| srgb(i as f32 / 4095.0)).collect());
    let l = linear();
    let y = 0.2126 * l[r as usize] + 0.7152 * l[g as usize] + 0.0722 * l[b as usize];
    tabela[(y * 4095.0).round().clamp(0.0, 4095.0) as usize]
}

/// `negate({ alpha: false })`.
fn negar(p: &mut Pixels) {
    let c = p.canais as usize;
    for px in p.dados.chunks_exact_mut(c) {
        for v in &mut px[..c.min(3)] {
            *v = 255 - *v;
        }
    }
}

/// `sharpen()` sem sigma: a máscara 3×3 (-1 em volta, 32 no meio, escala 24), bordas repetidas.
/// Sai arredondada e cortada em 0–255, como volta do `conv` do libvips em imagens de 8 bits.
/// shortcut: com alfa a máscara passa só nas cores, sem pré-multiplicar; recortes de páginas quase
/// nunca têm alfa. Pré-multiplicar se um dia vierem páginas transparentes.
fn nitidez(p: &Pixels) -> Vec<[f32; 3]> {
    let (w, h, c) = (p.largura as usize, p.altura as usize, p.canais as usize);
    let px = |x: usize, y: usize, k: usize| f32::from(p.dados[(y * w + x) * c + k]);
    let mut saida = Vec::with_capacity(w * h);
    for y in 0..h {
        let (y0, y1) = (y.saturating_sub(1), (y + 1).min(h - 1));
        for x in 0..w {
            let (x0, x1) = (x.saturating_sub(1), (x + 1).min(w - 1));
            saida.push(std::array::from_fn(|k| {
                let mut soma = 33.0 * px(x, y, k);
                for yy in [y0, y, y1] {
                    for xx in [x0, x, x1] {
                        soma -= px(xx, yy, k);
                    }
                }
                (soma / 24.0).round().clamp(0.0, 255.0)
            }));
        }
    }
    saida
}

/// Branco D65 do libvips.
const BRANCO: [f32; 3] = [0.950_47, 1.0, 1.088_83];

fn f_lab(t: f32) -> f32 {
    if t > 0.008_856 {
        t.cbrt()
    } else {
        7.787 * t + 16.0 / 116.0
    }
}

fn f_lab_inv(f: f32) -> f32 {
    if f > 0.206_893 {
        f * f * f
    } else {
        (f - 16.0 / 116.0) / 7.787
    }
}

/// sRGB em ponto flutuante (0–255, pode passar dos limites) para luz linear.
fn linear_f(v: f32) -> f32 {
    let v = v / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// `sharp::Normalise(image, 1, 99)`: estica o L de Lab entre os percentis 1 e 99, a e b ficam.
/// As cores chegam em ponto flutuante (a saída da `nitidez`) e são gravadas em `p`.
fn normalizar(p: &mut Pixels, cores: &[[f32; 3]]) {
    let c = p.canais as usize;
    // f(X), f(Y), f(Z) de cada pixel; L = 116·f(Y) − 16.
    let fs: Vec<[f32; 3]> = cores
        .iter()
        .map(|px| {
            let [r, g, b] = px.map(linear_f);
            let x = 0.412_456 * r + 0.357_576 * g + 0.180_437 * b;
            let y = 0.212_673 * r + 0.715_152 * g + 0.072_175 * b;
            let z = 0.019_334 * r + 0.119_192 * g + 0.950_304 * b;
            [
                f_lab(x / BRANCO[0]),
                f_lab(y / BRANCO[1]),
                f_lab(z / BRANCO[2]),
            ]
        })
        .collect();
    // `vips_percent`: histograma do L truncado para inteiro.
    let mut hist = [0usize; 256];
    for f in &fs {
        hist[(116.0 * f[1] - 16.0).clamp(0.0, 255.0) as usize] += 1;
    }
    let percentil = |pct: f64| {
        let alvo = (fs.len() as f64 * pct / 100.0) as usize;
        let mut soma = 0;
        hist.iter()
            .position(|&n| {
                soma += n;
                soma > alvo
            })
            .unwrap_or(255) as i32
    };
    let (min, max) = (percentil(1.0), percentil(99.0));
    if (max - min).abs() <= 1 {
        for (px, cor) in p.dados.chunks_exact_mut(c).zip(cores) {
            for k in 0..3 {
                px[k] = cor[k].round().clamp(0.0, 255.0) as u8;
            }
        }
        return;
    }
    let escala = 100.0 / (max - min) as f32;
    for (px, f) in p.dados.chunks_exact_mut(c).zip(fs) {
        let lab_l = 116.0 * f[1] - 16.0;
        // Mudar só o L desloca f(X), f(Y) e f(Z) pelo mesmo tanto.
        let d = ((lab_l - min as f32) * escala - lab_l) / 116.0;
        let [x, y, z] = [0, 1, 2].map(|i| f_lab_inv(f[i] + d) * BRANCO[i]);
        let r = 3.240_454 * x - 1.537_138 * y - 0.498_531 * z;
        let g = -0.969_266 * x + 1.876_011 * y + 0.041_556 * z;
        let b = 0.055_643 * x - 0.204_026 * y + 1.057_225 * z;
        px[0] = srgb(r);
        px[1] = srgb(g);
        px[2] = srgb(b);
    }
}

/// `decodeRgb`: `sharp(bytes).rotate().removeAlpha().toColourspace('srgb').raw()`.
pub fn decodificar_rgb(bytes: &[u8]) -> Res<Pixels> {
    Ok(sem_alfa(Cow::Owned(decodificar(
        bytes,
        LIMITE_PADRAO,
        true,
    )?)))
}

/// `openPixels(x).resize(w, h, { fit: 'fill' }).removeAlpha().toColourspace('srgb').raw()`: a
/// entrada do DBNet. Arquivo com limite de 50 milhões de pixels e orientação EXIF.
pub fn abrir_redimensionar(origem: Origem<'_>, largura: u32, altura: u32) -> Res<Pixels> {
    let (limite, girar) = match origem {
        Origem::Bytes(_) => (LIMITE_PAGINA, true),
        Origem::Pixels(_) => (LIMITE_PADRAO, false),
    };
    let p = colorir(abrir(origem, limite, girar)?);
    Ok(sem_alfa(redimensionar(p, largura, altura)?))
}

/// `sharp(linha).resize(w, h, { fit: 'fill' }).removeAlpha().toColourspace('srgb').raw()`: a
/// entrada do reconhecedor.
pub fn redimensionar_linha(origem: Origem<'_>, largura: u32, altura: u32) -> Res<Pixels> {
    let p = colorir(abrir(origem, LIMITE_PADRAO, false)?);
    Ok(sem_alfa(redimensionar(p, largura, altura)?))
}

/// `sharp(bytes, { limitInputPixels }).metadata()`: largura e altura do arquivo.
// peculiaridade: §22.2 — o tamanho sai sem aplicar a orientação EXIF, então para EXIF 5 a 8
// largura e altura ficam trocadas em relação aos pixels girados.
pub fn tamanho(bytes: &[u8], limite: u64) -> Res<(u32, u32)> {
    Ok(decodificador(bytes, limite)?.dimensions())
}

/// Recorte com as cores em sRGB (o alfa fica): a saída de `extract(...).png()`.
fn recorte(origem: Origem<'_>, limite: u64, girar: bool, r: [u32; 4]) -> Res<Imagem> {
    let p = abrir(origem, limite, girar)?;
    let [l, t, w, h] = r;
    Ok(Imagem::Pixels(
        colorir(Cow::Owned(recortar_px(&p, l, t, w, h)?)).into_owned(),
    ))
}

/// `openPixels(página).extract(...).png()`: o recorte de um balão.
pub fn recortar_pagina(origem: Origem<'_>, l: u32, t: u32, w: u32, h: u32) -> Res<Imagem> {
    let (limite, girar) = match origem {
        Origem::Bytes(_) => (LIMITE_PAGINA, true),
        Origem::Pixels(_) => (LIMITE_PADRAO, false),
    };
    recorte(origem, limite, girar, [l, t, w, h])
}

/// `sharp(recorte).extract(...).png()`: uma linha dentro do recorte.
pub fn recortar(origem: Origem<'_>, l: u32, t: u32, w: u32, h: u32) -> Res<Imagem> {
    recorte(origem, LIMITE_PADRAO, false, [l, t, w, h])
}

/// `sharp(recorte).greyscale().raw()`.
// peculiaridade: §22.3 — sai sempre com 1 canal: o alfa some sem ser aplicado.
pub fn cinza(origem: Origem<'_>) -> Res<Pixels> {
    let p = colorir(abrir(origem, LIMITE_PADRAO, false)?);
    let dados = p
        .dados
        .chunks_exact(p.canais as usize)
        .map(|px| luminancia(px[0], px[1], px[2]))
        .collect();
    Ok(Pixels {
        dados,
        largura: p.largura,
        altura: p.altura,
        canais: 1,
    })
}

/// `sharp(recorte).greyscale().threshold(150).negate({ alpha: false }).png()`.
// peculiaridade: §22.3 — o sharp inverte antes do cinza e do limiar (a ordem do pipeline, não a da
// chamada), e o limiar vale também para o canal alfa, que vira 0 ou 255.
pub fn estilizada_a(origem: Origem<'_>) -> Res<Imagem> {
    let mut p = colorir(abrir(origem, LIMITE_PADRAO, false)?).into_owned();
    let c = p.canais as usize;
    let limiar = |v: u8| if v >= 150 { 255 } else { 0 };
    for px in p.dados.chunks_exact_mut(c) {
        let v = limiar(luminancia(255 - px[0], 255 - px[1], 255 - px[2]));
        px[..3].fill(v);
        if c == 4 {
            px[3] = limiar(px[3]);
        }
    }
    Ok(Imagem::Pixels(p))
}

/// `sharp(recorte).negate({ alpha: false }).png()`.
pub fn estilizada_b(origem: Origem<'_>) -> Res<Imagem> {
    let mut p = colorir(abrir(origem, LIMITE_PADRAO, false)?).into_owned();
    negar(&mut p);
    Ok(Imagem::Pixels(p))
}

/// `sharp(bytes).extract(...).resize({ width }).normalize().sharpen().png()`: o recorte da
/// recuperação de balões vazios. Sem `rotate()`: a orientação EXIF é ignorada.
pub fn recuperacao(bytes: &[u8], l: u32, t: u32, w: u32, h: u32, largura: u32) -> Res<Imagem> {
    let p = decodificar(bytes, LIMITE_PADRAO, false)?;
    let p = recortar_px(&p, l, t, w, h)?;
    let (rw, rh) = por_largura(p.largura, p.altura, largura.max(1));
    let p = redimensionar(Cow::Owned(p), rw, rh)?;
    // A ordem do pipeline do sharp: nitidez antes de normalizar.
    let cores = nitidez(&p);
    let mut p = p.into_owned();
    normalizar(&mut p, &cores);
    Ok(Imagem::Pixels(p))
}

/// `sharp(bytes).extract(...).resize(24, 24).removeAlpha().toColourspace('srgb').raw()`: a
/// amostra das cores do balão (corta o centro, `fit: 'cover'`).
pub fn amostra_cor(bytes: &[u8], l: u32, t: u32, w: u32, h: u32) -> Res<Pixels> {
    let p = decodificar(bytes, LIMITE_PADRAO, false)?;
    let p = recortar_px(&p, l, t, w, h)?;
    Ok(sem_alfa(Cow::Owned(cobrir(Cow::Owned(p), 24, 24)?)))
}

#[cfg(test)]
mod testes {
    use super::*;

    fn png_rgba(w: u32, h: u32) -> (Vec<u8>, Vec<u8>) {
        let dados: Vec<u8> = (0..w * h * 4).map(|i| (i * 37 % 251) as u8).collect();
        let img = image::RgbaImage::from_raw(w, h, dados.clone()).unwrap();
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        (png, dados)
    }

    fn px(dados: Vec<u8>, largura: u32, altura: u32, canais: u8) -> Pixels {
        Pixels {
            dados,
            largura,
            altura,
            canais,
        }
    }

    #[test]
    fn cadeias_basicas() {
        let (png, rgba) = png_rgba(5, 3);
        let rgb = decodificar_rgb(&png).unwrap();
        let esperado: Vec<u8> = rgba.chunks(4).flat_map(|p| p[..3].to_vec()).collect();
        assert_eq!((rgb.largura, rgb.altura, rgb.canais), (5, 3, 3));
        assert_eq!(rgb.dados, esperado);
        assert_eq!(tamanho(&png, LIMITE_PAGINA).unwrap(), (5, 3));

        // O recorte guarda o alfa; pixels crus dão o mesmo que o PNG.
        let Imagem::Pixels(rec) = recortar(Origem::Bytes(&png), 1, 1, 3, 2).unwrap() else {
            panic!("recorte deveria vir em pixels")
        };
        assert_eq!((rec.largura, rec.altura, rec.canais), (3, 2, 4));
        assert_eq!(&rec.dados[..4], &rgba[(5 + 1) * 4..(5 + 1) * 4 + 4]);
        let cru = px(rgba.clone(), 5, 3, 4);
        assert_eq!(
            recortar(Origem::Pixels(&cru), 1, 1, 3, 2).unwrap(),
            Imagem::Pixels(rec)
        );
        assert!(recortar(Origem::Pixels(&cru), 3, 0, 3, 1).is_err());

        assert_eq!(cinza(Origem::Bytes(&png)).unwrap().canais, 1);
        let linha = redimensionar_linha(Origem::Bytes(&png), 16, 48).unwrap();
        assert_eq!((linha.largura, linha.altura, linha.canais), (16, 48, 3));
        assert_eq!(
            amostra_cor(&png, 0, 0, 5, 3).unwrap().dados.len(),
            24 * 24 * 3
        );
        let Imagem::Pixels(r) = recuperacao(&png, 0, 0, 4, 2, 8).unwrap() else {
            panic!()
        };
        assert_eq!((r.largura, r.altura), (8, 4));
    }

    #[test]
    fn erros_do_sharp() {
        assert_eq!(decodificar_rgb(&[]).unwrap_err().0, "Input Buffer is empty");
        assert_eq!(
            decodificar_rgb(b"nada de imagem aqui").unwrap_err().0,
            "Input buffer contains unsupported image format"
        );
        let (png, _) = png_rgba(5, 3);
        assert_eq!(
            tamanho(&png, 10).unwrap_err().0,
            "Input image exceeds pixel limit"
        );
        assert!(
            tamanho(&png[..20], 0)
                .unwrap_err()
                .0
                .starts_with("Input buffer has corrupt header: ")
        );
        // SVG não é lido (o libvips também o bloqueava para arquivos de fora).
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"/>"#;
        assert!(decodificar_rgb(svg).is_err());
    }

    #[test]
    fn formatos_das_paginas_abrem() {
        let rgb: Vec<u8> = (0..4 * 2 * 3).map(|i| (i * 29 % 251) as u8).collect();
        let img = image::RgbImage::from_raw(4, 2, rgb).unwrap();
        for formato in [
            image::ImageFormat::Jpeg,
            image::ImageFormat::Png,
            image::ImageFormat::WebP,
            image::ImageFormat::Gif,
        ] {
            let mut bytes = Vec::new();
            img.write_to(&mut Cursor::new(&mut bytes), formato).unwrap();
            let p = decodificar_rgb(&bytes).unwrap_or_else(|e| panic!("{formato:?}: {}", e.0));
            assert_eq!((p.largura, p.altura, p.canais), (4, 2, 3), "{formato:?}");
        }
    }

    #[test]
    fn redimensionar_preserva_cor_lisa_e_media() {
        // Cor lisa continua lisa (Lanczos3 soma 1); um degrau fica entre os dois lados.
        let lisa = px(vec![90; 40 * 30 * 3], 40, 30, 3);
        let r = abrir_redimensionar(Origem::Pixels(&lisa), 13, 7).unwrap();
        assert!(r.dados.iter().all(|&v| v == 90));
        let r = abrir_redimensionar(Origem::Pixels(&lisa), 97, 61).unwrap();
        assert!(r.dados.iter().all(|&v| v == 90));
        // Ampliar 2×: a saída x lê a entrada em x/2 − 0,5, como o libvips; o meio do degrau cai
        // exatamente na saída 4.
        let curto: Vec<u8> = [0u8, 0, 255, 255].iter().flat_map(|&v| [v; 3]).collect();
        let r = redimensionar_linha(Origem::Pixels(&px(curto, 4, 1, 3)), 8, 1).unwrap();
        let fileira: Vec<u8> = r.dados.iter().step_by(3).copied().collect();
        assert_eq!(fileira[..4], [0; 4]);
        assert_eq!(fileira[5..], [255; 3]);
        assert!(fileira[4].abs_diff(128) <= 1, "{fileira:?}");
        let degrau: Vec<u8> = (0..30)
            .flat_map(|_| (0..40).flat_map(|x| [if x < 20 { 0 } else { 255 }; 3]))
            .collect();
        let r = redimensionar_linha(Origem::Pixels(&px(degrau, 40, 30, 3)), 10, 30).unwrap();
        let fileira: Vec<u8> = r.dados[..30].iter().step_by(3).copied().collect();
        assert_eq!((fileira[0], fileira[9]), (0, 255));
        assert!(
            fileira.windows(2).all(|w| w[0] <= w[1].saturating_add(8)),
            "{fileira:?}"
        );
        // Cinza de 1 canal sai em RGB; alfa transparente não puxa a cor para o preto.
        let g = px(vec![200; 8 * 8], 8, 8, 1);
        let r = abrir_redimensionar(Origem::Pixels(&g), 4, 4).unwrap();
        assert_eq!((r.canais, r.dados[0]), (3, 200));
        let meio: Vec<u8> = (0..64)
            .flat_map(|i| [255, 0, 0, if i % 2 == 0 { 255 } else { 0 }])
            .collect();
        let r = abrir_redimensionar(Origem::Pixels(&px(meio, 8, 8, 4)), 4, 4).unwrap();
        assert!(
            r.dados.chunks(3).all(|p| p[0] > 240),
            "{:?}",
            &r.dados[..12]
        );
    }

    #[test]
    fn cobrir_corta_o_centro() {
        // 48×24 vira 48×24 → 24 de altura: 48×24, cortado no meio para 24×24.
        let dados: Vec<u8> = (0..24)
            .flat_map(|_| (0..48).flat_map(|x| [if (12..36).contains(&x) { 255 } else { 0 }; 3]))
            .collect();
        let p = cobrir(Cow::Owned(px(dados, 48, 24, 3)), 24, 24).unwrap();
        assert_eq!((p.largura, p.altura), (24, 24));
        assert!(p.dados.iter().all(|&v| v == 255));
        assert_eq!(por_largura(100, 50, 200), (200, 100));
    }

    #[test]
    fn cinza_em_luz_linear_e_limiar() {
        assert_eq!(luminancia(0, 0, 0), 0);
        assert_eq!(luminancia(255, 255, 255), 255);
        assert_eq!(luminancia(128, 128, 128), 128);
        // Vermelho puro: Y linear 0.2126 → 127 em sRGB (não 54, a média ponderada sem gama).
        assert_eq!(luminancia(255, 0, 0), 127);
        let p = px(vec![0, 0, 0, 255, 255, 255, 255, 0], 2, 1, 4);
        let Imagem::Pixels(a) = estilizada_a(Origem::Pixels(&p)).unwrap() else {
            panic!()
        };
        assert_eq!(a.dados, [255, 255, 255, 255, 0, 0, 0, 0]);
        let Imagem::Pixels(b) = estilizada_b(Origem::Pixels(&p)).unwrap() else {
            panic!()
        };
        assert_eq!(b.dados, [255, 255, 255, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn nitidez_e_normalizacao() {
        // Liso não muda com a máscara; um ponto claro sobre fundo escuro fica mais claro.
        let mut d = vec![100u8; 5 * 5 * 3];
        assert!(
            nitidez(&px(d.clone(), 5, 5, 3))
                .iter()
                .all(|c| *c == [100.0; 3])
        );
        d[(2 * 5 + 2) * 3..(2 * 5 + 2) * 3 + 3].fill(130);
        let n = nitidez(&px(d, 5, 5, 3));
        assert_eq!(n[2 * 5 + 2][0], 140.0);
        assert_eq!(n[2 * 5 + 1][0], 99.0); // (3200 - 830) / 24 = 98,75, arredondado como no libvips
        // Cinzas entre 80 e 160 se esticam até perto de preto e branco.
        let cinzas: Vec<u8> = (0..100)
            .flat_map(|i| [80 + (i * 80 / 99) as u8; 3])
            .collect();
        let cores: Vec<[f32; 3]> = cinzas.chunks(3).map(|c| [f32::from(c[0]); 3]).collect();
        let mut p = px(cinzas, 100, 1, 3);
        normalizar(&mut p, &cores);
        assert!(
            p.dados[0] < 10 && p.dados[297] > 245,
            "{} {}",
            p.dados[0],
            p.dados[297]
        );
        // Imagem lisa fica como está; o que a máscara jogou além de 255 é cortado.
        let mut lisa = px(vec![77; 12], 2, 2, 3);
        normalizar(&mut lisa, &[[77.0; 3], [77.0; 3], [77.4; 3], [76.6; 3]]);
        assert_eq!(lisa.dados, vec![77; 12]);
    }
}
