//! KOMA: a janela. Migra o banco, serve as telas e as rotas num endereço local e abre a
//! janela nele; as telas são as da versão anterior do KOMA, sem mudança.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
mod captura;
mod casca;
mod importar;
mod links;
mod pastas;
mod proxy;
mod rotas;
mod telas;

use std::fs;
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;

use tauri::webview::cookie::{Cookie, SameSite};
use tauri::{Manager, RunEvent, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent};

/// Só no Linux: o WebKitGTK desenha seletores, caixinhas e botões de escolha do jeito dele. Aqui eles
/// ficam iguais aos do Chrome das telas de referência (medidos lado a lado). Vermelho só dentro de
/// `.koma-switch`, como o `accent-color` da referência; fora dele, o azul padrão do Chrome.
#[cfg(target_os = "linux")]
const PARIDADE: &str = r#"(() => { const s = document.createElement('style');
s.textContent = `select:not([multiple]):not([size]){-webkit-appearance:none;appearance:none;background-image:url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='8' height='5' viewBox='0 0 8 5'%3E%3Cpath d='M.5.5 4 4 7.5.5' fill='none' stroke='%23141414' stroke-width='1.6'/%3E%3C/svg%3E");background-repeat:no-repeat;background-position:right 4px center;background-size:8px 5px}
:where(select:not([multiple]):not([size])){padding:1px 16px 1px 4px}
select.px-3:not([multiple]):not([size]){padding-left:16px;padding-right:28px}
input[type=checkbox],input[type=radio]{--k-acc:#0075ff;-webkit-appearance:none;appearance:none;box-sizing:border-box;border:1px solid #767676;background:#fff center/100% 100% no-repeat}
.koma-switch input{--k-acc:#c62a43}
:where(input[type=checkbox]){width:13px;height:13px;margin:3px 3px 3px 4px}
:where(input[type=radio]){width:13px;height:13px;margin:3px 3px 0 5px}
input[type=checkbox]{border-radius:2px}
input[type=radio]{border-radius:50%}
input[type=checkbox]:checked{border-color:transparent;background-color:var(--k-acc);background-image:url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 22 22'%3E%3Cpath d='M4.5 11 8.5 15.5 17.5 3.5' fill='none' stroke='%23fff' stroke-width='3'/%3E%3C/svg%3E")}
input[type=radio]:checked{border-color:var(--k-acc);background:radial-gradient(circle,var(--k-acc) 0 3.5px,#fff 4px)}
input[type=checkbox]:disabled,input[type=radio]:disabled{background-color:#f4f3f0;border-color:#cdcbc9}
input[type=checkbox]:checked:disabled{background-color:#cecdcb;border-color:transparent}
input[type=radio]:checked:disabled{border-color:#cecdcb;background:radial-gradient(circle,#cecdcb 0 3.5px,#fff 4px)}
input[type=number]::-webkit-inner-spin-button{opacity:0}
input[type=number]:hover::-webkit-inner-spin-button{opacity:1}`;
const pôr = () => document.head.appendChild(s);
document.head ? pôr() : document.addEventListener('DOMContentLoaded', pôr, { once: true }) })()"#;

fn falhar(msg: &str) -> ! {
    eprintln!("[KOMA] Não foi possível abrir o KOMA: {msg}");
    std::process::exit(1)
}

/// Porta das telas, guardada em `<config>/porta`: o armazenamento da página é separado por porta.
/// O `bool` diz se é a porta guardada (a de sempre); se ela estava ocupada, a porta é de uma vez só.
fn porta_da_frente(arquivo: &Path) -> (TcpListener, bool) {
    let salva = fs::read_to_string(arquivo)
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|p| *p >= 1024);
    if let Some(l) = salva.and_then(|p| TcpListener::bind(("127.0.0.1", p)).ok()) {
        return (l, true);
    }
    let l = TcpListener::bind(("127.0.0.1", 0)).unwrap_or_else(|e| falhar(&e.to_string()));
    let mut guardada = false;
    if salva.is_none() {
        let porta = l.local_addr().unwrap().port();
        guardada = fs::write(arquivo, format!("{porta}\n")).is_ok();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(arquivo, fs::Permissions::from_mode(0o600));
        }
    }
    (l, guardada)
}

/// Migra e abre o banco (D-025).
fn abrir_motor(p: &pastas::Pastas) -> Result<Arc<rotas::Motor>, String> {
    koma::banco::migrar(&p.dados)?;
    match koma::banco::mudar_de_lugar(&p.dados) {
        Ok(0) => {}
        Ok(n) => eprintln!("[KOMA] Biblioteca trazida de outra pasta: {n} páginas no lugar novo."),
        Err(e) => eprintln!("[KOMA] Os caminhos da biblioteca não foram ajustados: {e}"),
    }
    rotas::Motor::abrir(p.dados.clone()).map(Arc::new)
}

