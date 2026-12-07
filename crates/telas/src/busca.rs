//! Adicionar obra: busca nas fontes, conferência da obra escolhida e escolha de capítulos.

use std::collections::{BTreeMap, BTreeSet};

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

use crate::api;
use crate::i18n::{t, tv};
use crate::icones as i;
use crate::obras::Catalogo;
use crate::ui::{IMG_CHEIA, icone, mensagem};

const SELECAO: &str =
    "h-10 w-full max-w-sm rounded-[4px] border-2 border-input bg-background px-3 text-sm";

/// Gêneros e temas do MangaDex (id da etiqueta, nome mostrado); a busca filtrada só consulta o MangaDex.
const GENEROS: [(&str, &str); 36] = [
    ("391b0423-d847-456f-aff0-8b0cfc03066b", "Ação"),
    ("87cc87cd-a395-47af-b27a-93258283bbc6", "Aventura"),
    ("5920b825-4181-4a17-beeb-9918b0ff7a30", "Boys' Love"),
    ("4d32cc48-9f00-4cca-9b5a-a839f0764984", "Comédia"),
    ("ea2bc92d-1c26-4930-9b7c-d5c0dc1b6869", "Culinária"),
    ("5ca48985-9a9d-4bd8-be29-80dc0303db72", "Crime"),
    ("b9af3a63-f058-46de-a9a0-e0c13906197a", "Drama"),
    ("69964a64-2f90-4d33-beeb-f3ed2875eb4c", "Esportes"),
    ("caaa44eb-cd40-4177-b930-79d3ef2afe87", "Escolar"),
    ("cdc58593-87dd-415e-bbc0-2ec27bf404cc", "Fantasia"),
    ("256c8bd9-4904-4360-bf4f-508a76d67183", "Ficção científica"),
    ("b1e97889-25b4-4258-b28b-cd7f4d28ea9b", "Filosófico"),
    ("a3c67850-4684-404e-9b7f-c69850ee5da6", "Girls' Love"),
    ("aafb99c1-7f60-43fa-b75f-fc9502ce29c7", "Harém"),
    ("33771934-028e-4cb3-8744-691e866a923e", "Histórico"),
    ("cdad7e68-1419-41dd-bdce-27753074a640", "Terror"),
    ("ace04997-f6bd-436e-b261-779182193d3d", "Isekai"),
    ("9438db5a-7e2a-4ac0-b39e-e0d95a34b8a8", "Jogos eletrônicos"),
    ("81c836c9-914a-4eca-981a-560dad663e73", "Garotas mágicas"),
    ("799c202e-7daa-44eb-9cf7-8a3c0441531e", "Artes marciais"),
    ("50880a9d-5440-4732-9afb-8f457127e836", "Mecha"),
    ("c8cbe35b-1b2b-4a3f-9c37-db84c4514856", "Medicina"),
    ("ee968100-4191-4968-93d3-f82d72be7e46", "Mistério"),
    ("36fd93ea-e8b8-445e-b836-358f02b3d33d", "Monstros"),
    ("f42fbf9e-188a-447b-9fdc-f19dc1e4d685", "Música"),
    ("3b60b75c-a2d7-4860-ab56-05f391bb889c", "Psicológico"),
    ("0bc90acb-ccc1-44ca-a34a-b9f3a73259d0", "Reencarnação"),
    ("423e2eae-a7a2-4a8b-ac03-a8351462d71d", "Romance"),
    ("e5301a23-ebd9-49dd-a0cb-2add944c7fe9", "Slice of life"),
    ("7064a261-a137-4d3a-8848-2d385de3a99c", "Super-heróis"),
    ("eabc5b4c-6aff-42f3-b657-3e90cbd00b75", "Sobrenatural"),
    ("5fff9cde-849c-4d78-aab0-0d52b2ee1d25", "Sobrevivência"),
    ("07251805-a27e-4d59-b488-f0bfbec15168", "Suspense"),
    ("f8f62932-27da-4fe4-8ee1-6779a8c5edba", "Tragédia"),
    ("d14322ac-4d6f-4e9b-afd9-629d5f4d8a41", "Vilã"),
    ("acc803a4-c95a-4c22-86fc-eb6b582d82a2", "Wuxia"),
];

