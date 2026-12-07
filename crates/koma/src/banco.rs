//! O banco da biblioteca (`<dados>/local.sqlite`), o mesmo da versão anterior do KOMA. `migrar` roda as mesmas
//! migrações da versão anterior do KOMA, com o mesmo registro (D-025); `abrir` só aceita o esquema que conhece.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags, TransactionBehavior};

/// Última migração conhecida: `030_storage_restored_at`.
pub const VERSAO_ESQUEMA: i64 = 30;

/// As migrações da versão anterior do KOMA (`lib/backend/shared/migrations`): versão, nome no registro e SQL.
const MIGRACOES: [(i64, &str, &str); VERSAO_ESQUEMA as usize] = [
    (
        1,
        "001_initial_schema",
        include_str!("../migracoes/001.sql"),
    ),
    (
        2,
        "002_translation_reports",
        include_str!("../migracoes/002.sql"),
    ),
    (
        3,
        "003_translation_report_image_crop",
        include_str!("../migracoes/003.sql"),
    ),
    (
        4,
        "004_translation_report_corrected_text",
        include_str!("../migracoes/004.sql"),
    ),
    (5, "005_works", include_str!("../migracoes/005.sql")),
    (6, "006_work_recovery", include_str!("../migracoes/006.sql")),
    (
        7,
        "007_catalog_sources",
        include_str!("../migracoes/007.sql"),
    ),
    (
        8,
        "preparation_pipeline",
        include_str!("../migracoes/008.sql"),
    ),
    (
        9,
        "retry_rejected_pages",
        include_str!("../migracoes/009.sql"),
    ),
    (
        10,
        "reocr_split_balloons",
        include_str!("../migracoes/010.sql"),
    ),
    (
        11,
        "partial_pages_readable",
        include_str!("../migracoes/011.sql"),
    ),
    (12, "multi_source", include_str!("../migracoes/012.sql")),
    (13, "page_upgrade", include_str!("../migracoes/013.sql")),
    (14, "rerender", include_str!("../migracoes/014.sql")),
    (15, "stuck_pages", include_str!("../migracoes/015.sql")),
    (
        16,
        "retranslate_blanks",
        include_str!("../migracoes/016.sql"),
    ),
    (17, "cloud_storage", include_str!("../migracoes/017.sql")),
    (
        18,
        "work_target_language",
        include_str!("../migracoes/018.sql"),
    ),
    (
        19,
        "unofficial_sources",
        include_str!("../migracoes/019.sql"),
    ),
    (20, "partial_message", include_str!("../migracoes/020.sql")),
    (
        21,
        "retry_blocked_images",
        include_str!("../migracoes/021.sql"),
    ),
    (22, "rendering_state", include_str!("../migracoes/022.sql")),
    (23, "render_stale", include_str!("../migracoes/023.sql")),
    (
        24,
        "section_images_index",
        include_str!("../migracoes/024.sql"),
    ),
    (
        25,
        "stale_without_text",
        include_str!("../migracoes/025.sql"),
    ),
    (
        26,
        "unreadable_balloons",
        include_str!("../migracoes/026.sql"),
    ),
    (27, "chapter_choice", include_str!("../migracoes/027.sql")),
    (28, "reading_from", include_str!("../migracoes/028.sql")),
    (29, "phantom_chapters", include_str!("../migracoes/029.sql")),
    (
        30,
        "storage_restored_at",
        include_str!("../migracoes/030.sql"),
    ),
];

/// `runSqliteMigrations` da versão anterior do KOMA: cria o banco se faltar e aplica, numa só transação com a
/// escrita reservada, cada migração ainda não registrada.
pub fn migrar(dados: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dados).map_err(|e| format!("pasta {}: {e}", dados.display()))?;
    let arquivo = dados.join("local.sqlite");
    let mut c =
        Connection::open(&arquivo).map_err(|e| format!("banco {}: {e}", arquivo.display()))?;
    c.busy_timeout(std::time::Duration::from_millis(10_000))
        .map_err(|e| e.to_string())?;
    c.pragma_update(None, "journal_mode", "WAL")
        .map_err(|e| e.to_string())?;
    // Como o better-sqlite3, que roda as migrações com as chaves estrangeiras ligadas.
    c.pragma_update(None, "foreign_keys", true)
        .map_err(|e| e.to_string())?;
    let t = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    t.execute_batch("CREATE TABLE IF NOT EXISTS schema_migrations(version INTEGER PRIMARY KEY,name TEXT NOT NULL,applied_at TEXT NOT NULL)")
        .map_err(|e| e.to_string())?;
    let maior: i64 = t
        .query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if maior > VERSAO_ESQUEMA {
        return Err(format!(
            "o banco está na versão {maior}, mais nova que a {VERSAO_ESQUEMA} que este KOMA conhece"
        ));
    }
    for (versao, nome, sql) in MIGRACOES {
        let feita = t
            .query_row(
                "SELECT 1 FROM schema_migrations WHERE version=?",
                [versao],
                |_| Ok(()),
            )
            .is_ok();
        if feita {
            continue;
        }
        t.execute_batch(sql)
            .map_err(|e| format!("migração {versao} ({nome}): {e}"))?;
        t.execute(
            "INSERT INTO schema_migrations(version,name,applied_at) VALUES(?,?,?)",
            rusqlite::params![versao, nome, iso(agora_ms())],
        )
        .map_err(|e| e.to_string())?;
    }
    t.commit().map_err(|e| e.to_string())
}

