//! Processamento: as obras que o KOMA está preparando agora, com pausa e retomada.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;

use crate::api;
use crate::i18n::{t, tv};
use crate::icones as i;
use crate::obras::{Obra, etapa, na_fila};
use crate::ui::{capa, hora_local, icone, mensagem, pincel, sondar};

/// Obra pronta com páginas sendo refeitas: mostra o andamento da revisão.
fn revisando(o: &Obra) -> bool {
    o.revision_pending > 0 && o.active_chapters == 0 && !o.sync_requested
}

fn atencao(o: &Obra) -> bool {
    o.stage == "error"
        || o.stage == "blocked"
        || o.translation_wait.as_ref().is_some_and(|w| w.manual)
}

async fn buscar() -> Result<Vec<Obra>, String> {
    match api::obter("/api/local/works").await {
        Ok((200..=299, corpo)) => Ok(corpo
            .get("works")
            .cloned()
            .and_then(|w| serde_json::from_value(w).ok())
            .unwrap_or_default()),
        Ok((_, corpo)) => Err(mensagem(
            &corpo,
            "Não foi possível carregar o processamento.",
        )),
        Err(()) => Err(t("Não foi possível carregar o processamento.")),
    }
}

pub fn fila() -> impl IntoView {
    let obras = RwSignal::new(None::<Vec<Obra>>);
    let aviso = RwSignal::new(String::new());
    let ocupado = RwSignal::new(None::<u64>);
    let aplicar = move |r: Result<Vec<Obra>, String>| match r {
        Ok(l) => obras.set(Some(l)),
        Err(m) => aviso.set(m),
    };
    let vida = sondar(4000, 6000, move |vivo| async move {
        let r = buscar().await;
        if vivo.get() {
            aplicar(r);
        }
    });

    let controlar = move |id: u64, titulo: String, acao: &'static str| {
        ocupado.set(Some(id));
        aviso.set(String::new());
        let vida = vida.clone();
        spawn_local(async move {
            let r = api::pedir(
                "PATCH",
                &format!("/api/local/works/{id}"),
                Some(&json!({ "action": acao })),
            )
            .await;
            if !vida.get() {
                return;
            }
            match r {
                Ok((200..=299, _)) => {
                    aviso.set(if acao == "pause" {
                        tv(
                            "{title}: pausa solicitada. As etapas concluídas permanecem salvas.",
                            &[("title", &titulo)],
                        )
                    } else {
                        tv(
                            "{title}: preparação retomada de onde parou.",
                            &[("title", &titulo)],
                        )
                    });
                    let r = buscar().await;
                    if vida.get() {
                        aplicar(r);
                    }
                }
                Ok((_, corpo)) => {
                    aviso.set(mensagem(&corpo, "Não foi possível realizar esta ação."))
                }
                Err(()) => aviso.set(t("Não foi possível realizar a ação.")),
            }
            if vida.get() {
                ocupado.set(None);
            }
        });
    };

    let soma = move |f: fn(&Obra) -> i64| {
        obras.with(|l| l.as_ref().map_or(0, |l| l.iter().map(f).sum::<i64>()))
    };
    let fila_ids = Memo::new(move |_| {
        obras.with(|l| {
            l.as_ref()
                .map(|l| {
                    l.iter()
                        .filter(|o| na_fila(o))
                        .map(|o| o.id)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });

    let linha = move |id: u64| {
        let o = Memo::new(move |_| {
            obras.with(|l| {
                l.as_ref()
                    .and_then(|l| l.iter().find(|x| x.id == id).cloned())
                    .unwrap_or_default()
            })
        });
        let href = format!("/inicio/obras/{id}");
        let titulo = move || o.with(|x| x.title.clone());
        // A capa só se refaz quando ela muda, não a cada avanço do preparo.
        let dados_capa = Memo::new(move |_| o.with(|x| (x.title.clone(), x.cover_url.clone())));
        let controlar = controlar.clone();
        view! {
            <li class="koma-queue-row">
                <a href=href.clone() class="koma-queue-thumb"
                    aria-label=move || tv("Abrir {title}", &[("title", &titulo())])>
                    {move || dados_capa.with(|(t, u)| capa(t.clone(), u.clone(), "84px"))}
                </a>
                <div class="koma-queue-main">
                    <h2><a href=href>{titulo}</a></h2>
                    {move || o.with(|w| {
                        if revisando(w) {
                            let feitas = w.downloaded_pages - w.revision_pending;
                            view! {
                                <p>
                                    {t("Revisando leitura e desenho das páginas")}" · "
                                    {tv("{done} de {total} páginas revisadas", &[("done", &feitas), ("total", &w.downloaded_pages)])}
                                </p>
                                {pincel(feitas, w.downloaded_pages,
                                    tv("Páginas revisadas de {title}", &[("title", &w.title)]), true)}
                            }.into_any()
                        } else {
                            let fase = if w.sync_requested {
                                t("Buscando a lista de capítulos")
                            } else {
                                t(etapa(&w.stage).unwrap_or("Na fila"))
                            };
                            view! {
                                <p>
                                    {fase}" · "
                                    {tv("{ready} de {total} prontos", &[("ready", &w.ready_chapters), ("total", &w.total_chapters)])}
                                    " · "{tv("{n} com originais baixados", &[("n", &w.downloaded_chapters)])}
                                </p>
                                {pincel(w.ready_chapters, w.total_chapters,
                                    tv("Capítulos prontos de {title}", &[("title", &w.title)]), true)}
                                {(w.revision_pending > 0).then(|| view! {
                                    <p class="koma-note">
                                        {tv("{n} páginas em revisão de leitura e desenho", &[("n", &w.revision_pending)])}
                                    </p>
                                })}
                            }.into_any()
                        }
                    })}
                    {move || o.with(|w| w.translation_wait.clone()).map(|e| {
                        let resto = if e.manual {
                            t("Autorize no KPassword e retome.")
                        } else {
                            tv("Nova tentativa às {time}.", &[("time", &hora_local(e.retry_at))])
                        };
                        view! { <p>{e.message}" "{resto}</p> }
                    })}
                    {move || o.with(|w| (!w.message.is_empty()).then(|| view! { <p>{w.message.clone()}</p> }))}
                </div>
                <div class="koma-actions">
                    {move || o.with(atencao).then(|| view! { <span class="koma-stamp">{t("Precisa de atenção")}</span> })}
                    <button type="button" class="koma-outline-button" disabled=move || ocupado.get() == Some(id)
                        on:click=move |_| {
                            let (pausada, at, titulo) = o.with_untracked(|w| (w.paused, atencao(w), w.title.clone()));
                            controlar(id, titulo, if pausada || at { "resume" } else { "pause" })
                        }>
                        {move || o.with(|w| {
                            let at = atencao(w);
                            let ic = if w.paused || at { i::PLAY } else { i::PAUSE };
                            let rotulo = if w.paused { t("Retomar") } else if at { t("Tentar novamente") } else { t("Pausar") };
                            view! { {icone(ic, 16, "", false)}{rotulo} }
                        })}
                    </button>
                </div>
            </li>
        }
    };

    let corpo = move || match obras.with(|l| l.as_ref().map(|l| l.len())) {
        None => view! {
            <p role="status" class="koma-note">
                {icone(i::LOADER, 16, "mr-2 inline animate-spin", false)}
                {t("Consultando a fila…")}
            </p>
        }
        .into_any(),
        Some(n) if fila_ids.with(|f| f.is_empty()) => {
            let tem = n > 0;
            view! {
                <section class="koma-empty">
                    <span class="koma-stamp is-ink">{t("Tudo pronto")}</span>
                    <h2>{if tem { t("Todos os capítulos estão prontos para ler.") } else { t("Nenhuma obra na biblioteca ainda.") }}</h2>
                    <p>
                        {if tem {
                            t("Quando novos capítulos forem encontrados, a preparação aparece aqui automaticamente.")
                        } else {
                            t("Adicione uma obra e acompanhe a preparação por aqui.")
                        }}
                    </p>
                    <a class="koma-outline-button" href=if tem { "/inicio/secoes" } else { "/inicio/obras/nova" }>
                        {if tem { t("Voltar à biblioteca") } else { t("Adicionar obra") }}
                    </a>
                </section>
            }
            .into_any()
        }
        Some(_) => view! {
            <ol class="koma-queue">
                <For each=move || fila_ids.get() key=|id| *id children=linha.clone() />
            </ol>
        }
        .into_any(),
    };

    view! {
        <div data-processing-state=move || if obras.with(|o| o.is_some()) { "ready" } else { "loading" }>
            <header class="koma-page-head">
                <div>
                    <h1>{t("Processamento")}</h1>
                    <p>{t("O KOMA baixa, reconhece e traduz os capítulos em segundo plano, alternando entre as obras. Nada aqui precisa de você, a não ser quando uma obra pedir atenção.")}</p>
                </div>
            </header>
            {move || obras.with(|o| o.is_some()).then(|| {
                let total = soma(|o| o.total_chapters);
                let prontos = soma(|o| o.ready_chapters);
                view! {
                    <div class="koma-queue-summary">
                        <div class="koma-stat">
                            <strong>{prontos}</strong>
                            <span>{tv("de {total} capítulos prontos", &[("total", &total)])}</span>
                        </div>
                        <div class="koma-stat">
                            <strong>{total - prontos}</strong>
                            <span>{t("na fila")}</span>
                        </div>
                        <div class="koma-stat">
                            <strong>{soma(|o| o.prepared_pages)}</strong>
                            <span>{t("páginas preparadas")}</span>
                        </div>
                    </div>
                }
            })}
            <p role="status" class="koma-status mb-4">{move || aviso.get()}</p>
            {corpo}
        </div>
    }
}
