//! Modo de comparação (só Linux): `KOMA_CAPTURAS=<pasta>` passa pelas mesmas telas e tamanhos de
//! `docs/evidencias/referencia/telas/capturar.mjs` e grava a foto que o próprio WebKitGTK tira da
//! página, para pôr lado a lado com as do Chrome. Depois fecha o app.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use tauri::{LogicalSize, Url, WebviewWindow};
use webkit2gtk::SnapshotRegion;

pub static CARREGOU: OnceLock<Sender<String>> = OnceLock::new();
pub static PRONTO: OnceLock<Sender<()>> = OnceLock::new();
pub const CAMINHO_PRONTO: &str = "/__koma_pronto";

const TAMANHOS: [(&str, f64, f64); 3] = [
    ("minimo-800x600", 800.0, 600.0),
    ("padrao-1360x900", 1360.0, 900.0),
    ("fhd-1920x1080", 1920.0, 1080.0),
];
/// As telas do celular, só no tamanho de celular (o da fase 7).
const CELULAR: (&str, f64, f64) = ("celular-390x844", 390.0, 844.0);
const PREFS: [&str; 8] = [
    "translation",
    "sources",
    "background",
    "mobile",
    "anilist",
    "storage",
    "performance",
    "language",
];

/// (nome, rota, página inteira, painel de preferências aberto) — mesma lista do `capturar.mjs`.
fn telas(celular: bool) -> Vec<Tela> {
    let t = |n: &str, r: &str, inteira: bool| (n.to_string(), r.to_string(), inteira, None);
    if celular {
        return filtrar(vec![
            t("movel", "/movel", true),
            t("movel-obra", "/movel/obra/1", true),
            t("movel-ler", "/movel/ler/1/97", false),
        ]);
    }
    let mut v = vec![
        t("biblioteca-obras", "/inicio", true),
        t("secoes", "/inicio/secoes", true),
        t("secao-nova", "/inicio/secoes/nova", true),
        t("secao-leitor", "/inicio/secoes/1", false),
        t("importados", "/inicio/importados", true),
        t("obra-nova", "/inicio/obras/nova", true),
        t("obra-detalhe", "/inicio/obras/1", true),
        t("obra-detalhe-longa", "/inicio/obras/42", true),
        t("obra-leitor", "/inicio/obras/1/ler/1", false),
        t("fila-global", "/inicio/fila-global", true),
        t("fontes", "/inicio/fontes", true),
        t("preferencias", "/inicio/preferencias", true),
    ];
    for p in PREFS {
        v.push((
            format!("preferencias-{p}"),
            "/inicio/preferencias".into(),
            true,
            Some(p),
        ));
    }
    v.push(t("sobre", "/inicio/sobre", true));
    filtrar(v)
}

type Tela = (String, String, bool, Option<&'static str>);

fn filtrar(mut v: Vec<Tela>) -> Vec<Tela> {
    if let Ok(so) = std::env::var("KOMA_CAPTURAS_SO") {
        v.retain(|(n, ..)| so.split(',').any(|s| s == n));
    }
    v
}

/// Espera como o `capturar.mjs`: fontes, imagens visíveis (até 8 s), painel aberto e mais 2,5 s.
fn roteiro(aberto: Option<&str>) -> String {
    let aberto = aberto.map_or("null".into(), |a| format!("'{a}'"));
    format!(
        r#"(async () => {{ try {{
  try {{ localStorage.setItem('tour-create-v2', 'done'); localStorage.setItem('tour-reader-v2', 'done') }} catch {{}}
  await new Promise((r) => setTimeout(r, 1500))
  await document.fonts.ready
  await Promise.race([Promise.all([...document.images].filter((i) => i.loading !== 'lazy' || i.getBoundingClientRect().top < innerHeight).map((i) => (i.complete ? 0 : new Promise((r) => {{ i.onload = i.onerror = r }})))), new Promise((r) => setTimeout(r, 8000))])
  const aberto = {aberto}
  if (aberto) document.querySelectorAll('details[data-pref-section]').forEach((d) => {{ d.open = d.dataset.prefSection === aberto }})
  await new Promise((r) => setTimeout(r, 2500))
  location.href = '{CAMINHO_PRONTO}'
}} catch (e) {{ location.href = '{CAMINHO_PRONTO}?erro=' + encodeURIComponent(String(e)) }} }})()"#
    )
}

