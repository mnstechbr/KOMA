# SPDX-License-Identifier: GPL-3.0-or-later
"""Gera páginas sintéticas de mangá, manhwa e manhua com rótulos exatos.

Cada amostra é uma pasta com:
  img.png     página com texto
  limpa.png   a mesma página sem texto (alvo do apagador)
  balao.png   máscara dos balões (0/255)
  texto.png   máscara do texto: pixels das letras e do contorno + halo de 1-2 px (0/255)
  linhas.json uma entrada por linha de texto: polígono de 4 pontos, texto, direção, escrita, onde está
  baloes.json caixa e tipo de cada balão

Uso: uv run gerar.py --saida PASTA --n 1000 [--semente 1] [--processos 6] [--mistura manga=0.45,manhwa=0.35,manhua=0.2]
"""

import argparse
import json
import os
import sys
import time
from functools import lru_cache
from multiprocessing import Pool
from pathlib import Path

import cv2
import numpy as np
from fontTools.ttLib import TTCollection, TTFont
from PIL import Image, ImageDraw, ImageFont

import arte
import baloes as B
import fontes
from textos import Textos

GIRA = set("ー—―～~…‥「」『』（）()〈〉《》【】[]-－=＝:：")
PONTO_CANTO = set("、。，．,.")

# ---------------------------------------------------------------- fontes


class Fontes:
    def __init__(self, lista):
        self.lista = lista
        self.por = {e: [f for f in lista if e in f["escritas"]] for e in fontes.COBERTURA}
        self._cmaps = {}
        self._objs = {}
        self._glifos = {}

    def cmap(self, face):
        k = (face["arquivo"], face["indice"])
        if k not in self._cmaps:
            p = face["arquivo"]
            t = TTCollection(p, lazy=True).fonts[face["indice"]] if p.endswith(".ttc") else TTFont(p, lazy=True)
            self._cmaps[k] = set((t.getBestCmap() or {}).keys())
        return self._cmaps[k]

    def escolhe(self, rng, escrita, papel):
        """papel: 'fala', 'sfx', 'nota'. Devolve (face, peso)."""
        if escrita == "latin":
            cands = [f for f in self.por["latin"] if "CJK" not in f["nome"]]
            if papel == "sfx":
                cands = [f for f in cands if f["peso"] >= 700 or f["wght"]] or cands
            elif rng.random() < 0.8:
                cands = [f for f in cands if not f["serifa"]] or cands
            familias = sorted({Path(f["arquivo"]).name.split("-")[0].split("[")[0] for f in cands})
            fam = familias[rng.integers(len(familias))]
            cands = [f for f in cands if Path(f["arquivo"]).name.startswith(fam)]
        else:
            alvo = {"ja": "JP", "zh_s": "SC", "zh_t": rng.choice(["TC", "HK"]), "ko": "KR"}[escrita]
            cands = [f for f in self.por[escrita] if f["nome"].endswith(alvo) or f" {alvo}" in f["nome"]] or self.por[escrita]
            if papel == "sfx" or rng.random() < 0.55:
                cands = [f for f in cands if "Sans" in f["nome"]] or cands
        face = cands[rng.integers(len(cands))]
        peso = None
        if face["wght"]:
            lo, hi = face["wght"]
            alvo_p = {"sfx": rng.uniform(700, 900), "nota": rng.uniform(300, 600)}.get(papel, rng.choice([400, 500, 600, 700, 800]))
            peso = int(np.clip(round(alvo_p / 100) * 100, lo, hi))
        return face, peso

    def obj(self, face, tam, peso):
        k = (face["arquivo"], face["indice"], tam, peso)
        f = self._objs.get(k)
        if f is None:
            f = ImageFont.truetype(face["arquivo"], tam, index=face["indice"], layout_engine=ImageFont.Layout.BASIC)
            if peso:
                try:
                    f.set_variation_by_axes([peso])
                except Exception:
                    pass
            if len(self._objs) > 400:
                self._objs.clear()
            self._objs[k] = f
        return f, k

    def glifo(self, fobj, chave, ch):
        """(alfa float32, x0, y0, avanço) com x0,y0 relativos ao ponto da linha de base."""
        k = (chave, ch)
        g = self._glifos.get(k)
        if g is None:
            x0, y0, x1, y1 = fobj.getbbox(ch, anchor="ls")
            w, h = max(1, x1 - x0), max(1, y1 - y0)
            im = Image.new("L", (w + 4, h + 4), 0)
            ImageDraw.Draw(im).text((2 - x0, 2 - y0), ch, font=fobj, fill=255, anchor="ls")
            g = (np.asarray(im, np.float32) / 255, x0 - 2, y0 - 2, fobj.getlength(ch))
            if len(self._glifos) > 20000:
                self._glifos.clear()
            self._glifos[k] = g
        return g


# ---------------------------------------------------------------- bloco de texto


def _gira_glifo(a, ang, esc):
    if abs(ang) < 0.01 and abs(esc - 1) < 0.01:
        return a, 0.0, 0.0
    h, w = a.shape
    M = cv2.getRotationMatrix2D((w / 2, h / 2), ang, esc)
    cos, sin = abs(M[0, 0]), abs(M[0, 1])
    nw, nh = int(h * sin + w * cos) + 2, int(h * cos + w * sin) + 2
    M[0, 2] += nw / 2 - w / 2
    M[1, 2] += nh / 2 - h / 2
    return cv2.warpAffine(a, M, (nw, nh), flags=cv2.INTER_LINEAR), (w - nw) / 2, (h - nh) / 2


def _cola(canvas, a, x, y, caixa):
    x, y = int(round(x)), int(round(y))
    h, w = a.shape
    H, W = canvas.shape
    x0, y0, x1, y1 = max(x, 0), max(y, 0), min(x + w, W), min(y + h, H)
    if x1 <= x0 or y1 <= y0:
        return
    sub = a[y0 - y : y1 - y, x0 - x : x1 - x]
    np.maximum(canvas[y0:y1, x0:x1], sub, out=canvas[y0:y1, x0:x1])
    ys, xs = np.nonzero(sub > 0.25)
    if len(xs):
        caixa[0] = min(caixa[0], x0 + xs.min())
        caixa[1] = min(caixa[1], y0 + ys.min())
        caixa[2] = max(caixa[2], x0 + xs.max() + 1)
        caixa[3] = max(caixa[3], y0 + ys.max() + 1)


