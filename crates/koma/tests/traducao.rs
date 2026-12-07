//! Camada A da paridade da tradução (spec-translation §6.2): o motor em Rust contra os goldens que
//! a implementação anterior gravou (`tests/traducao/goldens.json`, dados fixos de referência).
//! Corpo de cada pedido, ordem das chamadas, idiomas, chaves de checkpoint, resultado e erros têm
//! de ser iguais byte a byte.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use koma::traducao::json_js::stringify;
use koma::traducao::motor::{LidoNaImagem, Limites, Recorte, estimar_tokens};
use koma::traducao::{
    Cancelar, ErroTraducao, Linguas, Perfil, Resultado, Tradutor, Transporte, linguas, nomes,
};
use rusqlite::Connection;
use serde_json::{Value, json};

const CHAVE_CONFIG: &str = "koma:translation:kpassword:v1";

fn goldens() -> &'static Value {
    static G: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    G.get_or_init(|| serde_json::from_str(include_str!("traducao/goldens.json")).unwrap())
}

/// Uma biblioteca vazia no esquema 30, numa pasta própria dentro do diretório de testes do cargo.
fn biblioteca(nome: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let limpo: String = nome
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "traducao-{}-{}-{limpo}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let c = Connection::open(dir.join("local.sqlite")).unwrap();
    c.execute_batch(include_str!("../testes/esquema-30.sql"))
        .unwrap();
    c.execute(
        "INSERT INTO schema_migrations VALUES (30,'storage_restored_at','2026-10-24T22:18:20.534Z')",
        [],
    )
    .unwrap();
    dir
}

fn guardar_config(dados: &Path, texto: &str) {
    let c = Connection::open(dados.join("local.sqlite")).unwrap();
    c.execute(
        "INSERT OR REPLACE INTO kv_store (key, value, expires_at) VALUES (?, ?, NULL)",
        [CHAVE_CONFIG, texto],
    )
    .unwrap();
}

fn texto(v: &Value) -> String {
    v.as_str().unwrap().to_string()
}

/// Corpo do golden com os prompts de sistema («S<n>») de volta no lugar.
fn expandir(corpo: &str) -> String {
    let sistemas = goldens()["sistemas"].as_array().unwrap();
    let mut saida = corpo.to_string();
    for (n, s) in sistemas.iter().enumerate().rev() {
        saida = saida.replace(&format!("«S{n}»"), s.as_str().unwrap());
    }
    saida
}

fn perfil_json(p: &Perfil) -> Value {
    json!({ "provider": p.provedor, "model": p.modelo, "credentialId": p.credencial })
}

fn linguas_json(l: Option<&Linguas>) -> Value {
    l.map_or(
        Value::Null,
        |l| json!({ "source": l.origem, "target": l.destino }),
    )
}

fn erro_json(e: &ErroTraducao) -> Value {
    json!({ "code": e.codigo, "message": e.mensagem, "status": e.status })
}

