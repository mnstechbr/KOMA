//! Assinatura do Claude (Pro/Max) pelo Claude Code logado neste computador, sem ferramentas,
//! configurações do usuário nem sessão salva. Contrato: `spec-translation.md` §2.5.
//!
//! As imagens chegam em `corpo.images` como texto base64 (na versão anterior do KOMA eram `Buffer`).

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::provedores::{falhou, texto_js, texto_usuario, verdadeiro};
use super::{ErroTraducao, Perfil};

const PRAZO: Duration = Duration::from_secs(180);
const LIMITE: usize = 4 * 1024 * 1024;

pub(super) enum FalhaCli {
    /// O programa não abriu (`child.on('error')`).
    NaoAchou,
    /// Passou do prazo; o programa já foi morto.
    Prazo,
}

/// Roda um programa com `entrada` no stdin e junta a saída. Com `matar_no_limite`, guarda tudo
/// e mata o programa quando passa de `limite`; sem, para de guardar ao chegar no `limite`.
/// Volta quando o programa sai e a saída fecha, ou no prazo.
pub(super) fn rodar(
    mut cmd: Command,
    entrada: Vec<u8>,
    limite: usize,
    matar_no_limite: bool,
    juntar_stderr: bool,
    prazo: Duration,
) -> Result<(Option<i32>, Vec<u8>), FalhaCli> {
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
    cmd.stderr(if juntar_stderr {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let mut filho = cmd.spawn().map_err(|_| FalhaCli::NaoAchou)?;
    let fim = Instant::now() + prazo;
    if let Some(mut e) = filho.stdin.take() {
        std::thread::spawn(move || {
            let _ = e.write_all(&entrada);
        });
    }
    let saida = Arc::new(Mutex::new(Vec::new()));
    let estourou = Arc::new(AtomicBool::new(false));
    let mut leitores = Vec::new();
    let canos: Vec<Box<dyn Read + Send>> = [
        filho
            .stdout
            .take()
            .map(|c| Box::new(c) as Box<dyn Read + Send>),
        filho
            .stderr
            .take()
            .map(|c| Box::new(c) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .collect();
    for mut cano in canos {
        let (saida, estourou) = (saida.clone(), estourou.clone());
        leitores.push(std::thread::spawn(move || {
            let mut bloco = vec![0; 64 * 1024];
            while let Ok(n) = cano.read(&mut bloco) {
                if n == 0 {
                    break;
                }
                let mut s = saida.lock().unwrap_or_else(|e| e.into_inner());
                if matar_no_limite {
                    s.extend_from_slice(&bloco[..n]);
                    if s.len() > limite {
                        estourou.store(true, Ordering::Relaxed);
                    }
                } else if s.len() < limite {
                    s.extend_from_slice(&bloco[..n]);
                }
            }
        }));
    }
    let codigo = loop {
        if estourou.load(Ordering::Relaxed) {
            let _ = filho.kill();
        }
        let saiu = filho.try_wait().ok().flatten();
        if let Some(st) = saiu
            && leitores.iter().all(|l| l.is_finished())
        {
            break st.code();
        }
        if Instant::now() >= fim {
            let _ = filho.kill();
            let _ = filho.wait();
            return Err(FalhaCli::Prazo);
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let texto = std::mem::take(&mut *saida.lock().unwrap_or_else(|e| e.into_inner()));
    Ok((codigo, texto))
}

/// `body.images`: lista de PNG em base64; sem a chave, nenhuma imagem.
pub(super) fn imagens(corpo: &Value) -> Result<Vec<String>, ErroTraducao> {
    match corpo.get("images") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(a)) => a
            .iter()
            .map(|i| i.as_str().map(str::to_string).ok_or_else(falhou))
            .collect(),
        Some(_) => Err(falhou()),
    }
}

/// Os argumentos do `claude`, na ordem da versão anterior do KOMA.
pub fn argumentos(modelo: &str, sistema: &str, com_imagens: bool) -> Vec<String> {
    let mut a: Vec<&str> = vec![
        "-p",
        "--setting-sources",
        "",
        "--strict-mcp-config",
        "--tools",
        "",
        "--no-session-persistence",
    ];
    if com_imagens {
        a.extend([
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
        ]);
    } else {
        a.extend(["--output-format", "json"]);
    }
    a.extend(["--model", modelo, "--system-prompt", sistema]);
    a.into_iter().map(String::from).collect()
}

fn invalida() -> ErroTraducao {
    ErroTraducao::novo(
        "invalid_response",
        "O Claude Code retornou uma resposta inválida.",
        502,
    )
}

/// `runClaudeCode`.
pub fn traduzir(binario: &Path, perfil: &Perfil, corpo: &Value) -> Result<Value, ErroTraducao> {
    let sistema = texto_js(corpo.get("system"));
    let usuario = texto_usuario(corpo)?;
    let fotos = imagens(corpo)?;
    let entrada = if fotos.is_empty() {
        usuario
    } else {
        let mut partes: Vec<Value> = fotos
            .iter()
            .map(|b64| {
                json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": b64}})
            })
            .collect();
        partes.push(json!({"type": "text", "text": usuario}));
        let linha = json!({"type": "user", "message": {"role": "user", "content": partes}});
        format!("{linha}\n")
    };
    let mut cmd = Command::new(binario);
    cmd.args(argumentos(&perfil.modelo, &sistema, !fotos.is_empty()))
        .current_dir(std::env::temp_dir())
        .env("ELECTRON_RUN_AS_NODE", "")
        .env("MAX_THINKING_TOKENS", "0");
    // shortcut: o limite de 4 MiB conta bytes, não letras UTF-16 como o JS; só muda o ponto
    // exato do corte numa saída já fora do normal.
    let (_, saida) = rodar(cmd, entrada.into_bytes(), LIMITE, true, false, PRAZO).map_err(|f| match f {
        FalhaCli::NaoAchou => ErroTraducao::novo(
            "not_configured",
            "Claude Code não encontrado neste computador. Instale e faça login para usar a assinatura.",
            503,
        ),
        FalhaCli::Prazo => {
            ErroTraducao::novo("provider_unavailable", "O Claude Code não respondeu a tempo.", 504)
        }
    })?;
    let texto = String::from_utf8_lossy(&saida);
    let resultado = if fotos.is_empty() {
        serde_json::from_str::<Value>(&texto).map_err(|_| invalida())?
    } else {
        let mut achado = Value::Null;
        for linha in texto.split('\n').filter(|l| !l.is_empty()) {
            let evento: Value = serde_json::from_str(linha).map_err(|_| invalida())?;
            // `event.type` em `null` daria TypeError, que a versão anterior do KOMA também trata como inválida.
            if evento.is_null() {
                return Err(invalida());
            }
            if achado.is_null() && evento.get("type").and_then(Value::as_str) == Some("result") {
                achado = evento;
            }
        }
        achado
    };
    if !verdadeiro(Some(&resultado)) {
        return Err(invalida());
    }
    if verdadeiro(resultado.get("is_error")) {
        let t = texto_js(resultado.get("result")).to_ascii_lowercase();
        if t.contains("not logged in") || t.contains("login") {
            return Err(ErroTraducao::novo(
                "not_configured",
                "Faça login no Claude Code (comando claude) com sua assinatura para usar este provedor.",
                401,
            ));
        }
        let limite = ["limit", "quota", "rate"].iter().any(|p| t.contains(p));
        if limite || resultado.get("api_error_status").and_then(Value::as_f64) == Some(429.0) {
            return Err(ErroTraducao::novo(
                "quota_exceeded",
                "O limite de uso da assinatura Claude foi atingido. A fila tenta de novo depois.",
                429,
            ));
        }
        return Err(ErroTraducao::novo(
            "provider_unavailable",
            "O Claude Code não concluiu a tradução.",
            502,
        ));
    }
    Ok(resultado)
}

#[cfg(all(test, unix))]
pub(super) mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    /// Pasta descartável com um programa falso que grava argumentos, entrada, pasta e as duas
    /// variáveis de ambiente que o KOMA põe (só elas: o ambiente inteiro pode ter segredos).
    pub struct Falso {
        pub pasta: PathBuf,
        pub programa: PathBuf,
    }

    impl Falso {
        /// `corpo` é o resto do script `sh`; `$R` é a pasta onde ele grava.
        pub fn novo(nome: &str, corpo: &str) -> Self {
            let pasta = std::env::temp_dir().join(format!(
                "koma-cli-{nome}-{}-{}",
                std::process::id(),
                crate::banco::agora_ms()
            ));
            std::fs::create_dir_all(&pasta).unwrap();
            let programa = pasta.join("programa");
            const GRAVA: &str = r#"for a in "$@"; do printf '%s\n' "$a"; done > "$R/argv"
cat > "$R/stdin"
pwd > "$R/cwd"
printf 'ELECTRON_RUN_AS_NODE=%s\nMAX_THINKING_TOKENS=%s\n' "${ELECTRON_RUN_AS_NODE-<unset>}" "${MAX_THINKING_TOKENS-<unset>}" > "$R/env"
"#;
            let script = format!("#!/bin/sh\nR='{}'\n{GRAVA}{corpo}\n", pasta.display());
            std::fs::write(&programa, script).unwrap();
            std::fs::set_permissions(&programa, std::fs::Permissions::from_mode(0o755)).unwrap();
            Self { pasta, programa }
        }
        pub fn ler(&self, nome: &str) -> String {
            std::fs::read_to_string(self.pasta.join(nome)).unwrap_or_default()
        }
    }

    impl Drop for Falso {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.pasta);
        }
    }

    fn perfil() -> Perfil {
        Perfil {
            provedor: "claude-code".into(),
            modelo: "sonnet".into(),
            credencial: String::new(),
        }
    }

    fn corpo() -> Value {
        json!({"model": "sonnet", "max_tokens": 4000, "system": "SIS", "messages": [{"role": "user", "content": "a"}, {"content": "b"}]})
    }

    #[test]
    fn sem_imagens() {
        let f = Falso::novo(
            "claude1",
            r#"echo '{"type":"result","is_error":false,"result":"ok"}'"#,
        );
        let r = traduzir(&f.programa, &perfil(), &corpo()).unwrap();
        assert_eq!(r["result"], "ok");
        assert_eq!(
            f.ler("argv"),
            "-p\n--setting-sources\n\n--strict-mcp-config\n--tools\n\n--no-session-persistence\n--output-format\njson\n--model\nsonnet\n--system-prompt\nSIS\n"
        );
        assert_eq!(f.ler("stdin"), "a\nb");
        assert_eq!(
            Path::new(f.ler("cwd").trim()).canonicalize().unwrap(),
            std::env::temp_dir().canonicalize().unwrap()
        );
        let env = f.ler("env");
        assert!(env.lines().any(|l| l == "ELECTRON_RUN_AS_NODE="));
        assert!(env.lines().any(|l| l == "MAX_THINKING_TOKENS=0"));
    }

    #[test]
    fn com_imagens() {
        let f = Falso::novo(
            "claude2",
            r#"echo '{"type":"system"}'; echo; echo '{"type":"result","result":"um"}'; echo '{"type":"result","result":"dois"}'"#,
        );
        let mut c = corpo();
        c["images"] = json!(["QUJD", "REVG"]);
        let r = traduzir(&f.programa, &perfil(), &c).unwrap();
        assert_eq!(r["result"], "um");
        assert!(f.ler("argv").contains(
            "--input-format\nstream-json\n--output-format\nstream-json\n--verbose\n--model\n"
        ));
        assert_eq!(
            f.ler("stdin"),
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"image\",\"source\":{\"type\":\"base64\",\"media_type\":\"image/png\",\"data\":\"QUJD\"}},{\"type\":\"image\",\"source\":{\"type\":\"base64\",\"media_type\":\"image/png\",\"data\":\"REVG\"}},{\"type\":\"text\",\"text\":\"a\\nb\"}]}}\n"
        );
    }

    #[test]
    fn erros() {
        let casos = [
            (
                r#"echo '{"is_error":true,"result":"Not logged in · Please run /login"}'"#,
                "not_configured",
                401,
            ),
            (
                r#"echo '{"is_error":true,"result":"Usage LIMIT reached"}'"#,
                "quota_exceeded",
                429,
            ),
            (
                r#"echo '{"is_error":true,"result":"x","api_error_status":429}'"#,
                "quota_exceeded",
                429,
            ),
            (
                r#"echo '{"is_error":true,"result":"boom"}'"#,
                "provider_unavailable",
                502,
            ),
            ("echo 'nada'", "invalid_response", 502),
            ("echo 'null'", "invalid_response", 502),
            ("exit 3", "invalid_response", 502),
        ];
        for (n, (script, codigo, status)) in casos.into_iter().enumerate() {
            let f = Falso::novo(&format!("claude-e{n}"), script);
            let e = traduzir(&f.programa, &perfil(), &corpo()).unwrap_err();
            assert_eq!((e.codigo.as_str(), e.status), (codigo, status), "{script}");
        }
        let e = traduzir(Path::new("/nao/existe/claude"), &perfil(), &corpo()).unwrap_err();
        assert_eq!((e.codigo.as_str(), e.status), ("not_configured", 503));
        // Imagem com um evento `null`: inválida, como o TypeError do JS.
        let f = Falso::novo("claude-null", r#"echo 'null'; echo '{"type":"result"}'"#);
        let mut c = corpo();
        c["images"] = json!(["QQ=="]);
        assert_eq!(
            traduzir(&f.programa, &perfil(), &c).unwrap_err().codigo,
            "invalid_response"
        );
        c["images"] = json!([1]);
        assert_eq!(
            traduzir(&f.programa, &perfil(), &c).unwrap_err().codigo,
            "provider_failed"
        );
    }

    #[test]
    fn prazo_e_limite() {
        let f = Falso::novo("claude-prazo", "exec sleep 5");
        let mut cmd = Command::new(&f.programa);
        cmd.current_dir(&f.pasta);
        let antes = Instant::now();
        assert!(matches!(
            rodar(
                cmd,
                Vec::new(),
                LIMITE,
                true,
                false,
                Duration::from_millis(300)
            ),
            Err(FalhaCli::Prazo)
        ));
        assert!(antes.elapsed() < Duration::from_secs(3));
        // Saída grande demais: o programa morre antes de terminar.
        let f = Falso::novo("claude-limite", "exec yes 0123456789");
        let (_, saida) = rodar(
            Command::new(&f.programa),
            Vec::new(),
            1000,
            true,
            false,
            Duration::from_secs(10),
        )
        .ok()
        .unwrap();
        assert!(saida.len() > 1000);
        // Sem matar: para de guardar no limite e espera o fim.
        let f = Falso::novo("codex-limite", "head -c 200000 /dev/zero; echo fim >&2");
        let mut cmd = Command::new(&f.programa);
        cmd.current_dir(&f.pasta);
        let (codigo, saida) = rodar(cmd, Vec::new(), 1000, false, true, Duration::from_secs(10))
            .ok()
            .unwrap();
        assert_eq!(codigo, Some(0));
        assert!(saida.len() >= 1000 && saida.len() < 200000);
    }
}
