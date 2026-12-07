//! As rotas `/api`, todas em Rust desde a fase 8 (a ponte saiu). As guardas são as
//! mesmas da versão anterior do KOMA: `proxy.ts` para todas e `requireUser`/`requireAdmin`/`personalAccess`
//! em cada rota.

pub mod anilist;
pub mod armazenamento;
pub mod biblioteca;
pub mod celular;
pub mod config;
pub mod desempenho;
pub mod fontes;
pub mod revisao;
pub mod secoes;
pub mod traducao;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use hyper::header::{HeaderMap, HeaderValue};
use hyper::{Method, StatusCode};
use koma::segredos::Cofre;
use koma::sessao::Usuario;
use rusqlite::Connection;
use serde_json::{Value, json};

pub struct Motor {
    pub banco: Mutex<Connection>,
    pub cofre: Cofre,
    pub dados: PathBuf,
    /// Um só por processo: a fila e as autorizações da tradução são dele.
    pub tradutor: Arc<koma::traducao::Tradutor>,
}

impl Motor {
    pub fn abrir(dados: PathBuf) -> Result<Motor, String> {
        Ok(Motor {
            banco: Mutex::new(koma::banco::abrir(&dados)?),
            cofre: Cofre::abrir(&dados)?,
            tradutor: Arc::new(koma::traducao::Tradutor::novo(
                &dados,
                Arc::new(koma::traducao::Provedores::novo(&dados)),
            )),
            dados,
        })
    }

    pub fn banco(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.banco.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A sessão local das telas, criada direto no banco (era o `POST /api/local/bootstrap`), e o
    /// idioma da interface para o cookie e o menu.
    pub fn sessao(&self) -> Result<(String, String), String> {
        let mut c = self.banco();
        let (token, _) = koma::sessao::criar(&mut c)
            .map_err(|e| format!("não foi possível abrir sua biblioteca local: {e}"))?;
        Ok((token, koma::configuracoes::idioma_da_interface(&c)))
    }
}

pub struct Pedido {
    pub metodo: Method,
    /// Só o caminho, sem `?consulta`.
    pub caminho: String,
    /// O que vem depois do `?`, sem ele (vazio quando não há).
    pub consulta: String,
    pub cab: HeaderMap,
    pub corpo: Bytes,
}

pub struct Resposta {
    pub status: StatusCode,
    pub corpo: Vec<u8>,
    pub cab: Vec<(&'static str, String)>,
}

pub fn json(status: StatusCode, valor: &Value) -> Resposta {
    Resposta {
        status,
        corpo: serde_json::to_vec(valor).unwrap_or_default(),
        cab: vec![("content-type", "application/json".into())],
    }
}

pub fn ok(valor: &Value) -> Resposta {
    json(StatusCode::OK, valor)
}

/// `Cache-Control: no-store`, que a maioria dos GETs põe.
pub fn sem_cache(mut r: Resposta) -> Resposta {
    r.cab.push(("cache-control", "no-store".into()));
    r
}

pub fn mensagem(status: StatusCode, texto: &str) -> Resposta {
    json(status, &json!({ "message": texto }))
}

pub fn sem_sessao() -> Resposta {
    json(
        StatusCode::UNAUTHORIZED,
        &json!({ "message": "Token inválido ou expirado", "error": "Unauthorized", "statusCode": 401 }),
    )
}

pub fn proibido() -> Resposta {
    json(
        StatusCode::FORBIDDEN,
        &json!({ "message": "Acesso negado", "error": "Forbidden", "statusCode": 403 }),
    )
}

pub fn erro_interno() -> Resposta {
    mensagem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Erro interno do servidor.",
    )
}

fn primeiro(cab: &HeaderMap, nome: &str) -> Option<String> {
    cab.get(nome)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

impl Pedido {
    pub fn cookie(&self, nome: &str) -> Option<String> {
        self.cab
            .get_all("cookie")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|par| par.trim().split_once('='))
            .rfind(|(n, _)| *n == nome) // a ponte fica com o último cookie repetido
            .map(|(_, v)| v.to_string())
    }

    fn bearer(&self) -> Option<String> {
        let a = self.cab.get("authorization")?.to_str().ok()?;
        let (tipo, resto) = a.split_once(char::is_whitespace)?;
        let t = resto.trim();
        (tipo.eq_ignore_ascii_case("bearer") && !t.is_empty()).then(|| t.to_string())
    }

    /// `getRequestAuthToken`: o cookie da sessão vence o `Authorization: Bearer`.
    pub fn token(&self) -> Option<String> {
        self.cookie("koma-session")
            .filter(|t| !t.is_empty())
            .or_else(|| self.bearer())
    }

    /// `isTrustedOrigin`: a origem tem de ser `http://<host>` (ou o protocolo encaminhado).
    pub fn origem_confiavel(&self) -> bool {
        let (Some(origem), Some(host)) = (
            primeiro(&self.cab, "origin"),
            primeiro(&self.cab, "x-forwarded-host").or_else(|| primeiro(&self.cab, "host")),
        ) else {
            return false;
        };
        let proto = primeiro(&self.cab, "x-forwarded-proto").unwrap_or_else(|| "http".into());
        origem == format!("{proto}://{host}")
    }

    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.corpo).ok()
    }

    /// Valor de `?nome=` já decodificado (o primeiro, como `searchParams.get`).
    pub fn param(&self, nome: &str) -> Option<String> {
        url::form_urlencoded::parse(self.consulta.as_bytes())
            .find(|(n, _)| n == nome)
            .map(|(_, v)| v.into_owned())
    }

    /// Partes do caminho sem a primeira barra: `/api/local/works/3` vira `["api","local","works","3"]`.
    pub fn partes(&self) -> Vec<&str> {
        self.caminho.trim_start_matches('/').split('/').collect()
    }
}

