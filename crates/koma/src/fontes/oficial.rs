//! As editoras originais (`source-registry.ts`): o registro com os dados de cada uma,
//! `identifySource` e `officialIndex` (Tencent, Lezhin e o resto). Parte B.

use scraper::{Html, Selector};
use serde_json::{Value, json};
use url::Url;

use super::mangadex::aparar;
use super::naver::{digitos, parametro};
use super::{Cancelar, ErroFonte, Resultado, nuxt, rede, registro};

/// `(id, name, country, index, pages, note)` de `sourceConnectors`, na ordem da ponte.
const CONECTORES: [(&str, &str, &str, bool, bool, &str); 9] = [
    (
        "jump",
        "Shonen Jump+",
        "Japão",
        true,
        false,
        "Só o índice de capítulos: as páginas vêm protegidas (embaralhadas) e o KOMA não as desembaralha.",
    ),
    (
        "mangaplus",
        "MANGA Plus",
        "Japão",
        false,
        false,
        "Conector de catálogo e páginas ainda não implementado.",
    ),
    (
        "naver",
        "Naver Webtoon",
        "Coreia",
        true,
        true,
        "Fonte original de muitos manhwas. Pesquisa pelo título coreano, índice público e páginas gratuitas, com OCR coreano local.",
    ),
    (
        "kakao",
        "KakaoPage",
        "Coreia",
        false,
        false,
        "Vínculo original identificado; catálogo dinâmico e páginas ainda sem conector.",
    ),
    (
        "lezhin",
        "Lezhin Comics",
        "Coreia",
        true,
        false,
        "Consulta do índice público. Páginas com controle de acesso não são obtidas.",
    ),
    (
        "kuaikan",
        "Kuaikan Manhua",
        "China",
        true,
        false,
        "Índice e prévias públicos. A consulta integral exige verificação da fonte; prévias não viram capítulos prontos.",
    ),
    (
        "tencent",
        "Tencent Dongman",
        "China",
        true,
        false,
        "Consulta do índice público. O decodificador de páginas não está implementado.",
    ),
    (
        "webtoons",
        "WEBTOON",
        "Oficial (EN)",
        true,
        true,
        "Publicação oficial em inglês. Pesquisa automática pelo título; somente episódios gratuitos.",
    ),
    (
        "mangadex",
        "MangaDex",
        "Alternativa",
        true,
        true,
        "Pesquisa por títulos e aliases, metadados, capítulos e imagens públicas.",
    ),
];

/// `sourceConnectors`, como a ponte devolve na rota de fontes (ordem das chaves incluída).
pub fn conectores() -> Value {
    CONECTORES
        .iter()
        .map(|(id, name, country, index, pages, note)| {
            json!({"id": id, "name": name, "country": country, "index": index, "pages": pages, "note": note})
        })
        .collect()
}

/// `id` está em `sourceConnectors`.
pub fn conhecido(provedor: &str) -> bool {
    CONECTORES.iter().any(|c| c.0 == provedor)
}

/// `identifySource(value)` -> `(provider, url)`.
pub fn identificar(valor: &str) -> Resultado<(String, String)> {
    let limpo = aparar(valor);
    if let Some(agregador) = registro::todos().into_iter().find(|a| a.obra(limpo)) {
        return Ok((agregador.id().to_string(), limpo.to_string()));
    }
    identificar_oficial(valor)
}

