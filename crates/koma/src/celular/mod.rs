//! "Ler no celular" (`lib/backend/works/mobile.ts`): os ajustes guardados em `kv_store`, os
//! endereços da rede de casa, o QR code e o servidor que o celular acessa.

pub mod qr;
pub mod servidor;

use rusqlite::Connection;
use serde_json::{Value, json};

use crate::kv;

const CHAVE: &str = "koma:mobile:v1";
/// `MOBILE_PORT`.
pub const PORTA: u16 = 47321;

#[derive(Clone, Debug, PartialEq)]
pub struct Ajustes {
    pub ativo: bool,
    pub porta: u16,
    /// 32 hex, o que vai no link do QR code.
    pub token: String,
    /// Os 6 dígitos para digitar.
    pub codigo: String,
}

impl Ajustes {
    fn json(&self) -> Value {
        json!({ "enabled": self.ativo, "port": self.porta, "token": self.token, "code": self.codigo })
    }
}

/// `fresh`: token de 16 bytes e código de 0 a 999999.
fn novos() -> (String, String) {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("gerador aleatório do sistema");
    let token = b.iter().map(|x| format!("{x:02x}")).collect();
    let codigo = loop {
        let mut n = [0u8; 4];
        getrandom::fill(&mut n).expect("gerador aleatório do sistema");
        let n = u32::from_le_bytes(n);
        // Descarta o topo para cada código ter a mesma chance (`randomInt`).
        if n < 4_294_000_000 {
            break format!("{:06}", n % 1_000_000);
        }
    };
    (token, codigo)
}

fn salvar(c: &Connection, a: &Ajustes) -> rusqlite::Result<()> {
    kv::gravar(c, CHAVE, &a.json().to_string(), Some(0))
}

