#!/usr/bin/env python3
"""Compara as rotas que o Rust responde com a versão anterior do KOMA (a referência em Node, `REFERENCIA`), em
duas cópias novas da biblioteca: mesmo status, mesmo Cache-Control e mesmo corpo; depois das
escritas, mesmas linhas no banco. Por fim abre com a referência a cópia que o Rust escreveu e
confere que ela serve tudo.

Uso: python3 scripts/contrato.py [--koma target/debug/koma] [--biblioteca biblioteca-teste]
                                 [--limite N]   (N capítulos por obra; 0 = todos)
"""

import argparse
import json
import os
import re
import shutil
import sqlite3
import struct
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
import zlib
from pathlib import Path

RAIZ = Path(__file__).resolve().parent.parent
ISO = re.compile(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z")
# Sem fila automática, e o Claude Code e o Codex trocados por um programa que só falha: nenhuma
# assinatura de verdade é usada (as rotas de tradução daqui falham antes de chamar o tradutor).
SEGURO = {"KOMA_AUTOMATION_DISABLED": "1"}
TRADUCAO = "/api/local/translation"
LOTE = "/api/translate/text-batch"
DESEMPENHO = "/api/local/performance"
CELULAR = "/api/local/mobile"
NULO = object()  # corpo JSON `null` (None quer dizer sem corpo)
# Campos que dependem da medição da placa (cada lado mede a sua, ao vivo), da temperatura
# do momento ou do espaço livre do disco: trocados por "<m>" dos dois lados antes de comparar.
MASCARAS = {
    DESEMPENHO: ["gpu", "gpuSpeedup", "slowGpu", "wrongGpu", "profile", "limits", "hot", "temps"],
}


REFERENCIA = Path.home() / ".cache/koma-rust/referencia/.next/standalone"


def porta_livre() -> int:
    import socket
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Servidor:
    """`referencia=False`: `koma --servidor`. `referencia=True`: a versão anterior do KOMA (Next em Node, pasta
    `REFERENCIA`) na mesma cópia, com a sessão pedida pela rota de partida, como o Electron fazia."""

    def __init__(self, koma: Path, dados: Path, referencia: bool):
        # O trabalho de fundo mexeria no banco no meio da comparação.
        env = dict(os.environ, KOMA_DATA_DIR=str(dados), KOMA_AUTOMATION_DISABLED="1")
        env.update(SEGURO)
        self.log = open(dados.parent / f"{dados.name}.log", "w")
        if referencia:
            self._node(env)
            return
        self.p = subprocess.Popen(
            [str(koma), "--servidor"], env=env, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=self.log, text=True,
        )
        linha = self.p.stdout.readline().split()
        if len(linha) != 2:
            self.parar()
            sys.exit(f"o servidor em {dados} não abriu (veja {self.log.name})")
        self.porta, self.token = int(linha[0]), linha[1]
        self.base = f"http://127.0.0.1:{self.porta}"

    def _node(self, env):
        partida = os.urandom(16).hex()
        self.porta = porta_livre()
        self.base = f"http://127.0.0.1:{self.porta}"
        env.update(NODE_ENV="production", HOSTNAME="127.0.0.1", PORT=str(self.porta), KOMA_DESKTOP="1",
                   KOMA_BOOTSTRAP_TOKEN=partida, NEXT_TELEMETRY_DISABLED="1", SKIP_DB_BOOTSTRAP="0")
        self.p = subprocess.Popen(["node", "server.js"], cwd=REFERENCIA, env=env,
                                  stdin=subprocess.PIPE, stdout=self.log, stderr=self.log)
        for _ in range(300):
            if self.p.poll() is not None:
                break
            try:
                req = urllib.request.Request(self.base + "/api/local/bootstrap", data=b"", method="POST",
                                             headers={"x-koma-bootstrap-token": partida, "origin": self.base})
                with urllib.request.urlopen(req, timeout=2) as r:
                    self.token = json.loads(r.read())["sessionToken"]
                    return
            except (urllib.error.URLError, ConnectionError, TimeoutError):
                pass
            time.sleep(0.2)
        self.parar()
        sys.exit(f"o KOMA de referência não abriu (veja {self.log.name})")

    def pedir(self, metodo, caminho, corpo=None, sessao=True, origem=True):
        cab = {}
        if sessao:
            cab["cookie"] = f"koma-session={self.token}"
        if origem and metodo != "GET":
            cab["origin"] = self.base
        dados = None
        if isinstance(corpo, tuple):  # (content-type, bytes): envio cru
            cab["content-type"], dados = corpo
        elif corpo is not None:
            dados = b"null" if corpo is NULO else json.dumps(corpo).encode()
            cab["content-type"] = "application/json"
        req = urllib.request.Request(self.base + caminho, data=dados, method=metodo, headers=cab)
        try:
            with urllib.request.urlopen(req, timeout=120) as r:
                return r.status, r.headers.get("cache-control"), r.read()
        except urllib.error.HTTPError as e:
            return e.code, e.headers.get("cache-control"), e.read()

    def parar(self):
        if self.p.poll() is None:
            self.p.stdin.close()
            if self.p.args[0] == "node":
                self.p.terminate()
            try:
                self.p.wait(timeout=30)
            except subprocess.TimeoutExpired:
                self.p.terminate()
                self.p.wait()
        self.log.close()


def normalizar(corpo: bytes) -> str:
    """Datas de agora e a sessão de cada lado mudam; o resto tem de ser igual."""
    texto = corpo.decode("utf-8", "replace")
    return ISO.sub("<data>", texto)


def mascarar(caminho: str, corpo: bytes) -> bytes:
    campos = MASCARAS.get(caminho.split("?")[0])
    if not campos:
        return corpo
    try:
        v = json.loads(corpo)
    except ValueError:
        return corpo
    if isinstance(v, dict):
        for k in campos:
            if k in v:
                v[k] = "<m>"
        if caminho == ARMAZENAMENTO:
            mascarar_armazenamento(v)
    return json.dumps(v, ensure_ascii=False).encode()


def copiar(origem: Path, destino: Path):
    subprocess.run(["cp", "-a", "--reflink=auto", str(origem), str(destino)], check=True)
    # Sem AniList: nenhuma marcação de leitura pode chegar à conta de verdade.
    with sqlite3.connect(destino / "local.sqlite") as c:
        c.execute("DELETE FROM kv_store WHERE key LIKE 'koma:anilist%'")


def linhas(banco: Path):
    """As tabelas que estas rotas escrevem, sem as colunas de sessão."""
    c = sqlite3.connect(f"file:{banco}?mode=ro", uri=True)
    saida = {}
    for tabela in ["works", "work_chapters", "work_pages", "sections", "section_images",
                   "work_chapter_attempts", "work_chapter_cloud", "work_source_versions",
                   "work_catalog_sources", "work_source_checks"]:
        saida[tabela] = [tuple(r) for r in c.execute(f"SELECT * FROM {tabela} ORDER BY 1")]
    saida["kv_store"] = [
        (k, v, None if e is None else "vence")
        for k, v, e in c.execute("SELECT key, value, expires_at FROM kv_store ORDER BY key")
        if not k.startswith(("koma:session", "session:", "auth:"))
    ]
    c.close()
    return {t: normalizar(json.dumps(v, ensure_ascii=False).encode()) for t, v in saida.items()}


def rotas_de_leitura(banco: Path, limite: int):
    c = sqlite3.connect(f"file:{banco}?mode=ro", uri=True)
    fixas = ["/api/auth/me", "/api/local/language", "/api/local/background",
             "/api/local/translation", "/api/local/subscriptions", "/api/deepl",
             "/api/openrouter", "/api/local/anilist", "/api/local/library", "/api/local/works",
             "/api/local/works/999999", "/api/local/works/abc",
             "/api/local/works/1/chapters/999999", "/api/sections/999999/read-progress"]
    obras = [r[0] for r in c.execute("SELECT id FROM works ORDER BY id")]
    rotas = fixas + [f"/api/local/works/{o}" for o in obras]
    nuvem = {r[0] for r in c.execute("SELECT chapter_id FROM work_chapter_cloud")}
    for o in obras:
        caps = [r[0] for r in c.execute(
            "SELECT id FROM work_chapters WHERE work_id = ? ORDER BY position", (o,))
            if r[0] not in nuvem]  # capítulos na nuvem são da ponte (ela os restaura)
        if limite:
            caps = caps[:limite]
        rotas += [f"/api/local/works/{o}/chapters/{ch}" for ch in caps]
    secoes = [r[0] for r in c.execute(
        "SELECT section_id FROM work_chapters WHERE section_id IS NOT NULL ORDER BY id LIMIT 20")]
    rotas += [f"/api/sections/{s}/read-progress" for s in secoes]
    c.close()
    return rotas, obras


def escritas(banco: Path, obras):
    c = sqlite3.connect(f"file:{banco}?mode=ro", uri=True)
    o = obras[0]
    cap = c.execute("SELECT id, section_id FROM work_chapters WHERE work_id = ? "
                    "AND id NOT IN (SELECT chapter_id FROM work_chapter_cloud) "
                    "AND section_id IS NOT NULL ORDER BY position LIMIT 1", (o,)).fetchone()
    lingua = c.execute("SELECT value FROM kv_store WHERE key = 'koma:language:v1'").fetchone()
    trad = c.execute(
        "SELECT value FROM kv_store WHERE key = 'koma:translation:kpassword:v1'").fetchone()
    c.close()
    trad = json.loads(trad[0]) if trad else {"enabled": True, "consent": {}}
    google = dict(trad, translation={"provider": "google-free", "model": "google-translate",
                                     "credentialId": ""}, glossary="Baek Yang Hwi = Baek Yang-hwi")
    ui = json.loads(lingua[0]).get("ui", "pt-BR") if lingua else "pt-BR"
    # Primeiro: os ids das seções novas são previstos antes de outra escrita criar seções.
    lista = escritas_secoes(banco) + [
        ("PUT", "/api/local/language", {"ui": ui}),
        ("PUT", "/api/local/language", {"ui": "xx"}),
        ("GET", "/api/local/background?notices=1", None),
        ("PUT", "/api/local/background", {"enabled": True}),
        ("PUT", "/api/local/background", {"enabled": "sim"}),
        ("PUT", "/api/local/background", {"tray": False, "notify": True, "checkHour": 7}),
        ("PUT", "/api/local/background", {"checkHour": 25}),
        ("PUT", "/api/local/background", {"checkHour": None, "autostart": "sim"}),
        ("GET", "/api/local/background?notices=1", None),
        ("PATCH", f"/api/local/library/{o}", {"favorite": True}),
        ("PATCH", f"/api/local/works/{o}", {"action": "pause"}),
        ("PATCH", f"/api/local/works/{o}", {"action": "resume"}),
        ("PATCH", f"/api/local/works/{o}", {"action": "nada"}),
        ("POST", "/api/local/anilist", {"token": ""}),
        ("DELETE", "/api/local/anilist", None),
        # Tradução: só os caminhos que falham antes de chamar o tradutor (o fixture usa o Codex).
        ("POST", LOTE, {"texts": []}),
        ("POST", LOTE, {"texts": ["ok", "  "]}),
        ("POST", LOTE, {"texts": "ok"}),
        ("POST", LOTE, {"texts": ["x" * 5001]}),
        ("POST", LOTE, {"texts": ["ok"] * 301}),
        ("PUT", TRADUCAO, google),
        ("GET", TRADUCAO, None),
        ("PUT", TRADUCAO, {"translation": {"provider": "nada"}}),
        ("PUT", TRADUCAO, "texto"),
        ("PUT", TRADUCAO, dict(google, glossary="a" * 33000)),
        ("PUT", TRADUCAO, dict(google, enabled=False)),
        ("GET", TRADUCAO, None),
        ("POST", LOTE, {"texts": ["Olá"], "source_lang": "en", "target_lang": "pt-br"}),
    ]
    if cap:
        ch, secao = cap
        lista += [
            ("POST", f"/api/local/works/{o}/chapters/{ch}", {}),
            ("PATCH", f"/api/local/works/{o}/chapters/{ch}", {"read": False}),
            ("PUT", f"/api/sections/{secao}/read-progress", {"page": 2, "total": 10}),
            ("GET", f"/api/sections/{secao}/read-progress", None),
            ("PUT", f"/api/sections/{secao}/read-progress", {"page": 10, "total": 10, "done": True}),
            ("GET", f"/api/sections/{secao}/read-progress", None),
            ("PATCH", f"/api/local/works/{o}/chapters/{ch}", {"read": True}),
            ("PATCH", f"/api/local/works/{o}/chapters/{ch}", {"read": "sim"}),
        ]
    # Desempenho: perfil, limite de uso e etapas. O complemento CUDA saiu na fase 9 (o motor próprio usa a placa direto).
    lista += [
        ("GET", DESEMPENHO, None),
        ("PUT", DESEMPENHO, {"mode": "leve"}),
        ("PUT", DESEMPENHO, {"mode": "turbo"}),
        ("PUT", DESEMPENHO, {"mode": None}),
        ("PUT", DESEMPENHO, {"usage": 50}),
        ("PUT", DESEMPENHO, {"usage": "75"}),
        ("PUT", DESEMPENHO, {"usage": 30}),
        ("PUT", DESEMPENHO, {"guard": False}),
        ("PUT", DESEMPENHO, {"guard": "sim"}),
        ("PUT", DESEMPENHO, "texto"),
        ("PUT", DESEMPENHO, NULO),
        ("PUT", DESEMPENHO, {"mode": "auto", "usage": 100, "guard": True}),
        ("GET", DESEMPENHO, None),
        ("GET", f"{DESEMPENHO}/stages", None),
    ]
    # ------------------------------------------------------------------ celular (fase 7)
    # Ligar e desligar a visão do celular. Sem `renew`: o token novo é sorteado e o banco dos dois
    # lados deixaria de bater.
    lista += [
        ("GET", CELULAR, None),
        ("PUT", CELULAR, {"enabled": True}),
        ("GET", CELULAR, None),
        ("PUT", CELULAR, {"enabled": "sim", "renew": "sim"}),
        ("PUT", CELULAR, "texto"),
        ("PUT", CELULAR, NULO),
        ("PUT", CELULAR, {"enabled": False}),
        ("GET", CELULAR, None),
    ]
    lista.append(("DELETE", f"/api/local/works/{obras[-1]}", None))
    return lista


def png(cor: int) -> bytes:
    """PNG 1x1 de verdade, para o envio de capítulo importado."""
    def bloco(tipo, dados):
        return (struct.pack(">I", len(dados)) + tipo + dados
                + struct.pack(">I", zlib.crc32(tipo + dados)))
    return (b"\x89PNG\r\n\x1a\n" + bloco(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 0, 0, 0, 0))
            + bloco(b"IDAT", zlib.compress(bytes([0, cor]))) + bloco(b"IEND", b""))