/// Caminhos que o Rust responde: toda rota `/api/` (as do atual estão todas aqui). O resto (as
/// páginas) vai à ponte em fluxo, sem passar pela memória.
pub fn talvez_rust(caminho: &str) -> bool {
    caminho.starts_with("/api/")
}

/// A resposta para o pedido `/api`, sempre `Some`. Roda fora do laço assíncrono
/// (pode esperar o banco).
pub fn despachar(m: &Arc<Motor>, p: &Pedido) -> Option<Resposta> {
    if p.metodo == Method::GET && p.caminho == "/api/auth/me" {
        return Some(eu(m, p));
    }
    config::atender(m, p)
        .or_else(|| anilist::atender(m, p))
        .or_else(|| fontes::atender(m, p))
        .or_else(|| biblioteca::atender(m, p))
        .or_else(|| traducao::atender(m, p))
        .or_else(|| desempenho::atender(m, p))
        .or_else(|| secoes::atender(m, p))
        .or_else(|| celular::atender(m, p))
        .or_else(|| revisao::atender(m, p))
        .or_else(|| armazenamento::atender(m, p))
        .or_else(|| Some(sem_resposta(p)))
}

/// As rotas da versão anterior do KOMA (`app/api/**/route.ts`), `*` na parte variável, com os métodos.
const ROTAS: &[(&str, &[&str])] = &[
    ("/api/auth/me", &["GET"]),
    ("/api/deepl", &["GET", "PUT", "DELETE"]),
    ("/api/local/anilist", &["GET", "POST", "DELETE"]),
    ("/api/local/background", &["GET", "PUT"]),
    ("/api/local/bootstrap", &["POST"]),
    ("/api/local/catalog/featured", &["GET"]),
    ("/api/local/catalog", &["GET"]),
    ("/api/local/catalog/*/chapters", &["GET"]),
    ("/api/local/catalog/*/cover", &["GET"]),
    ("/api/local/catalog/*", &["GET"]),
    ("/api/local/health", &["GET"]),
    ("/api/local/language", &["GET", "PUT"]),
    ("/api/local/library/*", &["PATCH"]),
    ("/api/local/library", &["GET"]),
    ("/api/local/mobile", &["GET", "PUT"]),
    ("/api/local/performance", &["GET", "PUT"]),
    ("/api/local/performance/stages", &["GET"]),
    ("/api/local/sources", &["GET", "POST", "DELETE"]),
    ("/api/local/storage", &["GET", "PUT", "POST"]),
    ("/api/local/subscriptions", &["GET", "POST"]),
    ("/api/local/translation/check", &["POST"]),
    ("/api/local/translation", &["GET", "PUT"]),
    ("/api/local/works/*/chapters/*/balloons", &["PATCH"]),
    ("/api/local/works/*/chapters/*/report", &["POST"]),
    ("/api/local/works/*/chapters/*", &["GET", "POST", "PATCH"]),
    ("/api/local/works/*", &["GET", "PATCH", "DELETE"]),
    ("/api/local/works/refresh", &["POST"]),
    ("/api/local/works", &["GET", "POST"]),
    ("/api/ocr-image/job", &["GET"]),
    ("/api/ocr-image/queue", &["POST"]),
    ("/api/openrouter", &["GET", "PUT", "DELETE"]),
    ("/api/sections/categories/*/preferences", &["GET", "PUT"]),
    ("/api/sections/categories/*", &["PATCH", "DELETE"]),
    ("/api/sections/categories", &["GET", "PUT", "DELETE"]),
    ("/api/sections/*/category", &["GET", "PUT", "DELETE"]),
    ("/api/sections/*/images/*/*/view", &["GET"]),
    ("/api/sections/*/name", &["PATCH"]),
    ("/api/sections/*/ocr-overlay-state", &["GET", "PUT"]),
    ("/api/sections/*/queue", &["POST", "DELETE"]),
    ("/api/sections/*/read-progress", &["GET", "PUT"]),
    ("/api/sections/*/reprocess", &["POST"]),
    ("/api/sections/*", &["GET", "DELETE"]),
    ("/api/sections/*/stats", &["GET"]),
    ("/api/sections", &["GET", "POST"]),
    ("/api/translate/extract", &["POST"]),
    ("/api/translate/text-batch", &["POST"]),
    ("/api/user/preferences/auto-processing", &["GET", "PUT"]),
];

