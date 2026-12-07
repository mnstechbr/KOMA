//! Preferências guardadas em `kv_store`: idioma, segundo plano (e os avisos de capítulo novo) e a
//! configuração da tradução. Todas gravadas sem validade e lidas direto a cada pedido.

use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Map, Value, json};

use crate::kv;

const IDIOMA: &str = "koma:language:v1";
const SEGUNDO_PLANO: &str = "koma:background:v1";
const AVISOS: &str = "koma:notices:v1";
const TRADUCAO: &str = "koma:translation:kpassword:v1";
const ADULTO: &str = "koma:adult-content:v1";

const IDIOMAS_INTERFACE: [&str; 3] = ["pt-BR", "en", "es"];
const IDIOMAS_DESTINO: [&str; 6] = ["pt-br", "en", "es", "fr", "de", "it"];

/// Lê um valor JSON sem apagar vencidos; JSON quebrado vira `None`, como o `read` da versão anterior do KOMA.
fn ler(c: &Connection, chave: &str) -> rusqlite::Result<Option<Value>> {
    Ok(kv::ler_direto(c, chave)?.and_then(|v| serde_json::from_str(&v).ok()))
}

fn gravar(c: &Connection, chave: &str, valor: &Value) -> rusqlite::Result<()> {
    kv::gravar(c, chave, &valor.to_string(), Some(0))
}

/// `Number.isInteger(v)`: devolve o inteiro, que o JS também grava sem `.0`.
fn inteiro(v: &Value) -> Option<i64> {
    let n = v.as_f64()?;
    (n.fract() == 0.0 && n.abs() < 9.007_199_254_740_992e15).then_some(n as i64)
}

/// Número como o JS o escreveria: `5.0` vira `5`.
pub fn numero_js(n: f64) -> Value {
    inteiro(&json!(n)).map_or_else(|| json!(n), |i| json!(i))
}

/// Valor de uma coluna do SQLite como o better-sqlite3 entrega ao JSON.
fn coluna(v: rusqlite::types::Value) -> Value {
    use rusqlite::types::Value as V;
    match v {
        V::Null | V::Blob(_) => Value::Null,
        V::Integer(i) => json!(i),
        V::Real(f) => numero_js(f),
        V::Text(t) => json!(t),
    }
}

// ---------------------------------------------------------------- idioma

/// `getLanguageSettings`: `{ui, target}`, cada um com o padrão quando falta ou é inválido.
pub fn idioma(c: &Connection) -> rusqlite::Result<Value> {
    let salvo = ler(c, IDIOMA)?;
    let campo = |nome: &str, lista: &[&str], padrao: &str| {
        salvo
            .as_ref()
            .and_then(|v| v.get(nome))
            .and_then(Value::as_str)
            .filter(|s| lista.contains(s))
            .unwrap_or(padrao)
            .to_string()
    };
    Ok(json!({
        "ui": campo("ui", &IDIOMAS_INTERFACE, "pt-BR"),
        "target": campo("target", &IDIOMAS_DESTINO, "pt-br"),
    }))
}

/// Idioma da interface salvo (`pt-BR`, `en` ou `es`), como `getLanguageSettings(db).ui`.
pub fn idioma_da_interface(c: &Connection) -> String {
    idioma(c)
        .ok()
        .and_then(|v| v["ui"].as_str().map(String::from))
        .unwrap_or_else(|| "pt-BR".into())
}

