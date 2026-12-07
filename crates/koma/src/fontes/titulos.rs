//! Os títulos (`lib/works.ts` e a busca por título de `aggregators.ts`). Parte C.
//!
//! Sem biblioteca de expressões: as poucas expressões da ponte são lidas à mão aqui, com o mesmo
//! Unicode do Node (`unicode.rs`) e o mesmo conjunto de espaços do JavaScript.

use std::cell::Cell;

use serde_json::Value;

mod unicode;

fn na_tabela(t: &[(u32, u32)], c: char) -> bool {
    let c = c as u32;
    let i = t.partition_point(|&(ini, _)| ini <= c);
    i > 0 && c <= t[i - 1].1
}

/// `\p{L}`.
pub(crate) fn letra(c: char) -> bool {
    na_tabela(unicode::LETRAS, c)
}

/// `\p{N}`.
pub(crate) fn numero(c: char) -> bool {
    na_tabela(unicode::NUMEROS, c)
}

/// `\p{Lu}`.
pub(crate) fn maiuscula(c: char) -> bool {
    na_tabela(unicode::MAIUSCULAS, c)
}

/// `\s` (e o que `String.prototype.trim` tira) no JavaScript.
pub(crate) fn espaco(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// `String.prototype.trim`.
pub(crate) fn aparar(s: &str) -> &str {
    s.trim_matches(espaco)
}

/// `.length` de uma string do JavaScript.
pub(crate) fn tamanho(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `NFKD` de um caractere sem as marcas (`\p{M}`).
fn decompor(c: char, saida: &mut String) {
    let n = c as u32;
    if (0xAC00..=0xD7A3).contains(&n) {
        let s = n - 0xAC00;
        let partes = [0x1100 + s / 588, 0x1161 + (s % 588) / 28, 0x11A7 + s % 28];
        let fim = if s.is_multiple_of(28) { 2 } else { 3 };
        saida.extend(partes[..fim].iter().filter_map(|&p| char::from_u32(p)));
        return;
    }
    if na_tabela(unicode::MARCAS, c) {
        return;
    }
    let t = unicode::DECOMPOSICAO;
    let i = t.partition_point(|&(ini, _, _)| ini <= n);
    if i > 0 && n <= t[i - 1].1 {
        let (ini, _, destino) = t[i - 1];
        saida.extend(char::from_u32(destino + n - ini));
        return;
    }
    match unicode::DECOMPOSICAO_LONGA.binary_search_by_key(&n, |&(k, _)| k) {
        Ok(i) => saida.push_str(unicode::DECOMPOSICAO_LONGA[i].1),
        Err(_) => saida.push(c),
    }
}

/// `normalizeTitle`.
pub fn normalizar(s: &str) -> String {
    let mut d = String::with_capacity(s.len());
    for c in s.chars() {
        decompor(c, &mut d);
    }
    let mut saida = String::with_capacity(d.len());
    let mut vao = false;
    for c in d.to_lowercase().chars() {
        if letra(c) || numero(c) {
            if vao && !saida.is_empty() {
                saida.push(' ');
            }
            vao = false;
            saida.push(c);
        } else {
            vao = true;
        }
    }
    saida
}

/// `.replace(/^the /, '')`.
pub(crate) fn sem_the(s: &str) -> &str {
    s.strip_prefix("the ").unwrap_or(s)
}

fn texto<'a>(v: &'a Value, chave: &str) -> &'a str {
    v.get(chave).and_then(Value::as_str).unwrap_or("")
}

/// `[work.title, work.originalTitle, ...work.aliases.map(a => a.title)]` (ausente = `""`).
pub(crate) fn nomes(obra: &Value) -> Vec<&str> {
    let mut v = vec![texto(obra, "title"), texto(obra, "originalTitle")];
    if let Some(a) = obra.get("aliases").and_then(Value::as_array) {
        v.extend(a.iter().map(|a| texto(a, "title")));
    }
    v
}

/// `titleScore(work, query)`.
pub fn pontuacao(obra: &Value, consulta: &str) -> f64 {
    let agulha = normalizar(consulta);
    let pedacos: Vec<&str> = agulha.split(' ').filter(|t| !t.is_empty()).collect();
    nomes(obra)
        .into_iter()
        .map(|titulo| {
            let valor = normalizar(titulo);
            if valor == agulha {
                return 1000.0;
            }
            if sem_the(&valor) == sem_the(&agulha) {
                return 950.0;
            }
            let palavras: Vec<&str> = valor.split(' ').collect();
            let iguais = pedacos.iter().filter(|t| palavras.contains(t)).count() as f64;
            iguais * 50.0 - (tamanho(&valor) as f64 - tamanho(&agulha) as f64).abs()
        })
        .fold(f64::NEG_INFINITY, f64::max)
}

