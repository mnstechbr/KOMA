//! Compara o desenho da página traduzida da versão anterior do KOMA com o do Rust, página a página e fala a
//! fala, para o dono julgar com os olhos e para os números ficarem no papel (Fase 6).
//!
//! Uso: `comparar_desenho [conjunto|manifest.json ...] [--paginas 0001,0007] [--sem-modelos]
//!       [--so-atual] [--atual PASTA] [--saida PASTA] [--placa]`
//!
//! - Conjuntos: `ingles`, `chines`, `manhwa`, `texto` (bench) e `dificeis` (do R). Sem nenhum,
//!   roda os quatro do bench. Um caminho de `manifest.json` também vale.
//! - O atual vem de `~/.cache/koma-rust/f6/ref/<conjunto>/` (com `--sem-modelos`, da subpasta
//!   `sem-modelos/`): `<nome>.png` ou `.jpg` (final), `<nome>.apagada.png`, `<nome>.diag.json`,
//!   `<nome>.mascara.png` e `<nome>.ms`, onde `<nome>` é o nome do arquivo da página sem a
//!   extensão. `--atual` troca essa pasta.
//! - `--so-atual` não desenha com o Rust: só `original | atual`.
//! - Saída em `~/.cache/koma-rust/f6/comparar/` (ou `--saida`), uma pasta por conjunto:
//!   - `<nome>.jpg`: `original | atual | rust` da página (em faixas se for muito alta);
//!   - `<nome>-fala<NN>.png`: o recorte da fala, apagada em cima e final embaixo;
//!   - `resumo.json` e `resumo.md`: os números.
//!
//! Como medimos (igual para os dois, sobre as imagens, não sobre o que cada um diz de si):
//! - **mancha**: pixels da região da fala (caixa e linhas, +16 px) que a página apagada mudou
//!   em mais de 24 (L1) em relação ao original, fora das letras (dilatadas 2 px), dividido pelos
//!   pixels de letra. As letras vêm de `<nome>.mascara.png` do atual quando existe; senão de uma
//!   regra de cor: dentro de cada linha, pixel cuja luminância difere em mais de 60 da mediana do
//!   anel de 4 px em volta da linha. Outras falas dentro da região também contam como mancha.
//! - **tinta fora do balão**: tinta = pixels que o final mudou em mais de 60 (L1) sobre a apagada,
//!   na região da fala (+24 px e +10%). O balão estimado sai do original: a cor dominante da
//!   área de apagar (linhas +45% da altura) sem as linhas; o miolo é o que se alcança por
//!   vizinhança de 4 dessa cor (L1 ≤ 60) a partir da área, e o balão é o miolo mais o que ele
//!   cerca (as letras). Contorno ou arte fora disso é "fora". Texto livre, fundo sem cor dominante
//!   (> 50%) ou miolo vazando pela borda da região (> 12%) usam a caixa (a união da caixa com as
//!   linhas, +2 px). Vale `miolo` ou `caixa` no JSON.
//! - **tamanho** e **overflow**: o que cada um declara no diagnóstico (`size`, `overflow`).
//! - **só um desenhou**: fala com diagnóstico (mesma caixa) em um e não no outro.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use image::imageops::{self, FilterType};
use image::{GrayImage, Rgb, RgbImage};
use koma::desenho::pagina::{Opcoes, decodificar, desenhar};
use koma::desenho::{Caixa, Item, Tela, Tipo};
use serde_json::{Value, json};

static FONTE: &[u8] = include_bytes!("../assets/fontes/NotoSans-Bold.ttf");
const LADO_MAX: u32 = 1980;
const FOLGA: u32 = 6;
const FAIXA_ROTULO: u32 = 22;

fn sair(m: impl std::fmt::Display) -> ! {
    eprintln!("comparar_desenho: {m}");
    std::process::exit(1)
}

fn casa() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| sair("sem HOME")))
}

// ---- entrada ----

struct PaginaBench {
    arquivo: String,
    nome: String,
    itens: Vec<Item>,
}

struct Manifesto {
    pasta: PathBuf,
    rotulo: String,
    paginas: Vec<PaginaBench>,
}

fn caixa(v: Option<&Value>) -> Option<Caixa> {
    let l = v?.as_array()?;
    let mut r = [0.0; 4];
    for (i, x) in l.iter().take(4).enumerate() {
        r[i] = x.as_f64()?;
    }
    (l.len() >= 4).then_some(r)
}

