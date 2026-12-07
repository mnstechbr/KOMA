#!/usr/bin/env node
// Camada A da tradução (Google grátis e DeepL): roda `runGoogleFree` e `runDeeplFree` da versão anterior do KOMA
// numa CÓPIA temporária, com um `fetch` falso que grava cada pedido (url, método, cabeçalhos,
// corpo) e responde por um roteiro. Grava os casos em `crates/koma/tests/traducao/rede-*.json`,
// que o teste `crates/koma/tests/traducao_rede.rs` repete no Rust e compara byte a byte.
//
// Uso: node scripts/goldens_rede_traducao.mjs [pasta da versão anterior do KOMA]
// Sem rede, sem chave de verdade (a do DeepL é `test:fx`).

import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { homedir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const raiz = join(dirname(fileURLToPath(import.meta.url)), '..')
const referencia = process.argv[2] || join(homedir(), '.cache/koma-rust/referencia')
const temp = join(homedir(), '.cache/koma-rust', `goldens-rede-${process.pid}`)
const destino = join(raiz, 'crates/koma/tests/traducao')

// A cópia troca só os imports (banco, segredos e `settings` viram stubs) e zera o intervalo
// global de 1 s do Google: o intervalo só muda o tempo, não os pedidos.
function copiar() {
  mkdirSync(temp, { recursive: true })
  for (const nome of ['google-free.ts', 'deepl-free.ts']) {
    let fonte = readFileSync(join(referencia, 'lib/backend/kpassword', nome), 'utf8')
    fonte = fonte
      .replace("from '@/lib/backend/shared/database.module'", "from './stub-db.ts'")
      .replace("from '@/lib/security/secrets'", "from './stub-segredos.ts'")
      .replace("from './google-free'", "from './google-free.ts'")
      .replace("from './settings'", "from './stub-settings.ts'")
      .replace('const MIN_INTERVAL = 1000', 'const MIN_INTERVAL = 0')
    writeFileSync(join(temp, nome), fonte)
  }
  writeFileSync(join(temp, 'stub-db.ts'), 'export const db = null\n')
  writeFileSync(
    join(temp, 'stub-segredos.ts'),
    'export const decryptSecret = (v: string) => v\nexport const encryptSecret = (v: string) => v\n',
  )
  // A mesma classe do original, sem a sintaxe que o Node não remove (parâmetros `public`).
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

const corpo = (linhas, extra = {}) => ({
  messages: [{ role: 'user', content: JSON.stringify({ lines: linhas, ...extra }) }],
})
const falas = (n, f) => Array.from({ length: n }, (_, i) => ({ id: i + 1, text: f(i) }))

// Respostas: `eco` responde certo ao pedido; `{status, body}` literal; `null` é a rede que falha.
function ecoGoogle(pedido, comIdioma) {
  const q = new URLSearchParams(pedido.body).getAll('q')
  return { status: 200, body: JSON.stringify(q.map((t) => (comIdioma ? [`<pt> ${t}\r\n`, 'en'] : `<pt> ${t}`))) }
}
function ecoDeepl(pedido) {
  const { text } = JSON.parse(pedido.body)
  return { status: 200, body: JSON.stringify({ translations: text.map((t) => ({ text: ` <pt> ${t}` })) }) }
}

const BASICAS = [
  { id: 1, text: 'HELLO THERE,\nHOW ARE YOU?' },
  { id: 2, text: '  i think   so.  \n  McDONALD said "hi"... yes! ok?' },
  { id: 3, text: 'troUBlEsoME & 50% = a+b / c?d#e' },
  { id: 7, text: 'Já é tarde… “VAMOS”' },
  { id: 9, text: '这是什么？ 😀 ok' },
  { id: 4, text: 'x' },
]

const casosGoogle = [
  { nome: 'basico-auto', origem: 'auto', destino: 'pt-br', corpo: corpo(BASICAS), roteiro: ['eco-idioma'] },
  { nome: 'origem-ko-sem-idioma', origem: 'ko', destino: 'en', corpo: corpo(BASICAS.slice(0, 3)), roteiro: ['eco'] },
  { nome: 'origem-zh-hk', origem: 'zh-hk', destino: 'es-la', corpo: corpo(BASICAS.slice(4)), roteiro: ['eco'] },
  {
    nome: 'duas-mensagens',
    origem: 'en',
    destino: 'pt-br',
    corpo: { messages: [{ content: '{"lines":' }, { content: JSON.stringify(BASICAS.slice(0, 2)) + '}' }] },
    roteiro: ['eco'],
  },
  { nome: 'pacote-120-linhas', origem: 'en', destino: 'pt-br', corpo: corpo(falas(130, (i) => `line ${i}`)), roteiro: ['eco', 'eco'] },
  // 999 letras + 1 por fala: 9 cabem (8999 < 9000), a 10.ª vai para o próximo pacote.
  { nome: 'pacote-9000-letras', origem: 'en', destino: 'pt-br', corpo: corpo(falas(10, (i) => String(i % 10).repeat(999))), roteiro: ['eco', 'eco'] },
  { nome: 'fala-maior-que-o-limite', origem: 'en', destino: 'pt-br', corpo: corpo([{ id: 1, text: 'a'.repeat(9001) }, { id: 2, text: 'b' }]), roteiro: ['eco', 'eco'] },
  { nome: '429-depois-200', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 2)), roteiro: [{ status: 429, body: '' }, 'eco'] },
  { nome: 'rede-caiu-depois-200', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 2)), roteiro: [null, 'eco'] },
  {
    nome: '500-quatro-vezes',
    origem: 'en',
    destino: 'pt-br',
    corpo: corpo(BASICAS.slice(0, 1)),
    roteiro: Array(4).fill({ status: 500, body: 'x' }),
  },
  { nome: '429-quatro-vezes', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 1)), roteiro: Array(4).fill({ status: 429, body: '' }) },
  { nome: 'contagem-errada', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 2)), roteiro: [{ status: 200, body: '["um"]' }] },
  { nome: 'item-vazio', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 2)), roteiro: [{ status: 200, body: '[["um","en"],[" \\r ","en"]]' }] },
  { nome: 'objeto-solto', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 1)), roteiro: [{ status: 200, body: '"sozinho"' }] },
  { nome: 'revisao-recusada', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 1), { proposal: [{ id: 1, text: 'x' }] }), roteiro: [] },
]

