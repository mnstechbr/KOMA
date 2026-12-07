//! MangaDex (`mangadex.ts`): catálogo, índice de capítulos e páginas pela API pública. Parte B.

use std::cmp::Ordering;

use serde_json::{Map, Value, json};

use super::titulos::{self, Casamento};
use super::{Cancelar, Capitulo, ErroFonte, Ordem, Pagina, Resultado, mesma_obra, rede};
use crate::biblioteca::{codificar, numero, numero_js, verdade};

const API: &str = "https://api.mangadex.org";
const INCLUI: &str = "includes[]=cover_art&includes[]=author&includes[]=artist";

/// `sourceId(value)`: um UUID (maiúsculas aceitas, devolvido como veio), ou
/// 'Identificador da obra ou capítulo inválido.'.
pub fn id(valor: &str) -> Resultado<String> {
    let b = valor.as_bytes();
    let ok = b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        });
    if ok {
        Ok(valor.to_string())
    } else {
        Err(ErroFonte::novo(
            "Identificador da obra ou capítulo inválido.",
        ))
    }
}

/// `text(value, max)`: só texto, cortado em `max` unidades UTF-16 como o `slice` do JavaScript.
pub(crate) fn texto(v: &Value, max: usize) -> String {
    v.as_str().map(|s| cortar(s, max)).unwrap_or_default()
}

// shortcut: um par substituto cortado ao meio sai inteiro (o JS guardaria meio par); só muda
// textos com emoji exatamente no limite.
pub(crate) fn cortar(s: &str, max: usize) -> String {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        n += c.len_utf16();
        if n > max {
            return s[..i].to_string();
        }
    }
    s.to_string()
}

/// `String.prototype.trim`.
pub(crate) fn aparar(s: &str) -> &str {
    s.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

/// `Array.prototype.sort` do V8 (TimSort), com as mesmas comparações na mesma ordem: com um
/// critério que não é uma ordem total (o do volume em `consolidar`), o resultado é o da ponte.
pub(crate) fn ordenar_js<T>(v: &mut Vec<T>, mut cmp: impl FnMut(&T, &T) -> Ordering) {
    let mut ordem: Vec<usize> = (0..v.len()).collect();
    TimSort {
        a: &mut ordem,
        menor: &mut |x: usize, y: usize| cmp(&v[x], &v[y]) == Ordering::Less,
        corridas: Vec::new(),
        galope: 7,
    }
    .ordenar();
    let mut itens: Vec<Option<T>> = std::mem::take(v).into_iter().map(Some).collect();
    v.extend(
        ordem
            .into_iter()
            .map(|i| itens[i].take().expect("índice único")),
    );
}

/// `third_party/v8/builtins/array-sort.tq`, sobre índices.
struct TimSort<'a> {
    a: &'a mut Vec<usize>,
    menor: &'a mut dyn FnMut(usize, usize) -> bool,
    corridas: Vec<(usize, usize)>,
    galope: usize,
}