/// Resultado de uma gravação com validação: `Invalido` é 400 com o texto.
#[derive(Debug)]
pub enum Falha {
    Invalido(&'static str),
    Banco(rusqlite::Error),
}

impl From<rusqlite::Error> for Falha {
    fn from(e: rusqlite::Error) -> Self {
        Falha::Banco(e)
    }
}

/// `saveLanguageSettings`. Corpo que não é objeto vale `{}` (nada muda).
pub fn salvar_idioma(c: &mut Connection, corpo: &Value) -> Result<Value, Falha> {
    let vazio = Map::new();
    let item = corpo.as_object().unwrap_or(&vazio);
    let valido = |nome: &str, lista: &[&str]| {
        item.get(nome)
            .is_none_or(|v| v.as_str().is_some_and(|s| lista.contains(&s)))
    };
    if !valido("ui", &IDIOMAS_INTERFACE) {
        return Err(Falha::Invalido("Idioma da interface inválido."));
    }
    if !valido("target", &IDIOMAS_DESTINO) {
        return Err(Falha::Invalido("Idioma de tradução inválido."));
    }
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let atual = idioma(&t)?;
    let novo = json!({
        "ui": item.get("ui").unwrap_or(&atual["ui"]),
        "target": item.get("target").unwrap_or(&atual["target"]),
    });
    gravar(&t, IDIOMA, &novo)?;
    t.commit()?;
    Ok(novo)
}

// ---------------------------------------------------------- segundo plano

fn hora_valida(v: &Value) -> Option<i64> {
    inteiro(v).filter(|h| (0..=23).contains(h))
}

/// `backgroundSettings`: cada campo cai no padrão (`true, false, true, 3`); `checkHour` nulo desliga.
pub fn segundo_plano(c: &Connection) -> rusqlite::Result<Value> {
    let salvo = ler(c, SEGUNDO_PLANO)?.unwrap_or(Value::Null);
    let logico =
        |nome: &str, padrao: bool| salvo.get(nome).and_then(Value::as_bool).unwrap_or(padrao);
    let hora = match salvo.get("checkHour") {
        Some(Value::Null) => Value::Null,
        h => json!(h.and_then(hora_valida).unwrap_or(3)),
    };
    Ok(json!({
        "tray": logico("tray", true),
        "autostart": logico("autostart", false),
        "notify": logico("notify", true),
        "checkHour": hora,
    }))
}

/// A validação do `PUT` antes de gravar: hora presente tem de ser nula ou inteira de 0 a 23.
pub fn hora_aceita(corpo: &Value) -> bool {
    match corpo.get("checkHour") {
        None | Some(Value::Null) => true,
        Some(h) => hora_valida(h).is_some(),
    }
}

/// `saveBackgroundSettings` com o corpo do `PUT` (já validado por [`hora_aceita`]).
pub fn salvar_segundo_plano(c: &mut Connection, corpo: &Value) -> rusqlite::Result<Value> {
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let atual = segundo_plano(&t)?;
    let logico = |nome: &str| {
        corpo
            .get(nome)
            .filter(|v| v.is_boolean())
            .unwrap_or(&atual[nome])
            .clone()
    };
    let hora = match corpo.get("checkHour") {
        Some(Value::Null) => Value::Null,
        h => h
            .and_then(hora_valida)
            .map_or_else(|| atual["checkHour"].clone(), |h| json!(h)),
    };
    let novo = json!({
        "tray": logico("tray"),
        "autostart": logico("autostart"),
        "notify": logico("notify"),
        "checkHour": hora,
    });
    gravar(&t, SEGUNDO_PLANO, &novo)?;
    t.commit()?;
    Ok(novo)
}

// ---------------------------------------------------------------- +18

/// Obras +18 na busca: desligado até o dono ligar (e confirmar a idade) nas preferências.
pub fn adulto(c: &Connection) -> rusqlite::Result<bool> {
    Ok(ler(c, ADULTO)?.and_then(|v| v.get("adult")?.as_bool()) == Some(true))
}

pub fn salvar_adulto(c: &Connection, ligado: bool) -> rusqlite::Result<Value> {
    let v = json!({ "adult": ligado });
    gravar(c, ADULTO, &v)?;
    Ok(v)
}

/// `takeNotices`: capítulos prontos depois da última vez, um aviso por obra. Na primeira chamada
/// só marca o ponto de partida.
pub fn avisos(c: &mut Connection) -> rusqlite::Result<Value> {
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // `if (!state)`: os valores falsos do JS.
    let estado = ler(&t, AVISOS)?.filter(|v| {
        !matches!(v, Value::Null | Value::Bool(false))
            && v.as_f64() != Some(0.0)
            && v.as_str() != Some("")
    });
    let Some(estado) = estado else {
        let maior: i64 = t.query_row(
            "SELECT COALESCE(MAX(id),0) AS id FROM work_chapters",
            [],
            |r| r.get(0),
        )?;
        gravar(&t, AVISOS, &json!({ "baseline": maior, "sent": [] }))?;
        t.commit()?;
        return Ok(json!([]));
    };
    // Onde a versão anterior do KOMA lança exceção (e a rota responde 500), aqui volta um erro.
    let excecao = || rusqlite::Error::InvalidQuery;
    let base = estado.get("baseline");
    // `.all(state.baseline)`: número e texto são ligados como são; ausente ou null vira NULL.
    let base_sql: rusqlite::types::Value = match base {
        None | Some(Value::Null) => rusqlite::types::Value::Null,
        Some(Value::Number(n)) => n.as_i64().map_or_else(
            || rusqlite::types::Value::Real(n.as_f64().unwrap_or(0.0)),
            rusqlite::types::Value::Integer,
        ),
        Some(Value::String(s)) => rusqlite::types::Value::Text(s.clone()),
        Some(_) => return Err(excecao()),
    };
    let mut q = t.prepare(
        "SELECT c.id, c.work_id, c.number, w.title FROM work_chapters c JOIN works w ON w.id=c.work_id
         WHERE c.id > ? AND c.state = 'ready' AND julianday(c.created_at) - julianday(w.created_at) > 1.0/48
         ORDER BY c.work_id, c.position",
    )?;
    let linhas: Vec<(i64, i64, Value, Value)> = q
        .query_map([base_sql], |r| {
            Ok((r.get(0)?, r.get(1)?, coluna(r.get(2)?), coluna(r.get(3)?)))
        })?
        .collect::<Result<_, _>>()?;
    drop(q);
    // `new Set(state.sent)` aceita ausente/null, lista e texto (letra a letra); o resto lança.
    let enviados: Option<Vec<Value>> = match estado.get("sent") {
        None | Some(Value::Null) => None,
        Some(Value::Array(l)) => Some(
            l.iter()
                .map(|v| v.as_f64().map_or_else(|| v.clone(), numero_js))
                .collect(),
        ),
        Some(Value::String(s)) => Some(s.chars().map(|c| json!(c.to_string())).collect()),
        Some(_) => return Err(excecao()),
    };
    let ja = |id: i64| {
        enviados
            .iter()
            .flatten()
            .any(|v| v.as_f64() == Some(id as f64))
    };
    let novos: Vec<_> = linhas.into_iter().filter(|(id, ..)| !ja(*id)).collect();
    if novos.is_empty() {
        return Ok(json!([]));
    }
    // `[...state.sent]` lança quando `sent` falta.
    let mut todos = enviados.ok_or_else(excecao)?;
    let mut lista: Vec<Value> = Vec::new();
    for (id, obra, numero, titulo) in &novos {
        match lista.iter_mut().find(|a| a["workId"] == json!(obra)) {
            Some(a) => a["count"] = json!(a["count"].as_i64().unwrap_or(0) + 1),
            None => lista.push(json!({
                "workId": obra, "chapterId": id, "title": titulo, "number": numero, "count": 1,
            })),
        }
    }
    todos.extend(novos.iter().map(|(id, ..)| json!(id)));
    let corte = todos.len().saturating_sub(2000);
    // `JSON.stringify` deixa de fora um `baseline` ausente.
    let mut novo_estado = Map::new();
    if let Some(b) = base {
        let b = b.as_f64().map_or_else(|| b.clone(), numero_js);
        novo_estado.insert("baseline".into(), b);
    }
    novo_estado.insert("sent".into(), json!(todos[corte..]));
    gravar(&t, AVISOS, &Value::Object(novo_estado))?;
    t.commit()?;
    Ok(Value::Array(lista))
}

// ---------------------------------------------------------------- tradução

/// Provedores na ordem do catálogo (`PROVIDER_IDS`), com o nome mostrado e se é tradutor grátis.
const PROVEDORES: [(&str, &str, bool); 10] = [
    ("google-free", "Google Tradutor (grátis)", true),
    (
        "deepl-free",
        "DeepL API Free (chave guardada no KOMA)",
        true,
    ),
    ("deepseek", "DeepSeek", false),
    ("mimo", "Xiaomi MiMo", false),
    ("openai", "OpenAI (GPT)", false),
    ("anthropic", "Anthropic (Claude)", false),
    ("zai", "Z.ai (GLM)", false),
    ("openrouter", "OpenRouter (chave guardada no KOMA)", false),
    ("claude-code", "Assinatura Claude (Claude Code)", false),
    ("chatgpt-codex", "Assinatura ChatGPT (Codex)", false),
];

fn provedor(id: &str) -> Option<&'static (&'static str, &'static str, bool)> {
    PROVEDORES.iter().find(|p| p.0 == id)
}

