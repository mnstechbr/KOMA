// Ligação entre o kit, a ponte e o lado nativo; não faz parte do kit entregue aos conectores.
export const nativo = globalThis.__koma
delete globalThis.__koma

export class SourceError extends Error {
  constructor(message, retryable = false, code = 'source_error') {
    super(message)
    this.retryable = retryable
    this.code = code
  }
}

// O corpo de `sourceBytes`: um Uint8Array que, como o Buffer do Node, vira texto com toString().
class Bytes extends Uint8Array {
  // shortcut: sempre UTF-8 (o único uso dos conectores); outras codificações se algum pedir.
  toString() {
    return nativo.utf8(this)
  }
}

const pendentes = new Map()
export const esperar = (pedido) => new Promise((resolve, reject) => pendentes.set(pedido, { resolve, reject }))
function tirar(pedido) {
  const pendente = pendentes.get(pedido)
  pendentes.delete(pedido)
  return pendente
}
export function resolver(pedido, bytes, mime) {
  Object.setPrototypeOf(bytes, Bytes.prototype)
  tirar(pedido)?.resolve({ bytes, mime })
}
export function rejeitar(pedido, mensagem, retentavel, codigo) {
  tirar(pedido)?.reject(new SourceError(mensagem, retentavel, codigo))
}
