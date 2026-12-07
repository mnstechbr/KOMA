//! O motor (`ContextualTranslation`): validação, fila (32 esperando, 4 em paralelo depois do
//! primeiro sucesso), cortes, etapas adaptação/revisão, checagem das respostas e checkpoints.
//! Parte H. Contrato: `spec-translation.md` §3.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use base64::Engine as _;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Map, Value, json};

use super::json_js::{self, chaves, sha256_hex, stringify};
use super::linguas::{self, Destino};
use super::prompts;
use super::{Cancelar, ErroTraducao, Linguas, Perfil, Transporte};
use crate::{banco, configuracoes};

/// `waiting >= 32` recusa com `translation_busy`.
pub const MAX_NA_FILA: usize = 32;
/// `PARALLEL_SCENES`.
const EM_PARALELO: usize = 4;

/// `limits`: teto de falas e de tokens de contexto por pedido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limites {
    pub max_linhas: usize,
    pub tokens_contexto: usize,
}

/// `DEFAULT_LIMITS`: um capítulo inteiro costuma caber num pedido.
pub const LIMITES_PADRAO: Limites = Limites {
    max_linhas: 400,
    tokens_contexto: 60_000,
};

/// `{translations, flagged, skipped, steps, promptVersion}`.
#[derive(Debug, Clone, PartialEq)]
pub struct Resultado {
    /// Uma por texto de entrada (vazia quando o tradutor pulou a fala).
    pub traducoes: Vec<String>,
    /// Índices marcados para revisão, em ordem.
    pub marcadas: Vec<usize>,
    /// Índices pulados, em ordem.
    pub puladas: Vec<usize>,
    /// `{stage, provider, requestedModel, actualModel, durationMs, usage}` na ordem do bridge.
    pub etapas: Vec<Value>,
    /// `prompts::VERSAO`.
    pub versao_prompt: &'static str,
}

/// Um recorte de página para `ler_imagens`: o PNG e o que o OCR leu nele.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorte {
    pub png: Vec<u8>,
    pub ocr: String,
}

/// `{source, text, skip}` de `readImages`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LidoNaImagem {
    pub origem: String,
    pub texto: String,
    pub pular: bool,
}

#[derive(Default)]
struct Fila {
    /// Chamadas na fila **ou** rodando: sobe na entrada e desce no fim.
    esperando: usize,
    rodando: usize,
    /// Até o primeiro sucesso, uma por vez (o cofre pede cada autorização uma vez só).
    aprovado: bool,
}

/// Um só por processo (o app guarda um `Arc<Tradutor>`): a fila e o `approved` são dele.
pub struct Tradutor {
    dados: PathBuf,
    transporte: Arc<dyn Transporte>,
    limites: Limites,
    fila: Mutex<Fila>,
    vez: Condvar,
}

/// Erro dentro do `try` de cada etapa: `Js` é um `TranslationError`; `Outra` é qualquer outro
/// erro (banco, resposta estranha, transporte com `provider_failed`), que vira `provider_failed`.
enum Falha {
    Js(ErroTraducao),
    Outra,
}

impl Falha {
    /// Fora do `try` não existe a troca por `provider_failed`: a rota responde o erro interno.
    fn fora(self) -> ErroTraducao {
        match self {
            Falha::Js(e) => e,
            Falha::Outra => interno(),
        }
    }
}

/// `readSceneReply` ou o checkpoint lido.
struct Lido {
    linhas: Vec<(usize, String)>,
    marcadas: Vec<usize>,
    puladas: Vec<usize>,
    brancas: Vec<usize>,
    /// `None` é `undefined` (só num checkpoint sem o campo): some do `steps`.
    modelo: Option<Value>,
    uso: Option<Value>,
}

/// O que não muda entre os pedidos de uma chamada de `traduzir`.
struct Chamada<'a> {
    conexao: &'a Connection,
    textos: &'a [String],
    origem: &'a str,
    destino: Destino,
    config: &'a Value,
    assinatura: String,
    glossario: &'a str,
    etapas: Vec<(bool, Perfil)>,
    cancelar: &'a Cancelar,
}

#[derive(Default)]
struct Acumulado {
    traducoes: Vec<String>,
    marcadas: BTreeSet<usize>,
    puladas: BTreeSet<usize>,
    etapas: Vec<Value>,
}

fn erro(codigo: &str, mensagem: &str) -> ErroTraducao {
    ErroTraducao::novo(codigo, mensagem, 400)
}

/// Erro que não é `TranslationError` fora do `try`: a rota responde com esta mensagem.
fn interno() -> ErroTraducao {
    ErroTraducao::novo(
        "internal_error",
        "Erro ao traduzir. Confira o tradutor nas Preferências.",
        500,
    )
}

fn falha_do_cofre() -> ErroTraducao {
    ErroTraducao::novo(
        "provider_failed",
        "A chamada pelo cofre falhou. Nenhuma tradução foi aplicada.",
        502,
    )
}

fn resposta_invalida(mensagem: &str) -> ErroTraducao {
    ErroTraducao::novo("invalid_response", mensagem, 502)
}

fn perfil_de(v: &Value) -> Perfil {
    let campo = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    Perfil {
        provedor: campo("provider"),
        modelo: campo("model"),
        credencial: campo("credentialId"),
    }
}

fn ler_config(c: &Connection) -> Result<Value, Falha> {
    configuracoes::traducao(c).map_err(|_| Falha::Outra)
}

/// `estimateTokens`: CJK e Hangul ~1 token por caractere; o resto ~1 a cada 3 unidades UTF-16.
pub fn estimar_tokens(texto: &str) -> usize {
    let largos = texto
        .chars()
        .filter(|c| {
            matches!(*c as u32,
                0x1100..=0x11FF | 0x3040..=0x30FF | 0x3130..=0x318F | 0x3400..=0x9FFF
                | 0xAC00..=0xD7AF | 0xF900..=0xFAFF)
        })
        .count();
    (largos as f64 + (json_js::tamanho(texto) - largos) as f64 / 3.0).ceil() as usize
}

