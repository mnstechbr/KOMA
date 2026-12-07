//! Tradução das falas: o motor (`motor`) e os tradutores (Google, DeepL, OpenRouter, cofre do
//! KPassword, assinaturas pelo Claude Code e pelo Codex). Contrato: `spec-translation.md`.
//!
//! Partes (fase 4): H escreve `motor`, `prompts`, `json_js`, `linguas`, `nomes`; I escreve
//! `google`, `deepl`, `openrouter`, `cofre`, `claude_code`, `codex`, `provedores`.

use serde_json::Value;

pub mod claude_code;
pub mod codex;
pub mod cofre;
pub mod deepl;
pub mod google;
pub mod json_js;
pub mod linguas;
pub mod motor;
pub mod nomes;
pub mod openrouter;
pub mod prompts;
pub mod provedores;

pub use motor::{Resultado, Tradutor};
pub use provedores::Provedores;

pub use crate::fontes::Cancelar;

/// `TranslationError(code, message, status)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErroTraducao {
    pub codigo: String,
    pub mensagem: String,
    pub status: u16,
}

impl ErroTraducao {
    pub fn novo(codigo: &str, mensagem: &str, status: u16) -> Self {
        Self {
            codigo: codigo.into(),
            mensagem: mensagem.into(),
            status,
        }
    }
}

impl std::fmt::Display for ErroTraducao {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {}", self.codigo, self.status, self.mensagem)
    }
}

impl std::error::Error for ErroTraducao {}

/// `profile = {provider, model, credentialId}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Perfil {
    pub provedor: String,
    pub modelo: String,
    pub credencial: String,
}

/// `languages = {source, target}`: a origem crua e o destino já normalizado (`pt` vira `pt-br`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linguas {
    pub origem: String,
    pub destino: String,
}

/// `call(profile, body, languages?)`: manda um corpo pronto ao tradutor do perfil e devolve a
/// resposta crua (formato chat/completions ou Messages), que o motor normaliza (§3.6).
/// O motor só conhece este trait; os testes passam um transporte falso.
pub trait Transporte: Send + Sync {
    fn chamar(
        &self,
        perfil: &Perfil,
        corpo: &Value,
        linguas: Option<&Linguas>,
        cancelar: &Cancelar,
    ) -> Result<Value, ErroTraducao>;
}
