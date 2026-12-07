//! Ordenação do jeito do V8 (`Array.prototype.sort`, TimSort) e o que depende dela: grupos das
//! janelas de tiras longas (§11), falas repetidas (§12.1) e ordem de leitura (§12.2, §A.3).

use super::filtros::{
    Retangulo, iou_linha, letras_numeros, max_lista, min_js, min_lista, ou_js, overlap_ratio,
};
use super::promo::propaganda;
use super::saida::Deteccao;

// ---------- TimSort do V8 (src/third_party/v8/builtins/array-sort.tq) ----------

const MIN_GALOPE: usize = 7;

/// `array.sort(cmp)` do V8: TimSort estável, com a mesma sequência de comparações. Um resultado
/// NaN do comparador conta como 0, como no V8. Serve também a comparadores não transitivos.
pub fn ordenar_js<T>(v: &mut Vec<T>, mut cmp: impl FnMut(&T, &T) -> f64) {
    if v.len() < 2 {
        return;
    }
    let mut ordem: Vec<usize> = (0..v.len()).collect();
    {
        let itens: &[T] = v;
        let mut c = |a: usize, b: usize| {
            let r = cmp(&itens[a], &itens[b]);
            if r.is_nan() { 0.0 } else { r }
        };
        let mut s = Estado {
            w: &mut ordem,
            corridas: Vec::new(),
            min_galope: MIN_GALOPE,
        };
        s.ordenar(&mut c);
    }
    let mut itens: Vec<Option<T>> = v.drain(..).map(Some).collect();
    v.extend(
        ordem
            .into_iter()
            .map(|i| itens[i].take().expect("índice repetido")),
    );
}

struct Estado<'a> {
    w: &'a mut [usize],
    corridas: Vec<(usize, usize)>,
    min_galope: usize,
}

type Cmp<'c> = dyn FnMut(usize, usize) -> f64 + 'c;

