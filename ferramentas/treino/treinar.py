# SPDX-License-Identifier: GPL-3.0-or-later
"""Train KOMA's page model: balloon mask, text mask and text-line map from one page.

Data (D-033): synthetic samples (folders with img.png, balao.png, texto.png, linhas.json)
mixed with real pages from reais/ whose only label is <name>.linhas.png (PaddleOCR det map).
Real pages teach the line head; their balloon/text heads are masked out unless a
<name>.balao.png / <name>.texto.png exists (self-training round).

The network uses only conv, batch norm, ReLU, max pool, nearest upsample and concat,
so it can be rewritten in burn with the trained weights (export: BN folded into conv).
"""
import argparse, glob, json, math, os, random, time
import cv2
import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F
from torch.utils.data import DataLoader, Dataset

cv2.setNumThreads(1)
LADO = 512
SAIDAS = ("balao", "texto", "linhas")


# ---------------------------------------------------------------- model
def cbr(ci, co):
    return nn.Sequential(nn.Conv2d(ci, co, 3, padding=1, bias=False), nn.BatchNorm2d(co), nn.ReLU(inplace=True))


class Bloco(nn.Module):
    def __init__(self, ci, co):
        super().__init__()
        self.a, self.b = cbr(ci, co), cbr(co, co)

    def forward(self, x):
        return self.b(self.a(x))


class PaginaNet(nn.Module):
    """U-Net, 5 levels (1, 1/2, 1/4, 1/8, 1/16), three 1-channel logit outputs at full size."""

    def __init__(self, c=(16, 32, 64, 128, 192)):
        super().__init__()
        self.enc = nn.ModuleList([Bloco(3, c[0])] + [Bloco(c[i - 1], c[i]) for i in range(1, len(c))])
        self.dec = nn.ModuleList([Bloco(c[i + 1] + c[i], c[i]) for i in range(len(c) - 1)])
        self.cabeca = nn.Conv2d(c[0], len(SAIDAS), 1)

    def forward(self, x):
        pulos = []
        for i, e in enumerate(self.enc):
            x = e(x if i == 0 else F.max_pool2d(x, 2))
            pulos.append(x)
        for i in reversed(range(len(self.dec))):
            x = F.interpolate(x, scale_factor=2, mode="nearest")
            x = self.dec[i](torch.cat([x, pulos[i]], 1))
        return self.cabeca(x)


# ---------------------------------------------------------------- data
def ler(p, flag=cv2.IMREAD_COLOR):
    m = cv2.imread(p, flag)
    if m is None:
        raise FileNotFoundError(p)
    return m


def mapa_linhas(linhas, h, w, encolhe=0.4):
    """DBNet-style target: each line polygon shrunk by d = A(1-r^2)/L (soft edges kept binary)."""
    alvo = np.zeros((h, w), np.uint8)
    for ln in linhas:
        pts = np.array(ln.get("poligono") or ln.get("pontos") or ln.get("caixa"), np.float32).reshape(-1, 2)
        if len(pts) == 2:  # [x1,y1],[x2,y2] box
            (x1, y1), (x2, y2) = pts
            pts = np.array([[x1, y1], [x2, y1], [x2, y2], [x1, y2]], np.float32)
        area, per = cv2.contourArea(pts), cv2.arcLength(pts, True)
        if area < 4 or per <= 0:
            continue
        d = area * (1 - encolhe**2) / per
        x0, y0 = np.floor(pts.min(0)).astype(int) - 2
        x1, y1 = np.ceil(pts.max(0)).astype(int) + 2
        m = np.zeros((y1 - y0, x1 - x0), np.uint8)
        cv2.fillPoly(m, [np.round(pts - [x0, y0]).astype(np.int32)], 1)
        dt = cv2.distanceTransform(m, cv2.DIST_L2, 3)
        sub = (dt > d).astype(np.uint8)
        ya, yb, xa, xb = max(y0, 0), min(y1, h), max(x0, 0), min(x1, w)
        if ya < yb and xa < xb:
            alvo[ya:yb, xa:xb] |= sub[ya - y0 : yb - y0, xa - x0 : xb - x0]
    return alvo