def formulario(campos, arquivos):
    fronteira = "koma-contrato"
    partes = [f'--{fronteira}\r\ncontent-disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'.encode()
              for k, v in campos.items()]
    for nome, tipo, dados in arquivos:
        partes.append(f'--{fronteira}\r\ncontent-disposition: form-data; name="files"; '
                      f'filename="{nome}"\r\ncontent-type: {tipo}\r\n\r\n'.encode() + dados + b"\r\n")
    return (f"multipart/form-data; boundary={fronteira}",
            b"".join(partes) + f"--{fronteira}--\r\n".encode())


def escritas_secoes(banco: Path):
    """Capítulos importados: só o que não liga os modelos (envio adiado, nada reprocessado)."""
    c = sqlite3.connect(f"file:{banco}?mode=ro", uri=True)
    nova = c.execute("SELECT COALESCE((SELECT seq FROM sqlite_sequence WHERE name = 'sections'), "
                     "(SELECT MAX(id) FROM sections), 0) + 1").fetchone()[0]
    img = c.execute("SELECT section_id, id FROM section_images WHERE translated_path IS NOT NULL "
                    "ORDER BY id LIMIT 1").fetchone()
    c.close()
    S, PREF = "/api/sections", "/api/user/preferences/auto-processing"
    lista = [
        ("GET", S, None), ("GET", f"{S}?page=2&per_page=5", None),
        ("GET", f"{S}?per_page=100&page=999", None), ("GET", f"{S}?page=0", None),
        ("GET", f"{S}/abc", None), ("GET", f"{S}/999999", None), ("GET", f"{S}/999999/stats", None),
        ("GET", f"{S}/abc/stats", None), ("GET", f"{S}/999999/images/1/original/view", None),
        ("GET", f"{S}/1/images/x/original/view", None), ("GET", f"{S}/1/images/1/nada/view", None),
        ("GET", f"{S}/categories", None), ("PUT", f"{S}/categories", {}),
        ("DELETE", f"{S}/categories", None), ("PATCH", f"{S}/categories/3", {}),
        ("DELETE", f"{S}/categories/3", None), ("GET", f"{S}/categories/3/preferences", None),
        ("PUT", f"{S}/categories/3/preferences", {}), ("GET", f"{S}/1/category", None),
        ("PUT", f"{S}/1/category", {}), ("DELETE", f"{S}/1/category", None),
        ("GET", PREF, None), ("PUT", PREF, {"auto_processing_enabled": True}), ("GET", PREF, None),
        ("PUT", PREF, {"auto_processing_enabled": "sim"}), ("PUT", PREF, NULO), ("GET", PREF, None),
        ("GET", "/api/ocr-image/job", None), ("GET", "/api/ocr-image/job?job_key=%20", None),
        ("GET", "/api/ocr-image/job?job_key=local:ocr-job:x", None),
        ("POST", "/api/ocr-image/queue", {}),
        ("POST", "/api/ocr-image/queue", formulario({"file": "texto"}, [])),
        ("POST", "/api/ocr-image/queue", formulario({"outro": "x"}, [])),
        ("POST", "/api/translate/extract", {}),
        ("POST", "/api/translate/extract", ("text/plain", b"oi")),
        ("POST", f"{S}/abc/reprocess", None), ("POST", f"{S}/1.5/reprocess", None),
        ("POST", f"{S}/999999/reprocess", None), ("POST", f"{S}/999999/queue", None),
        ("DELETE", f"{S}/999999/queue", None), ("DELETE", f"{S}/999999", None),
        ("PATCH", f"{S}/abc/name", {"name": "x"}), ("PATCH", f"{S}/999999/name", {"name": "x"}),
        ("POST", S, formulario({"name": "só campos"}, [])),
        ("POST", S, formulario({"name": "  Importado  ", "source_lang": "en", "defer_processing": " ON "},
                               [("../../fora.png", "image/png", png(10)),
                                ("/etc/abs.png", "image/png", png(200))])),
        ("GET", f"{S}/{nova}", None), ("GET", f"{S}/{nova}/stats", None),
        ("GET", f"{S}/{nova}/images/1/original/view", None),
        ("PATCH", f"{S}/{nova}/name", {"name": "  "}), ("PATCH", f"{S}/{nova}/name", NULO),
        ("PATCH", f"{S}/{nova}/name", {"name": " Renomeado "}),
        ("GET", f"{S}/{nova}/ocr-overlay-state", None),
        ("PUT", f"{S}/{nova}/ocr-overlay-state", {"state": {"font_family": "manga", "density": "9"}}),
        ("PUT", f"{S}/{nova}/ocr-overlay-state", [1]),
        ("PUT", f"{S}/{nova}/ocr-overlay-state", {"global_shape": "oval"}),
        ("GET", f"{S}/{nova}/ocr-overlay-state", None),
        ("DELETE", f"{S}/{nova}/queue", None), ("GET", S, None),
        # As linhas novas guardam o caminho da cópia (rust/ ou ponte/): apagar antes de comparar.
        # O envio roda de novo sem `origin` e cria uma segunda seção (nova + 1).
        ("DELETE", f"{S}/{nova}", None), ("DELETE", f"{S}/{nova + 1}", None),
        ("GET", f"{S}/{nova}", None),
    ]
    if img:
        secao, imagem = img
        lista += [(m, f"{S}/{secao}{r}", None) for m, r in [
            ("GET", ""), ("GET", "/stats"), ("GET", f"/images/{imagem}/original/view"),
            ("GET", f"/images/{imagem}/translated/view"), ("GET", "/ocr-overlay-state")]]
    return lista


