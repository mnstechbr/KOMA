//! Biblioteca: continuar lendo, a estante de obras com filtros e busca, e os links para as
//! importações avulsas e as fontes. Atualiza sozinha a cada 5 s.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;

use crate::api;
use crate::i18n::{t, tv};
use crate::icones as i;
use crate::obras::{Obra, normalizar, pendentes, preparando};
use crate::ui::{capa, icone, mensagem, pincel, rotulo_capitulo, sondar, tipo_obra};

#[derive(Clone, Copy, PartialEq)]
enum Filtro {
    Todas,
    Novidades,
    Favoritas,
    Preparando,
}

fn novidades(o: &Obra) -> bool {
    o.read_chapters > 0 && o.unread_ready > 0
}

fn passa(f: Filtro, o: &Obra) -> bool {
    match f {
        Filtro::Todas => true,
        Filtro::Novidades => novidades(o),
        Filtro::Favoritas => o.favorite,
        Filtro::Preparando => preparando(o),
    }
}

/// O selo no canto da capa: texto e tom.
fn selo(o: &Obra) -> (String, &'static str) {
    if o.sync_requested {
        return (t("Buscando"), "is-ink");
    }
    if novidades(o) {
        return (tv("+{n} para ler", &[("n", &o.unread_ready)]), "");
    }
    if !preparando(o) && pendentes(o) > 0 {
        return (tv("{n} com pendência", &[("n", &pendentes(o))]), "is-paper");
    }
    if o.read_chapters > 0 && !preparando(o) {
        return (t("Em dia"), "is-ink");
    }
    if preparando(o) {
        return (
            tv(
                "{ready}/{total} prontos",
                &[("ready", &o.ready_chapters), ("total", &o.total_chapters)],
            ),
            "is-paper",
        );
    }
    (t("Novo na estante"), "is-paper")
}

/// Só o que o painel "Continuar lendo" mostra: o resto da obra muda durante o preparo e
/// remontaria o painel (e a capa) à toa.
#[derive(Clone, PartialEq)]
struct Continuar {
    id: u64,
    title: String,
    cover_url: Option<String>,
    next_chapter: Option<crate::obras::Proximo>,
    read_chapters: i64,
    total_chapters: i64,
    unread_ready: i64,
    aberta: bool,
}

impl Continuar {
    fn de(o: &Obra) -> Self {
        Self {
            id: o.id,
            title: o.title.clone(),
            cover_url: o.cover_url.clone(),
            next_chapter: o.next_chapter.clone(),
            read_chapters: o.read_chapters,
            total_chapters: o.total_chapters,
            unread_ready: o.unread_ready,
            aberta: o.last_opened_at.is_some(),
        }
    }
}

fn plural(n: i64, um: &str, varios: &str) -> String {
    tv(if n == 1 { um } else { varios }, &[("n", &n)])
}

