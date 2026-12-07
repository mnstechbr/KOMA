//! Chaves da DeepL e do OpenRouter, cifradas no banco. A chave nunca volta para a tela: as rotas
//! só dizem se há chave e se o serviço a aceita.

use std::time::Duration;

use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};

use crate::configuracoes::numero_js;
use crate::kv;
use crate::segredos::Cofre;

pub const DEEPL_API: &str = "https://api-free.deepl.com/v2";
pub const OPENROUTER_API: &str = "https://openrouter.ai/api/v1";

const DEEPL: &str = "koma:deepl:api_key";
const OPENROUTER: &str = "manga:openrouter:api_key";
const OPENROUTER_MODELO_ANTIGO: &str = "manga:openrouter:model";

/// `String.prototype.trim`: o espaço do JS inclui U+FEFF e não inclui U+0085.
pub fn trim_js(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

fn agente() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .into()
}

/// `Number(x) || 0` para os campos do consumo.
fn numero(v: Option<&Value>) -> Value {
    let n = match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::String(s)) => {
            let t = trim_js(s);
            if t.is_empty() {
                0.0
            } else {
                t.parse().unwrap_or(0.0)
            }
        }
        _ => 0.0,
    };
    numero_js(if n.is_finite() { n } else { 0.0 })
}

/// `deeplUsage`: `{used, limit}`, ou `None` quando a chave não é aceita (ou o DeepL não responde).
pub fn uso_deepl(base: &str, chave: &str) -> Option<Value> {
    if chave.is_empty() {
        return None;
    }
    let mut r = agente()
        .get(format!("{base}/usage"))
        .header("Authorization", format!("DeepL-Auth-Key {chave}"))
        .call()
        .ok()?;
    let dados: Value = r.body_mut().read_json().ok()?;
    if dados.is_null() {
        return None;
    }
    Some(json!({
        "used": numero(dados.get("character_count")),
        "limit": numero(dados.get("character_limit")),
    }))
}

/// `validateApiKey` do OpenRouter: a chave vale quando `GET /key` responde 2xx.
pub fn openrouter_valida(base: &str, chave: &str) -> bool {
    agente()
        .get(format!("{base}/key"))
        .header("Authorization", format!("Bearer {chave}"))
        .call()
        .is_ok()
}

fn gravar_cifrada(
    c: &mut Connection,
    chave_kv: &str,
    valor: &str,
    cofre: &Cofre,
) -> rusqlite::Result<()> {
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    kv::gravar(&t, chave_kv, &cofre.cifrar(valor), Some(0))?;
    t.commit()
}

/// `deeplKey`: a chave decifrada e aparada; vazio quando falta ou não decifra.
pub fn chave_deepl(c: &Connection, cofre: &Cofre) -> rusqlite::Result<String> {
    Ok(kv::ler_direto(c, DEEPL)?
        .and_then(|v| cofre.decifrar(&v))
        .map(|v| trim_js(&v).to_string())
        .unwrap_or_default())
}

pub fn salvar_deepl(c: &mut Connection, cofre: &Cofre, chave: &str) -> rusqlite::Result<()> {
    gravar_cifrada(c, DEEPL, chave, cofre)
}

pub fn apagar_deepl(c: &mut Connection) -> rusqlite::Result<()> {
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    kv::apagar(&t, DEEPL)?;
    t.commit()
}

/// `getApiKey` do OpenRouter, aparada. Uma chave antiga gravada sem cifra é regravada cifrada.
pub fn chave_openrouter(c: &mut Connection, cofre: &Cofre) -> rusqlite::Result<String> {
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let Some(bruto) = kv::ler_direto(&t, OPENROUTER)?.filter(|v| !v.is_empty()) else {
        return Ok(String::new());
    };
    let chave = match cofre.decifrar(&bruto).filter(|v| !v.is_empty()) {
        Some(v) => v,
        None => {
            kv::gravar(&t, OPENROUTER, &cofre.cifrar(&bruto), Some(0))?;
            t.commit()?;
            bruto
        }
    };
    Ok(trim_js(&chave).to_string())
}

pub fn salvar_openrouter(c: &mut Connection, cofre: &Cofre, chave: &str) -> rusqlite::Result<()> {
    gravar_cifrada(c, OPENROUTER, chave, cofre)
}