impl Estado<'_> {
    fn ordenar(&mut self, c: &mut Cmp<'_>) {
        let n = self.w.len();
        let mut resto = n;
        let mut baixo = 0;
        let min_corrida = {
            let (mut m, mut r) = (n, 0);
            while m >= 64 {
                r |= m & 1;
                m >>= 1;
            }
            m + r
        };
        while resto != 0 {
            let mut corrida = self.contar_corrida(c, baixo, baixo + resto);
            if corrida < min_corrida {
                let forcada = min_corrida.min(resto);
                self.insercao_binaria(c, baixo, baixo + corrida, baixo + forcada);
                corrida = forcada;
            }
            self.corridas.push((baixo, corrida));
            self.juntar_quando_preciso(c);
            baixo += corrida;
            resto -= corrida;
        }
        while self.corridas.len() > 1 {
            let mut i = self.corridas.len() - 2;
            if i > 0 && self.corridas[i - 1].1 < self.corridas[i + 1].1 {
                i -= 1;
            }
            self.juntar_em(c, i);
        }
    }

    fn contar_corrida(&mut self, c: &mut Cmp<'_>, inicio: usize, fim: usize) -> usize {
        let baixo = inicio + 1;
        if baixo == fim {
            return 1;
        }
        let mut corrida = 2;
        let desc = c(self.w[baixo], self.w[baixo - 1]) < 0.0;
        let mut anterior = self.w[baixo];
        for &atual in &self.w[baixo + 1..fim] {
            let ordem = c(atual, anterior);
            let quebra = if desc { ordem >= 0.0 } else { ordem < 0.0 };
            if quebra {
                break;
            }
            anterior = atual;
            corrida += 1;
        }
        if desc {
            self.w[inicio..inicio + corrida].reverse();
        }
        corrida
    }

    fn insercao_binaria(&mut self, c: &mut Cmp<'_>, baixo: usize, inicio: usize, alto: usize) {
        let mut i = if baixo == inicio { inicio + 1 } else { inicio };
        while i < alto {
            let (mut esq, mut dir) = (baixo, i);
            let pivo = self.w[i];
            while esq < dir {
                let meio = esq + ((dir - esq) >> 1);
                if c(pivo, self.w[meio]) < 0.0 {
                    dir = meio;
                } else {
                    esq = meio + 1;
                }
            }
            self.w.copy_within(esq..i, esq + 1);
            self.w[esq] = pivo;
            i += 1;
        }
    }

    fn invariante(&self, n: usize) -> bool {
        n < 2 || self.corridas[n - 2].1 > self.corridas[n - 1].1 + self.corridas[n].1
    }

    fn juntar_quando_preciso(&mut self, c: &mut Cmp<'_>) {
        while self.corridas.len() > 1 {
            let mut n = self.corridas.len() - 2;
            if !self.invariante(n + 1) || !self.invariante(n) {
                if self.corridas[n - 1].1 < self.corridas[n + 1].1 {
                    n -= 1;
                }
                self.juntar_em(c, n);
            } else if self.corridas[n].1 <= self.corridas[n + 1].1 {
                self.juntar_em(c, n);
            } else {
                break;
            }
        }
    }

    fn juntar_em(&mut self, c: &mut Cmp<'_>, i: usize) {
        let (mut base_a, mut len_a) = self.corridas[i];
        let (base_b, mut len_b) = self.corridas[i + 1];
        self.corridas[i].1 = len_a + len_b;
        self.corridas.remove(i + 1);
        let chave = self.w[base_b];
        let k = galope_direita(c, self.w, chave, base_a, len_a, 0);
        base_a += k;
        len_a -= k;
        if len_a == 0 {
            return;
        }
        let chave = self.w[base_a + len_a - 1];
        len_b = galope_esquerda(c, self.w, chave, base_b, len_b, len_b - 1);
        if len_b == 0 {
            return;
        }
        if len_a <= len_b {
            self.juntar_baixo(c, base_a, len_a, base_b, len_b);
        } else {
            self.juntar_alto(c, base_a, len_a, base_b, len_b);
        }
    }

    fn juntar_baixo(
        &mut self,
        c: &mut Cmp<'_>,
        base_a: usize,
        mut len_a: usize,
        base_b: usize,
        mut len_b: usize,
    ) {
        let w = &mut *self.w;
        let temp: Vec<usize> = w[base_a..base_a + len_a].to_vec();
        let (mut dest, mut ct, mut cb) = (base_a, 0usize, base_b);
        w[dest] = w[cb];
        dest += 1;
        cb += 1;
        // Os rótulos `Succeed` (false) e `CopyB` (true) do V8.
        let copia_b = 'merge: {
            len_b -= 1;
            if len_b == 0 {
                break 'merge false;
            }
            if len_a == 1 {
                break 'merge true;
            }
            let mut min_galope = self.min_galope;
            loop {
                let (mut vitorias_a, mut vitorias_b) = (0usize, 0usize);
                loop {
                    if c(w[cb], temp[ct]) < 0.0 {
                        w[dest] = w[cb];
                        dest += 1;
                        cb += 1;
                        vitorias_b += 1;
                        len_b -= 1;
                        vitorias_a = 0;
                        if len_b == 0 {
                            break 'merge false;
                        }
                        if vitorias_b >= min_galope {
                            break;
                        }
                    } else {
                        w[dest] = temp[ct];
                        dest += 1;
                        ct += 1;
                        vitorias_a += 1;
                        len_a -= 1;
                        vitorias_b = 0;
                        if len_a == 1 {
                            break 'merge true;
                        }
                        if vitorias_a >= min_galope {
                            break;
                        }
                    }
                }
                min_galope += 1;
                let mut primeira = true;
                while vitorias_a >= MIN_GALOPE || vitorias_b >= MIN_GALOPE || primeira {
                    primeira = false;
                    min_galope = min_galope.saturating_sub(1).max(1);
                    self.min_galope = min_galope;
                    vitorias_a = galope_direita(c, &temp, w[cb], ct, len_a, 0);
                    if vitorias_a > 0 {
                        w[dest..dest + vitorias_a].copy_from_slice(&temp[ct..ct + vitorias_a]);
                        dest += vitorias_a;
                        ct += vitorias_a;
                        len_a -= vitorias_a;
                        if len_a == 1 {
                            break 'merge true;
                        }
                        if len_a == 0 {
                            break 'merge false;
                        }
                    }
                    w[dest] = w[cb];
                    dest += 1;
                    cb += 1;
                    len_b -= 1;
                    if len_b == 0 {
                        break 'merge false;
                    }
                    vitorias_b = galope_esquerda(c, w, temp[ct], cb, len_b, 0);
                    if vitorias_b > 0 {
                        w.copy_within(cb..cb + vitorias_b, dest);
                        dest += vitorias_b;
                        cb += vitorias_b;
                        len_b -= vitorias_b;
                        if len_b == 0 {
                            break 'merge false;
                        }
                    }
                    w[dest] = temp[ct];
                    dest += 1;
                    ct += 1;
                    len_a -= 1;
                    if len_a == 1 {
                        break 'merge true;
                    }
                }
                min_galope += 1;
                self.min_galope = min_galope;
            }
        };
        if copia_b {
            w.copy_within(cb..cb + len_b, dest);
            w[dest + len_b] = temp[ct];
        } else if len_a > 0 {
            w[dest..dest + len_a].copy_from_slice(&temp[ct..ct + len_a]);
        }
    }

    fn juntar_alto(
        &mut self,
        c: &mut Cmp<'_>,
        base_a: usize,
        mut len_a: usize,
        base_b: usize,
        mut len_b: usize,
    ) {
        let w = &mut *self.w;
        let temp: Vec<usize> = w[base_b..base_b + len_b].to_vec();
        // Cursores com sinal: no V8 eles podem parar uma posição antes do começo.
        let mut dest = (base_b + len_b - 1) as isize;
        let mut ct = len_b as isize - 1;
        let mut ca = (base_a + len_a - 1) as isize;
        let u = |i: isize| i as usize;
        w[u(dest)] = w[u(ca)];
        dest -= 1;
        ca -= 1;
        // Os rótulos `Succeed` (false) e `CopyA` (true) do V8.
        let copia_a = 'merge: {
            len_a -= 1;
            if len_a == 0 {
                break 'merge false;
            }
            if len_b == 1 {
                break 'merge true;
            }
            let mut min_galope = self.min_galope;
            loop {
                let (mut vitorias_a, mut vitorias_b) = (0usize, 0usize);
                loop {
                    if c(temp[u(ct)], w[u(ca)]) < 0.0 {
                        w[u(dest)] = w[u(ca)];
                        dest -= 1;
                        ca -= 1;
                        vitorias_a += 1;
                        len_a -= 1;
                        vitorias_b = 0;
                        if len_a == 0 {
                            break 'merge false;
                        }
                        if vitorias_a >= min_galope {
                            break;
                        }
                    } else {
                        w[u(dest)] = temp[u(ct)];
                        dest -= 1;
                        ct -= 1;
                        vitorias_b += 1;
                        len_b -= 1;
                        vitorias_a = 0;
                        if len_b == 1 {
                            break 'merge true;
                        }
                        if vitorias_b >= min_galope {
                            break;
                        }
                    }
                }
                min_galope += 1;
                let mut primeira = true;
                while vitorias_a >= MIN_GALOPE || vitorias_b >= MIN_GALOPE || primeira {
                    primeira = false;
                    min_galope = min_galope.saturating_sub(1).max(1);
                    self.min_galope = min_galope;
                    let k = galope_direita(c, w, temp[u(ct)], base_a, len_a, len_a - 1);
                    vitorias_a = len_a - k;
                    if vitorias_a > 0 {
                        dest -= vitorias_a as isize;
                        ca -= vitorias_a as isize;
                        w.copy_within(u(ca + 1)..u(ca + 1) + vitorias_a, u(dest + 1));
                        len_a -= vitorias_a;
                        if len_a == 0 {
                            break 'merge false;
                        }
                    }
                    w[u(dest)] = temp[u(ct)];
                    dest -= 1;
                    ct -= 1;
                    len_b -= 1;
                    if len_b == 1 {
                        break 'merge true;
                    }
                    let k = galope_esquerda(c, &temp, w[u(ca)], 0, len_b, len_b - 1);
                    vitorias_b = len_b - k;
                    if vitorias_b > 0 {
                        dest -= vitorias_b as isize;
                        ct -= vitorias_b as isize;
                        let (d, t) = (u(dest + 1), u(ct + 1));
                        w[d..d + vitorias_b].copy_from_slice(&temp[t..t + vitorias_b]);
                        len_b -= vitorias_b;
                        if len_b == 1 {
                            break 'merge true;
                        }
                        if len_b == 0 {
                            break 'merge false;
                        }
                    }
                    w[u(dest)] = w[u(ca)];
                    dest -= 1;
                    ca -= 1;
                    len_a -= 1;
                    if len_a == 0 {
                        break 'merge false;
                    }
                }
                min_galope += 1;
                self.min_galope = min_galope;
            }
        };
        if copia_a {
            dest -= len_a as isize;
            ca -= len_a as isize;
            w.copy_within(u(ca + 1)..u(ca + 1) + len_a, u(dest + 1));
            w[u(dest)] = temp[u(ct)];
        } else if len_b > 0 {
            let inicio = u(dest - (len_b as isize - 1));
            w[inicio..inicio + len_b].copy_from_slice(&temp[..len_b]);
        }
    }
}

