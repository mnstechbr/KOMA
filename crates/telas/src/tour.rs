//! O passeio guiado das telas: escurece a tela, recorta o item do passo e mostra
//! a explicação ao lado (ou embaixo, no celular). Abre com o evento `open-page-tour`.

use std::cell::RefCell;
use std::time::Duration;

use leptos::portal::Portal;
use leptos::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

use crate::icones as i;
use crate::leitor::{ic, storage};

const MARGEM: f64 = 12.0;
const LARGURA: f64 = 308.0;
const ALTURA: f64 = 196.0;
const ALTURA_CEL: f64 = 200.0;
const VAO: f64 = 14.0;
const CELULAR: f64 = 640.0;
const SETA: f64 = 8.0;
const TRANSICAO: &str = "x 0.35s cubic-bezier(0.4,0,0.2,1), y 0.35s cubic-bezier(0.4,0,0.2,1), width 0.35s cubic-bezier(0.4,0,0.2,1), height 0.35s cubic-bezier(0.4,0,0.2,1), rx 0.35s";
const BASE: &str = "inline-flex items-center justify-center whitespace-nowrap font-medium transition-all disabled:pointer-events-none disabled:opacity-50 [&_svg]:pointer-events-none [&_svg:not([class*='size-'])]:size-4 shrink-0 [&_svg]:shrink-0 outline-none focus-visible:border-ring focus-visible:ring-ring/50 focus-visible:ring-[3px] aria-invalid:ring-destructive/20 dark:aria-invalid:ring-destructive/40 aria-invalid:border-destructive rounded-md has-[>svg]:px-2.5";
const CONTORNO: &str = "border bg-background shadow-xs hover:bg-accent hover:text-accent-foreground dark:bg-input/30 dark:border-input dark:hover:bg-input/50";
const PRIMARIO: &str = "bg-primary text-primary-foreground hover:bg-primary/90";
pub const SPARKLES: (&str, &str) = (
    "sparkles",
    "<path d=\"M11.017 2.814a1 1 0 0 1 1.966 0l1.051 5.558a2 2 0 0 0 1.594 1.594l5.558 1.051a1 1 0 0 1 0 1.966l-5.558 1.051a2 2 0 0 0-1.594 1.594l-1.051 5.558a1 1 0 0 1-1.966 0l-1.051-5.558a2 2 0 0 0-1.594-1.594l-5.558-1.051a1 1 0 0 1 0-1.966l5.558-1.051a2 2 0 0 0 1.594-1.594z\"/><path d=\"M20 2v4\"/><path d=\"M22 4h-4\"/><circle cx=\"4\" cy=\"20\" r=\"2\"/>",
);

#[derive(Clone, Copy, PartialEq)]
pub enum Lado {
    Cima,
    Baixo,
}

pub struct Passo {
    pub titulo: &'static str,
    pub texto: &'static str,
    pub alvo: Option<&'static str>,
    pub lado: Lado,
}

/// Os passos da tela da seção (leitor).
pub const LEITOR: (&str, &[Passo]) = (
    "tour-reader-v2",
    &[
        Passo {
            titulo: "Página da seção",
            texto: "Bem-vindo! Aqui você gerencia as páginas deste capítulo — seleciona quais traduzir, acompanha o progresso e lê o resultado. Siga os passos para conhecer cada recurso.",
            alvo: None,
            lado: Lado::Baixo,
        },
        Passo {
            titulo: "Informações da seção",
            texto: "Veja o nome, status atual, idiomas e outros detalhes. As badges mostram em tempo real se há páginas na fila, sendo processadas ou com erro.",
            alvo: Some("section-info"),
            lado: Lado::Baixo,
        },
        Passo {
            titulo: "Visualize as páginas",
            texto: "As páginas da seção ficam listadas aqui com status e preview. Toque em qualquer página para abrir no leitor.",
            alvo: Some("images-grid"),
            lado: Lado::Cima,
        },
        Passo {
            titulo: "Modo de leitura",
            texto: "Após a tradução, toque aqui para ler as páginas como um leitor de mangá. Você pode navegar por toque ou teclado, fazer zoom, e alternar entre paginação e scroll contínuo.",
            alvo: Some("reading-btn"),
            lado: Lado::Baixo,
        },
    ],
);

/// (topo, esquerda, largura, altura) do recorte, já com a margem.
type Caixa = (f64, f64, f64, f64);

fn janela() -> (f64, f64) {
    let w = web_sys::window();
    let dim = |v: Option<Result<JsValue, JsValue>>| {
        v.and_then(Result::ok)
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
    };
    (
        dim(w.as_ref().map(|w| w.inner_width())),
        dim(w.as_ref().map(|w| w.inner_height())),
    )
}