// A frase de SEO dos sites Madara:
// `/\bread\s+(?:manhwa|manga|manhua|comics?|webtoons?)\s+online\s+(?:for\s+free\s+)?(.{3,600}?)\s+(?:at|on)\s+[\p{L}\s]{0,40}?(?:website|site)\b\.?/iu`
// lida com retrocesso, na mesma ordem de tentativas do JavaScript.

type Segue<'a> = &'a dyn Fn(usize) -> Option<usize>;

struct Frase<'a> {
    t: &'a [char],
    grupo: Cell<(usize, usize)>,
}

/// Comparação sem caixa de `/iu` para as palavras ASCII da frase (o `ſ` vale `s`, o `K` vale `k`).
fn igual_sem_caixa(c: char, letra: char) -> bool {
    c.to_ascii_lowercase() == letra
        || (letra == 's' && c == '\u{17f}')
        || (letra == 'k' && c == '\u{212a}')
}

/// Caractere de palavra do `\b` com `/iu`.
fn de_palavra(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '\u{17f}' || c == '\u{212a}'
}

impl Frase<'_> {
    fn palavra(&self, i: usize, p: &str) -> Option<usize> {
        let mut j = i;
        for l in p.chars() {
            if !self.t.get(j).is_some_and(|&c| igual_sem_caixa(c, l)) {
                return None;
            }
            j += 1;
        }
        Some(j)
    }
    fn limite(&self, i: usize) -> bool {
        let antes = i > 0 && de_palavra(self.t[i - 1]);
        let depois = self.t.get(i).is_some_and(|&c| de_palavra(c));
        antes != depois
    }
    /// `\s+` guloso.
    fn espacos(&self, i: usize, k: Segue) -> Option<usize> {
        let n = self.t[i..].iter().take_while(|&&c| espaco(c)).count();
        (1..=n).rev().find_map(|m| k(i + m))
    }
    /// Alternativas na ordem escrita.
    fn uma_de(&self, i: usize, ps: &[&str], k: Segue) -> Option<usize> {
        ps.iter().find_map(|p| self.palavra(i, p).and_then(k))
    }
    fn em(&self, i: usize) -> Option<usize> {
        const TIPOS: [&str; 7] = [
            "manhwa", "manga", "manhua", "comics", "comic", "webtoons", "webtoon",
        ];
        if !self.limite(i) {
            return None;
        }
        let j = self.palavra(i, "read")?;
        self.espacos(j, &|j| {
            self.uma_de(j, &TIPOS, &|j| {
                self.espacos(j, &|j| {
                    let j = self.palavra(j, "online")?;
                    self.espacos(j, &|j| {
                        let gratis = self.palavra(j, "for").and_then(|j| {
                            self.espacos(j, &|j| {
                                let j = self.palavra(j, "free")?;
                                self.espacos(j, &|j| self.nomes(j))
                            })
                        });
                        gratis.or_else(|| self.nomes(j))
                    })
                })
            })
        })
    }
    /// `(.{3,600}?)\s+(?:at|on)\s+...`
    fn nomes(&self, i: usize) -> Option<usize> {
        for n in 1..=600 {
            let c = *self.t.get(i + n - 1)?;
            if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                return None;
            }
            if n < 3 {
                continue;
            }
            self.grupo.set((i, i + n));
            let fim = self.espacos(i + n, &|j| {
                self.uma_de(j, &["at", "on"], &|j| self.espacos(j, &|j| self.site(j)))
            });
            if fim.is_some() {
                return fim;
            }
        }
        None
    }
    /// `[\p{L}\s]{0,40}?(?:website|site)\b\.?`
    fn site(&self, i: usize) -> Option<usize> {
        for n in 0..=40 {
            if n > 0 {
                let c = *self.t.get(i + n - 1)?;
                // `/iu` também aceita o que dobra para uma letra: só U+0345 fora de `\p{L}`.
                if !(letra(c) || espaco(c) || c == '\u{345}') {
                    return None;
                }
            }
            let fim = self.uma_de(i + n, &["website", "site"], &|j| {
                self.limite(j)
                    .then(|| j + usize::from(self.t.get(j) == Some(&'.')))
            });
            if fim.is_some() {
                return fim;
            }
        }
        None
    }
}

