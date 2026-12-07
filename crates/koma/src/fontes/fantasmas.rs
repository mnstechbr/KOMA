//! `phantom-chapters.ts`: capítulos que só um site lista. Parte C.
//!
//! Fantasma: só uma fonte lista o capítulo e pelo menos duas outras têm capítulos antes e
//! depois dele sem tê-lo. Fica dispensado e fora do total até outra fonte passar a listá-lo.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params, types::ValueRef};

use crate::banco::{agora_ms, iso};
use crate::biblioteca::numero_js;

/// `PHANTOM_WITNESSES`: fontes que precisam pular o capítulo.
pub const TESTEMUNHAS: usize = 2;

/// Trecho que marca o aviso posto por [`marcar`] (`PHANTOM_NOTE`).
const AVISO: &str = " lista este capítulo; as outras fontes pulam do anterior para o seguinte.";

/// `sourceHost(id)`: o site sem `www.`, ou o próprio identificador quando não é endereço.
pub fn host(source_id: &str) -> String {
    match url::Url::parse(source_id) {
        Ok(u) => {
            let h = u.host_str().unwrap_or("");
            h.strip_prefix("www.").unwrap_or(h).to_string()
        }
        Err(_) => match source_id.split([':', '/']).next() {
            Some(p) if !p.is_empty() => p.to_string(),
            _ => source_id.to_string(),
        },
    }
}

/// `Number(n)` finito, ou nada para nulo, vazio e não numérico.
fn finito(n: &Option<String>) -> Option<f64> {
    let n = n.as_deref().filter(|n| !n.is_empty())?;
    Some(numero_js(n)).filter(|n| n.is_finite())
}

/// `hostsByChapter`: fontes que listam cada capítulo.
fn hosts_por_capitulo(
    versoes: &[(String, Option<String>, String)],
) -> HashMap<&str, HashSet<String>> {
    let mut hosts: HashMap<&str, HashSet<String>> = HashMap::new();
    for (key, _, id) in versoes {
        hosts.entry(key).or_default().insert(host(id));
    }
    hosts
}

/// `phantomChapters(versions, witnesses)`: `(key, number, sourceId)` de cada versão ->
/// chave fantasma -> host.
pub fn fantasmas(
    versoes: &[(String, Option<String>, String)],
    testemunhas: usize,
) -> HashMap<String, String> {
    let hosts = hosts_por_capitulo(versoes);
    // Menor e maior número de cada fonte, e os números que ela tem.
    let mut faixa: HashMap<String, (f64, f64, Vec<f64>)> = HashMap::new();
    for (_, numero, id) in versoes {
        let Some(n) = finito(numero) else { continue };
        let e = faixa.entry(host(id)).or_insert((n, n, Vec::new()));
        e.0 = e.0.min(n);
        e.1 = e.1.max(n);
        e.2.push(n);
    }
    let mut saida = HashMap::new();
    let mut vistos = HashSet::new();
    for (key, numero, _) in versoes {
        if !vistos.insert(key.as_str()) {
            continue;
        }
        let listado = &hosts[key.as_str()];
        let (Some(n), 1) = (finito(numero), listado.len()) else {
            continue;
        };
        let so = listado.iter().next().unwrap();
        let pulando = faixa
            .iter()
            .filter(|(h, (min, max, ns))| *h != so && *min < n && *max > n && !ns.contains(&n))
            .count();
        if pulando >= testemunhas {
            saida.insert(key.clone(), so.clone());
        }
    }
    saida
}

/// `phantomMessage(host)`.
pub fn mensagem(host: &str) -> String {
    format!("Só {host}{AVISO} Ele não conta no total e não prende a fila.")
}

/// `String(numero)` do `json_extract`: só volta a passar por `Number()`, então basta ser
/// lido igual.
fn texto(v: ValueRef<'_>) -> Option<String> {
    match v {
        ValueRef::Null => None,
        ValueRef::Integer(i) => Some(i.to_string()),
        ValueRef::Real(f) => Some(f.to_string()),
        ValueRef::Text(t) | ValueRef::Blob(t) => Some(String::from_utf8_lossy(t).into_owned()),
    }
}

