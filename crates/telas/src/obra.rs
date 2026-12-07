//! A página da obra: capa, sinopse, ações, preparação, grade de capítulos e fontes.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api;
use crate::i18n::{locale, t, tv};
use crate::icones as i;
use crate::obras::{Capitulo, Obra, etapa};
use crate::ui::{
    capa_obra, esqueleto_obra, hora_local, icone, mensagem, pincel, rotulo_capitulo, sondar,
    tipo_obra,
};

#[derive(Deserialize, Clone, Default, PartialEq)]
#[serde(default)]
struct Fonte {
    kind: String,
    url: String,
    message: String,
}

#[derive(Deserialize, Clone, Default, PartialEq)]
#[serde(default)]
struct Detalhe {
    work: Obra,
    chapters: Vec<Capitulo>,
    sources: Vec<Fonte>,
}

const BLOCO: usize = 30;

fn etiqueta_espera(estado: &str) -> &'static str {
    match estado {
        "discovering" => "BUSCA",
        "downloading" => "BAIXANDO",
        "ocr" => "OCR",
        "translating" => "TRADUZINDO",
        "downloaded" => "BAIXADO",
        "blocked" => "AGUARDA",
        "paused" => "PAUSA",
        "rendering" => "DESENHO",
        _ => "FILA",
    }
}

/// Sigla do idioma de destino (o que não for conhecido vira PT-BR).
pub fn sigla(codigo: &str) -> String {
    let c = codigo.to_lowercase();
    match c.as_str() {
        "en" | "es" | "fr" | "de" | "it" => c.to_uppercase(),
        _ => "PT-BR".into(),
    }
}

fn host(url: &str) -> String {
    web_sys::Url::new(url)
        .map(|u| u.hostname().trim_start_matches("www.").to_string())
        .unwrap_or_else(|_| url.to_string())
}

fn data_hora(iso: &str) -> String {
    js_sys::Date::new(&iso.into())
        .to_locale_string(locale(), &wasm_bindgen::JsValue::UNDEFINED)
        .as_string()
        .unwrap_or_default()
}

fn legivel(c: &Capitulo) -> bool {
    c.state == "ready" || c.state == "partial"
}

/// Tom e etiqueta da célula do capítulo.
fn celula(c: &Capitulo, o: &Obra) -> (String, String) {
    // Lido e depois excluído: volta a aparecer como não baixado, clicável para baixar.
    if c.read && c.state != "skipped" {
        return ("is-read".into(), t("LIDO"));
    }
    if legivel(c) {
        let novo = o
            .last_opened_at
            .as_deref()
            .is_some_and(|l| !l.is_empty() && c.created_at.as_str() > l);
        let parcial = c.state == "partial";
        let tom = format!(
            "{} {}",
            if novo { "is-new" } else { "" },
            if parcial { "is-partial" } else { "" }
        );
        let tag = if novo {
            t("NOVO")
        } else if parcial {
            t("AVISOS")
        } else {
            t("PRONTO")
        };
        return (tom, tag);
    }
    if c.state == "error" {
        return ("is-error".into(), t("ERRO"));
    }
    if c.retry_at.is_some() {
        return ("is-waiting".into(), t("AGUARDANDO"));
    }
    if c.state == "skipped" && c.phantom {
        return ("is-skipped".into(), t("IGNORADO"));
    }
    if c.state == "skipped" {
        return ("is-skipped".into(), t("NÃO BAIXADO"));
    }
    ("is-waiting".into(), t(etiqueta_espera(&c.state)))
}

fn fontes_unicas(d: &Detalhe) -> Vec<Fonte> {
    let mut vistas = Vec::<Fonte>::new();
    for f in &d.sources {
        if !f.url.is_empty() && !vistas.iter().any(|v| v.url == f.url) {
            vistas.push(f.clone());
        }
    }
    vistas
}

fn ok(s: u16) -> bool {
    (200..300).contains(&s)
}