/// Nenhuma parte respondeu. Rota que o atual não tem (como `/api/sections/<id>/suggestions`):
/// 404. Rota que existe: 405 no método que ela não tem (como o Next), 500 no resto (uma falha
/// que a parte devolveu como `None`).
fn sem_resposta(p: &Pedido) -> Resposta {
    let partes: Vec<&str> = p.caminho.split('/').skip(1).collect();
    let casa = |rota: &str| {
        let r: Vec<&str> = rota.split('/').skip(1).collect();
        (r.len() == partes.len()
            && !partes.iter().any(|s| s.is_empty())
            && r.iter().zip(&partes).all(|(a, b)| *a == "*" || a == b))
        .then(|| r.iter().map(|a| *a == "*").collect::<Vec<_>>())
    };
    // Como o Next: a parte fixa vence a variável, da esquerda para a direita.
    let achada = ROTAS
        .iter()
        .filter_map(|(rota, metodos)| casa(rota).map(|chave| (chave, metodos)))
        .min_by(|a, b| a.0.cmp(&b.0));
    match achada {
        None => mensagem(StatusCode::NOT_FOUND, "Rota não encontrada."),
        Some((_, metodos)) if !metodos.contains(&p.metodo.as_str()) => Resposta {
            status: StatusCode::METHOD_NOT_ALLOWED,
            corpo: Vec::new(),
            cab: vec![("allow", metodos.join(", "))],
        },
        Some(_) => erro_interno(),
    }
}

