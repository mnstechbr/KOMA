#!/usr/bin/env python3
"""Abre um KOMA, faz o mesmo passeio por xdotool e mede memória, processador e abertura.

Uso: medir.py <nome> <roteiro.json|-> -- comando...
Escreve <saida>/<nome>/resultado.json e capturas.
"""
import json, os, signal, subprocess, sys, threading, time
from pathlib import Path

SAIDA = Path(os.environ.get("SAIDA", Path.home() / ".cache/koma-rust/passeio/res"))
TICK = os.sysconf("SC_CLK_TCK")
W, H = 1360, 900


def filhos():
    pais = {}
    for d in os.listdir("/proc"):
        if d.isdigit():
            try:
                with open(f"/proc/{d}/stat") as f:
                    s = f.read()
                ppid = int(s[s.rindex(")") + 2 :].split()[1])
                pais.setdefault(ppid, []).append(int(d))
            except (OSError, ValueError):
                pass
    return pais


def arvore(raiz):
    pais, fila, todos = filhos(), [raiz], []
    while fila:
        p = fila.pop()
        todos.append(p)
        fila.extend(pais.get(p, []))
    return todos


def pss_kb(pid):
    try:
        with open(f"/proc/{pid}/smaps_rollup") as f:
            for l in f:
                if l.startswith("Pss:"):
                    return int(l.split()[1])
    except OSError:
        pass
    return 0


def cpu_ticks(pid):
    try:
        with open(f"/proc/{pid}/stat") as f:
            s = f.read()
        c = s[s.rindex(")") + 2 :].split()
        return int(c[11]) + int(c[12])  # utime + stime
    except (OSError, ValueError, IndexError):
        return None


def nome(pid):
    try:
        return Path(f"/proc/{pid}/comm").read_text().strip()
    except OSError:
        return "?"


class Amostrador(threading.Thread):
    def __init__(self, raiz):
        super().__init__(daemon=True)
        self.raiz, self.parar, self.cpu, self.mem, self.marcas = raiz, False, {}, [], []
        self.nomes = {}

    def amostra(self):
        pids = arvore(self.raiz)
        total = 0
        por = {}
        for p in pids:
            t = cpu_ticks(p)
            if t is not None:
                self.cpu[p] = max(self.cpu.get(p, 0), t)
                self.nomes[p] = nome(p)
            k = pss_kb(p)
            total += k
            por[self.nomes.get(p, "?")] = por.get(self.nomes.get(p, "?"), 0) + k
        self.mem.append((time.monotonic(), total, len(pids), por))

    def run(self):
        while not self.parar:
            self.amostra()
            time.sleep(0.25)

    def cpu_s(self):
        return sum(self.cpu.values()) / TICK


def xdo(*a):
    return subprocess.run(["xdotool", *map(str, a)], capture_output=True, text=True).stdout.strip()


def captura(win, arq):
    subprocess.run(["import", "-silent", "-window", win, str(arq)], capture_output=True)


def capa(win):
    """Desvio das cores no lugar da 1ª capa: ~0 com o quadro vazio, alto com a capa desenhada."""
    r = subprocess.run(
        f"import -silent -window {win} png:- | magick - -crop 200x270+158+145 -format '%[fx:standard_deviation]' info:",
        shell=True, capture_output=True, text=True)
    try:
        return float(r.stdout.strip() or 0)
    except ValueError:
        return 0.0


def quadros(pasta, ini, fim):
    linhas = []
    for arq in ("saida.log", "quadros.log"):
        f = pasta / arq
        if f.exists():
            for l in f.read_text(errors="replace").splitlines():
                i = l.find("[quadros] ")
                if i >= 0:
                    try:
                        linhas.append(json.loads(l[i + 10 :]))
                    except ValueError:
                        pass
    sel = [q for q in linhas if ini * 1000 <= q["t"] <= fim * 1000]
    if not sel:
        return None
    n, ms = sum(q["n"] for q in sel), sum(q["ms"] for q in sel)
    return {"fps": round(n * 1000 / ms, 1), "travas": sum(q["travas"] for q in sel),
            "pior_ms": max(q["pior"] for q in sel), "segundos": len(sel)}