fn ids_do_corpo(corpo: &Value) -> Vec<u64> {
    let msgs = corpo["messages"].as_array().unwrap();
    let usuario: Value =
        serde_json::from_str(msgs.last().unwrap()["content"].as_str().unwrap()).unwrap();
    usuario["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["id"].as_u64().unwrap())
        .collect()
}

/// Transporte falso: confere cada pedido contra o golden e devolve a resposta gravada.
struct Falso {
    dados: PathBuf,
    caso: String,
    esperadas: Vec<Value>,
    feitas: AtomicUsize,
    mudar: Option<(usize, String)>,
    so_cortes: bool,
}

impl Transporte for Falso {
    fn chamar(
        &self,
        perfil: &Perfil,
        corpo: &Value,
        linguas: Option<&Linguas>,
        _cancelar: &Cancelar,
    ) -> Result<Value, ErroTraducao> {
        let n = self.feitas.fetch_add(1, Ordering::SeqCst);
        let caso = &self.caso;
        let esperada = self
            .esperadas
            .get(n)
            .unwrap_or_else(|| panic!("{caso}: chamada {n} a mais"));
        if self.so_cortes {
            let ids = ids_do_corpo(corpo);
            let teto = corpo
                .get("max_tokens")
                .or(corpo.get("max_completion_tokens"));
            assert_eq!(
                json!([ids[0], ids[ids.len() - 1]]),
                esperada["ids"],
                "{caso}: lote {n}"
            );
            assert_eq!(teto, Some(&esperada["maxTokens"]), "{caso}: max_tokens {n}");
            let linhas: Vec<Value> = ids
                .iter()
                .map(|i| json!({ "id": i, "text": "x" }))
                .collect();
            let conteudo = stringify(&json!({ "translations": linhas }));
            return Ok(
                json!({ "choices": [{ "finish_reason": "stop", "message": { "content": conteudo } }] }),
            );
        }
        // O JS passa o objeto `review` inteiro; `enabled` não chega ao transporte em Rust.
        let mut perfil_esperado = esperada["perfil"].clone();
        perfil_esperado.as_object_mut().unwrap().remove("enabled");
        assert_eq!(perfil_json(perfil), perfil_esperado, "{caso}: perfil {n}");
        assert_eq!(
            stringify(corpo),
            expandir(esperada["corpo"].as_str().unwrap()),
            "{caso}: corpo {n}"
        );
        assert_eq!(
            linguas_json(linguas),
            esperada["linguas"],
            "{caso}: idiomas {n}"
        );
        if let Some((depois, config)) = &self.mudar
            && *depois == n
        {
            guardar_config(&self.dados, config);
        }
        if let Some(e) = esperada.get("erro") {
            let status = e["status"].as_u64().unwrap() as u16;
            return Err(ErroTraducao::novo(
                e["code"].as_str().unwrap(),
                e["message"].as_str().unwrap(),
                status,
            ));
        }
        if esperada.get("falha").is_some() {
            return Err(ErroTraducao::novo("provider_failed", "rede caiu", 502));
        }
        Ok(esperada["resposta"].clone())
    }
}

fn resultado_json(r: &Resultado) -> Value {
    let passos: Vec<Value> = r
        .etapas
        .iter()
        .map(|p| {
            let mut p = p.clone();
            p.as_object_mut().unwrap().remove("durationMs");
            p
        })
        .collect();
    json!({
        "translations": r.traducoes,
        "flagged": r.marcadas,
        "skipped": r.puladas,
        "steps": passos,
        "promptVersion": r.versao_prompt,
    })
}

fn checkpoints(dados: &Path) -> Vec<(String, String)> {
    let c = Connection::open(dados.join("local.sqlite")).unwrap();
    let mut q = c
        .prepare("SELECT cache_key, result_json FROM translation_checkpoints ORDER BY cache_key")
        .unwrap();
    q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Os textos dos casos de corte (grandes demais para o golden), com a mesma fórmula do gerador.
fn textos_do_caso(caso: &Value) -> Vec<String> {
    if let Some(t) = caso.get("textos").filter(|t| !t.is_null()) {
        return t.as_array().unwrap().iter().map(texto).collect();
    }
    match caso["nome"].as_str().unwrap() {
        "cortes cjk 300 falas" => (0..300).map(|i| "가".repeat(20 + (i * 37) % 380)).collect(),
        "cortes ascii 300 falas" => (0..300).map(|i| "a".repeat(60 + (i * 53) % 1140)).collect(),
        "tokens de saída no teto" => (0..4).map(|_| "가".repeat(4999)).collect(),
        outro => panic!("caso sem textos: {outro}"),
    }
}

#[test]
fn motor_igual_ao_golden() {
    let casos = goldens()["motor"].as_array().unwrap();
    for caso in casos {
        let nome = caso["nome"].as_str().unwrap();
        let dados = biblioteca(nome);
        guardar_config(&dados, caso["guardado"].as_str().unwrap());
        // A leitura das preferências guardadas é a mesma da versão anterior do KOMA (base da assinatura).
        let lido = koma::configuracoes::traducao(&koma::banco::abrir(&dados).unwrap()).unwrap();
        assert_eq!(
            stringify(&lido),
            caso["lido"].as_str().unwrap(),
            "{nome}: preferências"
        );
        let so_cortes = caso.get("checkpoints").is_none_or(Value::is_null);
        let falso = Arc::new(Falso {
            dados: dados.clone(),
            caso: nome.into(),
            esperadas: caso["chamadas"].as_array().unwrap().clone(),
            feitas: AtomicUsize::new(0),
            mudar: caso.get("mudar").filter(|m| !m.is_null()).map(|m| {
                (
                    m["depoisDaChamada"].as_u64().unwrap() as usize,
                    texto(&m["guardado"]),
                )
            }),
            so_cortes,
        });
        let mut tradutor = Tradutor::novo(&dados, falso.clone());
        if let Some(l) = caso.get("limites").filter(|l| !l.is_null()) {
            tradutor = tradutor.com_limites(Limites {
                max_linhas: l["maxLines"].as_u64().unwrap() as usize,
                tokens_contexto: l["contextTokens"].as_u64().unwrap() as usize,
            });
        }
        let textos = textos_do_caso(caso);
        let glossario = caso.get("glossario").and_then(Value::as_str);
        let origem = caso["origem"].as_str().unwrap();
        let destino = caso["destino"].as_str().unwrap();
        for rodada in ["primeira", "segunda"] {
            let esperado = &caso[rodada];
            if esperado.is_null() {
                continue;
            }
            let antes = falso.feitas.load(Ordering::SeqCst);
            let r = tradutor.traduzir(&textos, origem, destino, glossario, &Cancelar::novo());
            let feitas = falso.feitas.load(Ordering::SeqCst) - antes;
            assert_eq!(
                feitas as u64,
                esperado["chamadas"].as_u64().unwrap(),
                "{nome}: chamadas na {rodada}"
            );
            match (&r, esperado.get("erro")) {
                (Err(e), Some(erro)) => assert_eq!(&erro_json(e), erro, "{nome}: erro"),
                (Ok(r), None) if so_cortes => assert_eq!(r.traducoes.len(), textos.len()),
                (Ok(r), None) => assert_eq!(
                    stringify(&resultado_json(r)),
                    stringify(&esperado["resultado"]),
                    "{nome}: resultado na {rodada}"
                ),
                _ => panic!("{nome}: esperado {esperado}, veio {r:?}"),
            }
        }
        if !so_cortes {
            let mut esperados: Vec<(String, String)> = caso["checkpoints"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| (texto(&p[0]), texto(&p[1])))
                .collect();
            esperados.sort();
            assert_eq!(checkpoints(&dados), esperados, "{nome}: checkpoints");
        }
        let _ = std::fs::remove_dir_all(&dados);
    }
}

#[test]
fn leitura_de_imagens_igual_ao_golden() {
    let visao = &goldens()["visao"];
    let itens: Vec<Recorte> = visao["itens"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| Recorte {
            png: i["png"]
                .as_array()
                .unwrap()
                .iter()
                .map(|b| b.as_u64().unwrap() as u8)
                .collect(),
            ocr: texto(&i["ocr"]),
        })
        .collect();
    for caso in visao["casos"].as_array().unwrap() {
        let nome = caso["nome"].as_str().unwrap();
        let dados = biblioteca(nome);
        guardar_config(&dados, caso["guardado"].as_str().unwrap());
        let chamadas = caso["chamadas"].as_array().unwrap();
        // A resposta de cada chamada é a do caso; o falso confere o corpo.
        let esperadas: Vec<Value> = chamadas
            .iter()
            .map(|c| {
                let mut c = c.clone();
                c["resposta"] = caso["resposta"].clone();
                c
            })
            .collect();
        let falso = Arc::new(Falso {
            dados: dados.clone(),
            caso: nome.into(),
            esperadas,
            feitas: AtomicUsize::new(0),
            mudar: None,
            so_cortes: false,
        });
        let tradutor = Tradutor::novo(&dados, falso.clone());
        let lista: &[Recorte] = if nome == "sem itens" { &[] } else { &itens };
        let glossario = if nome == "openrouter" {
            "Nomes: Radios"
        } else {
            ""
        };
        let r = tradutor.ler_imagens(lista, "en", "PT", glossario, &Cancelar::novo());
        assert_eq!(
            falso.feitas.load(Ordering::SeqCst),
            chamadas.len(),
            "{nome}"
        );
        let obtido = match r {
            Err(_) => json!("erro"),
            Ok(None) => Value::Null,
            Ok(Some(v)) => Value::Array(
                v.iter()
                    .map(
                        |LidoNaImagem {
                             origem,
                             texto,
                             pular,
                         }| {
                            json!({ "source": origem, "text": texto, "skip": pular })
                        },
                    )
                    .collect(),
            ),
        };
        assert_eq!(obtido, caso["resultado"], "{nome}");
        let _ = std::fs::remove_dir_all(&dados);
    }
}

#[test]
fn tabelas_iguais_ao_golden() {
    let t = &goldens()["tabelas"];
    for par in t["estimateTokens"].as_array().unwrap() {
        assert_eq!(
            estimar_tokens(par[0].as_str().unwrap()) as u64,
            par[1].as_u64().unwrap(),
            "{par}"
        );
    }
    for par in t["targetInfo"].as_array().unwrap() {
        let d = linguas::destino_info(par[0].as_str().unwrap());
        let obtido =
            json!({ "code": d.codigo, "name": d.nome, "short": d.curto, "prompt": d.prompt });
        assert_eq!(obtido, par[1], "{par}");
    }
    for par in t["origem"].as_array().unwrap() {
        assert_eq!(
            linguas::origem_valida(par[0].as_str().unwrap()),
            par[1].as_bool().unwrap(),
            "{par}"
        );
    }
    let pares = |v: &Value| -> Vec<(String, String)> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|p| (texto(&p["source"]), texto(&p["translation"])))
            .collect()
    };
    let colhidos: Vec<Value> = nomes::colher_nomes(&pares(&t["harvestNames"]["pares"]))
        .into_iter()
        .map(|(n, q)| json!([n, q]))
        .collect();
    assert_eq!(Value::Array(colhidos), t["harvestNames"]["nomes"]);
    for linha in t["changedTerm"].as_array().unwrap() {
        let obtido = nomes::termo_trocado(linha[0].as_str().unwrap(), linha[1].as_str().unwrap())
            .map_or(Value::Null, |(a, d)| json!({ "before": a, "after": d }));
        assert_eq!(obtido, linha[2], "{linha}");
    }
    let g = &t["glossario"];
    let dados = biblioteca("glossario");
    let c = koma::banco::abrir(&dados).unwrap();
    for lote in g["lembrados"].as_array().unwrap() {
        nomes::lembrar_nomes(&c, 7, &pares(lote)).unwrap();
    }
    c.execute(
        "INSERT INTO kv_store VALUES ('koma:work-corrections:v1:7', ?, NULL)",
        [g["correcoes"].as_str().unwrap()],
    )
    .unwrap();
    let guardado: String = c
        .query_row(
            "SELECT value FROM kv_store WHERE key='koma:work-names:v1:7'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(guardado, g["nomes"].as_str().unwrap());
    assert_eq!(
        nomes::glossario_da_obra(&c, 7).unwrap(),
        g["texto"].as_str().unwrap()
    );
    drop(c);
    let _ = std::fs::remove_dir_all(&dados);
    for par in t["stringify"].as_array().unwrap() {
        let entrada = par[0].as_str().unwrap();
        let mut valor: Value = serde_json::from_str(entrada).unwrap();
        // shortcut: o serde_json daqui lê sem `float_roundtrip` e erra o último dígito de
        // 123456789012345680000; a linha só de números é lida com o parse exato da biblioteca
        // padrão, e a formatação continua conferida. Ligar a feature resolve (fora deste lote).
        if entrada.starts_with("[1234567890") {
            valor = entrada
                .trim_matches(['[', ']'])
                .split(',')
                .map(|n| json!(n.trim().parse::<f64>().unwrap()))
                .collect();
        }
        assert_eq!(stringify(&valor), par[1].as_str().unwrap(), "{par}");
    }
}

/// Transporte que segura a primeira chamada até o teste soltar.
struct Preso {
    chegou: Mutex<Option<mpsc::Sender<()>>>,
    soltar: Mutex<mpsc::Receiver<()>>,
}

impl Transporte for Preso {
    fn chamar(
        &self,
        _: &Perfil,
        corpo: &Value,
        _: Option<&Linguas>,
        _: &Cancelar,
    ) -> Result<Value, ErroTraducao> {
        if let Some(avisar) = self.chegou.lock().unwrap().take() {
            avisar.send(()).unwrap();
            self.soltar.lock().unwrap().recv().unwrap();
        }
        let linhas: Vec<Value> = ids_do_corpo(corpo)
            .iter()
            .map(|i| json!({ "id": i, "text": "ok" }))
            .collect();
        let conteudo = stringify(&json!({ "translations": linhas }));
        Ok(json!({ "choices": [{ "finish_reason": "stop", "message": { "content": conteudo } }] }))
    }
}

#[test]
fn fila_recusa_a_trigesima_terceira() {
    let caso = goldens()["motor"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["nome"] == "provedor deepseek sem revisão")
        .unwrap();
    let dados = biblioteca("fila");
    guardar_config(&dados, caso["guardado"].as_str().unwrap());
    let (avisar, chegou) = mpsc::channel();
    let (soltar, preso) = mpsc::channel();
    let tradutor = Arc::new(Tradutor::novo(
        &dados,
        Arc::new(Preso {
            chegou: Mutex::new(Some(avisar)),
            soltar: Mutex::new(preso),
        }),
    ));
    let rodar = |t: Arc<Tradutor>, i: usize| {
        std::thread::spawn(move || {
            t.traduzir(
                &[format!("fala {i}")],
                "en",
                "pt-br",
                None,
                &Cancelar::novo(),
            )
        })
    };
    let mut fios = vec![rodar(tradutor.clone(), 0)];
    chegou.recv_timeout(Duration::from_secs(10)).unwrap();
    fios.extend((1..32).map(|i| rodar(tradutor.clone(), i)));
    // Dá tempo para as 31 entrarem na fila atrás da primeira, presa no transporte.
    std::thread::sleep(Duration::from_millis(500));
    let (resposta, recebida) = mpsc::channel();
    let ultimo = tradutor.clone();
    let fio = std::thread::spawn(move || {
        let r = ultimo.traduzir(&["x".into()], "en", "pt-br", None, &Cancelar::novo());
        resposta.send(r.err()).unwrap();
    });
    let erro = recebida.recv_timeout(Duration::from_secs(5));
    soltar.send(()).unwrap();
    for f in fios {
        assert!(f.join().unwrap().is_ok());
    }
    fio.join().unwrap();
    let e = erro
        .expect("a 33ª ficou presa na fila")
        .expect("translation_busy");
    assert_eq!(e.codigo, "translation_busy");
    assert_eq!(e.status, 429);
    let _ = std::fs::remove_dir_all(&dados);
}

/// Transporte da camada B: não deve ser chamado num acerto de checkpoint; num erro, só conta.
struct SemRede(AtomicUsize);

impl Transporte for SemRede {
    fn chamar(
        &self,
        _: &Perfil,
        _: &Value,
        _: Option<&Linguas>,
        _: &Cancelar,
    ) -> Result<Value, ErroTraducao> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(ErroTraducao::novo(
            "provider_failed",
            "sem rede no teste",
            502,
        ))
    }
}

