// Roda antes de tudo, como script. O QuickJS não tem URL nem console: os dois ficam aqui,
// apoiados no lado nativo (`__koma`), com o comportamento que os conectores usam no Node.
(function (nativo) {
  if (typeof globalThis.URL !== 'function') {
    const campos = ['href', 'origin', 'protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash']
    // shortcut: só leitura e sem searchParams; trocar por uma URL completa se um conector precisar.
    class URL {
      constructor(entrada, base) {
        const partes = nativo.url(String(entrada), base === undefined ? undefined : String(base))
        if (!partes) throw new TypeError('Invalid URL')
        campos.forEach((nome, i) => Object.defineProperty(this, nome, { value: partes[i], enumerable: true }))
      }
      toString() {
        return this.href
      }
      toJSON() {
        return this.href
      }
    }
    globalThis.URL = URL
  }
  const mostrar = (valor) => {
    if (typeof valor === 'string') return valor
    if (valor instanceof Error) return valor.message
    try {
      return JSON.stringify(valor) ?? String(valor)
    } catch {
      return String(valor)
    }
  }
  const escrever = (...valores) => nativo.log(valores.map(mostrar).join(' '))
  globalThis.console = { log: escrever, info: escrever, warn: escrever, error: escrever, debug: escrever }
})(globalThis.__koma)