class Paginas(Dataset):
    """Item: (img 3xLxL float, alvo 3xLxL float in [0,1], peso 3 float)."""

    def __init__(self, sinteticas, reais, n, frac_real, treino=True):
        self.s, self.r, self.n, self.fr, self.treino = sinteticas, reais, n, frac_real, treino

    def __len__(self):
        return self.n

    def _sintetica(self, pasta):
        img = ler(f"{pasta}/img.png")
        h, w = img.shape[:2]
        bal = ler(f"{pasta}/balao.png", cv2.IMREAD_GRAYSCALE)
        tex = ler(f"{pasta}/texto.png", cv2.IMREAD_GRAYSCALE)
        cache = f"{pasta}/linhas.alvo.png"
        if os.path.exists(cache):
            lin = ler(cache, cv2.IMREAD_GRAYSCALE)
        else:
            d = json.load(open(f"{pasta}/linhas.json"))
            lin = mapa_linhas(d["linhas"] if isinstance(d, dict) else d, h, w) * 255
            cv2.imwrite(cache, lin)
        return img, np.stack([bal, tex, lin], -1), np.ones(3, np.float32)

    def _real(self, base):
        img = ler(base)
        raiz = os.path.splitext(base)[0]
        h, w = img.shape[:2]
        peso = np.zeros(3, np.float32)
        canais = []
        for k, nome in enumerate(SAIDAS):
            p = f"{raiz}.{nome}.png"
            if os.path.exists(p):
                canais.append(ler(p, cv2.IMREAD_GRAYSCALE))
                peso[k] = 1
            else:
                canais.append(np.zeros((h, w), np.uint8))
        return img, np.stack(canais, -1), peso

    def __getitem__(self, i):
        rng = random.Random(None if self.treino else i)
        real = self.r and rng.random() < self.fr
        fonte = rng.choice(self.r) if real else rng.choice(self.s)
        img, alvo, peso = self._real(fonte) if real else self._sintetica(fonte)
        h, w = img.shape[:2]
        # scale so the page is 600..1100 px wide (the reader's working range), never upscale >1.5x
        larg = rng.uniform(600, 1100)
        esc = min(larg / w, 1.5)
        if abs(esc - 1) > 0.02:
            img = cv2.resize(img, None, fx=esc, fy=esc, interpolation=cv2.INTER_AREA if esc < 1 else cv2.INTER_LINEAR)
            alvo = cv2.resize(alvo, (img.shape[1], img.shape[0]), interpolation=cv2.INTER_LINEAR)
            h, w = img.shape[:2]
        # pad to at least LADO, then a random crop biased toward labelled content
        ph, pw = max(0, LADO - h), max(0, LADO - w)
        if ph or pw:
            img = cv2.copyMakeBorder(img, 0, ph, 0, pw, cv2.BORDER_CONSTANT, value=(255, 255, 255))
            alvo = cv2.copyMakeBorder(alvo, 0, ph, 0, pw, cv2.BORDER_CONSTANT, value=(0, 0, 0))
            h, w = img.shape[:2]
        y, x = rng.randint(0, h - LADO), rng.randint(0, w - LADO)
        if self.treino and rng.random() < 0.7:
            ys, xs = np.nonzero(alvo[:, :, 2] > 127)
            if len(ys):
                j = rng.randrange(len(ys))
                y = min(max(ys[j] - rng.randint(0, LADO - 1), 0), h - LADO)
                x = min(max(xs[j] - rng.randint(0, LADO - 1), 0), w - LADO)
        img, alvo = img[y : y + LADO, x : x + LADO], alvo[y : y + LADO, x : x + LADO]
        if self.treino:
            if rng.random() < 0.15:  # grey pages and grey-on-colour robustness
                img = cv2.cvtColor(cv2.cvtColor(img, cv2.COLOR_BGR2GRAY), cv2.COLOR_GRAY2BGR)
            if rng.random() < 0.3:
                q = rng.randint(35, 90)
                img = cv2.imdecode(cv2.imencode(".jpg", img, [cv2.IMWRITE_JPEG_QUALITY, q])[1], cv2.IMREAD_COLOR)
            if rng.random() < 0.3:
                a, b = rng.uniform(0.75, 1.25), rng.uniform(-25, 25)
                img = np.clip(img.astype(np.float32) * a + b, 0, 255).astype(np.uint8)
        x = torch.from_numpy(img[:, :, ::-1].copy()).permute(2, 0, 1).float() / 255.0  # RGB 0..1
        t = torch.from_numpy(alvo.copy()).permute(2, 0, 1).float() / 255.0
        return x, t, torch.from_numpy(peso)


