//! A fila de leitura e tradução: preparar os capítulos baixados (OCR e tradução em lotes),
//! reler páginas marcadas, a política de erros, os limites do perfil e as revisões depois da
//! última página (falas divididas, visão, sinopse). O ciclo que chama tudo fica em
//! `fontes::trabalho`.

pub mod divididos;
pub mod erros;
pub mod limites;
pub mod marcas;
pub mod preparar;
pub mod releitura;
pub mod sinopse;
pub mod visao;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use rusqlite::Connection;

use crate::desempenho::ritmo::{VAGAS_OCR, ritmo};
use crate::leitura::ordem::{da_direita, ordenar_deteccoes};
use crate::leitura::pagina::Leitor;
use crate::leitura::saida::Deteccao;
use crate::leitura::sessoes::Leitura;
use crate::leitura::{ErroLeitura, Res};
use crate::traducao::{Cancelar, ErroTraducao, Provedores, Resultado, Tradutor};

/// O OCR do processo (o `ocr` único da ponte).
pub fn leitura() -> &'static Leitura {
    static L: OnceLock<Leitura> = OnceLock::new();
    L.get_or_init(Leitura::default)
}

/// O tradutor da fila, criado na primeira chamada.
// shortcut: o app tem o seu próprio `Tradutor` (rotas), com outra fila e outras autorizações;
// passar o mesmo `Arc` aos dois quando o app parar de usar a ponte.
pub fn tradutor(dados: &Path) -> Arc<Tradutor> {
    static T: OnceLock<Arc<Tradutor>> = OnceLock::new();
    T.get_or_init(|| Arc::new(Tradutor::novo(dados, Arc::new(Provedores::novo(dados)))))
        .clone()
}

/// O que a fila pede ao OCR; trocável nos testes.
pub trait Ocr: Sync {
    /// A leitura da preparação: numa vaga, lê, ordena e põe as cores.
    fn ler(&self, capitulo: i64, lingua: &str, bytes: &[u8]) -> Res<Vec<Deteccao>>;
    /// A segunda tentativa nos balões ilegíveis, numa vaga.
    fn recuperar(&self, lingua: &str, bytes: &[u8], deteccoes: Vec<Deteccao>)
    -> Res<Vec<Deteccao>>;
    /// A releitura de `upgradeWorkPage`: lê e ordena numa vaga, as cores fora dela.
    fn reler(&self, lingua: &str, bytes: &[u8]) -> Res<Vec<Deteccao>>;
}

/// O OCR local com os modelos do processo.
pub struct OcrLocal;

impl Ocr for OcrLocal {
    fn ler(&self, capitulo: i64, lingua: &str, bytes: &[u8]) -> Res<Vec<Deteccao>> {
        let s = leitura().sessoes()?;
        Leitor::novo(&s, lingua).ler_na_vaga(capitulo, bytes)
    }

    fn recuperar(
        &self,
        lingua: &str,
        bytes: &[u8],
        deteccoes: Vec<Deteccao>,
    ) -> Res<Vec<Deteccao>> {
        let s = leitura().sessoes()?;
        VAGAS_OCR.com_vaga(ritmo(), || {
            Leitor::novo(&s, lingua).recuperar(bytes, deteccoes)
        })
    }

    fn reler(&self, lingua: &str, bytes: &[u8]) -> Res<Vec<Deteccao>> {
        let s = leitura().sessoes()?;
        let leitor = Leitor::novo(&s, lingua);
        let mut d = VAGAS_OCR.com_vaga(ritmo(), || {
            let mut d = leitor.ler_pagina(bytes)?;
            ordenar_deteccoes(&mut d, da_direita(lingua));
            Ok::<_, ErroLeitura>(d)
        })?;
        leitor.cores_dos_baloes(bytes, &mut d)?;
        Ok(d)
    }
}