/// A biblioteca de teste do projeto (fora do git), se existir nesta máquina.
fn biblioteca_de_teste() -> Option<PathBuf> {
    let raiz = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../biblioteca-teste");
    let casa =
        std::env::var_os("HOME").map(|h| Path::new(&h).join("Projetos/KOMA-Rust/biblioteca-teste"));
    [Some(raiz), casa]
        .into_iter()
        .flatten()
        .find(|p| p.join("fixtures/translation-reference.json").is_file())
}

/// Camada B (§6.3), invertida pela D-010: com as instruções próprias deste projeto, as chaves
/// recalculadas em Rust já não acham os checkpoints que a versão anterior do KOMA gravou na biblioteca de teste
/// (as falas são traduzidas de novo), e um acerto, se houvesse, não chamaria o transporte.
/// A fixture sai de `tests/traducao/referencia.py`; sem ela (CI), o teste só avisa e passa.
#[test]
fn checkpoints_da_biblioteca_de_teste() {
    let Some(origem) = biblioteca_de_teste() else {
        eprintln!("camada B pulada: biblioteca-teste/fixtures/translation-reference.json ausente");
        return;
    };
    let fixture: Value = serde_json::from_slice(
        &std::fs::read(origem.join("fixtures/translation-reference.json")).unwrap(),
    )
    .unwrap();
    // Cópia da biblioteca (com o WAL) lida só para leitura; a original nunca é aberta para escrita.
    let dados = biblioteca("camada-b");
    std::fs::remove_file(dados.join("local.sqlite")).unwrap();
    let url = format!("file:{}?mode=ro", origem.join("local.sqlite").display());
    let ro = Connection::open_with_flags(
        url,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )
    .unwrap();
    ro.execute(
        "VACUUM INTO ?",
        [dados.join("local.sqlite").to_str().unwrap()],
    )
    .unwrap();
    drop(ro);
    let c = koma::banco::abrir(&dados).unwrap();
    // A assinatura guardada só entra no hash; nada dela é impresso.
    let guardada: String = c
        .query_row(
            "SELECT value FROM kv_store WHERE key=?",
            [CHAVE_CONFIG],
            |r| r.get(0),
        )
        .unwrap();
    let google = goldens()["motor"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["nome"] == "provedor google-free")
        .unwrap()["guardado"]
        .as_str()
        .unwrap()
        .to_string();
    let transporte = Arc::new(SemRede(AtomicUsize::new(0)));
    let tradutor = Tradutor::novo(&dados, transporte.clone());

    // Cada grupo de textos é tentado com o glossário da obra vazio e com o atual.
    let tentar = |textos: &[String], lingua: &str, obra: i64| -> Option<Resultado> {
        let atual = nomes::glossario_da_obra(&c, obra).unwrap();
        for glossario in ["", atual.as_str()] {
            let antes = transporte.0.load(Ordering::SeqCst);
            let r = tradutor.traduzir(textos, lingua, "pt-br", Some(glossario), &Cancelar::novo());
            let chamou = transporte.0.load(Ordering::SeqCst) > antes;
            if let Ok(r) = r {
                assert!(!chamou, "um acerto não chama o transporte");
                return Some(r);
            }
        }
        None
    };

    let mut relatorio = Vec::new();
    let mut acertos_total = 0;
    for (rotulo, config) in [("guardada", &guardada), ("google", &google)] {
        c.execute(
            "INSERT OR REPLACE INTO kv_store (key, value, expires_at) VALUES (?, ?, NULL)",
            [CHAVE_CONFIG, config.as_str()],
        )
        .unwrap();
        let (mut acertos, mut diferentes) = (0, 0);
        let lotes = fixture["lotes"].as_array().unwrap();
        for lote in lotes {
            let textos: Vec<String> = lote["texts"]
                .as_array()
                .unwrap()
                .iter()
                .map(texto)
                .collect();
            let Some(r) = tentar(
                &textos,
                lote["language"].as_str().unwrap(),
                lote["work_id"].as_i64().unwrap(),
            ) else {
                continue;
            };
            acertos += 1;
            let iguais = lote["lines"].as_array().unwrap().iter().all(|l| {
                r.traducoes
                    .get(l["id"].as_u64().unwrap() as usize)
                    .map(String::as_str)
                    == l["text"].as_str()
            });
            diferentes += usize::from(!iguais);
        }
        // Agrupamentos do conjunto de referência: página por página e páginas seguidas do mesmo
        // capítulo até 250 falas (o `translateBatch` sem metades de baixo nem marcas d'água).
        let paginas = fixture["paginas"].as_array().unwrap();
        let falas = |p: &Value| -> Vec<String> {
            p["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["ocr_text"].as_str().unwrap().trim().to_string())
                .filter(|t| !t.is_empty())
                .collect()
        };
        let mut por_pagina = 0;
        for p in paginas {
            let obra = p["work_id"].as_i64().unwrap();
            por_pagina +=
                usize::from(tentar(&falas(p), p["language"].as_str().unwrap(), obra).is_some());
        }
        let mut por_lote = 0;
        let mut grupo: Vec<String> = Vec::new();
        for (n, p) in paginas.iter().enumerate() {
            grupo.extend(falas(p));
            let fim = paginas
                .get(n + 1)
                .is_none_or(|q| q["chapter_id"] != p["chapter_id"]);
            if grupo.len() >= 250 || fim {
                let obra = p["work_id"].as_i64().unwrap();
                por_lote +=
                    usize::from(tentar(&grupo, p["language"].as_str().unwrap(), obra).is_some());
                grupo.clear();
            }
        }
        assert_eq!(diferentes, 0, "acertos com conteúdo diferente ({rotulo})");
        acertos_total += acertos + por_pagina + por_lote;
        relatorio.push(format!(
            "{rotulo}: {acertos}/{} lotes, {por_pagina}/{} páginas, {por_lote} grupos de páginas",
            lotes.len(),
            paginas.len()
        ));
    }
    eprintln!("camada B: {}", relatorio.join("; "));
    assert_eq!(
        acertos_total, 0,
        "checkpoint com as instruções antigas reencontrado: {relatorio:?}"
    );
    drop(c);
    let _ = std::fs::remove_dir_all(&dados);
}
