//! Assinaturas do Codex e do Claude: estado e login. Só pergunta aos programas oficiais se há
//! login; nenhuma credencial é lida ou guardada.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

fn casa() -> PathBuf {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    PathBuf::from(std::env::var_os(var).unwrap_or_default())
}

fn variavel(nome: &str) -> Option<PathBuf> {
    std::env::var_os(nome)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// O primeiro candidato que é um arquivo (seguindo links), ou o nome puro para o `PATH`.
fn primeiro(candidatos: Vec<Option<PathBuf>>, padrao: &str) -> PathBuf {
    candidatos
        .into_iter()
        .flatten()
        .find(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file()))
        .unwrap_or_else(|| padrao.into())
}

pub fn binario_claude() -> PathBuf {
    let local = casa().join(".local").join("bin");
    let lista = if cfg!(windows) {
        vec![variavel("KOMA_CLAUDE_BIN"), Some(local.join("claude.exe"))]
    } else {
        vec![
            variavel("KOMA_CLAUDE_BIN"),
            Some(local.join("claude")),
            Some("/usr/local/bin/claude".into()),
            Some("/usr/bin/claude".into()),
        ]
    };
    primeiro(lista, "claude")
}

/// O `codex.exe` que vem dentro do app do Codex/ChatGPT da Microsoft Store (pacote `OpenAI.Codex`).
/// A pasta `WindowsApps` não pode ser listada sem administrador; a pasta de cada pacote instalado
/// para o usuário está no registro. Havendo mais de uma versão, fica a maior.
#[cfg(windows)]
fn codex_do_app() -> Option<PathBuf> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    let pacotes = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages")
        .ok()?;
    let mut achados: Vec<(Vec<u64>, PathBuf)> = pacotes
        .enum_keys()
        .flatten()
        .filter_map(|nome| {
            let resto = nome.strip_prefix("OpenAI.Codex_")?;
            let versao = resto
                .split('_')
                .next()?
                .split('.')
                .map(|n| n.parse().unwrap_or(0))
                .collect();
            let raiz: String = pacotes
                .open_subkey(&nome)
                .ok()?
                .get_value("PackageRootFolder")
                .ok()?;
            let exe = PathBuf::from(raiz).join(r"app\resources\codex.exe");
            exe.is_file().then_some((versao, exe))
        })
        .collect();
    achados.sort();
    achados.pop().map(|(_, exe)| exe)
}

pub fn binario_codex() -> PathBuf {
    let local = casa().join(".local").join("bin");
    let lista = if cfg!(windows) {
        #[cfg(windows)]
        let app = codex_do_app();
        #[cfg(not(windows))]
        let app = None;
        vec![variavel("KOMA_CODEX_BIN"), Some(local.join("codex.exe")), app]
    } else {
        vec![
            variavel("KOMA_CODEX_BIN"),
            Some("/usr/lib/chatgpt/resources/codex".into()),
            Some(local.join("codex")),
            Some("/usr/local/bin/codex".into()),
            Some("/usr/bin/codex".into()),
        ]
    };
    primeiro(lista, "codex")
}

fn comando(arquivo: &PathBuf, args: &[&str]) -> Command {
    let mut c = Command::new(arquivo);
    c.args(args)
        .current_dir(std::env::temp_dir())
        .env("ELECTRON_RUN_AS_NODE", "");
    c
}

/// `run`: `(ok, saída + erros)`; programa ausente vira `(false, "ENOENT")`. Para em 15 s.
fn rodar(arquivo: &PathBuf, args: &[&str], limite: Duration) -> (bool, String) {
    let mut c = comando(arquivo, args);
    c.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut filho = match c.spawn() {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (false, "ENOENT".into()),
        Err(_) => return (false, String::new()),
    };
    let ler = |fonte: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(mut f) = fonte {
                let _ = f.read_to_end(&mut b);
            }
            b
        })
    };
    let saida = ler(filho.stdout.take().map(|s| Box::new(s) as _));
    let erros = ler(filho.stderr.take().map(|s| Box::new(s) as _));
    let fim = Instant::now() + limite;
    let ok = loop {
        match filho.try_wait() {
            Ok(Some(s)) => break s.success(),
            Ok(None) if Instant::now() < fim => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = filho.kill();
                let _ = filho.wait();
                break false;
            }
        }
    };
    let mut texto = saida.join().unwrap_or_default();
    texto.extend(erros.join().unwrap_or_default());
    (ok, String::from_utf8_lossy(&texto).into_owned())
}