def perda(logits, alvo, peso):
    """Per head: BCE + soft dice, only over samples where the head has a label."""
    total, partes = 0.0, {}
    for k, nome in enumerate(SAIDAS):
        w = peso[:, k]
        if w.sum() == 0:
            continue
        lg, t = logits[:, k], alvo[:, k]
        bce = F.binary_cross_entropy_with_logits(lg, t, reduction="none").mean((1, 2))
        p = torch.sigmoid(lg)
        dice = 1 - (2 * (p * t).sum((1, 2)) + 1) / (p.sum((1, 2)) + t.sum((1, 2)) + 1)
        v = ((bce + dice) * w).sum() / w.sum()
        partes[nome] = v.item()
        total = total + v
    return total, partes


@torch.no_grad()
def avaliar(modelo, dl, dev):
    modelo.eval()
    inter = torch.zeros(3, device=dev)
    uniao = torch.zeros(3, device=dev)
    for x, t, w in dl:
        x, t, w = x.to(dev), t.to(dev), w.to(dev)
        with torch.autocast("cuda", dtype=torch.bfloat16, enabled=dev == "cuda"):
            p = torch.sigmoid(modelo(x).float()) > 0.5
        t = t > 0.5
        m = w[:, :, None, None] > 0
        inter += ((p & t) & m).sum((0, 2, 3)).float()
        uniao += ((p | t) & m).sum((0, 2, 3)).float()
    modelo.train()
    return {n: round((inter[k] / uniao[k].clamp(min=1)).item(), 4) for k, n in enumerate(SAIDAS)}


def exportar(modelo, caminho):
    """Weights with BN folded into each conv, as safetensors (names: enc.N.a.w / .b etc.)."""
    from safetensors.torch import save_file

    pesos = {}
    for nome, mod in modelo.named_modules():
        if isinstance(mod, nn.Sequential) and len(mod) == 3 and isinstance(mod[1], nn.BatchNorm2d):
            conv, bn = mod[0], mod[1]
            s = bn.weight / torch.sqrt(bn.running_var + bn.eps)
            pesos[f"{nome}.w"] = (conv.weight * s[:, None, None, None]).detach().float().contiguous().cpu()
            pesos[f"{nome}.b"] = (bn.bias - bn.running_mean * s).detach().float().contiguous().cpu()
    pesos["cabeca.w"] = modelo.cabeca.weight.detach().float().contiguous().cpu()
    pesos["cabeca.b"] = modelo.cabeca.bias.detach().float().contiguous().cpu()
    save_file(pesos, caminho, metadata={"saidas": ",".join(SAIDAS), "entrada": "RGB 0..1, NCHW, lado múltiplo de 16"})