fn ler_manifesto(caminho: &Path) -> Manifesto {
    let v: Value = serde_json::from_str(
        &fs::read_to_string(caminho)
            .unwrap_or_else(|e| sair(format!("{}: {e}", caminho.display()))),
    )
    .unwrap_or_else(|e| sair(format!("{}: {e}", caminho.display())));
    let paginas = v["pages"]
        .as_array()
        .unwrap_or_else(|| sair("manifest sem `pages`"))
        .iter()
        .map(|p| {
            let arquivo = p["file"].as_str().unwrap_or_default().to_string();
            let nome = Path::new(&arquivo)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let itens = p["items"]
                .as_array()
                .map(|l| {
                    l.iter()
                        .map(|i| Item {
                            caixa: caixa(i.get("box")).unwrap_or_default(),
                            texto: i["text"].as_str().unwrap_or_default().into(),
                            origem: i["source"].as_str().unwrap_or_default().into(),
                            tipo: if i["kind"] == "text" {
                                Tipo::Texto
                            } else {
                                Tipo::Balao
                            },
                            linhas: i
                                .get("lines")
                                .and_then(Value::as_array)
                                .map(|l| l.iter().filter_map(|x| caixa(Some(x))).collect())
                                .unwrap_or_default(),
                            juntado: i["joined"].as_bool().unwrap_or(false),
                        })
                        .collect()
                })
                .unwrap_or_default();
            PaginaBench {
                arquivo,
                nome,
                itens,
            }
        })
        .collect();
    Manifesto {
        pasta: caminho.parent().unwrap_or(Path::new(".")).to_path_buf(),
        rotulo: v["label"].as_str().unwrap_or("manifesto").to_string(),
        paginas,
    }
}

/// O que a versão anterior do KOMA produziu para uma página.
#[derive(Default)]
struct Atual {
    final_: Option<RgbImage>,
    apagada: Option<RgbImage>,
    mascara: Option<GrayImage>,
    diag: Option<Vec<Value>>,
    ms: Option<f64>,
}

fn abrir(caminho: &Path) -> Option<image::DynamicImage> {
    image::open(caminho).ok()
}

fn ler_atual(pasta: &Path, nome: &str) -> Atual {
    let png = pasta.join(format!("{nome}.png"));
    let jpg = pasta.join(format!("{nome}.jpg"));
    let final_ = abrir(&png).or_else(|| abrir(&jpg)).map(|i| i.to_rgb8());
    let diag = fs::read_to_string(pasta.join(format!("{nome}.diag.json")))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| match v {
            Value::Array(l) => Some(l),
            Value::Object(o) => o.into_iter().find_map(|(_, v)| v.as_array().cloned()),
            _ => None,
        });
    Atual {
        final_,
        apagada: abrir(&pasta.join(format!("{nome}.apagada.png"))).map(|i| i.to_rgb8()),
        mascara: abrir(&pasta.join(format!("{nome}.mascara.png"))).map(|i| i.to_luma8()),
        diag,
        ms: fs::read_to_string(pasta.join(format!("{nome}.ms")))
            .ok()
            .and_then(|t| t.trim().parse().ok()),
    }
}

fn imagem(t: &Tela) -> RgbImage {
    RgbImage::from_raw(t.largura, t.altura, t.rgb.clone()).unwrap_or_else(|| sair("tela inválida"))
}

// ---- medidas ----

fn lum(p: &Rgb<u8>) -> f64 {
    0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
}

fn l1(a: &Rgb<u8>, b: &Rgb<u8>) -> i32 {
    (0..3)
        .map(|c| (i32::from(a[c]) - i32::from(b[c])).abs())
        .sum()
}

/// Retângulo `[x1, y1, x2, y2)` inteiro e dentro da imagem.
#[derive(Clone, Copy)]
struct Ret {
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
}

impl Ret {
    fn de(c: Caixa, margem: f64, l: u32, a: u32) -> Ret {
        let x1 = ((c[0] - margem).floor().max(0.0) as i32).min(l as i32 - 1);
        let y1 = ((c[1] - margem).floor().max(0.0) as i32).min(a as i32 - 1);
        Ret {
            x1,
            y1,
            x2: ((c[2] + margem).ceil().min(f64::from(l)) as i32).max(x1 + 1),
            y2: ((c[3] + margem).ceil().min(f64::from(a)) as i32).max(y1 + 1),
        }
    }
    fn l(&self) -> usize {
        (self.x2 - self.x1) as usize
    }
    fn a(&self) -> usize {
        (self.y2 - self.y1) as usize
    }
    fn indice(&self, x: i32, y: i32) -> usize {
        (y - self.y1) as usize * self.l() + (x - self.x1) as usize
    }
}

/// A união da caixa com as linhas.
fn uniao(item: &Item) -> Caixa {
    item.linhas.iter().fold(item.caixa, |u, l| {
        [
            u[0].min(l[0]),
            u[1].min(l[1]),
            u[2].max(l[2]),
            u[3].max(l[3]),
        ]
    })
}

fn altura_linha(item: &Item) -> f64 {
    let mut h: Vec<f64> = item.linhas.iter().map(|l| l[3] - l[1]).collect();
    h.sort_by(f64::total_cmp);
    h.get(h.len() / 2).copied().unwrap_or(12.0)
}