/// O que a fila pede ao tradutor; trocável nos testes.
pub trait Traduz: Sync {
    fn traduzir(
        &self,
        textos: &[String],
        origem: &str,
        destino: &str,
        glossario: Option<&str>,
        cancelar: &Cancelar,
    ) -> Result<Resultado, ErroTraducao>;
    /// O tradutor de verdade, para as revisões do capítulo; os falsos dos testes não têm.
    fn real(&self) -> Option<&Tradutor> {
        None
    }
}

impl Traduz for Tradutor {
    fn real(&self) -> Option<&Tradutor> {
        Some(self)
    }

    fn traduzir(
        &self,
        textos: &[String],
        origem: &str,
        destino: &str,
        glossario: Option<&str>,
        cancelar: &Cancelar,
    ) -> Result<Resultado, ErroTraducao> {
        Tradutor::traduzir(self, textos, origem, destino, glossario, cancelar)
    }
}

/// Depois da última página do capítulo (preparo ou releitura): as falas cortadas entre imagens
/// são lidas juntas, e as duvidosas vão para a IA que lê imagem. Falha só vai para o registro;
/// as falas ficam com a tradução que já tinham.
pub fn revisar_capitulo(
    c: &Connection,
    tradutor: &dyn Traduz,
    ocr: &dyn Ocr,
    capitulo: i64,
    lingua: &str,
    cancelar: &Cancelar,
) {
    static JUNTANDO: Mutex<BTreeSet<i64>> = Mutex::new(BTreeSet::new());
    let Some(t) = tradutor.real() else { return };
    if !JUNTANDO
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(capitulo)
    {
        return;
    }
    let ler = |png: &[u8]| ocr.reler(lingua, png).map_err(|e| e.0);
    if let Err(e) = divididos::juntar_divididos(c, t, capitulo, &ler, cancelar) {
        eprintln!(
            "[KOMA] Falas cortadas entre imagens não foram juntadas (capítulo {capitulo}): {e}"
        );
    }
    if let Err(e) = visao::revisar_com_visao(c, t, capitulo, cancelar) {
        eprintln!("[KOMA] Releitura das falas duvidosas pela IA falhou (capítulo {capitulo}): {e}");
    }
    JUNTANDO
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&capitulo);
}

/// Peças falsas para os testes: OCR por função, tradutor que só põe `[pt] ` na frente,
/// transporte falso e biblioteca em arquivo no esquema 30 com um capítulo de leitura gravada.
#[cfg(test)]
pub(crate) mod teste {
    use super::*;
    use serde_json::Map;

    pub struct Prefixo;

    impl Traduz for Prefixo {
        fn traduzir(
            &self,
            textos: &[String],
            _: &str,
            _: &str,
            _: Option<&str>,
            _: &Cancelar,
        ) -> Result<Resultado, ErroTraducao> {
            Ok(Resultado {
                traducoes: textos.iter().map(|t| format!("[pt] {t}")).collect(),
                marcadas: vec![],
                puladas: vec![],
                etapas: vec![],
                versao_prompt: "teste",
            })
        }
    }

    /// Tradutor por função, para os ramos de erro e de revisão.
    pub struct Traducao<F>(pub F);

    impl<F> Traduz for Traducao<F>
    where
        F: Fn(&[String]) -> Result<Resultado, ErroTraducao> + Sync,
    {
        fn traduzir(
            &self,
            textos: &[String],
            _: &str,
            _: &str,
            _: Option<&str>,
            _: &Cancelar,
        ) -> Result<Resultado, ErroTraducao> {
            (self.0)(textos)
        }
    }

    /// OCR por função dos bytes; a recuperação devolve o que recebeu.
    pub struct OcrFalso<F>(pub F);

    impl<F> Ocr for OcrFalso<F>
    where
        F: Fn(&[u8]) -> Vec<Deteccao> + Sync,
    {
        fn ler(&self, _: i64, _: &str, bytes: &[u8]) -> Res<Vec<Deteccao>> {
            Ok((self.0)(bytes))
        }
        fn recuperar(&self, _: &str, _: &[u8], d: Vec<Deteccao>) -> Res<Vec<Deteccao>> {
            Ok(d)
        }
        fn reler(&self, _: &str, bytes: &[u8]) -> Res<Vec<Deteccao>> {
            Ok((self.0)(bytes))
        }
    }

