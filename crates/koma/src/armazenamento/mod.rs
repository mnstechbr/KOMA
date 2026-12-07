//! Onde ficam os capítulos prontos (`lib/backend/storage`): no computador ("local"), numa
//! nuvem pelo rclone ou num dispositivo externo, um `.cbz` por capítulo na pasta escolhida.

pub mod cbz;
pub mod disco;
pub mod nuvem;
pub mod rclone;

use rusqlite::Connection;
use serde_json::{Value, json};

use crate::revisao::fatiar;
use crate::traducao::json_js::{stringify, tamanho, texto, trim};

const CHAVE: &str = "koma:storage:v1";

/// `StorageSettings`.
#[derive(Clone, Debug, PartialEq)]
pub struct Ajustes {
    pub provedor: String,
    pub remoto: String,
    pub pasta: String,
    pub modo: String,
    pub cache_gb: f64,
    pub disco_id: String,
    pub disco_nome: String,
    pub disco_caminho: String,
    pub manter: i64,
}

impl Default for Ajustes {
    /// `DEFAULT_STORAGE`.
    fn default() -> Self {
        Ajustes {
            provedor: "local".into(),
            remoto: String::new(),
            pasta: "KOMA".into(),
            modo: "mirror".into(),
            cache_gb: 2.0,
            disco_id: String::new(),
            disco_nome: String::new(),
            disco_caminho: String::new(),
            manter: 3,
        }
    }
}

impl Ajustes {
    /// O objeto como a versão anterior do KOMA grava e devolve (mesma ordem de chaves).
    pub fn json(&self) -> Value {
        json!({
            "provider": self.provedor,
            "remote": self.remoto,
            "folder": self.pasta,
            "mode": self.modo,
            "cacheGb": crate::configuracoes::numero_js(self.cache_gb),
            "diskId": self.disco_id,
            "diskLabel": self.disco_nome,
            "diskPath": self.disco_caminho,
            "keepChapters": self.manter,
        })
    }
}

/// `Number(valor)` para o que vem de `JSON.parse`.
fn numero(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::String(s) => crate::biblioteca::numero_js(s),
        Value::Array(_) => crate::biblioteca::numero_js(&texto(Some(v))),
        _ => f64::NAN,
    }
}

/// `remote` do rclone: `/^[A-Za-z0-9_][A-Za-z0-9_. -]{0,62}:$/`.
fn remoto_valido(r: &str) -> bool {
    let b = r.as_bytes();
    (2..=64).contains(&b.len())
        && b[b.len() - 1] == b':'
        && (b[0].is_ascii_alphanumeric() || b[0] == b'_')
        && b[1..b.len() - 1]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || b"_. -".contains(c))
}

/// `path.isAbsolute` do sistema em uso.
pub fn absoluto(c: &str) -> bool {
    if cfg!(windows) {
        let b = c.as_bytes();
        c.starts_with(['/', '\\'])
            || (b.len() > 2 && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\'))
    } else {
        c.starts_with('/')
    }
}

/// `parseStorageSettings(value)`: o erro é a mensagem para a pessoa.
pub fn validar(valor: &Value) -> Result<Ajustes, &'static str> {
    let Value::Object(item) = valor else {
        return Err("Configuração de armazenamento inválida.");
    };
    let provedor = match item.get("provider").and_then(Value::as_str) {
        Some(p @ ("local" | "gdrive" | "onedrive" | "rclone" | "disk")) => p.to_string(),
        _ => return Err("Escolha um provedor de armazenamento da lista."),
    };
    let texto_de = |k: &str| item.get(k).and_then(Value::as_str);
    let remoto = trim(texto_de("remote").unwrap_or("")).to_string();
    if provedor == "rclone" && !remoto_valido(&remoto) {
        return Err(
            "Informe o nome de um remoto do rclone terminado em dois-pontos, por exemplo mega:",
        );
    }
    let pasta = match texto_de("folder").map(trim) {
        Some(p) if !p.is_empty() => p.to_string(),
        _ => "KOMA".to_string(),
    };
    if tamanho(&pasta) > 80
        || pasta.starts_with('/')
        || pasta.split('/').any(|s| s == "." || s == "..")
        || pasta.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
    {
        return Err("Use um nome de pasta simples, sem barras invertidas nem \"..\".");
    }
    let modo = if texto_de("mode") == Some("cloud") {
        "cloud"
    } else {
        "mirror"
    };
    // `item.x ?? padrão`: só `null` e ausente usam o padrão.
    let ou = |k: &str, padrao: f64| item.get(k).filter(|v| !v.is_null()).map_or(padrao, numero);
    let cache_gb = ou("cacheGb", 2.0);
    if !cache_gb.is_finite() || !(0.5..=500.0).contains(&cache_gb) {
        return Err("O espaço no computador deve ficar entre 0,5 e 500 GB.");
    }
    let manter = ou("keepChapters", 3.0);
    if manter.fract() != 0.0 || !(1.0..=50.0).contains(&manter) {
        return Err("Escolha de 1 a 50 capítulos para manter no computador.");
    }
    let mut a = Ajustes {
        provedor,
        pasta,
        modo: modo.into(),
        cache_gb,
        manter: manter as i64,
        ..Ajustes::default()
    };
    if a.provedor == "rclone" {
        a.remoto = remoto;
    }
    if a.provedor == "disk" {
        a.disco_id = texto_de("diskId").unwrap_or("").into();
        a.disco_nome = fatiar(trim(texto_de("diskLabel").unwrap_or("")), 120).into();
        a.disco_caminho = texto_de("diskPath").unwrap_or("").into();
        if !id_valido(&a.disco_id)
            || !absoluto(&a.disco_caminho)
            || tamanho(&a.disco_caminho) > 1024
            || a.disco_caminho.contains('\0')
        {
            return Err("Escolha o dispositivo externo na lista.");
        }
    }
    Ok(a)
}

