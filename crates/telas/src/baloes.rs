//! Os balões com que se mexe: escolher, arrastar, redimensionar, o editor rápido (2x no balão),
//! a seleção de área que vira balão novo (OCR + tradução), a tradução automática dos balões
//! que chegam sem texto traduzido e a cor de fundo tirada da página.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use leptos::html::Div;
use leptos::prelude::*;
use serde_json::{Value, json};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::PointerEvent;

use crate::api::{enviar_arquivo, esperar, obter, pedir};
use crate::estilo::*;
use crate::leitor::{Estado, referencia, sem_acesso};
use crate::modelo::*;

const TOQUE_DUPLO_MS: f64 = 700.0;
const TOQUE_DUPLO_PX: f64 = 48.0;
const SELECAO_MIN_PX: f64 = 12.0;
const ALCA_MIN_PX: f64 = 18.0;
const OCR_INTERVALO_MS: i32 = 900;
const OCR_LIMITE_MS: f64 = 45_000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lado {
    Cima,
    Baixo,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Alinhar {
    Inicio,
    Centro,
    Fim,
}

/// O editor rápido aberto: o balão e onde ele fica (em % da página).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Editor {
    pub img: u64,
    pub id: i64,
    pub esq: f64,
    pub topo: f64,
    pub lado: Lado,
    pub alinhar: Alinhar,
}

type Chave = (u64, i64);

#[derive(Clone, Copy)]
pub struct Interacao {
    pub selecionado: RwSignal<Option<Chave>>,
    pub editor: RwSignal<Option<Editor>>,
    pub arrastar: RwSignal<Option<Chave>>,
    pub selecao: RwSignal<bool>,
    pub rascunho: RwSignal<Option<(u64, [f64; 4])>>,
    pub entrada: RwSignal<String>,
    pub saida: RwSignal<String>,
    pub traducoes: RwSignal<HashMap<Chave, String>>,
    pub traduzindo: RwSignal<HashSet<u64>>,
    pub criando: RwSignal<HashSet<u64>>,
    pub fila: RwSignal<Vec<u64>>,
    ocupado: StoredValue<bool>,
    pub cores: RwSignal<HashMap<Chave, Cor>>,
    cores_buscando: StoredValue<HashSet<u64>>,
    ultimo_toque: StoredValue<Option<(Chave, f64, f64, f64)>>,
}

impl Interacao {
    pub fn nova() -> Self {
        Self {
            selecionado: RwSignal::new(None),
            editor: RwSignal::new(None),
            arrastar: RwSignal::new(None),
            selecao: RwSignal::new(false),
            rascunho: RwSignal::new(None),
            entrada: RwSignal::new("auto".into()),
            saida: RwSignal::new("pt-BR".into()),
            traducoes: RwSignal::new(HashMap::new()),
            traduzindo: RwSignal::new(HashSet::new()),
            criando: RwSignal::new(HashSet::new()),
            fila: RwSignal::new(Vec::new()),
            ocupado: StoredValue::new(false),
            cores: RwSignal::new(HashMap::new()),
            cores_buscando: StoredValue::new(HashSet::new()),
            ultimo_toque: StoredValue::new(None),
        }
    }

    pub fn limpar(&self) {
        self.selecionado.set(None);
        self.editor.set(None);
        self.arrastar.set(None);
    }

    fn selecionar(&self, chave: Chave) {
        self.selecionado.set(Some(chave));
        self.editor.set(None);
        self.arrastar.set(None);
    }

    /// Ao abrir ou fechar a leitura: sem seleção de área, sem rascunho, sem balão escolhido.
    pub fn reiniciar(&self) {
        self.selecao.set(false);
        self.rascunho.set(None);
        self.limpar();
    }

    pub fn descartar_rascunho(&self) {
        self.rascunho.set(None);
        self.selecao.set(false);
    }

    /// A página está traduzindo balões ou criando um pela área escolhida.
    pub fn carregando(&self, img: u64) -> bool {
        self.traduzindo.with(|t| t.contains(&img))
            || self.criando.with(|c| c.contains(&img))
            || self.fila.with(|f| f.contains(&img))
    }

    fn abrir_editor(&self, chave: Chave, esq: f64, topo: f64) {
        let (esq, topo) = (limitar(esq, 0.0, 100.0), limitar(topo, 0.0, 100.0));
        let lado = if topo < 22.0 { Lado::Baixo } else { Lado::Cima };
        let alinhar = if esq < 24.0 {
            Alinhar::Inicio
        } else if esq > 76.0 {
            Alinhar::Fim
        } else {
            Alinhar::Centro
        };
        self.selecionado.set(Some(chave));
        self.arrastar.set(None);
        self.editor.set(Some(Editor {
            img: chave.0,
            id: chave.1,
            esq,
            topo,
            lado,
            alinhar,
        }));
    }
}

/// Os balões da página com a tradução feita aqui (na memória) nos que vieram sem ela.
pub fn itens(e: Estado, img: &Imagem) -> Vec<Balao> {
    let mut lista = e.baloes.with(|b| baloes(img, b));
    e.ia.traducoes.with(|t| {
        for b in lista.iter_mut().filter(|b| b.traduzido.trim().is_empty()) {
            if let Some(x) = t.get(&(img.id, b.id)) {
                b.traduzido.clone_from(x);
            }
        }
    });
    lista
}

fn elemento(ev: &web_sys::Event) -> Option<web_sys::Element> {
    ev.target()?.dyn_into().ok()
}

fn dentro(el: &web_sys::Element, seletor: &str) -> bool {
    el.closest(seletor).ok().flatten().is_some()
}

fn retangulo(no: NodeRef<Div>) -> Option<web_sys::DomRect> {
    let r = no.get_untracked()?.get_bounding_client_rect();
    (r.width() > 0.0 && r.height() > 0.0).then_some(r)
}

fn capturar(ev: &PointerEvent) {
    if let Some(el) = ev
        .current_target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    {
        let _ = el.set_pointer_capture(ev.pointer_id());
    }
}

// ---------------------------------------------------------------------------------------------
// Arrastos: segue o ponteiro pela janela inteira até soltar, como o leitor antigo.

type Ouvinte = Closure<dyn FnMut(PointerEvent)>;

thread_local! {
    static SEGUIR: RefCell<Option<(Ouvinte, Ouvinte)>> = const { RefCell::new(None) };
}

fn desligar_seguir() {
    let Some(w) = web_sys::window() else { return };
    SEGUIR.with(|s| {
        if let Some((mover, fim)) = s.borrow().as_ref() {
            let _ = w
                .remove_event_listener_with_callback("pointermove", mover.as_ref().unchecked_ref());
            let _ =
                w.remove_event_listener_with_callback("pointerup", fim.as_ref().unchecked_ref());
            let _ = w
                .remove_event_listener_with_callback("pointercancel", fim.as_ref().unchecked_ref());
        }
    });
}

