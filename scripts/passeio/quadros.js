// Conta quadros desenhados por segundo e quadros que travaram (intervalo > 1,5 quadro).
(() => {
  if (window.__kq) return
  window.__kq = 1
  let n = 0, travas = 0, pior = 0, ini = 0, ult = 0
  const f = (a) => {
    if (!ini) ini = ult = a
    const d = a - ult
    if (d > 25) travas++
    if (d > pior) pior = d
    n++
    ult = a
    if (a - ini >= 1000) {
      console.log('[quadros] ' + JSON.stringify({ t: Date.now(), n, ms: Math.round(a - ini), travas, pior: Math.round(pior) }))
      n = 0; travas = 0; pior = 0; ini = a
    }
    requestAnimationFrame(f)
  }
  requestAnimationFrame(f)
})()
