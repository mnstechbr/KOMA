//! Pastas da janela. O app de desenvolvimento só abre a cópia da biblioteca (D-004): os dados ficam
//! em `biblioteca-teste/` e a configuração, os registros e os dados da página em
//! `target/koma-dev/`. O app instalado (recurso `instalado`, D-026) usa as pastas da versão anterior do KOMA
//! e acha as telas e os dicionários ao lado do programa.

use std::fs;
use std::path::{Path, PathBuf};

pub struct Pastas {
    pub config: PathBuf,
    pub dados: PathBuf,
    pub registros: PathBuf,
    pub pagina: PathBuf,
    /// As telas prontas, uma pasta por idioma (D-024).
    pub telas: PathBuf,
}

fn env_dir(nome: &str) -> Option<PathBuf> {
    std::env::var_os(nome)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn casa() -> PathBuf {
    env_dir("HOME")
        .or_else(|| env_dir("USERPROFILE"))
        .unwrap_or_default()
}

/// Uma pasta de dados da versão anterior do KOMA (`library`), que este projeto nunca abre.
fn koma_real(nome: &str) -> Vec<PathBuf> {
    let mut lista = vec![casa().join(".local/share/koma").join(nome)];
    if let Some(d) = env_dir("XDG_DATA_HOME") {
        lista.push(d.join("koma").join(nome));
    }
    if let Some(d) = env_dir("LOCALAPPDATA") {
        lista.push(d.join("KOMA").join(nome));
    }
    lista
}

/// `pasta` é a `nome` da versão anterior do KOMA, mesmo por link ou caminho com `..`?
fn e_do_koma_real(pasta: &Path, nome: &str) -> bool {
    let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let alvo = real(pasta);
    koma_real(nome).iter().any(|b| real(b) == alvo)
}

/// Recusa a biblioteca real, mesmo por link ou caminho com `..`.
#[cfg_attr(feature = "instalado", allow(dead_code))]
pub fn conferir_dados(dados: &Path) -> Result<(), String> {
    if e_do_koma_real(dados, "library") {
        return Err(format!(
            "{} é a biblioteca real do KOMA; use a cópia biblioteca-teste",
            dados.display()
        ));
    }
    Ok(())
}

#[cfg(not(feature = "instalado"))]
pub fn pastas() -> Result<Pastas, String> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf();
    let dev = repo.join("target/koma-dev");
    let dados = env_dir("KOMA_DATA_DIR").unwrap_or_else(|| repo.join("biblioteca-teste"));
    conferir_dados(&dados)?;
    koma::leitura::sessoes::fixar_pasta_kernels(dev.join("kernels"));
    let telas = env_dir("KOMA_TELAS").unwrap_or_else(|| repo.join("crates/telas/dist"));
    Ok(Pastas {
        config: env_dir("KOMA_CONFIG_DIR").unwrap_or_else(|| dev.join("config")),
        registros: env_dir("KOMA_STATE_DIR").unwrap_or_else(|| dev.join("logs")),
        pagina: dev.join("webview"),
        dados,
        telas,
    })
}

/// As pastas da versão anterior do KOMA (`desktop/paths.cjs`), com as mesmas variáveis de troca.
#[cfg(feature = "instalado")]
pub fn pastas() -> Result<Pastas, String> {
    // Sem pasta pessoal absoluta as pastas cairiam na pasta de trabalho.
    if !casa().is_absolute() {
        return Err("pasta pessoal desconhecida".into());
    }
    let programa = std::env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|e| format!("pasta do programa: {e}"))?;
    let programa = programa.parent().unwrap_or(Path::new(".")).to_path_buf();
    koma::leitura::recursos::fixar_raiz(programa.clone());
    #[cfg(windows)]
    let (config, dados, estado, kernels) = {
        let roaming = env_dir("APPDATA").unwrap_or_else(|| casa().join("AppData/Roaming"));
        let local = env_dir("LOCALAPPDATA").unwrap_or_else(|| casa().join("AppData/Local"));
        (
            roaming.join("KOMA"),
            local.join("KOMA").join("library"),
            local.join("KOMA"),
            local.join("KOMA").join("kernels"),
        )
    };
    #[cfg(not(windows))]
    let (config, dados, estado, kernels) = {
        let xdg = |v: &str, padrao: &str| {
            env_dir(v)
                .unwrap_or_else(|| casa().join(padrao))
                .join("koma")
        };
        (
            xdg("XDG_CONFIG_HOME", ".config"),
            xdg("XDG_DATA_HOME", ".local/share").join("library"),
            xdg("XDG_STATE_HOME", ".local/state"),
            xdg("XDG_CACHE_HOME", ".cache").join("kernels"),
        )
    };
    // Os programas da placa de vídeo já compilados (cache, pode ser apagado).
    koma::leitura::sessoes::fixar_pasta_kernels(kernels);
    let config = env_dir("KOMA_CONFIG_DIR").unwrap_or(config);
    let dados = env_dir("KOMA_DATA_DIR").unwrap_or(dados);
    Ok(Pastas {
        // A janela antiga guardava os dados da página direto na pasta de configuração; a nova usa
        // uma pasta própria dentro dela (o que havia antes é importado uma vez, `importar.rs`).
        pagina: config.join("webview"),
        registros: env_dir("KOMA_STATE_DIR").unwrap_or(estado).join("logs"),
        telas: env_dir("KOMA_TELAS").unwrap_or_else(|| programa.join("telas")),
        config,
        dados,
    })
}

/// Cria as pastas só para o dono (0700), como a versão anterior do KOMA.
pub fn criar(p: &Pastas) -> Result<(), String> {
    for dir in [&p.config, &p.dados, &p.registros, &p.pagina] {
        fs::create_dir_all(dir).map_err(|e| format!("pasta {}: {e}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recusa_a_biblioteca_real() {
        let real = casa().join(".local/share/koma/library");
        assert!(conferir_dados(&real).is_err());
        if real.exists() {
            assert!(conferir_dados(&real.join("../library")).is_err());
        }
        assert!(conferir_dados(Path::new("/tmp/biblioteca-teste")).is_ok());
    }
}