fn dilatar(m: &[bool], l: usize, a: usize, r: usize) -> Vec<bool> {
    let passo = |entrada: &[bool], horizontal: bool| -> Vec<bool> {
        let mut saida = vec![false; l * a];
        for y in 0..a {
            for x in 0..l {
                let (c, n) = if horizontal { (x, l) } else { (y, a) };
                let (de, ate) = (c.saturating_sub(r), (c + r).min(n - 1));
                saida[y * l + x] =
                    (de..=ate).any(|k| entrada[if horizontal { y * l + k } else { k * l + x }]);
            }
        }
        saida
    };
    passo(&passo(m, true), false)
}

/// A mancha (ver o cabeçalho): `None` quando falta a imagem apagada ou o tamanho não bate.
fn mancha(
    original: &RgbImage,
    apagada: &RgbImage,
    mascara: Option<&GrayImage>,
    item: &Item,
) -> Option<f64> {
    if apagada.dimensions() != original.dimensions() {
        return None;
    }
    let (l, a) = original.dimensions();
    let reg = Ret::de(uniao(item), 16.0, l, a);
    let mut letras = vec![false; reg.l() * reg.a()];
    match mascara.filter(|m| m.dimensions() == original.dimensions()) {
        Some(m) => {
            for y in reg.y1..reg.y2 {
                for x in reg.x1..reg.x2 {
                    letras[reg.indice(x, y)] = m.get_pixel(x as u32, y as u32)[0] > 127;
                }
            }
        }
        None => {
            for li in &item.linhas {
                let caixa = Ret::de(*li, 0.0, l, a);
                let anel = Ret::de(*li, 4.0, l, a);
                let mut anel_lum = Vec::new();
                for y in anel.y1..anel.y2 {
                    for x in anel.x1..anel.x2 {
                        let dentro = x >= caixa.x1 && x < caixa.x2 && y >= caixa.y1 && y < caixa.y2;
                        if !dentro {
                            anel_lum.push(lum(original.get_pixel(x as u32, y as u32)));
                        }
                    }
                }
                anel_lum.sort_by(f64::total_cmp);
                let mediana = anel_lum.get(anel_lum.len() / 2).copied().unwrap_or(255.0);
                for y in caixa.y1.max(reg.y1)..caixa.y2.min(reg.y2) {
                    for x in caixa.x1.max(reg.x1)..caixa.x2.min(reg.x2) {
                        if (lum(original.get_pixel(x as u32, y as u32)) - mediana).abs() > 60.0 {
                            letras[reg.indice(x, y)] = true;
                        }
                    }
                }
            }
        }
    }
    let total = letras.iter().filter(|b| **b).count().max(1);
    let perto = dilatar(&letras, reg.l(), reg.a(), 2);
    let mut mudou = 0usize;
    for y in reg.y1..reg.y2 {
        for x in reg.x1..reg.x2 {
            let (p, q) = (
                original.get_pixel(x as u32, y as u32),
                apagada.get_pixel(x as u32, y as u32),
            );
            if l1(p, q) > 24 && !perto[reg.indice(x, y)] {
                mudou += 1;
            }
        }
    }
    Some(mudou as f64 / total as f64)
}