/// `catalogProvider(id).wire` é `openai` ou `koma-key` (OpenRouter): corpo chat/completions.
// duplicado do catálogo de provedores (campo wire), juntar na mescla
fn formato_chat(provedor: &str) -> bool {
    matches!(
        provedor,
        "deepseek" | "mimo" | "openai" | "zai" | "openrouter"
    )
}

/// A última linha do prompt de sistema: `JSON.stringify({glossary, workGlossary, characterVoices})`.
fn contexto_do_prompt(config: &Value, glossario: &str) -> String {
    let mut m = Map::new();
    for (chave, valor) in [
        ("glossary", config.get("glossary")),
        ("workGlossary", Some(&Value::String(glossario.into()))),
        ("characterVoices", config.get("voices")),
    ] {
        if let Some(v) = valor {
            m.insert(chave.into(), v.clone());
        }
    }
    stringify(&Value::Object(m))
}

/// `requestBody(profile, review, source, settings, maxTokens, user, target, workGlossary)`.
/// `destino` já é o código normalizado.
#[allow(clippy::too_many_arguments)]
pub fn corpo_do_pedido(
    perfil: &Perfil,
    revisao: bool,
    origem: &str,
    config: &Value,
    max_tokens: u64,
    usuario: &str,
    destino: &str,
    glossario: &str,
) -> Value {
    let sistema = prompts::sistema(
        revisao,
        origem,
        linguas::destino_info(destino),
        &contexto_do_prompt(config, glossario),
    );
    if !formato_chat(&perfil.provedor) {
        return json!({
            "model": perfil.modelo,
            "max_tokens": max_tokens,
            "system": format!("{sistema}{}", prompts::SUFIXO_SO_JSON),
            "messages": [{ "role": "user", "content": usuario }],
        });
    }
    let mut corpo = json!({
        "model": perfil.modelo,
        "stream": false,
        "response_format": { "type": "json_object" },
        "messages": [
            { "role": "system", "content": sistema },
            { "role": "user", "content": usuario },
        ],
    });
    let extra = match perfil.provedor.as_str() {
        "openai" => json!({ "max_completion_tokens": max_tokens, "reasoning_effort": "low" }),
        "openrouter" => json!({ "max_tokens": max_tokens, "reasoning": { "enabled": false } }),
        _ => json!({ "max_tokens": max_tokens, "thinking": { "type": "disabled" } }),
    };
    if let (Some(c), Value::Object(e)) = (corpo.as_object_mut(), extra) {
        c.extend(e);
    }
    corpo
}

/// `input + output` quando os dois são números; `undefined` (aqui `null`) no resto.
fn soma(a: Option<&Value>, b: Option<&Value>) -> Value {
    match (a, b) {
        (Some(Value::Number(x)), Some(Value::Number(y))) => x
            .as_f64()
            .zip(y.as_f64())
            .and_then(|(x, y)| serde_json::Number::from_f64(x + y))
            .map_or(Value::Null, Value::Number),
        _ => Value::Null,
    }
}

/// `normalizeReply`: saída das CLIs e Messages da Anthropic viram o formato chat/completions.
/// `None` é o `TypeError` do JS (parte `null` em `content`), que o motor trata como erro genérico.
pub fn normalizar_resposta(resposta: Value) -> Option<Value> {
    let uso = |raiz: &Value| {
        let campo = |k: &str| raiz.get("usage").and_then(|u| u.get(k));
        let (entrada, saida) = (campo("input_tokens"), campo("output_tokens"));
        json!({
            "prompt_tokens": entrada.cloned().unwrap_or(Value::Null),
            "completion_tokens": saida.cloned().unwrap_or(Value::Null),
            "total_tokens": soma(entrada, saida),
        })
    };
    if resposta.get("type").and_then(Value::as_str) == Some("result")
        && let Some(texto) = resposta.get("result").and_then(Value::as_str)
    {
        // `Object.keys(cli.modelUsage || {})[0]`: texto ou lista não vazios dão "0".
        let modelo = match resposta.get("modelUsage") {
            Some(Value::Object(m)) => chaves(m).first().map(|k| Value::String((*k).clone())),
            Some(Value::String(s)) if !s.is_empty() => Some("0".into()),
            Some(Value::Array(a)) if !a.is_empty() => Some("0".into()),
            _ => None,
        };
        return Some(json!({
            "model": modelo.unwrap_or(Value::Null),
            "choices": [{ "finish_reason": "stop", "message": { "content": texto } }],
            "usage": uso(&resposta),
        }));
    }
    let Some(partes) = resposta.get("content").and_then(Value::as_array) else {
        return Some(resposta);
    };
    if partes.iter().any(Value::is_null) {
        return None;
    }
    let texto: String = partes
        .iter()
        .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
        .map(|p| {
            let t = p.get("text");
            if json_js::verdadeiro(t) {
                json_js::texto(t)
            } else {
                String::new()
            }
        })
        .collect();
    let parada = resposta.get("stop_reason");
    let fim = match parada.and_then(Value::as_str) {
        Some("end_turn" | "stop_sequence") => json!("stop"),
        _ => parada.cloned().unwrap_or(Value::Null),
    };
    Some(json!({
        "model": resposta.get("model").cloned().unwrap_or(Value::Null),
        "choices": [{ "finish_reason": fim, "message": { "content": texto } }],
        "usage": uso(&resposta),
    }))
}

/// `number(value)`: inteiro seguro e não negativo, ou `null`.
fn inteiro(v: Option<&Value>) -> Value {
    const SEGURO: f64 = 9_007_199_254_740_991.0;
    match v.and_then(Value::as_f64) {
        Some(f) if f.fract() == 0.0 && (0.0..=SEGURO).contains(&f) => Value::from(f as u64),
        _ => Value::Null,
    }
}

