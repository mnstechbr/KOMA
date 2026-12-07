//! KOMA: todas as telas, escritas em Rust e compiladas para wasm. A página única
//! (`index.html`) carrega este módulo, que monta a casca e escolhe a tela pelo endereço.

mod ajustes;
mod api;
mod armazenamento;
mod aviso;
mod baloes;
mod biblioteca;
mod busca;
mod casca;
mod desempenho;
mod estilo;
mod fila;
mod fontes;
mod fundo;
mod i18n;
mod icones;
mod importados;
mod leitor;
mod leitor_obra;
mod leitura;
pub mod modelo;
mod movel;
mod nova;
mod obra;
mod obras;
mod pdf;
mod prefs;
mod rota;
mod sobre;
mod sugestoes;
mod tour;
mod ui;

use wasm_bindgen::prelude::*;

/// Mostra um aviso no rodapé da página (`tipo` é "success", "error", "warning" ou "info").
pub(crate) fn avisar(tipo: &str, texto: &str) {
    aviso::mostrar(tipo, texto);
}

/// Abre outro endereço sem recarregar a página, como um clique em link.
pub(crate) fn navegar(href: &str) {
    rota::ir(href);
}

/// Troca o endereço atual sem criar um passo novo no histórico.
pub(crate) fn trocar(href: &str) {
    rota::trocar(href);
}

#[wasm_bindgen(start)]
pub fn iniciar() {
    rota::iniciar();
    leptos::mount::mount_to_body(casca::raiz);
}
