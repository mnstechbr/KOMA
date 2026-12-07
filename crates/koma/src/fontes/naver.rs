//! Naver Webtoon (`naver.ts`): só capítulos grátis; páginas sempre `.jpg`. Parte B.

use std::collections::{BTreeMap, HashSet};

use scraper::{Html, Selector};
use serde_json::Value;
use url::Url;

use super::mangadex::aparar;
use super::{Cancelar, Capitulo, Codigo, ErroFonte, Ordem, Pagina, Resultado, rede, titulos};
use crate::biblioteca::codificar;

const MAIOR_SEGURO: f64 = 9_007_199_254_740_991.0;

/// `Number.isSafeInteger`.
pub(crate) fn inteiro_seguro(v: &Value) -> Option<i64> {
    let n = v.as_f64()?;
    (n.fract() == 0.0 && n.abs() <= MAIOR_SEGURO).then_some(n as i64)
}

/// `url.searchParams.get(nome)`.
pub(crate) fn parametro(url: &Url, nome: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k == nome)
        .map(|(_, v)| v.into_owned())
}

/// `/^\d+$/`.
pub(crate) fn digitos(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `naverTitleId(url)`.
pub fn id_do_titulo(url: &str) -> Resultado<String> {
    let url = rede::url_conferida(url)?;
    let id = parametro(&url, "titleId").unwrap_or_default();
    if url.host_str() != Some("comic.naver.com")
        || !digitos(&id)
        || id.len() > 12
        || !["/webtoon/list", "/webtoon/detail"].contains(&url.path())
    {
        return Err(ErroFonte::novo("Link de publicação Naver inválido."));
    }
    Ok(id)
}

/// `naverChapters(url, signal, known)` -> `(chapters, total, paid)`.
pub fn capitulos(
    url: &str,
    cancelar: &Cancelar,
    conhecidos: &HashSet<String>,
) -> Resultado<(Vec<Capitulo>, i64, i64)> {
    let id = id_do_titulo(url)?;
    let mut lista = BTreeMap::new();
    let mut total = 0;
    let mut pagos = 0;
    for pagina in 1..=1000 {
        let dados = rede::json(
            &format!("https://comic.naver.com/api/article/list?titleId={id}&page={pagina}"),
            cancelar,
        )?;
        let artigos = dados.get("articleList").and_then(Value::as_array);
        let contagem = dados
            .get("totalCount")
            .and_then(Value::as_f64)
            .filter(|n| n.fract() == 0.0);
        let (Some(artigos), Some(contagem)) = (artigos, contagem) else {
            return Err(ErroFonte::novo("A Naver retornou um índice inválido."));
        };
        total = contagem as i64;
        let cobrados = dados
            .get("chargeFolderArticleList")
            .and_then(Value::as_array)
            .map_or(0, Vec::len) as i64;
        pagos = pagos.max(cobrados);
        let mut novos = 0;
        for artigo in artigos {
            let Some(no) = artigo.get("no").and_then(inteiro_seguro) else {
                continue;
            };
            if no < 1 || artigo.get("charge") != Some(&Value::Bool(false)) {
                continue;
            }
            let source_id = format!("https://comic.naver.com/webtoon/detail?titleId={id}&no={no}");
            if !conhecidos.contains(&source_id) {
                novos += 1;
            }
            lista.insert(
                no,
                Capitulo {
                    source_id,
                    key: format!("chapter:{no}"),
                    title: String::new(),
                    number: Some(no.to_string()),
                    volume: None,
                    alternatives: None,
                    language: "ko".into(),
                    position: no as f64,
                    page_count: 0,
                    ordem: Ordem::Padrao,
                },
            );
        }
        if lista.len() as i64 + pagos >= total || artigos.is_empty() {
            break;
        }
        // Do mais novo ao mais antigo: uma página sem episódio novo encerra a procura.
        if !conhecidos.is_empty() && novos == 0 {
            break;
        }
        if pagina == 1000 {
            return Err(ErroFonte::novo(
                "O índice da Naver ultrapassou o limite de paginação.",
            ));
        }
    }
    Ok((lista.into_values().collect(), total, pagos))
}

/// `naverPages(id)`.
pub fn paginas(id: &str, cancelar: &Cancelar) -> Resultado<Vec<Pagina>> {
    let html = rede::texto(id, cancelar, &rede::Opcoes::default())?;
    paginas_do_html(&html, id)
}

/// `parseNaverPages(html, id)`, sem rede.
pub fn paginas_do_html(html: &str, id: &str) -> Resultado<Vec<Pagina>> {
    let titulo = id_do_titulo(id)?;
    let capitulo = rede::url_conferida(id)
        .ok()
        .and_then(|u| parametro(&u, "no"))
        .filter(|c| digitos(c))
        .ok_or_else(|| ErroFonte::novo("Capítulo Naver inválido."))?;
    let doc = Html::parse_document(html);
    let leitor = Selector::parse(r#"[id="sectionContWide"]"#).expect("seletor fixo");
    let Some(leitor) = doc.select(&leitor).next() else {
        return Err(ErroFonte::com(
            "A Naver não disponibilizou páginas públicas deste episódio. Pode exigir compra ou autenticação.",
            false,
            Codigo::ConteudoIndisponivel,
        ));
    };
    let img = Selector::parse("img[src]").expect("seletor fixo");
    let fontes: Vec<&str> = leitor
        .select(&img)
        .filter_map(|i| i.value().attr("src"))
        .filter(|s| !s.is_empty())
        .collect();
    if fontes.is_empty() || fontes.len() > 2000 {
        return Err(ErroFonte::novo(
            "A Naver não retornou uma lista válida de páginas.",
        ));
    }
    let prefixo = format!("/webtoon/{titulo}/{capitulo}/");
    fontes
        .iter()
        .enumerate()
        .map(|(i, src)| {
            let url = rede::url_conferida(aparar(src))?;
            if url.host_str() != Some("image-comic.pstatic.net")
                || !url.path().starts_with(&prefixo)
                || url.path().to_lowercase().contains("thumbnail")
            {
                return Err(ErroFonte::com(
                    "A Naver retornou páginas de outro episódio.",
                    false,
                    Codigo::DestinoBloqueado,
                ));
            }
            Ok(Pagina {
                name: format!("page-{:04}.jpg", i + 1),
                url: url.to_string(),
            })
        })
        .collect()
}

/// `/\[[^\]]*\]/g` trocado por nada: marcações como "[독점]".
fn sem_colchetes(s: &str) -> String {
    let mut saida = String::new();
    let mut resto = s;
    while let Some(i) = resto.find('[') {
        saida.push_str(&resto[..i]);
        match resto[i..].find(']') {
            Some(j) => resto = &resto[i + j + 1..],
            None => {
                saida.push_str(&resto[i..]);
                return saida;
            }
        }
    }
    saida.push_str(resto);
    saida
}

/// Os títulos que `findNaverOriginal` pesquisa: só os que têm Hangul, sem repetir.
fn titulos_coreanos(titulos: &[String]) -> Vec<String> {
    let mut vistos = Vec::new();
    for t in titulos {
        if t.chars().any(|c| ('\u{ac00}'..='\u{d7a3}').contains(&c)) && !vistos.contains(t) {
            vistos.push(t.clone());
        }
    }
    vistos
}

/// `findNaverOriginal(metadata)`. `titulos` é `[originalTitle || '', ...títulos dos aliases
/// 'ko']`, nessa ordem; o filtro de Hangul e a repetição ficam aqui. Devolve a URL da lista.
pub fn achar_original(titulos: &[String], cancelar: &Cancelar) -> Resultado<Option<String>> {
    let candidatos = titulos_coreanos(titulos);
    let conhecidos: HashSet<String> = candidatos.iter().map(|t| titulos::normalizar(t)).collect();
    for titulo in candidatos.iter().take(3) {
        let dados = rede::json(
            &format!(
                "https://comic.naver.com/api/search/all?keyword={}",
                codificar(titulo)
            ),
            cancelar,
        )?;
        let lista = dados
            .get("searchWebtoonResult")
            .and_then(|r| r.get("searchViewList"))
            .and_then(Value::as_array);
        let achado = lista.into_iter().flatten().find_map(|item| {
            let id = item.get("titleId").and_then(inteiro_seguro)?;
            let nome = item.get("titleName").and_then(Value::as_str).unwrap_or("");
            conhecidos
                .contains(&titulos::normalizar(&sem_colchetes(nome)))
                .then_some(id)
        });
        if let Some(id) = achado {
            return Ok(Some(format!(
                "https://comic.naver.com/webtoon/list?titleId={id}"
            )));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fontes::mangadex::tests::fixture;

    #[test]
    fn id_do_link() {
        assert_eq!(
            id_do_titulo("https://comic.naver.com/webtoon/list?titleId=807777").unwrap(),
            "807777"
        );
        assert_eq!(
            id_do_titulo("https://comic.naver.com/webtoon/detail?titleId=807777&no=3").unwrap(),
            "807777"
        );
        for ruim in [
            "https://comic.naver.com/webtoon/list?titleId=",
            "https://comic.naver.com/webtoon/list?titleId=1234567890123",
            "https://comic.naver.com/webtoon/other?titleId=1",
            "https://comic.naver.com/webtoon/list?titleId=12a",
        ] {
            assert_eq!(
                id_do_titulo(ruim).unwrap_err().mensagem,
                "Link de publicação Naver inválido."
            );
        }
        let fora = id_do_titulo("https://example.com/webtoon/list?titleId=1").unwrap_err();
        assert_eq!(fora.codigo, Codigo::DestinoBloqueado);
    }

    #[test]
    fn paginas_do_episodio() {
        let real = fixture("naver-episodio.html");
        let id = "https://comic.naver.com/webtoon/detail?titleId=807777&no=1";
        // Como na ponte, o selo de idade do 1º episódio (fora da pasta do episódio) barra tudo.
        let selo = paginas_do_html(&real, id).unwrap_err();
        assert_eq!(selo.mensagem, "A Naver retornou páginas de outro episódio.");
        let linha = real.lines().find(|l| l.contains("agerate")).unwrap();
        let html = real.replace(linha, "");
        let paginas = paginas_do_html(&html, id).unwrap();
        assert_eq!(paginas.len(), 3);
        assert_eq!(paginas[0].name, "page-0001.jpg");
        assert_eq!(paginas[2].name, "page-0003.jpg");
        assert!(paginas.iter().all(|p| {
            p.url
                .starts_with("https://image-comic.pstatic.net/webtoon/807777/1/")
        }));
        // Outro episódio, miniatura, capítulo inválido, leitor ausente e lista vazia.
        let outro = "https://comic.naver.com/webtoon/detail?titleId=807777&no=2";
        let erro = paginas_do_html(&html, outro).unwrap_err();
        assert_eq!(erro.mensagem, "A Naver retornou páginas de outro episódio.");
        assert_eq!(erro.codigo, Codigo::DestinoBloqueado);
        let miniatura = html.replacen("/807777/1/", "/807777/1/Thumbnail/", 1);
        assert_eq!(
            paginas_do_html(&miniatura, id).unwrap_err().codigo,
            Codigo::DestinoBloqueado
        );
        let sem_no = "https://comic.naver.com/webtoon/detail?titleId=807777&no=1a";
        assert_eq!(
            paginas_do_html(&html, sem_no).unwrap_err().mensagem,
            "Capítulo Naver inválido."
        );
        let pago = paginas_do_html("<div id=\"outro\"></div>", id).unwrap_err();
        assert_eq!(pago.codigo, Codigo::ConteudoIndisponivel);
        assert!(!pago.retentavel);
        let vazio = paginas_do_html("<div id=\"sectionContWide\"><img src=\"\"></div>", id);
        assert_eq!(
            vazio.unwrap_err().mensagem,
            "A Naver não retornou uma lista válida de páginas."
        );
    }

    #[test]
    fn titulos_para_pesquisa() {
        assert_eq!(sem_colchetes("[독점] 나노마신 [완결]"), " 나노마신 ");
        assert_eq!(sem_colchetes("a[b[c]d"), "ad");
        assert_eq!(sem_colchetes("a[b"), "a[b");
        let t = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            titulos_coreanos(&t(&[
                "",
                "Nano Machine",
                "나노마신",
                "나노 마신",
                "나노마신"
            ])),
            t(&["나노마신", "나노 마신"])
        );
    }

    #[test]
    fn inteiros_seguros() {
        assert_eq!(inteiro_seguro(&serde_json::json!(3)), Some(3));
        assert_eq!(inteiro_seguro(&serde_json::json!(3.0)), Some(3));
        assert_eq!(inteiro_seguro(&serde_json::json!(3.5)), None);
        assert_eq!(inteiro_seguro(&serde_json::json!("3")), None);
        assert_eq!(
            inteiro_seguro(&serde_json::json!(9_007_199_254_740_992.0)),
            None
        );
    }

    /// Obra 29 da biblioteca de teste (Naver 817246): o índice inteiro igual ao da ponte (com
    /// `KOMA_PONTE_NAVER=<arquivo>` de `naverChapters`) e cada versão guardada presente.
    #[test]
    #[ignore = "rede e biblioteca de teste"]
    fn ao_vivo_indice_da_obra() {
        let url = "https://comic.naver.com/webtoon/list?titleId=817246";
        let (caps, total, pagos) = capitulos(url, &Cancelar::novo(), &HashSet::new()).unwrap();
        println!("{} capítulos, total {total}, pagos {pagos}", caps.len());
        if let Ok(arquivo) = std::env::var("KOMA_PONTE_NAVER") {
            let ponte: Value =
                serde_json::from_str(&std::fs::read_to_string(arquivo).unwrap()).unwrap();
            let feitos: Vec<Value> = caps.iter().map(Capitulo::json).collect();
            assert_eq!(
                Value::Array(feitos).to_string(),
                ponte["chapters"].to_string()
            );
            assert_eq!(
                (Some(total), Some(pagos)),
                (ponte["total"].as_i64(), ponte["paid"].as_i64())
            );
            println!("índice igual ao da ponte");
        }
        let banco = crate::fontes::mangadex::tests::banco_de_teste();
        let guardados: Vec<(String, String)> = banco
            .prepare(
                "SELECT chapter_key, metadata_json FROM work_source_versions
                 WHERE work_id = 29 AND source_id LIKE 'https://comic.naver.com/%'",
            )
            .unwrap()
            .query_map([], |l| Ok((l.get(0)?, l.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(!guardados.is_empty());
        // A posição guardada é a da junção de fontes (renumerada); a da fonte é o `no`. Linhas no
        // formato do capítulo da biblioteca (`{"id":...}`) trazem ainda as páginas já baixadas,
        // que o índice da Naver não conhece (`pageCount` 0).
        let da_fonte = |v: &Value, biblioteca: bool| {
            let mut v = v.clone();
            v["position"] = Value::Null;
            if biblioteca {
                v["pageCount"] = Value::Null;
            }
            v.to_string()
        };
        for (chave, meta) in &guardados {
            let guardado: Value =
                serde_json::from_str(&crate::fontes::mangadex::tests::campos_da_fonte(meta))
                    .unwrap();
            let feito = caps
                .iter()
                .find(|c| guardado["sourceId"] == c.source_id.as_str())
                .unwrap_or_else(|| panic!("falta {meta}"));
            let biblioteca = meta.starts_with(r#"{"id""#);
            assert_eq!(&feito.key, chave);
            assert_eq!(
                da_fonte(&feito.json_do_banco(), biblioteca),
                da_fonte(&guardado, biblioteca),
                "{meta}"
            );
        }
        println!("{} versões guardadas, todas presentes", guardados.len());
    }
}
