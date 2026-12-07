//! Leitura dos balões: achar os balões e as linhas de texto de uma página e ler o texto delas.
//! Contrato: `spec-reading.md` (fase 5). O resultado é o mesmo JSON que a versão anterior do KOMA guarda em
//! `work_pages.ocr_json`.
//!
//! Partes (fase 5, onda 1): J escreve `pixels`, `sessoes`, `tensores`, `recursos`, `mapa`; K escreve
//! `baloes`, `linhas`, `ctc`, `filtros`, `promo`, `segmentar`, `ordem`, `cores`, `saida`.
//! A onda 2 monta a página em `pagina` (§7–§14): balões, linhas, janelas, recuperação e banco.

use std::fmt;

pub mod baloes;
pub mod cores;
pub mod ctc;
pub mod filtros;
pub mod linhas;
pub mod mapa;
pub mod ordem;
pub mod pagina;
pub mod pixels;
pub mod promo;
pub mod recursos;
pub mod saida;
pub mod segmentar;
pub mod sessoes;
pub mod tensores;

/// Pixels crus intercalados, como o `raw()` do sharp devolve: `canais` bytes por pixel,
/// linha após linha, sem preenchimento.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels {
    pub dados: Vec<u8>,
    pub largura: u32,
    pub altura: u32,
    pub canais: u8,
}

/// Erro da leitura com a mensagem que a versão anterior do KOMA mostra (vai para `ocr_error` ou para o log).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErroLeitura(pub String);

impl fmt::Display for ErroLeitura {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ErroLeitura {}

pub type Res<T> = Result<T, ErroLeitura>;
