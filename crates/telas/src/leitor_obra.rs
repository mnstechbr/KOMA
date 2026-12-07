//! Leitura de um capítulo da obra: páginas em coluna, barra de progresso, rolagem automática,
//! editor de balões, "Reportar erro" e o rodapé com o próximo capítulo.

use std::cell::RefCell;
use std::rc::Rc;

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

use crate::api;
use crate::i18n::{t, tv};
use crate::icones as i;
use crate::obra::sigla;
use crate::obras::{Capitulo, Obra};
use crate::ui::{esqueleto_leitor, icone, mensagem};

#[derive(Deserialize, Clone, Default, PartialEq)]
#[serde(default)]
struct Item {
    id: u64,
    #[serde(rename = "box")]
    caixa: Vec<f64>,
    text: String,
}

#[derive(Deserialize, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
struct Pagina {
    id: u64,
    note: Option<String>,
    width: f64,
    height: f64,
    original_url: String,
    translated_url: Option<String>,
    items: Vec<Item>,
}

#[derive(Deserialize, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
struct Leitura {
    work: Obra,
    chapter: Capitulo,
    next_chapter_id: Option<u64>,
    previous_chapter_id: Option<u64>,
    pages: Vec<Pagina>,
}

#[derive(Clone, PartialEq)]
struct Balao {
    pagina: u64,
    id: u64,
    texto: String,
    rascunho: String,
}

#[derive(Clone, PartialEq)]
struct Relato {
    pagina: u64,
    indice: usize,
    tipo: String,
    nota: String,
}

fn ok(s: u16) -> bool {
    (200..300).contains(&s)
}

/// Tira o foco do botão clicado (Espaço volta a ser da rolagem automática).
fn soltar(ev: &web_sys::MouseEvent) {
    if let Some(b) = ev
        .current_target()
        .and_then(|a| a.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = b.blur();
    }
}

// Rolagem do leitor:
// - Botão do meio (roda) pressionado: arraste para cima/baixo e a página rola
//   na velocidade da distância; soltar logo após clicar mantém o modo até o
//   próximo clique (como no Windows). O Linux não oferece isso nativamente.
// - Rolagem automática: Espaço inicia/pausa; + e - ajustam a velocidade.
const VELOCIDADES: [f64; 15] = [
    20.0, 30.0, 45.0, 60.0, 80.0, 110.0, 150.0, 200.0, 270.0, 360.0, 480.0, 620.0, 800.0, 1030.0,
    1320.0,
];
const CHAVE_VELOCIDADE: &str = "koma:reader:auto-speed";
const ZONA_MORTA: f64 = 10.0;

fn armazenamento() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

fn velocidade_salva() -> usize {
    armazenamento()
        .and_then(|s| s.get_item(CHAVE_VELOCIDADE).ok().flatten())
        .and_then(|v| v.parse::<f64>().ok())
        .and_then(|v| VELOCIDADES.iter().position(|x| *x == v))
        .unwrap_or(3)
}

#[derive(Default)]
struct Interno {
    ancora: Option<(f64, f64)>,
    ponteiro_y: f64,
    sobra: f64,
    ultimo: f64,
    segurando: bool,
    moveu: bool,
}

#[derive(Clone, Copy)]
struct Rolagem {
    tocando: RwSignal<bool>,
    nivel: RwSignal<usize>,
    ancora: RwSignal<Option<(f64, f64)>>,
}

impl Rolagem {
    fn mudar(&self, direcao: i32) {
        let n =
            (self.nivel.get_untracked() as i32 + direcao).clamp(0, VELOCIDADES.len() as i32 - 1);
        self.nivel.set(n as usize);
        if let Some(s) = armazenamento() {
            let _ = s.set_item(CHAVE_VELOCIDADE, &VELOCIDADES[n as usize].to_string());
        }
    }
}

fn no_fim() -> bool {
    let Some(j) = web_sys::window() else {
        return false;
    };
    let alto = j
        .inner_height()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let y = j.scroll_y().unwrap_or(0.0);
    let total = j
        .document()
        .and_then(|d| d.document_element())
        .map(|e| e.scroll_height() as f64)
        .unwrap_or(0.0);
    alto + y >= total - 2.0
}

