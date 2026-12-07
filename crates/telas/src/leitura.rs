//! O modo de leitura: página a página ou rolagem contínua, zoom, o menu "Aa" dos balões e
//! os balões traduzidos desenhados por cima das páginas que ainda não têm imagem traduzida.

use std::cell::RefCell;

use leptos::html::Div;
use leptos::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{IntersectionObserver, IntersectionObserverEntry};

use crate::baloes::{
    camada, pedir_traducao, pode_traduzir, sobreposicao, soltar_gestos, travar_gestos,
};
use crate::estilo::*;
use crate::icones as i;
use crate::leitor::{Estado, ic, marcar_lidas, url};
use crate::modelo::*;
use crate::sugestoes::proximo;

const DESLIZE_MIN: f64 = 56.0;
const DESLIZE_PROPORCAO: f64 = 1.2;
const SETA_SELECT: &str = "background-image: url(\"data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' fill='none' viewBox='0 0 20 20'%3e%3cpath stroke='%239ca3af' stroke-linecap='round' stroke-linejoin='round' stroke-width='1.5' d='M6 8l4 4 4-4'/%3e%3c/svg%3e\"); background-position: right 0.5rem center; background-repeat: no-repeat; background-size: 1.5em 1.5em; padding-right: 2.5rem";
/// Mesma seta da caixa de escolha antiga (ícone de 1rem, meio apagado).
pub(crate) const SETA_FONTE: &str = "background-image: url(\"data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' fill='none' viewBox='0 0 24 24'%3e%3cpath stroke='%239ca3af' stroke-linecap='round' stroke-linejoin='round' stroke-width='2' d='m6 9 6 6 6-6'/%3e%3c/svg%3e\"); background-position: right 0.5rem center; background-repeat: no-repeat; background-size: 1rem 1rem; padding-right: 2rem";

type Retorno = Closure<dyn FnMut(js_sys::Array, IntersectionObserver)>;

thread_local! {
    // Os observadores da rolagem e as funções que eles chamam (precisam viver enquanto observam).
    static OBSERVADORES: RefCell<Vec<(IntersectionObserver, Retorno)>> = const { RefCell::new(Vec::new()) };
}

fn desligar_observadores() {
    let velhos: Vec<_> = OBSERVADORES.with(|o| o.borrow_mut().drain(..).collect());
    for (o, _) in &velhos {
        o.disconnect();
    }
}

fn observador(
    raiz: &web_sys::Element,
    margem: &str,
    limites: &[f64],
    mut f: impl FnMut(Vec<IntersectionObserverEntry>, &IntersectionObserver) + 'static,
) -> Option<IntersectionObserver> {
    let retorno: Retorno = Closure::new(move |lista: js_sys::Array, o: IntersectionObserver| {
        f(lista.iter().filter_map(|x| x.dyn_into().ok()).collect(), &o);
    });
    let init = web_sys::IntersectionObserverInit::new();
    init.set_root(Some(raiz));
    init.set_root_margin(margem);
    let l: js_sys::Array = limites.iter().map(|x| JsValue::from_f64(*x)).collect();
    init.set_threshold(&l);
    let o = IntersectionObserver::new_with_options(retorno.as_ref().unchecked_ref(), &init).ok()?;
    OBSERVADORES.with(|v| v.borrow_mut().push((o.clone(), retorno)));
    Some(o)
}

fn id_da_pagina(el: &web_sys::Element) -> Option<u64> {
    el.get_attribute("data-reader-page-id")?.parse().ok()
}

fn fechar(e: Estado) {
    e.ia.reiniciar();
    e.aa_aberto.set(false);
    e.leitura.set(false);
}

fn atual(e: Estado) -> Option<Imagem> {
    e.imagens.with(|v| v.get(e.pagina.get()).cloned())
}