fn alvo(nome: &str) -> Option<web_sys::Element> {
    document()
        .query_selector(&format!("[data-tour=\"{nome}\"]"))
        .ok()
        .flatten()
}

fn medir(nome: &str) -> Option<Caixa> {
    let r = alvo(nome)?.get_bounding_client_rect();
    Some((
        r.top() - MARGEM,
        r.left() - MARGEM,
        r.width() + MARGEM * 2.0,
        r.height() + MARGEM * 2.0,
    ))
}

/// O lado pedido vale sempre que houver um (os passos do leitor sempre pedem).
fn posicao(c: Caixa, lado: Lado, (vw, vh): (f64, f64)) -> (f64, f64) {
    let (t, l, w, h) = c;
    let top = match lado {
        Lado::Baixo => t + h + VAO,
        Lado::Cima => t - ALTURA - VAO,
    };
    let left = l + w / 2.0 - LARGURA / 2.0;
    (
        top.min(vh - ALTURA - 10.0).max(10.0),
        left.min(vw - LARGURA - 10.0).max(10.0),
    )
}

pub fn feito(chave: &str) -> bool {
    storage()
        .and_then(|s| s.get_item(chave).ok().flatten())
        .is_some_and(|v| v == "done")
}

fn marcar(chave: &str) {
    if let Some(s) = storage() {
        let _ = s.set_item(chave, "done");
    }
}

