//! `custom-sources.ts`: as fontes Madara que o usuário adiciona (kv `koma:custom-sources:v1`),
//! os conectores locais da pasta `connectors/` e `ensureSources`. Parte A.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use rusqlite::{Connection, TransactionBehavior};
use scraper::Html;
use serde_json::{Value, json};
use url::Url;

use super::kit::{tem_classe, todos};
use super::madara::{HostDeImagem, Madara, Site};
use super::rede::{self, Opcoes, RegraHosts};
use super::{Agregador, Cancelar, ErroFonte, Resultado, registro};

const CHAVE: &str = "koma:custom-sources:v1";
/// Identificadores das fontes embutidas.
const RESERVADOS: [&str; 12] = [
    "mangadex",
    "webtoons",
    "naver",
    "jump",
    "mangaplus",
    "kakao",
    "lezhin",
    "kuaikan",
    "tencent",
    "search",
    "original",
    "alternative",
];

struct Estado {
    chave: String,
    carimbo: String,
    conferido: Option<Instant>,
    catalogos: Vec<Arc<Madara>>,
    locais: Vec<Arc<dyn Agregador>>,
    hosts_locais: Vec<String>,
    promo: Vec<String>,
}

/// Também faz o papel do `loading` da ponte: uma recarga de cada vez.
static ESTADO: Mutex<Estado> = Mutex::new(Estado {
    chave: String::new(),
    carimbo: String::new(),
    conferido: None,
    catalogos: Vec::new(),
    locais: Vec::new(),
    hosts_locais: Vec::new(),
    promo: Vec::new(),
});

fn estado() -> std::sync::MutexGuard<'static, Estado> {
    ESTADO.lock().unwrap_or_else(|e| e.into_inner())
}

/// Os itens válidos do cadastro, como estão gravados (`listCustomSources`).
fn brutos(c: &Connection) -> Vec<Value> {
    let lista = crate::kv::ler_direto(c, CHAVE)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_str::<Value>(&v).ok());
    match lista {
        Some(Value::Array(itens)) => itens
            .into_iter()
            .filter(|i| ["id", "origin", "kind"].iter().all(|k| i[k].is_string()))
            .collect(),
        _ => vec![],
    }
}

fn site_de(item: &Value) -> Site {
    let texto = |k: &str| item[k].as_str().unwrap_or_default().to_string();
    Site {
        id: texto("id"),
        // `${name}` de um item sem nome vira "undefined" na ponte.
        name: item["name"].as_str().unwrap_or("undefined").to_string(),
        origin: texto("origin"),
        kind: texto("kind"),
        image_hosts: item["imageHosts"].as_array().map(|l| {
            l.iter()
                .filter_map(|h| h.as_str().map(String::from))
                .collect()
        }),
    }
}

fn salvar(c: &Connection, lista: &[Value]) -> rusqlite::Result<()> {
    crate::kv::gravar(c, CHAVE, &Value::Array(lista.to_vec()).to_string(), Some(0))
}

/// `listCustomSources`.
pub fn listar(c: &Connection) -> Vec<Site> {
    brutos(c).iter().map(site_de).collect()
}

/// `baseDomain(host)`: o domínio registrável (exemplo.com, exemplo.com.br).
pub fn dominio_base(host: &str) -> String {
    let rotulos: Vec<String> = host.to_lowercase().split('.').map(String::from).collect();
    let segundo = rotulos
        .len()
        .checked_sub(2)
        .map(|i| rotulos[i].as_str())
        .unwrap_or_default();
    let ultimo = rotulos
        .last()
        .map(|r| r.encode_utf16().count())
        .unwrap_or(0);
    let tres = ultimo == 2 && ["co", "com", "net", "org", "gov", "edu", "ac"].contains(&segundo);
    let n = if tres { 3 } else { 2 };
    rotulos[rotulos.len().saturating_sub(n)..].join(".")
}

fn host_de(origin: &str) -> String {
    Url::parse(origin)
        .ok()
        .and_then(|u| u.host_str().map(String::from))
        .unwrap_or_default()
}

/// `hostRule(source).allows`.
fn permite(site: &Site) -> impl Fn(&str) -> bool + Send + Sync + 'static {
    let base = dominio_base(&host_de(&site.origin));
    let extra: HashSet<String> = site
        .image_hosts
        .clone()
        .unwrap_or_default()
        .into_iter()
        .collect();
    move |h: &str| h == base || h.ends_with(&format!(".{base}")) || extra.contains(h)
}

