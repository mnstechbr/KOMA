//! Desenho da página traduzida: apagar o texto original e escrever a tradução.
//! Plano: `docs/plans/2026-12-03-fase-6.md`; a versão anterior do KOMA está descrito em `spec-render.md`.
//! Entradas, fila e banco seguem a versão anterior do KOMA; a imagem é nossa e tem de ficar melhor (D-016).
//!
//! Peças (onda 1): L escreve `fonte` e `letras`; A escreve `fundo`, `miolo` e `apagar`;
//! M escreve `mascara`, `reconstruir` e `sessoes`; P escreve `itens` e `pagina`.
//! Este arquivo é comum: os tipos abaixo são o contrato entre as peças.

use std::fmt;

pub mod apagar;
pub mod fonte;
pub mod fundo;
pub mod itens;
pub mod letras;
pub mod miolo;
pub mod pagina;
pub mod reconstruir;
pub mod sessoes;

/// Caixa `[x1, y1, x2, y2]` em pixels da página (pode sair da página em falas divididas).
pub type Caixa = [f64; 4];

/// A página em RGB, 8 bits, entrelaçada, linha a linha (como o `raw()` do sharp).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tela {
    pub largura: u32,
    pub altura: u32,
    pub rgb: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tipo {
    Balao,
    Texto,
}

/// Uma fala traduzida a desenhar (o `RenderItem` da versão anterior do KOMA).
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub caixa: Caixa,
    /// A tradução.
    pub texto: String,
    /// O texto original lido (`ocr_text`).
    pub origem: String,
    pub tipo: Tipo,
    pub linhas: Vec<Caixa>,
    /// Fala cortada entre duas páginas: as duas desenham o mesmo texto no mesmo lugar.
    pub juntado: bool,
}

/// Onde a tradução vai, depois de apagar o original (A entrega, L usa).
#[derive(Clone, Debug, PartialEq)]
pub struct Lugar {
    /// Área onde a tinta pode cair, em pixels da página, semiaberta `[x1, x2) × [y1, y2)`.
    /// Pode sair da página numa fala dividida (`juntado`): o que sai é cortado ao desenhar.
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
    /// Miolo do balão: para cada linha `y1..y2`, o maior trecho livre `(a, b)` em x da página,
    /// semiaberto (`a == b` quando a linha não tem espaço). `None`: sem miolo, vale o retângulo.
    pub livre: Option<Vec<(i32, i32)>>,
    /// União das linhas do texto original (centro e tamanho de referência).
    pub original: Caixa,
    /// Altura mediana das linhas originais (px).
    pub altura_linha: f64,
    /// Cor média do fundo depois de apagar (o `ground` do atual, sobre a área apagada).
    pub fundo: [u8; 3],
    /// Cor da letra original, quando deu para medir (`textColor`).
    pub tinta: Option<[u8; 3]>,
    /// Fundo liso (o atual não põe contorno na letra quando é liso e não é textura).
    pub liso: bool,
    pub juntado: bool,
}

/// Como a fala foi apagada (`method` no diagnóstico da versão anterior do KOMA).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metodo {
    Balao,
    Liso,
    Textura,
    Arte,
}

impl Metodo {
    pub fn nome(self) -> &'static str {
        match self {
            Metodo::Balao => "balloon",
            Metodo::Liso => "flat",
            Metodo::Textura => "textured",
            Metodo::Arte => "art",
        }
    }
}

/// Medidas de cada fala desenhada, no formato da versão anterior do KOMA (`RenderDiagnostic`), mais a
/// "mancha" desta fase: fração dos pixels mexidos fora das letras originais.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diagnostico {
    pub caixa: Caixa,
    pub origem: String,
    pub metodo: Option<Metodo>,
    pub residue: f64,
    pub repainted: f64,
    pub size: f64,
    pub overflow: f64,
    pub border: f64,
    pub mancha: f64,
}

/// Os modelos do desenho de uma página (máscara de letras e borracha); M implementa, A usa.
/// Quando `sessoes::modelos_da_pagina` devolve `None`, só os caminhos sem modelo rodam.
pub trait Modelos {
    /// Chance de ser letra em cada pixel da página inteira (W×H, 0–255; letra é `> 127`),
    /// calculada só nos blocos que cobrem `topo..base` e guardada para as
    /// próximas chamadas. `None` quando o detector falhou.
    fn mascara(&mut self, topo: u32, base: u32) -> Option<&[u8]>;
    /// Reconstrói uma região RGB (f32 0–255, 3 canais entrelaçados, `largura × altura`).
    /// `buracos` tem um peso 0–255 por pixel: 0 nunca muda, 255 vira o reconstruído, o meio
    /// mistura os dois (borda suave). A região deve trazer contexto em volta dos buracos.
    /// `false` quando o modelo falhou (a região fica como estava).
    fn reconstruir(
        &mut self,
        rgb: &mut [f32],
        largura: usize,
        altura: usize,
        buracos: &[u8],
    ) -> bool;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErroDesenho(pub String);

impl fmt::Display for ErroDesenho {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ErroDesenho {}

pub type Res<T> = Result<T, ErroDesenho>;