/// `^[a-zA-Z0-9._:/-]{1,128}$`.
fn modelo_aceito(m: &str) -> bool {
    (1..=128).contains(&m.len())
        && m.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
}

/// `item.id` depois de `"3"` virar 3; `None` quando não é número.
fn id_do_item(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse().ok()
        }
        _ => None,
    }
}

/// `choices[0]` (lista ou objeto com a chave "0").
fn primeira_escolha(raiz: &Value) -> Option<&Value> {
    match raiz.get("choices") {
        Some(Value::Array(a)) => a.first(),
        Some(Value::Object(m)) => m.get("0"),
        _ => None,
    }
}

fn pulado(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(true))) || v.and_then(Value::as_str) == Some("true")
}

/// `readSceneReply(payload, expectedIds, allowBlank)`.
fn ler_resposta(raiz: &Value, ids: &[usize], permitir_branco: bool) -> Result<Lido, ErroTraducao> {
    let conteudo = primeira_escolha(raiz)
        .filter(|e| e.get("finish_reason").and_then(Value::as_str) == Some("stop"))
        .and_then(|e| e.get("message")?.get("content")?.as_str())
        .ok_or_else(|| {
            ErroTraducao::novo(
                "incomplete_response",
                "O modelo não concluiu todas as falas. Reduza o lote ou revise o limite do modelo.",
                502,
            )
        })?;
    // Alguns modelos embrulham o JSON em bloco de código mesmo quando pedido puro.
    let mut texto = json_js::trim(conteudo);
    if let Some(resto) = texto.strip_prefix("```") {
        let resto = match resto.get(..4) {
            Some(p) if p.eq_ignore_ascii_case("json") => &resto[4..],
            _ => resto,
        };
        texto = resto.trim_start_matches(json_js::branco);
    }
    if let Some(resto) = texto.strip_suffix("```") {
        texto = resto.trim_end_matches(json_js::branco);
    }
    // shortcut: o serde_json recusa surrogate solto ("\ud800") e mais de 128 níveis, que o
    // JSON.parse aceita; o lote cai em `invalid_response` e é cortado ao meio. Raro em OCR.
    let dados: Value = serde_json::from_str(texto).map_err(|_| {
        resposta_invalida("O modelo não retornou a estrutura de tradução esperada.")
    })?;
    let itens = dados
        .get("translations")
        .and_then(Value::as_array)
        .filter(|a| a.len() == ids.len())
        .ok_or_else(|| {
            resposta_invalida("O modelo omitiu ou acrescentou falas. A tradução não foi aplicada.")
        })?;
    let alterada = || {
        resposta_invalida("O modelo alterou a identificação das falas ou retornou texto inválido.")
    };
    let mut linhas: Vec<Option<String>> = vec![None; ids.len()];
    let (mut marcadas, mut puladas, mut brancas) = (Vec::new(), Vec::new(), Vec::new());
    for item in itens {
        // Lista também é objeto no JS; o `id` dela é `undefined`.
        let objeto = item.is_object() || item.is_array();
        let posicao =
            id_do_item(item.get("id")).and_then(|id| ids.iter().position(|&i| i as f64 == id));
        let pular = pulado(item.get("skip"));
        let texto = match item.get("text") {
            Some(Value::String(s)) => Some(s.as_str()),
            None | Some(Value::Null) if pular => Some(""),
            _ => None,
        };
        // Na revisão, fala devolvida vazia (sem "skip") mantém a proposta.
        if permitir_branco
            && objeto
            && !pular
            && texto.is_none_or(|t| json_js::trim(t).is_empty())
            && let Some(p) = posicao.filter(|&p| linhas[p].is_none())
        {
            brancas.push(ids[p]);
            linhas[p] = Some(String::new());
            continue;
        }
        let revisar = item.get("needsReview");
        let (Some(p), Some(texto)) = (posicao.filter(|_| objeto), texto) else {
            return Err(alterada());
        };
        if linhas[p].is_some()
            || (!pular && json_js::trim(texto).is_empty())
            || json_js::tamanho(texto) > 10_000
            || revisar.is_some_and(|v| !v.is_boolean())
        {
            return Err(alterada());
        }
        if pular {
            puladas.push(ids[p]);
            linhas[p] = Some(String::new());
            continue;
        }
        if revisar == Some(&Value::Bool(true)) {
            marcadas.push(ids[p]);
        }
        linhas[p] = Some(json_js::trim(texto).to_string());
    }
    let modelo = raiz
        .get("model")
        .and_then(Value::as_str)
        .filter(|m| modelo_aceito(m))
        .map_or(Value::Null, |m| Value::String(m.into()));
    let uso = |k: &str| inteiro(raiz.get("usage").and_then(|u| u.get(k)));
    Ok(Lido {
        linhas: ids
            .iter()
            .zip(linhas)
            .map(|(&id, t)| (id, t.unwrap_or_default()))
            .collect(),
        marcadas,
        puladas,
        brancas,
        modelo: Some(modelo),
        uso: Some(json!({
            "inputTokens": uso("prompt_tokens"),
            "outputTokens": uso("completion_tokens"),
            "totalTokens": uso("total_tokens"),
        })),
    })
}

/// O checkpoint como o JS o espalha sobre `{flagged:[], skipped:[], blank:[]}`.
// shortcut: checkpoint fora do formato gravado pelo motor (ou com id fora do lote) vira
// `provider_failed`; no JS quebraria mais adiante. Só acontece com a tabela editada à mão.
fn ler_checkpoint(salvo: &str, total: usize) -> Option<Lido> {
    let v: Value = serde_json::from_str(salvo).ok()?;
    let id = |x: &Value| x.as_u64().map(|u| u as usize).filter(|&i| i < total);
    let lista = |k: &str| -> Option<Vec<usize>> {
        match v.get(k) {
            None => Some(Vec::new()),
            Some(Value::Array(a)) => a.iter().map(id).collect(),
            _ => None,
        }
    };
    let linhas = v
        .get("lines")?
        .as_array()?
        .iter()
        .map(|l| Some((id(l.get("id")?)?, l.get("text")?.as_str()?.to_string())))
        .collect::<Option<Vec<_>>>()?;
    Some(Lido {
        linhas,
        marcadas: lista("flagged")?,
        puladas: lista("skipped")?,
        brancas: lista("blank")?,
        modelo: v.get("model").cloned(),
        uso: v.get("usage").cloned(),
    })
}

