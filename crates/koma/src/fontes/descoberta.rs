//! `discoverWorkChapters` (§4.1): originais, a fonte do catálogo, o MangaDex como alternativa e
//! os agregadores, com os registros em `work_source_checks`. Parte F.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use super::mesma_obra::mesma_obra;
use super::sincronizar::{GENERICA, LinhaObra, registrar, tirar_fonte_errada, travar};
use super::titulos::{self, Casamento};
use super::{
    Achado, Agregador, Cancelar, Capitulo, ErroFonte, Ordem, Resultado, catalogo, jump, kuaikan,
    mangadex, mescla, naver, oficial, publicacao, registro,
};
use crate::banco::{agora_ms, iso};
use crate::biblioteca;

/// Tudo o que a descoberta e a sincronização pedem à rede (e a outras partes). `Rede` usa os
/// módulos de verdade; os testes e o exemplo trocam só o que precisam.
pub trait Fontes: Sync {
    /// `catalogMetadata(id)`.
    fn metadados(&self, id: &str, cancelar: &Cancelar) -> Resultado<Value> {
        catalogo::metadados(id, cancelar)
    }
    /// `repository.cache(metadata)`.
    fn guardar(&self, c: &Connection, obra: &Value) -> rusqlite::Result<()> {
        catalogo::guardar(c, obra)
    }
    /// `inspectPublicationSources(metadata)`.
    fn publicacoes(&self, obra: &Value, cancelar: &Cancelar) -> Resultado<Vec<Value>> {
        publicacao::inspecionar(obra, cancelar)
    }
    /// `identifySource(url)`.
    fn identificar(&self, url: &str) -> Resultado<(String, String)> {
        oficial::identificar(url)
    }
    /// `findNaverOriginal(metadata)`.
    fn naver_original(&self, titulos: &[String], cancelar: &Cancelar) -> Resultado<Option<String>> {
        naver::achar_original(titulos, cancelar)
    }
    /// `naverChapters(url, signal, known)` -> `(chapters, total, paid)`.
    fn naver(
        &self,
        url: &str,
        cancelar: &Cancelar,
        conhecidos: &HashSet<String>,
    ) -> Resultado<(Vec<Capitulo>, i64, i64)> {
        naver::capitulos(url, cancelar, conhecidos)
    }
    /// `jumpChapters(url)`.
    fn jump(&self, url: &str, cancelar: &Cancelar) -> Resultado<Vec<Capitulo>> {
        jump::capitulos(url, cancelar)
    }
    /// `kuaikanChapters(url)` -> `(chapters, total)`.
    fn kuaikan(&self, url: &str, cancelar: &Cancelar) -> Resultado<(Vec<Capitulo>, i64)> {
        kuaikan::capitulos(url, cancelar)
    }
    /// `officialIndex(provider, url)` -> `(total, message)`.
    fn indice_oficial(
        &self,
        provedor: &str,
        url: &str,
        cancelar: &Cancelar,
    ) -> Resultado<(Option<i64>, String)> {
        oficial::indice(provedor, url, cancelar)
    }
    /// `customWorkUrl(id)` -> `(name, provider, url)`.
    fn url_da_obra(&self, id: &str) -> Option<(String, String, String)> {
        catalogo::url_da_obra(id)
    }
    /// `catalogChapters(id)`.
    fn capitulos_do_catalogo(&self, id: &str, cancelar: &Cancelar) -> Resultado<Vec<Capitulo>> {
        catalogo::capitulos(id, cancelar)
    }
    /// `catalogWork(id)` do MangaDex.
    fn mangadex_obra(&self, id: &str, cancelar: &Cancelar) -> Resultado<Value> {
        mangadex::obra(id, cancelar)
    }
    /// `findOnMangaDex(titles, signal, work)`.
    fn mangadex_achar(
        &self,
        titulos: &[String],
        cancelar: &Cancelar,
        obra: Option<&Value>,
    ) -> Resultado<Option<Value>> {
        mangadex::achar(titulos, cancelar, obra)
    }
    /// `listSourceChapters(id)`.
    fn mangadex_capitulos(&self, id: &str, cancelar: &Cancelar) -> Resultado<Vec<Capitulo>> {
        mangadex::capitulos(id, cancelar)
    }
    /// `aggregators`.
    fn agregadores(&self) -> Vec<Arc<dyn Agregador>> {
        registro::todos()
    }
}

/// As fontes de verdade.
pub struct Rede;
impl Fontes for Rede {}

/// A lista mesclada que vai para `gravar_capitulos`.
pub fn descobrir(
    banco: &Mutex<Connection>,
    dados: &Path,
    obra: &LinhaObra,
    cancelar: &Cancelar,
) -> Resultado<Vec<Capitulo>> {
    descobrir_com(&Rede, banco, dados, obra, cancelar)
}

/// Os capítulos de `repository.detail(work, user).chapters`, ou erro se a obra sumiu.
pub(crate) fn capitulos_do_detalhe(
    c: &Connection,
    obra: i64,
    usuario: i64,
) -> rusqlite::Result<Vec<Value>> {
    let detalhe = biblioteca::detalhe(c, obra, usuario)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.0.into()))?
        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    Ok(match detalhe.get("chapters") {
        Some(Value::Array(a)) => a.clone(),
        _ => Vec::new(),
    })
}

/// Um capítulo de `detail` como `SourceChapter` para a mescla.
fn do_detalhe(v: &Value) -> Capitulo {
    let texto = |k: &str| match &v[k] {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        x => Some(x.to_string()),
    };
    Capitulo {
        source_id: texto("sourceId").unwrap_or_default(),
        key: texto("key").unwrap_or_default(),
        title: texto("title").unwrap_or_default(),
        number: texto("number"),
        volume: texto("volume"),
        alternatives: None,
        language: texto("language").unwrap_or_default(),
        position: v["position"].as_f64().unwrap_or(0.0),
        page_count: v["pageCount"].as_i64().unwrap_or(0),
        ordem: Ordem::Padrao,
    }
}