pub fn leitura(e: Estado) -> impl IntoView {
    // A página aberta conta como lida; as vizinhas já começam a baixar.
    Effect::new(move |_| {
        if e.modo.get() != Modo::Paginado {
            return;
        }
        let p = e.pagina.get();
        let vizinhas: Vec<Imagem> = e.imagens.with(|v| {
            if let Some(img) = v.get(p) {
                marcar_lidas(e, &[img.id]);
            }
            [p.checked_sub(1), Some(p + 1)]
                .into_iter()
                .flatten()
                .filter_map(|k| v.get(k).cloned())
                .collect()
        });
        for img in vizinhas {
            if let Ok(el) = web_sys::HtmlImageElement::new() {
                el.set_src(&url(e.id, &img));
            }
        }
    });
    // A página aberta traduz os balões que chegaram sem tradução.
    Effect::new(move |_| {
        if e.modo.get() != Modo::Paginado || !e.baloes_prontos.get() {
            return;
        }
        e.baloes.track();
        if let Some(img) = atual(e).filter(|i| pode_traduzir(e, i)) {
            pedir_traducao(e, img.id);
        }
    });
    let fora = window_event_listener(leptos::ev::pointerdown, move |ev| {
        if !e.aa_aberto.get_untracked() {
            return;
        }
        let dentro = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|el| el.closest("[data-aa-raiz]").ok().flatten())
            .is_some();
        if !dentro {
            e.aa_aberto.set(false);
        }
    });
    let esc = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() == "Escape" {
            e.aa_aberto.set(false);
        }
    });
    on_cleanup(move || {
        fora.remove();
        esc.remove();
    });

    view! {
        <div class="fixed inset-0 bg-background z-70 flex flex-col">
            {cabecalho(e)}
            {move || match e.modo.get() {
                Modo::Paginado => paginado(e).into_any(),
                Modo::Rolagem => rolagem(e).into_any(),
            }}
            {camada(e)}
        </div>
    }
}

fn cabecalho(e: Estado) -> impl IntoView {
    let traduzida_atual = move || atual(e).is_some_and(|i| traduzida(&i));
    let com_baloes = move || atual(e).is_some_and(|i| !traduzida(&i));
    let tem_baloes = move || atual(e).is_some_and(|i| !crate::baloes::itens(e, &i).is_empty());
    let carregando = move || atual(e).is_some_and(|i| e.ia.carregando(i.id));
    view! {
        <div class="flex-none bg-card border-b border-border p-2 sm:p-3">
            <div class="flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between">
                <div class="flex items-center justify-between gap-2 sm:gap-3">
                    <button data-slot="button" type="button" class=B_FECHAR on:click=move |_| fechar(e)>
                        {ic(i::X, "h-4 w-4 sm:h-5 sm:w-5")}
                        <span class="hidden sm:inline ml-2">"Fechar"</span>
                    </button>
                    <div class="flex items-center gap-1 sm:gap-1.5">
                        <button data-slot="button" type="button"
                            class=move || if e.modo.get() == Modo::Rolagem { B_ICONE_ATIVO } else { B_ICONE }
                            aria-label=move || if e.modo.get() == Modo::Paginado { "Alternar para scroll contínuo" } else { "Alternar para paginação" }
                            title=move || if e.modo.get() == Modo::Paginado { "Scroll contínuo" } else { "Paginação" }
                            on:click=move |_| e.modo.update(|m| *m = if *m == Modo::Paginado { Modo::Rolagem } else { Modo::Paginado })>
                            {ic(i::ROWS, "h-4 w-4")}
                        </button>
                        <button data-slot="button" type="button" class=B_ICONE aria-label="Diminuir zoom"
                            on:click=move |_| e.zoom.update(|z| *z = (*z - 10).max(ZOOM_MIN))>
                            {ic(i::ZOOM_OUT, "h-4 w-4")}
                        </button>
                        <span class="text-[11px] w-9 text-center sm:text-xs sm:w-10">{move || format!("{}%", e.zoom.get())}</span>
                        <button data-slot="button" type="button" class=B_ICONE aria-label="Aumentar zoom"
                            on:click=move |_| e.zoom.update(|z| *z = (*z + 10).min(ZOOM_MAX))>
                            {ic(i::ZOOM_IN, "h-4 w-4")}
                        </button>
                        {move || com_baloes().then(|| menu_aa(e))}
                    </div>
                </div>
                <div class="flex min-w-0 flex-wrap items-center gap-1 sm:justify-center sm:gap-2">
                    {move || traduzida_atual().then(|| view! {
                        <span class="text-[10px] sm:text-xs bg-green-500/20 text-green-500 dark:text-green-300 px-2 py-0.5 rounded-full">"Traduzida"</span>
                    })}
                    {move || com_baloes().then(|| {
                        let (tem, lendo) = (tem_baloes(), carregando());
                        view! {
                            <span class="text-[10px] sm:text-xs bg-blue-500/15 text-blue-600 dark:text-blue-300 px-2 py-0.5 rounded-full">
                                <span class="sm:hidden">{if lendo { "OCR..." } else if tem { "Overlay OCR" } else { "Sem boxes" }}</span>
                                <span class="hidden sm:inline">{if lendo { "Carregando boxes..." } else if tem { "Overlay OCR ativo" } else { "Sem boxes OCR" }}</span>
                            </span>
                        }
                    })}
                    {move || (e.ia.selecao.get() && com_baloes()).then(|| view! {
                        <span class="text-[10px] sm:text-xs rounded-full border border-primary/40 bg-primary/15 px-2 py-0.5 text-primary">"Selecione arrastando"</span>
                    })}
                    {move || atual(e).is_some_and(|i| processando(&i)).then(|| view! {
                        <span class="text-[10px] sm:text-xs bg-primary/20 text-primary px-2 py-0.5 rounded-full flex items-center gap-1">
                            {ic(i::LOADER, "h-3 w-3 animate-spin")} "Processando"
                        </span>
                    })}
                </div>
            </div>
        </div>
    }
}

