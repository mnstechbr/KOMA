# SPDX-License-Identifier: GPL-3.0-or-later
"""Distribuição das amostras geradas e conferência dos rótulos.

Uso: uv run estat.py PASTA [--conferir 50]
Mostra tipos de página, escritas, direções, texto dentro e fora de balão, tamanhos de letra e tipos de balão.
Com --conferir N, abre N amostras e verifica que as máscaras são 0/255, que os tamanhos batem e que
cada linha rotulada tem tinta de texto dentro do polígono.
"""

import argparse
import json
from collections import Counter
from pathlib import Path

import cv2
import numpy as np


def conferir(pasta: Path) -> list[str]:
    erros = []
    meta = json.loads((pasta / "linhas.json").read_text())
    W, H = meta["largura"], meta["altura"]
    img = cv2.imread(str(pasta / "img.png"), cv2.IMREAD_UNCHANGED)
    limpa = cv2.imread(str(pasta / "limpa.png"), cv2.IMREAD_UNCHANGED)
    for nome in ("balao", "texto"):
        m = cv2.imread(str(pasta / f"{nome}.png"), cv2.IMREAD_UNCHANGED)
        if m.shape != (H, W):
            erros.append(f"{nome}.png com tamanho {m.shape}")
        if not set(np.unique(m)) <= {0, 255}:
            erros.append(f"{nome}.png não é 0/255")
    if img.shape[:2] != (H, W) or limpa.shape != img.shape:
        erros.append("img/limpa com tamanho diferente")
    texto = cv2.imread(str(pasta / "texto.png"), cv2.IMREAD_GRAYSCALE)
    for ln in meta["linhas"]:
        q = np.array(ln["poligono"], np.float32)
        if q.shape != (4, 2):
            erros.append("polígono sem 4 pontos")
            continue
        m = np.zeros((H, W), np.uint8)
        cv2.fillPoly(m, [np.round(q).astype(np.int32)], 1)
        if m.sum() and (texto[m > 0] > 0).mean() < 0.05:
            erros.append(f"linha sem tinta de texto: {ln['texto'][:12]!r}")
    # fora da máscara de texto, img e limpa devem ser quase iguais (o JPEG mexe um pouco)
    fora = texto == 0
    if fora.any():
        d = np.abs(img.astype(np.int16) - limpa.astype(np.int16))
        d = d.max(-1) if d.ndim == 3 else d
        if np.percentile(d[fora], 99) > 40:
            erros.append("img e limpa diferem fora do texto")
    return erros


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("pasta")
    ap.add_argument("--conferir", type=int, default=0)
    a = ap.parse_args()
    pastas = sorted(p for p in Path(a.pasta).iterdir() if (p / "baloes.json").exists())
    tipos, escritas, direcoes, onde, baloes, cor = Counter(), Counter(), Counter(), Counter(), Counter(), Counter()
    tam_rel = {k: [] for k in ("balao", "legenda", "livre", "sfx", "nota", "furigana")}
    nlinhas, nbaloes = [], []
    for p in pastas:
        m = json.loads((p / "linhas.json").read_text())
        b = json.loads((p / "baloes.json").read_text())["baloes"]
        tipos[m["tipo"] + ("/tira" if m["layout"] == "tira" else "")] += 1
        cor["colorida" if m["colorida"] else "p&b"] += 1
        nlinhas.append(len(m["linhas"]))
        nbaloes.append(len(b))
        for ln in m["linhas"]:
            escritas[f"{ln['escrita']}-{ln['direcao']}"] += 1
            onde[ln["onde"]] += 1
            tam_rel[ln["onde"]].append(ln["tamanho"] / m["largura"])
            direcoes[ln["direcao"]] += 1
        for x in b:
            baloes[x["tipo"]] += 1
            baloes["(cortado pelo quadro)"] += x["cortado"]
            baloes["(semitransparente)"] += x["transparente"]
            baloes["(fundo escuro)"] += x["escuro"]

    def mostra(titulo, c):
        tot = sum(v for k, v in c.items() if not k.startswith("("))
        print(f"\n{titulo}")
        for k, v in c.most_common():
            print(f"  {k:24s} {v:7d}" + ("" if k.startswith("(") else f"  {100 * v / tot:5.1f}%"))

    print(f"{len(pastas)} páginas, {sum(nlinhas)} linhas de texto, {sum(nbaloes)} balões")
    print(f"por página: {np.mean(nlinhas):.1f} linhas (mediana {np.median(nlinhas):.0f}), {np.mean(nbaloes):.1f} balões")
    mostra("tipo de página", tipos)
    mostra("cor", cor)
    mostra("escrita-direção (linhas)", escritas)
    mostra("onde está o texto (linhas)", onde)
    mostra("tipo de balão", baloes)
    print("\naltura da letra / largura da página (p10, mediana, p90)")
    for k, v in tam_rel.items():
        if v:
            print(f"  {k:10s} {np.percentile(v, 10):.3f} {np.median(v):.3f} {np.percentile(v, 90):.3f}  ({len(v)} linhas)")
    if a.conferir:
        rng = np.random.default_rng(0)
        amostra = [pastas[i] for i in rng.choice(len(pastas), min(a.conferir, len(pastas)), replace=False)]
        ruins = {p.name: e for p in amostra if (e := conferir(p))}
        print(f"\nconferidas {len(amostra)} amostras: {len(ruins)} com problema")
        for nome, e in list(ruins.items())[:10]:
            print(" ", nome, "; ".join(e[:3]))
        if ruins:
            raise SystemExit(1)


if __name__ == "__main__":
    main()