/// Quanto da tinta do final (sobre a apagada) cai fora do balão estimado, e como estimou.
fn tinta_fora(
    original: &RgbImage,
    apagada: &RgbImage,
    final_: &RgbImage,
    item: &Item,
) -> Option<(f64, &'static str)> {
    if apagada.dimensions() != original.dimensions() || final_.dimensions() != original.dimensions()
    {
        return None;
    }
    let (l, a) = original.dimensions();
    let u = uniao(item);
    let lh = altura_linha(item);
    let tamanho = (u[2] - u[0]).max(u[3] - u[1]);
    let reg = Ret::de(u, 24.0 + tamanho * 0.1, l, a);
    let mut tinta = vec![false; reg.l() * reg.a()];
    let mut total = 0usize;
    for y in reg.y1..reg.y2 {
        for x in reg.x1..reg.x2 {
            if l1(
                apagada.get_pixel(x as u32, y as u32),
                final_.get_pixel(x as u32, y as u32),
            ) > 60
            {
                tinta[reg.indice(x, y)] = true;
                total += 1;
            }
        }
    }
    if total == 0 {
        return Some((0.0, "sem tinta"));
    }
    // A área de apagar, sem as linhas.
    let pad = (lh * 0.45).round().max(4.0);
    let linhas = Ret::de(
        item.linhas
            .iter()
            .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |u, l| {
                [
                    u[0].min(l[0]),
                    u[1].min(l[1]),
                    u[2].max(l[2]),
                    u[3].max(l[3]),
                ]
            }),
        pad,
        l,
        a,
    );
    let em_linha = |x: i32, y: i32| {
        item.linhas.iter().any(|li| {
            f64::from(x) >= li[0]
                && f64::from(x) <= li[2]
                && f64::from(y) >= li[1]
                && f64::from(y) <= li[3]
        })
    };
    let mut baldes: HashMap<u16, (usize, [u64; 3])> = HashMap::new();
    let mut amostra = 0usize;
    for y in linhas.y1.max(reg.y1)..linhas.y2.min(reg.y2) {
        for x in linhas.x1.max(reg.x1)..linhas.x2.min(reg.x2) {
            if em_linha(x, y) {
                continue;
            }
            let p = original.get_pixel(x as u32, y as u32);
            let chave =
                u16::from(p[0] >> 3) << 10 | u16::from(p[1] >> 3) << 5 | u16::from(p[2] >> 3);
            let e = baldes.entry(chave).or_default();
            e.0 += 1;
            for c in 0..3 {
                e.1[c] += u64::from(p[c]);
            }
            amostra += 1;
        }
    }
    let dominante = baldes.values().max_by_key(|(n, _)| *n);
    let fora_da_caixa = || {
        let c = Ret::de(u, 2.0, l, a);
        let fora = (reg.y1..reg.y2)
            .flat_map(|y| (reg.x1..reg.x2).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                tinta[reg.indice(x, y)] && !(x >= c.x1 && x < c.x2 && y >= c.y1 && y < c.y2)
            })
            .count();
        Some((fora as f64 / total as f64, "caixa"))
    };
    let Some(&(n, soma)) = dominante else {
        return fora_da_caixa();
    };
    if item.tipo != Tipo::Balao || (n as f64) <= amostra as f64 * 0.5 {
        return fora_da_caixa();
    }
    let fundo = Rgb([
        (soma[0] / n as u64) as u8,
        (soma[1] / n as u64) as u8,
        (soma[2] / n as u64) as u8,
    ]);
    let parecido = |x: i32, y: i32| l1(original.get_pixel(x as u32, y as u32), &fundo) <= 60;
    let (rl, ra) = (reg.l(), reg.a());
    let mut dentro = vec![false; rl * ra];
    let mut fila = Vec::new();
    for y in linhas.y1.max(reg.y1)..linhas.y2.min(reg.y2) {
        for x in linhas.x1.max(reg.x1)..linhas.x2.min(reg.x2) {
            if parecido(x, y) && !dentro[reg.indice(x, y)] {
                dentro[reg.indice(x, y)] = true;
                fila.push((x, y));
            }
        }
    }
    let vizinhos = |x: i32, y: i32| [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)];
    while let Some((x, y)) = fila.pop() {
        for (nx, ny) in vizinhos(x, y) {
            if nx >= reg.x1 && nx < reg.x2 && ny >= reg.y1 && ny < reg.y2 {
                let i = reg.indice(nx, ny);
                if !dentro[i] && parecido(nx, ny) {
                    dentro[i] = true;
                    fila.push((nx, ny));
                }
            }
        }
    }
    let borda = |x: i32, y: i32| x == reg.x1 || x == reg.x2 - 1 || y == reg.y1 || y == reg.y2 - 1;
    let mut n_borda = 0usize;
    let mut vazou = 0usize;
    for y in reg.y1..reg.y2 {
        for x in reg.x1..reg.x2 {
            if borda(x, y) {
                n_borda += 1;
                vazou += usize::from(dentro[reg.indice(x, y)]);
            }
        }
    }
    if vazou as f64 > n_borda as f64 * 0.12 {
        return fora_da_caixa();
    }
    // O que não é miolo e alcança a borda da região pelo caminho de fora está fora do balão.
    let mut fora = vec![false; rl * ra];
    for y in reg.y1..reg.y2 {
        for x in reg.x1..reg.x2 {
            let i = reg.indice(x, y);
            if borda(x, y) && !dentro[i] && !fora[i] {
                fora[i] = true;
                fila.push((x, y));
            }
        }
    }
    while let Some((x, y)) = fila.pop() {
        for (nx, ny) in vizinhos(x, y) {
            if nx >= reg.x1 && nx < reg.x2 && ny >= reg.y1 && ny < reg.y2 {
                let i = reg.indice(nx, ny);
                if !dentro[i] && !fora[i] {
                    fora[i] = true;
                    fila.push((nx, ny));
                }
            }
        }
    }
    let n = (0..rl * ra).filter(|&i| tinta[i] && fora[i]).count();
    Some((n as f64 / total as f64, "miolo"))
}

// ---- imagens ----