impl TimSort<'_> {
    fn ordenar(&mut self) {
        let n = self.a.len();
        if n < 2 {
            return;
        }
        let (mut baixo, mut resto) = (0, n);
        let minimo = {
            let (mut m, mut r) = (n, 0);
            while m >= 64 {
                r |= m & 1;
                m >>= 1;
            }
            m + r
        };
        while resto != 0 {
            let mut corrida = self.corrida(baixo, baixo + resto);
            if corrida < minimo {
                let forcada = minimo.min(resto);
                self.insercao(baixo, baixo + corrida, baixo + forcada);
                corrida = forcada;
            }
            self.corridas.push((baixo, corrida));
            self.juntar_ao_empilhar();
            baixo += corrida;
            resto -= corrida;
        }
        while self.corridas.len() > 1 {
            let mut i = self.corridas.len() - 2;
            if i > 0 && self.corridas[i - 1].1 < self.corridas[i + 1].1 {
                i -= 1;
            }
            self.juntar(i);
        }
    }

    fn lt(&mut self, x: usize, y: usize) -> bool {
        (self.menor)(x, y)
    }

    fn corrida(&mut self, inicio: usize, fim: usize) -> usize {
        let mut i = inicio + 1;
        if i == fim {
            return 1;
        }
        let decrescente = self.lt(self.a[i], self.a[i - 1]);
        let mut anterior = self.a[i];
        let mut tamanho = 2;
        i += 1;
        while i < fim {
            let atual = self.a[i];
            let menor = self.lt(atual, anterior);
            if decrescente != menor {
                break;
            }
            anterior = atual;
            tamanho += 1;
            i += 1;
        }
        if decrescente {
            self.a[inicio..inicio + tamanho].reverse();
        }
        tamanho
    }

    fn insercao(&mut self, baixo: usize, inicio: usize, alto: usize) {
        let mut inicio = if baixo == inicio { inicio + 1 } else { inicio };
        while inicio < alto {
            let (mut esq, mut dir) = (baixo, inicio);
            let pivo = self.a[inicio];
            while esq < dir {
                let meio = esq + ((dir - esq) >> 1);
                if self.lt(pivo, self.a[meio]) {
                    dir = meio;
                } else {
                    esq = meio + 1;
                }
            }
            self.a.copy_within(esq..inicio, esq + 1);
            self.a[esq] = pivo;
            inicio += 1;
        }
    }

    fn tam(&self, i: usize) -> usize {
        self.corridas[i].1
    }

    fn invariante(&self, n: usize) -> bool {
        n < 2 || self.tam(n - 2) > self.tam(n - 1) + self.tam(n)
    }

    fn juntar_ao_empilhar(&mut self) {
        while self.corridas.len() > 1 {
            let mut n = self.corridas.len() - 2;
            if !self.invariante(n + 1) || !self.invariante(n) {
                if self.tam(n - 1) < self.tam(n + 1) {
                    n -= 1;
                }
                self.juntar(n);
            } else if self.tam(n) <= self.tam(n + 1) {
                self.juntar(n);
            } else {
                break;
            }
        }
    }

    fn juntar(&mut self, i: usize) {
        let (mut base_a, mut tam_a) = self.corridas[i];
        let (base_b, mut tam_b) = self.corridas[i + 1];
        self.corridas[i].1 = tam_a + tam_b;
        self.corridas.remove(i + 1);
        let chave = self.a[base_b];
        let k = self.galope_direita(chave, &Lado::Trabalho, base_a, tam_a, 0);
        base_a += k;
        tam_a -= k;
        if tam_a == 0 {
            return;
        }
        let chave = self.a[base_a + tam_a - 1];
        tam_b = self.galope_esquerda(chave, &Lado::Trabalho, base_b, tam_b, tam_b - 1);
        if tam_b == 0 {
            return;
        }
        if tam_a <= tam_b {
            self.juntar_baixo(base_a, tam_a, base_b, tam_b);
        } else {
            self.juntar_alto(base_a, tam_a, base_b, tam_b);
        }
    }

    fn ler(&self, lado: &Lado, i: usize) -> usize {
        match lado {
            Lado::Trabalho => self.a[i],
            Lado::Copia(c) => c[i],
        }
    }

    /// `GallopLeft`: k com a[k-1] < chave <= a[k].
    fn galope_esquerda(
        &mut self,
        chave: usize,
        lado: &Lado,
        base: usize,
        n: usize,
        dica: usize,
    ) -> usize {
        let (mut ultimo, mut desl): (isize, isize) = (0, 1);
        let dica_i = dica as isize;
        let x = self.ler(lado, base + dica);
        if self.lt(x, chave) {
            let max = (n - dica) as isize;
            while desl < max {
                let x = self.ler(lado, base + dica + desl as usize);
                if !self.lt(x, chave) {
                    break;
                }
                ultimo = desl;
                desl = (desl << 1) + 1;
            }
            desl = desl.min(max);
            ultimo += dica_i;
            desl += dica_i;
        } else {
            let max = dica_i + 1;
            while desl < max {
                let x = self.ler(lado, base + dica - desl as usize);
                if self.lt(x, chave) {
                    break;
                }
                ultimo = desl;
                desl = (desl << 1) + 1;
            }
            desl = desl.min(max);
            let t = ultimo;
            ultimo = dica_i - desl;
            desl = dica_i - t;
        }
        ultimo += 1;
        while ultimo < desl {
            let m = ultimo + ((desl - ultimo) >> 1);
            let x = self.ler(lado, base + m as usize);
            if self.lt(x, chave) {
                ultimo = m + 1;
            } else {
                desl = m;
            }
        }
        desl as usize
    }

    /// `GallopRight`: k com a[k-1] <= chave < a[k].
    fn galope_direita(
        &mut self,
        chave: usize,
        lado: &Lado,
        base: usize,
        n: usize,
        dica: usize,
    ) -> usize {
        let (mut ultimo, mut desl): (isize, isize) = (0, 1);
        let dica_i = dica as isize;
        let x = self.ler(lado, base + dica);
        if self.lt(chave, x) {
            let max = dica_i + 1;
            while desl < max {
                let x = self.ler(lado, base + dica - desl as usize);
                if !self.lt(chave, x) {
                    break;
                }
                ultimo = desl;
                desl = (desl << 1) + 1;
            }
            desl = desl.min(max);
            let t = ultimo;
            ultimo = dica_i - desl;
            desl = dica_i - t;
        } else {
            let max = (n - dica) as isize;
            while desl < max {
                let x = self.ler(lado, base + dica + desl as usize);
                if self.lt(chave, x) {
                    break;
                }
                ultimo = desl;
                desl = (desl << 1) + 1;
            }
            desl = desl.min(max);
            ultimo += dica_i;
            desl += dica_i;
        }
        ultimo += 1;
        while ultimo < desl {
            let m = ultimo + ((desl - ultimo) >> 1);
            let x = self.ler(lado, base + m as usize);
            if self.lt(chave, x) {
                desl = m;
            } else {
                ultimo = m + 1;
            }
        }
        desl as usize
    }

    fn juntar_baixo(&mut self, base_a: usize, mut tam_a: usize, base_b: usize, mut tam_b: usize) {
        let copia = Lado::Copia(self.a[base_a..base_a + tam_a].to_vec());
        let Lado::Copia(t) = &copia else {
            unreachable!()
        };
        let (mut dest, mut ct, mut cb) = (base_a, 0, base_b);
        self.a[dest] = self.a[cb];
        dest += 1;
        cb += 1;
        tam_b -= 1;
        // 0: terminou; 1: copiar o resto de B e o último de A.
        let fim = 'mescla: {
            if tam_b == 0 {
                break 'mescla 0;
            }
            if tam_a == 1 {
                break 'mescla 1;
            }
            let mut galope = self.galope;
            loop {
                let (mut vitorias_a, mut vitorias_b) = (0, 0);
                loop {
                    if self.lt(self.a[cb], t[ct]) {
                        self.a[dest] = self.a[cb];
                        dest += 1;
                        cb += 1;
                        vitorias_b += 1;
                        tam_b -= 1;
                        vitorias_a = 0;
                        if tam_b == 0 {
                            break 'mescla 0;
                        }
                        if vitorias_b >= galope {
                            break;
                        }
                    } else {
                        self.a[dest] = t[ct];
                        dest += 1;
                        ct += 1;
                        vitorias_a += 1;
                        tam_a -= 1;
                        vitorias_b = 0;
                        if tam_a == 1 {
                            break 'mescla 1;
                        }
                        if vitorias_a >= galope {
                            break;
                        }
                    }
                }
                galope += 1;
                let mut primeira = true;
                while vitorias_a >= 7 || vitorias_b >= 7 || primeira {
                    primeira = false;
                    galope = galope.saturating_sub(1).max(1);
                    self.galope = galope;
                    vitorias_a = self.galope_direita(self.a[cb], &copia, ct, tam_a, 0);
                    if vitorias_a > 0 {
                        self.a[dest..dest + vitorias_a].copy_from_slice(&t[ct..ct + vitorias_a]);
                        dest += vitorias_a;
                        ct += vitorias_a;
                        tam_a -= vitorias_a;
                        if tam_a == 1 {
                            break 'mescla 1;
                        }
                        if tam_a == 0 {
                            break 'mescla 0;
                        }
                    }
                    self.a[dest] = self.a[cb];
                    dest += 1;
                    cb += 1;
                    tam_b -= 1;
                    if tam_b == 0 {
                        break 'mescla 0;
                    }
                    vitorias_b = self.galope_esquerda(t[ct], &Lado::Trabalho, cb, tam_b, 0);
                    if vitorias_b > 0 {
                        self.a.copy_within(cb..cb + vitorias_b, dest);
                        dest += vitorias_b;
                        cb += vitorias_b;
                        tam_b -= vitorias_b;
                        if tam_b == 0 {
                            break 'mescla 0;
                        }
                    }
                    self.a[dest] = t[ct];
                    dest += 1;
                    ct += 1;
                    tam_a -= 1;
                    if tam_a == 1 {
                        break 'mescla 1;
                    }
                }
                galope += 1;
                self.galope = galope;
            }
        };
        if fim == 0 {
            if tam_a > 0 {
                self.a[dest..dest + tam_a].copy_from_slice(&t[ct..ct + tam_a]);
            }
        } else {
            self.a.copy_within(cb..cb + tam_b, dest);
            self.a[dest + tam_b] = t[ct];
        }
    }

    fn juntar_alto(&mut self, base_a: usize, mut tam_a: usize, base_b: usize, mut tam_b: usize) {
        let copia = Lado::Copia(self.a[base_b..base_b + tam_b].to_vec());
        let Lado::Copia(t) = &copia else {
            unreachable!()
        };
        // Cursores com sinal: podem passar uma posição antes do começo.
        let mut dest = (base_b + tam_b - 1) as isize;
        let mut ct = tam_b as isize - 1;
        let mut ca = (base_a + tam_a - 1) as isize;
        let u = |i: isize| i as usize;
        self.a[u(dest)] = self.a[u(ca)];
        dest -= 1;
        ca -= 1;
        tam_a -= 1;
        // 0: terminou; 1: copiar o resto de A e o primeiro de B.
        let fim = 'mescla: {
            if tam_a == 0 {
                break 'mescla 0;
            }
            if tam_b == 1 {
                break 'mescla 1;
            }
            let mut galope = self.galope;
            loop {
                let (mut vitorias_a, mut vitorias_b) = (0, 0);
                loop {
                    if self.lt(t[u(ct)], self.a[u(ca)]) {
                        self.a[u(dest)] = self.a[u(ca)];
                        dest -= 1;
                        ca -= 1;
                        vitorias_a += 1;
                        tam_a -= 1;
                        vitorias_b = 0;
                        if tam_a == 0 {
                            break 'mescla 0;
                        }
                        if vitorias_a >= galope {
                            break;
                        }
                    } else {
                        self.a[u(dest)] = t[u(ct)];
                        dest -= 1;
                        ct -= 1;
                        vitorias_b += 1;
                        tam_b -= 1;
                        vitorias_a = 0;
                        if tam_b == 1 {
                            break 'mescla 1;
                        }
                        if vitorias_b >= galope {
                            break;
                        }
                    }
                }
                galope += 1;
                let mut primeira = true;
                while vitorias_a >= 7 || vitorias_b >= 7 || primeira {
                    primeira = false;
                    galope = galope.saturating_sub(1).max(1);
                    self.galope = galope;
                    let k =
                        self.galope_direita(t[u(ct)], &Lado::Trabalho, base_a, tam_a, tam_a - 1);
                    vitorias_a = tam_a - k;
                    if vitorias_a > 0 {
                        dest -= vitorias_a as isize;
                        ca -= vitorias_a as isize;
                        self.a
                            .copy_within(u(ca + 1)..u(ca + 1) + vitorias_a, u(dest + 1));
                        tam_a -= vitorias_a;
                        if tam_a == 0 {
                            break 'mescla 0;
                        }
                    }
                    self.a[u(dest)] = t[u(ct)];
                    dest -= 1;
                    ct -= 1;
                    tam_b -= 1;
                    if tam_b == 1 {
                        break 'mescla 1;
                    }
                    let k = self.galope_esquerda(self.a[u(ca)], &copia, 0, tam_b, tam_b - 1);
                    vitorias_b = tam_b - k;
                    if vitorias_b > 0 {
                        dest -= vitorias_b as isize;
                        ct -= vitorias_b as isize;
                        self.a[u(dest + 1)..u(dest + 1) + vitorias_b]
                            .copy_from_slice(&t[u(ct + 1)..u(ct + 1) + vitorias_b]);
                        tam_b -= vitorias_b;
                        if tam_b == 1 {
                            break 'mescla 1;
                        }
                        if tam_b == 0 {
                            break 'mescla 0;
                        }
                    }
                    self.a[u(dest)] = self.a[u(ca)];
                    dest -= 1;
                    ca -= 1;
                    tam_a -= 1;
                    if tam_a == 0 {
                        break 'mescla 0;
                    }
                }
                galope += 1;
                self.galope = galope;
            }
        };
        if fim == 0 {
            if tam_b > 0 {
                let d = u(dest) + 1 - tam_b;
                self.a[d..d + tam_b].copy_from_slice(&t[..tam_b]);
            }
        } else {
            dest -= tam_a as isize;
            ca -= tam_a as isize;
            self.a
                .copy_within(u(ca + 1)..u(ca + 1) + tam_a, u(dest + 1));
            self.a[u(dest)] = t[u(ct)];
        }
    }
}

