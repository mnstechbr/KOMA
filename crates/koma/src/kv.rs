//! A tabela `kv_store`, com as mesmas regras de `lib/redis-cache.ts`: validade em milissegundos,
//! 300 s quando ninguém diz, 0 para nunca vencer, e o que venceu é apagado antes de cada leitura.

use rusqlite::{Connection, OptionalExtension, params};

use crate::banco::agora_ms;

pub const VALIDADE_PADRAO: i64 = 300;

pub fn ler(c: &Connection, chave: &str) -> rusqlite::Result<Option<String>> {
    c.execute(
        "DELETE FROM kv_store WHERE expires_at IS NOT NULL AND expires_at <= ?",
        [agora_ms()],
    )?;
    c.query_row(
        "SELECT value FROM kv_store WHERE key = ? LIMIT 1",
        [chave],
        |r| r.get(0),
    )
    .optional()
}

/// Lê sem apagar vencidos, como os módulos que consultam `kv_store` direto (idioma, perfil).
pub fn ler_direto(c: &Connection, chave: &str) -> rusqlite::Result<Option<String>> {
    c.query_row("SELECT value FROM kv_store WHERE key = ?", [chave], |r| {
        r.get(0)
    })
    .optional()
}

pub fn ler_json(c: &Connection, chave: &str) -> rusqlite::Result<Option<serde_json::Value>> {
    Ok(ler(c, chave)?
        .filter(|v| !v.is_empty())
        .and_then(|v| serde_json::from_str(&v).ok()))
}

/// `segundos`: `None` vale 300; zero ou menos nunca vence.
pub fn gravar(
    c: &Connection,
    chave: &str,
    valor: &str,
    segundos: Option<i64>,
) -> rusqlite::Result<()> {
    let s = segundos.unwrap_or(VALIDADE_PADRAO);
    let vence = (s > 0).then(|| agora_ms() + s * 1000);
    c.execute(
        "INSERT INTO kv_store (key, value, expires_at) VALUES (?, ?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, expires_at = excluded.expires_at",
        params![chave, valor, vence],
    )?;
    Ok(())
}

pub fn apagar(c: &Connection, chave: &str) -> rusqlite::Result<()> {
    c.execute("DELETE FROM kv_store WHERE key = ?", [chave])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste::banco;

    #[test]
    fn validade_como_no_koma_atual() {
        let c = banco();
        gravar(&c, "a", "1", None).unwrap();
        gravar(&c, "b", "2", Some(0)).unwrap();
        let vence: Option<i64> = c
            .query_row("SELECT expires_at FROM kv_store WHERE key='a'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(vence.unwrap() > agora_ms() + 299_000);
        let nunca: Option<i64> = c
            .query_row("SELECT expires_at FROM kv_store WHERE key='b'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(nunca, None);
        c.execute("UPDATE kv_store SET expires_at = 1 WHERE key='a'", [])
            .unwrap();
        assert_eq!(ler(&c, "a").unwrap(), None);
        assert_eq!(ler(&c, "b").unwrap().as_deref(), Some("2"));
    }
}
