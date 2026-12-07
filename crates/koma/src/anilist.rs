//! AniList: conta, mapa de obras e sincronização do progresso, como `lib/backend/works/anilist.ts`.
//! O token fica cifrado em `koma:anilist:v1`; o mapa obra → id do AniList em
//! `koma:anilist-map:v1`. O AniList só recebe o maior capítulo lido, e só quando é maior que o de lá.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde_json::{Map, Value, json};

use crate::kv;
use crate::segredos::Cofre;

pub const API: &str = "https://graphql.anilist.co";
const CHAVE: &str = "koma:anilist:v1";
const MAPA: &str = "koma:anilist-map:v1";

// ---------- kv ----------

/// O objeto guardado na chave, ou `{}` quando falta ou não é JSON de objeto.
fn ler(c: &Connection, chave: &str) -> rusqlite::Result<Map<String, Value>> {
    Ok(kv::ler_direto(c, chave)?
        .and_then(|v| serde_json::from_str::<Value>(&v).ok())
        .and_then(|v| match v {
            Value::Object(o) => Some(o),
            _ => None,
        })
        .unwrap_or_default())
}

fn gravar(c: &Connection, chave: &str, valor: &Map<String, Value>) -> rusqlite::Result<()> {
    kv::gravar(
        c,
        chave,
        &serde_json::to_string(valor).unwrap_or_default(),
        Some(0),
    )
}

/// Lê, muda e grava a chave numa transação só.
fn alterar(
    c: &mut Connection,
    chave: &str,
    f: impl FnOnce(Map<String, Value>) -> Map<String, Value>,
) -> rusqlite::Result<()> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let novo = f(ler(&tx, chave)?);
    gravar(&tx, chave, &novo)?;
    tx.commit()
}

/// A verdade do JavaScript (`Boolean(x)`).
fn verdadeiro(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `String(x)` para o que pode aparecer num id.
fn texto(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        outro => outro.to_string(),
    }
}

/// Número do JavaScript como o `JSON.stringify` escreve: inteiro sem `.0`.
fn numero(f: f64) -> Value {
    if f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 {
        json!(f as i64)
    } else {
        json!(f)
    }
}

// ---------- conta ----------

/// `anilistStatus`: o que a tela vê; o token nunca sai.
pub fn estado(c: &Connection) -> rusqlite::Result<Value> {
    let s = ler(c, CHAVE)?;
    let cliente = s
        .get("clientId")
        .filter(|v| verdadeiro(Some(v)))
        .cloned()
        .unwrap_or_else(|| json!(""));
    let endereco = verdadeiro(Some(&cliente)).then(|| {
        format!(
            "https://anilist.co/api/v2/oauth/authorize?client_id={}&response_type=token",
            codificar(&texto(&cliente))
        )
    });
    Ok(json!({
        "connected": verdadeiro(s.get("token")),
        "viewer": s.get("viewer").filter(|v| verdadeiro(Some(v))).cloned().unwrap_or(Value::Null),
        "clientId": cliente,
        "authorizeUrl": endereco,
    }))
}

/// `encodeURIComponent`.
fn codificar(s: &str) -> String {
    let mut saida = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            saida.push(b as char);
        } else {
            saida.push_str(&format!("%{b:02X}"));
        }
    }
    saida
}

/// `saveClientId` (o texto já vem aparado).
pub fn salvar_cliente(c: &mut Connection, id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 10 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err("O ID do cliente do AniList é um número.".into());
    }
    alterar(c, CHAVE, |mut s| {
        s.insert("clientId".into(), json!(id));
        s
    })
    .map_err(|_| SEM_SALVAR.into())
}

/// Erro do banco sem detalhes para a tela.
pub const SEM_SALVAR: &str = "Não foi possível salvar o AniList.";

/// `disconnectAniList`: fica só o id do cliente.
pub fn desconectar(c: &mut Connection) -> rusqlite::Result<()> {
    alterar(c, CHAVE, |s| {
        let mut novo = Map::new();
        if let Some(id) = s.get("clientId").filter(|v| verdadeiro(Some(v))) {
            novo.insert("clientId".into(), id.clone());
        }
        novo
    })
}

/// A primeira metade de `connectAniList`: o token aparado, se tem a forma de um token.
pub fn conferir_token(token: &str) -> Result<String, String> {
    let t = aparar(token);
    let forma = (20..=4000).contains(&t.len())
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
    if !forma {
        return Err("Cole o token que o AniList mostrou depois de autorizar.".into());
    }
    Ok(t.to_string())
}

/// A segunda metade, pela rede: o nome da conta, ou o erro que a tela mostra.
pub fn quem_e(api: &str, token: &str) -> Result<Value, String> {
    graphql(api, "query { Viewer { name } }", json!({}), Some(token))
        .ok()
        .and_then(|d| d.get("Viewer")?.get("name").cloned())
        .filter(|n| verdadeiro(Some(n)))
        .ok_or_else(|| "O AniList não aceitou esse token.".into())
}

/// E a gravação, com o banco travado só aqui.
pub fn guardar_token(
    c: &mut Connection,
    cofre: &Cofre,
    token: &str,
    nome: Value,
) -> rusqlite::Result<()> {
    let cifrado = cofre.cifrar(token);
    alterar(c, CHAVE, |mut s| {
        s.insert("token".into(), json!(cifrado));
        s.insert("viewer".into(), nome);
        s
    })
}

// ---------- rede ----------

#[derive(Debug, PartialEq)]
pub enum Erro {
    /// HTTP 401 ou um erro do GraphQL com `status: 401`.
    NaoAutorizado,
    Outro(String),
}

fn graphql(
    api: &str,
    consulta: &str,
    variaveis: Value,
    token: Option<&str>,
) -> Result<Value, Erro> {
    let agente: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut pedido = agente
        .post(api)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json");
    if let Some(t) = token {
        pedido = pedido.header("Authorization", format!("Bearer {t}"));
    }
    let corpo = json!({ "query": consulta, "variables": variaveis }).to_string();
    let mut resposta = pedido
        .send(corpo.as_bytes())
        .map_err(|e| Erro::Outro(e.to_string()))?;
    let status = resposta.status().as_u16();
    let corpo: Value = resposta
        .body_mut()
        .read_json()
        .unwrap_or_else(|_| json!({}));
    let erros = corpo.get("errors");
    let com_erros = match erros {
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::String(s)) => !s.is_empty(),
        _ => false,
    };
    if !(200..300).contains(&status) || com_erros || !verdadeiro(corpo.get("data")) {
        let negado = status == 401
            || erros.and_then(Value::as_array).is_some_and(|a| {
                a.iter()
                    .any(|e| e.get("status").and_then(Value::as_f64) == Some(401.0))
            });
        return Err(if negado {
            Erro::NaoAutorizado
        } else {
            Erro::Outro(format!("AniList {status}"))
        });
    }
    Ok(corpo["data"].clone())
}

// ---------- sincronização ----------

#[derive(Debug, PartialEq)]
pub enum Resultado {
    Desconectado,
    Nada,
    NaoAchou,
    EmDia,
    Atualizado,
}

fn travar(banco: &Mutex<Connection>) -> std::sync::MutexGuard<'_, Connection> {
    banco.lock().unwrap_or_else(|e| e.into_inner())
}

/// `Number(texto)` do JavaScript para o número de um capítulo.
fn numero_js(s: &str) -> f64 {
    let t = aparar(s);
    if t.is_empty() {
        return 0.0;
    }
    let base = |p: &str, r| {
        t.strip_prefix(p)
            .map(|d| u64::from_str_radix(d, r).map_or(f64::NAN, |n| n as f64))
    };
    if let Some(n) = base("0x", 16)
        .or(base("0X", 16))
        .or(base("0o", 8))
        .or(base("0O", 8))
        .or(base("0b", 2))
        .or(base("0B", 2))
    {
        return n;
    }
    // O Rust aceita "inf"/"nan", que o JavaScript recusa; os dois ficam de fora por não serem finitos.
    t.parse().unwrap_or(f64::NAN)
}

/// O que se lê antes da rede (banco travado só aqui).
struct Antes {
    token: String,
    progresso: f64,
    /// `Some` quando a obra já está no mapa (inclusive `null`).
    mapeado: Option<Value>,
    /// `metadata_json` da obra; `None` quando a obra não existe.
    metadados: Option<String>,
}

fn ler_antes(c: &Connection, cofre: &Cofre, obra: i64) -> rusqlite::Result<Option<Antes>> {
    let token = ler(c, CHAVE)?
        .get("token")
        .filter(|v| verdadeiro(Some(v)))
        .map(|v| cofre.decifrar(&texto(v)).unwrap_or_default())
        .unwrap_or_default();
    if token.is_empty() {
        return Ok(None);
    }
    let mut q = c.prepare(
        "SELECT number FROM work_chapters WHERE work_id=? AND read_done=1 AND number IS NOT NULL",
    )?;
    let numeros = q.query_map([obra], |r| r.get::<_, rusqlite::types::Value>(0))?;
    let mut progresso = 0f64;
    for n in numeros {
        let f = match n? {
            rusqlite::types::Value::Integer(i) => i as f64,
            rusqlite::types::Value::Real(f) => f,
            rusqlite::types::Value::Text(t) => numero_js(&t),
            _ => f64::NAN,
        }
        .floor();
        if f.is_finite() && f > progresso {
            progresso = f;
        }
    }
    let mapeado = ler(c, MAPA)?.get(&obra.to_string()).cloned();
    let metadados = if mapeado.is_none() && progresso > 0.0 {
        c.query_row("SELECT metadata_json FROM works WHERE id=?", [obra], |r| {
            r.get(0)
        })
        .optional()?
    } else {
        None
    };
    Ok(Some(Antes {
        token,
        progresso,
        mapeado,
        metadados,
    }))
}

/// Chave de índice de array do JavaScript (vai antes das outras, em ordem numérica).
fn indice(k: &str) -> Option<u32> {
    k.parse::<u32>()
        .ok()
        .filter(|n| *n != u32::MAX && n.to_string() == k)
}

/// `{ ...map, [obra]: id }` com a ordem de chaves de um objeto do JavaScript.
fn mapear(c: &mut Connection, obra: i64, id: &Value) -> rusqlite::Result<()> {
    alterar(c, MAPA, |mut m| {
        m.insert(obra.to_string(), id.clone());
        let mut nums: Vec<(u32, String, Value)> = Vec::new();
        let mut resto = Map::new();
        for (k, v) in m {
            match indice(&k) {
                Some(n) => nums.push((n, k, v)),
                None => {
                    resto.insert(k, v);
                }
            }
        }
        nums.sort_by_key(|(n, _, _)| *n);
        let mut novo: Map<String, Value> = nums.into_iter().map(|(_, k, v)| (k, v)).collect();
        novo.extend(resto);
        novo
    })
}

/// O id do AniList pelos metadados: o vínculo guardado, senão a busca pelos títulos.
fn procurar(api: &str, metadados: &str) -> Result<Value, Erro> {
    let meta: Value = serde_json::from_str(metadados).map_err(|e| Erro::Outro(e.to_string()))?;
    let al = meta.get("trackers").and_then(|t| t.get("al"));
    let vinculo = match al {
        Some(Value::String(s)) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse::<f64>().ok()
        }
        Some(Value::Number(n)) => n
            .as_f64()
            .filter(|f| *f > 0.0 && f.fract() == 0.0 && *f < 1e21),
        _ => None,
    };
    if let Some(f) = vinculo.filter(|f| *f != 0.0) {
        return Ok(numero(f));
    }
    let titulos = titulos_de_busca(&meta);
    let conhecidos: HashSet<String> = titulos.iter().map(|t| normalizar(t)).collect();
    for titulo in titulos.iter().take(3) {
        let dados = graphql(
            api,
            "query ($search: String) { Page(perPage: 10) { media(search: $search, type: MANGA) { id title { romaji english native } synonyms } } }",
            json!({ "search": titulo }),
            None,
        )?;
        let midias = dados["Page"]["media"]
            .as_array()
            .ok_or_else(|| Erro::Outro("resposta sem Page.media".into()))?;
        let achado = midias.iter().find(|m| {
            let nomes = m["title"].as_object().into_iter().flat_map(|t| t.values());
            let sinonimos = m["synonyms"].as_array().into_iter().flatten();
            nomes
                .chain(sinonimos)
                .filter_map(Value::as_str)
                .any(|n| !n.is_empty() && conhecidos.contains(&normalizar(n)))
        });
        if let Some(m) = achado {
            return Ok(m["id"].clone());
        }
    }
    Ok(Value::Null)
}

/// `syncAniListWork`. Os erros voltam para quem chamou, que os ignora como a ponte.
pub fn sincronizar_obra(
    banco: &Mutex<Connection>,
    cofre: &Cofre,
    api: &str,
    obra: i64,
) -> Result<Resultado, Erro> {
    let antes = ler_antes(&travar(banco), cofre, obra).map_err(|e| Erro::Outro(e.to_string()))?;
    let Some(antes) = antes else {
        return Ok(Resultado::Desconectado);
    };
    if antes.progresso <= 0.0 {
        return Ok(Resultado::Nada);
    }
    let id = match antes.mapeado {
        Some(id) => id,
        None => {
            let Some(metadados) = antes.metadados else {
                return Ok(Resultado::NaoAchou);
            };
            let id = procurar(api, &metadados)?;
            mapear(&mut travar(banco), obra, &id).map_err(|e| Erro::Outro(e.to_string()))?;
            id
        }
    };
    if !verdadeiro(Some(&id)) {
        return Ok(Resultado::NaoAchou);
    }
    let progresso = numero(antes.progresso);
    let enviar = || -> Result<Resultado, Erro> {
        let atual = graphql(
            api,
            "query ($id: Int) { Media(id: $id, type: MANGA) { mediaListEntry { progress status } } }",
            json!({ "id": id }),
            Some(&antes.token),
        )?;
        let media = atual
            .get("Media")
            .filter(|m| m.is_object())
            .ok_or_else(|| Erro::Outro("resposta sem Media".into()))?;
        let entrada = &media["mediaListEntry"];
        if verdadeiro(Some(entrada))
            && (entrada["progress"]
                .as_f64()
                .is_some_and(|p| p >= antes.progresso)
                || entrada["status"] == "COMPLETED")
        {
            return Ok(Resultado::EmDia);
        }
        graphql(
            api,
            "mutation ($id: Int, $progress: Int) { SaveMediaListEntry(mediaId: $id, progress: $progress, status: CURRENT) { id } }",
            json!({ "id": id, "progress": progresso }),
            Some(&antes.token),
        )?;
        Ok(Resultado::Atualizado)
    };
    match enviar() {
        Err(Erro::NaoAutorizado) => {
            let mut c = travar(banco);
            // Se a pessoa reconectou durante o envio, o token novo fica.
            let atual = ler_antes(&c, cofre, obra)
                .map_err(|e| Erro::Outro(e.to_string()))?
                .map(|a| a.token);
            if atual.as_deref() == Some(antes.token.as_str()) {
                desconectar(&mut c).map_err(|e| Erro::Outro(e.to_string()))?;
            }
            Ok(Resultado::Desconectado)
        }
        outro => outro,
    }
}

/// `syncAniListAll`: todas as obras do usuário, parando se o AniList desconectar.
pub fn sincronizar_tudo(
    banco: &Mutex<Connection>,
    cofre: &Cofre,
    api: &str,
    usuario: i64,
) -> Value {
    let obras: Vec<i64> = {
        let c = travar(banco);
        c.prepare("SELECT id FROM works WHERE user_id=?")
            .and_then(|mut q| q.query_map([usuario], |r| r.get(0))?.collect())
            .unwrap_or_default()
    };
    let (mut atualizadas, mut nao_achadas) = (0, 0);
    for obra in obras {
        match sincronizar_obra(banco, cofre, api, obra) {
            Ok(Resultado::Atualizado) => atualizadas += 1,
            Ok(Resultado::NaoAchou) => nao_achadas += 1,
            Ok(Resultado::Desconectado) => break,
            _ => {}
        }
    }
    json!({ "updated": atualizadas, "notFound": nao_achadas })
}

// ---------- títulos ----------

/// Espaço para o `\s` e o `trim` do JavaScript (o Rust conta U+0085 e não conta U+FEFF).
fn espaco(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{FEFF}'
}

pub fn aparar(s: &str) -> &str {
    s.trim_matches(espaco)
}

