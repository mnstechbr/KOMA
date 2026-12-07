//! Importações avulsas: capítulos trazidos de arquivos do computador, com filtros, ordem e
//! favoritos. Atualiza sozinha a cada 30 s com a aba à vista.

use std::collections::HashSet;

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;

use crate::api;
use crate::i18n::{locale, t, tv};
use crate::icones as i;
use crate::ui::{IMG_CHEIA, Vida, icone, visivel};

#[derive(Deserialize, Clone, Default, PartialEq)]
#[serde(default)]
struct Capa {
    image_id: u64,
}

#[derive(Deserialize, Clone, Default, PartialEq)]
#[serde(default)]
struct Item {
    id: u64,
    name: String,
    internal_status: String,
    source_lang: String,
    images_count: i64,
    processing_images_count: i64,
    cover: Option<Capa>,
    favorite: bool,
    read: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Filtro {
    Todos,
    Favoritos,
    NaoLidos,
    Lidos,
}

fn passa(f: Filtro, it: &Item) -> bool {
    match f {
        Filtro::Todos => true,
        Filtro::Favoritos => it.favorite,
        Filtro::NaoLidos => !it.read,
        Filtro::Lidos => it.read,
    }
}

fn processando(it: &Item) -> bool {
    it.processing_images_count > 0 || it.internal_status == "processing"
}

fn idioma(codigo: &str) -> String {
    let nome = match codigo {
        "ja" => "Japonês",
        "ko" => "Coreano",
        "zh" => "Chinês",
        "zh-CN" => "Chinês simplificado",
        "zh-TW" => "Chinês tradicional",
        "en" => "Inglês",
        "auto" => "Idioma automático",
        _ => return codigo.to_string(),
    };
    t(nome)
}

/// Sem acento e em minúsculas, como a busca compara.
fn sem_acento(s: &str) -> String {
    let marcas = js_sys::RegExp::new("[\\u0300-\\u036f]", "g");
    js_sys::JsString::from(s)
        .normalize("NFD")
        .replace_by_pattern(&marcas, "")
        .to_locale_lower_case(Some(locale()))
        .into()
}

fn paginas(n: i64) -> String {
    if n == 1 {
        t("1 página")
    } else {
        tv("{n} páginas", &[("n", &n)])
    }
}

fn lembrar_abertura(id: u64) {
    spawn_local(async move {
        // A navegação continua mesmo se o registro da última abertura falhar.
        let _ = api::pedir(
            "PATCH",
            &format!("/api/local/library/{id}"),
            Some(&json!({ "opened": true })),
        )
        .await;
    });
}

pub fn importados() -> impl IntoView {
    let itens = RwSignal::new(Vec::<Item>::new());
    let carregando = RwSignal::new(true);
    let erro = RwSignal::new(String::new());
    let busca = RwSignal::new(String::new());
    let filtro = RwSignal::new(Filtro::Todos);
    let ordem = RwSignal::new("recent".to_string());
    let salvando = RwSignal::new(HashSet::<u64>::new());
    let pedindo = StoredValue::new(false);
    let vida = Vida::nova();

    let carregar = {
        let vida = vida.clone();
        move || {
            if pedindo.get_value() {
                return;
            }
            pedindo.set_value(true);
            let vida = vida.clone();
            spawn_local(async move {
                let r = api::obter("/api/local/library").await;
                if !vida.get() {
                    return;
                }
                match r {
                    Ok((200..=299, corpo)) => {
                        let lista = corpo
                            .get("items")
                            .cloned()
                            .and_then(|v| serde_json::from_value::<Vec<Item>>(v).ok())
                            .unwrap_or_default();
                        itens.set(lista);
                        erro.set(String::new());
                    }
                    Ok((401, _)) => erro.set(t("Reabra o KOMA para recuperar a sessão local.")),
                    Ok(_) => erro.set(t("Não foi possível carregar a biblioteca.")),
                    Err(()) => erro.set(t("Erro ao carregar a biblioteca.")),
                }
                pedindo.set_value(false);
                carregando.set(false);
            });
        }
    };
    carregar();
    {
        let (carregar, vida) = (carregar.clone(), vida.clone());
        spawn_local(async move {
            loop {
                api::esperar(30000).await;
                if !vida.get() {
                    break;
                }
                if visivel() {
                    carregar();
                }
            }
        });
    }

    let favoritar = move |id: u64| {
        let Some(atual) =
            itens.with_untracked(|l| l.iter().find(|x| x.id == id).map(|x| x.favorite))
        else {
            return;
        };
        salvando.update(|s| {
            s.insert(id);
        });
        spawn_local(async move {
            let r = api::pedir(
                "PATCH",
                &format!("/api/local/library/{id}"),
                Some(&json!({ "favorite": !atual })),
            )
            .await;
            match r {
                Ok((200..=299, corpo)) => {
                    let favs: Vec<u64> = corpo
                        .get("favorites")
                        .cloned()
                        .and_then(|v| serde_json::from_value(v).ok())
                        .unwrap_or_default();
                    itens.update(|l| l.iter_mut().for_each(|x| x.favorite = favs.contains(&x.id)));
                    erro.set(String::new());
                }
                Ok(_) => erro.set(t("Não foi possível salvar o favorito.")),
                Err(()) => erro.set(t("Erro ao salvar favorito.")),
            }
            salvando.update(|s| {
                s.remove(&id);
            });
        });
    };

    let visiveis = Memo::new(move |_| {
        let agulha = sem_acento(busca.get().trim());
        let f = filtro.get();
        let o = ordem.get();
        itens.with(|l| {
            let mut v: Vec<&Item> = l
                .iter()
                .filter(|x| sem_acento(&x.name).contains(&agulha) && passa(f, x))
                .collect();
            match o.as_str() {
                "title" => {
                    let locais = js_sys::Array::of1(&locale().into());
                    let opcoes = js_sys::Object::new();
                    v.sort_by(|a, b| {
                        js_sys::JsString::from(a.name.as_str())
                            .locale_compare(&b.name, &locais, &opcoes)
                            .cmp(&0)
                    })
                }
                "oldest" => v.sort_by_key(|x| x.id),
                _ => v.sort_by_key(|x| std::cmp::Reverse(x.id)),
            }
            v.into_iter().map(|x| x.id).collect::<Vec<_>>()
        })
    });

    let conta = move |f: Filtro| itens.with(|l| l.iter().filter(|x| passa(f, x)).count());
    let filtros = [
        (Filtro::Todos, "Todos"),
        (Filtro::Favoritos, "Favoritos"),
        (Filtro::NaoLidos, "Não lidos"),
        (Filtro::Lidos, "Lidos"),
    ];

    let resumo = move || {
        itens.with(|l| {
            let n = l.len() as i64;
            let pags: i64 = l.iter().map(|x| x.images_count).sum();
            let ativos = l.iter().filter(|x| processando(x)).count();
            let caps = if n == 1 {
                t("1 capítulo")
            } else {
                tv("{n} capítulos", &[("n", &n)])
            };
            let mut s = format!(
                "{} {caps} · {}",
                t("Capítulos que você trouxe de arquivos do computador."),
                paginas(pags)
            );
            if ativos > 0 {
                s.push_str(" · ");
                s.push_str(&tv("{n} em processamento", &[("n", &ativos)]));
            }
            s.push('.');
            s
        })
    };

    let cartao = move |id: u64, pos: usize| {
        let it = Memo::new(move |_| {
            itens.with(|l| l.iter().find(|x| x.id == id).cloned().unwrap_or_default())
        });
        let nome = Memo::new(move |_| it.with(|x| x.name.clone()));
        let imagem = Memo::new(move |_| {
            it.with(|x| {
                x.cover
                    .as_ref()
                    .filter(|c| c.image_id > 0)
                    .map(|c| format!("/api/sections/{}/images/{}/original/view", x.id, c.image_id))
            })
        });
        let fav = Memo::new(move |_| it.with(|x| x.favorite));
        let href = format!("/inicio/secoes/{id}");
        view! {
            <article class="koma-book" style=format!("animation-delay:{}ms", pos.min(7) * 35)>
                <div class="koma-book-cover">
                    <a href=href.clone() on:click=move |_| lembrar_abertura(id)
                        aria-label=move || tv("Ler {name}", &[("name", &nome.get())])>
                        {move || match imagem.get() {
                            Some(src) => view! {
                                <img alt=tv("Capa de {title}", &[("title", &nome.get())]) loading="lazy"
                                    decoding="async" data-nimg="fill" style=IMG_CHEIA
                                    sizes="(max-width: 760px) 45vw, 240px" src=src />
                            }.into_any(),
                            None => view! { <span class="koma-cover-placeholder" aria-hidden="true">"コマ"</span> }.into_any(),
                        }}
                    </a>
                    <button class="koma-favorite" on:click=move |_| favoritar(id)
                        disabled=move || salvando.with(|s| s.contains(&id))
                        aria-pressed=move || fav.get().to_string()
                        aria-label=move || {
                            let n = nome.get();
                            if fav.get() {
                                tv("Remover {name} dos favoritos", &[("name", &n)])
                            } else {
                                tv("Adicionar {name} aos favoritos", &[("name", &n)])
                            }
                        }>
                        {move || icone(i::HEART, 18, "", fav.get())}
                    </button>
                    {move || it.with(|x| {
                        if x.read {
                            Some(view! {
                                <span class="koma-stamp is-ink">{icone(i::CHECK, 12, "", false)}{t("Lido")}</span>
                            }.into_any())
                        } else if processando(x) {
                            Some(view! {
                                <span class="koma-stamp is-paper">
                                    {icone(i::LOADER, 12, "animate-spin", false)}{t("Processando")}
                                </span>
                            }.into_any())
                        } else {
                            None
                        }
                    })}
                </div>
                <p class="koma-book-kind">{move || it.with(|x| idioma(&x.source_lang))}</p>
                <h3><a href=href on:click=move |_| lembrar_abertura(id)>{move || nome.get()}</a></h3>
                <p class="koma-book-meta">
                    {move || it.with(|x| {
                        let mut s = paginas(x.images_count);
                        if x.read {
                            s.push_str(&format!(" · {}", t("leitura concluída")));
                        }
                        s
                    })}
                </p>
            </article>
        }
    };

    let conteudo = move || {
        if carregando.get() {
            return view! {
                <div class="koma-book-grid" aria-busy="true" aria-label=t("Carregando importações")>
                    {(0..4).map(|_| view! { <div class="koma-cover-skeleton"></div> }).collect_view()}
                </div>
            }
            .into_any();
        }
        if !visiveis.with(|v| v.is_empty()) {
            return view! {
                <div class="koma-book-grid">
                    <For each=move || visiveis.get().into_iter().enumerate() key=|(_, id)| *id
                        children=move |(pos, id)| cartao(id, pos) />
                </div>
            }
            .into_any();
        }
        let tem = !itens.with(|l| l.is_empty());
        view! {
            <div class="koma-empty">
                <h2>{if tem { t("Nenhuma história por aqui.") } else { t("Nenhuma importação ainda.") }}</h2>
                <p>{if tem { t("Experimente outro título ou filtro.") } else { t("Importe páginas que você já tem no computador.") }}</p>
                {if tem {
                    view! {
                        <button class="koma-text-link" on:click=move |_| {
                            busca.set(String::new());
                            filtro.set(Filtro::Todos);
                        }>
                            {icone(i::X, 16, "", false)}
                            {t("Limpar filtros")}
                        </button>
                    }.into_any()
                } else {
                    view! {
                        <a href="/inicio/secoes/nova" class="koma-outline-button">
                            {icone(i::PLUS, 16, "", false)}
                            {t("Importar arquivos")}
                        </a>
                    }.into_any()
                }}
            </div>
        }
        .into_any()
    };

    let recarregar = carregar.clone();
    view! {
        <div data-library-state=move || {
            if carregando.get() { "loading" } else if !erro.get().is_empty() { "error" } else { "ready" }
        }>
            <a href="/inicio/secoes" class="koma-text-link koma-back">{t("← Biblioteca")}</a>
            <header class="koma-page-head">
                <div>
                    <h1>{t("Importações avulsas")}</h1>
                    <p>{resumo}</p>
                </div>
                <div class="koma-page-tools">
                    <label class="koma-search">
                        {icone(i::SEARCH, 18, "", false)}
                        <span class="sr-only">{t("Buscar nas importações")}</span>
                        <input type="search" placeholder=t("Buscar uma história…") prop:value=move || busca.get()
                            on:input=move |ev| busca.set(event_target_value(&ev)) />
                    </label>
                    <a href="/inicio/secoes/nova" class="koma-button">
                        {icone(i::PLUS, 18, "", false)}
                        {t("Importar arquivos")}
                    </a>
                </div>
            </header>
            <div class="koma-shelf-head">
                <div class="koma-filters" role="group" aria-label=t("Filtrar importações")>
                    {filtros.iter().map(|&(f, rotulo)| view! {
                        <button type="button" class="koma-pill" aria-pressed=move || (filtro.get() == f).to_string()
                            on:click=move |_| filtro.set(f)>
                            {t(rotulo)}
                            <span>{move || conta(f)}</span>
                        </button>
                    }).collect_view()}
                </div>
                <div class="koma-filters">
                    <label class="koma-pill">
                        {icone(i::ARROW_DOWN_UP, 15, "", false)}
                        <span class="sr-only">{t("Ordenar")}</span>
                        <select class="bg-transparent" prop:value=move || ordem.get()
                            on:change=move |ev| ordem.set(event_target_value(&ev))>
                            <option value="recent">{t("Mais recentes")}</option>
                            <option value="title">{t("Título: A–Z")}</option>
                            <option value="oldest">{t("Mais antigos")}</option>
                        </select>
                    </label>
                    <button type="button" class="koma-pill" on:click={
                        let c = carregar.clone();
                        move |_| c()
                    } disabled=move || carregando.get()>
                        {move || icone(i::REFRESH, 15, if carregando.get() { "animate-spin" } else { "" }, false)}
                        {t("Atualizar")}
                    </button>
                </div>
            </div>
            {move || (!erro.get().is_empty()).then(|| {
                let r = recarregar.clone();
                view! {
                    <div role="alert" class="koma-alert mb-4 flex justify-between gap-4">
                        {erro.get()}
                        <button class="koma-text-link" on:click=move |_| r()>{t("Tentar novamente")}</button>
                    </div>
                }
            })}
            {conteudo}
        </div>
    }
}
