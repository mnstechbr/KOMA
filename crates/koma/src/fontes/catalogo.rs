//! Catálogo: busca em todas as fontes, ficha guardada (`catalog_cache`), capítulos e capa de uma
//! obra do catálogo, destaques. `catalog.ts` e `service.ts` da ponte (§3.12). Parte E.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, ScopedJoinHandle};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};

use super::madara::{Madara, fatia};
use super::mangadex::{self, ordenar_js};
use super::titulos::{self, aparar, espaco, normalizar, pontuacao, tamanho};
use super::{
    Achado, Agregador, Cancelar, Capitulo, Codigo, ErroFonte, Resultado, mesma_obra, rede,
    registro, usuario,
};
use crate::banco::{agora_ms, iso};
use crate::biblioteca::verdade;

/// O que a rota mostra quando a falha não é da fonte (`sourceFailure`, status 502).
pub(crate) const GENERICO: &str = "Não foi possível consultar a fonte agora. Tente novamente.";

fn generico<E>(_: E) -> ErroFonte {
    ErroFonte::retentavel(GENERICO)
}

fn travar(banco: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    banco.lock().unwrap_or_else(|e| e.into_inner())
}

fn texto<'a>(v: &'a Value, chave: &str) -> Option<&'a str> {
    v.get(chave).and_then(Value::as_str)
}

/// `CUSTOM_ID`: `^[a-z0-9-]{1,40}:[a-z0-9-]{1,180}$`.
fn id_personalizado(valor: &str) -> bool {
    let Some((site, obra)) = valor.split_once(':') else {
        return false;
    };
    let parte = |s: &str, max: usize| {
        !s.is_empty()
            && s.len() <= max
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    parte(site, 40) && parte(obra, 180)
}

/// `validateCatalogId(v)`: id personalizado (`site:slug`) ou id do MangaDex.
pub fn validar_id(valor: &str) -> Resultado<String> {
    if id_personalizado(valor) {
        return Ok(valor.to_string());
    }
    mangadex::id(valor)
}

/// `catalogFor(id)`: o catálogo do site antes do `:`.
fn catalogo_de(id: &str) -> Option<Arc<Madara>> {
    let prefixo = id.split_once(':')?.0;
    usuario::catalogos()
        .into_iter()
        .find(|c| c.site.id == prefixo)
}

fn catalogo_personalizado(id: &str) -> Resultado<Arc<Madara>> {
    catalogo_de(id).ok_or_else(|| {
        ErroFonte::novo("A fonte desta obra não está mais nas suas fontes personalizadas.")
    })
}

fn slug<'a>(catalogo: &Madara, id: &'a str) -> &'a str {
    id.get(catalogo.site.id.len() + 1..).unwrap_or_default()
}

/// `customWorkUrl(id)`: `(name, provider, url)` da obra num site do usuário, ou `None`.
pub fn url_da_obra(id: &str) -> Option<(String, String, String)> {
    if !id_personalizado(id) {
        return None;
    }
    let c = catalogo_de(id)?;
    Some((
        c.site.name.clone(),
        c.site.id.clone(),
        c.url_da_obra(slug(&c, id)),
    ))
}

/// `catalogMetadata(id)`.
pub fn metadados(id: &str, cancelar: &Cancelar) -> Resultado<Value> {
    validar_id(id)?;
    if id_personalizado(id) {
        catalogo_personalizado(id)?.obra_do_catalogo(id, cancelar)
    } else {
        mangadex::obra(id, cancelar)
    }
}

/// `catalogChapters(id)`.
pub fn capitulos(id: &str, cancelar: &Cancelar) -> Resultado<Vec<Capitulo>> {
    validar_id(id)?;
    if !id_personalizado(id) {
        return mangadex::capitulos(id, cancelar);
    }
    let c = catalogo_personalizado(id)?;
    c.capitulos(&c.url_da_obra(slug(&c, id)), cancelar, &HashSet::new())
}

type Busca<'a, T> = Box<dyn Fn(&str, &Cancelar) -> Resultado<Vec<T>> + Sync + 'a>;
/// Quem traz obras do catálogo: `(nome, busca)`.
type Provedor<'a> = (String, Busca<'a, Value>);

/// Quanto a busca espera cada fonte: a que não respondeu a tempo fica de fora, como indisponível.
const ESPERA: Duration = Duration::from_secs(8);

