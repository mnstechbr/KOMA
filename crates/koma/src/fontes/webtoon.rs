//! WEBTOON (oficial, EN): conector embutido, sempre o primeiro da lista. Parte A.
//!
//! Publicação oficial em inglês: só os episódios gratuitos da lista pública entram.

use std::collections::HashSet;

use scraper::{ElementRef, Html};

use super::kit::{self, achar, tem_classe, todos};
use super::rede::{self, Opcoes};
use super::{Achado, Agregador, Cancelar, Capitulo, ErroFonte, Pagina, Resultado};

pub struct Webtoon;

const RAIZ: &str = "https://www.webtoons.com/en/";

fn slug(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn digitos(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn href<'a>(e: &ElementRef<'a>) -> &'a str {
    e.value().attr("href").unwrap_or_default()
}

fn pagina(url: &str, cancelar: &Cancelar) -> Resultado<Html> {
    Ok(Html::parse_document(&rede::texto(
        url,
        cancelar,
        &Opcoes::default(),
    )?))
}

impl Webtoon {
    /// `(href, título)` de cada `li._episodeItem` de uma página da lista.
    fn episodios(&self, doc: &Html) -> Vec<(String, String)> {
        todos(doc.root_element(), |e| {
            e.value().name() == "li" && tem_classe(e, "_episodeItem")
        })
        .into_iter()
        .filter_map(|item| {
            let ancora = achar(item, |e| e.value().name() == "a" && self.possui(href(e)))?;
            let titulo = kit::texto(achar(item, |e| tem_classe(e, "subj")).as_ref());
            Some((href(&ancora).to_string(), titulo))
        })
        .collect()
    }

    fn achados(&self, doc: &Html) -> Vec<Achado> {
        let mut vistos = HashSet::new();
        todos(doc.root_element(), |e| {
            e.value().name() == "a" && self.obra(href(e))
        })
        .into_iter()
        .filter_map(|a| {
            let titulo = kit::texto(achar(a, |e| tem_classe(e, "title")).as_ref());
            (!titulo.is_empty() && vistos.insert(href(&a).to_string())).then(|| Achado {
                title: titulo,
                url: href(&a).to_string(),
            })
        })
        .collect()
    }

    fn imagens(&self, doc: &Html, source_id: &str) -> Resultado<Vec<Pagina>> {
        let urls = todos(doc.root_element(), |e| {
            e.value().name() == "img" && tem_classe(e, "_images")
        })
        .into_iter()
        .map(|img| {
            let valor = img.value().attr("data-url").unwrap_or_default();
            kit::imagem_permitida(
                valor,
                source_id,
                &|h| h == "webtoon-phinf.pstatic.net",
                "WEBTOON",
            )
        })
        .collect::<Resultado<Vec<String>>>()?;
        kit::lista_de_paginas(urls, "WEBTOON")
    }
}

