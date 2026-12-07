//! Kuaikan (`kuaikan.ts`): só o índice; as páginas nunca são baixadas. Parte B.

use serde_json::Value;

use super::naver::{digitos, inteiro_seguro};
use super::{Cancelar, Capitulo, Codigo, ErroFonte, Ordem, Pagina, Resultado, nuxt, rede};
use crate::biblioteca::{numero, verdade};

const HOST: &str = "www.kuaikanmanhua.com";

/// `kuaikanChapters(url)` -> `(chapters, total)`; `total` é o `comics_count` declarado.
pub fn capitulos(url: &str, cancelar: &Cancelar) -> Resultado<(Vec<Capitulo>, i64)> {
    let html = rede::texto(url, cancelar, &rede::Opcoes::default())?;
    capitulos_do_html(&html, url)
}

/// `parseKuaikanChapters(html, url)`.
fn capitulos_do_html(html: &str, valor: &str) -> Resultado<(Vec<Capitulo>, i64)> {
    let url = rede::url_conferida(valor)?;
    let id = url
        .path()
        .strip_prefix("/web/topic/")
        .filter(|id| digitos(id));
    let (Some(id), true) = (id, url.host_str() == Some(HOST)) else {
        return Err(ErroFonte::novo("Link de obra Kuaikan inválido."));
    };
    // shortcut: `nuxt::ler` devolve só `None`, então todo erro de leitura sai com a mensagem do
    // script ausente; trocar se `ler` passar a devolver o erro da ponte.
    let dados = nuxt::ler(html)
        .ok_or_else(|| ErroFonte::novo("A fonte não retornou seus dados públicos de catálogo."))?;
    let topico = nuxt::achar(&dados, &|item| {
        texto_js(item.get("id")) == id && item.get("comics").is_some_and(Value::is_array)
    })
    .ok_or_else(|| ErroFonte::novo("A Kuaikan não retornou o índice público desta obra."))?;
    do_topico(topico)
}

/// `String(valor)` para o que um id pode ser.
pub(crate) fn texto_js(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => numero(n.as_f64().unwrap_or(f64::NAN)).to_string(),
        Some(outro) => outro.to_string(),
        None => "undefined".into(),
    }
}

/// O `\s` do JavaScript.
fn espaco(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// `/第\s*(\d+)\s*[话話]/`: o número do episódio no título.
fn numero_do_titulo(titulo: &str) -> Option<String> {
    titulo.match_indices('第').find_map(|(i, _)| {
        let resto = titulo[i + '第'.len_utf8()..].trim_start_matches(espaco);
        let fim = resto
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(resto.len());
        let (digitos, depois) = resto.split_at(fim);
        let depois = depois.trim_start_matches(espaco);
        (!digitos.is_empty() && (depois.starts_with('话') || depois.starts_with('話')))
            .then(|| digitos.to_string())
    })
}

/// O resto de `parseKuaikanChapters`, a partir do tópico achado.
fn do_topico(topico: &Value) -> Resultado<(Vec<Capitulo>, i64)> {
    let episodios = topico
        .get("comics")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let capitulos = episodios
        .iter()
        .enumerate()
        .map(|(posicao, ep)| {
            let id = ep.get("id").and_then(inteiro_seguro);
            let titulo = ep.get("title").and_then(Value::as_str);
            let (Some(id), Some(titulo)) = (id, titulo) else {
                return Err(ErroFonte::novo("Episódio Kuaikan inválido."));
            };
            let numero = numero_do_titulo(titulo);
            Ok(Capitulo {
                source_id: format!("https://{HOST}/web/comic/{id}"),
                key: match &numero {
                    Some(n) => format!("chapter:{n}"),
                    None => format!("kuaikan:{id}"),
                },
                title: titulo.to_string(),
                number: numero,
                volume: None,
                alternatives: None,
                language: "zh".into(),
                position: posicao as f64,
                page_count: 0,
                ordem: Ordem::Padrao,
            })
        })
        .collect::<Resultado<Vec<_>>>()?;
    let declarado = topico.get("comics_count").filter(|v| verdade(v));
    let total = declarado
        .and_then(Value::as_f64)
        .map_or(capitulos.len() as i64, |n| n as i64);
    Ok((capitulos, total))
}

/// `kuaikanPages`: sempre `content_unavailable`.
pub fn paginas(id: &str, cancelar: &Cancelar) -> Resultado<Vec<Pagina>> {
    if cancelar.cancelado() {
        return Err(ErroFonte::pausado());
    }
    if rede::url_conferida(id)?.host_str() != Some(HOST) {
        return Err(ErroFonte::novo("Fonte Kuaikan inválida."));
    }
    // O SSR traz só duas imagens de prévia; a consulta integral pede uma verificação da fonte.
    Err(ErroFonte::com(
        "A Kuaikan disponibilizou somente a prévia. A coleta integral exige verificação da fonte; buscando outra versão do capítulo.",
        false,
        Codigo::ConteudoIndisponivel,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fontes::mangadex::tests::fixture;

    #[test]
    fn numero_no_titulo() {
        assert_eq!(numero_do_titulo("第12话 名字"), Some("12".into()));
        assert_eq!(numero_do_titulo("第 007 話"), Some("007".into()));
        assert_eq!(numero_do_titulo("番外 第x话 第3话"), Some("3".into()));
        assert_eq!(numero_do_titulo("第12章"), None);
        assert_eq!(numero_do_titulo("序章"), None);
    }

    #[test]
    fn indice_do_topico() {
        let topico: Value = serde_json::from_str(&fixture("kuaikan-topico.json")).unwrap();
        let (caps, total) = do_topico(&topico).unwrap();
        let esperado: Value = serde_json::from_str(&fixture("kuaikan-topico-ponte.json")).unwrap();
        let feitos: Vec<Value> = caps.iter().map(Capitulo::json).collect();
        assert_eq!(Value::Array(feitos), esperado["chapters"]);
        assert_eq!(total, esperado["total"].as_i64().unwrap());

        let mut ruim = topico.clone();
        ruim["comics"][0]["id"] = serde_json::json!("1");
        assert_eq!(
            do_topico(&ruim).unwrap_err().mensagem,
            "Episódio Kuaikan inválido."
        );
        let mut sem_contagem = topico.clone();
        sem_contagem["comics_count"] = serde_json::json!(0);
        assert_eq!(do_topico(&sem_contagem).unwrap().1, caps.len() as i64);
    }

    #[test]
    fn links_e_paginas() {
        for ruim in [
            "https://www.kuaikanmanhua.com/web/topic/abc",
            "https://www.kuaikanmanhua.com/web/topic/12/",
            "https://www.kuaikanmanhua.com/web/comic/12",
        ] {
            assert_eq!(
                capitulos_do_html("", ruim).unwrap_err().mensagem,
                "Link de obra Kuaikan inválido."
            );
        }
        let cancelar = Cancelar::novo();
        let erro = paginas("https://www.kuaikanmanhua.com/web/comic/1", &cancelar).unwrap_err();
        assert_eq!(erro.codigo, Codigo::ConteudoIndisponivel);
        assert!(!erro.retentavel);
        let fora = paginas("https://shonenjumpplus.com/episode/1", &cancelar).unwrap_err();
        assert_eq!(fora.mensagem, "Fonte Kuaikan inválida.");
        cancelar.cancelar();
        assert_eq!(
            paginas("https://www.kuaikanmanhua.com/web/comic/1", &cancelar)
                .unwrap_err()
                .codigo,
            Codigo::Pausado
        );
    }
}