fn regra(site: &Site) -> RegraHosts {
    RegraHosts {
        permite: Box::new(permite(site)),
        referer: Some(format!("{}/", site.origin)),
    }
}

fn so(s: &str, max: usize) -> bool {
    (1..=max).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `sourceFromWorkUrl(value, taken)`, sem rede. `Err` traz a mensagem para a tela.
pub fn site_do_link(valor: &str, ocupados: &[String]) -> Result<(Site, String), String> {
    let url = Url::parse(crate::chaves::trim_js(valor))
        .map_err(|_| "Cole o link de uma obra no site.".to_string())?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some_and(|p| p != 443)
    {
        return Err("Use um link https da obra no site.".into());
    }
    let partes: Vec<&str> = url.path().split('/').filter(|p| !p.is_empty()).collect();
    if partes.len() < 2 || !so(partes[0], 40) || !so(partes[1], 180) {
        return Err(
            "Cole o link da página de uma obra, como https://site.com/manga/nome-da-obra/.".into(),
        );
    }
    let host = url.host_str().unwrap_or_default();
    let sem_www = host.strip_prefix("www.").unwrap_or(host);
    let limpo: String = sem_www
        .split('.')
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
        .take(30)
        .collect();
    let rotulo = if limpo.is_empty() {
        "fonte".to_string()
    } else {
        limpo
    };
    let mut id = if RESERVADOS.contains(&rotulo.as_str()) {
        format!("{rotulo}-site")
    } else {
        rotulo.clone()
    };
    let mut n = 2;
    while ocupados.contains(&id) {
        id = format!("{rotulo}-{n}");
        n += 1;
    }
    let origem = url.origin().ascii_serialization();
    let obra = format!("{origem}/{}/{}/", partes[0], partes[1]);
    let site = Site {
        id,
        name: sem_www.to_string(),
        origin: origem,
        kind: partes[0].to_string(),
        image_hosts: None,
    };
    Ok((site, obra))
}

fn json_do_site(site: &Site) -> Value {
    let mut v = json!({"id": site.id, "name": site.name, "origin": site.origin, "kind": site.kind});
    if let Some(h) = &site.image_hosts {
        v["imageHosts"] = json!(h);
    }
    v
}

/// O que `addCustomSource` faz na rede: confere o modelo e os hosts de imagem.
fn sondar(site: &mut Site, obra: &str, cancelar: &Cancelar) -> Resultado<usize> {
    let pagina = rede::texto(obra, cancelar, &Opcoes::default())?;
    if !["wp-manga", "manga-chapters-holder", "c-page-content"]
        .iter()
        .any(|m| pagina.contains(m))
    {
        return Err(ErroFonte::novo(
            "Este site não usa o modelo Madara. Ele precisa de um conector próprio.",
        ));
    }
    let teste = Madara {
        site: site.clone(),
        host_de_imagem: None,
    };
    let capitulos = teste.capitulos(obra, cancelar, &HashSet::new())?;
    // shortcut: o último na ordem é o de maior número, muitas vezes ainda vazio; igual à ponte.
    let ultimo = &capitulos[capitulos.len() - 1].source_id;
    let doc = Html::parse_document(&rede::texto(ultimo, cancelar, &Opcoes::default())?);
    let base = Url::parse(obra).ok();
    let mut hosts: Vec<String> = Vec::new();
    for img in todos(doc.root_element(), |e| {
        e.value().name() == "img" && tem_classe(e, "wp-manga-chapter-img")
    }) {
        let a = |n: &str| img.value().attr(n).filter(|v| !v.is_empty());
        let valor = crate::chaves::trim_js(a("data-src").or(a("src")).unwrap_or_default());
        let host = base
            .as_ref()
            .and_then(|b| b.join(valor).ok())
            .and_then(|u| rede::url_conferida(u.as_str()).ok())
            .and_then(|u| u.host_str().map(String::from));
        if let Some(h) = host
            && !hosts.contains(&h)
        {
            hosts.push(h);
        }
    }
    if hosts.is_empty() {
        return Err(ErroFonte::novo(
            "O site respondeu, mas o leitor do capítulo não mostrou as imagens no formato esperado.",
        ));
    }
    let dominio = dominio_base(&host_de(&site.origin));
    let extra: Vec<String> = hosts
        .into_iter()
        .filter(|h| *h != dominio && !h.ends_with(&format!(".{dominio}")))
        .take(8)
        .collect();
    if !extra.is_empty() {
        site.image_hosts = Some(extra);
    }
    Ok(capitulos.len())
}

fn travar(banco: &Mutex<Connection>) -> std::sync::MutexGuard<'_, Connection> {
    banco.lock().unwrap_or_else(|e| e.into_inner())
}

