//! As obras como a rota `/api/local/works` devolve, e as contas que as telas fazem com elas.

use serde::Deserialize;

#[derive(Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Apelido {
    pub language: String,
    pub title: String,
}

#[derive(Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Link {
    pub kind: String,
    pub url: String,
}

#[derive(Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct OutraFonte {
    pub source: String,
    pub source_name: Option<String>,
    pub source_id: String,
}

#[derive(Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Localizado {
    pub description: String,
    pub genres: Vec<String>,
}

/// `CatalogWork`: a obra como a fonte descreve.
#[derive(Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Catalogo {
    pub source: String,
    pub source_name: Option<String>,
    pub source_id: String,
    pub title: String,
    pub original_title: String,
    pub aliases: Vec<Apelido>,
    pub description: String,
    pub description_language: String,
    pub original_language: String,
    pub publication_links: Vec<Link>,
    pub also_in: Vec<OutraFonte>,
    pub authors: Vec<String>,
    pub genres: Vec<String>,
    pub year: Option<i64>,
    pub cover_file: Option<String>,
    pub cover_source_url: Option<String>,
    pub descriptions: std::collections::BTreeMap<String, String>,
    pub localized: std::collections::BTreeMap<String, Localizado>,
}

#[derive(Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Espera {
    pub retry_at: f64,
    pub code: String,
    pub message: String,
    pub manual: bool,
}

#[derive(Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Proximo {
    pub id: u64,
    pub number: Option<String>,
    pub title: String,
}

/// `WorkSummary`.
#[derive(Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Obra {
    pub id: u64,
    pub title: String,
    pub source_id: String,
    pub metadata: Catalogo,
    pub favorite: bool,
    pub paused: bool,
    pub stage: String,
    pub message: String,
    pub sync_requested: bool,
    pub last_synced_at: Option<String>,
    pub cover_url: Option<String>,
    pub target_language: String,
    pub revision_pending: i64,
    pub downloaded_pages: i64,
    pub downloaded_chapters: i64,
    pub translation_wait: Option<Espera>,
    pub total_chapters: i64,
    pub cataloged_chapters: i64,
    pub error_chapters: i64,
    pub waiting_chapters: i64,
    pub active_chapters: i64,
    pub ready_chapters: i64,
    pub read_chapters: i64,
    pub total_pages: i64,
    pub prepared_pages: i64,
    pub last_opened_at: Option<String>,
    pub unread_ready: i64,
    pub next_chapter: Option<Proximo>,
}

/// `WorkChapter`: capítulo da obra na biblioteca.
#[derive(Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Capitulo {
    pub id: u64,
    pub source_id: String,
    pub key: String,
    pub title: String,
    pub number: Option<String>,
    pub volume: Option<String>,
    pub language: String,
    pub position: f64,
    pub page_count: i64,
    pub state: String,
    pub message: String,
    pub section_id: Option<u64>,
    pub ready_pages: i64,
    pub read: bool,
    pub created_at: String,
    pub phantom: bool,
    pub retry_at: Option<f64>,
}

/// Na fila de processamento: só o que está sendo preparado agora.
pub fn na_fila(o: &Obra) -> bool {
    o.sync_requested || o.active_chapters > 0 || o.revision_pending > 0 || o.stage == "blocked"
}

pub fn preparando(o: &Obra) -> bool {
    o.sync_requested || o.active_chapters > 0
}

/// Capítulos com erro definitivo ou esperando a fonte voltar.
pub fn pendentes(o: &Obra) -> i64 {
    o.error_chapters + o.waiting_chapters
}

/// Nome da etapa de preparação (em português; quem mostra passa por `t`).
pub fn etapa(estado: &str) -> Option<&'static str> {
    Some(match estado {
        "discovering" => "Buscando capítulos",
        "queued" => "Na fila",
        "downloading" => "Baixando páginas",
        "ocr" => "Reconhecendo diálogos",
        "translating" => "Traduzindo e revisando",
        "ready" => "Pronto para ler",
        "partial" => "Leitura com pendências",
        "rendering" => "Desenhando páginas traduzidas",
        "downloaded" => "Originais baixados · aguardando tradução",
        "blocked" => "Tradução aguardando liberação",
        "paused" => "Pausado",
        "error" => "Precisa de atenção",
        _ => return None,
    })
}

/// Título sem acento, em minúsculas e só com letras e números separados por espaço.
pub fn normalizar(texto: &str) -> String {
    let s = js_sys::JsString::from(texto).normalize("NFKD");
    let marcas = js_sys::RegExp::new("\\p{M}", "gu");
    let outros = js_sys::RegExp::new("[^\\p{L}\\p{N}]+", "gu");
    let s = s.replace_by_pattern(&marcas, "").to_lower_case();
    String::from(s.replace_by_pattern(&outros, " "))
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obra_aceita_campos_faltando() {
        let o: Obra = serde_json::from_str(
            r#"{"id":3,"title":"X","syncRequested":true,"translationWait":null,"metadata":{"aliases":[{"title":"Y"}],"year":null}}"#,
        )
        .unwrap();
        assert!(na_fila(&o) && preparando(&o));
        assert_eq!(o.metadata.aliases[0].title, "Y");
        assert_eq!(etapa("ocr"), Some("Reconhecendo diálogos"));
    }
}