/// `GallopLeft`: posição de `chave` em `arr[base..base+len]`, antes dos iguais.
fn galope_esquerda(
    c: &mut Cmp<'_>,
    arr: &[usize],
    chave: usize,
    base: usize,
    len: usize,
    dica: usize,
) -> usize {
    let (mut ultimo, mut ofs): (isize, isize) = (0, 1);
    let d = dica as isize;
    if c(arr[base + dica], chave) < 0.0 {
        let max = (len - dica) as isize;
        while ofs < max {
            if c(arr[base + dica + ofs as usize], chave) >= 0.0 {
                break;
            }
            ultimo = ofs;
            ofs = (ofs << 1) + 1;
        }
        ofs = ofs.min(max);
        ultimo += d;
        ofs += d;
    } else {
        let max = d + 1;
        while ofs < max {
            if c(arr[base + dica - ofs as usize], chave) < 0.0 {
                break;
            }
            ultimo = ofs;
            ofs = (ofs << 1) + 1;
        }
        ofs = ofs.min(max);
        let t = ultimo;
        ultimo = d - ofs;
        ofs = d - t;
    }
    ultimo += 1;
    while ultimo < ofs {
        let m = ultimo + ((ofs - ultimo) >> 1);
        if c(arr[(base as isize + m) as usize], chave) < 0.0 {
            ultimo = m + 1;
        } else {
            ofs = m;
        }
    }
    ofs as usize
}