/// Um ajuste com "-" e "+", como os do menu "Aa".
fn passo(
    titulo: &'static str,
    nome: &'static str,
    valor: impl Fn() -> f64 + Copy + Send + Sync + 'static,
    rotulo: impl Fn(f64) -> String + Copy + Send + Sync + 'static,
    (min, max, salto): (f64, f64, f64),
    mudar: impl Fn(f64) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    view! {
        <div class="space-y-1">
            <p class="text-[11px] text-muted-foreground">{titulo}</p>
            <div class="flex items-center justify-between gap-1">
                <button data-slot="button" type="button" class=B_PASSO aria-label=format!("Diminuir {nome} do overlay OCR")
                    disabled=move || valor() <= min on:click=move |_| mudar(limitar(valor() - salto, min, max))>"-"</button>
                <span class="min-w-[64px] text-center text-sm font-semibold text-foreground">{move || rotulo(valor())}</span>
                <button data-slot="button" type="button" class=B_PASSO aria-label=format!("Aumentar {nome} do overlay OCR")
                    disabled={move || valor() >= max} on:click=move |_| mudar(limitar(valor() + salto, min, max))>"+"</button>
            </div>
        </div>
    }
}

fn duas_opcoes(
    titulo: &'static str,
    (a, b): (&'static str, &'static str),
    primeira: impl Fn() -> bool + Copy + Send + Sync + 'static,
    escolher: impl Fn(bool) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    view! {
        <div class="space-y-1">
            <p class="text-[11px] text-muted-foreground">{titulo}</p>
            <div class="grid grid-cols-2 gap-1">
                <button data-slot="button" type="button" class=move || if primeira() { B_OPCAO_ATIVA } else { B_OPCAO }
                    on:click=move |_| escolher(true)>{a}</button>
                <button data-slot="button" type="button" class=move || if primeira() { B_OPCAO } else { B_OPCAO_ATIVA }
                    on:click=move |_| escolher(false)>{b}</button>
            </div>
        </div>
    }
}

