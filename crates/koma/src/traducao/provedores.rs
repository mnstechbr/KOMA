//! O `call(profile, body, languages)` de verdade: escolhe o tradutor pelo `perfil.provedor`
//! (Google, DeepL, OpenRouter, cofre do KPassword, Claude Code, Codex). Parte I.
//! Contrato: `spec-translation.md` §2.
//!
//! A rede vai direto pelo ureq, como em `chaves.rs`, e não por `fontes::rede`: os tradutores da
//! versão anterior do KOMA usam o `fetch` puro, sem a lista de sites nem as regras de endereço das fontes.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value};

use super::json_js::texto as string_js;
pub(super) use super::json_js::{
    branco as espaco_js, stringify as json_js, tamanho as tamanho_js, trim as trim_js, verdadeiro,
};
use super::{Cancelar, ErroTraducao, Linguas, Perfil, Transporte};
use super::{claude_code, codex, cofre, deepl, google, openrouter};
use crate::{assinaturas, chaves};

/// Um POST pronto: o que a parte de rede manda, e o que os testes conferem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PedidoHttp {
    pub url: String,
    pub cab: Vec<(&'static str, String)>,
    pub corpo: Vec<u8>,
    pub prazo: Duration,
}

/// O `fetch` dos tradutores. `Err(())` é a chamada que não respondeu (rede, prazo); qualquer
/// resposta HTTP volta como `Ok((status, corpo))`.
pub trait Rede: Send + Sync {
    #[allow(clippy::result_unit_err)]
    fn post(&self, pedido: &PedidoHttp) -> Result<(u16, Vec<u8>), ()>;
}

/// A rede de verdade.
pub struct Ureq;

impl Rede for Ureq {
    fn post(&self, p: &PedidoHttp) -> Result<(u16, Vec<u8>), ()> {
        let agente: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(p.prazo))
            .http_status_as_error(false)
            .build()
            .into();
        let mut pedido = agente.post(&p.url);
        for (nome, valor) in &p.cab {
            pedido = pedido.header(*nome, valor);
        }
        let mut resposta = pedido.send(&p.corpo[..]).map_err(|_| ())?;
        let status = resposta.status().as_u16();
        // Corpo que não termina de chegar vira vazio: o `response.json()` da versão anterior do KOMA
        // também falha aí, e um corpo vazio nunca é JSON válido.
        let corpo = resposta
            .body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_to_vec()
            .unwrap_or_default();
        Ok((status, corpo))
    }
}

pub struct Provedores {
    dados: PathBuf,
    rede: Arc<dyn Rede>,
}

impl Provedores {
    /// `dados` é a pasta da biblioteca (chave do DeepL e do OpenRouter, segredos).
    pub fn novo(dados: &Path) -> Self {
        Self {
            dados: dados.to_path_buf(),
            rede: Arc::new(Ureq),
        }
    }

    /// Abre o banco e o cofre só para ler a chave guardada (`deeplKey()`, `getApiKey()`).
    fn chave(
        &self,
        ler: impl FnOnce(&mut rusqlite::Connection, &crate::segredos::Cofre) -> rusqlite::Result<String>,
    ) -> Result<String, ErroTraducao> {
        let mut c = crate::banco::abrir(&self.dados).map_err(|_| falhou())?;
        let cofre = crate::segredos::Cofre::abrir(&self.dados).map_err(|_| falhou())?;
        ler(&mut c, &cofre).map_err(|_| falhou())
    }
}