/// `mover` a cada passo; `soltar(cancelado)` uma vez no fim. As funções velhas só são soltas no
/// próximo arrasto (nunca de dentro delas mesmas).
fn seguir(
    mover: impl FnMut(PointerEvent) + 'static,
    soltar: impl FnOnce(&PointerEvent, bool) + 'static,
) {
    desligar_seguir();
    let Some(w) = web_sys::window() else { return };
    let mut soltar = Some(soltar);
    let mover: Ouvinte = Closure::new(mover);
    let fim: Ouvinte = Closure::new(move |ev: PointerEvent| {
        desligar_seguir();
        if let Some(f) = soltar.take() {
            f(&ev, ev.type_() == "pointercancel");
        }
    });
    let _ = w.add_event_listener_with_callback("pointermove", mover.as_ref().unchecked_ref());
    let _ = w.add_event_listener_with_callback("pointerup", fim.as_ref().unchecked_ref());
    let _ = w.add_event_listener_with_callback("pointercancel", fim.as_ref().unchecked_ref());
    SEGUIR.with(|s| *s.borrow_mut() = Some((mover, fim)));
}

/// O ponteiro em pixels da referência, dentro da página, e o tamanho mínimo das alças.
fn no_papel(
    r: &web_sys::DomRect,
    (rw, rh): (f64, f64),
    ev: &PointerEvent,
) -> ((f64, f64), (f64, f64)) {
    let px = limitar(f64::from(ev.client_x()) - r.left(), 0.0, r.width());
    let py = limitar(f64::from(ev.client_y()) - r.top(), 0.0, r.height());
    (
        (px / r.width() * rw, py / r.height() * rh),
        (
            (ALCA_MIN_PX / r.width() * rw).max(1.0),
            (ALCA_MIN_PX / r.height() * rh).max(1.0),
        ),
    )
}

/// O ponteiro em pixels da camada, preso dentro dela (`reserva` se a camada sumiu).
fn ponto_na_camada(
    raiz: NodeRef<Div>,
    reserva: &web_sys::DomRect,
    ev: &PointerEvent,
) -> (web_sys::DomRect, f64, f64) {
    let r = retangulo(raiz).unwrap_or_else(|| reserva.clone());
    let x = limitar(f64::from(ev.client_x()) - r.left(), 0.0, r.width());
    let y = limitar(f64::from(ev.client_y()) - r.top(), 0.0, r.height());
    (r, x, y)
}

const ALCA: &str = "absolute h-8 w-8 -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-primary bg-background shadow-md touch-none cursor-nwse-resize";

// ---------------------------------------------------------------------------------------------
// A camada de balões sobre a página.