pub fn obra(id: u64) -> impl IntoView {
    let detalhe = RwSignal::new(None::<Detalhe>);
    let aviso = RwSignal::new(String::new());
    let ocupado = RwSignal::new(false);
    let url_fonte = RwSignal::new(String::new());
    let bloco = RwSignal::new(None::<usize>);
    let sinopse_aberta = RwSignal::new(false);
    let url = StoredValue::new(format!("/api/local/works/{id}"));

    sondar(3000, 0, move |vida| async move {
        let r = api::obter(&url.get_value()).await;
        if !vida.get() {
            return;
        }
        match r {
            Ok((s, corpo)) if ok(s) => match serde_json::from_value::<Detalhe>(corpo) {
                Ok(d) => {
                    if detalhe.with_untracked(|v| v.as_ref() != Some(&d)) {
                        detalhe.set(Some(d));
                    }
                }
                Err(_) => aviso.set(t("Não foi possível abrir.")),
            },
            Ok((_, corpo)) => aviso.set(mensagem(&corpo, "Não foi possível abrir a obra.")),
            Err(_) => aviso.set(t("Não foi possível abrir.")),
        }
    });

    // Depois de uma ação, a obra é lida de novo na hora.
    let recarregar = move || async move {
        if let Ok((s, corpo)) = api::obter(&url.get_value()).await
            && ok(s)
            && let Ok(d) = serde_json::from_value::<Detalhe>(corpo)
        {
            detalhe.set(Some(d));
        }
    };

    // Ação num capítulo: tentar de novo, dispensar, baixar ou excluir.
    let acao_capitulo = move |cap: u64, valor: &'static str| {
        ocupado.set(true);
        aviso.set(String::new());
        spawn_local(async move {
            let r = api::pedir(
                "PATCH",
                &format!("/api/local/works/{id}/chapters/{cap}"),
                // "cancel" só muda o aviso; para o servidor é o mesmo "delete".
                Some(&json!({ "action": if valor == "cancel" { "delete" } else { valor } })),
            )
            .await;
            match r {
                Ok((s, _)) if ok(s) => {
                    aviso.set(t(match valor {
                        "retry" => "Capítulo de volta à fila; as fontes serão consultadas de novo.",
                        "skip" => "Capítulo dispensado. Ele fica como não baixado, e um clique traz de volta.",
                        "delete" => "Capítulo apagado do computador. Ele fica como não baixado, e um clique baixa de novo.",
                        "cancel" => "Capítulo tirado da fila. Um clique nele põe de volta.",
                        _ => "Capítulo na fila para baixar e preparar.",
                    }));
                    recarregar().await;
                }
                Ok((_, corpo)) => {
                    aviso.set(mensagem(&corpo, "Não foi possível realizar esta ação."))
                }
                Err(_) => aviso.set(t("Não foi possível realizar a ação.")),
            }
            ocupado.set(false);
        });
    };

    let acao = move |valor: &'static str| {
        let Some(favorito) = detalhe.with_untracked(|d| d.as_ref().map(|d| d.work.favorite)) else {
            return;
        };
        ocupado.set(true);
        aviso.set(String::new());
        let mut corpo = json!({ "action": valor });
        if valor == "favorite" {
            corpo["favorite"] = Value::Bool(!favorito);
        }
        if valor == "source" {
            corpo["url"] = Value::String(url_fonte.get_untracked());
        }
        spawn_local(async move {
            match api::pedir("PATCH", &url.get_value(), Some(&corpo)).await {
                Ok((s, _)) if ok(s) => {
                    if valor == "source" {
                        url_fonte.set(String::new());
                    }
                    aviso.set(t(match valor {
                        "source" => "Fonte vinculada. Consultando o índice completo e mantendo os capítulos já preparados.",
                        "refresh" => "Buscando novos capítulos. Os capítulos já preparados serão mantidos.",
                        "pause" => "Pausa solicitada. As etapas concluídas permanecem salvas.",
                        "resume" => "Fila retomada. O KOMA continuará de onde parou.",
                        _ => "Favorito atualizado.",
                    }));
                    recarregar().await;
                }
                Ok((_, corpo)) => {
                    aviso.set(mensagem(&corpo, "Não foi possível realizar esta ação."))
                }
                Err(_) => aviso.set(t("Não foi possível realizar a ação.")),
            }
            ocupado.set(false);
        });
    };

    let remover = move || {
        let Some(titulo) = detalhe.with_untracked(|d| d.as_ref().map(|d| d.work.title.clone()))
        else {
            return;
        };
        let pergunta = tv(
            "Remover {title} da biblioteca? Os capítulos baixados e traduzidos desta obra serão apagados do computador.",
            &[("title", &titulo)],
        );
        spawn_local(async move {
            if !api::confirmar(&pergunta).await {
                return;
            }
            ocupado.set(true);
            match api::pedir("DELETE", &url.get_value(), None).await {
                Ok((s, _)) if ok(s) => crate::navegar("/inicio/secoes"),
                _ => {
                    aviso.set(t("Não foi possível remover a obra."));
                    ocupado.set(false);
                }
            }
        });
    };

    // Cada parte da tela só se refaz quando o que ela mostra muda (o campo digitado e as
    // caixas abertas não se perdem a cada consulta).
    let obra = Memo::new(move |_| detalhe.with(|d| d.as_ref().map(|d| d.work.clone())));
    let capitulos = Memo::new(move |_| {
        detalhe.with(|d| d.as_ref().map(|d| d.chapters.clone()).unwrap_or_default())
    });
    let fontes =
        Memo::new(move |_| detalhe.with(|d| d.as_ref().map(fontes_unicas).unwrap_or_default()));
    let proximo = Memo::new(move |_| {
        let alvo = obra.with(|o| {
            o.as_ref()
                .and_then(|o| o.next_chapter.as_ref().map(|n| n.id))
        });
        capitulos.with(|cs| alvo.and_then(|a| cs.iter().find(|c| c.id == a).cloned()))
    });

    let heroi = move || {
        let o = obra.get()?;
        let pendencias: Vec<Capitulo> = capitulos.with(|cs| {
            cs.iter()
                .filter(|c| {
                    c.state == "error"
                        || ((c.state == "queued" || c.state == "blocked") && !c.message.is_empty())
                })
                .cloned()
                .collect()
        });
        let mut olho = vec![tipo_obra(&o)];
        olho.extend(o.metadata.authors.iter().filter(|a| !a.is_empty()).cloned());
        if let Some(a) = o.metadata.year.filter(|a| *a != 0) {
            olho.push(a.to_string());
        }
        let descricao = o.metadata.description.clone();
        let longa = descricao.chars().count() > 320;
        let alvo = sigla(&o.target_language);
        let fontes_lista = fontes.get();
        let pausado = o.paused;
        let busca = o.sync_requested;
        let favorito = o.favorite;
        let manual = o.translation_wait.as_ref().is_some_and(|w| w.manual);
        let tentar = !o.paused && (o.stage == "error" || o.stage == "blocked" || manual);
        let nota_etapa = if o.sync_requested {
            t("Buscando a lista de capítulos…")
        } else if o.active_chapters == 0 && o.error_chapters + o.waiting_chapters > 0 {
            tv(
                "Fora da fila: {n} capítulo(s) com pendência",
                &[("n", &(o.error_chapters + o.waiting_chapters))],
            )
        } else if o.stage == "queued" {
            t("Na fila, alternando entre suas obras")
        } else {
            t(etapa(&o.stage).unwrap_or("Na biblioteca"))
        };
        let sinopse = if descricao.is_empty() {
            view! { <p class="koma-note">{t("Sem sinopse nesta fonte.")}</p> }.into_any()
        } else {
            view! {
                <p class=move || if sinopse_aberta.get() { "koma-synopsis is-open" } else { "koma-synopsis " }>
                    {descricao}
                </p>
                {longa.then(|| view! {
                    <button type="button" class="koma-text-link w-fit"
                        on:click=move |_| sinopse_aberta.update(|a| *a = !*a)>
                        {move || if sinopse_aberta.get() { t("Mostrar menos") } else { t("Ler sinopse completa") }}
                    </button>
                })}
            }
            .into_any()
        };
        let pendentes = (!pendencias.is_empty()).then(|| {
            let n = pendencias.len();
            let itens = pendencias
                .into_iter()
                .map(|c| {
                    let cid = c.id;
                    let texto = if c.message.is_empty() {
                        t("Esperando para tentar de novo.")
                    } else {
                        c.message.clone()
                    };
                    view! {
                        <li class="flex flex-wrap items-center gap-2 text-sm">
                            <strong>{rotulo_capitulo(c.number.as_deref())}</strong>
                            <span class="koma-note min-w-0 flex-1">{texto}</span>
                            <button type="button" class="koma-outline-button" disabled=move || ocupado.get()
                                on:click=move |_| acao_capitulo(cid, "retry")>{t("Tentar agora")}</button>
                            <button type="button" class="koma-outline-button" disabled=move || ocupado.get()
                                on:click=move |_| acao_capitulo(cid, "skip")>{t("Dispensar")}</button>
                        </li>
                    }
                })
                .collect_view();
            view! {
                <details class="koma-details" open data-pending-chapters>
                    <summary>{tv("{n} capítulo(s) com pendência", &[("n", &n)])}</summary>
                    <ul class="flex flex-col gap-2 pt-2">{itens}</ul>
                </details>
            }
        });
        // "search:x" marca só uma busca sem resultado: sem endereço, viraria um chip vazio.
        let fontes_lista: Vec<Fonte> = fontes_lista
            .into_iter()
            .filter(|f| !host(&f.url).is_empty())
            .collect();
        let chips = (!fontes_lista.is_empty()).then(|| {
            let itens = fontes_lista
                .into_iter()
                .map(|f| {
                    let sufixo = match f.kind.as_str() {
                        "original" => format!(" · {}", t("original")),
                        "licensed" => format!(" · {}", t("oficial")),
                        _ => String::new(),
                    };
                    view! {
                        <li class=(f.kind == "original").then_some("is-main") title=f.message.clone()>
                            {host(&f.url)}{sufixo}
                        </li>
                    }
                })
                .collect_view();
            view! {
                <h2>{t("FONTES")}</h2>
                <ul class="koma-chips">{itens}</ul>
            }
        });
        let continuar = proximo.get().map(|n| {
            view! {
                <a class="koma-button" href=format!("/inicio/obras/{id}/ler/{}", n.id)>
                    {icone(i::BOOK, 18, "", false)}
                    {if o.read_chapters > 0 { t("Continuar") } else { t("Começar") }}
                    " · "
                    {rotulo_capitulo(n.number.as_deref())}
                </a>
            }
        });
        Some(view! {
            <section class="koma-work-hero">
                <div class="koma-work-cover">{capa_obra(&o, "240px")}</div>
                <div class="koma-work-info">
                    <p class="koma-eyebrow">{olho.join(" · ")}</p>
                    <h1>{o.title.clone()}</h1>
                    {sinopse}
                    <div class="koma-actions">
                        {continuar}
                        <button id="refresh-work" class="koma-outline-button"
                            disabled=move || ocupado.get() || busca
                            on:click=move |_| acao("refresh")>
                            {icone(i::REFRESH, 17, if busca { "animate-spin" } else { "" }, false)}
                            {if busca { t("Buscando capítulos") } else { t("Buscar novos capítulos") }}
                        </button>
                        <button class="koma-outline-button" disabled=move || ocupado.get()
                            on:click=move |_| acao(if pausado { "resume" } else { "pause" })>
                            {icone(if pausado { i::PLAY } else { i::PAUSE }, 17, "", false)}
                            {if pausado { t("Retomar preparação") } else { t("Pausar preparação") }}
                        </button>
                        {tentar.then(|| view! {
                            <button class="koma-outline-button" disabled=move || ocupado.get()
                                on:click=move |_| acao("resume")>
                                {icone(i::PLAY, 17, "", false)}
                                {if manual { t("Retomar tradução") } else { t("Tentar novamente") }}
                            </button>
                        })}
                        <button id="favorite-work" aria-pressed=favorito.to_string()
                            aria-label=if favorito { t("Remover dos favoritos") } else { t("Favoritar obra") }
                            class="koma-icon-button" disabled=move || ocupado.get()
                            on:click=move |_| acao("favorite")>
                            {icone(i::HEART, 20, "", favorito)}
                        </button>
                        <button id="remove-work" aria-label=t("Remover da biblioteca")
                            title=t("Remover da biblioteca") class="koma-icon-button"
                            disabled=move || ocupado.get() on:click=move |_| remover()>
                            {icone(i::TRASH, 20, "", false)}
                        </button>
                    </div>
                    {pendentes}
                    <p role="status" class="koma-status">{move || aviso.get()}</p>
                </div>
                <aside class="koma-box koma-prep" aria-label=t("Preparação")>
                    <h2>{t("PREPARAÇÃO")}</h2>
                    <div class="koma-stats">
                        <div class="koma-stat"><strong>{o.ready_chapters}</strong><span>{t("prontos")}</span></div>
                        <div class="koma-stat"><strong>{o.active_chapters}</strong><span>{t("na fila")}</span></div>
                        <div class="koma-stat"><strong>{o.read_chapters}</strong><span>{t("lidos")}</span></div>
                        <div class="koma-stat">
                            <strong>{o.prepared_pages}</strong>
                            <span>{tv("páginas em {lang}", &[("lang", &alvo)])}</span>
                        </div>
                    </div>
                    {pincel(o.ready_chapters, o.total_chapters, t("Progresso dos capítulos prontos"), true)}
                    <p class="koma-note" data-work-stage=o.stage.clone()>
                        {nota_etapa}
                        " · "
                        {tv("{n} de {total} com originais baixados", &[("n", &o.downloaded_chapters), ("total", &o.total_chapters)])}
                    </p>
                    {chips}
                </aside>
            </section>
        })
    };

    let alertas = move || {
        let o = obra.get()?;
        let espera = o.translation_wait.clone().map(|w| {
            let quando = if w.manual {
                t("Autorize a tradução no KPassword e clique em Retomar tradução.")
            } else {
                tv(
                    "Nova tentativa de tradução após {time}.",
                    &[("time", &hora_local(w.retry_at))],
                )
            };
            view! {
                <p class="koma-alert mb-4" role="status">
                    {w.message.clone()}" "{quando}" "{t("Os downloads continuam durante a espera.")}
                </p>
            }
        });
        let alerta = (!o.message.is_empty()).then(|| {
            view! {
                <p class="koma-alert mb-4">
                    {o.message.clone()}" "
                    {(o.stage == "blocked").then(|| view! {
                        <a class="underline" href="/inicio/preferencias">{t("Abrir preferências")}</a>
                    })}
                </p>
            }
        });
        Some(view! { {espera}{alerta} })
    };

    let grade = move || {
        let o = obra.get()?;
        let cs = capitulos.get();
        let prox = proximo.with(|p| p.as_ref().map(|p| p.id));
        let blocos: Vec<Vec<Capitulo>> = cs.chunks(BLOCO).map(|b| b.to_vec()).collect();
        let bloco_prox = prox
            .and_then(|p| cs.iter().position(|c| c.id == p))
            .map(|p| p / BLOCO)
            .unwrap_or(0);
        let mostrado = bloco
            .get()
            .unwrap_or(bloco_prox)
            .min(blocos.len().saturating_sub(1));
        let sem_conferir = cs.iter().filter(|c| c.page_count == 0).count();
        let atualizado = match o.last_synced_at.as_deref().filter(|s| !s.is_empty()) {
            Some(d) => tv("atualizado em {date}", &[("date", &data_hora(d))]),
            None => t("buscando capítulos"),
        };
        let faixas = (blocos.len() > 1).then(|| {
            let botoes = blocos
                .iter()
                .enumerate()
                .map(|(n, itens)| {
                    let numero = |c: Option<&Capitulo>| c.and_then(|c| c.number.clone()).filter(|s| !s.is_empty());
                    let rotulo = match (numero(itens.first()), numero(itens.last())) {
                        (Some(a), Some(b)) => format!("{a}–{b}"),
                        _ => format!("{}–{}", n * BLOCO + 1, n * BLOCO + itens.len()),
                    };
                    view! {
                        <button type="button" aria-pressed=(n == mostrado).to_string()
                            on:click=move |_| bloco.set(Some(n))>{rotulo}</button>
                    }
                })
                .collect_view();
            view! { <div class="koma-ranges" role="group" aria-label=t("Blocos de capítulos")>{botoes}</div> }
        });
        let corpo = if cs.is_empty() {
            let texto = if o.sync_requested {
                t("Procurando todos os capítulos disponíveis…")
            } else {
                t("A fonte não disponibiliza capítulos para download desta obra neste momento.")
            };
            view! { <div class="koma-empty"><p>{texto}</p></div> }.into_any()
        } else {
            let itens = blocos.get(mostrado).cloned().unwrap_or_default();
            let celulas = itens
                .into_iter()
                .map(|c| celula_capitulo(id, &c, &o, prox, ocupado, acao_capitulo))
                .collect_view();
            view! { <ol class="koma-panels">{celulas}</ol> }.into_any()
        };
        Some(view! {
            <section aria-labelledby="chapters-title" class="mb-8">
                <div class="koma-chapters-head">
                    <div>
                        <h2 id="chapters-title" class="koma-section-title">{t("Capítulos")}</h2>
                        <p class="koma-note">
                            {tv("{n} catalogados", &[("n", &o.cataloged_chapters)])}" · "{atualizado}
                        </p>
                    </div>
                    {faixas}
                </div>
                {corpo}
                <div class="koma-legend" aria-hidden="true">
                    <span><i class="is-read"></i>{t("Lido")}</span>
                    <span><i></i>{t("Pronto para ler")}</span>
                    <span><i class="is-new"></i>{t("Novo desde a última leitura")}</span>
                    <span><i class="is-waiting"></i>{t("Em preparação")}</span>
                </div>
                {(sem_conferir > 0).then(|| view! {
                    <p class="koma-note mt-3">
                        {tv("A contagem de páginas de {n} capítulo(s) ainda será confirmada durante a coleta.", &[("n", &sem_conferir)])}
                    </p>
                })}
            </section>
        })
    };

    // Rodapé: avisos, nomes alternativos e fontes (com o campo de vincular outra fonte).
    let rodape_dados = Memo::new(move |_| {
        let o = obra.get()?;
        let marcados: Vec<(Option<String>, String)> = capitulos.with(|cs| {
            cs.iter()
                .filter(|c| {
                    !c.message.is_empty()
                        && ["error", "partial", "blocked"].contains(&c.state.as_str())
                })
                .map(|c| (c.number.clone(), c.message.clone()))
                .collect()
        });
        let apelidos = o
            .metadata
            .aliases
            .iter()
            .map(|a| a.title.clone())
            .collect::<Vec<_>>()
            .join(" · ");
        Some((marcados, apelidos, fontes.get(), sigla(&o.target_language)))
    });
    let rodape = move || {
        let (marcados, apelidos, fontes_lista, alvo) = rodape_dados.get()?;
        let avisos = (!marcados.is_empty()).then(|| {
            let resumo = if marcados.len() == 1 {
                tv("{n} capítulo com aviso", &[("n", &marcados.len())])
            } else {
                tv("{n} capítulos com avisos", &[("n", &marcados.len())])
            };
            let linhas = marcados
                .into_iter()
                .map(|(n, m)| view! { <p><strong>{rotulo_capitulo(n.as_deref())}</strong>" · "{m}</p> })
                .collect_view();
            view! {
                <details class="koma-details">
                    <summary>{resumo}</summary>
                    <div>{linhas}</div>
                </details>
            }
        });
        let lista = fontes_lista
            .into_iter()
            .map(|f| {
                let tipo = t(match f.kind.as_str() {
                    "original" => "Publicação original",
                    "licensed" => "Edição licenciada",
                    _ => "Fonte alternativa",
                });
                view! {
                    <div>
                        <p class="font-semibold">{tipo}</p>
                        <p class="koma-note break-all">{f.url.clone()}</p>
                        <p>{f.message.clone()}</p>
                    </div>
                }
            })
            .collect_view();
        Some(view! {
            <div class="flex flex-col gap-4">
                {avisos}
                <details class="koma-details">
                    <summary>{t("Nomes alternativos")}</summary>
                    <div>
                        <p class="break-words">
                            {if apelidos.is_empty() { t("Nenhum nome alternativo nesta fonte.") } else { apelidos }}
                        </p>
                    </div>
                </details>
                <details class="koma-details">
                    <summary>{t("Publicação original e outras fontes")}</summary>
                    <div>
                        {lista}
                        <p class="koma-note">
                            {tv("A consulta começa pela publicação original. As versões em {lang} já preparadas são preservadas. Falhas de acesso ou OCR podem acionar outra versão do mesmo capítulo.", &[("lang", &alvo)])}
                        </p>
                        <a class="koma-text-link" href="/inicio/fontes">
                            {t("Ver fontes do Japão, Coreia e China e seus recursos")}
                        </a>
                        <form class="flex flex-col gap-2" on:submit=move |ev| {
                            ev.prevent_default();
                            acao("source");
                        }>
                            <label for="work-source-url" class="font-semibold">{t("Vincular outra fonte desta obra")}</label>
                            <div class="flex flex-wrap gap-2">
                                <input id="work-source-url" type="url" required maxlength="500"
                                    prop:value=move || url_fonte.get()
                                    on:input=move |ev| url_fonte.set(event_target_value(&ev))
                                    placeholder=t("Link da mesma obra na fonte") class="koma-input flex-1" />
                                <button class="koma-outline-button" disabled=move || ocupado.get()>
                                    {t("Vincular fonte")}
                                </button>
                            </div>
                            <p class="koma-note">
                                {t("Use uma fonte da lista acima. Os capítulos serão consultados automaticamente conforme os recursos do conector.")}
                            </p>
                        </form>
                    </div>
                </details>
            </div>
        })
    };

    let carregada = Memo::new(move |_| obra.with(|o| o.is_some()));
    view! {
        <div data-work-detail=move || if carregada.get() { "ready" } else { "loading" }>
            <a href="/inicio/secoes" class="koma-text-link koma-back">
                {icone(i::ARROW_LEFT, 18, "", false)}
                {t("Biblioteca")}
            </a>
            {move || (!carregada.get() && aviso.with(|a| a.is_empty())).then(esqueleto_obra)}
            {move || if carregada.get() {
                view! { {heroi}{alertas}{grade}{rodape} }.into_any()
            } else {
                view! {
                    <p role="status" class="koma-note">
                        {move || { let a = aviso.get(); if a.is_empty() { t("Abrindo sua obra…") } else { a } }}
                    </p>
                }.into_any()
            }}
        </div>
    }
}

