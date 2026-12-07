//! `aggregator-kit.ts` em Rust, para os conectores nativos (Madara, WEBTOON). Os conectores
//! locais em `.mjs` têm o seu kit em JavaScript (`locais.rs`), com o mesmo comportamento.
//! Parte A.

use std::collections::{HashMap, HashSet};

use scraper::ElementRef;

use super::{Capitulo, Codigo, ErroFonte, Ordem, Pagina, Resultado, rede};

/// `\s` do JavaScript.
pub(crate) fn espaco_js(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// `hasClass(node, name)`.
pub(crate) fn tem_classe(no: &ElementRef, nome: &str) -> bool {
    no.value()
        .attr("class")
        .unwrap_or_default()
        .split(espaco_js)
        .any(|c| c == nome)
}

/// `DomUtils.textContent(node)`: só os textos, sem comentários.
pub(crate) fn conteudo(no: &ElementRef) -> String {
    no.text().collect()
}

/// Junta os espaços e apara, como `.replace(/\s+/g, ' ').trim()`.
pub(crate) fn juntar_espacos(t: &str) -> String {
    t.split(espaco_js)
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `text(node)`.
pub(crate) fn texto(no: Option<&ElementRef>) -> String {
    juntar_espacos(&no.map(conteudo).unwrap_or_default())
}

/// O primeiro descendente (sem contar o próprio) que satisfaz `f`, em ordem de documento.
pub(crate) fn achar<'a>(
    raiz: ElementRef<'a>,
    f: impl Fn(&ElementRef<'a>) -> bool,
) -> Option<ElementRef<'a>> {
    raiz.descendants()
        .skip(1)
        .filter_map(ElementRef::wrap)
        .find(|e| f(e))
}

/// Todos os descendentes (sem contar o próprio) que satisfazem `f`, em ordem de documento.
pub(crate) fn todos<'a>(
    raiz: ElementRef<'a>,
    f: impl Fn(&ElementRef<'a>) -> bool,
) -> Vec<ElementRef<'a>> {
    raiz.descendants()
        .skip(1)
        .filter_map(ElementRef::wrap)
        .filter(|e| f(e))
        .collect()
}

/// Casa `palavra` no começo de `t[i..]` sem caixa; `í` vale `i` em `cap[ií]tulo`.
fn casa(t: &[char], i: usize, palavra: &str) -> Option<usize> {
    let mut j = i;
    for p in palavra.chars() {
        let c = *t.get(j)?;
        let ok = if p == 'í' {
            matches!(c, 'i' | 'I' | 'í' | 'Í')
        } else {
            c.eq_ignore_ascii_case(&p)
        };
        if !ok {
            return None;
        }
        j += 1;
    }
    Some(j)
}

/// `\d+(?:\.\d+)?` a partir de `i`: o fim do número, se houver.
fn numero_em(t: &[char], i: usize) -> Option<usize> {
    let digitos = |k: usize| {
        t.get(k..)
            .unwrap_or_default()
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count()
    };
    let n = digitos(i);
    if n == 0 {
        return None;
    }
    let mut fim = i + n;
    if t.get(fim) == Some(&'.') {
        let m = digitos(fim + 1);
        if m > 0 {
            fim += 1 + m;
        }
    }
    Some(fim)
}