/// O trabalho de fundo liga depois do motor (o banco já migrado), menos nas capturas de tela (ele
/// mudaria as telas no meio da comparação).
fn iniciar_trabalho(dados: &std::path::Path) {
    if std::env::var_os("KOMA_CAPTURAS").is_none() {
        koma::fontes::trabalho::iniciar(dados);
        // A cópia dos capítulos prontos para a nuvem ou o dispositivo externo.
        koma::armazenamento::nuvem::iniciar_sincronizacao(dados.to_path_buf());
    }
}

/// `koma --servidor`: sem janela, só as telas e as rotas, numa porta livre. Escreve
/// `<porta> <sessão>` na saída e para quando a entrada fecha. Usado nos testes de rotas.
fn servidor(p: &pastas::Pastas) {
    let motor = abrir_motor(p).unwrap_or_else(|e| falhar(&e));
    let (sessao, _) = motor.sessao().unwrap_or_else(|e| falhar(&e));
    iniciar_trabalho(&p.dados);
    let frente = TcpListener::bind(("127.0.0.1", 0)).unwrap_or_else(|e| falhar(&e.to_string()));
    println!("{} {sessao}", frente.local_addr().unwrap().port());
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|e| falhar(&e.to_string()));
    rt.spawn(proxy::servir(frente, motor.clone(), p.telas.clone()));
    let _ = std::io::Read::read_to_end(&mut std::io::stdin(), &mut Vec::new());
    // A sessão impressa valeria um ano: some junto com o servidor.
    let _ = motor
        .banco()
        .execute("DELETE FROM sessions WHERE token = ?", [&sessao]);
    koma::fontes::trabalho::parar();
    koma::encerrar(0);
}

