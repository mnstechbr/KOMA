//! O conector Madara (`madara(site)` do kit): sites WordPress com o tema Madara, usados pelas
//! fontes que o usuário adiciona. Parte A.

use std::collections::{HashMap, HashSet};

use scraper::{ElementRef, Html};
use serde_json::{Map, Value, json};
use url::Url;

use super::kit::{self, achar, conteudo, tem_classe, todos};
use super::rede::{self, Opcoes};
use super::{Achado, Agregador, Cancelar, Capitulo, Codigo, ErroFonte, Pagina, Resultado};

/// `{id, name, origin, kind, imageHosts?}` de `koma:custom-sources:v1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    pub id: String,
    pub name: String,
    pub origin: String,
    pub kind: String,
    pub image_hosts: Option<Vec<String>>,
}

/// `imageHost(host)`.
pub type HostDeImagem = Box<dyn Fn(&str) -> bool + Send + Sync>;

/// O que `madara(site)` devolve, menos o `connector` (que é este mesmo tipo como `Agregador`).
pub struct Madara {
    pub site: Site,
    /// `imageHost(host)`; `None` = aceita qualquer host (o `() => true` de `addCustomSource`).
    pub host_de_imagem: Option<HostDeImagem>,
}

/// `seoTitles(texto)`; vem de fora para os testes não dependerem de outra parte.
type Seo = fn(&str) -> (Vec<String>, String);

/// `.slice(0, n)` do JavaScript, que conta em unidades UTF-16.
pub(crate) fn fatia(s: &str, n: usize) -> String {
    let mut usados = 0;
    for (i, c) in s.char_indices() {
        usados += c.len_utf16();
        if usados > n {
            return s[..i].to_string();
        }
    }
    s.to_string()
}

fn trim(s: &str) -> &str {
    crate::chaves::trim_js(s)
}

fn so(s: &str, permite: impl Fn(u8) -> bool) -> bool {
    !s.is_empty() && s.bytes().all(permite)
}

fn slug_ok(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
}

/// `findClass(raiz.children, nome)`.
fn classe<'a>(raiz: ElementRef<'a>, nome: &str) -> Option<ElementRef<'a>> {
    achar(raiz, |e| tem_classe(e, nome))
}

/// `findClass(doc.children, nome)`: inclui o próprio `<html>`.
fn classe_no_doc<'a>(doc: &'a Html, nome: &str) -> Option<ElementRef<'a>> {
    let raiz = doc.root_element();
    if tem_classe(&raiz, nome) {
        Some(raiz)
    } else {
        classe(raiz, nome)
    }
}

fn nome_e(e: &ElementRef, nome: &str) -> bool {
    e.value().name() == nome
}

/// `content(nodes, name)`.
fn campo(raiz: ElementRef, nome: &str) -> String {
    classe(raiz, nome)
        .map(|pai| {
            let alvo = classe(pai, "summary-content").unwrap_or(pai);
            fatia(trim(&conteudo(&alvo)), 12000)
        })
        .unwrap_or_default()
}

/// `/\/chapter-(\d+(?:[.-]\d+)*)\/$/` com os `-` trocados por `.`.
fn numero_do_endereco(href: &str) -> Option<String> {
    href.match_indices("/chapter-").find_map(|(i, m)| {
        let resto = href[i + m.len()..].strip_suffix('/')?;
        let partes: Vec<&str> = resto.split(['.', '-']).collect();
        partes
            .iter()
            .all(|p| so(p, |b| b.is_ascii_digit()))
            .then(|| resto.replace('-', "."))
    })
}

/// `/\/themes\/|loading\d*\.(svg|gif)/`.
fn imagem_de_tema(valor: &str) -> bool {
    valor.contains("/themes/")
        || valor.match_indices("loading").any(|(i, m)| {
            let resto = valor[i + m.len()..].trim_start_matches(|c: char| c.is_ascii_digit());
            resto.starts_with(".svg") || resto.starts_with(".gif")
        })
}

const SEM_RESULTADOS: [&str; 7] = [
    "no posts",
    "no results",
    "no matches",
    "nothing found",
    "not found",
    "no-posts",
    "no manga",
];

impl Madara {
    fn host(&self) -> String {
        Url::parse(&self.site.origin)
            .ok()
            .and_then(|u| u.host_str().map(String::from))
            .unwrap_or_default()
    }