/// `searchAllCatalogs(query)`: `{results, sources}`. Com filtros, só o MangaDex sabe filtrar.
pub fn buscar(
    consulta: &str,
    filtros: &mangadex::Filtros,
    cancelar: &Cancelar,
) -> Resultado<Value> {
    if filtros.ativos() {
        let prazo = Instant::now() + ESPERA;
        let obras = rede::ate(prazo, || {
            mangadex::buscar(consulta, cancelar, true, filtros)
        })
        .map_err(|e| match e.retentavel {
            true => ErroFonte::retentavel("O MangaDex não respondeu à busca. Tente novamente."),
            false => e,
        })?;
        return Ok(json!({
            "results": obras,
            "sources": [{ "name": "MangaDex", "available": true }],
        }));
    }
    let catalogos = usuario::catalogos();
    let ids: HashSet<&str> = catalogos.iter().map(|c| c.site.id.as_str()).collect();
    let mut provedores: Vec<Provedor> = vec![(
        "MangaDex".into(),
        Box::new(move |q: &str, c: &Cancelar| mangadex::buscar(q, c, true, filtros)),
    )];
    for cat in &catalogos {
        let cat = cat.clone();
        provedores.push((
            cat.site.name.clone(),
            Box::new(move |q: &str, c: &Cancelar| cat.buscar_no_catalogo(q, c)),
        ));
    }
    // `localConnectors()`: o registro tem WEBTOON primeiro, depois os sites do usuário, depois os
    // conectores locais.
    // shortcut: um conector local com o mesmo id de um site do usuário fica de fora do registro e
    // daqui; pedir à parte A um acesso à lista de locais se isso importar.
    let nomeadores: Vec<Busca<Achado>> = registro::todos()
        .into_iter()
        .skip(1)
        .filter(|a| !ids.contains(a.id()))
        .map(|a: Arc<dyn Agregador>| {
            Box::new(move |q: &str, c: &Cancelar| a.buscar(q, c)) as Busca<Achado>
        })
        .collect();
    buscar_com(consulta, cancelar, &provedores, &nomeadores)
}

/// O resultado de cada tarefa; a que falhou ou entrou em pânico é `None` (`rejected`).
fn colher<T>(alcas: Vec<ScopedJoinHandle<'_, Resultado<T>>>) -> Vec<Option<T>> {
    alcas
        .into_iter()
        .map(|a| a.join().ok().and_then(Result::ok))
        .collect()
}

fn buscar_com(
    consulta: &str,
    cancelar: &Cancelar,
    provedores: &[Provedor],
    nomeadores: &[Busca<Achado>],
) -> Resultado<Value> {
    if tamanho(aparar(consulta)) < 2 || tamanho(consulta) > 160 {
        return Err(ErroFonte::novo(
            "Digite de 2 a 160 caracteres para buscar a obra.",
        ));
    }
    let texto = aparar(consulta);
    let interrompida = || ErroFonte::com("Busca interrompida.", false, Codigo::Pausado);
    let prazo = Instant::now() + ESPERA;
    let (respostas, nomeados) = thread::scope(|s| {
        let p: Vec<_> = provedores
            .iter()
            .map(|(_, f)| s.spawn(move || rede::ate(prazo, || f(texto, cancelar))))
            .collect();
        let n: Vec<_> = nomeadores
            .iter()
            .map(|f| s.spawn(move || rede::ate(prazo, || f(texto, cancelar))))
            .collect();
        (colher(p), colher(n))
    });
    if cancelar.cancelado() {
        return Err(interrompida());
    }
    if respostas.iter().all(Option::is_none) {
        return Err(ErroFonte::retentavel(
            "Nenhuma fonte respondeu à busca. Tente novamente.",
        ));
    }
    let fontes: Vec<Value> = provedores
        .iter()
        .zip(&respostas)
        .map(|((nome, _), r)| json!({ "name": nome, "available": r.is_some() }))
        .collect();
    let mut achados: Vec<Value> = respostas.into_iter().flatten().flatten().collect();
    let nomes: Vec<Achado> = nomeados.into_iter().flatten().flatten().collect();
    let outros = outros_nomes(texto, &achados, &nomes);
    if !outros.is_empty() {
        let prazo = Instant::now() + ESPERA;
        let mais = thread::scope(|s| {
            let mut alcas = Vec::new();
            for nome in &outros {
                for (_, f) in provedores {
                    alcas.push(s.spawn(move || {
                        rede::ate(prazo, || f(nome, cancelar)).map(|obras| {
                            obras
                                .into_iter()
                                .filter(|o| nome_sobreposto(o, nome) >= 0.6)
                                .collect::<Vec<_>>()
                        })
                    }));
                }
            }
            colher(alcas)
        });
        if cancelar.cancelado() {
            return Err(interrompida());
        }
        achados.extend(mais.into_iter().flatten().flatten());
    }
    // `new Map(found.map(w => [w.sourceId, w]))`: fica a primeira posição, vale a última obra.
    let mut unicos: Vec<(Option<String>, Value)> = Vec::new();
    for obra in achados {
        let chave = obra.get("sourceId").map(Value::to_string);
        match unicos.iter_mut().find(|(c, _)| *c == chave) {
            Some(item) => item.1 = obra,
            None => unicos.push((chave, obra)),
        }
    }
    let mut notas: Vec<(f64, Value)> = unicos
        .into_iter()
        .map(|(_, o)| (pontuacao(&o, texto), o))
        .collect();
    ordenar_js(&mut notas, |a, b| {
        if b.0 - a.0 < 0.0 {
            Ordering::Less
        } else {
            Ordering::Greater
        }
    });
    let resultados = mesma_obra::agrupar(notas.into_iter().map(|(_, o)| o).collect());
    Ok(json!({ "results": resultados, "sources": fontes }))
}

