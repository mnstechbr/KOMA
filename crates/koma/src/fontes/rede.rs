//! `source-http.ts`: só https para destinos permitidos, endereço público conferido e fixado,
//! limite de tamanho e tempo, fila por host e espera depois de um 429. Sem cookies, sem gzip.
//! Parte A.
//!
//! O endereço é fixado assim: a resolução (com a conferência de endereço público) acontece aqui,
//! antes do pedido, e o endereço escolhido fica numa variável da thread; o agente único usa um
//! resolvedor próprio que só devolve esse endereço. Conexões reaproveitadas pelo agente foram
//! abertas para um endereço já conferido. O TLS continua usando o nome do host.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

use serde_json::Value;
use ureq::unversioned::resolver::{ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use url::Url;

use super::{Cancelar, Codigo, ErroFonte, Resultado};

/// `options` de `sourceBytes`.
#[derive(Clone, Debug, Default)]
pub struct Opcoes {
    /// `method: 'POST'` (um `form` sozinho não muda o método).
    pub post: bool,
    /// Corpo `application/x-www-form-urlencoded`, na ordem dada.
    pub form: Option<Vec<(String, String)>>,
    /// Cabeçalhos extras, enviados por último (podem trocar os de cima).
    pub cab: Vec<(String, String)>,
    /// Prazo menor que o padrão (o `AbortSignal.timeout(8000)` de `publication-sources`).
    pub tempo: Option<Duration>,
}

#[derive(Clone, Debug)]
pub struct Corpo {
    pub bytes: Vec<u8>,
    /// `content-type` antes do `;`, como a ponte (`split(';')[0]`, sem aparar nem minúsculas).
    pub mime: String,
}

/// Regra de hosts de uma fonte do usuário (`custom:<id>`) ou de um conector local
/// (`local:<arquivo>:<i>`).
pub struct RegraHosts {
    pub permite: Box<dyn Fn(&str) -> bool + Send + Sync>,
    pub referer: Option<String>,
}

const HOSTS: [&str; 19] = [
    "webtoon-phinf.pstatic.net",
    "image-comic.pstatic.net",
    "comic.naver.com",
    "page.kakao.com",
    "comic-walker.com",
    "yenpress.com",
    "www.webtoons.com",
    "www.kuaikanmanhua.com",
    "f1.kkmh.com",
    "f2.kkmh.com",
    "f3.kkmh.com",
    "f4.kkmh.com",
    "f5.kkmh.com",
    "tn1.kkmh.com",
    "shonenjumpplus.com",
    "cdn-ak-img.shonenjumpplus.com",
    "ac.qq.com",
    "www.lezhin.com",
    "mangaplus.shueisha.co.jp",
];
const REFERERS: [(&str, &str); 2] = [
    ("image-comic.pstatic.net", "https://comic.naver.com/"),
    ("webtoon-phinf.pstatic.net", "https://www.webtoons.com/"),
];
const NAVEGADOR: &str = "Mozilla/5.0 (X11; Linux x86_64) KOMA/0.4 (personal desktop reader)";
// shortcut: a versão é a do package.json da ponte; trocar pela do app quando o Rust tiver a sua.
const PROPRIO: &str = "KOMA/1.0.6 (personal desktop reader; +https://github.com/mnstechbr/KOMA)";
const API_MANGADEX: &str = "api.mangadex.org";
const VAGAS_DE_IMAGEM: usize = 6;

const LIMITOU: &str = "A fonte limitou as consultas. O KOMA aguardará antes de tentar novamente.";
const SEM_CONEXAO: &str = "Não foi possível conectar à fonte.";

static REGRAS: RwLock<Vec<(String, Arc<RegraHosts>)>> = RwLock::new(Vec::new());
static BLOQUEIO: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Default::default);
/// `nextApiRequestAt`: a próxima vez livre; cada pedido reserva a sua e espera fora do cadeado.
static RITMO: LazyLock<Mutex<Instant>> = LazyLock::new(|| Mutex::new(Instant::now()));
static VAGAS: LazyLock<(Mutex<Vagas>, Condvar)> = LazyLock::new(Default::default);
static AGENTE: LazyLock<ureq::Agent> = LazyLock::new(|| {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .build();
    ureq::Agent::with_parts(config, DefaultConnector::new(), Fixado)
});