/// `defaultTranslationSettings()`, com a decisão da fase 4: sem nada salvo, traduz pelo Google
/// grátis, sem revisão (a versão anterior do KOMA vem desligado e com DeepSeek). Mesma ordem de chaves.
pub fn traducao_padrao() -> Value {
    let consent: Map<String, Value> = PROVEDORES
        .iter()
        .map(|p| (p.0.to_string(), json!(p.0 == "google-free")))
        .collect();
    json!({
        "enabled": true,
        "translation": { "provider": "google-free", "model": "google-translate", "credentialId": "" },
        "review": { "enabled": false, "provider": "mimo", "model": "", "credentialId": "" },
        "consent": consent,
        "glossary": "",
        "voices": "",
    })
}

/// `defaultTranslationSettings()` da versão anterior do KOMA: desligado, DeepSeek com revisão, sem autorizações.
fn traducao_desligada() -> Value {
    let consent: Map<String, Value> = PROVEDORES
        .iter()
        .map(|p| (p.0.to_string(), json!(false)))
        .collect();
    json!({
        "enabled": false,
        "translation": { "provider": "deepseek", "model": "", "credentialId": "" },
        "review": { "enabled": true, "provider": "mimo", "model": "", "credentialId": "" },
        "consent": consent,
        "glossary": "",
        "voices": "",
    })
}

