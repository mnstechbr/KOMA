#!/usr/bin/env python3
"""Reescreve em THIRD-PARTY-NOTICES as listas das bibliotecas Rust (Linux e Windows) e das bibliotecas
de fora que vão dentro das telas (`crates/telas`). Rodar depois de mudar qualquer dependência:
python3 scripts/avisos.py"""
import json, pathlib, subprocess

RAIZ = pathlib.Path(__file__).resolve().parent.parent
MARCA = "== Bibliotecas Rust =="


def usadas(alvo):
    m = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--filter-platform", alvo], cwd=RAIZ))
    pacotes = {p["id"]: p for p in m["packages"]}
    nos = {n["id"]: n for n in m["resolve"]["nodes"]}
    ws = set(m["workspace_members"])
    vistos, pilha = set(), list(ws)
    while pilha:
        i = pilha.pop()
        if i in vistos:
            continue
        vistos.add(i)
        # Só o que vai para o app: sem as dependências de teste.
        pilha += [d["pkg"] for d in nos[i]["deps"] if any(k["kind"] in (None, "build") for k in d["dep_kinds"])]
    return {(pacotes[i]["name"], pacotes[i]["version"], pacotes[i]["license"] or "?") for i in vistos - ws}


# As telas são Rust (crates/telas) e levam pedaços destas, copiados uma vez para dentro do código:
# os desenhos dos ícones (icones.rs), o leitor de PDF (public/pdf) e o CSS gerado (estilo/utilidades.css).
TELAS = {
    ("lucide (desenhos dos ícones)", "0.564.0", "ISC"),
    ("pdfjs-dist", "4.10.38", "Apache-2.0"),
    ("tailwindcss (CSS gerado)", "4.2.2", "MIT"),
    ("tw-animate-css (CSS gerado)", "1.3.3", "MIT"),
}


def trocar(texto, marca, corpo):
    """Troca a seção `marca` (até a próxima `== `) por `corpo`; acrescenta no fim se não existir."""
    antes, achou, resto = texto.partition(marca)
    if not achou:
        return f"{texto.rstrip()}\n\n{marca}\n\n{corpo}"
    fim = resto.find("\n== ")
    return f"{antes.rstrip()}\n\n{marca}\n\n{corpo}" + (resto[fim:] if fim >= 0 else "")


libs = sorted(usadas("x86_64-unknown-linux-gnu") | usadas("x86_64-pc-windows-msvc"))
telas = sorted(TELAS)
avisos = RAIZ / "THIRD-PARTY-NOTICES"
texto = trocar(avisos.read_text(), "== Bibliotecas Rust ==",
               "O app usa estas bibliotecas, cada uma sob a licença indicada (todas compatíveis com a\n"
               "GPL-3.0). Os textos das licenças acompanham o código-fonte de cada uma em crates.io.\n\n"
               + "\n".join(f"{n} {v} — {l}" for n, v, l in libs) + "\n")
texto = trocar(texto, "== Bibliotecas das telas ==",
               "As telas (pasta telas/ do pacote) levam pedaços destas bibliotecas, cada uma sob a licença\n"
               "indicada (todas compatíveis com a GPL-3.0). O texto da licença do pdf.js vai em telas/pdf/LICENSE;\n"
               "os das outras acompanham o código-fonte de cada uma em npmjs.com.\n\n"
               + "\n".join(f"{n} {v} — {l}" for n, v, l in telas) + "\n")
avisos.write_text(texto)
print(len(libs), "bibliotecas Rust,", len(telas), "das telas")