/// O resto de `identifySource`: as regras de cada editora.
fn identificar_oficial(valor: &str) -> Resultado<(String, String)> {
    let url = rede::url_conferida(valor)?;
    let host = url.host_str().unwrap_or("");
    let com_busca = url.query().is_some_and(|q| !q.is_empty());
    if url.fragment().is_some_and(|f| !f.is_empty()) || (com_busca && host != "comic.naver.com") {
        return Err(ErroFonte::novo("Link de fonte inválido."));
    }
    let caminho = url.path();
    let depois = |prefixo: &str| caminho.strip_prefix(prefixo);
    let numero_com_barra =
        |p: Option<&str>| p.is_some_and(|r| digitos(r.strip_suffix('/').unwrap_or(r)));
    let provedor = match host {
        "www.kuaikanmanhua.com" if numero_com_barra(depois("/web/topic/")) => "kuaikan",
        "shonenjumpplus.com" if depois("/episode/").is_some_and(digitos) => "jump",
        "comic.naver.com" if caminho == "/webtoon/list" => "naver",
        "ac.qq.com" if depois("/Comic/comicInfo/id/").is_some_and(digitos) => "tencent",
        "www.lezhin.com" if lezhin_valido(caminho) => "lezhin",
        "page.kakao.com" if numero_com_barra(depois("/content/")) => "kakao",
        "mangaplus.shueisha.co.jp" if depois("/titles/").is_some_and(digitos) => "mangaplus",
        _ => "",
    };
    let sem_titulo =
        provedor == "naver" && !digitos(&parametro(&url, "titleId").unwrap_or_default());
    if provedor.is_empty() || sem_titulo {
        return Err(ErroFonte::novo(
            "Use o link da obra em uma das fontes listadas.",
        ));
    }
    Ok((provedor.to_string(), url.to_string()))
}