    fn imagem_ok(&self, host: &str) -> bool {
        host == self.host() || self.host_de_imagem.as_ref().is_none_or(|f| f(host))
    }

    /// `^/{kind}/[a-z0-9-]+/$` e `^/{kind}/[a-z0-9-]+/[a-z0-9._-]+/$`, em partes.
    fn partes<'a>(&self, caminho: &'a str) -> Option<Vec<&'a str>> {
        let resto = caminho
            .strip_prefix('/')?
            .strip_prefix(self.site.kind.as_str())?
            .strip_prefix('/')?
            .strip_suffix('/')?;
        Some(resto.split('/').collect())
    }

    fn caminho_de_obra(&self, caminho: &str) -> bool {
        self.partes(caminho)
            .is_some_and(|p| p.len() == 1 && so(p[0], slug_ok))
    }

    fn caminho_de_capitulo(&self, caminho: &str) -> bool {
        self.partes(caminho).is_some_and(|p| {
            p.len() == 2 && so(p[0], slug_ok) && so(p[1], |b| slug_ok(b) || b == b'.' || b == b'_')
        })
    }

    fn mesma_origem(&self, u: &Url) -> bool {
        u.origin().ascii_serialization() == self.site.origin
    }

    /// `slugOf(url)`.
    fn slug_de(url: &str) -> String {
        Url::parse(url)
            .ok()
            .and_then(|u| u.path().split('/').nth(2).map(String::from))
            .unwrap_or_else(|| "undefined".into())
    }

    fn id_da_obra(&self, url: &str) -> String {
        format!("{}:{}", self.site.id, Self::slug_de(url))
    }

    fn pagina(&self, url: &str, cancelar: &Cancelar, opcoes: &Opcoes) -> Resultado<Html> {
        Ok(Html::parse_document(&rede::texto(url, cancelar, opcoes)?))
    }

    /// `workUrl(slug)`.
    pub fn url_da_obra(&self, slug: &str) -> String {
        format!("{}/{}/{slug}/", self.site.origin, self.site.kind)
    }

    /// `catalogSearch(q)`: obras do catálogo (`CatalogWork`).
    pub fn buscar_no_catalogo(&self, consulta: &str, cancelar: &Cancelar) -> Resultado<Vec<Value>> {
        let url = format!(
            "{}/?s={}&post_type=wp-manga",
            self.site.origin,
            crate::biblioteca::codificar(consulta)
        );
        let doc = self.pagina(&url, cancelar, &Opcoes::default())?;
        self.ler_busca(&doc, super::titulos::titulos_seo)
    }

    /// `catalogWork(sourceId)`.
    pub fn obra_do_catalogo(&self, source_id: &str, cancelar: &Cancelar) -> Resultado<Value> {
        let url = self.url_da_obra(source_id.get(self.site.id.len() + 1..).unwrap_or_default());
        let doc = self.pagina(&url, cancelar, &Opcoes::default())?;
        self.ler_obra(&doc, &url, super::titulos::titulos_seo)
    }

    /// `parseChapters(doc, url)`.
    fn ler_capitulos(&self, doc: &Html, url: &str) -> Vec<Capitulo> {
        let base = Url::parse(url).ok();
        todos(doc.root_element(), |e| {
            nome_e(e, "li") && tem_classe(e, "wp-manga-chapter")
        })
        .into_iter()
        .filter_map(|item| {
            let ancora = achar(item, |e| {
                nome_e(e, "a") && e.value().attr("href").is_some_and(|h| !h.is_empty())
            })?;
            let href = base
                .as_ref()?
                .join(trim(ancora.value().attr("href")?))
                .ok()?
                .to_string();
            if !self.possui(&href) || !href.starts_with(url) {
                return None;
            }
            let numero = numero_do_endereco(&href)
                .or_else(|| kit::numero_do_capitulo(&kit::texto(Some(&ancora))));
            Some(kit::capitulo(&href, numero, "", "en"))
        })
        .collect()
    }

    /// `parsePages(doc, chapterId)`.
    fn ler_paginas(&self, doc: &Html, source_id: &str) -> Resultado<Vec<Pagina>> {
        let nome = &self.site.name;
        let leitor = classe_no_doc(doc, "reading-content").ok_or_else(|| {
            ErroFonte::com(
                format!("{nome} lista este capítulo, mas ainda não disponibilizou suas páginas."),
                true,
                Codigo::ConteudoIndisponivel,
            )
        })?;
        let urls = todos(leitor, |e| {
            nome_e(e, "img") && tem_classe(e, "wp-manga-chapter-img")
        })
        .into_iter()
        .map(|img| {
            let a = |n: &str| img.value().attr(n).filter(|v| !v.is_empty());
            trim(
                a("data-src")
                    .or(a("data-lazy-src"))
                    .or(a("src"))
                    .unwrap_or_default(),
            )
            .to_string()
        })
        .filter(|v| !v.is_empty() && !imagem_de_tema(v))
        .map(|v| kit::imagem_permitida(&v, source_id, &|h| self.imagem_ok(h), nome))
        .collect::<Resultado<Vec<String>>>()?;
        if (1..=2).contains(&urls.len())
            && urls
                .iter()
                .any(|u| u.to_ascii_lowercase().contains("/banner."))
        {
            return Err(ErroFonte::com(
                "Este capítulo contém apenas créditos ou aviso da fonte; as páginas da história ainda não estão disponíveis.",
                true,
                Codigo::ConteudoIndisponivel,
            ));
        }
        kit::lista_de_paginas(urls, nome)
    }

    /// `mapWork(nodes, url)`, com `raiz` no lugar de `nodes` (os filhos dela).
    fn mapear_obra(&self, raiz: ElementRef, url: &str, seo: Seo) -> Resultado<Value> {
        let no_titulo = classe(raiz, "post-title").or_else(|| achar(raiz, |e| nome_e(e, "h1")));
        let cabeca =
            no_titulo.map(|t| achar(t, |e| nome_e(e, "h1") || nome_e(e, "h3")).unwrap_or(t));
        let direto = cabeca
            .map(|c| {
                let partes: Vec<&str> = c
                    .children()
                    .filter_map(|n| n.value().as_text().map(|t| &**t))
                    .collect();
                trim(&partes.join(" ")).to_string()
            })
            .unwrap_or_default();
        let bruto = if direto.is_empty() {
            cabeca.map(|c| conteudo(&c)).unwrap_or_default()
        } else {
            direto
        };
        let titulo = fatia(&kit::juntar_espacos(&bruto), 400);
        if titulo.is_empty() {
            return Err(ErroFonte::novo("A fonte não retornou o título da obra."));
        }
        let resumo = classe(raiz, "summary__content")
            .map(|s| trim(&conteudo(&s)).to_string())
            .unwrap_or_default();
        let (seo_titulos, resto) = seo(&resumo);
        let mut vistos = HashSet::new();
        let apelidos: Vec<Value> = campo(raiz, "mg_alternative")
            .split([',', ';', '\n'])
            .map(|v| trim(v).to_string())
            .filter(|v| !v.is_empty())
            .chain(seo_titulos)
            .filter(|v| vistos.insert(v.clone()))
            .map(|t| json!({"language": "und", "title": t}))
            .collect();
        let miniatura = classe(raiz, "tab-thumb").or_else(|| classe(raiz, "summary_image"));
        let imagem = miniatura.and_then(|m| achar(m, |e| nome_e(e, "img")));
        let atributo = |n: &str| {
            imagem
                .and_then(|i| i.value().attr(n))
                .filter(|v| !v.is_empty())
        };
        // Sem imagem, `new URL('', origin)` é a própria raiz do site, como na ponte.
        let capa = Url::parse(&self.site.origin)
            .and_then(|o| o.join(atributo("data-src").or(atributo("src")).unwrap_or_default()))
            .ok()
            .and_then(|u| rede::url_conferida(u.as_str()).ok())
            .filter(|u| {
                let h = u.host_str().unwrap_or_default();
                h == self.host() || self.host_de_imagem.as_ref().is_none_or(|f| f(h))
            })
            .map(|u| u.to_string());
        let generos: Vec<String> = campo(raiz, "mg_genres")
            .split(',')
            .map(|v| trim(v).to_string())
            .filter(|v| !v.is_empty())
            .collect();
        let tem = |g: &str| generos.iter().any(|x| x.to_lowercase() == g);
        let origem = if tem("manhwa") {
            "ko"
        } else if tem("manhua") {
            "zh"
        } else if tem("manga") {
            "ja"
        } else {
            "und"
        };
        let autores: Vec<String> = [campo(raiz, "mg_author"), campo(raiz, "mg_artists")]
            .into_iter()
            .filter(|a| !a.is_empty())
            .collect();
        let mut obra = json!({
            "source": self.site.id,
            "sourceName": self.site.name,
            "sourceId": self.id_da_obra(url),
            "title": titulo,
            "originalTitle": titulo,
            "aliases": apelidos,
            "description": fatia(&resto, 12000),
            "descriptionLanguage": "en",
            "originalLanguage": origem,
            "authors": autores,
            "genres": generos,
            "year": null,
            "coverFile": if capa.is_some() { json!("cover.jpg") } else { Value::Null },
        });
        if let (Some(c), Some(m)) = (capa, obra.as_object_mut()) {
            m.insert("coverSourceUrl".into(), json!(c));
        }
        Ok(obra)
    }

    /// `parseSearch(doc)`.
    fn ler_busca(&self, doc: &Html, seo: Seo) -> Resultado<Vec<Value>> {
        let raiz = doc.root_element();
        let origem = Url::parse(&self.site.origin).ok();
        let junta = |href: &str| {
            origem
                .as_ref()
                .and_then(|o| o.join(href).ok())
                .map(|u| u.to_string())
        };
        let entradas = todos(raiz, |e| tem_classe(e, "c-tabs-item__content"));
        // `Map`: a posição da primeira vez, o valor da última.
        let mut lugar: HashMap<String, usize> = HashMap::new();
        let mut obras: Vec<Value> = Vec::new();
        let mut guardar = |obra: Value| {
            let id = obra["sourceId"].as_str().unwrap_or_default().to_string();
            match lugar.get(&id) {
                Some(&i) => obras[i] = obra,
                None => {
                    lugar.insert(id, obras.len());
                    obras.push(obra);
                }
            }
        };
        for entrada in entradas.iter().take(30) {
            let ancora = classe(*entrada, "post-title").and_then(|h| achar(h, |e| nome_e(e, "a")));
            let Some(href) =
                ancora.and_then(|a| junta(a.value().attr("href").unwrap_or("undefined")))
            else {
                continue;
            };
            if !self.obra(&href) {
                continue;
            }
            // Um resultado inválido não invalida os outros.
            if let Ok(obra) = self.mapear_obra(*entrada, &href, seo) {
                guardar(obra);
            }
        }
        if entradas.is_empty() {
            for cabeca in todos(raiz, |e| tem_classe(e, "post-title")) {
                let ancora = achar(cabeca, |e| {
                    nome_e(e, "a") && e.value().attr("href").is_some_and(|h| !h.is_empty())
                });
                let Some(href) = ancora.and_then(|a| junta(a.value().attr("href")?)) else {
                    continue;
                };
                if !self.obra(&href) {
                    continue;
                }
                let titulo = kit::texto(ancora.as_ref());
                guardar(json!({
                    "source": self.site.id,
                    "sourceName": self.site.name,
                    "sourceId": self.id_da_obra(&href),
                    "title": titulo,
                    "originalTitle": titulo,
                    "aliases": [],
                    "description": "",
                    "descriptionLanguage": "en",
                    "originalLanguage": "und",
                    "authors": [],
                    "genres": [],
                    "year": null,
                    "coverFile": null,
                }));
            }
        }
        let corpo = achar(raiz, |e| nome_e(e, "body"));
        if entradas.is_empty()
            && obras.is_empty()
            && !corpo.is_some_and(|b| tem_classe(&b, "search-no-results"))
        {
            let tudo = conteudo(&raiz).to_ascii_lowercase();
            if !SEM_RESULTADOS.iter().any(|p| tudo.contains(p)) {
                return Err(ErroFonte::retentavel(format!(
                    "{} não retornou uma página de busca válida.",
                    self.site.name
                )));
            }
        }
        Ok(obras)
    }

    /// O miolo de `catalogWork`, com a página já baixada.
    fn ler_obra(&self, doc: &Html, url: &str, seo: Seo) -> Resultado<Value> {
        let perfil = classe_no_doc(doc, "profile-manga")
            .or_else(|| classe_no_doc(doc, "site-content"))
            .unwrap_or_else(|| doc.root_element());
        let mut obra = self.mapear_obra(perfil, url, seo)?;
        // Ficha sem os nomes alternativos: a frase de SEO da página inteira também vale.
        let resumo = classe_no_doc(doc, "summary__content").unwrap_or(perfil);
        let (seo_titulos, resto) = seo(&conteudo(&resumo));
        let titulo = obra["title"].as_str().unwrap_or_default().to_string();
        let m = obra.as_object_mut().expect("obra é objeto");
        let mut apelidos = m["aliases"].as_array().cloned().unwrap_or_default();
        let conhecidos: HashSet<String> = apelidos
            .iter()
            .filter_map(|a| a["title"].as_str().map(String::from))
            .collect();
        apelidos.extend(
            seo_titulos
                .into_iter()
                .filter(|t| !conhecidos.contains(t) && *t != titulo)
                .map(|t| json!({"language": "und", "title": t})),
        );
        m.insert("aliases".into(), Value::Array(apelidos));
        m.insert("description".into(), json!(fatia(&resto, 12000)));
        Ok(obra)
    }

    /// `about(url)`: a obra do catálogo sem `originalLanguage`.
    fn ficha_de(obra: Value) -> Value {
        let mut m: Map<String, Value> = obra.as_object().cloned().unwrap_or_default();
        m.shift_remove("originalLanguage");
        Value::Object(m)
    }
}

