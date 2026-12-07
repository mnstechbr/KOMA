//! O rclone (`lib/backend/storage/rclone.ts`): Google Drive, OneDrive e os outros serviços. O login
//! abre no navegador, pela página oficial; o token fica num `rclone.conf` só do KOMA (permissão 600).
//! O programa roda sempre com a lista de argumentos, nunca por um shell.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::Ajustes;

/// `KOMA_REMOTES`.
pub fn remoto_do_koma(provedor: &str) -> Option<&'static str> {
    match provedor {
        "gdrive" => Some("koma-gdrive"),
        "onedrive" => Some("koma-onedrive"),
        _ => None,
    }
}

/// `rcloneBinary()`.
pub fn binario() -> OsString {
    if let Some(b) = std::env::var_os("KOMA_RCLONE").filter(|b| !b.is_empty()) {
        return b;
    }
    let casa = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_default();
    let candidatos: Vec<PathBuf> = if cfg!(windows) {
        // winget, Scoop e Chocolatey; fora deles, o rclone.exe do PATH.
        let local = std::env::var_os("LOCALAPPDATA")
            .map_or_else(|| casa.join("AppData").join("Local"), PathBuf::from);
        let dados = std::env::var_os("ProgramData")
            .map_or_else(|| PathBuf::from("C:\\ProgramData"), PathBuf::from);
        vec![
            local
                .join("Microsoft")
                .join("WinGet")
                .join("Links")
                .join("rclone.exe"),
            casa.join("scoop").join("shims").join("rclone.exe"),
            dados.join("chocolatey").join("bin").join("rclone.exe"),
        ]
    } else {
        vec![
            "/usr/bin/rclone".into(),
            "/usr/local/bin/rclone".into(),
            casa.join(".local/bin/rclone"),
            casa.join("bin/rclone"),
        ]
    };
    candidatos
        .into_iter()
        .find(|c| c.exists())
        .map_or_else(|| "rclone".into(), PathBuf::into_os_string)
}

/// `komaRcloneConfig()`.
pub fn configuracao(dados: &Path) -> PathBuf {
    dados.join("rclone.conf")
}

/// `RcloneResult`.
#[derive(Debug, Default)]
pub struct Saida {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
    pub faltando: bool,
}

/// Roda um programa com prazo e devolve a saída (`execFile` com `timeout`).
pub fn executar(programa: &OsString, args: &[String], prazo: Duration) -> Saida {
    let mut cmd = Command::new(programa);
    cmd.args(args)
        .current_dir(std::env::temp_dir())
        .env("ELECTRON_RUN_AS_NODE", "")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);
    let mut filho = match cmd.spawn() {
        Ok(f) => f,
        Err(e) => {
            return Saida {
                faltando: e.kind() == std::io::ErrorKind::NotFound,
                ..Saida::default()
            };
        }
    };
    let ler = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut v = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut v);
            }
            String::from_utf8_lossy(&v).into_owned()
        })
    };
    let saida = ler(filho.stdout.take().map(|s| Box::new(s) as _));
    let erro = ler(filho.stderr.take().map(|s| Box::new(s) as _));
    let inicio = Instant::now();
    let status = loop {
        match filho.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if inicio.elapsed() < prazo => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = filho.kill();
                let _ = filho.wait();
                break None;
            }
        }
    };
    // Morto por prazo: um neto pode segurar os canais abertos, então não espera a leitura.
    let Some(status) = status else {
        return Saida::default();
    };
    Saida {
        ok: status.success(),
        stdout: saida.join().unwrap_or_default(),
        stderr: erro.join().unwrap_or_default(),
        faltando: false,
    }
}

/// `runRclone(settings, args, timeout)`: remotos do KOMA usam o arquivo próprio; "outro provedor"
/// usa o rclone do usuário.
pub fn rodar(dados: &Path, provedor: &str, args: &[&str], prazo: Duration) -> Saida {
    let mut tudo: Vec<String> = Vec::new();
    if provedor != "rclone" {
        tudo.push("--config".into());
        tudo.push(configuracao(dados).to_string_lossy().into_owned());
    }
    tudo.extend(args.iter().map(|s| s.to_string()));
    executar(&binario(), &tudo, prazo)
}

const RAPIDO: Duration = Duration::from_secs(15);

/// `rcloneInstalled()`.
pub fn instalado(dados: &Path) -> Value {
    let r = rodar(dados, "rclone", &["version"], RAPIDO);
    let versao = r.stdout.split('\n').next().unwrap_or("").trim();
    json!({ "installed": !r.faltando && r.ok, "version": versao })
}

