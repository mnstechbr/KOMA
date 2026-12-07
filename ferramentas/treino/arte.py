# SPDX-License-Identifier: GPL-3.0-or-later
"""Desenho procedural: retículas, traços, hachuras, linhas de velocidade, formas e fundos coloridos.

Tudo trabalha em imagens float32 (H, W, 3) com valores 0..1, pintadas dentro de uma máscara de recorte.
"""

import cv2
import numpy as np


def cor_escura(rng, colorida):
    if not colorida:
        return np.array([0.0, 0.0, 0.0]) + rng.uniform(0, 0.12)
    return rng.uniform(0, 0.35, 3)


def cor_viva(rng, clara=False):
    hsv = np.uint8([[[rng.integers(0, 180), rng.integers(30, 200), rng.integers(170 if clara else 60, 256)]]])
    return cv2.cvtColor(hsv, cv2.COLOR_HSV2RGB)[0, 0].astype(np.float32) / 255


def campo_suave(rng, h, w, escala):
    """Ruído de baixa frequência 0..1 (nuvens, sombras, variação de papel)."""
    sh, sw = max(2, int(h / escala)), max(2, int(w / escala))
    r = cv2.resize(rng.random((sh, sw)).astype(np.float32), (w, h), interpolation=cv2.INTER_CUBIC)
    r = cv2.GaussianBlur(r, (0, 0), max(1.0, escala / 4))
    lo, hi = r.min(), r.max()
    return (r - lo) / (hi - lo + 1e-6)


def gradiente(rng, h, w):
    ang = rng.uniform(0, 2 * np.pi)
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    g = xx * np.cos(ang) + yy * np.sin(ang)
    g = (g - g.min()) / (np.ptp(g) + 1e-6)
    if rng.random() < 0.3:  # radial
        cx, cy = rng.uniform(0, w), rng.uniform(0, h)
        g = np.sqrt((xx - cx) ** 2 + (yy - cy) ** 2)
        g = g / (g.max() + 1e-6)
    return g


def reticula(rng, tom, freq=None, ang=None, tipo=None):
    """Retícula de pontos ou linhas a partir de um campo de tom 0 (branco) .. 1 (preto). Devolve tinta 0..1."""
    h, w = tom.shape
    freq = freq or rng.uniform(3.5, 9)
    ang = np.deg2rad(ang if ang is not None else rng.choice([45, 45, 30, 0, 15, rng.uniform(0, 90)]))
    tipo = tipo or rng.choice(["pontos", "pontos", "pontos", "linhas"])
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    u = (xx * np.cos(ang) + yy * np.sin(ang)) / freq
    v = (-xx * np.sin(ang) + yy * np.cos(ang)) / freq
    if tipo == "linhas":
        d = np.abs(u - np.round(u)) * 2  # 0 no centro da linha, 1 entre linhas
        tinta = np.clip((tom - d) * freq * 0.7 + 0.5, 0, 1)
    else:
        d = np.sqrt((u - np.round(u)) ** 2 + (v - np.round(v)) ** 2) / 0.7071
        raio = np.sqrt(np.clip(tom, 0, 1))
        tinta = np.clip((raio - d) * freq * 0.8 + 0.5, 0, 1)
    return tinta


def pinta(img, mascara, cor, alfa=1.0):
    """img (H,W,3) float; mascara (H,W) 0..1."""
    a = (mascara * alfa)[..., None]
    img *= 1 - a
    img += a * np.asarray(cor, np.float32)


def curva_bezier(p, n=40):
    t = np.linspace(0, 1, n)[:, None]
    if len(p) == 3:
        return (1 - t) ** 2 * p[0] + 2 * (1 - t) * t * p[1] + t**2 * p[2]
    return (1 - t) ** 3 * p[0] + 3 * (1 - t) ** 2 * t * p[1] + 3 * (1 - t) * t**2 * p[2] + t**3 * p[3]


def traco(mask, pts, esp, afinado=True):
    """Traço com espessura que afina nas pontas (pincel). mask uint8 ganha 255."""
    pts = np.asarray(pts, np.float32)
    n = len(pts)
    for i in range(n - 1):
        f = np.sin(np.pi * (i + 0.5) / n) if afinado else 1.0
        e = max(1, int(round(esp * (0.35 + 0.65 * f))))
        a = tuple(np.round(pts[i] * 4).astype(int))
        b = tuple(np.round(pts[i + 1] * 4).astype(int))
        cv2.line(mask, a, b, 255, e, cv2.LINE_AA, shift=2)


def forma_fechada(rng, cx, cy, rx, ry, n=64, rugosidade=0.25):
    """Contorno fechado suave (série de Fourier no raio)."""
    t = np.linspace(0, 2 * np.pi, n, endpoint=False)
    r = np.ones(n)
    for k in range(2, 6):
        r += rugosidade / k * rng.normal() * np.cos(k * t + rng.uniform(0, 6.3))
    rot = rng.uniform(0, np.pi)
    x, y = rx * r * np.cos(t), ry * r * np.sin(t)
    return np.stack([cx + x * np.cos(rot) - y * np.sin(rot), cy + x * np.sin(rot) + y * np.cos(rot)], 1)