enum Lado {
    Trabalho,
    Copia(Vec<usize>),
}

/// `.replace(/\[([^\]]+)\]\([^)]*\)/g, '$1').replace(/<[^>]*>/g, '')`.
fn limpar_descricao(v: &Value) -> String {
    let s = texto(v, 12000);
    let mut sem_links = String::new();
    let mut resto = s.as_str();
    while let Some(p) = resto.find('[') {
        sem_links.push_str(&resto[..p]);
        let depois = &resto[p + 1..];
        let casou = depois.find(']').filter(|&q| q > 0).and_then(|q| {
            let r = depois[q + 1..].strip_prefix('(')?;
            let f = r.find(')')?;
            Some((&depois[..q], &r[f + 1..]))
        });
        match casou {
            Some((rotulo, seguinte)) => {
                sem_links.push_str(rotulo);
                resto = seguinte;
            }
            None => {
                sem_links.push('[');
                resto = depois;
            }
        }
    }
    sem_links.push_str(resto);
    let mut saida = String::new();
    let mut resto = sem_links.as_str();
    while let Some(p) = resto.find('<') {
        saida.push_str(&resto[..p]);
        match resto[p..].find('>') {
            Some(f) => resto = &resto[p + f + 1..],
            None => {
                saida.push('<');
                resto = &resto[p + 1..];
            }
        }
    }
    saida.push_str(resto);
    saida
}

/// `titleMap`: só objetos (não listas).
fn mapa(v: Option<&Value>) -> Map<String, Value> {
    v.and_then(Value::as_object).cloned().unwrap_or_default()
}

/// `^[a-z]{2}(-[a-z]{2})?$`
fn codigo_de_idioma(s: &str) -> bool {
    let b = s.as_bytes();
    let letras = |r: &[u8]| r.iter().all(u8::is_ascii_lowercase);
    match b.len() {
        2 => letras(b),
        5 => letras(&b[..2]) && b[2] == b'-' && letras(&b[3..]),
        _ => false,
    }
}

/// `^[a-zA-Z0-9._-]{1,200}$`
fn nome_de_arquivo(s: &str) -> bool {
    (1..=200).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

/// `a || b` do JavaScript.
fn ou(a: Option<Value>, b: impl FnOnce() -> Option<Value>) -> Option<Value> {
    match a {
        Some(v) if verdade(&v) => Some(v),
        _ => b(),
    }
}

/// `mapCatalogWork(item)`. Um `id` que não é UUID derruba a lista inteira, como na ponte.
pub fn obra_do_item(item: &Value) -> Resultado<Value> {
    let nulo = Value::Null;
    let a = item.get("attributes").unwrap_or(&nulo);
    let titulo = mapa(a.get("title"));
    let mut mapas = vec![titulo.clone()];
    if let Some(alt) = a.get("altTitles").and_then(Value::as_array) {
        mapas.extend(alt.iter().map(|m| mapa(Some(m))));
    }
    let apelidos: Vec<(String, String)> = mapas
        .iter()
        .flat_map(|m| m.iter())
        .filter(|(_, t)| t.is_string())
        .map(|(l, t)| (l.clone(), texto(t, 400)))
        .collect();
    let achar = |l: &str| apelidos.iter().find(|(x, _)| x == l).map(|(_, t)| json!(t));
    let primeiro = titulo.values().next().cloned();
    let nome = ou(achar("pt-br"), || ou(achar("en"), || primeiro.clone()))
        .filter(verdade)
        .unwrap_or_else(|| json!("Obra sem título"));
    let lingua_original = texto(a.get("originalLanguage").unwrap_or(&nulo), 12000);
    let original = ou(titulo.get(&lingua_original).cloned(), || primeiro.clone())
        .filter(verdade)
        .unwrap_or_else(|| json!(""));
    let descricoes = mapa(a.get("description"));
    let tem = |l: &str| descricoes.get(l).is_some_and(verdade);
    let lingua_descricao = if tem("pt-br") {
        "pt-br".to_string()
    } else if tem("pt") {
        "pt".into()
    } else if tem("en") {
        "en".into()
    } else {
        descricoes.keys().next().cloned().unwrap_or_default()
    };
    let todas: Map<String, Value> = descricoes
        .iter()
        .filter(|(l, v)| codigo_de_idioma(l) && v.as_str().is_some_and(|s| !aparar(s).is_empty()))
        .take(12)
        .map(|(l, v)| (l.clone(), json!(limpar_descricao(v))))
        .collect();
    let relacoes = item
        .get("relationships")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut autores: Vec<String> = Vec::new();
    for r in &relacoes {
        if matches!(
            r.get("type").and_then(Value::as_str),
            Some("author" | "artist")
        ) {
            let n = texto(r.pointer("/attributes/name").unwrap_or(&nulo), 200);
            if !n.is_empty() && !autores.contains(&n) {
                autores.push(n);
            }
        }
    }
    let generos: Vec<String> = a
        .get("tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .map(|t| {
                    let n = t.pointer("/attributes/name");
                    let v = ou(n.and_then(|n| n.get("pt-br")).cloned(), || {
                        n.and_then(|n| n.get("en")).cloned()
                    });
                    texto(v.as_ref().unwrap_or(&nulo), 80)
                })
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let links = a.get("links");
    let publicacoes: Vec<Value> = ["raw", "engtl"]
        .iter()
        .filter_map(|k| {
            let u = url::Url::parse(links?.get(*k)?.as_str()?).ok()?;
            let limpo = u.scheme() == "https"
                && u.username().is_empty()
                && u.password().is_none_or(str::is_empty)
                && u.port().is_none()
                && u.fragment().is_none_or(str::is_empty);
            let tipo = if *k == "raw" { "original" } else { "licensed" };
            limpo.then(|| json!({"kind": tipo, "url": u.as_str()}))
        })
        .collect();
    let rastreadores: Map<String, Value> = ["al", "mal"]
        .iter()
        .filter_map(|k| {
            let v = links?.get(*k)?.as_str()?;
            ((1..=10).contains(&v.len()) && v.bytes().all(|c| c.is_ascii_digit()))
                .then(|| (k.to_string(), json!(v)))
        })
        .collect();
    let ano = a
        .get("year")
        .and_then(Value::as_f64)
        .filter(|f| f.fract() == 0.0)
        .map(numero)
        .unwrap_or(Value::Null);
    let capa = relacoes
        .iter()
        .find(|r| r.get("type").and_then(Value::as_str) == Some("cover_art"))
        .and_then(|r| r.pointer("/attributes/fileName"))
        .and_then(Value::as_str)
        .filter(|s| nome_de_arquivo(s));
    let apelidos: Vec<Value> = apelidos
        .iter()
        .map(|(l, t)| json!({"language": l, "title": t}))
        .collect();
    Ok(json!({
        "source": "mangadex",
        "sourceId": id(item.get("id").and_then(Value::as_str).unwrap_or(""))?,
        "title": nome,
        "originalTitle": original,
        "aliases": apelidos,
        "description": limpar_descricao(descricoes.get(&lingua_descricao).unwrap_or(&nulo)),
        "descriptionLanguage": lingua_descricao,
        "descriptions": todas,
        "originalLanguage": texto(a.get("originalLanguage").unwrap_or(&nulo), 16),
        "authors": autores,
        "genres": generos,
        "publicationLinks": publicacoes,
        "trackers": rastreadores,
        "year": ano,
        "coverFile": capa,
    }))
}

