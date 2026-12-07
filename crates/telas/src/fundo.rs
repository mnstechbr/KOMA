//! Fundo vivo da direção Tinta: retícula que engrossa numa lente em volta do ponteiro (miolo
//! vermelho) e uma gota de nanquim que segue com atraso de mola, espirrando respingos em
//! movimentos rápidos. Fica atrás do conteúdo, nunca recebe cliques e dorme quando tudo assenta,
//! a janela perde o foco ou o sistema pede menos movimento. Só usa transform/opacity e um canvas.

use std::cell::RefCell;
use std::f64::consts::PI;
use std::rc::Rc;

use leptos::html;
use leptos::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

pub const CHAVE: &str = "koma:fundo:v1";
pub const EVENTO: &str = "koma:fundo";

#[derive(Clone, Copy, PartialEq)]
pub struct Prefs {
    pub live: bool,
    pub ink: bool,
}

pub fn ler() -> Prefs {
    let mut p = Prefs {
        live: true,
        ink: true,
    };
    let salvo = crate::leitor::storage()
        .and_then(|s| s.get_item(CHAVE).ok().flatten())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    if let Some(v) = salvo {
        if let Some(b) = v.get("live").and_then(|b| b.as_bool()) {
            p.live = b;
        }
        if let Some(b) = v.get("ink").and_then(|b| b.as_bool()) {
            p.ink = b;
        }
    }
    p
}

pub fn salvar(p: Prefs) {
    if let Some(s) = crate::leitor::storage() {
        let _ = s.set_item(
            CHAVE,
            &serde_json::json!({ "live": p.live, "ink": p.ink }).to_string(),
        );
    }
    if let (Some(j), Ok(ev)) = (web_sys::window(), web_sys::Event::new(EVENTO)) {
        let _ = j.dispatch_event(&ev);
    }
}

const LENS: f64 = 190.0;
const CORE: f64 = 66.0;
const BLOB: f64 = 15.0;
const TRAIL: usize = 6;
const SPLATS: usize = 10;
const STEP: f64 = 1000.0 / 60.0;
// Sobre estes elementos o efeito some, para nunca disputar com texto, botões ou capas.
const CONTENT: &str = "a, button, input, select, textarea, label, summary, img, h1, h2, h3, p, li, table, [role=group], [role=progressbar], .koma-panel, .koma-box, .koma-book, .koma-queue-row, .koma-details, .koma-empty, .koma-result, .koma-alert, .koma-rail, .koma-stat";

type Ouvinte<T> = Closure<dyn FnMut(T)>;

/// Liga um ouvinte e devolve quem o desliga.
fn ouvir<T: wasm_bindgen::convert::FromWasmAbi + 'static>(
    alvo: &web_sys::EventTarget,
    evento: &'static str,
    f: impl FnMut(T) + 'static,
) -> Box<dyn FnOnce()> {
    let c: Ouvinte<T> = Closure::new(f);
    let _ = alvo.add_event_listener_with_callback(evento, c.as_ref().unchecked_ref());
    let alvo = alvo.clone();
    Box::new(move || {
        let _ = alvo.remove_event_listener_with_callback(evento, c.as_ref().unchecked_ref());
        drop(c);
    })
}

pub fn fundo() -> impl IntoView {
    let prefs = RwSignal::new(ler());
    let janela = web_sys::window().expect("janela");
    let media = janela
        .match_media("(prefers-reduced-motion: reduce)")
        .ok()
        .flatten();
    let reduzido = RwSignal::new(media.as_ref().is_some_and(|m| m.matches()));
    let mut desligar: Vec<Box<dyn FnOnce()>> = vec![
        ouvir(&janela, EVENTO, move |_: web_sys::Event| prefs.set(ler())),
        ouvir(&janela, "storage", move |_: web_sys::Event| {
            prefs.set(ler())
        }),
    ];
    if let Some(m) = media {
        let m2 = m.clone();
        desligar.push(ouvir(&m, "change", move |_: web_sys::Event| {
            reduzido.set(m2.matches())
        }));
    }
    let desligar = StoredValue::new_local(desligar);
    on_cleanup(move || desligar.update_value(|d| d.drain(..).for_each(|f| f())));

    let camada = NodeRef::<html::Div>::new();
    let estado = move || {
        let p = prefs.get();
        let ativo = p.live && !reduzido.get();
        (ativo, ativo && p.ink)
    };
    view! {
        <div node_ref=camada class="koma-ink-layer" aria-hidden="true">
            <div class="koma-ink-paper"></div>
            {move || match estado() {
                (true, tinta) => Some(vivo(camada, tinta)),
                _ => None,
            }}
        </div>
    }
}

