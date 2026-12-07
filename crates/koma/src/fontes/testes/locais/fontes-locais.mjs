// Conectores locais do KOMA (fora do repositório). O KOMA carrega todo arquivo
// .mjs desta pasta e chama a função padrão com o kit de conectores.
export default function (kit) {
  const { html, text, hasClass, chapter, chapterNumber, ordered, pageList, allowedImage, sourceBytes, SourceError } = kit
  const { DomUtils, parseDocument } = kit.dom

  const leitorDois = {
    id: 'leitor-dois', name: 'Leitor Dois',
    work: (url) => /^https:\/\/leitor-dois\.example\/series\/[0-9A-Z]{26}(\/[A-Za-z0-9-]*)?$/.test(url),
    owns: (chapterId) => /^https:\/\/leitor-dois\.example\/chapters\/[0-9A-Z]{26}$/.test(chapterId),
    async search(query, signal) {
      const doc = await html(`https://leitor-dois.example/search/data?text=${encodeURIComponent(query)}&sort=Best%20Match&order=Descending&official=Any&display_mode=Minimal%20Display`, signal, { headers: { 'HX-Request': 'true' } })
      const results = new Map()
      for (const anchor of DomUtils.findAll((node) => node.name === 'a' && leitorDois.work(node.attribs.href || ''), doc.children)) {
        const heading = DomUtils.findOne((node) => node.name === 'h2', anchor.children) || DomUtils.findOne((node) => node.name === 'h2', anchor.parent?.children || [])
        const title = text(heading) || text(anchor)
        if (title && !results.has(anchor.attribs.href)) results.set(anchor.attribs.href, title)
      }
      return [...results].map(([url, title]) => ({ title, url }))
    },
    async chapters(url, signal) {
      const id = /\/series\/([0-9A-Z]{26})/.exec(url)?.[1]
      if (!id) throw new SourceError('Link de obra inválido para Leitor Dois.')
      const doc = await html(`https://leitor-dois.example/series/${id}/full-chapter-list`, signal, { headers: { 'HX-Request': 'true' } })
      const items = DomUtils.findAll((node) => node.name === 'a' && /^(https:\/\/leitor-dois\.example)?\/chapters\/[0-9A-Z]{26}$/.test(node.attribs.href || ''), doc.children)
        .map((anchor) => chapter(new URL(anchor.attribs.href, 'https://leitor-dois.example').href, chapterNumber(text(anchor))))
      return ordered(items, 'Leitor Dois')
    },
    async pages(chapterId, signal) {
      if (!leitorDois.owns(chapterId)) throw new SourceError('Capítulo inválido para Leitor Dois.')
      const doc = await html(`${chapterId}/images?is_prev=False&current_page=1&reading_style=long_strip`, signal, { headers: { 'HX-Request': 'true' } })
      const urls = DomUtils.findAll((node) => node.name === 'img' && /^Page \d+$/.test(node.attribs.alt || ''), doc.children)
        .map((node) => allowedImage(node.attribs.src || '', chapterId, /\.(alfa|beta|gama|delta)\.leitor-dois\.example$/, 'Leitor Dois'))
      return pageList(urls, 'Leitor Dois')
    },
  }

  const leitorTres = {
    id: 'leitor-tres', name: 'Leitor Tres',
    work: (url) => /^https:\/\/leitor-tres\.example\/manga\/\d+\/[a-z0-9-]+$/.test(url),
    owns: (chapterId) => /^https:\/\/leitor-tres\.example\/chapters\/\d+-\d+\/[a-z0-9-]+$/.test(chapterId),
    async search(query, signal) {
      const doc = await html(`https://leitor-tres.example/search?q=${encodeURIComponent(query)}`, signal)
      const results = new Map()
      for (const anchor of DomUtils.findAll((node) => node.name === 'a' && /^\/manga\/\d+\/[a-z0-9-]+$/.test(node.attribs.href || ''), doc.children)) {
        const url = `https://leitor-tres.example${anchor.attribs.href}`
        const titles = DomUtils.findAll((node) => node.name === 'div', anchor.children).map(text).filter(Boolean)
        if (!results.has(url) && titles.length) results.set(url, titles[0])
        // A segunda linha costuma trazer o título em inglês.
        if (titles[1]) results.set(`${url}#alt`, titles[1])
      }
      return [...results].map(([url, title]) => ({ title, url: url.replace(/#alt$/, '') }))
    },
    async chapters(url, signal) {
      if (!leitorTres.work(url)) throw new SourceError('Link de obra inválido para Leitor Tres.')
      const doc = await html(url, signal)
      const items = DomUtils.findAll((node) => node.name === 'a' && /^\/chapters\/\d+-\d+\/[a-z0-9-]+$/.test(node.attribs.href || ''), doc.children)
        .map((anchor) => chapter(`https://leitor-tres.example${anchor.attribs.href}`, chapterNumber(text(anchor))))
      return ordered(items, 'Leitor Tres')
    },
    async pages(chapterId, signal) {
      if (!leitorTres.owns(chapterId)) throw new SourceError('Capítulo inválido para Leitor Tres.')
      const doc = await html(chapterId, signal)
      const urls = DomUtils.findAll((node) => node.name === 'img' && hasClass(node, 'js-page'), doc.children)
        .map((node) => allowedImage(node.attribs['data-src'] || node.attribs.src || '', chapterId, /^cdn\.leitor-tres\.example$/, 'Leitor Tres'))
      return pageList(urls, 'Leitor Tres')
    },
  }

  // Manhwa em tira única (todas as imagens numa página) ou mangá paginado
  // ("2.html", "3.html"...). Imagens num CDN que exige o site como origem.
  const QUATRO_IMAGES = /^(img1\.leitor-quatro\.example|img2\.leitor-quatro\.example)$/
  const leitorQuatro = {
    id: 'leitor-quatro', name: 'Leitor Quatro',
    work: (url) => /^https:\/\/www\.leitor-quatro\.example\/manga\/[a-z0-9_]+\/$/.test(url),
    owns: (chapterId) => /^https:\/\/www\.leitor-quatro\.example\/manga\/[a-z0-9_]+\/(v[0-9a-z.]+\/)?c[0-9.]+\/$/.test(chapterId),
    async search(query, signal) {
      const doc = await html(`https://www.leitor-quatro.example/search?name=${encodeURIComponent(query)}`, signal)
      const results = new Map()
      for (const anchor of DomUtils.findAll((node) => node.name === 'a' && /^\/manga\/[a-z0-9_]+\/$/.test(node.attribs.href || '') && Boolean(node.attribs.title), doc.children)) {
        const url = `https://www.leitor-quatro.example${anchor.attribs.href}`
        if (!results.has(url)) results.set(url, anchor.attribs.title.trim())
      }
      return [...results].map(([url, title]) => ({ title, url }))
    },
    async chapters(url, signal) {
      if (!leitorQuatro.work(url)) throw new SourceError('Link de obra inválido para Leitor Quatro.')
      const doc = await html(url, signal)
      const slug = new URL(url).pathname
      const items = DomUtils.findAll((node) => node.name === 'a' && Boolean(node.attribs.href), doc.children).flatMap((anchor) => {
        const href = new URL(anchor.attribs.href, url).href
        if (!leitorQuatro.owns(href) || !new URL(href).pathname.startsWith(slug)) return []
        const number = /\/c([0-9]+(?:\.[0-9]+)?)\/$/.exec(href)?.[1]?.replace(/^0+(?=\d)/, '') || null
        return [chapter(href, number)]
      })
      return ordered(items, 'Leitor Quatro')
    },
    async pages(chapterId, signal) {
      if (!leitorQuatro.owns(chapterId)) throw new SourceError('Capítulo inválido para Leitor Quatro.')
      const page = (await sourceBytes(chapterId, false, signal)).bytes.toString('utf8')
      const doc = parseDocument(page)
      const strip = DomUtils.findAll((node) => node.name === 'img' && hasClass(node, 'image'), doc.children).map((node) => node.attribs.src || '')
      if (strip.length > 1) return pageList(strip.map((value) => allowedImage(value, chapterId, QUATRO_IMAGES, 'Leitor Quatro')), 'Leitor Quatro')
      const total = Number(/var total_pages\s*=\s*(\d+)/.exec(page)?.[1] || 0)
      if (!total || total > 400) throw new SourceError('Leitor Quatro lista este capítulo, mas não disponibilizou as páginas.', true, 'content_unavailable')
      const urls = []
      for (let index = 1; index <= total; index++) {
        const current = index === 1 ? doc : await html(`${chapterId}${index}.html`, signal)
        const image = DomUtils.findOne((node) => node.name === 'img' && node.attribs.id === 'image', current.children)
        if (!image?.attribs.src) throw new SourceError('Leitor Quatro não disponibilizou uma das páginas.', true, 'content_unavailable')
        urls.push(allowedImage(image.attribs.src, chapterId, QUATRO_IMAGES, 'Leitor Quatro'))
      }
      return pageList(urls, 'Leitor Quatro')
    },
  }

  return {
    connectors: [leitorDois, leitorTres, leitorQuatro],
    hosts: [
      { match: ['leitor-dois.example'], referer: 'https://leitor-dois.example/' },
      { match: /^[a-z0-9-]+\.(alfa|beta|gama|delta)\.leitor-dois\.example$/, referer: 'https://leitor-dois.example/' },
      { match: ['leitor-tres.example', 'cdn.leitor-tres.example'], referer: 'https://leitor-tres.example/' },
      { match: ['www.leitor-quatro.example', 'img1.leitor-quatro.example', 'img2.leitor-quatro.example'], referer: 'https://www.leitor-quatro.example/' },
    ],
  }
}
