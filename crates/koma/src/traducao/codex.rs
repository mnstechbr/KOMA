//! Assinatura do ChatGPT pelo Codex logado neste computador: sem configurações do usuário,
//! sem regras, só leitura e sessão efêmera. Contrato: `spec-translation.md` §2.6.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use base64::Engine;
use serde_json::{Map, Value, json};

use super::claude_code::{FalhaCli, imagens, rodar};
use super::provedores::{espaco_js, falhou, texto_js, texto_usuario, trim_js};
use super::{ErroTraducao, Perfil};

const PRAZO: Duration = Duration::from_secs(180);
const LIMITE_LOG: usize = 64 * 1024;

/// Pasta própria em `temp_dir` (`mkdtemp`, 0700), apagada ao sair.
struct Pasta(PathBuf);

impl Pasta {
    fn nova() -> std::io::Result<Self> {
        const LETRAS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        loop {
            let mut b = [0u8; 6];
            getrandom::fill(&mut b).map_err(std::io::Error::other)?;
            let sufixo: String = b
                .iter()
                .map(|x| LETRAS[*x as usize % LETRAS.len()] as char)
                .collect();
            let p = std::env::temp_dir().join(format!("koma-codex-{sufixo}"));
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut d = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut d, 0o700);
            match d.create(&p) {
                Ok(()) => return Ok(Self(p)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Pasta {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Os argumentos do `codex`, na ordem da versão anterior do KOMA.
pub fn argumentos(fotos: &[PathBuf], pasta: &Path, modelo: &str, resposta: &Path) -> Vec<String> {
    let mut a = vec!["exec".to_string()];
    for f in fotos {
        a.extend(["-i".into(), f.display().to_string()]);
    }
    a.extend(
        [
            "--skip-git-repo-check",
            "--ephemeral",
            "--ignore-user-config",
            "--ignore-rules",
            "-s",
            "read-only",
            "--color",
            "never",
            "-C",
        ]
        .map(String::from),
    );
    a.push(pasta.display().to_string());
    a.extend(["-m".into(), modelo.into()]);
    // Tradução não precisa de raciocínio longo.
    a.extend(["-c".into(), "model_reasoning_effort=\"low\"".into()]);
    a.extend(["-o".into(), resposta.display().to_string(), "-".into()]);
    a
}

/// `/^model:\s*(\S+)/m`: o modelo que o Codex diz ter usado.
fn modelo_do_log(log: &str) -> Option<String> {
    let c: Vec<char> = log.chars().collect();
    let inicio_de_linha =
        |i: usize| i == 0 || matches!(c[i - 1], '\n' | '\r' | '\u{2028}' | '\u{2029}');
    (0..c.len()).find_map(|i| {
        if !inicio_de_linha(i) || !c[i..].starts_with(&['m', 'o', 'd', 'e', 'l', ':']) {
            return None;
        }
        let mut k = i + 6;
        while k < c.len() && espaco_js(c[k]) {
            k += 1;
        }
        let fim = (k..c.len()).find(|&j| espaco_js(c[j])).unwrap_or(c.len());
        (fim > k).then(|| c[k..fim].iter().collect())
    })
}

/// `runCodex`.
pub fn traduzir(binario: &Path, perfil: &Perfil, corpo: &Value) -> Result<Value, ErroTraducao> {
    let sistema = texto_js(corpo.get("system"));
    let usuario = texto_usuario(corpo)?;
    let fotos = imagens(corpo)?;
    let pasta = Pasta::nova().map_err(|_| falhou())?;
    let resposta = pasta.0.join("resposta.txt");
    let mut arquivos = Vec::with_capacity(fotos.len());
    for (i, b64) in fotos.iter().enumerate() {
        let png = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|_| falhou())?;
        let arquivo = pasta.0.join(format!("fala-{i}.png"));
        std::fs::write(&arquivo, png).map_err(|_| falhou())?;
        arquivos.push(arquivo);
    }
    let mut cmd = Command::new(binario);
    cmd.args(argumentos(&arquivos, &pasta.0, &perfil.modelo, &resposta))
        .current_dir(&pasta.0)
        .env("ELECTRON_RUN_AS_NODE", "");
    let entrada = format!("{sistema}\n\n{usuario}").into_bytes();
    // O log (stdout e stderr) só serve para reconhecer login e limite; nunca é registrado.
    let (codigo, log) = rodar(cmd, entrada, LIMITE_LOG, false, true, PRAZO).map_err(|f| match f {
        FalhaCli::NaoAchou => ErroTraducao::novo(
            "not_configured",
            "Codex não encontrado. Instale o app do ChatGPT (ou o Codex) e faça login para usar a assinatura.",
            503,
        ),
        FalhaCli::Prazo => {
            ErroTraducao::novo("provider_unavailable", "O Codex não respondeu a tempo.", 504)
        }
    })?;
    let texto = std::fs::read(&resposta)
        .map(|b| trim_js(&String::from_utf8_lossy(&b)).to_string())
        .unwrap_or_default();
    drop(pasta);
    let log = String::from_utf8_lossy(&log);
    if codigo != Some(0) || texto.is_empty() {
        let l = log.to_ascii_lowercase();
        let tem = |p: &[&str]| p.iter().any(|x| l.contains(x));
        if tem(&[
            "login",
            "log in",
            "not authenticated",
            "unauthorized",
            "401",
        ]) {
            return Err(ErroTraducao::novo(
                "not_configured",
                "Faça login no Codex/ChatGPT com sua conta para usar este provedor.",
                401,
            ));
        }
        if tem(&["usage limit", "rate limit", "quota", "429"]) {
            return Err(ErroTraducao::novo(
                "quota_exceeded",
                "O limite de uso da assinatura ChatGPT foi atingido. A fila tenta de novo depois.",
                429,
            ));
        }
        return Err(ErroTraducao::novo(
            "provider_unavailable",
            "O Codex não concluiu a tradução.",
            502,
        ));
    }
    let modelo = modelo_do_log(&log).unwrap_or_else(|| perfil.modelo.clone());
    let mut uso = Map::new();
    uso.insert(modelo, json!({}));
    Ok(json!({"type": "result", "is_error": false, "result": texto, "modelUsage": uso}))
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::claude_code::tests::Falso;
    use super::*;

    fn perfil() -> Perfil {
        Perfil {
            provedor: "chatgpt-codex".into(),
            modelo: "gpt-5".into(),
            credencial: String::new(),
        }
    }

    /// O programa falso escreve a resposta no arquivo depois de `-o`.
    const RESPONDE: &str =
        r#"while [ "$1" != "-o" ]; do shift; done; printf ' %s \n' "$RESPOSTA_FALSA" > "$2""#;

    #[test]
    fn modelo_no_log() {
        assert_eq!(
            modelo_do_log("x\nmodel: gpt-5.1-codex\nz").as_deref(),
            Some("gpt-5.1-codex")
        );
        assert_eq!(modelo_do_log("model:\n  o4").as_deref(), Some("o4"));
        assert_eq!(modelo_do_log("a model: x"), None);
        assert_eq!(modelo_do_log("model:   "), None);
    }

    #[test]
    fn chamada() {
        let f = Falso::novo(
            "codex1",
            &format!(
                "echo 'model: gpt-5.2'; ls fala-*.png >> \"$R/fotos\"; RESPOSTA_FALSA='{{\"ok\":1}}'; {RESPONDE}"
            ),
        );
        let corpo = json!({"system": "SIS", "messages": [{"content": "a"}, {"content": "b"}], "images": ["iVBORw0KGgo="]});
        let r = traduzir(&f.programa, &perfil(), &corpo).unwrap();
        assert_eq!(
            r,
            json!({"type": "result", "is_error": false, "result": "{\"ok\":1}", "modelUsage": {"gpt-5.2": {}}})
        );
        assert_eq!(f.ler("stdin"), "SIS\n\na\nb");
        assert_eq!(f.ler("fotos"), "fala-0.png\n");
        let cwd = f.ler("cwd").trim().to_string();
        assert!(
            cwd.contains("koma-codex-") && !Path::new(&cwd).exists(),
            "pasta apagada"
        );
        let argv: Vec<String> = f.ler("argv").lines().map(String::from).collect();
        let esperado = argumentos(
            &[PathBuf::from(&cwd).join("fala-0.png")],
            Path::new(&cwd),
            "gpt-5",
            &PathBuf::from(&cwd).join("resposta.txt"),
        );
        assert_eq!(argv, esperado);
        assert_eq!(argv[1..3], ["-i".to_string(), format!("{cwd}/fala-0.png")]);
        assert_eq!(
            argv[argv.len() - 4..],
            [
                "model_reasoning_effort=\"low\"".to_string(),
                "-o".into(),
                format!("{cwd}/resposta.txt"),
                "-".into()
            ]
        );
        assert!(f.ler("env").contains("ELECTRON_RUN_AS_NODE=\n"));
        // Sem `model:` no log, vale o do perfil.
        let f = Falso::novo("codex2", &format!("RESPOSTA_FALSA=oi; {RESPONDE}"));
        let r = traduzir(&f.programa, &perfil(), &json!({})).unwrap();
        assert_eq!(r["modelUsage"], json!({"gpt-5": {}}));
        assert_eq!(f.ler("stdin"), "\n\n");
    }

    #[test]
    fn erros() {
        let casos = [
            (
                "echo 'Please log in first' >&2; exit 1",
                "not_configured",
                401,
            ),
            ("echo 'HTTP 401'; exit 1", "not_configured", 401),
            (
                "echo 'You hit your usage limit' >&2; exit 1",
                "quota_exceeded",
                429,
            ),
            ("exit 1", "provider_unavailable", 502),
            // Saiu bem, mas não escreveu nada.
            ("exit 0", "provider_unavailable", 502),
            // Escreveu, mas saiu com erro.
            (
                &*format!("RESPOSTA_FALSA=oi; {RESPONDE}; exit 2"),
                "provider_unavailable",
                502,
            ),
        ];
        for (n, (script, codigo, status)) in casos.into_iter().enumerate() {
            let f = Falso::novo(&format!("codex-e{n}"), script);
            let e = traduzir(&f.programa, &perfil(), &json!({})).unwrap_err();
            assert_eq!((e.codigo.as_str(), e.status), (codigo, status), "{script}");
        }
        let e = traduzir(Path::new("/nao/existe/codex"), &perfil(), &json!({})).unwrap_err();
        assert_eq!((e.codigo.as_str(), e.status), ("not_configured", 503));
        let e = traduzir(
            Path::new("/bin/true"),
            &perfil(),
            &json!({"images": ["não é base64"]}),
        );
        assert_eq!(e.unwrap_err().codigo, "provider_failed");
    }
}