/// `split(/\s*,\s+/)`.
fn separar(t: &[char]) -> Vec<String> {
    let mut partes = Vec::new();
    let (mut p, mut q) = (0, 0);
    while q < t.len() {
        let virgula = q + t[q..].iter().take_while(|&&c| espaco(c)).count();
        let depois = t
            .get(virgula + 1..)
            .map_or(0, |r| r.iter().take_while(|&&c| espaco(c)).count());
        if t.get(virgula) == Some(&',') && depois > 0 {
            partes.push(t[p..q].iter().collect());
            p = virgula + 1 + depois;
            q = p;
        } else {
            q += 1;
        }
    }
    partes.push(t[p..].iter().collect());
    partes
}

/// `seoTitles(description)` -> `(titles, rest)`.
pub fn titulos_seo(texto: &str) -> (Vec<String>, String) {
    let t: Vec<char> = texto.chars().collect();
    let f = Frase {
        t: &t,
        grupo: Cell::new((0, 0)),
    };
    let Some((ini, fim)) = (0..=t.len()).find_map(|i| f.em(i).map(|fim| (i, fim))) else {
        return (Vec::new(), texto.to_string());
    };
    let (a, b) = f.grupo.get();
    let mut titulos: Vec<String> = Vec::new();
    for parte in separar(&t[a..b]) {
        let parte = aparar(&parte);
        if (2..=200).contains(&tamanho(parte)) && !titulos.iter().any(|x| x == parte) {
            titulos.push(parte.to_string());
        }
    }
    let resto: String = t[..ini].iter().chain(&t[fim..]).collect();
    (titulos, aparar(&resto).to_string())
}

/// `searchTitles(work)`.
pub fn titulos_de_busca(obra: &Value) -> Vec<String> {
    const PREFERIDOS: [&str; 5] = ["en", "ja-ro", "ko-ro", "zh-ro", "und"];
    let peso = |l: &str| {
        PREFERIDOS
            .iter()
            .position(|p| *p == l)
            .map_or(99, |i| i + 1)
    };
    let mut apelidos: Vec<(String, Option<String>)> = obra
        .get("aliases")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|a| {
            let titulo = a.get("title").and_then(Value::as_str).map(str::to_string);
            (texto(a, "language").to_string(), titulo)
        })
        .collect();
    let (seo, _) = titulos_seo(texto(obra, "description"));
    apelidos.extend(seo.into_iter().map(|t| ("und".to_string(), Some(t))));
    apelidos.sort_by_key(|(l, _)| peso(l));
    let titulo = |k: &str| obra.get(k).and_then(Value::as_str).map(str::to_string);
    let candidatos = std::iter::once(titulo("title"))
        .chain(
            apelidos
                .into_iter()
                .filter(|(l, _)| PREFERIDOS.contains(&l.as_str()))
                .map(|(_, t)| t),
        )
        .chain(std::iter::once(titulo("originalTitle")));
    // `new Map(...)`: a chave repetida fica no primeiro lugar com o último valor.
    let mut vistos: Vec<(String, String)> = Vec::new();
    for t in candidatos.flatten() {
        if !t.chars().any(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        let chave = normalizar(&t);
        let valor = aparar(&t).to_string();
        match vistos.iter_mut().find(|(k, _)| *k == chave) {
            Some(v) => v.1 = valor,
            None => vistos.push((chave, valor)),
        }
    }
    vistos.into_iter().map(|(_, v)| v).collect()
}

/// `titleMatch(name, titles)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Casamento {
    Exato,
    Artigo,
}