/// `GET /api/auth/me`.
fn eu(m: &Motor, p: &Pedido) -> Resposta {
    match usuario(m, p) {
        Ok(u) => ok(&json!({
            "idUser": u.id, "name": u.name, "email": u.email, "role": u.role,
            "limite": null, "gerado": 0, "limit_page_upload": null, "foto": u.foto,
        })),
        Err(r) => r,
    }
}

/// `requireUser`.
pub fn usuario(m: &Motor, p: &Pedido) -> Result<Usuario, Resposta> {
    let token = p.token().ok_or_else(sem_sessao)?;
    match koma::sessao::usuario(&m.banco(), &token) {
        Ok(Some(u)) => Ok(u),
        Ok(None) => Err(sem_sessao()),
        Err(_) => Err(erro_interno()),
    }
}

/// `requireAdmin`.
pub fn dono(m: &Motor, p: &Pedido) -> Result<Usuario, Resposta> {
    let u = usuario(m, p)?;
    if u.role != 4 {
        return Err(proibido());
    }
    Ok(u)
}

/// `personalAccess` (em `works/_shared.ts`): dono e origem confiável.
pub fn acesso_pessoal(m: &Motor, p: &Pedido) -> Result<Usuario, Resposta> {
    let u = dono(m, p)?;
    if !p.origem_confiavel() {
        return Err(mensagem(StatusCode::FORBIDDEN, "Operação não autorizada."));
    }
    Ok(u)
}

/// A guarda de `proxy.ts` no perfil desktop, antes de qualquer rota (do Rust ou da ponte).
pub fn guarda_global(metodo: &Method, caminho: &str, cab: &HeaderMap) -> Option<Resposta> {
    let host = cab.get("host").and_then(|v| v.to_str().ok()).unwrap_or("");
    let local = host
        .strip_prefix("127.0.0.1:")
        .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if !local {
        return Some(mensagem(
            StatusCode::FORBIDDEN,
            "Endereço local não autorizado.",
        ));
    }
    let origem = cab.get("origin").and_then(|v| v.to_str().ok());
    let cruzado = cab.get("sec-fetch-site").is_some_and(|v| v == "cross-site");
    if origem.is_some_and(|o| o != format!("http://{host}")) || cruzado {
        return Some(mensagem(StatusCode::FORBIDDEN, "Origem não autorizada."));
    }
    if caminho == "/api/local/health" || caminho == "/api/local/bootstrap" {
        return None;
    }
    // A tradução tem a própria recusa, antes até do OPTIONS (`proxy.ts`, ramo desktop).
    let traducao = caminho.starts_with("/api/translate");
    if traducao || (caminho.starts_with("/api/") && *metodo != Method::OPTIONS) {
        let p = Pedido {
            metodo: metodo.clone(),
            caminho: caminho.into(),
            consulta: String::new(),
            cab: cab.clone(),
            corpo: Bytes::new(),
        };
        if p.cookie("koma-session").is_none() && p.bearer().is_none() {
            return Some(if traducao {
                mensagem(StatusCode::UNAUTHORIZED, "Entre no KOMA para continuar.")
            } else {
                sem_sessao()
            });
        }
    }
    None
}