/// `new Date(iso).getTime()` para o formato de `toISOString`; outro formato vale `NaN` (`None`).
fn ms_de_iso(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let ok = b.len() == 24
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && b[19] == b'.'
        && b[23] == b'Z';
    if !ok {
        return None;
    }
    let n = |a: usize, z: usize| s.get(a..z)?.parse::<i64>().ok();
    let (ano, mes, dia) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let (h, mi, se, ms) = (n(11, 13)?, n(14, 16)?, n(17, 19)?, n(20, 23)?);
    if !(1..=12).contains(&mes) || !(1..=31).contains(&dia) || h > 23 || mi > 59 || se > 59 {
        return None;
    }
    // Dias desde 1970-01-01 (algoritmo civil de Howard Hinnant).
    let a = if mes <= 2 { ano - 1 } else { ano };
    let era = a.div_euclid(400);
    let ano_da_era = a - era * 400;
    let m = if mes > 2 { mes - 3 } else { mes + 9 };
    let dia_do_ano = (153 * m + 2) / 5 + dia - 1;
    let dia_da_era = ano_da_era * 365 + ano_da_era / 4 - ano_da_era / 100 + dia_do_ano;
    let dias = era * 146_097 + dia_da_era - 719_468;
    Some(((dias * 24 + h) * 60 + mi) * 60_000 + se * 1000 + ms)
}

/// `JSON.stringify`-free leitura de texto de um `Value` (`x || ''`).
fn texto(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or_default().to_string()
}

struct Descoberta<'a> {
    fontes: &'a dyn Fontes,
    banco: &'a Mutex<Connection>,
    dados: &'a Path,
    obra: &'a LinhaObra,
    cancelar: &'a Cancelar,
    metadados: Value,
    ligadas: Vec<(String, String)>,
    conhecidos: HashSet<String>,
    titulos_mudaram: AtomicBool,
    erros: Mutex<Vec<ErroFonte>>,
}