thread_local! {
    /// O limite de tempo dos pedidos desta thread (veja [`ate`]).
    static PRAZO: Cell<Option<Instant>> = const { Cell::new(None) };
    static FIXO: Cell<Option<IpAddr>> = const { Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Só nos testes: aceita `http://127.0.0.1:<porta>` para falar com um servidor falso.
    static LOCAL_DE_TESTE: Cell<bool> = const { Cell::new(false) };
}

fn trava<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `registerSourceHosts(id, rule | null)`; a ordem de registro é a ordem de consulta.
pub fn registrar_hosts(id: &str, regra: Option<RegraHosts>) {
    let mut regras = REGRAS.write().unwrap_or_else(|e| e.into_inner());
    match regra.map(Arc::new) {
        // Como `Map.set`: um id já registrado troca a regra e mantém a posição.
        Some(regra) => match regras.iter_mut().find(|(i, _)| i == id) {
            Some(item) => item.1 = regra,
            None => regras.push((id.to_string(), regra)),
        },
        None => regras.retain(|(i, _)| i != id),
    }
}

/// Remove todas as regras cujo id começa com `prefixo` (`custom:` ou `local:`).
pub fn remover_hosts(prefixo: &str) {
    REGRAS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(i, _)| !i.starts_with(prefixo));
}

/// `dynamicRule(host)`: `Some(referer)` da primeira regra que aceita o host.
fn regra_dinamica(host: &str) -> Option<Option<String>> {
    // Copia a lista antes de testar: a regex de um conector pode levar até 1 s e não pode
    // segurar o cadeado das outras fontes.
    let regras: Vec<Arc<RegraHosts>> = REGRAS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(_, r)| Arc::clone(r))
        .collect();
    regras
        .iter()
        .find(|r| (r.permite)(host))
        .map(|r| r.referer.clone())
}

fn host_permitido(host: &str) -> bool {
    HOSTS.contains(&host)
        || regra_dinamica(host).is_some()
        || host == API_MANGADEX
        || host == "uploads.mangadex.org"
        || host.strip_suffix(".mangadex.network").is_some_and(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

#[cfg(test)]
fn local_de_teste(url: &Url) -> bool {
    LOCAL_DE_TESTE.get() && url.scheme() == "http" && url.host_str() == Some("127.0.0.1")
}
#[cfg(not(test))]
fn local_de_teste(_url: &Url) -> bool {
    false
}

/// `checkedSourceUrl`. Um texto que nem é URL dá o mesmo erro de destino bloqueado.
pub fn url_conferida(valor: &str) -> Resultado<Url> {
    let url = Url::parse(valor).map_err(|_| ErroFonte::destino_bloqueado())?;
    let ok = local_de_teste(&url)
        || (url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none_or(str::is_empty)
            && url.fragment().is_none_or(str::is_empty)
            && url.port().is_none()
            && url.host_str().is_some_and(host_permitido));
    if ok {
        Ok(url)
    } else {
        Err(ErroFonte::destino_bloqueado())
    }
}

/// `isPublicAddress`.
pub fn publico(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            a > 0
                && a < 224
                && a != 10
                && a != 127
                && !(a == 169 && b == 254)
                && !(a == 172 && (16..=31).contains(&b))
                && !(a == 192 && b == 168)
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 198 && (b == 18 || b == 19))
                && !(a == 192 && b == 0)
                && !(a == 198 && b == 51 && c == 100)
                && !(a == 203 && b == 0 && c == 113)
        }
        IpAddr::V6(v6) => {
            // A forma canônica (RFC 5952) é a mesma que o `URL` do JavaScript escreve.
            let canonico = v6.to_string();
            let grupos: Vec<&str> = canonico.split(':').collect();
            let segundo = grupos.get(1).copied().filter(|g| !g.is_empty());
            let b = canonico.as_bytes();
            b.len() > 4
                && matches!(b[0], b'2' | b'3')
                && b[1..4].iter().all(u8::is_ascii_hexdigit)
                && b[4] == b':'
                && !(grupos[0] == "2001"
                    && (u32::from_str_radix(segundo.unwrap_or("0"), 16).unwrap_or(0) < 0x200
                        || segundo == Some("db8")))
                && !canonico.starts_with("2002:")
                && !canonico.starts_with("3fff:")
        }
    }
}

fn agente_para(host: &str) -> &'static str {
    if host == "mangadex.org"
        || host.ends_with(".mangadex.org")
        || host.ends_with(".mangadex.network")
    {
        PROPRIO
    } else {
        NAVEGADOR
    }
}

/// Resolvedor que só devolve o endereço já conferido pela thread que pede.
#[derive(Debug)]
struct Fixado;

