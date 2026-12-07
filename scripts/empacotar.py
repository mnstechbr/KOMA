#!/usr/bin/env python3
"""Monta o KOMA instalável (D-026): no Linux uma pasta pronta e o RPM; com `--windows`, o instalador.

    python3 scripts/empacotar.py [--sem-compilar] [--sem-rpm] [--windows]

A pasta `<saida>/koma-<versão>` leva o programa (com os modelos dentro), as telas (`crates/telas/dist`),
os dicionários da leitura (`models/`), o ícone, a licença e o `instalar.sh`, que instala por usuário
(`~/.local/share/koma/app/current`), mantendo a biblioteca e as configurações. O RPM põe a mesma
pasta em `/opt/koma`. O script confere no fim que nada de Node vai junto.

O instalador do Windows (`scripts/koma.nsi`, alvo `x86_64-pc-windows-gnu`) instala por usuário em
`%LOCALAPPDATA%\\Programs\\KOMA`, por cima da versão anterior do KOMA. Nunca foi rodado num Windows.

Variáveis: `CARGO_TARGET_DIR` (onde o cargo compila), `KOMA_SAIDA` (padrão `~/.cache/koma-rust/pacote`),
`KOMA_RUNTIMES_WIN` (o NSIS do Windows; padrão a pasta `artifacts/runtimes/win32-x64` deste
repositório, fora do git).
"""

import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path

RAIZ = Path(__file__).resolve().parent.parent
CASA = Path.home()
SAIDA = Path(os.environ.get("KOMA_SAIDA", CASA / ".cache/koma-rust/pacote"))
ALVO = Path(os.environ.get("CARGO_TARGET_DIR", RAIZ / "target"))
# Acima do 1.0.6 da versão anterior do KOMA, para o RPM poder substituí-lo.
VERSAO, LANCAMENTO = "2.1.0", "1"

# Os modelos vão dentro do programa; do lado de fora só os dicionários da leitura.
DICIONARIOS = ["paddleocr_v5_dict.txt", "paddleocr_v5_latin_dict.txt", "paddleocr_v5_korean_dict.txt"]
WIN = "x86_64-pc-windows-gnu"
RUNTIMES_WIN = Path(os.environ.get("KOMA_RUNTIMES_WIN", RAIZ / "artifacts/runtimes/win32-x64"))
PROIBIDOS = {"node", "node_modules", ".next", "electron", "server.js", "package.json"}

INSTALAR = r"""#!/usr/bin/env bash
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
"""

DESKTOP = """[Desktop Entry]
Version=1.0
Type=Application
Name=KOMA
Comment=Biblioteca pessoal e tradução de mangás
Exec=/opt/koma/koma
Icon=/opt/koma/koma.png
Terminal=false
Categories=Graphics;Viewer;
StartupWMClass=koma
"""


def rodar(*cmd, **kw):
    print("+", " ".join(map(str, cmd)), flush=True)
    subprocess.run(list(map(str, cmd)), check=True, **kw)


def compilar(windows=False):
    rodar("nice", "-n", "10", "trunk", "build", "--release", cwd=RAIZ / "crates/telas",
          env={**os.environ, "CARGO_TARGET_DIR": str(ALVO)})
    alvo = ["--target", WIN] if windows else []
    rodar("nice", "-n", "10", "cargo", "build", "-q", "--release", "-p", "koma-app", "--features", "instalado",
          *alvo, "-j", os.environ.get("CARGO_BUILD_JOBS", "3"), cwd=RAIZ, env={**os.environ, "CARGO_TARGET_DIR": str(ALVO)})


def copiar_comum(pasta: Path):
    """Telas, dicionários, licença e avisos: iguais nos dois sistemas."""
    shutil.copytree(RAIZ / "crates/telas/dist", pasta / "telas",
                    ignore=shutil.ignore_patterns(".trunk-lock", "*.entrada.css"))
    (pasta / "models").mkdir()
    for d in DICIONARIOS:
        shutil.copy2(RAIZ / "models" / d, pasta / "models" / d)
    for f in ("LICENSE", "THIRD-PARTY-NOTICES"):
        shutil.copy2(RAIZ / f, pasta / f)


def montar() -> Path:
    pasta = SAIDA / f"koma-{VERSAO}-{LANCAMENTO}"
    if pasta.exists():
        shutil.rmtree(pasta)
    pasta.mkdir(parents=True)
    shutil.copy2(ALVO / "release/koma", pasta / "koma")
    rodar("strip", pasta / "koma")
    copiar_comum(pasta)
    shutil.copy2(RAIZ / "app/icons/icon.png", pasta / "koma.png")
    (pasta / "instalar.sh").write_text(INSTALAR)
    (pasta / "instalar.sh").chmod(0o755)
    return pasta