/// Os títulos que vão à busca, na ordem da versão anterior do KOMA (`searchTitles`): o título, os nomes
/// alternativos das línguas preferidas (com os da frase de SEO da descrição) e o original.
pub fn titulos_de_busca(meta: &Value) -> Vec<String> {
    const PREFERIDAS: [&str; 5] = ["en", "ja-ro", "ko-ro", "zh-ro", "und"];
    let posicao = |l: &str| {
        PREFERIDAS
            .iter()
            .position(|p| *p == l)
            .map_or(99, |i| i + 1)
    };
    // Metadados vêm do próprio KOMA: o que não é texto conta como ausente.
    let mut apelidos: Vec<(&str, &str)> = meta["aliases"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| {
            (
                a["language"].as_str().unwrap_or(""),
                a["title"].as_str().unwrap_or(""),
            )
        })
        .collect();
    let seo = titulos_seo(meta["description"].as_str().unwrap_or(""));
    apelidos.extend(seo.iter().map(|t| ("und", t.as_str())));
    apelidos.sort_by_key(|(l, _)| posicao(l));
    let titulos = std::iter::once(meta["title"].as_str().unwrap_or(""))
        .chain(
            apelidos
                .iter()
                .filter(|(l, _)| PREFERIDAS.contains(l))
                .map(|(_, t)| *t),
        )
        .chain(std::iter::once(
            meta["originalTitle"].as_str().unwrap_or(""),
        ))
        .filter(|t| t.bytes().any(|b| b.is_ascii_alphabetic()));
    // Como um `Map` do JavaScript: a chave repetida fica no lugar da primeira e com o último valor.
    let mut chaves: Vec<String> = Vec::new();
    let mut valores: HashMap<String, String> = HashMap::new();
    for t in titulos {
        let n = normalizar(t);
        if !valores.contains_key(&n) {
            chaves.push(n.clone());
        }
        valores.insert(n, aparar(t).to_string());
    }
    chaves
        .into_iter()
        .filter_map(|k| valores.remove(&k))
        .collect()
}

/// Caractere de palavra do `\b` com as flags `iu` (inclui ſ e o sinal de Kelvin).
fn palavra(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '\u{17F}' || c == '\u{212A}'
}

fn borda(t: &[char], i: usize) -> bool {
    let antes = i > 0 && palavra(t[i - 1]);
    let depois = i < t.len() && palavra(t[i]);
    antes != depois
}

/// O literal em `t[i..]`, sem diferença de maiúsculas (ſ vale como s, como na flag `iu`).
fn literal(t: &[char], i: usize, lit: &str) -> bool {
    lit.chars().enumerate().all(|(k, l)| {
        t.get(i + k)
            .is_some_and(|c| c.to_ascii_lowercase() == l || (l == 's' && *c == '\u{17F}'))
    })
}

fn espacos(t: &[char], i: usize) -> usize {
    t.iter().skip(i).take_while(|c| espaco(**c)).count()
}

fn letra(c: char) -> bool {
    c.is_alphabetic() && !c.is_numeric() && !marca(c) && !fora_de_letras(c)
}