fn lista_de_obras(resposta: &Value) -> Resultado<Vec<Value>> {
    resposta
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| ErroFonte::novo("A fonte não retornou resultados válidos."))?
        .iter()
        .map(obra_do_item)
        .collect()
}

/// A consulta da busca: 2 a 160 caracteres (em unidades UTF-16, como `length`).
fn conferir_consulta(consulta: &str) -> Resultado<()> {
    let n = |s: &str| s.encode_utf16().count();
    if n(aparar(consulta)) < 2 || n(consulta) > 160 {
        return Err(ErroFonte::novo(
            "Digite de 2 a 160 caracteres para buscar a obra.",
        ));
    }
    Ok(())
}

/// Os filtros da tela de adicionar obra. Com algum ativo, a busca é só no MangaDex e pode vir sem
/// texto (as mais seguidas primeiro).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filtros {
    /// O id de uma etiqueta do MangaDex (o gênero).
    pub genero: Option<String>,
    /// `shounen`, `shoujo`, `seinen` ou `josei`.
    pub publico: Option<String>,
    /// `ongoing` ou `completed`.
    pub situacao: Option<String>,
    /// Obras +18 (eróticas e pornográficas), ligado só nas preferências.
    pub adulto: bool,
    /// Eróticas sem pornografia: só para casar uma obra já adicionada (o padrão antigo do MangaDex).
    pub erotica: bool,
}

impl Filtros {
    /// Confere cada valor vindo da tela; vazio é "qualquer um".
    pub fn novos(genero: &str, publico: &str, situacao: &str, adulto: bool) -> Resultado<Self> {
        let invalido = || ErroFonte::novo("Filtro inválido.");
        let opcional = |v: &str, ok: &dyn Fn(&str) -> bool| match v {
            "" => Ok(None),
            v if ok(v) => Ok(Some(v.to_string())),
            _ => Err(invalido()),
        };
        let etiqueta = |v: &str| id(v).is_ok();
        Ok(Self {
            genero: opcional(genero, &etiqueta)?,
            publico: opcional(publico, &|v| {
                ["shounen", "shoujo", "seinen", "josei"].contains(&v)
            })?,
            situacao: opcional(situacao, &|v| ["ongoing", "completed"].contains(&v))?,
            adulto,
            erotica: false,
        })
    }

    pub fn ativos(&self) -> bool {
        self.genero.is_some() || self.publico.is_some() || self.situacao.is_some()
    }

    /// O pedaço da URL: a classificação sempre (sem +18 por padrão) e os filtros escolhidos.
    fn parametros(&self) -> String {
        let mut s = String::from("&contentRating[]=safe&contentRating[]=suggestive");
        if self.adulto || self.erotica {
            s.push_str("&contentRating[]=erotica");
        }
        if self.adulto {
            s.push_str("&contentRating[]=pornographic");
        }
        for (nome, valor) in [
            ("includedTags[]", &self.genero),
            ("publicationDemographic[]", &self.publico),
            ("status[]", &self.situacao),
        ] {
            if let Some(v) = valor {
                s.push_str(&format!("&{nome}={v}"));
            }
        }
        s
    }
}

/// `searchCatalog(query, signal, withChapters)`: o mais parecido com a consulta primeiro. Sem
/// texto (só com filtros), fica a ordem do MangaDex.
pub fn buscar(
    consulta: &str,
    cancelar: &Cancelar,
    com_capitulos: bool,
    filtros: &Filtros,
) -> Resultado<Vec<Value>> {
    let obras = resultados(consulta, cancelar, com_capitulos, filtros)?;
    if aparar(consulta).is_empty() {
        return Ok(obras);
    }
    let mut notas: Vec<(f64, Value)> = obras
        .into_iter()
        .map(|o| (titulos::pontuacao(&o, consulta), o))
        .collect();
    ordenar_js(&mut notas, |a, b| {
        b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal)
    });
    Ok(notas.into_iter().map(|(_, o)| o).collect())
}

/// A URL da busca: título (ou, sem ele e com filtros, as mais seguidas) e os filtros.
fn url_da_busca(consulta: &str, com_capitulos: bool, filtros: &Filtros) -> Resultado<String> {
    let titulo = if aparar(consulta).is_empty() && filtros.ativos() {
        "&order[followedCount]=desc".to_string()
    } else {
        conferir_consulta(consulta)?;
        format!("&title={}", codificar(aparar(consulta)))
    };
    Ok(format!(
        "{API}/manga?limit=30{titulo}{}{}&{INCLUI}",
        if com_capitulos {
            "&hasAvailableChapters=true"
        } else {
            ""
        },
        filtros.parametros()
    ))
}

/// A resposta da busca, na ordem do MangaDex (antes da nota de cada título).
fn resultados(
    consulta: &str,
    cancelar: &Cancelar,
    com_capitulos: bool,
    filtros: &Filtros,
) -> Resultado<Vec<Value>> {
    let url = url_da_busca(consulta, com_capitulos, filtros)?;
    lista_de_obras(&rede::json(&url, cancelar)?)
}

/// `featuredCatalog(kind)`: `popular` (mais seguidas) ou o resto (`recent`, atualizadas há pouco).
pub fn destaques(tipo: &str, cancelar: &Cancelar) -> Resultado<Vec<Value>> {
    let ordem = if tipo == "popular" {
        "order[followedCount]=desc"
    } else {
        "order[latestUploadedChapter]=desc"
    };
    let url = format!(
        "{API}/manga?limit=18&{ordem}&hasAvailableChapters=true&availableTranslatedLanguage[]=en&contentRating[]=safe&contentRating[]=suggestive&{INCLUI}"
    );
    lista_de_obras(&rede::json(&url, cancelar)?)
}

/// `catalogWork(id)`.
pub fn obra(id_obra: &str, cancelar: &Cancelar) -> Resultado<Value> {
    let r = rede::json(&format!("{API}/manga/{}?{INCLUI}", id(id_obra)?), cancelar)?;
    match r.get("data") {
        Some(d) if d.get("attributes").is_some_and(verdade) => obra_do_item(d),
        _ => Err(ErroFonte::novo("A obra não foi encontrada nesta fonte.")),
    }
}

/// `listSourceChapters(id)`: o `feed` inteiro, 500 por página.
pub fn capitulos(id_obra: &str, cancelar: &Cancelar) -> Resultado<Vec<Capitulo>> {
    let mut itens: Vec<Value> = Vec::new();
    let mut deslocamento = 0;
    loop {
        if deslocamento > 9500 {
            return Err(ErroFonte::novo(
                "A fonte excedeu o limite de paginação. A obra exige um conector com paginação estendida.",
            ));
        }
        let url = format!(
            "{API}/manga/{}/feed?limit=500&offset={deslocamento}&order[chapter]=asc&includeExternalUrl=0",
            id(id_obra)?
        );
        let r = rede::json(&url, cancelar)?;
        let (Some(dados), Some(total)) = (
            r.get("data").and_then(Value::as_array),
            r.get("total")
                .and_then(Value::as_f64)
                .filter(|f| f.fract() == 0.0),
        ) else {
            return Err(ErroFonte::novo("A lista de capítulos da fonte é inválida."));
        };
        itens.extend(dados.iter().cloned());
        if itens.len() as f64 >= total {
            break;
        }
        if dados.is_empty() {
            return Err(ErroFonte::retentavel(
                "A fonte interrompeu a lista de capítulos. Tente atualizar novamente.",
            ));
        }
        deslocamento += 500;
    }
    consolidar(&itens)
}