def main():
    nome_app, roteiro = sys.argv[1], sys.argv[2]
    cmd = sys.argv[sys.argv.index("--") + 1 :]
    pasta = SAIDA / nome_app
    pasta.mkdir(parents=True, exist_ok=True)
    passos = json.loads(Path(roteiro).read_text()) if roteiro != "-" else []

    # Mesmo ponto de partida em todas as rodadas: a biblioteca de teste volta à cópia guardada.
    if os.environ.get("BASE_DB"):
        db = Path(os.environ["KOMA_DATA_DIR"] if os.environ.get("KOMA_DATA_DIR") else Path(__file__).resolve().parents[2] / "biblioteca-teste") / "local.sqlite"
        for extra in ("-wal", "-shm"):
            Path(str(db) + extra).unlink(missing_ok=True)
        subprocess.run(["cp", "--reflink=auto", os.environ["BASE_DB"], str(db)], check=True)

    t0 = time.monotonic()
    proc = subprocess.Popen(cmd, stdout=open(pasta / "saida.log", "w"), stderr=subprocess.STDOUT)
    amo = Amostrador(proc.pid)
    amo.start()
    if os.environ.get("CDP_PORTA"):
        subprocess.Popen(["node", str(Path(__file__).with_name("cdp-quadros.cjs")), os.environ["CDP_PORTA"],
                          str(Path(__file__).with_name("quadros.js")), str(pasta / "quadros.log")])

    win = ""
    while not win and time.monotonic() - t0 < 60:
        for p in arvore(proc.pid):
            win = xdo("search", "--onlyvisible", "--pid", p).split("\n")[0]
            if win:
                break
        time.sleep(0.05)
    if not win:
        print("janela não apareceu", file=sys.stderr)
        return finalizar(proc, amo, pasta, {"erro": "sem janela"})
    t_janela = time.monotonic() - t0
    xdo("windowsize", win, W, H)
    xdo("windowmove", win, 0, 0)
    xdo("windowactivate", "--sync", win)

    # Pronto = a primeira capa da biblioteca desenhada.
    t_pronto = None
    while time.monotonic() - t0 < 90:
        if capa(win) > 0.08:
            t_pronto = time.monotonic() - t0
            break
        time.sleep(0.1)
    time.sleep(3)
    captura(win, pasta / "00-abertura.png")
    mem_abertura = amo.mem[-1][1] if amo.mem else 0
    cpu_abertura = amo.cpu_s()

    # Passeio.
    t_ini = time.monotonic()
    cpu_ini = amo.cpu_s()
    trechos, atual = {}, None
    for i, p in enumerate(passos, 1):
        tipo = p["tipo"]
        if "trecho" in p:
            if atual:
                trechos[atual][1] = time.time()
            atual = p["trecho"]
            trechos.setdefault(atual, [time.time(), None])
        if tipo == "clique":
            xdo("mousemove", "--window", win, p["x"], p["y"])
            xdo("click", "1")
        elif tipo == "rolar":
            xdo("mousemove", "--window", win, p.get("x", 680), p.get("y", 500))
            for _ in range(p["vezes"]):
                xdo("click", 4 if p["dir"] == "cima" else 5)
                time.sleep(p.get("pausa", 0.08))
        elif tipo == "tecla":
            for _ in range(p.get("vezes", 1)):
                xdo("mousemove", "--window", win, 680, 500); xdo("key", p["tecla"])
                time.sleep(p.get("pausa", 0.4))
        elif tipo == "espera":
            time.sleep(p["s"])
        elif tipo == "foto":
            captura(win, pasta / f"{i:02d}-{p['nome']}.png")
        time.sleep(p.get("depois", 0))
    t_passeio = time.monotonic() - t_ini
    if atual:
        trechos[atual][1] = time.time()
    cpu_passeio = amo.cpu_s() - cpu_ini
    time.sleep(2)
    amo.amostra()
    res = {
        "janela_s": round(t_janela, 2),
        "pronto_s": round(t_pronto, 2) if t_pronto else None,
        "mem_abertura_mb": round(mem_abertura / 1024),
        "cpu_abertura_s": round(cpu_abertura, 2),
        "passeio_s": round(t_passeio, 1),
        "cpu_passeio_s": round(cpu_passeio, 2),
        "mem_pico_mb": round(max(m[1] for m in amo.mem) / 1024),
        "mem_fim_mb": round(amo.mem[-1][1] / 1024),
        "processos_fim": amo.mem[-1][2],
        "_trechos": trechos,
        "mem_fim_por_processo_mb": {k: round(v / 1024) for k, v in sorted(amo.mem[-1][3].items(), key=lambda x: -x[1])},
    }
    return finalizar(proc, amo, pasta, res)


def finalizar(proc, amo, pasta, res):
    amo.parar = True
    res["cpu_total_s"] = round(amo.cpu_s(), 2)
    proc.send_signal(signal.SIGTERM)
    try:
        proc.wait(30)
    except subprocess.TimeoutExpired:
        res["aviso"] = "não fechou em 30 s"
    time.sleep(1)
    res["quadros"] = {k: quadros(pasta, a, b) for k, (a, b) in res.pop("_trechos", {}).items()}
    (pasta / "resultado.json").write_text(json.dumps(res, indent=2, ensure_ascii=False))
    (pasta / "memoria.json").write_text(json.dumps([(round(t, 2), k) for t, k, *_ in amo.mem]))
    print(json.dumps(res, indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
