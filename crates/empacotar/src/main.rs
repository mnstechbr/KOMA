//! Monta o KOMA instalável (D-026). No Windows, o instalador `KOMA-Setup-<versão>.exe`; no Linux, uma
//! pasta pronta e o RPM.
//!
//!     cargo run -p koma-empacotar -- [--sem-compilar] [--sem-rpm]
//!
//! O pacote leva o programa (com os modelos dentro), as telas (`crates/telas/dist`), os dicionários da
//! leitura (`models/`), o ícone, a licença e os avisos de terceiros. No fim confere que nada do KOMA
//! antigo (Node, Electron) vai junto.
//!
//! Windows: compila com o alvo nativo (MSVC) e gera o instalador com o `scripts/koma.nsi`, que instala
//! por usuário em `%LOCALAPPDATA%\Programs\KOMA`. O `makensis.exe` vem de `KOMA_NSIS`, de
//! `artifacts/runtimes/win32-x64/nsis-*/` (fora do git), do PATH ou de `Program Files (x86)\NSIS`.
//!
//! Linux: a pasta leva o `instalar.sh`, que instala por usuário em `~/.local/share/koma/app/current`;
//! o RPM põe a mesma pasta em `/opt/koma`.
//!
//! Variáveis: `CARGO_TARGET_DIR` (onde o cargo compila), `KOMA_SAIDA` (padrão `<target>/pacote` no
//! Windows e `~/.cache/koma-rust/pacote` no Linux), `CARGO_BUILD_JOBS` e `KOMA_NSIS`.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// Acima do 1.0.6 da versão anterior do KOMA, para o instalador e o RPM poderem substituí-la.
const VERSAO: &str = "2.1.0";
const LANCAMENTO: &str = "1";

/// Os modelos vão dentro do programa; do lado de fora só os dicionários da leitura.
const DICIONARIOS: [&str; 3] = [
    "paddleocr_v5_dict.txt",
    "paddleocr_v5_latin_dict.txt",
    "paddleocr_v5_korean_dict.txt",
];
const PROIBIDOS: [&str; 6] = [
    "node",
    "node_modules",
    ".next",
    "electron",
    "server.js",
    "package.json",
];

type Res<T = ()> = Result<T, String>;

struct Opcoes {
    compilar: bool,
    rpm: bool,
}

struct Lugares {
    raiz: PathBuf,
    alvo: PathBuf,
    saida: PathBuf,
}

fn main() -> ExitCode {
    let mut op = Opcoes {
        compilar: true,
        rpm: true,
    };
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--sem-compilar" => op.compilar = false,
            "--sem-rpm" => op.rpm = false,
            "-h" | "--help" => {
                println!(
                    "empacotar [--sem-compilar] [--sem-rpm]\n  --sem-compilar  usa o crates/telas/dist e o programa que já existem\n  --sem-rpm       no Linux, só monta a pasta"
                );
                return ExitCode::SUCCESS;
            }
            outro => {
                eprintln!("Opção desconhecida: {outro}");
                return ExitCode::from(2);
            }
        }
    }
    match executar(&op) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Erro: {e}");
            ExitCode::FAILURE
        }
    }
}

fn lugares() -> Lugares {
    let raiz = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .map(|p| sem_prefixo_unc(&p))
        .unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let alvo = var_pasta("CARGO_TARGET_DIR").unwrap_or_else(|| raiz.join("target"));
    let saida = var_pasta("KOMA_SAIDA").unwrap_or_else(|| {
        if cfg!(windows) {
            alvo.join("pacote")
        } else {
            casa().join(".cache/koma-rust/pacote")
        }
    });
    Lugares { raiz, alvo, saida }
}