/// `words(value)`.
fn palavras(s: &str) -> Vec<String> {
    normalizar(s)
        .split(' ')
        .filter(|p| !p.is_empty())
        .map(String::from)
        .collect()
}

/// `workNames(work)`: os nomes não vazios, normalizados (podem virar `""`).
fn nomes_da_obra(obra: &Value) -> Vec<String> {
    titulos::nomes(obra)
        .into_iter()
        .filter(|n| !n.is_empty())
        .map(normalizar)
        .collect()
}

/// `nameOverlap(work, name)`: parte das palavras do nome presentes em algum nome da obra.
fn nome_sobreposto(obra: &Value, nome: &str) -> f64 {
    let mut queria = palavras(nome);
    let mut vistas = HashSet::new();
    queria.retain(|p| vistas.insert(p.clone()));
    if queria.is_empty() {
        return 0.0;
    }
    nomes_da_obra(obra)
        .iter()
        .map(|valor| {
            let proprias: HashSet<&str> = valor.split(' ').collect();
            let tem = queria
                .iter()
                .filter(|p| proprias.contains(p.as_str()))
                .count();
            tem as f64 / queria.len() as f64
        })
        .fold(0.0, f64::max)
}

/// `searchable(name)`: espaços juntos e no máximo 160 unidades, sem partir palavra.
fn pesquisavel(nome: &str) -> String {
    let mut valor = String::with_capacity(nome.len());
    let mut vao = false;
    for c in nome.chars() {
        if espaco(c) {
            vao = true;
        } else {
            if vao && !valor.is_empty() {
                valor.push(' ');
            }
            vao = false;
            valor.push(c);
        }
    }
    if tamanho(&valor) <= 160 {
        return valor;
    }
    let mut cortado = fatia(&valor, 160);
    if let Some(i) = cortado.rfind(' ') {
        cortado.truncate(i);
    }
    cortado
}