/// Liga a rolagem (só age com `ativo()` verdadeiro) e desliga quando a tela sai.
fn rolagem(ativo: impl Fn() -> bool + Copy + 'static) -> Rolagem {
    let r = Rolagem {
        tocando: RwSignal::new(false),
        nivel: RwSignal::new(velocidade_salva()),
        ancora: RwSignal::new(None),
    };
    let s = Rc::new(RefCell::new(Interno::default()));
    let janela = web_sys::window().expect("janela");

    // Um único laço atende as duas rolagens; frações de pixel acumulam. Intervalo fixo em vez
    // de requestAnimationFrame: segue rolando mesmo com a janela sem foco.
    let sl = s.clone();
    let laco = Closure::<dyn FnMut()>::new(move || {
        if !ativo() {
            return;
        }
        let mut s = sl.borrow_mut();
        let agora = js_sys::Date::now();
        let passou = if s.ultimo > 0.0 {
            ((agora - s.ultimo) / 1000.0).min(0.5)
        } else {
            0.0
        };
        s.ultimo = agora;
        let tocando = r.tocando.get_untracked();
        let mut v = 0.0;
        if tocando {
            v += VELOCIDADES[r.nivel.get_untracked()];
        }
        if let Some((_, ay)) = s.ancora {
            let d = s.ponteiro_y - ay;
            if d.abs() > ZONA_MORTA {
                v += d.signum() * (d.abs() - ZONA_MORTA) * 8.0;
            }
        }
        if v == 0.0 {
            s.sobra = 0.0;
            return;
        }
        s.sobra += v * passou;
        let passo = s.sobra.trunc();
        if passo != 0.0 {
            if let Some(j) = web_sys::window() {
                j.scroll_by_with_x_and_y(0.0, passo);
            }
            s.sobra -= passo;
        }
        if tocando && no_fim() {
            r.tocando.set(false);
        }
    });
    let timer = janela
        .set_interval_with_callback_and_timeout_and_arguments_0(laco.as_ref().unchecked_ref(), 16)
        .unwrap_or(0);

    let parar = {
        let s = s.clone();
        move || {
            let mut s = s.borrow_mut();
            s.ancora = None;
            s.segurando = false;
            r.ancora.set(None);
        }
    };
    let (sd, pd) = (s.clone(), parar.clone());
    let desce = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(move |ev: web_sys::MouseEvent| {
        if !ativo() {
            return;
        }
        if sd.borrow().ancora.is_some() {
            ev.prevent_default();
            pd();
            return;
        }
        if ev.button() != 1 {
            return;
        }
        // Impede colar a área de transferência (Linux) e o comportamento nativo.
        ev.prevent_default();
        let ponto = (ev.client_x() as f64, ev.client_y() as f64);
        let mut s = sd.borrow_mut();
        s.ancora = Some(ponto);
        s.ponteiro_y = ponto.1;
        s.segurando = true;
        s.moveu = false;
        r.ancora.set(Some(ponto));
    });
    let sm = s.clone();
    let move_ = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(move |ev: web_sys::MouseEvent| {
        let mut s = sm.borrow_mut();
        let Some((_, ay)) = s.ancora else {
            return;
        };
        s.ponteiro_y = ev.client_y() as f64;
        if (s.ponteiro_y - ay).abs() > ZONA_MORTA {
            s.moveu = true;
        }
    });
    let (ss, ps) = (s.clone(), parar.clone());
    let sobe = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(move |ev: web_sys::MouseEvent| {
        let moveu = {
            let mut s = ss.borrow_mut();
            if ev.button() != 1 || !s.segurando {
                return;
            }
            s.segurando = false;
            s.moveu
        };
        // Arrastou com o botão pressionado: soltar encerra. Só clicou: segue até o próximo clique.
        if moveu {
            ps();
        }
    });
    let auxiliar = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(|ev: web_sys::MouseEvent| {
        if ev.button() == 1 {
            ev.prevent_default();
        }
    });
    let (st, pt) = (s.clone(), parar);
    let tecla =
        Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(move |ev: web_sys::KeyboardEvent| {
            if !ativo() {
                return;
            }
            if let Some(alvo) = ev
                .target()
                .and_then(|a| a.dyn_into::<web_sys::HtmlElement>().ok())
                && (alvo.is_content_editable()
                    || ["INPUT", "TEXTAREA", "SELECT"].contains(&alvo.tag_name().as_str()))
            {
                return;
            }
            if ev.key() == "Escape" && st.borrow().ancora.is_some() {
                pt();
                return;
            }
            if ev.ctrl_key() || ev.meta_key() || ev.alt_key() {
                return;
            }
            let (k, c) = (ev.key(), ev.code());
            if c == "Space" {
                ev.prevent_default();
                r.tocando.update(|v| *v = !*v);
            } else if k == "+" || k == "=" || c == "NumpadAdd" {
                ev.prevent_default();
                r.mudar(1);
            } else if k == "-" || k == "_" || c == "NumpadSubtract" {
                ev.prevent_default();
                r.mudar(-1);
            }
        });
    let ligar = |nome: &str, f: &js_sys::Function, captura: bool| {
        let _ = janela.add_event_listener_with_callback_and_bool(nome, f, captura);
    };
    ligar("mousedown", desce.as_ref().unchecked_ref(), true);
    ligar("mousemove", move_.as_ref().unchecked_ref(), false);
    ligar("mouseup", sobe.as_ref().unchecked_ref(), false);
    ligar("auxclick", auxiliar.as_ref().unchecked_ref(), false);
    ligar("keydown", tecla.as_ref().unchecked_ref(), false);

    let tudo = StoredValue::new_local(Some((laco, desce, move_, sobe, auxiliar, tecla)));
    on_cleanup(move || {
        let Some(j) = web_sys::window() else {
            return;
        };
        j.clear_interval_with_handle(timer);
        if let Some((laco, desce, move_, sobe, auxiliar, tecla)) =
            tudo.try_update_value(|v| v.take()).flatten()
        {
            let tirar = |nome: &str, f: &js_sys::Function, captura: bool| {
                let _ = j.remove_event_listener_with_callback_and_bool(nome, f, captura);
            };
            tirar("mousedown", desce.as_ref().unchecked_ref(), true);
            tirar("mousemove", move_.as_ref().unchecked_ref(), false);
            tirar("mouseup", sobe.as_ref().unchecked_ref(), false);
            tirar("auxclick", auxiliar.as_ref().unchecked_ref(), false);
            tirar("keydown", tecla.as_ref().unchecked_ref(), false);
            drop(laco);
        }
    });
    r
}

