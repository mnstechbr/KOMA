//! O endereço da página como sinal: links internos trocam a tela sem recarregar, e voltar ou
//! avançar no navegador também.

use std::cell::OnceCell;

use leptos::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

thread_local! {
    static CAMINHO: OnceCell<RwSignal<String>> = const { OnceCell::new() };
}

fn janela() -> web_sys::Window {
    web_sys::window().expect("janela")
}

fn atual() -> String {
    janela().location().pathname().unwrap_or_default()
}

/// O caminho aberto agora (sem `?` nem `#`).
pub fn caminho() -> RwSignal<String> {
    CAMINHO.with(|c| *c.get_or_init(|| RwSignal::new(atual())))
}

/// Endereço interno que a página resolve sozinha (o resto segue o navegador).
pub fn interno(href: &str) -> bool {
    ["/inicio", "/movel", "/sem-sessao"].iter().any(|p| {
        href == *p || href.starts_with(&format!("{p}/")) || href.starts_with(&format!("{p}?"))
    })
}

pub fn ir(href: &str) {
    if let Ok(h) = janela().history() {
        let _ = h.push_state_with_url(&JsValue::NULL, "", Some(href));
    }
    caminho().set(atual());
    janela().scroll_to_with_x_and_y(0.0, 0.0);
}

pub fn trocar(href: &str) {
    if let Ok(h) = janela().history() {
        let _ = h.replace_state_with_url(&JsValue::NULL, "", Some(href));
    }
    caminho().set(atual());
}

/// Liga o botão voltar do navegador e os cliques em links internos.
pub fn iniciar() {
    let _ = caminho();
    let volta = Closure::<dyn Fn()>::new(|| caminho().set(atual()));
    let _ = janela().add_event_listener_with_callback("popstate", volta.as_ref().unchecked_ref());
    volta.forget();
    let clique = Closure::<dyn Fn(web_sys::MouseEvent)>::new(|ev: web_sys::MouseEvent| {
        if ev.default_prevented()
            || ev.button() != 0
            || ev.ctrl_key()
            || ev.meta_key()
            || ev.shift_key()
            || ev.alt_key()
        {
            return;
        }
        let Some(a) = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|e| e.closest("a[href]").ok().flatten())
        else {
            return;
        };
        if a.has_attribute("download") || a.get_attribute("target").is_some_and(|t| t != "_self") {
            return;
        }
        let href = a.get_attribute("href").unwrap_or_default();
        if interno(&href) {
            ev.prevent_default();
            ir(&href);
        }
    });
    let _ = janela()
        .document()
        .expect("documento")
        .add_event_listener_with_callback("click", clique.as_ref().unchecked_ref());
    clique.forget();
}

#[cfg(test)]
mod tests {
    #[test]
    fn so_endereco_das_telas_e_interno() {
        assert!(super::interno("/inicio/obras/3"));
        assert!(super::interno("/movel"));
        assert!(super::interno("/inicio?x=1"));
        assert!(!super::interno("/inicioX"));
        assert!(!super::interno("#koma-content"));
        assert!(!super::interno("/api/local/works"));
        assert!(!super::interno("https://github.com/x"));
    }
}
