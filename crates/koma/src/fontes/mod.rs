//! Fontes de capítulos: a rede que só fala com destinos permitidos, os conectores (MangaDex,
//! sites Madara, WEBTOON, Naver, Kuaikan, Jump+, conectores locais em `.mjs`) e as regras que
//! juntam as versões de um mesmo capítulo. Mesmo comportamento de `lib/backend/works/*` da ponte.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Map, Value, json};

pub mod catalogo;
pub mod descoberta;
pub mod downloads;
pub mod fantasmas;
pub mod jump;
pub mod kit;
pub mod kuaikan;
pub mod locais;
pub mod madara;
pub mod mangadex;
pub mod mescla;
pub mod mesma_obra;
pub mod naver;
pub mod nuxt;
pub mod obras;
pub mod oficial;
pub mod publicacao;
pub mod rede;
pub mod registro;
pub mod sincronizar;
pub mod titulos;
pub mod trabalho;
pub mod usuario;
pub mod webtoon;

/// O `code` do `SourceError`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codigo {
    Fonte,
    Pausado,
    DestinoBloqueado,
    ConteudoIndisponivel,
}

impl Codigo {
    pub fn texto(self) -> &'static str {
        match self {
            Codigo::Fonte => "source_error",
            Codigo::Pausado => "paused",
            Codigo::DestinoBloqueado => "destination_blocked",
            Codigo::ConteudoIndisponivel => "content_unavailable",
        }
    }
}

/// `SourceError`: a mensagem vai para a tela e para o banco como está, então é a mesma da ponte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErroFonte {
    pub mensagem: String,
    pub retentavel: bool,
    pub codigo: Codigo,
}

impl ErroFonte {
    /// `new SourceError(msg)`: não retentável, `source_error`.
    pub fn novo(mensagem: impl Into<String>) -> Self {
        Self::com(mensagem, false, Codigo::Fonte)
    }
    /// `new SourceError(msg, true)`.
    pub fn retentavel(mensagem: impl Into<String>) -> Self {
        Self::com(mensagem, true, Codigo::Fonte)
    }
    pub fn com(mensagem: impl Into<String>, retentavel: bool, codigo: Codigo) -> Self {
        ErroFonte {
            mensagem: mensagem.into(),
            retentavel,
            codigo,
        }
    }
    /// `SourceError('Processamento pausado.', false, 'paused')`.
    pub fn pausado() -> Self {
        Self::com("Processamento pausado.", false, Codigo::Pausado)
    }
    /// `SourceError('A fonte retornou um endereço de download não permitido.', false, 'destination_blocked')`.
    pub fn destino_bloqueado() -> Self {
        Self::com(
            "A fonte retornou um endereço de download não permitido.",
            false,
            Codigo::DestinoBloqueado,
        )
    }
}

impl std::fmt::Display for ErroFonte {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.mensagem)
    }
}

impl std::error::Error for ErroFonte {}

pub type Resultado<T> = Result<T, ErroFonte>;

/// O `AbortSignal`: quem pausa ou fecha marca `true`; a rede e os conectores conferem entre um
/// pedido e outro e devolvem `ErroFonte::pausado()`.
#[derive(Clone, Default, Debug)]
pub struct Cancelar(pub Arc<AtomicBool>);

impl Cancelar {
    pub fn novo() -> Self {
        Self::default()
    }
    pub fn cancelar(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn cancelado(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
    /// `Err(pausado)` se já foi cancelado.
    pub fn conferir(&self) -> Resultado<()> {
        if self.cancelado() {
            Err(ErroFonte::pausado())
        } else {
            Ok(())
        }
    }
}

/// A ordem das chaves no JSON de um capítulo, que é a do literal de quem o criou na ponte.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ordem {
    /// `sourceId, key, number, volume, title, language, position, pageCount` (MangaDex e a linha
    /// guardada em `work_source_versions.metadata_json`).
    #[default]
    Padrao,
    /// `sourceId, key, title, number, volume, language, position, pageCount`: só onde a ponte
    /// monta o objeto nessa ordem (o `chapter()` do kit usa a padrão).
    Kit,
}

/// `SourceChapter`. `source_id` é a versão (UUID do MangaDex ou URL https); `key` é o capítulo
/// dentro da obra (`chapter:N`, `chapter:N:volume:V`, `special:<id>`, `jump:<id>`, `kuaikan:<id>`).
#[derive(Clone, Debug, PartialEq)]
pub struct Capitulo {
    pub source_id: String,
    pub key: String,
    pub title: String,
    pub number: Option<String>,
    pub volume: Option<String>,
    pub alternatives: Option<Vec<Capitulo>>,
    pub language: String,
    /// Número JS: sai como inteiro quando não tem fração (`koma::biblioteca::numero`).
    pub position: f64,
    pub page_count: i64,
    pub ordem: Ordem,
}

impl Capitulo {
    /// O objeto que a ponte devolveria (rota `catalog/[id]/chapters`), com `alternatives` por
    /// último quando existe (`{...versions[0], alternatives}`).
    pub fn json(&self) -> Value {
        let mut m = Map::new();
        m.insert("sourceId".into(), json!(self.source_id));
        m.insert("key".into(), json!(self.key));
        let titulo = json!(self.title);
        if self.ordem == Ordem::Kit {
            m.insert("title".into(), titulo.clone());
        }
        m.insert("number".into(), json!(self.number));
        m.insert("volume".into(), json!(self.volume));
        if self.ordem == Ordem::Padrao {
            m.insert("title".into(), titulo);
        }
        m.insert("language".into(), json!(self.language));
        m.insert("position".into(), crate::biblioteca::numero(self.position));
        m.insert("pageCount".into(), json!(self.page_count));
        if let Some(alt) = &self.alternatives {
            m.insert(
                "alternatives".into(),
                Value::Array(alt.iter().map(Capitulo::json).collect()),
            );
        }
        Value::Object(m)
    }