# --- Fase 7, parte E: armazenamento, relatório de erro, balões, bootstrap e health -------------
# Nada sai do computador: o rclone é um programa falso, os "dispositivos externos" são uma pasta
# temporária (KOMA_DISK_ROOTS) e o caminho do HD de verdade gravado na biblioteca é trocado por
# um que não existe. Nenhum caso aqui grava páginas (as imagens apontam para a biblioteca-teste).
ARMAZENAMENTO = "/api/local/storage"
MASCARAS["/api/local/health"] = ["instance"]  # cada servidor tem a sua
MASCARAS[ARMAZENAMENTO] = ["space"]  # espaço livre de agora
RCLONE_FALSO = """#!/bin/sh
[ "$1" = --config ] && shift 2
case "$1" in
  version) echo 'rclone v9.9 falso' ;;
  listremotes) printf 'mega:\\nkoma-gdrive:\\n' ;;
  about) echo '{"total": 10, "used": 6, "free": 4}' ;;
  *) echo 'sem rede no contrato' >&2; exit 1 ;;
esac
"""


def mascarar_armazenamento(v):
    for d in v.get("disk", {}).get("choices", []):
        d["total"] = d["free"] = "<m>"


def preparar_armazenamento(pasta: Path, copias):
    rclone = pasta / "rclone-falso"
    rclone.write_text(RCLONE_FALSO)
    rclone.chmod(0o755)
    discos = pasta / "discos"
    SEGURO.update(KOMA_RCLONE=str(rclone), KOMA_DISK_ROOTS=str(discos))
    for copia in copias:
        with sqlite3.connect(copia / "local.sqlite") as c:
            linha = c.execute("SELECT value FROM kv_store WHERE key = 'koma:storage:v1'").fetchone()
            if not linha:
                continue
            ajuste = json.loads(linha[0])
            if ajuste.get("diskPath"):
                ajuste["diskPath"] = str(pasta / "sem-disco")
            c.execute("UPDATE kv_store SET value = ? WHERE key = 'koma:storage:v1'",
                      (json.dumps(ajuste, separators=(",", ":"), ensure_ascii=False),))
    # O HD da biblioteca, de mentira: a pasta do KOMA com o marcador do mesmo código.
    if ajuste.get("diskId"):
        marcador = discos / (ajuste.get("diskLabel") or "HD") / ajuste.get("folder", "KOMA")
        marcador.mkdir(parents=True)
        (marcador / "koma-disco.json").write_text(json.dumps(
            {"format": "koma-disco/1", "id": ajuste["diskId"], "createdAt": "2026-01-01T00:00:00.000Z"}))
    else:
        discos.mkdir()