/// Conteúdo gravado no checkpoint: o resultado inteiro de `readSceneReply`.
fn gravavel(lido: &Lido) -> String {
    let linhas: Vec<Value> = lido
        .linhas
        .iter()
        .map(|(id, t)| json!({ "id": id, "text": t }))
        .collect();
    stringify(&json!({
        "lines": linhas,
        "flagged": lido.marcadas,
        "skipped": lido.puladas,
        "blank": lido.brancas,
        "model": lido.modelo.clone().unwrap_or(Value::Null),
        "usage": lido.uso.clone().unwrap_or(Value::Null),
    }))
}

/// `Number(valor)` do JS.
// shortcut: texto em hexadecimal, octal ou binário ("0x1") vira NaN; o JS converte. Só importa
// se um modelo devolver id assim na leitura por imagem.
fn numero_js(v: Option<&Value>) -> f64 {
    let de_texto = |s: &str| -> f64 {
        match json_js::trim(s) {
            "" => 0.0,
            "Infinity" | "+Infinity" => f64::INFINITY,
            "-Infinity" => f64::NEG_INFINITY,
            s if s
                .bytes()
                .all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b)) =>
            {
                s.parse().unwrap_or(f64::NAN)
            }
            _ => f64::NAN,
        }
    };
    match v {
        None | Some(Value::Object(_)) => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => de_texto(s),
        Some(lista @ Value::Array(_)) => de_texto(&json_js::texto(Some(lista))),
    }
}

/// Vez na fila: devolve o lugar ao cair (fim normal, erro ou pânico).
struct Vez<'a>(&'a Tradutor);

impl Drop for Vez<'_> {
    fn drop(&mut self) {
        let mut fila = self.0.trancar();
        fila.esperando -= 1;
        fila.rodando -= 1;
        // Acorda todos; cada um confere o limite de novo (não é FIFO, como no JS).
        self.0.vez.notify_all();
    }
}

impl Tradutor {
    /// `dados` é a pasta da biblioteca: cada chamada abre a própria conexão
    /// (`banco::abrir`) para ler as configurações e os checkpoints.
    pub fn novo(dados: &Path, transporte: Arc<dyn Transporte>) -> Self {
        Self {
            dados: dados.to_path_buf(),
            transporte,
            limites: LIMITES_PADRAO,
            fila: Mutex::new(Fila::default()),
            vez: Condvar::new(),
        }
    }

    /// Outros limites de corte (`dependencies.limits`), usados nos testes.
    pub fn com_limites(mut self, limites: Limites) -> Self {
        self.limites = limites;
        self
    }