def bloco(F, rng, linhas, face, peso, tam, direcao, alinhar="centro", jit=0.0, entre=None, escalas=None, furigana=None):
    """Desenha um bloco de linhas num canvas local. Devolve (alfa, [ {quad, texto, tam, furigana} ])."""
    escalas = escalas or [1.0] * len(linhas)
    margem = int(tam * 1.2) + 4
    obj_tam = {}

    def f_de(s):
        t = max(6, int(round(tam * s)))
        if t not in obj_tam:
            obj_tam[t] = F.obj(face, t, peso)
        return obj_tam[t], t

    saida = []
    if direcao == "h":
        entre = entre or rng.uniform(1.05, 1.35)
        track = rng.uniform(-0.02, 0.08)
        larguras = []
        for s, ln in zip(escalas, linhas):
            (fo, ch_k), _ = f_de(s)
            larguras.append(sum(fo.getlength(c) for c in ln) * (1 + track))
        alturas = [tam * s * entre for s in escalas]
        W = int(max(larguras) + 2 * margem)
        H = int(sum(alturas) + 2 * margem)
        canvas = np.zeros((H, W), np.float32)
        y = margem
        for s, ln, lw, lh in zip(escalas, linhas, larguras, alturas):
            (fo, chave), t = f_de(s)
            x = margem + {"centro": (W - 2 * margem - lw) / 2, "esq": 0, "dir": W - 2 * margem - lw}[alinhar]
            base = y + t * 0.9
            caixa = [1e9, 1e9, -1, -1]
            for c in ln:
                a, gx, gy, adv = F.glifo(fo, chave, c)
                if c != " ":
                    ang = rng.normal(0, 4 * jit) if jit else 0
                    esc = 1 + rng.normal(0, 0.06 * jit) if jit else 1
                    a2, ox, oy = _gira_glifo(a, ang, esc)
                    dy = rng.normal(0, 0.05 * t * jit) if jit else 0
                    _cola(canvas, a2, x + gx + ox, base + gy + oy + dy, caixa)
                x += adv * (1 + track)
            y += lh
            if caixa[2] > 0:
                q = np.array([[caixa[0], caixa[1]], [caixa[2], caixa[1]], [caixa[2], caixa[3]], [caixa[0], caixa[3]]], np.float32)
                saida.append({"quad": q, "texto": ln, "tam": t})
        return canvas, saida

    # vertical: colunas de cima para baixo, da direita para a esquerda
    entre = entre or rng.uniform(1.15, 1.5)
    cel = rng.uniform(1.0, 1.12)
    colw = [tam * s * entre for s in escalas]
    alt = max(len(ln) * tam * s * cel for ln, s in zip(linhas, escalas))
    extra_furi = tam * 0.6 if furigana else 0
    W = int(sum(colw) + 2 * margem + extra_furi)
    H = int(alt + 2 * margem)
    canvas = np.zeros((H, W), np.float32)
    xr = W - margem - extra_furi
    for k, (s, ln, cw) in enumerate(zip(escalas, linhas, colw)):
        (fo, chave), t = f_de(s)
        cx = xr - cw / 2
        y = margem
        caixa = [1e9, 1e9, -1, -1]
        i = 0
        while i < len(ln):
            c = ln[i]
            par = ln[i : i + 2]
            if par in ("！！", "！？", "？！", "!!", "!?"):  # dois sinais lado a lado numa célula
                (fo2, ch2), t2 = f_de(s * 0.62)
                for j, cc in enumerate(par):
                    a, gx, gy, adv = F.glifo(fo2, ch2, cc)
                    _cola(canvas, a, cx + (j - 1) * t2 * 0.55 + (t2 * 0.55 - adv) / 2 + gx, y + t * 0.5 + t2 * 0.4 + gy, caixa)
                y += t * cel
                i += 2
                continue
            a, gx, gy, adv = F.glifo(fo, chave, c)
            if c in GIRA:
                a = np.ascontiguousarray(np.rot90(a, -1))
                h_, w_ = a.shape
                px, py = cx - w_ / 2, y + t * cel / 2 - h_ / 2
            elif c in PONTO_CANTO:
                h_, w_ = a.shape
                px, py = cx + t * 0.15, y + t * 0.05
            else:
                px, py = cx - adv / 2 + gx, y + t * 0.5 + t * 0.38 + gy
            if jit:
                a, ox, oy = _gira_glifo(a, rng.normal(0, 4 * jit), 1 + rng.normal(0, 0.06 * jit))
                px, py = px + ox + rng.normal(0, 0.05 * t * jit), py + oy
            _cola(canvas, a, px, py, caixa)
            y += t * cel
            i += 1
        if caixa[2] > 0:
            q = np.array([[caixa[0], caixa[1]], [caixa[2], caixa[1]], [caixa[2], caixa[3]], [caixa[0], caixa[3]]], np.float32)
            saida.append({"quad": q, "texto": ln, "tam": t})
        if furigana and k in furigana and len(ln) > 3:
            texto_f = furigana[k]
            (fo3, ch3), t3 = f_de(s * 0.48)
            fx = xr + t3 * 0.75
            fy = margem + t * cel * int(rng.integers(0, max(1, len(ln) - 3)))
            cx3 = [1e9, 1e9, -1, -1]
            for c in texto_f:
                a, gx, gy, adv = F.glifo(fo3, ch3, c)
                _cola(canvas, a, fx - adv / 2 + gx, fy + t3 * 0.88 + gy, cx3)
                fy += t3 * 1.02
            if cx3[2] > 0:
                q = np.array([[cx3[0], cx3[1]], [cx3[2], cx3[1]], [cx3[2], cx3[3]], [cx3[0], cx3[3]]], np.float32)
                saida.append({"quad": q, "texto": texto_f, "tam": t3, "furigana": True})
        xr -= cw
    return canvas, saida


def recorta_bloco(alfa, linhas, folga):
    """Corta o canvas na tinta + folga e acerta os quads."""
    ys, xs = np.nonzero(alfa > 0.02)
    if not len(xs):
        return alfa, linhas
    x0, y0 = max(0, xs.min() - folga), max(0, ys.min() - folga)
    x1, y1 = min(alfa.shape[1], xs.max() + folga + 1), min(alfa.shape[0], ys.max() + folga + 1)
    for ln in linhas:
        ln["quad"] = ln["quad"] - np.array([x0, y0], np.float32)
    return alfa[y0:y1, x0:x1], linhas


