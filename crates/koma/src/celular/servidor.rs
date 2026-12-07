//! O servidor da rede de casa (`desktop/mobile-server.cjs`). Quem entra com o QR code ou com o
//! código de 6 dígitos vê a biblioteca e o leitor só para ler; o resto do serviço local (ajustes,
//! chaves, fila) fica fora de alcance. Um pedido por conexão, uma linha de execução por conexão.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const DIAS: u64 = 30;
const TENTATIVAS: u32 = 5;
const BLOQUEIO: Duration = Duration::from_secs(10 * 60);
const MAIOR_CABECALHO: u64 = 16 << 10;
/// O único corpo que passa é o de marcar como lido (JSON pequeno).
const MAIOR_CORPO: usize = 64 << 10;
const MAIS_CONEXOES: usize = 64;
const ESPERA: Duration = Duration::from_secs(30);
/// Prazo total para chegar a cabeça e o corpo do pedido: quem manda um byte por vez não segura a vaga.
const PRAZO: Duration = Duration::from_secs(15);
/// Conexões abertas ao mesmo tempo por endereço (um navegador abre umas seis).
const POR_ENDERECO: usize = 12;
/// Erros de código somados de todos os endereços: passou disso, o código de 6 dígitos para de valer
/// até o servidor religar (o QR code continua). Barra quem troca de endereço a cada tentativa.
const TETO_DE_ERROS: u32 = 30;
const HTML: &str = "text/html; charset=utf-8";
const TEXTO: &str = "text/plain; charset=utf-8";

/// O que `startMobileServer` recebe.
pub struct Config {
    /// 0 escolhe uma porta livre (testes).
    pub porta: u16,
    pub token: String,
    pub codigo: String,
    /// O endereço local do app, o mesmo das telas.
    pub destino: SocketAddr,
    /// O `koma-session` das telas.
    pub sessao: String,
    pub idioma: String,
}

struct Falha {
    vezes: u32,
    ate: Option<Instant>,
}

struct Estado {
    cfg: Config,
    sessoes: Mutex<HashMap<String, Instant>>,
    falhas: Mutex<HashMap<IpAddr, Falha>>,
    erros: AtomicU32,
    abertas: AtomicUsize,
    por_ip: Mutex<HashMap<IpAddr, usize>>,
    parar: AtomicBool,
}

fn travar<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Ligado enquanto existir; para ao sair de cena (`stop`).
pub struct Servidor {
    pub porta: u16,
    estado: Arc<Estado>,
    fio: Option<JoinHandle<()>>,
}

/// `startMobileServer`: escuta em 0.0.0.0 na porta dos ajustes.
pub fn iniciar(cfg: Config) -> io::Result<Servidor> {
    iniciar_em(Ipv4Addr::UNSPECIFIED, cfg)
}

fn iniciar_em(ip: Ipv4Addr, cfg: Config) -> io::Result<Servidor> {
    let ouvinte = TcpListener::bind((ip, cfg.porta))?;
    let porta = ouvinte.local_addr()?.port();
    let estado = Arc::new(Estado {
        cfg,
        sessoes: Mutex::default(),
        falhas: Mutex::default(),
        erros: AtomicU32::new(0),
        abertas: AtomicUsize::new(0),
        por_ip: Mutex::default(),
        parar: AtomicBool::new(false),
    });
    let e = estado.clone();
    let fio = thread::Builder::new()
        .name("koma-celular".into())
        .spawn(move || {
            for conexao in ouvinte.incoming() {
                if e.parar.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(conexao) = conexao else {
                    thread::sleep(Duration::from_millis(100));
                    continue;
                };
                let Ok(ip) = conexao.peer_addr().map(|a| a.ip()) else {
                    continue;
                };
                if e.abertas.fetch_add(1, Ordering::Relaxed) >= MAIS_CONEXOES {
                    e.abertas.fetch_sub(1, Ordering::Relaxed);
                    continue;
                }
                {
                    let mut por_ip = travar(&e.por_ip);
                    let n = por_ip.entry(ip).or_default();
                    if *n >= POR_ENDERECO {
                        drop(por_ip);
                        e.abertas.fetch_sub(1, Ordering::Relaxed);
                        continue;
                    }
                    *n += 1;
                }
                let e = e.clone();
                let _ = thread::Builder::new().spawn(move || {
                    let _ = atender(&e, conexao);
                    let mut por_ip = travar(&e.por_ip);
                    if let Some(n) = por_ip.get_mut(&ip) {
                        *n -= 1;
                        if *n == 0 {
                            por_ip.remove(&ip);
                        }
                    }
                    drop(por_ip);
                    e.abertas.fetch_sub(1, Ordering::Relaxed);
                });
            }
        })?;
    Ok(Servidor {
        porta,
        estado,
        fio: Some(fio),
    })
}

impl Drop for Servidor {
    fn drop(&mut self) {
        self.estado.parar.store(true, Ordering::Relaxed);
        // Acorda o `accept` parado; as conexões abertas terminam o pedido que já tinham.
        let _ = TcpStream::connect_timeout(
            &SocketAddr::from((Ipv4Addr::LOCALHOST, self.porta)),
            Duration::from_secs(1),
        );
        if let Some(f) = self.fio.take() {
            let _ = f.join();
        }
    }
}

