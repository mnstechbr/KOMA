#!/usr/bin/env python3
"""Escreve biblioteca-teste/fixtures/translation-reference.json (spec-translation §6.1).

Lê a biblioteca de teste só para leitura (`mode=ro`) e nunca imprime as preferências guardadas.
- `paginas`: o conjunto de referência; por idioma com tradução, os 3 primeiros capítulos (por obra
  e posição) com tradução e, de cada um, as 10 primeiras páginas com falas traduzidas.
- `lotes`: para a camada B, cada checkpoint que começa no id 0 e cujas falas aparecem em ordem no
  mesmo capítulo vira um lote candidato `{work_id, language, texts, lines}`. As linhas puladas no
  meio são as metades de baixo e as marcas d'água que o lote não mandou.

Uso: python3 -I referencia.py [pasta da biblioteca de teste]
"""

import collections
import json
import os
import re
import sqlite3
import sys

PASTA = sys.argv[1] if len(sys.argv) > 1 else os.path.expanduser("~/Projetos/KOMA-Rust/biblioteca-teste")
db = sqlite3.connect(f"file:{os.path.join(PASTA, 'local.sqlite')}?mode=ro", uri=True)

linhas = db.execute(
    """SELECT c.work_id, c.id, c.language, p.id, p.image_id, i.det_id, i.ocr_text, i.translated_text
       FROM work_chapters c
       JOIN work_pages p ON p.chapter_id = c.id
       JOIN section_image_ocr_items i ON i.section_image_id = p.image_id
       ORDER BY c.work_id, c.position, p.page_index, i.id"""
).fetchall()
por_capitulo = collections.OrderedDict()
for l in linhas:
    por_capitulo.setdefault(l[1], []).append(l)

# Conjunto de referência.
paginas, capitulos_por_lingua = [], collections.Counter()
for cap, itens in por_capitulo.items():
    lingua = itens[0][2]
    if not any(i[7] for i in itens) or capitulos_por_lingua[lingua] >= 3:
        continue
    capitulos_por_lingua[lingua] += 1
    por_pagina = collections.OrderedDict()
    for i in itens:
        por_pagina.setdefault((i[3], i[4]), []).append(i)
    usadas = 0
    for (pagina, imagem), its in por_pagina.items():
        if usadas == 10 or not any(i[7] for i in its):
            continue
        usadas += 1
        paginas.append({
            "page_id": pagina, "image_id": imagem, "chapter_id": cap, "work_id": its[0][0], "language": lingua,
            "items": [{"det_id": i[5], "ocr_text": i[6], "translated_text": i[7]} for i in its],
        })


def igual(a, b):
    """Mesmo critério de `unchanged`: sem caixa e só letras e dígitos."""
    f = lambda s: re.sub(r"[^\w]|_", "", s.lower())
    return f(a) == f(b)


def casar(itens, inicio, falas):
    """Casa as falas em ordem a partir de `inicio`, pulando até 3 itens entre uma e outra."""
    textos, k = [], inicio
    for fala in falas:
        texto = fala.get("text") or ""
        for pulo in range(4):
            j = k + pulo
            if j >= len(itens):
                return None
            tt, ocr = itens[j][7], itens[j][6]
            if tt == texto or (tt == "" and texto and igual(ocr, texto)):
                textos.append(ocr.strip())
                k = j + 1
                break
        else:
            return None
    return textos


onde = collections.defaultdict(list)
for cap, itens in por_capitulo.items():
    for k, i in enumerate(itens):
        if i[7]:
            onde[i[7]].append((cap, k))

lotes, vistos = [], set()
for (resultado,) in db.execute("SELECT result_json FROM translation_checkpoints ORDER BY cache_key"):
    falas = json.loads(resultado)["lines"]
    if falas[0]["id"] != 0:
        continue  # corte do meio: o lote inteiro (com o contexto) não sai só deste checkpoint
    j, primeira = next(((n, f) for n, f in enumerate(falas) if f.get("text")), (None, None))
    if primeira is None:
        continue
    for cap, k in onde.get(primeira["text"], [])[:3]:
        itens = por_capitulo[cap]
        for inicio in range(max(0, k - j - 3), k - j + 1):
            textos = casar(itens, inicio, falas)
            if textos is None:
                continue
            marca = (cap, tuple(textos))
            if marca not in vistos:
                vistos.add(marca)
                lotes.append({"work_id": itens[0][0], "language": itens[0][2], "texts": textos,
                              "lines": [{"id": f["id"], "text": f.get("text") or ""} for f in falas]})
            break

destino = os.path.join(PASTA, "fixtures", "translation-reference.json")
os.makedirs(os.path.dirname(destino), exist_ok=True)
with open(destino, "w", encoding="utf-8") as saida:
    json.dump({"gerado_por": "crates/koma/tests/traducao/referencia.py", "paginas": paginas, "lotes": lotes},
              saida, ensure_ascii=False)
print(f"{len(paginas)} páginas em {sum(capitulos_por_lingua.values())} capítulos "
      f"({dict(capitulos_por_lingua)}), {len(lotes)} lotes candidatos -> {destino}")