#[derive(Clone, Copy, Default)]
struct Ponto {
    x: f64,
    y: f64,
}

#[derive(Clone, Copy, Default)]
struct Respingo {
    x: f64,
    y: f64,
    r: f64,
    o: f64,
}

struct Estado {
    alvo: Ponto,
    pos: Ponto,
    vel: Ponto,
    rastro: Vec<Ponto>,
    respingos: [Respingo; SPLATS],
    proximo: usize,
    dentro: bool,
    escala: f64,
    quadro: i32,
    ultimo: f64,
    sobra: f64,
    mudo: bool,
}

fn vivo(camada: NodeRef<html::Div>, tinta: bool) -> impl IntoView {
    let lente = NodeRef::<html::Div>::new();
    let miolo = NodeRef::<html::Div>::new();
    let tela = NodeRef::<html::Canvas>::new();
    let desligar = StoredValue::new_local(None::<Box<dyn FnOnce()>>);
    Effect::new(move |_| {
        let (Some(raiz), Some(l), Some(m)) = (camada.get(), lente.get(), miolo.get()) else {
            return;
        };
        if desligar.with_value(|d| d.is_some()) {
            return;
        }
        let cv = if tinta { tela.get() } else { None };
        let d = ligar(raiz.into(), l.into(), m.into(), cv, tinta);
        desligar.set_value(Some(d));
    });
    on_cleanup(move || {
        if let Some(d) = desligar.try_update_value(|d| d.take()).flatten() {
            d();
        }
    });
    view! {
        <div node_ref=lente class="koma-ink-lens"></div>
        <div node_ref=miolo class="koma-ink-core"></div>
        {tinta.then(|| view! { <canvas node_ref=tela class="koma-ink-canvas"></canvas> })}
    }
}

type Laco = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;