    fn trancar(&self) -> MutexGuard<'_, Fila> {
        self.fila.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Entra na fila: recusa com 32 dentro; espera enquanto o limite de execução estiver cheio.
    fn entrar(&self, um_por_vez: bool) -> Result<Vez<'_>, ErroTraducao> {
        let mut fila = self.trancar();
        if fila.esperando >= MAX_NA_FILA {
            return Err(ErroTraducao::novo(
                "translation_busy",
                "Há outras páginas aguardando tradução. Tente novamente depois.",
                429,
            ));
        }
        fila.esperando += 1;
        loop {
            let limite = if fila.aprovado && !um_por_vez {
                EM_PARALELO
            } else {
                1
            };
            if fila.rodando < limite {
                break;
            }
            fila = self.vez.wait(fila).unwrap_or_else(PoisonError::into_inner);
        }
        fila.rodando += 1;
        Ok(Vez(self))
    }

    /// `translate(texts, source, target, workGlossary?)`.
    pub fn traduzir(
        &self,
        textos: &[String],
        origem: &str,
        destino: &str,
        glossario_da_obra: Option<&str>,
        cancelar: &Cancelar,
    ) -> Result<Resultado, ErroTraducao> {
        if !linguas::origem_valida(origem) {
            return Err(erro(
                "unsupported_language",
                "Informe um código de idioma de origem válido.",
            ));
        }
        let alvo = destino.to_lowercase();
        if alvo != "pt" && !linguas::e_destino(&alvo) {
            return Err(erro(
                "unsupported_language",
                "Idioma de destino não suportado.",
            ));
        }
        if textos.len() > 300
            || textos
                .iter()
                .any(|t| json_js::trim(t).is_empty() || json_js::tamanho(t) > 5000)
        {
            return Err(erro(
                "invalid_scene",
                "Envie até 300 falas, com até 5.000 caracteres cada.",
            ));
        }
        let conexao = banco::abrir(&self.dados).map_err(|_| interno())?;
        let config = ler_config(&conexao).map_err(Falha::fora)?;
        if config["enabled"] != json!(true) {
            return Err(erro(
                "not_configured",
                "Configure e ative a tradução pelo KPassword nas preferências.",
            ));
        }
        let traducao = perfil_de(&config["translation"]);
        let mut etapas = vec![(false, traducao.clone())];
        if config["review"]["enabled"] == json!(true) {
            etapas.push((true, perfil_de(&config["review"])));
        }
        let chamada = Chamada {
            conexao: &conexao,
            textos,
            origem,
            destino: linguas::destino_info(&alvo),
            config: &config,
            assinatura: stringify(&config),
            glossario: glossario_da_obra.unwrap_or(""),
            etapas,
            cancelar,
        };
        chamada.conferir(&traducao).map_err(Falha::fora)?;
        // O plano grátis do GLM Flash (Z.ai) atende um pedido de cada vez.
        let um_por_vez = chamada
            .etapas
            .iter()
            .any(|(_, p)| p.provedor == "zai" && p.modelo.to_ascii_lowercase().contains("flash"));
        let _vez = self.entrar(um_por_vez)?;
        let mut feito = Acumulado {
            traducoes: vec![String::new(); textos.len()],
            ..Acumulado::default()
        };
        for faixa in self.cortes(&chamada) {
            self.rodar(&chamada, faixa, &mut feito)?;
        }
        self.trancar().aprovado = true;
        Ok(Resultado {
            traducoes: feito.traducoes,
            marcadas: feito.marcadas.into_iter().collect(),
            puladas: feito.puladas.into_iter().collect(),
            etapas: feito.etapas,
            versao_prompt: prompts::VERSAO,
        })
    }

    /// Os lotes: até `max_linhas` falas e, como a revisão leva original e proposta (~2,4× as
    /// falas), até caber em `tokens_contexto` junto com o prompt de revisão.
    fn cortes(&self, chamada: &Chamada) -> Vec<Range<usize>> {
        let sistema = prompts::sistema(
            true,
            chamada.origem,
            chamada.destino,
            &contexto_do_prompt(chamada.config, chamada.glossario),
        );
        cortar(chamada.textos, self.limites, estimar_tokens(&sistema) + 400)
    }

    /// `run(lines)`: adaptação e, se ligada, revisão de um lote; lote mal respondido na adaptação
    /// é cortado ao meio e tentado de novo.
    fn rodar(
        &self,
        chamada: &Chamada,
        faixa: Range<usize>,
        feito: &mut Acumulado,
    ) -> Result<(), ErroTraducao> {
        let textos = chamada.textos;
        let (primeiro, ultimo) = (faixa.start, faixa.end - 1);
        let item = |id: usize| json!({ "id": id, "text": textos[id] });
        // Contexto: só as falas vizinhas fora do lote.
        let contexto: Vec<Value> = (primeiro.saturating_sub(3)..primeiro)
            .chain(ultimo + 1..(ultimo + 4).min(textos.len()))
            .map(item)
            .collect();
        let linhas: Vec<Value> = faixa.clone().map(item).collect();
        let ids: Vec<usize> = faixa.clone().collect();
        let estimado: usize = faixa.clone().map(|i| estimar_tokens(&textos[i])).sum();
        let saida = tokens_de_saida(estimado, ids.len());
        let mut rascunho: Option<Vec<(usize, String)>> = None;
        let (mut incertas, mut tiradas): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
        for (revisao, perfil) in &chamada.etapas {
            let revisao = *revisao;
            chamada.conferir(perfil).map_err(Falha::fora)?;
            let comeco = Instant::now();
            let mut usuario = Map::new();
            usuario.insert("contextOnly".into(), Value::Array(contexto.clone()));
            usuario.insert("lines".into(), Value::Array(linhas.clone()));
            if let Some(r) = &rascunho {
                let proposta = r
                    .iter()
                    .map(|(id, t)| {
                        if tiradas.contains(id) {
                            json!({ "id": id, "text": t, "skip": true })
                        } else {
                            json!({ "id": id, "text": t })
                        }
                    })
                    .collect();
                usuario.insert("proposal".into(), Value::Array(proposta));
            }
            let corpo = corpo_do_pedido(
                perfil,
                revisao,
                chamada.origem,
                chamada.config,
                saida,
                &stringify(&Value::Object(usuario)),
                chamada.destino.codigo,
                chamada.glossario,
            );
            let chave = sha256_hex(
                stringify(&json!({
                    "signature": chamada.assinatura,
                    "source": chamada.origem,
                    "body": corpo,
                }))
                .as_bytes(),
            );
            let lido = match self.etapa(chamada, perfil, &corpo, &chave, &ids, revisao) {
                Ok(lido) => lido,
                Err(Falha::Js(e)) if malformada(&e) && !revisao && ids.len() > 1 => {
                    let meio = primeiro + ids.len().div_ceil(2);
                    self.rodar(chamada, primeiro..meio, feito)?;
                    return self.rodar(chamada, meio..faixa.end, feito);
                }
                // Revisão mal formatada não invalida a adaptação já válida.
                Err(Falha::Js(e)) if malformada(&e) && revisao && rascunho.is_some() => {
                    incertas = rascunho.iter().flatten().map(|(id, _)| *id).collect();
                    break;
                }
                Err(Falha::Js(e)) => {
                    let nome = if revisao { "Revisão" } else { "Adaptação" };
                    let mensagem = format!(
                        "{nome} ({} / {}): {}",
                        perfil.provedor, perfil.modelo, e.mensagem
                    );
                    return Err(ErroTraducao::novo(&e.codigo, &mensagem, e.status));
                }
                Err(Falha::Outra) => return Err(falha_do_cofre()),
            };
            // Revogação durante a chamada impede aplicar o resultado.
            chamada.conferir(perfil).map_err(Falha::fora)?;
            let mut passo = Map::new();
            let estagio = if revisao { "review" } else { "adaptation" };
            passo.insert("stage".into(), json!(estagio));
            passo.insert("provider".into(), json!(perfil.provedor));
            passo.insert("requestedModel".into(), json!(perfil.modelo));
            if let Some(m) = &lido.modelo {
                passo.insert("actualModel".into(), m.clone());
            }
            let ms = comeco.elapsed().as_millis() as u64;
            passo.insert("durationMs".into(), json!(ms));
            if let Some(u) = &lido.uso {
                passo.insert("usage".into(), u.clone());
            }
            feito.etapas.push(Value::Object(passo));
            // Revisão que deixou uma fala em branco: vale a proposta para essa fala.
            rascunho = Some(match rascunho.take() {
                Some(antes) if !lido.brancas.is_empty() => lido
                    .linhas
                    .into_iter()
                    .map(|linha| {
                        if lido.brancas.contains(&linha.0) {
                            antes
                                .iter()
                                .find(|a| a.0 == linha.0)
                                .cloned()
                                .unwrap_or(linha)
                        } else {
                            linha
                        }
                    })
                    .collect(),
                _ => lido.linhas,
            });
            incertas = lido.marcadas;
            tiradas = lido.puladas;
        }
        for (id, texto) in rascunho.into_iter().flatten() {
            feito.traducoes[id] = texto;
        }
        feito.marcadas.extend(incertas);
        feito.puladas.extend(tiradas);
        Ok(())
    }

    /// O `try` de cada etapa: checkpoint ou chamada, checagem e gravação do checkpoint.
    fn etapa(
        &self,
        chamada: &Chamada,
        perfil: &Perfil,
        corpo: &Value,
        chave: &str,
        ids: &[usize],
        revisao: bool,
    ) -> Result<Lido, Falha> {
        let salvo: Option<String> = chamada
            .conexao
            .query_row(
                "SELECT result_json FROM translation_checkpoints WHERE cache_key=?",
                [chave],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| Falha::Outra)?
            .filter(|s: &String| !s.is_empty());
        let lido = match &salvo {
            Some(s) => ler_checkpoint(s, chamada.textos.len()).ok_or(Falha::Outra)?,
            None => {
                let linguas = Linguas {
                    origem: chamada.origem.into(),
                    destino: chamada.destino.codigo.into(),
                };
                let resposta = self
                    .transporte
                    .chamar(perfil, corpo, Some(&linguas), chamada.cancelar)
                    .map_err(erro_do_transporte)?;
                let normal = normalizar_resposta(resposta).ok_or(Falha::Outra)?;
                ler_resposta(&normal, ids, revisao).map_err(Falha::Js)?
            }
        };
        chamada.conferir(perfil)?;
        if salvo.is_none() {
            chamada
                .conexao
                .execute(
                    "INSERT OR REPLACE INTO translation_checkpoints VALUES(?,?)",
                    [chave, &gravavel(&lido)],
                )
                .map_err(|_| Falha::Outra)?;
        }
        Ok(lido)
    }

    /// `readImages(items, source, target, workGlossary)`: lê na imagem as falas que o OCR leu mal
    /// e traduz de uma vez. `None` quando o tradutor não aceita imagem (fica a leitura do OCR).
    /// Não passa pela fila nem pela checagem das preferências (§7.14).
    pub fn ler_imagens(
        &self,
        itens: &[Recorte],
        origem: &str,
        destino: &str,
        glossario_da_obra: &str,
        cancelar: &Cancelar,
    ) -> Result<Option<Vec<LidoNaImagem>>, ErroTraducao> {
        let conexao = banco::abrir(&self.dados).map_err(|_| interno())?;
        let config = ler_config(&conexao).map_err(Falha::fora)?;
        let perfil = perfil_de(&config["translation"]);
        if !json_js::verdadeiro(config.get("enabled"))
            || !json_js::verdadeiro(config["consent"].get(&perfil.provedor))
            || !["chatgpt-codex", "claude-code", "openrouter"].contains(&perfil.provedor.as_str())
            || itens.is_empty()
        {
            return Ok(None);
        }
        let info = linguas::destino_info(destino);
        let sistema = prompts::visao(info.curto, glossario_da_obra);
        let pedidos: Vec<Value> = itens
            .iter()
            .enumerate()
            .map(|(id, i)| json!({ "id": id, "ocr": i.ocr }))
            .collect();
        let usuario = stringify(&json!({ "items": pedidos }));
        let base64 = |png: &[u8]| base64::engine::general_purpose::STANDARD.encode(png);
        let corpo = if perfil.provedor == "openrouter" {
            let mut conteudo = vec![json!({ "type": "text", "text": usuario })];
            conteudo.extend(itens.iter().map(|i| {
                let url = format!("data:image/png;base64,{}", base64(&i.png));
                json!({ "type": "image_url", "image_url": { "url": url } })
            }));
            json!({
                "model": perfil.modelo,
                "stream": false,
                "max_tokens": 4000,
                "reasoning": { "enabled": false },
                "response_format": { "type": "json_object" },
                "messages": [
                    { "role": "system", "content": sistema },
                    { "role": "user", "content": conteudo },
                ],
            })
        } else {
            // As CLIs recebem as imagens em base64 (no JS eram Buffers); quem grava os arquivos
            // temporários é o tradutor da CLI.
            let imagens: Vec<String> = itens.iter().map(|i| base64(&i.png)).collect();
            json!({
                "model": perfil.modelo,
                "max_tokens": 4000,
                "system": sistema,
                "messages": [{ "role": "user", "content": usuario }],
                "images": imagens,
            })
        };
        let linguas = Linguas {
            origem: origem.into(),
            destino: info.codigo.into(),
        };
        let resposta = self
            .transporte
            .chamar(&perfil, &corpo, Some(&linguas), cancelar)?;
        Ok(Some(ler_itens_da_imagem(resposta, itens.len())?))
    }
}