/// Falha do banco ao gravar o cadastro: a rota mostraria a mensagem genérica.
fn erro_do_banco(_: rusqlite::Error) -> ErroFonte {
    ErroFonte::novo("Não foi possível consultar o site.")
}

/// `addCustomSource`: devolve o site e quantos capítulos achou. Não segura o banco durante a rede.
pub fn adicionar(
    banco: &Mutex<Connection>,
    dados: &Path,
    url: &str,
    nome: Option<&str>,
    cancelar: &Cancelar,
) -> Resultado<(Site, usize)> {
    let lista = listar(&travar(banco));
    let ids: Vec<String> = lista.iter().map(|s| s.id.clone()).collect();
    let (mut site, obra) = site_do_link(url, &ids).map_err(ErroFonte::novo)?;
    if lista.iter().any(|s| s.origin == site.origin) {
        return Err(ErroFonte::novo("Este site já está nas suas fontes."));
    }
    if let Some(n) = nome.map(crate::chaves::trim_js).filter(|n| !n.is_empty()) {
        site.name = super::madara::fatia(n, 40);
    }
    let id_regra = format!("custom:{}", site.id);
    rede::registrar_hosts(&id_regra, Some(regra(&site)));
    let feito = sondar(&mut site, &obra, cancelar).and_then(|capitulos| {
        let mut c = travar(banco);
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(erro_do_banco)?;
        let mut itens = brutos(&tx);
        itens.push(json_do_site(&site));
        salvar(&tx, &itens).map_err(erro_do_banco)?;
        tx.commit().map_err(erro_do_banco)?;
        garantir(&c, dados, true);
        Ok(capitulos)
    });
    match feito {
        Ok(capitulos) => Ok((site, capitulos)),
        Err(e) => {
            rede::registrar_hosts(&id_regra, None);
            Err(e)
        }
    }
}

/// `removeCustomSource`. Ligações e versões da fonte ficam; as páginas delas passam a avisar
/// que a fonte saiu.
pub fn remover(banco: &Mutex<Connection>, dados: &Path, id: &str) -> bool {
    let mut c = travar(banco);
    let Ok(tx) = c.transaction_with_behavior(TransactionBehavior::Immediate) else {
        return false;
    };
    let itens = brutos(&tx);
    if !itens.iter().any(|i| i["id"] == id) {
        return false;
    }
    let resto: Vec<Value> = itens.into_iter().filter(|i| i["id"] != id).collect();
    if salvar(&tx, &resto).is_err() || tx.commit().is_err() {
        return false;
    }
    garantir(&c, dados, true);
    true
}

/// Os `.mjs` da pasta, em ordem de nome.
fn arquivos_locais(pasta: &Path) -> Vec<String> {
    let mut nomes: Vec<String> = std::fs::read_dir(pasta)
        .map(|d| {
            d.filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter(|n| n.ends_with(".mjs"))
                .collect()
        })
        .unwrap_or_default();
    nomes.sort();
    nomes
}

