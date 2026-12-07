//! Tempo de cada etapa dos últimos capítulos preparados, para o painel de desempenho
//! (`spec-reading.md` §18): a soma por capítulo enquanto ele prepara (`addStage`), o histórico em
//! `koma:stage-times:v1` (`recordStageTimes`) e o relatório da tela (`stageReport`).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use rusqlite::Connection;
use rusqlite::types::ValueRef;
use serde_json::{Map, Value, json};

use super::arredondar_js;
use crate::banco::{agora_ms, iso};
use crate::biblioteca::numero;
use crate::kv;

const CHAVE: &str = "koma:stage-times:v1";
const LIMITE: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Etapa {
    Download,
    Ocr,
    Translate,
}

/// Milissegundos somados de cada etapa e páginas lidas de um capítulo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Etapas {
    pub download: i64,
    pub ocr: i64,
    pub translate: i64,
    pub pages: i64,
}

#[derive(Default)]
pub struct Acumulador(Mutex<HashMap<i64, Etapas>>);

/// Um só para o processo, como o `stageTimes` da fila.
pub static ETAPAS: LazyLock<Acumulador> = LazyLock::new(Acumulador::default);

impl Acumulador {
    fn trava(&self) -> std::sync::MutexGuard<'_, HashMap<i64, Etapas>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `addStage`.
    pub fn somar(&self, capitulo: i64, etapa: Etapa, ms: i64, paginas: i64) {
        let mut m = self.trava();
        let e = m.entry(capitulo).or_default();
        match etapa {
            Etapa::Download => e.download += ms,
            Etapa::Ocr => e.ocr += ms,
            Etapa::Translate => e.translate += ms,
        }
        e.pages += paginas;
    }

    pub fn tirar(&self, capitulo: i64) -> Option<Etapas> {
        self.trava().remove(&capitulo)
    }
}

/// O fim de um capítulo na fila: tira a soma, escreve o log e guarda no histórico (falha ignorada).
/// `perfil_aplicado` é a chave do perfil em uso (`leve:...`); só a parte antes do `:` é guardada.
pub fn concluir_capitulo(c: &Connection, capitulo: i64, perfil_aplicado: &str) {
    let Some(t) = ETAPAS.tirar(capitulo) else {
        return;
    };
    let perfil = perfil_aplicado.split(':').next().unwrap_or("");
    eprintln!(
        "[KOMA] Etapas do capítulo {}",
        json!({
            "chapterId": capitulo,
            "profile": perfil,
            "pagesOcr": t.pages,
            "downloadMs": t.download,
            "ocrMs": t.ocr,
            "translateMs": t.translate,
        })
    );
    let _ = registrar_tempos(c, capitulo, perfil, &t, agora_ms());
}

/// O histórico guardado; o que não for lista vale vazio.
pub fn historico(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    Ok(kv::ler_direto(c, CHAVE)?
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| match v {
            Value::Array(l) => Some(l),
            _ => None,
        })
        .unwrap_or_default())
}

/// `recordStageTimes`: troca a linha do mesmo capítulo e guarda só as 100 últimas.
pub fn registrar_tempos(
    c: &Connection,
    capitulo: i64,
    perfil: &str,
    t: &Etapas,
    agora: i64,
) -> rusqlite::Result<()> {
    let mut lista: Vec<Value> = historico(c)?
        .into_iter()
        .filter(|item| match item {
            // Um item `null` lança na versão anterior do KOMA, e a fila ignora o erro: nada é gravado.
            Value::Null => true,
            _ => item.get("chapterId").and_then(Value::as_f64) != Some(capitulo as f64),
        })
        .collect();
    if lista.iter().any(Value::is_null) {
        return Ok(());
    }
    lista.push(json!({
        "chapterId": capitulo,
        "profile": perfil,
        "pages": t.pages,
        "downloadMs": t.download,
        "ocrMs": t.ocr,
        "translateMs": t.translate,
        "at": iso(agora),
    }));
    let corte = lista.len().saturating_sub(LIMITE);
    kv::gravar(
        c,
        CHAVE,
        &Value::Array(lista.split_off(corte)).to_string(),
        Some(0),
    )
}

/// Coluna do SQLite como o better-sqlite3 entrega.
fn coluna(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null | ValueRef::Blob(_) => Value::Null,
        ValueRef::Integer(i) => Value::from(i),
        ValueRef::Real(f) => numero(f),
        ValueRef::Text(t) => Value::from(String::from_utf8_lossy(t).into_owned()),
    }
}