/// `GallopRight`: posição de `chave` em `arr[base..base+len]`, depois dos iguais.
fn galope_direita(
    c: &mut Cmp<'_>,
    arr: &[usize],
    chave: usize,
    base: usize,
    len: usize,
    dica: usize,
) -> usize {
    let (mut ultimo, mut ofs): (isize, isize) = (0, 1);
    let d = dica as isize;
    if c(chave, arr[base + dica]) < 0.0 {
        let max = d + 1;
        while ofs < max {
            if c(chave, arr[base + dica - ofs as usize]) >= 0.0 {
                break;
            }
            ultimo = ofs;
            ofs = (ofs << 1) + 1;
        }
        ofs = ofs.min(max);
        let t = ultimo;
        ultimo = d - ofs;
        ofs = d - t;
    } else {
        let max = (len - dica) as isize;
        while ofs < max {
            if c(chave, arr[base + dica + ofs as usize]) < 0.0 {
                break;
            }
            ultimo = ofs;
            ofs = (ofs << 1) + 1;
        }
        ofs = ofs.min(max);
        ultimo += d;
        ofs += d;
    }
    ultimo += 1;
    while ultimo < ofs {
        let m = ultimo + ((ofs - ultimo) >> 1);
        if c(chave, arr[(base as isize + m) as usize]) < 0.0 {
            ofs = m;
        } else {
            ultimo = m + 1;
        }
    }
    ofs as usize
}

// ---------- Janelas, repetidas e ordem de leitura ----------

/// `mergeTileGroups` (§11.5): índices das detecções agrupadas por balão, na ordem da primeira
/// aparição. `janelas[i]` é a janela de onde veio `deteccoes[i]`.
pub fn agrupar_janelas(deteccoes: &[Deteccao], janelas: &[usize]) -> Vec<Vec<usize>> {
    fn raiz(pai: &mut [usize], i: usize) -> usize {
        if pai[i] == i {
            return i;
        }
        let r = raiz(pai, pai[i]);
        pai[i] = r;
        r
    }
    let n = deteccoes.len();
    let mut pai: Vec<usize> = (0..n).collect();
    let vazio: Vec<Retangulo> = Vec::new();
    for i in 0..n {
        for j in i + 1..n {
            if janelas[i] == janelas[j] {
                continue;
            }
            let (a, b) = (&deteccoes[i], &deteccoes[j]);
            let mesma_caixa = overlap_ratio(&a.caixa, &b.caixa) > 0.5;
            let la = a.linhas.as_ref().unwrap_or(&vazio);
            let lb = b.linhas.as_ref().unwrap_or(&vazio);
            let mesma_linha = la.iter().any(|x| lb.iter().any(|y| iou_linha(x, y) > 0.4));
            if mesma_caixa || mesma_linha {
                let rj = raiz(&mut pai, j);
                let ri = raiz(&mut pai, i);
                pai[rj] = ri;
            }
        }
    }
    let mut grupos: Vec<(usize, Vec<usize>)> = Vec::new();
    for i in 0..n {
        let r = raiz(&mut pai, i);
        match grupos.iter_mut().find(|(k, _)| *k == r) {
            Some((_, g)) => g.push(i),
            None => grupos.push((r, vec![i])),
        }
    }
    grupos.into_iter().map(|(_, g)| g).collect()
}

