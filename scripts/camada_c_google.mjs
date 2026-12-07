#!/usr/bin/env node
// Camada C da tradução (Google grátis AO VIVO, à mão, nunca na CI): roda `runGoogleFree` do KOMA
// atual numa CÓPIA temporária, com o `fetch` de verdade e o intervalo de 1 s, sobre 20 falas em
// inglês e 20 em coreano do conjunto de referência (um pedido por língua). Grava as falas e as
// traduções em `~/.cache/koma-rust/camada-c-google.json`. Logo depois (no mesmo minuto) rode:
//   KOMA_CAMADA_C=~/.cache/koma-rust/camada-c-google.json \
//     cargo test -p koma --lib -- --ignored google_ao_vivo --nocapture
// que faz os mesmos 2 pedidos no Rust e exige as mesmas traduções.
//
// Uso: [KOMA_BIBLIOTECA_TESTE=<pasta>] node scripts/camada_c_google.mjs [pasta da versão anterior do KOMA]

import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { homedir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const raiz = join(dirname(fileURLToPath(import.meta.url)), '..')
const referencia = process.argv[2] || join(homedir(), '.cache/koma-rust/referencia')
const temp = join(homedir(), '.cache/koma-rust', `camada-c-${process.pid}`)
const saida = join(homedir(), '.cache/koma-rust/camada-c-google.json')
const conjunto = join(
  process.env.KOMA_BIBLIOTECA_TESTE || join(raiz, 'biblioteca-teste'),
  'fixtures/translation-reference.json',
)

mkdirSync(temp, { recursive: true })
const fonte = readFileSync(join(referencia, 'lib/backend/kpassword/google-free.ts'), 'utf8').replace(
  "from './settings'",
  "from './stub-settings.ts'",
)
if (!fonte.includes('./stub-settings.ts')) throw new Error('import não trocado')
writeFileSync(join(temp, 'google-free.ts'), fonte)
writeFileSync(
  join(temp, 'stub-settings.ts'),
  [
    'export class TranslationError extends Error {',
    '  code: string',
    '  status: number',
    '  constructor(code: string, message: string, status = 400) {',
    '    super(message)',
    '    this.code = code',
    '    this.status = status',
    '  }',
    '}',
    '',
  ].join('\n'),
)

// 20 falas por língua, das primeiras páginas: o texto lido e a tradução guardada no fixture.
const paginas = JSON.parse(readFileSync(conjunto, 'utf8')).paginas
function amostra(lingua) {
  const itens = paginas
    .filter((p) => p.language === lingua)
    .flatMap((p) => p.items)
    .filter((i) => i.ocr_text.trim() && i.translated_text.trim())
    .slice(0, 20)
  if (itens.length < 20) throw new Error(`poucas falas em ${lingua}`)
  return itens
}

try {
  const { runGoogleFree } = await import(pathToFileURL(join(temp, 'google-free.ts')).href)
  const casos = []
  for (const origem of ['en', 'ko']) {
    const itens = amostra(origem)
    const linhas = itens.map((i, id) => ({ id, text: i.ocr_text }))
    const corpo = { messages: [{ role: 'user', content: JSON.stringify({ lines: linhas }) }] }
    const r = await runGoogleFree(corpo, origem, 'pt-br')
    const traducoes = JSON.parse(r.choices[0].message.content).translations
    casos.push({ origem, destino: 'pt-br', corpo, traducoes, fixture: itens.map((i) => i.translated_text) })
    console.log(`${origem}: ${traducoes.length} falas`)
  }
  writeFileSync(saida, JSON.stringify({ feito_em: Date.now(), casos }, null, 1) + '\n')
  console.log(saida)
} finally {
  rmSync(temp, { recursive: true, force: true })
}