/// Número lido do JSON escrito como o JavaScript escreveria (`1.0` vira `1`).
fn como_js(v: Value) -> Value {
    match v {
        Value::Number(n) if n.is_f64() => numero(n.as_f64().unwrap_or(f64::NAN)),
        outro => outro,
    }
}

/// `+` do JavaScript entre números; o que não for número vira NaN.
fn parcela(item: &Map<String, Value>, campo: &str) -> f64 {
    item.get(campo).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

/// `stageReport`: os 30 capítulos mais recentes da pessoa, com obra e número, e a média por página.
/// Um item que a versão anterior do KOMA não consegue consultar (sem `chapterId`, ou ele não é número, texto
/// ou `null`) é erro, como lá (a rota responde 500).
pub fn relatorio_etapas(c: &Connection, usuario: i64) -> Result<Value, String> {
    let historico = historico(c).map_err(|e| e.to_string())?;
    let mut consulta = c
        .prepare(
            "SELECT c.number, c.title, w.title AS work FROM work_chapters c JOIN works w ON w.id=c.work_id WHERE c.id=? AND w.user_id=?",
        )
        .map_err(|e| e.to_string())?;
    let mut linhas: Vec<Map<String, Value>> = Vec::new();
    for item in historico.into_iter().rev() {
        let mut obj = match item {
            Value::Object(m) => m,
            _ => return Err("item do histórico sem chapterId".into()),
        };
        let achado = {
            let mut r = match obj.get("chapterId") {
                Some(Value::Null) => {
                    consulta.query(rusqlite::params![rusqlite::types::Null, usuario])
                }
                Some(Value::Number(n)) => consulta.query(rusqlite::params![n.as_f64(), usuario]),
                Some(Value::String(s)) => consulta.query(rusqlite::params![s, usuario]),
                _ => return Err("chapterId que o banco não aceita".into()),
            }
            .map_err(|e| e.to_string())?;
            match r.next().map_err(|e| e.to_string())? {
                Some(l) => Some((
                    coluna(l.get_ref(2).map_err(|e| e.to_string())?),
                    coluna(l.get_ref(0).map_err(|e| e.to_string())?),
                )),
                None => None,
            }
        };
        let Some((obra, numero_cap)) = achado else {
            continue;
        };
        obj = obj.into_iter().map(|(k, v)| (k, como_js(v))).collect();
        obj.insert("work".into(), obra);
        obj.insert("number".into(), numero_cap);
        linhas.push(obj);
    }
    let paginas: f64 = linhas.iter().map(|l| parcela(l, "pages")).sum();
    let por = |campo: &str| -> Value {
        if paginas == 0.0 || paginas.is_nan() {
            return Value::from(0);
        }
        let soma: f64 = linhas.iter().map(|l| parcela(l, campo)).sum();
        numero(arredondar_js(soma / paginas))
    };
    let media = json!({
        "pages": numero(paginas),
        "downloadMs": por("downloadMs"),
        "ocrMs": por("ocrMs"),
        "translateMs": por("translateMs"),
    });
    linhas.truncate(30);
    Ok(json!({
        "chapters": linhas.into_iter().map(Value::Object).collect::<Vec<_>>(),
        "average": media,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste::banco;

    fn tempos(pages: i64, download: i64, ocr: i64, translate: i64) -> Etapas {
        Etapas {
            download,
            ocr,
            translate,
            pages,
        }
    }

    #[test]
    fn soma_por_capitulo() {
        let a = Acumulador::default();
        a.somar(7, Etapa::Download, 100, 0);
        a.somar(7, Etapa::Ocr, 50, 1);
        a.somar(7, Etapa::Ocr, 70, 1);
        a.somar(7, Etapa::Translate, 30, 0);
        assert_eq!(a.tirar(7), Some(tempos(2, 100, 120, 30)));
        assert_eq!(a.tirar(7), None);
    }

    #[test]
    fn historico_guarda_cem_e_troca_o_mesmo_capitulo() {
        let c = banco();
        for i in 0..105 {
            registrar_tempos(&c, i, "leve", &tempos(1, 1, 1, 1), 0).unwrap();
        }
        registrar_tempos(&c, 50, "maximo", &tempos(2, 2, 2, 2), 1000).unwrap();
        let h = historico(&c).unwrap();
        assert_eq!(h.len(), 100);
        assert_eq!(h[0]["chapterId"], 5);
        assert_eq!(h[99]["chapterId"], 50);
        assert_eq!(
            h[99].to_string(),
            r#"{"chapterId":50,"profile":"maximo","pages":2,"downloadMs":2,"ocrMs":2,"translateMs":2,"at":"1970-01-01T00:00:01.000Z"}"#
        );
        // Um item nulo faz a versão anterior do KOMA lançar; nada é gravado.
        kv::gravar(&c, CHAVE, "[null]", Some(0)).unwrap();
        registrar_tempos(&c, 1, "leve", &tempos(1, 1, 1, 1), 0).unwrap();
        assert_eq!(kv::ler_direto(&c, CHAVE).unwrap().unwrap(), "[null]");
    }

    #[test]
    fn relatorio_da_pessoa() {
        let c = banco();
        assert_eq!(
            relatorio_etapas(&c, 1).unwrap().to_string(),
            r#"{"chapters":[],"average":{"pages":0,"downloadMs":0,"ocrMs":0,"translateMs":0}}"#
        );
        c.execute_batch(
            "INSERT INTO users (id, name, email, password_hash, created_at, updated_at) VALUES (1, 'a', 'a@a', 'x', '', ''), (2, 'b', 'b@b', 'x', '', '');
             INSERT INTO works (id, user_id, source, source_id, title, metadata_json, created_at, updated_at) VALUES (1, 1, 's', '1', 'Obra A', '{}', '', ''), (2, 2, 's', '2', 'Obra B', '{}', '', '');
             INSERT INTO work_chapters (id, work_id, chapter_key, source_id, title, number, language, position, page_count, created_at, updated_at) VALUES
               (10, 1, 'a', 'a', 'Cap 1', '1', 'pt', 1, 3, '', ''), (11, 1, 'b', 'b', 'Cap 2', NULL, 'pt', 2, 3, '', ''), (20, 2, 'c', 'c', 'Cap X', '9', 'pt', 1, 3, '', '');",
        )
        .unwrap();
        registrar_tempos(&c, 10, "leve", &tempos(3, 300, 900, 31), 0).unwrap();
        registrar_tempos(&c, 20, "leve", &tempos(5, 5, 5, 5), 0).unwrap();
        registrar_tempos(&c, 11, "maximo", &tempos(4, 100, 100, 100), 1000).unwrap();
        registrar_tempos(&c, 99, "leve", &tempos(1, 1, 1, 1), 0).unwrap();
        assert_eq!(
            relatorio_etapas(&c, 1).unwrap().to_string(),
            r#"{"chapters":[{"chapterId":11,"profile":"maximo","pages":4,"downloadMs":100,"ocrMs":100,"translateMs":100,"at":"1970-01-01T00:00:01.000Z","work":"Obra A","number":null},{"chapterId":10,"profile":"leve","pages":3,"downloadMs":300,"ocrMs":900,"translateMs":31,"at":"1970-01-01T00:00:00.000Z","work":"Obra A","number":"1"}],"average":{"pages":7,"downloadMs":57,"ocrMs":143,"translateMs":19}}"#
        );
        kv::gravar(&c, CHAVE, "[5]", Some(0)).unwrap();
        assert!(relatorio_etapas(&c, 1).is_err());
        kv::gravar(&c, CHAVE, r#"[{"chapterId":true}]"#, Some(0)).unwrap();
        assert!(relatorio_etapas(&c, 1).is_err());
        kv::gravar(&c, CHAVE, r#"[{"chapterId":null}]"#, Some(0)).unwrap();
        assert!(relatorio_etapas(&c, 1).is_ok());
        kv::gravar(&c, CHAVE, r#"[{"chapterId":"10","pages":1.0}]"#, Some(0)).unwrap();
        assert_eq!(
            relatorio_etapas(&c, 1).unwrap()["chapters"].to_string(),
            r#"[{"chapterId":"10","pages":1,"work":"Obra A","number":"1"}]"#
        );
        kv::gravar(&c, CHAVE, "nada", Some(0)).unwrap();
        assert_eq!(relatorio_etapas(&c, 1).unwrap()["chapters"], json!([]));
    }
}