/// `otherNames(query, found, named)`: até dois nomes da obra vindos dos conectores locais que os
/// catálogos ainda não trouxeram.
fn outros_nomes(consulta: &str, achados: &[Value], nomeados: &[Achado]) -> Vec<String> {
    let queria = palavras(consulta);
    let tem = |titulo: &str| {
        let proprias: HashSet<String> = palavras(titulo).into_iter().collect();
        queria.iter().all(|p| proprias.contains(p))
    };
    let conhecidos: HashSet<String> = achados.iter().flat_map(nomes_da_obra).collect();
    if conhecidos.iter().any(|nome| {
        let partes: Vec<&str> = nome.split(' ').collect();
        queria.iter().all(|p| partes.contains(&p.as_str()))
    }) {
        return Vec::new();
    }
    let urls: HashSet<&str> = nomeados
        .iter()
        .filter(|i| tem(&i.title))
        .map(|i| i.url.as_str())
        .collect();
    let mut escolhidos: Vec<(bool, &Achado)> = nomeados
        .iter()
        .filter(|i| urls.contains(i.url.as_str()))
        .map(|i| (tem(&i.title), i))
        .collect();
    escolhidos.sort_by_key(|(t, _)| !*t);
    let mut nomes: Vec<(String, String)> = Vec::new();
    for (_, item) in escolhidos {
        let nome = pesquisavel(&item.title);
        let chave = normalizar(&nome);
        if tamanho(&nome) < 2 || conhecidos.contains(&chave) {
            continue;
        }
        match nomes.iter_mut().find(|(c, _)| *c == chave) {
            Some(n) => n.1 = nome,
            None => nomes.push((chave, nome)),
        }
    }
    nomes.into_iter().take(2).map(|(_, n)| n).collect()
}

/// `cache(metadata)`: upsert em `catalog_cache`.
pub fn guardar(c: &Connection, obra: &Value) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO catalog_cache VALUES (?, ?, ?) ON CONFLICT(source_id) DO UPDATE SET metadata_json=excluded.metadata_json, updated_at=excluded.updated_at",
        params![texto(obra, "sourceId"), obra.to_string(), iso(agora_ms())],
    )?;
    Ok(())
}

/// `getCatalogWork(id)` (sem cancelamento, como na ponte). Não segura o banco durante a rede.
pub fn obra(banco: &Mutex<Connection>, id: &str) -> Resultado<Value> {
    validar_id(id)?;
    let guardada: Option<String> = travar(banco)
        .query_row(
            "SELECT metadata_json FROM catalog_cache WHERE source_id=?",
            [id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(generico)?
        .flatten();
    if let Some(t) = guardada {
        let v: Value = serde_json::from_str(&t).map_err(generico)?;
        if texto(&v, "source") == Some("mangadex") || v.get("description").is_some_and(verdade) {
            return Ok(v);
        }
    }
    let v = metadados(id, &Cancelar::novo())?;
    guardar(&travar(banco), &v).map_err(generico)?;
    Ok(v)
}

/// A capa como o `sharp(..., {limitInputPixels: 5e7}).resize({width: 320, withoutEnlargement})
/// .jpeg({quality: 85})` da ponte: mesmas dimensões e qualidade, bytes do nosso codificador.
fn reduzir(bruto: &[u8]) -> Option<Vec<u8>> {
    let (largura, altura) = image::ImageReader::new(Cursor::new(bruto))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    if u64::from(largura) * u64::from(altura) > 50_000_000 {
        return None;
    }
    let mut img = image::load_from_memory(bruto).ok()?;
    if largura > 320 {
        let nova = (f64::from(altura) * 320.0 / f64::from(largura))
            .round()
            .max(1.0) as u32;
        img = img.resize_exact(320, nova, image::imageops::FilterType::Lanczos3);
    }
    let mut saida = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut saida, 85)
        .encode_image(&img.to_rgb8())
        .ok()?;
    Some(saida)
}

fn gravar_capa(pasta: &Path, arquivo: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut criar = std::fs::DirBuilder::new();
    criar.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut criar, 0o700);
    criar.create(pasta)?;
    let mut temporario = arquivo.as_os_str().to_owned();
    temporario.push(format!(".{}.tmp", std::process::id()));
    std::fs::write(&temporario, bytes)?;
    std::fs::rename(&temporario, arquivo)
}

/// `getCover(id)`: JPEG de 320 px de largura em `<dados>/covers/<id>.jpg`, ou `None`.
/// O nome do arquivo da capa. O Windows não aceita `:` em nome de arquivo, e os ids dos sites
/// (`mangaread:obra`) têm um: lá ele vira `_`, como também fazem os extratores de arquivo ao trazer
/// uma biblioteca do Linux.
fn nome_da_capa(id: &str) -> String {
    if cfg!(windows) {
        id.replace(':', "_")
    } else {
        id.to_string()
    }
}