# ---------------------------------------------------------------- transformações


def homografia(w, h, cx, cy, ang=0.0, cisalha=0.0, sx=1.0, sy=1.0, persp=None):
    def T(x, y):
        return np.array([[1, 0, x], [0, 1, y], [0, 0, 1]], np.float64)

    a = np.deg2rad(ang)
    R = np.array([[np.cos(a), -np.sin(a), 0], [np.sin(a), np.cos(a), 0], [0, 0, 1]])
    Sh = np.array([[1, cisalha, 0], [0, 1, 0], [0, 0, 1]], np.float64)
    S = np.diag([sx, sy, 1.0])
    M = T(cx, cy) @ R @ Sh @ S @ T(-w / 2, -h / 2)
    if persp is not None:
        src = np.float32([[0, 0], [w, 0], [w, h], [0, h]])
        dst = aplica(M, src) + persp.astype(np.float32)
        M = cv2.getPerspectiveTransform(src, dst.astype(np.float32)).astype(np.float64)
    return M


def aplica(M, pts):
    p = np.concatenate([np.asarray(pts, np.float64), np.ones((len(pts), 1))], 1) @ M.T
    return (p[:, :2] / p[:, 2:3]).astype(np.float32)


# ---------------------------------------------------------------- página


class Pagina:
    def __init__(self, rng, tipo, W, H, colorida, escrita):
        self.rng, self.tipo, self.W, self.H, self.colorida, self.escrita = rng, tipo, W, H, colorida, escrita
        papel = np.array([1.0, 1.0, 1.0]) if colorida else np.array([1.0, 1.0, 1.0]) * rng.uniform(0.93, 1.0)
        self.img = np.ones((H, W, 3), np.float32) * papel
        self.balao = np.zeros((H, W), np.uint8)
        self.texto_a = np.zeros((H, W), np.float32)
        self.camada_texto = []  # (x0, y0, alfa_cor RGB pré-multiplicado, alfa) compostos no fim
        self.ocup_txt = np.zeros((H // 4 + 1, W // 4 + 1), np.uint8)
        self.ocup_bal = np.zeros_like(self.ocup_txt)
        self.paineis = []  # (quad, borda)
        self.baloes = []
        self.linhas = []

    # ocupação em 1/4 da resolução
    def _poly_peq(self, pts):
        m = np.zeros_like(self.ocup_txt)
        cv2.fillPoly(m, [np.round(np.asarray(pts) / 4).astype(np.int32)], 1)
        return m

    def livre(self, pts, contra_bal=True, tol=0.0):
        m = self._poly_peq(pts)
        area = m.sum()
        if area == 0:
            return False
        if (m & self.ocup_txt).sum() > 0:
            return False
        return not contra_bal or (m & self.ocup_bal).sum() <= tol * area

    def marca(self, pts, bal=False):
        m = self._poly_peq(pts)
        if bal:
            self.ocup_bal |= m
        else:
            self.ocup_txt |= m


def layout_manga(rng, W, H):
    if rng.random() < 0.07:
        return [np.float32([[0, 0], [W, 0], [W, H], [0, H]])], False
    mx, my = W * rng.uniform(0.04, 0.08), H * rng.uniform(0.04, 0.07)
    g = W * rng.uniform(0.012, 0.03)
    nlin = int(rng.choice([2, 3, 3, 4, 4, 5]))
    alts = rng.dirichlet(np.ones(nlin) * 3) * (H - 2 * my - g * (nlin - 1))
    quads = []
    y = my
    for i, ah in enumerate(alts):
        ncol = int(rng.choice([1, 2, 2, 3])) if ah > H * 0.12 else 1
        largs = rng.dirichlet(np.ones(ncol) * 2.5) * (W - 2 * mx - g * (ncol - 1))
        x = mx
        incl = rng.normal(0, W * 0.04) if rng.random() < 0.25 else 0.0
        for j, lw in enumerate(largs):
            x0, x1 = x, x + lw
            dl = incl if j > 0 else 0.0
            dr = incl if j < ncol - 1 else 0.0
            q = np.float32([[x0 + dl, y], [x1 + dr, y], [x1 - dr, y + ah], [x0 - dl, y + ah]])
            if i == 0 and rng.random() < 0.15:
                q[:2, 1] = 0  # sangra até a borda de cima
            if j == ncol - 1 and rng.random() < 0.1:
                q[[1, 2], 0] = W
            quads.append(q)
            x = x1 + g
        y += ah + g
    return quads, True


def layout_tira(rng, W, H):
    """Tira vertical de webtoon: quadros empilhados com espaços grandes."""
    quads = []
    y = rng.uniform(0, 300)
    while y < H - 150:
        ah = rng.uniform(280, 950)
        if rng.random() < 0.6:
            x0, x1 = 0, W
        else:
            x0, x1 = rng.uniform(0, W * 0.15), W - rng.uniform(0, W * 0.15)
        q = np.float32([[x0, y], [x1, y], [x1, y + ah], [x0, y + ah]])
        if rng.random() < 0.15:
            d = rng.uniform(-80, 80)
            q[0, 1] += d
            q[1, 1] -= d
        quads.append(q)
        y += ah + rng.uniform(60, 650)
    return quads, True


def desenha_paineis(pg, quads, com_borda):
    rng = pg.rng
    fundo_gap = None
    if pg.tipo != "manga" and rng.random() < 0.2:
        fundo_gap = arte.preenchimento(rng, pg.H, pg.W, True) * rng.uniform(0.2, 1.0)
        pg.img[:] = fundo_gap
    elif pg.tipo == "manga" and rng.random() < 0.06:
        pg.img[:] = 0.05  # calhas pretas
    esp = int(rng.integers(2, 7))
    for q in quads:
        x0, y0 = np.floor(q.min(0)).astype(int)
        x1, y1 = np.ceil(q.max(0)).astype(int)
        x0, y0, x1, y1 = max(x0, 0), max(y0, 0), min(x1, pg.W), min(y1, pg.H)
        if x1 - x0 < 8 or y1 - y0 < 8:
            continue
        art = arte.painel(rng, y1 - y0, x1 - x0, pg.colorida)
        m = np.zeros((y1 - y0, x1 - x0), np.uint8)
        cv2.fillPoly(m, [np.round((q - [x0, y0]) * 4).astype(np.int32)], 255, cv2.LINE_AA, shift=2)
        if pg.tipo != "manga" and rng.random() < 0.25:  # quadro que se dissolve no fundo
            fade = np.linspace(0, 1, y1 - y0)[:, None] ** 0.5
            if rng.random() < 0.5:
                fade = fade[::-1]
            m = (m * np.minimum(1, fade * 2)).astype(np.uint8)
        arte.pinta(pg.img[y0:y1, x0:x1], m.astype(np.float32) / 255, 0)
        pg.img[y0:y1, x0:x1] += art * (m.astype(np.float32) / 255)[..., None]
        borda = com_borda and (pg.tipo == "manga" or rng.random() < 0.6)
        pg.paineis.append((q, borda, esp))
    redesenha_bordas(pg)


def redesenha_bordas(pg, so=None):
    for q, borda, esp in pg.paineis if so is None else [so]:
        if borda:
            m = np.zeros((pg.H, pg.W), np.uint8)
            cv2.polylines(m, [np.round(q * 4).astype(np.int32)], True, 255, esp, cv2.LINE_AA, shift=2)
            arte.pinta(pg.img, m.astype(np.float32) / 255, 0.02 if not pg.colorida else 0.08)


# ---------------------------------------------------------------- texto na página

TAM_FALA = {"latin": (0.017, 0.031), "ja": (0.022, 0.04), "zh_s": (0.022, 0.04), "zh_t": (0.022, 0.04), "ko": (0.022, 0.036)}


def gerar_linhas(T, rng, escrita, direcao, cobre, papel="fala"):
    maiusc = escrita == "latin" and rng.random() < 0.7
    if direcao == "v":
        n = int(rng.choice([1, 2, 2, 3, 3, 4, 5, 6]))
        comps = np.clip(rng.normal(rng.uniform(3, 6.5), 1.3, n), 1, 10).astype(int)
        return [T.linha(rng, escrita, int(c), cobre, final=(i == n - 1)) for i, c in enumerate(comps)], maiusc
    if escrita == "latin":
        n = int(rng.choice([1, 2, 3, 3, 4, 4, 5, 6, 7]))
        base = rng.uniform(7, 17)
    elif escrita == "ko":
        n = int(rng.choice([1, 2, 2, 3, 3, 4, 5]))
        base = rng.uniform(4, 13)
    else:
        n = int(rng.choice([1, 2, 2, 3, 4]))
        base = rng.uniform(4, 12)
    perfil = np.sin(np.pi * (np.arange(n) + 0.5) / n) * 0.5 + 0.6  # linhas do meio mais longas (formato de balão)
    comps = np.maximum(1, (base * perfil * rng.uniform(0.85, 1.15, n)).astype(int))
    linhas = []
    for i, c in enumerate(comps):
        s = T.linha(rng, escrita, int(c), cobre, maiusc=maiusc, final=(i == n - 1))
        if escrita == "latin" and i < n - 1 and rng.random() < 0.08:
            s = s.rstrip(".,!?") + "-"
        linhas.append(s)
    return linhas, maiusc


class Contexto:
    def __init__(self, lista):
        self.F = Fontes(lista)
        uni = {}

        def cobre(e, c):
            if e == "latin":
                return True
            if e not in uni:  # caractere entra se alguma fonte da escrita o tiver
                uni[e] = set().union(*(self.F.cmap(f) for f in self.F.por[e]))
            return ord(c) in uni[e]

        self.T = Textos(cobre)


CTX = None


def _init(lista):
    global CTX
    cv2.setNumThreads(1)
    CTX = Contexto(lista)


def prepara_texto(pg, papel, escrita, direcao, tam, linhas=None):
    """Escolhe fonte e estilo e desenha o bloco. Devolve dict com alfa e linhas locais."""
    rng, F, T = pg.rng, CTX.F, CTX.T
    face, peso = F.escolhe(rng, escrita, papel)
    cm = F.cmap(face)

    def cobre(c):
        return ord(c) in cm

    if linhas is None:
        linhas, _ = gerar_linhas(T, rng, escrita, direcao, cobre, papel)
    linhas = ["".join(c for c in ln if c == " " or ord(c) in cm) for ln in linhas]
    linhas = [ln for ln in linhas if ln.strip()]
    if not linhas:
        return None
    escalas = None
    if papel == "fala" and len(linhas) > 1 and rng.random() < 0.12:
        escalas = list(rng.choice([1.0, 1.0, 1.0, 1.35, 0.75], len(linhas)))
    jit = {"sfx": rng.uniform(0.5, 2.5), "fala": rng.choice([0, 0, 0, rng.uniform(0.1, 0.5)])}.get(papel, 0)
    furi = None
    if escrita == "ja" and direcao == "v" and papel == "fala" and rng.random() < 0.3:
        furi = {int(k): T.furigana(rng) for k in rng.choice(len(linhas), min(2, len(linhas)), replace=False)}
    alinhar = "centro" if papel in ("fala", "sfx") else rng.choice(["esq", "centro"])
    alfa, lns = bloco(F, rng, linhas, face, peso, int(tam), direcao, alinhar, jit, escalas=escalas, furigana=furi)
    if not lns:
        return None
    if rng.random() < 0.12:  # negrito falso
        alfa = cv2.dilate(alfa, np.ones((2, 2), np.uint8))
    elif rng.random() < 0.06:
        alfa = cv2.erode(alfa, np.ones((2, 2), np.uint8)) * 0.3 + alfa * 0.7
    alfa, lns = recorta_bloco(alfa, lns, int(tam * 0.3) + 6)
    return {"alfa": alfa, "linhas": lns, "face": face["nome"], "direcao": direcao, "escrita": escrita, "tam": tam}


def cola_texto(pg, tx, M, cor, contornos=(), onde="balao", balao=None, brilho=None):
    """Põe o bloco na página pela homografia M; contornos: [(largura_px, cor)] do mais largo ao mais fino."""
    alfa = tx["alfa"]
    h, w = alfa.shape
    cantos = aplica(M, [[0, 0], [w, 0], [w, h], [0, h]])
    larg_max = max([c[0] for c in contornos] + [brilho[0] if brilho else 0]) + 3
    x0 = int(max(0, np.floor(cantos[:, 0].min() - larg_max)))
    y0 = int(max(0, np.floor(cantos[:, 1].min() - larg_max)))
    x1 = int(min(pg.W, np.ceil(cantos[:, 0].max() + larg_max)))
    y1 = int(min(pg.H, np.ceil(cantos[:, 1].max() + larg_max)))
    if x1 - x0 < 2 or y1 - y0 < 2:
        return False
    M2 = np.array([[1, 0, -x0], [0, 1, -y0], [0, 0, 1]], np.float64) @ M
    a = cv2.warpPerspective(alfa, M2, (x1 - x0, y1 - y0), flags=cv2.INTER_LINEAR)
    camadas = []
    total = a.copy()
    if brilho:
        r, c = brilho
        d = cv2.dilate(a, cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (2 * r + 1, 2 * r + 1)))
        d = np.clip(cv2.GaussianBlur(d, (0, 0), r / 2) * 1.5, 0, 1)
        camadas.append((d, c))
        total = np.maximum(total, (d > 0.3).astype(np.float32) * d)
    for r, c in contornos:
        k = cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (2 * r + 1, 2 * r + 1))
        d = cv2.dilate(a, k)
        camadas.append((d, c))
        total = np.maximum(total, d)
    camadas.append((a, cor))
    pg.camada_texto.append((x0, y0, camadas))
    np.maximum(pg.texto_a[y0:y1, x0:x1], total, out=pg.texto_a[y0:y1, x0:x1])
    for ln in tx["linhas"]:
        q = aplica(M, ln["quad"])
        pg.linhas.append({
            "poligono": np.round(q, 1).tolist(),
            "texto": ln["texto"],
            "direcao": tx["direcao"],
            "escrita": tx["escrita"],
            "onde": "furigana" if ln.get("furigana") else onde,
            "balao": balao,
            "tamanho": int(ln["tam"]),
        })
    return True