/// Coluna vertical à direita, fora da faixa das páginas. `extra` recebe os botões do leitor
/// (original/tradução e capítulos) acima da rolagem automática.
fn controles(r: Rolagem, extra: impl IntoView + 'static) -> impl IntoView {
    view! {
        {move || r.ancora.get().map(|(x, y)| view! {
            <span aria-hidden="true"
                class="pointer-events-none fixed z-50 flex h-8 w-8 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full border-2 border-white bg-black/60 text-xs text-white shadow"
                style=format!("left:{x}px;top:{y}px")>"↕"</span>
        })}
        <aside class="koma-reader-dock" aria-label=t("Controles de leitura")>
            {extra}
            <div class="koma-scroll-dock" role="group" aria-label=t("Rolagem automática")>
                <button type="button" on:click=move |_| r.mudar(1)
                    aria-label=t("Aumentar velocidade (tecla +)") title=t("Mais rápido (+)")>
                    {icone(i::PLUS, 18, "", false)}
                </button>
                <span class="koma-scroll-level" aria-live="polite">
                    <strong>{move || r.nivel.get() + 1}</strong>
                    <small>{tv("DE {n}", &[("n", &VELOCIDADES.len())])}</small>
                    <span class="sr-only">" "{t("de velocidade")}</span>
                </span>
                <button type="button" on:click=move |_| r.mudar(-1)
                    aria-label=t("Diminuir velocidade (tecla -)") title=t("Mais devagar (-)")>
                    {icone(i::MINUS, 18, "", false)}
                </button>
                <button type="button" class="koma-scroll-play"
                    on:click=move |ev| {
                        r.tocando.update(|v| *v = !*v);
                        soltar(&ev);
                    }
                    aria-pressed=move || r.tocando.get().to_string()
                    aria-label=move || if r.tocando.get() { t("Pausar rolagem (Espaço)") } else { t("Iniciar rolagem (Espaço)") }
                    title=t("Iniciar/pausar (Espaço)")>
                    {move || if r.tocando.get() { icone(i::PAUSE, 18, "", false) } else { icone(i::PLAY, 18, "", false) }}
                </button>
            </div>
            <span class="koma-scroll-hint">
                {move || if r.tocando.get() { t("Rolando") } else { t("Parado") }}" · "{t("Espaço")}
            </span>
        </aside>
    }
}