/// `privateAddress`: só a própria máquina e as faixas da rede de casa.
fn endereco_privado(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v == Ipv4Addr::LOCALHOST || v.is_private(),
        IpAddr::V6(v) => match v.to_ipv4_mapped() {
            Some(v4) => endereco_privado(IpAddr::V4(v4)),
            None => {
                let s = v.segments()[0];
                v.is_loopback() || s & 0xfe00 == 0xfc00 || s == 0xfe80
            }
        },
    }
}

/// `allowed`, sobre o caminho cru: tudo que o navegador normalizaria (`..`, `%2e`, barras
/// dobradas ou invertidas) é recusado antes, para o app local não ver outro caminho.
fn permitido(metodo: &str, caminho: &str) -> bool {
    let baixo = caminho.to_ascii_lowercase();
    if ["..", "//", "\\", "%2e", "%2f", "%5c"]
        .iter()
        .any(|s| baixo.contains(s))
    {
        return false;
    }
    let Some(resto) = caminho.strip_prefix('/') else {
        return false;
    };
    let p: Vec<&str> = resto.split('/').collect();
    let palavra = |s: &str, extra: &[u8]| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || extra.contains(&b))
    };
    let numero = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let capitulo =
        matches!(p[..], ["api", "local", "works", o, "chapters", c] if numero(o) && numero(c));
    match metodo {
        "GET" => {
            capitulo
                || (p[0] == "movel" && p[1..].iter().all(|s| palavra(s, b"-")))
                // A página única das telas e o que ela carrega (wasm, estilos, letras).
                || matches!(p[..], ["koma-telas.js" | "koma-telas_bg.wasm"])
                || caminho.starts_with("/estilo/")
                || caminho.starts_with("/snippets/")
                || caminho.starts_with("/fonts/")
                || (p.len() == 1
                    && palavra(p[0], b".-")
                    && ["png", "svg", "ico", "webmanifest"].iter().any(|ext| {
                        p[0].len() > ext.len() + 1 && p[0].ends_with(&format!(".{ext}"))
                    }))
                || matches!(p[..], ["api", "local", "works"])
                || matches!(p[..], ["api", "local", "works", o] if numero(o))
                || matches!(p[..], ["api", "sections", s, "images", i, "original" | "translated", "view"]
                    if numero(s) && numero(i))
                || matches!(p[..], ["api", "local", "catalog", id, "cover"] if palavra(id, b":-"))
        }
        // Marcar como lido é o único pedido que muda alguma coisa.
        "POST" => capitulo,
        _ => false,
    }
}

/// Comparação sem atalho: o tempo não diz quantos caracteres acertaram.
fn iguais(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && std::hint::black_box(a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y))) == 0
}

struct Pedido {
    metodo: String,
    alvo: String,
    /// Nomes em minúsculas, na ordem em que chegaram.
    cab: Vec<(String, String)>,
}

impl Pedido {
    fn cab(&self, nome: &str) -> Option<&str> {
        self.cab
            .iter()
            .find(|(n, _)| n == nome)
            .map(|(_, v)| v.as_str())
    }

    /// Tamanho do corpo: `Err` com o status quando não dá para aceitar.
    fn tamanho(&self, limite: usize) -> Result<usize, u16> {
        if self.cab("transfer-encoding").is_some() {
            return Err(400);
        }
        let n = match self.cab("content-length") {
            None => 0,
            Some(v) => v.parse::<usize>().map_err(|_| 400u16)?,
        };
        if n > limite { Err(413) } else { Ok(n) }
    }
}

/// Lê a linha de pedido e os cabeçalhos; `Err` com o status da recusa.
fn ler_cabeca(r: &mut impl BufRead) -> Result<Pedido, u16> {
    let mut linhas = Vec::new();
    let mut lido = 0u64;
    loop {
        let mut linha = Vec::new();
        let n = r
            .by_ref()
            .take(MAIOR_CABECALHO - lido)
            .read_until(b'\n', &mut linha)
            .map_err(|_| 400u16)?;
        lido += n as u64;
        if !linha.ends_with(b"\n") {
            return Err(if lido >= MAIOR_CABECALHO { 431 } else { 400 });
        }
        let linha = String::from_utf8(linha).map_err(|_| 400u16)?;
        let linha = linha.trim_end_matches(['\r', '\n']).to_string();
        if linha.is_empty() {
            break;
        }
        linhas.push(linha);
    }
    let mut it = linhas.into_iter();
    let primeira = it.next().ok_or(400u16)?;
    let mut partes = primeira.split(' ');
    let (Some(metodo), Some(alvo), Some(versao), None) =
        (partes.next(), partes.next(), partes.next(), partes.next())
    else {
        return Err(400);
    };
    if !versao.starts_with("HTTP/1.") || metodo.is_empty() {
        return Err(400);
    }
    let mut cab = Vec::new();
    for l in it {
        let (n, v) = l.split_once(':').ok_or(400u16)?;
        if n.is_empty() || n.bytes().any(|b| !b.is_ascii_graphic()) {
            return Err(400);
        }
        cab.push((n.to_ascii_lowercase(), v.trim().to_string()));
    }
    Ok(Pedido {
        metodo: metodo.into(),
        alvo: alvo.into(),
        cab,
    })
}

