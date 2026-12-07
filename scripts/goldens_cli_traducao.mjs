#!/usr/bin/env node
// Camada D da tradução (Claude Code e Codex): roda `runClaudeCode` e `runCodex` da versão anterior do KOMA numa
// CÓPIA temporária, com `KOMA_CLAUDE_BIN` / `KOMA_CODEX_BIN` apontando para um programa falso que
// grava argumentos, entrada, pasta e duas variáveis do ambiente, e responde por um roteiro.
// Grava os casos em `crates/koma/tests/traducao/cli.json`; o teste
// `crates/koma/tests/traducao_cli.rs` roda o Rust com o mesmo programa falso e compara.
//
// Uso: node scripts/goldens_cli_traducao.mjs [pasta da versão anterior do KOMA]
// Nunca chama o Claude Code nem o Codex de verdade: o programa falso existe antes de cada chamada,
// e a versão anterior do KOMA só procura outro quando o da variável não existe.

import { chmodSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { homedir, tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const raiz = join(dirname(fileURLToPath(import.meta.url)), '..')
const referencia = process.argv[2] || join(homedir(), '.cache/koma-rust/referencia')
const temp = join(homedir(), '.cache/koma-rust', `goldens-cli-${process.pid}`)
const destino = join(raiz, 'crates/koma/tests/traducao')

// O começo de todo programa falso (o Rust usa este mesmo texto, lido do arquivo gerado).
const GRAVA = [
  `for a in "$@"; do printf '%s\\0' "$a"; done > "$R/argv"`,
  `cat > "$R/stdin"`,
  `pwd > "$R/cwd"`,
  `printf 'ELECTRON_RUN_AS_NODE=%s\\nMAX_THINKING_TOKENS=%s\\n' "\${ELECTRON_RUN_AS_NODE-<unset>}" "\${MAX_THINKING_TOKENS-<unset>}" > "$R/env"`,
  '',
].join('\n')

function copiar() {
  mkdirSync(temp, { recursive: true })
  for (const nome of ['claude-code.ts', 'codex.ts']) {
    const fonte = readFileSync(join(referencia, 'lib/backend/kpassword', nome), 'utf8').replace(
      "import { TranslationError, type ModelProfile } from './settings'",
      "import { TranslationError } from './stub-settings.ts'",
    )
    if (!fonte.includes('./stub-settings.ts')) throw new Error(`import não trocado em ${nome}`)
    writeFileSync(join(temp, nome), fonte.replace(/: ModelProfile/g, ': { model: string }'))
  }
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
}

const PNG = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 1, 2, 250, 251]).toString('base64')
const PNG2 = Buffer.from('segunda imagem ✓').toString('base64')
const corpo = { system: 'SIS "um"\nlinha 2 é', messages: [{ role: 'user', content: '{"lines":[{"id":1,"text":"a"}]}' }, { content: 'b' }] }
const resultado = (extra) => `printf '%s' '${JSON.stringify({ type: 'result', is_error: false, result: 'ok', modelUsage: { m: {} }, ...extra })}'`
const erro = (texto, extra = {}) => `printf '%s' '${JSON.stringify({ type: 'result', is_error: true, result: texto, ...extra })}'`
// Escreve a resposta no arquivo depois de `-o` (pula os argumentos até ele).
const responde = (texto) => `while [ "$1" != "-o" ]; do shift; done; printf '%s' '${texto}' > "$2"`

