//! Avisos curtos no rodapé da página (salvo, erro, atenção). Somem sozinhos em 4 s; os três
//! mais novos ficam visíveis, o mais novo embaixo.

use std::cell::OnceCell;
use std::time::Duration;

use leptos::prelude::*;

use crate::icones as i;
use crate::leitor::ic;

#[derive(Clone)]
struct Aviso {
    id: u64,
    tipo: &'static str,
    texto: String,
}

thread_local! {
    static LISTA: OnceCell<RwSignal<Vec<Aviso>>> = const { OnceCell::new() };
}

fn lista() -> RwSignal<Vec<Aviso>> {
    LISTA.with(|l| *l.get_or_init(|| RwSignal::new(Vec::new())))
}

const VISIVEIS: usize = 3;

pub fn mostrar(tipo: &str, texto: &str) {
    let tipo = match tipo {
        "error" => "error",
        "warning" => "warning",
        "info" => "info",
        _ => "success",
    };
    let id = js_sys::Date::now() as u64 ^ (js_sys::Math::random() * 1e6) as u64;
    lista().update(|l| {
        l.push(Aviso {
            id,
            tipo,
            texto: texto.to_string(),
        });
        let sobra = l.len().saturating_sub(VISIVEIS);
        l.drain(..sobra);
    });
    set_timeout(
        move || lista().update(|l| l.retain(|a| a.id != id)),
        Duration::from_secs(4),
    );
}

fn icone(tipo: &str) -> (&'static str, &'static str) {
    match tipo {
        "error" => i::CIRCLE_ALERT,
        "warning" => i::TRIANGLE_ALERT,
        "info" => i::INFO,
        _ => i::CHECK_CIRCLE,
    }
}

/// A área dos avisos; fica uma vez só, na raiz da página.
pub fn avisos() -> impl IntoView {
    view! {
        <section class="koma-avisos" aria-label="Notifications" aria-live="polite" aria-relevant="additions text">
            <ol>
                <For each=move || lista().get() key=|a| a.id let:a>
                    <li class="koma-aviso" data-tipo=a.tipo role="status">
                        <span class="koma-aviso-icone">{ic(icone(a.tipo), "")}</span>
                        <span>{a.texto}</span>
                    </li>
                </For>
            </ol>
        </section>
    }
}