/// Erro de validação da tradução: status HTTP e texto.
pub type ErroTraducao = (u16, String);

fn erro(texto: &str) -> ErroTraducao {
    (400, texto.into())
}

const INVALIDA: &str = "Configuração de tradução inválida.";
const SEM_CHAVES: &str =
    "Informe apenas configurações e referências do cofre. Não envie chaves de API.";
const ETAPAS: &str = "Informe as autorizações e etapas de tradução.";

fn objeto(v: Option<&Value>) -> Result<&Map<String, Value>, ErroTraducao> {
    v.and_then(Value::as_object).ok_or_else(|| erro(INVALIDA))
}

fn so_campos(o: &Map<String, Value>, campos: &[&str]) -> Result<(), ErroTraducao> {
    if o.keys().any(|k| !campos.contains(&k.as_str())) {
        return Err(erro(SEM_CHAVES));
    }
    Ok(())
}

fn uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

fn perfil(v: Option<&Value>, revisao: bool) -> Result<Value, ErroTraducao> {
    let o = objeto(v)?;
    let campos: &[&str] = if revisao {
        &["provider", "model", "credentialId", "enabled"]
    } else {
        &["provider", "model", "credentialId"]
    };
    so_campos(o, campos)?;
    let prov = o
        .get("provider")
        .and_then(Value::as_str)
        .filter(|p| provedor(p).is_some())
        .ok_or_else(|| erro("Selecione um provedor da lista."))?;
    let modelo = o
        .get("model")
        .and_then(Value::as_str)
        .filter(|m| {
            m.encode_utf16().count() <= 128
                && m.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
        })
        .ok_or_else(|| erro("Informe um identificador de modelo válido."))?;
    let cred = o
        .get("credentialId")
        .and_then(Value::as_str)
        .filter(|c| c.is_empty() || uuid(c))
        .ok_or_else(|| erro("Use o ID UUID da credencial no KPassword, nunca a chave de API."))?;
    Ok(json!({ "provider": prov, "model": modelo, "credentialId": cred }))
}