fn foto(janela: &WebviewWindow, regiao: SnapshotRegion, arquivo: PathBuf) -> bool {
    let (tx, rx) = mpsc::channel();
    let _ = janela.with_webview(move |p| {
        use webkit2gtk::{SnapshotOptions, WebViewExt};
        p.inner().snapshot(
            regiao,
            SnapshotOptions::NONE,
            None::<&gio::Cancellable>,
            move |res| {
                let ok = res
                    .ok()
                    .and_then(|s| cairo::ImageSurface::try_from(s).ok())
                    .and_then(|img| {
                        let mut f = fs::File::create(&arquivo).ok()?;
                        img.write_to_png(&mut f).ok()
                    })
                    .is_some();
                let _ = tx.send(ok);
            },
        );
    });
    rx.recv_timeout(Duration::from_secs(60)).unwrap_or(false)
}

fn esvaziar<T>(rx: &Receiver<T>) {
    while rx.try_recv().is_ok() {}
}

fn abrir(janela: &WebviewWindow, url: Url, carregou: &Receiver<String>) -> bool {
    esvaziar(carregou);
    let _ = janela.navigate(url);
    if carregou.recv_timeout(Duration::from_secs(180)).is_err() {
        return false;
    }
    // Telas que redirecionam (como `/inicio` → `/inicio/secoes`) carregam de novo logo depois:
    // espera a última carga antes de rodar o roteiro.
    while carregou.recv_timeout(Duration::from_millis(1500)).is_ok() {}
    true
}

pub fn rodar(janela: WebviewWindow, origem: Url, saida: &Path) {
    let (tx_c, carregou) = mpsc::channel();
    let (tx_p, pronto) = mpsc::channel();
    let _ = CARREGOU.set(tx_c);
    let _ = PRONTO.set(tx_p);
    // Aquece: deixa os tours marcados como feitos no armazenamento da página antes da primeira foto.
    if abrir(&janela, origem.join("/inicio").unwrap(), &carregou) {
        let _ = janela.eval(roteiro(None));
        let _ = pronto.recv_timeout(Duration::from_secs(60));
    }
    // A janela normal não fica menor que 800x600; o celular precisa de 390 px.
    let _ = janela.set_min_size(None::<LogicalSize<f64>>);
    for (pasta, w, h) in TAMANHOS.into_iter().chain([CELULAR]) {
        let lista = telas(pasta == CELULAR.0);
        if lista.is_empty() {
            continue;
        }
        let dir = saida.join(pasta);
        fs::create_dir_all(&dir).expect("pasta das capturas");
        let _ = janela.set_size(LogicalSize::new(w, h));
        thread::sleep(Duration::from_secs(1));
        for (nome, rota, inteira, aberto) in lista {
            esvaziar(&pronto);
            if !abrir(&janela, origem.join(&rota).unwrap(), &carregou) {
                eprintln!("[KOMA] {pasta} {nome}: a página não carregou");
                continue;
            }
            let _ = janela.eval(roteiro(aberto));
            if pronto.recv_timeout(Duration::from_secs(60)).is_err() {
                eprintln!("[KOMA] {pasta} {nome}: a página não ficou pronta");
            }
            let vis = foto(
                &janela,
                SnapshotRegion::Visible,
                dir.join(format!("{nome}.png")),
            );
            let int = !inteira
                || foto(
                    &janela,
                    SnapshotRegion::FullDocument,
                    dir.join(format!("{nome}--pagina-inteira.png")),
                );
            println!(
                "{pasta} {nome} {}",
                if vis && int { "ok" } else { "FALHOU" }
            );
        }
    }
}