fn menu_aa(e: Estado) -> impl IntoView {
    let ajuste =
        move |f: fn(&mut Ajustes, f64)| move |v: f64| e.baloes.update(|b| f(&mut b.ajustes, v));
    let pct = |v: f64| format!("{}%", (v * 100.0).round());
    view! {
        <div class="relative" data-aa-raiz="">
            <button data-slot="popover-trigger" type="button" aria-label="Abrir ajuste de fonte do overlay OCR"
                aria-expanded=move || e.aa_aberto.get().to_string()
                data-state=move || if e.aa_aberto.get() { "open" } else { "closed" }
                class=move || if e.aa_aberto.get() { B_AA_ABERTO } else { B_AA }
                on:click=move |_| e.aa_aberto.update(|a| *a = !*a)>
                <span class="text-[11px] font-semibold leading-none">"Aa"</span>
                {move || ic(i::CHEVRON_DOWN, if e.aa_aberto.get() { "h-3.5 w-3.5 transition-transform rotate-180" } else { "h-3.5 w-3.5 transition-transform" })}
            </button>
            {move || e.aa_aberto.get().then(|| view! {
                <div data-slot="popover-content" data-state="open" data-side="bottom" data-align="end" class=POP_AA
                    style="position: absolute; right: 0; top: calc(100% + 8px)">
                    <div class="space-y-2.5">
                        <p class="text-[11px] text-muted-foreground">"Tamanho da fonte"</p>
                        <div class="flex items-center justify-between gap-1">
                            <button data-slot="button" type="button" class=B_PASSO aria-label="Diminuir fonte do overlay OCR"
                                disabled=move || e.baloes.with(|b| b.ajustes.escala <= ESCALA_FONTE.0)
                                on:click=move |_| e.baloes.update(|b| b.ajustes.escala = limitar(b.ajustes.escala - ESCALA_FONTE.2, ESCALA_FONTE.0, ESCALA_FONTE.1))>"-"</button>
                            <span class="min-w-[64px] text-center text-sm font-semibold text-foreground">
                                {move || format!("{}%", (e.baloes.with(|b| b.ajustes.escala) / ESCALA_FONTE.3 * 100.0).round())}
                            </span>
                            <button data-slot="button" type="button" class=B_PASSO aria-label="Aumentar fonte do overlay OCR"
                                disabled={move || e.baloes.with(|b| b.ajustes.escala >= ESCALA_FONTE.1)}
                                on:click=move |_| e.baloes.update(|b| b.ajustes.escala = limitar(b.ajustes.escala + ESCALA_FONTE.2, ESCALA_FONTE.0, ESCALA_FONTE.1))>"+"</button>
                        </div>
                        <div class="space-y-1">
                            <p class="text-[11px] text-muted-foreground">"Tipo de fonte"</p>
                            <select data-slot="select-trigger" data-size="default" class=SELECT_FONTE aria-label="Fonte" style=SETA_FONTE
                                prop:value=move || e.baloes.with(|b| b.ajustes.fonte.clone())
                                on:change=move |ev| { let v = event_target_value(&ev); e.baloes.update(|b| b.ajustes.fonte = v); }>
                                {FONTES.iter().map(|(chave, rotulo, css)| view! {
                                    <option value=*chave style=format!("font-family: {css}")>{*rotulo}</option>
                                }).collect_view()}
                            </select>
                        </div>
                        {duas_opcoes("Texto exibido", ("Traduzido", "Original"),
                            move || e.texto.get() == Texto::Traduzido,
                            move |t| e.texto.set(if t { Texto::Traduzido } else { Texto::Original }))}
                        {passo("Densidade", "densidade", move || e.baloes.with(|b| b.ajustes.densidade), pct,
                            (DENSIDADE.0, DENSIDADE.1, DENSIDADE.2), ajuste(|a, v| a.densidade = v))}
                        {passo("Opacidade", "opacidade", move || e.baloes.with(|b| b.ajustes.opacidade), pct,
                            (OPACIDADE.0, OPACIDADE.1, OPACIDADE.2), ajuste(|a, v| a.opacidade = v))}
                        {duas_opcoes("Formato global", ("Retângulo", "Oval"),
                            move || !e.baloes.with(|b| b.ajustes.oval),
                            move |ret| e.baloes.update(|b| b.ajustes.oval = !ret))}
                        <div class="space-y-1">
                            <p class="text-[11px] text-muted-foreground">"Seleção de área"</p>
                            <button data-slot="button" type="button"
                                class=move || if e.ia.selecao.get() { BB_PRI_LARGO } else { BB_OUT_LARGO }
                                on:click=move |_| {
                                    e.aa_aberto.set(false);
                                    e.ia.rascunho.set(None);
                                    e.ia.limpar();
                                    e.ia.selecao.update(|s| *s = !*s);
                                }>
                                {move || if e.ia.selecao.get() { "Seleção ligada" } else { "Selecionar área" }}
                            </button>
                            <p class="text-[10px] leading-snug text-muted-foreground">
                                "Esta opção seleciona a área que deseja traduzir manualmente."
                            </p>
                        </div>
                        <p class="text-[10px] leading-snug text-muted-foreground">
                            "2x no balão para editar. Ative \"Arrastar\" no menu para mover."
                        </p>
                    </div>
                </div>
            })}
        </div>
    }
}

