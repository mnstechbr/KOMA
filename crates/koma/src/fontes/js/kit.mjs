// O kit entregue a `default(kit)` de cada conector local: os mesmos nomes e o mesmo
// comportamento do kit da versão anterior (menos `madara`, que só as fontes do cadastro usam).
import { DomUtils, parseDocument } from 'koma:dom'
import { esperar, nativo, SourceError } from 'koma:interno'

export { SourceError }
export const dom = { DomUtils, parseDocument }

const sinal = (signal) => (signal && typeof signal.__koma === 'number' ? signal.__koma : 0)
const pares = (objeto) => Object.entries(objeto).map(([nome, valor]) => [nome, String(valor)])

export async function sourceBytes(value, image = false, signal, redirects = 0, options = {}) {
  const pedido = { post: options.method === 'POST', form: options.form ? pares(options.form) : null, cab: pares(options.headers || {}) }
  return esperar(nativo.pedir(String(value), Boolean(image), sinal(signal), JSON.stringify(pedido)))
}

export const hasClass = (node, name) => (node.attribs?.class || '').split(/\s+/).includes(name)

export const text = (node) => (node ? DomUtils.textContent(node) : '').replace(/\s+/g, ' ').trim()

export async function html(url, signal, options = {}) {
  const { bytes } = await sourceBytes(url, false, signal, 0, options)
  return parseDocument(bytes.toString('utf8'))
}

export function chapterNumber(value) {
  const achado =
    /\b(?:chapter|episode|ep|ch|cap[ií]tulo)\.?\s*(\d+(?:\.\d+)?)/i.exec(value) || /^#?\s*(\d+(?:\.\d+)?)\s*$/.exec(value.trim())
  return achado ? achado[1].replace(/^0+(?=\d)/, '') : null
}

export function chapter(sourceId, number, title = '', language = 'en') {
  const key = number ? `chapter:${number}` : `special:${sourceId}`
  return { sourceId, key, number, volume: null, title, language, position: 0, pageCount: 0 }
}

// Um por sourceId: fica a posição do primeiro e o conteúdo do último (como `new Map(pares)`).
export function ordered(chapters, label) {
  const porId = new Map()
  for (const item of chapters) porId.set(item.sourceId, item)
  const lista = [...porId.values()]
  if (!lista.length) throw new SourceError(`${label} não retornou o índice de capítulos.`, true)
  lista.sort((a, b) => Number(a.number ?? 1e9) - Number(b.number ?? 1e9))
  return lista.map((item, position) => ({ ...item, position }))
}

export function pageList(urls, label) {
  if (!urls.length || urls.length > 2000)
    throw new SourceError(`${label} lista este capítulo, mas não disponibilizou as páginas.`, true, 'content_unavailable')
  if (new Set(urls).size !== urls.length) throw new SourceError(`${label} retornou páginas repetidas.`, true)
  return urls.map((url, indice) => {
    const extensao = /\.(jpe?g|png|webp|avif)$/i.exec(new URL(url).pathname)?.[1]?.toLowerCase() || 'jpg'
    return { name: `page-${String(indice + 1).padStart(4, '0')}.${extensao}`, url }
  })
}

export function allowedImage(value, base, hosts, label) {
  const conferida = nativo.conferir(new URL(value.trim(), base).href)
  if (conferida.href === undefined) throw new SourceError(conferida.mensagem, conferida.retentavel, conferida.codigo)
  const host = new URL(conferida.href).hostname
  const permitido = typeof hosts === 'function' ? hosts(host) : hosts.test(host)
  if (!permitido) throw new SourceError(`${label} retornou uma imagem de outro serviço.`, false, 'destination_blocked')
  return conferida.href
}