pub fn capa(banco: &Mutex<Connection>, dados: &Path, id: &str) -> Resultado<Option<Vec<u8>>> {
    validar_id(id)?;
    let pasta = dados.join("covers");
    let arquivo = pasta.join(format!("{}.jpg", nome_da_capa(id)));
    if let Ok(b) = std::fs::read(&arquivo) {
        return Ok(Some(b));
    }
    let ficha = obra(banco, id)?;
    let cancelar = Cancelar::novo();
    let propria = ficha
        .get("coverSourceUrl")
        .filter(|v| verdade(v))
        .and_then(Value::as_str);
    let bruto = match propria {
        Some(url) if texto(&ficha, "source") != Some("mangadex") => {
            Some(rede::bytes(url, true, &cancelar, &rede::Opcoes::default())?.bytes)
        }
        _ => mangadex::capa(&ficha, &cancelar)?,
    };
    let Some(bruto) = bruto else {
        return Ok(None);
    };
    let jpeg = reduzir(&bruto).ok_or_else(|| ErroFonte::retentavel(GENERICO))?;
    gravar_capa(&pasta, &arquivo, &jpeg).map_err(generico)?;
    Ok(Some(jpeg))
}

const SEIS_HORAS: f64 = 6.0 * 3_600_000.0;

/// `GET /api/local/catalog/featured`: `{popular, recent}` com o kv de 6 h.
pub fn destaques(banco: &Mutex<Connection>) -> Value {
    let mut listas = Map::new();
    for tipo in ["popular", "recent"] {
        let chave = format!("koma:featured:v1:{tipo}");
        let guardado: Value = crate::kv::ler_direto(&travar(banco), &chave)
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let fresco = guardado
            .get("at")
            .and_then(Value::as_f64)
            .is_some_and(|at| agora_ms() as f64 - at < SEIS_HORAS);
        if fresco {
            // `works` ausente é `undefined`: a chave some do JSON.
            if let Some(obras) = guardado.get("works") {
                listas.insert(tipo.into(), obras.clone());
            }
            continue;
        }
        match mangadex::destaques(tipo, &Cancelar::novo()) {
            Ok(obras) => {
                let c = travar(banco);
                for o in &obras {
                    let _ = guardar(&c, o);
                }
                let _ = c.execute(
                    "INSERT INTO kv_store (key, value, expires_at) VALUES (?, ?, NULL) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![chave, json!({ "at": agora_ms(), "works": obras }).to_string()],
                );
                listas.insert(tipo.into(), Value::Array(obras));
            }
            Err(_) => {
                let velhas = guardado.get("works").filter(|w| verdade(w)).cloned();
                listas.insert(tipo.into(), velhas.unwrap_or_else(|| json!([])));
            }
        }
    }
    Value::Object(listas)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste;
    use std::sync::atomic::{AtomicUsize, Ordering as Ord};

    const UUID: &str = "a1c7c817-4e59-43b7-9365-09675a149a6f";

    fn obra_md(id: &str, titulo: &str) -> Value {
        json!({ "source": "mangadex", "sourceName": "MangaDex", "sourceId": id, "title": titulo })
    }

    #[test]
    fn ids_do_catalogo() {
        assert_eq!(validar_id("site-1:obra-x").unwrap(), "site-1:obra-x");
        assert_eq!(validar_id(UUID).unwrap(), UUID);
        for ruim in [
            "",
            "Site:obra",
            "site:",
            ":obra",
            "a:b:c",
            "site:obra_x",
            "site:obra\n",
        ] {
            assert!(validar_id(ruim).is_err(), "{ruim:?}");
        }
        assert!(validar_id(&format!("{}:x", "a".repeat(40))).is_ok());
        assert!(validar_id(&format!("{}:x", "a".repeat(41))).is_err());
        assert!(validar_id(&format!("a:{}", "b".repeat(180))).is_ok());
        assert!(validar_id(&format!("a:{}", "b".repeat(181))).is_err());
        // Sem o site nas fontes: não há endereço próprio.
        assert_eq!(url_da_obra("nenhum-site:obra"), None);
        assert_eq!(url_da_obra(UUID), None);
        assert_eq!(
            metadados("nenhum-site:obra", &Cancelar::novo()),
            Err(ErroFonte::novo(
                "A fonte desta obra não está mais nas suas fontes personalizadas."
            ))
        );
    }

    #[test]
    fn nome_pesquisavel() {
        assert_eq!(pesquisavel("  Solo \t\n Leveling  "), "Solo Leveling");
        let longo = format!("{} fim", "palavra ".repeat(20).trim_end());
        let p = pesquisavel(&longo);
        assert!(tamanho(&p) <= 160);
        assert!(p.ends_with("palavra"), "{p}");
        assert_eq!(pesquisavel(&"x".repeat(200)), "x".repeat(160));
    }

    #[test]
    fn sobreposicao_de_nomes() {
        let o = json!({ "title": "Revo Barai", "aliases": [{ "title": "Ribobarai" }] });
        assert_eq!(nome_sobreposto(&o, "ribobarai"), 1.0);
        assert_eq!(nome_sobreposto(&o, "Revo Barai Revo"), 1.0);
        assert_eq!(nome_sobreposto(&o, "Revo Outro"), 0.5);
        assert_eq!(nome_sobreposto(&o, "!!!"), 0.0);
        assert_eq!(nome_sobreposto(&json!({}), "revo"), 0.0);
    }

    fn achado(t: &str, u: &str) -> Achado {
        Achado {
            title: t.into(),
            url: u.into(),
        }
    }

    #[test]
    fn outros_nomes_dos_conectores() {
        let nomeados = vec![
            achado("Outra Coisa", "u2"),
            achado("Ribobarai", "u1"),
            achado("Revo Barai", "u1"),
            achado("REVO  BARAI", "u1"),
            achado("Revo Barai Extra", "u3"),
        ];
        // Nada achado: os nomes dos endereços que têm as palavras, os que as têm primeiro; a
        // mesma grafia normalizada fica na primeira posição com o último valor.
        assert_eq!(
            outros_nomes("revo barai", &[], &nomeados),
            vec!["REVO BARAI".to_string(), "Revo Barai Extra".to_string()]
        );
        // O catálogo já tem uma obra com todas as palavras: nada a procurar.
        let achados = vec![obra_md(UUID, "Revo Barai")];
        assert!(outros_nomes("revo barai", &achados, &nomeados).is_empty());
        // Nome já conhecido fica de fora.
        let achados = vec![obra_md(UUID, "Ribobarai")];
        assert_eq!(
            outros_nomes("revo barai", &achados, &nomeados),
            vec!["REVO BARAI".to_string(), "Revo Barai Extra".to_string()]
        );
    }

    fn provedor<'a>(
        nome: &str,
        f: impl Fn(&str) -> Resultado<Vec<Value>> + Sync + 'a,
    ) -> Provedor<'a> {
        (nome.into(), Box::new(move |q: &str, _: &Cancelar| f(q)))
    }

    #[test]
    fn busca_junta_ordena_e_agrupa() {
        let b = "b1c7c817-4e59-43b7-9365-09675a149a6f";
        let provedores = vec![
            provedor("MangaDex", |_| {
                Ok(vec![
                    obra_md(UUID, "Algo Diferente"),
                    obra_md(b, "Solo Leveling"),
                ])
            }),
            provedor("Site", |_| {
                Ok(vec![json!({
                    "source": "site", "sourceName": "Site", "sourceId": "site:solo",
                    "title": "Solo Leveling"
                })])
            }),
            provedor("Fora", |_| Err(ErroFonte::retentavel("x"))),
        ];
        let r = buscar_com(" solo leveling ", &Cancelar::novo(), &provedores, &[]).unwrap();
        let resultados = r["results"].as_array().unwrap();
        assert_eq!(resultados.len(), 2, "{r}");
        assert_eq!(resultados[0]["sourceId"], b);
        assert!(resultados[0].get("alsoIn").is_some(), "{r}");
        assert_eq!(
            r["sources"],
            json!([
                { "name": "MangaDex", "available": true },
                { "name": "Site", "available": true },
                { "name": "Fora", "available": false }
            ])
        );
    }

    #[test]
    fn busca_repete_com_outro_nome_e_tira_repetidas() {
        let chamadas = AtomicUsize::new(0);
        let provedores = vec![provedor("MangaDex", |q| {
            chamadas.fetch_add(1, Ord::SeqCst);
            Ok(match q {
                "Ribobarai" => vec![
                    obra_md(UUID, "Ribobarai"),
                    obra_md("c1c7c817-4e59-43b7-9365-09675a149a6f", "Nada a ver"),
                ],
                _ => vec![obra_md(UUID, "Velho")],
            })
        })];
        let nomeadores: Vec<Busca<Achado>> = vec![Box::new(|_: &str, _: &Cancelar| {
            Ok(vec![achado("Revo Barai", "u"), achado("Ribobarai", "u")])
        })];
        let r = buscar_com("revo barai", &Cancelar::novo(), &provedores, &nomeadores).unwrap();
        // Uma busca normal e uma por nome do endereço ("Revo Barai" e "Ribobarai").
        assert_eq!(chamadas.load(Ord::SeqCst), 3);
        // A mesma obra das duas buscas fica uma vez, com a última ficha.
        assert_eq!(r["results"], json!([obra_md(UUID, "Ribobarai")]));
    }

    #[test]
    fn busca_falha_como_a_ponte() {
        let nada: Vec<Provedor> = vec![provedor("MangaDex", |_| Err(ErroFonte::novo("x")))];
        let c = Cancelar::novo();
        assert_eq!(
            buscar_com(" a ", &c, &nada, &[]),
            Err(ErroFonte::novo(
                "Digite de 2 a 160 caracteres para buscar a obra."
            ))
        );
        assert!(buscar_com(&"a".repeat(161), &c, &nada, &[]).is_err());
        assert_eq!(
            buscar_com("abc", &c, &nada, &[]),
            Err(ErroFonte::retentavel(
                "Nenhuma fonte respondeu à busca. Tente novamente."
            ))
        );
        let panico: Vec<Provedor> = vec![provedor("MangaDex", |_| panic!("caiu"))];
        assert!(buscar_com("abc", &c, &panico, &[]).is_err());
        c.cancelar();
        assert_eq!(
            buscar_com("abc", &c, &nada, &[]),
            Err(ErroFonte::com(
                "Busca interrompida.",
                false,
                Codigo::Pausado
            ))
        );
    }

    #[test]
    fn ficha_guardada_sem_rede() {
        let banco = Mutex::new(teste::banco());
        let ficha = obra_md(UUID, "Guardada");
        guardar(&travar(&banco), &ficha).unwrap();
        guardar(&travar(&banco), &ficha).unwrap();
        assert_eq!(obra(&banco, UUID).unwrap(), ficha);
        let n: i64 = travar(&banco)
            .query_row("SELECT count(*) FROM catalog_cache", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn capa_reduzida_e_guardada() {
        let mut png = Vec::new();
        image::DynamicImage::new_rgb8(640, 401)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let jpeg = reduzir(&png).unwrap();
        let img = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((img.width(), img.height()), (320, 201));
        assert_eq!(
            image::guess_format(&jpeg).unwrap(),
            image::ImageFormat::Jpeg
        );
        // Menor que 320: fica do tamanho que veio.
        let mut pequeno = Vec::new();
        image::DynamicImage::new_rgb8(100, 150)
            .write_to(&mut Cursor::new(&mut pequeno), image::ImageFormat::Png)
            .unwrap();
        let img = image::load_from_memory(&reduzir(&pequeno).unwrap()).unwrap();
        assert_eq!((img.width(), img.height()), (100, 150));
        assert!(reduzir(b"nada").is_none());

        let dir = std::env::temp_dir().join(format!("koma-capa-{}", std::process::id()));
        let banco = Mutex::new(teste::banco());
        let pasta = dir.join("covers");
        gravar_capa(&pasta, &pasta.join(format!("{UUID}.jpg")), &jpeg).unwrap();
        assert_eq!(capa(&banco, &dir, UUID).unwrap(), Some(jpeg));
        assert!(capa(&banco, &dir, "../x").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn destaques_do_kv_recente() {
        let banco = Mutex::new(teste::banco());
        let agora = agora_ms();
        travar(&banco)
            .execute_batch(&format!(
                "INSERT INTO kv_store VALUES ('koma:featured:v1:popular', '{{\"at\":{agora},\"works\":[{{\"sourceId\":\"x\"}}]}}', NULL);
                 INSERT INTO kv_store VALUES ('koma:featured:v1:recent', '{{\"at\":{agora}}}', NULL);"
            ))
            .unwrap();
        assert_eq!(
            destaques(&banco),
            json!({ "popular": [{ "sourceId": "x" }] })
        );
    }
}