fn motivo(status: u16) -> &'static str {
    match status {
        200 => "OK",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        _ => "Bad Gateway",
    }
}

/// `send`.
fn enviar(s: &mut impl Write, status: u16, corpo: &str, tipo: &str) -> io::Result<()> {
    write!(
        s,
        "HTTP/1.1 {status} {}\r\nContent-Type: {tipo}\r\nCache-Control: no-store\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{corpo}",
        motivo(status),
        corpo.len()
    )
}

fn ir_para_movel(s: &mut impl Write, cookie: Option<&str>) -> io::Result<()> {
    let cookie = cookie.map_or(String::new(), |c| {
        format!(
            "Set-Cookie: koma-mobile={c}; HttpOnly; SameSite=Lax; Path=/; Max-Age={}\r\n",
            DIAS * 86400
        )
    });
    write!(
        s,
        "HTTP/1.1 302 Found\r\n{cookie}Location: /movel\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
}

/// `TEXT`: título, dica, entrar, código errado, bloqueado.
fn textos(idioma: &str) -> [&'static str; 5] {
    match idioma {
        "en" => [
            "KOMA on your phone",
            "Enter the 6-digit code shown in Settings → Read on your phone, on the computer.",
            "Enter",
            "Wrong code.",
            "Too many attempts. Wait a few minutes.",
        ],
        "es" => [
            "KOMA en el móvil",
            "Escribe el código de 6 dígitos que aparece en Preferencias → Leer en el móvil, en el ordenador.",
            "Entrar",
            "Código incorrecto.",
            "Demasiados intentos. Espera unos minutos.",
        ],
        _ => [
            "KOMA no celular",
            "Digite o código de 6 dígitos que aparece em Preferências → Ler no celular, no computador.",
            "Entrar",
            "Código errado.",
            "Muitas tentativas. Espere alguns minutos.",
        ],
    }
}

/// `loginPage`.
fn pagina_de_entrada(idioma: &str, aviso: Option<&str>) -> String {
    let esc = |v: &str| {
        v.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let [titulo, dica, entrar, _, _] = textos(idioma);
    let aviso = aviso.map_or(String::new(), |m| {
        format!(r#"<p class="error">{}</p>"#, esc(m))
    });
    format!(
        r#"<!doctype html><html lang="{}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{}</title>
<style>body{{margin:0;font-family:system-ui,sans-serif;background:#f3eee6;color:#141414;display:grid;place-items:center;min-height:100vh}}form{{display:flex;flex-direction:column;gap:12px;padding:24px;box-sizing:border-box;width:calc(100% - 32px);max-width:340px;border:3px solid #141414;background:#fbf8f3;box-shadow:6px 6px 0 #141414}}h1{{margin:0;font-size:22px}}input{{font-size:28px;letter-spacing:.3em;text-align:center;padding:8px;border:2px solid #141414}}button{{font-size:18px;padding:10px;background:#c62a43;color:#fff;border:0}}p{{margin:0}}.error{{color:#c62a43;font-weight:700}}</style></head>
<body><form method="post" action="/entrar"><h1>{}</h1><p>{}</p>{aviso}<input name="code" inputmode="numeric" autocomplete="one-time-code" pattern="\d{{6}}" maxlength="6" required autofocus><button>{}</button></form></body></html>"#,
        esc(idioma),
        esc(titulo),
        esc(titulo),
        esc(dica),
        esc(entrar)
    )
}

fn nova_sessao(e: &Estado) -> String {
    let mut b = [0u8; 24];
    getrandom::fill(&mut b).expect("gerador aleatório do sistema");
    let id: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let vence = Instant::now() + Duration::from_secs(DIAS * 86400);
    travar(&e.sessoes).insert(id.clone(), vence);
    id
}

/// `sessionOf`: o primeiro `koma-mobile=<48 hex>` dos cookies, ainda válido.
fn tem_sessao(e: &Estado, p: &Pedido) -> bool {
    let cookies: Vec<&str> = p
        .cab
        .iter()
        .filter(|(n, _)| n == "cookie")
        .map(|(_, v)| v.as_str())
        .collect();
    let cookies = cookies.join("; ");
    let id = cookies.split(';').find_map(|c| {
        let v = c.trim_start().strip_prefix("koma-mobile=")?;
        let id = v.get(..48)?;
        id.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            .then_some(id)
    });
    let Some(id) = id else {
        return false;
    };
    let agora = Instant::now();
    // Passa por todas, sem parar na primeira, para o tempo não dizer nada.
    travar(&e.sessoes).iter().fold(false, |achou, (s, vence)| {
        achou | (iguais(s.as_bytes(), id.as_bytes()) & (*vence > agora))
    })
}

fn param(consulta: &str, nome: &str) -> Option<String> {
    url::form_urlencoded::parse(consulta.as_bytes())
        .find(|(n, _)| n == nome)
        .map(|(_, v)| v.into_owned())
}

/// Leitura com prazo total, não só por leitura.
struct ComPrazo {
    s: TcpStream,
    ate: Instant,
}

impl Read for ComPrazo {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let falta = self.ate.saturating_duration_since(Instant::now());
        if falta.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.s.set_read_timeout(Some(falta))?;
        self.s.read(b)
    }
}

fn atender(e: &Estado, conexao: TcpStream) -> io::Result<()> {
    let ip = conexao.peer_addr()?.ip();
    if !endereco_privado(ip) {
        return Ok(());
    }
    conexao.set_write_timeout(Some(ESPERA))?;
    let mut leitor = BufReader::new(ComPrazo {
        s: conexao.try_clone()?,
        ate: Instant::now() + PRAZO,
    });
    let mut s = conexao;
    let p = match ler_cabeca(&mut leitor) {
        Ok(p) => p,
        Err(st) => return enviar(&mut s, st, "Bad request", TEXTO),
    };
    // Só a forma `/caminho?consulta`: sem endereço absoluto, `*`, `#` ou caracteres de controle.
    if !p.alvo.starts_with('/') || p.alvo.bytes().any(|b| !b.is_ascii_graphic() || b == b'#') {
        return enviar(&mut s, 400, "Bad request", TEXTO);
    }
    let (caminho, consulta) = p.alvo.split_once('?').unwrap_or((&p.alvo, ""));
    let t = textos(&e.cfg.idioma);
    // QR code: o link traz o token comprido; o código de 6 dígitos é para digitar.
    if p.metodo == "GET"
        && caminho == "/"
        && let Some(k) = param(consulta, "k").filter(|k| !k.is_empty())
    {
        if iguais(k.as_bytes(), e.cfg.token.as_bytes()) {
            return ir_para_movel(&mut s, Some(&nova_sessao(e)));
        }
        return enviar(
            &mut s,
            403,
            &pagina_de_entrada(&e.cfg.idioma, Some(t[3])),
            HTML,
        );
    }
    if p.metodo == "POST" && caminho == "/entrar" {
        return entrar(e, ip, &p, &mut leitor, &mut s);
    }
    if !tem_sessao(e, &p) {
        return enviar(&mut s, 401, &pagina_de_entrada(&e.cfg.idioma, None), HTML);
    }
    if caminho == "/" {
        return ir_para_movel(&mut s, None);
    }
    if !permitido(&p.metodo, caminho) {
        return enviar(&mut s, 404, "Not found", TEXTO);
    }
    repassar(e, &p, &mut leitor, &mut s)
}

/// `POST /entrar`: cinco erros seguidos bloqueiam aquele endereço por dez minutos. Conferir,
/// comparar e contar acontecem com a mesma trava, para pedidos ao mesmo tempo não passarem dos cinco.
fn entrar(
    e: &Estado,
    ip: IpAddr,
    p: &Pedido,
    leitor: &mut impl Read,
    s: &mut impl Write,
) -> io::Result<()> {
    let t = textos(&e.cfg.idioma);
    let n = match p.tamanho(200) {
        Ok(n) => n,
        Err(st) => return enviar(s, st, "Bad request", TEXTO),
    };
    let mut corpo = vec![0; n];
    leitor.read_exact(&mut corpo)?;
    let digitado = param(&String::from_utf8_lossy(&corpo), "code").unwrap_or_default();
    let certo = digitado.len() == 6
        && digitado.bytes().all(|b| b.is_ascii_digit())
        && iguais(digitado.as_bytes(), e.cfg.codigo.as_bytes());
    let agora = Instant::now();
    let mut falhas = travar(&e.falhas);
    let bloqueado = e.erros.load(Ordering::Relaxed) >= TETO_DE_ERROS
        || falhas
            .get(&ip)
            .is_some_and(|f| f.ate.is_some_and(|a| a > agora));
    if bloqueado {
        drop(falhas);
        return enviar(s, 429, &pagina_de_entrada(&e.cfg.idioma, Some(t[4])), HTML);
    }
    if certo {
        falhas.remove(&ip);
        drop(falhas);
        return ir_para_movel(s, Some(&nova_sessao(e)));
    }
    e.erros.fetch_add(1, Ordering::Relaxed);
    let f = falhas.entry(ip).or_insert(Falha {
        vezes: 0,
        ate: None,
    });
    f.vezes += 1;
    if f.vezes >= TENTATIVAS {
        f.vezes = 0;
        f.ate = Some(agora + BLOQUEIO);
    }
    drop(falhas);
    enviar(s, 403, &pagina_de_entrada(&e.cfg.idioma, Some(t[3])), HTML)
}

/// Cabeçalhos do celular que seguem para o app: só os de leitura de página. O resto, inclusive o
/// que fingiria outra origem ou sessão, fica.
fn segue(nome: &str) -> bool {
    const DENTRO: [&str; 15] = [
        "accept",
        "accept-language",
        "accept-encoding",
        "content-type",
        "range",
        "if-range",
        "if-none-match",
        "if-modified-since",
        "cache-control",
        "pragma",
        "user-agent",
        "sec-fetch-dest",
        "sec-fetch-mode",
        "sec-fetch-user",
        "purpose",
    ];
    DENTRO.contains(&nome)
}

/// Repassa ao app local como se fosse a janela (mesma origem e sessão), sem os cookies dele.
fn repassar(e: &Estado, p: &Pedido, leitor: &mut impl Read, s: &mut impl Write) -> io::Result<()> {
    let n = match p.tamanho(MAIOR_CORPO) {
        Ok(n) => n,
        Err(st) => return enviar(s, st, "Bad request", TEXTO),
    };
    let mut corpo = vec![0; n];
    leitor.read_exact(&mut corpo)?;
    let c = &e.cfg;
    let host = c.destino.to_string();
    let mut cabeca = format!(
        "{} {} HTTP/1.1\r\nHost: {host}\r\nCookie: koma-session={}; koma-lang={}\r\nConnection: close\r\n",
        p.metodo, p.alvo, c.sessao, c.idioma
    );
    if p.metodo == "POST" {
        cabeca += &format!("Origin: http://{host}\r\n");
    }
    if n > 0 || p.metodo == "POST" {
        cabeca += &format!("Content-Length: {n}\r\n");
    }
    for (nome, v) in p.cab.iter().filter(|(nome, _)| segue(nome)) {
        cabeca += &format!("{nome}: {v}\r\n");
    }
    cabeca += "\r\n";
    let resposta =
        TcpStream::connect_timeout(&c.destino, Duration::from_secs(5)).and_then(|mut a| {
            a.set_read_timeout(Some(Duration::from_secs(300)))?;
            a.write_all(cabeca.as_bytes())?;
            a.write_all(&corpo)?;
            let mut r = BufReader::new(a);
            let mut topo = String::new();
            let mut lido = 0;
            loop {
                let mut l = String::new();
                let n = r.read_line(&mut l)?;
                lido += n;
                if n == 0 || lido > 64 << 10 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                if l == "\r\n" || l == "\n" {
                    break;
                }
                let nome = l.split(':').next().unwrap_or("").to_ascii_lowercase();
                if !topo.is_empty()
                    && matches!(nome.as_str(), "set-cookie" | "connection" | "keep-alive")
                {
                    continue;
                }
                topo += &l;
            }
            Ok((topo, r))
        });
    match resposta {
        Ok((topo, mut r)) => {
            s.write_all(topo.as_bytes())?;
            s.write_all(b"Connection: close\r\n\r\n")?;
            io::copy(&mut r, s).map(|_| ())
        }
        Err(_) => enviar(s, 502, "KOMA", TEXTO),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, channel};

    const TOKEN: &str = "96bc10e7f41b9365751284ac96cd0e36";
    const CODIGO: &str = "319944";
    const SESSAO: &str = "sessao-das-telas";

    /// O app local de mentira: guarda cada pedido que chega e responde `ok` com um cookie próprio.
    fn falso() -> (SocketAddr, Receiver<Pedido>) {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let end = l.local_addr().unwrap();
        let (tx, rx) = channel();
        thread::spawn(move || {
            for c in l.incoming().flatten() {
                let mut r = BufReader::new(c.try_clone().unwrap());
                let Ok(p) = ler_cabeca(&mut r) else { continue };
                let n = p.tamanho(usize::MAX).unwrap();
                let mut corpo = vec![0; n];
                r.read_exact(&mut corpo).unwrap();
                let mut c = c;
                let _ = c.write_all(
                    b"HTTP/1.1 200 OK\r\nSet-Cookie: koma-session=vazou\r\nConnection: keep-alive\r\nContent-Length: 2\r\n\r\nok",
                );
                if tx.send(p).is_err() {
                    return;
                }
            }
        });
        (end, rx)
    }

    fn ligar() -> (Servidor, Receiver<Pedido>, SocketAddr) {
        let (destino, rx) = falso();
        let s = iniciar_em(
            Ipv4Addr::LOCALHOST,
            Config {
                porta: 0,
                token: TOKEN.into(),
                codigo: CODIGO.into(),
                destino,
                sessao: SESSAO.into(),
                idioma: "pt-BR".into(),
            },
        )
        .unwrap();
        (s, rx, destino)
    }

    /// Manda o pedido cru e devolve (status, resposta inteira).
    fn pedir(s: &Servidor, cru: &str) -> (u16, String) {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, s.porta)).unwrap();
        c.write_all(cru.as_bytes()).unwrap();
        let mut r = String::new();
        let _ = c.read_to_string(&mut r);
        (r[9..12].parse().unwrap_or(0), r)
    }

    fn get(s: &Servidor, alvo: &str, cookie: &str) -> u16 {
        let cab = if cookie.is_empty() {
            String::new()
        } else {
            format!("Cookie: {cookie}\r\n")
        };
        pedir(s, &format!("GET {alvo} HTTP/1.1\r\nHost: x\r\n{cab}\r\n")).0
    }

    fn entrar(s: &Servidor, codigo: &str) -> (u16, String) {
        let corpo = format!("code={codigo}");
        pedir(
            s,
            &format!(
                "POST /entrar HTTP/1.1\r\nHost: x\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{corpo}",
                corpo.len()
            ),
        )
    }

    fn cookie_de(resposta: &str) -> String {
        let l = resposta
            .lines()
            .find_map(|l| l.strip_prefix("Set-Cookie: "))
            .unwrap();
        assert!(
            l.ends_with("; HttpOnly; SameSite=Lax; Path=/; Max-Age=2592000"),
            "{l}"
        );
        let c = l.split(';').next().unwrap().to_string();
        assert_eq!(c.len(), "koma-mobile=".len() + 48);
        c
    }

    fn sem_repasse(rx: &Receiver<Pedido>) {
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
    }

    #[test]
    fn rotas_liberadas_seguem_com_os_cookies_das_telas() {
        let (s, rx, destino) = ligar();
        let (st, r) = entrar(&s, CODIGO);
        assert_eq!(st, 302);
        assert!(r.contains("Location: /movel\r\n"));
        let cookie = cookie_de(&r);
        let liberadas = [
            ("GET", "/movel"),
            ("GET", "/movel/obras/12/ler-3"),
            ("GET", "/movel/obras?pagina=2"),
            ("GET", "/koma-telas.js"),
            ("GET", "/koma-telas_bg.wasm"),
            ("GET", "/estilo/tinta.css"),
            ("GET", "/snippets/koma-telas-05893a4c/js/pdf.js"),
            ("GET", "/fonts/inter.woff2"),
            ("GET", "/icon-192.png"),
            ("GET", "/favicon.ico"),
            ("GET", "/manifest.webmanifest"),
            ("GET", "/koma.logo.svg"),
            ("GET", "/api/local/works"),
            ("GET", "/api/local/works/7"),
            ("GET", "/api/local/works/7/chapters/31"),
            ("POST", "/api/local/works/7/chapters/31"),
            ("GET", "/api/sections/4/images/9/original/view"),
            ("GET", "/api/sections/4/images/9/translated/view"),
            ("GET", "/api/local/catalog/mangadex:abc-12/cover"),
        ];
        for (metodo, alvo) in liberadas {
            let corpo = if metodo == "POST" { "{}" } else { "" };
            let (st, r) = pedir(
                &s,
                &format!(
                    "{metodo} {alvo} HTTP/1.1\r\nHost: evil.example\r\nCookie: outro=1; {cookie}\r\nOrigin: http://evil.example\r\nReferer: http://evil.example/\r\nSec-Fetch-Site: cross-site\r\nX-Forwarded-Host: evil.example\r\nAuthorization: Bearer roubado\r\nX-Outro: 1\r\nAccept: */*\r\nContent-Length: {}\r\n\r\n{corpo}",
                    corpo.len()
                ),
            );
            assert_eq!(st, 200, "{metodo} {alvo}");
            assert!(r.ends_with("\r\n\r\nok"), "{r}");
            assert!(
                !r.contains("vazou")
                    && r.contains("Connection: close\r\n")
                    && !r.contains("keep-alive")
            );
            let p = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!((p.metodo.as_str(), p.alvo.as_str()), (metodo, alvo));
            assert_eq!(p.cab("host"), Some(destino.to_string().as_str()));
            assert_eq!(
                p.cab("cookie"),
                Some(format!("koma-session={SESSAO}; koma-lang=pt-BR").as_str())
            );
            assert_eq!(p.cab("accept"), Some("*/*"));
            let origem = format!("http://{destino}");
            assert_eq!(
                p.cab("origin"),
                (metodo == "POST").then_some(origem.as_str())
            );
            for fora in [
                "referer",
                "sec-fetch-site",
                "x-forwarded-host",
                "authorization",
                "x-outro",
            ] {
                assert_eq!(p.cab(fora), None, "{fora}");
            }
            assert_eq!(p.cab.iter().filter(|(n, _)| n == "cookie").count(), 1);
        }
        // A raiz leva ao leitor, sem passar ao app.
        assert_eq!(get(&s, "/", &cookie), 302);
        sem_repasse(&rx);
    }

    #[test]
    fn recusas() {
        let (s, rx, destino) = ligar();
        let cookie = cookie_de(&entrar(&s, CODIGO).1);
        let recusadas = [
            ("GET", "/movel/../api/local/settings"),
            ("GET", "/estilo/../../api/local/settings"),
            ("GET", "/snippets/%2e%2e/%2E%2E/api/local/settings"),
            ("GET", "/fonts/%2e%2e%2fapi%2flocal%2fsettings"),
            ("GET", "/estilo/..%5capi"),
            ("GET", "/movel.txt"),
            ("GET", "/koma-telas.js/x"),
            ("GET", "/pdf/pdf.min.mjs"),
            ("GET", "//api/local/works"),
            ("GET", "/api/local//works"),
            ("GET", "/fonts//etc/passwd"),
            ("GET", "/api/local/settings"),
            ("GET", "/api/local/mobile"),
            ("GET", "/api/local/works/7/pages"),
            ("GET", "/api/local/works/x"),
            ("GET", "/inicio"),
            ("GET", "/movel/"),
            ("GET", "/movel/.."),
            ("GET", "/movel/obra/3/%24d%24id.txt"),
            ("GET", "/inicio.txt"),
            ("GET", "/.png"),
            ("DELETE", "/api/local/works/7"),
            ("PUT", "/api/local/works/7/chapters/31"),
            ("PATCH", "/api/local/works/7/chapters/31"),
            ("POST", "/api/local/works"),
            ("POST", "/movel"),
            ("HEAD", "/movel"),
            ("OPTIONS", "/api/local/works"),
            // Consulta tentando levar outro caminho.
            ("GET", "/api/local/settings?/movel"),
            ("GET", "/api/local/works/7/x?/api/local/works/7"),
            ("GET", "/movel%3f/../api/local/settings"),
        ];
        for (metodo, alvo) in recusadas {
            let (st, _) = pedir(
                &s,
                &format!(
                    "{metodo} {alvo} HTTP/1.1\r\nHost: x\r\nCookie: {cookie}\r\nContent-Length: 0\r\n\r\n"
                ),
            );
            assert_eq!(st, 404, "{metodo} {alvo}");
            sem_repasse(&rx);
        }
        // A consulta segue inteira, mas o caminho que o app vê é só o liberado.
        assert_eq!(get(&s, "/movel?x=/../../api/local/settings", &cookie), 200);
        let p = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(p.alvo, "/movel?x=/../../api/local/settings");
        // Brincadeiras de endereço: forma absoluta, `*`, `#`, espaço, `Host` apontando para o app.
        for alvo in [
            format!("http://{destino}/api/local/settings"),
            "*".into(),
            "/movel#/../../api/local/settings".into(),
        ] {
            assert_eq!(get(&s, &alvo, &cookie), 400, "{alvo}");
        }
        let (st, _) = pedir(
            &s,
            &format!(
                "GET /api/local/settings HTTP/1.1\r\nHost: {destino}\r\nCookie: {cookie}\r\n\r\n"
            ),
        );
        assert_eq!(st, 404);
        let (st, _) = pedir(
            &s,
            &format!("GET /movel /x HTTP/1.1\r\nCookie: {cookie}\r\n\r\n"),
        );
        assert_eq!(st, 400);
        sem_repasse(&rx);
        // Corpo grande demais, corpo em pedaços e cabeçalho sem fim.
        let (st, _) = pedir(
            &s,
            &format!(
                "POST /api/local/works/7/chapters/31 HTTP/1.1\r\nCookie: {cookie}\r\nContent-Length: {}\r\n\r\n",
                MAIOR_CORPO + 1
            ),
        );
        assert_eq!(st, 413);
        let (st, _) = pedir(
            &s,
            &format!(
                "POST /api/local/works/7/chapters/31 HTTP/1.1\r\nCookie: {cookie}\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"
            ),
        );
        assert_eq!(st, 400);
        let (st, _) = pedir(&s, "POST /entrar HTTP/1.1\r\nContent-Length: 201\r\n\r\n");
        assert_eq!(st, 413);
        let (st, _) = pedir(
            &s,
            &format!(
                "GET /movel HTTP/1.1\r\nX-A: {}\r\n\r\n",
                "a".repeat(20 << 10)
            ),
        );
        assert_eq!(st, 431);
        sem_repasse(&rx);
    }

    #[test]
    fn sem_cookie_cookie_falso_e_sessao_vencida() {
        let (s, rx, _) = ligar();
        let (st, r) = pedir(&s, "GET /api/local/works HTTP/1.1\r\n\r\n");
        assert_eq!(st, 401);
        assert!(
            r.contains("<form method=\"post\" action=\"/entrar\">")
                && r.contains("Cache-Control: no-store")
        );
        let falso = format!("koma-mobile={}", "ab".repeat(24));
        assert_eq!(get(&s, "/api/local/works", &falso), 401);
        assert_eq!(
            get(
                &s,
                "/api/local/works",
                &format!("koma-mobile={}", "a".repeat(47))
            ),
            401
        );
        assert_eq!(
            get(
                &s,
                "/api/local/works",
                &format!("koma-mobile={}", "A".repeat(48))
            ),
            401
        );
        let cookie = cookie_de(&entrar(&s, CODIGO).1);
        assert_eq!(get(&s, "/api/local/works", &format!("x{cookie}")), 401);
        assert_eq!(get(&s, "/api/local/works", &cookie), 200);
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // A mesma sessão, vencida.
        let id = &cookie["koma-mobile=".len()..];
        let ontem = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        travar(&s.estado.sessoes).insert(id.into(), ontem);
        assert_eq!(get(&s, "/api/local/works", &cookie), 401);
        sem_repasse(&rx);
    }

    #[test]
    fn codigo_errado_ate_o_bloqueio() {
        let (s, rx, _) = ligar();
        for errado in ["000000", "31994", "3199440", "31994a", "", "000001"] {
            let (st, r) = entrar(&s, errado);
            if st == 429 {
                break;
            }
            assert_eq!(st, 403, "{errado}");
            assert!(r.contains("Código errado.") && !r.contains("Set-Cookie"));
        }
        // Cinco erros bloqueiam: o código certo também é recusado enquanto durar.
        let (st, r) = entrar(&s, CODIGO);
        assert_eq!(st, 429);
        assert!(r.contains("Muitas tentativas.") && !r.contains("Set-Cookie"));
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        travar(&s.estado.falhas).get_mut(&ip).unwrap().ate =
            Instant::now().checked_sub(Duration::from_secs(1));
        assert_eq!(entrar(&s, CODIGO).0, 302);
        assert!(!travar(&s.estado.falhas).contains_key(&ip));
        // O link do QR code: token errado é recusado, o certo entra.
        assert_eq!(get(&s, "/?k=00000000000000000000000000000000", ""), 403);
        assert_eq!(get(&s, "/?k=96bc", ""), 403);
        let (st, r) = pedir(&s, &format!("GET /?k={TOKEN} HTTP/1.1\r\n\r\n"));
        assert_eq!(st, 302);
        assert_eq!(get(&s, "/movel", &cookie_de(&r)), 200);
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn pedidos_ao_mesmo_tempo_nao_passam_de_cinco_erros() {
        let (s, _rx, _) = ligar();
        let s = Arc::new(s);
        let fios: Vec<_> = (0..10)
            .map(|_| {
                let s = s.clone();
                thread::spawn(move || entrar(&s, "000000").0)
            })
            .collect();
        let st: Vec<u16> = fios.into_iter().map(|f| f.join().unwrap()).collect();
        assert_eq!(st.iter().filter(|&&x| x == 403).count(), 5, "{st:?}");
        assert_eq!(st.iter().filter(|&&x| x == 429).count(), 5, "{st:?}");
    }

    #[test]
    fn teto_de_erros_desliga_o_codigo_mas_nao_o_qr() {
        let (s, _rx, _) = ligar();
        s.estado.erros.store(TETO_DE_ERROS, Ordering::Relaxed);
        assert_eq!(entrar(&s, CODIGO).0, 429);
        let (st, _) = pedir(&s, &format!("GET /?k={TOKEN} HTTP/1.1\r\n\r\n"));
        assert_eq!(st, 302);
    }

    #[test]
    fn pedido_lento_cai_no_prazo_e_libera_a_vaga() {
        let (s, _rx, _) = ligar();
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, s.porta)).unwrap();
        c.set_read_timeout(Some(PRAZO + Duration::from_secs(10)))
            .unwrap();
        c.write_all(b"GET /movel HTTP/1.1\r\n").unwrap();
        let comeco = Instant::now();
        let mut r = Vec::new();
        let _ = c.read_to_end(&mut r);
        assert!(comeco.elapsed() < PRAZO + Duration::from_secs(5));
        while s.estado.abertas.load(Ordering::Relaxed) != 0 || !travar(&s.estado.por_ip).is_empty()
        {
            assert!(comeco.elapsed() < PRAZO + Duration::from_secs(5));
            thread::yield_now();
        }
    }

    #[test]
    fn conexoes_demais_do_mesmo_endereco_sao_fechadas() {
        let (s, _rx, _) = ligar();
        let presas: Vec<_> = (0..POR_ENDERECO)
            .map(|_| TcpStream::connect((Ipv4Addr::LOCALHOST, s.porta)).unwrap())
            .collect();
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let comeco = Instant::now();
        while travar(&s.estado.por_ip).get(&ip) != Some(&POR_ENDERECO) {
            assert!(comeco.elapsed() < Duration::from_secs(5));
            thread::yield_now();
        }
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, s.porta)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut r = Vec::new();
        assert_eq!(c.read_to_end(&mut r).unwrap_or(0), 0);
        drop(presas);
    }

    #[test]
    fn so_a_rede_de_casa() {
        for (ip, ok) in [
            ("127.0.0.1", true),
            ("127.0.0.2", false),
            ("10.1.2.3", true),
            ("192.168.0.5", true),
            ("172.16.0.1", true),
            ("172.32.0.1", false),
            ("8.8.8.8", false),
            ("::1", true),
            ("fd12:3456::1", true),
            ("fe80::1", true),
            ("2001:db8::1", false),
            ("::ffff:192.168.1.2", true),
            ("::ffff:1.1.1.1", false),
        ] {
            assert_eq!(endereco_privado(ip.parse().unwrap()), ok, "{ip}");
        }
    }

    #[test]
    fn para_e_solta_a_porta() {
        let (s, _, _) = ligar();
        let porta = s.porta;
        drop(s);
        // Ocupar a porta prova que ela foi solta. Conectar nela falhava às vezes: o sistema
        // pode escolher a mesma porta como origem e a conexão se liga a si mesma.
        assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, porta)).is_ok());
        assert!(iguais(b"abc", b"abc") && !iguais(b"abc", b"abd") && !iguais(b"ab", b"abc"));
    }
}