/// `configuredRemotes(provider)`.
pub fn remotos(dados: &Path, provedor: &str) -> Vec<String> {
    let r = rodar(dados, provedor, &["listremotes"], RAPIDO);
    if !r.ok {
        return Vec::new();
    }
    r.stdout
        .split('\n')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// Situação da última tentativa de conexão (`connecting`): `[gdrive, onedrive]`.
static CONECTANDO: Mutex<[(bool, String); 2]> =
    Mutex::new([(false, String::new()), (false, String::new())]);

fn posicao(provedor: &str) -> usize {
    usize::from(provedor == "onedrive")
}

/// `connectionState(provider)`.
pub fn conexao(provedor: &str) -> Value {
    let (rodando, erro) = CONECTANDO.lock().unwrap()[posicao(provedor)].clone();
    json!({ "running": rodando, "error": erro })
}

/// `remoteSections()`: os nomes dos campos de cada seção (os valores nunca vão para os registros).
fn secoes(dados: &Path) -> HashMap<String, HashMap<String, String>> {
    let texto = std::fs::read_to_string(configuracao(dados)).unwrap_or_default();
    let mut saida: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut atual: Option<String> = None;
    for linha in texto.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)) {
        if let Some(nome) = linha
            .strip_prefix('[')
            .map(str::trim_end)
            .and_then(|l| l.strip_suffix(']'))
            && !nome.is_empty()
        {
            saida.insert(nome.to_string(), HashMap::new());
            atual = Some(nome.to_string());
            continue;
        }
        let chave: String = linha
            .chars()
            .take_while(|c| c.is_ascii_lowercase() || *c == '_')
            .collect();
        if let (false, Some(resto), Some(secao)) = (
            chave.is_empty(),
            linha[chave.len()..].trim_start().strip_prefix('='),
            atual.as_ref().and_then(|a| saida.get_mut(a)),
        ) {
            secao.insert(chave, resto.trim_start().to_string());
        }
    }
    saida
}

/// `komaRemoteReady(provider)`: o OneDrive também precisa saber qual drive usar.
pub fn pronto(dados: &Path, provedor: &str) -> bool {
    let Some(secao) = remoto_do_koma(provedor).and_then(|n| secoes(dados).remove(n)) else {
        return false;
    };
    let tem = |k: &str| secao.get(k).is_some_and(|v| !v.is_empty());
    tem("token") && (provedor == "gdrive" || (tem("drive_id") && tem("drive_type")))
}

fn gravar_privado(arquivo: &Path, texto: &str) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    std::io::Write::write_all(&mut o.open(arquivo)?, texto.as_bytes())
}

