//! Importação única do que as telas guardam no armazenamento da página da janela antiga (posição de
//! leitura, velocidade da rolagem, tours vistos, fundo escolhido). Lê uma cópia da pasta do Chromium
//! (o original nunca é aberto para escrita) e devolve o roteiro que grava as chaves na janela nova.

use std::fs;
use std::path::{Path, PathBuf};

use rusty_leveldb::{DB, LdbIterator, Options};

pub const MARCA: &str = "koma-rust:importado";

/// Pasta de configuração da janela antiga, como `desktopPaths` da versão anterior do KOMA.
pub fn pasta_velha() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("KOMA_CONFIG_VELHO") {
        return Some(p.into());
    }
    #[cfg(windows)]
    return std::env::var_os("APPDATA").map(|a| Path::new(&a).join("KOMA"));
    #[cfg(not(windows))]
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".config")))
        .map(|c| c.join("koma"))
}

/// Texto do Chromium: 1º byte 0 = UTF-16LE, 1 = Latin-1.
fn texto(b: &[u8]) -> Option<String> {
    match b.split_first()? {
        (0, r) if r.len() % 2 == 0 => String::from_utf16(
            &r.as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect::<Vec<_>>(),
        )
        .ok(),
        (1, r) => Some(r.iter().map(|&c| c as char).collect()),
        _ => None,
    }
}

/// Chaves e valores da origem `origem` (`_<origem>\0<chave>` no banco do Chromium).
pub fn ler(leveldb: &Path, copia: &Path, origem: &str) -> Result<Vec<(String, String)>, String> {
    let _ = fs::remove_dir_all(copia);
    fs::create_dir_all(copia).map_err(|e| e.to_string())?;
    for e in fs::read_dir(leveldb).map_err(|e| e.to_string())? {
        let e = e.map_err(|e| e.to_string())?;
        if e.file_name() != "LOCK" {
            fs::copy(e.path(), copia.join(e.file_name())).map_err(|e| e.to_string())?;
        }
    }
    let opcoes = Options {
        create_if_missing: false,
        ..Options::default()
    };
    let mut db = DB::open(copia, opcoes).map_err(|e| e.to_string())?;
    let mut it = db.new_iter().map_err(|e| e.to_string())?;
    let prefixo = [b"_", origem.as_bytes(), b"\0"].concat();
    let mut v = Vec::new();
    while let Some((k, val)) = it.next() {
        if let Some(chave) = k.strip_prefix(prefixo.as_slice())
            && let (Some(k), Some(val)) = (texto(chave), texto(&val))
        {
            v.push((k, val));
        }
    }
    drop(it);
    drop(db);
    let _ = fs::remove_dir_all(copia);
    Ok(v)
}

/// Roteiro que roda antes da página: grava as chaves uma vez só, na origem nova, sem passar por cima
/// do que a janela nova já guardou.
pub fn roteiro(chaves: &[(String, String)], origem_nova: &str) -> String {
    let mapa: serde_json::Map<String, serde_json::Value> = chaves
        .iter()
        .map(|(k, v)| (k.clone(), v.clone().into()))
        .collect();
    let dados = serde_json::Value::Object(mapa);
    let origem = serde_json::Value::from(origem_nova);
    format!(
        "(() => {{ try {{ if (location.origin !== {origem} || localStorage.getItem('{MARCA}')) return; \
         for (const [k, v] of Object.entries({dados})) if (localStorage.getItem(k) === null) localStorage.setItem(k, v); \
         localStorage.setItem('{MARCA}', '1') }} catch {{}} }})()"
    )
}

/// O roteiro, quando há o que importar e a importação ainda não foi feita (`<config>/importado`).
pub fn preparar(config: &Path, origem_nova: &str) -> Option<String> {
    if config.join("importado").exists() {
        return None;
    }
    let velha = pasta_velha()?;
    let porta = fs::read_to_string(velha.join("porta")).ok()?;
    let origem = format!("http://127.0.0.1:{}", porta.trim());
    let chaves = ler(
        &velha.join("Local Storage/leveldb"),
        &config.join("importando"),
        &origem,
    )
    .map_err(|e| eprintln!("[KOMA] Armazenamento da janela antiga não foi lido: {e}"))
    .ok()?;
    (!chaves.is_empty()).then(|| roteiro(&chaves, origem_nova))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(s: &str) -> Vec<u8> {
        let mut v = vec![0u8];
        v.extend(s.encode_utf16().flat_map(|c| c.to_le_bytes()));
        v
    }

    #[test]
    fn le_so_a_origem_da_janela_antiga() {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos();
        let base = std::env::temp_dir().join(format!("koma-imp-{}-{n}", std::process::id()));
        let orig = base.join("leveldb");
        {
            let mut db = DB::open(&orig, Options::default()).unwrap();
            let k = |o: &str, c: &[u8]| [b"_", o.as_bytes(), b"\0", c].concat();
            db.put(b"META:http://127.0.0.1:34707", b"x").unwrap();
            db.put(
                &k("http://127.0.0.1:34707", b"\x01tour-reader-v2"),
                b"\x01done",
            )
            .unwrap();
            db.put(
                &k("http://127.0.0.1:34707", &utf16("manga-read-7")),
                &utf16("[1,2] ação"),
            )
            .unwrap();
            db.put(&k("http://127.0.0.1:1111", b"\x01outra"), b"\x01nao")
                .unwrap();
            db.flush().unwrap();
        }
        let mut v = ler(&orig, &base.join("copia"), "http://127.0.0.1:34707").unwrap();
        v.sort();
        assert_eq!(
            v,
            [
                ("manga-read-7".into(), "[1,2] ação".into()),
                ("tour-reader-v2".into(), "done".into())
            ]
        );
        assert!(!base.join("copia").exists());
        let js = roteiro(&v, "http://127.0.0.1:5000");
        assert!(js.contains(r#""manga-read-7":"[1,2] ação""#) && js.contains(MARCA));
        assert!(js.contains("getItem(k) === null"));
        fs::remove_dir_all(base).unwrap();
    }
}
