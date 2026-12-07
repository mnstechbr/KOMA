//! A casca da janela, como `desktop/main.cjs` e `desktop/background.cjs` da versão anterior do KOMA: menu,
//! bandeja (fechar esconde), avisos de capítulo novo e o aviso de erro ao abrir.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Manager, Url};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

pub const BANDEJA: &str = "bandeja";
pub static SAINDO: AtomicBool = AtomicBool::new(false);

/// Rótulos do menu e da bandeja (mesmos textos da versão anterior do KOMA).
pub fn rotulo(idioma: &str, texto: &'static str) -> &'static str {
    let en = [
        ("Biblioteca", "Library"),
        ("Preferências", "Settings"),
        ("Abrir pasta de diagnóstico", "Open diagnostics folder"),
        ("Sair", "Quit"),
        ("Editar", "Edit"),
        ("Desfazer", "Undo"),
        ("Refazer", "Redo"),
        ("Recortar", "Cut"),
        ("Copiar", "Copy"),
        ("Colar", "Paste"),
        ("Selecionar tudo", "Select all"),
        ("Exibir", "View"),
        ("Recarregar", "Reload"),
        ("Tela cheia", "Full screen"),
        ("Abrir o KOMA", "Open KOMA"),
    ];
    let es = [
        ("Preferências", "Preferencias"),
        ("Abrir pasta de diagnóstico", "Abrir carpeta de diagnóstico"),
        ("Sair", "Salir"),
        ("Desfazer", "Deshacer"),
        ("Refazer", "Rehacer"),
        ("Recortar", "Cortar"),
        ("Colar", "Pegar"),
        ("Selecionar tudo", "Seleccionar todo"),
        ("Exibir", "Ver"),
        ("Recarregar", "Recargar"),
        ("Tela cheia", "Pantalla completa"),
        ("Abrir o KOMA", "Abrir KOMA"),
    ];
    let tabela: &[(&str, &'static str)] = match idioma {
        "en" => &en,
        "es" => &es,
        _ => &[],
    };
    tabela
        .iter()
        .find(|(pt, _)| *pt == texto)
        .map_or(texto, |(_, t)| t)
}

/// Título e texto do aviso de capítulo novo (um aviso por obra), como `noticeText`.
pub fn texto_aviso(aviso: &serde_json::Value, idioma: &str) -> (String, String) {
    let (um, varios, cap, especial) = match idioma {
        "en" => (
            "New chapter ready",
            "{n} new chapters ready",
            "Ch. {n}",
            "Special",
        ),
        "es" => (
            "Capítulo nuevo listo",
            "{n} capítulos nuevos listos",
            "Cap. {n}",
            "Especial",
        ),
        _ => (
            "Capítulo novo pronto",
            "{n} capítulos novos prontos",
            "Cap. {n}",
            "Especial",
        ),
    };
    let n = aviso["count"].as_u64().unwrap_or(1);
    let titulo = if n > 1 {
        varios.replace("{n}", &n.to_string())
    } else {
        um.into()
    };
    let numero = match &aviso["number"] {
        serde_json::Value::String(s) if !s.is_empty() => Some(s.clone()),
        serde_json::Value::Number(x) => Some(x.to_string()),
        _ => None,
    };
    let capitulo = numero.map_or(especial.into(), |x| cap.replace("{n}", &x));
    let obra = aviso["title"].as_str().unwrap_or_default();
    (titulo, format!("{obra} · {capitulo}"))
}

/// Um aviso para várias obras: total de capítulos e quantas obras.
pub fn texto_resumo(avisos: &[serde_json::Value], idioma: &str) -> (String, String) {
    let caps: u64 = avisos
        .iter()
        .map(|a| a["count"].as_u64().unwrap_or(1))
        .sum();
    let obras = avisos.len();
    match idioma {
        "en" => (
            format!("{caps} new chapters ready"),
            format!("In {obras} series"),
        ),
        "es" => (
            format!("{caps} capítulos nuevos listos"),
            format!("En {obras} obras"),
        ),
        _ => (
            format!("{caps} capítulos novos prontos"),
            format!("Em {obras} obras"),
        ),
    }
}

pub fn mostrar(app: &AppHandle) {
    if let Some(j) = app.get_webview_window("main") {
        let _ = j.unminimize();
        let _ = j.show();
        let _ = j.set_focus();
    }
}

pub fn abrir_pasta(pasta: &Path) {
    #[cfg(target_os = "linux")]
    crate::links::soltar(std::process::Command::new("xdg-open").arg(pasta));
    #[cfg(target_os = "windows")]
    crate::links::soltar(std::process::Command::new("explorer").arg(pasta));
}

pub fn menu(app: &AppHandle, idioma: &str, origem: &Url, registros: PathBuf) -> tauri::Result<()> {
    let r = |t| rotulo(idioma, t);
    let item = |id: &str, t, atalho: Option<&str>| MenuItem::with_id(app, id, r(t), true, atalho);
    let koma = Submenu::with_items(
        app,
        "KOMA",
        true,
        &[
            &item("biblioteca", "Biblioteca", None)?,
            &item("preferencias", "Preferências", None)?,
            &item("diagnostico", "Abrir pasta de diagnóstico", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("sair", "Sair", Some("CmdOrCtrl+Q"))?,
        ],
    )?;
    // Desfazer e refazer não existem prontos no GTK: pedem à própria página.
    let editar = Submenu::with_items(
        app,
        r("Editar"),
        true,
        &[
            &item("desfazer", "Desfazer", None)?,
            &item("refazer", "Refazer", None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, Some(r("Recortar")))?,
            &PredefinedMenuItem::copy(app, Some(r("Copiar")))?,
            &PredefinedMenuItem::paste(app, Some(r("Colar")))?,
            &PredefinedMenuItem::select_all(app, Some(r("Selecionar tudo")))?,
        ],
    )?;
    let exibir = Submenu::with_items(
        app,
        r("Exibir"),
        true,
        &[
            &item("recarregar", "Recarregar", Some("CmdOrCtrl+R"))?,
            &item("tela-cheia", "Tela cheia", Some("F11"))?,
        ],
    )?;
    app.set_menu(Menu::with_items(app, &[&koma, &editar, &exibir])?)?;
    let origem = origem.clone();
    app.on_menu_event(move |app, e| {
        let Some(j) = app.get_webview_window("main") else {
            return;
        };
        let ir = |rota: &str| {
            let _ = j.navigate(origem.join(rota).unwrap());
        };
        match e.id().as_ref() {
            "biblioteca" => ir("/inicio/secoes"),
            "preferencias" => ir("/inicio/preferencias"),
            "diagnostico" => abrir_pasta(&registros),
            "sair" => app.exit(0),
            "desfazer" => {
                let _ = j.eval("document.execCommand('undo')");
            }
            "refazer" => {
                let _ = j.eval("document.execCommand('redo')");
            }
            "recarregar" => {
                let _ = j.reload();
            }
            "tela-cheia" => {
                let _ = j.set_fullscreen(!j.is_fullscreen().unwrap_or(false));
            }
            _ => {}
        }
    });
    Ok(())
}

fn bandeja(app: &AppHandle, ligada: bool, idioma: &str) {
    let existe = app.tray_by_id(BANDEJA).is_some();
    if ligada == existe {
        return;
    }
    if !ligada {
        app.remove_tray_by_id(BANDEJA);
        return;
    }
    let montar = || -> tauri::Result<()> {
        let menu = Menu::with_items(
            app,
            &[
                &MenuItem::with_id(
                    app,
                    "bandeja-abrir",
                    rotulo(idioma, "Abrir o KOMA"),
                    true,
                    None::<&str>,
                )?,
                &PredefinedMenuItem::separator(app)?,
                &MenuItem::with_id(
                    app,
                    "bandeja-sair",
                    rotulo(idioma, "Sair"),
                    true,
                    None::<&str>,
                )?,
            ],
        )?;
        let mut b = tauri::tray::TrayIconBuilder::with_id(BANDEJA)
            .tooltip("KOMA")
            .menu(&menu)
            .show_menu_on_left_click(false)
            .on_menu_event(|app, e| match e.id().as_ref() {
                "bandeja-abrir" => mostrar(app),
                "bandeja-sair" => app.exit(0),
                _ => {}
            })
            .on_tray_icon_event(|t, e| {
                if let tauri::tray::TrayIconEvent::Click {
                    button: tauri::tray::MouseButton::Left,
                    button_state: tauri::tray::MouseButtonState::Up,
                    ..
                } = e
                {
                    mostrar(t.app_handle());
                }
            });
        if let Some(icone) = app.default_window_icon() {
            b = b.icon(icone.clone());
        }
        b.build(app)?;
        Ok(())
    };
    if let Err(e) = montar() {
        eprintln!("[KOMA] A bandeja não abriu: {e}");
    }
}

fn aviso(app: &AppHandle, origem: &Url, icone: &Path, titulo: &str, corpo: &str, destino: String) {
    // Os servidores de aviso do Linux leem o texto como marcação: o nome da obra vai escapado.
    #[cfg(all(unix, not(target_os = "macos")))]
    let corpo = &corpo
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let mut n = notify_rust::Notification::new();
    n.appname("KOMA")
        .summary(titulo)
        .body(corpo)
        .icon(&icone.to_string_lossy());
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        n.action("default", "");
        let app = app.clone();
        let url = origem.join(&destino).unwrap();
        thread::spawn(move || {
            if let Ok(mostrado) = n.show() {
                mostrado.wait_for_action(|acao| {
                    if acao == "default" {
                        let a = app.clone();
                        let _ = app.run_on_main_thread(move || {
                            mostrar(&a);
                            if let Some(j) = a.get_webview_window("main") {
                                let _ = j.navigate(url);
                            }
                        });
                    }
                });
            }
        });
    }
    // shortcut: no Windows o clique no aviso não abre o capítulo; ligar quando houver teste lá.
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        let _ = (app, origem, destino);
        let _ = n.show();
    }
}

/// Lê `/api/local/background` (a cada 5 s; com os avisos a cada minuto), como `startBackground`.
/// A primeira leitura decide se a janela aparece (`--hidden` só esconde quando a bandeja existe).
// shortcut: o início com o computador não é ajustado aqui; o arquivo é o mesmo da versão anterior do KOMA
// instalado e só deve mudar de dono quando esta versão substituir a anterior.
pub fn segundo_plano(
    app: AppHandle,
    sessao: String,
    idioma: String,
    origem: Url,
    icone: PathBuf,
    escondido: bool,
) {
    let agente: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .into();
    // Pela porta das telas: quem responde é quem tem a rota (o Rust, desde a fase 2).
    let base = origem.origin().ascii_serialization();
    let ler = |avisos: bool| -> Option<serde_json::Value> {
        let q = if avisos { "?notices=1" } else { "" };
        agente
            .get(format!("{base}/api/local/background{q}"))
            .header("Cookie", &format!("koma-session={sessao}"))
            .call()
            .ok()?
            .body_mut()
            .read_json()
            .ok()
    };
    let aplicar = |c: &serde_json::Value| {
        let ligada = c["tray"].as_bool().unwrap_or(true);
        let (a, i) = (app.clone(), idioma.clone());
        let _ = app.run_on_main_thread(move || bandeja(&a, ligada, &i));
        if c["notify"].as_bool() != Some(true) {
            return;
        }
        let avisos = c["notices"].as_array().map_or(&[][..], |v| v.as_slice());
        // Muitas obras de uma vez (volta de vários dias desligado) viram um aviso só.
        if avisos.len() > 3 {
            let (titulo, corpo) = texto_resumo(avisos, &idioma);
            aviso(&app, &origem, &icone, &titulo, &corpo, "/inicio".into());
            return;
        }
        for n in avisos {
            let (titulo, corpo) = texto_aviso(n, &idioma);
            let destino = format!("/inicio/obras/{}/ler/{}", n["workId"], n["chapterId"]);
            aviso(&app, &origem, &icone, &titulo, &corpo, destino);
        }
    };
    let primeira = ler(false);
    let com_bandeja = primeira
        .as_ref()
        .is_none_or(|c| c["tray"].as_bool() != Some(false));
    match &primeira {
        Some(c) => aplicar(c),
        None => aplicar(&serde_json::json!({ "tray": true })),
    }
    if !escondido || !com_bandeja {
        let a = app.clone();
        let _ = app.run_on_main_thread(move || mostrar(&a));
    }
    // O celular fala com o app pelo mesmo endereço local das telas (`syncMobile`).
    let destino = origem
        .socket_addrs(|| None)
        .ok()
        .and_then(|a| a.first().copied());
    let ler_celular = || -> Option<serde_json::Value> {
        agente
            .get(format!("{base}/api/local/mobile"))
            .header("Cookie", &format!("koma-session={sessao}"))
            .call()
            .ok()?
            .body_mut()
            .read_json()
            .ok()
    };
    let mut celular = crate::rotas::celular::Celular::default();
    let mut ultimo_aviso = Instant::now() - Duration::from_secs(60);
    while !SAINDO.load(Ordering::Relaxed) {
        let avisos = ultimo_aviso.elapsed() >= Duration::from_secs(60);
        if avisos {
            ultimo_aviso = Instant::now();
        }
        if let Some(c) = ler(avisos) {
            aplicar(&c);
        }
        if let (Some(a), Some(d)) = (ler_celular(), destino) {
            celular.sincronizar(&a, d, &sessao, &idioma);
        }
        thread::sleep(Duration::from_secs(5));
    }
}

/// Esconde a janela antes do aviso de erro.
fn encerrar(app: &AppHandle) {
    SAINDO.store(true, Ordering::Relaxed);
    if let Some(j) = app.get_webview_window("main") {
        let _ = j.hide();
    }
}

/// Mensagem de erro em janela (o app de lançamento não tem terminal) e encerra. Só fora da linha
/// principal da janela; nela, `falhar_na_janela`.
pub fn falhar(app: &AppHandle, titulo: &str, msg: &str) -> ! {
    eprintln!("[KOMA] {titulo}: {msg}");
    encerrar(app);
    app.dialog()
        .message(msg)
        .title(titulo)
        .kind(MessageDialogKind::Error)
        .blocking_show();
    std::process::exit(1)
}

/// Igual a `falhar`, sem travar a linha principal: o app fecha quando o aviso é fechado.
pub fn falhar_na_janela(app: &AppHandle, titulo: &str, msg: &str) {
    eprintln!("[KOMA] {titulo}: {msg}");
    encerrar(app);
    app.dialog()
        .message(msg)
        .title(titulo)
        .kind(MessageDialogKind::Error)
        .show(|_| std::process::exit(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avisos_como_no_koma_atual() {
        let um = serde_json::json!({ "count": 1, "number": "12", "title": "Obra" });
        assert_eq!(
            texto_aviso(&um, "pt-BR"),
            ("Capítulo novo pronto".into(), "Obra · Cap. 12".into())
        );
        let tres = serde_json::json!({ "count": 3, "number": null, "title": "Obra" });
        assert_eq!(
            texto_aviso(&tres, "en"),
            ("3 new chapters ready".into(), "Obra · Special".into())
        );
        let varios = [um.clone(), tres, um.clone(), um];
        assert_eq!(
            texto_resumo(&varios, "pt-BR"),
            ("6 capítulos novos prontos".into(), "Em 4 obras".into())
        );
        assert_eq!(rotulo("es", "Sair"), "Salir");
        assert_eq!(rotulo("es", "Biblioteca"), "Biblioteca");
        assert_eq!(rotulo("pt-BR", "Tela cheia"), "Tela cheia");
    }
}
