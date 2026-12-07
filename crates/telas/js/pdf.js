// Transforma um PDF em imagens de página, no navegador, para a tela de nova seção.
// O leitor de PDF (pdf.js, Apache-2.0) fica em /pdf/ e só carrega quando a tela pede.

let carregado = null

function pdfjs() {
  carregado ??= import('/pdf/pdf.min.mjs').then((lib) => {
    lib.GlobalWorkerOptions.workerSrc = '/pdf/pdf.worker.min.mjs'
    return lib
  })
  return carregado
}

async function abrir(arquivo) {
  const lib = await pdfjs()
  return lib.getDocument({ data: await arquivo.arrayBuffer(), disableFontFace: true, isEvalSupported: false }).promise
}

function suportaWebp() {
  const c = document.createElement('canvas')
  c.width = c.height = 2
  return c.toDataURL('image/webp', 0.8).startsWith('data:image/webp')
}

/** Uma imagem por página, na ordem; `progresso(feitas, total)` a cada página. */
export async function paginasDoPdf(arquivo, progresso) {
  const pdf = await abrir(arquivo)
  try {
    const total = pdf.numPages
    const webp = suportaWebp()
    const tipo = webp ? 'image/webp' : 'image/jpeg'
    const ext = webp ? 'webp' : 'jpg'
    const base = arquivo.name.replace(/\.pdf$/i, '')
    const primeira = (await pdf.getPage(1)).getViewport({ scale: 1 })
    // Cerca de 2 megapixels por página.
    const escala = Math.min(1.7, Math.max(1, Math.sqrt(2_000_000 / Math.max(1, primeira.width * primeira.height))))
    const canvas = document.createElement('canvas')
    const ctx = canvas.getContext('2d', { alpha: false })
    if (!ctx) throw new Error('Falha ao converter página para imagem.')
    const saida = []
    progresso(0, total)
    // shortcut: uma página por vez; paralelizar se PDFs grandes ficarem lentos.
    for (let n = 1; n <= total; n++) {
      const pagina = await pdf.getPage(n)
      const vista = pagina.getViewport({ scale: escala })
      canvas.width = vista.width
      canvas.height = vista.height
      await pagina.render({ canvasContext: ctx, viewport: vista }).promise
      pagina.cleanup()
      const blob = await new Promise((ok, falha) =>
        canvas.toBlob((b) => (b ? ok(b) : falha(new Error('Falha ao converter página para imagem.'))), tipo, webp ? 0.76 : 0.8),
      )
      saida.push(new File([blob], `${base}_p${n}.${ext}`, { type: tipo }))
      progresso(n, total)
    }
    canvas.width = canvas.height = 0
    return saida
  } finally {
    void pdf.destroy()
  }
}

/** A capa (página 1, 140 px de largura) como endereço de imagem; `null` se não der. */
export async function capaDoPdf(arquivo) {
  try {
    const pdf = await abrir(arquivo)
    try {
      const pagina = await pdf.getPage(1)
      const largura = pagina.getViewport({ scale: 1 }).width
      const vista = pagina.getViewport({ scale: Math.max(0.2, 140 / Math.max(1, largura)) })
      const canvas = document.createElement('canvas')
      const ctx = canvas.getContext('2d')
      if (!ctx) return null
      canvas.width = Math.max(1, Math.floor(vista.width))
      canvas.height = Math.max(1, Math.floor(vista.height))
      await pagina.render({ canvasContext: ctx, viewport: vista }).promise
      return canvas.toDataURL('image/jpeg', 0.8)
    } finally {
      void pdf.destroy()
    }
  } catch {
    return null
  }
}