def compoe_texto(pg):
    out = pg.img.copy()
    for x0, y0, camadas in pg.camada_texto:
        for a, cor in camadas:
            h, w = a.shape
            arte.pinta(out[y0 : y0 + h, x0 : x0 + w], a, cor)
    return out


# ---------------------------------------------------------------- balões


def desenha_balao(pg, contornos, tipo, preench, traco_cor, esp, alfa_fill=1.0, recorte=None, sombra=False):
    rng = pg.rng
    m = B.mascara(pg.H, pg.W, contornos)
    uniao = B.contorno_da_uniao(m)
    if not uniao:
        return None
    mf = B.mascara(pg.H, pg.W, uniao).astype(np.float32) / 255
    linha = np.zeros((pg.H, pg.W), np.uint8)
    if esp > 0:
        for c in uniao:
            cv2.polylines(linha, [np.round(c * 4).astype(np.int32)], True, 255, esp, cv2.LINE_AA, shift=2)
    if tipo == "flash":
        B.raios_flash(rng, uniao[0], linha, max(8, np.ptp(uniao[0][:, 0]) * rng.uniform(0.04, 0.12)))
    lf = linha.astype(np.float32) / 255
    if recorte is not None:
        mf *= recorte
        lf *= recorte
    if sombra:
        s = cv2.GaussianBlur(mf, (0, 0), rng.uniform(3, 10))
        arte.pinta(pg.img, s, 0, 0.4)
    arte.pinta(pg.img, mf, preench, alfa_fill)
    arte.pinta(pg.img, lf, traco_cor)
    visivel = mf if tipo == "flash" else np.maximum(mf, lf * (lf > 0.5))
    bm = (visivel > 0.5).astype(np.uint8) * 255
    np.maximum(pg.balao, bm, out=pg.balao)
    ys, xs = np.nonzero(bm)
    if not len(xs):
        return None
    return [int(xs.min()), int(ys.min()), int(xs.max()) + 1, int(ys.max()) + 1]