fn rotulo(img: &mut RgbImage, x: i32, y: i32, texto: &str, tamanho: f32) {
    let fonte = FontRef::try_from_slice(FONTE).unwrap_or_else(|e| sair(e));
    let escala = PxScale::from(tamanho);
    let medida = fonte.as_scaled(escala);
    let mut cx = x as f32;
    let base = y as f32 + medida.ascent();
    for c in texto.chars() {
        let mut g = medida.scaled_glyph(c);
        g.position = ab_glyph::point(cx, base);
        let avanco = medida.h_advance(g.id);
        if let Some(contorno) = fonte.outline_glyph(g.clone()) {
            let b = contorno.px_bounds();
            contorno.draw(|gx, gy, cobertura| {
                let (px, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                if px >= 0 && py >= 0 && (px as u32) < img.width() && (py as u32) < img.height() {
                    let p = img.get_pixel_mut(px as u32, py as u32);
                    for c in 0..3 {
                        p[c] = (f32::from(p[c]) * (1.0 - cobertura) + 255.0 * cobertura) as u8;
                    }
                }
            });
        }
        cx += avanco;
    }
}

/// Recorte `[x1,y1,x2,y2)`, com cinza onde a imagem não alcança.
fn recorte(img: Option<&RgbImage>, r: Ret) -> RgbImage {
    let mut saida = RgbImage::from_pixel(r.l() as u32, r.a() as u32, Rgb([70, 70, 70]));
    if let Some(img) = img {
        for y in r.y1.max(0)..r.y2.min(img.height() as i32) {
            for x in r.x1.max(0)..r.x2.min(img.width() as i32) {
                saida.put_pixel(
                    (x - r.x1) as u32,
                    (y - r.y1) as u32,
                    *img.get_pixel(x as u32, y as u32),
                );
            }
        }
    }
    saida
}

/// Colunas lado a lado, cada uma com o rótulo em cima, e linhas de colunas empilhadas.
fn montar(linhas: &[Vec<(&str, RgbImage)>], escala: f32) -> RgbImage {
    let ajustar = |i: &RgbImage| -> RgbImage {
        if (escala - 1.0).abs() < 1e-3 {
            return i.clone();
        }
        let (l, a) = (
            ((i.width() as f32 * escala).round() as u32).max(1),
            ((i.height() as f32 * escala).round() as u32).max(1),
        );
        imageops::resize(
            i,
            l,
            a,
            if escala > 1.0 {
                FilterType::CatmullRom
            } else {
                FilterType::Triangle
            },
        )
    };
    let celulas: Vec<Vec<(&str, RgbImage)>> = linhas
        .iter()
        .map(|l| l.iter().map(|(n, i)| (*n, ajustar(i))).collect())
        .collect();
    let largura = celulas
        .iter()
        .map(|l| l.iter().map(|(_, i)| i.width() + FOLGA).sum::<u32>())
        .max()
        .unwrap_or(1);
    let altura: u32 = celulas
        .iter()
        .map(|l| FAIXA_ROTULO + l.iter().map(|(_, i)| i.height()).max().unwrap_or(0) + FOLGA)
        .sum();
    let mut tela = RgbImage::from_pixel(largura, altura, Rgb([30, 30, 30]));
    let mut y = 0;
    for linha in &celulas {
        let mut x = 0;
        let h = linha.iter().map(|(_, i)| i.height()).max().unwrap_or(0);
        for (nome, i) in linha {
            rotulo(&mut tela, x as i32 + 4, y as i32 + 3, nome, 15.0);
            imageops::replace(&mut tela, i, i64::from(x), i64::from(y + FAIXA_ROTULO));
            x += i.width() + FOLGA;
        }
        y += FAIXA_ROTULO + h + FOLGA;
    }
    tela
}

fn gravar_jpeg(img: &RgbImage, caminho: &Path) {
    let mut f =
        fs::File::create(caminho).unwrap_or_else(|e| sair(format!("{}: {e}", caminho.display())));
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut f, 92)
        .encode(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgb8,
        )
        .unwrap_or_else(|e| sair(e));
}

// ---- o diagnóstico do atual ----

fn mesma_caixa(v: &Value, c: Caixa) -> bool {
    caixa(v.get("box")).is_some_and(|b| b.iter().zip(c).all(|(x, y)| (x - y).abs() < 0.5))
}

fn numero(v: Option<&Value>) -> Value {
    v.cloned().unwrap_or(Value::Null)
}

fn arredondar(x: f64) -> Value {
    json!((x * 1000.0).round() / 1000.0)
}

fn opcional(x: Option<f64>) -> Value {
    x.map_or(Value::Null, arredondar)
}

// ---- uma página ----

struct Resultado {
    json: Value,
    linhas_md: Vec<String>,
    manchas: (Vec<f64>, Vec<f64>),
}