const casos = [
  { provedor: 'claude-code', nome: 'texto', modelo: 'sonnet', corpo, script: resultado({}) },
  { provedor: 'claude-code', nome: 'corpo-vazio', modelo: 'opus', corpo: {}, script: resultado({ result: '' }) },
  {
    provedor: 'claude-code',
    nome: 'imagens',
    modelo: 'sonnet',
    corpo: { ...corpo, images: [PNG, PNG2] },
    script: `printf '%s\\n' '{"type":"system"}' '' '{"type":"result","is_error":false,"result":"r1"}' '{"type":"result","result":"r2"}'`,
  },
  { provedor: 'claude-code', nome: 'saida-com-erro-mas-valida', modelo: 'sonnet', corpo, script: `${resultado({})}; exit 3` },
  { provedor: 'claude-code', nome: 'login', modelo: 'sonnet', corpo, script: erro('Not logged in · Please run /login') },
  { provedor: 'claude-code', nome: 'limite', modelo: 'sonnet', corpo, script: erro('Claude AI usage LIMIT reached') },
  { provedor: 'claude-code', nome: 'status-429', modelo: 'sonnet', corpo, script: erro('boom', { api_error_status: 429 }) },
  { provedor: 'claude-code', nome: 'outro-erro', modelo: 'sonnet', corpo, script: erro('boom', { api_error_status: 500 }) },
  { provedor: 'claude-code', nome: 'nao-e-json', modelo: 'sonnet', corpo, script: `echo 'isto não é json'` },
  { provedor: 'claude-code', nome: 'json-null', modelo: 'sonnet', corpo, script: `echo null` },
  { provedor: 'claude-code', nome: 'imagens-sem-resultado', modelo: 'sonnet', corpo: { images: [PNG] }, script: `echo '{"type":"system"}'` },
  { provedor: 'claude-code', nome: 'imagens-linha-null', modelo: 'sonnet', corpo: { images: [PNG] }, script: `echo null` },
  { provedor: 'chatgpt-codex', nome: 'imagens-e-modelo-no-log', modelo: 'gpt-5', corpo: { ...corpo, images: [PNG, PNG2] }, script: `cat fala-0.png fala-1.png | base64 -w0 > "$R/fotos"; echo 'x'; echo 'model: gpt-5.2-codex' >&2; ${responde('  {"ok":1}\n ')}` },
  { provedor: 'chatgpt-codex', nome: 'modelo-do-perfil', modelo: 'gpt-5', corpo: {}, script: responde('oi') },
  { provedor: 'chatgpt-codex', nome: 'login', modelo: 'gpt-5', corpo, script: `echo 'Please LOG IN first' >&2; exit 1` },
  { provedor: 'chatgpt-codex', nome: '401', modelo: 'gpt-5', corpo, script: `echo 'HTTP 401'; exit 1` },
  { provedor: 'chatgpt-codex', nome: 'limite', modelo: 'gpt-5', corpo, script: `echo 'You hit your Usage Limit' >&2; exit 1` },
  { provedor: 'chatgpt-codex', nome: 'falhou', modelo: 'gpt-5', corpo, script: `exit 1` },
  { provedor: 'chatgpt-codex', nome: 'sem-resposta', modelo: 'gpt-5', corpo, script: `exit 0` },
  { provedor: 'chatgpt-codex', nome: 'resposta-em-branco', modelo: 'gpt-5', corpo, script: responde(' \n ') },
  { provedor: 'chatgpt-codex', nome: 'resposta-e-saida-com-erro', modelo: 'gpt-5', corpo, script: `${responde('oi')}; exit 2` },
]

const ler = (pasta, nome) => (existsSync(join(pasta, nome)) ? readFileSync(join(pasta, nome), 'utf8') : null)

copiar()
try {
  const claude = await import(pathToFileURL(join(temp, 'claude-code.ts')).href)
  const codex = await import(pathToFileURL(join(temp, 'codex.ts')).href)
  delete process.env.MAX_THINKING_TOKENS
  delete process.env.ELECTRON_RUN_AS_NODE
  const saida = []
  for (const [i, caso] of casos.entries()) {
    const pasta = join(temp, `caso-${i}`)
    mkdirSync(pasta)
    const programa = join(pasta, 'programa')
    writeFileSync(programa, `#!/bin/sh\nR='${pasta}'\n${GRAVA}${caso.script}\n`)
    chmodSync(programa, 0o755)
    const variavel = caso.provedor === 'claude-code' ? 'KOMA_CLAUDE_BIN' : 'KOMA_CODEX_BIN'
    process.env[variavel] = programa
    const body = { ...caso.corpo }
    if (body.images) body.images = body.images.map((b) => Buffer.from(b, 'base64'))
    const rodar = caso.provedor === 'claude-code' ? claude.runClaudeCode : codex.runCodex
    let resultado = null
    let erro = null
    try {
      resultado = await rodar({ model: caso.modelo }, body)
    } catch (e) {
      if (!('code' in e)) throw e
      erro = { code: e.code, message: e.message, status: e.status }
    }
    delete process.env[variavel]
    const cwd = ler(pasta, 'cwd').trim()
    // A pasta do Codex é sorteada: vira `<PASTA>`; a do Claude é a temporária do sistema.
    const trocar = (t) => (caso.provedor === 'claude-code' ? t : t.split(cwd).join('<PASTA>'))
    if (caso.provedor === 'claude-code' && cwd !== tmpdir()) throw new Error(`cwd inesperado em ${caso.nome}`)
    if (caso.provedor === 'chatgpt-codex' && existsSync(cwd)) throw new Error(`pasta do Codex ficou em ${caso.nome}`)
    saida.push({
      provedor: caso.provedor,
      nome: caso.nome,
      modelo: caso.modelo,
      corpo: caso.corpo,
      script: caso.script,
      argv: ler(pasta, 'argv').split('\0').slice(0, -1).map(trocar),
      stdin: ler(pasta, 'stdin'),
      cwd: caso.provedor === 'claude-code' ? '<TEMP>' : '<PASTA>',
      env: ler(pasta, 'env'),
      fotos: ler(pasta, 'fotos'),
      resultado,
      erro,
    })
  }
  mkdirSync(destino, { recursive: true })
  writeFileSync(join(destino, 'cli.json'), JSON.stringify({ grava: GRAVA, casos: saida }, null, 1) + '\n')
  console.log(`cli: ${saida.length} casos`)
} finally {
  rmSync(temp, { recursive: true, force: true })
}
