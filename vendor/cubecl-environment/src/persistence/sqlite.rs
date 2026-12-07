//! SQLite persistence (rusqlite), standing in for the Turso backend.
//!
//! Local change for KOMA: same schema and the same insert rule as
//! `turso.rs`, on a plain SQLite file. Bundles are not supported.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use rusqlite::{Connection, OptionalExtension, params};

use super::{Insertion, NamespaceSummary, Origin, Storage};
use crate::bytes::Bytes;

const CREATE: &str = "CREATE TABLE IF NOT EXISTS entries (
        namespace TEXT NOT NULL,
        key BLOB NOT NULL,
        value BLOB NOT NULL,
        origin INTEGER NOT NULL,
        PRIMARY KEY (namespace, key)
    )";

/// Insert-only, except that a local value (0) replaces an imported one (1).
const INSERT: &str = "INSERT INTO entries (namespace, key, value, origin) \
                      VALUES (?1, ?2, ?3, ?4) \
                      ON CONFLICT(namespace, key) DO UPDATE \
                      SET value = excluded.value, origin = excluded.origin \
                      WHERE entries.origin = 1 AND excluded.origin = 0";

const REPLACE: &str = "INSERT INTO entries (namespace, key, value, origin) \
                       VALUES (?1, ?2, ?3, ?4) \
                       ON CONFLICT(namespace, key) DO UPDATE \
                       SET value = excluded.value, origin = excluded.origin";

const SELECT: &str = "SELECT value FROM entries WHERE namespace = ?1 AND key = ?2";

const SCAN: &str = "SELECT key, value FROM entries WHERE namespace = ?1";

const SUMMARY: &str = "SELECT namespace, COUNT(*), SUM(length(key) + length(value)) \
                       FROM entries GROUP BY namespace ORDER BY namespace";

type Shared = Arc<Mutex<Connection>>;