/// Nome do evento, se escuta na captura, e a função.
type Ouvinte = (&'static str, bool, Closure<dyn FnMut(web_sys::Event)>);

thread_local! {
    static OUVINTES: RefCell<Vec<Ouvinte>> = const { RefCell::new(Vec::new()) };
}

/// `(chave, passos)`: a chave guarda no navegador que o passeio já foi visto.
pub fn passeio((chave, passos): (&'static str, &'static [Passo])) -> impl IntoView {
    let aberto = RwSignal::new(false);
    let passo = RwSignal::new(0usize);
    let caixa = RwSignal::new(None::<Caixa>);
    let tela = RwSignal::new(janela());
    let total = passos.len();

    let fechar = move || {
        marcar(chave);
        passo.set(0);
        aberto.set(false);
    };
    let proximo = move || {
        if passo.get_untracked() + 1 >= total {
            fechar();
        } else {
            passo.update(|p| *p += 1);
        }
    };
    let anterior = move || passo.update(|p| *p = p.saturating_sub(1));
    let medir_agora = move || {
        tela.set(janela());
        caixa.set(passos[passo.get_untracked()].alvo.and_then(medir));
    };

    let w = web_sys::window().expect("janela");
    let ouvir = |nome: &'static str, captura: bool, f: Box<dyn FnMut(web_sys::Event)>| {
        let c = Closure::<dyn FnMut(web_sys::Event)>::new(f);
        let _ =
            w.add_event_listener_with_callback_and_bool(nome, c.as_ref().unchecked_ref(), captura);
        OUVINTES.with(|o| o.borrow_mut().push((nome, captura, c)));
    };
    ouvir(
        "open-page-tour",
        false,
        Box::new(move |ev| {
            let forcar = ev
                .dyn_ref::<web_sys::CustomEvent>()
                .map(|c| c.detail())
                .and_then(|d| js_sys::Reflect::get(&d, &"force".into()).ok())
                .is_some_and(|v| v.is_truthy());
            if forcar || !feito(chave) {
                passo.set(0);
                aberto.set(true);
            }
        }),
    );
    ouvir(
        "keydown",
        false,
        Box::new(move |ev| {
            if !aberto.get_untracked() {
                return;
            }
            let Some(k) = ev.dyn_ref::<web_sys::KeyboardEvent>().map(|k| k.key()) else {
                return;
            };
            match k.as_str() {
                "Escape" => fechar(),
                "ArrowRight" => proximo(),
                "ArrowLeft" => anterior(),
                _ => return,
            }
            ev.prevent_default();
        }),
    );
    for (nome, captura) in [("scroll", true), ("resize", false)] {
        ouvir(
            nome,
            captura,
            Box::new(move |_| {
                if aberto.get_untracked() {
                    medir_agora();
                }
            }),
        );
    }
    on_cleanup(|| {
        OUVINTES.with(|o| {
            if let Some(w) = web_sys::window() {
                for (nome, captura, c) in o.borrow_mut().drain(..) {
                    let _ = w.remove_event_listener_with_callback_and_bool(
                        nome,
                        c.as_ref().unchecked_ref(),
                        captura,
                    );
                }
            }
        });
    });

    // A cada passo: traz o item para a vista e mede depois que a rolagem assenta.
    Effect::new(move |_| {
        if !aberto.get() {
            return;
        }
        let p = passo.get();
        tela.set(janela());
        let Some(nome) = passos[p].alvo else {
            caixa.set(None);
            return;
        };
        let Some(el) = alvo(nome) else {
            caixa.set(None);
            return;
        };
        let (_, vh) = janela();
        if janela().0 < CELULAR {
            let r = el.get_bounding_client_rect();
            let diff = r.top() + r.height() / 2.0 - (vh - ALTURA_CEL) / 2.0;
            if diff.abs() > 40.0 {
                let o = web_sys::ScrollToOptions::new();
                o.set_top(diff);
                o.set_behavior(web_sys::ScrollBehavior::Smooth);
                if let Some(w) = web_sys::window() {
                    w.scroll_by_with_scroll_to_options(&o);
                }
            }
        } else {
            let o = web_sys::ScrollIntoViewOptions::new();
            o.set_behavior(web_sys::ScrollBehavior::Smooth);
            o.set_block(web_sys::ScrollLogicalPosition::Center);
            o.set_inline(web_sys::ScrollLogicalPosition::Nearest);
            el.scroll_into_view_with_scroll_into_view_options(&o);
        }
        set_timeout(
            move || {
                if aberto.get_untracked() && passo.get_untracked() == p {
                    medir_agora();
                }
            },
            Duration::from_millis(400),
        );
    });

    // Vai para o body, como o antigo: fica acima da barra lateral e pega o tema da página.
    view! { <Portal>{move || {
        if !aberto.get() {
            return None;
        }
        // O passo é lido aqui: o balão nasce de novo (e anima) a cada passo.
        let p = passo.get();
        Some(view! {
            <svg class="tour-backdrop-in" style="position: fixed; inset: 0px; width: 100%; height: 100%; z-index: 9997; pointer-events: none;">
                <defs>
                    <mask id="tour-spotlight-mask">
                        <rect x="0" y="0" width="100%" height="100%" fill="white"></rect>
                        {move || caixa.get().map(|(t, l, w, h)| view! {
                            <rect x=l y=t width=w height=h rx="10" ry="10" fill="black" style=format!("transition: {TRANSICAO};")></rect>
                        })}
                    </mask>
                </defs>
                <rect x="0" y="0" width="100%" height="100%" fill="rgba(0,0,0,0.78)" mask="url(#tour-spotlight-mask)"></rect>
            </svg>
            <div style="position: fixed; inset: 0px; z-index: 9998;" on:click=move |_| fechar()></div>
            {move || caixa.get().map(|(t, l, w, h)| view! {
                <div class="tour-pulse-ring" style=format!("position: fixed; top: {t}px; left: {l}px; width: {w}px; height: {h}px; border-radius: 10px; border: 2px solid var(--primary); z-index: 9999; pointer-events: none; transition: top 0.35s cubic-bezier(0.4,0,0.2,1), left 0.35s cubic-bezier(0.4,0,0.2,1), width 0.35s cubic-bezier(0.4,0,0.2,1), height 0.35s cubic-bezier(0.4,0,0.2,1);")></div>
            })}
            {move || {
                let movel = tela.get().0 < CELULAR;
                if movel {
                    folha(passos, p, caixa, passo, fechar, proximo, anterior).into_any()
                } else {
                    balao(passos, p, caixa, tela, passo, fechar, proximo, anterior).into_any()
                }
            }}
        })
    }}</Portal> }
}

fn pontos(total: usize, passo: RwSignal<usize>, atual: usize, movel: bool) -> impl IntoView {
    (0..total)
        .map(|k| {
            let cls = match (k == atual, movel) {
                (true, false) => "h-1.5 rounded-full transition-all duration-300 w-5 bg-primary",
                (true, true) => "h-1.5 rounded-full transition-all duration-300 w-6 bg-primary",
                (false, false) => "h-1.5 rounded-full transition-all duration-300 w-1.5 bg-muted-foreground/25 hover:bg-muted-foreground/50",
                (false, true) => "h-1.5 rounded-full transition-all duration-300 w-1.5 bg-muted-foreground/25",
            };
            view! { <button class=cls aria-label=format!("Ir ao passo {}", k + 1) on:click=move |_| passo.set(k)></button> }
        })
        .collect_view()
}

