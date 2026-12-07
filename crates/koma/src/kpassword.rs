//! Teste de conexão com o KPassword (Linux), sem enviar textos.
//!
//! `inspecionar` só olha os arquivos do conector; `verificar` abre o conector oficial, se
//! apresenta, faz um `ping` e o fecha. As traduções em si ainda passam pela ponte.

use serde_json::{Value, json};

/// Status HTTP e texto de uma falha da verificação.
pub type Erro = (u16, String);

#[cfg(target_os = "linux")]
const AJUDANTE: &str = "/usr/lib/KPassword/bridge/kpassword_mcp.py";
#[cfg(target_os = "linux")]
const PYTHON: &str = "/usr/bin/python3";

#[cfg(target_os = "linux")]
const SEM_PONTE: &str =
    "Abra o KPassword e ative o Secrets Bridge. O conector oficial deve estar instalado.";
#[cfg(target_os = "linux")]
const PRONTO: &str =
    "Conector local encontrado. A autorização de cada etapa será solicitada pelo KPassword.";
#[cfg(target_os = "linux")]
const VERIFICADO: &str = "Conexão com o KPassword verificada, sem enviar textos nem consumir cota. Credenciais e modelos serão conferidos na primeira tradução.";

fn estado(disponivel: bool, texto: &str) -> Value {
    json!({ "available": disponivel, "message": texto })
}

/// `inspectBridge`: `{available, message}`.
pub fn inspecionar() -> Value {
    #[cfg(target_os = "linux")]
    {
        linux::inspecionar_em(std::path::Path::new(AJUDANTE), &linux::soquete())
    }
    #[cfg(not(target_os = "linux"))]
    {
        estado(false, "A integração KPassword está disponível no Linux.")
    }
}