/// One connection per database file for the whole process.
fn connection(path: PathBuf) -> Result<Shared, String> {
    static OPEN: OnceLock<Mutex<HashMap<PathBuf, Shared>>> = OnceLock::new();
    let mut open = OPEN
        .get_or_init(Default::default)
        .lock()
        .map_err(|e| e.to_string())?;
    if let Some(shared) = open.get(&path) {
        return Ok(shared.clone());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let connection = Connection::open(&path).map_err(|e| e.to_string())?;
    connection
        .busy_timeout(core::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    connection
        .execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
        .map_err(|e| e.to_string())?;
    connection.execute(CREATE, []).map_err(|e| e.to_string())?;
    let shared = Arc::new(Mutex::new(connection));
    open.insert(path, shared.clone());
    Ok(shared)
}

fn origin_code(origin: Origin) -> i64 {
    match origin {
        Origin::Local => 0,
        Origin::Imported => 1,
    }
}

/// One namespace of the active environment's SQLite file.
pub struct SqliteStorage {
    connection: Shared,
    location: String,
    namespace: String,
}

impl core::fmt::Debug for SqliteStorage {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(&self.describe())
    }
}

impl SqliteStorage {
    fn write(&self, sql: &str, key: &[u8], value: Bytes, origin: Origin) -> Insertion {
        let connection = match self.connection.lock() {
            Ok(connection) => connection,
            Err(error) => return Insertion::Failed(error.to_string()),
        };
        let value: &[u8] = &value;
        let changed = connection.execute(
            sql,
            params![self.namespace, key, value, origin_code(origin)],
        );
        match changed {
            Ok(1) => Insertion::Stored,
            Ok(_) => match connection
                .query_row(SELECT, params![self.namespace, key], |row| {
                    row.get::<_, Vec<u8>>(0)
                })
                .optional()
            {
                Ok(Some(existing)) => Insertion::Conflict(Bytes::from_bytes_vec(existing)),
                Ok(None) => Insertion::Failed("entry vanished after a conflict".to_string()),
                Err(error) => Insertion::Failed(error.to_string()),
            },
            Err(error) => {
                log::warn!("SQLite cache write failed ({}): {error}", self.describe());
                Insertion::Failed(error.to_string())
            }
        }
    }

    fn delete(&self, sql: &str, key: Option<&[u8]>) {
        let Ok(connection) = self.connection.lock() else {
            return;
        };
        let result = match key {
            Some(key) => connection.execute(sql, params![self.namespace, key]),
            None => connection.execute(sql, params![self.namespace]),
        };
        if let Err(error) = result {
            log::warn!("SQLite cache purge failed ({}): {error}", self.describe());
        }
    }
}

impl Storage for SqliteStorage {
    fn get(&self, key: &[u8]) -> Option<Bytes> {
        let connection = self.connection.lock().ok()?;
        connection
            .query_row(SELECT, params![self.namespace, key], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .optional()
            .ok()
            .flatten()
            .map(Bytes::from_bytes_vec)
    }

    fn insert(&self, key: &[u8], value: Bytes, origin: Origin) -> Insertion {
        self.write(INSERT, key, value, origin)
    }

    fn replace(&self, key: &[u8], value: Bytes, origin: Origin) -> Insertion {
        self.write(REPLACE, key, value, origin)
    }

    fn scan(&self, visit: &mut dyn FnMut(&[u8], &[u8])) {
        let Ok(connection) = self.connection.lock() else {
            return;
        };
        let Ok(mut statement) = connection.prepare(SCAN) else {
            return;
        };
        let Ok(mut rows) = statement.query(params![self.namespace]) else {
            return;
        };
        while let Ok(Some(row)) = rows.next() {
            if let (Ok(key), Ok(value)) = (
                row.get_ref(0).and_then(|v| Ok(v.as_blob()?)),
                row.get_ref(1).and_then(|v| Ok(v.as_blob()?)),
            ) {
                visit(key, value);
            }
        }
    }

    fn purge(&self) {
        self.delete("DELETE FROM entries WHERE namespace = ?1", None);
    }

    fn purge_key(&self, key: &[u8]) {
        self.delete(
            "DELETE FROM entries WHERE namespace = ?1 AND key = ?2",
            Some(key),
        );
    }

    fn describe(&self) -> String {
        format!("SQLite {} ({})", self.location, self.namespace)
    }
}

/// The storage for `namespace` in the active environment's file.
pub fn open(namespace: &str) -> Result<Box<dyn Storage>, String> {
    let path = crate::environment::path();
    Ok(Box::new(SqliteStorage {
        location: path.display().to_string(),
        connection: connection(path)?,
        namespace: namespace.to_string(),
    }))
}

/// What the active environment's file holds, one row per namespace.
pub fn summary() -> Vec<NamespaceSummary> {
    let rows = || -> Result<Vec<NamespaceSummary>, String> {
        let shared = connection(crate::environment::path())?;
        let connection = shared.lock().map_err(|e| e.to_string())?;
        let mut statement = connection.prepare(SUMMARY).map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok(NamespaceSummary {
                    namespace: row.get(0)?,
                    entries: row.get::<_, i64>(1)? as u64,
                    bytes: row.get::<_, Option<i64>>(2)?.unwrap_or(0) as u64,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.filter_map(Result::ok).collect())
    };
    rows().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_rule_matches_turso() {
        let dir = std::env::temp_dir().join(format!("cubecl-sqlite-{}", std::process::id()));
        crate::environment::set_root(&dir);
        let storage = open("teste/ns").unwrap();
        let bytes = |v: &[u8]| Bytes::from_bytes_vec(v.to_vec());
        assert_eq!(
            storage.insert(b"k", bytes(b"a"), Origin::Imported),
            Insertion::Stored
        );
        // A local value replaces an imported one, then wins against a second local.
        assert_eq!(
            storage.insert(b"k", bytes(b"b"), Origin::Local),
            Insertion::Stored
        );
        assert_eq!(
            storage.insert(b"k", bytes(b"c"), Origin::Local),
            Insertion::Conflict(bytes(b"b"))
        );
        assert_eq!(storage.get(b"k"), Some(bytes(b"b")));
        assert_eq!(summary().len(), 1);
        storage.purge_key(b"k");
        assert_eq!(storage.get(b"k"), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