def main():
    ap = argparse.ArgumentParser()
    raiz = os.path.expanduser("~/.cache/koma-rust/treino")
    ap.add_argument("--sinteticas", default=f"{raiz}/dados")
    ap.add_argument("--reais", default=f"{raiz}/reais")
    ap.add_argument("--saida", default=f"{raiz}/rodadas/r1")
    ap.add_argument("--frac-real", type=float, default=0.35)
    ap.add_argument("--passos", type=int, default=30000)
    ap.add_argument("--lote", type=int, default=12)
    ap.add_argument("--lr", type=float, default=2e-3)
    ap.add_argument("--trabalhadores", type=int, default=6)
    ap.add_argument("--continuar", default="")
    a = ap.parse_args()
    os.makedirs(a.saida, exist_ok=True)
    dev = "cuda" if torch.cuda.is_available() else "cpu"

    sint = sorted(p for p in glob.glob(f"{a.sinteticas}/*") if os.path.exists(f"{p}/baloes.json"))  # baloes.json is written last: folder complete
    rotulos = (".linhas.", ".balao.", ".texto.", ".ver.")
    reais = sorted(
        p for p in glob.glob(f"{a.reais}/*")
        if p.lower().endswith((".jpg", ".jpeg", ".png", ".webp")) and not any(r in p for r in rotulos)
        and os.path.exists(os.path.splitext(p)[0] + ".linhas.png")
    )
    random.Random(0).shuffle(sint)
    val_s, tr_s = sint[:200], sint[200:]
    print(f"sintéticas {len(tr_s)}+{len(val_s)} val, reais {len(reais)}", flush=True)

    dl = DataLoader(Paginas(tr_s, reais, a.passos * a.lote, a.frac_real), batch_size=a.lote, num_workers=a.trabalhadores, pin_memory=True, persistent_workers=True, prefetch_factor=4)
    dl_val = DataLoader(Paginas(val_s, [], 400, 0, treino=False), batch_size=a.lote, num_workers=2)

    modelo = PaginaNet().to(dev).to(memory_format=torch.channels_last)
    print("parâmetros:", sum(p.numel() for p in modelo.parameters()), flush=True)
    opt = torch.optim.AdamW(modelo.parameters(), lr=a.lr, weight_decay=1e-4)
    sched = torch.optim.lr_scheduler.OneCycleLR(opt, max_lr=a.lr, total_steps=a.passos, pct_start=0.05)
    passo0 = 0
    if a.continuar:
        ck = torch.load(a.continuar, map_location=dev)
        modelo.load_state_dict(ck["modelo"])
        opt.load_state_dict(ck["opt"]), sched.load_state_dict(ck["sched"])
        passo0 = ck["passo"]
    log = open(f"{a.saida}/log.jsonl", "a")
    t0, media = time.time(), {}
    for passo, (x, t, w) in enumerate(dl, start=passo0 + 1):
        if passo > a.passos:
            break
        x = x.to(dev, non_blocking=True).to(memory_format=torch.channels_last)
        t, w = t.to(dev, non_blocking=True), w.to(dev, non_blocking=True)
        with torch.autocast("cuda", dtype=torch.bfloat16, enabled=dev == "cuda"):
            lg = modelo(x)
        l, partes = perda(lg.float(), t, w)
        opt.zero_grad(set_to_none=True)
        l.backward()
        torch.nn.utils.clip_grad_norm_(modelo.parameters(), 5.0)
        opt.step(), sched.step()
        for k, v in partes.items():
            media[k] = 0.98 * media.get(k, v) + 0.02 * v
        if passo % 200 == 0:
            print(f"{passo}/{a.passos} {time.time() - t0:.0f}s " + " ".join(f"{k}={v:.3f}" for k, v in media.items()), flush=True)
        if passo % 2000 == 0 or passo == a.passos:
            iou = avaliar(modelo, dl_val, dev)
            print("val IoU", iou, flush=True)
            log.write(json.dumps({"passo": passo, "perda": media, "iou_val": iou, "s": round(time.time() - t0)}) + "\n")
            log.flush()
            torch.save({"modelo": modelo.state_dict(), "opt": opt.state_dict(), "sched": sched.state_dict(), "passo": passo}, f"{a.saida}/ultimo.pt")
    exportar(modelo.eval(), f"{a.saida}/pagina.safetensors")
    print("pronto:", a.saida)


if __name__ == "__main__":
    main()