/// `markPhantoms(workId)` no banco (sem transação própria). Devolve se mudou algo.
pub fn marcar(c: &Connection, obra: i64) -> rusqlite::Result<bool> {
    let versoes = c
        .prepare("SELECT chapter_key AS key, source_id AS sourceId, json_extract(metadata_json,'$.number') AS number FROM work_source_versions WHERE work_id=?")?
        .query_map([obra], |r| Ok((r.get::<_, String>(0)?, texto(r.get_ref(2)?), r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let fantasmas = fantasmas(&versoes, TESTEMUNHAS);
    let hosts = hosts_por_capitulo(&versoes);
    let linhas = c
        .prepare("SELECT id,chapter_key,state,phantom,message FROM work_chapters WHERE work_id=?")?
        .query_map([obra], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut mudou = 0;
    for (id, key, estado, fantasma, msg) in linhas {
        let so = fantasmas.get(&key);
        if let (Some(so), 0) = (so, fantasma) {
            if estado == "ready" || estado == "partial" {
                continue;
            }
            // Dispensado pela pessoa: continua igual, só sai do total.
            if estado == "skipped" {
                c.execute("UPDATE work_chapters SET phantom=1 WHERE id=?", [id])?;
            } else {
                c.execute(
                    "UPDATE work_chapters SET state='skipped',phantom=1,attempts=0,retry_after=0,message=?,updated_at=? WHERE id=?",
                    params![mensagem(so), iso(agora_ms()), id],
                )?;
            }
            mudou += 1;
        } else if so.is_none()
            && fantasma == 1
            && hosts.get(key.as_str()).map_or(0, HashSet::len) >= 2
        {
            // Outra fonte passou a listar o capítulo: deixa de ser fantasma.
            if estado == "skipped" && msg.contains(AVISO) {
                c.execute(
                    "UPDATE work_chapters SET state='queued',phantom=0,attempts=0,version_attempts=0,retry_after=0,message='',updated_at=? WHERE id=?",
                    params![iso(agora_ms()), id],
                )?;
            } else {
                c.execute("UPDATE work_chapters SET phantom=0 WHERE id=?", [id])?;
            }
            mudou += 1;
        }
    }
    if mudou > 0
        && c
            .query_row(
                "SELECT 1 FROM work_chapters WHERE work_id=? AND state NOT IN ('ready','partial','error','skipped') LIMIT 1",
                [obra],
                |_| Ok(()),
            )
            .optional()?
            .is_none()
    {
        c.execute(
            "UPDATE works SET stage=CASE WHEN EXISTS(SELECT 1 FROM work_chapters WHERE work_id=? AND state IN ('partial','error')) THEN 'partial' ELSE 'ready' END,message='',updated_at=? WHERE id=?",
            params![obra, iso(agora_ms()), obra],
        )?;
    }
    Ok(mudou > 0)
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::banco::teste::banco;

    const SITES: [&str; 4] = [
        "https://editora.example/obra",
        "https://um.example/obra",
        "https://dois.example/obra",
        "https://tres.example/obra",
    ];

    fn versao(site: &str, n: &str) -> (String, Option<String>, String) {
        (
            format!("chapter:{n}"),
            Some(n.into()),
            format!("{site}/c{n}"),
        )
    }

    fn faixa(de: u32, ate: u32, sites: &[&str]) -> Vec<(String, Option<String>, String)> {
        sites
            .iter()
            .flat_map(|s| (de..=ate).map(move |n| versao(s, &n.to_string())))
            .collect()
    }

    #[test]
    fn acha_fantasmas_como_a_ponte() {
        let mut v = faixa(1, 144, &SITES);
        v.extend([versao(SITES[3], "82.5"), versao(SITES[3], "82.8")]);
        let f = fantasmas(&v, TESTEMUNHAS);
        let mut chaves: Vec<_> = f.keys().cloned().collect();
        chaves.sort();
        assert_eq!(chaves, ["chapter:82.5", "chapter:82.8"]);
        assert_eq!(f["chapter:82.5"], "tres.example");

        let mut v = faixa(1, 144, &SITES);
        v.push(versao(SITES[1], "145"));
        assert!(fantasmas(&v, TESTEMUNHAS).is_empty(), "capítulo novo");

        let mut v = faixa(1, 20, &SITES);
        v.push(versao(SITES[2], "0"));
        assert!(fantasmas(&v, TESTEMUNHAS).is_empty(), "prólogo");

        let mut v = faixa(1, 10, &SITES[..2]);
        v.push(versao(SITES[1], "5.5"));
        assert!(fantasmas(&v, TESTEMUNHAS).is_empty(), "uma testemunha só");

        let mut v = faixa(1, 10, &SITES);
        v.extend([versao(SITES[2], "5.5"), versao(SITES[3], "5.5")]);
        assert!(fantasmas(&v, TESTEMUNHAS).is_empty(), "duas fontes");

        let mut v = faixa(1, 10, &SITES);
        v.push(("special:x".into(), None, format!("{}/x", SITES[1])));
        assert!(fantasmas(&v, TESTEMUNHAS).is_empty(), "especial");
    }

    #[test]
    fn host_da_fonte() {
        assert_eq!(
            host("https://www.leitor-quatro.example/manga/x/c082.5/"),
            "leitor-quatro.example"
        );
        let uuid = "11111111-1111-4111-8111-111111111111";
        assert_eq!(host(uuid), uuid);
        assert_eq!(host("chapter:5"), "");
        assert_eq!(host("kit/abc"), "kit");
        assert_eq!(host(""), "");
        assert!(mensagem("tres.example").contains(AVISO));
    }

    /// Obra com 10 capítulos nas 4 fontes e o 5.5 nas fontes dadas.
    fn obra(c: &Connection, sites_55: &[&str]) -> i64 {
        c.execute_batch(
            "INSERT INTO users (id,name,email,password_hash,role,created_at,updated_at) VALUES (1,'Teste','test@example.invalid','hash',4,'now','now');
             INSERT INTO works (id,user_id,source,source_id,title,metadata_json,stage,created_at,updated_at) VALUES (1,1,'mangadex','x','Obra','{}','queued','now','now');",
        )
        .unwrap();
        let mut v = faixa(1, 10, &SITES);
        v.extend(sites_55.iter().map(|s| versao(s, "5.5")));
        for (key, n, id) in &v {
            c.execute(
                "INSERT INTO work_source_versions VALUES (1,?,?,?)",
                params![
                    key,
                    id,
                    format!("{{\"number\":\"{}\"}}", n.as_deref().unwrap())
                ],
            )
            .unwrap();
            c.execute(
                "INSERT OR IGNORE INTO work_chapters (work_id,chapter_key,source_id,title,number,language,position,page_count,state,created_at,updated_at) VALUES (1,?,?,'',?,'en',?,2,'ready','now','now')",
                params![key, id, n, numero_js(n.as_deref().unwrap())],
            )
            .unwrap();
        }
        c.execute(
            "UPDATE work_chapters SET state='queued' WHERE number='5.5'",
            [],
        )
        .unwrap();
        1
    }

    fn linha(c: &Connection) -> (String, i64, String) {
        c.query_row(
            "SELECT state,phantom,message FROM work_chapters WHERE number='5.5'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    }

    #[test]
    fn dispensa_e_devolve_a_fila() {
        let c = banco();
        let id = obra(&c, &[SITES[3]]);
        c.execute("UPDATE work_chapters SET retry_after=99,message='Só tres.example tem este capítulo' WHERE number='5.5'", []).unwrap();
        assert!(marcar(&c, id).unwrap());
        let (estado, fantasma, msg) = linha(&c);
        assert_eq!((estado.as_str(), fantasma), ("skipped", 1));
        assert_eq!(msg, mensagem("tres.example"));
        let estagio: String = c
            .query_row("SELECT stage FROM works WHERE id=1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(estagio, "ready");
        assert!(!marcar(&c, id).unwrap(), "segunda vez não muda nada");

        // Outra fonte passa a listar: volta para a fila.
        c.execute(
            "INSERT INTO work_source_versions VALUES (1,'chapter:5.5','https://editora.example/obra/c5.5','{\"number\":\"5.5\"}')",
            [],
        )
        .unwrap();
        assert!(marcar(&c, id).unwrap());
        assert_eq!(linha(&c), ("queued".into(), 0, String::new()));
    }

    #[test]
    fn dispensado_pela_pessoa_continua_dispensado() {
        let c = banco();
        let id = obra(&c, &[SITES[3], SITES[2]]);
        assert!(!marcar(&c, id).unwrap());
        c.execute(
            "UPDATE work_chapters SET state='skipped' WHERE number='5.5'",
            [],
        )
        .unwrap();
        c.execute("DELETE FROM work_source_versions WHERE chapter_key='chapter:5.5' AND source_id LIKE 'https://dois.example%'", []).unwrap();
        assert!(marcar(&c, id).unwrap());
        assert_eq!(linha(&c), ("skipped".into(), 1, String::new()));
        // Sem o aviso, voltar a ter duas fontes só tira a marca.
        c.execute(
            "INSERT INTO work_source_versions VALUES (1,'chapter:5.5','https://dois.example/obra/c5.5','{\"number\":5.5}')",
            [],
        )
        .unwrap();
        assert!(marcar(&c, id).unwrap());
        assert_eq!(linha(&c), ("skipped".into(), 0, String::new()));
    }

    /// Compara com uma cópia da biblioteca de teste
    /// (`KOMA_BANCO_TESTE=<cópia>/local.sqlite cargo test -- --ignored --nocapture`).
    #[test]
    #[ignore = "precisa de KOMA_BANCO_TESTE apontando para uma cópia da biblioteca de teste"]
    fn igual_a_biblioteca_de_teste() {
        let c =
            Connection::open(std::env::var("KOMA_BANCO_TESTE").expect("KOMA_BANCO_TESTE")).unwrap();
        let obras: Vec<i64> = c
            .prepare("SELECT DISTINCT work_id FROM work_chapters ORDER BY work_id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let (mut marcados, mut iguais) = (0, 0);
        for obra in obras {
            let versoes = c
                .prepare("SELECT chapter_key, json_extract(metadata_json,'$.number'), source_id FROM work_source_versions WHERE work_id=?").unwrap()
                .query_map([obra], |r| Ok((r.get::<_, String>(0)?, texto(r.get_ref(1)?), r.get::<_, String>(2)?))).unwrap()
                .collect::<rusqlite::Result<Vec<_>>>().unwrap();
            let achados = fantasmas(&versoes, TESTEMUNHAS);
            let salvos: HashMap<String, (String, String)> = c
                .prepare("SELECT chapter_key, state, message FROM work_chapters WHERE work_id=? AND phantom=1").unwrap()
                .query_map([obra], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?)))).unwrap()
                .collect::<rusqlite::Result<_>>().unwrap();
            marcados += salvos.len();
            for (key, (estado, msg)) in &salvos {
                let so = achados.get(key);
                if so.is_some_and(|h| estado != "skipped" || msg.is_empty() || *msg == mensagem(h))
                {
                    iguais += 1;
                } else {
                    println!("obra {obra} {key}: salvo fantasma, calculado {so:?}");
                }
            }
            for (key, h) in &achados {
                if !salvos.contains_key(key) {
                    let estado: String = c
                        .query_row(
                            "SELECT state FROM work_chapters WHERE work_id=? AND chapter_key=?",
                            params![obra, key],
                            |r| r.get(0),
                        )
                        .optional()
                        .unwrap()
                        .unwrap_or_else(|| "sem linha".into());
                    println!(
                        "obra {obra} {key}: calculado fantasma de {h}, não marcado (estado {estado})"
                    );
                }
            }
            // Já marcado pela ponte: rodar de novo não muda nada (desfeito no fim de qualquer jeito).
            let t = c.unchecked_transaction().unwrap();
            assert!(!marcar(&t, obra).unwrap(), "obra {obra} mudou");
            drop(t);
        }
        println!("fantasmas salvos: {marcados}, iguais ao cálculo: {iguais}");
        assert_eq!(iguais, marcados);
    }
}
