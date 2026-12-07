# SPDX-License-Identifier: GPL-3.0-or-later
"""Fontes instaladas que podemos usar: só SIL OFL ou Apache, conferido na tabela de nomes de cada arquivo."""

import json
import re
import subprocess
from pathlib import Path

from fontTools.ttLib import TTCollection, TTFont

FONTES_KOMA = Path(__file__).resolve().parents[2] / "crates/koma/assets/fontes"
# OFL fonts downloaded from github.com/google/fonts (ofl/<name>), each with its OFL.txt.
FONTES_EXTRA = Path.home() / ".cache/koma-rust/treino/fontes-extra"

# Amostras de cobertura: a face só entra num sistema de escrita se tiver todos estes caracteres.
COBERTURA = {
    "latin": "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!?.,'-…ãçéõñ",
    "ja": "あいうえおかきくけこアイウエオカキクケコ日本語漢字。、「」ー…！？",
    "zh_s": "这是中文简体们说话为什么。，！？…",
    "zh_t": "這是中文繁體們說話為什麼。，！？…",
    "ko": "가나다라마바사아자차카타파하한국어입니다습니까。！？…",
}
# Fontes com nome assim não servem para letreiro de balão.
FORA = re.compile(r"Mono|Math|Symbol|Emoji|Code|Sign|Music|Kufi|Armenian|Ethiopic|Georgian|Hebrew|Thai")


def licenca(t: TTFont) -> str | None:
    n = t["name"]
    texto = f"{n.getDebugName(13) or ''} {n.getDebugName(14) or ''}"
    if re.search(r"Open Font License|OFL|openfontlicense", texto):
        return "OFL-1.1"
    if re.search(r"Apache", texto, re.I):
        return "Apache-2.0"
    return None


def _faces(caminho: str):
    if caminho.lower().endswith((".ttc", ".otc")):
        return list(enumerate(TTCollection(caminho, lazy=True).fonts))
    return [(0, TTFont(caminho, lazy=True))]


def descobrir() -> list[dict]:
    saida = subprocess.run(["fc-list", "--format", "%{file}\n"], capture_output=True, text=True, check=True).stdout
    caminhos = sorted(set(saida.split()) | {str(p) for p in FONTES_KOMA.glob("*.[ot]tf")} | {str(p) for p in FONTES_EXTRA.glob("*/*.[ot]tf")})
    faces = []
    for caminho in caminhos:
        try:
            lista = _faces(caminho)
        except Exception:
            continue
        for indice, t in lista:
            lic = licenca(t)
            if not lic:
                continue
            nome = t["name"].getDebugName(4) or Path(caminho).stem
            if FORA.search(nome):
                continue
            cmap = t.getBestCmap() or {}
            escritas = [e for e, amostra in COBERTURA.items() if all(ord(c) in cmap for c in amostra)]
            if not escritas:
                continue
            eixos = {a.axisTag: (a.minValue, a.maxValue) for a in t["fvar"].axes} if "fvar" in t else {}
            os2 = t["OS/2"] if "OS/2" in t else None
            faces.append({
                "arquivo": caminho,
                "indice": indice,
                "nome": nome,
                "licenca": lic,
                "escritas": escritas,
                "peso": os2.usWeightClass if os2 else 400,
                "largura": os2.usWidthClass if os2 else 5,
                "italico": bool(os2 and os2.fsSelection & 1),
                "serifa": "Serif" in nome or "Caladea" in nome or "Liberation Serif" in nome,
                "wght": eixos.get("wght"),
            })
    return faces


def escrever_lista(faces: list[dict], pasta: Path) -> None:
    (pasta / "fontes.json").write_text(json.dumps(faces, ensure_ascii=False, indent=1))
    linhas = [
        "# Fontes usadas nas páginas sintéticas",
        "",
        "Fontes instaladas nesta máquina, as do próprio KOMA e as baixadas de github.com/google/fonts (pasta ofl/)",
        "para `~/.cache/koma-rust/treino/fontes-extra/<nome>/` (com o OFL.txt de cada uma). Só entram as de licença",
        "SIL OFL 1.1 ou Apache 2.0 conferida na tabela de nomes (campos 13 e 14) de cada arquivo.",
        "",
        "| Face | Licença | Escritas | Arquivo |",
        "|---|---|---|---|",
    ]
    for f in sorted(faces, key=lambda f: f["nome"]):
        arq = f["arquivo"] + (f" #{f['indice']}" if f["arquivo"].endswith(".ttc") else "")
        eixo = " (peso variável)" if f["wght"] else ""
        linhas.append(f"| {f['nome']}{eixo} | {f['licenca']} | {', '.join(f['escritas'])} | `{arq}` |")
    (pasta / "FONTES.md").write_text("\n".join(linhas) + "\n")


if __name__ == "__main__":
    fs = descobrir()
    from collections import Counter

    print(len(fs), "faces;", Counter(e for f in fs for e in f["escritas"]))
    for f in fs:
        if "latin" not in f["escritas"] or len(f["escritas"]) > 1:
            print(f["nome"], f["escritas"], f["wght"])