pub fn casamento(nome: &str, titulos: &[String]) -> Option<Casamento> {
    let valor = normalizar(nome);
    let conhecidos: Vec<String> = titulos.iter().map(|t| normalizar(t)).collect();
    if conhecidos.contains(&valor) {
        return Some(Casamento::Exato);
    }
    conhecidos
        .iter()
        .any(|k| sem_the(k) == sem_the(&valor))
        .then_some(Casamento::Artigo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normaliza_como_a_ponte() {
        // Saídas tiradas do Node com o `normalizeTitle` da ponte.
        let casos = [
            ("  Solo Leveling: Ragnarök! ", "solo leveling ragnarok"),
            ("Ｆｕｌｌ－Ｗｉｄｔｈ ①", "full width 1"),
            (
                "나 혼자만 레벨업",
                "\u{1102}\u{1161} \u{1112}\u{1169}\u{11ab}\u{110c}\u{1161}\u{1106}\u{1161}\u{11ab} \u{1105}\u{1166}\u{1107}\u{1166}\u{11af}\u{110b}\u{1165}\u{11b8}",
            ),
            ("ΣΟΦΟΣ", "σοφος"),
            ("Ⓐ ﬁ ½", "a fi 1 2"),
            ("ｶﾞ", "カ"),
            ("İstanbul—Ⅻ", "istanbul xii"),
            ("___", ""),
        ];
        for (de, para) in casos {
            assert_eq!(normalizar(de), para, "{de}");
        }
    }

    #[test]
    fn pontua_como_a_ponte() {
        let obra = json!({"title": "The Demon God", "originalTitle": "", "aliases": [{"title": "Demon God Returns"}]});
        assert_eq!(pontuacao(&obra, "the demon god"), 1000.0);
        assert_eq!(pontuacao(&obra, "Demon God"), 950.0);
        // "demon god x": 2 palavras (100) - |13 - 11| no título, melhor que - |17 - 11|.
        assert_eq!(pontuacao(&obra, "demon god x"), 98.0);
        assert_eq!(pontuacao(&json!({"title": "", "aliases": []}), ""), 1000.0);
    }

    #[test]
    fn frase_de_seo() {
        let (t, r) = titulos_seo(
            "Sinopse. Read manhwa online for free Solo Leveling, Na Honjaman Level Up ,  나 혼자만 레벨업, Solo Leveling at Leitor Um website. Fim",
        );
        assert_eq!(
            t,
            ["Solo Leveling", "Na Honjaman Level Up", "나 혼자만 레벨업"]
        );
        assert_eq!(r, "Sinopse.  Fim");
        let (t, r) = titulos_seo("READ  COMICS ONLINE A, B on our site");
        assert!(t.is_empty());
        assert_eq!(r, "");
        // Sem a frase: o texto volta igual, com espaços.
        assert_eq!(titulos_seo("  nada aqui ").1, "  nada aqui ");
        // `.` não atravessa linha; `\b` exige fim e começo de palavra.
        assert!(
            titulos_seo("Read manga online Abc\ndef at x site")
                .0
                .is_empty()
        );
        assert!(titulos_seo("Read manga online Abc at x sites").0.is_empty());
        assert!(
            titulos_seo("Thread manga online Abc at x site")
                .0
                .is_empty()
        );
        // O nome mais curto possível (preguiçoso) e o `ſ` de `/iu`.
        assert_eq!(
            titulos_seo("read manhua online Abc at Abc at bar ſite.").0,
            ["Abc"]
        );
    }

    #[test]
    fn titulos_para_busca() {
        let obra = json!({
            "title": "Nome Principal",
            "originalTitle": "원제",
            "aliases": [
                {"language": "ko", "title": "Coreano"},
                {"language": "und", "title": "Sem Idioma"},
                {"language": "en", "title": " nome  principal! "},
                {"language": "ja-ro", "title": "Romaji"}
            ],
            "description": "Read manga online Do Seo, Romaji at X site"
        });
        // A chave repetida fica no primeiro lugar com o último valor (o `Map` da ponte).
        assert_eq!(
            titulos_de_busca(&obra),
            ["nome  principal!", "Romaji", "Sem Idioma", "Do Seo"]
        );
    }

    #[test]
    fn casamentos() {
        let t = vec!["The Demon God".to_string(), "Outro".to_string()];
        assert_eq!(casamento("the demon-god", &t), Some(Casamento::Exato));
        assert_eq!(casamento("Demon God", &t), Some(Casamento::Artigo));
        assert_eq!(casamento("Demon", &t), None);
    }

    #[test]
    fn titulos_reais_como_a_ponte() {
        // Saídas do Node com as funções da ponte sobre títulos da biblioteca de teste.
        let d: Value = serde_json::from_str(include_str!("titulos/ponte.json")).unwrap();
        let obras = d["obras"].as_array().unwrap();
        for p in d["normalizar"].as_array().unwrap() {
            assert_eq!(normalizar(p[0].as_str().unwrap()), p[1], "{}", p[0]);
        }
        for p in d["pontuacao"].as_array().unwrap() {
            let obra = &obras[p[0].as_u64().unwrap() as usize];
            let q = p[1].as_str().unwrap();
            assert_eq!(pontuacao(obra, q), p[2].as_f64().unwrap(), "{q}");
        }
        for p in d["casamento"].as_array().unwrap() {
            let obra = &obras[p[1].as_u64().unwrap() as usize];
            let titulos: Vec<String> = nomes(obra).into_iter().map(String::from).collect();
            let esperado = match p[2].as_str() {
                Some("exact") => Some(Casamento::Exato),
                Some("article") => Some(Casamento::Artigo),
                _ => None,
            };
            assert_eq!(
                casamento(p[0].as_str().unwrap(), &titulos),
                esperado,
                "{}",
                p[0]
            );
        }
    }
}