impl Resolver for Fixado {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        _config: &ureq::config::Config,
        _timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let ip = FIXO.get().ok_or(ureq::Error::HostNotFound)?;
        let porta = uri
            .port_u16()
            .unwrap_or(if uri.scheme_str() == Some("http") {
                80
            } else {
                443
            });
        let mut lista = self.empty();
        lista.push(SocketAddr::new(ip, porta));
        Ok(lista)
    }
}

#[derive(Default)]
struct Vagas {
    ocupadas: HashMap<String, usize>,
    fila: HashMap<String, VecDeque<u64>>,
    senha: u64,
}

/// Uma das `IMAGE_SLOTS` vagas de imagem do host; devolvida ao sair.
struct Vaga(String);

impl Drop for Vaga {
    fn drop(&mut self) {
        let (m, cv) = &*VAGAS;
        let mut v = trava(m);
        if let Some(n) = v.ocupadas.get_mut(&self.0) {
            *n = n.saturating_sub(1);
        }
        cv.notify_all();
    }
}

/// `imageSlot`: no máximo 6 imagens por host ao mesmo tempo, na ordem de chegada.
fn vaga(host: &str, cancelar: &Cancelar) -> Resultado<Vaga> {
    let (m, cv) = &*VAGAS;
    let mut v = trava(m);
    let livre = |v: &Vagas| v.ocupadas.get(host).copied().unwrap_or(0) < VAGAS_DE_IMAGEM;
    if !livre(&v) || v.fila.get(host).is_some_and(|f| !f.is_empty()) {
        v.senha += 1;
        let senha = v.senha;
        v.fila.entry(host.to_string()).or_default().push_back(senha);
        loop {
            if cancelar.cancelado() {
                if let Some(f) = v.fila.get_mut(host) {
                    f.retain(|s| *s != senha);
                }
                cv.notify_all();
                return Err(ErroFonte::pausado());
            }
            if livre(&v) && v.fila.get(host).and_then(|f| f.front()) == Some(&senha) {
                v.fila.get_mut(host).map(VecDeque::pop_front);
                break;
            }
            v = cv
                .wait_timeout(v, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
    *v.ocupadas.entry(host.to_string()).or_default() += 1;
    cv.notify_all();
    Ok(Vaga(host.to_string()))
}

/// Roda `f` com os pedidos desta thread presos a `prazo`: o que passaria dele falha logo como
/// "demorou", sem esperar a vez do MangaDex nem um site parado (a busca usa isto).
pub fn ate<T>(prazo: Instant, f: impl FnOnce() -> T) -> T {
    // Devolve o prazo anterior mesmo se `f` entrar em pânico (a thread pode ser reaproveitada).
    struct Volta(Option<Instant>);
    impl Drop for Volta {
        fn drop(&mut self) {
            PRAZO.set(self.0);
        }
    }
    let _volta = Volta(PRAZO.replace(Some(prazo)));
    f()
}

/// `sourceBytes(url, image, signal, 0, options)`.
pub fn bytes(url: &str, imagem: bool, cancelar: &Cancelar, opcoes: &Opcoes) -> Resultado<Corpo> {
    let conferida = url_conferida(url)?;
    let host = conferida.host_str().unwrap_or_default().to_string();
    if trava(&BLOQUEIO)
        .get(&host)
        .is_some_and(|t| *t > Instant::now())
    {
        return Err(ErroFonte::retentavel(LIMITOU));
    }
    let _vaga = if imagem {
        Some(vaga(&host, cancelar)?)
    } else {
        None
    };
    let mut atual = url.to_string();
    let mut opcoes = opcoes.clone();
    let mut redirecionamentos = 0;
    loop {
        let (destino, origem) = match pedir(&atual, imagem, cancelar, &opcoes)? {
            Resposta::Corpo(c) => return Ok(c),
            Resposta::Ir(destino, origem) => (destino, origem),
        };
        if redirecionamentos >= 3 {
            return Err(ErroFonte::novo(
                "A fonte retornou redirecionamentos em excesso.",
            ));
        }
        let destino = origem
            .join(&destino)
            .map_err(|_| ErroFonte::destino_bloqueado())
            .and_then(|u| url_conferida(u.as_str()))?;
        if destino.host_str() != origem.host_str() {
            return Err(ErroFonte::com(
                "A fonte redirecionou para outro serviço.",
                false,
                Codigo::DestinoBloqueado,
            ));
        }
        // Um POST redirecionado vira um GET simples, sem corpo nem cabeçalhos extras.
        if opcoes.post {
            opcoes = Opcoes {
                tempo: opcoes.tempo,
                ..Opcoes::default()
            };
        }
        atual = destino.to_string();
        redirecionamentos += 1;
    }
}

enum Resposta {
    Corpo(Corpo),
    /// `location` e a URL que respondeu.
    Ir(String, Url),
}

/// Os cabeçalhos na ordem da ponte; os de `opcoes.cab` trocam um igual (sem caixa) no lugar.
fn cabecalhos(host: &str, imagem: bool, corpo: &str, opcoes: &Opcoes) -> Vec<(String, String)> {
    let aceita = if imagem {
        "image/*"
    } else {
        "application/json,text/html"
    };
    let mut cab = vec![
        ("User-Agent".to_string(), agente_para(host).to_string()),
        ("Accept".to_string(), aceita.to_string()),
        ("Accept-Encoding".to_string(), "identity".to_string()),
    ];
    let referer = REFERERS
        .iter()
        .find(|(h, _)| *h == host)
        .map(|(_, r)| r.to_string())
        .or_else(|| regra_dinamica(host).flatten());
    if let Some(r) = referer {
        cab.push(("Referer".into(), r));
    }
    if !corpo.is_empty() {
        cab.push((
            "Content-Type".into(),
            "application/x-www-form-urlencoded".into(),
        ));
        cab.push(("Content-Length".into(), corpo.len().to_string()));
    }
    for (nome, valor) in &opcoes.cab {
        match cab.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(nome)) {
            Some(item) => item.1 = valor.clone(),
            None => cab.push((nome.clone(), valor.clone())),
        }
    }
    cab
}

fn demorou() -> ErroFonte {
    ErroFonte::retentavel("A fonte demorou para responder. O trabalho será retomado.")
}

fn foi_prazo(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::TimedOut
        || e.get_ref()
            .and_then(|x| x.downcast_ref::<ureq::Error>())
            .is_some_and(|x| matches!(x, ureq::Error::Timeout(_)))
}

fn enviar<B: ureq::AsSendBody>(
    pedido: Result<ureq::http::Request<B>, ureq::http::Error>,
    tempo: Duration,
    fixo: IpAddr,
) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    let pedido = AGENTE
        .configure_request(pedido?)
        .timeout_global(Some(tempo))
        .build();
    FIXO.set(Some(fixo));
    let resposta = AGENTE.run(pedido);
    FIXO.set(None);
    resposta
}

/// `requestBytes`, um pedido só (sem seguir o redirecionamento).
fn pedir(valor: &str, imagem: bool, cancelar: &Cancelar, opcoes: &Opcoes) -> Resultado<Resposta> {
    let url = url_conferida(valor)?;
    let host = url.host_str().unwrap_or_default().to_string();
    if host == API_MANGADEX {
        // Reserva a vez sob o cadeado e espera fora dele, em pedaços que olham o cancelamento:
        // a espera depois de um 429 pode passar de minutos e não deve prender as outras rotas.
        let vez = {
            let mut proximo = trava(&RITMO);
            let vez = (*proximo).max(Instant::now());
            if PRAZO.get().is_some_and(|p| vez >= p) {
                return Err(demorou());
            }
            *proximo = vez + Duration::from_millis(400);
            vez
        };
        while let Some(falta) = vez.checked_duration_since(Instant::now()) {
            cancelar.conferir()?;
            std::thread::sleep(falta.min(Duration::from_millis(250)));
        }
    }
    cancelar.conferir()?;
    // Prazo vencido não gasta tempo procurando o endereço do site.
    if PRAZO.get().is_some_and(|p| Instant::now() >= p) {
        return Err(demorou());
    }
    let enderecos: Vec<IpAddr> = (host.as_str(), url.port_or_known_default().unwrap_or(443))
        .to_socket_addrs()
        .map_err(|_| {
            ErroFonte::retentavel("Não foi possível localizar a fonte. Confira a conexão.")
        })?
        .map(|a| a.ip())
        .collect();
    if enderecos.is_empty() || (!local_de_teste(&url) && !enderecos.iter().all(|ip| publico(*ip))) {
        return Err(ErroFonte::com(
            "A fonte resolveu para um endereço privado ou inválido.",
            false,
            Codigo::DestinoBloqueado,
        ));
    }
    let fixo = *enderecos
        .iter()
        .find(|ip| ip.is_ipv4())
        .unwrap_or(&enderecos[0]);
    let limite: usize = if imagem { 24 << 20 } else { 8 << 20 };
    let mut tempo = Duration::from_millis(if imagem {
        90_000
    } else if host == "www.kuaikanmanhua.com" {
        60_000
    } else {
        25_000
    });
    if let Some(t) = opcoes.tempo {
        tempo = tempo.min(t);
    }
    if let Some(p) = PRAZO.get() {
        let falta = p.saturating_duration_since(Instant::now());
        if falta.is_zero() {
            return Err(demorou());
        }
        tempo = tempo.min(falta);
    }
    let corpo = opcoes
        .form
        .as_ref()
        .map(|f| {
            url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(f)
                .finish()
        })
        .unwrap_or_default();
    let mut pedido = ureq::http::Request::builder()
        .method(if opcoes.post { "POST" } else { "GET" })
        .uri(url.as_str());
    for (nome, valor) in cabecalhos(&host, imagem, &corpo, opcoes) {
        pedido = pedido.header(nome, valor);
    }
    // Um GET vai sem corpo nenhum (nem `Content-Length: 0`); um POST sempre leva o seu.
    let resposta = if opcoes.post {
        enviar(pedido.body(corpo.into_bytes()), tempo, fixo)
    } else {
        enviar(pedido.body(()), tempo, fixo)
    };
    let resposta = match resposta {
        Ok(r) => r,
        Err(_) if cancelar.cancelado() => return Err(ErroFonte::pausado()),
        Err(ureq::Error::Timeout(_)) => return Err(demorou()),
        Err(ureq::Error::Io(e)) if foi_prazo(&e) => return Err(demorou()),
        Err(_) => return Err(ErroFonte::retentavel(SEM_CONEXAO)),
    };
    let status = resposta.status().as_u16();
    let cabecalho = |nome: &str| {
        resposta
            .headers()
            .get(nome)
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
    };
    if matches!(status, 301 | 302 | 303 | 307 | 308)
        && let Some(destino) = cabecalho("location").filter(|l| !l.is_empty())
    {
        return Ok(Resposta::Ir(destino, url));
    }
    if status != 200 {
        if status == 429 {
            let pedido =
                crate::biblioteca::numero_js(&cabecalho("retry-after").unwrap_or_default());
            // `Number(...) || 60`: zero e NaN viram 60.
            let segundos = if pedido == 0.0 || pedido.is_nan() {
                60.0
            } else {
                pedido.clamp(10.0, 300.0)
            };
            let ate = Instant::now() + Duration::from_secs_f64(segundos);
            trava(&BLOQUEIO).insert(host.clone(), ate);
            if host == API_MANGADEX {
                *trava(&RITMO) = ate;
            }
            return Err(ErroFonte::retentavel(LIMITOU));
        }
        return Err(ErroFonte::com(
            format!("A fonte não disponibilizou este conteúdo (HTTP {status})."),
            status >= 500,
            Codigo::Fonte,
        ));
    }
    let mime = cabecalho("content-type")
        .map(|t| t.split(';').next().unwrap_or_default().to_string())
        .unwrap_or_default();
    let mut leitor = resposta.into_body().into_reader();
    let mut bytes = Vec::new();
    let mut pedaco = vec![0u8; 64 * 1024];
    loop {
        let n = match leitor.read(&mut pedaco) {
            Ok(n) => n,
            Err(_) if cancelar.cancelado() => return Err(ErroFonte::pausado()),
            Err(e) if foi_prazo(&e) => return Err(demorou()),
            Err(_) => {
                return Err(ErroFonte::retentavel(
                    "A conexão com a fonte foi interrompida.",
                ));
            }
        };
        if n == 0 {
            break;
        }
        if bytes.len() + n > limite {
            return Err(ErroFonte::novo(
                "O arquivo da fonte ultrapassa o limite seguro de tamanho.",
            ));
        }
        bytes.extend_from_slice(&pedaco[..n]);
        cancelar.conferir()?;
    }
    Ok(Resposta::Corpo(Corpo { bytes, mime }))
}

/// `sourceJson`.
pub fn json(url: &str, cancelar: &Cancelar) -> Resultado<Value> {
    let corpo = bytes(url, false, cancelar, &Opcoes::default())?;
    serde_json::from_str(&String::from_utf8_lossy(&corpo.bytes))
        .map_err(|_| ErroFonte::retentavel("A fonte retornou metadados inválidos."))
}

/// `bytes(...)` decodificado como UTF-8 (com troca de bytes inválidos, como `toString('utf8')`).
pub fn texto(url: &str, cancelar: &Cancelar, opcoes: &Opcoes) -> Resultado<String> {
    let corpo = bytes(url, false, cancelar, opcoes)?;
    Ok(String::from_utf8_lossy(&corpo.bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    #[test]
    fn urls_conferidas() {
        for ok in [
            "https://www.webtoons.com/en/x",
            "https://api.mangadex.org/manga",
            "https://abc-1.mangadex.network/data/x",
            "https://www.webtoons.com:443/a",
            "https://www.webtoons.com/a#",
        ] {
            assert!(url_conferida(ok).is_ok(), "{ok}");
        }
        for ruim in [
            "http://www.webtoons.com/",
            "https://user@www.webtoons.com/",
            "https://u:p@www.webtoons.com/",
            "https://www.webtoons.com/#x",
            "https://www.webtoons.com:8443/",
            "https://exemplo.com/",
            "https://x.mangadex.network.exemplo.com/",
            "https://.mangadex.network/",
            "nem url",
        ] {
            assert_eq!(
                url_conferida(ruim).unwrap_err(),
                ErroFonte::destino_bloqueado(),
                "{ruim}"
            );
        }
    }

    #[test]
    fn regras_dinamicas() {
        registrar_hosts(
            "custom:teste-a",
            Some(RegraHosts {
                permite: Box::new(|h| h == "teste-a.exemplo"),
                referer: Some("https://teste-a.exemplo/".into()),
            }),
        );
        assert!(url_conferida("https://teste-a.exemplo/x").is_ok());
        assert_eq!(
            regra_dinamica("teste-a.exemplo"),
            Some(Some("https://teste-a.exemplo/".into()))
        );
        remover_hosts("custom:teste-");
        assert!(url_conferida("https://teste-a.exemplo/x").is_err());
    }

    #[test]
    fn enderecos_publicos() {
        let p = |s: &str| publico(s.parse().unwrap());
        for sim in [
            "8.8.8.8",
            "1.1.1.1",
            "172.15.0.1",
            "172.32.0.1",
            "100.63.0.1",
            "100.128.0.1",
            "198.51.99.1",
            "203.0.114.1",
            "223.255.255.255",
            "2606:4700::1111",
            "2001:4860:4860::8888",
            "2001:200::1",
            "3ffe::1",
        ] {
            assert!(p(sim), "{sim}");
        }
        for nao in [
            "0.1.2.3",
            "10.0.0.1",
            "127.0.0.1",
            "169.254.1.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.0.1",
            "100.64.0.1",
            "100.127.0.1",
            "198.18.0.1",
            "198.19.0.1",
            "192.0.2.1",
            "192.0.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "::ffff:8.8.8.8",
            "fe80::1",
            "fc00::1",
            "2001::1",
            "2001:1ff::1",
            "2001:db8::1",
            "2002::1",
            "3fff::1",
            "4000::1",
        ] {
            assert!(!p(nao), "{nao}");
        }
    }

    #[test]
    fn ordem_dos_cabecalhos() {
        let opcoes = Opcoes {
            post: true,
            form: Some(vec![("a".into(), "1 2".into())]),
            cab: vec![
                ("X-Requested-With".into(), "XMLHttpRequest".into()),
                ("accept".into(), "*/*".into()),
            ],
            tempo: None,
        };
        let cab = cabecalhos("image-comic.pstatic.net", false, "a=1+2", &opcoes);
        let nomes: Vec<&str> = cab.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            nomes,
            [
                "User-Agent",
                "Accept",
                "Accept-Encoding",
                "Referer",
                "Content-Type",
                "Content-Length",
                "X-Requested-With"
            ]
        );
        assert_eq!(cab[1].1, "*/*");
        assert_eq!(cab[3].1, "https://comic.naver.com/");
        assert_eq!(cab[5].1, "5");
        assert_eq!(agente_para("api.mangadex.org"), PROPRIO);
        assert_eq!(agente_para("x.mangadex.network"), PROPRIO);
        assert_eq!(agente_para("mangadex.org.exemplo.com"), NAVEGADOR);
    }

    /// Servidor falso, uma conexão por resposta; devolve os pedidos que recebeu.
    fn servidor(respostas: Vec<String>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let ouvinte = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", ouvinte.local_addr().unwrap().port());
        let h = std::thread::spawn(move || {
            let mut recebidos = Vec::new();
            for resposta in respostas {
                let (mut s, _) = ouvinte.accept().unwrap();
                s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut buf = Vec::new();
                let mut b = [0u8; 4096];
                loop {
                    let n = s.read(&mut b).unwrap_or(0);
                    buf.extend_from_slice(&b[..n]);
                    let t = String::from_utf8_lossy(&buf).into_owned();
                    let completo = t.find("\r\n\r\n").is_some_and(|fim| {
                        let tamanho = t[..fim]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        buf.len() >= fim + 4 + tamanho
                    });
                    if completo || n == 0 {
                        break;
                    }
                }
                recebidos.push(String::from_utf8_lossy(&buf).into_owned());
                s.write_all(resposta.as_bytes()).unwrap();
            }
            recebidos
        });
        (base, h)
    }

    fn com_local<T>(f: impl FnOnce() -> T) -> T {
        LOCAL_DE_TESTE.set(true);
        let r = f();
        LOCAL_DE_TESTE.set(false);
        r
    }

    fn nomes_dos_cabecalhos(pedido: &str) -> Vec<String> {
        pedido
            .lines()
            .skip(1)
            .take_while(|l| !l.is_empty())
            .map(|l| l.split(':').next().unwrap().to_ascii_lowercase())
            .filter(|n| n != "host")
            .collect()
    }

    #[test]
    fn pedido_no_fio() {
        let (base, h) = servidor(vec![
            "HTTP/1.1 302 Found\r\nLocation: /fim\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            "HTTP/1.1 200 OK\r\nContent-Type: Text/HTML; charset=utf-8\r\nContent-Length: 3\r\nConnection: close\r\n\r\nolá".into(),
        ]);
        let opcoes = Opcoes {
            post: true,
            form: Some(vec![("a".into(), "1 2".into()), ("b".into(), "ç".into())]),
            cab: vec![("X-Requested-With".into(), "XMLHttpRequest".into())],
            tempo: None,
        };
        let url = format!("{base}/obra/");
        let corpo = com_local(|| bytes(&url, false, &Cancelar::novo(), &opcoes)).unwrap();
        assert_eq!(corpo.mime, "Text/HTML");
        assert_eq!(corpo.bytes, b"ol\xc3");
        let recebidos = h.join().unwrap();
        let primeiro = &recebidos[0];
        assert!(
            primeiro.starts_with("POST /obra/ HTTP/1.1\r\n"),
            "{primeiro}"
        );
        assert_eq!(
            nomes_dos_cabecalhos(primeiro),
            [
                "user-agent",
                "accept",
                "accept-encoding",
                "content-type",
                "content-length",
                "x-requested-with"
            ],
            "{primeiro}"
        );
        assert!(
            primeiro.to_ascii_lowercase().contains(&format!(
                "user-agent: {}\r\n",
                NAVEGADOR.to_ascii_lowercase()
            )),
            "{primeiro}"
        );
        assert!(primeiro.ends_with("\r\n\r\na=1+2&b=%C3%A7"), "{primeiro}");
        // O POST redirecionado vira GET sem corpo nem cabeçalho extra.
        let segundo = &recebidos[1];
        assert!(segundo.starts_with("GET /fim HTTP/1.1\r\n"), "{segundo}");
        assert_eq!(
            nomes_dos_cabecalhos(segundo),
            ["user-agent", "accept", "accept-encoding"],
            "{segundo}"
        );
    }

    #[test]
    fn post_vazio_manda_tamanho_zero() {
        let (base, h) = servidor(vec![
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".into(),
        ]);
        let opcoes = Opcoes {
            post: true,
            form: Some(vec![]),
            ..Opcoes::default()
        };
        let url = format!("{base}/a/ajax/chapters/");
        let t = com_local(|| texto(&url, &Cancelar::novo(), &opcoes)).unwrap();
        assert_eq!(t, "ok");
        let pedido = h.join().unwrap().remove(0).to_ascii_lowercase();
        assert!(!pedido.contains("content-type"), "{pedido}");
        assert!(pedido.contains("content-length: 0\r\n"), "{pedido}");
    }

    #[test]
    fn prazo_corta_o_site_parado() {
        let ouvinte = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/x",
            ouvinte.local_addr().unwrap().port()
        );
        let h = std::thread::spawn(move || {
            let (s, _) = ouvinte.accept().unwrap();
            std::thread::sleep(Duration::from_secs(3));
            drop(s);
        });
        let inicio = Instant::now();
        let prazo = inicio + Duration::from_millis(300);
        let e = ate(prazo, || com_local(|| json(&url, &Cancelar::novo()))).unwrap_err();
        assert_eq!(e, demorou());
        assert!(
            inicio.elapsed() < Duration::from_secs(2),
            "{:?}",
            inicio.elapsed()
        );
        // Prazo vencido: nem tenta, e o limite some ao sair.
        let e = ate(Instant::now(), || {
            com_local(|| json(&url, &Cancelar::novo()))
        })
        .unwrap_err();
        assert_eq!(e, demorou());
        assert_eq!(PRAZO.get(), None);
        // Pânico dentro do prazo não deixa a thread presa a ele.
        let _ = std::panic::catch_unwind(|| ate(Instant::now(), || panic!("teste")));
        assert_eq!(PRAZO.get(), None);
        h.join().unwrap();
    }

    #[test]
    fn erro_429_bloqueia_o_host() {
        let (base, h) = servidor(vec![
            "HTTP/1.1 429 Too Many\r\nRetry-After: 5\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            "HTTP/1.1 404 Nope\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        ]);
        let url = format!("{base}/x");
        let pede = || com_local(|| bytes(&url, false, &Cancelar::novo(), &Opcoes::default()));
        let e = pede().unwrap_err();
        assert_eq!((e.mensagem.as_str(), e.retentavel), (LIMITOU, true));
        let ate = *trava(&BLOQUEIO).get("127.0.0.1").unwrap();
        let resta = ate.saturating_duration_since(Instant::now()).as_secs_f64();
        assert!(
            (9.0..=10.0).contains(&resta),
            "Retry-After 5 vira 10 s: {resta}"
        );
        // Bloqueado: nem chega ao servidor.
        assert_eq!(pede().unwrap_err().mensagem, LIMITOU);
        trava(&BLOQUEIO).remove("127.0.0.1");
        let e = com_local(|| json(&url, &Cancelar::novo())).unwrap_err();
        assert_eq!(
            (e.mensagem.as_str(), e.retentavel),
            ("A fonte não disponibilizou este conteúdo (HTTP 503).", true)
        );
        let e = pede().unwrap_err();
        assert_eq!(
            (e.mensagem.as_str(), e.retentavel),
            (
                "A fonte não disponibilizou este conteúdo (HTTP 404).",
                false
            )
        );
        h.join().unwrap();
    }

    #[test]
    fn redirecionamento_para_outro_host_e_bloqueado() {
        let (base, h) = servidor(vec![
            "HTTP/1.1 301 Moved\r\nLocation: https://www.webtoons.com/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        ]);
        let url = format!("{base}/x");
        let e =
            com_local(|| bytes(&url, false, &Cancelar::novo(), &Opcoes::default())).unwrap_err();
        assert_eq!(e.mensagem, "A fonte redirecionou para outro serviço.");
        assert_eq!(e.codigo, Codigo::DestinoBloqueado);
        h.join().unwrap();
    }

    #[test]
    fn redirecionamentos_em_excesso() {
        let ida = "HTTP/1.1 302 Found\r\nLocation: /de-novo\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let (base, h) = servidor(vec![ida.into(); 4]);
        let url = format!("{base}/x");
        let e =
            com_local(|| bytes(&url, false, &Cancelar::novo(), &Opcoes::default())).unwrap_err();
        assert_eq!(e.mensagem, "A fonte retornou redirecionamentos em excesso.");
        assert_eq!(h.join().unwrap().len(), 4);
    }

    #[test]
    fn cancelado_antes_do_pedido() {
        let c = Cancelar::novo();
        c.cancelar();
        let e =
            com_local(|| bytes("http://127.0.0.1:9/x", false, &c, &Opcoes::default())).unwrap_err();
        assert_eq!(e, ErroFonte::pausado());
    }

    #[test]
    fn vagas_de_imagem_por_host() {
        let c = Cancelar::novo();
        let presas: Vec<Vaga> = (0..VAGAS_DE_IMAGEM)
            .map(|_| vaga("vagas.teste", &c).unwrap())
            .collect();
        let espera = Cancelar::novo();
        let e2 = espera.clone();
        let h = std::thread::spawn(move || vaga("vagas.teste", &e2).map(|_| ()));
        std::thread::sleep(Duration::from_millis(150));
        espera.cancelar();
        assert_eq!(h.join().unwrap().unwrap_err(), ErroFonte::pausado());
        drop(presas);
        assert!(vaga("vagas.teste", &c).is_ok());
    }

    #[test]
    #[ignore = "rede de verdade"]
    fn https_de_verdade() {
        let c = Cancelar::novo();
        let t = texto("https://www.webtoons.com/en/", &c, &Opcoes::default()).unwrap();
        assert!(t.contains("WEBTOON"), "{}", &t[..t.len().min(300)]);
        let e = bytes("https://localhost/", false, &c, &Opcoes::default()).unwrap_err();
        assert_eq!(e, ErroFonte::destino_bloqueado());
    }
}