def _poly_mask(h, w, pts):
    m = np.zeros((h, w), np.uint8)
    cv2.fillPoly(m, [np.round(pts * 4).astype(np.int32)], 255, cv2.LINE_AA, shift=2)
    return m.astype(np.float32) / 255


def preenchimento(rng, h, w, colorida, tom_base=None):
    """Cor/tinta de preenchimento de uma região: devolve (camada RGB float, ) do tamanho (h, w)."""
    if colorida:
        c1, c2 = cor_viva(rng), cor_viva(rng)
        g = gradiente(rng, h, w)[..., None]
        out = c1 * (1 - g) + c2 * g
        if rng.random() < 0.5:
            out *= (0.8 + 0.2 * campo_suave(rng, h, w, rng.uniform(20, 120)))[..., None]
        return out.astype(np.float32)
    r = rng.random()
    if r < 0.35:
        v = tom_base if tom_base is not None else rng.choice([1.0, 1.0, 0.0, rng.uniform(0.2, 0.9)])
        return np.full((h, w, 3), v, np.float32)
    if r < 0.8:
        tom = gradiente(rng, h, w) * rng.uniform(0.2, 1) + rng.uniform(0, 0.4)
        if rng.random() < 0.4:
            tom = tom * 0.5 + campo_suave(rng, h, w, rng.uniform(30, 150)) * 0.5
        tinta = reticula(rng, np.clip(tom, 0, 1))
        return np.repeat((1 - tinta)[..., None], 3, 2)
    g = gradiente(rng, h, w)
    return np.repeat((1 - g * rng.uniform(0.3, 1))[..., None], 3, 2).astype(np.float32)


def linhas_velocidade(rng, h, w, img, colorida, foco=None):
    m = np.zeros((h, w), np.uint8)
    cor = cor_escura(rng, colorida) if rng.random() < 0.8 else np.ones(3)
    n = int(rng.integers(40, 220))
    if foco is not None or rng.random() < 0.5:
        cx, cy = foco if foco is not None else (rng.uniform(0, w), rng.uniform(0, h))
        R = np.hypot(h, w)
        for _ in range(n):
            a = rng.uniform(0, 2 * np.pi)
            r0 = rng.uniform(0.15, 0.6) * R
            p0 = np.array([cx + np.cos(a) * r0, cy + np.sin(a) * r0])
            p1 = np.array([cx + np.cos(a) * R, cy + np.sin(a) * R])
            traco(m, [p0, (p0 + p1) / 2, p1], rng.uniform(1, 5))
    else:
        a = rng.uniform(0, np.pi)
        d = np.array([np.cos(a), np.sin(a)])
        nrm = np.array([-d[1], d[0]])
        c = np.array([w / 2, h / 2])
        L = np.hypot(h, w)
        for _ in range(n):
            o = c + nrm * rng.uniform(-L / 2, L / 2) + d * rng.uniform(-L / 2, L / 2)
            comp = rng.uniform(0.1, 0.6) * L
            traco(m, [o, o + d * comp / 2, o + d * comp], rng.uniform(1, 4))
    pinta(img, m.astype(np.float32) / 255, cor)


def hachura(rng, h, w, img, colorida, regiao=None):
    m = np.zeros((h, w), np.uint8)
    a = rng.uniform(0, np.pi)
    d = np.array([np.cos(a), np.sin(a)])
    nrm = np.array([-d[1], d[0]])
    passo = rng.uniform(3, 9)
    c = np.array([rng.uniform(0, w), rng.uniform(0, h)])
    comp = rng.uniform(0.1, 0.5) * max(h, w)
    for k in range(int(comp / passo)):
        o = c + nrm * (k * passo - comp / 2)
        L = comp * rng.uniform(0.3, 1)
        traco(m, [o - d * L / 2, o + d * L / 2], rng.uniform(1, 2.5))
        if rng.random() < 0.3:  # hachura cruzada
            traco(m, [o - nrm * L / 2 + d * k, o + nrm * L / 2 + d * k], 1)
    mm = m.astype(np.float32) / 255
    if regiao is not None:
        mm *= regiao
    pinta(img, mm, cor_escura(rng, colorida))


def predio(rng, h, w, img, colorida):
    """Linhas de perspectiva (paredes, janelas) a partir de um ponto de fuga."""
    m = np.zeros((h, w), np.uint8)
    vx, vy = rng.uniform(-0.5, 1.5) * w, rng.uniform(-0.3, 0.6) * h
    for _ in range(int(rng.integers(10, 50))):
        x = rng.uniform(0, w)
        y = rng.uniform(0.2, 1.2) * h
        t = rng.uniform(0.3, 0.9)
        traco(m, [(x, y), (x + (vx - x) * t, y + (vy - y) * t)], rng.uniform(1, 3), afinado=False)
    for _ in range(int(rng.integers(3, 15))):
        x = rng.uniform(0, w)
        traco(m, [(x, rng.uniform(0, h)), (x + rng.normal(0, 3), rng.uniform(0, h))], rng.uniform(1, 3), afinado=False)
    pinta(img, m.astype(np.float32) / 255, cor_escura(rng, colorida))