/// `writeRemote(name, fields)`.
fn gravar_remoto(dados: &Path, nome: &str, campos: &[(&str, String)]) -> std::io::Result<()> {
    let arquivo = configuracao(dados);
    let texto = std::fs::read_to_string(&arquivo).unwrap_or_default();
    // Blocos que começam em cada linha com "[".
    let mut blocos: Vec<String> = Vec::new();
    for linha in texto.split_inclusive('\n') {
        match blocos.last_mut() {
            Some(b) if !linha.starts_with('[') => b.push_str(linha),
            _ => blocos.push(linha.to_string()),
        }
    }
    let cabeca = format!("[{nome}]");
    let mantido: String = blocos
        .into_iter()
        .filter(|b| !b.starts_with(&cabeca))
        .collect();
    let bloco = format!(
        "{cabeca}\n{}\n\n",
        campos
            .iter()
            .map(|(k, v)| format!("{k} = {v}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let separador = if mantido.trim().is_empty() {
        ""
    } else {
        "\n\n"
    };
    let parcial = super::disco::com_sufixo(&arquivo, ".partial");
    gravar_privado(
        &parcial,
        &format!("{}{separador}{bloco}", mantido.trim_end()),
    )?;
    std::fs::rename(parcial, arquivo)
}

const LOGIN: Duration = Duration::from_secs(600);

/// `connectOneDrive()`: o login oficial abre no navegador e o KOMA descobre o drive pessoal.
fn conectar_onedrive(dados: &Path) -> Result<(), String> {
    let r = rodar(dados, "onedrive", &["authorize", "onedrive"], LOGIN);
    let token = r
        .stdout
        .split_once("--->")
        .and_then(|(_, d)| d.split_once("<---"))
        .map(|(t, _)| t.trim())
        .filter(|t| t.starts_with('{') && t.ends_with('}'))
        .and_then(|t| serde_json::from_str::<Value>(t).ok());
    let Some(token) = token else {
        return Err(if r.faltando {
            "O rclone não está instalado neste computador.".into()
        } else {
            "O login do OneDrive não foi concluído. Tente conectar de novo.".into()
        });
    };
    let acesso = token["access_token"].as_str().unwrap_or("undefined");
    let recusa = || "A Microsoft não informou o OneDrive desta conta.".to_string();
    let agente = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut resposta = agente
        .get("https://graph.microsoft.com/v1.0/me/drive")
        .header("Authorization", &format!("Bearer {acesso}"))
        .call()
        .map_err(|_| recusa())?;
    let sucesso = resposta.status().is_success();
    let drive: Value = resposta.body_mut().read_json().unwrap_or(Value::Null);
    let (id, tipo) = (
        drive["id"].as_str().unwrap_or(""),
        drive["driveType"].as_str().unwrap_or(""),
    );
    let id_ok = (1..=200).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!._-".contains(&b));
    if !sucesso || !id_ok || !matches!(tipo, "personal" | "business" | "documentLibrary") {
        return Err(recusa());
    }
    gravar_remoto(
        dados,
        "koma-onedrive",
        &[
            ("type", "onedrive".into()),
            ("token", crate::traducao::json_js::stringify(&token)),
            ("drive_id", id.into()),
            ("drive_type", tipo.into()),
        ],
    )
    .map_err(|_| "Não foi possível conectar.".to_string())
}

/// `connectGoogleDrive()`: a permissão drive.file só enxerga os arquivos que o KOMA criou.
fn conectar_google(dados: &Path) -> Result<(), String> {
    let r = rodar(
        dados,
        "gdrive",
        &[
            "config",
            "create",
            "koma-gdrive",
            "drive",
            "scope=drive.file",
        ],
        LOGIN,
    );
    if pronto(dados, "gdrive") {
        return Ok(());
    }
    Err(if r.faltando {
        "O rclone não está instalado neste computador.".into()
    } else {
        "O login do Google Drive não foi concluído. Tente conectar de novo.".into()
    })
}

/// `startConnect(provider)`: a conexão termina em segundo plano.
pub fn conectar(dados: &Path, provedor: &str) {
    let i = posicao(provedor);
    {
        let mut estado = CONECTANDO.lock().unwrap();
        if estado[i].0 {
            return;
        }
        let arquivo = configuracao(dados);
        let _ = std::fs::create_dir_all(dados);
        if !arquivo.exists() {
            let _ = gravar_privado(&arquivo, "");
        }
        #[cfg(unix)]
        let _ = std::fs::set_permissions(
            &arquivo,
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        );
        estado[i] = (true, String::new());
    }
    let (dados, onedrive) = (dados.to_path_buf(), provedor == "onedrive");
    std::thread::spawn(move || {
        let r = if onedrive {
            conectar_onedrive(&dados)
        } else {
            conectar_google(&dados)
        };
        CONECTANDO.lock().unwrap()[i] = (false, r.err().unwrap_or_default());
    });
}

/// `disconnect(provider)`.
pub fn desconectar(dados: &Path, provedor: &str) {
    if let Some(nome) = remoto_do_koma(provedor) {
        rodar(dados, provedor, &["config", "delete", nome], RAPIDO);
    }
}

/// `remoteRoot(settings)`.
pub fn raiz_remota(a: &Ajustes) -> String {
    let remoto = match a.provedor.as_str() {
        "disk" => super::disco::PREFIXO.to_string(),
        p => remoto_do_koma(p).map_or_else(|| a.remoto.clone(), |n| format!("{n}:")),
    };
    format!("{remoto}{}", a.pasta)
}

/// `accountSpace(settings)`: nem todo serviço informa; aí volta `null`.
pub fn espaco_da_conta(dados: &Path, a: &Ajustes) -> Value {
    let raiz = raiz_remota(a);
    let remoto = format!("{}:", raiz.split(':').next().unwrap_or(""));
    let r = rodar(
        dados,
        &a.provedor,
        &["about", &remoto, "--json"],
        Duration::from_secs(30),
    );
    if !r.ok {
        return Value::Null;
    }
    let Ok(Value::Object(d)) = serde_json::from_str::<Value>(&r.stdout) else {
        // `JSON.parse` aceita `null`/números e o acesso a campo dá undefined.
        return match serde_json::from_str::<Value>(&r.stdout) {
            Ok(Value::Null) | Err(_) => Value::Null,
            Ok(_) => json!({ "total": null, "used": null, "free": null }),
        };
    };
    let campo = |k: &str| match d.get(k) {
        Some(Value::Number(n)) => n
            .as_f64()
            .map_or(Value::Null, crate::configuracoes::numero_js),
        Some(v) => v.clone(),
        None => Value::Null,
    };
    json!({ "total": campo("total"), "used": campo("used"), "free": campo("free") })
}

#[cfg(all(test, unix))]
pub mod tests {
    use super::*;

    /// Um rclone falso: anota os argumentos e responde como o de verdade.
    pub fn falso(pasta: &Path) -> OsString {
        let s = pasta.join("rclone-falso");
        std::fs::write(
            &s,
            r#"#!/bin/sh
d="$(dirname "$0")"
echo "$@" >> "$d/chamadas"
[ "$1" = --config ] && shift 2
l() { case "$1" in *:*) echo "$d/nuvem/${1#*:}" ;; *) echo "$1" ;; esac; }
case "$1" in
  version) echo 'rclone v9.9 falso'; echo outra ;;
  listremotes) printf 'mega:\n\nkoma-gdrive:\n' ;;
  about) echo '{"total": 10, "free": 4.0}' ;;
  dorme) sleep 5 ;;
  copyto) mkdir -p "$(dirname "$(l "$3")")" && cp "$(l "$2")" "$(l "$3")" ;;
  lsjson) printf '[{"Size":%s}]' "$(wc -c < "$(l "$2")" | tr -d ' ')" ;;
  *) echo erro >&2; exit 3 ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(&s, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        // Um processo que outro teste abriu neste instante pode herdar o arquivo ainda aberto
        // para escrita (ETXTBSY) até rodar: espera o script poder rodar uma vez.
        for _ in 0..200 {
            match std::process::Command::new(&s).arg("version").output() {
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                _ => break,
            }
        }
        let _ = std::fs::remove_file(pasta.join("chamadas"));
        s.into_os_string()
    }

    fn pasta(nome: &str) -> PathBuf {
        let p =
            std::env::temp_dir().join(format!("koma-teste-rclone-{nome}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn roda_o_programa_sem_shell_e_com_prazo() {
        let p = pasta("rodar");
        let bin = falso(&p);
        let r = executar(&bin, &["version".into()], RAPIDO);
        assert!(r.ok && r.stdout.starts_with("rclone v9.9 falso"), "{r:?}");
        // Um argumento com ; e $() chega inteiro, sem passar por shell.
        let r = executar(&bin, &["a; touch x $(id)".into()], RAPIDO);
        assert!(!r.ok && r.stderr == "erro\n");
        assert!(!p.join("x").exists());
        let chamadas = std::fs::read_to_string(p.join("chamadas")).unwrap();
        assert!(chamadas.contains("a; touch x $(id)"));
        let t = Instant::now();
        assert!(!executar(&bin, &["dorme".into()], Duration::from_millis(300)).ok);
        assert!(t.elapsed() < Duration::from_secs(3));
        assert!(executar(&p.join("nao-existe").into_os_string(), &[], RAPIDO).faltando);
        std::fs::remove_dir_all(p).unwrap();
    }

    #[test]
    fn le_e_grava_o_arquivo_de_configuracao() {
        let p = pasta("conf");
        assert!(!pronto(&p, "gdrive"));
        std::fs::write(
            configuracao(&p),
            "[mega]\ntype = mega\n\n[koma-onedrive]\ntype = onedrive\ntoken = {}\n",
        )
        .unwrap();
        assert!(!pronto(&p, "onedrive"));
        gravar_remoto(
            &p,
            "koma-onedrive",
            &[
                ("token", "{\"a\":1}".into()),
                ("drive_id", "x".into()),
                ("drive_type", "personal".into()),
            ],
        )
        .unwrap();
        gravar_remoto(&p, "koma-gdrive", &[("token", "t".into())]).unwrap();
        assert!(pronto(&p, "onedrive") && pronto(&p, "gdrive"));
        let texto = std::fs::read_to_string(configuracao(&p)).unwrap();
        assert_eq!(texto.matches("[koma-onedrive]").count(), 1);
        assert!(
            texto.starts_with("[mega]\ntype = mega\n\n[koma-onedrive]\ntoken = {\"a\":1}\n"),
            "{texto}"
        );
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(configuracao(&p))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        std::fs::remove_dir_all(p).unwrap();
    }

    #[test]
    fn raiz_dos_provedores() {
        let a = |p: &str| Ajustes {
            provedor: p.into(),
            remoto: "mega:".into(),
            ..Ajustes::default()
        };
        assert_eq!(raiz_remota(&a("gdrive")), "koma-gdrive:KOMA");
        assert_eq!(raiz_remota(&a("rclone")), "mega:KOMA");
        assert_eq!(raiz_remota(&a("disk")), "koma-disk:KOMA");
    }
}