fn palavra_js(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `chapterNumber(title)`.
pub fn numero_do_capitulo(titulo: &str) -> Option<String> {
    let t: Vec<char> = titulo.chars().collect();
    // /\b(?:chapter|episode|ep|ch|cap[ií]tulo)\.?\s*(\d+(?:\.\d+)?)/i
    let achado = (0..t.len())
        .filter(|&i| palavra_js(t[i]) && (i == 0 || !palavra_js(t[i - 1])))
        .find_map(|i| {
            ["chapter", "episode", "ep", "ch", "capítulo"]
                .iter()
                .find_map(|p| {
                    let mut j = casa(&t, i, p)?;
                    if t.get(j) == Some(&'.') {
                        j += 1;
                    }
                    while t.get(j).is_some_and(|c| espaco_js(*c)) {
                        j += 1;
                    }
                    numero_em(&t, j).map(|fim| t[j..fim].iter().collect::<String>())
                })
        })
        .or_else(|| {
            // /^#?\s*(\d+(?:\.\d+)?)\s*$/ no título aparado
            let a: Vec<char> = crate::chaves::trim_js(titulo).chars().collect();
            let mut j = usize::from(a.first() == Some(&'#'));
            while a.get(j).is_some_and(|c| espaco_js(*c)) {
                j += 1;
            }
            let fim = numero_em(&a, j)?;
            a[fim..]
                .iter()
                .all(|c| espaco_js(*c))
                .then(|| a[j..fim].iter().collect())
        })?;
    // .replace(/^0+(?=\d)/, '')
    let zeros = achado.bytes().take_while(|b| *b == b'0').count();
    let corte = if achado[zeros..].starts_with(|c: char| c.is_ascii_digit()) {
        zeros
    } else {
        zeros.saturating_sub(1)
    };
    Some(achado[corte..].to_string())
}

/// `chapter(sourceId, number, title, language)`. A ordem das chaves do literal da ponte é a
/// padrão (`sourceId, key, number, volume, title, ...`).
pub fn capitulo(source_id: &str, numero: Option<String>, titulo: &str, idioma: &str) -> Capitulo {
    Capitulo {
        source_id: source_id.to_string(),
        key: match &numero {
            Some(n) if !n.is_empty() => format!("chapter:{n}"),
            _ => format!("special:{source_id}"),
        },
        title: titulo.to_string(),
        number: numero,
        volume: None,
        alternatives: None,
        language: idioma.to_string(),
        position: 0.0,
        page_count: 0,
        ordem: Ordem::Padrao,
    }
}

/// `ordered(items, label)`.
pub fn ordenados(itens: Vec<Capitulo>, rotulo: &str) -> Resultado<Vec<Capitulo>> {
    // `new Map(...)`: a posição é a da primeira vez que o id aparece; o valor, o da última.
    let mut lugar: HashMap<String, usize> = HashMap::new();
    let mut unicos: Vec<Capitulo> = Vec::new();
    for item in itens {
        match lugar.get(&item.source_id) {
            Some(&i) => unicos[i] = item,
            None => {
                lugar.insert(item.source_id.clone(), unicos.len());
                unicos.push(item);
            }
        }
    }
    if unicos.is_empty() {
        return Err(ErroFonte::retentavel(format!(
            "{rotulo} não retornou o índice de capítulos."
        )));
    }
    // Inserção estável que só move quando `a - b < 0`, como a comparação do JavaScript: um
    // número que vira NaN (`1.2.3`) não derruba a ordenação.
    // shortcut: igual ao `sort` do V8 sempre que não há NaN; com NaN a ordem pode diferir.
    let mut ordem: Vec<(f64, Capitulo)> = Vec::with_capacity(unicos.len());
    for c in unicos {
        let n = c
            .number
            .as_deref()
            .map_or(1e9, crate::biblioteca::numero_js);
        let mut i = ordem.len();
        while i > 0 && n - ordem[i - 1].0 < 0.0 {
            i -= 1;
        }
        ordem.insert(i, (n, c));
    }
    Ok(ordem
        .into_iter()
        .enumerate()
        .map(|(i, (_, mut c))| {
            c.position = i as f64;
            c
        })
        .collect())
}

/// `pageList(urls, label)`.
pub fn lista_de_paginas(urls: Vec<String>, rotulo: &str) -> Resultado<Vec<Pagina>> {
    if urls.is_empty() || urls.len() > 2000 {
        return Err(ErroFonte::com(
            format!("{rotulo} lista este capítulo, mas não disponibilizou as páginas."),
            true,
            Codigo::ConteudoIndisponivel,
        ));
    }
    if urls.iter().collect::<HashSet<_>>().len() != urls.len() {
        return Err(ErroFonte::retentavel(format!(
            "{rotulo} retornou páginas repetidas."
        )));
    }
    Ok(urls
        .into_iter()
        .enumerate()
        .map(|(i, url)| {
            let caminho = url::Url::parse(&url)
                .map(|u| u.path().to_ascii_lowercase())
                .unwrap_or_default();
            let extensao = ["jpeg", "jpg", "png", "webp", "avif"]
                .into_iter()
                .find(|e| caminho.ends_with(&format!(".{e}")))
                .unwrap_or("jpg");
            Pagina {
                name: format!("page-{:04}.{extensao}", i + 1),
                url,
            }
        })
        .collect())
}

/// `allowedImage(value, base, hostPattern, label)`; `host_ok` faz o papel da regex.
pub fn imagem_permitida(
    valor: &str,
    base: &str,
    host_ok: &dyn Fn(&str) -> bool,
    rotulo: &str,
) -> Resultado<String> {
    // Um endereço que nem se monta é tratado como destino não permitido.
    let junto = url::Url::parse(base)
        .and_then(|b| b.join(crate::chaves::trim_js(valor)))
        .map_err(|_| ErroFonte::destino_bloqueado())?;
    let url = rede::url_conferida(junto.as_str())?;
    if !host_ok(url.host_str().unwrap_or_default()) {
        return Err(ErroFonte::com(
            format!("{rotulo} retornou uma imagem de outro serviço."),
            false,
            Codigo::DestinoBloqueado,
        ));
    }
    Ok(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeros_de_capitulo() {
        let casos = [
            ("Chapter 12", Some("12")),
            ("Episode 007", Some("7")),
            ("Ep. 3.5 - Fim", Some("3.5")),
            ("ch.0", Some("0")),
            ("CH 00.5", Some("0.5")),
            ("Capítulo 4", Some("4")),
            ("CAPÍTULO 40", Some("40")),
            ("capitulo10", Some("10")),
            ("Season 2 Chapter 5", Some("5")),
            ("Chapters 5", None),
            ("Prologue", None),
            ("  #12  ", Some("12")),
            ("# 3.25", Some("3.25")),
            ("12a", None),
            ("1.2.3", None),
            ("Mychapter 4", None),
            ("Chapter\u{a0}9", Some("9")),
            ("Chapter 5.", Some("5")),
            ("Chapter 5.x", Some("5")),
            ("Chapter 1 ch 2", Some("1")),
            ("Epílogo", None),
            ("", None),
        ];
        for (t, n) in casos {
            assert_eq!(numero_do_capitulo(t).as_deref(), n, "{t:?}");
        }
    }

    #[test]
    fn capitulo_do_kit() {
        let c = capitulo("https://x.com/m/a/c-1/", Some("1".into()), "", "en");
        assert_eq!(
            c.json().to_string(),
            r#"{"sourceId":"https://x.com/m/a/c-1/","key":"chapter:1","number":"1","volume":null,"title":"","language":"en","position":0,"pageCount":0}"#
        );
        let s = capitulo("https://x.com/m/a/extra/", None, "Extra", "en");
        assert_eq!(s.key, "special:https://x.com/m/a/extra/");
    }

    #[test]
    fn ordena_como_a_ponte() {
        let c = |id: &str, n: Option<&str>, t: &str| capitulo(id, n.map(String::from), t, "en");
        let lista = vec![
            c("a", Some("10"), ""),
            c("b", Some("2"), ""),
            c("x", None, "extra"),
            c("a", Some("1"), "de novo"),
            c("d", Some("2"), "empate"),
            c("e", Some("1.5"), ""),
        ];
        let r = ordenados(lista, "Teste").unwrap();
        let ids: Vec<(&str, f64)> = r
            .iter()
            .map(|c| (c.source_id.as_str(), c.position))
            .collect();
        // `a` fica com o valor da última vez (número 1) e entra na ordem pelo número.
        assert_eq!(
            ids,
            [("a", 0.0), ("e", 1.0), ("b", 2.0), ("d", 3.0), ("x", 4.0)]
        );
        assert_eq!(r[0].title, "de novo");
        let e = ordenados(vec![], "WEBTOON").unwrap_err();
        assert_eq!(
            (e.mensagem.as_str(), e.retentavel),
            ("WEBTOON não retornou o índice de capítulos.", true)
        );
    }

    #[test]
    fn lista_de_paginas_da_ponte() {
        let p = lista_de_paginas(
            vec![
                "https://x.com/a/001.JPG?x=1".into(),
                "https://x.com/a/002.webp".into(),
                "https://x.com/a/003.gif".into(),
                "https://x.com/a/004.jpeg".into(),
            ],
            "Teste",
        )
        .unwrap();
        let nomes: Vec<&str> = p.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            nomes,
            [
                "page-0001.jpg",
                "page-0002.webp",
                "page-0003.jpg",
                "page-0004.jpeg"
            ]
        );
        let e = lista_de_paginas(vec![], "Teste").unwrap_err();
        assert_eq!(
            (e.mensagem.as_str(), e.retentavel, e.codigo),
            (
                "Teste lista este capítulo, mas não disponibilizou as páginas.",
                true,
                Codigo::ConteudoIndisponivel
            )
        );
        let e = lista_de_paginas(vec!["https://x.com/1".into(); 2], "Teste").unwrap_err();
        assert_eq!(e.mensagem, "Teste retornou páginas repetidas.");
        assert!(lista_de_paginas(vec!["https://x.com/1".into(); 2001], "T").is_err());
    }

    #[test]
    fn imagem_do_host_certo() {
        let ok = |h: &str| h == "webtoon-phinf.pstatic.net";
        let base = "https://www.webtoons.com/en/a/b/c/viewer?title_no=1&episode_no=2";
        assert_eq!(
            imagem_permitida(
                " https://webtoon-phinf.pstatic.net/a b.jpg ",
                base,
                &ok,
                "W"
            )
            .unwrap(),
            "https://webtoon-phinf.pstatic.net/a%20b.jpg"
        );
        let e = imagem_permitida("/x.jpg", base, &ok, "WEBTOON").unwrap_err();
        assert_eq!(
            (e.mensagem.as_str(), e.codigo),
            (
                "WEBTOON retornou uma imagem de outro serviço.",
                Codigo::DestinoBloqueado
            )
        );
        let e = imagem_permitida("http://webtoon-phinf.pstatic.net/x.jpg", base, &ok, "W");
        assert_eq!(e.unwrap_err(), ErroFonte::destino_bloqueado());
    }

    #[test]
    fn texto_e_classes() {
        let doc = scraper::Html::parse_fragment(
            "<div class=\"a  b\tc\"> Um\n <b>dois</b><!-- não -->  três </div>",
        );
        let div = achar(doc.root_element(), |e| e.value().name() == "div").unwrap();
        assert!(tem_classe(&div, "b") && tem_classe(&div, "c") && !tem_classe(&div, "a b"));
        assert_eq!(texto(Some(&div)), "Um dois três");
        assert_eq!(texto(None), "");
    }
}