impl Transporte for Provedores {
    // shortcut: `cancelar` não interrompe uma chamada em curso, como na versão anterior do KOMA (o `fetch`
    // e os programas só têm prazo); passar a matar o pedido quando a fila ganhar pausa.
    fn chamar(
        &self,
        perfil: &Perfil,
        corpo: &Value,
        linguas: Option<&Linguas>,
        _cancelar: &Cancelar,
    ) -> Result<Value, ErroTraducao> {
        // `languages?.source || 'auto'`, `languages?.target || 'pt-br'`.
        let origem = linguas
            .map(|l| l.origem.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("auto");
        let destino = linguas
            .map(|l| l.destino.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("pt-br");
        let rede = &*self.rede;
        match perfil.provedor.as_str() {
            "google-free" => google::traduzir(
                rede,
                corpo,
                origem,
                destino,
                &google::ESPERAS,
                google::INTERVALO,
            ),
            "deepl-free" => {
                let chave = self.chave(|c, cofre| chaves::chave_deepl(c, cofre))?;
                deepl::traduzir(rede, corpo, origem, destino, &deepl::ESPERAS, &chave)
            }
            "openrouter" => {
                let chave = self.chave(chaves::chave_openrouter)?;
                openrouter::traduzir(rede, corpo, &chave)
            }
            "claude-code" => claude_code::traduzir(&assinaturas::binario_claude(), perfil, corpo),
            "chatgpt-codex" => codex::traduzir(&assinaturas::binario_codex(), perfil, corpo),
            _ => cofre::pedir(perfil, corpo),
        }
    }
}

// ------------------------------------------------------- comuns aos tradutores

/// Erro que não é `TranslationError` (JSON quebrado, campo do tipo errado): o motor do KOMA
/// atual o troca por este, sem o prefixo "Adaptação (...)". O motor deve repassá-lo como está.
pub(super) fn falhou() -> ErroTraducao {
    ErroTraducao::novo(
        "provider_failed",
        "A chamada pelo cofre falhou. Nenhuma tradução foi aplicada.",
        502,
    )
}

/// `String(x || '')`.
pub(super) fn texto_js(v: Option<&Value>) -> String {
    if verdadeiro(v) {
        string_js(v)
    } else {
        String::new()
    }
}

/// `(body.messages || []).map((m) => m.content).join('\n')`.
pub(super) fn texto_usuario(corpo: &Value) -> Result<String, ErroTraducao> {
    let mensagens = corpo.get("messages");
    if !verdadeiro(mensagens) {
        return Ok(String::new());
    }
    let lista = mensagens.and_then(Value::as_array).ok_or_else(falhou)?;
    let partes = lista
        .iter()
        .map(|m| match m {
            Value::Object(o) => match o.get("content") {
                None | Some(Value::Null) => Ok(String::new()),
                Some(Value::String(s)) => Ok(s.clone()),
                Some(Value::Number(_) | Value::Bool(_)) => Ok(texto_js(o.get("content"))),
                Some(_) => Err(falhou()),
            },
            _ => Err(falhou()),
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(partes.join("\n"))
}

/// `response.json()`: decodifica UTF-8 tirando o BOM; JSON quebrado é erro comum.
pub(super) fn ler_json(corpo: &[u8]) -> Result<Value, ErroTraducao> {
    let texto = String::from_utf8_lossy(corpo);
    serde_json::from_str(texto.strip_prefix('\u{feff}').unwrap_or(&texto)).map_err(|_| falhou())
}

/// Uma fala do pedido que o motor põe na mensagem (`{lines:[{id,text}], proposal?}`), já
/// preparada como o Google prepara. Comum ao Google e ao DeepL.
pub(super) struct Linha {
    pub id: Option<Value>,
    pub texto: String,
}

pub(super) fn linhas(corpo: &Value, sem_revisao: &str) -> Result<Vec<Linha>, ErroTraducao> {
    let pedido: Value = serde_json::from_str(&texto_usuario(corpo)?).map_err(|_| falhou())?;
    if pedido.is_null() {
        return Err(falhou());
    }
    if verdadeiro(pedido.get("proposal")) {
        return Err(ErroTraducao::novo(
            "unsupported_operation",
            sem_revisao,
            400,
        ));
    }
    pedido
        .get("lines")
        .and_then(Value::as_array)
        .ok_or_else(falhou)?
        .iter()
        .map(|l| {
            let texto = l.get("text").and_then(Value::as_str).ok_or_else(falhou)?;
            Ok(Linha {
                id: l.get("id").cloned(),
                texto: google::preparar(texto),
            })
        })
        .collect()
}

/// `{model, choices:[{finish_reason:'stop', message:{content: JSON.stringify({translations})}}],
/// usage:{}}`, com `needsReview:false` em cada fala.
pub(super) fn resposta_de_linhas(modelo: &str, linhas: &[Linha], textos: Vec<String>) -> Value {
    let traducoes: Vec<Value> = linhas
        .iter()
        .zip(textos)
        .map(|(l, t)| {
            let mut o = Map::new();
            // `id` ausente some do `JSON.stringify`.
            if let Some(id) = &l.id {
                o.insert("id".into(), id.clone());
            }
            o.insert("text".into(), Value::String(t));
            o.insert("needsReview".into(), Value::Bool(false));
            Value::Object(o)
        })
        .collect();
    let conteudo = json_js(&serde_json::json!({ "translations": traducoes }));
    serde_json::json!({
        "model": modelo,
        "choices": [{ "finish_reason": "stop", "message": { "content": conteudo } }],
        "usage": {},
    })
}

/// Pacotes de falas: até `max_linhas` e, depois da primeira, enquanto o total ficar abaixo de
/// `max_letras`. `extra` é o que cada fala soma além do próprio tamanho (1 no Google, 0 no DeepL).
pub(super) fn pacotes(
    linhas: &[Linha],
    max_linhas: usize,
    max_letras: usize,
    extra: usize,
) -> Vec<std::ops::Range<usize>> {
    let mut saida = Vec::new();
    let mut inicio = 0;
    while inicio < linhas.len() {
        let (mut n, mut tamanho) = (0, 0);
        while inicio + n < linhas.len()
            && n < max_linhas
            && (n == 0 || tamanho + tamanho_js(&linhas[inicio + n].texto) < max_letras)
        {
            tamanho += tamanho_js(&linhas[inicio + n].texto) + extra;
            n += 1;
        }
        saida.push(inicio..inicio + n);
        inicio += n;
    }
    saida
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn json_como_o_js() {
        assert_eq!(
            json_js(&json!({"a": 1.0, "b": [2.5, "é\u{1}"]})),
            r#"{"a":1,"b":[2.5,"é\u0001"]}"#
        );
        assert_eq!(
            json_js(&json!({"b": 1e21, "10": 1.5e-7, "a": -0.0, "2": null, "01": 1})),
            r#"{"2":null,"10":1.5e-7,"b":1e+21,"a":0,"01":1}"#
        );
        assert_eq!(texto_js(Some(&json!({"a": 1}))), "[object Object]");
        assert_eq!(texto_js(Some(&json!([1, null, "x"]))), "1,,x");
    }

    #[test]
    fn texto_do_usuario() {
        assert_eq!(texto_usuario(&json!({})).unwrap(), "");
        assert_eq!(
            texto_usuario(
                &json!({"messages": [{"content": "a"}, {"role": "x"}, {"content": 2.0}]})
            )
            .unwrap(),
            "a\n\n2"
        );
        assert_eq!(texto_usuario(&json!({"messages": {"a": 1}})), Err(falhou()));
        assert_eq!(texto_usuario(&json!({"messages": [null]})), Err(falhou()));
    }

    #[test]
    fn verdade_do_js() {
        for v in [json!(0), json!(""), json!(null), json!(false), json!(0.0)] {
            assert!(!verdadeiro(Some(&v)), "{v}");
        }
        for v in [json!(1), json!("0"), json!([]), json!({}), json!(true)] {
            assert!(verdadeiro(Some(&v)), "{v}");
        }
    }

    #[test]
    fn pacotes_no_limite() {
        let l = |n: usize| Linha {
            id: None,
            texto: "x".repeat(n),
        };
        // Google: 3 + 1 + 3 + 1 = 8; a terceira (8 + 3 = 11) não cabe em 10.
        let v = vec![l(3), l(3), l(3), l(20)];
        assert_eq!(pacotes(&v, 120, 10, 1), vec![0..2, 2..3, 3..4]);
        // DeepL soma só o tamanho: 3 + 3 = 6, 6 + 3 = 9 < 10 cabe.
        assert_eq!(pacotes(&v, 50, 10, 0), vec![0..3, 3..4]);
        assert_eq!(pacotes(&v, 2, 1000, 0), vec![0..2, 2..4]);
        assert!(pacotes(&[], 2, 10, 0).is_empty());
    }
}
