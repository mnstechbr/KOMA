# Dados de treino dos modelos próprios

Ferramentas em Python (GPL-3.0-or-later) que fazem páginas sintéticas de mangá, manhwa e manhua já com
as respostas certas (onde está cada balão, cada letra e como a página fica sem texto).

## Como rodar

Precisa do `uv`. Na primeira vez ele cria o ambiente sozinho (numpy, pillow, opencv, scipy, fonttools).

```sh
cd ferramentas/treino
uv run gerar.py --saida ~/.cache/koma-rust/treino/amostra --n 1000 --semente 1 --processos 6
uv run ver.py   ~/.cache/koma-rust/treino/amostra --tipo manga     # folha-manga.png com os rótulos por cima
uv run estat.py ~/.cache/koma-rust/treino/amostra --conferir 100   # distribuição + conferência dos rótulos
```

- `--mistura manga=0.45,manhwa=0.35,manhua=0.2` muda a proporção de tipos de página.
- A mesma semente gera as mesmas páginas. `--inicio` permite gerar em partes; amostra já pronta é pulada.
- Só CPU. Cerca de 1 s por página por processo.

## Formato de cada amostra

Uma pasta por página (`000000/`, `000001/`, ...):

| Arquivo | Conteúdo |
|---|---|
| `img.png` | a página com texto (cinza para P&B, RGB para colorida) |
| `limpa.png` | a mesma página sem o texto: o que o apagador deve produzir |
| `balao.png` | máscara dos balões, 0/255 (preenchimento + traço; no flash só o miolo) |
| `texto.png` | máscara do texto, 0/255: pixels das letras e do contorno, mais 1 a 2 px de folga |
| `linhas.json` | dados da página e uma entrada por linha: `poligono` (4 pontos), `texto`, `direcao` (h/v), `escrita` (latin, ja, zh_s, zh_t, ko), `onde` (balao, legenda, livre, sfx, nota, furigana), `balao` (índice ou null), `tamanho` (px) |
| `baloes.json` | uma entrada por balão: `caixa` [x0, y0, x1, y1], `tipo` (oval, retangulo, nuvem, grito, flash, legenda), `cortado`, `transparente`, `escuro` |

Na pasta de saída ficam também `FONTES.md` (lista das fontes usadas, com licença), `fontes.json` e `config.json`.

## Regras dos dados

- O treino mistura páginas sintéticas (daqui) com páginas reais das obras baixadas pelo dono, copiadas
  só para leitura em `~/.cache/koma-rust/treino/reais/`. Quem escolhe as reais é `selecionar_reais.py`.
- As 156 páginas de referência, e os capítulos delas (±2), nunca entram no treino: servem só para medir.
- Nenhum rótulo vem de modelo AGPL/GPL (yolo, comic-text-detector). Os rótulos sintéticos saem do
  próprio desenho.
- Fontes: só as já instaladas na máquina e as do KOMA, com licença SIL OFL ou Apache conferida dentro
  do arquivo. Nada é baixado. A lista fica em `FONTES.md` na pasta de saída.
- Caracteres vêm dos dicionários do PaddleOCR (Apache-2.0), com peso por frequência.
- Imagens e fontes geradas não entram no git.

## Treino do modelo de página

1. `python3 selecionar_reais.py 220`: copia até 220 páginas por obra para `~/.cache/koma-rust/treino/reais/`
   (fora as 156 de referência, seus capítulos e os dois vizinhos de cada lado).
2. `venv/bin/python -I rotular_reais.py`: grava `<página>.linhas.png`, o mapa de linhas do detector
   PaddleOCR v5 (Apache-2.0), alvo da cabeça de linhas nas páginas reais.
3. `venv/bin/python -I treinar.py --sinteticas DIR --saida DIR`: treina a rede (só conv, norma, ReLU,
   pool, upsample, concat) e grava `pagina.safetensors` com a norma dobrada na conv, pronto para o burn.

O ambiente é `~/.cache/koma-rust/treino/venv` (Python 3.12, PyTorch cu128, onnxruntime-gpu 1.23.2: a 1.32 pede CUDA 13 e cai na CPU); nada disso vai no app.