fn carimbo(pasta: &Path) -> String {
    arquivos_locais(pasta)
        .into_iter()
        .map(|nome| {
            match std::fs::metadata(pasta.join(&nome))
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            {
                Some(d) => format!("{nome}:{}", d.as_nanos()),
                None => nome,
            }
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// `loadLocal(files)`.
fn carregar_locais(e: &mut Estado, pasta: &Path) {
    for id in e.hosts_locais.drain(..) {
        rede::registrar_hosts(&id, None);
    }
    // Sem arquivos não há o que carregar (e o motor dos conectores nem precisa subir).
    if arquivos_locais(pasta).is_empty() {
        e.locais = vec![];
        return;
    }
    let mut conectores = Vec::new();
    for carregado in super::locais::carregar(pasta) {
        for (i, regra) in carregado.hosts.into_iter().enumerate() {
            let id = format!("local:{}:{i}", carregado.arquivo);
            rede::registrar_hosts(&id, Some(regra));
            e.hosts_locais.push(id);
        }
        conectores.extend(carregado.conectores);
    }
    e.locais = conectores;
}

/// `ensureSources(db, force)`: recarrega fontes e conectores quando mudaram (confere a pasta a
/// cada 10 s). `dados` é a pasta da biblioteca (`<dados>/connectors`).
pub fn garantir(c: &Connection, dados: &Path, forcar: bool) {
    let mut e = estado();
    let pasta = dados.join("connectors");
    let chave = crate::kv::ler_direto(c, CHAVE)
        .ok()
        .flatten()
        .unwrap_or_default();
    // A ponte começa com chave e carimbo impossíveis: a primeira chamada sempre carrega.
    let primeira = e.conferido.is_none();
    let mut novo_carimbo = e.carimbo.clone();
    if forcar
        || e.conferido
            .is_none_or(|t| t.elapsed() > Duration::from_secs(10))
    {
        e.conferido = Some(Instant::now());
        novo_carimbo = carimbo(&pasta);
    }
    if !forcar && !primeira && chave == e.chave && novo_carimbo == e.carimbo {
        return;
    }
    if primeira || novo_carimbo != e.carimbo {
        carregar_locais(&mut e, &pasta);
    }
    let sites = listar(c);
    for antigo in &e.catalogos {
        rede::registrar_hosts(&format!("custom:{}", antigo.site.id), None);
    }
    let mut catalogos = Vec::new();
    for site in sites.iter() {
        rede::registrar_hosts(&format!("custom:{}", site.id), Some(regra(site)));
        let host: HostDeImagem = Box::new(permite(site));
        catalogos.push(Arc::new(Madara {
            site: site.clone(),
            host_de_imagem: Some(host),
        }));
    }
    let ids: HashSet<&str> = sites.iter().map(|s| s.id.as_str()).collect();
    let mut todos_: Vec<Arc<dyn Agregador>> = catalogos
        .iter()
        .map(|m| m.clone() as Arc<dyn Agregador>)
        .collect();
    todos_.extend(e.locais.iter().filter(|l| !ids.contains(l.id())).cloned());
    // O nome do site carimbado nas páginas não é fala.
    e.promo = todos_
        .iter()
        .flat_map(|item| {
            let mut nomes = vec![item.id().to_string(), item.nome().to_string()];
            nomes.extend(sites.iter().filter(|s| s.id == item.id()).map(|s| {
                let h = host_de(&s.origin);
                let h = h.strip_prefix("www.").unwrap_or(&h);
                h.split('.').next().unwrap_or_default().to_string()
            }));
            nomes
        })
        .collect();
    registro::definir_do_usuario(todos_);
    e.catalogos = catalogos;
    e.chave = chave;
    e.carimbo = novo_carimbo;
}

/// Os catálogos das fontes do usuário (`{id, name, search, work, workUrl, chaptersOf}`), na
/// ordem do registro. `Madara` também é o `Agregador` da fonte.
pub fn catalogos() -> Vec<Arc<Madara>> {
    estado().catalogos.clone()
}

/// `setPromoNames`/`shareMlPromoNames`: ids, nomes e o primeiro rótulo do host de cada fonte do
/// usuário, para a leitura do texto ignorar a marca d'água do site.
pub fn nomes_promocionais() -> Vec<String> {
    estado().promo.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dominio_registravel() {
        assert_eq!(dominio_base("www.Leitor-Um.org"), "leitor-um.org");
        assert_eq!(dominio_base("img.site.com.br"), "site.com.br");
        assert_eq!(dominio_base("a.b.co.uk"), "b.co.uk");
        assert_eq!(dominio_base("a.b.xx.br"), "xx.br");
        assert_eq!(dominio_base("localhost"), "localhost");
        assert_eq!(dominio_base(""), "");
    }

    #[test]
    fn link_da_obra() {
        let (s, obra) = site_do_link(
            " https://www.leitor-um.example/manga/solo-leveling/chapter-1/ ",
            &[],
        )
        .unwrap();
        assert_eq!(
            json_do_site(&s).to_string(),
            r#"{"id":"leitor-um","name":"leitor-um.example","origin":"https://www.leitor-um.example","kind":"manga"}"#
        );
        assert_eq!(obra, "https://www.leitor-um.example/manga/solo-leveling/");
        let ocupados = ["webtoons-site".to_string(), "webtoons-2".to_string()];
        assert_eq!(
            site_do_link("https://webtoons.exemplo/series/a/", &ocupados)
                .unwrap()
                .0
                .id,
            "webtoons-3"
        );
        assert_eq!(
            site_do_link("https://123.45.exemplo/m/a", &[])
                .unwrap()
                .0
                .id,
            "123"
        );
        let erro = |v: &str| site_do_link(v, &[]).unwrap_err();
        assert_eq!(erro("nada"), "Cole o link de uma obra no site.");
        assert_eq!(
            erro("http://a.com/m/a/"),
            "Use um link https da obra no site."
        );
        assert_eq!(
            erro("https://u:p@a.com/m/a/"),
            "Use um link https da obra no site."
        );
        assert_eq!(
            erro("https://a.com:8443/m/a/"),
            "Use um link https da obra no site."
        );
        assert!(site_do_link("https://a.com:443/m/a/", &[]).is_ok());
        assert_eq!(
            erro("https://a.com/Manga/a/"),
            "Cole o link da página de uma obra, como https://site.com/manga/nome-da-obra/."
        );
        assert_eq!(
            erro("https://a.com/manga/"),
            "Cole o link da página de uma obra, como https://site.com/manga/nome-da-obra/."
        );
    }

    #[test]
    fn cadastro_recarga_e_remocao() {
        let _trava = registro::TRAVA_DE_TESTE
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let c = crate::banco::teste::banco();
        let dados = std::env::temp_dir().join(format!("koma-usr-{}", std::process::id()));
        // Item inválido no meio: some na próxima gravação, como na ponte.
        crate::kv::gravar(
            &c,
            CHAVE,
            r#"[{"id":"usr-a","name":"A","origin":"https://usr-a.exemplo","kind":"manga","extra":1},{"id":2},{"id":"usr-b","origin":"https://img.usr-b.com.br","kind":"comic","imageHosts":["cdn.outro.net"]}]"#,
            Some(0),
        )
        .unwrap();
        let sites = listar(&c);
        assert_eq!(sites.len(), 2);
        assert_eq!(sites[1].name, "undefined");
        garantir(&c, &dados, true);
        let ids: Vec<String> = registro::todos()
            .iter()
            .map(|a| a.id().to_string())
            .collect();
        assert_eq!(ids, ["webtoons", "usr-a", "usr-b"]);
        assert_eq!(catalogos().len(), 2);
        assert_eq!(
            nomes_promocionais(),
            ["usr-a", "A", "usr-a", "usr-b", "undefined", "img"]
        );
        let b = &catalogos()[1];
        let ok = |h: &str| b.host_de_imagem.as_ref().unwrap()(h);
        assert!(ok("usr-b.com.br") && ok("x.usr-b.com.br") && ok("cdn.outro.net"));
        assert!(!ok("outro.net"));
        assert!(rede::url_conferida("https://cdn.usr-b.com.br/a.jpg").is_ok());

        let banco = Mutex::new(c);
        assert!(!remover(&banco, &dados, "nada"));
        assert!(remover(&banco, &dados, "usr-a"));
        let c = banco.into_inner().unwrap();
        assert_eq!(
            crate::kv::ler_direto(&c, CHAVE).unwrap().unwrap(),
            r#"[{"id":"usr-b","origin":"https://img.usr-b.com.br","kind":"comic","imageHosts":["cdn.outro.net"]}]"#
        );
        let ids: Vec<String> = registro::todos()
            .iter()
            .map(|a| a.id().to_string())
            .collect();
        assert_eq!(ids, ["webtoons", "usr-b"]);
        assert!(rede::url_conferida("https://usr-a.exemplo/x").is_err());

        // Sem mudança e sem forçar: nada é refeito.
        let antes = Arc::as_ptr(&catalogos()[0]);
        garantir(&c, &dados, false);
        assert_eq!(antes, Arc::as_ptr(&catalogos()[0]));
        crate::kv::apagar(&c, CHAVE).unwrap();
        garantir(&c, &dados, false);
        assert!(catalogos().is_empty());
        assert_eq!(registro::todos().len(), 1);
        assert!(rede::url_conferida("https://cdn.usr-b.com.br/a.jpg").is_err());
    }

    #[test]
    fn adicionar_recusa_sem_rede() {
        let c = crate::banco::teste::banco();
        crate::kv::gravar(
            &c,
            CHAVE,
            r#"[{"id":"usr-c","name":"C","origin":"https://usr-c.exemplo","kind":"manga"}]"#,
            Some(0),
        )
        .unwrap();
        let banco = Mutex::new(c);
        let dados = std::env::temp_dir();
        let e = adicionar(
            &banco,
            &dados,
            "https://usr-c.exemplo/manga/a/",
            None,
            &Cancelar::novo(),
        )
        .unwrap_err();
        assert_eq!(e, ErroFonte::novo("Este site já está nas suas fontes."));
        let e = adicionar(&banco, &dados, "ftp://x", None, &Cancelar::novo()).unwrap_err();
        assert_eq!(e.mensagem, "Use um link https da obra no site.");
    }
}
