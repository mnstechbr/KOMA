//! Telas do celular ("Ler no celular"): biblioteca, capítulos prontos e leitor.
//! Só leitura: nada de Preferências, chaves ou fila.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

use crate::api;
use crate::i18n::{t, tv};
use crate::obras::{Capitulo, Obra};
use crate::ui::{Vida, rotulo_capitulo};

const CASCA: &str = "mx-auto flex min-h-screen w-full max-w-xl flex-col gap-3 bg-[#f3eee6] px-3 py-4 text-[#141414]";

/// Pede o endereço uma vez: `None` enquanto espera, `Some(Err)` se falhou.
fn dados<T: DeserializeOwned + Clone + Send + Sync + 'static>(
    url: String,
) -> RwSignal<Option<Result<T, ()>>> {
    let s = RwSignal::new(None);
    let vida = Vida::nova();
    spawn_local(async move {
        let r = match api::obter(&url).await {
            Ok((c, corpo)) if (200..300).contains(&c) => {
                serde_json::from_value(corpo).map_err(|_| ())
            }
            _ => Err(()),
        };
        if vida.get() {
            s.set(Some(r));
        }
    });
    s
}

fn espera(estado: Option<bool>, erro: &'static str, classe: &'static str) -> Option<AnyView> {
    match estado {
        Some(false) => Some(view! { <p class=classe>{t(erro)}</p> }.into_any()),
        None => Some(view! { <p class=classe>{t("Abrindo…")}</p> }.into_any()),
        Some(true) => None,
    }
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
struct Lista {
    works: Vec<Obra>,
}

pub fn biblioteca() -> impl IntoView {
    let d = dados::<Lista>("/api/local/works".into());
    let estado = move || d.with(|d| d.as_ref().map(|r| r.is_ok()));
    view! {
        <main class=CASCA data-mobile="library">
            <h1 class="text-2xl font-black">"KOMA"</h1>
            {move || espera(estado(), "Não foi possível abrir a biblioteca.", "")}
            <ul class="flex flex-col gap-3">
                {move || d.get().and_then(Result::ok).map(|l| {
                    l.works.into_iter().filter(|o| o.ready_chapters > 0).map(|o| {
                        let capa = match o.cover_url.clone() {
                            Some(src) => view! {
                                <img src=src alt="" width="64" height="90" class="h-[90px] w-16 flex-shrink-0 object-cover" />
                            }.into_any(),
                            None => view! { <span class="h-[90px] w-16 flex-shrink-0 bg-[#e8e1d6]"></span> }.into_any(),
                        };
                        let continuar = o.next_chapter.clone().map(|n| view! {
                            <a href=format!("/movel/ler/{}/{}", o.id, n.id)
                                class="self-start bg-[#c62a43] px-3 py-1 text-sm font-bold text-white">
                                {tv("Continuar: {chapter}", &[("chapter", &rotulo_capitulo(n.number.as_deref()))])}
                            </a>
                        });
                        view! {
                            <li class="flex gap-3 border-2 border-[#141414] bg-[#fbf8f3] p-2">
                                {capa}
                                <div class="flex min-w-0 flex-col gap-1">
                                    <a href=format!("/movel/obra/{}", o.id) class="font-bold leading-tight">{o.title.clone()}</a>
                                    <span class="text-sm">
                                        {tv("{ready} de {total} capítulos prontos", &[("ready", &o.ready_chapters), ("total", &o.total_chapters)])}
                                    </span>
                                    {continuar}
                                </div>
                            </li>
                        }
                    }).collect_view()
                })}
            </ul>
        </main>
    }
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
struct Detalhe {
    work: Obra,
    chapters: Vec<Capitulo>,
}

pub fn obra(id: u64) -> impl IntoView {
    let d = dados::<Detalhe>(format!("/api/local/works/{id}"));
    let estado = move || d.with(|d| d.as_ref().map(|r| r.is_ok()));
    let detalhe = move || d.get().and_then(Result::ok);
    view! {
        <main class=CASCA data-mobile="work">
            <a href="/movel" class="text-sm underline">"← "{t("Biblioteca")}</a>
            <h1 class="text-xl font-black">{move || detalhe().map(|d| d.work.title).unwrap_or_default()}</h1>
            {move || espera(estado(), "Não foi possível abrir a obra.", "")}
            <ul class="grid grid-cols-3 gap-2">
                {move || detalhe().map(|d| {
                    d.chapters.into_iter().filter(|c| c.state == "ready" || c.state == "partial").map(|c| {
                        let classe = format!(
                            "block border-2 border-[#141414] p-2 text-center text-sm font-bold {}",
                            if c.read { "bg-[#e8e1d6] text-[#4a4845]" } else { "bg-[#fbf8f3]" }
                        );
                        view! {
                            <li>
                                <a href=format!("/movel/ler/{id}/{}", c.id) class=classe>
                                    {rotulo_capitulo(c.number.as_deref())}
                                </a>
                            </li>
                        }
                    }).collect_view()
                })}
            </ul>
        </main>
    }
}

#[derive(Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
struct Pagina {
    id: u64,
    width: f64,
    height: f64,
    original_url: String,
    translated_url: Option<String>,
}

#[derive(Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
struct Leitura {
    work: Obra,
    chapter: Capitulo,
    next_chapter_id: Option<u64>,
    pages: Vec<Pagina>,
}

type Retorno = Closure<dyn FnMut(js_sys::Array, web_sys::IntersectionObserver)>;

pub fn leitor(obra: u64, cap: u64) -> impl IntoView {
    let d = dados::<Leitura>(format!("/api/local/works/{obra}/chapters/{cap}"));
    let estado = move || d.with(|d| d.as_ref().map(|r| r.is_ok()));
    let leitura = Memo::new(move |_| {
        d.with(|d| {
            d.as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|l| l.clone_parts())
        })
    });
    let fim = NodeRef::<leptos::html::Div>::new();

    // Chegou ao fim do capítulo: marca como lido (o único pedido que muda algo).
    let marcado = StoredValue::new(false);
    let guardado = StoredValue::new_local(None::<(web_sys::IntersectionObserver, Retorno)>);
    Effect::new(move |_| {
        let (Some(alvo), true) = (fim.get(), leitura.with(|l| l.is_some())) else {
            return;
        };
        if guardado.with_value(|g| g.is_some()) {
            return;
        }
        let retorno: Retorno = Closure::new(move |lista: js_sys::Array, _| {
            let viu = lista.iter().any(|e| {
                e.dyn_into::<web_sys::IntersectionObserverEntry>()
                    .is_ok_and(|e| e.is_intersecting())
            });
            if !viu || marcado.get_value() {
                return;
            }
            marcado.set_value(true);
            spawn_local(async move {
                let url = format!("/api/local/works/{obra}/chapters/{cap}");
                if api::pedir("POST", &url, None).await.is_err() {
                    marcado.set_value(false);
                }
            });
        });
        if let Ok(o) = web_sys::IntersectionObserver::new(retorno.as_ref().unchecked_ref()) {
            o.observe(&alvo);
            guardado.set_value(Some((o, retorno)));
        }
    });
    on_cleanup(move || {
        if let Some((o, _)) = guardado.try_update_value(|g| g.take()).flatten() {
            o.disconnect();
        }
    });

    view! {
        <main class="mx-auto flex min-h-screen w-full max-w-3xl flex-col bg-black text-white" data-mobile="reader">
            <header class="sticky top-0 z-10 flex items-center justify-between gap-2 bg-black/90 px-3 py-2 text-sm">
                <a href=format!("/movel/obra/{obra}") class="underline">
                    "← "{move || leitura.with(|l| l.as_ref().map(|l| l.0.clone()).filter(|s| !s.is_empty())).unwrap_or_else(|| t("Capítulos"))}
                </a>
                <span class="font-bold">{move || leitura.with(|l| l.as_ref().map(|l| l.1.clone()).unwrap_or_default())}</span>
            </header>
            {move || espera(estado(), "Não foi possível abrir o capítulo.", "p-4")}
            {move || d.get().and_then(Result::ok).map(|l| {
                l.pages.into_iter().enumerate().map(|(n, p)| view! {
                    <img src=p.translated_url.filter(|u| !u.is_empty()).unwrap_or(p.original_url)
                        alt=tv("Página {n}", &[("n", &(n + 1))]) width=p.width height=p.height
                        loading=if n < 2 { "eager" } else { "lazy" } class="block h-auto w-full" />
                }).collect_view()
            })}
            <div node_ref=fim class="flex flex-col gap-3 p-4">
                {move || leitura.with(|l| l.as_ref().and_then(|l| l.2)).map(|p| view! {
                    <a href=format!("/movel/ler/{obra}/{p}") class="bg-[#c62a43] px-4 py-3 text-center font-bold">
                        {t("Próximo capítulo")}
                    </a>
                })}
                <a href=format!("/movel/obra/{obra}") class="border border-white px-4 py-3 text-center">
                    {t("Voltar aos capítulos")}
                </a>
            </div>
        </main>
    }
}

impl Leitura {
    /// Título da obra, rótulo do capítulo e o próximo (o que o topo e o fim mostram).
    fn clone_parts(&self) -> (String, String, Option<u64>) {
        (
            self.work.title.clone(),
            rotulo_capitulo(self.chapter.number.as_deref()),
            self.next_chapter_id,
        )
    }
}
