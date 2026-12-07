//! Shonen Jump+ (`jump.ts`): índice pela corrente de episódios; páginas só do leitor "usagi".
//! Parte B.

use std::cmp::Ordering;
use std::collections::HashSet;

use scraper::{Html, Selector};
use serde_json::Value;
use url::Url;

use super::kuaikan::texto_js;
use super::mangadex::ordenar_js;
use super::naver::digitos;
use super::{Cancelar, Capitulo, Codigo, ErroFonte, Ordem, Pagina, Resultado, rede};
use crate::biblioteca::verdade;

const HOST: &str = "shonenjumpplus.com";

/// `episodeUrl`.
fn url_episodio(valor: &str) -> Resultado<Url> {
    let url = rede::url_conferida(valor)?;
    let numero = url.path().strip_prefix("/episode/");
    let ok = url.host_str() == Some(HOST)
        && numero.is_some_and(digitos)
        && url.query().is_none_or(str::is_empty);
    if ok {
        Ok(url)
    } else {
        Err(ErroFonte::novo("Link de episódio Jump+ inválido."))
    }
}

/// `parseJumpEpisode(html, url)`: o `readableProduct` do `#episode-json`.
fn episodio(html: &str, valor: &str) -> Resultado<Value> {
    let url = url_episodio(valor)?;
    let seletor = Selector::parse(r#"[id="episode-json"]"#).expect("seletor fixo");
    let doc = Html::parse_document(html);
    let dados = doc
        .select(&seletor)
        .next()
        .and_then(|el| el.value().attr("data-value"))
        .unwrap_or("");
    // `JSON.parse` falho ou `null.readableProduct` caem no mesmo `catch` da ponte.
    let produto = match serde_json::from_str::<Value>(dados) {
        Ok(Value::Null) | Err(_) => {
            return Err(ErroFonte::novo(
                "O Jump+ não retornou os dados públicos do episódio.",
            ));
        }
        Ok(v) => v.get("readableProduct").cloned().unwrap_or(Value::Null),
    };
    let serie = produto.get("series").and_then(|s| s.get("id"));
    if !verdade(&produto)
        || produto.get("permalink").and_then(Value::as_str) != Some(url.as_str())
        || !serie.is_some_and(verdade)
    {
        return Err(ErroFonte::novo("O Jump+ retornou outro episódio."));
    }
    Ok(produto)
}

/// As páginas `main` de `pageStructure.pages`.
fn principais(ep: &Value) -> Vec<&Value> {
    let paginas = ep.pointer("/pageStructure/pages").and_then(Value::as_array);
    paginas.map_or_else(Vec::new, |p| {
        p.iter()
            .filter(|p| p.get("type").and_then(Value::as_str) == Some("main"))
            .collect()
    })
}

/// `jumpChapters(url)`.
pub fn capitulos(url: &str, cancelar: &Cancelar) -> Resultado<Vec<Capitulo>> {
    corrente(url, &mut |u| {
        rede::texto(u, cancelar, &rede::Opcoes::default())
    })
}

/// A corrente de episódios: para trás até o primeiro, depois para a frente até o último.
fn corrente(
    valor: &str,
    baixar: &mut dyn FnMut(&str) -> Resultado<String>,
) -> Resultado<Vec<Capitulo>> {
    let mut url = url_episodio(valor)?.to_string();
    let mut vistos = HashSet::new();
    let mut episodios: Vec<(String, Value)> = Vec::new();
    let mut serie: Option<Value> = None;
    for direcao in 0..2 {
        loop {
            if !vistos.insert(format!("{direcao}:{url}")) || episodios.len() >= 2000 {
                return Err(ErroFonte::retentavel(
                    "O Jump+ interrompeu a paginação de episódios.",
                ));
            }
            let ep = match episodios.iter().find(|(u, _)| *u == url) {
                Some((_, ep)) => ep.clone(),
                None => episodio(&baixar(&url)?, &url)?,
            };
            let id = ep["series"]["id"].clone();
            if serie.as_ref().is_some_and(|s| *s != id) {
                return Err(ErroFonte::novo("A lista do Jump+ mudou de obra."));
            }
            serie = Some(id);
            if !episodios.iter().any(|(u, _)| *u == url) {
                episodios.push((url.clone(), ep.clone()));
            }
            let anterior = ep.get("prevReadableProductUri").filter(|v| verdade(v));
            let seguinte = ep.get("nextReadableProductUri").filter(|v| verdade(v));
            if direcao == 0 && anterior.is_none() {
                break;
            }
            let proximo = if direcao == 0 { anterior } else { seguinte };
            url = match proximo {
                Some(v) => url_episodio(&texto_js(Some(v)))?.to_string(),
                None => url_episodio(valor)?.to_string(),
            };
            if direcao == 1 && seguinte.is_none() {
                break;
            }
        }
    }
    let mut lista: Vec<Value> = episodios.into_iter().map(|(_, ep)| ep).collect();
    let numero = |ep: &Value| ep.get("number").and_then(Value::as_f64).unwrap_or(f64::NAN);
    ordenar_js(&mut lista, |a, b| {
        let d = numero(a) - numero(b);
        if d < 0.0 {
            Ordering::Less
        } else if d > 0.0 {
            Ordering::Greater
        } else {
            Ordering::Equal
        }
    });
    Ok(lista
        .iter()
        .enumerate()
        .map(|(posicao, ep)| {
            let titulo = texto_js(ep.get("title"));
            let especial = ["番外", "特別", "休載"].iter().any(|t| titulo.contains(t));
            let numero = (!especial).then(|| texto_js(ep.get("number")));
            Capitulo {
                source_id: texto_js(ep.get("permalink")),
                key: match &numero {
                    Some(n) => format!("chapter:{n}"),
                    None => format!("jump:{}", texto_js(ep.get("id"))),
                },
                title: titulo,
                number: numero,
                volume: None,
                alternatives: None,
                language: "ja".into(),
                position: posicao as f64,
                // shortcut: um `pages` que não é lista conta 0 (a ponte quebraria com TypeError);
                // o Jump+ sempre manda lista.
                page_count: principais(ep).len() as i64,
                ordem: Ordem::Padrao,
            }
        })
        .collect())
}

/// `parseJumpPages(html, url)`.
fn paginas_do_html(html: &str, url: &str) -> Resultado<Vec<Pagina>> {
    let ep = episodio(html, url)?;
    // Páginas embaralhadas em blocos ("baku") são proteção do leitor: o KOMA não desembaralha.
    let protecao = ep.pointer("/pageStructure/choJuGiga");
    if protecao.is_some_and(|p| verdade(p) && p.as_str() != Some("usagi")) {
        return Err(ErroFonte::com(
            "O Jump+ protege as páginas deste episódio; ele é usado só como índice de capítulos.",
            false,
            Codigo::ConteudoIndisponivel,
        ));
    }
    let paginas = if ep.get("isPublic") == Some(&Value::Bool(true)) {
        principais(&ep)
    } else {
        Vec::new()
    };
    if paginas.is_empty() {
        return Err(ErroFonte::com(
            "Este episódio Jump+ não tem páginas públicas disponíveis.",
            false,
            Codigo::ConteudoIndisponivel,
        ));
    }
    paginas
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let url = rede::url_conferida(&texto_js(p.get("src")))?;
            if url.host_str() != Some("cdn-ak-img.shonenjumpplus.com")
                || !url.path().starts_with("/public/page/")
            {
                return Err(ErroFonte::com(
                    "Página Jump+ não permitida.",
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

/// `jumpPages(id)`.
pub fn paginas(id: &str, cancelar: &Cancelar) -> Resultado<Vec<Pagina>> {
    paginas_do_html(&rede::texto(id, cancelar, &rede::Opcoes::default())?, id)
}

/// `INDEX_ONLY`: versões do Jump+ que só servem de índice.
pub fn so_indice(source_id: &str) -> bool {
    source_id.starts_with("https://shonenjumpplus.com/")
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::json;

    use super::*;
    use crate::fontes::mangadex::tests::fixture;

    const URL: &str = "https://shonenjumpplus.com/episode/9253191258174207576";
    const BASE: &str = "https://shonenjumpplus.com/episode/";

    fn html(v: &Value) -> String {
        let dados = v.to_string().replace('&', "&amp;").replace('\'', "&#39;");
        format!("<p id='episode-json' data-value='{dados}'></p>")
    }

    fn ep(id: &str, numero: i64, titulo: &str, ant: &str, seg: &str, serie: &str) -> Value {
        let link = |i: &str| (!i.is_empty()).then(|| format!("{BASE}{i}"));
        json!({"readableProduct": {"id": id, "number": numero, "title": titulo,
            "permalink": format!("{BASE}{id}"), "series": {"id": serie},
            "prevReadableProductUri": link(ant), "nextReadableProductUri": link(seg)}})
    }

    fn rodar(paginas: &[Value], inicio: &str) -> (Resultado<Vec<Capitulo>>, Vec<String>) {
        let mapa: HashMap<String, String> = paginas
            .iter()
            .map(|v| {
                (
                    v["readableProduct"]["permalink"]
                        .as_str()
                        .unwrap()
                        .to_string(),
                    html(v),
                )
            })
            .collect();
        let mut baixados = Vec::new();
        let r = corrente(&format!("{BASE}{inicio}"), &mut |u| {
            baixados.push(u.to_string());
            Ok(mapa[u].clone())
        });
        (r, baixados)
    }

    #[test]
    fn paginas_do_episodio() {
        let fx = fixture("jump-episodio.html");
        let paginas = paginas_do_html(&fx, URL).unwrap();
        let feitas: Vec<_> = paginas
            .iter()
            .map(|p| (p.name.as_str(), p.url.as_str()))
            .collect();
        let cdn = "https://cdn-ak-img.shonenjumpplus.com/public/page/2/";
        assert_eq!(
            feitas,
            [
                (
                    "page-0001.jpg",
                    &*format!("{cdn}9253191258406447893-496f576c1a3f090af49e55aaf413b73a")
                ),
                (
                    "page-0002.jpg",
                    &*format!("{cdn}9253191258406447897-db607fe6ecd6a39c71a50dd44b17eaa8")
                ),
                (
                    "page-0003.jpg",
                    &*format!("{cdn}9253191258406447898-923ade8a0b0361b3eb66201638ae2915")
                ),
            ]
        );
        let baku = fx.replace("&quot;usagi&quot;", "&quot;baku&quot;");
        let erro = paginas_do_html(&baku, URL).unwrap_err();
        assert_eq!(erro.codigo, Codigo::ConteudoIndisponivel);
        assert!(erro.mensagem.starts_with("O Jump+ protege as páginas"));
        let fechado = fx.replace("&quot;isPublic&quot;:true", "&quot;isPublic&quot;:false");
        assert_eq!(
            paginas_do_html(&fechado, URL).unwrap_err().mensagem,
            "Este episódio Jump+ não tem páginas públicas disponíveis."
        );
        let fora = fx.replace(
            "/public/page/2/9253191258406447897",
            "/x/9253191258406447897",
        );
        assert_eq!(
            paginas_do_html(&fora, URL).unwrap_err().codigo,
            Codigo::DestinoBloqueado
        );
    }

    #[test]
    fn episodio_conferido() {
        let fx = fixture("jump-episodio.html");
        assert_eq!(episodio(&fx, URL).unwrap()["series"]["title"], "往生際");
        let outro = format!("{BASE}1");
        assert_eq!(
            episodio(&fx, &outro).unwrap_err().mensagem,
            "O Jump+ retornou outro episódio."
        );
        for vazio in [
            "<p></p>",
            "<p id='episode-json' data-value='null'></p>",
            "<p id='episode-json' data-value='{'></p>",
        ] {
            assert_eq!(
                episodio(vazio, URL).unwrap_err().mensagem,
                "O Jump+ não retornou os dados públicos do episódio."
            );
        }
        let sem_produto = "<p id='episode-json' data-value='5'></p>";
        assert_eq!(
            episodio(sem_produto, URL).unwrap_err().mensagem,
            "O Jump+ retornou outro episódio."
        );
        for ruim in [
            "https://shonenjumpplus.com/episode/1?x=1",
            "https://shonenjumpplus.com/episode/abc",
            "https://shonenjumpplus.com/episode/",
            "https://cdn-ak-img.shonenjumpplus.com/episode/1",
        ] {
            assert_eq!(
                url_episodio(ruim).unwrap_err().mensagem,
                "Link de episódio Jump+ inválido."
            );
        }
        assert!(url_episodio("https://shonenjumpplus.com/episode/1?").is_ok());
        assert!(so_indice(URL));
        assert!(!so_indice("https://shonenjumpplus.com.x/"));
    }

    #[test]
    fn corrente_de_episodios() {
        let mut primeiro = ep("11", 1, "第1話", "", "12", "S");
        primeiro["readableProduct"]["pageStructure"] =
            json!({"pages": [{"type": "main"}, {"type": "main"}, {"type": "other"}]});
        let todos = [
            primeiro,
            ep("12", 3, "番外編", "11", "13", "S"),
            ep("13", 2, "第2話", "12", "", "S"),
        ];
        let (r, baixados) = rodar(&todos, "12");
        // Saída da ponte para a mesma corrente.
        let esperado = json!([
            {"sourceId":"https://shonenjumpplus.com/episode/11","key":"chapter:1","number":"1","volume":null,"title":"第1話","language":"ja","position":0,"pageCount":2},
            {"sourceId":"https://shonenjumpplus.com/episode/13","key":"chapter:2","number":"2","volume":null,"title":"第2話","language":"ja","position":1,"pageCount":0},
            {"sourceId":"https://shonenjumpplus.com/episode/12","key":"jump:12","number":null,"volume":null,"title":"番外編","language":"ja","position":2,"pageCount":0}
        ]);
        let feitos: Vec<Value> = r.unwrap().iter().map(Capitulo::json).collect();
        assert_eq!(Value::Array(feitos), esperado);
        assert_eq!(
            baixados,
            [
                format!("{BASE}12"),
                format!("{BASE}11"),
                format!("{BASE}13")
            ]
        );

        let outra = [
            ep("11", 1, "a", "", "12", "S"),
            ep("12", 2, "b", "11", "", "T"),
        ];
        assert_eq!(
            rodar(&outra, "12").0.unwrap_err().mensagem,
            "A lista do Jump+ mudou de obra."
        );
        let ciclo = [
            ep("11", 1, "a", "12", "", "S"),
            ep("12", 2, "b", "11", "", "S"),
        ];
        let erro = rodar(&ciclo, "12").0.unwrap_err();
        assert_eq!(
            erro.mensagem,
            "O Jump+ interrompeu a paginação de episódios."
        );
        assert!(erro.retentavel);
    }

    #[test]
    #[ignore = "consulta o Jump+"]
    fn ao_vivo_episodio_unico() {
        let caps = capitulos(URL, &Cancelar::novo()).unwrap();
        assert_eq!(caps.len(), 1);
        assert_eq!(caps[0].source_id, URL);
        assert_eq!(caps[0].key, "chapter:1");
        assert_eq!(caps[0].page_count, 40);
        let erro = paginas(URL, &Cancelar::novo()).unwrap_err();
        assert_eq!(erro.codigo, Codigo::ConteudoIndisponivel);
    }
}