/// O corte em lotes, separado para os testes de tabela.
fn cortar(textos: &[String], limites: Limites, fixo: usize) -> Vec<Range<usize>> {
    let fixo = fixo as f64;
    let mut cortes = Vec::new();
    let mut inicio = 0;
    while inicio < textos.len() {
        let (mut fim, mut tokens) = (inicio, 0usize);
        while fim < textos.len() && fim - inicio < limites.max_linhas {
            let proxima = estimar_tokens(&textos[fim]) + 12;
            if fim > inicio
                && fixo + (tokens + proxima) as f64 * 2.4 > limites.tokens_contexto as f64
            {
                break;
            }
            tokens += proxima;
            fim += 1;
        }
        cortes.push(inicio..fim);
        inicio = fim;
    }
    cortes
}

/// `outputTokens`: ~1,6× a entrada mais folga por fala, entre 1024 e 32000.
pub fn tokens_de_saida(estimado: usize, falas: usize) -> u64 {
    (estimado as f64 * 1.6 + (falas * 24) as f64 + 256.0)
        .ceil()
        .clamp(1024.0, 32000.0) as u64
}

/// A resposta de `readImages`: `{items:[{id, source, text, skip}]}` no meio do texto.
// shortcut: todo erro de leitura da resposta (no JS um `Error` comum, que o chamador pega) vira
// `invalid_response`; o chamador de visão só precisa saber que falhou.
fn ler_itens_da_imagem(resposta: Value, total: usize) -> Result<Vec<LidoNaImagem>, ErroTraducao> {
    let ruim = || resposta_invalida("O modelo não retornou a estrutura de tradução esperada.");
    let normal = normalizar_resposta(resposta)
        .filter(|n| !n.is_null())
        .ok_or_else(ruim)?;
    let conteudo = match primeira_escolha(&normal).and_then(|e| e.get("message")?.get("content")) {
        Some(Value::String(s)) => s.as_str(),
        v if !json_js::verdadeiro(v) => "",
        _ => return Err(ruim()),
    };
    let (Some(abre), Some(fecha)) = (conteudo.find('{'), conteudo.rfind('}')) else {
        return Err(ruim());
    };
    let lido: Value = conteudo
        .get(abre..=fecha)
        .and_then(|j| serde_json::from_str(j).ok())
        .ok_or_else(ruim)?;
    let entradas: &[Value] = match lido.get("items") {
        None | Some(Value::Null) => &[],
        Some(Value::Array(a)) => a,
        Some(_) => return Err(ruim()),
    };
    let mut saida = Vec::with_capacity(total);
    for id in 0..total {
        let mut achado = None;
        for entrada in entradas {
            if entrada.is_null() {
                return Err(ruim());
            }
            if numero_js(entrada.get("id")) == id as f64 {
                achado = Some(entrada);
                break;
            }
        }
        let campo = |k: &str| achado.and_then(|a| a.get(k));
        let texto_de = |k: &str| {
            if json_js::verdadeiro(campo(k)) {
                json_js::trim(&json_js::texto(campo(k))).to_string()
            } else {
                String::new()
            }
        };
        let pular = pulado(campo("skip"));
        saida.push(LidoNaImagem {
            origem: texto_de("source"),
            texto: if pular {
                String::new()
            } else {
                texto_de("text")
            },
            pular: pular || !json_js::verdadeiro(campo("text")),
        });
    }
    Ok(saida)
}