pub fn leitor_obra(obra: u64, cap: u64) -> impl IntoView {
    let dados = RwSignal::new(None::<Leitura>);
    let aviso = RwSignal::new(String::new());
    let original = RwSignal::new(false);
    let concluido = RwSignal::new(false);
    // "idle", "ask" ou "sending".
    let refazer = RwSignal::new("idle");
    // Editor de balões: clicar num balão, corrigir o texto e desenhar só aquela página.
    let editando = RwSignal::new(false);
    let balao = RwSignal::new(None::<Balao>);
    let salvando = RwSignal::new(false);
    // "Reportar erro": clicar na página com o erro e dizer o tipo; a página entra no gate de qualidade.
    let reportando = RwSignal::new(false);
    let relato = RwSignal::new(None::<Relato>);
    let url = StoredValue::new(format!("/api/local/works/{obra}/chapters/{cap}"));
    let carregado = Memo::new(move |_| dados.with(|d| d.is_some()));
    let rol = rolagem(move || carregado.get_untracked());

    let vida = crate::ui::Vida::nova();
    spawn_local(async move {
        let r = api::obter(&url.get_value()).await;
        if !vida.get() {
            return;
        }
        match r {
            Ok((s, corpo)) if ok(s) => match serde_json::from_value::<Leitura>(corpo) {
                Ok(d) => dados.set(Some(d)),
                Err(_) => aviso.set(t("Não foi possível abrir a leitura.")),
            },
            Ok((_, corpo)) => aviso.set(mensagem(&corpo, "Não foi possível carregar o capítulo.")),
            Err(_) => aviso.set(t("Não foi possível abrir a leitura.")),
        }
    });

    // Barra vermelha de leitura: só transform.
    let barra = NodeRef::<leptos::html::Span>::new();
    let medir = move || {
        let Some(el) = barra.get_untracked() else {
            return;
        };
        let Some(j) = web_sys::window() else {
            return;
        };
        let total = j
            .document()
            .and_then(|d| d.document_element())
            .map(|e| e.scroll_height() as f64)
            .unwrap_or(0.0);
        let max = total
            - j.inner_height()
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
        let y = j.scroll_y().unwrap_or(0.0);
        let razao = if max > 0.0 { (y / max).min(1.0) } else { 0.0 };
        let _ =
            web_sys::HtmlElement::style(&el).set_property("transform", &format!("scaleX({razao})"));
    };
    let ao_rolar = window_event_listener(leptos::ev::scroll, move |_| medir());
    let ao_redimensionar = window_event_listener(leptos::ev::resize, move |_| medir());
    Effect::new(move |_| {
        if carregado.get() {
            medir();
        }
    });
    on_cleanup(move || {
        ao_rolar.remove();
        ao_redimensionar.remove();
    });

    // "Refazer este capítulo": leitura e tradução do zero; volta para a obra, onde o andamento aparece.
    let refazer_capitulo = move || {
        refazer.set("sending");
        spawn_local(async move {
            match api::pedir(
                "PATCH",
                &url.get_value(),
                Some(&json!({ "action": "redo" })),
            )
            .await
            {
                Ok((s, _)) if ok(s) => crate::navegar(&format!("/inicio/obras/{obra}")),
                _ => {
                    refazer.set("idle");
                    aviso.set(t("Não foi possível refazer o capítulo."));
                }
            }
        });
    };

    let salvar_balao = move || {
        let Some(b) = balao.get_untracked() else {
            return;
        };
        if salvando.get_untracked() {
            return;
        }
        salvando.set(true);
        aviso.set(String::new());
        spawn_local(async move {
            let corpo = json!({ "pageId": b.pagina, "balloonId": b.id, "text": b.rascunho });
            let r = api::pedir(
                "PATCH",
                &format!("{}/balloons", url.get_value()),
                Some(&corpo),
            )
            .await;
            match r {
                Ok((s, res)) if ok(s) => {
                    let urls: Vec<(u64, Option<String>)> = res["pages"]
                        .as_array()
                        .map(|ps| {
                            ps.iter()
                                .map(|p| {
                                    (
                                        p["id"].as_u64().unwrap_or(0),
                                        p["translatedUrl"].as_str().map(str::to_string),
                                    )
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    dados.update(|d| {
                        let Some(d) = d else {
                            return;
                        };
                        for p in &mut d.pages {
                            if let Some((_, u)) = urls.iter().find(|(id, _)| *id == p.id) {
                                p.translated_url = u.clone();
                            }
                            if p.id == b.pagina {
                                for it in &mut p.items {
                                    if it.id == b.id {
                                        it.text = b.rascunho.trim().to_string();
                                    }
                                }
                            }
                        }
                    });
                    balao.set(None);
                    let termo = &res["term"];
                    aviso.set(if termo.is_object() {
                        tv(
                            "Balão corrigido. Nos próximos capítulos, \"{before}\" vira \"{after}\".",
                            &[
                                ("before", &termo["before"].as_str().unwrap_or_default()),
                                ("after", &termo["after"].as_str().unwrap_or_default()),
                            ],
                        )
                    } else {
                        t("Balão corrigido e página desenhada de novo.")
                    });
                }
                Ok((_, res)) => aviso.set(mensagem(&res, "Não foi possível salvar o balão.")),
                Err(_) => aviso.set(t("Não foi possível salvar o balão.")),
            }
            salvando.set(false);
        });
    };

    let enviar_relato = move |github: bool| {
        let Some(r) = relato.get_untracked() else {
            return;
        };
        if salvando.get_untracked() {
            return;
        }
        salvando.set(true);
        aviso.set(String::new());
        spawn_local(async move {
            let corpo =
                json!({ "pageId": r.pagina, "kind": r.tipo, "note": r.nota, "github": github });
            match api::pedir("POST", &format!("{}/report", url.get_value()), Some(&corpo)).await {
                Ok((s, res)) if ok(s) => {
                    // Abre no navegador a issue preenchida (só texto); a pessoa revisa e envia com a conta dela.
                    if github
                        && let Some(link) = res["issueUrl"].as_str().filter(|l| !l.is_empty())
                        && let Some(j) = web_sys::window()
                    {
                        let _ = j.open_with_url_and_target_and_features(link, "_blank", "noopener");
                    }
                    relato.set(None);
                    let n = r.indice + 1;
                    aviso.set(if github {
                        tv(
                            "Erro reportado na página {n}. A issue foi aberta no navegador: revise e envie pelo GitHub.",
                            &[("n", &n)],
                        )
                    } else {
                        tv(
                            "Erro reportado na página {n}. Ela passa a ser conferida em toda versão nova.",
                            &[("n", &n)],
                        )
                    });
                }
                _ => aviso.set(t("Não foi possível reportar o erro.")),
            }
            salvando.set(false);
        });
    };

    let concluir = move || {
        spawn_local(async move {
            match api::pedir("POST", &url.get_value(), None).await {
                Ok((s, _)) if ok(s) => concluido.set(true),
                _ => aviso.set(t("Não foi possível salvar a leitura. Tente novamente.")),
            }
        });
    };

    let titulo = move || {
        dados.with(|d| match d {
            Some(d) => {
                let c = &d.chapter;
                let mut s = match c.number.as_deref().filter(|n| !n.is_empty()) {
                    Some(n) => tv("Capítulo {n}", &[("n", &n)]),
                    None => t("Especial"),
                };
                if !c.title.is_empty() {
                    s += &format!(" · {}", c.title);
                }
                s
            }
            None => t("Abrindo leitura…"),
        })
    };
    let nome_obra = move || {
        dados.with(|d| {
            d.as_ref()
                .map(|d| d.work.title.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| t("Capítulos da obra"))
        })
    };

    let pagina = move |p: Pagina, indice: usize| {
        let pid = p.id;
        let (largura, altura) = (p.width, p.height);
        let traduzida = p.translated_url.clone();
        let original_url = p.original_url.clone();
        // A logo or credit with nothing to translate is never painted; do not promise a translation.
        let em_preparo = traduzida.is_none() && p.items.iter().any(|i| !i.text.trim().is_empty());
        let itens: Vec<Item> = p
            .items
            .into_iter()
            .filter(|it| it.caixa.len() == 4 && it.caixa[2] > it.caixa[0])
            .collect();
        let tem_traducao = traduzida.is_some();
        let src = move || {
            if !original.get() && tem_traducao {
                traduzida.clone().unwrap_or_default()
            } else {
                original_url.clone()
            }
        };
        let classe = move || {
            let mut c = String::from("relative");
            if reportando.get() {
                c += " koma-report-target";
            }
            if relato.with(|r| r.as_ref().is_some_and(|r| r.pagina == pid)) {
                c += " is-on";
            }
            c
        };
        let manchas = move || {
            if !editando.get() || original.get() {
                return None;
            }
            Some(
                itens
                    .iter()
                    .map(|it| {
                        let (bid, texto) = (it.id, it.text.clone());
                        let b = &it.caixa;
                        let estilo = format!(
                            "left:{}%;top:{}%;width:{}%;height:{}%",
                            b[0] / largura * 100.0,
                            b[1] / altura * 100.0,
                            (b[2] - b[0]) / largura * 100.0,
                            (b[3] - b[1]) / altura * 100.0
                        );
                        let rotulo = tv(
                            "Editar balão: {text}",
                            &[("text", &if texto.is_empty() { t("sem tradução") } else { texto.clone() })],
                        );
                        view! {
                            <button type="button"
                                class=move || if balao.with(|v| v.as_ref().is_some_and(|v| v.pagina == pid && v.id == bid)) {
                                    "koma-balloon-spot is-on"
                                } else {
                                    "koma-balloon-spot"
                                }
                                style=estilo aria-label=rotulo
                                on:click={
                                    let texto = texto.clone();
                                    move |_| balao.set(Some(Balao { pagina: pid, id: bid, texto: texto.clone(), rascunho: texto.clone() }))
                                }></button>
                        }
                    })
                    .collect_view(),
            )
        };
        view! {
            <div class=classe style=format!("aspect-ratio:{largura}/{altura}")
                on:click=move |_| {
                    if reportando.get_untracked() {
                        let tipo = relato.with_untracked(|r| r.as_ref().map(|r| r.tipo.clone())).unwrap_or_else(|| "english".into());
                        relato.set(Some(Relato { pagina: pid, indice, tipo, nota: String::new() }));
                    }
                }>
                // Dimensões originais mantêm os balões alinhados e evitam saltos na rolagem.
                <img src=src alt=tv("Página {n}", &[("n", &(indice + 1))]) width=largura height=altura
                    loading=if indice < 2 { "eager" } else { "lazy" } class="block h-full w-full" />
                // Página ainda sendo refeita: mostra o original, sem sobreposição provisória.
                {move || (!original.get() && em_preparo).then(|| view! {
                    <span class="absolute right-2 top-2 rounded bg-black/70 px-2 py-1 text-xs text-white">
                        {t("Tradução desta página em preparação")}
                    </span>
                })}
                {manchas}
            </div>
        }
    };

    let extra = move |d: &Leitura| {
        let alvo = sigla(&d.work.target_language);
        let anterior = match d.previous_chapter_id {
            Some(p) => view! {
                <a class="koma-icon-button" href=format!("/inicio/obras/{obra}/ler/{p}")
                    aria-label=t("Capítulo anterior") title=t("Capítulo anterior")>
                    {icone(i::CHEVRON_UP, 20, "", false)}
                </a>
            }
            .into_any(),
            None => view! { <span class="koma-icon-button is-off" aria-hidden="true">{icone(i::CHEVRON_UP, 20, "", false)}</span> }
                .into_any(),
        };
        let seguinte = match d.next_chapter_id {
            Some(p) => view! {
                <a class="koma-icon-button" href=format!("/inicio/obras/{obra}/ler/{p}") on:click=move |_| concluir()
                    aria-label=t("Próximo capítulo") title=t("Próximo capítulo")>
                    {icone(i::CHEVRON_DOWN, 20, "", false)}
                </a>
            }
            .into_any(),
            None => view! { <span class="koma-icon-button is-off" aria-hidden="true">{icone(i::CHEVRON_DOWN, 20, "", false)}</span> }
                .into_any(),
        };
        view! {
            <button type="button" class="koma-icon-button" aria-pressed=move || reportando.get().to_string()
                on:click=move |ev| {
                    reportando.update(|v| *v = !*v);
                    relato.set(None);
                    editando.set(false);
                    balao.set(None);
                    soltar(&ev);
                }
                aria-label=move || if reportando.get() { t("Sair de reportar erro") } else { t("Reportar erro") }
                title=move || if reportando.get() { t("Sair de reportar erro") } else { t("Reportar erro: clique na página com o problema") }>
                {icone(i::FLAG, 20, "", false)}
            </button>
            <button type="button" class="koma-icon-button" aria-pressed=move || editando.get().to_string()
                on:click=move |ev| {
                    editando.update(|v| *v = !*v);
                    reportando.set(false);
                    relato.set(None);
                    balao.set(None);
                    original.set(false);
                    soltar(&ev);
                }
                aria-label=move || if editando.get() { t("Sair do editor de balões") } else { t("Editar balões") }
                title=move || if editando.get() { t("Sair do editor de balões") } else { t("Editar balões") }>
                {icone(i::PENCIL_LINE, 20, "", false)}
            </button>
            <button type="button" class="koma-original-toggle" aria-pressed=move || original.get().to_string()
                on:click=move |ev| {
                    original.update(|v| *v = !*v);
                    soltar(&ev);
                }
                title=move || if original.get() { t("Voltar para a tradução") } else { t("Ver a página original") }>
                {move || if original.get() { t("ORIGINAL") } else { alvo.clone() }}
            </button>
            <nav class="koma-reader-chapters" aria-label=t("Capítulos")>
                {anterior}
                {seguinte}
            </nav>
        }
    };

    // O formulário só se refaz ao trocar de página (o texto digitado fica no lugar).
    let relato_aberto = Memo::new(move |_| relato.with(|r| r.as_ref().map(|r| r.indice)));
    let form_relato = move || {
        let indice = relato_aberto.get()?;
        let tipos = [
            ("english", t("Ficou texto em inglês")),
            ("outside", t("Frase fora do balão")),
            ("too-big", t("Letra grande demais")),
            ("name", t("Nome ou termo errado")),
            ("other", t("Outro")),
        ];
        Some(view! {
            <form class="koma-balloon-editor" aria-label=t("Reportar erro")
                on:submit=move |ev| {
                    ev.prevent_default();
                    enviar_relato(false);
                }>
                <p class="koma-eyebrow">{tv("Erro na página {n}", &[("n", &(indice + 1))])}</p>
                <div class="flex flex-col gap-1" role="radiogroup">
                    {tipos.into_iter().map(|(valor, rotulo)| view! {
                        <label class="koma-switch">
                            <input type="radio" name="report-kind" value=valor
                                prop:checked=move || relato.with(|r| r.as_ref().is_some_and(|r| r.tipo == valor))
                                on:change=move |_| relato.update(|r| if let Some(r) = r { r.tipo = valor.into() }) />
                            {rotulo}
                        </label>
                    }).collect_view()}
                </div>
                <textarea class="koma-input" rows="2" maxlength="500"
                    prop:value=move || relato.with(|r| r.as_ref().map(|r| r.nota.clone()).unwrap_or_default())
                    placeholder=t("O que está errado? (opcional)") aria-label=t("Detalhe do erro")
                    on:input=move |ev| {
                        let v = event_target_value(&ev);
                        relato.update(|r| if let Some(r) = r { r.nota = v })
                    }
                    on:keydown=move |ev| if ev.key() == "Escape" { relato.set(None) }></textarea>
                <p class="koma-note">
                    {t("No GitHub vão só o tipo de erro, o texto lido e a tradução desta página, sem imagem, sem o nome da obra e sem links. Você revisa antes de enviar.")}
                </p>
                <div class="koma-actions">
                    <button class="koma-button" disabled=move || salvando.get()>
                        {move || salvando.get().then(|| icone(i::LOADER, 18, "animate-spin", false))}
                        {t("Reportar")}
                    </button>
                    <button type="button" class="koma-outline-button" disabled=move || salvando.get()
                        on:click=move |_| enviar_relato(true)>{t("Reportar e enviar para o GitHub")}</button>
                    <button type="button" class="koma-outline-button" disabled=move || salvando.get()
                        on:click=move |_| relato.set(None)>{t("Cancelar")}</button>
                </div>
            </form>
        })
    };

    let balao_aberto = Memo::new(move |_| balao.with(|b| b.as_ref().map(|b| (b.pagina, b.id))));
    let form_balao = move || {
        balao_aberto.get()?;
        let campo = NodeRef::<leptos::html::Textarea>::new();
        campo.on_load(|el| {
            let _ = el.focus();
        });
        Some(view! {
            <form class="koma-balloon-editor" aria-label=t("Editar balão")
                on:submit=move |ev| {
                    ev.prevent_default();
                    salvar_balao();
                }>
                <label for="balloon-text" class="koma-eyebrow">{t("Texto do balão")}</label>
                <textarea id="balloon-text" class="koma-input" rows="3" maxlength="600" node_ref=campo
                    prop:value=move || balao.with(|b| b.as_ref().map(|b| b.rascunho.clone()).unwrap_or_default())
                    on:input=move |ev| {
                        let v = event_target_value(&ev);
                        balao.update(|b| if let Some(b) = b { b.rascunho = v })
                    }
                    on:keydown=move |ev| {
                        if ev.key() == "Escape" {
                            balao.set(None);
                        }
                        if ev.key() == "Enter" && (ev.ctrl_key() || ev.meta_key()) {
                            ev.prevent_default();
                            salvar_balao();
                        }
                    }></textarea>
                <p class="koma-note">
                    {t("A página é desenhada de novo com o seu texto, e a correção entra no glossário da obra para os próximos capítulos.")}
                </p>
                <div class="koma-actions">
                    <button class="koma-button"
                        disabled=move || salvando.get() || balao.with(|b| b.as_ref().is_none_or(|b| b.rascunho.trim() == b.texto.trim()))>
                        {move || salvando.get().then(|| icone(i::LOADER, 18, "animate-spin", false))}
                        {t("Salvar balão")}
                    </button>
                    <button type="button" class="koma-outline-button" disabled=move || salvando.get()
                        on:click=move |_| balao.set(None)>{t("Cancelar")}</button>
                </div>
            </form>
        })
    };

    let rodape = move |d: &Leitura| {
        let fim = match d.next_chapter_id {
            Some(p) => view! {
                <a class="koma-button" href=format!("/inicio/obras/{obra}/ler/{p}") on:click=move |_| concluir()>
                    {t("Próximo capítulo")}
                </a>
            }
            .into_any(),
            None => view! { <a class="koma-button" href=format!("/inicio/obras/{obra}")>{t("Voltar aos capítulos")}</a> }
                .into_any(),
        };
        view! {
            <footer class="koma-reader-footer">
                <button class="koma-outline-button" disabled=move || concluido.get() on:click=move |_| concluir()>
                    {move || if concluido.get() { t("Leitura concluída") } else { t("Marcar como lido") }}
                </button>
                {move || if refazer.get() == "ask" {
                    view! {
                        <span class="koma-actions" role="group" aria-label=t("Refazer este capítulo")>
                            <span class="koma-note">{t("Ler e traduzir de novo, do zero?")}</span>
                            <button class="koma-outline-button" on:click=move |_| refazer_capitulo()>{t("Refazer")}</button>
                            <button class="koma-outline-button" on:click=move |_| refazer.set("idle")>{t("Cancelar")}</button>
                        </span>
                    }.into_any()
                } else {
                    view! {
                        <button class="koma-outline-button" disabled=move || refazer.get() == "sending"
                            on:click=move |_| refazer.set("ask")>{t("Refazer este capítulo")}</button>
                    }.into_any()
                }}
                {fim}
            </footer>
        }
    };

    // A chegada do capítulo (ou um balão salvo) refaz as páginas.
    let corpo = move || {
        let d = dados.get()?;
        let notas: Vec<(usize, String)> = d
            .pages
            .iter()
            .enumerate()
            .filter_map(|(n, p)| p.note.clone().filter(|s| !s.is_empty()).map(|s| (n, s)))
            .collect();
        let avisos = (!notas.is_empty()).then(|| {
            let qtd = notas.len();
            view! {
                <details class="koma-reader-note">
                    <summary>{tv("{n} página(s) com avisos. Trechos sem tradução permanecem no original.", &[("n", &qtd)])}</summary>
                    <ul class="mt-2 space-y-2">
                        {notas.into_iter().map(|(n, nota)| view! {
                            <li>{tv("Página {n}: {note}", &[("n", &(n + 1)), ("note", &nota)])}</li>
                        }).collect_view()}
                    </ul>
                </details>
            }
        });
        let extra = extra(&d);
        let rodape = rodape(&d);
        let paginas = d
            .pages
            .into_iter()
            .enumerate()
            .map(|(n, p)| pagina(p, n))
            .collect_view();
        Some(view! {
            {avisos}
            <div class="koma-reader-pages">{paginas}</div>
            {controles(rol, extra)}
            {form_relato}
            {form_balao}
            {rodape}
        })
    };

    view! {
        <div data-work-reader=move || if carregado.get() { "ready" } else { "loading" }>
            <header class="koma-reader-bar">
                <a class="koma-text-link" href=format!("/inicio/obras/{obra}")>"← "{nome_obra}</a>
                <h1>{titulo}</h1>
            </header>
            <div class="koma-reader-progress" aria-hidden="true">
                <span node_ref=barra></span>
            </div>
            <div class="koma-reader-body">
                {move || aviso.with(|a| !a.is_empty()).then(|| view! {
                    <p role="status" class="koma-reader-note">{move || aviso.get()}</p>
                })}
                {move || (!carregado.get() && aviso.with(|a| a.is_empty())).then(esqueleto_leitor)}
                {corpo}
            </div>
        </div>
    }
}