fn numero(p: usize, caixa: RwSignal<Option<Caixa>>) -> impl IntoView {
    move || {
        if caixa.with(Option::is_some) {
            view! { <div class="shrink-0 mt-0.5 flex items-center justify-center rounded-full text-[10px] font-bold w-5 h-5 bg-primary text-primary-foreground">{p + 1}</div> }.into_any()
        } else {
            view! { <div class="shrink-0 mt-0.5 flex items-center justify-center rounded-full text-[10px] font-bold w-5 h-5 bg-primary/20 text-primary">{ic(SPARKLES, "h-3 w-3")}</div> }.into_any()
        }
    }
}

fn barra(total: usize, p: usize) -> impl IntoView {
    let pct = (p + 1) as f64 / total as f64 * 100.0;
    view! {
        <div class="h-0.75 w-full bg-muted">
            <div class="h-full bg-primary transition-all duration-500" style=format!("width: {pct}%;")></div>
        </div>
    }
}

fn botoes(
    total: usize,
    p: usize,
    movel: bool,
    proximo: impl Fn() + Copy + Send + Sync + 'static,
    anterior: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let ultimo = p + 1 == total;
    let (volta, segue, icone) = if movel {
        (
            format!("{BASE} {CONTORNO} h-9 w-9 p-0 text-sm gap-1.5"),
            format!("{BASE} {PRIMARIO} h-9 px-4 text-sm gap-1.5"),
            "h-4 w-4",
        )
    } else {
        (
            format!("{BASE} {CONTORNO} h-8 w-8 p-0 text-sm gap-1.5"),
            format!("{BASE} {PRIMARIO} h-8 px-3.5 text-xs gap-1.5"),
            "h-3.5 w-3.5",
        )
    };
    view! {
        <div class=if movel { "flex items-center gap-2 shrink-0" } else { "flex items-center gap-1.5 shrink-0" }>
            {(p > 0).then(|| view! {
                <button data-slot="button" class=volta title=(!movel).then_some("Anterior") on:click=move |_| anterior()>
                    {ic(i::CHEVRON_LEFT, "h-4 w-4")}
                </button>
            })}
            <button data-slot="button" class=segue on:click=move |_| proximo()>
                {if ultimo {
                    view! { {ic(i::CHECK_CIRCLE, icone)} "Concluir" }.into_any()
                } else {
                    view! { "Próximo" {ic(i::CHEVRON_RIGHT, icone)} }.into_any()
                }}
            </button>
        </div>
    }
}

fn parar(ev: web_sys::MouseEvent) {
    ev.stop_propagation();
}

#[allow(clippy::too_many_arguments)]
fn balao(
    passos: &'static [Passo],
    p: usize,
    caixa: RwSignal<Option<Caixa>>,
    tela: RwSignal<(f64, f64)>,
    passo: RwSignal<usize>,
    fechar: impl Fn() + Copy + Send + Sync + 'static,
    proximo: impl Fn() + Copy + Send + Sync + 'static,
    anterior: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let lado = passos[p].lado;
    let n = passos.len();
    let estilo = move || match caixa.get() {
        None => format!(
            "position: fixed; top: 50%; left: 50%; transform: translate(-50%, -50%); width: {LARGURA}px; z-index: 10000;"
        ),
        Some(c) => {
            let (top, left) = posicao(c, lado, tela.get());
            format!(
                "position: fixed; top: {top}px; left: {left}px; width: {LARGURA}px; z-index: 10000;"
            )
        }
    };
    let seta = move || {
        let c = caixa.get()?;
        let (_, l, w, _) = c;
        let (_, left) = posicao(c, lado, tela.get());
        let x = (l + w / 2.0 - left - SETA).clamp(SETA, LARGURA - SETA * 3.0);
        let borda = if lado == Lado::Baixo {
            format!(
                "top: {}px; border-bottom: 9px solid var(--border);",
                -(SETA * 2.0 - 1.0)
            )
        } else {
            format!(
                "bottom: {}px; border-top: 9px solid var(--border);",
                -(SETA * 2.0 - 1.0)
            )
        };
        Some(view! {
            <div style=format!("position: absolute; {borda} left: {x}px; width: 0px; height: 0px; border-left: 8px solid transparent; border-right: 8px solid transparent;")></div>
        })
    };
    view! {
        <div class="tour-tooltip-in" style=estilo on:click=parar>
            {seta}
            <div class="rounded-xl border border-border bg-card shadow-2xl overflow-hidden">
                {barra(passos.len(), p)}
                <div class="p-4 flex flex-col gap-3">
                    <div class="flex items-start justify-between gap-2">
                        <div class="flex items-start gap-2.5 min-w-0">
                            {numero(p, caixa)}
                            <div class="min-w-0">
                                <div class="text-[10px] font-medium text-muted-foreground uppercase tracking-wider mb-0.5">
                                    {format!("Passo {} de {}", p + 1, passos.len())}
                                </div>
                                <h3 class="text-sm font-semibold text-foreground leading-snug">{passos[p].titulo}</h3>
                            </div>
                        </div>
                        <button class="shrink-0 rounded-md p-1 text-muted-foreground hover:text-foreground hover:bg-muted/60 transition-colors"
                            title="Fechar (Esc)" on:click=move |_| fechar()>
                            {ic(i::X, "h-3.5 w-3.5")}
                        </button>
                    </div>
                    <p class="text-xs text-muted-foreground leading-relaxed pl-7">{passos[p].texto}</p>
                    <div class="pl-7 flex items-center gap-1.5 flex-wrap">
                        {[("←", "anterior"), ("→", "próximo"), ("Esc", "fechar")].into_iter().enumerate().map(|(k, (tecla, nome))| view! {
                            <span class="flex items-center gap-1 text-[10px] text-muted-foreground/55">
                                <kbd class="rounded border border-border bg-muted px-1 py-0.5 font-mono text-[9px]">{tecla}</kbd>
                                <span>{nome}</span>
                                {(k < 2).then(|| view! { <span class="mx-0.5 opacity-40">"·"</span> })}
                            </span>
                        }).collect_view()}
                    </div>
                    <div class="flex items-center justify-between gap-2">
                        <div class="flex items-center gap-1.5 pl-7">{pontos(n, passo, p, false)}</div>
                        {botoes(n, p, false, proximo, anterior)}
                    </div>
                </div>
            </div>
        </div>
    }
}