fn quebra(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// O fim da frase depois dos nomes: `\s+(?:at|on)\s+[\p{L}\s]{0,40}?(?:website|site)\b`.
fn cauda(t: &[char], p: usize) -> bool {
    let k = espacos(t, p);
    let q = p + k;
    if k == 0 || !(literal(t, q, "at") || literal(t, q, "on")) {
        return false;
    }
    let k = espacos(t, q + 2);
    if k == 0 {
        return false;
    }
    let ini = q + 2 + k;
    for u in ini..=ini + 40 {
        if (literal(t, u, "website") && borda(t, u + 7))
            || (literal(t, u, "site") && borda(t, u + 4))
        {
            return true;
        }
        if !t.get(u).is_some_and(|c| letra(*c) || espaco(*c)) {
            return false;
        }
    }
    false
}

/// O fim do grupo dos nomes (`.{3,600}?`, o menor que deixa a cauda casar).
fn grupo(t: &[char], g: usize) -> Option<usize> {
    for n in 1..=600 {
        if t.get(g + n - 1).is_none_or(|c| quebra(*c)) {
            return None;
        }
        if n >= 3 && cauda(t, g + n) {
            return Some(g + n);
        }
    }
    None
}

/// A frase de SEO começando em `i`, na ordem em que a expressão da versão anterior do KOMA tenta.
fn frase_em(t: &[char], i: usize) -> Option<(usize, usize)> {
    if !borda(t, i) || !literal(t, i, "read") {
        return None;
    }
    let k = espacos(t, i + 4);
    if k == 0 {
        return None;
    }
    let p = i + 4 + k;
    for tipo in [
        "manhwa", "manga", "manhua", "comics", "comic", "webtoons", "webtoon",
    ] {
        if !literal(t, p, tipo) {
            continue;
        }
        let k = espacos(t, p + tipo.len());
        let q = p + tipo.len() + k;
        if k == 0 || !literal(t, q, "online") {
            continue;
        }
        let r = q + 6;
        let k = espacos(t, r);
        for usados in (1..=k).rev() {
            let g = r + usados;
            if usados == k && literal(t, g, "for") {
                let k2 = espacos(t, g + 3);
                let f = g + 3 + k2;
                if k2 > 0 && literal(t, f, "free") {
                    let k3 = espacos(t, f + 4);
                    for u in (1..=k3).rev() {
                        if let Some(fim) = grupo(t, f + 4 + u) {
                            return Some((f + 4 + u, fim));
                        }
                    }
                }
            }
            if let Some(fim) = grupo(t, g) {
                return Some((g, fim));
            }
        }
    }
    None
}

/// `seoTitles(...).titles`: os nomes da frase "Read manhwa online A, B, C at ... website".
fn titulos_seo(texto: &str) -> Vec<String> {
    let t: Vec<char> = texto.chars().collect();
    let Some((ini, fim)) = (0..t.len()).find_map(|i| frase_em(&t, i)) else {
        return Vec::new();
    };
    let g = &t[ini..fim];
    // `split(/\s*,\s+/)`
    let mut partes: Vec<String> = Vec::new();
    let (mut comeco, mut i) = (0, 0);
    while i < g.len() {
        if g[i] == ',' && g.get(i + 1).is_some_and(|c| espaco(*c)) {
            let mut f = i;
            while f > comeco && espaco(g[f - 1]) {
                f -= 1;
            }
            partes.push(g[comeco..f].iter().collect());
            i += 1 + espacos(g, i + 1);
            comeco = i;
        } else {
            i += 1;
        }
    }
    partes.push(g[comeco..].iter().collect());
    let mut vistos = HashSet::new();
    partes
        .iter()
        .map(|p| aparar(p).to_string())
        .filter(|p| (2..=200).contains(&p.encode_utf16().count()))
        .filter(|p| vistos.insert(p.clone()))
        .collect()
}

// ---------- normalizeTitle ----------

/// `normalizeTitle`: NFKD sem marcas, minúsculas, e tudo que não é letra ou número vira um espaço.
// shortcut: tabela NFKD gerada do Node 24 (Unicode 16) mais Hangul por conta; a ordem canônica
// das marcas não importa porque elas somem. Trocar pelo `icu_normalizer` (já no Cargo.lock, via
// `url`) quando a dependência puder entrar ou o Unicode mudar.
pub fn normalizar(s: &str) -> String {
    let mut sem_marcas = String::with_capacity(s.len());
    for c in s.chars() {
        match decompostos().get(&c) {
            Some(d) => sem_marcas.push_str(d),
            None if ('\u{AC00}'..='\u{D7A3}').contains(&c) => hangul(c, &mut sem_marcas),
            None if marca(c) => {}
            None => sem_marcas.push(c),
        }
    }
    let mut saida = String::with_capacity(sem_marcas.len());
    let mut separa = false;
    for c in sem_marcas.to_lowercase().chars() {
        if (c.is_alphanumeric() && !fora_de_letras(c)) && !marca(c) {
            if separa && !saida.is_empty() {
                saida.push(' ');
            }
            separa = false;
            saida.push(c);
        } else {
            separa = true;
        }
    }
    saida
}

/// Sílaba Hangul nas suas letras (jamo), pela conta do Unicode.
fn hangul(c: char, saida: &mut String) {
    let s = c as u32 - 0xAC00;
    let (l, v, t) = (s / 588, s % 588 / 28, s % 28);
    saida.extend(char::from_u32(0x1100 + l));
    saida.extend(char::from_u32(0x1161 + v));
    if t > 0 {
        saida.extend(char::from_u32(0x11A7 + t));
    }
}

/// Alfabéticos para o Rust que não são `\p{L}` nem `\p{N}` (letras em círculo e em quadrado).
fn fora_de_letras(c: char) -> bool {
    matches!(c as u32, 0x24B6..=0x24E9 | 0x1F130..=0x1F149 | 0x1F150..=0x1F169 | 0x1F170..=0x1F189)
}

fn marca(c: char) -> bool {
    static FAIXAS: OnceLock<Vec<(u32, u32)>> = OnceLock::new();
    let faixas = FAIXAS.get_or_init(|| {
        MARCAS
            .split_whitespace()
            .map(|f| {
                let (a, b) = f.split_once('-').unwrap_or((f, f));
                (
                    u32::from_str_radix(a, 16).unwrap_or(0),
                    u32::from_str_radix(b, 16).unwrap_or(0),
                )
            })
            .collect()
    });
    let n = c as u32;
    let i = faixas.partition_point(|(_, fim)| *fim < n);
    faixas.get(i).is_some_and(|(ini, _)| *ini <= n)
}

fn decompostos() -> &'static HashMap<char, &'static str> {
    static MAPA_: OnceLock<HashMap<char, &'static str>> = OnceLock::new();
    MAPA_.get_or_init(|| {
        DECOMPOSTOS
            .split_whitespace()
            .filter_map(|e| {
                let c = e.chars().next()?;
                Some((c, &e[c.len_utf8()..]))
            })
            .collect()
    })
}

// Tabelas geradas a partir do Unicode do Node 24: `\p{M}` inteiro (em hexadecimal) e, nas faixas
// do atalho acima, cada caractere seguido do seu NFKD sem marcas (só os que mudam uma letra ou
// número; um espaço no resultado vira `-`, que também separa).
const MARCAS: &str = "\
    300-36F 483-489 591-5BD 5BF 5C1-5C2 5C4-5C5 5C7 610-61A 64B-65F 670 6D6-6DC 6DF-6E4 \
    6E7-6E8 6EA-6ED 711 730-74A 7A6-7B0 7EB-7F3 7FD 816-819 81B-823 825-827 829-82D 859-85B \
    897-89F 8CA-8E1 8E3-903 93A-93C 93E-94F 951-957 962-963 981-983 9BC 9BE-9C4 9C7-9C8 \
    9CB-9CD 9D7 9E2-9E3 9FE A01-A03 A3C A3E-A42 A47-A48 A4B-A4D A51 A70-A71 A75 A81-A83 ABC \
    ABE-AC5 AC7-AC9 ACB-ACD AE2-AE3 AFA-AFF B01-B03 B3C B3E-B44 B47-B48 B4B-B4D B55-B57 \
    B62-B63 B82 BBE-BC2 BC6-BC8 BCA-BCD BD7 C00-C04 C3C C3E-C44 C46-C48 C4A-C4D C55-C56 \
    C62-C63 C81-C83 CBC CBE-CC4 CC6-CC8 CCA-CCD CD5-CD6 CE2-CE3 CF3 D00-D03 D3B-D3C D3E-D44 \
    D46-D48 D4A-D4D D57 D62-D63 D81-D83 DCA DCF-DD4 DD6 DD8-DDF DF2-DF3 E31 E34-E3A E47-E4E \
    EB1 EB4-EBC EC8-ECE F18-F19 F35 F37 F39 F3E-F3F F71-F84 F86-F87 F8D-F97 F99-FBC FC6 \
    102B-103E 1056-1059 105E-1060 1062-1064 1067-106D 1071-1074 1082-108D 108F 109A-109D \
    135D-135F 1712-1715 1732-1734 1752-1753 1772-1773 17B4-17D3 17DD 180B-180D 180F \
    1885-1886 18A9 1920-192B 1930-193B 1A17-1A1B 1A55-1A5E 1A60-1A7C 1A7F 1AB0-1ADD \
    1AE0-1AEB 1B00-1B04 1B34-1B44 1B6B-1B73 1B80-1B82 1BA1-1BAD 1BE6-1BF3 1C24-1C37 \
    1CD0-1CD2 1CD4-1CE8 1CED 1CF4 1CF7-1CF9 1DC0-1DFF 20D0-20F0 2CEF-2CF1 2D7F 2DE0-2DFF \
    302A-302F 3099-309A A66F-A672 A674-A67D A69E-A69F A6F0-A6F1 A802 A806 A80B A823-A827 \
    A82C A880-A881 A8B4-A8C5 A8E0-A8F1 A8FF A926-A92D A947-A953 A980-A983 A9B3-A9C0 A9E5 \
    AA29-AA36 AA43 AA4C-AA4D AA7B-AA7D AAB0 AAB2-AAB4 AAB7-AAB8 AABE-AABF AAC1 AAEB-AAEF \
    AAF5-AAF6 ABE3-ABEA ABEC-ABED FB1E FE00-FE0F FE20-FE2F 101FD 102E0 10376-1037A \
    10A01-10A03 10A05-10A06 10A0C-10A0F 10A38-10A3A 10A3F 10AE5-10AE6 10D24-10D27 \
    10D69-10D6D 10EAB-10EAC 10EFA-10EFF 10F46-10F50 10F82-10F85 11000-11002 11038-11046 \
    11070 11073-11074 1107F-11082 110B0-110BA 110C2 11100-11102 11127-11134 11145-11146 \
    11173 11180-11182 111B3-111C0 111C9-111CC 111CE-111CF 1122C-11237 1123E 11241 \
    112DF-112EA 11300-11303 1133B-1133C 1133E-11344 11347-11348 1134B-1134D 11357 \
    11362-11363 11366-1136C 11370-11374 113B8-113C0 113C2 113C5 113C7-113CA 113CC-113D0 \
    113D2 113E1-113E2 11435-11446 1145E 114B0-114C3 115AF-115B5 115B8-115C0 115DC-115DD \
    11630-11640 116AB-116B7 1171D-1172B 1182C-1183A 11930-11935 11937-11938 1193B-1193E \
    11940 11942-11943 119D1-119D7 119DA-119E0 119E4 11A01-11A0A 11A33-11A39 11A3B-11A3E \
    11A47 11A51-11A5B 11A8A-11A99 11B60-11B67 11C2F-11C36 11C38-11C3F 11C92-11CA7 \
    11CA9-11CB6 11D31-11D36 11D3A 11D3C-11D3D 11D3F-11D45 11D47 11D8A-11D8E 11D90-11D91 \
    11D93-11D97 11EF3-11EF6 11F00-11F01 11F03 11F34-11F3A 11F3E-11F42 11F5A 13440 \
    13447-13455 1611E-1612F 16AF0-16AF4 16B30-16B36 16F4F 16F51-16F87 16F8F-16F92 16FE4 \
    16FF0-16FF1 1BC9D-1BC9E 1CF00-1CF2D 1CF30-1CF46 1D165-1D169 1D16D-1D172 1D17B-1D182 \
    1D185-1D18B 1D1AA-1D1AD 1D242-1D244 1DA00-1DA36 1DA3B-1DA6C 1DA75 1DA84 1DA9B-1DA9F \
    1DAA1-1DAAF 1E000-1E006 1E008-1E018 1E01B-1E021 1E023-1E024 1E026-1E02A 1E08F \
    1E130-1E136 1E2AE 1E2EC-1E2EF 1E4EC-1E4EF 1E5EE-1E5EF 1E6E3 1E6E6 1E6EE-1E6EF 1E6F5 \
    1E8D0-1E8D6 1E944-1E94A E0100-E01EF";

const DECOMPOSTOS: &str = "\
    ªa ²2 ³3 µμ ¹1 ºo ¼1⁄4 ½1⁄2 ¾3⁄4 ÀA ÁA ÂA ÃA ÄA ÅA ÇC ÈE ÉE ÊE ËE ÌI ÍI ÎI ÏI ÑN ÒO ÓO ÔO \
    ÕO ÖO ÙU ÚU ÛU ÜU ÝY àa áa âa ãa äa åa çc èe ée êe ëe ìi íi îi ïi ñn òo óo ôo õo öo ùu úu \
    ûu üu ýy ÿy ĀA āa ĂA ăa ĄA ąa ĆC ćc ĈC ĉc ĊC ċc ČC čc ĎD ďd ĒE ēe ĔE ĕe ĖE ėe ĘE ęe ĚE ěe \
    ĜG ĝg ĞG ğg ĠG ġg ĢG ģg ĤH ĥh ĨI ĩi ĪI īi ĬI ĭi ĮI įi İI ĲIJ ĳij ĴJ ĵj ĶK ķk ĹL ĺl ĻL ļl \
    ĽL ľl ĿL· ŀl· ŃN ńn ŅN ņn ŇN ňn ŉʼn ŌO ōo ŎO ŏo ŐO őo ŔR ŕr ŖR ŗr ŘR řr ŚS śs ŜS ŝs ŞS şs \
    ŠS šs ŢT ţt ŤT ťt ŨU ũu ŪU ūu ŬU ŭu ŮU ůu ŰU űu ŲU ųu ŴW ŵw ŶY ŷy ŸY ŹZ źz ŻZ żz ŽZ žz ſs \
    ƠO ơo ƯU ưu ǄDZ ǅDz ǆdz ǇLJ ǈLj ǉlj ǊNJ ǋNj ǌnj ǍA ǎa ǏI ǐi ǑO ǒo ǓU ǔu ǕU ǖu ǗU ǘu ǙU ǚu \
    ǛU ǜu ǞA ǟa ǠA ǡa ǢÆ ǣæ ǦG ǧg ǨK ǩk ǪO ǫo ǬO ǭo ǮƷ ǯʒ ǰj ǱDZ ǲDz ǳdz ǴG ǵg ǸN ǹn ǺA ǻa ǼÆ \
    ǽæ ǾØ ǿø ȀA ȁa ȂA ȃa ȄE ȅe ȆE ȇe ȈI ȉi ȊI ȋi ȌO ȍo ȎO ȏo ȐR ȑr ȒR ȓr ȔU ȕu ȖU ȗu ȘS șs ȚT \
    țt ȞH ȟh ȦA ȧa ȨE ȩe ȪO ȫo ȬO ȭo ȮO ȯo ȰO ȱo ȲY ȳy ʰh ʱɦ ʲj ʳr ʴɹ ʵɻ ʶʁ ʷw ʸy ˠɣ ˡl ˢs ˣx \
    ˤʕ ʹʹ ͺ- ΆΑ ΈΕ ΉΗ ΊΙ ΌΟ ΎΥ ΏΩ ΐι ΪΙ ΫΥ άα έε ήη ίι ΰυ ϊι ϋυ όο ύυ ώω ϐβ ϑθ ϒΥ ϓΥ ϔΥ ϕφ ϖπ \
    ϰκ ϱρ ϲς ϴΘ ϵε ϹΣ ЀЕ ЁЕ ЃГ ЇІ ЌК ЍИ ЎУ ЙИ йи ѐе ёе ѓг їі ќк ѝи ўу ѶѴ ѷѵ ӁЖ ӂж ӐА ӑа ӒА ӓа \
    ӖЕ ӗе ӚӘ ӛә ӜЖ ӝж ӞЗ ӟз ӢИ ӣи ӤИ ӥи ӦО ӧо ӪӨ ӫө ӬЭ ӭэ ӮУ ӯу ӰУ ӱу ӲУ ӳу ӴЧ ӵч ӸЫ ӹы ևեւ آا \
    أا ؤو إا ئي ٵاٴ ٶوٴ ٷۇٴ ٸيٴ ۀە ۂہ ۓے ऩन ऱर ऴळ क़क ख़ख ग़ग ज़ज ड़ड ढ़ढ फ़फ य़य ড়ড ঢ়ঢ য়য ਲ਼ਲ ਸ਼ਸ ਖ਼ਖ ਗ਼ਗ \
    ਜ਼ਜ ਫ਼ਫ ଡ଼ଡ ଢ଼ଢ ஔஒ ำา ຳາ ໜຫນ ໝຫມ གྷག ཌྷཌ དྷད བྷབ ཛྷཛ ཀྵཀ ဦဥ ჼნ ᬆᬅ ᬈᬇ ᬊᬉ ᬌᬋ ᬎᬍ ᬒᬑ ᴬA ᴭÆ ᴮB ᴰD ᴱE ᴲƎ \
    ᴳG ᴴH ᴵI ᴶJ ᴷK ᴸL ᴹM ᴺN ᴼO ᴽȢ ᴾP ᴿR ᵀT ᵁU ᵂW ᵃa ᵄɐ ᵅɑ ᵆᴂ ᵇb ᵈd ᵉe ᵊə ᵋɛ ᵌɜ ᵍg ᵏk ᵐm ᵑŋ ᵒo \
    ᵓɔ ᵔᴖ ᵕᴗ ᵖp ᵗt ᵘu ᵙᴝ ᵚɯ ᵛv ᵜᴥ ᵝβ ᵞγ ᵟδ ᵠφ ᵡχ ᵢi ᵣr ᵤu ᵥv ᵦβ ᵧγ ᵨρ ᵩφ ᵪχ ᵸн ᶛɒ ᶜc ᶝɕ ᶞð ᶟɜ \
    ᶠf ᶡɟ ᶢɡ ᶣɥ ᶤɨ ᶥɩ ᶦɪ ᶧᵻ ᶨʝ ᶩɭ ᶪᶅ ᶫʟ ᶬɱ ᶭɰ ᶮɲ ᶯɳ ᶰɴ ᶱɵ ᶲɸ ᶳʂ ᶴʃ ᶵƫ ᶶʉ ᶷʊ ᶸᴜ ᶹʋ ᶺʌ ᶻz ᶼʐ ᶽʑ \
    ᶾʒ ᶿθ ḀA ḁa ḂB ḃb ḄB ḅb ḆB ḇb ḈC ḉc ḊD ḋd ḌD ḍd ḎD ḏd ḐD ḑd ḒD ḓd ḔE ḕe ḖE ḗe ḘE ḙe ḚE ḛe \
    ḜE ḝe ḞF ḟf ḠG ḡg ḢH ḣh ḤH ḥh ḦH ḧh ḨH ḩh ḪH ḫh ḬI ḭi ḮI ḯi ḰK ḱk ḲK ḳk ḴK ḵk ḶL ḷl ḸL ḹl \
    ḺL ḻl ḼL ḽl ḾM ḿm ṀM ṁm ṂM ṃm ṄN ṅn ṆN ṇn ṈN ṉn ṊN ṋn ṌO ṍo ṎO ṏo ṐO ṑo ṒO ṓo ṔP ṕp ṖP ṗp \
    ṘR ṙr ṚR ṛr ṜR ṝr ṞR ṟr ṠS ṡs ṢS ṣs ṤS ṥs ṦS ṧs ṨS ṩs ṪT ṫt ṬT ṭt ṮT ṯt ṰT ṱt ṲU ṳu ṴU ṵu \
    ṶU ṷu ṸU ṹu ṺU ṻu ṼV ṽv ṾV ṿv ẀW ẁw ẂW ẃw ẄW ẅw ẆW ẇw ẈW ẉw ẊX ẋx ẌX ẍx ẎY ẏy ẐZ ẑz ẒZ ẓz \
    ẔZ ẕz ẖh ẗt ẘw ẙy ẚaʾ ẛs ẠA ạa ẢA ảa ẤA ấa ẦA ầa ẨA ẩa ẪA ẫa ẬA ậa ẮA ắa ẰA ằa ẲA ẳa ẴA ẵa \
    ẶA ặa ẸE ẹe ẺE ẻe ẼE ẽe ẾE ếe ỀE ềe ỂE ểe ỄE ễe ỆE ệe ỈI ỉi ỊI ịi ỌO ọo ỎO ỏo ỐO ốo ỒO ồo \
    ỔO ổo ỖO ỗo ỘO ộo ỚO ớo ỜO ờo ỞO ởo ỠO ỡo ỢO ợo ỤU ụu ỦU ủu ỨU ứu ỪU ừu ỬU ửu ỮU ữu ỰU ựu \
    ỲY ỳy ỴY ỵy ỶY ỷy ỸY ỹy ἀα ἁα ἂα ἃα ἄα ἅα ἆα ἇα ἈΑ ἉΑ ἊΑ ἋΑ ἌΑ ἍΑ ἎΑ ἏΑ ἐε ἑε ἒε ἓε ἔε ἕε \
    ἘΕ ἙΕ ἚΕ ἛΕ ἜΕ ἝΕ ἠη ἡη ἢη ἣη ἤη ἥη ἦη ἧη ἨΗ ἩΗ ἪΗ ἫΗ ἬΗ ἭΗ ἮΗ ἯΗ ἰι ἱι ἲι ἳι ἴι ἵι ἶι ἷι \
    ἸΙ ἹΙ ἺΙ ἻΙ ἼΙ ἽΙ ἾΙ ἿΙ ὀο ὁο ὂο ὃο ὄο ὅο ὈΟ ὉΟ ὊΟ ὋΟ ὌΟ ὍΟ ὐυ ὑυ ὒυ ὓυ ὔυ ὕυ ὖυ ὗυ ὙΥ ὛΥ \
    ὝΥ ὟΥ ὠω ὡω ὢω ὣω ὤω ὥω ὦω ὧω ὨΩ ὩΩ ὪΩ ὫΩ ὬΩ ὭΩ ὮΩ ὯΩ ὰα άα ὲε έε ὴη ήη ὶι ίι ὸο όο ὺυ ύυ \
    ὼω ώω ᾀα ᾁα ᾂα ᾃα ᾄα ᾅα ᾆα ᾇα ᾈΑ ᾉΑ ᾊΑ ᾋΑ ᾌΑ ᾍΑ ᾎΑ ᾏΑ ᾐη ᾑη ᾒη ᾓη ᾔη ᾕη ᾖη ᾗη ᾘΗ ᾙΗ ᾚΗ ᾛΗ \
    ᾜΗ ᾝΗ ᾞΗ ᾟΗ ᾠω ᾡω ᾢω ᾣω ᾤω ᾥω ᾦω ᾧω ᾨΩ ᾩΩ ᾪΩ ᾫΩ ᾬΩ ᾭΩ ᾮΩ ᾯΩ ᾰα ᾱα ᾲα ᾳα ᾴα ᾶα ᾷα ᾸΑ ᾹΑ ᾺΑ \
    ΆΑ ᾼΑ ιι ῂη ῃη ῄη ῆη ῇη ῈΕ ΈΕ ῊΗ ΉΗ ῌΗ ῐι ῑι ῒι ΐι ῖι ῗι ῘΙ ῙΙ ῚΙ ΊΙ ῠυ ῡυ ῢυ ΰυ ῤρ ῥρ ῦυ \
    ῧυ ῨΥ ῩΥ ῪΥ ΎΥ ῬΡ ῲω ῳω ῴω ῶω ῷω ῸΟ ΌΟ ῺΩ ΏΩ ῼΩ ⁰0 ⁱi ⁴4 ⁵5 ⁶6 ⁷7 ⁸8 ⁹9 ⁿn ₀0 ₁1 ₂2 ₃3 ₄4 \
    ₅5 ₆6 ₇7 ₈8 ₉9 ₐa ₑe ₒo ₓx ₔə ₕh ₖk ₗl ₘm ₙn ₚp ₛs ₜt ₨Rs ℀a/c ℁a/s ℂC ℃°C ℅c/o ℆c/u ℇƐ \
    ℉°F ℊg ℋH ℌH ℍH ℎh ℏħ ℐI ℑI ℒL ℓl ℕN №No ℙP ℚQ ℛR ℜR ℝR ℠SM ℡TEL ™TM ℤZ ΩΩ ℨZ KK ÅA ℬB ℭC \
    ℯe ℰE ℱF ℳM ℴo ℵא ℶב ℷג ℸד ℹi ℻FAX ℼπ ℽγ ℾΓ ℿΠ ⅅD ⅆd ⅇe ⅈi ⅉj ⅐1⁄7 ⅑1⁄9 ⅒1⁄10 ⅓1⁄3 ⅔2⁄3 \
    ⅕1⁄5 ⅖2⁄5 ⅗3⁄5 ⅘4⁄5 ⅙1⁄6 ⅚5⁄6 ⅛1⁄8 ⅜3⁄8 ⅝5⁄8 ⅞7⁄8 ⅟1⁄ ⅠI ⅡII ⅢIII ⅣIV ⅤV ⅥVI ⅦVII ⅧVIII \
    ⅨIX ⅩX ⅪXI ⅫXII ⅬL ⅭC ⅮD ⅯM ⅰi ⅱii ⅲiii ⅳiv ⅴv ⅵvi ⅶvii ⅷviii ⅸix ⅹx ⅺxi ⅻxii ⅼl ⅽc ⅾd ⅿm \
    ↉0⁄3 ①1 ②2 ③3 ④4 ⑤5 ⑥6 ⑦7 ⑧8 ⑨9 ⑩10 ⑪11 ⑫12 ⑬13 ⑭14 ⑮15 ⑯16 ⑰17 ⑱18 ⑲19 ⑳20 ⑴(1) ⑵(2) ⑶(3) \
    ⑷(4) ⑸(5) ⑹(6) ⑺(7) ⑻(8) ⑼(9) ⑽(10) ⑾(11) ⑿(12) ⒀(13) ⒁(14) ⒂(15) ⒃(16) ⒄(17) ⒅(18) ⒆(19) \
    ⒇(20) ⒈1. ⒉2. ⒊3. ⒋4. ⒌5. ⒍6. ⒎7. ⒏8. ⒐9. ⒑10. ⒒11. ⒓12. ⒔13. ⒕14. ⒖15. ⒗16. ⒘17. ⒙18. \
    ⒚19. ⒛20. ⒜(a) ⒝(b) ⒞(c) ⒟(d) ⒠(e) ⒡(f) ⒢(g) ⒣(h) ⒤(i) ⒥(j) ⒦(k) ⒧(l) ⒨(m) ⒩(n) ⒪(o) ⒫(p) \
    ⒬(q) ⒭(r) ⒮(s) ⒯(t) ⒰(u) ⒱(v) ⒲(w) ⒳(x) ⒴(y) ⒵(z) ⒶA ⒷB ⒸC ⒹD ⒺE ⒻF ⒼG ⒽH ⒾI ⒿJ ⓀK ⓁL ⓂM \
    ⓃN ⓄO ⓅP ⓆQ ⓇR ⓈS ⓉT ⓊU ⓋV ⓌW ⓍX ⓎY ⓏZ ⓐa ⓑb ⓒc ⓓd ⓔe ⓕf ⓖg ⓗh ⓘi ⓙj ⓚk ⓛl ⓜm ⓝn ⓞo ⓟp ⓠq \
    ⓡr ⓢs ⓣt ⓤu ⓥv ⓦw ⓧx ⓨy ⓩz ⓪0 ⱼj ⱽV ⵯⵡ ⺟母 ⻳龟 ⼀一 ⼁丨 ⼂丶 ⼃丿 ⼄乙 ⼅亅 ⼆二 ⼇亠 ⼈人 ⼉儿 ⼊入 ⼋八 ⼌冂 ⼍冖 ⼎冫 \
    ⼏几 ⼐凵 ⼑刀 ⼒力 ⼓勹 ⼔匕 ⼕匚 ⼖匸 ⼗十 ⼘卜 ⼙卩 ⼚厂 ⼛厶 ⼜又 ⼝口 ⼞囗 ⼟土 ⼠士 ⼡夂 ⼢夊 ⼣夕 ⼤大 ⼥女 ⼦子 ⼧宀 ⼨寸 ⼩小 ⼪尢 ⼫尸 ⼬屮 \
    ⼭山 ⼮巛 ⼯工 ⼰己 ⼱巾 ⼲干 ⼳幺 ⼴广 ⼵廴 ⼶廾 ⼷弋 ⼸弓 ⼹彐 ⼺彡 ⼻彳 ⼼心 ⼽戈 ⼾戶 ⼿手 ⽀支 ⽁攴 ⽂文 ⽃斗 ⽄斤 ⽅方 ⽆无 ⽇日 ⽈曰 ⽉月 ⽊木 \
    ⽋欠 ⽌止 ⽍歹 ⽎殳 ⽏毋 ⽐比 ⽑毛 ⽒氏 ⽓气 ⽔水 ⽕火 ⽖爪 ⽗父 ⽘爻 ⽙爿 ⽚片 ⽛牙 ⽜牛 ⽝犬 ⽞玄 ⽟玉 ⽠瓜 ⽡瓦 ⽢甘 ⽣生 ⽤用 ⽥田 ⽦疋 ⽧疒 ⽨癶 \
    ⽩白 ⽪皮 ⽫皿 ⽬目 ⽭矛 ⽮矢 ⽯石 ⽰示 ⽱禸 ⽲禾 ⽳穴 ⽴立 ⽵竹 ⽶米 ⽷糸 ⽸缶 ⽹网 ⽺羊 ⽻羽 ⽼老 ⽽而 ⽾耒 ⽿耳 ⾀聿 ⾁肉 ⾂臣 ⾃自 ⾄至 ⾅臼 ⾆舌 \
    ⾇舛 ⾈舟 ⾉艮 ⾊色 ⾋艸 ⾌虍 ⾍虫 ⾎血 ⾏行 ⾐衣 ⾑襾 ⾒見 ⾓角 ⾔言 ⾕谷 ⾖豆 ⾗豕 ⾘豸 ⾙貝 ⾚赤 ⾛走 ⾜足 ⾝身 ⾞車 ⾟辛 ⾠辰 ⾡辵 ⾢邑 ⾣酉 ⾤釆 \
    ⾥里 ⾦金 ⾧長 ⾨門 ⾩阜 ⾪隶 ⾫隹 ⾬雨 ⾭靑 ⾮非 ⾯面 ⾰革 ⾱韋 ⾲韭 ⾳音 ⾴頁 ⾵風 ⾶飛 ⾷食 ⾸首 ⾹香 ⾺馬 ⾻骨 ⾼高 ⾽髟 ⾾鬥 ⾿鬯 ⿀鬲 ⿁鬼 ⿂魚 \
    ⿃鳥 ⿄鹵 ⿅鹿 ⿆麥 ⿇麻 ⿈黃 ⿉黍 ⿊黑 ⿋黹 ⿌黽 ⿍鼎 ⿎鼓 ⿏鼠 ⿐鼻 ⿑齊 ⿒齒 ⿓龍 ⿔龜 ⿕龠 〸十 〹卄 〺卅 がか ぎき ぐく げけ ごこ ざさ じし ずす \
    ぜせ ぞそ だた ぢち づつ でて どと ばは ぱは びひ ぴひ ぶふ ぷふ べへ ぺへ ぼほ ぽほ ゔう ゞゝ ゟより ガカ ギキ グク ゲケ ゴコ ザサ ジシ ズス ゼセ ゾソ \
    ダタ ヂチ ヅツ デテ ドト バハ パハ ビヒ ピヒ ブフ プフ ベヘ ペヘ ボホ ポホ ヴウ ヷワ ヸヰ ヹヱ ヺヲ ヾヽ ヿコト ㄱᄀ ㄲᄁ ㄳᆪ ㄴᄂ ㄵᆬ ㄶᆭ ㄷᄃ ㄸᄄ \
    ㄹᄅ ㄺᆰ ㄻᆱ ㄼᆲ ㄽᆳ ㄾᆴ ㄿᆵ ㅀᄚ ㅁᄆ ㅂᄇ ㅃᄈ ㅄᄡ ㅅᄉ ㅆᄊ ㅇᄋ ㅈᄌ ㅉᄍ ㅊᄎ ㅋᄏ ㅌᄐ ㅍᄑ ㅎᄒ ㅏᅡ ㅐᅢ ㅑᅣ ㅒᅤ ㅓᅥ ㅔᅦ ㅕᅧ ㅖᅨ \
    ㅗᅩ ㅘᅪ ㅙᅫ ㅚᅬ ㅛᅭ ㅜᅮ ㅝᅯ ㅞᅰ ㅟᅱ ㅠᅲ ㅡᅳ ㅢᅴ ㅣᅵ ㅤᅠ ㅥᄔ ㅦᄕ ㅧᇇ ㅨᇈ ㅩᇌ ㅪᇎ ㅫᇓ ㅬᇗ ㅭᇙ ㅮᄜ ㅯᇝ ㅰᇟ ㅱᄝ ㅲᄞ ㅳᄠ ㅴᄢ \
    ㅵᄣ ㅶᄧ ㅷᄩ ㅸᄫ ㅹᄬ ㅺᄭ ㅻᄮ ㅼᄯ ㅽᄲ ㅾᄶ ㅿᅀ ㆀᅇ ㆁᅌ ㆂᇱ ㆃᇲ ㆄᅗ ㆅᅘ ㆆᅙ ㆇᆄ ㆈᆅ ㆉᆈ ㆊᆑ ㆋᆒ ㆌᆔ ㆍᆞ ㆎᆡ ㆒一 ㆓二 ㆔三 ㆕四 \
    ㆖上 ㆗中 ㆘下 ㆙甲 ㆚乙 ㆛丙 ㆜丁 ㆝天 ㆞地 ㆟人 ㈀(ᄀ) ㈁(ᄂ) ㈂(ᄃ) ㈃(ᄅ) ㈄(ᄆ) ㈅(ᄇ) ㈆(ᄉ) ㈇(ᄋ) ㈈(ᄌ) ㈉(ᄎ) ㈊(ᄏ) ㈋(ᄐ) \
    ㈌(ᄑ) ㈍(ᄒ) ㈎(가) ㈏(나) ㈐(다) ㈑(라) ㈒(마) ㈓(바) ㈔(사) ㈕(아) ㈖(자) ㈗(차) ㈘(카) ㈙(타) ㈚(파) \
    ㈛(하) ㈜(주) ㈝(오전) ㈞(오후) ㈠(一) ㈡(二) ㈢(三) ㈣(四) ㈤(五) ㈥(六) ㈦(七) ㈧(八) ㈨(九) ㈩(十) ㈪(月) ㈫(火) \
    ㈬(水) ㈭(木) ㈮(金) ㈯(土) ㈰(日) ㈱(株) ㈲(有) ㈳(社) ㈴(名) ㈵(特) ㈶(財) ㈷(祝) ㈸(労) ㈹(代) ㈺(呼) ㈻(学) ㈼(監) ㈽(企) \
    ㈾(資) ㈿(協) ㉀(祭) ㉁(休) ㉂(自) ㉃(至) ㉄問 ㉅幼 ㉆文 ㉇箏 ㉐PTE ㉑21 ㉒22 ㉓23 ㉔24 ㉕25 ㉖26 ㉗27 ㉘28 ㉙29 ㉚30 ㉛31 \
    ㉜32 ㉝33 ㉞34 ㉟35 ㉠ᄀ ㉡ᄂ ㉢ᄃ ㉣ᄅ ㉤ᄆ ㉥ᄇ ㉦ᄉ ㉧ᄋ ㉨ᄌ ㉩ᄎ ㉪ᄏ ㉫ᄐ ㉬ᄑ ㉭ᄒ ㉮가 ㉯나 ㉰다 ㉱라 ㉲마 ㉳바 ㉴사 ㉵아 \
    ㉶자 ㉷차 ㉸카 ㉹타 ㉺파 ㉻하 ㉼참고 ㉽주의 ㉾우 ㊀一 ㊁二 ㊂三 ㊃四 ㊄五 ㊅六 ㊆七 ㊇八 ㊈九 ㊉十 ㊊月 ㊋火 ㊌水 ㊍木 ㊎金 ㊏土 \
    ㊐日 ㊑株 ㊒有 ㊓社 ㊔名 ㊕特 ㊖財 ㊗祝 ㊘労 ㊙秘 ㊚男 ㊛女 ㊜適 ㊝優 ㊞印 ㊟注 ㊠項 ㊡休 ㊢写 ㊣正 ㊤上 ㊥中 ㊦下 ㊧左 ㊨右 ㊩医 ㊪宗 ㊫学 ㊬監 ㊭企 \
    ㊮資 ㊯協 ㊰夜 ㊱36 ㊲37 ㊳38 ㊴39 ㊵40 ㊶41 ㊷42 ㊸43 ㊹44 ㊺45 ㊻46 ㊼47 ㊽48 ㊾49 ㊿50 ㋀1月 ㋁2月 ㋂3月 ㋃4月 ㋄5月 \
    ㋅6月 ㋆7月 ㋇8月 ㋈9月 ㋉10月 ㋊11月 ㋋12月 ㋌Hg ㋍erg ㋎eV ㋏LTD ㋐ア ㋑イ ㋒ウ ㋓エ ㋔オ ㋕カ ㋖キ ㋗ク ㋘ケ ㋙コ ㋚サ ㋛シ ㋜ス ㋝セ \
    ㋞ソ ㋟タ ㋠チ ㋡ツ ㋢テ ㋣ト ㋤ナ ㋥ニ ㋦ヌ ㋧ネ ㋨ノ ㋩ハ ㋪ヒ ㋫フ ㋬ヘ ㋭ホ ㋮マ ㋯ミ ㋰ム ㋱メ ㋲モ ㋳ヤ ㋴ユ ㋵ヨ ㋶ラ ㋷リ ㋸ル ㋹レ ㋺ロ ㋻ワ \
    ㋼ヰ ㋽ヱ ㋾ヲ ㋿令和 ㌀アハート ㌁アルファ ㌂アンヘア ㌃アール ㌄イニンク ㌅インチ ㌆ウォン ㌇エスクート ㌈エーカー ㌉オンス ㌊オーム ㌋カイリ ㌌カラット \
    ㌍カロリー ㌎カロン ㌏カンマ ㌐キカ ㌑キニー ㌒キュリー ㌓キルター ㌔キロ ㌕キロクラム ㌖キロメートル ㌗キロワット ㌘クラム ㌙クラムトン ㌚クルセイロ ㌛クローネ \
    ㌜ケース ㌝コルナ ㌞コーホ ㌟サイクル ㌠サンチーム ㌡シリンク ㌢センチ ㌣セント ㌤タース ㌥テシ ㌦トル ㌧トン ㌨ナノ ㌩ノット ㌪ハイツ ㌫ハーセント ㌬ハーツ \
    ㌭ハーレル ㌮ヒアストル ㌯ヒクル ㌰ヒコ ㌱ヒル ㌲ファラット ㌳フィート ㌴フッシェル ㌵フラン ㌶ヘクタール ㌷ヘソ ㌸ヘニヒ ㌹ヘルツ ㌺ヘンス ㌻ヘーシ ㌼ヘータ \
    ㌽ホイント ㌾ホルト ㌿ホン ㍀ホント ㍁ホール ㍂ホーン ㍃マイクロ ㍄マイル ㍅マッハ ㍆マルク ㍇マンション ㍈ミクロン ㍉ミリ ㍊ミリハール ㍋メカ ㍌メカトン ㍍メートル \
    ㍎ヤート ㍏ヤール ㍐ユアン ㍑リットル ㍒リラ ㍓ルヒー ㍔ルーフル ㍕レム ㍖レントケン ㍗ワット ㍘0点 ㍙1点 ㍚2点 ㍛3点 ㍜4点 ㍝5点 ㍞6点 ㍟7点 ㍠8点 \
    ㍡9点 ㍢10点 ㍣11点 ㍤12点 ㍥13点 ㍦14点 ㍧15点 ㍨16点 ㍩17点 ㍪18点 ㍫19点 ㍬20点 ㍭21点 ㍮22点 ㍯23点 ㍰24点 ㍱hPa ㍲da \
    ㍳AU ㍴bar ㍵oV ㍶pc ㍷dm ㍸dm2 ㍹dm3 ㍺IU ㍻平成 ㍼昭和 ㍽大正 ㍾明治 ㍿株式会社 ㎀pA ㎁nA ㎂μA ㎃mA ㎄kA ㎅KB ㎆MB ㎇GB \
    ㎈cal ㎉kcal ㎊pF ㎋nF ㎌μF ㎍μg ㎎mg ㎏kg ㎐Hz ㎑kHz ㎒MHz ㎓GHz ㎔THz ㎕μl ㎖ml ㎗dl ㎘kl ㎙fm ㎚nm ㎛μm ㎜mm \
    ㎝cm ㎞km ㎟mm2 ㎠cm2 ㎡m2 ㎢km2 ㎣mm3 ㎤cm3 ㎥m3 ㎦km3 ㎧m∕s ㎨m∕s2 ㎩Pa ㎪kPa ㎫MPa ㎬GPa ㎭rad ㎮rad∕s \
    ㎯rad∕s2 ㎰ps ㎱ns ㎲μs ㎳ms ㎴pV ㎵nV ㎶μV ㎷mV ㎸kV ㎹MV ㎺pW ㎻nW ㎼μW ㎽mW ㎾kW ㎿MW ㏀kΩ ㏁MΩ ㏂a.m. ㏃Bq \
    ㏄cc ㏅cd ㏆C∕kg ㏇Co. ㏈dB ㏉Gy ㏊ha ㏋HP ㏌in ㏍KK ㏎KM ㏏kt ㏐lm ㏑ln ㏒log ㏓lx ㏔mb ㏕mil ㏖mol ㏗PH \
    ㏘p.m. ㏙PPM ㏚PR ㏛sr ㏜Sv ㏝Wb ㏞V∕m ㏟A∕m ㏠1日 ㏡2日 ㏢3日 ㏣4日 ㏤5日 ㏥6日 ㏦7日 ㏧8日 ㏨9日 ㏩10日 ㏪11日 ㏫12日 \
    ㏬13日 ㏭14日 ㏮15日 ㏯16日 ㏰17日 ㏱18日 ㏲19日 ㏳20日 ㏴21日 ㏵22日 ㏶23日 ㏷24日 ㏸25日 ㏹26日 ㏺27日 ㏻28日 ㏼29日 ㏽30日 \
    ㏾31日 ㏿gal ꚜъ ꚝь ꝰꝯ ꟱S ꟲC ꟳF ꟴQ ꟸĦ ꟹœ ꭜꜧ ꭝꬷ ꭞɫ ꭟꭒ ꭩʍ 豈豈 更更 車車 賈賈 滑滑 串串 句句 龜龜 龜龜 契契 金金 喇喇 奈奈 \
    懶懶 癩癩 羅羅 蘿蘿 螺螺 裸裸 邏邏 樂樂 洛洛 烙烙 珞珞 落落 酪酪 駱駱 亂亂 卵卵 欄欄 爛爛 蘭蘭 鸞鸞 嵐嵐 濫濫 藍藍 襤襤 拉拉 臘臘 蠟蠟 廊廊 朗朗 浪浪 \
    狼狼 郎郎 來來 冷冷 勞勞 擄擄 櫓櫓 爐爐 盧盧 老老 蘆蘆 虜虜 路路 露露 魯魯 鷺鷺 碌碌 祿祿 綠綠 菉菉 錄錄 鹿鹿 論論 壟壟 弄弄 籠籠 聾聾 牢牢 磊磊 賂賂 \
    雷雷 壘壘 屢屢 樓樓 淚淚 漏漏 累累 縷縷 陋陋 勒勒 肋肋 凜凜 凌凌 稜稜 綾綾 菱菱 陵陵 讀讀 拏拏 樂樂 諾諾 丹丹 寧寧 怒怒 率率 異異 北北 磻磻 便便 復復 \
    不不 泌泌 數數 索索 參參 塞塞 省省 葉葉 說說 殺殺 辰辰 沈沈 拾拾 若若 掠掠 略略 亮亮 兩兩 凉凉 梁梁 糧糧 良良 諒諒 量量 勵勵 呂呂 女女 廬廬 旅旅 濾濾 \
    礪礪 閭閭 驪驪 麗麗 黎黎 力力 曆曆 歷歷 轢轢 年年 憐憐 戀戀 撚撚 漣漣 煉煉 璉璉 秊秊 練練 聯聯 輦輦 蓮蓮 連連 鍊鍊 列列 劣劣 咽咽 烈烈 裂裂 說說 廉廉 \
    念念 捻捻 殮殮 簾簾 獵獵 令令 囹囹 寧寧 嶺嶺 怜怜 玲玲 瑩瑩 羚羚 聆聆 鈴鈴 零零 靈靈 領領 例例 禮禮 醴醴 隸隸 惡惡 了了 僚僚 寮寮 尿尿 料料 樂樂 燎燎 \
    療療 蓼蓼 遼遼 龍龍 暈暈 阮阮 劉劉 杻杻 柳柳 流流 溜溜 琉琉 留留 硫硫 紐紐 類類 六六 戮戮 陸陸 倫倫 崙崙 淪淪 輪輪 律律 慄慄 栗栗 率率 隆隆 利利 吏吏 \
    履履 易易 李李 梨梨 泥泥 理理 痢痢 罹罹 裏裏 裡裡 里里 離離 匿匿 溺溺 吝吝 燐燐 璘璘 藺藺 隣隣 鱗鱗 麟麟 林林 淋淋 臨臨 立立 笠笠 粒粒 狀狀 炙炙 識識 \
    什什 茶茶 刺刺 切切 度度 拓拓 糖糖 宅宅 洞洞 暴暴 輻輻 行行 降降 見見 廓廓 兀兀 嗀嗀 塚塚 晴晴 凞凞 猪猪 益益 礼礼 神神 祥祥 福福 靖靖 精精 羽羽 蘒蘒 \
    諸諸 逸逸 都都 飯飯 飼飼 館館 鶴鶴 郞郞 隷隷 侮侮 僧僧 免免 勉勉 勤勤 卑卑 喝喝 嘆嘆 器器 塀塀 墨墨 層層 屮屮 悔悔 慨慨 憎憎 懲懲 敏敏 既既 暑暑 梅梅 \
    海海 渚渚 漢漢 煮煮 爫爫 琢琢 碑碑 社社 祉祉 祈祈 祐祐 祖祖 祝祝 禍禍 禎禎 穀穀 突突 節節 練練 縉縉 繁繁 署署 者者 臭臭 艹艹 艹艹 著著 褐褐 視視 謁謁 \
    謹謹 賓賓 贈贈 辶辶 逸逸 難難 響響 頻頻 恵恵 𤋮𤋮 舘舘 並並 况况 全全 侀侀 充充 冀冀 勇勇 勺勺 喝喝 啕啕 喙喙 嗢嗢 塚塚 墳墳 奄奄 奔奔 婢婢 嬨嬨 廒廒 \
    廙廙 彩彩 徭徭 惘惘 慎慎 愈愈 憎憎 慠慠 懲懲 戴戴 揄揄 搜搜 摒摒 敖敖 晴晴 朗朗 望望 杖杖 歹歹 殺殺 流流 滛滛 滋滋 漢漢 瀞瀞 煮煮 瞧瞧 爵爵 犯犯 猪猪 \
    瑱瑱 甆甆 画画 瘝瘝 瘟瘟 益益 盛盛 直直 睊睊 着着 磌磌 窱窱 節節 类类 絛絛 練練 缾缾 者者 荒荒 華華 蝹蝹 襁襁 覆覆 視視 調調 諸諸 請請 謁謁 諾諾 諭諭 \
    謹謹 變變 贈贈 輸輸 遲遲 醙醙 鉶鉶 陼陼 難難 靖靖 韛韛 響響 頋頋 頻頻 鬒鬒 龜龜 𢡊𢡊 𢡄𢡄 𣏕𣏕 㮝㮝 䀘䀘 䀹䀹 𥉉𥉉 𥳐𥳐 𧻓𧻓 齃齃 龎龎 ﬀff \
    ﬁfi ﬂfl ﬃffi ﬄffl ﬅst ﬆst ﬓմն ﬔմե ﬕմի ﬖվն ﬗմխ יִי ײַײ ﬠע ﬡא ﬢד ﬣה ﬤכ ﬥל ﬦם ﬧר ﬨת שׁש שׂש שּׁש שּׂש \
    אַא אָא אּא בּב גּג דּד הּה וּו זּז טּט יּי ךּך כּכ לּל מּמ נּנ סּס ףּף פּפ צּצ קּק רּר שּש תּת וֹו בֿב כֿכ פֿפ ﭏאל ﭐٱ \
    ﭑٱ ﭒٻ ﭓٻ ﭔٻ ﭕٻ ﭖپ ﭗپ ﭘپ ﭙپ ﭚڀ ﭛڀ ﭜڀ ﭝڀ ﭞٺ ﭟٺ ﭠٺ ﭡٺ ﭢٿ ﭣٿ ﭤٿ ﭥٿ ﭦٹ ﭧٹ ﭨٹ ﭩٹ ﭪڤ ﭫڤ ﭬڤ ﭭڤ ﭮڦ \
    ﭯڦ ﭰڦ ﭱڦ ﭲڄ ﭳڄ ﭴڄ ﭵڄ ﭶڃ ﭷڃ ﭸڃ ﭹڃ ﭺچ ﭻچ ﭼچ ﭽچ ﭾڇ ﭿڇ ﮀڇ ﮁڇ ﮂڍ ﮃڍ ﮄڌ ﮅڌ ﮆڎ ﮇڎ ﮈڈ ﮉڈ ﮊژ ﮋژ ﮌڑ \
    ﮍڑ ﮎک ﮏک ﮐک ﮑک ﮒگ ﮓگ ﮔگ ﮕگ ﮖڳ ﮗڳ ﮘڳ ﮙڳ ﮚڱ ﮛڱ ﮜڱ ﮝڱ ﮞں ﮟں ﮠڻ ﮡڻ ﮢڻ ﮣڻ ﮤە ﮥە ﮦہ ﮧہ ﮨہ ﮩہ ﮪھ \
    ﮫھ ﮬھ ﮭھ ﮮے ﮯے ﮰے ﮱے ﯓڭ ﯔڭ ﯕڭ ﯖڭ ﯗۇ ﯘۇ ﯙۆ ﯚۆ ﯛۈ ﯜۈ ﯝۇٴ ﯞۋ ﯟۋ ﯠۅ ﯡۅ ﯢۉ ﯣۉ ﯤې ﯥې ﯦې ﯧې ﯨى ﯩى \
    ﯪيا ﯫيا ﯬيە ﯭيە ﯮيو ﯯيو ﯰيۇ ﯱيۇ ﯲيۆ ﯳيۆ ﯴيۈ ﯵيۈ ﯶيې ﯷيې ﯸيې ﯹيى ﯺيى ﯻيى ﯼی ﯽی ﯾی ﯿی ﰀيج \
    ﰁيح ﰂيم ﰃيى ﰄيي ﰅبج ﰆبح ﰇبخ ﰈبم ﰉبى ﰊبي ﰋتج ﰌتح ﰍتخ ﰎتم ﰏتى ﰐتي ﰑثج ﰒثم ﰓثى ﰔثي ﰕجح ﰖجم \
    ﰗحج ﰘحم ﰙخج ﰚخح ﰛخم ﰜسج ﰝسح ﰞسخ ﰟسم ﰠصح ﰡصم ﰢضج ﰣضح ﰤضخ ﰥضم ﰦطح ﰧطم ﰨظم ﰩعج ﰪعم ﰫغج ﰬغم \
    ﰭفج ﰮفح ﰯفخ ﰰفم ﰱفى ﰲفي ﰳقح ﰴقم ﰵقى ﰶقي ﰷكا ﰸكج ﰹكح ﰺكخ ﰻكل ﰼكم ﰽكى ﰾكي ﰿلج ﱀلح ﱁلخ ﱂلم \
    ﱃلى ﱄلي ﱅمج ﱆمح ﱇمخ ﱈمم ﱉمى ﱊمي ﱋنج ﱌنح ﱍنخ ﱎنم ﱏنى ﱐني ﱑهج ﱒهم ﱓهى ﱔهي ﱕيج ﱖيح ﱗيخ ﱘيم \
    ﱙيى ﱚيي ﱛذ ﱜر ﱝى ﱞ- ﱟ- ﱠ- ﱡ- ﱢ- ﱣ- ﱤير ﱥيز ﱦيم ﱧين ﱨيى ﱩيي ﱪبر ﱫبز ﱬبم ﱭبن ﱮبى ﱯبي ﱰتر ﱱتز \
    ﱲتم ﱳتن ﱴتى ﱵتي ﱶثر ﱷثز ﱸثم ﱹثن ﱺثى ﱻثي ﱼفى ﱽفي ﱾقى ﱿقي ﲀكا ﲁكل ﲂكم ﲃكى ﲄكي ﲅلم ﲆلى ﲇلي \
    ﲈما ﲉمم ﲊنر ﲋنز ﲌنم ﲍنن ﲎنى ﲏني ﲐى ﲑير ﲒيز ﲓيم ﲔين ﲕيى ﲖيي ﲗيج ﲘيح ﲙيخ ﲚيم ﲛيه ﲜبج ﲝبح ﲞبخ \
    ﲟبم ﲠبه ﲡتج ﲢتح ﲣتخ ﲤتم ﲥته ﲦثم ﲧجح ﲨجم ﲩحج ﲪحم ﲫخج ﲬخم ﲭسج ﲮسح ﲯسخ ﲰسم ﲱصح ﲲصخ ﲳصم ﲴضج \
    ﲵضح ﲶضخ ﲷضم ﲸطح ﲹظم ﲺعج ﲻعم ﲼغج ﲽغم ﲾفج ﲿفح ﳀفخ ﳁفم ﳂقح ﳃقم ﳄكج ﳅكح ﳆكخ ﳇكل ﳈكم ﳉلج ﳊلح \
    ﳋلخ ﳌلم ﳍله ﳎمج ﳏمح ﳐمخ ﳑمم ﳒنج ﳓنح ﳔنخ ﳕنم ﳖنه ﳗهج ﳘهم ﳙه ﳚيج ﳛيح ﳜيخ ﳝيم ﳞيه ﳟيم ﳠيه ﳡبم \
    ﳢبه ﳣتم ﳤته ﳥثم ﳦثه ﳧسم ﳨسه ﳩشم ﳪشه ﳫكل ﳬكم ﳭلم ﳮنم ﳯنه ﳰيم ﳱيه ﳲـ ﳳـ ﳴـ ﳵطى ﳶطي ﳷعى ﳸعي \
    ﳹغى ﳺغي ﳻسى ﳼسي ﳽشى ﳾشي ﳿحى ﴀحي ﴁجى ﴂجي ﴃخى ﴄخي ﴅصى ﴆصي ﴇضى ﴈضي ﴉشج ﴊشح ﴋشخ ﴌشم ﴍشر ﴎسر \
    ﴏصر ﴐضر ﴑطى ﴒطي ﴓعى ﴔعي ﴕغى ﴖغي ﴗسى ﴘسي ﴙشى ﴚشي ﴛحى ﴜحي ﴝجى ﴞجي ﴟخى ﴠخي ﴡصى ﴢصي ﴣضى ﴤضي \
    ﴥشج ﴦشح ﴧشخ ﴨشم ﴩشر ﴪسر ﴫصر ﴬضر ﴭشج ﴮشح ﴯشخ ﴰشم ﴱسه ﴲشه ﴳطم ﴴسج ﴵسح ﴶسخ ﴷشج ﴸشح ﴹشخ ﴺطم \
    ﴻظم ﴼا ﴽا ﵐتجم ﵑتحج ﵒتحج ﵓتحم ﵔتخم ﵕتمج ﵖتمح ﵗتمخ ﵘجمح ﵙجمح ﵚحمي ﵛحمى ﵜسحج ﵝسجح ﵞسجى ﵟسمح \
    ﵠسمح ﵡسمج ﵢسمم ﵣسمم ﵤصحح ﵥصحح ﵦصمم ﵧشحم ﵨشحم ﵩشجي ﵪشمخ ﵫشمخ ﵬشمم ﵭشمم ﵮضحى ﵯضخم ﵰضخم ﵱطمح \
    ﵲطمح ﵳطمم ﵴطمي ﵵعجم ﵶعمم ﵷعمم ﵸعمى ﵹغمم ﵺغمي ﵻغمى ﵼفخم ﵽفخم ﵾقمح ﵿقمم ﶀلحم ﶁلحي ﶂلحى ﶃلجج \
    ﶄلجج ﶅلخم ﶆلخم ﶇلمح ﶈلمح ﶉمحج ﶊمحم ﶋمحي ﶌمجح ﶍمجم ﶎمخج ﶏمخم ﶒمجخ ﶓهمج ﶔهمم ﶕنحم ﶖنحى ﶗنجم \
    ﶘنجم ﶙنجى ﶚنمي ﶛنمى ﶜيمم ﶝيمم ﶞبخي ﶟتجي ﶠتجى ﶡتخي ﶢتخى ﶣتمي ﶤتمى ﶥجمي ﶦجحى ﶧجمى ﶨسخى ﶩصحي \
    ﶪشحي ﶫضحي ﶬلجي ﶭلمي ﶮيحي ﶯيجي ﶰيمي ﶱممي ﶲقمي ﶳنحي ﶴقمح ﶵلحم ﶶعمي ﶷكمي ﶸنجح ﶹمخي ﶺلجم ﶻكمم \
    ﶼلجم ﶽنجح ﶾجحي ﶿحجي ﷀمجي ﷁفمي ﷂبحي ﷃكمم ﷄعجم ﷅصمم ﷆسخي ﷇنجي ﷰصلے ﷱقلے ﷲالله ﷳاكبر ﷴمحمد \
    ﷵصلعم ﷶرسول ﷷعليه ﷸوسلم ﷹصلى ﷺصلى-الله-عليه-وسلم ﷻجل-جلاله ﷼ریال ﹰ- ﹱـ ﹲ- ﹴ- ﹶ- ﹷـ ﹸ- ﹹـ \
    ﹺ- ﹻـ ﹼ- ﹽـ ﹾ- ﹿـ ﺀء ﺁا ﺂا ﺃا ﺄا ﺅو ﺆو ﺇا ﺈا ﺉي ﺊي ﺋي ﺌي ﺍا ﺎا ﺏب ﺐب ﺑب ﺒب ﺓة ﺔة ﺕت ﺖت ﺗت \
    ﺘت ﺙث ﺚث ﺛث ﺜث ﺝج ﺞج ﺟج ﺠج ﺡح ﺢح ﺣح ﺤح ﺥخ ﺦخ ﺧخ ﺨخ ﺩد ﺪد ﺫذ ﺬذ ﺭر ﺮر ﺯز ﺰز ﺱس ﺲس ﺳس ﺴس ﺵش \
    ﺶش ﺷش ﺸش ﺹص ﺺص ﺻص ﺼص ﺽض ﺾض ﺿض ﻀض ﻁط ﻂط ﻃط ﻄط ﻅظ ﻆظ ﻇظ ﻈظ ﻉع ﻊع ﻋع ﻌع ﻍغ ﻎغ ﻏغ ﻐغ ﻑف ﻒف ﻓف \
    ﻔف ﻕق ﻖق ﻗق ﻘق ﻙك ﻚك ﻛك ﻜك ﻝل ﻞل ﻟل ﻠل ﻡم ﻢم ﻣم ﻤم ﻥن ﻦن ﻧن ﻨن ﻩه ﻪه ﻫه ﻬه ﻭو ﻮو ﻯى ﻰى ﻱي \
    ﻲي ﻳي ﻴي ﻵلا ﻶلا ﻷلا ﻸلا ﻹلا ﻺلا ﻻلا ﻼلا ０0 １1 ２2 ３3 ４4 ５5 ６6 ７7 ８8 ９9 ＡA ＢB ＣC ＤD ＥE ＦF \
    ＧG ＨH ＩI ＪJ ＫK ＬL ＭM ＮN ＯO ＰP ＱQ ＲR ＳS ＴT ＵU ＶV ＷW ＸX ＹY ＺZ ａa ｂb ｃc ｄd ｅe ｆf ｇg ｈh ｉi ｊj \
    ｋk ｌl ｍm ｎn ｏo ｐp ｑq ｒr ｓs ｔt ｕu ｖv ｗw ｘx ｙy ｚz ｦヲ ｧァ ｨィ ｩゥ ｪェ ｫォ ｬャ ｭュ ｮョ ｯッ ｰー ｱア ｲイ ｳウ \
    ｴエ ｵオ ｶカ ｷキ ｸク ｹケ ｺコ ｻサ ｼシ ｽス ｾセ ｿソ ﾀタ ﾁチ ﾂツ ﾃテ ﾄト ﾅナ ﾆニ ﾇヌ ﾈネ ﾉノ ﾊハ ﾋヒ ﾌフ ﾍヘ ﾎホ ﾏマ ﾐミ ﾑム \
    ﾒメ ﾓモ ﾔヤ ﾕユ ﾖヨ ﾗラ ﾘリ ﾙル ﾚレ ﾛロ ﾜワ ﾝン ﾞ ﾟ ﾠᅠ ﾡᄀ ﾢᄁ ﾣᆪ ﾤᄂ ﾥᆬ ﾦᆭ ﾧᄃ ﾨᄄ ﾩᄅ ﾪᆰ ﾫᆱ ﾬᆲ ﾭᆳ ﾮᆴ ﾯᆵ ﾰᄚ \
    ﾱᄆ ﾲᄇ ﾳᄈ ﾴᄡ ﾵᄉ ﾶᄊ ﾷᄋ ﾸᄌ ﾹᄍ ﾺᄎ ﾻᄏ ﾼᄐ ﾽᄑ ﾾᄒ ￂᅡ ￃᅢ ￄᅣ ￅᅤ ￆᅥ ￇᅦ ￊᅧ ￋᅨ ￌᅩ ￍᅪ ￎᅫ ￏᅬ ￒᅭ ￓᅮ ￔᅯ ￕᅰ \
    ￖᅱ ￗᅲ ￚᅳ ￛᅴ ￜᅵ 𐗉𐗒 𐗤𐗚 𐞁ː 𐞂ˑ 𐞃æ 𐞄ʙ 𐞅ɓ 𐞇ʣ 𐞈ꭦ 𐞉ʥ 𐞊ʤ 𐞋ɖ 𐞌ɗ 𐞍ᶑ 𐞎ɘ 𐞏ɞ 𐞐ʩ 𐞑ɤ \
    𐞒ɢ 𐞓ɠ 𐞔ʛ 𐞕ħ 𐞖ʜ 𐞗ɧ 𐞘ʄ 𐞙ʪ 𐞚ʫ 𐞛ɬ 𐞜𝼄 𐞝ꞎ 𐞞ɮ 𐞟𝼅 𐞠ʎ 𐞡𝼆 𐞢ø 𐞣ɶ 𐞤ɷ 𐞥q 𐞦ɺ \
    𐞧𝼈 𐞨ɽ 𐞩ɾ 𐞪ʀ 𐞫ʨ 𐞬ʦ 𐞭ꭧ 𐞮ʧ 𐞯ʈ 𐞰ⱱ 𐞲ʏ 𐞳ʡ 𐞴ʢ 𐞵ʘ 𐞶ǀ 𐞷ǁ 𐞸ǂ 𐞹𝼊 𐞺𝼞 𑂚𑂙 𑂜𑂛 \
    𑂫𑂥 𑎃𑎂 𑎅𑎄 𑎎𑎋 𑎑𑎐 𖵨𖵨 𖵩𖵩 𖵪𖵪 𜳖A 𜳗B 𜳘C 𜳙D 𜳚E 𜳛F 𜳜G 𜳝H 𜳞I 𜳟J \
    𜳠K 𜳡L 𜳢M 𜳣N 𜳤O 𜳥P 𜳦Q 𜳧R 𜳨S 𜳩T 𜳪U 𜳫V 𜳬W 𜳭X 𜳮Y 𜳯Z 𜳰0 𜳱1 𜳲2 𜳳3 𜳴4 𜳵5 \
    𜳶6 𜳷7 𜳸8 𜳹9 𝐀A 𝐁B 𝐂C 𝐃D 𝐄E 𝐅F 𝐆G 𝐇H 𝐈I 𝐉J 𝐊K 𝐋L 𝐌M 𝐍N 𝐎O 𝐏P 𝐐Q 𝐑R \
    𝐒S 𝐓T 𝐔U 𝐕V 𝐖W 𝐗X 𝐘Y 𝐙Z 𝐚a 𝐛b 𝐜c 𝐝d 𝐞e 𝐟f 𝐠g 𝐡h 𝐢i 𝐣j 𝐤k 𝐥l 𝐦m 𝐧n \
    𝐨o 𝐩p 𝐪q 𝐫r 𝐬s 𝐭t 𝐮u 𝐯v 𝐰w 𝐱x 𝐲y 𝐳z 𝐴A 𝐵B 𝐶C 𝐷D 𝐸E 𝐹F 𝐺G 𝐻H 𝐼I 𝐽J \
    𝐾K 𝐿L 𝑀M 𝑁N 𝑂O 𝑃P 𝑄Q 𝑅R 𝑆S 𝑇T 𝑈U 𝑉V 𝑊W 𝑋X 𝑌Y 𝑍Z 𝑎a 𝑏b 𝑐c 𝑑d 𝑒e 𝑓f \
    𝑔g 𝑖i 𝑗j 𝑘k 𝑙l 𝑚m 𝑛n 𝑜o 𝑝p 𝑞q 𝑟r 𝑠s 𝑡t 𝑢u 𝑣v 𝑤w 𝑥x 𝑦y 𝑧z 𝑨A 𝑩B 𝑪C \
    𝑫D 𝑬E 𝑭F 𝑮G 𝑯H 𝑰I 𝑱J 𝑲K 𝑳L 𝑴M 𝑵N 𝑶O 𝑷P 𝑸Q 𝑹R 𝑺S 𝑻T 𝑼U 𝑽V 𝑾W 𝑿X 𝒀Y \
    𝒁Z 𝒂a 𝒃b 𝒄c 𝒅d 𝒆e 𝒇f 𝒈g 𝒉h 𝒊i 𝒋j 𝒌k 𝒍l 𝒎m 𝒏n 𝒐o 𝒑p 𝒒q 𝒓r 𝒔s 𝒕t 𝒖u \
    𝒗v 𝒘w 𝒙x 𝒚y 𝒛z 𝒜A 𝒞C 𝒟D 𝒢G 𝒥J 𝒦K 𝒩N 𝒪O 𝒫P 𝒬Q 𝒮S 𝒯T 𝒰U 𝒱V 𝒲W 𝒳X 𝒴Y \
    𝒵Z 𝒶a 𝒷b 𝒸c 𝒹d 𝒻f 𝒽h 𝒾i 𝒿j 𝓀k 𝓁l 𝓂m 𝓃n 𝓅p 𝓆q 𝓇r 𝓈s 𝓉t 𝓊u 𝓋v 𝓌w 𝓍x \
    𝓎y 𝓏z 𝓐A 𝓑B 𝓒C 𝓓D 𝓔E 𝓕F 𝓖G 𝓗H 𝓘I 𝓙J 𝓚K 𝓛L 𝓜M 𝓝N 𝓞O 𝓟P 𝓠Q 𝓡R 𝓢S 𝓣T \
    𝓤U 𝓥V 𝓦W 𝓧X 𝓨Y 𝓩Z 𝓪a 𝓫b 𝓬c 𝓭d 𝓮e 𝓯f 𝓰g 𝓱h 𝓲i 𝓳j 𝓴k 𝓵l 𝓶m 𝓷n 𝓸o 𝓹p \
    𝓺q 𝓻r 𝓼s 𝓽t 𝓾u 𝓿v 𝔀w 𝔁x 𝔂y 𝔃z 𝔄A 𝔅B 𝔇D 𝔈E 𝔉F 𝔊G 𝔍J 𝔎K 𝔏L 𝔐M 𝔑N 𝔒O \
    𝔓P 𝔔Q 𝔖S 𝔗T 𝔘U 𝔙V 𝔚W 𝔛X 𝔜Y 𝔞a 𝔟b 𝔠c 𝔡d 𝔢e 𝔣f 𝔤g 𝔥h 𝔦i 𝔧j 𝔨k 𝔩l 𝔪m \
    𝔫n 𝔬o 𝔭p 𝔮q 𝔯r 𝔰s 𝔱t 𝔲u 𝔳v 𝔴w 𝔵x 𝔶y 𝔷z 𝔸A 𝔹B 𝔻D 𝔼E 𝔽F 𝔾G 𝕀I 𝕁J 𝕂K \
    𝕃L 𝕄M 𝕆O 𝕊S 𝕋T 𝕌U 𝕍V 𝕎W 𝕏X 𝕐Y 𝕒a 𝕓b 𝕔c 𝕕d 𝕖e 𝕗f 𝕘g 𝕙h 𝕚i 𝕛j 𝕜k 𝕝l \
    𝕞m 𝕟n 𝕠o 𝕡p 𝕢q 𝕣r 𝕤s 𝕥t 𝕦u 𝕧v 𝕨w 𝕩x 𝕪y 𝕫z 𝕬A 𝕭B 𝕮C 𝕯D 𝕰E 𝕱F 𝕲G 𝕳H \
    𝕴I 𝕵J 𝕶K 𝕷L 𝕸M 𝕹N 𝕺O 𝕻P 𝕼Q 𝕽R 𝕾S 𝕿T 𝖀U 𝖁V 𝖂W 𝖃X 𝖄Y 𝖅Z 𝖆a 𝖇b 𝖈c 𝖉d \
    𝖊e 𝖋f 𝖌g 𝖍h 𝖎i 𝖏j 𝖐k 𝖑l 𝖒m 𝖓n 𝖔o 𝖕p 𝖖q 𝖗r 𝖘s 𝖙t 𝖚u 𝖛v 𝖜w 𝖝x 𝖞y 𝖟z \
    𝖠A 𝖡B 𝖢C 𝖣D 𝖤E 𝖥F 𝖦G 𝖧H 𝖨I 𝖩J 𝖪K 𝖫L 𝖬M 𝖭N 𝖮O 𝖯P 𝖰Q 𝖱R 𝖲S 𝖳T 𝖴U 𝖵V \
    𝖶W 𝖷X 𝖸Y 𝖹Z 𝖺a 𝖻b 𝖼c 𝖽d 𝖾e 𝖿f 𝗀g 𝗁h 𝗂i 𝗃j 𝗄k 𝗅l 𝗆m 𝗇n 𝗈o 𝗉p 𝗊q 𝗋r \
    𝗌s 𝗍t 𝗎u 𝗏v 𝗐w 𝗑x 𝗒y 𝗓z 𝗔A 𝗕B 𝗖C 𝗗D 𝗘E 𝗙F 𝗚G 𝗛H 𝗜I 𝗝J 𝗞K 𝗟L 𝗠M 𝗡N \
    𝗢O 𝗣P 𝗤Q 𝗥R 𝗦S 𝗧T 𝗨U 𝗩V 𝗪W 𝗫X 𝗬Y 𝗭Z 𝗮a 𝗯b 𝗰c 𝗱d 𝗲e 𝗳f 𝗴g 𝗵h 𝗶i 𝗷j \
    𝗸k 𝗹l 𝗺m 𝗻n 𝗼o 𝗽p 𝗾q 𝗿r 𝘀s 𝘁t 𝘂u 𝘃v 𝘄w 𝘅x 𝘆y 𝘇z 𝘈A 𝘉B 𝘊C 𝘋D 𝘌E 𝘍F \
    𝘎G 𝘏H 𝘐I 𝘑J 𝘒K 𝘓L 𝘔M 𝘕N 𝘖O 𝘗P 𝘘Q 𝘙R 𝘚S 𝘛T 𝘜U 𝘝V 𝘞W 𝘟X 𝘠Y 𝘡Z 𝘢a 𝘣b \
    𝘤c 𝘥d 𝘦e 𝘧f 𝘨g 𝘩h 𝘪i 𝘫j 𝘬k 𝘭l 𝘮m 𝘯n 𝘰o 𝘱p 𝘲q 𝘳r 𝘴s 𝘵t 𝘶u 𝘷v 𝘸w 𝘹x \
    𝘺y 𝘻z 𝘼A 𝘽B 𝘾C 𝘿D 𝙀E 𝙁F 𝙂G 𝙃H 𝙄I 𝙅J 𝙆K 𝙇L 𝙈M 𝙉N 𝙊O 𝙋P 𝙌Q 𝙍R 𝙎S 𝙏T \
    𝙐U 𝙑V 𝙒W 𝙓X 𝙔Y 𝙕Z 𝙖a 𝙗b 𝙘c 𝙙d 𝙚e 𝙛f 𝙜g 𝙝h 𝙞i 𝙟j 𝙠k 𝙡l 𝙢m 𝙣n 𝙤o 𝙥p \
    𝙦q 𝙧r 𝙨s 𝙩t 𝙪u 𝙫v 𝙬w 𝙭x 𝙮y 𝙯z 𝙰A 𝙱B 𝙲C 𝙳D 𝙴E 𝙵F 𝙶G 𝙷H 𝙸I 𝙹J 𝙺K 𝙻L \
    𝙼M 𝙽N 𝙾O 𝙿P 𝚀Q 𝚁R 𝚂S 𝚃T 𝚄U 𝚅V 𝚆W 𝚇X 𝚈Y 𝚉Z 𝚊a 𝚋b 𝚌c 𝚍d 𝚎e 𝚏f 𝚐g 𝚑h \
    𝚒i 𝚓j 𝚔k 𝚕l 𝚖m 𝚗n 𝚘o 𝚙p 𝚚q 𝚛r 𝚜s 𝚝t 𝚞u 𝚟v 𝚠w 𝚡x 𝚢y 𝚣z 𝚤ı 𝚥ȷ 𝚨Α 𝚩Β \
    𝚪Γ 𝚫Δ 𝚬Ε 𝚭Ζ 𝚮Η 𝚯Θ 𝚰Ι 𝚱Κ 𝚲Λ 𝚳Μ 𝚴Ν 𝚵Ξ 𝚶Ο 𝚷Π 𝚸Ρ 𝚹Θ 𝚺Σ 𝚻Τ 𝚼Υ 𝚽Φ 𝚾Χ 𝚿Ψ \
    𝛀Ω 𝛂α 𝛃β 𝛄γ 𝛅δ 𝛆ε 𝛇ζ 𝛈η 𝛉θ 𝛊ι 𝛋κ 𝛌λ 𝛍μ 𝛎ν 𝛏ξ 𝛐ο 𝛑π 𝛒ρ 𝛓ς 𝛔σ 𝛕τ 𝛖υ \
    𝛗φ 𝛘χ 𝛙ψ 𝛚ω 𝛜ε 𝛝θ 𝛞κ 𝛟φ 𝛠ρ 𝛡π 𝛢Α 𝛣Β 𝛤Γ 𝛥Δ 𝛦Ε 𝛧Ζ 𝛨Η 𝛩Θ 𝛪Ι 𝛫Κ 𝛬Λ 𝛭Μ \
    𝛮Ν 𝛯Ξ 𝛰Ο 𝛱Π 𝛲Ρ 𝛳Θ 𝛴Σ 𝛵Τ 𝛶Υ 𝛷Φ 𝛸Χ 𝛹Ψ 𝛺Ω 𝛼α 𝛽β 𝛾γ 𝛿δ 𝜀ε 𝜁ζ 𝜂η 𝜃θ 𝜄ι \
    𝜅κ 𝜆λ 𝜇μ 𝜈ν 𝜉ξ 𝜊ο 𝜋π 𝜌ρ 𝜍ς 𝜎σ 𝜏τ 𝜐υ 𝜑φ 𝜒χ 𝜓ψ 𝜔ω 𝜖ε 𝜗θ 𝜘κ 𝜙φ 𝜚ρ 𝜛π \
    𝜜Α 𝜝Β 𝜞Γ 𝜟Δ 𝜠Ε 𝜡Ζ 𝜢Η 𝜣Θ 𝜤Ι 𝜥Κ 𝜦Λ 𝜧Μ 𝜨Ν 𝜩Ξ 𝜪Ο 𝜫Π 𝜬Ρ 𝜭Θ 𝜮Σ 𝜯Τ 𝜰Υ 𝜱Φ \
    𝜲Χ 𝜳Ψ 𝜴Ω 𝜶α 𝜷β 𝜸γ 𝜹δ 𝜺ε 𝜻ζ 𝜼η 𝜽θ 𝜾ι 𝜿κ 𝝀λ 𝝁μ 𝝂ν 𝝃ξ 𝝄ο 𝝅π 𝝆ρ 𝝇ς 𝝈σ \
    𝝉τ 𝝊υ 𝝋φ 𝝌χ 𝝍ψ 𝝎ω 𝝐ε 𝝑θ 𝝒κ 𝝓φ 𝝔ρ 𝝕π 𝝖Α 𝝗Β 𝝘Γ 𝝙Δ 𝝚Ε 𝝛Ζ 𝝜Η 𝝝Θ 𝝞Ι 𝝟Κ \
    𝝠Λ 𝝡Μ 𝝢Ν 𝝣Ξ 𝝤Ο 𝝥Π 𝝦Ρ 𝝧Θ 𝝨Σ 𝝩Τ 𝝪Υ 𝝫Φ 𝝬Χ 𝝭Ψ 𝝮Ω 𝝰α 𝝱β 𝝲γ 𝝳δ 𝝴ε 𝝵ζ 𝝶η \
    𝝷θ 𝝸ι 𝝹κ 𝝺λ 𝝻μ 𝝼ν 𝝽ξ 𝝾ο 𝝿π 𝞀ρ 𝞁ς 𝞂σ 𝞃τ 𝞄υ 𝞅φ 𝞆χ 𝞇ψ 𝞈ω 𝞊ε 𝞋θ 𝞌κ 𝞍φ \
    𝞎ρ 𝞏π 𝞐Α 𝞑Β 𝞒Γ 𝞓Δ 𝞔Ε 𝞕Ζ 𝞖Η 𝞗Θ 𝞘Ι 𝞙Κ 𝞚Λ 𝞛Μ 𝞜Ν 𝞝Ξ 𝞞Ο 𝞟Π 𝞠Ρ 𝞡Θ 𝞢Σ 𝞣Τ \
    𝞤Υ 𝞥Φ 𝞦Χ 𝞧Ψ 𝞨Ω 𝞪α 𝞫β 𝞬γ 𝞭δ 𝞮ε 𝞯ζ 𝞰η 𝞱θ 𝞲ι 𝞳κ 𝞴λ 𝞵μ 𝞶ν 𝞷ξ 𝞸ο 𝞹π 𝞺ρ \
    𝞻ς 𝞼σ 𝞽τ 𝞾υ 𝞿φ 𝟀χ 𝟁ψ 𝟂ω 𝟄ε 𝟅θ 𝟆κ 𝟇φ 𝟈ρ 𝟉π 𝟊Ϝ 𝟋ϝ 𝟎0 𝟏1 𝟐2 𝟑3 𝟒4 𝟓5 \
    𝟔6 𝟕7 𝟖8 𝟗9 𝟘0 𝟙1 𝟚2 𝟛3 𝟜4 𝟝5 𝟞6 𝟟7 𝟠8 𝟡9 𝟢0 𝟣1 𝟤2 𝟥3 𝟦4 𝟧5 𝟨6 𝟩7 \
    𝟪8 𝟫9 𝟬0 𝟭1 𝟮2 𝟯3 𝟰4 𝟱5 𝟲6 𝟳7 𝟴8 𝟵9 𝟶0 𝟷1 𝟸2 𝟹3 𝟺4 𝟻5 𝟼6 𝟽7 𝟾8 𝟿9 \
    𞀰а 𞀱б 𞀲в 𞀳г 𞀴д 𞀵е 𞀶ж 𞀷з 𞀸и 𞀹к 𞀺л 𞀻м 𞀼о 𞀽п 𞀾р 𞀿с 𞁀т 𞁁у 𞁂ф 𞁃х 𞁄ц 𞁅ч \
    𞁆ш 𞁇ы 𞁈э 𞁉ю 𞁊ꚉ 𞁋ә 𞁌і 𞁍ј 𞁎ө 𞁏ү 𞁐ӏ 𞁑а 𞁒б 𞁓в 𞁔г 𞁕д 𞁖е 𞁗ж 𞁘з 𞁙и 𞁚к 𞁛л \
    𞁜о 𞁝п 𞁞с 𞁟у 𞁠ф 𞁡х 𞁢ц 𞁣ч 𞁤ш 𞁥ъ 𞁦ы 𞁧ґ 𞁨і 𞁩ѕ 𞁪џ 𞁫ҫ 𞁬ꙑ 𞁭ұ 𞸀ا 𞸁ب 𞸂ج 𞸃د \
    𞸅و 𞸆ز 𞸇ح 𞸈ط 𞸉ي 𞸊ك 𞸋ل 𞸌م 𞸍ن 𞸎س 𞸏ع 𞸐ف 𞸑ص 𞸒ق 𞸓ر 𞸔ش 𞸕ت 𞸖ث 𞸗خ 𞸘ذ 𞸙ض 𞸚ظ \
    𞸛غ 𞸜ٮ 𞸝ں 𞸞ڡ 𞸟ٯ 𞸡ب 𞸢ج 𞸤ه 𞸧ح 𞸩ي 𞸪ك 𞸫ل 𞸬م 𞸭ن 𞸮س 𞸯ع 𞸰ف 𞸱ص 𞸲ق 𞸴ش 𞸵ت 𞸶ث \
    𞸷خ 𞸹ض 𞸻غ 𞹂ج 𞹇ح 𞹉ي 𞹋ل 𞹍ن 𞹎س 𞹏ع 𞹑ص 𞹒ق 𞹔ش 𞹗خ 𞹙ض 𞹛غ 𞹝ں 𞹟ٯ 𞹡ب 𞹢ج 𞹤ه 𞹧ح \
    𞹨ط 𞹩ي 𞹪ك 𞹬م 𞹭ن 𞹮س 𞹯ع 𞹰ف 𞹱ص 𞹲ق 𞹴ش 𞹵ت 𞹶ث 𞹷خ 𞹹ض 𞹺ظ 𞹻غ 𞹼ٮ 𞹾ڡ 𞺀ا 𞺁ب 𞺂ج \
    𞺃د 𞺄ه 𞺅و 𞺆ز 𞺇ح 𞺈ط 𞺉ي 𞺋ل 𞺌م 𞺍ن 𞺎س 𞺏ع 𞺐ف 𞺑ص 𞺒ق 𞺓ر 𞺔ش 𞺕ت 𞺖ث 𞺗خ 𞺘ذ 𞺙ض \
    𞺚ظ 𞺛غ 𞺡ب 𞺢ج 𞺣د 𞺥و 𞺦ز 𞺧ح 𞺨ط 𞺩ي 𞺫ل 𞺬م 𞺭ن 𞺮س 𞺯ع 𞺰ف 𞺱ص 𞺲ق 𞺳ر 𞺴ش 𞺵ت 𞺶ث \
    𞺷خ 𞺸ذ 𞺹ض 𞺺ظ 𞺻غ 🄀0. 🄁0, 🄂1, 🄃2, 🄄3, 🄅4, 🄆5, 🄇6, 🄈7, 🄉8, 🄊9, 🄐(A) 🄑(B) \
    🄒(C) 🄓(D) 🄔(E) 🄕(F) 🄖(G) 🄗(H) 🄘(I) 🄙(J) 🄚(K) 🄛(L) 🄜(M) 🄝(N) 🄞(O) 🄟(P) 🄠(Q) \
    🄡(R) 🄢(S) 🄣(T) 🄤(U) 🄥(V) 🄦(W) 🄧(X) 🄨(Y) 🄩(Z) 🄪〔S〕 🄫C 🄬R 🄭CD 🄮WZ 🄰A 🄱B 🄲C \
    🄳D 🄴E 🄵F 🄶G 🄷H 🄸I 🄹J 🄺K 🄻L 🄼M 🄽N 🄾O 🄿P 🅀Q 🅁R 🅂S 🅃T 🅄U 🅅V 🅆W 🅇X 🅈Y \
    🅉Z 🅊HV 🅋MV 🅌SD 🅍SS 🅎PPV 🅏WC 🅪MC 🅫MD 🅬MR 🆐DJ 🈀ほか 🈁ココ 🈂サ 🈐手 🈑字 🈒双 🈓テ 🈔二 \
    🈕多 🈖解 🈗天 🈘交 🈙映 🈚無 🈛料 🈜前 🈝後 🈞再 🈟新 🈠初 🈡終 🈢生 🈣販 🈤声 🈥吹 🈦演 🈧投 🈨捕 🈩一 🈪三 \
    🈫遊 🈬左 🈭中 🈮右 🈯指 🈰走 🈱打 🈲禁 🈳空 🈴合 🈵満 🈶有 🈷月 🈸申 🈹割 🈺営 🈻配 🉀〔本〕 🉁〔三〕 🉂〔二〕 \
    🉃〔安〕 🉄〔点〕 🉅〔打〕 🉆〔盗〕 🉇〔勝〕 🉈〔敗〕 🉐得 🉑可 🯰0 🯱1 🯲2 🯳3 🯴4 🯵5 🯶6 🯷7 🯸8 🯹9 丽丽 \
    丸丸 乁乁 𠄢𠄢 你你 侮侮 侻侻 倂倂 偺偺 備備 僧僧 像像 㒞㒞 𠘺𠘺 免免 兔兔 兤兤 具具 𠔜𠔜 㒹㒹 內內 再再 \
    𠕋𠕋 冗冗 冤冤 仌仌 冬冬 况况 𩇟𩇟 凵凵 刃刃 㓟㓟 刻刻 剆剆 割割 剷剷 㔕㔕 勇勇 勉勉 勤勤 勺勺 包包 匆匆 北北 \
    卉卉 卑卑 博博 即即 卽卽 卿卿 卿卿 卿卿 𠨬𠨬 灰灰 及及 叟叟 𠭣𠭣 叫叫 叱叱 吆吆 咞咞 吸吸 呈呈 周周 咢咢 哶哶 \
    唐唐 啓啓 啣啣 善善 善善 喙喙 喫喫 喳喳 嗂嗂 圖圖 嘆嘆 圗圗 噑噑 噴噴 切切 壮壮 城城 埴埴 堍堍 型型 堲堲 報報 \
    墬墬 𡓤𡓤 売売 壷壷 夆夆 多多 夢夢 奢奢 𡚨𡚨 𡛪𡛪 姬姬 娛娛 娧娧 姘姘 婦婦 㛮㛮 㛼㛼 嬈嬈 嬾嬾 嬾嬾 𡧈𡧈 \
    寃寃 寘寘 寧寧 寳寳 𡬘𡬘 寿寿 将将 当当 尢尢 㞁㞁 屠屠 屮屮 峀峀 岍岍 𡷤𡷤 嵃嵃 𡷦𡷦 嵮嵮 嵫嵫 嵼嵼 巡巡 巢巢 \
    㠯㠯 巽巽 帨帨 帽帽 幩幩 㡢㡢 𢆃𢆃 㡼㡼 庰庰 庳庳 庶庶 廊廊 𪎒𪎒 廾廾 𢌱𢌱 𢌱𢌱 舁舁 弢弢 弢弢 㣇㣇 𣊸𣊸 \
    𦇚𦇚 形形 彫彫 㣣㣣 徚徚 忍忍 志志 忹忹 悁悁 㤺㤺 㤜㤜 悔悔 𢛔𢛔 惇惇 慈慈 慌慌 慎慎 慌慌 慺慺 憎憎 憲憲 憤憤 \
    憯憯 懞懞 懲懲 懶懶 成成 戛戛 扝扝 抱抱 拔拔 捐捐 𢬌𢬌 挽挽 拼拼 捨捨 掃掃 揤揤 𢯱𢯱 搢搢 揅揅 掩掩 㨮㨮 摩摩 \
    摾摾 撝撝 摷摷 㩬㩬 敏敏 敬敬 𣀊𣀊 旣旣 書書 晉晉 㬙㬙 暑暑 㬈㬈 㫤㫤 冒冒 冕冕 最最 暜暜 肭肭 䏙䏙 朗朗 望望 \
    朡朡 杞杞 杓杓 𣏃𣏃 㭉㭉 柺柺 枅枅 桒桒 梅梅 𣑭𣑭 梎梎 栟栟 椔椔 㮝㮝 楂楂 榣榣 槪槪 檨檨 𣚣𣚣 櫛櫛 㰘㰘 次次 \
    𣢧𣢧 歔歔 㱎㱎 歲歲 殟殟 殺殺 殻殻 𣪍𣪍 𡴋𡴋 𣫺𣫺 汎汎 𣲼𣲼 沿沿 泍泍 汧汧 洖洖 派派 海海 流流 浩浩 浸浸 \
    涅涅 𣴞𣴞 洴洴 港港 湮湮 㴳㴳 滋滋 滇滇 𣻑𣻑 淹淹 潮潮 𣽞𣽞 𣾎𣾎 濆濆 瀹瀹 瀞瀞 瀛瀛 㶖㶖 灊灊 災災 灷灷 \
    炭炭 𠔥𠔥 煅煅 𤉣𤉣 熜熜 𤎫𤎫 爨爨 爵爵 牐牐 𤘈𤘈 犀犀 犕犕 𤜵𤜵 𤠔𤠔 獺獺 王王 㺬㺬 玥玥 㺸㺸 㺸㺸 瑇瑇 \
    瑜瑜 瑱瑱 璅璅 瓊瓊 㼛㼛 甤甤 𤰶𤰶 甾甾 𤲒𤲒 異異 𢆟𢆟 瘐瘐 𤾡𤾡 𤾸𤾸 𥁄𥁄 㿼㿼 䀈䀈 直直 𥃳𥃳 𥃲𥃲 \
    𥄙𥄙 𥄳𥄳 眞眞 真真 真真 睊睊 䀹䀹 瞋瞋 䁆䁆 䂖䂖 𥐝𥐝 硎硎 碌碌 磌磌 䃣䃣 𥘦𥘦 祖祖 𥚚𥚚 𥛅𥛅 福福 秫秫 \
    䄯䄯 穀穀 穊穊 穏穏 𥥼𥥼 𥪧𥪧 𥪧𥪧 竮竮 䈂䈂 𥮫𥮫 篆篆 築築 䈧䈧 𥲀𥲀 糒糒 䊠䊠 糨糨 糣糣 紀紀 𥾆𥾆 絣絣 \
    䌁䌁 緇緇 縂縂 繅繅 䌴䌴 𦈨𦈨 𦉇𦉇 䍙䍙 𦋙𦋙 罺罺 𦌾𦌾 羕羕 翺翺 者者 𦓚𦓚 𦔣𦔣 聠聠 𦖨𦖨 聰聰 𣍟𣍟 \
    䏕䏕 育育 脃脃 䐋䐋 脾脾 媵媵 𦞧𦞧 𦞵𦞵 𣎓𣎓 𣎜𣎜 舁舁 舄舄 辞辞 䑫䑫 芑芑 芋芋 芝芝 劳劳 花花 芳芳 芽芽 \
    苦苦 𦬼𦬼 若若 茝茝 荣荣 莭莭 茣茣 莽莽 菧菧 著著 荓荓 菊菊 菌菌 菜菜 𦰶𦰶 𦵫𦵫 𦳕𦳕 䔫䔫 蓱蓱 蓳蓳 蔖蔖 \
    𧏊𧏊 蕤蕤 𦼬𦼬 䕝䕝 䕡䕡 𦾱𦾱 𧃒𧃒 䕫䕫 虐虐 虜虜 虧虧 虩虩 蚩蚩 蚈蚈 蜎蜎 蛢蛢 蝹蝹 蜨蜨 蝫蝫 螆螆 䗗䗗 \
    蟡蟡 蠁蠁 䗹䗹 衠衠 衣衣 𧙧𧙧 裗裗 裞裞 䘵䘵 裺裺 㒻㒻 𧢮𧢮 𧥦𧥦 䚾䚾 䛇䛇 誠誠 諭諭 變變 豕豕 𧲨𧲨 貫貫 \
    賁賁 贛贛 起起 𧼯𧼯 𠠄𠠄 跋跋 趼趼 跰跰 𠣞𠣞 軔軔 輸輸 𨗒𨗒 𨗭𨗭 邔邔 郱郱 鄑鄑 𨜮𨜮 鄛鄛 鈸鈸 鋗鋗 鋘鋘 \
    鉼鉼 鏹鏹 鐕鐕 𨯺𨯺 開開 䦕䦕 閷閷 𨵷𨵷 䧦䧦 雃雃 嶲嶲 霣霣 𩅅𩅅 𩈚𩈚 䩮䩮 䩶䩶 韠韠 𩐊𩐊 䪲䪲 𩒖𩒖 頋頋 \
    頋頋 頩頩 𩖶𩖶 飢飢 䬳䬳 餩餩 馧馧 駂駂 駾駾 䯎䯎 𩬰𩬰 鬒鬒 鱀鱀 鳽鳽 䳎䳎 䳭䳭 鵧鵧 𪃎𪃎 䳸䳸 𪄅𪄅 𪈎𪈎 \
    𪊑𪊑 麻麻 䵖䵖 黹黹 黾黾 鼅鼅 鼏鼏 鼖鼖 鼻鼻 𪘀𪘀";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste::banco;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;

    /// AniList de mentira: responde pelo conteúdo da consulta e guarda cada corpo recebido.
    fn servidor(
        responder: impl Fn(&str) -> (u16, String) + Send + 'static,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        let pedidos = Arc::new(Mutex::new(Vec::new()));
        let guardados = Arc::clone(&pedidos);
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut tamanho = 0;
                let mut autorizado = false;
                loop {
                    let mut linha = String::new();
                    r.read_line(&mut linha).unwrap();
                    let l = linha.to_ascii_lowercase();
                    if let Some(v) = l.strip_prefix("content-length:") {
                        tamanho = v.trim().parse().unwrap();
                    }
                    autorizado |= l.starts_with("authorization: bearer ");
                    if linha.trim().is_empty() {
                        break;
                    }
                }
                let mut corpo = vec![0; tamanho];
                r.read_exact(&mut corpo).unwrap();
                let corpo = String::from_utf8(corpo).unwrap();
                let (status, resposta) = responder(&corpo);
                guardados
                    .lock()
                    .unwrap()
                    .push(format!("{}{corpo}", if autorizado { "T " } else { "" }));
                let _ = write!(
                    s,
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{resposta}",
                    resposta.len()
                );
            }
        });
        (api, pedidos)
    }

    fn cofre() -> Cofre {
        let d = std::env::temp_dir().join(format!("koma-anilist-{}", std::process::id()));
        Cofre::abrir(&d).unwrap()
    }

    /// Banco com o token cifrado, uma obra e capítulos lidos 3 e 7.5 (o maior vale 7).
    fn preparar(cofre: &Cofre, metadados: &str) -> Mutex<Connection> {
        let mut c = banco();
        guardar_token(&mut c, cofre, "token-de-teste-com-vinte", json!("ana")).unwrap();
        c.execute_batch(&format!(
            "INSERT INTO users (id, name, email, password_hash, role, created_at, updated_at) VALUES (1, 'a', 'a@a', 'x', 4, 'x', 'x');
             INSERT INTO works (id, user_id, source, source_id, title, metadata_json, created_at, updated_at)
               VALUES (5, 1, 's', 'w', 't', '{}', 'x', 'x');",
            metadados.replace('\'', "''")
        ))
        .unwrap();
        for (k, n, lido) in [
            ("a", "3", 1),
            ("b", "7.5", 1),
            ("c", "40", 0),
            ("d", "abc", 1),
        ] {
            c.execute(
                "INSERT INTO work_chapters (work_id, chapter_key, source_id, title, number, language, position, page_count, read_done, created_at, updated_at)
                 VALUES (5, ?, 's', 't', ?, 'en', 0, 1, ?, 'x', 'x')",
                rusqlite::params![k, n, lido],
            )
            .unwrap();
        }
        Mutex::new(c)
    }

    fn kv_texto(b: &Mutex<Connection>, chave: &str) -> Option<String> {
        kv::ler_direto(&travar(b), chave).unwrap()
    }

    const BUSCA: &str = r#"{"data":{"Page":{"media":[
        {"id":11,"title":{"romaji":"Outra Coisa","english":null,"native":null},"synonyms":null},
        {"id":22,"title":{"romaji":"Ore dake Level Up na Ken","english":"Solo Leveling","native":"俺だけレベルアップな件"},"synonyms":["Na Honjaman Level Up"]}]}}}"#;

    #[test]
    fn acha_pelo_titulo_e_envia_o_maior_capitulo() {
        let cofre = cofre();
        let b = preparar(&cofre, r#"{"title":"Solo Leveling!","aliases":[]}"#);
        let (api, pedidos) = servidor(|q| {
            if q.contains("Page(") {
                (200, BUSCA.into())
            } else if q.contains("Media(id") {
                (
                    200,
                    r#"{"data":{"Media":{"mediaListEntry":{"progress":2,"status":"CURRENT"}}}}"#
                        .into(),
                )
            } else {
                (200, r#"{"data":{"SaveMediaListEntry":{"id":1}}}"#.into())
            }
        });
        assert_eq!(
            sincronizar_obra(&b, &cofre, &api, 5),
            Ok(Resultado::Atualizado)
        );
        assert_eq!(kv_texto(&b, MAPA).as_deref(), Some(r#"{"5":22}"#));
        let p = pedidos.lock().unwrap();
        assert_eq!(p.len(), 3);
        assert!(
            p[0].starts_with('{') && p[0].contains(r#""variables":{"search":"Solo Leveling!"}"#)
        );
        assert!(p[1].starts_with("T ") && p[1].contains(r#""variables":{"id":22}"#));
        assert!(
            p[2].contains("SaveMediaListEntry")
                && p[2].contains(r#""variables":{"id":22,"progress":7}"#)
        );
    }

    #[test]
    fn nao_achou_grava_null_e_nao_tenta_de_novo() {
        let cofre = cofre();
        let b = preparar(
            &cofre,
            r#"{"title":"Nada Parecido","aliases":[{"language":"en","title":"Também Não"}]}"#,
        );
        let (api, pedidos) = servidor(|_| (200, BUSCA.into()));
        assert_eq!(
            sincronizar_obra(&b, &cofre, &api, 5),
            Ok(Resultado::NaoAchou)
        );
        assert_eq!(pedidos.lock().unwrap().len(), 2);
        assert_eq!(kv_texto(&b, MAPA).as_deref(), Some(r#"{"5":null}"#));
        assert_eq!(
            sincronizar_obra(&b, &cofre, &api, 5),
            Ok(Resultado::NaoAchou)
        );
        assert_eq!(pedidos.lock().unwrap().len(), 2);
    }

    #[test]
    fn ja_mapeado_e_ja_em_dia_nao_busca_nem_grava() {
        let cofre = cofre();
        let b = preparar(&cofre, "{}");
        kv::gravar(&travar(&b), MAPA, r#"{"x":1,"10":3,"5":44}"#, Some(0)).unwrap();
        let (api, pedidos) = servidor(|_| {
            (
                200,
                r#"{"data":{"Media":{"mediaListEntry":{"progress":9,"status":"CURRENT"}}}}"#.into(),
            )
        });
        assert_eq!(sincronizar_obra(&b, &cofre, &api, 5), Ok(Resultado::EmDia));
        let p = pedidos.lock().unwrap();
        assert_eq!(p.len(), 1, "não baixa o progresso de 9 para 7");
        assert!(p[0].contains(r#"{"id":44}"#));
    }

    #[test]
    fn concluido_tambem_esta_em_dia_e_vinculo_dispensa_busca() {
        let cofre = cofre();
        let b = preparar(&cofre, r#"{"title":"x","trackers":{"al":"123"}}"#);
        kv::gravar(&travar(&b), MAPA, r#"{"x":1,"10":3}"#, Some(0)).unwrap();
        let (api, pedidos) = servidor(|_| {
            (
                200,
                r#"{"data":{"Media":{"mediaListEntry":{"progress":1,"status":"COMPLETED"}}}}"#
                    .into(),
            )
        });
        assert_eq!(sincronizar_obra(&b, &cofre, &api, 5), Ok(Resultado::EmDia));
        assert_eq!(pedidos.lock().unwrap().len(), 1);
        // Chaves numéricas em ordem, como num objeto do JavaScript.
        assert_eq!(
            kv_texto(&b, MAPA).as_deref(),
            Some(r#"{"5":123,"10":3,"x":1}"#)
        );
    }

    #[test]
    fn token_recusado_desconecta() {
        let cofre = cofre();
        let b = preparar(&cofre, "{}");
        salvar_cliente(&mut travar(&b), "777").unwrap();
        kv::gravar(&travar(&b), MAPA, r#"{"5":44}"#, Some(0)).unwrap();
        let (api, _) = servidor(|_| {
            (
                401,
                r#"{"errors":[{"message":"Invalid token","status":401}],"data":null}"#.into(),
            )
        });
        assert_eq!(
            sincronizar_obra(&b, &cofre, &api, 5),
            Ok(Resultado::Desconectado)
        );
        assert_eq!(
            kv_texto(&b, CHAVE).as_deref(),
            Some(r#"{"clientId":"777"}"#)
        );
        // Já desconectado: nem chega à rede.
        assert_eq!(
            sincronizar_obra(&b, &cofre, "http://127.0.0.1:1", 5),
            Ok(Resultado::Desconectado)
        );
        // Erro 401 só no corpo do GraphQL também conta.
        let b = preparar(&cofre, "{}");
        kv::gravar(&travar(&b), MAPA, r#"{"5":44}"#, Some(0)).unwrap();
        let (api, _) = servidor(|_| (200, r#"{"errors":[{"status":401}]}"#.into()));
        assert_eq!(
            sincronizar_obra(&b, &cofre, &api, 5),
            Ok(Resultado::Desconectado)
        );
        assert_eq!(kv_texto(&b, CHAVE).as_deref(), Some("{}"));
    }

    #[test]
    fn outros_erros_voltam_sem_desconectar() {
        let cofre = cofre();
        let b = preparar(&cofre, "{}");
        kv::gravar(&travar(&b), MAPA, r#"{"5":44}"#, Some(0)).unwrap();
        let (api, _) = servidor(|_| (500, "oops".into()));
        assert_eq!(
            sincronizar_obra(&b, &cofre, &api, 5),
            Err(Erro::Outro("AniList 500".into()))
        );
        assert!(estado(&travar(&b)).unwrap()["connected"] == true);
    }

    #[test]
    fn sem_capitulo_lido_nao_vai_a_rede() {
        let cofre = cofre();
        let b = preparar(&cofre, "{}");
        travar(&b)
            .execute("UPDATE work_chapters SET read_done=0", [])
            .unwrap();
        assert_eq!(
            sincronizar_obra(&b, &cofre, "http://127.0.0.1:1", 5),
            Ok(Resultado::Nada)
        );
        assert_eq!(kv_texto(&b, MAPA), None);
    }

    #[test]
    fn tudo_conta_e_para_ao_desconectar() {
        let cofre = cofre();
        let b = preparar(&cofre, r#"{"title":"Solo Leveling"}"#);
        let (api, _) = servidor(|q| {
            if q.contains("Page(") {
                (200, BUSCA.into())
            } else {
                (
                    200,
                    r#"{"data":{"Media":{"mediaListEntry":null},"SaveMediaListEntry":{"id":1}}}"#
                        .into(),
                )
            }
        });
        assert_eq!(
            sincronizar_tudo(&b, &cofre, &api, 1).to_string(),
            r#"{"updated":1,"notFound":0}"#
        );
    }

    #[test]
    fn estado_cliente_e_desconectar() {
        let cofre = cofre();
        let mut c = banco();
        assert_eq!(
            estado(&c).unwrap().to_string(),
            r#"{"connected":false,"viewer":null,"clientId":"","authorizeUrl":null}"#
        );
        assert_eq!(
            salvar_cliente(&mut c, "12a"),
            Err("O ID do cliente do AniList é um número.".into())
        );
        assert!(salvar_cliente(&mut c, "12345678901").is_err());
        salvar_cliente(&mut c, "123").unwrap();
        guardar_token(&mut c, &cofre, "x", json!("Ana")).unwrap();
        assert_eq!(
            estado(&c).unwrap().to_string(),
            r#"{"connected":true,"viewer":"Ana","clientId":"123","authorizeUrl":"https://anilist.co/api/v2/oauth/authorize?client_id=123&response_type=token"}"#
        );
        desconectar(&mut c).unwrap();
        assert_eq!(
            kv::ler_direto(&c, CHAVE).unwrap().as_deref(),
            Some(r#"{"clientId":"123"}"#)
        );
        let vence: Option<i64> = c
            .query_row(
                "SELECT expires_at FROM kv_store WHERE key=?",
                [CHAVE],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(vence, None);
        assert_eq!(codificar("a b/ç"), "a%20b%2F%C3%A7");
    }

    #[test]
    fn token_conferido_e_viewer_pela_rede() {
        assert_eq!(
            conferir_token("  abcdefghij_klmnop.qr-s \n").unwrap(),
            "abcdefghij_klmnop.qr-s"
        );
        let msg = "Cole o token que o AniList mostrou depois de autorizar.";
        assert_eq!(conferir_token("curto").unwrap_err(), msg);
        assert_eq!(conferir_token("abcdefghij klmnopqrstu").unwrap_err(), msg);
        assert_eq!(conferir_token(&"a".repeat(4001)).unwrap_err(), msg);
        let (api, _) = servidor(|_| (200, r#"{"data":{"Viewer":{"name":"Ana"}}}"#.into()));
        assert_eq!(quem_e(&api, "t"), Ok(json!("Ana")));
        let (api, _) = servidor(|_| {
            (
                400,
                r#"{"errors":[{"message":"Invalid token"}],"data":null}"#.into(),
            )
        });
        assert_eq!(
            quem_e(&api, "t"),
            Err("O AniList não aceitou esse token.".into())
        );
    }

    #[test]
    fn normaliza_como_o_koma_atual() {
        // Saídas conferidas com `normalizeTitle` no Node 24.
        for (entrada, esperado) in [
            ("Solo Leveling!", "solo leveling"),
            (
                "  The  Beginning   After the End ",
                "the beginning after the end",
            ),
            ("Café—Crème: ÉDITION", "cafe creme edition"),
            ("Pokémon", "pokemon"),
            ("Ｓｏｌｏ　Ｌｅｖｅｌｉｎｇ２", "solo leveling2"),
            ("ﬁnal ﬂight", "final flight"),
            ("Tiếng Việt Đẹp", "tieng viet đep"),
            ("İstanbul ΣΟΦΟΣ", "istanbul σοφος"),
            ("ガンダム がんばれ", "カンタム かんはれ"),
            // Hangul sai em jamo, como no NFKD do Node.
            (
                "나 혼자만 레벨업",
                "\u{1102}\u{1161} \u{1112}\u{1169}\u{11ab}\u{110c}\u{1161}\u{1106}\u{1161}\u{11ab} \u{1105}\u{1166}\u{1107}\u{1166}\u{11af}\u{110b}\u{1165}\u{11b8}",
            ),
            ("俺だけレベルアップな件", "俺たけレヘルアッフな件"),
            ("Ⓐⓑ ①②", "ab 12"),
            ("e\u{301}t\u{e9}", "ete"),
            ("½ x²", "1 2 x2"),
            ("Ø ß æ ł", "ø ß æ ł"),
            ("🅰 test", "test"),
            ("___", ""),
            ("ǅemal ǈ", "dzemal lj"),
            ("Ⅻ chapter ⅻ", "xii chapter xii"),
            ("ＡＢＣ－１２３", "abc 123"),
            ("ﾊﾟﾝ", "ハン"),
            (
                "Kimetsu no Yaiba: Mugen Ressha-hen",
                "kimetsu no yaiba mugen ressha hen",
            ),
            (
                "Re:Zero kara Hajimeru Isekai Seikatsu",
                "re zero kara hajimeru isekai seikatsu",
            ),
            ("2.5 Jigen no Ririsa", "2 5 jigen no ririsa"),
            ("Hölle & Teufel", "holle teufel"),
            ("Ἀθῆναι", "αθηναι"),
            ("Йо-йо", "ио ио"),
            ("שָׁלוֹם", "שלום"),
            ("नमस्ते", "नमसत"),
            ("ไทย", "ไทย"),
        ] {
            assert_eq!(normalizar(entrada), esperado, "{entrada}");
        }
    }

    #[test]
    fn titulos_de_busca_como_o_koma_atual() {
        let meta = json!({
            "title": " Solo Leveling ",
            "originalTitle": "나 혼자만 레벨업",
            "aliases": [
                {"language": "ko", "title": "Na Honjaman"},
                {"language": "und", "title": "Only I Level Up"},
                {"language": "ja-ro", "title": "Ore dake Level Up na Ken"},
                {"language": "en", "title": "solo leveling!!"},
                {"language": "en", "title": "Solo-Leveling"},
            ],
            "description": "Read manhwa online Solo Max-Level Newbie, I Alone Level Up , Na Honjaman Level Up at  KOMA website. Mais texto."
        });
        // Conferido com `searchTitles` no Node 24.
        assert_eq!(
            titulos_de_busca(&meta),
            [
                "Solo-Leveling",
                "Ore dake Level Up na Ken",
                "Only I Level Up",
                "Solo Max-Level Newbie",
                "I Alone Level Up",
                "Na Honjaman Level Up"
            ]
        );
        for (frase, nomes) in [
            ("read MANGA online for free A, B at site", &[][..]),
            (
                "read MANGA online for free Abc, Bcd at site",
                &["Abc", "Bcd"],
            ),
            ("read manga online X at website", &[]),
            ("bread manga online Xyz, Abc at website", &[]),
            ("x Read comics online Abc ,Def, Ghi on the best sites.", &[]),
            (
                "x Read comics online Abc ,Def, Ghi on the best site.",
                &["Abc ,Def", "Ghi"],
            ),
            ("Read manga online for free at site", &["for free"]),
            (
                "Read webtoon online  Um, Dois,  Três  on Meu Site Favorito website",
                &["Um", "Dois", "Três"],
            ),
            ("read manhua online Aa, Bb\nCc at website", &[]),
            ("Read manga online Aa, Bb at website at site", &["Aa", "Bb"]),
            (
                "read  manga  online  for  free  Xx, Yy  on  website",
                &["Xx", "Yy"],
            ),
        ] {
            assert_eq!(titulos_seo(frase), nomes, "{frase}");
        }
    }
}
