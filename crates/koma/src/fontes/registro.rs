//! A lista de conectores (`aggregators`: WEBTOON primeiro, depois as fontes do usuário e os
//! conectores locais) e as posições de cada versão. Parte A.

use std::sync::{Arc, LazyLock, RwLock};

use super::webtoon::Webtoon;
use super::{Agregador, Cancelar, Capitulo, Codigo, ErroFonte, Pagina, Resultado};

static LISTA: LazyLock<RwLock<Vec<Arc<dyn Agregador>>>> =
    LazyLock::new(|| RwLock::new(vec![Arc::new(Webtoon)]));

/// Os testes que trocam a lista global passam por aqui, um de cada vez.
#[cfg(test)]
pub(crate) static TRAVA_DE_TESTE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// `aggregators` agora.
pub fn todos() -> Vec<Arc<dyn Agregador>> {
    LISTA.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// `setUserConnectors(list)`: WEBTOON continua o primeiro.
pub fn definir_do_usuario(lista: Vec<Arc<dyn Agregador>>) {
    let mut atual = LISTA.write().unwrap_or_else(|e| e.into_inner());
    atual.truncate(1);
    atual.extend(lista.into_iter().filter(|c| c.id() != "webtoons"));
}

/// `aggregatorFor(sourceId)`.
pub fn agregador_de(source_id: &str) -> Option<Arc<dyn Agregador>> {
    todos().into_iter().find(|c| c.possui(source_id))
}

/// `sourceRank(sourceId)`: oficial 0, fora da lista 1, depois a posição + 1.
pub fn rank_da_fonte(source_id: &str) -> i64 {
    match todos().iter().position(|c| c.possui(source_id)) {
        None => 1,
        Some(0) => 0,
        Some(i) => i as i64 + 1,
    }
}

/// `sameLanguage` de `@/lib/languages`.
fn mesma_lingua(lingua: &str, alvo: &str) -> bool {
    let (l, a) = (lingua.to_lowercase(), alvo.to_lowercase());
    l == a || (!a.contains('-') && l.starts_with(&format!("{a}-")))
}

/// `versionRank(chapter, target)`: original, idioma de destino, oficial traduzida, MangaDex,
/// demais sites; o que só serve de índice fica por último.
pub fn rank_da_versao(capitulo: &Capitulo, alvo: &str) -> i64 {
    let id = capitulo.source_id.as_str();
    let lingua = capitulo.language.to_lowercase();
    // `OCR_UNSUPPORTED` está vazio na ponte, então o degrau 1000 + rank nunca acontece.
    if id.starts_with("https://shonenjumpplus.com/") {
        2000
    } else if id.starts_with("https://comic.naver.com/") {
        0
    } else if mesma_lingua(&lingua, alvo) {
        10 + rank_da_fonte(id)
    } else if todos()[0].possui(id) {
        20
    } else {
        (if lingua == "en" { 30 } else { 60 }) + rank_da_fonte(id)
    }
}

/// `chapterPages(id, signal)`: o conector certo para as páginas de uma versão.
pub fn paginas(source_id: &str, cancelar: &Cancelar) -> Resultado<Vec<Pagina>> {
    if let Some(conector) = agregador_de(source_id) {
        return conector.paginas(source_id, cancelar);
    }
    if source_id.starts_with("https://comic.naver.com/") {
        super::naver::paginas(source_id, cancelar)
    } else if source_id.starts_with("https://www.kuaikanmanhua.com/") {
        super::kuaikan::paginas(source_id, cancelar)
    } else if source_id.starts_with("https://shonenjumpplus.com/") {
        super::jump::paginas(source_id, cancelar)
    } else if source_id.starts_with("https://") {
        Err(ErroFonte::com(
            "A fonte deste capítulo não está mais nas suas fontes. Adicione o site de novo ou use outra versão.",
            false,
            Codigo::ConteudoIndisponivel,
        ))
    } else {
        super::mangadex::paginas(source_id, cancelar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fontes::madara::tests::site;
    use crate::fontes::madara::{Madara, Site};

    fn cap(id: &str, lingua: &str) -> Capitulo {
        let mut c = crate::fontes::kit::capitulo(id, Some("1".into()), "", lingua);
        c.language = lingua.into();
        c
    }

    fn madara(s: Site) -> Arc<dyn Agregador> {
        Arc::new(Madara {
            site: s,
            host_de_imagem: None,
        })
    }

    #[test]
    fn lista_ranks_e_paginas() {
        let _trava = TRAVA_DE_TESTE.lock().unwrap_or_else(|e| e.into_inner());
        let a = madara(site("reg-a", "https://reg-a.exemplo"));
        let b = madara(site("reg-b", "https://reg-b.exemplo"));
        let falso_webtoon = madara(Site {
            id: "webtoons".into(),
            ..site("x", "https://x.exemplo")
        });
        definir_do_usuario(vec![a, falso_webtoon, b]);
        let ids: Vec<String> = todos().iter().map(|c| c.id().to_string()).collect();
        assert_eq!(ids, ["webtoons", "reg-a", "reg-b"]);
        assert!(todos()[0].oficial());

        let wt = "https://www.webtoons.com/en/a/b/c/viewer?title_no=1&episode_no=2";
        let ca = "https://reg-a.exemplo/manga/obra/cap-1/";
        let cb = "https://reg-b.exemplo/manga/obra/cap-1/";
        assert_eq!(rank_da_fonte(wt), 0);
        assert_eq!(rank_da_fonte("uuid"), 1);
        assert_eq!(rank_da_fonte(ca), 2);
        assert_eq!(rank_da_fonte(cb), 3);
        assert_eq!(
            agregador_de(cb).map(|c| c.id().to_string()).as_deref(),
            Some("reg-b")
        );
        assert!(agregador_de("https://outro.exemplo/manga/a/b/").is_none());

        assert_eq!(
            rank_da_versao(&cap("https://shonenjumpplus.com/episode/1", "ja"), "pt-br"),
            2000
        );
        assert_eq!(
            rank_da_versao(
                &cap("https://comic.naver.com/webtoon/detail?x", "ko"),
                "pt-br"
            ),
            0
        );
        assert_eq!(rank_da_versao(&cap(ca, "PT-BR"), "pt-br"), 12);
        assert_eq!(rank_da_versao(&cap("uuid", "pt-br"), "pt"), 11);
        assert_eq!(rank_da_versao(&cap("uuid", "pt"), "pt-br"), 61);
        assert_eq!(rank_da_versao(&cap(wt, "en"), "pt-br"), 20);
        assert_eq!(rank_da_versao(&cap(cb, "en"), "pt-br"), 33);
        assert_eq!(rank_da_versao(&cap("uuid", "es-la"), "pt-br"), 61);

        let e = paginas("https://sumiu.exemplo/manga/a/b/", &Cancelar::novo()).unwrap_err();
        assert_eq!(
            (e.codigo, e.retentavel),
            (Codigo::ConteudoIndisponivel, false)
        );
        definir_do_usuario(vec![]);
        assert_eq!(todos().len(), 1);
    }
}