def objeto(rng, h, w, img, colorida, escala=1.0):
    """Forma fechada preenchida e contornada, com fios (cabelo/tecido) e sombra: algo que lembra um personagem ou objeto."""
    cx, cy = rng.uniform(-0.1, 1.1) * w, rng.uniform(-0.1, 1.1) * h
    rx, ry = rng.uniform(0.08, 0.45) * w * escala, rng.uniform(0.08, 0.45) * h * escala
    pts = forma_fechada(rng, cx, cy, rx, ry, rugosidade=rng.uniform(0.1, 0.5))
    reg = _poly_mask(h, w, pts)
    if colorida:
        base = cor_viva(rng)
        camada = np.ones((h, w, 3), np.float32) * base
        sombra = campo_suave(rng, h, w, rng.uniform(15, 60))
        camada *= (0.65 + 0.35 * sombra)[..., None]
        pinta(img, reg, 0)  # limpa
        img += reg[..., None] * camada
    else:
        pinta(img, reg, 0)
        img += reg[..., None] * preenchimento(rng, h, w, False)
    # fios
    fios = np.zeros((h, w), np.uint8)
    for _ in range(int(rng.integers(0, 25))):
        i = rng.integers(len(pts))
        p0 = pts[i]
        p3 = p0 + rng.normal(0, 0.3, 2) * np.array([rx, ry])
        traco(fios, curva_bezier(np.array([p0, p0 + rng.normal(0, 0.15, 2) * rx, p3 + rng.normal(0, 0.15, 2) * ry, p3])), rng.uniform(1, 3.5))
    contorno = np.zeros((h, w), np.uint8)
    cv2.polylines(contorno, [np.round(pts * 4).astype(np.int32)], True, 255, int(rng.integers(1, 6)), cv2.LINE_AA, shift=2)
    cor = cor_escura(rng, colorida)
    pinta(img, fios.astype(np.float32) / 255, cor)
    pinta(img, contorno.astype(np.float32) / 255, cor)


def particulas(rng, h, w, img, colorida):
    m = np.zeros((h, w), np.uint8)
    for _ in range(int(rng.integers(10, 120))):
        x, y = rng.uniform(0, w), rng.uniform(0, h)
        r = rng.uniform(0.5, 4)
        if rng.random() < 0.3:  # brilho em cruz
            L = r * rng.uniform(3, 8)
            cv2.line(m, (int(x - L), int(y)), (int(x + L), int(y)), 255, 1, cv2.LINE_AA)
            cv2.line(m, (int(x), int(y - L)), (int(x), int(y + L)), 255, 1, cv2.LINE_AA)
        cv2.circle(m, (int(x), int(y)), max(1, int(r)), 255, -1, cv2.LINE_AA)
    cor = np.ones(3) if rng.random() < 0.6 else cor_escura(rng, colorida)
    pinta(img, m.astype(np.float32) / 255, cor, rng.uniform(0.5, 1))


def bokeh(rng, h, w, img):
    m = np.zeros((h, w), np.float32)
    for _ in range(int(rng.integers(5, 40))):
        cv2.circle(m, (int(rng.uniform(0, w)), int(rng.uniform(0, h))), int(rng.uniform(4, 40)), float(rng.uniform(0.2, 0.8)), -1, cv2.LINE_AA)
    m = cv2.GaussianBlur(m, (0, 0), 2)
    pinta(img, np.clip(m, 0, 1), cor_viva(rng, clara=True), 0.7)


def rabisco(rng, h, w, img, colorida, grosso=False):
    """Curvas soltas pela região (cabelo, dobras, contornos de fundo)."""
    m = np.zeros((h, w), np.uint8)
    for _ in range(int(rng.integers(3, 30))):
        p = np.array([[rng.uniform(-0.1, 1.1) * w, rng.uniform(-0.1, 1.1) * h] for _ in range(4)])
        traco(m, curva_bezier(p), rng.uniform(2, 7) if grosso else rng.uniform(1, 3.5))
    pinta(img, m.astype(np.float32) / 255, cor_escura(rng, colorida))


def painel(rng, h, w, colorida):
    """Arte de um quadro inteiro (h, w)."""
    img = preenchimento(rng, h, w, colorida)
    if not colorida and rng.random() < 0.5:
        img[:] = 1.0  # muito quadro de mangá é fundo branco com arte por cima
    elementos = [linhas_velocidade, hachura, predio, rabisco, particulas]
    if rng.random() < 0.25:
        linhas_velocidade(rng, h, w, img, colorida)
    if rng.random() < 0.25:
        predio(rng, h, w, img, colorida)
    for _ in range(int(rng.integers(1, 5))):
        objeto(rng, h, w, img, colorida, escala=rng.uniform(0.5, 1.6))
    for _ in range(int(rng.integers(0, 4))):
        elementos[rng.integers(len(elementos))](rng, h, w, img, colorida)
    if colorida and rng.random() < 0.3:
        bokeh(rng, h, w, img)
    return np.clip(img, 0, 1)