/// `value.replace(/^0+(?=\d)/, '')`: os zeros da frente saem, menos o último quando depois dele
/// não vem dígito (`"000"` -> `"0"`, `"00.5"` -> `"0.5"`).
fn rotulo(s: &str) -> &str {
    let zeros = s.len() - s.trim_start_matches('0').len();
    if s[zeros..].starts_with(|c: char| c.is_ascii_digit()) {
        &s[zeros..]
    } else {
        &s[zeros.saturating_sub(1)..]
    }
}

fn prioridade(lingua: &str) -> i32 {
    match lingua {
        "pt-br" => 0,
        "en" => 1,
        "pt" => 2,
        "ja" => 3,
        "ko" => 4,
        "zh" => 5,
        "zh-hk" => 6,
        _ => 10,
    }
}

// shortcut: `localeCompare` aproximado (minúsculas, depois os bytes); só desempata números de
// capítulo com a mesma posição e UUIDs (iguais aos bytes). Trocar por colação ICU se aparecer
// diferença na comparação com a ponte.
fn comparar_local(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

/// `consolidateChapters(items)`: as versões de cada capítulo juntas, a de idioma preferido
/// primeiro e as outras em `alternatives`; posições 0..n-1 na ordem de volume e número.
pub fn consolidar(itens: &[Value]) -> Resultado<Vec<Capitulo>> {
    let nulo = Value::Null;
    let mut grupos: Vec<(String, Vec<Capitulo>)> = Vec::new();
    for item in itens {
        let a = item.get("attributes").unwrap_or(&nulo);
        let paginas = a
            .get("pages")
            .and_then(Value::as_f64)
            .filter(|f| f.fract() == 0.0 && (1.0..=2000.0).contains(f));
        let (false, Some(paginas)) = (a.get("externalUrl").is_some_and(verdade), paginas) else {
            continue;
        };
        let numero_cap =
            Some(texto(a.get("chapter").unwrap_or(&nulo), 40)).filter(|s| !s.is_empty());
        let volume = Some(texto(a.get("volume").unwrap_or(&nulo), 40)).filter(|s| !s.is_empty());
        let id_cap = id(item.get("id").and_then(Value::as_str).unwrap_or(""))?;
        let chave = match (&numero_cap, &volume) {
            (Some(n), Some(v)) => format!("chapter:{}:volume:{}", rotulo(n), rotulo(v)),
            (Some(n), None) => format!("chapter:{}", rotulo(n)),
            _ => format!("special:{id_cap}"),
        };
        let posicao = numero_cap
            .as_deref()
            .map(numero_js)
            .filter(|f| f.is_finite())
            .unwrap_or(1e9 + grupos.len() as f64);
        let cap = Capitulo {
            source_id: id_cap,
            key: chave.clone(),
            title: texto(a.get("title").unwrap_or(&nulo), 400),
            number: numero_cap,
            volume,
            alternatives: None,
            language: texto(a.get("translatedLanguage").unwrap_or(&nulo), 16),
            position: posicao,
            page_count: paginas as i64,
            ordem: Ordem::Padrao,
        };
        match grupos.iter_mut().find(|(k, _)| *k == chave) {
            Some((_, versoes)) => versoes.push(cap),
            None => grupos.push((chave, vec![cap])),
        }
    }
    let mut caps: Vec<Capitulo> = grupos
        .into_iter()
        .map(|(_, mut versoes)| {
            ordenar_js(&mut versoes, |a, b| {
                prioridade(&a.language)
                    .cmp(&prioridade(&b.language))
                    .then_with(|| comparar_local(&a.source_id, &b.source_id))
            });
            let mut principal = versoes.remove(0);
            principal.alternatives = Some(versoes);
            principal
        })
        .collect();
    let volume = |c: &Capitulo| c.volume.as_deref().map(numero_js).filter(|f| f.is_finite());
    ordenar_js(&mut caps, |a, b| {
        let por_volume = match (volume(a), volume(b)) {
            (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
            _ => Ordering::Equal,
        };
        por_volume
            .then_with(|| {
                a.position
                    .partial_cmp(&b.position)
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| match &a.number {
                Some(n) => comparar_local(n, b.number.as_deref().unwrap_or("")),
                None => Ordering::Equal,
            })
            .then_with(|| comparar_local(&a.source_id, &b.source_id))
    });
    for (i, c) in caps.iter_mut().enumerate() {
        c.position = i as f64;
    }
    Ok(caps)
}

/// `^[a-f0-9]{32,64}$`
fn hash_valido(s: &str) -> bool {
    (32..=64).contains(&s.len()) && s.bytes().all(|c| matches!(c, b'a'..=b'f' | b'0'..=b'9'))
}

/// `sourcePages(id)`: o servidor "at-home" do capítulo; os nomes são os dos arquivos.
pub fn paginas(id_cap: &str, cancelar: &Cancelar) -> Resultado<Vec<Pagina>> {
    let r = rede::json(
        &format!("{API}/at-home/server/{}?forcePort443=true", id(id_cap)?),
        cancelar,
    )?;
    let base = rede::url_conferida(r.get("baseUrl").and_then(Value::as_str).unwrap_or(""))?;
    paginas_da_resposta(&base, &r)
}

fn paginas_da_resposta(base: &url::Url, r: &Value) -> Resultado<Vec<Pagina>> {
    let hash = r
        .pointer("/chapter/hash")
        .and_then(Value::as_str)
        .unwrap_or("");
    let arquivos = r
        .pointer("/chapter/data")
        .and_then(Value::as_array)
        .filter(|d| (1..=2000).contains(&d.len()));
    let valida = base.path() == "/" && base.query().is_none_or(str::is_empty) && hash_valido(hash);
    let (true, Some(arquivos)) = (valida, arquivos) else {
        return Err(ErroFonte::novo(
            "A fonte retornou uma lista de páginas inválida.",
        ));
    };
    let origem = base.origin().ascii_serialization();
    arquivos
        .iter()
        .map(|f| match f.as_str().filter(|s| nome_de_arquivo(s)) {
            Some(f) => Ok(Pagina {
                name: f.to_string(),
                url: format!("{origem}/data/{hash}/{f}"),
            }),
            None => Err(ErroFonte::novo(
                "A fonte retornou um nome de página inválido.",
            )),
        })
        .collect()
}

/// `coverBytes(work)`: `None` sem `coverFile`.
pub fn capa(obra: &Value, cancelar: &Cancelar) -> Resultado<Option<Vec<u8>>> {
    let Some(arquivo) = obra.get("coverFile").filter(|v| verdade(v)) else {
        return Ok(None);
    };
    let arquivo = arquivo.as_str().unwrap_or_default();
    let id_obra = id(obra.get("sourceId").and_then(Value::as_str).unwrap_or(""))?;
    let url = format!("https://uploads.mangadex.org/covers/{id_obra}/{arquivo}.256.jpg");
    Ok(Some(
        rede::bytes(&url, true, cancelar, &rede::Opcoes::default())?.bytes,
    ))
}

/// `workMatch`: como algum nome da obra (principal, original ou alternativo) bate com os títulos.
fn casa_nomes(obra: &Value, titulos_conhecidos: &[String]) -> Option<Casamento> {
    let mut nomes: Vec<&str> = vec![
        obra.get("title").and_then(Value::as_str).unwrap_or(""),
        obra.get("originalTitle")
            .and_then(Value::as_str)
            .unwrap_or(""),
    ];
    if let Some(apelidos) = obra.get("aliases").and_then(Value::as_array) {
        nomes.extend(apelidos.iter().filter_map(|a| a.get("title")?.as_str()));
    }
    let tipos: Vec<Option<Casamento>> = nomes
        .into_iter()
        .filter(|n| !n.is_empty())
        .map(|n| titulos::casamento(n, titulos_conhecidos))
        .collect();
    [Casamento::Exato, Casamento::Artigo]
        .into_iter()
        .find(|t| tipos.contains(&Some(*t)))
}

/// `findOnMangaDex(titles, signal, work)`: a obra achada por um dos 3 primeiros títulos, com um
/// nome igual e, quando há ficha, sem contradição de origem e personagens (`sameWork`).
pub fn achar(
    titulos_conhecidos: &[String],
    cancelar: &Cancelar,
    obra: Option<&Value>,
) -> Resultado<Option<Value>> {
    for titulo in titulos_conhecidos.iter().take(3) {
        // Casar uma obra já adicionada não mostra nada novo, mas pornografia fica de fora para não
        // ligar uma obra comum a um derivado +18 de mesmo nome.
        let todas = Filtros {
            erotica: true,
            ..Filtros::default()
        };
        for resultado in buscar(titulo, cancelar, false, &todas)? {
            if let Some(tipo) = casa_nomes(&resultado, titulos_conhecidos)
                && obra.is_none_or(|o| mesma_obra::mesma_obra(o, &resultado, tipo))
            {
                return Ok(Some(resultado));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn fixture(nome: &str) -> String {
        let caminho = format!("{}/src/fontes/testes/{nome}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(caminho).unwrap()
    }

    fn json_de(nome: &str) -> Value {
        serde_json::from_str(&fixture(nome)).unwrap()
    }

    #[test]
    fn filtros_da_busca() {
        let acao = "391b0423-d847-456f-aff0-8b0cfc03066b";
        let f = Filtros::novos(acao, "seinen", "completed", false).unwrap();
        assert!(f.ativos());
        assert_eq!(
            url_da_busca("", true, &f).unwrap(),
            format!(
                "{API}/manga?limit=30&order[followedCount]=desc&hasAvailableChapters=true\
                 &contentRating[]=safe&contentRating[]=suggestive&includedTags[]={acao}\
                 &publicationDemographic[]=seinen&status[]=completed&{INCLUI}"
            )
        );
        // Sem filtro, o texto continua obrigatório e o +18 só entra quando ligado.
        let nada = Filtros::novos("", "", "", true).unwrap();
        assert!(!nada.ativos());
        assert!(url_da_busca(" ", true, &nada).is_err());
        let u = url_da_busca("solo", false, &nada).unwrap();
        assert!(u.contains("&title=solo&contentRating[]=safe&contentRating[]=suggestive&contentRating[]=erotica&contentRating[]=pornographic&"), "{u}");
        let casar = Filtros {
            erotica: true,
            ..Filtros::default()
        };
        let u = url_da_busca("solo", false, &casar).unwrap();
        assert!(
            u.contains("&contentRating[]=suggestive&contentRating[]=erotica&"),
            "{u}"
        );
        assert!(!u.contains("pornographic"), "{u}");
        for (g, p, st) in [
            ("x&status[]=x", "", ""),
            ("", "kodomo", ""),
            ("", "", "hiatus"),
            ("", "Seinen", ""),
        ] {
            assert_eq!(
                Filtros::novos(g, p, st, false).unwrap_err().mensagem,
                "Filtro inválido."
            );
        }
    }

    #[test]
    fn identificador() {
        let u = "FC46279F-93ea-46ba-87ec-c5ea48196df3";
        assert_eq!(id(u).unwrap(), u);
        let e = id("fc46279f-93ea-46ba-87ec-c5ea48196df").unwrap_err();
        assert_eq!(e.mensagem, "Identificador da obra ou capítulo inválido.");
        assert!(!e.retentavel);
        assert!(id("fc46279f_93ea-46ba-87ec-c5ea48196df3").is_err());
        assert!(id("gc46279f-93ea-46ba-87ec-c5ea48196df3").is_err());
    }

    #[test]
    fn descricao_sem_links_nem_tags() {
        let d = json!("Veja [o site](https://x.y) e <b>isto</b> [sem] [](a) [x](sem fim <i");
        assert_eq!(
            limpar_descricao(&d),
            "Veja o site e isto [sem] [](a) [x](sem fim <i"
        );
        assert_eq!(limpar_descricao(&json!("a [b\n]c] (d)")), "a [b\n]c] (d)");
        assert_eq!(limpar_descricao(&json!("[a[b](c)")), "a[b");
        assert_eq!(limpar_descricao(&json!(5)), "");
    }

    #[test]
    fn rotulos() {
        for (e, s) in [
            ("007", "7"),
            ("0", "0"),
            ("000", "0"),
            ("0.5", "0.5"),
            ("00.5", "0.5"),
            ("10", "10"),
            ("0a", "0a"),
            ("00a", "0a"),
            ("a0", "a0"),
        ] {
            assert_eq!(rotulo(e), s, "{e}");
        }
    }

    #[test]
    fn corte_utf16_e_trim() {
        assert_eq!(cortar("ab😀c", 3), "ab");
        assert_eq!(cortar("ab😀c", 4), "ab😀");
        assert_eq!(cortar("abc", 40), "abc");
        assert_eq!(aparar("\u{feff} a \u{a0}"), "a");
        assert_eq!(aparar("\u{85}a"), "\u{85}a");
    }

    /// Saídas do `Array.prototype.sort` do Node 24 (`ordem-js.json`) com um comparador sem ordem
    /// total, o mesmo de `comparador_de_teste` escrito em JavaScript.
    #[test]
    fn ordem_igual_a_do_v8() {
        let casos = json_de("ordem-js.json");
        for caso in casos.as_array().unwrap() {
            let lista = |k: &str| -> Vec<usize> {
                caso[k]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_u64().unwrap() as usize)
                    .collect()
            };
            let semente = caso["semente"].as_u64().unwrap();
            let mut v = lista("entrada");
            let n = v.len();
            ordenar_js(&mut v, |a, b| comparador_de_teste(semente, *a, *b));
            assert_eq!(v, lista("saida"), "n={n} semente={semente}");
        }
        let mut v: Vec<i32> = (0..500).map(|i| (i * 7919) % 503).collect();
        let mut certo = v.clone();
        certo.sort();
        ordenar_js(&mut v, |a, b| a.cmp(b));
        assert_eq!(v, certo);
    }

    /// Quase em ordem (força as corridas longas e o galope), com 1 em cada 9 pares invertido.
    pub(crate) fn comparador_de_teste(semente: u64, a: usize, b: usize) -> Ordering {
        let (x, y) = (a as u64, b as u64);
        let h = (x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503) ^ semente) % 9;
        if a == b {
            Ordering::Equal
        } else if h == 0 {
            b.cmp(&a)
        } else {
            (a / 3).cmp(&(b / 3))
        }
    }

    /// A ficha guardada pela ponte em `catalog_cache` para a mesma resposta da API.
    #[test]
    fn ficha_igual_a_da_ponte() {
        let item = json_de("mangadex-obra.json");
        let esperado = fixture("mangadex-obra-ponte.json");
        assert_eq!(
            obra_do_item(&item["data"]).unwrap().to_string(),
            esperado.trim()
        );
        let mut ruim = item["data"].clone();
        ruim["id"] = json!("x");
        assert!(obra_do_item(&ruim).is_err());
    }

    #[test]
    fn ficha_sem_dados() {
        let o = obra_do_item(&json!({"id": "fc46279f-93ea-46ba-87ec-c5ea48196df3", "attributes": {
            "title": {"ja": ""}, "altTitles": [{"en": ""}, 5],
            "description": {"xx-yy-zz": "a", "fr": " ", "es-la": "b"},
            "links": {"raw": "https://a.com:443/x#", "engtl": "http://b.com", "al": "12345678901", "mal": "9"},
            "year": 2001.0, "tags": [{"attributes": {"name": {"pt-br": "", "en": "Ação"}}}]
        }}))
        .unwrap();
        assert_eq!(
            o.to_string(),
            r#"{"source":"mangadex","sourceId":"fc46279f-93ea-46ba-87ec-c5ea48196df3","title":"Obra sem título","originalTitle":"","aliases":[{"language":"ja","title":""},{"language":"en","title":""}],"description":"a","descriptionLanguage":"xx-yy-zz","descriptions":{"es-la":"b"},"originalLanguage":"","authors":[],"genres":["Ação"],"publicationLinks":[{"kind":"original","url":"https://a.com/x#"}],"trackers":{"mal":"9"},"year":2001,"coverFile":null}"#
        );
    }

    /// O `feed` de uma obra pequena e as linhas de `work_source_versions` que a ponte guardou.
    #[test]
    fn consolidar_como_a_ponte() {
        let feed = json_de("mangadex-feed.json");
        let caps = consolidar(feed["data"].as_array().unwrap()).unwrap();
        let banco: Vec<String> = fixture("mangadex-feed-ponte.txt")
            .lines()
            .map(String::from)
            .collect();
        let todas: Vec<String> = caps
            .iter()
            .flat_map(|c| std::iter::once(c).chain(c.alternatives.iter().flatten()))
            .map(|c| c.json_do_banco().to_string())
            .collect();
        assert!(!banco.is_empty());
        for linha in &banco {
            // As principais guardam o capítulo inteiro da biblioteca: só os campos da fonte contam.
            assert!(todas.contains(&campos_da_fonte(linha)), "faltou {linha}");
        }
        let posicoes: Vec<f64> = caps.iter().map(|c| c.position).collect();
        assert_eq!(
            posicoes,
            (0..caps.len()).map(|i| i as f64).collect::<Vec<_>>()
        );
    }

    /// Uma linha de `work_source_versions.metadata_json` na ordem padrão, só com os campos da fonte.
    pub(crate) fn campos_da_fonte(linha: &str) -> String {
        let v: Value = serde_json::from_str(linha).unwrap();
        let mut m = Map::new();
        for k in [
            "sourceId",
            "key",
            "number",
            "volume",
            "title",
            "language",
            "position",
            "pageCount",
        ] {
            m.insert(k.into(), v[k].clone());
        }
        let texto = Value::Object(m).to_string();
        if linha.starts_with(r#"{"sourceId""#) {
            assert_eq!(texto, linha);
        }
        texto
    }

    #[test]
    fn consolidar_regras() {
        let item = |id: &str, cap: Value, vol: Value, lingua: &str, paginas: Value| {
            json!({"id": id, "attributes": {"chapter": cap, "volume": vol, "title": null,
                "translatedLanguage": lingua, "externalUrl": null, "pages": paginas}})
        };
        let ids: Vec<String> = (0..8)
            .map(|i| format!("0000000{i}-0000-4000-8000-000000000000"))
            .collect();
        let itens = vec![
            item(&ids[0], json!("02"), json!("1"), "en", json!(10)),
            item(&ids[1], json!("2"), json!("1"), "pt-br", json!(11)),
            item(&ids[2], json!(null), json!(null), "en", json!(3)),
            item(&ids[3], json!("1"), json!(null), "fr", json!(5)),
            item(&ids[4], json!("1"), json!(null), "ja", json!(5)),
            item(&ids[5], json!("3"), json!(null), "en", json!(0)),
            item(&ids[6], json!("4"), json!(null), "en", json!(2.5)),
            json!({"id": ids[7], "attributes": {"chapter": "5", "externalUrl": "https://x", "pages": 1}}),
        ];
        let caps = consolidar(&itens).unwrap();
        let especial = format!("special:{}", ids[2]);
        let chaves: Vec<(&str, f64)> = caps.iter().map(|c| (c.key.as_str(), c.position)).collect();
        assert_eq!(
            chaves,
            [
                ("chapter:1", 0.0),
                ("chapter:2:volume:1", 1.0),
                (especial.as_str(), 2.0)
            ]
        );
        assert_eq!(caps[0].source_id, ids[4]);
        assert_eq!(caps[0].alternatives.as_ref().unwrap()[0].source_id, ids[3]);
        assert_eq!(caps[1].source_id, ids[1]);
        let alt = &caps[1].alternatives.as_ref().unwrap()[0];
        assert_eq!((alt.number.as_deref(), alt.position), (Some("02"), 2.0));
        assert_eq!(
            caps[2].json().to_string(),
            format!(
                r#"{{"sourceId":"{0}","key":"special:{0}","number":null,"volume":null,"title":"","language":"en","position":2,"pageCount":3,"alternatives":[]}}"#,
                ids[2]
            )
        );
        let mut ruim = itens[0].clone();
        ruim["id"] = json!("nada");
        assert!(consolidar(&[ruim]).is_err());
    }

    #[test]
    fn paginas_do_servidor() {
        let r = json_de("mangadex-paginas.json");
        let base = url::Url::parse(r["baseUrl"].as_str().unwrap()).unwrap();
        let p = paginas_da_resposta(&base, &r).unwrap();
        let hash = r["chapter"]["hash"].as_str().unwrap();
        assert_eq!(p.len(), r["chapter"]["data"].as_array().unwrap().len());
        assert_eq!(
            p[0].url,
            format!(
                "{}/data/{hash}/{}",
                base.as_str().trim_end_matches('/'),
                p[0].name
            )
        );
        let erro = |r: &Value, base: &str| {
            paginas_da_resposta(&url::Url::parse(base).unwrap(), r)
                .unwrap_err()
                .mensagem
        };
        let invalida = "A fonte retornou uma lista de páginas inválida.";
        assert_eq!(erro(&r, "https://x.org/a/"), invalida);
        assert_eq!(erro(&r, "https://x.org/?a=1"), invalida);
        assert!(paginas_da_resposta(&url::Url::parse("https://x.org/?").unwrap(), &r).is_ok());
        let mut ruim = r.clone();
        ruim["chapter"]["hash"] = json!("ABCDEF0123456789abcdef0123456789");
        assert_eq!(erro(&ruim, "https://x.org/"), invalida);
        ruim = r.clone();
        ruim["chapter"]["data"] = json!([]);
        assert_eq!(erro(&ruim, "https://x.org/"), invalida);
        ruim = r.clone();
        ruim["chapter"]["data"][0] = json!("../a.png");
        assert_eq!(
            erro(&ruim, "https://x.org/"),
            "A fonte retornou um nome de página inválido."
        );
    }

    #[test]
    fn consulta_curta_ou_longa() {
        let c = Cancelar::novo();
        let msg = "Digite de 2 a 160 caracteres para buscar a obra.";
        assert_eq!(
            buscar(" a ", &c, true, &Filtros::default())
                .unwrap_err()
                .mensagem,
            msg
        );
        assert_eq!(
            buscar(&"a".repeat(161), &c, true, &Filtros::default())
                .unwrap_err()
                .mensagem,
            msg
        );
        assert!(conferir_consulta(&"😀".repeat(80)).is_ok());
        assert!(conferir_consulta(&"😀".repeat(81)).is_err());
    }

    #[test]
    fn capa_sem_arquivo() {
        assert_eq!(
            capa(&json!({"coverFile": null}), &Cancelar::novo()).unwrap(),
            None
        );
    }

    /// A biblioteca de teste, só leitura.
    pub(crate) fn banco_de_teste() -> rusqlite::Connection {
        let caminho = format!(
            "{}/Projetos/KOMA-Rust/biblioteca-teste/local.sqlite",
            std::env::var("HOME").unwrap()
        );
        rusqlite::Connection::open_with_flags(caminho, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap()
    }

    /// Cada versão guardada de cada obra MangaDex continua no índice de agora, com os mesmos
    /// dados da fonte; com `KOMA_PONTE_MANGADEX`, o índice inteiro é igual ao da ponte.
    #[test]
    #[ignore = "rede e biblioteca de teste"]
    fn ao_vivo_capitulos_iguais_ao_banco() {
        let banco = banco_de_teste();
        let obras: Vec<(i64, String)> = banco
            .prepare("SELECT id, source_id FROM works WHERE source = 'mangadex' ORDER BY id")
            .unwrap()
            .query_map([], |l| Ok((l.get(0)?, l.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(obras.len() >= 8);
        let mut falhas = Vec::new();
        for (obra, uuid) in obras {
            let caps = capitulos(&uuid, &Cancelar::novo()).unwrap();
            // Com `KOMA_PONTE_MANGADEX=<pasta>`, o índice inteiro tem de ser igual ao que a ponte
            // gravou em `<pasta>/<uuid>.json` (`listSourceChapters`) logo antes.
            if let Ok(pasta) = std::env::var("KOMA_PONTE_MANGADEX") {
                let ponte = std::fs::read_to_string(format!("{pasta}/{uuid}.json")).unwrap();
                let ponte: Value = serde_json::from_str(&ponte).unwrap();
                let feitos: Vec<Value> = caps.iter().map(Capitulo::json).collect();
                assert_eq!(
                    Value::Array(feitos).to_string(),
                    ponte.to_string(),
                    "ponte {uuid}"
                );
                println!("obra {obra}: índice igual ao da ponte");
            }
            let mut feitos = std::collections::HashMap::new();
            for c in &caps {
                for v in std::iter::once(c).chain(c.alternatives.iter().flatten()) {
                    feitos.insert(
                        v.source_id.clone(),
                        (v.key.clone(), v.json_do_banco().to_string()),
                    );
                }
            }
            let guardados: Vec<(String, String, String)> = banco
                .prepare(
                    "SELECT source_id, chapter_key, metadata_json FROM work_source_versions
                     WHERE work_id = ?1 AND source_id NOT LIKE 'https%'",
                )
                .unwrap()
                .query_map([obra], |l| Ok((l.get(0)?, l.get(1)?, l.get(2)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            // O banco guarda a saída da junção de fontes (`chapter-sources.ts`), que troca `key`
            // e renumera `position`; o título pode ter sido editado no MangaDex depois. O que a
            // fonte decide sozinha e não muda (número, volume, língua, páginas) tem de bater.
            let fixos = |j: &str| {
                let v: Value = serde_json::from_str(j).unwrap();
                ["sourceId", "number", "volume", "language", "pageCount"].map(|k| v[k].clone())
            };
            let (mut iguais, mut juntados, mut faltam, mut diferentes) =
                (0, 0, Vec::new(), Vec::new());
            for (id, chave, meta) in &guardados {
                match feitos.get(id) {
                    None => faltam.push(id.clone()),
                    Some((k, j)) if k == chave && *j == campos_da_fonte(meta) => iguais += 1,
                    Some((_, j)) if fixos(j) == fixos(meta) => {
                        juntados += 1;
                        if juntados <= 2 {
                            println!("  juntado: {meta}\n     rust: {j}");
                        }
                    }
                    Some((_, j)) => diferentes.push(format!("{meta}\n  rust: {j}")),
                }
            }
            println!(
                "obra {obra}: {} guardadas, {iguais} iguais, {juntados} só com key/posição/título da junção, {} faltam, {} diferentes, {} capítulos",
                guardados.len(),
                faltam.len(),
                diferentes.len(),
                caps.len()
            );
            for d in diferentes.iter().take(3) {
                println!("  {d}");
            }
            for f in faltam.iter().take(3) {
                println!("  falta {f}");
            }
            if !(diferentes.is_empty() && faltam.is_empty()) {
                falhas.push(obra);
            }
        }
        assert!(falhas.is_empty(), "obras com diferença: {falhas:?}");
    }

    /// As páginas guardadas de dois capítulos têm o mesmo nome e a URL no formato da fonte.
    #[test]
    #[ignore = "rede e biblioteca de teste"]
    fn ao_vivo_paginas() {
        let banco = banco_de_teste();
        for capitulo in [307946, 286582] {
            let (id, guardadas): (String, i64) = banco
                .query_row(
                    "SELECT source_id, page_count FROM work_chapters WHERE id = ?1",
                    [capitulo],
                    |l| Ok((l.get(0)?, l.get(1)?)),
                )
                .unwrap();
            let nomes: Vec<String> = banco
                .prepare(
                    "SELECT source_file FROM work_pages WHERE chapter_id = ?1 ORDER BY page_index",
                )
                .unwrap()
                .query_map([capitulo], |l| l.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            let paginas = paginas(&id, &Cancelar::novo()).unwrap();
            println!(
                "capítulo {capitulo}: {} guardadas, {} agora",
                guardadas,
                paginas.len()
            );
            assert_eq!(paginas.len() as i64, guardadas);
            assert_eq!(
                paginas.iter().map(|p| p.name.clone()).collect::<Vec<_>>(),
                nomes
            );
            for p in &paginas {
                let url = url::Url::parse(&p.url).unwrap();
                let partes: Vec<&str> = url.path().split('/').collect();
                assert_eq!(url.scheme(), "https");
                assert_eq!((partes[1], partes[3]), ("data", p.name.as_str()));
                assert!(hash_valido(partes[2]) && partes.len() == 4);
            }
        }
    }

    /// Três buscas: cada obra que já está no cache do catálogo sai com os mesmos campos.
    #[test]
    #[ignore = "rede e biblioteca de teste"]
    fn ao_vivo_busca_campos() {
        let banco = banco_de_teste();
        for consulta in [
            "The Eminence in Shadow",
            "Damn Reincarnation",
            "Absolute Sword Sense",
        ] {
            let obras =
                resultados(consulta, &Cancelar::novo(), false, &Filtros::default()).unwrap();
            // Com `KOMA_PONTE_MANGADEX`, a lista na ordem da API é igual à da ponte
            // (`searchCatalog` com a nota zerada), gravada em `<pasta>/busca <consulta>.json`.
            if let Ok(pasta) = std::env::var("KOMA_PONTE_MANGADEX") {
                let ponte =
                    std::fs::read_to_string(format!("{pasta}/busca {consulta}.json")).unwrap();
                let ponte: Value = serde_json::from_str(&ponte).unwrap();
                assert_eq!(
                    Value::Array(obras.clone()).to_string(),
                    ponte.to_string(),
                    "{consulta}"
                );
                println!("{consulta}: lista igual à da ponte");
            }
            let mut achadas = 0;
            for obra in &obras {
                let id = obra["sourceId"].as_str().unwrap();
                let Ok(guardada) = banco.query_row(
                    "SELECT metadata_json FROM catalog_cache WHERE source_id = ?1",
                    [id],
                    |l| l.get::<_, String>(0),
                ) else {
                    continue;
                };
                achadas += 1;
                let guardada: Value = serde_json::from_str(&guardada).unwrap();
                let chaves = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
                // Linhas antigas do cache vieram de antes de `descriptions`, `publicationLinks` e
                // `trackers`: as chaves que elas têm saem na mesma ordem.
                let antigas = chaves(&guardada);
                let novas: Vec<String> = chaves(obra)
                    .into_iter()
                    .filter(|k| guardada.get(k).is_some())
                    .collect();
                assert_eq!(novas, antigas, "{id}");
                if guardada.get("trackers").is_some() {
                    assert_eq!(chaves(obra), antigas, "{id}");
                }
                let mudaram: Vec<&String> = guardada
                    .as_object()
                    .unwrap()
                    .iter()
                    .filter(|(k, v)| obra[k.as_str()] != **v)
                    .map(|(k, _)| k)
                    .collect();
                println!("{consulta} / {id}: campos diferentes {mudaram:?}");
                for k in ["source", "sourceId", "title", "originalTitle"] {
                    assert_eq!(obra[k], guardada[k], "{id} {k}");
                }
            }
            println!("{consulta}: {} resultados, {achadas} no cache", obras.len());
            assert!(achadas > 0);
        }
    }
}