    /// O `metadata_json` de `work_source_versions` (sempre na ordem padrão, sem `alternatives`).
    pub fn json_do_banco(&self) -> Value {
        let mut c = self.clone();
        c.ordem = Ordem::Padrao;
        c.alternatives = None;
        c.json()
    }
}

/// Uma página a baixar: `name` vira o nome do arquivo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pagina {
    pub name: String,
    pub url: String,
}

/// Resultado de `search` de um conector: `{title, url}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Achado {
    pub title: String,
    pub url: String,
}

/// `AggregatorConnector`. Obras do catálogo e a ficha (`WorkIdentity`) ficam em `Value` para
/// manter a ordem das chaves de quem as criou.
pub trait Agregador: Send + Sync {
    fn id(&self) -> &str;
    fn nome(&self) -> &str;
    fn oficial(&self) -> bool {
        false
    }
    /// `work(url)`: é a página de uma obra deste site.
    fn obra(&self, url: &str) -> bool;
    /// `owns(sourceId)`: este capítulo é deste site.
    fn possui(&self, source_id: &str) -> bool;
    fn buscar(&self, consulta: &str, cancelar: &Cancelar) -> Resultado<Vec<Achado>>;
    /// `chapters(workUrl, signal, known)`; `conhecidos` vazio = sem atalho.
    fn capitulos(
        &self,
        url_obra: &str,
        cancelar: &Cancelar,
        conhecidos: &std::collections::HashSet<String>,
    ) -> Resultado<Vec<Capitulo>>;
    fn paginas(&self, source_id: &str, cancelar: &Cancelar) -> Resultado<Vec<Pagina>>;
    /// `about?(workUrl)`: `None` quando o conector não tem ficha.
    fn ficha(&self, _url_obra: &str, _cancelar: &Cancelar) -> Option<Resultado<Value>> {
        None
    }
    fn tem_ficha(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cap(ordem: Ordem) -> Capitulo {
        Capitulo {
            source_id: "https://x.com/c/1/".into(),
            key: "chapter:1".into(),
            title: "Ch. 1".into(),
            number: Some("1".into()),
            volume: None,
            alternatives: None,
            language: "en".into(),
            position: 10.0,
            page_count: 0,
            ordem,
        }
    }

    #[test]
    fn ordem_das_chaves() {
        assert_eq!(
            cap(Ordem::Kit).json().to_string(),
            r#"{"sourceId":"https://x.com/c/1/","key":"chapter:1","title":"Ch. 1","number":"1","volume":null,"language":"en","position":10,"pageCount":0}"#
        );
        let mut c = cap(Ordem::Kit);
        c.position = 10.1;
        c.alternatives = Some(vec![cap(Ordem::Padrao)]);
        assert_eq!(
            c.json_do_banco().to_string(),
            r#"{"sourceId":"https://x.com/c/1/","key":"chapter:1","number":"1","volume":null,"title":"Ch. 1","language":"en","position":10.1,"pageCount":0}"#
        );
        assert!(c.json().to_string().ends_with(r#""alternatives":[{"sourceId":"https://x.com/c/1/","key":"chapter:1","number":"1","volume":null,"title":"Ch. 1","language":"en","position":10,"pageCount":0}]}"#));
    }

    #[test]
    fn cancelar() {
        let c = Cancelar::novo();
        assert!(c.conferir().is_ok());
        c.clone().cancelar();
        assert_eq!(c.conferir().unwrap_err().codigo, Codigo::Pausado);
    }
}
