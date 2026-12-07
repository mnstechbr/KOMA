//! A sessão local que as telas (e o celular) usam, como `lib/backend/auth/desktop-profile.ts` e
//! `auth.repository.ts`: um único dono (papel 4) e um token de 32 bytes que vale 365 dias.

use rusqlite::{Connection, OptionalExtension, params};

use crate::banco::{agora_ms, iso};

const DONO: &str = "koma:desktop:owner:v1";
const DIAS_DA_SESSAO: i64 = 365;

#[derive(Debug, Clone, PartialEq)]
pub struct Usuario {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub role: i64,
    pub foto: Option<String>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn aleatorio(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("gerador aleatório do sistema");
    b
}

fn uuid4() -> String {
    let mut b = aleatorio(16);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex(&b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// Reaproveita o dono salvo (ou o primeiro de papel 4), cria um se não houver, e abre uma sessão.
pub fn criar(c: &mut Connection) -> rusqlite::Result<(String, i64)> {
    // Lê e depois grava: com a ponte no mesmo arquivo, só a imediata espera em vez de falhar.
    let t = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let salvo: Option<String> = t
        .query_row("SELECT value FROM kv_store WHERE key = ?", [DONO], |r| {
            r.get(0)
        })
        .optional()?;
    let mut dono: Option<i64> = match salvo.as_deref().map(str::parse::<f64>) {
        // `Number(value)` do JavaScript: só inteiros acham uma linha.
        Some(Ok(n)) if n.fract() == 0.0 => t
            .query_row(
                "SELECT id FROM users WHERE id = ? AND role = 4",
                [n as i64],
                |r| r.get(0),
            )
            .optional()?,
        _ => None,
    };
    if dono.is_none() {
        dono = t
            .query_row(
                "SELECT id FROM users WHERE role = 4 ORDER BY id LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
    }
    let agora = agora_ms();
    let hoje = iso(agora);
    let dono = match dono {
        Some(id) => id,
        None => {
            let senha = bcrypt::hash(hex(&aleatorio(32)), 10).expect("bcrypt");
            t.execute(
                "INSERT INTO users
                 (name, email, password_hash, role, limite, gerado, limit_page_upload, created_at, updated_at)
                 VALUES (?, ?, ?, 4, 100000, 0, 200, ?, ?)",
                params!["Biblioteca pessoal", format!("local-{}@koma.invalid", uuid4()), senha, hoje, hoje],
            )?;
            t.last_insert_rowid()
        }
    };
    t.execute(
        "INSERT INTO kv_store (key, value, expires_at) VALUES (?, ?, NULL)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![DONO, dono.to_string()],
    )?;
    let token = hex(&aleatorio(32));
    let vence = iso(agora + DIAS_DA_SESSAO * 24 * 60 * 60 * 1000);
    t.execute("DELETE FROM sessions WHERE expires_at <= ?", [&hoje])?;
    t.execute(
        "INSERT INTO sessions (token, user_id, expires_at, created_at) VALUES (?, ?, ?, ?)",
        params![token, dono, vence, hoje],
    )?;
    t.commit()?;
    Ok((token, dono))
}

/// O usuário de uma sessão válida, como `getUserFromToken`.
pub fn usuario(c: &Connection, token: &str) -> rusqlite::Result<Option<Usuario>> {
    if token.is_empty() {
        return Ok(None);
    }
    c.query_row(
        "SELECT u.id, u.name, u.email, u.role, u.foto
         FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token = ? AND s.expires_at > ? LIMIT 1",
        params![token, iso(agora_ms())],
        |r| {
            Ok(Usuario {
                id: r.get(0)?,
                name: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                email: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                role: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                foto: r.get::<_, Option<String>>(4)?.filter(|f| !f.is_empty()),
            })
        },
    )
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste::banco;

    #[test]
    fn cria_dono_uma_vez_e_valida_sessao() {
        let mut c = banco();
        let (t1, d1) = criar(&mut c).unwrap();
        let (t2, d2) = criar(&mut c).unwrap();
        assert_eq!(d1, d2);
        assert_ne!(t1, t2);
        assert_eq!(t1.len(), 64);
        let u = usuario(&c, &t1).unwrap().unwrap();
        assert_eq!(
            (u.id, u.role, u.name.as_str()),
            (d1, 4, "Biblioteca pessoal")
        );
        assert!(u.email.starts_with("local-") && u.email.ends_with("@koma.invalid"));
        assert_eq!(usuario(&c, "x").unwrap(), None);
        c.execute(
            "UPDATE sessions SET expires_at = '2000-01-01T00:00:00.000Z'",
            [],
        )
        .unwrap();
        assert_eq!(usuario(&c, &t1).unwrap(), None);
        criar(&mut c).unwrap();
        let n: i64 = c
            .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "sessões vencidas são apagadas");
    }
}
