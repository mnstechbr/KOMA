// Liga no Electron pela porta de depuração, põe o contador de quadros em todas as telas
// e grava cada linha "[quadros] ..." na saída (o medir.py junta ao registro do app).
const { chromium } = require(process.env.PLAYWRIGHT_CORE || 'playwright-core')
const fs = require('node:fs')
const [porta, js, arq] = process.argv.slice(2)
const script = fs.readFileSync(js, 'utf8')
const out = fs.openSync(arq, 'a')
;(async () => {
  let browser
  for (let i = 0; i < 200 && !browser; i++) {
    try {
      browser = await chromium.connectOverCDP(`http://127.0.0.1:${porta}`)
    } catch {
      await new Promise((r) => setTimeout(r, 100))
    }
  }
  if (!browser) process.exit(1)
  const ligar = async (page) => {
    page.on('console', (m) => {
      const t = m.text()
      if (t.startsWith('[quadros]')) fs.writeSync(out, t + '\n')
    })
    await page.evaluate(script).catch(() => {})
  }
  for (const ctx of browser.contexts()) {
    await ctx.addInitScript(script)
    ctx.on('page', ligar)
    for (const p of ctx.pages()) await ligar(p)
  }
  browser.on('disconnected', () => process.exit(0))
})()
