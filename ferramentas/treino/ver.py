# SPDX-License-Identifier: GPL-3.0-or-later
"""Folha de contato com sobreposição: balão em azul, texto em vermelho, caixas das linhas em verde.

Uso: uv run ver.py PASTA [--tipo manga|manhwa|manhua] [--n 12] [--saida folha.png] [--limpa]
Cada página aparece duas vezes lado a lado: a imagem original e a mesma com os rótulos por cima.
"""

import argparse
import json
from pathlib import Path

import cv2
import numpy as np


def sobrepor(pasta: Path) -> tuple[np.ndarray, np.ndarray]:
    img = cv2.imread(str(pasta / "img.png"), cv2.IMREAD_COLOR)
    bal = cv2.imread(str(pasta / "balao.png"), cv2.IMREAD_GRAYSCALE) > 127
    txt = cv2.imread(str(pasta / "texto.png"), cv2.IMREAD_GRAYSCALE) > 127
    out = img.astype(np.float32)
    out[bal] = out[bal] * 0.6 + np.array([255, 120, 0]) * 0.4  # BGR: azul
    out[txt] = out[txt] * 0.35 + np.array([0, 0, 255]) * 0.65
    out = out.astype(np.uint8)
    meta = json.loads((pasta / "linhas.json").read_text())
    esp = max(1, img.shape[1] // 500)
    for ln in meta["linhas"]:
        cor = (0, 200, 0) if ln["onde"] != "furigana" else (200, 0, 200)
        cv2.polylines(out, [np.round(np.array(ln["poligono"])).astype(np.int32)], True, cor, esp)
    for b in json.loads((pasta / "baloes.json").read_text())["baloes"]:
        x0, y0, x1, y1 = b["caixa"]
        cv2.rectangle(out, (x0, y0), (x1, y1), (255, 0, 255), esp)
    return img, out


def folha(pastas: list[Path], alt: int = 900, por_linha: int = 4) -> np.ndarray:
    blocos = []
    for p in pastas:
        img, sob = sobrepor(p)
        f = alt / img.shape[0]
        par = np.hstack([img, np.full((img.shape[0], 8, 3), 255, np.uint8), sob])
        par = cv2.resize(par, (int(par.shape[1] * f), alt), interpolation=cv2.INTER_AREA)
        cv2.putText(par, p.name, (6, 22), cv2.FONT_HERSHEY_SIMPLEX, 0.7, (0, 0, 255), 2)
        blocos.append(par)
    linhas = []
    for i in range(0, len(blocos), por_linha):
        grupo = blocos[i : i + por_linha]
        linha = np.hstack([np.pad(b, ((0, 0), (0, 16), (0, 0)), constant_values=40) for b in grupo])
        linhas.append(linha)
    larg = max(l.shape[1] for l in linhas)
    linhas = [np.pad(l, ((0, 16), (0, larg - l.shape[1]), (0, 0)), constant_values=40) for l in linhas]
    return np.vstack(linhas)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("pasta")
    ap.add_argument("--tipo")
    ap.add_argument("--n", type=int, default=12)
    ap.add_argument("--alt", type=int, default=900)
    ap.add_argument("--por-linha", type=int, default=4)
    ap.add_argument("--saida")
    a = ap.parse_args()
    raiz = Path(a.pasta)
    escolhidas = []
    for p in sorted(raiz.iterdir()):
        if not (p / "baloes.json").exists():
            continue
        if a.tipo and json.loads((p / "linhas.json").read_text())["tipo"] != a.tipo:
            continue
        escolhidas.append(p)
        if len(escolhidas) >= a.n:
            break
    if not escolhidas:
        raise SystemExit("nenhuma amostra encontrada")
    saida = a.saida or str(raiz / f"folha-{a.tipo or 'todas'}.png")
    cv2.imwrite(saida, folha(escolhidas, a.alt, a.por_linha))
    print(saida, len(escolhidas), "páginas")


if __name__ == "__main__":
    main()