def painel_em(pg, x, y):
    for q, borda, esp in pg.paineis:
        if cv2.pointPolygonTest(q.reshape(-1, 1, 2), (float(x), float(y)), False) >= 0:
            return q, borda, esp
    return None


def coloca_baloes(pg):
    rng = pg.rng
    W, H = pg.W, pg.H
    escrita = pg.escrita
    direcao_pag = pg.direcao
    if pg.tipo == "manga" or pg.layout == "pagina":
        alvo = int(rng.integers(2, 10))
    else:
        alvo = int(H / rng.uniform(380, 750)) + 1
    lo, hi = TAM_FALA[escrita]
    tam_base = W * rng.uniform(lo, hi)
    pendentes = []  # (tx, M, cor_texto, idx_balao)
    tentativas = 0
    ultimo = None
    while len(pg.baloes) < alvo and tentativas < alvo * 8:
        tentativas += 1
        tipo = rng.choice(B.TIPOS)
        if pg.tipo != "manga" and tipo == "flash" and rng.random() < 0.7:
            tipo = "oval"
        tam = tam_base * rng.uniform(0.85, 1.15) * (1.2 if tipo == "grito" else 1.0)
        direcao = direcao_pag if tipo != "legenda" or rng.random() < 0.5 else "h"
        tx = prepara_texto(pg, "fala" if tipo != "legenda" else "nota", escrita, direcao, tam)
        if tx is None:
            continue
        th, tw = tx["alfa"].shape
        f = rng.uniform(1.0, 1.15) if tipo in ("retangulo", "legenda") else rng.uniform(1.2, 1.5)
        rx, ry = tw / 2 * f + tam * 0.4, th / 2 * f + tam * 0.4
        if tipo == "grito":
            rx, ry = rx * 1.15, ry * 1.15
        par = ultimo is not None and rng.random() < 0.12
        for _ in range(25):
            if par:
                cx0, cy0, rx0, ry0 = ultimo
                a = rng.uniform(0, 2 * np.pi)
                d = rng.uniform(0.75, 1.0)
                cx, cy = cx0 + np.cos(a) * (rx0 + rx) * d, cy0 + np.sin(a) * (ry0 + ry) * d
            else:
                cx, cy = rng.uniform(rx * 0.6, W - rx * 0.6), rng.uniform(ry * 0.6, H - ry * 0.6)
            caixa_txt = np.float32([[cx - tw / 2, cy - th / 2], [cx + tw / 2, cy - th / 2], [cx + tw / 2, cy + th / 2], [cx - tw / 2, cy + th / 2]])
            if caixa_txt.min() < 0 or caixa_txt[:, 0].max() > W or caixa_txt[:, 1].max() > H:
                continue
            contornos = B.forma(rng, tipo, cx, cy, rx, ry)
            if not pg.livre(contornos[0], contra_bal=not par, tol=0.02):
                continue
            if par and not pg.livre(caixa_txt, contra_bal=False):
                continue
            break
        else:
            continue
        # rabicho
        if tipo in ("oval", "retangulo", "grito") and rng.random() < 0.7:
            ang = rng.normal(np.pi / 2, 0.9)
            dist = rng.uniform(0.25, 0.9) * max(rx, ry)
            alvo_p = np.array([cx + np.cos(ang) * (rx + dist), cy + np.sin(ang) * (ry + dist)])
            contornos.append(B.rabicho(rng, contornos[0], alvo_p, min(rx, ry) * rng.uniform(0.25, 0.6)))
        elif tipo == "nuvem" and rng.random() < 0.6:
            ang = rng.normal(np.pi / 2, 0.9)
            contornos += B.bolhas_pensamento(rng, contornos[0], np.array([cx + np.cos(ang) * rx * 3, cy + np.sin(ang) * ry * 3]))
        # estilo
        escuro = False
        if pg.colorida:
            r = rng.random()
            preench = np.ones(3) if r < 0.72 else (0.45 + 0.55 * arte.cor_viva(rng, clara=True) if r < 0.9 else arte.cor_escura(rng, True))
            escuro = float(preench @ [0.299, 0.587, 0.114]) < 0.45  # fundo escuro pede letra clara
        else:
            preench = np.ones(3) * (rng.uniform(0.93, 1.0) if rng.random() < 0.93 else 0.08)
            escuro = preench[0] < 0.5
        esp = 0 if tipo == "flash" or rng.random() < 0.06 else max(1, int(W * rng.uniform(0.0015, 0.005)))
        traco_cor = arte.cor_escura(rng, pg.colorida) if not escuro or rng.random() < 0.5 else np.ones(3)
        alfa_fill = rng.uniform(0.55, 0.88) if rng.random() < 0.1 else 1.0
        recorte, painel_ref = None, None
        p = painel_em(pg, cx, cy)
        if p is not None and rng.random() < 0.15:
            q = p[0]
            dentro = all(cv2.pointPolygonTest(q.reshape(-1, 1, 2), (float(x), float(y)), False) >= 0 for x, y in caixa_txt)
            if dentro:
                rm = np.zeros((H, W), np.uint8)
                cv2.fillPoly(rm, [np.round(q * 4).astype(np.int32)], 255, cv2.LINE_AA, shift=2)
                recorte, painel_ref = rm.astype(np.float32) / 255, p
        caixa = desenha_balao(pg, contornos, tipo, preench, traco_cor, esp, alfa_fill, recorte, sombra=pg.colorida and rng.random() < 0.15)
        if caixa is None:
            continue
        if painel_ref is not None:
            redesenha_bordas(pg, painel_ref)
        idx = len(pg.baloes)
        pg.baloes.append({"caixa": caixa, "tipo": tipo, "cortado": recorte is not None, "transparente": alfa_fill < 1, "escuro": bool(escuro)})
        pg.marca(contornos[0], bal=True)
        pg.marca(caixa_txt)
        ang = rng.normal(0, 2.5) if rng.random() < 0.15 else 0.0
        cis = rng.uniform(-0.05, 0.22) if tx["escrita"] == "latin" and rng.random() < 0.4 else 0.0
        M = homografia(tw, th, cx, cy, ang, cis)
        cor = np.ones(3) if escuro else (arte.cor_escura(rng, pg.colorida) if rng.random() < 0.9 else arte.cor_viva(rng) * 0.6)
        pendentes.append((tx, M, cor, idx))
        ultimo = (cx, cy, rx, ry) if not par else None
    return pendentes