/// `/^\/(ko|en|ja)\/comic\/[a-zA-Z0-9_-]+$/`.
fn lezhin_valido(caminho: &str) -> bool {
    let resto = ["/ko/comic/", "/en/comic/", "/ja/comic/"]
        .iter()
        .find_map(|p| caminho.strip_prefix(p));
    resto.is_some_and(|r| {
        !r.is_empty()
            && r.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

/// `officialIndex(provider, url)` -> `(total, mensagem)`.
pub fn indice(provedor: &str, url: &str, cancelar: &Cancelar) -> Resultado<(Option<i64>, String)> {
    let html = rede::texto(url, cancelar, &rede::Opcoes::default())?;
    match provedor {
        "tencent" => Ok((
            Some(indice_tencent(&html, url)?.len() as i64),
            "Tencent: índice público consultado. As páginas ainda não têm conector de leitura."
                .into(),
        )),
        "lezhin" => {
            let (total, gratis) = indice_lezhin(&html)?;
            Ok((
                Some(total),
                format!(
                    "Lezhin: {total} episódios listados, {gratis} marcados sem custo no índice. Coleta de páginas ainda não implementada."
                ),
            ))
        }
        _ => Ok((
            None,
            "Vínculo público consultado. O conector de capítulos e páginas desta plataforma ainda não está implementado."
                .into(),
        )),
    }
}

// shortcut: um link que nem é URL vira erro de fonte (na ponte, um TypeError sem tratamento);
// a URL já passou por `rede`, então só um `href` quebrado chega aqui.
fn url_invalida<E>(_: E) -> ErroFonte {
    ErroFonte::novo("Invalid URL")
}

/// `parseTencentIndex(html, url)` -> `[(url, title)]`.
fn indice_tencent(html: &str, valor: &str) -> Resultado<Vec<(String, String)>> {
    let url = Url::parse(valor).map_err(url_invalida)?;
    let id = url
        .path()
        .strip_prefix("/Comic/comicInfo/id/")
        .filter(|id| digitos(id));
    let (Some(id), true) = (id, url.host_str() == Some("ac.qq.com")) else {
        return Err(ErroFonte::novo("Link Tencent inválido."));
    };
    let prefixo = format!("/ComicView/index/id/{id}/cid/");
    let doc = Html::parse_document(html);
    let mut itens: Vec<(String, String)> = Vec::new();
    for a in doc.select(&Selector::parse("a[href]").expect("seletor fixo")) {
        let href = a.value().attr("href").unwrap_or("");
        if href.is_empty() {
            continue;
        }
        let alvo = url.join(href).map_err(url_invalida)?;
        let mesmo = alvo.origin() == url.origin()
            && alvo.path().strip_prefix(&prefixo).is_some_and(digitos);
        if !mesmo {
            continue;
        }
        let texto: String = a.text().collect();
        let titulo = aparar(&texto);
        if titulo.is_empty() || titulo.contains("开始阅读") {
            continue;
        }
        // `Map.set`: o link repetido fica no primeiro lugar com o último título.
        match itens.iter_mut().find(|(u, _)| *u == alvo.as_str()) {
            Some(item) => item.1 = titulo.to_string(),
            None => itens.push((alvo.to_string(), titulo.to_string())),
        }
    }
    if itens.is_empty() {
        return Err(ErroFonte::novo(
            "A Tencent não retornou o índice público desta obra.",
        ));
    }
    Ok(itens)
}

/// As linhas RSC (`self.__next_f.push(...)`) da página da Lezhin que são JSON, na ordem.
fn linhas_lezhin(html: &str) -> Vec<Value> {
    const INICIO: &str = "self.__next_f.push(";
    let doc = Html::parse_document(html);
    let mut linhas = Vec::new();
    for script in doc.select(&Selector::parse("script").expect("seletor fixo")) {
        let texto: String = script.text().collect();
        let Some(corpo) = aparar(&texto).strip_prefix(INICIO) else {
            continue;
        };
        let corpo = corpo
            .strip_suffix(");")
            .or_else(|| corpo.strip_suffix(')'))
            .unwrap_or(corpo);
        let Ok(pedaco) = serde_json::from_str::<Value>(corpo) else {
            continue;
        };
        let Some(texto) = pedaco
            .as_array()
            .and_then(|a| a.get(1))
            .and_then(Value::as_str)
        else {
            continue;
        };
        for linha in texto.split('\n') {
            if let Some((_, json)) = linha.split_once(':')
                && let Ok(valor) = serde_json::from_str::<Value>(json)
            {
                linhas.push(valor);
            }
        }
    }
    linhas
}

/// `(total, gratuitos)` de um achado; `None` quando um episódio é `null` (a ponte pula a linha).
fn contar_lezhin(dados: &Value) -> Option<(i64, i64)> {
    let episodios = dados.get("episodes")?.as_array()?;
    let mut gratis = 0;
    for ep in episodios {
        if ep.is_null() {
            return None;
        }
        let expirado = ep
            .get("properties")
            .and_then(|p| p.get("expired"))
            .is_some_and(crate::biblioteca::verdade);
        if ep.get("coin").and_then(Value::as_f64) == Some(0.0) && !expirado {
            gratis += 1;
        }
    }
    Some((episodios.len() as i64, gratis))
}

/// `parseLezhinIndex(html)` -> `(total, publicEpisodes)`.
fn indice_lezhin(html: &str) -> Resultado<(i64, i64)> {
    let catalogo = |item: &Value| {
        item.get("episodes").is_some_and(Value::is_array)
            && item
                .get("content")
                .and_then(|c| c.get("alias"))
                .is_some_and(crate::biblioteca::verdade)
    };
    linhas_lezhin(html)
        .iter()
        .find_map(|v| nuxt::achar(v, &catalogo).and_then(contar_lezhin))
        .ok_or_else(|| ErroFonte::novo("A Lezhin não retornou um índice público reconhecido."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fontes::mangadex::tests::fixture;

    #[test]
    fn registro_de_editoras() {
        let lista = conectores();
        let ids: Vec<&str> = lista
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            [
                "jump",
                "mangaplus",
                "naver",
                "kakao",
                "lezhin",
                "kuaikan",
                "tencent",
                "webtoons",
                "mangadex"
            ]
        );
        let chaves: Vec<&String> = lista[0].as_object().unwrap().keys().collect();
        assert_eq!(chaves, ["id", "name", "country", "index", "pages", "note"]);
        assert_eq!(lista[7]["country"], "Oficial (EN)");
        assert_eq!(lista[1]["index"], false);
        assert!(conhecido("lezhin") && !conhecido("leitor-um"));
    }

    #[test]
    fn links_das_editoras() {
        let casos = [
            ("https://www.kuaikanmanhua.com/web/topic/1338/", "kuaikan"),
            (
                "https://shonenjumpplus.com/episode/9253191258174207576",
                "jump",
            ),
            (
                "https://comic.naver.com/webtoon/list?titleId=807777",
                "naver",
            ),
            ("https://ac.qq.com/Comic/comicInfo/id/505430", "tencent"),
            ("https://www.lezhin.com/ko/comic/super_star-2", "lezhin"),
            ("https://page.kakao.com/content/67556014", "kakao"),
            (
                "https://mangaplus.shueisha.co.jp/titles/100020",
                "mangaplus",
            ),
        ];
        for (url, provedor) in casos {
            assert_eq!(
                identificar_oficial(url).unwrap(),
                (provedor.into(), url.into())
            );
        }
        assert_eq!(
            identificar_oficial("https://page.kakao.com/content/1?tab=2")
                .unwrap_err()
                .mensagem,
            "Link de fonte inválido."
        );
        for ruim in [
            "https://comic.naver.com/webtoon/list?titleId=abc",
            "https://comic.naver.com/webtoon/list",
            "https://www.kuaikanmanhua.com/web/topic/12//",
            "https://www.lezhin.com/pt/comic/x",
            "https://www.lezhin.com/ko/comic/a.b",
            "https://ac.qq.com/Comic/comicInfo/id/",
            "https://www.webtoons.com/en/x/list",
        ] {
            assert_eq!(
                identificar_oficial(ruim).unwrap_err().mensagem,
                "Use o link da obra em uma das fontes listadas."
            );
        }
        assert_eq!(
            identificar_oficial("http://shonenjumpplus.com/episode/1")
                .unwrap_err()
                .codigo,
            super::super::Codigo::DestinoBloqueado
        );
    }

    #[test]
    fn indice_da_tencent() {
        let url = "https://ac.qq.com/Comic/comicInfo/id/505430";
        let itens = indice_tencent(&fixture("tencent-indice.html"), url).unwrap();
        // Saída da ponte para o mesmo HTML.
        let base = "https://ac.qq.com/ComicView/index/id/505430/cid/";
        let esperado = [
            (format!("{base}1"), "第1话 新".to_string()),
            (format!("{base}2"), "第2话".into()),
            (format!("{base}7"), "第7话".into()),
        ];
        assert_eq!(itens, esperado);
        assert_eq!(
            indice_tencent("<a href='/x'>x</a>", url)
                .unwrap_err()
                .mensagem,
            "A Tencent não retornou o índice público desta obra."
        );
        assert_eq!(
            indice_tencent("", "https://ac.qq.com/Comic/comicInfo/id/x")
                .unwrap_err()
                .mensagem,
            "Link Tencent inválido."
        );
    }

    #[test]
    fn linhas_da_lezhin() {
        let linhas = linhas_lezhin(&fixture("lezhin-indice.html"));
        assert_eq!(linhas.len(), 3);
        assert_eq!(linhas[0], "$Sreact");
        // A primeira linha de catálogo tem um episódio `null`: a ponte a pula.
        assert_eq!(contar_lezhin(&linhas[1]), None);
        assert_eq!(contar_lezhin(&linhas[2][3]["data"]), Some((5, 3)));
    }

    #[test]
    #[ignore = "usa nuxt::achar (parte C); rodar depois da junção"]
    fn indice_da_lezhin() {
        // Saída da ponte: {"title":"superstar","total":5,"publicEpisodes":3}.
        assert_eq!(
            indice_lezhin(&fixture("lezhin-indice.html")).unwrap(),
            (5, 3)
        );
        assert_eq!(
            indice_lezhin("<script>x</script>").unwrap_err().mensagem,
            "A Lezhin não retornou um índice público reconhecido."
        );
    }
}