/// Uma célula da grade: botão (baixar), link (ler) ou só a etiqueta.
fn celula_capitulo<F: Fn(u64, &'static str) + Copy + 'static>(
    id: u64,
    c: &Capitulo,
    o: &Obra,
    prox: Option<u64>,
    ocupado: RwSignal<bool>,
    acao: F,
) -> impl IntoView + use<F> {
    let (tom, tag) = celula(c, o);
    let mut nome = String::new();
    if let Some(v) = c.volume.as_deref().filter(|v| !v.is_empty()) {
        nome += &format!("{}, ", tv("Vol. {n}", &[("n", &v)]));
    }
    nome += &match c.number.as_deref().filter(|n| !n.is_empty()) {
        Some(n) => tv("capítulo {n}", &[("n", &n)]),
        None => t("especial"),
    };
    if !c.title.is_empty() {
        nome += &format!(": {}", c.title);
    }
    let mut texto = format!(
        "{} · {}",
        t(etapa(&c.state).unwrap_or("Na fila")),
        tv(
            "{ready}/{total} páginas",
            &[("ready", &c.ready_pages), ("total", &c.page_count)]
        )
    );
    if c.read {
        texto += &format!(" · {}", t("lido"));
    }
    let classe = format!(
        "koma-panel-cell {tom} {}",
        if Some(c.id) == prox { "is-next" } else { "" }
    );
    let numero = c
        .number
        .clone()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| t("ESP"));
    let corpo = view! { <strong>{numero}</strong><small>{tag}</small> };
    let cid = c.id;
    let dentro = if c.state == "skipped" {
        let dica = if c.phantom {
            t(
                "Só uma fonte lista este capítulo e as outras pulam do anterior para o seguinte: ele parece não existir e não conta no total. Clique para baixar mesmo assim.",
            )
        } else {
            t("Capítulo não escolhido ao adicionar. Clique para baixar e preparar.")
        };
        view! {
            <button type="button" class=classe disabled=move || ocupado.get()
                on:click=move |_| acao(cid, "download")
                aria-label=tv("Baixar {name}", &[("name", &nome)]) title=dica>
                {corpo}
            </button>
        }
        .into_any()
    } else if legivel(c) {
        view! {
            <a class=classe href=format!("/inicio/obras/{id}/ler/{cid}")
                aria-label=tv("Ler {name}. {detail}", &[("name", &nome), ("detail", &texto)])
                title=format!("{nome}\n{texto}")>
                {corpo}
            </a>
        }
        .into_any()
    } else {
        view! {
            <span class=classe title=format!("{nome}\n{texto}") aria-label=format!("{nome}. {texto}")>
                {corpo}
            </span>
        }
        .into_any()
    };
    // Cancelar um capítulo na fila ou excluir um já baixado: ele volta a "não escolhido".
    let tirar = (c.state != "skipped").then(|| {
        let baixado = matches!(c.state.as_str(), "ready" | "partial" | "error");
        let (rotulo, desenho) = if baixado {
            (tv("Excluir {name}", &[("name", &nome)]), i::TRASH)
        } else {
            (tv("Cancelar {name}", &[("name", &nome)]), i::X)
        };
        let pergunta = tv(
            "Excluir {name}? As páginas baixadas e traduzidas deste capítulo serão apagadas do computador. Um clique nele baixa de novo.",
            &[("name", &nome)],
        );
        view! {
            <button type="button" class="koma-panel-remove" disabled=move || ocupado.get()
                aria-label=rotulo.clone() title=rotulo
                on:click=move |_| {
                    if !baixado {
                        acao(cid, "cancel");
                        return;
                    }
                    let pergunta = pergunta.clone();
                    spawn_local(async move {
                        if api::confirmar(&pergunta).await {
                            acao(cid, "delete");
                        }
                    });
                }>
                {icone(desenho, 14, "", false)}
            </button>
        }
    });
    view! { <li class="koma-panel-item" data-chapter-state=c.state.clone()>{dentro}{tirar}</li> }
}