/// `/^[0-9a-f-]{36}$/`.
pub fn id_valido(id: &str) -> bool {
    id.len() == 36
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-')
}

/// `getStorageSettings(database)`: o padrão quando falta ou está inválido.
pub fn ler(c: &Connection) -> Ajustes {
    crate::kv::ler_direto(c, CHAVE)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_str::<Value>(&v).ok())
        .and_then(|v| validar(&v).ok())
        .unwrap_or_default()
}

/// `saveStorageSettings(database, value)` depois de validado.
pub fn salvar(c: &Connection, a: &Ajustes) -> rusqlite::Result<()> {
    crate::kv::gravar(c, CHAVE, &stringify(&a.json()), Some(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste::banco;

    #[test]
    fn valida_como_o_koma_atual() {
        let ok = |v: Value| validar(&v).unwrap();
        let erro = |v: Value| validar(&v).unwrap_err();
        assert_eq!(ok(json!({ "provider": "local" })), Ajustes::default());
        assert_eq!(erro(json!([])), "Configuração de armazenamento inválida.");
        assert_eq!(
            erro(json!({ "provider": "x" })),
            "Escolha um provedor de armazenamento da lista."
        );
        assert!(erro(json!({ "provider": "rclone", "remote": "mega" })).contains("mega:"));
        let r = ok(
            json!({ "provider": "rclone", "remote": " mega: ", "folder": " a/b ", "cacheGb": "1.5", "keepChapters": [7] }),
        );
        assert_eq!(
            (r.remoto.as_str(), r.pasta.as_str(), r.cache_gb, r.manter),
            ("mega:", "a/b", 1.5, 7)
        );
        for pasta in ["../x", "a/./b", "/x", "a:b", &"x".repeat(81)] {
            assert!(
                erro(json!({ "provider": "local", "folder": pasta })).starts_with("Use um nome"),
                "{pasta}"
            );
        }
        assert!(erro(json!({ "provider": "local", "cacheGb": 0.4 })).contains("0,5"));
        assert!(erro(json!({ "provider": "local", "cacheGb": {} })).contains("0,5"));
        assert!(erro(json!({ "provider": "local", "keepChapters": 2.5 })).contains("1 a 50"));
        assert_eq!(
            ok(json!({ "provider": "local", "cacheGb": null, "remote": "x:" })).remoto,
            ""
        );
        let id = "772cc45e-0000-4000-8000-000000000000";
        assert_eq!(
            erro(json!({ "provider": "disk", "diskId": id, "diskPath": "rel" })),
            "Escolha o dispositivo externo na lista."
        );
        let d = ok(
            json!({ "provider": "disk", "diskId": id, "diskPath": "/run/x", "diskLabel": " HD " }),
        );
        assert_eq!(d.disco_nome, "HD");
    }

    #[test]
    fn grava_e_le_o_mesmo_json() {
        let c = banco();
        assert_eq!(ler(&c), Ajustes::default());
        let a = validar(
            &json!({ "provider": "rclone", "remote": "mega:", "mode": "cloud", "cacheGb": 0.5 }),
        )
        .unwrap();
        salvar(&c, &a).unwrap();
        assert_eq!(ler(&c), a);
        assert_eq!(
            crate::kv::ler_direto(&c, CHAVE).unwrap().unwrap(),
            r#"{"provider":"rclone","remote":"mega:","folder":"KOMA","mode":"cloud","cacheGb":0.5,"diskId":"","diskLabel":"","diskPath":"","keepChapters":3}"#
        );
        let vence: Option<i64> = c
            .query_row(
                "SELECT expires_at FROM kv_store WHERE key=?",
                [CHAVE],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(vence, None);
    }
}