fn paginado(e: Estado) -> impl IntoView {
    let inicio = StoredValue::new(None::<(f64, f64)>);
    let travado = StoredValue::new(false);
    let ir = move |delta: i32| {
        let ultima = e.imagens.with_untracked(Vec::len).saturating_sub(1);
        e.pagina.update(|p| {
            *p = if delta < 0 {
                p.saturating_sub(1)
            } else {
                (*p + 1).min(ultima)
            }
        });
    };
    let zona = NodeRef::<Div>::new();
    gestos(zona);
    view! {
        <div node_ref=zona data-leitor-zona="" class="relative flex-1 overflow-auto bg-muted/30" style="touch-action: pan-y"
            on:touchstart=move |ev: web_sys::TouchEvent| {
                let no_balao = ev
                    .target()
                    .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                    .and_then(|el| el.closest("[data-ocr-overlay-interactive=\"true\"]").ok().flatten())
                    .is_some();
                let toque = ev.touches().get(0).filter(|_| ev.touches().length() == 1 && !no_balao && !e.ia.selecao.get_untracked());
                inicio.set_value(toque.as_ref().map(|t| (f64::from(t.client_x()), f64::from(t.client_y()))));
                travado.set_value(toque.is_none());
            }
            on:touchmove=move |ev: web_sys::TouchEvent| {
                // Pinça com dois dedos não vira zoom da janela inteira.
                if ev.touches().length() > 1 {
                    ev.prevent_default();
                    travado.set_value(true);
                    return;
                }
                let (Some((x, y)), Some(t)) = (inicio.get_value(), ev.touches().get(0)) else { return };
                if (f64::from(t.client_y()) - y).abs() > (f64::from(t.client_x()) - x).abs() {
                    travado.set_value(true);
                }
            }
            on:touchend=move |ev: web_sys::TouchEvent| {
                let (comeco, preso) = (inicio.get_value(), travado.get_value());
                inicio.set_value(None);
                travado.set_value(false);
                let (Some((x, y)), false, Some(t)) = (comeco, preso, ev.changed_touches().get(0)) else { return };
                let (dx, dy) = (f64::from(t.client_x()) - x, f64::from(t.client_y()) - y);
                if dx.abs() >= DESLIZE_MIN && dx.abs() >= dy.abs() * DESLIZE_PROPORCAO {
                    ir(if dx < 0.0 { 1 } else { -1 });
                }
            }>
            {escurecer(e)}
            <div class="min-h-full flex items-center justify-center p-2 sm:p-4">
                <div class="relative w-full min-h-[280px] sm:min-h-[420px]"
                    style=move || format!("max-width: {}px", (e.zoom.get() * 6).min(1200))>
                    {move || atual(e).map(|img| pagina(e, img))}
                </div>
            </div>
        </div>
        {move || (e.pagina.get() + 1 == e.imagens.with(Vec::len)).then(|| proximo(e, false))}
        {rodape(e, ir)}
    }
}

fn pagina(e: Estado, img: Imagem) -> impl IntoView {
    let endereco = url(e.id, &img);
    let (u1, u2, u3) = (endereco.clone(), endereco.clone(), endereco.clone());
    let carregando = Memo::new(move |_| !e.carregadas.with(|c| c.contains(&u1)));
    let carregando = move || carregando.get();
    let trabalhando = processando(&img);
    let id = img.id;
    view! {
        {move || carregando().then(|| view! {
            <div class="absolute inset-0 z-10"><div data-slot="skeleton" class=SK_LEITURA></div></div>
        })}
        <div class="relative mx-auto w-full" data-ocr-overlay-host=id
            style=move || format!("transform: scale({}); transform-origin: top center", f64::from(e.zoom.get()) / 100.0)>
            <img src=endereco alt=format!("Página {}", img.pagina()) loading="eager" decoding="async" fetchpriority="high"
                class=move || format!("w-full h-auto block mx-auto transition-opacity duration-200 {}",
                    if carregando() { "opacity-0" } else if trabalhando { "opacity-40" } else { "opacity-100" })
                on:load=move |ev| {
                    let el: web_sys::HtmlImageElement = event_target(&ev);
                    e.tamanhos.update(|t| { t.insert(id, (f64::from(el.natural_width()), f64::from(el.natural_height()))); });
                    e.carregadas.update(|c| { c.insert(u2.clone()); });
                }
                on:error=move |_| e.carregadas.update(|c| { c.insert(u3.clone()); }) />
            {(!traduzida(&img)).then(|| sobreposicao(e, img.clone(), move || f64::from(e.zoom.get()) / 100.0, true))}
        </div>
    }
}