/// `subscriptionStatus` com os programas dados (os testes passam programas falsos).
pub fn estado_com(claude: &PathBuf, codex: &PathBuf, limite: Duration) -> Value {
    let (_, saida_claude) = rodar(claude, &["auth", "status"], limite);
    let claude_ok = serde_json::from_str::<Value>(&saida_claude)
        .ok()
        .and_then(|v| v.get("loggedIn").cloned())
        == Some(Value::Bool(true));
    let (ok_codex, saida_codex) = rodar(codex, &["login", "status"], limite);
    let codex_ok = ok_codex && saida_codex.to_lowercase().contains("logged in");
    let item = |id: &str, nome: &str, saida: &str, conectado: bool, ausente: &str, conta: &str| {
        let detalhe = if saida == "ENOENT" {
            ausente
        } else if conectado {
            conta
        } else {
            "Instalado, mas sem login."
        };
        json!({
            "id": id, "name": nome, "installed": saida != "ENOENT", "connected": conectado,
            "detail": detalhe,
        })
    };
    json!([
        item(
            "claude-code",
            "Assinatura Claude (Claude Code)",
            &saida_claude,
            claude_ok,
            "Claude Code não encontrado neste computador.",
            "Conectado com a sua conta Claude."
        ),
        item(
            "chatgpt-codex",
            "Assinatura ChatGPT (Codex)",
            &saida_codex,
            codex_ok,
            "Codex não encontrado. Ele vem com o app do ChatGPT.",
            "Conectado com a sua conta ChatGPT."
        ),
    ])
}

/// A lista de `GET /api/local/subscriptions`.
pub fn estado() -> Value {
    estado_com(&binario_claude(), &binario_codex(), Duration::from_secs(15))
}

/// `connectSubscription`: abre o login oficial solto do KOMA. `false` para id desconhecido.
pub fn conectar(id: &str) -> bool {
    let (arquivo, args): (PathBuf, &[&str]) = match id {
        "claude-code" => (binario_claude(), &["auth", "login"]),
        "chatgpt-codex" => (binario_codex(), &["login"]),
        _ => return false,
    };
    let mut c = comando(&arquivo, args);
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0000_0208); // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
    }
    // Programa ausente: nada a fazer, o estado continua dizendo isso.
    if let Ok(mut filho) = c.spawn() {
        // Recolhe o processo quando ele terminar, sem segurar o pedido.
        std::thread::spawn(move || filho.wait());
    }
    true
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn script(pasta: &std::path::Path, nome: &str, corpo: &str) -> PathBuf {
        let p = pasta.join(nome);
        std::fs::write(&p, format!("#!/bin/sh\n{corpo}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[test]
    fn estado_le_a_saida_dos_programas() {
        let d = std::env::temp_dir().join(format!("koma-assin-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let limite = Duration::from_secs(5);
        let claude = script(&d, "claude", "echo '{\"loggedIn\": true}'");
        let codex = script(&d, "codex", "echo 'Logged in using ChatGPT' >&2");
        let v = estado_com(&claude, &codex, limite);
        assert_eq!(v[0]["connected"], true);
        assert_eq!(v[0]["detail"], "Conectado com a sua conta Claude.");
        assert_eq!(v[1]["connected"], true);
        assert_eq!(
            v.to_string(),
            r#"[{"id":"claude-code","name":"Assinatura Claude (Claude Code)","installed":true,"connected":true,"detail":"Conectado com a sua conta Claude."},{"id":"chatgpt-codex","name":"Assinatura ChatGPT (Codex)","installed":true,"connected":true,"detail":"Conectado com a sua conta ChatGPT."}]"#
        );
        // Saída certa mas saída com erro: o Codex não conta como conectado.
        let codex = script(&d, "codex2", "echo 'Logged in'; exit 1");
        let claude = script(&d, "claude2", "echo 'nada'");
        let v = estado_com(&claude, &codex, limite);
        assert_eq!(v[0]["connected"], false);
        assert_eq!(v[0]["detail"], "Instalado, mas sem login.");
        assert_eq!(v[1]["connected"], false);
        let nada = d.join("nao-existe");
        let v = estado_com(&nada, &nada, limite);
        assert_eq!(v[0]["installed"], false);
        assert_eq!(
            v[1]["detail"],
            "Codex não encontrado. Ele vem com o app do ChatGPT."
        );
        // Programa que não termina é parado no limite.
        let lento = script(&d, "lento", "echo '{\"loggedIn\":true}'; exec sleep 30");
        let t = Instant::now();
        let v = estado_com(&lento, &nada, Duration::from_millis(300));
        assert!(t.elapsed() < Duration::from_secs(5));
        assert_eq!(v[0]["connected"], true);
        let _ = std::fs::remove_dir_all(&d);
        assert!(!conectar("outro"));
    }

    #[test]
    fn candidatos_pulam_o_que_nao_e_arquivo() {
        let pasta = std::env::temp_dir();
        assert_eq!(
            primeiro(
                vec![None, Some(pasta.clone()), Some("/nao/existe".into())],
                "x"
            ),
            PathBuf::from("x")
        );
        let d = std::env::temp_dir().join(format!("koma-cand-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let a = script(&d, "a", "");
        assert_eq!(primeiro(vec![Some(pasta), Some(a.clone())], "x"), a);
        let _ = std::fs::remove_dir_all(&d);
    }
}