/// Cabeçalhos que `proxy.ts` põe em toda resposta do perfil desktop.
pub fn cabecalhos_de_seguranca(cab: &mut HeaderMap) {
    const FIXOS: [(&str, &str); 8] = [
        (
            "access-control-allow-methods",
            "GET,POST,PUT,PATCH,DELETE,OPTIONS",
        ),
        (
            "access-control-allow-headers",
            "Authorization, Content-Type, X-API-Key, X-Requested-With",
        ),
        ("access-control-max-age", "86400"),
        ("x-frame-options", "DENY"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "strict-origin-when-cross-origin"),
        (
            "permissions-policy",
            "camera=(), microphone=(), geolocation=()",
        ),
        (
            "content-security-policy",
            "default-src 'self'; script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self' https://openrouter.ai; frame-ancestors 'none'; base-uri 'self'; form-action 'self'",
        ),
    ];
    for (n, v) in FIXOS {
        cab.insert(n, HeaderValue::from_static(v));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cab(pares: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (n, v) in pares {
            h.append(*n, v.parse().unwrap());
        }
        h
    }

    #[test]
    fn rota_sem_resposta_como_o_next() {
        let status = |metodo: Method, caminho: &str| {
            let p = Pedido {
                metodo,
                caminho: caminho.into(),
                consulta: String::new(),
                cab: HeaderMap::new(),
                corpo: Bytes::new(),
            };
            sem_resposta(&p).status.as_u16()
        };
        assert_eq!(status(Method::GET, "/api/sections/1/suggestions"), 404);
        assert_eq!(status(Method::GET, "/api/sections/1/"), 404);
        assert_eq!(status(Method::PATCH, "/api/sections/1/name"), 500);
        assert_eq!(status(Method::GET, "/api/sections/1/name"), 405);
        // A parte fixa vence: `refresh` só tem POST, mesmo com `works/[id]` aceitando GET.
        assert_eq!(status(Method::GET, "/api/local/works/refresh"), 405);
        assert_eq!(status(Method::GET, "/api/local/works/7"), 500);
    }

    #[test]
    fn guarda_global_como_proxy_ts() {
        let get = Method::GET;
        let barrado = |h: &[(&'static str, &str)], c: &str| {
            guarda_global(&get, c, &cab(h)).map(|r| r.status.as_u16())
        };
        assert_eq!(barrado(&[("host", "localhost:1")], "/"), Some(403));
        assert_eq!(
            barrado(&[("host", "127.0.0.1:9"), ("origin", "http://evil")], "/"),
            Some(403)
        );
        assert_eq!(
            barrado(
                &[("host", "127.0.0.1:9"), ("sec-fetch-site", "cross-site")],
                "/"
            ),
            Some(403)
        );
        assert_eq!(
            barrado(&[("host", "127.0.0.1:9")], "/api/local/library"),
            Some(401)
        );
        assert_eq!(
            barrado(&[("host", "127.0.0.1:9")], "/api/local/health"),
            None
        );
        let opcoes = guarda_global(
            &Method::OPTIONS,
            "/api/translate/text-batch",
            &cab(&[("host", "127.0.0.1:9")]),
        )
        .unwrap();
        assert_eq!(opcoes.status.as_u16(), 401);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&opcoes.corpo).unwrap(),
            json!({ "message": "Entre no KOMA para continuar." })
        );
        assert_eq!(barrado(&[("host", "127.0.0.1:9")], "/biblioteca"), None);
        assert_eq!(
            barrado(
                &[("host", "127.0.0.1:9"), ("cookie", "a=1; koma-session=x")],
                "/api/x"
            ),
            None
        );
        assert_eq!(
            barrado(
                &[("host", "127.0.0.1:9"), ("authorization", "Bearer x")],
                "/api/x"
            ),
            None
        );
    }

    #[test]
    fn token_e_origem() {
        let p = Pedido {
            metodo: Method::PUT,
            caminho: "/api/x".into(),
            consulta: "a=1&b=x%20y".into(),
            cab: cab(&[
                ("host", "127.0.0.1:9"),
                ("origin", "http://127.0.0.1:9"),
                ("cookie", "koma-lang=en; koma-session=abc"),
                ("authorization", "Bearer zzz"),
            ]),
            corpo: Bytes::new(),
        };
        assert_eq!(p.token().as_deref(), Some("abc"));
        assert!(p.origem_confiavel());
        assert_eq!(p.param("b").as_deref(), Some("x y"));
        assert_eq!(p.partes(), ["api", "x"]);
    }
}