/// `parseTranslationSettings`, com as validações na mesma ordem.
pub fn validar_traducao(v: &Value) -> Result<Value, ErroTraducao> {
    let raiz = objeto(Some(v))?;
    so_campos(
        raiz,
        &[
            "enabled",
            "translation",
            "review",
            "consent",
            "glossary",
            "voices",
        ],
    )?;
    let consent = objeto(raiz.get("consent"))?;
    let ids: Vec<&str> = PROVEDORES.iter().map(|p| p.0).collect();
    so_campos(consent, &ids)?;
    let revisao = objeto(raiz.get("review"))?;
    let ligado = raiz.get("enabled").and_then(Value::as_bool);
    let rev_ligada = revisao.get("enabled").and_then(Value::as_bool);
    let (Some(ligado), Some(rev_ligada)) = (ligado, rev_ligada) else {
        return Err(erro(ETAPAS));
    };
    if consent.values().any(|v| !v.is_boolean()) {
        return Err(erro(ETAPAS));
    }
    for campo in ["glossary", "voices"] {
        if !raiz
            .get(campo)
            .and_then(Value::as_str)
            .is_some_and(|s| s.encode_utf16().count() <= 6000)
        {
            return Err(erro(
                "Glossário e vozes devem ter até 6.000 caracteres cada.",
            ));
        }
    }
    let traducao = perfil(raiz.get("translation"), false)?;
    let mut rev = perfil(raiz.get("review"), true)?;
    rev["enabled"] = json!(rev_ligada);
    let autorizado = |id: &str| consent.get(id) == Some(&Value::Bool(true));
    let consent_final: Map<String, Value> = ids
        .iter()
        .map(|id| (id.to_string(), json!(autorizado(id))))
        .collect();
    if ligado {
        let gratis = |p: &Value| {
            p["provider"]
                .as_str()
                .and_then(provedor)
                .is_some_and(|p| p.2)
        };
        if gratis(&traducao) && rev_ligada {
            return Err(erro(
                "Os tradutores grátis trabalham sem revisão. Desligue a revisão ou escolha um modelo de IA para traduzir.",
            ));
        }
        if gratis(&rev) && rev_ligada {
            return Err(erro("Os tradutores grátis não servem como revisor."));
        }
        let etapas = if rev_ligada {
            vec![&traducao, &rev]
        } else {
            vec![&traducao]
        };
        for e in etapas {
            if e["model"].as_str().is_none_or(str::is_empty) {
                return Err(erro("Preencha o modelo para cada etapa ativa."));
            }
            let id = e["provider"].as_str().unwrap_or("");
            if !autorizado(id) {
                let nome = provedor(id).map_or(id, |p| p.1);
                return Err((403, format!("Autorize o envio dos diálogos ao {nome}.")));
            }
        }
    }
    Ok(json!({
        "enabled": ligado,
        "translation": traducao,
        "review": rev,
        "consent": consent_final,
        "glossary": raiz["glossary"],
        "voices": raiz["voices"],
    }))
}

/// `getTranslationSettings`: o salvo, ou o padrão quando falta ou não passa na validação.
pub fn traducao(c: &Connection) -> rusqlite::Result<Value> {
    Ok(match kv::ler_direto(c, TRADUCAO)? {
        None => traducao_padrao(),
        // Algo salvo mas quebrado ou inválido volta desligado, como na versão anterior do KOMA: nunca manda
        // falas ao Google sem o dono ter escolhido.
        Some(texto) => serde_json::from_str(&texto)
            .ok()
            .and_then(|v| validar_traducao(&v).ok())
            .unwrap_or_else(traducao_desligada),
    })
}

