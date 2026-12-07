# SPDX-License-Identifier: GPL-3.0-or-later
"""Formas de balão: oval, retângulo arredondado, nuvem (pensamento), grito com pontas, flash, legenda."""

import cv2
import numpy as np

TIPOS = ["oval", "oval", "oval", "retangulo", "nuvem", "grito", "flash", "legenda"]


def _rot(pts, ang, c):
    ca, sa = np.cos(ang), np.sin(ang)
    d = pts - c
    return np.stack([c[0] + d[:, 0] * ca - d[:, 1] * sa, c[1] + d[:, 0] * sa + d[:, 1] * ca], 1)


def oval(rng, cx, cy, rx, ry, oscila=0.03):
    n = 96
    t = np.linspace(0, 2 * np.pi, n, endpoint=False)
    r = 1 + sum(oscila / k * rng.normal() * np.cos(k * t + rng.uniform(0, 6.3)) for k in range(2, 5))
    # super-elipse leve: alguns balões são mais "quadrados"
    e = rng.uniform(2.0, 2.8)
    ct, st = np.cos(t), np.sin(t)
    x = rx * r * np.sign(ct) * np.abs(ct) ** (2 / e)
    y = ry * r * np.sign(st) * np.abs(st) ** (2 / e)
    return [np.stack([cx + x, cy + y], 1)]


def retangulo(rng, cx, cy, rx, ry, raio=None):
    raio = min(rx, ry) * (raio if raio is not None else rng.uniform(0.15, 0.6))
    pts = []
    for qx, qy, a0 in [(1, 1, 0), (-1, 1, 90), (-1, -1, 180), (1, -1, 270)]:
        c = np.array([cx + qx * (rx - raio), cy + qy * (ry - raio)])
        a = np.deg2rad(np.linspace(a0, a0 + 90, 12))
        pts.append(np.stack([c[0] + raio * np.cos(a), c[1] + raio * np.sin(a)], 1))
    return [np.concatenate(pts)]


def nuvem(rng, cx, cy, rx, ry):
    """Contorno de nuvem: arcos (bolhas) ao longo de uma elipse."""
    n = int(rng.integers(9, 18))
    t = np.sort(rng.uniform(0, 2 * np.pi, n)) if rng.random() < 0.3 else np.linspace(0, 2 * np.pi, n, endpoint=False)
    pts = []
    for i in range(n):
        a0, a1 = t[i], t[(i + 1) % n] + (2 * np.pi if i == n - 1 else 0)
        p0 = np.array([cx + rx * np.cos(a0), cy + ry * np.sin(a0)])
        p1 = np.array([cx + rx * np.cos(a1), cy + ry * np.sin(a1)])
        m = (p0 + p1) / 2
        out = m - np.array([cx, cy])
        out /= np.linalg.norm(out) + 1e-6
        bojo = np.linalg.norm(p1 - p0) * rng.uniform(0.25, 0.5)
        s = np.linspace(0, 1, 10)[:, None]
        ctrl = m + out * bojo * 2
        pts.append((1 - s) ** 2 * p0 + 2 * (1 - s) * s * ctrl + s**2 * p1)
    return [np.concatenate(pts)]


def grito(rng, cx, cy, rx, ry):
    n = int(rng.integers(10, 32))
    amp = rng.uniform(0.12, 0.45)
    t = np.linspace(0, 2 * np.pi, 2 * n, endpoint=False) + rng.uniform(0, 1)
    t += rng.normal(0, 0.25 * np.pi / n, len(t))
    r = np.where(np.arange(2 * n) % 2 == 0, 1 + amp * rng.uniform(0.5, 1.3, 2 * n), 1 - amp * 0.15)
    return [np.stack([cx + rx * r * np.cos(t), cy + ry * r * np.sin(t)], 1)]


def legenda(rng, cx, cy, rx, ry):
    pts = np.array([[cx - rx, cy - ry], [cx + rx, cy - ry], [cx + rx, cy + ry], [cx - rx, cy + ry]], float)
    if rng.random() < 0.2:
        pts += rng.normal(0, min(rx, ry) * 0.05, pts.shape)
    return [pts]


def rabicho(rng, contorno, alvo, largura):
    """Triângulo (às vezes curvo) do contorno até o alvo."""
    c = contorno.mean(0)
    d = alvo - c
    ang = np.arctan2(d[1], d[0])
    angs = np.arctan2(contorno[:, 1] - c[1], contorno[:, 0] - c[0])
    i = int(np.argmin(np.abs(np.angle(np.exp(1j * (angs - ang))))))
    base = contorno[i]
    perp = np.array([-np.sin(ang), np.cos(ang)])
    b0 = c + (base - c) * 0.85 + perp * largura / 2
    b1 = c + (base - c) * 0.85 - perp * largura / 2
    curva = rng.normal(0, 0.25) * np.linalg.norm(alvo - base)
    s = np.linspace(0, 1, 12)[:, None]
    meio0 = (b0 + alvo) / 2 + perp * curva
    meio1 = (b1 + alvo) / 2 + perp * curva
    lado0 = (1 - s) ** 2 * b0 + 2 * (1 - s) * s * meio0 + s**2 * alvo
    lado1 = ((1 - s) ** 2 * b1 + 2 * (1 - s) * s * meio1 + s**2 * alvo)[::-1]
    return np.concatenate([lado0, lado1])


def bolhas_pensamento(rng, contorno, alvo):
    c = contorno.mean(0)
    r = np.linalg.norm(contorno - c, axis=1).mean()
    out = []
    for k, f in enumerate(np.linspace(1.15, 1.9, int(rng.integers(2, 4)))):
        p = c + (alvo - c) / np.linalg.norm(alvo - c) * r * f
        rr = r * (0.16 - 0.04 * k)
        t = np.linspace(0, 2 * np.pi, 20, endpoint=False)
        out.append(np.stack([p[0] + rr * np.cos(t), p[1] + rr * 0.8 * np.sin(t)], 1))
    return out


def forma(rng, tipo, cx, cy, rx, ry):
    f = {"oval": oval, "retangulo": retangulo, "nuvem": nuvem, "grito": grito, "flash": oval, "legenda": legenda}[tipo]
    return f(rng, cx, cy, rx, ry)


def mascara(h, w, contornos, escala=4):
    """Máscara binária (uint8 0/255) da união dos contornos, com borda suave."""
    m = np.zeros((h, w), np.uint8)
    for c in contornos:
        cv2.fillPoly(m, [np.round(c * escala).astype(np.int32)], 255, cv2.LINE_AA, shift=2)
    return m


def contorno_da_uniao(m):
    cs, _ = cv2.findContours((m > 127).astype(np.uint8), cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_NONE)
    return [c[:, 0, :].astype(np.float32) for c in cs if len(c) > 4]


def raios_flash(rng, contorno, mask_u8, comp):
    """Traços radiais curtos em volta de um balão flash (pensamento em mangá)."""
    c = contorno.mean(0)
    n = int(rng.integers(120, 400))
    idx = rng.integers(0, len(contorno), n)
    for i in idx:
        p = contorno[i]
        d = p - c
        d /= np.linalg.norm(d) + 1e-6
        L = comp * rng.uniform(0.3, 1.0)
        a = p - d * comp * 0.1
        b = p + d * L
        cv2.line(mask_u8, tuple(np.round(a * 4).astype(int)), tuple(np.round(b * 4).astype(int)), 255, 1, cv2.LINE_AA, shift=2)