/// Abre o banco já migrado; recusa banco ausente ou versão desconhecida.
pub fn abrir(dados: &Path) -> Result<Connection, String> {
    let arquivo = dados.join("local.sqlite");
    let conexao = Connection::open_with_flags(
        &arquivo,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("banco {}: {e}", arquivo.display()))?;
    // Mesma espera da versão anterior do KOMA quando outra conexão está gravando.
    conexao
        .busy_timeout(std::time::Duration::from_millis(10_000))
        .map_err(|e| e.to_string())?;
    // O better-sqlite3 liga as chaves estrangeiras; sem isso os `ON DELETE CASCADE` não rodam.
    conexao
        .pragma_update(None, "foreign_keys", true)
        .map_err(|e| e.to_string())?;
    let versao: Option<i64> = conexao
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
            r.get(0)
        })
        .map_err(|e| format!("versão do banco: {e}"))?;
    match versao {
        Some(VERSAO_ESQUEMA) => Ok(conexao),
        v => Err(format!(
            "o banco está na versão {}, e este KOMA conhece a {VERSAO_ESQUEMA}",
            v.map_or("desconhecida".into(), |v| v.to_string())
        )),
    }
}

/// Milissegundos desde 1970, como `Date.now()`.
pub fn agora_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Data no formato de `new Date().toISOString()` (UTC, milissegundos, `Z`).
pub fn iso(ms: i64) -> String {
    let (seg, mili) = (ms.div_euclid(1000), ms.rem_euclid(1000));
    let (dias, resto) = (seg.div_euclid(86_400), seg.rem_euclid(86_400));
    // Algoritmo de dias para data civil (Howard Hinnant).
    let z = dias + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{mili:03}Z",
        resto / 3600,
        resto % 3600 / 60,
        resto % 60
    )
}

#[cfg(test)]
pub(crate) mod teste {
    use super::*;

    /// Banco em memória com o esquema 30 inteiro (copiado da biblioteca de teste).
    pub fn banco() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(include_str!("../testes/esquema-30.sql"))
            .unwrap();
        c.execute_batch(
            "PRAGMA foreign_keys = ON;
             INSERT INTO schema_migrations VALUES (30, 'storage_restored_at', '2026-10-24T22:18:20.534Z');",
        )
        .unwrap();
        c
    }

    #[test]
    fn iso_igual_ao_javascript() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(1_761_344_300_534), "2025-10-24T22:18:20.534Z");
        assert_eq!(iso(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn recusa_versao_desconhecida() {
        let dir = std::env::temp_dir().join(format!("koma-banco-{}", agora_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let c = Connection::open(dir.join("local.sqlite")).unwrap();
        c.execute_batch("CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, name TEXT, applied_at TEXT); INSERT INTO schema_migrations VALUES (31, 'x', 'y');").unwrap();
        drop(c);
        assert!(abrir(&dir).unwrap_err().contains("versão 31"));
        assert!(abrir(&dir.join("nada")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// O esquema de `sqlite_master` com o texto normalizado (espaços), sem o registro de migrações
    /// (a versão anterior do KOMA já mudou o texto dele uma vez).
    fn esquema(c: &Connection) -> Vec<(String, String, String)> {
        let mut st = c
            .prepare("SELECT type, name, COALESCE(sql, '') FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' AND name <> 'schema_migrations' ORDER BY type, name")
            .unwrap();
        st.query_map([], |r| {
            let sql: String = r.get(2)?;
            Ok((
                r.get(0)?,
                r.get(1)?,
                sql.split_whitespace().collect::<Vec<_>>().join(" "),
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    }

    #[test]
    fn migrar_do_zero_da_o_esquema_do_koma_atual() {
        let dir =
            std::env::temp_dir().join(format!("koma-migrar-{}-{}", std::process::id(), agora_ms()));
        migrar(&dir).unwrap();
        let c = abrir(&dir).unwrap();
        assert_eq!(esquema(&c), esquema(&banco()));
        let modo: String = c
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(modo, "wal");
        let (n, nome): (i64, String) = c
            .query_row(
                "SELECT COUNT(*), MAX(name) FROM schema_migrations WHERE version=30",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((n, nome.as_str()), (1, "storage_restored_at"));
        drop(c);
        // De novo não muda nada; um banco na 29 recebe só a 30.
        migrar(&dir).unwrap();
        let c = Connection::open(dir.join("local.sqlite")).unwrap();
        c.execute_batch("DELETE FROM schema_migrations WHERE version=30")
            .unwrap();
        c.execute_batch("ALTER TABLE work_chapter_cloud DROP COLUMN restored_at")
            .unwrap();
        drop(c);
        migrar(&dir).unwrap();
        let c = abrir(&dir).unwrap();
        let total: i64 = c
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(total, 30);
        c.prepare("SELECT restored_at FROM work_chapter_cloud")
            .unwrap();
        drop(c);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn migrar_recusa_banco_mais_novo() {
        let dir = std::env::temp_dir().join(format!(
            "koma-migrar-novo-{}-{}",
            std::process::id(),
            agora_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let c = Connection::open(dir.join("local.sqlite")).unwrap();
        c.execute_batch("CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY,name TEXT NOT NULL,applied_at TEXT NOT NULL); INSERT INTO schema_migrations VALUES (31, 'x', 'y');").unwrap();
        drop(c);
        assert!(migrar(&dir).unwrap_err().contains("31"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