def conferir(pasta: Path):
    achados = [p for p in pasta.rglob("*") if p.name in PROIBIDOS or "electron" in p.name.lower()]
    if achados:
        sys.exit(f"O pacote leva restos do KOMA antigo: {achados[:5]}")
    for f in ["koma", "koma.png", "LICENSE", "THIRD-PARTY-NOTICES", "telas/index.html",
              "telas/koma-telas.js", "telas/koma-telas_bg.wasm", "telas/pdf/pdf.min.mjs", *(f"models/{d}" for d in DICIONARIOS)]:
        if not (pasta / f).is_file():
            sys.exit(f"Falta no pacote: {f}")


def montar_windows() -> Path:
    pasta = SAIDA / f"koma-{VERSAO}-{LANCAMENTO}-windows"
    if pasta.exists():
        shutil.rmtree(pasta)
    pasta.mkdir(parents=True)
    pronto = ALVO / WIN / "release"
    shutil.copy2(pronto / "koma.exe", pasta / "koma.exe")
    rodar("x86_64-w64-mingw32-strip", pasta / "koma.exe")
    shutil.copy2(pronto / "WebView2Loader.dll", pasta / "WebView2Loader.dll")
    copiar_comum(pasta)
    shutil.copy2(RAIZ / "app/icons/icon.ico", pasta / "koma.ico")
    return pasta


def conferir_windows(pasta: Path):
    achados = [p for p in pasta.rglob("*") if p.name in PROIBIDOS or "electron" in p.name.lower()]
    if achados:
        sys.exit(f"O pacote leva restos do KOMA antigo: {achados[:5]}")
    for p in pasta.rglob("*"):
        # O Windows recusa estes caracteres; o NSIS só falharia na hora de instalar.
        if any(c in p.name for c in '<>:"|?*\\') or p.is_symlink():
            sys.exit(f"Nome ou link que o Windows não aceita: {p}")
    for f in ["koma.exe", "WebView2Loader.dll", "koma.ico", "LICENSE", "THIRD-PARTY-NOTICES",
              "telas/index.html", "telas/koma-telas_bg.wasm", *(f"models/{d}" for d in DICIONARIOS)]:
        if not (pasta / f).is_file():
            sys.exit(f"Falta no pacote: {f}")


def instalador(pasta: Path) -> Path:
    nsis = RUNTIMES_WIN / "nsis-3.0.5.0"
    makensis = nsis / "linux/makensis"
    makensis.chmod(0o755)
    saida = SAIDA / f"KOMA-Setup-{VERSAO}.exe"
    # O desinstalador apaga só o que o pacote pôs na pasta, nunca a pasta inteira.
    remover = SAIDA / "remover.nsh"
    linhas = [f'  RMDir /r "$INSTDIR\\{c.name}"' if c.is_dir() else f'  Delete "$INSTDIR\\{c.name}"'
              for c in sorted(pasta.iterdir())]
    remover.write_text("\n".join(linhas) + "\n")
    rodar(makensis, "-V2", f"-DVERSION={VERSAO}", f"-DBUNDLE={pasta}", f"-DOUTFILE={saida}",
          f"-DREMOVER={remover}", RAIZ / "scripts/koma.nsi", env={**os.environ, "NSISDIR": str(nsis)})
    return saida


def rpm(pasta: Path):
    topo = SAIDA / "rpm"
    for d in ("BUILD", "BUILDROOT", "RPMS", "SOURCES", "SPECS", "SRPMS", "tmp"):
        (topo / d).mkdir(parents=True, exist_ok=True)
    spec = f"""Name: koma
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
"""
    arquivo = topo / "SPECS/koma.spec"
    arquivo.write_text(spec)
    rodar("rpmbuild", "-bb", "--define", f"_topdir {topo}", "--define", "_binary_payload w3.zstdio",
          "--define", f"_tmppath {topo / 'tmp'}", arquivo, env={**os.environ, "KOMA_PASTA": str(pasta)})


def main():
    a = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    a.add_argument("--sem-compilar", action="store_true", help="usa o crates/telas/dist e o binário que já existem")
    a.add_argument("--sem-rpm", action="store_true", help="só monta a pasta")
    a.add_argument("--windows", action="store_true", help="monta o instalador do Windows")
    args = a.parse_args()
    if not args.sem_compilar:
        compilar(args.windows)
    if args.windows:
        pasta = montar_windows()
        conferir_windows(pasta)
        print("Instalador:", instalador(pasta))
        return
    pasta = montar()
    conferir(pasta)
    print(f"Pasta: {pasta} ({sum(f.stat().st_size for f in pasta.rglob('*') if f.is_file()) >> 20} MB)")
    if not args.sem_rpm:
        rpm(pasta)
        print("RPM:", *sorted((SAIDA / "rpm/RPMS/x86_64").glob("koma-*.rpm")))


if __name__ == "__main__":
    main()