/// Os gêneros no idioma da tela, em ordem alfabética (sem contar acentos).
fn generos() -> Vec<(&'static str, String)> {
    let chave = |n: &str| -> String {
        n.to_lowercase()
            .chars()
            .map(|c| match c {
                'á' | 'à' | 'â' | 'ã' => 'a',
                'é' | 'ê' => 'e',
                'í' => 'i',
                'ó' | 'ô' | 'õ' | 'ō' => 'o',
                'ú' => 'u',
                'ç' => 'c',
                c => c,
            })
            .collect()
    };
    let mut l: Vec<_> = GENEROS.iter().map(|(v, n)| (*v, t(n))).collect();
    l.sort_by_cached_key(|(_, n)| chave(n));
    l
}

/// Um filtro da busca: rótulo, id do campo e opções (valor, nome); o primeiro é "qualquer".
fn filtro(
    id: &'static str,
    rotulo: &'static str,
    qualquer: &'static str,
    opcoes: Vec<(&'static str, String)>,
    valor: RwSignal<String>,
) -> impl IntoView {
    view! {
        <div class="koma-filter">
            <label for=id class="text-sm font-medium">{t(rotulo)}</label>
            <select id=id class=SELECAO prop:value=move || valor.get()
                on:change=move |ev| valor.set(event_target_value(&ev))>
                <option value="">{t(qualquer)}</option>
                {opcoes.into_iter().map(|(v, nome)| view! { <option value=v>{nome}</option> }).collect_view()}
            </select>
        </div>
    }
}

fn nome_fonte(fonte: &str, nome: Option<&String>) -> String {
    match nome {
        Some(n) if !n.is_empty() => n.clone(),
        _ if fonte == "mangadex" => "MangaDex".into(),
        _ => fonte.into(),
    }
}

fn fontes_da(o: &Catalogo) -> String {
    std::iter::once(nome_fonte(&o.source, o.source_name.as_ref()))
        .chain(
            o.also_in
                .iter()
                .map(|x| nome_fonte(&x.source, x.source_name.as_ref())),
        )
        .collect::<Vec<_>>()
        .join(" · ")
}

fn autores_ano(o: &Catalogo) -> String {
    let mut s = o.authors.join(" · ");
    if let Some(a) = o.year.filter(|a| *a != 0) {
        s += &format!(" · {a}");
    }
    s
}

/// Capítulos de uma fonte: total e a lista (chave e número) para escolher.
#[derive(Clone, PartialEq)]
struct Contagem {
    total: i64,
    capitulos: Vec<(String, Option<String>)>,
}

pub fn busca() -> impl IntoView {
    let consulta = RwSignal::new(String::new());
    let resultados = RwSignal::new(Vec::<Catalogo>::new());
    let escolhida = RwSignal::new(None::<Catalogo>);
    let buscando = RwSignal::new(false);
    let buscou = RwSignal::new(false);
    let adicionando = RwSignal::new(false);
    let aviso = RwSignal::new(String::new());
    let marcados = RwSignal::new(BTreeSet::<String>::new());
    let comeco = RwSignal::new(String::new());
    let contagens = RwSignal::new(BTreeMap::<String, Contagem>::new());
    let destaques = RwSignal::new(None::<(Vec<Catalogo>, Vec<Catalogo>)>);
    let genero = RwSignal::new(String::new());
    let publico = RwSignal::new(String::new());
    let situacao = RwSignal::new(String::new());
    let filtrando = Memo::new(move |_| {
        genero.with(|g| !g.is_empty())
            || publico.with(|p| !p.is_empty())
            || situacao.with(|s| !s.is_empty())
    });
    // Cada busca e cada escolha ganham um número; respostas de pedidos antigos são ignoradas.
    let vez_busca = StoredValue::new(0u32);
    let vez_escolha = StoredValue::new(0u32);
    let vivo = crate::ui::Vida::nova();

    {
        let vivo = vivo.clone();
        spawn_local(async move {
            let lista = |v: &Value, k: &str| -> Vec<Catalogo> {
                v.get(k)
                    .cloned()
                    .and_then(|l| serde_json::from_value(l).ok())
                    .unwrap_or_default()
            };
            let r = api::obter("/api/local/catalog/featured").await;
            if !vivo.get() {
                return;
            }
            match r {
                Ok((200..=299, v)) => {
                    destaques.set(Some((lista(&v, "popular"), lista(&v, "recent"))))
                }
                Ok(_) => {}
                Err(()) => destaques.set(Some((vec![], vec![]))),
            }
        });
    }

    // Obra e fontes da escolha atual: muda só quando a escolha troca de obra.
    let chave_escolha = Memo::new(move |_| {
        escolhida.with(|e| {
            e.as_ref().map(|e| {
                (
                    e.source_id.clone(),
                    e.also_in
                        .iter()
                        .map(|x| x.source_id.clone())
                        .collect::<Vec<_>>(),
                )
            })
        })
    });
    {
        let vivo = vivo.clone();
        Effect::new(move |_| {
            let chave = chave_escolha.get();
            marcados.set(BTreeSet::new());
            comeco.set(String::new());
            contagens.set(BTreeMap::new());
            let vez = vez_escolha.with_value(|v| v + 1);
            vez_escolha.set_value(vez);
            let Some((id, outras)) = chave else { return };
            let atual = {
                let vivo = vivo.clone();
                move || vivo.get() && vez_escolha.get_value() == vez
            };
            // Fonte personalizada ("site:obra"): a busca traz só o resumo; os detalhes vêm da página da obra.
            if id.contains(':') {
                let (id, atual) = (id.clone(), atual.clone());
                spawn_local(async move {
                    if let Ok((200..=299, v)) =
                        api::obter(&format!("/api/local/catalog/{id}")).await
                        && atual()
                        && let Some(Ok(mut obra)) = v
                            .get("work")
                            .cloned()
                            .map(serde_json::from_value::<Catalogo>)
                    {
                        escolhida.update(|e| {
                            if let Some(e) = e.as_mut().filter(|e| e.source_id == id) {
                                obra.also_in = std::mem::take(&mut e.also_in);
                                *e = obra;
                            }
                        });
                    }
                });
            }
            // A mesma obra em todas as fontes do cartão: capítulos de cada uma.
            for fonte in std::iter::once(id).chain(outras) {
                let atual = atual.clone();
                spawn_local(async move {
                    let r = api::obter(&format!("/api/local/catalog/{fonte}/chapters")).await;
                    if !atual() {
                        return;
                    }
                    let c = match r {
                        Ok((200..=299, v)) => Contagem {
                            total: v.get("total").and_then(Value::as_i64).unwrap_or(0),
                            capitulos: v
                                .get("chapters")
                                .and_then(Value::as_array)
                                .map(|l| {
                                    l.iter()
                                        .map(|c| {
                                            (
                                                c.get("key")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or_default()
                                                    .to_string(),
                                                c.get("number")
                                                    .and_then(Value::as_str)
                                                    .map(str::to_string),
                                            )
                                        })
                                        .collect()
                                })
                                .unwrap_or_default(),
                        },
                        Ok(_) => Contagem {
                            total: 0,
                            capitulos: vec![],
                        },
                        // A descoberta será tentada novamente pela fila ao adicionar.
                        Err(()) => return,
                    };
                    contagens.update(|m| {
                        m.insert(fonte, c);
                    });
                });
            }
        });
    }
    // A lista de capítulos para escolher vem da fonte mais completa; todas ficam vinculadas à obra.
    let melhor =
        Memo::new(move |_| contagens.with(|m| m.values().max_by_key(|c| c.total).cloned()));
    let capitulos = Memo::new(move |_| {
        melhor.with(|m| m.as_ref().map(|m| m.capitulos.clone()).unwrap_or_default())
    });

    let buscar = {
        let vivo = vivo.clone();
        move || {
            let vez = vez_busca.with_value(|v| v + 1);
            vez_busca.set_value(vez);
            buscando.set(true);
            aviso.set(String::new());
            escolhida.set(None);
            let q = consulta.get_untracked().trim().to_string();
            let vivo = vivo.clone();
            spawn_local(async move {
                let cod = |v: &str| String::from(js_sys::encode_uri_component(v));
                let url = format!(
                    "/api/local/catalog?q={}&genre={}&demographic={}&status={}",
                    cod(&q),
                    cod(&genero.get_untracked()),
                    cod(&publico.get_untracked()),
                    cod(&situacao.get_untracked()),
                );
                let r = api::obter(&url).await;
                if !vivo.get() || vez_busca.get_value() != vez {
                    return;
                }
                match r {
                    Ok((200..=299, v)) => {
                        resultados.set(
                            v.get("results")
                                .cloned()
                                .and_then(|l| serde_json::from_value(l).ok())
                                .unwrap_or_default(),
                        );
                        buscou.set(true);
                        let fora: Vec<String> = v
                            .get("sources")
                            .and_then(Value::as_array)
                            .map(|l| {
                                l.iter()
                                    .filter(|f| {
                                        f.get("available").and_then(Value::as_bool) == Some(false)
                                    })
                                    .map(|f| {
                                        tv(
                                            "{name} indisponível; exibindo as demais fontes.",
                                            &[(
                                                "name",
                                                &f.get("name")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or_default(),
                                            )],
                                        )
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        aviso.set(fora.join(" "));
                    }
                    Ok((_, v)) => aviso.set(mensagem(&v, "Não foi possível pesquisar.")),
                    Err(()) => aviso.set(t("Não foi possível pesquisar.")),
                }
                buscando.set(false);
            });
        }
    };

    let adicionar = move || {
        let Some(e) = escolhida.get_untracked() else {
            return;
        };
        if adicionando.get_untracked() {
            return;
        }
        adicionando.set(true);
        aviso.set(String::new());
        let marcados = marcados.get_untracked();
        let escolhidos: Vec<Value> = capitulos
            .get_untracked()
            .into_iter()
            .filter(|(k, _)| marcados.contains(k))
            .map(|(k, n)| json!({ "key": k, "number": n }))
            .collect();
        let inicio = Some(comeco.get_untracked()).filter(|c| !c.is_empty());
        let corpo = json!({
            "sourceId": e.source_id,
            "also": e.also_in.iter().map(|x| x.source_id.clone()).collect::<Vec<_>>(),
            "startFrom": inicio,
            "chapters": escolhidos,
        });
        spawn_local(async move {
            match api::pedir("POST", "/api/local/works", Some(&corpo)).await {
                Ok((200..=299, v)) => crate::navegar(&format!(
                    "/inicio/obras/{}",
                    v.get("id").and_then(Value::as_u64).unwrap_or(0)
                )),
                Ok((_, v)) => {
                    aviso.set(mensagem(&v, "Não foi possível adicionar a obra."));
                    adicionando.set(false);
                }
                Err(()) => {
                    aviso.set(t("Não foi possível adicionar."));
                    adicionando.set(false);
                }
            }
        });
    };

    let cartao = move |o: Catalogo| {
        let capa = o
            .cover_file
            .is_some()
            .then(|| format!("/api/local/catalog/{}/cover", o.source_id));
        let fontes = fontes_da(&o);
        let meta = autores_ano(&o);
        let id = o.source_id.clone();
        let (titulo, original) = (o.title.clone(), o.original_title.clone());
        view! {
            <button data-source-id=id class="koma-result" on:click=move |_| escolhida.set(Some(o.clone()))>
                <span class="koma-result-thumb">
                    {match capa {
                        Some(src) => view! { <img alt="" loading="lazy" decoding="async" data-nimg="fill" style=IMG_CHEIA sizes="96px" src=src /> }.into_any(),
                        None => icone(i::BOOK, 30, "m-7", false).into_any(),
                    }}
                </span>
                <span class="flex min-w-0 flex-col gap-1">
                    <span class="koma-book-kind">{fontes}</span>
                    <span class="koma-result-title">{titulo}</span>
                    <span class="koma-result-meta line-clamp-2">{original}</span>
                    <span class="koma-result-meta">{meta}</span>
                    <span class="koma-text-link mt-auto">{t("Ver detalhes →")}</span>
                </span>
            </button>
        }
    };

    let conferir = move |o: Catalogo| {
        let capa = o
            .cover_file
            .is_some()
            .then(|| format!("/api/local/catalog/{}/cover", o.source_id));
        let alt = tv("Capa de {title}", &[("title", &o.title)]);
        let sinopse_titulo =
            if !o.description_language.is_empty() && !o.description_language.starts_with("pt") {
                let idioma = if o.description_language == "en" {
                    t("inglês")
                } else {
                    o.description_language.clone()
                };
                tv("Sinopse da fonte ({language})", &[("language", &idioma)])
            } else {
                t("Sinopse")
            };
        let sinopse = if o.description.is_empty() {
            t("Esta fonte ainda não tem uma sinopse para a obra.")
        } else {
            o.description.clone()
        };
        let todas: Vec<(String, String)> = if o.also_in.is_empty() {
            vec![]
        } else {
            std::iter::once((
                o.source_id.clone(),
                nome_fonte(&o.source, o.source_name.as_ref()),
            ))
            .chain(o.also_in.iter().map(|x| {
                (
                    x.source_id.clone(),
                    nome_fonte(&x.source, x.source_name.as_ref()),
                )
            }))
            .collect()
        };
        view! {
            <section class="koma-panel koma-pick" aria-label=t("Conferir obra")>
                <div class="koma-work-cover">
                    {match capa {
                        Some(src) => view! { <img alt=alt loading="lazy" decoding="async" data-nimg="fill" style=IMG_CHEIA sizes="240px" src=src /> }.into_any(),
                        None => view! { <span class="koma-cover-placeholder" aria-hidden="true">"コマ"</span> }.into_any(),
                    }}
                </div>
                <div class="koma-work-info">
                    <p class="koma-eyebrow">{t("Confirme sua escolha")}</p>
                    <h1>{o.title.clone()}</h1>
                    <p class="koma-muted">{autores_ano(&o)}</p>
                    <p class="koma-note">{tv("Título original: {title}", &[("title", &o.original_title)])}</p>
                    <div class="koma-tags">
                        {o.aliases.iter().take(12).map(|a| view! { <span>{a.title.clone()}</span> }).collect_view()}
                    </div>
                    <div>
                        <h2 class="font-bold">{sinopse_titulo}</h2>
                        <p class="koma-synopsis is-open mt-2 max-h-64 overflow-auto">{sinopse}</p>
                    </div>
                    <p class="koma-note">
                        {tv("Fonte: {source}. Ao adicionar, o KOMA procura os capítulos disponíveis, consolida versões repetidas e prepara a leitura em PT-BR. A tradução usa os provedores autorizados nas preferências e consome sua cota.",
                            &[("source", &fontes_da(&o))])}
                    </p>
                    {(!todas.is_empty()).then(|| view! {
                        <p class="koma-note" data-sources-count="">
                            {move || contagens.with(|m| todas.iter().map(|(id, nome)| {
                                let n = m.get(id).map_or("…".to_string(), |c| tv("{n} cap.", &[("n", &c.total)]));
                                format!("{nome}: {n}")
                            }).collect::<Vec<_>>().join(" · "))}
                        </p>
                    })}
                    <p class="font-semibold">
                        {move || match melhor.with(|m| m.as_ref().map(|m| m.total)) {
                            None => t("Conferindo os capítulos disponíveis…"),
                            Some(1) => t("1 capítulo disponível nesta fonte, sem repetir versões."),
                            Some(n) => tv("{n} capítulos disponíveis nesta fonte, sem repetir versões.", &[("n", &n)]),
                        }}
                    </p>
                    {move || {
                        let mut numeros: Vec<String> = Vec::new();
                        capitulos.with(|l| {
                            for n in l.iter().filter_map(|c| c.1.clone()) {
                                if !numeros.contains(&n) {
                                    numeros.push(n);
                                }
                            }
                        });
                        (!numeros.is_empty()).then(|| view! {
                            <div class="space-y-1" data-reading-from="">
                                <label for="reading-from" class="text-sm font-medium">{t("Já está lendo esta obra?")}</label>
                                <select id="reading-from" class=SELECAO prop:value=move || comeco.get()
                                    on:change=move |ev| comeco.set(event_target_value(&ev))>
                                    <option value="">{t("Não, começar do primeiro capítulo")}</option>
                                    {numeros.into_iter().map(|n| view! {
                                        <option value=n.clone()>{tv("Parei no capítulo {n}", &[("n", &n)])}</option>
                                    }).collect_view()}
                                </select>
                                {move || { let c = comeco.get(); (!c.is_empty()).then(|| view! {
                                    <p class="koma-note">
                                        {tv("O KOMA prepara primeiro do capítulo {n} até o último e depois volta ao começo. Os capítulos antes do {n} ficam marcados como lidos.", &[("n", &c)])}
                                    </p>
                                }) }}
                            </div>
                        })
                    }}
                    {move || {
                        let lista = capitulos.get();
                        (lista.len() > 1).then(|| {
                            let todas: Vec<String> = lista.iter().map(|c| c.0.clone()).collect();
                            view! {
                                <details class="koma-details" data-chapter-choice="">
                                    <summary>
                                        {t("Escolher capítulos")}" · "
                                        {move || match marcados.with(|m| m.len()) {
                                            0 => t("Nenhum marcado: todos serão baixados."),
                                            n => tv("{n} capítulo(s) escolhido(s).", &[("n", &n)]),
                                        }}
                                    </summary>
                                    <div>
                                        <div class="koma-actions">
                                            <button type="button" class="koma-outline-button"
                                                on:click=move |_| marcados.set(todas.iter().cloned().collect())>
                                                {t("Marcar todos")}
                                            </button>
                                            <button type="button" class="koma-outline-button" on:click=move |_| marcados.set(BTreeSet::new())>
                                                {t("Desmarcar todos")}
                                            </button>
                                        </div>
                                        <ul class="koma-chapter-choice">
                                            {lista.into_iter().map(|(chave, numero)| {
                                                let k = chave.clone();
                                                view! {
                                                    <li>
                                                        <label>
                                                            <input type="checkbox" prop:checked=move || marcados.with(|m| m.contains(&k))
                                                                on:change=move |ev| {
                                                                    let on = event_target_checked(&ev);
                                                                    let chave = chave.clone();
                                                                    marcados.update(|m| { if on { m.insert(chave); } else { m.remove(&chave); } });
                                                                } />
                                                            {numero.map_or_else(|| t("Especial"), |n| tv("Cap. {n}", &[("n", &n)]))}
                                                        </label>
                                                    </li>
                                                }
                                            }).collect_view()}
                                        </ul>
                                    </div>
                                </details>
                            }
                        })
                    }}
                    <div class="koma-actions">
                        <button id="add-work" class="koma-button" disabled=move || adicionando.get() on:click=move |_| adicionar()>
                            {move || if adicionando.get() { icone(i::LOADER, 18, "animate-spin", false).into_any() } else { icone(i::PLUS, 18, "", false).into_any() }}
                            {t("Adicionar à biblioteca")}
                        </button>
                        <button class="koma-outline-button" disabled=move || adicionando.get() on:click=move |_| escolhida.set(None)>
                            {t("Voltar aos resultados")}
                        </button>
                    </div>
                </div>
            </section>
        }
    };

    let destaque = move |rotulo: String, recentes: bool| {
        view! {
            <section class="flex flex-col gap-3">
                <h2 class="koma-section-title">{rotulo}</h2>
                {move || match destaques.get() {
                    Some((p, r)) => view! {
                        <div class="koma-result-grid">{if recentes { r } else { p }.into_iter().map(cartao).collect_view()}</div>
                    }.into_any(),
                    None => view! {
                        <div class="koma-book-grid" aria-busy="true">
                            {(0..4).map(|_| view! { <div class="koma-cover-skeleton"></div> }).collect_view()}
                        </div>
                    }.into_any(),
                }}
            </section>
        }
    };

    view! {
        <div data-work-search="">
            <header class="koma-page-head">
                <div>
                    <p class="koma-eyebrow">{t("Mangá · Manhwa · Manhua")}</p>
                    <h1>{t("Adicionar obra")}</h1>
                    <p>{t("Busque pelo nome que você conhece. Confira a obra antes de adicionar; derivados e continuações aparecem separados.")}</p>
                </div>
            </header>
            <form class="mb-6 flex flex-wrap gap-3" on:submit=move |ev| { ev.prevent_default(); buscar(); }>
                <label class="koma-search min-w-0 flex-1">
                    {icone(i::SEARCH, 20, "", false)}
                    <input id="catalog-query" required=move || !filtrando.get() minlength=move || if filtrando.get() { "0" } else { "2" } maxlength="160" placeholder=t("Ex.: Eminence in Shadow")
                        aria-label=t("Título da obra") prop:value=move || consulta.get()
                        on:input=move |ev| consulta.set(event_target_value(&ev)) />
                </label>
                <button class="koma-button" disabled=move || buscando.get() || (!filtrando.get() && consulta.with(|q| q.trim().chars().count() < 2))>
                    {move || if buscando.get() { icone(i::LOADER, 18, "animate-spin", false).into_any() } else { icone(i::SEARCH, 18, "", false).into_any() }}
                    {t("Buscar")}
                </button>
                <div class="koma-search-filters" data-search-filters="">
                    {filtro("filter-genre", "Gênero", "Qualquer gênero",
                        generos(), genero)}
                    {filtro("filter-demographic", "Público", "Qualquer público",
                        ["shounen", "shoujo", "seinen", "josei"].into_iter()
                            .zip(["Shōnen", "Shōjo", "Seinen", "Josei"].map(String::from)).collect(), publico)}
                    {filtro("filter-status", "Situação", "Qualquer situação",
                        vec![("ongoing", t("Em andamento")), ("completed", t("Concluída"))], situacao)}
                </div>
            </form>
            {move || filtrando.get().then(|| view! {
                <p class="koma-note mb-4">
                    {t("Com filtro, a busca consulta só o MangaDex. Sem título, mostra as obras mais seguidas que combinam com o filtro.")}
                </p>
            })}
            <p role="status" class="koma-status mb-4">{move || aviso.get()}</p>
            {move || match escolhida.get() {
                Some(o) => conferir(o).into_any(),
                None if !buscou.get() && resultados.with(Vec::is_empty) => view! {
                    <div class="flex flex-col gap-8" data-featured="">
                        {destaque(t("Mais seguidas no MangaDex"), false)}
                        {destaque(t("Atualizadas recentemente no MangaDex"), true)}
                    </div>
                }.into_any(),
                None => view! {
                    <div class="koma-result-grid">{resultados.get().into_iter().map(cartao).collect_view()}</div>
                }.into_any(),
            }}
            {move || (buscou.get() && !buscando.get() && resultados.with(Vec::is_empty)).then(|| view! {
                <p class="koma-empty">
                    {t("Nenhuma correspondência nas fontes consultadas. Tente outro título ou uma romanização. A busca consulta os títulos alternativos cadastrados no catálogo.")}
                </p>
            })}
            <p class="koma-note mt-8">
                {t("A busca consulta o MangaDex e as fontes que você adicionou nas Preferências, cada uma de forma independente. Uma fonte indisponível não impede resultados das outras. O KOMA não confunde um resultado sem capítulos com uma obra já preparada.")}
            </p>
        </div>
    }
}