/// A área de uma detecção para a comparação de repetidas: as linhas, ou a caixa.
fn extensao(d: &Deteccao) -> Retangulo {
    let caixa = [d.caixa];
    let l: &[Retangulo] = match &d.linhas {
        Some(l) if !l.is_empty() => l,
        _ => &caixa,
    };
    [
        min_lista(l.iter().map(|v| v[0])),
        min_lista(l.iter().map(|v| v[1])),
        max_lista(l.iter().map(|v| v[2])),
        max_lista(l.iter().map(|v| v[3])),
    ]
}

/// `dedupeDetections` (§12.1): tira propaganda e falas repetidas (fica a de mais letras),
/// ordena por y1 e x1 e renumera `det_id`.
pub fn remover_repetidas(deteccoes: Vec<Deteccao>) -> Vec<Deteccao> {
    let mut todas: Vec<Deteccao> = deteccoes
        .into_iter()
        .filter(|d| !propaganda(&d.ocr_text))
        .collect();
    ordenar_js(&mut todas, |a, b| {
        letras_numeros(&b.ocr_text) as f64 - letras_numeros(&a.ocr_text) as f64
    });
    let mut kept: Vec<Deteccao> = Vec::new();
    for d in todas {
        let area = extensao(&d);
        if kept
            .iter()
            .any(|o| overlap_ratio(&extensao(o), &area) > 0.3)
        {
            continue;
        }
        kept.push(d);
    }
    ordenar_js(&mut kept, |a, b| {
        ou_js(a.caixa[1] - b.caixa[1], a.caixa[0] - b.caixa[0])
    });
    for (i, d) in kept.iter_mut().enumerate() {
        d.det_id = i;
    }
    kept
}

/// Só japonês (exatamente `ja`) lê da direita para a esquerda.
pub fn da_direita(lingua: &str) -> bool {
    lingua == "ja"
}

/// `orderDetections` (§12.2): fileiras com tolerância de 40% da menor altura. O comparador não é
/// transitivo, então o resultado depende do TimSort do V8. `det_id` não muda.
pub fn ordenar_deteccoes(deteccoes: &mut Vec<Deteccao>, direita_para_esquerda: bool) {
    ordenar_js(deteccoes, |a, b| {
        let (aa, bb) = (&a.caixa, &b.caixa);
        let tolerancia = min_js(aa[3] - aa[1], bb[3] - bb[1]) * 0.4;
        if (aa[1] - bb[1]).abs() > tolerancia {
            aa[1] - bb[1]
        } else if direita_para_esquerda {
            bb[0] - aa[0]
        } else {
            aa[0] - bb[0]
        }
    });
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn ordena_estavel_e_com_nan() {
        let mut v: Vec<(f64, usize)> = (0..300).map(|i| (((i * 37) % 11) as f64, i)).collect();
        ordenar_js(&mut v, |a, b| a.0 - b.0);
        assert!(
            v.windows(2)
                .all(|p| p[0].0 < p[1].0 || (p[0].0 == p[1].0 && p[0].1 < p[1].1))
        );
        let mut n = vec![3.0, f64::NAN, 1.0, 2.0];
        ordenar_js(&mut n, |a, b| a - b);
        // V8: NaN conta como "igual", então [3, NaN, 1, 2] já é uma corrida e não muda.
        assert_eq!(format!("{n:?}"), "[3.0, NaN, 1.0, 2.0]");
    }

    /// `balloon-quality`: as metades de um balão cortado pela emenda entre janelas se juntam.
    #[test]
    fn junta_metades_cortadas_pela_emenda() {
        let d = |caixa: Retangulo, linhas: Vec<Retangulo>| Deteccao {
            det_id: 0,
            cls_name: "class_0".into(),
            conf: 0.5,
            caixa,
            ocr_text: String::new(),
            ocr_error: String::new(),
            linhas: Some(linhas),
            background: None,
            foreground: None,
            extras: Default::default(),
        };
        let topo = [
            [100.0, 1300.0, 300.0, 1340.0],
            [100.0, 1350.0, 300.0, 1390.0],
        ];
        let baixo = [
            [100.0, 1352.0, 300.0, 1392.0],
            [100.0, 1400.0, 300.0, 1428.0],
        ];
        let dets = [
            d([40.0, 1000.0, 400.0, 1440.0], topo.to_vec()),
            d([40.0, 1200.0, 400.0, 1430.0], baixo.to_vec()),
            d(
                [40.0, 2000.0, 400.0, 2100.0],
                vec![[100.0, 2020.0, 300.0, 2060.0]],
            ),
        ];
        let mut tamanhos: Vec<usize> = agrupar_janelas(&dets, &[0, 1, 1])
            .iter()
            .map(Vec::len)
            .collect();
        tamanhos.sort();
        assert_eq!(tamanhos, [1, 2]);
        let todas: Vec<Retangulo> = topo.iter().chain(&baixo).copied().collect();
        assert_eq!(crate::leitura::filtros::unir_linhas(&todas).len(), 3);
    }
}