impl Chamada<'_> {
    /// `check(profile)`: preferências iguais às do começo e envio liberado para o provedor.
    fn conferir(&self, perfil: &Perfil) -> Result<(), Falha> {
        let atual = ler_config(self.conexao)?;
        if stringify(&atual) != self.assinatura {
            return Err(Falha::Js(ErroTraducao::novo(
                "settings_changed",
                "As preferências mudaram durante o processamento. Inicie novamente.",
                409,
            )));
        }
        if !json_js::verdadeiro(atual["consent"].get(&perfil.provedor)) {
            return Err(Falha::Js(ErroTraducao::novo(
                "consent_required",
                "O envio ao provedor está bloqueado nas preferências.",
                403,
            )));
        }
        Ok(())
    }
}

fn malformada(e: &ErroTraducao) -> bool {
    e.codigo == "invalid_response" || e.codigo == "incomplete_response"
}

/// O transporte só devolve `ErroTraducao`; `provider_failed` marca o erro que no JS não era
/// `TranslationError` (rede, processo), e o motor troca pela mensagem genérica sem prefixo.
fn erro_do_transporte(e: ErroTraducao) -> Falha {
    if e.codigo == "provider_failed" {
        Falha::Outra
    } else {
        Falha::Js(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resposta(conteudo: &str) -> Value {
        json!({ "choices": [{ "finish_reason": "stop", "message": { "content": conteudo } }] })
    }

    #[test]
    fn estima_tokens_como_o_js() {
        assert_eq!(estimar_tokens(""), 0);
        assert_eq!(estimar_tokens("abcd"), 2);
        assert_eq!(estimar_tokens("안녕하세요"), 5);
        assert_eq!(estimar_tokens("日本ab"), 3);
        // Emoji fora do BMP conta 2 unidades UTF-16.
        assert_eq!(estimar_tokens("😀"), 1);
        assert_eq!(tokens_de_saida(10, 2), 1024);
        assert_eq!(tokens_de_saida(100_000, 1), 32000);
    }

    #[test]
    fn corta_por_linhas_e_por_tokens() {
        let textos: Vec<String> = (0..10).map(|_| "a".repeat(30)).collect();
        let poucas = Limites {
            max_linhas: 4,
            tokens_contexto: 60_000,
        };
        assert_eq!(cortar(&textos, poucas, 100), vec![0..4, 4..8, 8..10]);
        // Cada fala: 10 + 12 = 22 tokens; 100 + 22·n·2,4 ≤ 200 cabe n = 1.
        let apertado = Limites {
            max_linhas: 400,
            tokens_contexto: 200,
        };
        assert_eq!(cortar(&textos, apertado, 100).len(), 10);
        // A primeira fala entra mesmo sem caber.
        assert_eq!(cortar(&textos[..1], apertado, 10_000), vec![0..1]);
    }

    #[test]
    fn le_resposta_com_id_em_texto_skip_e_cerca() {
        let r = resposta(
            "```JSON\n{\"translations\":[{\"id\":\"3\",\"text\":\" Oi \",\"needsReview\":true},{\"id\":4,\"skip\":\"true\"}]}\n```",
        );
        let lido = ler_resposta(&r, &[3, 4], false).unwrap();
        assert_eq!(lido.linhas, vec![(3, "Oi".into()), (4, String::new())]);
        assert_eq!(
            (lido.marcadas.clone(), lido.puladas.clone()),
            (vec![3], vec![4])
        );
        assert_eq!(
            gravavel(&lido),
            r#"{"lines":[{"id":3,"text":"Oi"},{"id":4,"text":""}],"flagged":[3],"skipped":[4],"blank":[],"model":null,"usage":{"inputTokens":null,"outputTokens":null,"totalTokens":null}}"#
        );
    }

    #[test]
    fn le_resposta_recusa_e_aceita_branco_na_revisao() {
        let codigo = |r: &Value, revisao| ler_resposta(r, &[0], revisao).err().unwrap();
        let branca = resposta(r#"{"translations":[{"id":0,"text":"  "}]}"#);
        assert_eq!(codigo(&branca, false).codigo, "invalid_response");
        assert_eq!(ler_resposta(&branca, &[0], true).unwrap().brancas, vec![0]);
        let longa =
            json!({ "choices": [{ "finish_reason": "length", "message": { "content": "{}" } }] });
        assert_eq!(codigo(&longa, false).codigo, "incomplete_response");
        let falta = resposta(r#"{"translations":[]}"#);
        assert!(codigo(&falta, false).mensagem.contains("omitiu"));
        let revisar = resposta(r#"{"translations":[{"id":0,"text":"a","needsReview":"sim"}]}"#);
        assert!(codigo(&revisar, false).mensagem.contains("alterou"));
        let lista = resposta(r#"{"translations":[[0]]}"#);
        assert!(codigo(&lista, true).mensagem.contains("alterou"));
    }

    #[test]
    fn checkpoint_volta_igual() {
        let r = resposta(r#"{"translations":[{"id":1,"text":"x"}]}"#);
        let lido = ler_resposta(&r, &[1], false).unwrap();
        let de_novo = ler_checkpoint(&gravavel(&lido), 2).unwrap();
        assert_eq!(gravavel(&de_novo), gravavel(&lido));
        assert!(ler_checkpoint(&gravavel(&lido), 1).is_none());
        let sem_campos = ler_checkpoint(r#"{"lines":[{"id":0,"text":"y"}]}"#, 1).unwrap();
        assert_eq!((sem_campos.modelo, sem_campos.uso), (None, None));
    }

    #[test]
    fn normaliza_messages_e_cli() {
        let a = normalizar_resposta(json!({
            "model": "claude-x", "stop_reason": "max_tokens",
            "content": [{ "type": "text", "text": "{" }, { "type": "tool" }, { "type": "text", "text": 5 }],
            "usage": { "input_tokens": 3, "output_tokens": 4 },
        }))
        .unwrap();
        assert_eq!(a["choices"][0]["finish_reason"], "max_tokens");
        assert_eq!(a["choices"][0]["message"]["content"], "{5");
        assert_eq!(inteiro(Some(&a["usage"]["total_tokens"])), json!(7));
        assert!(normalizar_resposta(json!({ "content": [null] })).is_none());
        let c = normalizar_resposta(json!({
            "type": "result", "result": "x", "modelUsage": { "opus": {} },
            "usage": { "input_tokens": 1 },
        }))
        .unwrap();
        assert_eq!(c["model"], "opus");
        assert_eq!(c["usage"]["total_tokens"], Value::Null);
        assert_eq!(normalizar_resposta(json!(null)), Some(json!(null)));
    }

    #[test]
    fn le_itens_da_imagem() {
        let r = resposta(
            r#"Aqui: {"items":[{"id":"1","source":" Hi ","text":" Oi "},{"id":0,"skip":"true","text":"x"}]} fim"#,
        );
        let itens = ler_itens_da_imagem(r, 3).unwrap();
        assert_eq!(
            itens[0],
            LidoNaImagem {
                origem: "".into(),
                texto: "".into(),
                pular: true
            }
        );
        assert_eq!(
            itens[1],
            LidoNaImagem {
                origem: "Hi".into(),
                texto: "Oi".into(),
                pular: false
            }
        );
        assert!(itens[2].pular);
        assert!(ler_itens_da_imagem(resposta("sem json"), 1).is_err());
        assert!(ler_itens_da_imagem(resposta(r#"{"items":[null]}"#), 1).is_err());
        assert!(ler_itens_da_imagem(resposta(r#"{"items":5}"#), 1).is_err());
        assert!(ler_itens_da_imagem(resposta(r#"{"x":1}"#), 1).unwrap()[0].pular);
    }

    #[test]
    fn numero_como_o_js() {
        assert_eq!(numero_js(Some(&json!(" 2 "))), 2.0);
        assert_eq!(numero_js(Some(&json!(null))), 0.0);
        assert_eq!(numero_js(Some(&json!([1]))), 1.0);
        assert_eq!(numero_js(Some(&json!(true))), 1.0);
        assert!(numero_js(Some(&json!("inf"))).is_nan());
        assert!(numero_js(None).is_nan());
    }

    #[test]
    fn corpos_por_formato() {
        let config = json!({ "glossary": "", "voices": "" });
        let p = |prov: &str| Perfil {
            provedor: prov.into(),
            modelo: "m".into(),
            credencial: String::new(),
        };
        let openai = corpo_do_pedido(&p("openai"), false, "en", &config, 1024, "{}", "pt-br", "");
        assert_eq!(openai["max_completion_tokens"], 1024);
        assert_eq!(openai["reasoning_effort"], "low");
        let zai = corpo_do_pedido(&p("zai"), true, "en", &config, 2000, "{}", "en", "");
        assert_eq!(zai["thinking"]["type"], "disabled");
        let msgs = corpo_do_pedido(
            &p("anthropic"),
            false,
            "ko",
            &config,
            1024,
            "{}",
            "pt-br",
            "",
        );
        assert!(
            msgs["system"]
                .as_str()
                .unwrap()
                .ends_with(prompts::SUFIXO_SO_JSON)
        );
        assert!(msgs.get("response_format").is_none());
    }
}