fn ligar(
    raiz: web_sys::HtmlElement,
    lente: web_sys::HtmlElement,
    miolo: web_sys::HtmlElement,
    cv: Option<web_sys::HtmlCanvasElement>,
    tinta: bool,
) -> Box<dyn FnOnce()> {
    let janela = web_sys::window().expect("janela");
    let doc = janela.document().expect("documento");
    let ctx: Option<web_sys::CanvasRenderingContext2d> = cv.as_ref().and_then(|c| {
        c.get_context("2d")
            .ok()
            .flatten()
            .and_then(|x| x.dyn_into().ok())
    });
    let (w, h) = janela_tam();
    let inicio = Ponto {
        x: w * 0.7,
        y: h * 0.55,
    };
    let s = Rc::new(RefCell::new(Estado {
        alvo: inicio,
        pos: inicio,
        vel: Ponto::default(),
        rastro: vec![inicio; TRAIL],
        respingos: [Respingo::default(); SPLATS],
        proximo: 0,
        dentro: false,
        escala: 0.6,
        quadro: 0,
        ultimo: 0.0,
        sobra: 0.0,
        mudo: false,
    }));

    let redimensionar = {
        let (cv, ctx) = (cv.clone(), ctx.clone());
        move || {
            let dpr = web_sys::window()
                .map(|j| j.device_pixel_ratio())
                .filter(|d| *d > 0.0)
                .unwrap_or(1.0)
                .min(1.5);
            if let (Some(cv), Some(ctx)) = (&cv, &ctx) {
                let (w, h) = janela_tam();
                cv.set_width((w * dpr).round() as u32);
                cv.set_height((h * dpr).round() as u32);
                let _ = ctx.set_transform(dpr, 0.0, 0.0, dpr, 0.0, 0.0);
            }
        }
    };
    redimensionar();

    let por = |el: &web_sys::HtmlElement, raio: f64, desvio: f64, pos: Ponto, escala: f64| {
        let (x, y) = (pos.x - raio, pos.y - raio);
        let st = el.style();
        let _ = st.set_property(
            "transform",
            &format!("translate3d({x:.1}px, {y:.1}px, 0) scale({escala:.3})"),
        );
        // Mantém os pontos alinhados à retícula do papel enquanto a lente anda.
        let _ = st.set_property(
            "background-position",
            &format!("{:.1}px {:.1}px", -x + desvio, -y + desvio),
        );
    };
    for (el, r) in [(&lente, LENS), (&miolo, CORE)] {
        let _ = el.style().set_property("width", &format!("{}px", r * 2.0));
        let _ = el.style().set_property("height", &format!("{}px", r * 2.0));
    }

    let simular = {
        let s = s.clone();
        move || {
            let mut s = s.borrow_mut();
            s.vel.x = (s.vel.x + (s.alvo.x - s.pos.x) * 0.09) * 0.78;
            s.vel.y = (s.vel.y + (s.alvo.y - s.pos.y) * 0.09) * 0.78;
            s.pos.x += s.vel.x;
            s.pos.y += s.vel.y;
            let pos = s.pos;
            s.rastro.insert(0, pos);
            s.rastro.truncate(TRAIL);
            let meta = if s.dentro { 1.0 } else { 0.6 };
            s.escala += (meta - s.escala) * 0.04;
            let veloc = s.vel.x.hypot(s.vel.y);
            let rnd = js_sys::Math::random;
            if tinta && veloc > 9.0 && rnd() < 0.35 {
                let ang = s.vel.y.atan2(s.vel.x) + (rnd() - 0.5) * 1.6;
                let dist = 26.0 + rnd() * 40.0;
                let i = s.proximo;
                s.respingos[i] = Respingo {
                    x: pos.x + ang.cos() * dist,
                    y: pos.y + ang.sin() * dist,
                    r: 2.0 + rnd() * 6.0,
                    o: 0.9,
                };
                s.proximo = (i + 1) % SPLATS;
            }
            for p in s.respingos.iter_mut() {
                p.o = (p.o - 0.012).max(0.0);
            }
        }
    };

    let desenhar = {
        let (s, lente, miolo, ctx) = (s.clone(), lente.clone(), miolo.clone(), ctx.clone());
        move || {
            let s = s.borrow();
            por(&lente, LENS, 0.0, s.pos, s.escala);
            por(&miolo, CORE, 5.0, s.pos, s.escala);
            let Some(ctx) = &ctx else { return };
            let (w, h) = janela_tam();
            ctx.clear_rect(0.0, 0.0, w, h);
            ctx.set_fill_style_str("#141414");
            ctx.set_stroke_style_str("#141414");
            ctx.set_line_cap("round");
            // Traço afinando atrás da gota faz o papel do filtro "goo" sem blur.
            for i in 1..TRAIL {
                let (a, b) = (s.rastro[i - 1], s.rastro[i]);
                ctx.set_line_width(BLOB * 2.0 * (1.0 - i as f64 * 0.14));
                ctx.begin_path();
                ctx.move_to(a.x, a.y);
                ctx.line_to(b.x, b.y);
                ctx.stroke();
            }
            ctx.begin_path();
            let _ = ctx.arc(s.pos.x, s.pos.y, BLOB, 0.0, PI * 2.0);
            ctx.fill();
            for p in s.respingos.iter().filter(|p| p.o > 0.0) {
                ctx.set_global_alpha(p.o);
                ctx.begin_path();
                let _ = ctx.arc(p.x, p.y, p.r, 0.0, PI * 2.0);
                ctx.fill();
            }
            ctx.set_global_alpha(1.0);
            ctx.set_fill_style_str("#c62a43");
            ctx.begin_path();
            let _ = ctx.arc(s.pos.x, s.pos.y, BLOB * 0.36, 0.0, PI * 2.0);
            ctx.fill();
        }
    };

    // O laço de quadros guarda a si mesmo para pedir o próximo.
    let laco: Laco = Rc::new(RefCell::new(None));
    {
        let (s, l2, desenhar) = (s.clone(), laco.clone(), desenhar.clone());
        *laco.borrow_mut() = Some(Closure::new(move |tempo: f64| {
            {
                let mut e = s.borrow_mut();
                e.sobra += if e.ultimo > 0.0 {
                    (tempo - e.ultimo).min(100.0)
                } else {
                    STEP
                };
                e.ultimo = tempo;
            }
            while s.borrow().sobra >= STEP {
                simular();
                s.borrow_mut().sobra -= STEP;
            }
            desenhar();
            let mut e = s.borrow_mut();
            if assentou(&e) {
                e.quadro = 0;
                e.ultimo = 0.0;
                e.sobra = 0.0;
                return;
            }
            if let (Some(j), Some(f)) = (web_sys::window(), l2.borrow().as_ref()) {
                e.quadro = j
                    .request_animation_frame(f.as_ref().unchecked_ref())
                    .unwrap_or(0);
            }
        }));
    }

    let acordar = {
        let (s, laco, doc) = (s.clone(), laco.clone(), doc.clone());
        move || {
            let mut e = s.borrow_mut();
            let visivel = doc.visibility_state() == web_sys::VisibilityState::Visible;
            if e.quadro == 0
                && doc.has_focus().unwrap_or(false)
                && visivel
                && let (Some(j), Some(f)) = (web_sys::window(), laco.borrow().as_ref())
            {
                e.quadro = j
                    .request_animation_frame(f.as_ref().unchecked_ref())
                    .unwrap_or(0);
            }
        }
    };
    let dormir = {
        let s = s.clone();
        move || {
            let mut e = s.borrow_mut();
            if e.quadro != 0
                && let Some(j) = web_sys::window()
            {
                let _ = j.cancel_animation_frame(e.quadro);
            }
            e.quadro = 0;
            e.ultimo = 0.0;
            e.sobra = 0.0;
        }
    };
    let ao_sair = {
        let (s, raiz, dormir, ctx) = (s.clone(), raiz.clone(), dormir.clone(), ctx.clone());
        move || {
            s.borrow_mut().dentro = false;
            let _ = raiz.class_list().remove_1("is-live");
            dormir();
            if let Some(ctx) = &ctx {
                let (w, h) = janela_tam();
                ctx.clear_rect(0.0, 0.0, w, h);
            }
        }
    };

    desenhar();
    let alvo_j: &web_sys::EventTarget = janela.as_ref();
    let alvo_d: &web_sys::EventTarget = doc.as_ref();
    let mut fim: Vec<Box<dyn FnOnce()>> = Vec::new();
    {
        let (s, raiz, acordar) = (s.clone(), raiz.clone(), acordar.clone());
        fim.push(ouvir(
            alvo_j,
            "pointermove",
            move |ev: web_sys::PointerEvent| {
                {
                    let mut e = s.borrow_mut();
                    e.alvo = Ponto {
                        x: ev.client_x() as f64,
                        y: ev.client_y() as f64,
                    };
                    if !e.dentro {
                        e.dentro = true;
                        let _ = raiz.class_list().add_1("is-live");
                    }
                    let sobre = ev
                        .target()
                        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                        .is_some_and(|el| el.closest(CONTENT).ok().flatten().is_some());
                    if sobre != e.mudo {
                        e.mudo = sobre;
                        let _ = raiz.class_list().toggle_with_force("is-muted", sobre);
                    }
                }
                acordar();
            },
        ));
    }
    {
        let (s, acordar) = (s.clone(), acordar.clone());
        fim.push(ouvir(alvo_d, "mouseout", move |ev: web_sys::MouseEvent| {
            if ev.related_target().is_none() {
                s.borrow_mut().dentro = false;
                acordar();
            }
        }));
    }
    {
        let ao_sair = ao_sair.clone();
        fim.push(ouvir(alvo_j, "blur", move |_: web_sys::Event| ao_sair()));
    }
    {
        let (ao_sair, doc2) = (ao_sair.clone(), doc.clone());
        fim.push(ouvir(
            alvo_d,
            "visibilitychange",
            move |_: web_sys::Event| {
                if doc2.visibility_state() != web_sys::VisibilityState::Visible {
                    ao_sair();
                }
            },
        ));
    }
    {
        let desenhar = desenhar.clone();
        fim.push(ouvir(alvo_j, "resize", move |_: web_sys::Event| {
            redimensionar();
            desenhar();
        }));
    }
    Box::new(move || {
        dormir();
        fim.into_iter().for_each(|f| f());
        let _ = raiz.class_list().remove_1("is-live");
        laco.borrow_mut().take();
    })
}

fn assentou(s: &Estado) -> bool {
    let meta = if s.dentro { 1.0 } else { 0.6 };
    (s.alvo.x - s.pos.x).hypot(s.alvo.y - s.pos.y) < 0.3
        && s.vel.x.hypot(s.vel.y) < 0.05
        && (meta - s.escala).abs() < 0.003
        && s.respingos.iter().all(|p| p.o == 0.0)
        && s.rastro
            .iter()
            .all(|p| (p.x - s.pos.x).abs() < 0.3 && (p.y - s.pos.y).abs() < 0.3)
}

fn janela_tam() -> (f64, f64) {
    let j = web_sys::window().expect("janela");
    let n = |v: Result<wasm_bindgen::JsValue, _>| v.ok().and_then(|v| v.as_f64()).unwrap_or(0.0);
    (n(j.inner_width()), n(j.inner_height()))
}
