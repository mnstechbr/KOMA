#!/bin/bash
# Mede a versão anterior do KOMA (Electron) e o KOMA em Rust no mesmo passeio, alternando, N rodadas cada.
# Precisa de: xdotool, ImageMagick, sessão X11 (ou XWayland), base/local.sqlite (cópia da biblioteca de teste)
# e PLAYWRIGHT_CORE apontando para o playwright-core (só para contar quadros no Electron).
set -u
cd "$(dirname "$0")"
N=${N:-3}
PASSEIO=${PASSEIO:-$HOME/.cache/koma-rust/passeio}
export BASE_DB=${BASE_DB:-$PASSEIO/base/local.sqlite}
ATUAL=${ATUAL:-$HOME/.local/share/koma/app/current/koma}
RUST=${RUST:-$HOME/.cache/koma-rust/target-f3/release/koma}
for i in $(seq 1 "$N"); do
  KOMA_DATA_DIR=$HOME/Projetos/KOMA-Rust/biblioteca-teste KOMA_CONFIG_DIR=$PASSEIO/cfg-atual KOMA_STATE_DIR=$PASSEIO/estado-atual \
    KOMA_AUTOMATION_DISABLED=1 CDP_PORTA=9333 timeout 220 python3 medir.py atual-$i passeio.json -- \
    "$ATUAL" --ozone-platform=x11 --remote-debugging-port=9333 >/dev/null 2>&1
  sleep 5
  GDK_BACKEND=x11 KOMA_ROTEIRO_TESTE=$PWD/quadros.js timeout 220 python3 medir.py rust-$i passeio.json -- "$RUST" >/dev/null 2>&1
  sleep 5
done