#[cfg(test)]
mod goldens {
    use serde_json::{Map, Value};

    use super::*;
    use crate::leitura::filtros::golden::*;

    fn deteccao(v: &Value) -> Deteccao {
        let mut extras = Map::new();
        extras.insert("orig".into(), Value::from(u(&v["orig"])));
        Deteccao {
            det_id: u(&v["det_id"]),
            cls_name: s(&v["cls_name"]).to_string(),
            conf: n(&v["conf"]),
            caixa: ret(&v["box"]),
            ocr_text: s(&v["ocr_text"]).to_string(),
            ocr_error: s(&v["ocr_error"]).to_string(),
            linhas: v.get("lines").map(|l| lista(l).iter().map(ret).collect()),
            background: None,
            foreground: None,
            extras,
        }
    }

    fn orig(d: &Deteccao) -> usize {
        d.extras["orig"].as_u64().unwrap() as usize
    }

    #[test]
    fn igual_ao_koma_atual() {
        let g = ler(include_str!("goldens/ordem.json"));
        for (i, c) in lista(&g["sort"]).iter().enumerate() {
            let chaves = ns(&c["keys"]);
            let tabela = ns(&c["table"]);
            let mut v: Vec<usize> = (0..chaves.len()).collect();
            if s(&c["modo"]) == "chave" {
                ordenar_js(&mut v, |&a, &b| chaves[a] - chaves[b]);
            } else {
                ordenar_js(&mut v, |&a, &b| tabela[(a * 7 + b * 13) % 97]);
            }
            assert_eq!(v, us(&c["out"]), "sort {i} ({} itens)", chaves.len());
        }
        for (i, c) in lista(&g["janelas"]).iter().enumerate() {
            let d: Vec<Deteccao> = lista(&c["dets"]).iter().map(deteccao).collect();
            let esperado: Vec<Vec<usize>> = lista(&c["out"]).iter().map(us).collect();
            assert_eq!(
                agrupar_janelas(&d, &us(&c["tiles"])),
                esperado,
                "janelas {i}"
            );
        }
        for (i, c) in lista(&g["repetidas"]).iter().enumerate() {
            let d: Vec<Deteccao> = lista(&c["dets"]).iter().map(deteccao).collect();
            let out: Vec<Vec<usize>> = remover_repetidas(d)
                .iter()
                .map(|d| vec![orig(d), d.det_id])
                .collect();
            let esperado: Vec<Vec<usize>> = lista(&c["out"]).iter().map(us).collect();
            assert_eq!(out, esperado, "repetidas {i}");
        }
        for (i, c) in lista(&g["ordem"]).iter().enumerate() {
            let mut d: Vec<Deteccao> = lista(&c["boxes"])
                .iter()
                .enumerate()
                .map(|(k, b)| {
                    let mut extras = Map::new();
                    extras.insert("orig".into(), Value::from(k));
                    Deteccao {
                        det_id: k,
                        cls_name: String::new(),
                        conf: 0.0,
                        caixa: ret(b),
                        ocr_text: String::new(),
                        ocr_error: String::new(),
                        linhas: None,
                        background: None,
                        foreground: None,
                        extras,
                    }
                })
                .collect();
            ordenar_deteccoes(&mut d, c["rtl"].as_bool().unwrap());
            assert_eq!(
                d.iter().map(orig).collect::<Vec<_>>(),
                us(&c["out"]),
                "ordem {i}"
            );
        }
    }
}