impl Agregador for Madara {
    fn id(&self) -> &str {
        &self.site.id
    }
    fn nome(&self) -> &str {
        &self.site.name
    }
    fn obra(&self, url: &str) -> bool {
        Url::parse(url).is_ok_and(|u| {
            self.mesma_origem(&u)
                && self.caminho_de_obra(u.path())
                && u.query().is_none_or(str::is_empty)
        })
    }
    fn possui(&self, source_id: &str) -> bool {
        Url::parse(source_id).is_ok_and(|u| {
            self.mesma_origem(&u)
                && self.caminho_de_capitulo(u.path())
                && !self.caminho_de_obra(u.path())
        })
    }
    fn buscar(&self, consulta: &str, cancelar: &Cancelar) -> Resultado<Vec<Achado>> {
        Ok(self
            .buscar_no_catalogo(consulta, cancelar)?
            .into_iter()
            .map(|obra| {
                let id = obra["sourceId"].as_str().unwrap_or_default();
                Achado {
                    title: obra["title"].as_str().unwrap_or_default().to_string(),
                    url: self.url_da_obra(id.get(self.site.id.len() + 1..).unwrap_or_default()),
                }
            })
            .collect())
    }
    fn capitulos(
        &self,
        url_obra: &str,
        cancelar: &Cancelar,
        _conhecidos: &HashSet<String>,
    ) -> Resultado<Vec<Capitulo>> {
        if !self.obra(url_obra) {
            return Err(ErroFonte::novo(format!(
                "Link de obra inválido para {}.",
                self.site.name
            )));
        }
        // Índice na própria página da obra; versões novas do tema carregam por ajax.
        let mut itens = self.ler_capitulos(
            &self.pagina(url_obra, cancelar, &Opcoes::default())?,
            url_obra,
        );
        if itens.is_empty() {
            let ajax = Opcoes {
                post: true,
                form: Some(vec![]),
                cab: vec![("X-Requested-With".into(), "XMLHttpRequest".into())],
                tempo: None,
            };
            let doc = self.pagina(&format!("{url_obra}ajax/chapters/"), cancelar, &ajax)?;
            itens = self.ler_capitulos(&doc, url_obra);
        }
        kit::ordenados(itens, &self.site.name)
    }
    fn paginas(&self, source_id: &str, cancelar: &Cancelar) -> Resultado<Vec<Pagina>> {
        if !self.possui(source_id) {
            return Err(ErroFonte::novo(format!(
                "Capítulo inválido para {}.",
                self.site.name
            )));
        }
        let doc = self.pagina(source_id, cancelar, &Opcoes::default())?;
        self.ler_paginas(&doc, source_id)
    }
    fn ficha(&self, url_obra: &str, cancelar: &Cancelar) -> Option<Resultado<Value>> {
        Some(
            self.obra_do_catalogo(&self.id_da_obra(url_obra), cancelar)
                .map(Self::ficha_de),
        )
    }
    fn tem_ficha(&self) -> bool {
        true
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::fontes::rede::RegraHosts;

    pub(crate) fn site(id: &str, origin: &str) -> Site {
        Site {
            id: id.into(),
            name: id.into(),
            origin: origin.into(),
            kind: "manga".into(),
            image_hosts: None,
        }
    }

    fn madara() -> Madara {
        Madara {
            site: Site {
                name: "Leitor Um".into(),
                ..site("leitor-um", "https://www.leitor-um.example")
            },
            host_de_imagem: Some(Box::new(|h| h == "img.leitor-um.example")),
        }
    }

    fn seo_falso(t: &str) -> (Vec<String>, String) {
        match t.split_once(" || ") {
            Some((a, b)) => (vec![a.trim().to_string()], b.trim().to_string()),
            None => (vec![], t.to_string()),
        }
    }

    fn registrar() {
        rede::registrar_hosts(
            "custom:leitor-um",
            Some(RegraHosts {
                permite: Box::new(|h| {
                    h == "leitor-um.example" || h.ends_with(".leitor-um.example")
                }),
                referer: Some("https://www.leitor-um.example/".into()),
            }),
        );
    }

    #[test]
    fn enderecos_de_obra_e_capitulo() {
        let m = madara();
        assert!(m.obra("https://www.leitor-um.example/manga/a-b-1/"));
        assert!(m.obra("https://www.leitor-um.example/manga/a-b-1/?"));
        assert!(!m.obra("https://www.leitor-um.example/manga/a-b-1/?x=1"));
        assert!(!m.obra("https://www.leitor-um.example/manga/A/"));
        assert!(!m.obra("https://leitor-um.example/manga/a/"));
        assert!(!m.obra("https://www.leitor-um.example/manga/a/c/"));
        assert!(m.possui("https://www.leitor-um.example/manga/a/chapter-1.5_x/"));
        assert!(m.possui("https://www.leitor-um.example/manga/a/chapter-1/?style=list"));
        assert!(!m.possui("https://www.leitor-um.example/manga/a/"));
        assert!(!m.possui("https://www.leitor-um.example/mangas/a/c/"));
        assert_eq!(
            m.url_da_obra("solo"),
            "https://www.leitor-um.example/manga/solo/"
        );
        assert_eq!(
            numero_do_endereco("https://x/manga/a/chapter-10-5/").as_deref(),
            Some("10.5")
        );
        assert_eq!(
            numero_do_endereco("https://x/manga/a/chapter-1.2-3/").as_deref(),
            Some("1.2.3")
        );
        assert_eq!(numero_do_endereco("https://x/manga/a/chapter-1a/"), None);
        assert_eq!(numero_do_endereco("https://x/manga/a/ch-1/"), None);
        assert!(imagem_de_tema("https://x/wp-content/themes/a.png"));
        assert!(imagem_de_tema("https://x/loading12.gif"));
        assert!(!imagem_de_tema("https://x/loading-1.gif"));
    }

    #[test]
    fn capitulos_da_pagina() {
        let m = madara();
        let url = "https://www.leitor-um.example/manga/obra/";
        let doc = Html::parse_document(
            r#"<ul>
            <li class="wp-manga-chapter"><a href="">x</a><a href=" https://www.leitor-um.example/manga/obra/chapter-2/ ">Chapter 2</a></li>
            <li class="wp-manga-chapter  new"><a href="/manga/obra/ch-1-5/">Chapter 1.5 </a></li>
            <li class="wp-manga-chapter"><a href="https://www.leitor-um.example/manga/obra/extra/">Side story</a></li>
            <li class="wp-manga-chapter"><a href="https://www.leitor-um.example/manga/outra/chapter-9/">x</a></li>
            <li class="wp-manga-chapter"><a href="https://www.leitor-um.example/manga/obra/chapter-2/">dup</a></li>
            </ul>"#,
        );
        let caps = kit::ordenados(m.ler_capitulos(&doc, url), "Leitor Um").unwrap();
        let v: Vec<String> = caps.iter().map(|c| c.json().to_string()).collect();
        assert_eq!(
            v,
            [
                r#"{"sourceId":"https://www.leitor-um.example/manga/obra/ch-1-5/","key":"chapter:1.5","number":"1.5","volume":null,"title":"","language":"en","position":0,"pageCount":0}"#,
                r#"{"sourceId":"https://www.leitor-um.example/manga/obra/chapter-2/","key":"chapter:2","number":"2","volume":null,"title":"","language":"en","position":1,"pageCount":0}"#,
                r#"{"sourceId":"https://www.leitor-um.example/manga/obra/extra/","key":"special:https://www.leitor-um.example/manga/obra/extra/","number":null,"volume":null,"title":"","language":"en","position":2,"pageCount":0}"#,
            ]
        );
    }

    #[test]
    fn paginas_do_leitor() {
        registrar();
        let m = madara();
        let cap = "https://www.leitor-um.example/manga/obra/chapter-1/";
        let doc = Html::parse_document(
            r#"<div class="reading-content">
            <img class="wp-manga-chapter-img" src="/wp-content/themes/madara/loading.gif" data-src=" https://img.leitor-um.example/1.webp ">
            <img class="wp-manga-chapter-img" data-lazy-src="/wp-content/uploads/2.JPG">
            <img class="wp-manga-chapter-img" src="https://www.leitor-um.example/wp-content/themes/x/loading.svg">
            <img class="outra" src="https://exemplo.com/x.jpg">
            </div>"#,
        );
        let p = m.ler_paginas(&doc, cap).unwrap();
        assert_eq!(
            p,
            [
                Pagina {
                    name: "page-0001.webp".into(),
                    url: "https://img.leitor-um.example/1.webp".into()
                },
                Pagina {
                    name: "page-0002.jpg".into(),
                    url: "https://www.leitor-um.example/wp-content/uploads/2.JPG".into()
                },
            ]
        );
        let banner = Html::parse_document(
            r#"<div class="reading-content"><img class="wp-manga-chapter-img" src="/a/Banner.png"></div>"#,
        );
        let e = m.ler_paginas(&banner, cap).unwrap_err();
        assert_eq!(e.codigo, Codigo::ConteudoIndisponivel);
        assert!(e.retentavel);
        let fora = Html::parse_document(
            r#"<div class="reading-content"><img class="wp-manga-chapter-img" src="https://exemplo.com/1.jpg"></div>"#,
        );
        assert_eq!(
            m.ler_paginas(&fora, cap).unwrap_err(),
            ErroFonte::destino_bloqueado()
        );
        let outro = Html::parse_document(
            r#"<div class="reading-content"><img class="wp-manga-chapter-img" src="https://cdn.leitor-um.example/1.jpg"></div>"#,
        );
        assert_eq!(
            m.ler_paginas(&outro, cap).unwrap_err().mensagem,
            "Leitor Um retornou uma imagem de outro serviço."
        );
        let vazio = Html::parse_document("<p>nada</p>");
        assert_eq!(
            m.ler_paginas(&vazio, cap).unwrap_err().mensagem,
            "Leitor Um lista este capítulo, mas ainda não disponibilizou suas páginas."
        );
        let sem = Html::parse_document(r#"<div class="reading-content"></div>"#);
        assert_eq!(
            m.ler_paginas(&sem, cap).unwrap_err().mensagem,
            "Leitor Um lista este capítulo, mas não disponibilizou as páginas."
        );
    }

    #[test]
    fn busca_detalhada_e_simples() {
        registrar();
        let m = madara();
        let doc = Html::parse_document(
            r#"<body class="search"><div class="c-tabs-item__content">
              <div class="tab-thumb"><a><img data-src="https://www.leitor-um.example/c.jpg" src="x.png"></a></div>
              <div class="post-title"><h3 class="h4"><a href="https://www.leitor-um.example/manga/solo-leveling/">Solo  Leveling</a></h3></div>
              <div class="mg_alternative"><div class="summary-content"> Na Honjaman; 나 혼자만 레벨업,Na Honjaman</div></div>
              <div class="mg_author"><div class="summary-content"> Chugong </div></div>
              <div class="mg_genres"><div class="summary-content">Action, Manhwa ,</div></div>
            </div>
            <div class="c-tabs-item__content"><div class="post-title"><a href="/manga/x/chapter-1/">x</a></div></div>
            <div class="c-tabs-item__content"><div class="post-title"><h3><a href="/manga/sem-titulo/"> </a></h3></div></div>
            </body>"#,
        );
        let r = m.ler_busca(&doc, seo_falso).unwrap();
        assert_eq!(
            Value::Array(r).to_string(),
            r#"[{"source":"leitor-um","sourceName":"Leitor Um","sourceId":"leitor-um:solo-leveling","title":"Solo Leveling","originalTitle":"Solo Leveling","aliases":[{"language":"und","title":"Na Honjaman"},{"language":"und","title":"나 혼자만 레벨업"}],"description":"","descriptionLanguage":"en","originalLanguage":"ko","authors":["Chugong"],"genres":["Action","Manhwa"],"year":null,"coverFile":"cover.jpg","coverSourceUrl":"https://www.leitor-um.example/c.jpg"}]"#
        );
        let simples = Html::parse_document(
            r#"<div class="post-title"><a href="/manga/a-b/"> A   B </a></div><div class="post-title"><a href="/blog/x/">x</a></div>"#,
        );
        let r = m.ler_busca(&simples, seo_falso).unwrap();
        assert_eq!(
            Value::Array(r).to_string(),
            r#"[{"source":"leitor-um","sourceName":"Leitor Um","sourceId":"leitor-um:a-b","title":"A B","originalTitle":"A B","aliases":[],"description":"","descriptionLanguage":"en","originalLanguage":"und","authors":[],"genres":[],"year":null,"coverFile":null}]"#
        );
        let vazia =
            Html::parse_document(r#"<body class="search search-no-results"><p>x</p></body>"#);
        assert!(m.ler_busca(&vazia, seo_falso).unwrap().is_empty());
        let texto = Html::parse_document(r#"<body><p>Nothing Found</p></body>"#);
        assert!(m.ler_busca(&texto, seo_falso).unwrap().is_empty());
        let erro = Html::parse_document(r#"<body><p>Just a moment...</p></body>"#);
        let e = m.ler_busca(&erro, seo_falso).unwrap_err();
        assert_eq!(
            (e.mensagem.as_str(), e.retentavel),
            ("Leitor Um não retornou uma página de busca válida.", true)
        );
    }

    #[test]
    fn ficha_da_obra() {
        let m = Madara {
            host_de_imagem: None,
            ..madara()
        };
        // Sem regra de hosts registrada a capa não passa (a ponte faz o mesmo).
        let m = Madara {
            site: site("teste-ficha", "https://ficha.exemplo"),
            ..m
        };
        let doc = Html::parse_document(
            r#"<div class="site-content"><div class="profile-manga">
              <div class="post-title"><h1> <span class="hot">HOT</span> Título  da Obra </h1></div>
              <div class="summary_image"><img src="/capa.jpg"></div>
              <div class="mg_genres"><div class="summary-content">Manga</div></div>
              <div class="mg_alternative"><div class="summary-content">Outro Nome</div></div>
            </div>
            <div class="summary__content"> Nome SEO || Sinopse longa. </div></div>"#,
        );
        let url = "https://ficha.exemplo/manga/titulo/";
        let obra = m.ler_obra(&doc, url, seo_falso).unwrap();
        assert_eq!(
            obra.to_string(),
            r#"{"source":"teste-ficha","sourceName":"teste-ficha","sourceId":"teste-ficha:titulo","title":"Título da Obra","originalTitle":"Título da Obra","aliases":[{"language":"und","title":"Outro Nome"},{"language":"und","title":"Nome SEO"}],"description":"Sinopse longa.","descriptionLanguage":"en","originalLanguage":"ja","authors":[],"genres":["Manga"],"year":null,"coverFile":null}"#
        );
        let ficha = Madara::ficha_de(obra);
        assert!(ficha.get("originalLanguage").is_none());
        assert_eq!(ficha["title"], "Título da Obra");
        let vazio = Html::parse_document("<p></p>");
        assert_eq!(
            m.ler_obra(&vazio, url, seo_falso).unwrap_err().mensagem,
            "A fonte não retornou o título da obra."
        );
    }

    #[test]
    fn fatia_conta_utf16() {
        assert_eq!(fatia("aé😀b", 3), "aé");
        assert_eq!(fatia("aé😀b", 4), "aé😀");
        assert_eq!(fatia("ab", 9), "ab");
    }
}