    pub fn det(texto: &str, caixa: [f64; 4]) -> Deteccao {
        Deteccao {
            det_id: 0,
            cls_name: "text".into(),
            conf: 0.9,
            caixa,
            ocr_text: texto.into(),
            ocr_error: String::new(),
            linhas: Some(vec![caixa]),
            background: None,
            foreground: None,
            extras: Map::new(),
        }
    }

    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rusqlite::{Connection, params};
    use serde_json::{Value, json};

    use crate::traducao::json_js::stringify;
    use crate::traducao::{Cancelar, ErroTraducao, Linguas, Perfil, Transporte};

    /// Tradução devolve «T:texto»; leitura por imagem devolve «LIDO» lido e «V:ocr» traduzido.
    #[derive(Default)]
    pub struct Falso {
        pub feitas: AtomicUsize,
    }

    impl Transporte for Falso {
        fn chamar(
            &self,
            _: &Perfil,
            corpo: &Value,
            _: Option<&Linguas>,
            cancelar: &Cancelar,
        ) -> Result<Value, ErroTraducao> {
            if cancelar.cancelado() {
                return Err(ErroTraducao::novo(
                    "cancelled",
                    "Processamento pausado.",
                    499,
                ));
            }
            self.feitas.fetch_add(1, Ordering::SeqCst);
            let conteudo = &corpo["messages"].as_array().unwrap().last().unwrap()["content"];
            let resposta = match conteudo {
                Value::String(s) => {
                    let u: Value = serde_json::from_str(s).unwrap();
                    let l: Vec<Value> = u["lines"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|l| json!({ "id": l["id"], "text": format!("T:{}", l["text"].as_str().unwrap()) }))
                        .collect();
                    json!({ "translations": l })
                }
                _ => {
                    let u: Value =
                        serde_json::from_str(conteudo[0]["text"].as_str().unwrap()).unwrap();
                    let l: Vec<Value> = u["items"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|i| json!({ "id": i["id"], "source": "LIDO", "text": format!("V:{}", i["ocr"].as_str().unwrap()) }))
                        .collect();
                    json!({ "items": l })
                }
            };
            Ok(
                json!({ "choices": [{ "finish_reason": "stop", "message": { "content": stringify(&resposta) } }] }),
            )
        }
    }

    /// Uma biblioteca vazia no esquema 30, numa pasta própria.
    /// A pasta temporária de um teste, apagada no fim.
    pub struct Pasta(pub PathBuf);

    impl std::ops::Deref for Pasta {
        type Target = PathBuf;
        fn deref(&self) -> &PathBuf {
            &self.0
        }
    }

    impl Drop for Pasta {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub fn biblioteca() -> (Pasta, Connection) {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "koma-fila-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let c = Connection::open(dir.join("local.sqlite")).unwrap();
        c.execute_batch(include_str!("../../testes/esquema-30.sql"))
            .unwrap();
        c.execute(
            "INSERT INTO schema_migrations VALUES (30,'storage_restored_at','2026-10-24T22:18:20.534Z')",
            [],
        )
        .unwrap();
        c.execute_batch(
            "INSERT INTO users (id, name, email, password_hash, created_at, updated_at) \
             VALUES (1, 'u', 'u@x', 'x', 'x', 'x');
             INSERT INTO sections (id, user_id, name, created_at, updated_at) VALUES (1, 1, 's', 'x', 'x');",
        )
        .unwrap();
        (Pasta(dir), c)
    }