fn rodape(e: Estado, ir: impl Fn(i32) + Copy + Send + Sync + 'static) -> impl IntoView {
    let ultima = move || e.pagina.get() + 1 >= e.imagens.with(Vec::len);
    view! {
        <div class="flex-none bg-card border-t border-border p-3 sm:p-4">
            <div class="flex items-center justify-between gap-2 max-w-2xl mx-auto">
                <button data-slot="button" type="button" class=B_PAGINA disabled=move || e.pagina.get() == 0
                    on:click=move |_| ir(-1)>
                    {ic(i::CHEVRON_LEFT, "h-5 w-5")}
                    <span class="hidden sm:inline ml-1">"Ant."</span>
                </button>
                <div class="flex-1 max-w-[180px] sm:max-w-[220px]">
                    <select aria-label="Página"
                        class="w-full h-12 px-3 rounded-md border border-border bg-input text-foreground text-sm sm:text-base font-medium focus:outline-none focus:ring-2 focus:ring-ring appearance-none cursor-pointer text-center"
                        style=SETA_SELECT
                        prop:value=move || e.pagina.get().to_string()
                        on:change=move |ev| if let Ok(p) = event_target_value(&ev).parse() { e.pagina.set(p) }>
                        {move || {
                            let lidas = e.lidas.get();
                            e.imagens.get().into_iter().enumerate().map(|(k, img)| {
                                let texto = format!(
                                    "Página {}{}{}{}",
                                    img.pagina(),
                                    if traduzida(&img) { " (Traduzida)" } else { "" },
                                    if processando(&img) { " (Processando)" } else { "" },
                                    if lidas.contains(&img.id) { " ✓" } else { "" },
                                );
                                view! { <option value=k.to_string() selected=move || e.pagina.get_untracked() == k>{texto}</option> }
                            }).collect_view()
                        }}
                    </select>
                </div>
                {move || if ultima() {
                    view! {
                        <button data-slot="button" type="button" class=B_CONCLUIR on:click=move |_| fechar(e)>
                            {ic(i::CHECK_CIRCLE, "h-4 w-4 mr-1")}
                            <span>"Concluir"</span>
                        </button>
                    }.into_any()
                } else {
                    view! {
                        <button data-slot="button" type="button" class=B_PAGINA on:click=move |_| ir(1)>
                            <span class="hidden sm:inline mr-1">"Próx."</span>
                            {ic(i::CHEVRON_RIGHT, "h-5 w-5")}
                        </button>
                    }.into_any()
                }}
            </div>
        </div>
    }
}

fn rolagem(e: Estado) -> impl IntoView {
    let zona = NodeRef::<Div>::new();
    // Páginas que aparecem na tela contam como lidas; as que chegam perto começam a baixar.
    Effect::new(move |_| {
        let Some(z) = zona.get() else { return };
        e.imagens.track();
        desligar_observadores();
        let ler = observador(&z, "0px", &[0.12, 0.2, 0.35], move |lista, _| {
            let ids: Vec<u64> = lista
                .iter()
                .filter(|x| x.is_intersecting() && x.intersection_ratio() >= 0.12)
                .filter_map(|x| id_da_pagina(&x.target()))
                .collect();
            if !ids.is_empty() {
                marcar_lidas(e, &ids);
            }
        });
        let revelar = observador(&z, "300px 0px", &[0.0], move |lista, o| {
            let mut ids = Vec::new();
            for x in lista.iter().filter(|x| x.is_intersecting()) {
                ids.extend(id_da_pagina(&x.target()));
                o.unobserve(&x.target());
            }
            if !ids.is_empty() {
                e.reveladas.update(|r| r.extend(ids));
            }
        });
        let Ok(nos) = z.query_selector_all("[data-reader-page-id]") else {
            return;
        };
        for k in 0..nos.length() {
            let Some(no) = nos
                .get(k)
                .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
            else {
                continue;
            };
            if let Some(o) = &ler {
                o.observe(&no);
            }
            let visto =
                id_da_pagina(&no).is_some_and(|id| e.reveladas.with_untracked(|r| r.contains(&id)));
            if let (Some(o), false) = (&revelar, visto) {
                o.observe(&no);
            }
        }
    });
    on_cleanup(desligar_observadores);
    gestos(zona);
    let nome = move || {
        e.secao
            .with(|s| s.as_ref().map(|s| s.name.clone()).unwrap_or_default())
    };
    view! {
        <div node_ref=zona data-leitor-zona="" class="relative flex-1 overflow-auto bg-muted/30" style="touch-action: pan-y">
            {escurecer(e)}
            <div class="flex flex-col items-center p-2 sm:p-4">
                {move || e.imagens.get().into_iter().map(|img| pagina_rolagem(e, img)).collect_view()}
                <div class="w-full pt-8 pb-4 flex flex-col items-center gap-4 border-t border-border mt-4">
                    <div class="text-center space-y-1">
                        <p class="text-sm font-medium text-foreground">"Chegou ao fim da seção!"</p>
                        {move || { let n = nome(); (!n.is_empty()).then(|| view! {
                            <p class="text-xs text-muted-foreground truncate max-w-[20ch]" title=n.clone()>{n.clone()}</p>
                        }) }}
                    </div>
                    {proximo(e, true)}
                    <button data-slot="button" type="button" class=B_CONCLUIR_FIM on:click=move |_| fechar(e)>
                        {ic(i::CHECK_CIRCLE, "h-4 w-4")} "Concluir leitura"
                    </button>
                </div>
            </div>
        </div>
    }
}