impl Agregador for Webtoon {
    fn id(&self) -> &str {
        "webtoons"
    }
    fn nome(&self) -> &str {
        "WEBTOON (oficial)"
    }
    fn oficial(&self) -> bool {
        true
    }
    /// `^https://www\.webtoons\.com/en/(?!canvas/)[a-z0-9-]+/[a-z0-9-]+/list\?title_no=\d+$`.
    fn obra(&self, url: &str) -> bool {
        let Some((caminho, titulo)) = url
            .strip_prefix(RAIZ)
            .and_then(|r| r.split_once("/list?title_no="))
        else {
            return false;
        };
        let partes: Vec<&str> = caminho.split('/').collect();
        !url[RAIZ.len()..].starts_with("canvas/")
            && partes.len() == 2
            && partes.iter().all(|p| slug(p))
            && digitos(titulo)
    }
    /// `^https://www\.webtoons\.com/en/[a-z0-9-]+/[a-z0-9-]+/[a-z0-9-]+/viewer\?title_no=\d+&episode_no=\d+$`.
    fn possui(&self, source_id: &str) -> bool {
        let Some((caminho, resto)) = source_id
            .strip_prefix(RAIZ)
            .and_then(|r| r.split_once("/viewer?title_no="))
        else {
            return false;
        };
        let partes: Vec<&str> = caminho.split('/').collect();
        partes.len() == 3
            && partes.iter().all(|p| slug(p))
            && resto
                .split_once("&episode_no=")
                .is_some_and(|(t, e)| digitos(t) && digitos(e))
    }
    fn buscar(&self, consulta: &str, cancelar: &Cancelar) -> Resultado<Vec<Achado>> {
        let url = format!(
            "https://www.webtoons.com/en/search?keyword={}",
            crate::biblioteca::codificar(consulta)
        );
        Ok(self.achados(&pagina(&url, cancelar)?))
    }
    fn capitulos(
        &self,
        url_obra: &str,
        cancelar: &Cancelar,
        conhecidos: &HashSet<String>,
    ) -> Resultado<Vec<Capitulo>> {
        if !self.obra(url_obra) {
            return Err(ErroFonte::novo("Link de obra inválido para WEBTOON."));
        }
        let mut vistos = HashSet::new();
        let mut itens = Vec::new();
        for numero in 1..=200 {
            let doc = pagina(&format!("{url_obra}&page={numero}"), cancelar)?;
            let (mut novos, mut frescos) = (0, 0);
            for (href, titulo) in self.episodios(&doc) {
                if !vistos.insert(href.clone()) {
                    continue;
                }
                // Número pelo título ("Episode 12"); sem ele, não mescla com outras fontes.
                itens.push(kit::capitulo(
                    &href,
                    kit::numero_do_capitulo(&titulo),
                    &titulo,
                    "en",
                ));
                novos += 1;
                if !conhecidos.contains(&href) {
                    frescos += 1;
                }
            }
            // A lista vem do mais novo ao mais antigo: página sem episódio novo encerra.
            if novos == 0 || (!conhecidos.is_empty() && frescos == 0) {
                break;
            }
        }
        kit::ordenados(itens, "WEBTOON")
    }
    fn paginas(&self, source_id: &str, cancelar: &Cancelar) -> Resultado<Vec<Pagina>> {
        if !self.possui(source_id) {
            return Err(ErroFonte::novo("Capítulo inválido para WEBTOON."));
        }
        self.imagens(&pagina(source_id, cancelar)?, source_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enderecos() {
        let w = Webtoon;
        assert!(w.obra("https://www.webtoons.com/en/action/omniscient-reader/list?title_no=2154"));
        assert!(!w.obra("https://www.webtoons.com/en/canvas/x/list?title_no=1"));
        assert!(!w.obra("https://www.webtoons.com/en/action/x/list?title_no=1&page=2"));
        assert!(!w.obra("https://www.webtoons.com/en/action/X/list?title_no=1"));
        assert!(!w.obra("https://www.webtoons.com/en/a/b/c/list?title_no=1"));
        assert!(!w.obra("https://www.webtoons.com/en/a/b/list?title_no="));
        assert!(w.possui(
            "https://www.webtoons.com/en/action/omniscient-reader/episode-1/viewer?title_no=2154&episode_no=1"
        ));
        assert!(w.possui("https://www.webtoons.com/en/canvas/a/b/viewer?title_no=1&episode_no=2"));
        assert!(!w.possui("https://www.webtoons.com/en/a/b/c/viewer?title_no=1&episode_no=2&x=1"));
        assert!(!w.possui("https://www.webtoons.com/en/a/b/viewer?title_no=1&episode_no=2"));
    }

    #[test]
    fn busca_episodios_e_imagens() {
        let w = Webtoon;
        let busca = Html::parse_document(
            r#"<a href="https://www.webtoons.com/en/action/a-b/list?title_no=1"><p class="title"> A  B </p></a>
            <a href="https://www.webtoons.com/en/action/a-b/list?title_no=1"><p class="title">Outro</p></a>
            <a href="https://www.webtoons.com/en/action/c/list?title_no=2"><p>sem</p></a>
            <a href="/en/action/d/list?title_no=3"><p class="title">rel</p></a>"#,
        );
        let r = w.achados(&busca);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].title, "A B");
        let lista = Html::parse_document(
            r#"<ul><li class="_episodeItem"><a href="https://www.webtoons.com/en/action/a-b/episode-12/viewer?title_no=1&amp;episode_no=12"><span class="subj"><span>Episode 12</span></span></a></li>
            <li class="_episodeItem"><a href="/x">x</a></li>
            <li class="_episodeItem"><a href="https://www.webtoons.com/en/action/a-b/prologue/viewer?title_no=1&amp;episode_no=1"><span class="subj">Prologue</span></a></li></ul>"#,
        );
        let eps = w.episodios(&lista);
        let um =
            "https://www.webtoons.com/en/action/a-b/episode-12/viewer?title_no=1&episode_no=12";
        let dois = "https://www.webtoons.com/en/action/a-b/prologue/viewer?title_no=1&episode_no=1";
        assert_eq!(
            eps,
            [
                (um.to_string(), "Episode 12".to_string()),
                (dois.to_string(), "Prologue".to_string()),
            ]
        );
        let imagens = Html::parse_document(
            r#"<img class="_images" data-url="https://webtoon-phinf.pstatic.net/1/a.jpg?type=q90"><img class="_images" data-url="https://webtoon-phinf.pstatic.net/1/b.png">"#,
        );
        let p = w.imagens(&imagens, um).unwrap();
        assert_eq!(p[0].name, "page-0001.jpg");
        assert_eq!(p[1].name, "page-0002.png");
        assert_eq!(
            p[0].url,
            "https://webtoon-phinf.pstatic.net/1/a.jpg?type=q90"
        );
        let sem = Html::parse_document(r#"<img class="_images">"#);
        assert_eq!(
            w.imagens(&sem, um).unwrap_err().mensagem,
            "WEBTOON retornou uma imagem de outro serviço."
        );
    }
}
