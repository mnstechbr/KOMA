//! "Próximo": as séries sugeridas no fim da leitura e no fim da tela da seção.

use leptos::html::Div;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;

use crate::api::obter;
use crate::icones as i;
use crate::leitor::{Estado, ic};

#[derive(Clone, PartialEq)]
pub struct Sugestao {
    pub id: u64,
    pub nome: String,
    pub capa: Option<String>,
}

/// Lê a lista `data[]` da resposta; itens sem id ficam de fora.
pub fn ler(v: &Value) -> Vec<Sugestao> {
    v.get("data")
        .and_then(Value::as_array)
        .map(|l| {
            l.iter()
                .filter_map(|s| {
                    let id = s.get("id")?.as_u64()?;
                    let capa = s
                        .pointer("/cover/image_id")
                        .and_then(Value::as_u64)
                        .map(|img| format!("/api/sections/{id}/images/{img}/original/view"));
                    Some(Sugestao {
                        id,
                        nome: s
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        capa,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn buscar(e: Estado) {
    spawn_local(async move {
        if let Ok((_, v)) = obter(&format!("/api/sections/{}/suggestions?limit=10", e.id)).await {
            e.sugestoes.set(ler(&v));
        }
    });
}

fn ir(href: String) -> impl Fn(web_sys::MouseEvent) + Clone {
    move |ev: web_sys::MouseEvent| {
        ev.prevent_default();
        crate::trocar(&href);
    }
}

fn nome_secao(e: Estado) -> String {
    e.secao
        .with(|s| s.as_ref().map(|s| s.name.clone()))
        .unwrap_or_else(|| "—".into())
}

/// Os tamanhos de cada lugar: página a página (pequeno) e rolagem (grande).
struct Medidas {
    caixa: &'static str,
    linha: &'static str,
    capa_mini: &'static str,
    livro_mini: &'static str,
    rotulo_mini: &'static str,
    nome_mini: &'static str,
    chevron_mini: &'static str,
    seta: &'static str,
    seta_ic: &'static str,
    aberto: &'static str,
    cabeca: &'static str,
    lendo: &'static str,
    lendo_nome: &'static str,
    fechar_ic: &'static str,
    grande: &'static str,
    capa: &'static str,
    capa_vazia: &'static str,
    livro: &'static str,
    rotulo: &'static str,
    nome: &'static str,
    seta2: &'static str,
    seta2_ic: &'static str,
    item: &'static str,
    item_livro: &'static str,
    selo: &'static str,
    rodape: &'static str,
}

const PAGINADO: Medidas = Medidas {
    caixa: "flex-none border-t border-border bg-card/95 px-3 py-2",
    linha: "flex flex-1 min-w-0 items-center gap-2.5 rounded-xl border border-border bg-muted/40 px-3 py-2 text-left transition-colors hover:bg-muted/70",
    capa_mini: "h-7 w-5 rounded object-cover shrink-0",
    livro_mini: "h-4 w-4 shrink-0 text-muted-foreground/40",
    rotulo_mini: "text-[10px] font-bold uppercase tracking-wide text-primary leading-none mb-0.5",
    nome_mini: "truncate text-[11px] font-semibold text-foreground",
    chevron_mini: "h-3.5 w-3.5 shrink-0 text-muted-foreground",
    seta: "flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-primary text-primary-foreground shadow-sm",
    seta_ic: "h-5 w-5",
    aberto: "overflow-hidden rounded-xl border border-border",
    cabeca: "flex items-center justify-between border-b border-border bg-muted/30 px-3 py-2",
    lendo: "text-[10px] text-muted-foreground shrink-0",
    lendo_nome: "truncate text-[10px] font-semibold text-foreground",
    fechar_ic: "h-3.5 w-3.5",
    grande: "flex items-center gap-3 px-3 py-2.5 hover:bg-muted/40 transition-colors group",
    capa: "h-9 w-7 rounded object-cover shrink-0",
    capa_vazia: "h-9 w-7 rounded bg-muted shrink-0 flex items-center justify-center",
    livro: "h-3.5 w-3.5 text-muted-foreground/40",
    rotulo: "text-[10px] font-bold uppercase tracking-wide text-primary",
    nome: "truncate text-xs font-semibold text-foreground",
    seta2: "flex h-7 w-7 shrink-0 items-center justify-center rounded-lg bg-primary text-primary-foreground",
    seta2_ic: "h-4 w-4",
    item: "group relative shrink-0 snap-start w-20 overflow-hidden block",
    item_livro: "h-4 w-4 text-muted-foreground/20",
    selo: "absolute top-1 left-1 flex h-4 min-w-4 items-center justify-center rounded-full bg-black/50 px-1",
    rodape: "absolute inset-x-0 bottom-0 p-1.5",
};

const ROLAGEM: Medidas = Medidas {
    caixa: "w-full max-w-xl",
    linha: "flex flex-1 min-w-0 items-center gap-3 rounded-2xl border border-border bg-muted/40 px-4 py-2.5 text-left transition-colors hover:bg-muted/70",
    capa_mini: "h-9 w-7 rounded-md object-cover shrink-0",
    livro_mini: "h-5 w-5 shrink-0 text-muted-foreground/40",
    rotulo_mini: "text-[11px] font-bold uppercase tracking-wide text-primary leading-none mb-0.5",
    nome_mini: "truncate text-sm font-semibold text-foreground",
    chevron_mini: "h-4 w-4 shrink-0 text-muted-foreground",
    seta: "flex h-12 w-12 shrink-0 items-center justify-center rounded-2xl bg-primary text-primary-foreground shadow-sm hover:scale-105 transition-transform",
    seta_ic: "h-6 w-6",
    aberto: "overflow-hidden rounded-2xl border border-border",
    cabeca: "flex items-center justify-between border-b border-border bg-muted/30 px-4 py-2.5",
    lendo: "text-xs text-muted-foreground shrink-0",
    lendo_nome: "truncate text-xs font-semibold text-foreground",
    fechar_ic: "h-4 w-4",
    grande: "flex items-center gap-4 px-4 py-3.5 hover:bg-muted/40 transition-colors group",
    capa: "h-12 w-9 rounded-lg object-cover shrink-0 shadow-sm",
    capa_vazia: "h-12 w-9 rounded-lg bg-muted shrink-0 flex items-center justify-center",
    livro: "h-4 w-4 text-muted-foreground/40",
    rotulo: "text-[11px] font-bold uppercase tracking-wide text-primary",
    nome: "truncate text-sm font-bold text-foreground",
    seta2: "flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-primary text-primary-foreground shadow-sm group-hover:scale-105 transition-transform",
    seta2_ic: "h-5 w-5",
    item: "group relative shrink-0 snap-start w-24 overflow-hidden block",
    item_livro: "h-5 w-5 text-muted-foreground/20",
    selo: "absolute top-1.5 left-1.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-black/50 px-1",
    rodape: "absolute inset-x-0 bottom-0 p-2",
};

/// O bloco "Próximo" do modo de leitura (`rolagem` escolhe os tamanhos maiores).
pub fn proximo(e: Estado, rolagem: bool) -> impl IntoView {
    let m = if rolagem { &ROLAGEM } else { &PAGINADO };
    move || {
        let lista = e.sugestoes.get();
        let primeira = lista.first()?.clone();
        let href = format!("/inicio/secoes/{}", primeira.id);
        let corpo = if !e.sug_aberta.get() {
            view! {
                <div class="flex items-center gap-2">
                    <button type="button" class=m.linha on:click=move |_| e.sug_aberta.set(true)>
                        {match primeira.capa.clone() {
                            Some(c) => view! { <img src=c alt="" class=m.capa_mini loading="lazy" decoding="async"/> }.into_any(),
                            None => ic(i::BOOK, m.livro_mini).into_any(),
                        }}
                        <div class="flex-1 min-w-0">
                            <p class=m.rotulo_mini>"Próximo"</p>
                            <p class=m.nome_mini>{primeira.nome.clone()}</p>
                        </div>
                        {ic(i::CHEVRON_UP, m.chevron_mini)}
                    </button>
                    <a href=href.clone() class=m.seta on:click=ir(href.clone())>{ic(i::CHEVRON_RIGHT, m.seta_ic)}</a>
                </div>
            }
            .into_any()
        } else {
            let mais = lista.len() > 1;
            view! {
                <div class=m.aberto>
                    <div class=m.cabeca>
                        <div class="flex items-center gap-2 min-w-0">
                            <span class=m.lendo>"Lendo"</span>
                            <span class=m.lendo_nome>{nome_secao(e)}</span>
                        </div>
                        <button type="button" class="ml-2 shrink-0 rounded p-0.5 text-muted-foreground hover:text-foreground"
                            on:click=move |_| e.sug_aberta.set(false)>
                            {ic(i::CHEVRON_DOWN, m.fechar_ic)}
                        </button>
                    </div>
                    <a href=href.clone() class=m.grande on:click=ir(href.clone())>
                        {match primeira.capa.clone() {
                            Some(c) => view! { <img src=c alt="" class=m.capa loading="lazy" decoding="async"/> }.into_any(),
                            None => view! { <div class=m.capa_vazia>{ic(i::BOOK, m.livro)}</div> }.into_any(),
                        }}
                        <div class="flex-1 min-w-0">
                            <p class=m.rotulo>"Próximo"</p>
                            <p class=m.nome>{primeira.nome.clone()}</p>
                        </div>
                        <div class=m.seta2>{ic(i::CHEVRON_RIGHT, m.seta2_ic)}</div>
                    </a>
                    {mais.then(|| view! {
                        <div class="border-t border-border">
                            <div class="flex gap-0 overflow-x-auto snap-x snap-mandatory scrollbar-none divide-x divide-border">
                                {lista.iter().enumerate().map(|(k, s)| {
                                    let href = format!("/inicio/secoes/{}", s.id);
                                    view! {
                                        <a href=href.clone() class=m.item on:click=ir(href)>
                                            <div class="relative aspect-3/4 w-full">
                                                {match s.capa.clone() {
                                                    Some(c) => view! { <img src=c alt=s.nome.clone() class="h-full w-full object-cover group-hover:scale-105 transition-transform duration-300" loading="lazy" decoding="async"/> }.into_any(),
                                                    None => view! { <div class="h-full w-full flex items-center justify-center bg-muted">{ic(i::BOOK, m.item_livro)}</div> }.into_any(),
                                                }}
                                                <div class="absolute inset-0 bg-gradient-to-t from-black/80 via-black/10 to-transparent"></div>
                                                <div class=m.selo><span class="text-[9px] font-bold text-white/80">{k + 1}</span></div>
                                                <div class=m.rodape>
                                                    <p class=if rolagem { "text-[10px] font-semibold leading-tight text-white line-clamp-2" } else { "text-[9px] font-semibold leading-tight text-white line-clamp-2" }>{s.nome.clone()}</p>
                                                </div>
                                            </div>
                                        </a>
                                    }
                                }).collect_view()}
                            </div>
                        </div>
                    })}
                </div>
            }
            .into_any()
        };
        Some(view! { <div class=m.caixa>{corpo}</div> })
    }
}

/// O fim da tela da seção: "Lendo agora", o próximo e o carrossel com setas.
pub fn fim_da_grade(e: Estado) -> impl IntoView {
    let pagina = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .and_then(|b| {
            b.trim_start_matches('?')
                .split('&')
                .find_map(|p| p.strip_prefix("page=").map(str::to_string))
        })
        .unwrap_or_else(|| "NaN".into());
    let pagina = StoredValue::new(pagina);
    let trilho = NodeRef::<Div>::new();
    let esq = RwSignal::new(false);
    let dir = RwSignal::new(true);
    let rolar = move |dx: f64| {
        if let Some(t) = trilho.get_untracked() {
            let o = web_sys::ScrollToOptions::new();
            o.set_left(dx);
            o.set_behavior(web_sys::ScrollBehavior::Smooth);
            t.scroll_by_with_scroll_to_options(&o);
        }
    };
    move || {
        let lista: Vec<Sugestao> = e
            .sugestoes
            .get()
            .into_iter()
            .filter(|s| s.id != e.id)
            .take(10)
            .collect();
        let primeira = lista.first()?.clone();
        let p = pagina.get_value();
        let href = format!("/inicio/secoes/{}?page={p}", primeira.id);
        let total = lista.len();
        Some(view! {
            <div class="space-y-2">
                <div class="rounded-2xl border border-border bg-card overflow-hidden">
                    <div class="flex items-center gap-2 border-b border-border px-4 py-2.5">
                        <span class="text-[11px] text-muted-foreground">"Lendo agora"</span>
                        <span class="truncate text-[11px] font-semibold text-foreground">{nome_secao(e)}</span>
                    </div>
                    <a href=href.clone() on:click=ir(href.clone())
                        class="flex items-center justify-between gap-3 px-4 py-3 transition-colors hover:bg-muted/40 active:scale-[0.98]">
                        <div class="min-w-0">
                            <p class="text-[11px] font-semibold uppercase tracking-wide text-primary">"Próximo"</p>
                            <p class="truncate text-sm font-bold text-foreground">{primeira.nome.clone()}</p>
                        </div>
                        <div class="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-primary text-primary-foreground shadow-sm">
                            {ic(i::CHEVRON_RIGHT, "h-5 w-5")}
                        </div>
                    </a>
                </div>
                <div class="overflow-hidden rounded-2xl border border-border bg-card">
                    <div class="flex items-center justify-between border-b border-border px-4 py-3">
                        <div class="flex items-center gap-2">
                            <span class="flex h-6 w-6 items-center justify-center rounded-md bg-primary/15">
                                {ic(i::BOOK, "h-3.5 w-3.5 text-primary")}
                            </span>
                            <span class="text-sm font-semibold text-foreground">"Mais sugestões"</span>
                        </div>
                        <span class="text-xs text-muted-foreground">{format!("{total} mangás")}</span>
                    </div>
                    <div class="relative">
                        <div node_ref=trilho class="flex overflow-x-auto snap-x snap-mandatory scrollbar-none divide-x divide-border"
                            on:scroll=move |_| if let Some(t) = trilho.get_untracked() {
                                esq.set(t.scroll_left() > 4);
                                dir.set(t.scroll_left() + t.client_width() < t.scroll_width() - 4);
                            }>
                            {lista.iter().enumerate().map(|(k, s)| {
                                let href = format!("/inicio/secoes/{}?page={p}", s.id);
                                view! {
                                    <a href=href.clone() on:click=ir(href) class="group relative shrink-0 snap-start w-40 sm:w-48 overflow-hidden block">
                                        <div class="relative aspect-3/4 w-full">
                                            {match s.capa.clone() {
                                                Some(c) => view! { <img src=c alt=s.nome.clone() class="h-full w-full object-cover transition-transform duration-500 group-hover:scale-105" loading="lazy" decoding="async"/> }.into_any(),
                                                None => view! { <div class="h-full w-full flex items-center justify-center bg-muted">{ic(i::BOOK, "h-10 w-10 text-muted-foreground/20")}</div> }.into_any(),
                                            }}
                                            <div class="absolute inset-0 bg-gradient-to-t from-black/90 via-black/20 to-transparent"></div>
                                            <div class="absolute top-2 left-2 flex h-5 min-w-5 items-center justify-center rounded-full bg-black/50 px-1.5 backdrop-blur-sm">
                                                <span class="text-[10px] font-bold tabular-nums text-white/80">{k + 1}</span>
                                            </div>
                                            <div class="absolute inset-x-0 bottom-0 p-3">
                                                <p class="text-xs font-semibold leading-snug text-white line-clamp-2 drop-shadow">{s.nome.clone()}</p>
                                            </div>
                                        </div>
                                    </a>
                                }
                            }).collect_view()}
                        </div>
                        {move || esq.get().then(|| view! {
                            <button type="button" on:click=move |_| rolar(-200.0)
                                class="absolute left-1.5 top-1/2 -translate-y-1/2 flex h-8 w-8 items-center justify-center rounded-full bg-black/60 text-white backdrop-blur-sm transition-opacity hover:bg-black/80">
                                {ic(i::CHEVRON_LEFT, "h-4 w-4")}
                            </button>
                        })}
                        {move || dir.get().then(|| view! {
                            <button type="button" on:click=move |_| rolar(200.0)
                                class="absolute right-1.5 top-1/2 -translate-y-1/2 flex h-8 w-8 items-center justify-center rounded-full bg-black/60 text-white backdrop-blur-sm transition-opacity hover:bg-black/80">
                                {ic(i::CHEVRON_RIGHT, "h-4 w-4")}
                            </button>
                        })}
                    </div>
                </div>
            </div>
        })
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn le_a_lista_e_monta_a_capa() {
        let v = serde_json::json!({"data": [
            {"id": 7, "name": "Um", "cover": {"image_id": 3}},
            {"id": 8, "name": "Dois"},
            {"name": "sem id"}
        ]});
        let l = ler(&v);
        assert_eq!(l.len(), 2);
        assert_eq!(
            l[0].capa.as_deref(),
            Some("/api/sections/7/images/3/original/view")
        );
        assert_eq!(l[1].capa, None);
        assert!(ler(&serde_json::json!({"error": "x"})).is_empty());
    }
}