/// Apaga a chave e o modelo antigo que o KOMA guardava junto.
pub fn apagar_openrouter(c: &mut Connection) -> rusqlite::Result<()> {
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    kv::apagar(&t, OPENROUTER)?;
    kv::apagar(&t, OPENROUTER_MODELO_ANTIGO)?;
    t.commit()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste::banco;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// Servidor falso de um pedido só: devolve o status e o corpo dados e entrega o pedido lido.
    fn servidor(status: u16, corpo: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut leitor = BufReader::new(s.try_clone().unwrap());
            let mut pedido = String::new();
            loop {
                let mut linha = String::new();
                if leitor.read_line(&mut linha).unwrap_or(0) == 0 || linha == "\r\n" {
                    break;
                }
                pedido.push_str(&linha);
            }
            let mut s = s;
            let _ = write!(
                s,
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{corpo}",
                corpo.len()
            );
            pedido
        });
        (base, h)
    }

    #[test]
    fn uso_do_deepl_como_number_ou_zero() {
        let (base, h) = servidor(
            200,
            r#"{"character_count":"12","character_limit":500000.0}"#,
        );
        assert_eq!(
            uso_deepl(&base, "abc:fx").unwrap().to_string(),
            r#"{"used":12,"limit":500000}"#
        );
        let pedido = h.join().unwrap().to_lowercase();
        assert!(pedido.starts_with("get /usage "));
        assert!(pedido.contains("authorization: deepl-auth-key abc:fx"));
        let (base, h) = servidor(403, "{}");
        assert_eq!(uso_deepl(&base, "abc:fx"), None);
        h.join().unwrap();
        let (base, h) = servidor(200, "null");
        assert_eq!(uso_deepl(&base, "abc:fx"), None);
        h.join().unwrap();
        let (base, h) = servidor(200, "[]");
        assert_eq!(
            uso_deepl(&base, "abc:fx").unwrap().to_string(),
            r#"{"used":0,"limit":0}"#
        );
        h.join().unwrap();
        assert_eq!(uso_deepl("http://127.0.0.1:9", ""), None);
    }

    #[test]
    fn validacao_do_openrouter() {
        let (base, h) = servidor(200, "{}");
        assert!(openrouter_valida(&base, "k"));
        let pedido = h.join().unwrap().to_lowercase();
        assert!(pedido.starts_with("get /key "));
        assert!(pedido.contains("authorization: bearer k"));
        let (base, h) = servidor(401, "{}");
        assert!(!openrouter_valida(&base, "k"));
        h.join().unwrap();
    }

    fn pasta() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("koma-chaves-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn chaves_cifradas_no_banco() {
        let d = pasta();
        let cofre = Cofre::abrir(&d).unwrap();
        let mut c = banco();
        assert_eq!(chave_deepl(&c, &cofre).unwrap(), "");
        salvar_deepl(&mut c, &cofre, "abc:fx").unwrap();
        let (bruto, vence): (String, Option<i64>) = c
            .query_row(
                "SELECT value, expires_at FROM kv_store WHERE key = ?",
                [DEEPL],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(bruto.starts_with("v1:") && !bruto.contains("abc"));
        assert_eq!(vence, None);
        assert_eq!(chave_deepl(&c, &cofre).unwrap(), "abc:fx");
        kv::gravar(&c, DEEPL, "texto puro", Some(0)).unwrap();
        assert_eq!(chave_deepl(&c, &cofre).unwrap(), "");
        apagar_deepl(&mut c).unwrap();
        assert_eq!(kv::ler_direto(&c, DEEPL).unwrap(), None);

        // OpenRouter: chave antiga sem cifra é regravada cifrada e devolvida aparada.
        kv::gravar(&c, OPENROUTER, " antiga ", Some(0)).unwrap();
        kv::gravar(&c, OPENROUTER_MODELO_ANTIGO, "m", Some(0)).unwrap();
        assert_eq!(chave_openrouter(&mut c, &cofre).unwrap(), "antiga");
        let bruto = kv::ler_direto(&c, OPENROUTER).unwrap().unwrap();
        assert_eq!(cofre.decifrar(&bruto).as_deref(), Some(" antiga "));
        assert_eq!(chave_openrouter(&mut c, &cofre).unwrap(), "antiga");
        apagar_openrouter(&mut c).unwrap();
        assert_eq!(kv::ler_direto(&c, OPENROUTER_MODELO_ANTIGO).unwrap(), None);
        assert_eq!(chave_openrouter(&mut c, &cofre).unwrap(), "");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn trim_como_o_js() {
        assert_eq!(trim_js("\u{feff} a \u{a0}\n"), "a");
        assert_eq!(trim_js("\u{85}a"), "\u{85}a");
    }
}