const casosDeepl = [
  { nome: 'basico-auto', origem: 'auto', destino: 'pt-br', corpo: corpo(BASICAS), roteiro: ['eco'] },
  { nome: 'origem-en-destino-en', origem: 'en', destino: 'en', corpo: corpo(BASICAS.slice(0, 2)), roteiro: ['eco'] },
  { nome: 'origem-zh-hk-destino-es-la', origem: 'zh-hk', destino: 'es-la', corpo: corpo(BASICAS.slice(4)), roteiro: ['eco'] },
  { nome: 'destino-pt', origem: 'ko', destino: 'PT', corpo: corpo(BASICAS.slice(0, 1)), roteiro: ['eco'] },
  { nome: 'pacote-50-linhas', origem: 'en', destino: 'pt-br', corpo: corpo(falas(60, (i) => `line ${i}`)), roteiro: ['eco', 'eco'] },
  // 2999 letras por fala, sem o +1 do Google: 10 cabem (29990), a 11.ª vai para o próximo pacote.
  { nome: 'pacote-30000-letras', origem: 'en', destino: 'pt-br', corpo: corpo(falas(11, (i) => String(i % 10).repeat(2999))), roteiro: ['eco', 'eco'] },
  { nome: '456-franquia', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 1)), roteiro: [{ status: 456, body: '' }] },
  { nome: '429-depois-200', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 1)), roteiro: [{ status: 429, body: '' }, 'eco'] },
  { nome: '403-chave', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 1)), roteiro: [{ status: 403, body: '' }] },
  { nome: '401-chave', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 1)), roteiro: [{ status: 401, body: '' }] },
  { nome: '400-quatro-vezes', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 1)), roteiro: Array(4).fill({ status: 400, body: '' }) },
  { nome: 'rede-caiu-depois-200', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 1)), roteiro: [null, 'eco'] },
  { nome: 'sem-traducoes', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 2)), roteiro: [{ status: 200, body: '{}' }] },
  { nome: 'texto-faltando', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 2)), roteiro: [{ status: 200, body: '{"translations":[{"text":"a"},{}]}' }] },
  { nome: 'sem-chave', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 1)), roteiro: [], chave: '' },
  { nome: 'revisao-recusada', origem: 'en', destino: 'pt-br', corpo: corpo(BASICAS.slice(0, 1), { proposal: [] }), roteiro: [] },
]

async function rodar(caso, chamar, eco) {
  const roteiro = [...caso.roteiro]
  const trocas = []
  const fetcher = async (url, init) => {
    const pedido = { url, method: init.method, headers: Object.entries(init.headers), body: init.body }
    if (!roteiro.length) throw new Error(`roteiro acabou em ${caso.nome}`)
    const passo = roteiro.shift()
    const resposta =
      passo === 'eco' ? eco(pedido, false) : passo === 'eco-idioma' ? eco(pedido, true) : passo
    trocas.push({ pedido, resposta })
    if (resposta === null) throw new TypeError('fetch failed')
    return new Response(resposta.body, { status: resposta.status })
  }
  let resultado = null
  let erro = null
  try {
    resultado = await chamar(fetcher)
  } catch (e) {
    if (!('code' in e)) throw e
    erro = { code: e.code, message: e.message, status: e.status }
  }
  if (roteiro.length) throw new Error(`sobrou roteiro em ${caso.nome}`)
  return { nome: caso.nome, origem: caso.origem, destino: caso.destino, chave: caso.chave, corpo: caso.corpo, trocas, resultado, erro }
}

copiar()
try {
  const google = await import(pathToFileURL(join(temp, 'google-free.ts')).href)
  const deepl = await import(pathToFileURL(join(temp, 'deepl-free.ts')).href)
  const zero = [0, 0, 0]
  const g = []
  for (const caso of casosGoogle)
    g.push(await rodar(caso, (f) => google.runGoogleFree(caso.corpo, caso.origem, caso.destino, f, zero), ecoGoogle))
  const d = []
  for (const caso of casosDeepl) {
    caso.chave ??= 'test:fx'
    d.push(await rodar(caso, (f) => deepl.runDeeplFree(caso.corpo, caso.origem, caso.destino, f, zero, caso.chave), ecoDeepl))
  }
  mkdirSync(destino, { recursive: true })
  writeFileSync(join(destino, 'rede-google.json'), JSON.stringify(g, null, 1) + '\n')
  writeFileSync(join(destino, 'rede-deepl.json'), JSON.stringify(d, null, 1) + '\n')
  const pedidos = (l) => l.reduce((n, c) => n + c.trocas.length, 0)
  console.log(`google: ${g.length} casos, ${pedidos(g)} pedidos; deepl: ${d.length} casos, ${pedidos(d)} pedidos`)
} finally {
  rmSync(temp, { recursive: true, force: true })
}
