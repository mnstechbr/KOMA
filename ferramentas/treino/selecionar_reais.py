# SPDX-License-Identifier: GPL-3.0-or-later
"""Pick real training pages from the owner's library (read-only) and copy them.

Excludes the 156 reference pages, their chapters and the two chapters on each side
(D-033). Caps pages per work so no single series dominates.
"""
import glob, json, os, random, shutil, sqlite3, sys

CACHE = os.path.expanduser("~/.cache/koma-rust")
OUT = os.path.join(CACHE, "treino/reais")
POR_OBRA = int(sys.argv[1]) if len(sys.argv) > 1 else 220
random.seed(7)

ref_ids = set()
for m in glob.glob(f"{CACHE}/bench/chapters/*/manifest.json") + [f"{CACHE}/f6/ref/dificeis-paginas/manifest.json"]:
    ref_ids |= {p["imageId"] for p in json.load(open(m))["pages"]}
assert len(ref_ids) == 156, len(ref_ids)

db = sqlite3.connect("file:" + os.path.expanduser("~/.local/share/koma/library/local.sqlite") + "?mode=ro", uri=True)
q = ",".join(map(str, ref_ids))
ref_secs = {r[0] for r in db.execute(f"select distinct section_id from section_images where id in ({q})")}

# chapters per work in reading order; block reference chapters and +-2 neighbours
proibidas = set()
capitulos = {}
for work, sec, pos in db.execute("select work_id, section_id, position from work_chapters where section_id is not null order by work_id, position"):
    capitulos.setdefault(work, []).append(sec)
for work, secs in capitulos.items():
    for i, s in enumerate(secs):
        if s in ref_secs:
            proibidas.update(secs[max(0, i - 2): i + 3])

lista = []
for work, secs in capitulos.items():
    livres = [s for s in secs if s not in proibidas]
    if not livres:
        continue
    imgs = []
    for s in livres:
        imgs += db.execute("select id, section_id, original_path from section_images where section_id=? order by order_index", (s,)).fetchall()
    imgs = [i for i in imgs if i[0] not in ref_ids and os.path.isfile(i[2])]
    random.shuffle(imgs)
    lista += [(work,) + i for i in imgs[:POR_OBRA]]

os.makedirs(OUT, exist_ok=True)
indice = []
for work, img, sec, path in lista:
    ext = os.path.splitext(path)[1].lower()
    nome = f"w{work:03d}_s{sec}_i{img}{ext}"
    dest = os.path.join(OUT, nome)
    if not os.path.exists(dest):
        shutil.copyfile(path, dest)
    indice.append({"arquivo": nome, "obra": work, "secao": sec, "imagem": img})
json.dump({"proibidas": sorted(proibidas), "paginas": indice}, open(os.path.join(OUT, "indice.json"), "w"), indent=1)
assert not ref_ids & {p["imagem"] for p in indice}
assert not ref_secs & {p["secao"] for p in indice}
print(len(indice), "páginas de", len({p["obra"] for p in indice}), "obras;", len(proibidas), "capítulos fora")