def armazenamento(banco: Path, obras):
    c = sqlite3.connect(f"file:{banco}?mode=ro", uri=True)
    pagina = c.execute(
        "SELECT p.chapter_id, p.id FROM work_pages p JOIN work_chapters w ON w.id = p.chapter_id "
        "WHERE w.work_id = ? AND p.image_id IS NOT NULL ORDER BY w.position, p.page_index LIMIT 1",
        (obras[0],)).fetchone()
    c.close()
    disco = next(iter(sorted((Path(SEGURO["KOMA_DISK_ROOTS"])).iterdir())), None)
    lista = [
        ("GET", "/api/local/health", None),
        ("POST", "/api/local/bootstrap", {}),
        ("GET", ARMAZENAMENTO, None),
        ("PUT", ARMAZENAMENTO, {"provider": "nada"}),
        ("PUT", ARMAZENAMENTO, {"cacheGb": 0.1}),
        ("PUT", ARMAZENAMENTO, {"keepChapters": 2.5}),
        ("PUT", ARMAZENAMENTO, {"folder": "../fora"}),
        ("PUT", ARMAZENAMENTO, {"provider": "gdrive"}),
        ("PUT", ARMAZENAMENTO, {"provider": "rclone", "remote": "mega:"}),
        ("PUT", ARMAZENAMENTO, {"keepChapters": 4, "cacheGb": "1.5"}),
        ("PUT", ARMAZENAMENTO, "texto"),
        ("PUT", ARMAZENAMENTO, NULO),
        ("GET", ARMAZENAMENTO, None),
        ("POST", ARMAZENAMENTO, {"action": "nada"}),
        ("POST", ARMAZENAMENTO, {}),
        ("POST", ARMAZENAMENTO, "texto"),
        ("POST", ARMAZENAMENTO, NULO),
        ("POST", ARMAZENAMENTO, {"action": "connect", "provider": "mega"}),
        ("POST", ARMAZENAMENTO, {"action": "sync"}),
        ("POST", ARMAZENAMENTO, {"action": "disk-setup", "path": "/etc"}),
        ("POST", ARMAZENAMENTO, {"action": "disk-setup", "path": 1}),
    ]
    if disco:
        lista.append(("POST", ARMAZENAMENTO, {"action": "disk-setup", "path": str(disco)}))
    if pagina:
        cap, pag = pagina
        base = f"/api/local/works/{obras[0]}/chapters/{cap}"
        lista += [
            ("POST", f"{base}/report", {"pageId": pag, "kind": "other", "note": "contrato"}),
            ("POST", f"{base}/report", {"pageId": pag, "kind": "nada"}),
            ("POST", f"{base}/report", {"pageId": pag, "kind": "other", "note": 5}),
            ("POST", f"{base}/report", {"pageId": 999999999, "kind": "other"}),
            ("POST", f"/api/local/works/{obras[0]}/chapters/999999999/report", {"pageId": pag, "kind": "other"}),
            ("PATCH", f"{base}/balloons", {}),
            ("PATCH", f"{base}/balloons", {"pageId": pag, "detId": "x", "text": "a"}),
            ("PATCH", f"{base}/balloons", {"pageId": pag, "detId": 999999, "text": "a"}),
            ("PATCH", f"{base}/balloons", {"pageId": 999999999, "detId": 0, "text": "a"}),
        ]
    lista.append(("GET", ARMAZENAMENTO, None))
    return lista


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--koma", default=str(RAIZ / "target/debug/koma"))
    a.add_argument("--biblioteca", default=str(RAIZ / "biblioteca-teste"))
    a.add_argument("--limite", type=int, default=0)
    args = a.parse_args()

    pasta = Path(tempfile.mkdtemp(prefix="contrato-", dir=Path.home() / ".cache/koma-rust"))
    falso = pasta / "assinatura-falsa"
    falso.write_text("#!/bin/sh\nexit 1\n")
    falso.chmod(0o755)
    SEGURO.update(KOMA_CLAUDE_BIN=str(falso), KOMA_CODEX_BIN=str(falso))
    rust_d, ponte_d = pasta / "rust", pasta / "ponte"
    copiar(Path(args.biblioteca), rust_d)
    copiar(Path(args.biblioteca), ponte_d)
    preparar_armazenamento(pasta, [rust_d, ponte_d])
    falhas, total = [], 0
    rust = ponte = None
    try:
        rust = Servidor(Path(args.koma), rust_d, referencia=False)
        ponte = Servidor(Path(args.koma), ponte_d, referencia=True)
        rotas, obras = rotas_de_leitura(rust_d / "local.sqlite", args.limite)

        def comparar(metodo, caminho, corpo=None, **kw):
            nonlocal total
            total += 1
            r = rust.pedir(metodo, caminho, corpo, **kw)
            p = ponte.pedir(metodo, caminho, corpo, **kw)
            rc, pc = mascarar(caminho, r[2]), mascarar(caminho, p[2])
            if (r[0], r[1]) != (p[0], p[1]) or normalizar(rc) != normalizar(pc):
                falhas.append((metodo, caminho, kw, r, p))

        t0 = time.time()
        for caminho in rotas:
            comparar("GET", caminho)
        for caminho in rotas[:12]:
            comparar("GET", caminho, sessao=False)
        print(f"leituras: {len(rotas)} rotas em {time.time() - t0:.0f} s")
        lista = escritas(rust_d / "local.sqlite", obras) + armazenamento(rust_d / "local.sqlite", obras)
        for metodo, caminho, corpo in lista:
            comparar(metodo, caminho, corpo)
            if metodo != "GET":
                comparar(metodo, caminho, corpo, origem=False)
        comparar("POST", LOTE, {"texts": ["ok"]}, sessao=False)
        _, _, salvo = rust.pedir("GET", TRADUCAO)
        time.sleep(2)  # o envio ao AniList roda depois da resposta
        lr, lp = linhas(rust_d / "local.sqlite"), linhas(ponte_d / "local.sqlite")
        for tabela in lr:
            total += 1
            if lr[tabela] != lp[tabela]:
                falhas.append(("BANCO", tabela, {}, (0, None, lr[tabela][:400].encode()),
                               (0, None, lp[tabela][:400].encode())))
    finally:
        for s in (rust, ponte):
            if s:
                s.parar()

    # A ponte sozinha reabre a cópia que o Rust escreveu.
    reaberta = Servidor(Path(args.koma), rust_d, referencia=True)
    try:
        for caminho in ["/api/local/library", "/api/local/works", "/api/local/language",
                        "/api/local/background", "/api/local/translation"]:
            total += 1
            st, _, corpo = reaberta.pedir("GET", caminho)
            if st != 200:
                falhas.append(("REABRIR", caminho, {}, (st, None, corpo), (200, None, b"")))
        # A configuração de tradução que o Rust gravou volta igual pela ponte.
        total += 1
        st, _, corpo = reaberta.pedir("GET", TRADUCAO)
        if st != 200 or json.loads(corpo)["settings"] != json.loads(salvo)["settings"]:
            falhas.append(("REABRIR", TRADUCAO, {}, (st, None, corpo), (200, None, salvo)))
    finally:
        reaberta.parar()
    erros_ponte = [linha for linha in (pasta / "rust.log").read_text().splitlines()
                   if re.search(r"\berror\b|Error:|SQLITE_", linha)]

    for metodo, caminho, kw, r, p in falhas[:40]:
        print(f"DIFERENTE {metodo} {caminho} {kw or ''}")
        print(f"  rust : {r[0]} {r[1]} {r[2][:300]!r}")
        print(f"  ponte: {p[0]} {p[1]} {p[2][:300]!r}")
    print(f"{total - len(falhas)}/{total} iguais; erros no registro da ponte reaberta: {len(erros_ponte)}")
    for linha in erros_ponte[:10]:
        print("  " + linha[:200])
    if not falhas and not erros_ponte:
        shutil.rmtree(pasta)
    else:
        print(f"cópias e registros guardados em {pasta}")
    sys.exit(1 if falhas or erros_ponte else 0)


if __name__ == "__main__":
    main()