fn pagina_rolagem(e: Estado, img: Imagem) -> impl IntoView {
    let id = img.id;
    let endereco = url(e.id, &img);
    let (u1, u2) = (endereco.clone(), endereco.clone());
    let revelada = move || e.reveladas.with(|r| r.contains(&id));
    let trabalhando = processando(&img);
    let img2 = img.clone();
    view! {
        <div class="relative" data-reader-page-id=id data-ocr-overlay-host=id data-scroll-image-id=id
            style=move || format!("width: {}%; min-width: 100px", e.zoom.get())>
            {move || (!revelada()).then(|| view! { <div class="w-full bg-muted/40" style="aspect-ratio: 3/4"></div> })}
            <img src=move || revelada().then(|| endereco.clone()) alt=format!("Página {}", img.pagina()) decoding="async"
                class=move || format!("w-full h-auto block transition-opacity duration-200{}{}",
                    if revelada() { "" } else { " hidden" }, if trabalhando { " opacity-40" } else { "" })
                on:load=move |ev| {
                    let el: web_sys::HtmlImageElement = event_target(&ev);
                    e.tamanhos.update(|t| { t.insert(id, (f64::from(el.natural_width()), f64::from(el.natural_height()))); });
                    e.carregadas.update(|c| { c.insert(u1.clone()); });
                    if let Some(i) = e.imagens.with_untracked(|v| v.iter().find(|i| i.id == id).cloned()).filter(|i| pode_traduzir(e, i)) {
                        pedir_traducao(e, i.id);
                    }
                }
                on:error=move |_| e.carregadas.update(|c| { c.insert(u2.clone()); }) />
            {(!traduzida(&img)).then(|| sobreposicao(e, img.clone(), || 1.0, true))}
            {move || (!traduzida(&img2) && e.ia.carregando(id)).then(|| view! {
                <div class="absolute right-2 top-2 rounded-full border border-blue-500/35 bg-blue-500/15 px-2 py-1 text-[10px] font-medium text-blue-600 dark:text-blue-300">"OCR..."</div>
            })}
            {trabalhando.then(|| view! {
                <div class="absolute inset-0 bg-background/75 flex items-center justify-center">
                    <div class="text-center px-4">
                        {ic(i::LOADER, "h-8 w-8 animate-spin mx-auto text-primary mb-2")}
                        <p class="text-foreground font-medium text-xs">"Processando..."</p>
                    </div>
                </div>
            })}
        </div>
    }
}

/// A tela escurece enquanto a seleção de área está ligada.
fn escurecer(e: Estado) -> impl IntoView {
    move || {
        e.ia.selecao.get().then(
            || view! { <div class="pointer-events-none absolute inset-0 z-[1] bg-black/25"></div> },
        )
    }
}

/// Pinça e gestos do Safari na zona de leitura não viram zoom da janela inteira.
fn gestos(zona: NodeRef<Div>) {
    let posta = StoredValue::new_local(None::<web_sys::Element>);
    Effect::new(move |_| {
        if let Some(z) = zona.get() {
            let z: web_sys::Element = z.into();
            if let Some(velha) = posta.get_value() {
                soltar_gestos(&velha);
            }
            travar_gestos(&z);
            posta.set_value(Some(z));
        }
    });
    on_cleanup(move || {
        if let Some(z) = posta.try_get_value().flatten() {
            soltar_gestos(&z);
        }
    });
}