/// `checkBridgeConnection`: o corpo `bridge` do sucesso, ou o erro com 503/504.
pub fn verificar() -> Result<Value, Erro> {
    #[cfg(target_os = "linux")]
    {
        linux::verificar_com(
            std::path::Path::new(PYTHON),
            std::path::Path::new(AJUDANTE),
            &linux::soquete(),
            std::time::Duration::from_secs(165),
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        let s = inspecionar();
        Err((503, s["message"].as_str().unwrap_or_default().to_string()))
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    use std::path::{Path, PathBuf};
    use std::process::{ChildStdin, Command, Stdio};
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
    use std::time::{Duration, Instant};

    use serde_json::{Value, json};

    use super::{Erro, PRONTO, SEM_PONTE, VERIFICADO, estado};

    const INSEGURO: &str = "O conector do KPassword não passou na verificação de permissões.";
    const INDISPONIVEL: &str =
        "A sessão do KPassword está indisponível. Ative a ponte e tente novamente.";
    const INTERROMPIDA: &str =
        "A sessão do KPassword foi interrompida. Reative a ponte e tente novamente.";
    const DEMOROU: &str = "O KPassword não respondeu a tempo. Confira a autorização no cofre.";
    /// O mesmo teto de resposta da versão anterior do KOMA (3 × 4 MiB).
    const MAIOR_LINHA: u64 = 12 * 1024 * 1024;

    pub fn soquete() -> PathBuf {
        let raiz = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
            });
        raiz.join("com.kpassword.app/secrets-bridge/request.sock")
    }

    pub fn inspecionar_em(ajudante: &Path, soquete: &Path) -> Value {
        let olhar = || -> std::io::Result<Value> {
            let a = std::fs::symlink_metadata(ajudante)?;
            if !a.file_type().is_file() || a.mode() & 0o022 != 0 {
                return Ok(estado(false, "Reinstale o conector oficial do KPassword."));
            }
            let eu = std::fs::metadata("/proc/self")?.uid();
            let pasta = soquete.parent().unwrap_or(soquete);
            for (caminho, e_soquete) in [(pasta, false), (soquete, true)] {
                let m = std::fs::symlink_metadata(caminho)?;
                let tipo = m.file_type();
                let certo = if e_soquete {
                    tipo.is_socket()
                } else {
                    tipo.is_dir()
                };
                if m.uid() != eu || m.mode() & 0o077 != 0 || !certo {
                    return Ok(estado(false, INSEGURO));
                }
            }
            Ok(estado(true, PRONTO))
        };
        olhar().unwrap_or_else(|_| estado(false, SEM_PONTE))
    }

    fn erro(status: u16, texto: &str) -> Erro {
        (status, texto.into())
    }

    /// Valor falso do JS (`if (reply.error)`).
    fn verdadeiro(v: Option<&Value>) -> bool {
        match v {
            None | Some(Value::Null) | Some(Value::Bool(false)) => false,
            Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
            Some(Value::String(s)) => !s.is_empty(),
            _ => true,
        }
    }

    fn pedir(
        entrada: &mut ChildStdin,
        respostas: &Receiver<Option<Value>>,
        id: u64,
        metodo: &str,
        params: Value,
        espera: Duration,
    ) -> Result<Value, Erro> {
        let linha = json!({ "jsonrpc": "2.0", "id": id, "method": metodo, "params": params });
        writeln!(entrada, "{linha}").map_err(|_| erro(503, INDISPONIVEL))?;
        let limite = Instant::now() + espera;
        loop {
            match respostas.recv_timeout(limite.saturating_duration_since(Instant::now())) {
                // `reply.id` de um `null` quebra o leitor da versão anterior do KOMA, que fecha a sessão.
                Ok(Some(Value::Null)) | Ok(None) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(erro(503, INDISPONIVEL));
                }
                Ok(Some(v)) => {
                    if v.get("id").and_then(Value::as_f64) != Some(id as f64) {
                        continue;
                    }
                    if verdadeiro(v.get("error")) {
                        return Err(erro(503, INTERROMPIDA));
                    }
                    return Ok(v);
                }
                Err(RecvTimeoutError::Timeout) => return Err(erro(504, DEMOROU)),
            }
        }
    }

    pub fn verificar_com(
        python: &Path,
        ajudante: &Path,
        soquete: &Path,
        espera: Duration,
    ) -> Result<Value, Erro> {
        let s = inspecionar_em(ajudante, soquete);
        if s["available"] != Value::Bool(true) {
            return Err((503, s["message"].as_str().unwrap_or_default().into()));
        }
        let mut filho = Command::new(python)
            .arg("-I")
            .arg(ajudante)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Nunca registrar diagnósticos do conector.
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| erro(503, INDISPONIVEL))?;
        let (Some(mut entrada), Some(saida)) = (filho.stdin.take(), filho.stdout.take()) else {
            let _ = filho.kill();
            let _ = filho.wait();
            return Err(erro(503, INDISPONIVEL));
        };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut leitor = std::io::Read::take(BufReader::new(saida), MAIOR_LINHA);
            loop {
                let mut linha = Vec::new();
                match leitor.read_until(b'\n', &mut linha) {
                    Ok(n) if n > 0 && linha.ends_with(b"\n") => {
                        leitor.set_limit(MAIOR_LINHA);
                        if tx.send(serde_json::from_slice(&linha).ok()).is_err() {
                            break;
                        }
                    }
                    _ => break,
                }
            }
        });
        let resultado = (|| {
            let inicio = pedir(
                &mut entrada,
                &rx,
                1,
                "initialize",
                json!({
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "clientInfo": { "name": "KOMA", "version": "1.0.6" },
                }),
                espera,
            )?;
            if inicio["result"]["serverInfo"]["name"] != "KPassword Secrets Bridge" {
                return Err(erro(503, "O conector não identificou o KPassword."));
            }
            writeln!(
                entrada,
                "{}",
                json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
            )
            .map_err(|_| erro(503, INDISPONIVEL))?;
            pedir(&mut entrada, &rx, 2, "ping", json!({}), espera)?;
            Ok(estado(true, VERIFICADO))
        })();
        drop(entrada);
        let _ = filho.kill();
        let _ = filho.wait();
        resultado
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;

        struct Pasta(PathBuf);
        impl Drop for Pasta {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn pasta(nome: &str) -> Pasta {
            let p = std::env::temp_dir().join(format!("koma-kp-{nome}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Pasta(p)
        }

        fn modo(p: &Path, m: u32) {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        }

        /// Pasta com ajudante falso (um script de shell no lugar do Python) e soquete seguro.
        fn montar(nome: &str, script: &str) -> (Pasta, PathBuf, PathBuf, UnixListener) {
            let d = pasta(nome);
            // O "Python" falso ignora o `-I` e roda o ajudante no shell.
            let py = d.0.join("python");
            std::fs::write(&py, "#!/bin/sh\nexec /bin/sh \"$2\"\n").unwrap();
            modo(&py, 0o755);
            let ajudante = d.0.join("ajudante.sh");
            std::fs::write(&ajudante, script).unwrap();
            modo(&ajudante, 0o755);
            let ponte = d.0.join("ponte");
            std::fs::create_dir(&ponte).unwrap();
            modo(&ponte, 0o700);
            let soquete = ponte.join("request.sock");
            let l = UnixListener::bind(&soquete).unwrap();
            modo(&soquete, 0o600);
            (d, ajudante, soquete, l)
        }

        const BOM: &str = "read a; echo '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"serverInfo\":{\"name\":\"KPassword Secrets Bridge\"}}}'; read b; read c; echo '{\"id\":7}'; echo '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}'; sleep 5";

        #[test]
        fn inspecao_confere_permissoes() {
            let (d, ajudante, soquete, _l) = montar("insp", "");
            assert_eq!(inspecionar_em(&ajudante, &soquete)["message"], PRONTO);
            modo(&ajudante, 0o775);
            assert_eq!(
                inspecionar_em(&ajudante, &soquete)["message"],
                "Reinstale o conector oficial do KPassword."
            );
            modo(&ajudante, 0o755);
            modo(soquete.parent().unwrap(), 0o750);
            assert_eq!(inspecionar_em(&ajudante, &soquete)["message"], INSEGURO);
            modo(soquete.parent().unwrap(), 0o700);
            modo(&soquete, 0o660);
            assert_eq!(inspecionar_em(&ajudante, &soquete)["message"], INSEGURO);
            assert_eq!(
                inspecionar_em(&d.0.join("nada"), &soquete),
                estado(false, SEM_PONTE)
            );
        }

        #[test]
        fn verificacao_conversa_e_falhas() {
            let curto = Duration::from_secs(5);
            let (d, ajudante, soquete, _l) = montar("ok", BOM);
            assert_eq!(
                verificar_com(&d.0.join("python"), &ajudante, &soquete, curto),
                Ok(estado(true, VERIFICADO))
            );
            let casos = [
                (
                    "outro",
                    "read a; echo '{\"id\":1,\"result\":{\"serverInfo\":{\"name\":\"X\"}}}'",
                    (503, "O conector não identificou o KPassword."),
                ),
                (
                    "erro",
                    "read a; echo '{\"id\":1,\"error\":{\"code\":1}}'",
                    (503, INTERROMPIDA),
                ),
                ("sai", "exit 0", (503, INDISPONIVEL)),
                (
                    "lixo",
                    "read a; echo 'nao json'; sleep 5",
                    (503, INDISPONIVEL),
                ),
                ("mudo", "sleep 5", (504, DEMOROU)),
            ];
            for (nome, script, (status, texto)) in casos {
                let (d, ajudante, soquete, _l) = montar(nome, script);
                let espera = Duration::from_millis(if nome == "mudo" { 300 } else { 5000 });
                assert_eq!(
                    verificar_com(&d.0.join("python"), &ajudante, &soquete, espera),
                    Err((status, texto.to_string())),
                    "{nome}"
                );
            }
        }
    }
}