fn main() {
    let p = pastas::pastas().unwrap_or_else(|e| falhar(&e));
    pastas::criar(&p).unwrap_or_else(|e| falhar(&e));
    if std::env::args().any(|a| a == "--servidor") {
        return servidor(&p);
    }
    let (frente, porta_de_sempre) = porta_da_frente(&p.config.join("porta"));
    let origem: Url = format!("http://127.0.0.1:{}", frente.local_addr().unwrap().port())
        .parse()
        .unwrap();
    let escondido = std::env::args().any(|a| a == "--hidden");
    #[cfg(target_os = "linux")]
    let capturas = std::env::var_os("KOMA_CAPTURAS").map(std::path::PathBuf::from);
    #[cfg(target_os = "linux")]
    let em_captura = capturas.is_some();
    #[cfg(not(target_os = "linux"))]
    let em_captura = false;

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            casca::mostrar(app)
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            // O módulo de avisos troca o `confirm` da página por um que pede a janela nativa ao
            // app; sem esta licença, só para a tela local, a resposta seria sempre "não".
            app.add_capability(
                tauri::ipc::CapabilityBuilder::new("telas-perguntas")
                    .remote(origem.origin().ascii_serialization())
                    .window("main")
                    .permission("dialog:allow-message"),
            )?;
            let mesma_origem = origem.origin();
            // As capturas comparam com a referência limpa: sem trazer nada da janela antiga. Numa porta
            // de uma vez só, o que fosse gravado se perderia: a importação espera a porta de sempre.
            let importacao = (!em_captura && porta_de_sempre)
                .then(|| importar::preparar(&p.config, &origem.origin().ascii_serialization()))
                .flatten();
            let marca_importado = p.config.join("importado");
            let mut construtor =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                    .title("KOMA")
                    .inner_size(1360.0, 900.0)
                    .min_inner_size(800.0, 600.0)
                    .background_color(tauri::window::Color(0x10, 0x10, 0x13, 0xff))
                    .data_directory(p.pagina.clone())
                    // Aparece quando a primeira leitura das preferências diz se há bandeja.
                    .visible(em_captura)
                    .decorations(!em_captura)
                    .on_page_load({
                        let o = origem.origin();
                        let importando = importacao.is_some();
                        move |_, carga| {
                            // A primeira tela já gravou as chaves: não injeta de novo nas próximas aberturas.
                            if importando
                                && matches!(carga.event(), tauri::webview::PageLoadEvent::Finished)
                                && carga.url().origin() == o
                                && !marca_importado.exists()
                            {
                                let _ = fs::write(&marca_importado, "1\n");
                            }
                            #[cfg(target_os = "linux")]
                            if matches!(carga.event(), tauri::webview::PageLoadEvent::Finished)
                                && carga.url().origin() == o
                                && let Some(tx) = captura::CARREGOU.get()
                            {
                                let _ = tx.send(carga.url().path().to_string());
                            }
                            let _ = (&o, carga);
                        }
                    })
                    .on_navigation(move |url| {
                        #[cfg(target_os = "linux")]
                        if url.path() == captura::CAMINHO_PRONTO {
                            if let Some(q) = url.query() {
                                eprintln!("[KOMA] roteiro: {q}");
                            }
                            if let Some(tx) = captura::PRONTO.get() {
                                let _ = tx.send(());
                            }
                            return false;
                        }
                        // `tauri://` no Linux; `http://tauri.localhost` no Windows (a tela inicial).
                        if url.scheme() == "tauri"
                            || url.host_str() == Some("tauri.localhost")
                            || url.origin() == mesma_origem
                        {
                            return true;
                        }
                        if links::permitido(url) {
                            links::abrir(url);
                        }
                        false
                    })
                    // Links com `target=_blank` e `window.open`: nunca abrem janela nova aqui; os da
                    // lista vão para o navegador do sistema.
                    .on_new_window(|url, _| {
                        if links::permitido(&url) {
                            links::abrir(&url);
                        }
                        tauri::webview::NewWindowResponse::Deny
                    });
            #[cfg(target_os = "linux")]
            {
                construtor = construtor.initialization_script(PARIDADE);
            }
            if let Some(js) = importacao {
                construtor = construtor.initialization_script(js);
            }
            // Só para medir (quadros por segundo): um roteiro de teste entra em todas as telas.
            let roteiro_teste =
                std::env::var_os("KOMA_ROTEIRO_TESTE").and_then(|c| fs::read_to_string(c).ok());
            #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
            let com_roteiro = roteiro_teste.is_some();
            if let Some(js) = roteiro_teste {
                construtor = construtor.initialization_script(js);
            }
            let janela = construtor.build()?;
            // O "sans-serif" do WebKitGTK cai na Noto/DejaVu; o do Chrome no Linux é a Arial
            // (Liberation Sans), que é a letra das setas e textos sem fonte própria.
            #[cfg(target_os = "linux")]
            let _ = janela.with_webview(move |p| {
                use webkit2gtk::{SettingsExt, WebViewExt};
                if let Some(c) = p.inner().settings() {
                    c.set_sans_serif_font_family("Arial");
                    // O roteiro de teste escreve o que mede com `console.log`.
                    c.set_enable_write_console_messages_to_stdout(com_roteiro);
                }
            });

            let handle = app.handle().clone();
            let origem = origem.clone();
            thread::spawn(move || {
                let titulo = "Não foi possível abrir o KOMA";
                let diag = |e: String| format!("{e}\nDiagnóstico: {}", p.registros.display());
                let motor =
                    abrir_motor(&p).unwrap_or_else(|e| casca::falhar(&handle, titulo, &diag(e)));
                iniciar_trabalho(&p.dados);
                let (sessao, idioma) = motor
                    .sessao()
                    .unwrap_or_else(|e| casca::falhar(&handle, titulo, &diag(e)));
                tauri::async_runtime::spawn(proxy::servir(frente, motor, p.telas.clone()));
                let j = janela.clone();
                let o = origem.clone();
                let (s, i) = (sessao.clone(), idioma.clone());
                let h = handle.clone();
                let registros = p.registros.clone();
                let _ = handle.run_on_main_thread(move || {
                    let host = o.host_str().unwrap_or("127.0.0.1").to_string();
                    let s = Cookie::build(("koma-session", s))
                        .domain(host.clone())
                        .path("/")
                        .http_only(true)
                        .same_site(SameSite::Lax)
                        .build();
                    let l = Cookie::build(("koma-lang", i.clone()))
                        .domain(host)
                        .path("/")
                        .same_site(SameSite::Lax)
                        .build();
                    if let Err(e) = j.set_cookie(s).and_then(|_| j.set_cookie(l)) {
                        casca::falhar_na_janela(&h, titulo, &format!("cookie da sessão: {e}"));
                        return;
                    }
                    if em_captura {
                        return;
                    }
                    // O menu ocupa altura da janela: fora das capturas, que medem só a página.
                    if let Err(e) = casca::menu(&h, &i, &o, registros) {
                        eprintln!("[KOMA] O menu não abriu: {e}");
                    }
                    let _ = j.navigate(o);
                });
                #[cfg(target_os = "linux")]
                if let Some(saida) = capturas {
                    captura::rodar(janela, origem, &saida);
                    handle.exit(0);
                    return;
                }
                let icone = p.config.join("koma.png");
                let _ = fs::write(&icone, include_bytes!("../icons/icon.png"));
                casca::segundo_plano(handle, sessao, idioma, origem, icone, escondido);
            });
            Ok(())
        })
        .on_window_event(|janela, evento| {
            // Com a bandeja, fechar só esconde.
            if let WindowEvent::CloseRequested { api, .. } = evento {
                let app = janela.app_handle();
                if !casca::SAINDO.load(Ordering::Relaxed)
                    && app.tray_by_id(casca::BANDEJA).is_some()
                {
                    api.prevent_close();
                    let _ = janela.hide();
                }
            }
        })
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| falhar(&e.to_string()));

    app.run(move |_, evento| {
        if let RunEvent::ExitRequested { .. } | RunEvent::Exit = evento {
            casca::SAINDO.store(true, Ordering::Relaxed);
        }
        if let RunEvent::Exit = evento {
            koma::fontes::trabalho::parar();
            koma::encerrar(0);
        }
    });
}