/// `saveTranslationSettings`: valida e grava sem validade. Erro do banco vira o 400 genérico
/// do `PUT`, como o `catch` da rota da versão anterior do KOMA.
pub fn salvar_traducao(c: &Connection, corpo: &Value) -> Result<Value, ErroTraducao> {
    let valor = validar_traducao(corpo)?;
    gravar(c, TRADUCAO, &valor).map_err(|_| erro("Configuração inválida."))?;
    Ok(valor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste::banco;

    #[test]
    fn adulto_vem_desligado() {
        let c = banco();
        assert!(!adulto(&c).unwrap());
        salvar_adulto(&c, true).unwrap();
        assert!(adulto(&c).unwrap());
        gravar(&c, ADULTO, &json!({ "adult": "sim" })).unwrap();
        assert!(!adulto(&c).unwrap());
    }

    fn kv_bruto(c: &Connection, chave: &str) -> Option<(String, Option<i64>)> {
        c.query_row(
            "SELECT value, expires_at FROM kv_store WHERE key = ?",
            [chave],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok()
    }

    fn invalido(r: Result<Value, Falha>) -> &'static str {
        match r {
            Err(Falha::Invalido(t)) => t,
            outro => panic!("esperava erro de validação: {outro:?}"),
        }
    }

    #[test]
    fn idioma_padrao_validacao_e_gravacao() {
        let mut c = banco();
        assert_eq!(
            idioma(&c).unwrap().to_string(),
            r#"{"ui":"pt-BR","target":"pt-br"}"#
        );
        let ui = "Idioma da interface inválido.";
        assert_eq!(invalido(salvar_idioma(&mut c, &json!({"ui": "pt-br"}))), ui);
        assert_eq!(invalido(salvar_idioma(&mut c, &json!({"ui": null}))), ui);
        assert_eq!(
            invalido(salvar_idioma(&mut c, &json!({"target": "pt-BR"}))),
            "Idioma de tradução inválido."
        );
        assert_eq!(kv_bruto(&c, IDIOMA), None);
        let r = salvar_idioma(&mut c, &json!({"target": "fr"})).unwrap();
        assert_eq!(r.to_string(), r#"{"ui":"pt-BR","target":"fr"}"#);
        salvar_idioma(&mut c, &json!("texto")).unwrap();
        salvar_idioma(&mut c, &json!({"ui": "es"})).unwrap();
        assert_eq!(
            kv_bruto(&c, IDIOMA),
            Some((r#"{"ui":"es","target":"fr"}"#.into(), None))
        );
        assert_eq!(idioma_da_interface(&c), "es");
        kv::gravar(&c, IDIOMA, "null", Some(0)).unwrap();
        assert_eq!(idioma_da_interface(&c), "pt-BR");
    }

    #[test]
    fn segundo_plano_mescla_e_valida() {
        let mut c = banco();
        assert_eq!(
            segundo_plano(&c).unwrap().to_string(),
            r#"{"tray":true,"autostart":false,"notify":true,"checkHour":3}"#
        );
        assert!(hora_aceita(&json!({})));
        assert!(hora_aceita(&json!({"checkHour": null})));
        assert!(hora_aceita(&json!({"checkHour": 7.0})));
        assert!(!hora_aceita(&json!({"checkHour": "3"})));
        assert!(!hora_aceita(&json!({"checkHour": 3.5})));
        assert!(!hora_aceita(&json!({"checkHour": 24})));
        let corpo = json!({"tray": false, "notify": "x", "checkHour": 7.0});
        let r = salvar_segundo_plano(&mut c, &corpo).unwrap();
        assert_eq!(
            r.to_string(),
            r#"{"tray":false,"autostart":false,"notify":true,"checkHour":7}"#
        );
        salvar_segundo_plano(&mut c, &json!({"checkHour": null})).unwrap();
        let r = salvar_segundo_plano(&mut c, &json!({"autostart": true})).unwrap();
        assert_eq!(r["checkHour"], Value::Null);
        assert_eq!(
            kv_bruto(&c, SEGUNDO_PLANO),
            Some((
                r#"{"tray":false,"autostart":true,"notify":true,"checkHour":null}"#.into(),
                None
            ))
        );
    }

    #[test]
    fn avisos_um_por_obra() {
        let mut c = banco();
        c.execute_batch(
            "INSERT INTO users (id, name, email, password_hash, created_at, updated_at) VALUES (90, 'u', 'u@x', 'x', 'a', 'a');
             INSERT INTO works (id, user_id, source, source_id, title, metadata_json, created_at, updated_at)
               VALUES (5, 90, 's', 'a', 'Obra', '{}', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z');
             INSERT INTO work_chapters (id, work_id, chapter_key, source_id, title, number, language, position,
               page_count, state, created_at, updated_at)
               VALUES (1, 5, 'k1', 's', 't', '1', 'en', 1, 1, 'ready', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z');",
        )
        .unwrap();
        assert_eq!(avisos(&mut c).unwrap(), json!([]));
        assert_eq!(
            kv_bruto(&c, AVISOS).unwrap().0,
            r#"{"baseline":1,"sent":[]}"#
        );
        c.execute_batch(
            "INSERT INTO work_chapters (id, work_id, chapter_key, source_id, title, number, language, position,
               page_count, state, created_at, updated_at) VALUES
               (2, 5, 'k2', 's', 't', '2', 'en', 2, 1, 'ready', '2026-01-02T00:00:00.000Z', '2026-01-02T00:00:00.000Z'),
               (3, 5, 'k3', 's', 't', NULL, 'en', 3, 1, 'ready', '2026-01-02T00:00:00.000Z', '2026-01-02T00:00:00.000Z'),
               (4, 5, 'k4', 's', 't', '4', 'en', 4, 1, 'queued', '2026-01-02T00:00:00.000Z', '2026-01-02T00:00:00.000Z');",
        )
        .unwrap();
        assert_eq!(
            avisos(&mut c).unwrap().to_string(),
            r#"[{"workId":5,"chapterId":2,"title":"Obra","number":"2","count":2}]"#
        );
        assert_eq!(
            kv_bruto(&c, AVISOS).unwrap().0,
            r#"{"baseline":1,"sent":[2,3]}"#
        );
        assert_eq!(avisos(&mut c).unwrap(), json!([]));

        // Estados estranhos, como a versão anterior do KOMA os trata (conferido ao vivo).
        let com = |c: &mut Connection, estado: &str| {
            kv::gravar(c, AVISOS, estado, Some(0)).unwrap();
            avisos(c).map(|v| v.to_string()).ok()
        };
        let um = r#"[{"workId":5,"chapterId":2,"title":"Obra","number":"2","count":2}]"#;
        assert_eq!(com(&mut c, r#"{"baseline":"x"}"#).as_deref(), Some("[]"));
        assert_eq!(com(&mut c, r#"{"sent":[]}"#).as_deref(), Some("[]"));
        assert_eq!(com(&mut c, r#"{"baseline":null}"#).as_deref(), Some("[]"));
        assert_eq!(com(&mut c, "[1]").as_deref(), Some("[]"));
        assert_eq!(com(&mut c, r#"{"baseline":true}"#), None);
        assert_eq!(com(&mut c, r#"{"baseline":{}}"#), None);
        assert_eq!(com(&mut c, r#"{"baseline":"1"}"#), None);
        assert_eq!(com(&mut c, r#"{"baseline":"9"}"#).as_deref(), Some("[]"));
        assert_eq!(com(&mut c, r#"{"baseline":9,"sent":5}"#), None);
        assert_eq!(
            com(&mut c, r#"{"baseline":1.0,"sent":"ab"}"#).as_deref(),
            Some(um)
        );
        assert_eq!(
            kv_bruto(&c, AVISOS).unwrap().0,
            r#"{"baseline":1,"sent":["a","b",2,3]}"#
        );
    }

    fn valida() -> Value {
        json!({
            "enabled": true,
            "translation": { "provider": "deepseek", "model": "deepseek-v4-flash", "credentialId": "" },
            "review": { "enabled": false, "provider": "mimo", "model": "", "credentialId": "" },
            "consent": { "deepseek": true },
            "glossary": "", "voices": "",
        })
    }

    #[test]
    fn traducao_validacao_na_ordem() {
        let msg = |v: Value| validar_traducao(&v).unwrap_err();
        assert_eq!(msg(json!([])).1, INVALIDA);
        let mut v = valida();
        v["apiKey"] = json!("x");
        assert_eq!(msg(v).1, SEM_CHAVES);
        let mut v = valida();
        v["consent"]["outro"] = json!(true);
        assert_eq!(msg(v).1, SEM_CHAVES);
        let mut v = valida();
        v["consent"]["mimo"] = Value::Null;
        assert_eq!(msg(v).1, ETAPAS);
        let mut v = valida();
        v["glossary"] = json!("a".repeat(6001));
        assert_eq!(
            msg(v).1,
            "Glossário e vozes devem ter até 6.000 caracteres cada."
        );
        let mut v = valida();
        v["translation"]["model"] = json!("a b");
        assert_eq!(msg(v).1, "Informe um identificador de modelo válido.");
        let mut v = valida();
        v["translation"]["credentialId"] = json!("nao-e-uuid");
        assert_eq!(
            msg(v).1,
            "Use o ID UUID da credencial no KPassword, nunca a chave de API."
        );
        let mut v = valida();
        v["consent"]["deepseek"] = json!(false);
        assert_eq!(
            msg(v),
            (403, "Autorize o envio dos diálogos ao DeepSeek.".into())
        );
        let mut v = valida();
        v["translation"]["provider"] = json!("google-free");
        v["review"]["enabled"] = json!(true);
        assert!(
            msg(v)
                .1
                .starts_with("Os tradutores grátis trabalham sem revisão")
        );
        let mut v = valida();
        v["translation"]["credentialId"] = json!("0F8FAD5B-D9CB-469F-A165-70867728950E");
        let ok = validar_traducao(&v).unwrap();
        assert_eq!(
            ok.to_string(),
            r#"{"enabled":true,"translation":{"provider":"deepseek","model":"deepseek-v4-flash","credentialId":"0F8FAD5B-D9CB-469F-A165-70867728950E"},"review":{"provider":"mimo","model":"","credentialId":"","enabled":false},"consent":{"google-free":false,"deepl-free":false,"deepseek":true,"mimo":false,"openai":false,"anthropic":false,"zai":false,"openrouter":false,"claude-code":false,"chatgpt-codex":false},"glossary":"","voices":""}"#
        );
        let c = banco();
        assert_eq!(traducao(&c).unwrap(), traducao_padrao());
        assert_eq!(
            traducao_padrao().to_string(),
            r#"{"enabled":true,"translation":{"provider":"google-free","model":"google-translate","credentialId":""},"review":{"enabled":false,"provider":"mimo","model":"","credentialId":""},"consent":{"google-free":true,"deepl-free":false,"deepseek":false,"mimo":false,"openai":false,"anthropic":false,"zai":false,"openrouter":false,"claude-code":false,"chatgpt-codex":false},"glossary":"","voices":""}"#
        );
        // O padrão passa na própria validação (só muda a ordem das chaves da revisão).
        assert_eq!(
            validar_traducao(&traducao_padrao()).unwrap(),
            traducao_padrao()
        );
        assert_eq!(salvar_traducao(&c, &json!(null)).unwrap_err().1, INVALIDA);
        assert_eq!(salvar_traducao(&c, &v).unwrap(), ok);
        assert_eq!(
            kv::ler_direto(&c, TRADUCAO).unwrap().as_deref(),
            Some(ok.to_string().as_str())
        );
        assert_eq!(kv_bruto(&c, TRADUCAO).unwrap().1, None);
        kv::gravar(&c, TRADUCAO, &ok.to_string(), Some(0)).unwrap();
        assert_eq!(traducao(&c).unwrap(), ok);
        kv::gravar(&c, TRADUCAO, "{quebrado", Some(0)).unwrap();
        assert_eq!(traducao(&c).unwrap(), traducao_desligada());
    }
}
