# SPDX-License-Identifier: GPL-3.0-or-later
"""Label real training pages with the PaddleOCR v5 detector (Apache-2.0).

For each page in reais/, writes <name>.linhas.png: the detector's text-line probability
map at page resolution (0..255). This is the soft target for the page model's line head.
Pre-processing matches KOMA's reader: BGR planes, ImageNet mean/std, side limit 960,
sizes rounded to multiples of 32. Tall strips are read in overlapping windows.
"""
import argparse, os, sys
from pathlib import Path
import cv2
import numpy as np
import onnxruntime as ort

MEDIA = np.array([0.485, 0.456, 0.406], np.float32)
DESVIO = np.array([0.229, 0.224, 0.225], np.float32)
LIMITE = 960


def janelas(altura, lado, sobra):
    """Top offsets of windows of height `lado` covering [0, altura) with `sobra` overlap."""
    if altura <= lado:
        return [0]
    passo = lado - sobra
    ys = list(range(0, altura - lado, passo)) + [altura - lado]
    return ys


def mapa(sessao, nome_in, rgb):
    """Probability map (float32, page size) for one RGB uint8 image."""
    h, w = rgb.shape[:2]
    esc = min(1.0, LIMITE / w)
    W = max(32, int(round(w * esc / 32)) * 32)
    lado_pg = int(LIMITE / esc)  # window height in page pixels, ~square after scaling
    saida = np.zeros((h, w), np.float32)
    for y in janelas(h, lado_pg, lado_pg // 6):
        corte = rgb[y : y + lado_pg]
        ch = corte.shape[0]
        H = max(32, int(round(ch * esc / 32)) * 32)
        x = cv2.resize(corte, (W, H), interpolation=cv2.INTER_LINEAR).astype(np.float32) / 255.0
        x = (x - MEDIA) / DESVIO
        x = x[:, :, ::-1].transpose(2, 0, 1)[None].copy()  # BGR planes; plane 0 uses MEDIA[0]
        p = sessao.run(None, {nome_in: x})[0][0, 0]
        p = cv2.resize(p, (w, ch), interpolation=cv2.INTER_LINEAR)
        np.maximum(saida[y : y + ch], p, out=saida[y : y + ch])
    return saida


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--pasta", default=os.path.expanduser("~/.cache/koma-rust/treino/reais"))
    ap.add_argument("--modelo", default=str(Path(__file__).resolve().parents[2] / "models/paddleocr_v5_det.onnx"))
    ap.add_argument("--cpu", action="store_true")
    ap.add_argument("--limite", type=int, default=0, help="only the first N pages (test)")
    a = ap.parse_args()
    if not a.cpu:
        ort.preload_dlls()  # CUDA libs from the torch wheels in this venv
    prov = ["CPUExecutionProvider"] if a.cpu else ["CUDAExecutionProvider", "CPUExecutionProvider"]
    s = ort.InferenceSession(a.modelo, providers=prov)
    print("providers:", s.get_providers(), file=sys.stderr)
    nome_in = s.get_inputs()[0].name
    nomes = sorted(n for n in os.listdir(a.pasta) if n.lower().endswith((".jpg", ".jpeg", ".png", ".webp")) and ".linhas." not in n)
    if a.limite:
        nomes = nomes[: a.limite]
    feitos = 0
    for i, n in enumerate(nomes):
        dest = os.path.join(a.pasta, os.path.splitext(n)[0] + ".linhas.png")
        if os.path.exists(dest):
            continue
        bgr = cv2.imread(os.path.join(a.pasta, n), cv2.IMREAD_COLOR)
        if bgr is None:
            print("ilegível:", n, file=sys.stderr)
            continue
        p = mapa(s, nome_in, bgr[:, :, ::-1])
        cv2.imwrite(dest, (np.clip(p, 0, 1) * 255).astype(np.uint8))
        feitos += 1
        if i % 200 == 0:
            print(f"{i}/{len(nomes)}", file=sys.stderr, flush=True)
    print("feitos:", feitos)


if __name__ == "__main__":
    main()
