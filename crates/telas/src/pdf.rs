//! O PDF vira imagens no navegador, pelo pdf.js servido em `/pdf/` (ver `js/pdf.js`).

use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/js/pdf.js")]
extern "C" {
    /// As páginas como `File`s, na ordem; `progresso(feitas, total)` a cada página.
    #[wasm_bindgen(js_name = paginasDoPdf, catch)]
    pub fn paginas(
        arquivo: &web_sys::File,
        progresso: &js_sys::Function,
    ) -> Result<js_sys::Promise, JsValue>;
    /// A capa como endereço de imagem, ou `null`.
    #[wasm_bindgen(js_name = capaDoPdf)]
    pub fn capa(arquivo: &web_sys::File) -> js_sys::Promise;
}