impl Descoberta<'_> {
    /// Um passo no banco, com o guarda solto logo depois.
    fn banco<T>(&self, f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> Resultado<T> {
        f(&mut travar(self.banco)).map_err(|_| ErroFonte::novo(GENERICA))
    }

    /// `record(kind, url, status, message)`.
    fn registrar(&self, kind: &str, url: &str, status: &str, mensagem: &str) -> Resultado<()> {
        self.banco(|c| registrar(c, self.obra.id, kind, url, status, mensagem))
    }

    /// `if (signal.aborted) throw error`: o erro só segue quando a tarefa foi pausada.
    fn parar(&self, erro: ErroFonte) -> Resultado<ErroFonte> {
        if self.cancelar.cancelado() {
            Err(erro)
        } else {
            Ok(erro)
        }
    }

    fn errou(&self, erro: ErroFonte) {
        self.erros
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(erro);
    }

    /// `recentSearch(url)`: sem achar há menos de 5 dias, ou sem resposta há menos de 1 dia.
    fn recente(&self, url: &str) -> Resultado<bool> {
        if self.titulos_mudaram.load(Ordering::SeqCst) {
            return Ok(false);
        }
        let linha: Option<(String, String)> = self.banco(|c| {
            c.query_row(
                "SELECT status,checked_at FROM work_source_checks WHERE work_id=? AND url=?",
                params![self.obra.id, url],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
        })?;
        let Some((status, quando)) = linha else {
            return Ok(false);
        };
        let Some(quando) = ms_de_iso(&quando) else {
            return Ok(false);
        };
        let idade = agora_ms() - quando;
        Ok((status == "not_found" && idade < 5 * 86_400_000)
            || (status == "unavailable" && idade < 86_400_000))
    }

    /// `checked(url)`: a ficha deste link já foi conferida.
    fn conferida(&self, url: &str) -> Resultado<bool> {
        self.banco(|c| {
            c.query_row(
                "SELECT 1 FROM work_source_checks WHERE work_id=? AND kind='identity' AND url=?",
                params![self.obra.id, url],
                |_| Ok(()),
            )
            .optional()
            .map(|r| r.is_some())
        })
    }

    fn ligar(&self, provedor: &str, url: &str) -> Resultado<()> {
        self.banco(|c| {
            c.execute(
                "INSERT OR IGNORE INTO work_catalog_sources(work_id,provider,url) VALUES(?,?,?)",
                params![self.obra.id, provedor, url],
            )
            .map(drop)
        })
    }

    /// `dropWrongSource(url, owns, listed)`: tira o vínculo e apaga as pastas das seções.
    fn tirar(
        &self,
        url: &str,
        possui: impl Fn(&str) -> bool,
        listados: &[Capitulo],
    ) -> Resultado<()> {
        let mut ids: Vec<String> = self
            .conhecidos
            .iter()
            .filter(|id| possui(id))
            .cloned()
            .collect();
        ids.extend(listados.iter().map(|c| c.source_id.clone()));
        let secoes = self.banco(|c| tirar_fonte_errada(c, self.obra.id, url, &ids))?;
        for s in secoes {
            let _ = std::fs::remove_dir_all(self.dados.join("sections").join(s.to_string()));
        }
        Ok(())
    }

    fn atualizar_vinculo(&self, sql: &str, valores: &[&dyn rusqlite::ToSql]) -> Resultado<()> {
        self.banco(|c| c.execute(sql, valores).map(drop))
    }

    /// Os links de publicação originais e os vínculos com editoras conhecidas, por URL.
    fn originais(&self, agregadores: &[Arc<dyn Agregador>]) -> Vec<(String, String)> {
        let mut lista: Vec<(String, String)> = Vec::new();
        let mut por = |provedor: String, url: String| match lista.iter_mut().find(|o| o.1 == url) {
            Some(o) => o.0 = provedor,
            None => lista.push((provedor, url)),
        };
        let links = self
            .metadados
            .get("publicationLinks")
            .and_then(Value::as_array);
        for link in links.into_iter().flatten() {
            if link.get("kind").and_then(Value::as_str) != Some("original") {
                continue;
            }
            // Vínculos sem conector permanecem visíveis nos detalhes.
            if let Some(Ok((p, u))) = link
                .get("url")
                .and_then(Value::as_str)
                .map(|u| self.fontes.identificar(u))
            {
                por(p, u);
            }
        }
        for (p, u) in &self.ligadas {
            if p != "mangadex" && !agregadores.iter().any(|a| a.id() == p) && oficial::conhecido(p)
            {
                por(p.clone(), u.clone());
            }
        }
        lista
    }

    /// Sem original conhecido, a obra coreana é procurada na Naver pelo título original.
    fn procurar_na_naver(&self, originais: &mut Vec<(String, String)>) -> Resultado<()> {
        let coreana = self
            .metadados
            .get("originalLanguage")
            .and_then(Value::as_str)
            == Some("ko");
        if !coreana || originais.iter().any(|o| o.0 == "naver") || self.recente("search:naver")? {
            return Ok(());
        }
        let mut titulos = vec![texto(self.metadados.get("originalTitle"))];
        let apelidos = self.metadados.get("aliases").and_then(Value::as_array);
        titulos.extend(
            apelidos
                .into_iter()
                .flatten()
                .filter(|a| a.get("language").and_then(Value::as_str) == Some("ko"))
                .map(|a| texto(a.get("title"))),
        );
        match self.fontes.naver_original(&titulos, self.cancelar) {
            Ok(Some(url)) => {
                if !originais.iter().any(|o| o.1 == url) {
                    originais.push(("naver".into(), url.clone()));
                } else if let Some(o) = originais.iter_mut().find(|o| o.1 == url) {
                    o.0 = "naver".into();
                }
                self.ligar("naver", &url)
            }
            Ok(None) => self.registrar(
                "original",
                "search:naver",
                "not_found",
                "Naver Webtoon: obra não encontrada pelo título original. Pode ser publicada em outra plataforma (ex.: KakaoPage).",
            ),
            Err(e) => {
                self.parar(e)?;
                self.registrar(
                    "original",
                    "search:naver",
                    "unavailable",
                    "Naver Webtoon: a pesquisa não respondeu.",
                )
            }
        }
    }

    /// Uma publicação original: `(capítulos, quantos, status, mensagem)`.
    fn original(
        &self,
        provedor: &str,
        url: &str,
    ) -> Resultado<(Vec<Capitulo>, i64, &'static str, String)> {
        Ok(match provedor {
            "naver" => {
                let (caps, total, pagos) =
                    self.fontes.naver(url, self.cancelar, &self.conhecidos)?;
                let n = caps.len() as i64;
                let msg = if n + pagos >= total {
                    format!(
                        "Naver: {total} episódios listados; {n} públicos e {pagos} pagos. Coleta apenas das páginas públicas."
                    )
                } else {
                    format!(
                        "Naver: {total} episódios listados; índice consultado até o último episódio já conhecido."
                    )
                };
                (caps, total, "available", msg)
            }
            "jump" => {
                let caps = self.fontes.jump(url, self.cancelar)?;
                let n = caps.len() as i64;
                let msg = format!(
                    "Jump+: {n} episódios consultados. Somente páginas públicas são obtidas."
                );
                (caps, n, "available", msg)
            }
            "kuaikan" => {
                // A prévia do Kuaikan não vira capítulo: só a contagem.
                let (caps, total) = self.fontes.kuaikan(url, self.cancelar)?;
                let msg = format!(
                    "Kuaikan: {} episódios no índice público ({total} declarados). A prévia não é um capítulo completo. A coleta integral exige verificação da fonte.",
                    caps.len()
                );
                (Vec::new(), total, "catalog_only", msg)
            }
            _ => {
                let (total, mut msg) = self.fontes.indice_oficial(provedor, url, self.cancelar)?;
                let n = total.unwrap_or(0);
                let indice = oficial::conectores()
                    .as_array()
                    .and_then(|l| l.iter().find(|c| c["id"] == provedor))
                    .is_some_and(|c| biblioteca::verdade(&c["index"]));
                if provedor == "tencent" {
                    msg = format!("{n} entradas públicas. {msg}");
                }
                (
                    Vec::new(),
                    n,
                    if indice {
                        "catalog_only"
                    } else {
                        "connector_required"
                    },
                    msg,
                )
            }
        })
    }

    fn originais_consultados(
        &self,
        originais: &[(String, String)],
        grupos: &mut Vec<Vec<Capitulo>>,
    ) -> Resultado<()> {
        for (provedor, url) in originais {
            match self.original(provedor, url) {
                Ok((caps, n, status, msg)) => {
                    if !caps.is_empty() {
                        grupos.push(caps);
                    }
                    self.registrar("original", url, status, &msg)?;
                    self.atualizar_vinculo(
                        "UPDATE work_catalog_sources SET status=?,chapter_count=?,message=?,checked_at=? WHERE work_id=? AND url=?",
                        params![status, n, msg, iso(agora_ms()), self.obra.id, url],
                    )?;
                }
                Err(e) => {
                    let e = self.parar(e)?;
                    let msg = e.mensagem.clone();
                    self.errou(e);
                    self.registrar("original", url, "unavailable", &msg)?;
                    self.atualizar_vinculo(
                        "UPDATE work_catalog_sources SET status='unavailable',message=?,checked_at=? WHERE work_id=? AND url=?",
                        params![msg, iso(agora_ms()), self.obra.id, url],
                    )?;
                }
            }
        }
        Ok(())
    }

    /// O MangaDex como alternativa de uma obra de outra fonte; devolve os títulos para a busca
    /// nos agregadores (com os nomes de lá quando achou).
    fn mangadex(
        &self,
        grupos: &mut Vec<Vec<Capitulo>>,
        titulos: Vec<String>,
    ) -> Resultado<Vec<String>> {
        let ligada = self
            .ligadas
            .iter()
            .find(|(p, _)| p == "mangadex")
            .map(|l| l.1.clone());
        let passo = || -> Resultado<Option<(Vec<Capitulo>, Vec<String>)>> {
            let achada = match &ligada {
                Some(url) => {
                    let id = url.rsplit('/').next().unwrap_or_default();
                    let achada = self.fontes.mangadex_obra(id, self.cancelar)?;
                    if self.conferida(url)? {
                        Some(achada)
                    } else if !mesma_obra(&self.metadados, &achada, Casamento::Exato) {
                        // Capítulos do MangaDex não são endereços; nesta obra, só ele os traz.
                        self.tirar(url, |id| !id.starts_with("https://"), &[])?;
                        self.registrar(
                            "alternative",
                            url,
                            "not_found",
                            "MangaDex: a obra ligada era outra com o mesmo nome; ligação desfeita e capítulos dela removidos.",
                        )?;
                        None
                    } else {
                        self.registrar("identity", url, "same", "MangaDex: ficha conferida.")?;
                        Some(achada)
                    }
                }
                None if !self.recente("search:mangadex")? => {
                    let achada = self.fontes.mangadex_achar(
                        &titulos,
                        self.cancelar,
                        Some(&self.metadados),
                    )?;
                    match &achada {
                        Some(a) => {
                            let url =
                                format!("https://mangadex.org/title/{}", texto(a.get("sourceId")));
                            self.ligar("mangadex", &url)?;
                            self.banco(|c| {
                                c.execute(
                                    "DELETE FROM work_source_checks WHERE work_id=? AND url='search:mangadex'",
                                    [self.obra.id],
                                )
                                .map(drop)
                            })?;
                            self.registrar("identity", &url, "same", "MangaDex: ficha conferida.")?;
                        }
                        None => self.registrar(
                            "alternative",
                            "search:mangadex",
                            "not_found",
                            "MangaDex: obra não encontrada pelo título.",
                        )?,
                    }
                    achada
                }
                None => None,
            };
            let Some(achada) = achada else {
                return Ok(None);
            };
            let id = texto(achada.get("sourceId"));
            let caps = self.fontes.mangadex_capitulos(&id, self.cancelar)?;
            self.registrar(
                "alternative",
                &format!("https://mangadex.org/title/{id}"),
                "available",
                &format!("MangaDex: {} capítulos consolidados.", caps.len()),
            )?;
            let mut apelidos: Vec<Value> = self
                .metadados
                .get("aliases")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            apelidos.push(json!({"language": "en", "title": achada.get("title").cloned().unwrap_or(Value::Null)}));
            apelidos.extend(
                achada
                    .get("aliases")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
            );
            let mut com_nomes = self.metadados.clone();
            if let Some(m) = com_nomes.as_object_mut() {
                m.insert("aliases".into(), Value::Array(apelidos));
            }
            Ok(Some((caps, titulos::titulos_de_busca(&com_nomes))))
        };
        match passo() {
            Ok(Some((caps, novos))) => {
                grupos.push(caps);
                Ok(novos)
            }
            Ok(None) => Ok(titulos),
            Err(e) => {
                let e = self.parar(e)?;
                self.registrar(
                    "alternative",
                    ligada.as_deref().unwrap_or("search:mangadex"),
                    "unavailable",
                    &format!("MangaDex: {}", e.mensagem),
                )?;
                Ok(titulos)
            }
        }
    }

    /// Nomes usados na última pesquisa: quando aparecem nomes novos, a pesquisa é refeita.
    fn assinar_titulos(&self, titulos: &[String]) -> Resultado<()> {
        let chave = format!("koma:work-titles:v1:{}", self.obra.id);
        let mut normais: Vec<Vec<u16>> = titulos
            .iter()
            .map(|t| titulos::normalizar(t).encode_utf16().collect())
            .collect();
        // `sort()` do JS compara unidades UTF-16.
        normais.sort();
        let assinatura = normais
            .iter()
            .map(|t| String::from_utf16_lossy(t))
            .collect::<Vec<_>>()
            .join("|");
        let anterior: Option<String> = self.banco(|c| {
            c.query_row("SELECT value FROM kv_store WHERE key=?", [&chave], |r| {
                r.get(0)
            })
            .optional()
        })?;
        self.titulos_mudaram.store(
            anterior.as_deref() != Some(assinatura.as_str()),
            Ordering::SeqCst,
        );
        self.banco(|c| {
            c.execute(
                "INSERT INTO kv_store (key, value, expires_at) VALUES (?, ?, NULL) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![chave, assinatura],
            )
            .map(drop)
        })
    }

    /// `findOnAggregator(connector, titles, signal, work)`.
    fn achar(&self, a: &dyn Agregador, titulos: &[String]) -> Resultado<Option<Achado>> {
        let mut ultimo: Option<ErroFonte> = None;
        for titulo in titulos.iter().take(4) {
            let tentativa = || -> Resultado<Option<Achado>> {
                for achado in a.buscar(titulo, self.cancelar)? {
                    let Some(tipo) = titulos::casamento(&achado.title, titulos) else {
                        continue;
                    };
                    let mut ficha = json!({"title": achado.title});
                    if let Some(r) = a.ficha(&achado.url, self.cancelar) {
                        match r {
                            Ok(f) => ficha = f,
                            Err(e) => {
                                self.parar(e)?;
                            }
                        }
                    }
                    if mesma_obra(&self.metadados, &ficha, tipo) {
                        return Ok(Some(achado));
                    }
                }
                Ok(None)
            };
            match tentativa() {
                Ok(Some(a)) => return Ok(Some(a)),
                Ok(None) => {}
                Err(e) => ultimo = Some(self.parar(e)?),
            }
        }
        ultimo.map_or(Ok(None), Err)
    }

    /// Um link de agregador: confere a ficha uma vez e lê o índice. `None` = era outra obra.
    fn link(&self, a: &dyn Agregador, url: &str) -> Resultado<Option<Vec<Capitulo>>> {
        let (id, nome) = (a.id(), a.nome());
        if a.tem_ficha() && !self.conferida(url)? {
            let ficha = match a.ficha(url, self.cancelar) {
                Some(Ok(f)) => Some(f),
                Some(Err(e)) => {
                    self.parar(e)?;
                    None
                }
                None => None,
            };
            if let Some(f) = &ficha
                && !mesma_obra(&self.metadados, f, Casamento::Exato)
            {
                let listados = a
                    .capitulos(url, self.cancelar, &HashSet::new())
                    .unwrap_or_default();
                self.tirar(url, |s| a.possui(s) && s.starts_with(url), &listados)?;
                self.registrar(
                    "alternative",
                    url,
                    "not_found",
                    &format!("{nome}: a obra ligada era outra com o mesmo nome; ligação desfeita e capítulos dela removidos."),
                )?;
                self.registrar(
                    "alternative",
                    &format!("search:{id}"),
                    "not_found",
                    &format!("{nome}: obra não encontrada pelo título."),
                )?;
                return Ok(None);
            }
            if ficha.is_some() {
                self.registrar(
                    "identity",
                    url,
                    "same",
                    &format!("{nome}: ficha conferida."),
                )?;
            }
        }
        let caps = a.capitulos(url, self.cancelar, &self.conhecidos)?;
        self.atualizar_vinculo(
            "UPDATE work_catalog_sources SET status='available',chapter_count=MAX(chapter_count,?),message='',checked_at=? WHERE work_id=? AND url=?",
            params![caps.len() as i64, iso(agora_ms()), self.obra.id, url],
        )?;
        let nenhuma = if caps.iter().any(|c| !self.conhecidos.contains(&c.source_id)) {
            ""
        } else {
            " (nenhuma nova)"
        };
        self.registrar(
            "alternative",
            url,
            "available",
            &format!(
                "{nome}: {} entradas lidas no índice{nenhuma}. A disponibilidade das páginas é conferida na coleta.",
                caps.len()
            ),
        )?;
        Ok(Some(caps))
    }

    /// Um agregador inteiro (`Err` = a promessa da ponte rejeitada, só com a tarefa pausada).
    fn agregador(
        &self,
        a: &dyn Agregador,
        titulos: &[String],
        principal: &str,
    ) -> Resultado<Vec<Vec<Capitulo>>> {
        let (id, nome) = (a.id(), a.nome());
        let mut links: Vec<String> = self
            .ligadas
            .iter()
            .filter(|(p, u)| p == id && u != principal)
            .map(|l| l.1.clone())
            .collect();
        if links.is_empty() && !self.ligadas.iter().any(|(p, _)| p == id) {
            let busca = format!("search:{id}");
            if self.recente(&busca)? {
                return Ok(Vec::new());
            }
            match self.achar(a, titulos) {
                Ok(None) => {
                    self.registrar(
                        "alternative",
                        &busca,
                        "not_found",
                        &format!("{nome}: obra não encontrada pelo título."),
                    )?;
                    return Ok(Vec::new());
                }
                Ok(Some(achado)) => {
                    self.ligar(id, &achado.url)?;
                    self.banco(|c| {
                        c.execute(
                            "DELETE FROM work_source_checks WHERE work_id=? AND url=?",
                            params![self.obra.id, busca],
                        )
                        .map(drop)
                    })?;
                    if a.tem_ficha() {
                        self.registrar(
                            "identity",
                            &achado.url,
                            "same",
                            &format!("{nome}: ficha conferida."),
                        )?;
                    }
                    links = vec![achado.url];
                }
                Err(e) => {
                    let e = self.parar(e)?;
                    self.registrar(
                        "alternative",
                        &busca,
                        "unavailable",
                        &format!("{nome}: {}", e.mensagem),
                    )?;
                    return Ok(Vec::new());
                }
            }
        }
        let mut achados = Vec::new();
        for url in &links {
            match self.link(a, url) {
                Ok(Some(caps)) => achados.push(caps),
                Ok(None) => {}
                Err(e) => {
                    let e = self.parar(e)?;
                    let msg = e.mensagem.clone();
                    self.errou(e);
                    self.atualizar_vinculo(
                        "UPDATE work_catalog_sources SET status='unavailable',message=?,checked_at=? WHERE work_id=? AND url=?",
                        params![msg, iso(agora_ms()), self.obra.id, url],
                    )?;
                    self.registrar("alternative", url, "unavailable", &msg)?;
                }
            }
        }
        Ok(achados)
    }
}

/// `descobrir` com as fontes dadas.
pub fn descobrir_com(
    fontes: &dyn Fontes,
    banco: &Mutex<Connection>,
    dados: &Path,
    obra: &LinhaObra,
    cancelar: &Cancelar,
) -> Resultado<Vec<Capitulo>> {
    let generica = |_| ErroFonte::novo(GENERICA);
    let (metadados, ligadas, conhecidos) = {
        let c = travar(banco);
        let texto: String = c
            .query_row(
                "SELECT metadata_json FROM works WHERE id=?",
                [obra.id],
                |r| r.get(0),
            )
            .map_err(generica)?;
        let metadados: Value =
            serde_json::from_str(&texto).map_err(|_| ErroFonte::novo(GENERICA))?;
        let ligadas: Vec<(String, String)> = c
            .prepare("SELECT provider,url FROM work_catalog_sources WHERE work_id=?")
            .and_then(|mut s| {
                s.query_map([obra.id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .map_err(generica)?;
        // Capítulos já conhecidos: índices do mais novo ao mais antigo param no primeiro deles.
        let conhecidos: HashSet<String> = c
            .prepare("SELECT source_id FROM work_source_versions WHERE work_id=? UNION SELECT source_id FROM work_chapters WHERE work_id=?")
            .and_then(|mut s| s.query_map([obra.id, obra.id], |r| r.get(0))?.collect())
            .map_err(generica)?;
        (metadados, ligadas, conhecidos)
    };
    let d = Descoberta {
        fontes,
        banco,
        dados,
        obra,
        cancelar,
        metadados,
        ligadas,
        conhecidos,
        titulos_mudaram: AtomicBool::new(false),
        erros: Mutex::new(Vec::new()),
    };
    let agregadores = fontes.agregadores();
    let mut grupos: Vec<Vec<Capitulo>> = Vec::new();

    // A publicação original é consultada antes das alternativas.
    let mut originais = d.originais(&agregadores);
    d.procurar_na_naver(&mut originais)?;
    d.originais_consultados(&originais, &mut grupos)?;

    // Fonte do catálogo onde a obra foi adicionada: MangaDex ou uma fonte personalizada.
    let mangadex = obra.source == "mangadex";
    let proprio = if mangadex {
        None
    } else {
        fontes.url_da_obra(&obra.source_id)
    };
    let url_catalogo = match &proprio {
        Some((_, _, url)) if !url.is_empty() => url.clone(),
        _ if mangadex => format!("https://mangadex.org/title/{}", obra.source_id),
        _ => format!("search:{}", obra.source),
    };
    let nome_catalogo = match &proprio {
        Some((nome, _, _)) if !nome.is_empty() => nome.clone(),
        _ if mangadex => "MangaDex".to_string(),
        _ => obra.source.clone(),
    };
    match fontes.capitulos_do_catalogo(&obra.source_id, cancelar) {
        Ok(caps) => {
            let msg = format!("{nome_catalogo}: {} capítulos consolidados.", caps.len());
            grupos.insert(0, caps);
            d.registrar("alternative", &url_catalogo, "available", &msg)?;
        }
        Err(e) => {
            let e = d.parar(e)?;
            let msg = e.mensagem.clone();
            d.errou(e);
            d.registrar("alternative", &url_catalogo, "unavailable", &msg)?;
        }
    }

    let principal = proprio.map(|p| p.2).unwrap_or_default();
    let mut titulos = titulos::titulos_de_busca(&d.metadados);
    if !mangadex {
        titulos = d.mangadex(&mut grupos, titulos)?;
    }
    d.assinar_titulos(&titulos)?;

    // WEBTOON e as fontes do usuário, em paralelo (cada uma é um site diferente).
    let resultados: Vec<Option<Vec<Vec<Capitulo>>>> = std::thread::scope(|s| {
        let tarefas: Vec<_> = agregadores
            .iter()
            .map(|a| {
                let (d, titulos, principal) = (&d, &titulos, principal.as_str());
                s.spawn(move || d.agregador(a.as_ref(), titulos, principal).ok())
            })
            .collect();
        tarefas
            .into_iter()
            .map(|t| t.join().ok().flatten())
            .collect()
    });
    if cancelar.cancelado() {
        return Err(ErroFonte::pausado());
    }
    grupos.extend(resultados.into_iter().flatten().flatten());
    if grupos.is_empty() {
        let mut erros = d.erros.into_inner().unwrap_or_else(|e| e.into_inner());
        return Err(if erros.is_empty() {
            ErroFonte::retentavel("Nenhuma fonte de capítulos respondeu.")
        } else {
            erros.remove(0)
        });
    }
    let existentes: Vec<Capitulo> = {
        let c = travar(banco);
        capitulos_do_detalhe(&c, obra.id, obra.user_id)
            .map_err(generica)?
            .iter()
            .map(do_detalhe)
            .collect()
    };
    let alvo = obra.target_language.as_deref().unwrap_or("pt-br");
    Ok(mescla::mesclar(
        grupos,
        existentes,
        alvo,
        &registro::rank_da_versao,
    ))
}

/// Fontes e agregador falsos, também usados nos testes de `sincronizar`.
#[cfg(test)]
pub(crate) mod falsas {
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::fontes::Pagina;

    pub(crate) fn cap(source_id: &str, n: &str) -> Capitulo {
        Capitulo {
            source_id: source_id.into(),
            key: format!("chapter:{n}"),
            title: String::new(),
            number: Some(n.into()),
            volume: None,
            alternatives: None,
            language: "en".into(),
            position: n.parse().unwrap(),
            page_count: 0,
            ordem: Ordem::Padrao,
        }
    }

    pub(crate) struct Agregado {
        pub achados: Vec<Achado>,
        pub ficha: Option<Value>,
        pub caps: Vec<Capitulo>,
        pub buscas: AtomicUsize,
    }

    impl Agregado {
        pub(crate) fn novo(
            achados: Vec<Achado>,
            ficha: Option<Value>,
            caps: Vec<Capitulo>,
        ) -> Arc<Self> {
            Arc::new(Agregado {
                achados,
                ficha,
                caps,
                buscas: AtomicUsize::new(0),
            })
        }
    }

    impl Agregador for Agregado {
        fn id(&self) -> &str {
            "falso"
        }
        fn nome(&self) -> &str {
            "Falso"
        }
        fn obra(&self, url: &str) -> bool {
            url.starts_with("https://falso.example/")
        }
        fn possui(&self, id: &str) -> bool {
            self.obra(id)
        }
        fn buscar(&self, _: &str, _: &Cancelar) -> Resultado<Vec<Achado>> {
            self.buscas.fetch_add(1, Ordering::SeqCst);
            Ok(self.achados.clone())
        }
        fn capitulos(
            &self,
            _: &str,
            _: &Cancelar,
            _: &HashSet<String>,
        ) -> Resultado<Vec<Capitulo>> {
            Ok(self.caps.clone())
        }
        fn paginas(&self, _: &str, _: &Cancelar) -> Resultado<Vec<Pagina>> {
            Ok(Vec::new())
        }
        fn ficha(&self, _: &str, _: &Cancelar) -> Option<Resultado<Value>> {
            self.ficha.clone().map(Ok)
        }
        fn tem_ficha(&self) -> bool {
            self.ficha.is_some()
        }
    }

    /// Só o catálogo e os agregadores dados; nada vai à rede.
    pub(crate) struct Falsas {
        pub ficha: Value,
        pub catalogo: Resultado<Vec<Capitulo>>,
        pub agregadores: Vec<Arc<dyn Agregador>>,
    }

    impl Fontes for Falsas {
        fn metadados(&self, _: &str, _: &Cancelar) -> Resultado<Value> {
            Ok(self.ficha.clone())
        }
        fn guardar(&self, _: &Connection, _: &Value) -> rusqlite::Result<()> {
            Ok(())
        }
        fn publicacoes(&self, _: &Value, _: &Cancelar) -> Resultado<Vec<Value>> {
            Ok(Vec::new())
        }
        fn naver_original(&self, _: &[String], _: &Cancelar) -> Resultado<Option<String>> {
            Ok(None)
        }
        fn url_da_obra(&self, _: &str) -> Option<(String, String, String)> {
            None
        }
        fn capitulos_do_catalogo(&self, _: &str, _: &Cancelar) -> Resultado<Vec<Capitulo>> {
            self.catalogo.clone()
        }
        fn mangadex_achar(
            &self,
            _: &[String],
            _: &Cancelar,
            _: Option<&Value>,
        ) -> Resultado<Option<Value>> {
            Ok(None)
        }
        fn agregadores(&self) -> Vec<Arc<dyn Agregador>> {
            self.agregadores.clone()
        }
    }

    /// Usuário 1 e a obra 1 do MangaDex com a ficha dada.
    pub(crate) fn obra(c: &Connection, ficha: &Value) -> LinhaObra {
        c.execute_batch(
            "INSERT INTO users (id,name,email,password_hash,role,created_at,updated_at) VALUES (1,'Teste','test@example.invalid','hash',4,'now','now');",
        )
        .unwrap();
        c.execute(
            "INSERT INTO works (id,user_id,source,source_id,title,metadata_json,created_at,updated_at) VALUES (1,1,'mangadex','x',?,?,'now','now')",
            params![texto(ficha.get("title")), ficha.to_string()],
        )
        .unwrap();
        super::super::sincronizar::ler_obra(c, 1).unwrap().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::falsas::*;
    use super::*;
    use crate::banco::teste::banco;

    fn checagem(c: &Connection, url: &str) -> Option<(String, String, String)> {
        c.query_row(
            "SELECT kind,status,message FROM work_source_checks WHERE work_id=1 AND url=?",
            [url],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .unwrap()
    }

    fn tupla(a: &str, b: &str, c: &str) -> Option<(String, String, String)> {
        Some((a.into(), b.into(), c.into()))
    }

    #[test]
    fn iso_volta_a_milissegundos() {
        for ms in [0, 1_761_344_300_534, 951_782_400_000, 4_102_444_799_999] {
            assert_eq!(ms_de_iso(&iso(ms)), Some(ms), "{ms}");
        }
        assert_eq!(ms_de_iso("2026-12-03"), None);
        assert_eq!(ms_de_iso("2026-13-03T00:00:00.000Z"), None);
    }

    #[test]
    fn agregador_achado_pelo_titulo_e_ligado() {
        let ficha = json!({"title": "Obra de Teste", "originalLanguage": "zh"});
        let c = banco();
        let linha = obra(&c, &ficha);
        let url = "https://falso.example/obra-de-teste/";
        let agregado = Agregado::novo(
            vec![
                Achado {
                    title: "Outra Coisa".into(),
                    url: "https://falso.example/outra/".into(),
                },
                Achado {
                    title: "Obra de Teste".into(),
                    url: url.into(),
                },
            ],
            Some(json!({"title": "Obra de Teste", "originalLanguage": "zh"})),
            vec![
                cap(&format!("{url}c1/"), "1"),
                cap(&format!("{url}c3/"), "3"),
            ],
        );
        let fontes = Falsas {
            ficha,
            catalogo: Ok(vec![cap("uuid-1", "1"), cap("uuid-2", "2")]),
            agregadores: vec![agregado.clone()],
        };
        let banco = Mutex::new(c);
        let caps = descobrir_com(
            &fontes,
            &banco,
            Path::new("/nao/existe"),
            &linha,
            &Cancelar::novo(),
        )
        .unwrap();
        let numeros: Vec<_> = caps.iter().map(|c| c.number.clone().unwrap()).collect();
        assert_eq!(numeros, ["1", "2", "3"]);
        assert_eq!(caps[0].source_id, "uuid-1", "o catálogo vem primeiro");
        assert_eq!(caps[0].alternatives.as_ref().map(Vec::len), Some(1));

        let c = banco.lock().unwrap();
        let ligada: String = c
            .query_row(
                "SELECT url FROM work_catalog_sources WHERE work_id=1 AND provider='falso'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ligada, url);
        assert_eq!(
            checagem(&c, url),
            tupla(
                "alternative",
                "available",
                "Falso: 2 entradas lidas no índice. A disponibilidade das páginas é conferida na coleta."
            )
        );
        let identidade: String = c
            .query_row(
                "SELECT message FROM work_source_checks WHERE kind='identity' AND url=?",
                [url],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(identidade, "Falso: ficha conferida.");
        assert_eq!(
            checagem(&c, "https://mangadex.org/title/x"),
            tupla(
                "alternative",
                "available",
                "MangaDex: 2 capítulos consolidados."
            )
        );
        assert_eq!(checagem(&c, "search:falso"), None);
    }

    #[test]
    fn busca_recente_nao_se_repete() {
        let ficha = json!({"title": "Obra Sumida"});
        let c = banco();
        let linha = obra(&c, &ficha);
        let agregado = Agregado::novo(Vec::new(), None, Vec::new());
        let fontes = Falsas {
            ficha,
            catalogo: Ok(vec![cap("uuid-1", "1")]),
            agregadores: vec![agregado.clone()],
        };
        let banco = Mutex::new(c);
        let rodar = || {
            descobrir_com(
                &fontes,
                &banco,
                Path::new("/nao/existe"),
                &linha,
                &Cancelar::novo(),
            )
            .unwrap()
        };
        rodar();
        assert_eq!(agregado.buscas.load(Ordering::SeqCst), 1);
        assert_eq!(
            checagem(&banco.lock().unwrap(), "search:falso"),
            tupla(
                "alternative",
                "not_found",
                "Falso: obra não encontrada pelo título."
            )
        );
        rodar();
        assert_eq!(
            agregado.buscas.load(Ordering::SeqCst),
            1,
            "não achou há pouco"
        );
        banco
            .lock()
            .unwrap()
            .execute(
                "UPDATE work_source_checks SET checked_at=? WHERE url='search:falso'",
                [iso(agora_ms() - 6 * 86_400_000)],
            )
            .unwrap();
        rodar();
        assert_eq!(agregado.buscas.load(Ordering::SeqCst), 2, "passaram 5 dias");
        // Um nome novo refaz a pesquisa na hora.
        banco
            .lock()
            .unwrap()
            .execute(
                "UPDATE kv_store SET value='outro' WHERE key='koma:work-titles:v1:1'",
                [],
            )
            .unwrap();
        rodar();
        assert_eq!(agregado.buscas.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn ligacao_com_outra_obra_e_desfeita() {
        let ficha = json!({"title": "Mesmo Nome", "originalLanguage": "zh"});
        let c = banco();
        let linha = obra(&c, &ficha);
        let url = "https://falso.example/mesmo-nome/";
        c.execute_batch(&format!(
            "INSERT INTO work_catalog_sources(work_id,provider,url) VALUES (1,'falso','{url}');
             INSERT INTO work_chapters(work_id,chapter_key,source_id,title,language,position,page_count,created_at,updated_at) VALUES (1,'chapter:9','{url}c9/','','en',9,0,'now','now');
             INSERT INTO work_source_versions VALUES (1,'chapter:9','{url}c9/','{{}}');"
        ))
        .unwrap();
        let agregado = Agregado::novo(
            Vec::new(),
            Some(json!({"title": "Mesmo Nome", "originalLanguage": "ja"})),
            vec![cap(&format!("{url}c9/"), "9")],
        );
        let fontes = Falsas {
            ficha,
            catalogo: Ok(vec![cap("uuid-1", "1")]),
            agregadores: vec![agregado],
        };
        let banco = Mutex::new(c);
        let caps = descobrir_com(
            &fontes,
            &banco,
            Path::new("/nao/existe"),
            &linha,
            &Cancelar::novo(),
        )
        .unwrap();
        assert_eq!(caps.len(), 1);
        assert_eq!(caps[0].source_id, "uuid-1");
        let c = banco.lock().unwrap();
        let contar = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(contar("SELECT COUNT(*) FROM work_catalog_sources"), 0);
        assert_eq!(contar("SELECT COUNT(*) FROM work_chapters"), 0);
        assert_eq!(contar("SELECT COUNT(*) FROM work_source_versions"), 0);
        assert_eq!(
            checagem(&c, url),
            tupla(
                "alternative",
                "not_found",
                "Falso: a obra ligada era outra com o mesmo nome; ligação desfeita e capítulos dela removidos."
            )
        );
        assert_eq!(
            checagem(&c, "search:falso"),
            tupla(
                "alternative",
                "not_found",
                "Falso: obra não encontrada pelo título."
            )
        );
    }

    #[test]
    fn sem_resposta_devolve_o_erro_da_fonte() {
        let ficha = json!({"title": "Obra"});
        let c = banco();
        let linha = obra(&c, &ficha);
        let banco = Mutex::new(c);
        let mut fontes = Falsas {
            ficha,
            catalogo: Err(ErroFonte::retentavel("O MangaDex não respondeu.")),
            agregadores: Vec::new(),
        };
        let erro =
            descobrir_com(&fontes, &banco, Path::new("/x"), &linha, &Cancelar::novo()).unwrap_err();
        assert_eq!(erro, ErroFonte::retentavel("O MangaDex não respondeu."));
        assert_eq!(
            checagem(&banco.lock().unwrap(), "https://mangadex.org/title/x"),
            tupla("alternative", "unavailable", "O MangaDex não respondeu.")
        );
        fontes.catalogo = Ok(vec![cap("uuid-1", "1")]);
        let cancelar = Cancelar::novo();
        cancelar.cancelar();
        let erro = descobrir_com(&fontes, &banco, Path::new("/x"), &linha, &cancelar).unwrap_err();
        assert_eq!(erro, ErroFonte::pausado());
    }
}
