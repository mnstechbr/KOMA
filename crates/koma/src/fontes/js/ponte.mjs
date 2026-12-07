// O que o lado nativo chama: carregar o arquivo, chamar um método de um conector e
// testar `work`/`owns`. Os resultados voltam por `nativo.fim(n, ok, json)`.
import * as kit from 'koma:kit'
import { nativo, SourceError } from 'koma:interno'

let conectores = []

// Como a regra será conferida: RegExp com `.test`, o resto com `.includes(host)`.
function regra(rule) {
  const referer = typeof rule.referer === 'string' ? rule.referer : null
  const match = rule.match
  if (match instanceof RegExp) return { re: [match.source, match.flags], referer }
  if (Array.isArray(match)) return { lista: match.filter((host) => typeof host === 'string'), referer }
  if (typeof match === 'string') return { parte: match, referer }
  return { nada: true, referer }
}

// Mesma sequência da versão anterior: regras já vistas ficam valendo e conectores já
// aceitos continuam aceitos mesmo se algo falhar depois deles.
export async function carregar(avaliado, modulo) {
  const regras = []
  const aceitos = []
  let erro = null
  try {
    await avaliado
    const result = await modulo.default?.(kit)
    for (const [, rule] of (result?.hosts || []).entries()) regras.push(regra(rule))
    for (const connector of result?.connectors || [])
      if (connector && typeof connector.id === 'string' && typeof connector.owns === 'function')
        aceitos.push({ ...connector, official: false })
  } catch (error) {
    erro = error instanceof Error ? error.message : 'erro'
  }
  conectores = aceitos
  const lista = aceitos.map((c) => ({ id: c.id, nome: String(c.name), ficha: typeof c.about === 'function' }))
  nativo.fim(0, true, JSON.stringify({ regras, erro, conectores: lista }))
}

function falha(error) {
  if (error instanceof SourceError)
    return { fonte: [String(error.message), Boolean(error.retryable), String(error.code)] }
  return { outro: error instanceof Error ? String(error.message) : String(error) }
}

function terminar(n, ok, valor) {
  let json
  try {
    json = JSON.stringify(valor) ?? 'null'
  } catch (error) {
    ok = false
    json = JSON.stringify(falha(error))
  }
  nativo.fim(n, ok, json)
}

export function chamar(n, indice, metodo, valor, conhecidos) {
  const conector = conectores[indice]
  const signal = {
    __koma: n,
    get aborted() {
      return nativo.cancelado(n)
    },
    throwIfAborted() {
      if (this.aborted) throw new SourceError('Processamento pausado.', false, 'paused')
    },
    addEventListener() {},
    removeEventListener() {},
  }
  let resultado
  try {
    resultado =
      metodo === 'chapters' ? conector.chapters(valor, signal, new Set(conhecidos)) : conector[metodo](valor, signal)
  } catch (error) {
    resultado = Promise.reject(error)
  }
  Promise.resolve(resultado).then(
    (valor) => terminar(n, true, valor),
    (error) => terminar(n, false, falha(error)),
  )
}

export function testar(indice, metodo, valor) {
  try {
    return Boolean(conectores[indice][metodo](valor))
  } catch {
    return false
  }
}