fn executar(op: &Opcoes) -> Res {
    let l = lugares();
    if op.compilar {
        compilar(&l)?;
    }
    if cfg!(windows) {
        let pasta = montar_windows(&l)?;
        conferir_windows(&pasta)?;
        println!("Instalador: {}", instalador(&l, &pasta)?.display());
    } else {
        let pasta = montar_linux(&l)?;
        conferir_linux(&pasta)?;
        println!("Pasta: {} ({} MB)", pasta.display(), tamanho(&pasta) >> 20);
        if op.rpm {
            rpm(&l, &pasta)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Utilidades

fn var_pasta(nome: &str) -> Option<PathBuf> {
    std::env::var_os(nome)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn casa() -> PathBuf {
    var_pasta("HOME")
        .or_else(|| var_pasta("USERPROFILE"))
        .unwrap_or_default()
}

/// `canonicalize` no Windows devolve `\\?\C:\...`, que o NSIS e o trunk não aceitam.
fn sem_prefixo_unc(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(resto) if !resto.starts_with("UNC\\") => PathBuf::from(resto),
        _ => p.to_path_buf(),
    }
}

/// Roda um programa e falha se ele falhar. No Linux, com prioridade baixa (`nice`).
fn rodar(programa: impl AsRef<OsStr>, args: &[&OsStr], pasta: &Path, env: &[(&str, &OsStr)]) -> Res {
    let programa = programa.as_ref();
    let mostrar: Vec<String> = std::iter::once(programa)
        .chain(args.iter().copied())
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    println!("+ {}", mostrar.join(" "));
    let mut cmd = if cfg!(unix) {
        let mut c = Command::new("nice");
        c.args([OsStr::new("-n"), OsStr::new("10"), programa]);
        c
    } else {
        Command::new(programa)
    };
    cmd.args(args).current_dir(pasta);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let estado = cmd
        .status()
        .map_err(|e| format!("não deu para rodar {}: {e}", programa.to_string_lossy()))?;
    if estado.success() {
        Ok(())
    } else {
        Err(format!("{} terminou com {estado}", programa.to_string_lossy()))
    }
}

fn copiar(de: &Path, para: &Path) -> Res {
    if let Some(pai) = para.parent() {
        fs::create_dir_all(pai).map_err(|e| format!("{}: {e}", pai.display()))?;
    }
    fs::copy(de, para)
        .map(|_| ())
        .map_err(|e| format!("copiar {} para {}: {e}", de.display(), para.display()))
}

/// Copia uma pasta inteira, pulando o que `pular` recusar (pelo nome).
fn copiar_pasta(de: &Path, para: &Path, pular: &dyn Fn(&str) -> bool) -> Res {
    fs::create_dir_all(para).map_err(|e| format!("{}: {e}", para.display()))?;
    let mut itens: Vec<_> = fs::read_dir(de)
        .map_err(|e| format!("{}: {e}", de.display()))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{}: {e}", de.display()))?;
    itens.sort_by_key(|e| e.file_name());
    for e in itens {
        let nome = e.file_name().to_string_lossy().into_owned();
        if pular(&nome) {
            continue;
        }
        let tipo = e.file_type().map_err(|e| e.to_string())?;
        if tipo.is_dir() {
            copiar_pasta(&e.path(), &para.join(&nome), pular)?;
        } else {
            copiar(&e.path(), &para.join(&nome))?;
        }
    }
    Ok(())
}

/// Todos os caminhos dentro de `pasta` (pastas e arquivos), sem seguir links.
fn tudo(pasta: &Path) -> Vec<PathBuf> {
    let mut saida = Vec::new();
    let mut pilha = vec![pasta.to_path_buf()];
    while let Some(p) = pilha.pop() {
        let Ok(lidas) = fs::read_dir(&p) else {
            continue;
        };
        for e in lidas.flatten() {
            let caminho = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                pilha.push(caminho.clone());
            }
            saida.push(caminho);
        }
    }
    saida.sort();
    saida
}

fn tamanho(pasta: &Path) -> u64 {
    tudo(pasta)
        .iter()
        .filter_map(|p| fs::symlink_metadata(p).ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

fn pasta_nova(p: &Path) -> Res {
    if p.exists() {
        fs::remove_dir_all(p).map_err(|e| format!("apagar {}: {e}", p.display()))?;
    }
    fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))
}

// ---------------------------------------------------------------------------------------------
// Compilação

fn compilar(l: &Lugares) -> Res {
    let alvo = l.alvo.as_os_str();
    rodar(
        "trunk",
        &["build".as_ref(), "--release".as_ref()],
        &l.raiz.join("crates/telas"),
        &[("CARGO_TARGET_DIR", alvo)],
    )?;
    let mut args: Vec<&OsStr> = [
        "build",
        "-q",
        "--release",
        "-p",
        "koma-app",
        "--features",
        "instalado",
    ]
    .iter()
    .map(OsStr::new)
    .collect();
    // No Linux o padrão era 3 tarefas, para o computador continuar usável; no Windows, o cargo decide.
    let jobs = std::env::var("CARGO_BUILD_JOBS")
        .ok()
        .or_else(|| cfg!(unix).then(|| "3".to_string()));
    if let Some(j) = &jobs {
        args.extend([OsStr::new("-j"), OsStr::new(j)]);
    }
    rodar("cargo", &args, &l.raiz, &[("CARGO_TARGET_DIR", alvo)])
}

/// Telas, dicionários, licença e avisos: iguais nos dois sistemas.
fn copiar_comum(l: &Lugares, pasta: &Path) -> Res {
    copiar_pasta(&l.raiz.join("crates/telas/dist"), &pasta.join("telas"), &|n| {
        n == ".trunk-lock" || n.ends_with(".entrada.css")
    })?;
    for d in DICIONARIOS {
        copiar(&l.raiz.join("models").join(d), &pasta.join("models").join(d))?;
    }
    for f in ["LICENSE", "THIRD-PARTY-NOTICES"] {
        copiar(&l.raiz.join(f), &pasta.join(f))?;
    }
    Ok(())
}

/// Algo do KOMA antigo (Node, Electron) no pacote?
fn restos_do_antigo(pasta: &Path) -> Res {
    let achados: Vec<String> = tudo(pasta)
        .into_iter()
        .filter(|p| {
            let n = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            PROIBIDOS.contains(&n.as_str()) || n.to_lowercase().contains("electron")
        })
        .take(5)
        .map(|p| p.display().to_string())
        .collect();
    if achados.is_empty() {
        Ok(())
    } else {
        Err(format!("o pacote leva restos do KOMA antigo: {achados:?}"))
    }
}

fn exigir(pasta: &Path, arquivos: &[&str]) -> Res {
    let dicionarios = DICIONARIOS.map(|d| format!("models/{d}"));
    for f in arquivos
        .iter()
        .copied()
        .chain(dicionarios.iter().map(String::as_str))
    {
        if !pasta.join(f).is_file() {
            return Err(format!("falta no pacote: {f}"));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Windows

fn montar_windows(l: &Lugares) -> Res<PathBuf> {
    let pasta = l
        .saida
        .join(format!("koma-{VERSAO}-{LANCAMENTO}-windows"));
    pasta_nova(&pasta)?;
    // O perfil release já tira os símbolos (strip = true). Com o MSVC o carregador do WebView2 vai
    // dentro do programa: não há WebView2Loader.dll para levar.
    copiar(&l.alvo.join("release/koma.exe"), &pasta.join("koma.exe"))?;
    copiar_comum(l, &pasta)?;
    copiar(&l.raiz.join("app/icons/icon.ico"), &pasta.join("koma.ico"))?;
    Ok(pasta)
}

fn conferir_windows(pasta: &Path) -> Res {
    restos_do_antigo(pasta)?;
    for p in tudo(pasta) {
        let nome = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // O Windows recusa estes caracteres; o NSIS só falharia na hora de instalar.
        let link = fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink());
        if link || nome.chars().any(|c| "<>:\"|?*\\".contains(c)) {
            return Err(format!("nome ou link que o Windows não aceita: {}", p.display()));
        }
    }
    exigir(
        pasta,
        &[
            "koma.exe",
            "koma.ico",
            "LICENSE",
            "THIRD-PARTY-NOTICES",
            "telas/index.html",
            "telas/koma-telas.js",
            "telas/koma-telas_bg.wasm",
        ],
    )
}

/// O `makensis.exe`: `KOMA_NSIS`, a cópia em `artifacts/`, o PATH ou a instalação padrão.
fn achar_makensis(l: &Lugares) -> Res<PathBuf> {
    if let Some(p) = var_pasta("KOMA_NSIS") {
        let exe = if p.is_dir() { p.join("makensis.exe") } else { p };
        return exe
            .is_file()
            .then_some(exe.clone())
            .ok_or_else(|| format!("KOMA_NSIS não tem o makensis: {}", exe.display()));
    }
    let runtimes = l.raiz.join("artifacts/runtimes/win32-x64");
    let mut copias: Vec<PathBuf> = fs::read_dir(&runtimes)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("nsis-"))
        .map(|e| e.path().join("makensis.exe"))
        .filter(|p| p.is_file())
        .collect();
    copias.sort();
    if let Some(p) = copias.pop() {
        return Ok(p);
    }
    let no_path = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .map(|d| d.join("makensis.exe"));
    let padrao = ["ProgramFiles(x86)", "ProgramFiles"]
        .into_iter()
        .filter_map(var_pasta)
        .map(|d| d.join("NSIS/makensis.exe"));
    no_path.chain(padrao).find(|p| p.is_file()).ok_or_else(|| {
        format!(
            "NSIS não encontrado: descompacte o NSIS em {} ou aponte KOMA_NSIS para o makensis.exe",
            runtimes.display()
        )
    })
}

fn instalador(l: &Lugares, pasta: &Path) -> Res<PathBuf> {
    let makensis = achar_makensis(l)?;
    let saida = l.saida.join(format!("KOMA-Setup-{VERSAO}.exe"));
    // O desinstalador apaga só o que o pacote pôs na pasta, nunca a pasta inteira.
    let mut itens: Vec<_> = fs::read_dir(pasta)
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    itens.sort_by_key(|e| e.file_name());
    let remover: String = itens
        .iter()
        .map(|e| {
            let nome = e.file_name().to_string_lossy().into_owned();
            if e.path().is_dir() {
                format!("  RMDir /r \"$INSTDIR\\{nome}\"\n")
            } else {
                format!("  Delete \"$INSTDIR\\{nome}\"\n")
            }
        })
        .collect();
    let arquivo_remover = l.saida.join("remover.nsh");
    // O NSIS lê o .nsh como UTF-8 com a marca no começo.
    fs::write(&arquivo_remover, format!("\u{feff}{remover}"))
        .map_err(|e| format!("{}: {e}", arquivo_remover.display()))?;
    let def = |nome: &str, valor: &Path| format!("-D{nome}={}", valor.display());
    let args = [
        "-V2".to_string(),
        format!("-DVERSION={VERSAO}"),
        def("BUNDLE", pasta),
        def("OUTFILE", &saida),
        def("REMOVER", &arquivo_remover),
        l.raiz.join("scripts/koma.nsi").display().to_string(),
    ];
    let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    rodar(&makensis, &args, &l.raiz, &[])?;
    Ok(saida)
}

// ---------------------------------------------------------------------------------------------
// Linux

const INSTALAR: &str = r#"#!/usr/bin/env bash
# Instala este KOMA só para o seu usuário: a biblioteca e as configurações ficam.
set -euo pipefail
ORIGEM="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BASE="${XDG_DATA_HOME:-$HOME/.local/share}"
APP="$BASE/koma/app"
DESTINO="$APP/releases/$(basename "$ORIGEM")"
test -x "$ORIGEM/koma"
mkdir -p "$APP/releases" "$BASE/applications"
if [ -e "$DESTINO" ]; then
  echo 'Esta versão já está instalada.' >&2
  exit 1
fi
cp -a "$ORIGEM" "$DESTINO"
ln -s "$DESTINO" "$APP/current.new"
mv -Tf "$APP/current.new" "$APP/current"
# Exec segue o padrão Desktop Entry, não o shell.
EXEC="${APP//\\/\\\\}/current/koma"
EXEC="${EXEC//\"/\\\"}"
EXEC="${EXEC//\`/\\\`}"
EXEC="${EXEC//\$/\\\$}"
EXEC="${EXEC//%/%%}"
cat > "$BASE/applications/koma.desktop" <<EOF
[Desktop Entry]
Version=1.0
Type=Application
Name=KOMA
Comment=Biblioteca pessoal e tradução de mangás
Exec="$EXEC"
Icon=$APP/current/koma.png
Terminal=false
Categories=Graphics;Viewer;
StartupWMClass=koma
EOF
chmod 644 "$BASE/applications/koma.desktop"
if command -v update-desktop-database >/dev/null; then update-desktop-database "$BASE/applications"; fi
echo "KOMA instalado. A biblioteca continua em $BASE/koma/library."
"#;

const DESKTOP: &str = "[Desktop Entry]
Version=1.0
Type=Application
Name=KOMA
Comment=Biblioteca pessoal e tradução de mangás
Exec=/opt/koma/koma
Icon=/opt/koma/koma.png
Terminal=false
Categories=Graphics;Viewer;
StartupWMClass=koma
";

#[cfg(unix)]
fn executavel(p: &Path) -> Res {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())
}

#[cfg(not(unix))]
fn executavel(_p: &Path) -> Res {
    Ok(())
}

fn montar_linux(l: &Lugares) -> Res<PathBuf> {
    let pasta = l.saida.join(format!("koma-{VERSAO}-{LANCAMENTO}"));
    pasta_nova(&pasta)?;
    copiar(&l.alvo.join("release/koma"), &pasta.join("koma"))?;
    executavel(&pasta.join("koma"))?;
    copiar_comum(l, &pasta)?;
    copiar(&l.raiz.join("app/icons/icon.png"), &pasta.join("koma.png"))?;
    let instalar = pasta.join("instalar.sh");
    fs::write(&instalar, INSTALAR).map_err(|e| e.to_string())?;
    executavel(&instalar)?;
    Ok(pasta)
}

fn conferir_linux(pasta: &Path) -> Res {
    restos_do_antigo(pasta)?;
    exigir(
        pasta,
        &[
            "koma",
            "koma.png",
            "LICENSE",
            "THIRD-PARTY-NOTICES",
            "telas/index.html",
            "telas/koma-telas.js",
            "telas/koma-telas_bg.wasm",
            "telas/pdf/pdf.min.mjs",
        ],
    )
}

fn rpm(l: &Lugares, pasta: &Path) -> Res {
    let topo = l.saida.join("rpm");
    for d in ["BUILD", "BUILDROOT", "RPMS", "SOURCES", "SPECS", "SRPMS", "tmp"] {
        fs::create_dir_all(topo.join(d)).map_err(|e| e.to_string())?;
    }
    let spec = format!(
        r#"Name: koma
Version: {VERSAO}
Release: {LANCAMENTO}
Summary: Biblioteca pessoal e tradução de mangás, manhwas e manhuas
License: GPL-3.0-or-later
BuildArch: x86_64
AutoReqProv: no
Requires: webkit2gtk4.1, gtk3, libsoup3, libstdc++, libayatana-appindicator-gtk3
%define _build_id_links none
%define __os_install_post %{{nil}}

%description
KOMA em Rust (GPL-3.0-or-later): lê os balões, traduz e redesenha as páginas no próprio computador.

%install
mkdir -p "%{{buildroot}}/opt" "%{{buildroot}}/usr/share/applications"
cp -a "$KOMA_PASTA" "%{{buildroot}}/opt/koma"
rm -f "%{{buildroot}}/opt/koma/instalar.sh"
cat > "%{{buildroot}}/usr/share/applications/koma.desktop" <<'DESKTOP'
{DESKTOP}DESKTOP

%files
/opt/koma
/usr/share/applications/koma.desktop

%changelog
* Mon Dec 07 2026 Jean Vitor <mnstechbr@outlook.com> - {VERSAO}-{LANCAMENTO}
- KOMA em Rust, sem Node, Next.js nem Electron, com modelos próprios e sem ONNX Runtime.
"#
    );
    let arquivo = topo.join("SPECS/koma.spec");
    fs::write(&arquivo, spec).map_err(|e| e.to_string())?;
    let defs = [
        format!("_topdir {}", topo.display()),
        "_binary_payload w3.zstdio".to_string(),
        format!("_tmppath {}", topo.join("tmp").display()),
    ];
    let mut args: Vec<&OsStr> = vec![OsStr::new("-bb")];
    for d in &defs {
        args.extend([OsStr::new("--define"), OsStr::new(d)]);
    }
    args.push(arquivo.as_os_str());
    rodar("rpmbuild", &args, &l.raiz, &[("KOMA_PASTA", pasta.as_os_str())])?;
    let pronto: Vec<String> = fs::read_dir(topo.join("RPMS/x86_64"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().display().to_string())
        .filter(|p| p.ends_with(".rpm"))
        .collect();
    println!("RPM: {}", pronto.join(" "));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tira_so_o_prefixo_local() {
        assert_eq!(sem_prefixo_unc(Path::new(r"\\?\C:\a\b")), PathBuf::from(r"C:\a\b"));
        assert_eq!(
            sem_prefixo_unc(Path::new(r"\\?\UNC\srv\x")),
            PathBuf::from(r"\\?\UNC\srv\x")
        );
        assert_eq!(sem_prefixo_unc(Path::new("/tmp/x")), PathBuf::from("/tmp/x"));
    }

    #[test]
    fn copia_pulando_e_acha_restos() {
        let base = std::env::temp_dir().join(format!("koma-empacotar-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("de/sub")).unwrap();
        fs::write(base.join("de/a.txt"), "a").unwrap();
        fs::write(base.join("de/.trunk-lock"), "").unwrap();
        fs::write(base.join("de/sub/x.entrada.css"), "").unwrap();
        fs::write(base.join("de/sub/b.css"), "bb").unwrap();
        copiar_pasta(&base.join("de"), &base.join("para"), &|n| {
            n == ".trunk-lock" || n.ends_with(".entrada.css")
        })
        .unwrap();
        assert!(base.join("para/a.txt").is_file());
        assert!(base.join("para/sub/b.css").is_file());
        assert!(!base.join("para/.trunk-lock").exists());
        assert!(!base.join("para/sub/x.entrada.css").exists());
        assert_eq!(tamanho(&base.join("para")), 3);
        assert!(restos_do_antigo(&base.join("para")).is_ok());
        fs::create_dir_all(base.join("para/node_modules")).unwrap();
        assert!(restos_do_antigo(&base.join("para")).is_err());
        fs::remove_dir_all(&base).unwrap();
    }
}