    /// Tradutor que lê imagem (openrouter com consentimento).
    pub fn ligar_visao(c: &Connection) {
        c.execute(
            "INSERT OR REPLACE INTO kv_store (key, value, expires_at) VALUES ('koma:translation:kpassword:v1', ?, NULL)",
            [r#"{"enabled":true,"translation":{"provider":"openrouter","model":"openrouter/auto","credentialId":""},"review":{"enabled":false,"provider":"mimo","model":"","credentialId":""},"consent":{"google-free":false,"deepl-free":false,"deepseek":false,"mimo":false,"openai":false,"anthropic":false,"zai":false,"openrouter":true,"claude-code":false,"chatgpt-codex":false},"glossary":"","voices":""}"#],
        )
        .unwrap();
    }

    pub fn obra(c: &Connection, meta: &str) -> i64 {
        c.execute(
            "INSERT INTO works (user_id, source, source_id, title, metadata_json, created_at, updated_at) \
             VALUES (1, 'mangadex', ?, 'Obra', ?, 'x', 'x')",
            params![format!("s{}", meta.len()), meta],
        )
        .unwrap();
        c.last_insert_rowid()
    }

    /// Um capítulo em inglês com uma página branca de 200×300 para cada lista de detecções.
    pub fn capitulo(c: &Connection, dir: &std::path::Path, paginas: &[Value]) -> i64 {
        let o = obra(c, "{}");
        c.execute(
            "INSERT INTO work_chapters (work_id, chapter_key, source_id, title, language, position, \
             page_count, created_at, updated_at) VALUES (?, 'c1', 'c1', 'Cap', 'en', 1, ?, 'x', 'x')",
            params![o, paginas.len() as i64],
        )
        .unwrap();
        let cap = c.last_insert_rowid();
        for (n, itens) in paginas.iter().enumerate() {
            let caminho = dir.join(format!("p{n}.png"));
            image::RgbImage::from_pixel(200, 300, image::Rgb([255, 255, 255]))
                .save(&caminho)
                .unwrap();
            c.execute(
                "INSERT INTO section_images (section_id, order_index, original_name, mime, size_bytes, \
                 original_path, created_at, updated_at) VALUES (1, ?, 'p.png', 'image/png', 1, ?, 'x', 'x')",
                params![n as i64, caminho.to_str().unwrap()],
            )
            .unwrap();
            let img = c.last_insert_rowid();
            c.execute(
                "INSERT INTO work_pages (chapter_id, page_index, source_file, image_id, state, ocr_json) \
                 VALUES (?, ?, 'p.png', ?, 'done', ?)",
                params![cap, n as i64, img, stringify(itens)],
            )
            .unwrap();
            for d in itens.as_array().unwrap() {
                let b = &d["box"];
                c.execute(
                    "INSERT INTO section_image_ocr_items (section_image_id, det_id, x1, y1, x2, y2, \
                     ocr_text, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, 'x')",
                    params![
                        img,
                        d["det_id"].as_i64(),
                        b[0].as_i64(),
                        b[1].as_i64(),
                        b[2].as_i64(),
                        b[3].as_i64(),
                        d["ocr_text"].as_str()
                    ],
                )
                .unwrap();
            }
        }
        cap
    }

    /// Uma detecção no formato do `ocr_json`, com as marcas extras.
    pub fn fala(
        det_id: i64,
        texto: &str,
        caixa: [i64; 4],
        linhas: &[[i64; 4]],
        marcas: &[&str],
    ) -> Value {
        let mut d = json!({
            "det_id": det_id, "cls_name": "text_bubble", "conf": 0.9, "box": caixa,
            "ocr_text": texto, "ocr_error": "", "lines": linhas,
        });
        for m in marcas {
            d[*m] = Value::Bool(true);
        }
        d
    }

    /// `(ocr_json, render_stale)` de cada página do capítulo, na ordem.
    pub fn paginas(c: &Connection, cap: i64) -> Vec<(Value, i64)> {
        let mut st = c
            .prepare("SELECT ocr_json, render_stale FROM work_pages WHERE chapter_id=? ORDER BY page_index")
            .unwrap();
        st.query_map([cap], |r| {
            Ok((
                serde_json::from_str(&r.get::<_, String>(0)?).unwrap(),
                r.get(1)?,
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    /// `(ocr_text, translated_text)` dos itens gravados, por página e `det_id`.
    pub fn itens(c: &Connection) -> Vec<(String, String)> {
        let mut st = c
            .prepare("SELECT ocr_text, translated_text FROM section_image_ocr_items ORDER BY section_image_id, det_id")
            .unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}