#[allow(clippy::too_many_arguments)]
fn folha(
    passos: &'static [Passo],
    p: usize,
    caixa: RwSignal<Option<Caixa>>,
    passo: RwSignal<usize>,
    fechar: impl Fn() + Copy + Send + Sync + 'static,
    proximo: impl Fn() + Copy + Send + Sync + 'static,
    anterior: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    view! {
        <div class="tour-tooltip-in" on:click=parar
            style="position: fixed; bottom: 0px; left: 0px; right: 0px; z-index: 10000; padding: 0 0 env(safe-area-inset-bottom, 0);">
            <div class="rounded-t-2xl border-t border-x border-border bg-card shadow-2xl overflow-hidden">
                <div class="flex justify-center pt-2.5 pb-1">
                    <div class="w-10 h-1 rounded-full bg-muted-foreground/20"></div>
                </div>
                {barra(passos.len(), p)}
                <div class="p-4 flex flex-col gap-3">
                    <div class="flex items-start justify-between gap-2">
                        <div class="flex items-start gap-2.5 min-w-0 flex-1">
                            {numero(p, caixa)}
                            <div class="min-w-0 flex-1">
                                <div class="text-[10px] font-medium text-muted-foreground uppercase tracking-wider mb-0.5">
                                    {format!("Passo {} de {}", p + 1, passos.len())}
                                </div>
                                <h3 class="text-sm font-semibold text-foreground leading-snug">{passos[p].titulo}</h3>
                            </div>
                        </div>
                        <button class="shrink-0 rounded-md p-1.5 text-muted-foreground hover:text-foreground hover:bg-muted/60 transition-colors"
                            on:click=move |_| fechar()>
                            {ic(i::X, "h-4 w-4")}
                        </button>
                    </div>
                    <p class="text-sm text-muted-foreground leading-relaxed pl-7">{passos[p].texto}</p>
                    <div class="flex items-center justify-between gap-3 pt-1">
                        <div class="flex items-center gap-2 pl-7">{pontos(passos.len(), passo, p, true)}</div>
                        {botoes(passos.len(), p, true, proximo, anterior)}
                    </div>
                </div>
            </div>
        </div>
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn balao_fica_dentro_da_janela() {
        // Item no topo, balão embaixo dele e centrado.
        assert_eq!(
            posicao((100.0, 400.0, 200.0, 50.0), Lado::Baixo, (1360.0, 900.0)),
            (164.0, 346.0)
        );
        // Sem espaço em cima: encosta na margem de 10.
        assert_eq!(
            posicao((50.0, 0.0, 100.0, 50.0), Lado::Cima, (1360.0, 900.0)),
            (10.0, 10.0)
        );
        // Perto da borda direita.
        assert_eq!(
            posicao((300.0, 1300.0, 60.0, 40.0), Lado::Baixo, (1360.0, 900.0)).1,
            1360.0 - LARGURA - 10.0
        );
    }
}