/// Os balões de uma página. `zoom` é a escala que o leitor aplica; `interativo` é falso na
/// grade de miniaturas, onde os balões só aparecem.
pub fn sobreposicao(
    e: Estado,
    img: Imagem,
    zoom: impl Fn() -> f64 + Copy + Send + Sync + 'static,
    interativo: bool,
) -> impl IntoView {
    let id = img.id;
    let img = StoredValue::new(img);
    let ia = e.ia;
    let lista = Memo::new(move |_| img.with_value(|i| itens(e, i)));
    let tamanho = Memo::new(move |_| img.with_value(|i| referencia(e, i)));
    let selecionando =
        Memo::new(move |_| interativo && ia.selecao.get() && ia.rascunho.with(Option::is_none));
    let previa = Memo::new(move |_| {
        if !interativo {
            return None;
        }
        let (rw, rh) = tamanho.get();
        let [a, b, c, d] = ia.rascunho.get().filter(|r| r.0 == id)?.1;
        let [x1, y1, x2, y2] = [a.min(c), b.min(d), a.max(c), b.max(d)];
        let caixa = [
            limitar(x1, 0.0, rw),
            limitar(y1, 0.0, rh),
            limitar(x2, 0.0, rw),
            limitar(y2, 0.0, rh),
        ];
        (caixa[2] > caixa[0] && caixa[3] > caixa[1]).then_some(caixa)
    });
    let mostrar = Memo::new(move |_| {
        let (w, h) = tamanho.get();
        w > 0.0
            && h > 0.0
            && (!lista.with(Vec::is_empty) || selecionando.get() || previa.get().is_some())
    });
    let fonte = Memo::new(move |_| css_fonte(&e.baloes.with(|b| b.ajustes.fonte.clone())));
    let raiz = NodeRef::<Div>::new();
    // O retângulo sendo puxado, em pixels da camada: (início x, y, atual x, y).
    let vivo = RwSignal::new(None::<(f64, f64, f64, f64)>);

    let ao_tocar_raiz = move |ev: PointerEvent| {
        if !interativo || ev.target() != ev.current_target() {
            return;
        }
        if !selecionando.get_untracked() {
            ia.limpar();
            return;
        }
        ev.prevent_default();
        ev.stop_propagation();
        capturar(&ev);
        let Some(r0) = retangulo(raiz) else { return };
        let inicio = (
            limitar(f64::from(ev.client_x()) - r0.left(), 0.0, r0.width()),
            limitar(f64::from(ev.client_y()) - r0.top(), 0.0, r0.height()),
        );
        vivo.set(Some((inicio.0, inicio.1, inicio.0, inicio.1)));
        let r1 = r0.clone();
        seguir(
            move |m| {
                let (_, x, y) = ponto_na_camada(raiz, &r0, &m);
                vivo.set(Some((inicio.0, inicio.1, x, y)));
            },
            move |fim, cancelado| {
                vivo.set(None);
                if cancelado {
                    return;
                }
                let (r, x, y) = ponto_na_camada(raiz, &r1, fim);
                let (esq, topo) = (inicio.0.min(x), inicio.1.min(y));
                let (larg, alt) = ((x - inicio.0).abs(), (y - inicio.1).abs());
                if larg < SELECAO_MIN_PX || alt < SELECAO_MIN_PX {
                    return;
                }
                let (rw, rh) = tamanho.get_untracked();
                let caixa = [
                    limitar(esq / r.width() * rw, 0.0, rw),
                    limitar(topo / r.height() * rh, 0.0, rh),
                    limitar((esq + larg) / r.width() * rw, 0.0, rw),
                    limitar((topo + alt) / r.height() * rh, 0.0, rh),
                ];
                if caixa[2] <= caixa[0] || caixa[3] <= caixa[1] {
                    return;
                }
                rascunho_pronto(e, id, caixa.map(f64::round));
            },
        );
    };

    let alca_rascunho = move |canto_inicio: bool| {
        move |ev: PointerEvent| {
            let Some(caixa) = previa.get_untracked() else {
                return;
            };
            ev.prevent_default();
            ev.stop_propagation();
            capturar(&ev);
            seguir(
                move |m| {
                    let Some(r) = retangulo(raiz) else { return };
                    let t = tamanho.get_untracked();
                    let (p, minimo) = no_papel(&r, t, &m);
                    let n = ajustar_rascunho(caixa, t, canto_inicio, p, minimo);
                    if n[2] > n[0] && n[3] > n[1] {
                        ia.rascunho.set(Some((id, n)));
                    }
                },
                |_, _| {},
            );
        }
    };

    move || {
        mostrar.get().then(|| {
            view! {
                <div node_ref=raiz data-ocr-overlay-interactive="true"
                    class=move || format!("absolute inset-0 z-10 {}", if !interativo {
                        "pointer-events-none"
                    } else if selecionando.get() {
                        "pointer-events-auto cursor-crosshair touch-none"
                    } else {
                        "pointer-events-auto"
                    })
                    style="container-type: inline-size"
                    on:pointerdown=ao_tocar_raiz>
                    {move || selecionando.get().then(|| view! { <div class="pointer-events-none absolute inset-0 z-[5] bg-black/35"></div> })}
                    {move || previa.get().map(|[x1, y1, x2, y2]| {
                        let (rw, rh) = tamanho.get_untracked();
                        let pct = |v: f64, t: f64| limitar(v / t * 100.0, 0.0, 100.0);
                        view! {
                            <div class="pointer-events-none absolute z-[38] rounded-[4px] border border-primary bg-primary/20 ring-1 ring-primary/60"
                                style=format!("left: {}%; top: {}%; width: {}%; height: {}%", pct(x1, rw), pct(y1, rh), pct(x2 - x1, rw), pct(y2 - y1, rh))></div>
                            <div class=format!("{ALCA} z-[39]") role="button" aria-label="Redimensionar canto superior esquerdo"
                                style=format!("left: {}%; top: {}%", pct(x1, rw), pct(y1, rh))
                                on:pointerdown=alca_rascunho(true)></div>
                            <div class=format!("{ALCA} z-[39]") role="button" aria-label="Redimensionar canto inferior direito"
                                style=format!("left: {}%; top: {}%", pct(x2, rw), pct(y2, rh))
                                on:pointerdown=alca_rascunho(false)></div>
                        }
                    })}
                    {move || vivo.get().map(|(a, b, c, d)| view! {
                        <div class="pointer-events-none absolute z-40 rounded-[4px] border border-primary/80 bg-primary/20"
                            style=format!("left: {}px; top: {}px; width: {}px; height: {}px", a.min(c), b.min(d), (c - a).abs(), (d - b).abs())></div>
                    })}
                    <For each=move || lista.with(|l| l.iter().map(|b| b.id).collect::<Vec<_>>()) key=|b| *b let:bid>
                        {item(e, id, bid, lista, tamanho, zoom, interativo, raiz, selecionando, previa, fonte)}
                    </For>
                </div>
            }
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn item(
    e: Estado,
    img: u64,
    bid: i64,
    lista: Memo<Vec<Balao>>,
    tamanho: Memo<(f64, f64)>,
    zoom: impl Fn() -> f64 + Copy + Send + Sync + 'static,
    interativo: bool,
    raiz: NodeRef<Div>,
    selecionando: Memo<bool>,
    previa: Memo<Option<[f64; 4]>>,
    fonte: Memo<&'static str>,
) -> impl IntoView {
    let ia = e.ia;
    let chave = (img, bid);
    let desenho = Memo::new(move |_| {
        let b = lista.with(|l| l.iter().find(|x| x.id == bid).cloned())?;
        let cor = ia.cores.with(|c| c.get(&chave).copied());
        let (texto, z, carregando) = (e.texto.get(), zoom(), ia.carregando(img));
        e.baloes.with(|s| {
            desenhar(
                &b,
                tamanho.get(),
                &s.ajustes,
                &AjusteBalao::de(s, img, bid),
                texto,
                z,
                cor.as_ref(),
                carregando,
            )
        })
    });
    let escolhido = Memo::new(move |_| interativo && ia.selecionado.get() == Some(chave));
    let solto = Memo::new(move |_| interativo && ia.arrastar.get() == Some(chave));
    let alcas =
        Memo::new(move |_| escolhido.get() && !selecionando.get() && previa.with(Option::is_none));

    let ao_tocar = move |ev: PointerEvent| {
        if !interativo || selecionando.get_untracked() {
            return;
        }
        let (agora, x, y) = (
            js_sys::Date::now(),
            f64::from(ev.client_x()),
            f64::from(ev.client_y()),
        );
        let duplo = ia.ultimo_toque.get_value().is_some_and(|(c, t, px, py)| {
            c == chave
                && agora - t <= TOQUE_DUPLO_MS
                && (x - px).abs() <= TOQUE_DUPLO_PX
                && (y - py).abs() <= TOQUE_DUPLO_PX
        });
        if duplo {
            ia.ultimo_toque.set_value(None);
            ev.prevent_default();
            ev.stop_propagation();
            if let Some(d) = desenho.get_untracked() {
                ia.abrir_editor(chave, d.esquerda + d.largura / 2.0, d.topo);
            }
            return;
        }
        ia.ultimo_toque.set_value(Some((chave, agora, x, y)));
        if ia.arrastar.get_untracked() != Some(chave) {
            return;
        }
        ev.prevent_default();
        ev.stop_propagation();
        capturar(&ev);
        ia.selecionar(chave);
        let Some(r) = retangulo(raiz) else { return };
        let (rw, rh) = tamanho.get_untracked();
        let inicio = e.baloes.with_untracked(|s| AjusteBalao::de(s, img, bid));
        seguir(
            move |m| {
                m.prevent_default();
                let dx = inicio.dx + (f64::from(m.client_x()) - x) * rw / r.width();
                let dy = inicio.dy + (f64::from(m.client_y()) - y) * rh / r.height();
                e.baloes
                    .update(|s| s.ajustar(img, bid, &[("dx", json!(dx)), ("dy", json!(dy))]));
            },
            |_, _| {},
        );
    };

    let alca = move |canto_inicio: bool| {
        move |ev: PointerEvent| {
            let Some(d) = desenho.get_untracked() else {
                return;
            };
            ev.prevent_default();
            ev.stop_propagation();
            capturar(&ev);
            let ajuste = e.baloes.with_untracked(|s| AjusteBalao::de(s, img, bid));
            seguir(
                move |m| {
                    let Some(r) = retangulo(raiz) else { return };
                    let t = tamanho.get_untracked();
                    let (p, minimo) = no_papel(&r, t, &m);
                    let (dx, dy, ew, eh) = redimensionar(&d, &ajuste, t, canto_inicio, p, minimo);
                    e.baloes.update(|s| {
                        s.ajustar(
                            img,
                            bid,
                            &[
                                ("dx", json!(dx)),
                                ("dy", json!(dy)),
                                ("widthScale", json!(ew)),
                                ("heightScale", json!(eh)),
                            ],
                        );
                    });
                },
                |_, _| {},
            );
        }
    };

    let marca = format!("{img}:{bid}");
    let marca2 = marca.clone();
    view! {
        <div data-ocr-overlay-interactive="true" data-ocr-overlay-item-key=marca.clone()
            class=move || {
                let forma = if desenho.with(|d| d.as_ref().is_some_and(|d| d.oval)) { "rounded-[999px]" } else { "rounded-[4px]" };
                let ponteiro = if !interativo || selecionando.get() || previa.with(Option::is_some) {
                    "pointer-events-none"
                } else if solto.get() {
                    "cursor-grab active:cursor-grabbing pointer-events-auto touch-none"
                } else {
                    "cursor-pointer pointer-events-auto"
                };
                let anel = if escolhido.get() { " ring-2 ring-primary/60" } else { "" };
                format!("absolute z-20 flex items-center justify-center overflow-hidden px-1 text-center font-semibold select-none {forma} {ponteiro}{anel}")
            }
            style=move || desenho.with(|d| match d {
                Some(d) => format!(
                    "left: {}%; top: {}%; width: {}%; height: {}%; background-color: {}; border-color: transparent; border-width: 0px; filter: none; backdrop-filter: none",
                    d.esquerda, d.topo, d.largura, d.altura, d.fundo
                ),
                None => "display: none".into(),
            })
            on:pointerdown=ao_tocar>
            <span class="w-full overflow-hidden whitespace-pre-wrap break-words"
                style=move || desenho.with(|d| d.as_ref().map(|d| format!(
                    "font-size: {}cqw; line-height: 1.12; color: {}; font-family: {}; text-shadow: none; filter: none; -webkit-text-stroke: 0 transparent",
                    d.letra * 100.0, d.cor_letra, fonte.get()
                )).unwrap_or_default())>
                {move || desenho.with(|d| d.as_ref().map(|d| d.texto.clone()).unwrap_or_default())}
            </span>
        </div>
        {move || alcas.get().then(|| {
            let ponto = move |fim: bool| desenho.with(|d| d.as_ref().map(|d| if fim {
                format!("left: {}%; top: {}%", limitar(d.esquerda + d.largura, 0.0, 100.0), limitar(d.topo + d.altura, 0.0, 100.0))
            } else {
                format!("left: {}%; top: {}%", d.esquerda, d.topo)
            }).unwrap_or_else(|| "display: none".into()));
            view! {
                <div data-ocr-overlay-interactive="true" data-ocr-overlay-item-key=marca2.clone() class=format!("{ALCA} z-[41]")
                    role="button" aria-label="Redimensionar balão pelo canto superior esquerdo"
                    style=move || ponto(false) on:pointerdown=alca(true)></div>
                <div data-ocr-overlay-interactive="true" data-ocr-overlay-item-key=marca2.clone() class=format!("{ALCA} z-[41]")
                    role="button" aria-label="Redimensionar balão pelo canto inferior direito"
                    style=move || ponto(true) on:pointerdown=alca(false)></div>
            }
        })}
    }
}

fn rascunho_pronto(e: Estado, img: u64, caixa: [f64; 4]) {
    let linguas = e.imagens.with_untracked(|v| {
        let i = v.iter().find(|i| i.id == img)?;
        e.secao
            .with_untracked(|s| s.as_ref().map(|s| linguas_da_pagina(s, i)))
    });
    let (entrada, saida) = linguas.unwrap_or_else(|| ("auto".into(), "pt-BR".into()));
    e.ia.entrada.set(entrada);
    e.ia.saida.set(saida);
    e.ia.limpar();
    e.ia.rascunho.set(Some((img, caixa)));
}

// ---------------------------------------------------------------------------------------------
// Tradução automática dos balões que chegam sem texto traduzido, uma página por vez.

pub fn pode_traduzir(e: Estado, img: &Imagem) -> bool {
    if traduzida(img) || e.ia.traduzindo.with_untracked(|t| t.contains(&img.id)) {
        return false;
    }
    let lista = untrack(|| itens(e, img));
    !lista.is_empty() && lista.iter().any(|b| b.traduzido.trim().is_empty())
}

/// Põe a página na fila de tradução (se ainda não está) e anda a fila.
pub fn pedir_traducao(e: Estado, img: u64) {
    if !e.ia.fila.with_untracked(|f| f.contains(&img)) {
        e.ia.fila.update(|f| f.push(img));
    }
    if !e.ia.ocupado.get_value() {
        e.ia.ocupado.set_value(true);
        leptos::task::spawn_local(async move {
            loop {
                let proxima =
                    e.ia.fila
                        .try_update(|f| (!f.is_empty()).then(|| f.remove(0)))
                        .flatten();
                let Some(id) = proxima else { break };
                let img = e
                    .imagens
                    .with_untracked(|v| v.iter().find(|i| i.id == id).cloned());
                if let Some(img) = img.filter(|i| pode_traduzir(e, i)) {
                    traduzir(e, img).await;
                }
            }
            e.ia.ocupado.set_value(false);
        });
    }
}

fn ou(a: &str, b: &str, padrao: &str) -> String {
    [a.trim(), b.trim()]
        .into_iter()
        .find(|x| !x.is_empty())
        .unwrap_or(padrao)
        .to_string()
}

async fn traduzir(e: Estado, img: Imagem) {
    let pendentes: Vec<Balao> = untrack(|| itens(e, &img))
        .into_iter()
        .filter(|b| b.traduzido.trim().is_empty())
        .collect();
    if pendentes.is_empty() {
        return;
    }
    let (entrada, saida, provedor) = e.secao.with_untracked(|s| {
        let s = s.clone().unwrap_or_default();
        (
            ou(&img.source_lang, &s.source_lang, "auto"),
            ou(&img.target_lang, &s.target_lang, "pt-BR"),
            tradutor(&s),
        )
    });
    e.ia.traduzindo.update(|t| {
        t.insert(img.id);
    });
    let corpo = json!({
        "source_lang": entrada,
        "target_lang": saida,
        "provider_lang": provedor,
        "texts": pendentes.iter().map(|b| b.original.clone()).collect::<Vec<_>>(),
    });
    let traducoes: Vec<String> =
        match pedir("POST", "/api/translate/text-batch", Some(&corpo)).await {
            Ok((s, v)) if (200..300).contains(&s) => {
                let lista = v
                    .get("translations")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                pendentes
                    .iter()
                    .enumerate()
                    .map(|(k, b)| {
                        let t = lista.get(k).and_then(Value::as_str).unwrap_or("").trim();
                        if t.is_empty() {
                            b.original.clone()
                        } else {
                            t.to_string()
                        }
                    })
                    .collect()
            }
            Ok((401, _)) => {
                sem_acesso();
                pendentes.iter().map(|b| b.original.clone()).collect()
            }
            _ => pendentes.iter().map(|b| b.original.clone()).collect(),
        };
    let chave = img.id.to_string();
    e.ia.traducoes.update(|m| {
        for (b, t) in pendentes.iter().zip(&traducoes) {
            m.insert((img.id, b.id), t.clone());
        }
    });
    // Os balões feitos à mão guardam a tradução no estado salvo.
    e.baloes.update(|s| {
        let manuais: Vec<Value> = s
            .manuais
            .get(&chave)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for (b, t) in pendentes.iter().zip(&traducoes) {
            if let Some(mut v) = manuais
                .iter()
                .find(|x| x.get("id").and_then(Value::as_i64) == Some(b.id))
                .cloned()
            {
                v["translated_text"] = json!(t);
                s.por_manual(img.id, v);
            }
        }
    });
    e.ia.traduzindo.update(|t| {
        t.remove(&img.id);
    });
}

// ---------------------------------------------------------------------------------------------
// Cor de fundo dos balões, tirada da própria página.

async fn carregar_imagem(endereco: &str) -> Option<web_sys::HtmlImageElement> {
    let el = web_sys::HtmlImageElement::new().ok()?;
    el.set_src(endereco);
    JsFuture::from(el.decode()).await.ok()?;
    Some(el)
}

fn tela(
    w: u32,
    h: u32,
) -> Option<(
    web_sys::HtmlCanvasElement,
    web_sys::CanvasRenderingContext2d,
)> {
    let c: web_sys::HtmlCanvasElement = web_sys::window()?
        .document()?
        .create_element("canvas")
        .ok()?
        .dyn_into()
        .ok()?;
    c.set_width(w.max(1));
    c.set_height(h.max(1));
    let ctx = c.get_context("2d").ok()??.dyn_into().ok()?;
    Some((c, ctx))
}

/// Tira a cor de fundo dos balões da página que ainda não têm uma.
pub fn amostrar_cores(e: Estado, img: &Imagem, endereco: String) {
    let ia = e.ia;
    let lista = untrack(|| itens(e, img));
    let t = untrack(|| referencia(e, img));
    if lista.is_empty()
        || t.0 <= 0.0
        || t.1 <= 0.0
        || ia.cores_buscando.with_value(|c| c.contains(&img.id))
    {
        return;
    }
    let faltam: Vec<Balao> = ia.cores.with_untracked(|c| {
        lista
            .into_iter()
            .filter(|b| !c.contains_key(&(img.id, b.id)))
            .collect()
    });
    if faltam.is_empty() {
        return;
    }
    let id = img.id;
    ia.cores_buscando.update_value(|c| {
        c.insert(id);
    });
    leptos::task::spawn_local(async move {
        let mut novas = Vec::new();
        if let Some(el) = carregar_imagem(&endereco).await {
            let (nw, nh) = (el.natural_width(), el.natural_height());
            if let Some((_, ctx)) = tela(nw, nh).filter(|_| nw > 0 && nh > 0) {
                let _ = ctx.draw_image_with_html_image_element(&el, 0.0, 0.0);
                let (sx, sy) = (f64::from(nw) / t.0, f64::from(nh) / t.1);
                let estado = e.baloes.get_untracked();
                for b in &faltam {
                    let ajuste = AjusteBalao::de(&estado, id, b.id);
                    let Some([x, y, w, h]) = caixa_amostra(b, t, &estado.ajustes, &ajuste) else {
                        continue;
                    };
                    let (px, py) = ((x * sx).floor(), (y * sy).floor());
                    let (pw, ph) = ((w * sx).floor().max(1.0), (h * sy).floor().max(1.0));
                    if let Ok(dados) = ctx.get_image_data(px, py, pw, ph) {
                        let [r, g, bl] = cor_dominante(&dados.data(), pw as usize, ph as usize);
                        novas.push(((id, b.id), Cor::de(r, g, bl)));
                    }
                }
            }
        }
        if !novas.is_empty() {
            ia.cores.update(|c| c.extend(novas));
        }
        ia.cores_buscando.update_value(|c| {
            c.remove(&id);
        });
    });
}

/// As cores de todas as páginas com balões prontos, pela imagem original.
pub fn efeito_cores(e: Estado) {
    Effect::new(move |_| {
        if !e.baloes_prontos.get() {
            return;
        }
        e.tamanhos.track();
        e.baloes.track();
        for img in e
            .imagens
            .get()
            .iter()
            .filter(|i| !traduzida(i) && ocr_pronto(i))
        {
            amostrar_cores(
                e,
                img,
                format!("/api/sections/{}/images/{}/original/view", e.id, img.id),
            );
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Balão novo pela área escolhida: recorta, manda para o OCR, espera e traduz.

async fn recortar(
    endereco: &str,
    (rw, rh): (f64, f64),
    caixa: [f64; 4],
) -> Result<web_sys::Blob, String> {
    let el = carregar_imagem(endereco)
        .await
        .ok_or("Falha ao carregar imagem para OCR.")?;
    let [x1, y1, x2, y2] = caixa;
    let (x1, x2) = (limitar(x1.min(x2), 0.0, rw), limitar(x1.max(x2), 0.0, rw));
    let (y1, y2) = (limitar(y1.min(y2), 0.0, rh), limitar(y1.max(y2), 0.0, rh));
    if x2 <= x1 || y2 <= y1 {
        return Err("Área inválida para OCR.".into());
    }
    let (sx, sy) = (
        f64::from(el.natural_width()) / rw,
        f64::from(el.natural_height()) / rh,
    );
    let (cx, cy) = ((x1 * sx).floor(), (y1 * sy).floor());
    let (cw, ch) = (
        ((x2 - x1) * sx).ceil().max(1.0),
        ((y2 - y1) * sy).ceil().max(1.0),
    );
    let (c, ctx) =
        tela(cw as u32, ch as u32).ok_or("Falha ao preparar recorte da área selecionada.")?;
    ctx.draw_image_with_html_image_element_and_sw_and_sh_and_dx_and_dy_and_dw_and_dh(
        &el, cx, cy, cw, ch, 0.0, 0.0, cw, ch,
    )
    .map_err(|_| "Falha ao preparar recorte da área selecionada.")?;
    let (tx, rx) = futures_channel();
    let retorno = Closure::once(move |b: JsValue| {
        let _ = tx.call1(&JsValue::NULL, &b);
    });
    c.to_blob(retorno.as_ref().unchecked_ref())
        .map_err(|_| "Não foi possível gerar imagem recortada para OCR.")?;
    let blob = JsFuture::from(rx)
        .await
        .ok()
        .and_then(|b| b.dyn_into::<web_sys::Blob>().ok());
    drop(retorno);
    blob.ok_or_else(|| "Não foi possível gerar imagem recortada para OCR.".into())
}

/// Uma promessa e a função que a resolve.
fn futures_channel() -> (js_sys::Function, js_sys::Promise) {
    let mut resolver = None;
    let p = js_sys::Promise::new(&mut |ok, _| resolver = Some(ok));
    (resolver.expect("a promessa chama na hora"), p)
}

fn texto(v: &Value, c: &str) -> Option<String> {
    match v.get(c)? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

const SESSAO: &str = "Sessão expirada. Faça login novamente.";

async fn ler_area(blob: &web_sys::Blob, nome: &str) -> Result<String, String> {
    let (s, v) = enviar_arquivo("/api/ocr-image/queue", blob, nome)
        .await
        .map_err(|()| "Falha ao enfileirar OCR da área selecionada.".to_string())?;
    if s == 401 {
        sem_acesso();
        return Err(SESSAO.into());
    }
    if !(200..300).contains(&s) {
        return Err(mensagem(&v, "Falha ao enfileirar OCR da área selecionada."));
    }
    let redis = v.get("redis").cloned().unwrap_or(Value::Null);
    let job = texto(&v, "job_id")
        .or_else(|| texto(&redis, "job_key"))
        .or_else(|| texto(&v, "job_key"))
        .ok_or("A fila OCR não retornou job_key para polling.")?;
    let fila = texto(&redis, "queue_key").or_else(|| texto(&v, "queue_key"));
    let mut url = format!(
        "/api/ocr-image/job?job_key={}",
        js_sys::encode_uri_component(&job)
    );
    if let Some(f) = fila {
        url.push_str(&format!("&queue_key={}", js_sys::encode_uri_component(&f)));
    }
    let inicio = js_sys::Date::now();
    while js_sys::Date::now() - inicio <= OCR_LIMITE_MS {
        if let Ok((s, v)) = obter(&url).await {
            if s == 401 {
                sem_acesso();
                return Err(SESSAO.into());
            }
            if (200..300).contains(&s) {
                let job = v.get("job").cloned().unwrap_or(Value::Null);
                match normalizar(&texto(&v, "status").unwrap_or_default()).as_str() {
                    "done" => {
                        return Ok(job
                            .get("extracted_text")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string());
                    }
                    "failed" | "timeout" => {
                        return Err(texto(&job, "error_message")
                            .or_else(|| texto(&v, "message"))
                            .unwrap_or_else(|| {
                                "Falha no processamento OCR da área selecionada.".into()
                            }));
                    }
                    _ => {}
                }
            }
        }
        esperar(OCR_INTERVALO_MS).await;
    }
    Err("Timeout aguardando OCR da área selecionada na fila.".into())
}

/// Confirma a área escolhida: fecha a seleção e cria o balão.
pub fn confirmar_rascunho(e: Estado) {
    let ia = e.ia;
    let Some((img, caixa)) = ia.rascunho.get_untracked() else {
        ia.selecao.set(false);
        return;
    };
    let (entrada, saida) = (ia.entrada.get_untracked(), ia.saida.get_untracked());
    ia.descartar_rascunho();
    leptos::task::spawn_local(criar_area(e, img, caixa, entrada, saida));
}

async fn criar_area(e: Estado, img: u64, caixa: [f64; 4], entrada: String, saida: String) {
    let Some(secao) = e.secao.get_untracked() else {
        return;
    };
    let Some(imagem) = e
        .imagens
        .with_untracked(|v| v.iter().find(|i| i.id == img).cloned())
    else {
        return;
    };
    if traduzida(&imagem) {
        return;
    }
    let t = untrack(|| referencia(e, &imagem));
    if t.0 <= 0.0 || t.1 <= 0.0 {
        crate::avisar("error", "Não foi possível preparar a área para OCR.");
        return;
    }
    let id = e.baloes.with_untracked(|s| s.proximo_id(&imagem));
    let manual = |ocr: &str, traduzido: &str| json!({ "id": id, "box": caixa, "ocr_text": ocr, "translated_text": traduzido });
    e.ia.selecionado.set(Some((img, id)));
    e.ia.editor.set(None);
    e.ia.arrastar.set(None);
    e.ia.criando.update(|c| {
        c.insert(img);
    });
    e.baloes.update(|s| {
        s.desocultar(img, id);
        s.por_manual(img, manual("OCR...", "OCR..."));
    });
    let resultado: Result<(String, String), String> = async {
        let original = format!("/api/sections/{}/images/{img}/original/view", secao.id);
        let blob = recortar(&original, t, caixa).await?;
        let nome = format!("section-{}-image-{img}-overlay-{id}.png", secao.id);
        let lido = ler_area(&blob, &nome).await?;
        let base = if lido.is_empty() {
            "[sem texto detectado]".to_string()
        } else {
            lido
        };
        let corpo = json!({
            "source_lang": lingua(&entrada, "auto", false),
            "target_lang": lingua(&saida, "pt-BR", true),
            "provider_lang": tradutor(&secao),
            "texts": [base],
        });
        let (s, v) = pedir("POST", "/api/translate/text-batch", Some(&corpo))
            .await
            .map_err(|()| "Falha ao traduzir o texto OCR da área selecionada.".to_string())?;
        if s == 401 {
            sem_acesso();
            return Err(SESSAO.to_string());
        }
        if !(200..300).contains(&s) {
            return Err(mensagem(
                &v,
                "Falha ao traduzir o texto OCR da área selecionada.",
            ));
        }
        let traduzido = v
            .get("translations")
            .and_then(Value::as_array)
            .and_then(|l| {
                l.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .find(|x| !x.is_empty())
            })
            .map_or_else(|| base.clone(), str::to_string);
        Ok((base, traduzido))
    }
    .await;
    match resultado {
        Ok((original, traduzido)) => e
            .baloes
            .update(|s| s.por_manual(img, manual(&original, &traduzido))),
        Err(msg) => {
            e.baloes.update(|s| s.tirar_manual(img, id));
            crate::avisar("error", &msg);
        }
    }
    e.ia.criando.update(|c| {
        c.remove(&img);
    });
}

// ---------------------------------------------------------------------------------------------
// As janelinhas (confirmar área e editor rápido), a barra da seleção e os atalhos.

type Quadro = Closure<dyn FnMut()>;

thread_local! {
    static QUADRO: RefCell<Option<(Quadro, i32)>> = const { RefCell::new(None) };
}

fn proximo_quadro() {
    QUADRO.with(|q| {
        let mut q = q.borrow_mut();
        if let (Some(w), Some((f, id))) = (web_sys::window(), q.as_mut()) {
            *id = w
                .request_animation_frame(f.as_ref().unchecked_ref())
                .unwrap_or(0);
        }
    });
}

fn parar_quadros() {
    // Sai do thread_local antes de soltar, para não soltar a função de dentro dela.
    let velho = QUADRO.with(|q| q.borrow_mut().take());
    if let (Some(w), Some((_, id))) = (web_sys::window(), velho.as_ref()) {
        let _ = w.cancel_animation_frame(*id);
    }
    if let Some(v) = velho {
        let _ = web_sys::window().map(|w| {
            let guarda = std::rc::Rc::new(RefCell::new(Some(v)));
            let g = guarda.clone();
            let f = Closure::once_into_js(move || drop(g.borrow_mut().take()));
            w.set_timeout_with_callback(f.unchecked_ref())
        });
    }
}

fn hospedeiro(img: u64) -> Option<web_sys::DomRect> {
    let d = web_sys::window()?.document()?;
    let h = d
        .query_selector(&format!("[data-ocr-overlay-host=\"{img}\"]"))
        .ok()??;
    let r = h.get_bounding_client_rect();
    (r.width() > 0.0 && r.height() > 0.0).then_some(r)
}

fn colocar(seletor: &str, onde: impl FnOnce(f64, f64) -> Option<(f64, f64)>) {
    let Some(d) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let Some(el) = d
        .query_selector(seletor)
        .ok()
        .flatten()
        .and_then(|x| x.dyn_into::<web_sys::HtmlElement>().ok())
    else {
        return;
    };
    let estilo = match onde(f64::from(el.offset_width()), f64::from(el.offset_height())) {
        Some((x, y)) => format!("position: fixed; left: {x}px; top: {y}px"),
        None => "position: fixed; left: -9999px; top: -9999px; visibility: hidden".into(),
    };
    if el.get_attribute("style").as_deref() != Some(estilo.as_str()) {
        let _ = el.set_attribute("style", &estilo);
    }
}

fn posicionar(e: Estado) {
    let ia = e.ia;
    let vw = web_sys::window()
        .and_then(|w| w.inner_width().ok())
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    if let Some((img, [x1, y1, x2, _])) = ia.rascunho.get_untracked() {
        colocar("[data-ocr-overlay-selection-confirm=\"true\"]", |w, h| {
            let r = hospedeiro(img)?;
            let i = e
                .imagens
                .with_untracked(|v| v.iter().find(|i| i.id == img).cloned())?;
            let (rw, rh) = untrack(|| referencia(e, &i));
            if rw <= 0.0 || rh <= 0.0 {
                return None;
            }
            let ax = r.left() + r.width() * limitar((x1 + x2) / 2.0 / rw, 0.0, 1.0);
            let ay = r.top() + r.height() * limitar(y1 / rh, 0.0, 1.0);
            let mut topo = ay - 10.0 - h;
            if topo < 8.0 {
                topo = ay + 10.0;
            }
            Some((limitar(ax - w / 2.0, 8.0, (vw - w - 8.0).max(8.0)), topo))
        });
    }
    if let Some(ed) = ia.editor.get_untracked() {
        colocar("[data-ocr-overlay-quick-editor=\"true\"]", |w, h| {
            let r = hospedeiro(ed.img)?;
            let ax = r.left() + r.width() * ed.esq / 100.0;
            let ay = r.top() + r.height() * ed.topo / 100.0;
            let y = match ed.lado {
                Lado::Cima => ay - 10.0 - h,
                Lado::Baixo => ay + 10.0,
            };
            let x = match ed.alinhar {
                Alinhar::Inicio => ax,
                Alinhar::Centro => ax - w / 2.0,
                Alinhar::Fim => ax - w,
            };
            Some((x, y))
        });
    }
}

const FORA: &str = "position: fixed; left: -9999px; top: -9999px; visibility: hidden";

/// Janelinhas, barra e atalhos dos balões; montado uma vez dentro da leitura.
pub fn camada(e: Estado) -> impl IntoView {
    let ia = e.ia;
    parar_quadros();
    QUADRO.with(|q| {
        *q.borrow_mut() = Some((
            Closure::new(move || {
                posicionar(e);
                proximo_quadro();
            }),
            0,
        ));
    });
    proximo_quadro();

    // Toque fora: some a área não confirmada e o balão escolhido, como no antigo.
    let fora = {
        let f: Closure<dyn FnMut(web_sys::Event)> = Closure::new(move |ev: web_sys::Event| {
            let Some(alvo) = elemento(&ev) else { return };
            if ia.rascunho.with_untracked(Option::is_some)
                && !dentro(&alvo, "[data-ocr-overlay-selection-confirm=\"true\"]")
                && !dentro(&alvo, "[data-ocr-overlay-interactive=\"true\"]")
                && !dentro(&alvo, "[data-ocr-overlay-selection-lang-select=\"true\"]")
            {
                ia.descartar_rascunho();
            }
            let (sel, ed) = (ia.selecionado.get_untracked(), ia.editor.get_untracked());
            if (sel.is_some() || ed.is_some())
                && !dentro(&alvo, "[data-ocr-overlay-quick-editor=\"true\"]")
            {
                let no_escolhido = sel.is_some_and(|(i, b)| {
                    dentro(&alvo, &format!("[data-ocr-overlay-item-key=\"{i}:{b}\"]"))
                });
                if !no_escolhido {
                    ia.limpar();
                }
            }
        });
        if let Some(d) = web_sys::window().and_then(|w| w.document()) {
            let _ = d.add_event_listener_with_callback_and_bool(
                "pointerdown",
                f.as_ref().unchecked_ref(),
                true,
            );
        }
        StoredValue::new_local(Some(f))
    };
    let esc = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() != "Escape" {
            return;
        }
        if ia.rascunho.with_untracked(Option::is_some) {
            ia.descartar_rascunho();
        }
        if ia.editor.with_untracked(Option::is_some) {
            ia.limpar();
        }
    });
    on_cleanup(move || {
        esc.remove();
        if let (Some(d), Some(f)) = (
            web_sys::window().and_then(|w| w.document()),
            fora.try_update_value(Option::take).flatten(),
        ) {
            let _ = d.remove_event_listener_with_callback_and_bool(
                "pointerdown",
                f.as_ref().unchecked_ref(),
                true,
            );
        }
        parar_quadros();
    });

    let com_rascunho = Memo::new(move |_| ia.rascunho.with(Option::is_some));
    let editor_aberto = Memo::new(move |_| {
        let ed = ia.editor.get()?;
        (ia.selecionado.get() == Some((ed.img, ed.id))).then_some((ed.img, ed.id))
    });
    view! {
        {move || com_rascunho.get().then(|| rascunho_janela(e))}
        {move || editor_aberto.get().map(|chave| editor_janela(e, chave))}
        {move || ia.selecao.get().then(|| view! {
            <div class=move || format!("pointer-events-none fixed inset-x-0 z-[9998] flex justify-center px-3 {}",
                if e.modo.get() == Modo::Paginado { "bottom-[92px] sm:bottom-[104px]" } else { "bottom-4 sm:bottom-6" })>
                <div class="pointer-events-auto flex w-full max-w-md items-center justify-between gap-3 rounded-xl border border-primary/40 bg-background/95 px-3 py-2.5 shadow-xl backdrop-blur">
                    <p class="min-w-0 truncate text-[12px] font-medium text-foreground">"Seleção ativa"</p>
                    <button data-slot="button" type="button" class=BB_CANCELAR on:click=move |_| ia.descartar_rascunho()>"Cancelar"</button>
                </div>
            </div>
        })}
    }
}

fn escolha_lingua(rotulo: &'static str, valor: RwSignal<String>, saida: bool) -> impl IntoView {
    view! {
        <div class="space-y-1">
            <p class="text-[10px] text-muted-foreground">{rotulo}</p>
            <select data-slot="select-trigger" data-ocr-overlay-selection-lang-select="true" class=SELECT_AREA
                aria-label=rotulo style=crate::leitura::SETA_FONTE
                prop:value=move || valor.get() on:change=move |ev| valor.set(event_target_value(&ev))>
                {LINGUAS.iter().filter(|l| !saida || l.0 != "auto").map(|(codigo, nome)| view! {
                    <option value=*codigo>{*nome}</option>
                }).collect_view()}
            </select>
        </div>
    }
}

fn rascunho_janela(e: Estado) -> impl IntoView {
    let ia = e.ia;
    view! {
        <div data-slot="popover-content" data-state="open" data-side="top" data-align="center"
            data-ocr-overlay-selection-confirm="true" class=format!("{POP_BASE} z-[9999] w-[300px] max-w-[92vw] p-2") style=FORA>
            <div class="space-y-2">
                <p class="text-[11px] font-medium text-foreground">"Confirmar área selecionada?"</p>
                <div class="grid grid-cols-2 gap-2">
                    {escolha_lingua("Entrada", ia.entrada, false)}
                    {escolha_lingua("Saída", ia.saida, true)}
                </div>
                <div class="flex items-center justify-end gap-2">
                    <button data-slot="button" type="button" class=BB_OUT_7 on:click=move |_| ia.descartar_rascunho()>"Descartar"</button>
                    <button data-slot="button" type="button" class=BB_PRI_7 on:click=move |_| confirmar_rascunho(e)>"Confirmar"</button>
                </div>
            </div>
        </div>
    }
}

fn editor_janela(e: Estado, (img, id): Chave) -> impl IntoView {
    let ia = e.ia;
    let ajuste = Memo::new(move |_| e.baloes.with(|s| AjusteBalao::de(s, img, id)));
    let oval = Memo::new(move |_| {
        ajuste
            .get()
            .oval
            .unwrap_or_else(|| e.baloes.with(|s| s.ajustes.oval))
    });
    let mudar =
        move |campo: &'static str, v: Value| e.baloes.update(|s| s.ajustar(img, id, &[(campo, v)]));
    let pct = |v: f64| format!("{}%", (v * 100.0).round());
    let linha = move |titulo: &'static str,
                      ler: fn(&AjusteBalao) -> f64,
                      campo: &'static str,
                      (min, max, salto): (f64, f64, f64)| {
        let valor = move || ajuste.with(ler);
        view! {
            <div class="flex items-center justify-between gap-2">
                <span class="text-[11px] text-muted-foreground">{titulo}</span>
                <div class="flex items-center gap-1">
                    <button data-slot="button" type="button" class=BB_PASSO_6 disabled=move || valor() <= min
                        on:click=move |_| mudar(campo, json!(limitar(valor() - salto, min, max)))>"-"</button>
                    <span class="min-w-[44px] text-center text-[11px] font-medium text-foreground">{move || pct(valor())}</span>
                    <button data-slot="button" type="button" class=BB_PASSO_6 disabled={move || valor() >= max}
                        on:click=move |_| mudar(campo, json!(limitar(valor() + salto, min, max)))>"+"</button>
                </div>
            </div>
        }
    };
    let puxar = move |ev: PointerEvent| {
        let Some(r) = hospedeiro(img) else { return };
        if ia
            .editor
            .with_untracked(|ed| ed.is_none_or(|ed| ed.img != img))
        {
            return;
        }
        ev.prevent_default();
        ev.stop_propagation();
        capturar(&ev);
        let (pid, mut ultimo) = (
            ev.pointer_id(),
            (f64::from(ev.client_x()), f64::from(ev.client_y())),
        );
        seguir(
            move |m| {
                if m.pointer_id() != pid {
                    return;
                }
                m.prevent_default();
                let (x, y) = (f64::from(m.client_x()), f64::from(m.client_y()));
                let (dx, dy) = (
                    (x - ultimo.0) / r.width() * 100.0,
                    (y - ultimo.1) / r.height() * 100.0,
                );
                ia.editor.update(|ed| {
                    if let Some(ed) = ed.as_mut().filter(|ed| ed.img == img) {
                        ed.esq = limitar(ed.esq + dx, 0.0, 100.0);
                        ed.topo = limitar(ed.topo + dy, 0.0, 100.0);
                    }
                });
                ultimo = (x, y);
            },
            |_, _| {},
        );
    };
    let excluir = move |_| {
        e.baloes.update(|s| s.excluir(img, id));
        ia.cores.update(|c| {
            c.remove(&(img, id));
        });
        ia.limpar();
    };
    let resetar = move |_| {
        e.baloes.update(|s| {
            s.ajustar(
                img,
                id,
                &[
                    ("fontScale", json!(1.0)),
                    ("sizeScale", json!(1.0)),
                    ("widthScale", json!(1.0)),
                    ("heightScale", json!(1.0)),
                    ("density", json!(1.0)),
                ],
            );
        });
    };
    let lado = move || match ia.editor.with(|ed| ed.map(|ed| ed.lado)) {
        Some(Lado::Baixo) => "bottom",
        _ => "top",
    };
    view! {
        <div data-slot="popover-content" data-state="open" data-side=lado data-ocr-overlay-quick-editor="true"
            class=format!("{POP_BASE} z-[9999] w-[230px] p-2") style=FORA>
            <div class="space-y-2">
                <div class="flex items-center justify-between gap-2">
                    <div class="min-w-0 flex-1 cursor-move touch-none rounded border border-border/70 bg-muted/40 px-2 py-1" on:pointerdown=puxar>
                        <p class="truncate text-[11px] font-semibold text-foreground">{format!("Balão #{id}")}</p>
                    </div>
                    <button data-slot="button" type="button" class=BB_FECHAR_6 on:click=move |_| ia.limpar()>"Fechar"</button>
                </div>
                <div class="flex items-center justify-between gap-2">
                    <span class="text-[11px] text-muted-foreground">"Arrastar"</span>
                    <button data-slot="button" type="button"
                        class=move || if ia.arrastar.get() == Some((img, id)) { BB_PRI_6 } else { BB_OUT_6 }
                        on:click=move |_| ia.arrastar.update(|a| *a = if *a == Some((img, id)) { None } else { Some((img, id)) })>
                        {move || if ia.arrastar.get() == Some((img, id)) { "Habilitado" } else { "Desligado" }}
                    </button>
                </div>
                <div class="flex items-center justify-between gap-2">
                    <span class="text-[11px] text-muted-foreground">"Tipo"</span>
                    <div class="flex items-center gap-1">
                        <button data-slot="button" type="button" class=move || if oval.get() { BB_OUT_6 } else { BB_PRI_6 }
                            on:click=move |_| mudar("shape", json!("rect"))>"Ret"</button>
                        <button data-slot="button" type="button" class=move || if oval.get() { BB_PRI_6 } else { BB_OUT_6 }
                            on:click=move |_| mudar("shape", json!("oval"))>"Oval"</button>
                    </div>
                </div>
                {linha("Fonte", |a| a.fonte, "fontScale", FONTE_BALAO)}
                {linha("Tamanho", |a| a.tamanho, "sizeScale", TAMANHO_BALAO)}
                {linha("Densidade", |a| a.densidade, "density", DENSIDADE_BALAO)}
                <div class="flex items-center justify-between gap-2">
                    <button data-slot="button" type="button" class=BB_EXCLUIR_6 on:click=excluir>"Excluir"</button>
                    <button data-slot="button" type="button" class=BB_GHOST_6 on:click=resetar>"Resetar"</button>
                </div>
            </div>
        </div>
    }
}

// ---------------------------------------------------------------------------------------------
// Celular: pinça com dois dedos e gestos do Safari não viram zoom da janela inteira.

type Gesto = Closure<dyn FnMut(web_sys::Event)>;

thread_local! {
    static GESTOS: RefCell<Vec<(web_sys::Element, Gesto)>> = const { RefCell::new(Vec::new()) };
}

pub fn travar_gestos(zona: &web_sys::Element) {
    let opcoes = web_sys::AddEventListenerOptions::new();
    opcoes.set_passive(false);
    let pares: [(&str, Gesto); 4] = [
        (
            "touchmove",
            Closure::new(|ev: web_sys::Event| {
                if ev
                    .dyn_ref::<web_sys::TouchEvent>()
                    .is_some_and(|t| t.touches().length() > 1)
                {
                    ev.prevent_default();
                }
            }),
        ),
        (
            "gesturestart",
            Closure::new(|ev: web_sys::Event| ev.prevent_default()),
        ),
        (
            "gesturechange",
            Closure::new(|ev: web_sys::Event| ev.prevent_default()),
        ),
        (
            "gestureend",
            Closure::new(|ev: web_sys::Event| ev.prevent_default()),
        ),
    ];
    GESTOS.with(|g| {
        let mut g = g.borrow_mut();
        for (nome, f) in pares {
            let _ = zona.add_event_listener_with_callback_and_add_event_listener_options(
                nome,
                f.as_ref().unchecked_ref(),
                &opcoes,
            );
            g.push((zona.clone(), f));
        }
    });
}

/// Tira os ouvintes postos nesta zona (só nela: a zona nova pode já ter os seus).
pub fn soltar_gestos(zona: &web_sys::Element) {
    let velhos: Vec<_> = GESTOS.with(|g| {
        let mut g = g.borrow_mut();
        let (sai, fica) = g.drain(..).partition(|(z, _)| z == zona);
        *g = fica;
        sai
    });
    for (k, (z, f)) in velhos.iter().enumerate() {
        let nome = ["touchmove", "gesturestart", "gesturechange", "gestureend"][k % 4];
        let _ = z.remove_event_listener_with_callback(nome, f.as_ref().unchecked_ref());
    }
}

#[cfg(test)]
mod testes {
    use super::ou;

    #[test]
    fn lingua_da_pagina_cai_na_da_secao_e_no_padrao() {
        assert_eq!(ou(" ja ", "en", "auto"), "ja");
        assert_eq!(ou("  ", "en", "auto"), "en");
        assert_eq!(ou("", "", "pt-BR"), "pt-BR");
    }
}