/// `mobileSettings`: o guardado quando válido; senão, novos (desligado) e já gravados.
pub fn ajustes(c: &Connection) -> rusqlite::Result<Ajustes> {
    let v: Value = kv::ler_direto(c, CHAVE)?
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let texto = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
    let (token, codigo) = (texto("token"), texto("code"));
    let hex = |s: &str, n: usize| {
        s.len() == n
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    if hex(token, 32) && codigo.len() == 6 && codigo.bytes().all(|b| b.is_ascii_digit()) {
        let porta = v
            .get("port")
            .and_then(Value::as_f64)
            .filter(|p| p.fract() == 0.0 && (1024.0..=65535.0).contains(p))
            .map_or(PORTA, |p| p as u16);
        return Ok(Ajustes {
            ativo: v.get("enabled") == Some(&Value::Bool(true)),
            porta,
            token: token.into(),
            codigo: codigo.into(),
        });
    }
    let (token, codigo) = novos();
    let a = Ajustes {
        ativo: false,
        porta: PORTA,
        token,
        codigo,
    };
    salvar(c, &a)?;
    Ok(a)
}

/// `updateMobile`: liga, desliga ou troca o código (os celulares conectados entram de novo).
pub fn mudar(c: &Connection, ativo: Option<bool>, renovar: bool) -> rusqlite::Result<Ajustes> {
    let mut a = ajustes(c)?;
    if let Some(ativo) = ativo {
        a.ativo = ativo;
    }
    if renovar {
        (a.token, a.codigo) = novos();
    }
    salvar(c, &a)?;
    Ok(a)
}

/// `view` de `app/api/local/mobile/route.ts`: ajustes, endereços e o QR code quando ligado.
pub fn visao(a: &Ajustes) -> Value {
    let enderecos = enderecos_locais();
    let qr = enderecos
        .first()
        .filter(|_| a.ativo)
        .and_then(|e| qr::svg(&format!("http://{e}:{}/?k={}", a.porta, a.token), 5));
    let mut v = a.json();
    v["addresses"] = enderecos
        .iter()
        .map(|e| format!("http://{e}:{}", a.porta))
        .collect();
    v["qr"] = qr.map_or(Value::Null, Value::String);
    v
}

/// `localAddresses`: IPv4 da rede de casa, sem os de máquinas virtuais e contêineres.
pub fn enderecos_locais() -> Vec<String> {
    const VIRTUAIS: [&str; 10] = [
        "docker", "br-", "veth", "virbr", "vmnet", "vboxnet", "podman", "tun", "tap", "lo",
    ];
    interfaces()
        .into_iter()
        .filter(|(nome, ip, interna)| {
            let nome = nome.to_ascii_lowercase();
            !interna && ip.is_private() && !VIRTUAIS.iter().any(|v| nome.starts_with(v))
        })
        .map(|(_, ip, _)| ip.to_string())
        .collect()
}

/// Nome, endereço e se é interna, na ordem de `os.networkInterfaces()` (agrupado por nome).
#[cfg(unix)]
fn interfaces() -> Vec<(String, std::net::Ipv4Addr, bool)> {
    let mut lista: Vec<(String, std::net::Ipv4Addr, bool)> = Vec::new();
    let mut inicio: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: a lista é só lida e liberada uma vez, com os ponteiros conferidos antes de usar.
    unsafe {
        if libc::getifaddrs(&mut inicio) != 0 {
            return lista;
        }
        let ligada = (libc::IFF_UP | libc::IFF_RUNNING) as libc::c_uint;
        let mut atual = inicio;
        while let Some(e) = atual.as_ref() {
            atual = e.ifa_next;
            if e.ifa_addr.is_null()
                || i32::from((*e.ifa_addr).sa_family) != libc::AF_INET
                || e.ifa_flags & ligada != ligada
            {
                continue;
            }
            let sin = &*(e.ifa_addr as *const libc::sockaddr_in);
            let ip = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
            let nome = std::ffi::CStr::from_ptr(e.ifa_name)
                .to_string_lossy()
                .into_owned();
            let interna = e.ifa_flags & libc::IFF_LOOPBACK as libc::c_uint != 0;
            // Mesmo nome fica junto, como as chaves do objeto do Node.
            let pos = lista
                .iter()
                .rposition(|(n, _, _)| *n == nome)
                .map_or(lista.len(), |p| p + 1);
            lista.insert(pos, (nome, ip, interna));
        }
        libc::freeifaddrs(inicio);
    }
    lista
}

/// shortcut: no Windows só o endereço da rota padrão (um socket UDP "conectado" não manda nada);
/// listar os adaptadores pede a API do Windows, se alguém tiver duas redes de casa.
#[cfg(not(unix))]
fn interfaces() -> Vec<(String, std::net::Ipv4Addr, bool)> {
    let s = std::net::UdpSocket::bind(("0.0.0.0", 0));
    let ip = s
        .and_then(|s| s.connect(("8.8.8.8", 80)).map(|_| s))
        .and_then(|s| s.local_addr());
    match ip {
        Ok(std::net::SocketAddr::V4(a)) => vec![("rede".into(), *a.ip(), false)],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn banco() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE kv_store (key TEXT PRIMARY KEY, value TEXT, expires_at INTEGER)",
        )
        .unwrap();
        c
    }

    #[test]
    fn ajustes_como_mobile_ts() {
        let c = banco();
        let a = ajustes(&c).unwrap();
        assert!(!a.ativo && a.porta == PORTA && a.token.len() == 32 && a.codigo.len() == 6);
        assert_eq!(ajustes(&c).unwrap(), a);
        let guardado: String = c
            .query_row("SELECT value FROM kv_store", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            guardado,
            format!(
                r#"{{"enabled":false,"port":47321,"token":"{}","code":"{}"}}"#,
                a.token, a.codigo
            )
        );
        let b = mudar(&c, Some(true), false).unwrap();
        assert!(b.ativo && b.token == a.token);
        let d = mudar(&c, None, true).unwrap();
        assert!(d.ativo && d.token != a.token);
        // Porta fora da faixa volta à padrão; código inválido gera tudo de novo, desligado.
        let gravar = |v: &str| kv::gravar(&c, CHAVE, v, Some(0)).unwrap();
        gravar(&format!(
            r#"{{"enabled":true,"port":80,"token":"{}","code":"123456"}}"#,
            a.token
        ));
        assert_eq!(ajustes(&c).unwrap().porta, PORTA);
        gravar(&format!(
            r#"{{"enabled":true,"port":2000.0,"token":"{}","code":"123456"}}"#,
            a.token
        ));
        assert_eq!(ajustes(&c).unwrap().porta, 2000);
        gravar(r#"{"enabled":true,"token":"x","code":"12"}"#);
        assert!(!ajustes(&c).unwrap().ativo);
    }

    #[test]
    fn visao_sem_qr_quando_desligado() {
        let a = Ajustes {
            ativo: false,
            porta: PORTA,
            token: "0".repeat(32),
            codigo: "000000".into(),
        };
        let v = visao(&a);
        assert_eq!(v["qr"], Value::Null);
        assert_eq!(
            v.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["enabled", "port", "token", "code", "addresses", "qr"]
        );
    }
}