#[allow(clippy::too_many_arguments)]
fn pagina(
    conjunto: &str,
    m: &Manifesto,
    p: &PaginaBench,
    atual_dir: &Path,
    saida: &Path,
    so_atual: bool,
    sem_modelos: bool,
) -> Option<Resultado> {
    let bytes = fs::read(m.pasta.join(&p.arquivo)).ok()?;
    let tela = decodificar(&bytes)
        .map_err(|e| eprintln!("{}: {e}", p.arquivo))
        .ok()?;
    let original = imagem(&tela);
    let atual = ler_atual(atual_dir, &p.nome);
    let mut rust = None;
    if !so_atual {
        let t = Instant::now();
        let d = desenhar(
            tela.clone(),
            &p.itens,
            &Opcoes {
                modelos: !sem_modelos,
                letras: true,
                guardar_apagada: true,
            },
        );
        rust = Some((d, t.elapsed().as_secs_f64() * 1000.0));
    }
    let rust_final = rust.as_ref().map(|(d, _)| imagem(&d.tela));
    let rust_apagada = rust
        .as_ref()
        .and_then(|(d, _)| d.apagada.as_ref().map(imagem));
    let (l, a) = original.dimensions();

    // Visão da página, em faixas quando é alta.
    let mut colunas: Vec<(&str, &RgbImage)> = vec![("original", &original)];
    if let Some(i) = &atual.final_ {
        colunas.push(("atual", i));
    }
    if let Some(i) = &rust_final {
        colunas.push(("rust", i));
    }
    let escala = (f64::from(LADO_MAX)
        / (f64::from(l) * colunas.len() as f64 + f64::from(FOLGA) * colunas.len() as f64))
        .min(1.0) as f32;
    let faixa = ((f64::from(LADO_MAX) - f64::from(FAIXA_ROTULO)) / f64::from(escala))
        .floor()
        .max(1.0) as u32;
    let faixas = a.div_ceil(faixa).max(1);
    for f in 0..faixas {
        let r = Ret {
            x1: 0,
            y1: (f * faixa) as i32,
            x2: l as i32,
            y2: ((f + 1) * faixa).min(a) as i32,
        };
        let linha: Vec<(&str, RgbImage)> = colunas
            .iter()
            .map(|(n, i)| (*n, recorte(Some(i), r)))
            .collect();
        let nome = if faixas == 1 {
            format!("{}.jpg", p.nome)
        } else {
            format!("{}-faixa{:02}.jpg", p.nome, f + 1)
        };
        gravar_jpeg(&montar(&[linha], escala), &saida.join(nome));
    }

    // Por fala.
    let mut itens_json = Vec::new();
    let mut linhas_md = Vec::new();
    let (mut ma, mut mr) = (Vec::new(), Vec::new());
    for (n, item) in p.itens.iter().enumerate() {
        let diag_atual = atual
            .diag
            .as_ref()
            .and_then(|d| d.iter().find(|v| mesma_caixa(v, item.caixa)));
        let desenhada_atual = atual.diag.as_ref().map(|_| diag_atual.is_some());
        let diag_rust = rust.as_ref().and_then(|(d, _)| {
            d.desenhadas
                .iter()
                .position(|&i| i == n)
                .map(|k| &d.diagnosticos[k])
        });
        let desenhada_rust = rust.as_ref().map(|_| diag_rust.is_some());
        let medir =
            |apagada: Option<&RgbImage>, final_: Option<&RgbImage>, mascara: Option<&GrayImage>| {
                (
                    apagada.and_then(|e| mancha(&original, e, mascara, item)),
                    apagada
                        .zip(final_)
                        .and_then(|(e, f)| tinta_fora(&original, e, f, item)),
                )
            };
        // As duas manchas usam a mesma máscara (a do atual, se houver).
        let (mancha_a, fora_a) = medir(
            atual.apagada.as_ref(),
            atual.final_.as_ref(),
            atual.mascara.as_ref(),
        );
        let (mancha_r, fora_r) = medir(
            rust_apagada.as_ref(),
            rust_final.as_ref(),
            atual.mascara.as_ref(),
        );
        if let (Some(x), Some(y), Some(_), Some(_)) =
            (mancha_a, mancha_r, desenhada_atual, desenhada_rust)
        {
            ma.push(x);
            mr.push(y);
        }
        let so_um = match (desenhada_atual, desenhada_rust) {
            (Some(x), Some(y)) if x != y => Some(if x { "só o atual" } else { "só o rust" }),
            _ => None,
        };
        let balao = fora_a.or(fora_r).map(|(_, m)| m);
        itens_json.push(json!({
            "indice": n,
            "box": item.caixa,
            "tipo": if item.tipo == Tipo::Texto { "text" } else { "balloon" },
            "juntada": item.juntado,
            "origem": item.origem,
            "so_um_desenhou": so_um,
            "balao_estimado": balao,
            "atual": {
                "desenhada": desenhada_atual,
                "method": numero(diag_atual.and_then(|v| v.get("method"))),
                "size": numero(diag_atual.and_then(|v| v.get("size"))),
                "overflow": numero(diag_atual.and_then(|v| v.get("overflow"))),
                "residue": numero(diag_atual.and_then(|v| v.get("residue"))),
                "repainted": numero(diag_atual.and_then(|v| v.get("repainted"))),
                "border": numero(diag_atual.and_then(|v| v.get("border"))),
                "mancha": opcional(mancha_a),
                "tinta_fora": opcional(fora_a.map(|(x, _)| x)),
            },
            "rust": {
                "desenhada": desenhada_rust,
                "method": diag_rust.and_then(|d| d.metodo).map_or(Value::Null, |m| json!(m.nome())),
                "size": diag_rust.map_or(Value::Null, |d| json!(d.size)),
                "overflow": diag_rust.map_or(Value::Null, |d| arredondar(d.overflow)),
                "residue": diag_rust.map_or(Value::Null, |d| arredondar(d.residue)),
                "repainted": diag_rust.map_or(Value::Null, |d| arredondar(d.repainted)),
                "border": diag_rust.map_or(Value::Null, |d| arredondar(d.border)),
                "mancha_declarada": diag_rust.map_or(Value::Null, |d| arredondar(d.mancha)),
                "mancha": opcional(mancha_r),
                "tinta_fora": opcional(fora_r.map(|(x, _)| x)),
            },
        }));
        let f = |x: Option<f64>| x.map_or("-".to_string(), |x| format!("{x:.2}"));
        let tam = |v: Option<&Value>| {
            v.and_then(Value::as_f64)
                .map_or("-".into(), |x| format!("{x:.0}"))
        };
        linhas_md.push(format!(
            "| {} | {n} | {} | {:?} | {} {} {} {} | {} {} {} {} | {} |",
            p.nome,
            if item.tipo == Tipo::Texto {
                "texto"
            } else {
                "balão"
            },
            item.caixa.map(|x| x as i64),
            tam(diag_atual.and_then(|v| v.get("size"))),
            f(diag_atual
                .and_then(|v| v.get("overflow"))
                .and_then(Value::as_f64)),
            f(mancha_a),
            f(fora_a.map(|(x, _)| x)),
            diag_rust.map_or("-".into(), |d| format!("{:.0}", d.size)),
            diag_rust.map_or("-".into(), |d| format!("{:.2}", d.overflow)),
            f(mancha_r),
            f(fora_r.map(|(x, _)| x)),
            so_um.unwrap_or(""),
        ));

        // Recorte da fala: apagada em cima, final embaixo.
        let u = uniao(item);
        let margem = 24.0f64.max((u[2] - u[0]).max(u[3] - u[1]) * 0.25);
        let r = Ret::de(u, margem, l, a);
        let amplia = if r.l() < 500 && r.a() < 300 { 2.0 } else { 1.0 };
        let largura_max = f64::from(LADO_MAX) / (colunas.len() as f64 + 0.0) - f64::from(FOLGA);
        let escala = (amplia as f64)
            .min(largura_max / r.l() as f64)
            .min(f64::from(LADO_MAX) / 2.0 / r.a() as f64) as f32;
        let celula = |n: &'static str, i: Option<&RgbImage>| (n, recorte(i, r));
        let mut cima = vec![celula("original", Some(&original))];
        let mut baixo = vec![celula("original", Some(&original))];
        if atual.final_.is_some() || atual.apagada.is_some() {
            cima.push(celula("atual, apagada", atual.apagada.as_ref()));
            baixo.push(celula("atual, final", atual.final_.as_ref()));
        }
        if rust.is_some() {
            cima.push(celula("rust, apagada", rust_apagada.as_ref()));
            baixo.push(celula("rust, final", rust_final.as_ref()));
        }
        let imagem = montar(&[cima, baixo], escala.max(0.05));
        let _ = imagem.save(saida.join(format!("{}-fala{n:02}.png", p.nome)));
    }

    let json = json!({
        "arquivo": p.arquivo,
        "nome": p.nome,
        "largura": l,
        "altura": a,
        "conjunto": conjunto,
        "atual": { "ms": atual.ms, "imagem": atual.final_.is_some(), "apagada": atual.apagada.is_some(), "diag": atual.diag.is_some(), "mascara": atual.mascara.is_some() },
        "rust": rust.as_ref().map(|(d, ms)| json!({ "ms": ms.round(), "falas": d.diagnosticos.len() })),
        "itens": itens_json,
    });
    Some(Resultado {
        json,
        linhas_md,
        manchas: (ma, mr),
    })
}