def texto_fora(pg):
    """Onomatopeias, texto solto sobre a arte, notas pequenas."""
    rng = pg.rng
    W, H = pg.W, pg.H
    escala_pag = 1 if pg.layout == "pagina" else max(1, H / 1600)
    itens = []
    for _ in range(int(rng.poisson(1.2 * escala_pag))):
        itens.append("sfx")
    for _ in range(int(rng.poisson((0.6 if pg.tipo != "manga" else 0.35) * escala_pag))):
        itens.append("livre")
    for _ in range(int(rng.poisson(0.4 * escala_pag))):
        itens.append("nota")
    for papel in itens:
        escrita = pg.escrita
        if papel == "sfx" and pg.escrita == "latin" and rng.random() < 0.35:
            escrita = rng.choice(["ja", "ko"])  # SFX original deixado sem tradução
        if papel == "sfx":
            direcao = rng.choice(["h", "v"]) if escrita in ("ja", "zh_s", "zh_t", "ko") else "h"
            tam = W * rng.uniform(0.05, 0.16)
            s = CTX.T.sfx(rng, escrita)
            linhas = [s] if direcao == "h" or len(s) < 4 else [s[: len(s) // 2], s[len(s) // 2 :]]
            tx = prepara_texto(pg, "sfx", escrita, direcao, tam, linhas)
        elif papel == "livre":
            direcao = pg.direcao
            lo, hi = TAM_FALA[escrita]
            tam = W * rng.uniform(lo, hi)
            tx = prepara_texto(pg, "fala", escrita, direcao, tam)
        else:
            direcao = "h" if escrita in ("latin", "ko") or rng.random() < 0.5 else "v"
            tam = W * rng.uniform(0.010, 0.016)
            linhas = [CTX.T.linha(rng, escrita, int(rng.integers(6, 30 if escrita == "latin" else 14)))]
            tx = prepara_texto(pg, "nota", escrita, direcao, tam, linhas)
        if tx is None:
            continue
        th, tw = tx["alfa"].shape
        if tw >= W * 0.95 or th >= H * 0.95:
            continue
        for _ in range(20):
            cx, cy = rng.uniform(tw / 2, W - tw / 2), rng.uniform(th / 2, H - th / 2)
            if papel == "sfx":
                ang = rng.normal(0, 18)
                persp = rng.normal(0, 0.08, (4, 2)) * np.array([tw, th]) if rng.random() < 0.5 else None
                sx = rng.uniform(0.75, 1.25)
                M = homografia(tw, th, cx, cy, ang, rng.normal(0, 0.15), sx, 1.0, persp)
            else:
                M = homografia(tw, th, cx, cy, rng.normal(0, 2) if rng.random() < 0.2 else 0.0, 0.0)
            cantos = aplica(M, [[0, 0], [tw, 0], [tw, th], [0, th]])
            if cantos.min() < 0 or cantos[:, 0].max() > W or cantos[:, 1].max() > H:
                continue
            if pg.livre(cantos, contra_bal=True, tol=0.0):
                break
        else:
            continue
        pg.marca(cantos)
        bx0, by0 = np.floor(cantos.min(0)).astype(int)
        bx1, by1 = np.ceil(cantos.max(0)).astype(int)
        fundo = float(pg.img[by0:by1, bx0:bx1].mean()) if by1 > by0 and bx1 > bx0 else 1.0
        contornos, brilho = [], None
        if papel == "sfx":
            if pg.colorida:
                cor = arte.cor_viva(rng)
                contornos = [(int(tam * rng.uniform(0.05, 0.12)), arte.cor_escura(rng, True) if rng.random() < 0.6 else np.ones(3))]
            else:
                branco = rng.random() < 0.3
                cor = np.ones(3) if branco else np.zeros(3)
                contornos = [(int(tam * rng.uniform(0.04, 0.12)), np.zeros(3) if branco else np.ones(3))]
            if rng.random() < 0.3:  # contorno duplo
                contornos = [(contornos[0][0] * 2 + 2, np.zeros(3) if contornos[0][1].mean() > 0.5 else np.ones(3))] + contornos
            if rng.random() < 0.1:
                contornos = []
        elif papel == "livre":
            claro = rng.random() < 0.5
            cor = np.ones(3) if claro else arte.cor_escura(rng, pg.colorida)
            r = rng.random()
            if r < 0.55:
                contornos = [(max(1, int(tam * rng.uniform(0.08, 0.2))), np.zeros(3) if claro else np.ones(3))]
            elif r < 0.75 and pg.colorida:
                brilho = (max(2, int(tam * 0.3)), np.zeros(3) if claro else np.ones(3))
        else:
            cor = arte.cor_escura(rng, pg.colorida)
            if rng.random() < 0.4:
                contornos = [(max(1, int(tam * 0.15)), np.ones(3))]
        if not contornos and not brilho and abs(float(np.mean(cor)) - fundo) < 0.4:
            cor = np.zeros(3) if fundo > 0.5 else np.ones(3)  # sem contorno, a letra tem que se destacar do fundo
            if abs(float(np.mean(cor)) - fundo) < 0.4:
                contornos = [(max(2, int(tam * 0.12)), np.ones(3) - cor)]
        cola_texto(pg, tx, M, cor, contornos, onde=papel, brilho=brilho)


def arte_por_cima(pg):
    """Alguns traços passam por cima dos balões (cabelo, efeitos), como em páginas reais."""
    rng = pg.rng
    for _ in range(int(rng.poisson(0.8))):
        if not pg.baloes:
            break
        b = pg.baloes[rng.integers(len(pg.baloes))]["caixa"]
        x0, y0, x1, y1 = b
        m = np.zeros((pg.H, pg.W), np.uint8)
        for _ in range(int(rng.integers(1, 6))):
            p = np.array([[rng.uniform(x0 - 60, x1 + 60), rng.uniform(y0 - 60, y1 + 60)] for _ in range(4)])
            arte.traco(m, arte.curva_bezier(p), rng.uniform(1, 4))
        arte.pinta(pg.img, m.astype(np.float32) / 255, arte.cor_escura(rng, pg.colorida))


# ---------------------------------------------------------------- degradação e saída


def degrada(pg, img, limpa, masks):
    rng = pg.rng
    H, W = img.shape[:2]
    scan = pg.tipo == "manga" or (pg.tipo == "manhua" and rng.random() < 0.3)
    if scan and rng.random() < 0.6:
        tex = (arte.campo_suave(rng, H, W, rng.uniform(60, 300)) - 0.5) * rng.uniform(0.02, 0.08)
        tint = np.array([1.0, rng.uniform(0.97, 1.0), rng.uniform(0.9, 1.0)]) if rng.random() < 0.3 else np.ones(3)
        img = (img + tex[..., None]) * tint
        limpa = (limpa + tex[..., None]) * tint
    sig = rng.choice([0, 0, rng.uniform(0.3, 1.1)])
    if sig:
        img = cv2.GaussianBlur(img, (0, 0), sig)
        limpa = cv2.GaussianBlur(limpa, (0, 0), sig)
    if rng.random() < 0.25:  # reamostragem (página baixada em resolução menor)
        f = rng.uniform(0.55, 0.9)
        small = (int(W * f), int(H * f))
        img = cv2.resize(cv2.resize(img, small, interpolation=cv2.INTER_AREA), (W, H), interpolation=cv2.INTER_LINEAR)
        limpa = cv2.resize(cv2.resize(limpa, small, interpolation=cv2.INTER_AREA), (W, H), interpolation=cv2.INTER_LINEAR)
    ns = rng.choice([0, rng.uniform(0.003, 0.025)])
    if ns:
        ruido = rng.normal(0, ns, (H, W, 1 if not pg.colorida else 3)).astype(np.float32)
        img = img + ruido
        limpa = limpa + ruido
    ang = rng.normal(0, 0.6) if scan and rng.random() < 0.5 else 0.0
    poligonos = None
    if ang:
        M = cv2.getRotationMatrix2D((W / 2, H / 2), ang, 1.0)
        borda = (float(img[0, 0].mean()),) * 3
        img = cv2.warpAffine(img, M, (W, H), flags=cv2.INTER_LINEAR, borderMode=cv2.BORDER_CONSTANT, borderValue=borda)
        limpa = cv2.warpAffine(limpa, M, (W, H), flags=cv2.INTER_LINEAR, borderMode=cv2.BORDER_CONSTANT, borderValue=borda)
        masks = [(cv2.warpAffine(m, M, (W, H), flags=cv2.INTER_LINEAR) > 127).astype(np.uint8) * 255 for m in masks]
        poligonos = np.vstack([M, [0, 0, 1]])
    q = int(rng.uniform(45, 96)) if rng.random() < 0.8 else None
    return np.clip(img, 0, 1), np.clip(limpa, 0, 1), masks, poligonos, q


def salva(caminho, arr, q, cinza):
    u8 = (arr * 255 + 0.5).astype(np.uint8)
    if cinza:
        u8 = cv2.cvtColor(u8, cv2.COLOR_RGB2GRAY)
    if q:
        ok, buf = cv2.imencode(".jpg", u8 if cinza else cv2.cvtColor(u8, cv2.COLOR_RGB2BGR), [cv2.IMWRITE_JPEG_QUALITY, q])
        u8 = cv2.imdecode(buf, cv2.IMREAD_UNCHANGED)
        if not cinza:
            u8 = cv2.cvtColor(u8, cv2.COLOR_BGR2RGB)
    Image.fromarray(u8).save(caminho, compress_level=3)


def escolhe_tipo(rng, mistura):
    nomes = list(mistura)
    p = np.array([mistura[n] for n in nomes], float)
    return nomes[int(rng.choice(len(nomes), p=p / p.sum()))]


def gerar_pagina(semente, mistura):
    rng = np.random.default_rng(semente)
    tipo = escolhe_tipo(rng, mistura)
    if tipo == "manga":
        W = int(rng.uniform(780, 1400))
        H = int(W * rng.uniform(1.36, 1.52))
        colorida, layout = rng.random() < 0.04, "pagina"
        escrita = rng.choice(["ja", "latin", "zh_t", "zh_s"], p=[0.45, 0.35, 0.1, 0.1])
        direcao = "v" if escrita != "latin" and rng.random() < 0.88 else "h"
    elif tipo == "manhwa":
        W = int(rng.uniform(720, 1080))
        H = int(rng.uniform(1600, 3600))
        colorida, layout = True, "tira"
        escrita = rng.choice(["ko", "latin", "zh_s"], p=[0.5, 0.35, 0.15])
        direcao = "h"
    else:
        colorida = True
        layout = "pagina" if rng.random() < 0.5 else "tira"
        W = int(rng.uniform(720, 1200))
        H = int(W * rng.uniform(1.36, 1.5)) if layout == "pagina" else int(rng.uniform(1600, 3600))
        escrita = rng.choice(["zh_s", "zh_t", "latin", "ko"], p=[0.45, 0.15, 0.3, 0.1])
        direcao = "v" if escrita.startswith("zh") and rng.random() < 0.2 else "h"
    pg = Pagina(rng, tipo, W, H, colorida, str(escrita))
    pg.layout, pg.direcao = layout, direcao
    quads, borda = layout_manga(rng, W, H) if layout == "pagina" else layout_tira(rng, W, H)
    desenha_paineis(pg, quads, borda)
    pendentes = coloca_baloes(pg)
    arte_por_cima(pg)
    for tx, M, cor, idx in pendentes:
        cola_texto(pg, tx, M, cor, onde="legenda" if pg.baloes[idx]["tipo"] == "legenda" else "balao", balao=idx)
    texto_fora(pg)
    limpa = np.clip(pg.img, 0, 1)
    img = np.clip(compoe_texto(pg), 0, 1)
    halo = int(rng.integers(1, 3))
    tmask = (pg.texto_a > 0.1).astype(np.uint8) * 255
    tmask = cv2.dilate(tmask, cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (2 * halo + 1, 2 * halo + 1)))
    img, limpa, (bmask, tmask), M, q = degrada(pg, img, limpa, [pg.balao, tmask])
    if M is not None:
        for ln in pg.linhas:
            ln["poligono"] = np.round(aplica(M, ln["poligono"]), 1).tolist()
        for b in pg.baloes:
            x0, y0, x1, y1 = b["caixa"]
            c = aplica(M, [[x0, y0], [x1, y0], [x1, y1], [x0, y1]])
            b["caixa"] = [int(c[:, 0].min()), int(c[:, 1].min()), int(np.ceil(c[:, 0].max())), int(np.ceil(c[:, 1].max()))]
    meta = {"largura": W, "altura": H, "tipo": tipo, "layout": layout, "escrita": str(escrita), "direcao": direcao,
            "colorida": bool(colorida), "halo": halo, "jpeg": q, "semente": int(semente)}
    return img, limpa, bmask, tmask, meta, pg


def trabalho(args):
    i, semente, mistura, saida = args
    pasta = Path(saida) / f"{i:06d}"
    if (pasta / "baloes.json").exists():
        return i, None
    img, limpa, bmask, tmask, meta, pg = gerar_pagina(semente, mistura)
    pasta.mkdir(parents=True, exist_ok=True)
    cinza = not meta["colorida"]
    salva(pasta / "img.png", img, meta["jpeg"], cinza)
    salva(pasta / "limpa.png", limpa, meta["jpeg"], cinza)
    Image.fromarray(bmask).save(pasta / "balao.png", optimize=True)
    Image.fromarray(tmask).save(pasta / "texto.png", optimize=True)
    (pasta / "linhas.json").write_text(json.dumps({**meta, "linhas": pg.linhas}, ensure_ascii=False))
    (pasta / "baloes.json").write_text(json.dumps({"baloes": pg.baloes}, ensure_ascii=False))  # escrito por último: marca amostra completa
    return i, meta["tipo"]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--saida", required=True)
    ap.add_argument("--n", type=int, default=100)
    ap.add_argument("--inicio", type=int, default=0, help="primeiro índice (para gerar em partes)")
    ap.add_argument("--semente", type=int, default=1)
    ap.add_argument("--processos", type=int, default=max(1, (os.cpu_count() or 2) // 2))
    ap.add_argument("--mistura", default="manga=0.45,manhwa=0.35,manhua=0.2")
    a = ap.parse_args()
    mistura = {k: float(v) for k, v in (p.split("=") for p in a.mistura.split(","))}
    saida = Path(a.saida)
    saida.mkdir(parents=True, exist_ok=True)
    lista = fontes.descobrir()
    fontes.escrever_lista(lista, saida)
    (saida / "config.json").write_text(json.dumps(vars(a), indent=1))
    tarefas = [(i, a.semente * 1_000_003 + i, mistura, str(saida)) for i in range(a.inicio, a.inicio + a.n)]
    t0 = time.time()
    with Pool(a.processos, initializer=_init, initargs=(lista,)) as pool:
        for k, (i, tipo) in enumerate(pool.imap_unordered(trabalho, tarefas, chunksize=2), 1):
            if k % 25 == 0 or k == len(tarefas):
                print(f"{k}/{len(tarefas)}  {time.time() - t0:.0f}s", flush=True)
    print("pronto:", saida)


if __name__ == "__main__":
    sys.exit(main())