pub fn biblioteca() -> impl IntoView {
    let obras = RwSignal::new(Vec::<Obra>::new());
    let carregando = RwSignal::new(true);
    let busca = RwSignal::new(String::new());
    let filtro = RwSignal::new(Filtro::Todas);
    let aviso = RwSignal::new(String::new());
    let atualizando = RwSignal::new(false);
    let salvando = RwSignal::new(None::<u64>);
    let importados = RwSignal::new(0usize);

    sondar(5000, 10000, move |vivo| async move {
        let (r, imp) = api::juntos(
            api::obter("/api/local/works"),
            api::obter("/api/local/library"),
        )
        .await;
        if !vivo.get() {
            return;
        }
        match r {
            Ok((s, corpo)) if (200..300).contains(&s) => {
                let lista = corpo
                    .get("works")
                    .cloned()
                    .and_then(|w| serde_json::from_value::<Vec<Obra>>(w).ok())
                    .unwrap_or_default();
                // Só avisa a tela quando algo mudou: cada aviso redesenha o que depende da lista.
                if obras.with_untracked(|l| *l != lista) {
                    obras.set(lista);
                }
                if let Ok((s, c)) = imp
                    && (200..300).contains(&s)
                {
                    let n = c
                        .get("items")
                        .and_then(|i| i.as_array())
                        .map_or(0, |a| a.len());
                    if importados.get_untracked() != n {
                        importados.set(n);
                    }
                }
            }
            Ok((_, corpo)) => aviso.set(mensagem(
                &corpo,
                "Não foi possível carregar sua biblioteca.",
            )),
            Err(()) => aviso.set(t("Não foi possível carregar a biblioteca.")),
        }
        if carregando.get_untracked() {
            carregando.set(false);
        }
    });

    // A estante e a busca só se remontam quando a lista passa de vazia a cheia (ou o contrário).
    let tem_obras = Memo::new(move |_| obras.with(|l| !l.is_empty()));

    let atualizar_tudo = move || {
        atualizando.set(true);
        spawn_local(async move {
            match api::pedir("POST", "/api/local/works/refresh", None).await {
                Ok((s, _)) if (200..300).contains(&s) => {
                    aviso.set(t("Atualização solicitada. O KOMA buscará novos capítulos e preservará os já preparados."));
                    obras.update(|l| l.iter_mut().for_each(|o| o.sync_requested = true));
                }
                Ok(_) => aviso.set(t("Não foi possível solicitar a atualização.")),
                Err(()) => aviso.set(t("Não foi possível atualizar.")),
            }
            atualizando.set(false);
        });
    };

    let favoritar = move |id: u64| {
        let Some(atual) =
            obras.with_untracked(|l| l.iter().find(|o| o.id == id).map(|o| o.favorite))
        else {
            return;
        };
        salvando.set(Some(id));
        spawn_local(async move {
            let corpo = json!({ "action": "favorite", "favorite": !atual });
            match api::pedir("PATCH", &format!("/api/local/works/{id}"), Some(&corpo)).await {
                Ok((s, _)) if (200..300).contains(&s) => obras.update(|l| {
                    if let Some(o) = l.iter_mut().find(|o| o.id == id) {
                        o.favorite = !o.favorite;
                    }
                }),
                Ok(_) => aviso.set(t("Não foi possível salvar o favorito.")),
                Err(()) => aviso.set(t("Não foi possível salvar.")),
            }
            salvando.set(None);
        });
    };

    let visiveis = Memo::new(move |_| {
        let agulha = normalizar(&busca.get());
        let f = filtro.get();
        obras.with(|l| {
            l.iter()
                .filter(|o| {
                    passa(f, o)
                        && std::iter::once(&o.title)
                            .chain(std::iter::once(&o.metadata.original_title))
                            .chain(o.metadata.aliases.iter().map(|a| &a.title))
                            .any(|x| normalizar(x).contains(&agulha))
                })
                .map(|o| o.id)
                .collect::<Vec<_>>()
        })
    });

    // A lista já vem ordenada pela última leitura; sem leituras, sugere a primeira obra pronta.
    let atual = Memo::new(move |_| {
        obras.with(|l| {
            l.iter()
                .find(|o| o.last_opened_at.is_some() && o.next_chapter.is_some())
                .or_else(|| l.iter().find(|o| o.next_chapter.is_some()))
                .map(Continuar::de)
        })
    });

    let continuar = move || {
        atual.get().and_then(|o| {
            let prox = o.next_chapter.clone()?;
            let comecou = o.read_chapters > 0 || o.aberta;
            let rotulo = rotulo_capitulo(prox.number.as_deref());
            let lidos = tv(
                "{read} de {total} capítulos lidos",
                &[("read", &o.read_chapters), ("total", &o.total_chapters)],
            );
            let frente = plural(
                o.unread_ready,
                "{n} capítulo pronto à frente",
                "{n} capítulos prontos à frente",
            );
            let titulo_cap = if prox.title.is_empty() {
                String::new()
            } else {
                format!(" · {}", prox.title)
            };
            Some(view! {
                <section class="koma-panel koma-continue"
                    aria-label=if comecou { t("Continuar lendo") } else { t("Comece a ler") }>
                    <a href=format!("/inicio/obras/{}", o.id) class="koma-continue-cover" tabindex="-1" aria-hidden="true">
                        {capa(o.title.clone(), o.cover_url.clone(), "240px")}
                    </a>
                    <div class="koma-continue-body">
                        <p class="koma-eyebrow">{if comecou { t("Continuar lendo") } else { t("Comece por aqui") }}</p>
                        <h2>{o.title.clone()}</h2>
                        <p>{format!("{rotulo}{titulo_cap} · {frente}")}</p>
                        {pincel(o.read_chapters, o.total_chapters, lidos.clone(), false)}
                        <p class="koma-note">{lidos}</p>
                        <div class="koma-continue-actions">
                            <a class="koma-dark-button" href=format!("/inicio/obras/{}/ler/{}", o.id, prox.id)>
                                {icone(i::BOOK, 18, "", false)}
                                {format!("{} · {rotulo}", if comecou { t("Continuar") } else { t("Ler") })}
                            </a>
                            <a class="koma-outline-button" href=format!("/inicio/obras/{}", o.id)>{t("Ver capítulos")}</a>
                        </div>
                    </div>
                </section>
            })
        })
    };

    let vazio = move || {
        (!tem_obras.get() && !carregando.get()).then(|| view! {
            <section class="koma-empty">
                <p class="koma-eyebrow">{t("Uma escolha. O KOMA cuida do resto.")}</p>
                <h2>{t("Qual história você quer ler?")}</h2>
                <p>{t("Busque um mangá, manhwa ou manhua, confira a capa e adicione à biblioteca. O KOMA encontra os capítulos, baixa as páginas e prepara a leitura no idioma escolhido.")}</p>
                <a class="koma-button" href="/inicio/obras/nova">
                    {icone(i::SEARCH, 18, "", false)}
                    {t("Buscar minha primeira obra")}
                </a>
            </section>
        })
    };

    let filtros = [
        (Filtro::Todas, "Todas"),
        (Filtro::Novidades, "Com novidades"),
        (Filtro::Favoritas, "Favoritas"),
        (Filtro::Preparando, "Preparando"),
    ];

    let cartao = move |id: u64, ordem: usize| {
        let o = Memo::new(move |_| {
            obras.with(|l| l.iter().find(|o| o.id == id).cloned().unwrap_or_default())
        });
        let titulo = Memo::new(move |_| o.with(|o| o.title.clone()));
        let url_capa = Memo::new(move |_| o.with(|o| o.cover_url.clone()));
        let fav = Memo::new(move |_| o.with(|o| o.favorite));
        let href = format!("/inicio/obras/{id}");
        view! {
            <article class="koma-book" style=format!("animation-delay:{}ms", ordem.min(8) * 30)>
                <div class="koma-book-cover">
                    <a href=href.clone() aria-label=move || tv("Abrir {title}", &[("title", &titulo.get())])>
                        {move || capa(titulo.get(), url_capa.get(), "(max-width: 760px) 45vw, 240px")}
                    </a>
                    <button class="koma-favorite"
                        aria-label=move || {
                            let tt = titulo.get();
                            if fav.get() {
                                tv("Remover favorito: {title}", &[("title", &tt)])
                            } else {
                                tv("Adicionar favorito: {title}", &[("title", &tt)])
                            }
                        }
                        aria-pressed=move || fav.get().to_string()
                        disabled=move || salvando.get() == Some(id)
                        on:click=move |_| favoritar(id)>
                        {move || icone(i::HEART, 18, "", fav.get())}
                    </button>
                    {move || {
                        let (texto, tom) = o.with(selo);
                        let buscando = o.with(|o| o.sync_requested);
                        view! {
                            <span class=format!("koma-stamp {tom}")>
                                {buscando.then(|| icone(i::LOADER, 12, "animate-spin", false))}
                                {texto}
                            </span>
                        }
                    }}
                </div>
                <p class="koma-book-kind">{move || o.with(tipo_obra)}</p>
                <h3><a href=href>{move || titulo.get()}</a></h3>
                <p class="koma-book-meta">
                    {move || o.with(|o| {
                        let mut s = tv(
                            "{ready} de {total} prontos",
                            &[("ready", &o.ready_chapters), ("total", &o.total_chapters)],
                        );
                        if o.read_chapters > 0 {
                            s.push_str(" · ");
                            s.push_str(&plural(o.read_chapters, "{n} lido", "{n} lidos"));
                        }
                        s
                    })}
                </p>
                {move || o.with(|o| o.translation_wait.is_some()).then(|| view! {
                    <p class="koma-book-meta">{t("Tradução aguardando liberação")}</p>
                })}
            </article>
        }
    };

    let estante = move || {
        tem_obras.get().then(|| {
            let botoes = filtros
                .iter()
                .map(|&(f, rotulo)| {
                    let conta = move || obras.with(|l| l.iter().filter(|o| passa(f, o)).count());
                    view! {
                        <button type="button" class="koma-pill"
                            aria-pressed=move || (filtro.get() == f).to_string()
                            on:click=move |_| filtro.set(f)>
                            {t(rotulo)}
                            <span>{conta}</span>
                        </button>
                    }
                })
                .collect_view();
            view! {
                <section aria-labelledby="shelf-title">
                    <div class="koma-shelf-head">
                        <h2 id="shelf-title">
                            {t("Suas obras")}" "
                            <span>{move || {
                                let (n, prontos) = obras.with(|l| {
                                    (l.len() as i64, l.iter().map(|o| o.ready_chapters).sum::<i64>())
                                });
                                format!(
                                    "· {} · {}",
                                    plural(n, "{n} obra", "{n} obras"),
                                    plural(prontos, "{n} capítulo pronto", "{n} capítulos prontos"),
                                )
                            }}</span>
                        </h2>
                        <div class="koma-filters" role="group" aria-label=t("Filtrar obras")>
                            {botoes}
                            <button id="refresh-library" type="button" class="koma-pill"
                                disabled=move || atualizando.get()
                                on:click=move |_| atualizar_tudo()>
                                {move || icone(i::REFRESH, 15, if atualizando.get() { "animate-spin" } else { "" }, false)}
                                {t("Atualizar")}
                            </button>
                        </div>
                    </div>
                    <p role="status" class="koma-status mb-4">{move || aviso.get()}</p>
                    {move || (!busca.get().is_empty()).then(|| view! {
                        <button class="koma-text-link mb-4" id="clear-work-search" on:click=move |_| busca.set(String::new())>
                            {t("Limpar busca")}
                        </button>
                    })}
                    <div class="koma-book-grid">
                        <For each=move || visiveis.get().into_iter().enumerate() key=|(_, id)| *id
                            children=move |(ordem, id)| cartao(id, ordem) />
                    </div>
                    {move || visiveis.with(|v| v.is_empty()).then(|| view! {
                        <p class="koma-empty mt-2">{t("Nenhuma obra corresponde a este filtro.")}</p>
                    })}
                </section>
            }
        })
    };

    view! {
        <div data-library-state=move || if carregando.get() { "loading" } else { "ready" }>
            <header class="koma-page-head">
                <h1>{t("Biblioteca")}</h1>
                <div class="koma-page-tools">
                    {move || tem_obras.get().then(|| view! {
                        <label class="koma-search">
                            {icone(i::SEARCH, 18, "", false)}
                            <input prop:value=move || busca.get()
                                on:input=move |ev| busca.set(event_target_value(&ev))
                                placeholder=t("Buscar título ou nome alternativo")
                                aria-label=t("Buscar na biblioteca") />
                        </label>
                    })}
                    <a href="/inicio/obras/nova" class="koma-button">
                        {icone(i::PLUS, 18, "", false)}
                        {t("Adicionar obra")}
                    </a>
                </div>
            </header>
            {continuar}
            {vazio}
            {estante}
            {move || (carregando.get() && !tem_obras.get()).then(|| view! {
                <div class="koma-book-grid" aria-busy="true" aria-label=t("Carregando biblioteca")>
                    {(0..5).map(|_| view! { <div class="koma-cover-skeleton"></div> }).collect_view()}
                </div>
            })}
            <footer class="koma-library-footer">
                <a class="koma-text-link" href="/inicio/secoes/nova">{t("Importar arquivos do computador")}</a>
                {move || {
                    let n = importados.get() as i64;
                    if n > 0 {
                        view! {
                            <a class="koma-text-link" href="/inicio/importados">
                                {plural(n, "Ver {n} importação avulsa", "Ver {n} importações avulsas")}
                            </a>
                        }.into_any()
                    } else {
                        view! { <a class="koma-text-link" href="/inicio/fontes">{t("Fontes de obras")}</a> }.into_any()
                    }
                }}
            </footer>
        </div>
    }
}