fn media(v: &[f64]) -> String {
    if v.is_empty() {
        "-".into()
    } else {
        format!("{:.3}", v.iter().sum::<f64>() / v.len() as f64)
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut conjuntos, mut paginas, mut saida, mut atual_dir) =
        (Vec::new(), None::<Vec<String>>, None, None);
    let (mut sem_modelos, mut so_atual) = (false, false);
    while let Some(a) = args.next() {
        let mut valor = |nome: &str| {
            args.next()
                .unwrap_or_else(|| sair(format!("{nome} pede um valor")))
        };
        match a.as_str() {
            "--sem-modelos" => sem_modelos = true,
            "--so-atual" => so_atual = true,
            "--placa" => {
                use koma::leitura::sessoes::{Config, Dispositivo};
                koma::desenho::sessoes::desenho().configurar(Config {
                    dispositivo: Dispositivo::WebGpu,
                    threads: 0,
                });
            }
            "--paginas" => {
                paginas = Some(valor("--paginas").split(',').map(str::to_string).collect());
            }
            "--saida" => saida = Some(PathBuf::from(valor("--saida"))),
            "--atual" => atual_dir = Some(PathBuf::from(valor("--atual"))),
            s if s.starts_with("--") => sair(format!("opção desconhecida: {s}")),
            s => conjuntos.push(s.to_string()),
        }
    }
    if conjuntos.is_empty() {
        conjuntos = ["ingles", "chines", "manhwa", "texto"]
            .map(String::from)
            .to_vec();
    }
    let cache = casa().join(".cache/koma-rust");
    let saida = saida.unwrap_or(cache.join("f6/comparar"));
    let mut resumo_md = String::from(
        "# Comparação do desenho: atual × Rust\n\nCada fala: `tamanho overflow mancha tinta-fora` do atual e depois do Rust (ver o cabeçalho de `comparar_desenho.rs` para as medidas). `-` é falta de dado.\n\n",
    );
    let mut resumo_json = Vec::new();
    for c in &conjuntos {
        let (manifesto, ref_dir) = if c.ends_with(".json") {
            let m = ler_manifesto(Path::new(c));
            let r = cache.join("f6/ref").join(&m.rotulo);
            (m, r)
        } else if c == "dificeis" {
            (
                ler_manifesto(&cache.join("f6/ref/dificeis-paginas/manifest.json")),
                cache.join("f6/ref/dificeis"),
            )
        } else {
            (
                ler_manifesto(&cache.join(format!("bench/chapters/{c}/manifest.json"))),
                cache.join("f6/ref").join(c),
            )
        };
        let ref_dir = atual_dir.clone().unwrap_or(if sem_modelos {
            ref_dir.join("sem-modelos")
        } else {
            ref_dir
        });
        let nome_saida = format!(
            "{}{}",
            manifesto.rotulo,
            if sem_modelos { "-sem-modelos" } else { "" }
        );
        let pasta = saida.join(&nome_saida);
        fs::create_dir_all(&pasta).unwrap_or_else(|e| sair(format!("{}: {e}", pasta.display())));
        let inicio_md = resumo_md.len();
        resumo_md += &format!(
            "## {nome_saida}\n\n| página | fala | tipo | caixa | atual | rust | só um |\n|---|---|---|---|---|---|---|\n"
        );
        let (mut todas_a, mut todas_r, mut faltas) = (Vec::new(), Vec::new(), 0usize);
        let mut paginas_json = Vec::new();
        for p in &manifesto.paginas {
            if paginas
                .as_ref()
                .is_some_and(|l| !l.iter().any(|x| *x == p.nome || *x == p.arquivo))
            {
                continue;
            }
            eprintln!("{nome_saida}: {}", p.arquivo);
            let Some(r) = pagina(
                &nome_saida,
                &manifesto,
                p,
                &ref_dir,
                &pasta,
                so_atual,
                sem_modelos,
            ) else {
                continue;
            };
            for l in &r.linhas_md {
                resumo_md += l;
                resumo_md += "\n";
            }
            faltas += r.json["itens"].as_array().map_or(0, |l| {
                l.iter().filter(|i| !i["so_um_desenhou"].is_null()).count()
            });
            todas_a.extend(r.manchas.0);
            todas_r.extend(r.manchas.1);
            paginas_json.push(r.json);
        }
        resumo_md += &format!(
            "\nMancha média nas falas medidas dos dois lados: atual {}, rust {} ({} falas). Falas desenhadas só por um: {faltas}.\n\n",
            media(&todas_a),
            media(&todas_r),
            todas_a.len()
        );
        let ficha = json!({
            "conjunto": nome_saida,
            "mancha_media": { "atual": media(&todas_a), "rust": media(&todas_r), "falas": todas_a.len() },
            "so_um_desenhou": faltas,
            "paginas": paginas_json,
        });
        // Um resumo por conjunto (para rodar um de cada vez) e o geral no fim.
        fs::write(pasta.join("resumo.md"), &resumo_md[inicio_md..]).unwrap_or_else(|e| sair(e));
        fs::write(
            pasta.join("resumo.json"),
            serde_json::to_string_pretty(&ficha).unwrap_or_default(),
        )
        .unwrap_or_else(|e| sair(e));
        resumo_json.push(ficha);
    }
    fs::create_dir_all(&saida).unwrap_or_else(|e| sair(e));
    fs::write(
        saida.join("resumo.json"),
        serde_json::to_string_pretty(&Value::Array(resumo_json)).unwrap_or_default(),
    )
    .unwrap_or_else(|e| sair(e));
    fs::write(saida.join("resumo.md"), resumo_md).unwrap_or_else(|e| sair(e));
    eprintln!("pronto: {}", saida.display());
}
