//! O que o leitor aponta numa página: "Reportar erro" (`quality-reports.ts`, `issue-link.ts`) e
//! o editor de balões (`balloon-edit.ts`, em `balao.rs`).

pub mod balao;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};

use crate::banco::{agora_ms, iso};
use crate::leitura::promo::propaganda;
use crate::traducao::json_js::{branco, stringify, trim, verdadeiro};

const CHAVE: &str = "koma:quality-reports:v1";

/// `REPORT_KINDS`, com o nome que vai na issue (`KINDS` de `issue-link.ts`).
pub const TIPOS: [(&str, &str); 5] = [
    ("english", "Texto em inglês sobrando"),
    ("outside", "Frase fora do balão"),
    ("too-big", "Letra grande demais"),
    ("name", "Nome ou termo errado"),
    ("other", "Outro"),
];

/// `text.slice(0, n)` em unidades UTF-16.
// shortcut: um emoji cortado ao meio some inteiro (o JS guardaria meia letra); só no limite exato.
pub fn fatiar(texto: &str, n: usize) -> &str {
    let mut usado = 0;
    for (i, c) in texto.char_indices() {
        usado += c.len_utf16();
        if usado > n {
            return &texto[..i];
        }
    }
    texto
}

/// `text.replace(/\s+/g, ' ')`.
pub fn espacos(texto: &str) -> String {
    let mut s = String::with_capacity(texto.len());
    let mut antes = false;
    for c in texto.chars() {
        if branco(c) {
            if !antes {
                s.push(' ');
            }
            antes = true;
        } else {
            s.push(c);
            antes = false;
        }
    }
    s
}

/// `Number.isInteger(valor)`.
pub fn inteiro(valor: Option<&Value>) -> Option<f64> {
    valor
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite() && n.fract() == 0.0)
}

/// `qualityReports(database)`.
pub fn relatorios(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    Ok(crate::kv::ler_direto(c, CHAVE)?
        .and_then(|v| serde_json::from_str::<Value>(&v).ok())
        .and_then(|v| match v {
            Value::Array(l) => Some(l),
            _ => None,
        })
        .unwrap_or_default())
}

/// `addQualityReport(database, chapterId, pageId, kind, note, balloon)`: o relatório gravado, ou
/// `None` quando a página não é do capítulo.
pub fn relatar(
    c: &Connection,
    capitulo: i64,
    pagina: f64,
    tipo: &str,
    nota: &str,
    balao: Option<f64>,
) -> rusqlite::Result<Option<Value>> {
    let achada: Option<(i64, i64)> = c
        .query_row(
            "SELECT p.image_id, c.work_id FROM work_pages p JOIN work_chapters c ON c.id=p.chapter_id WHERE p.id=? AND p.chapter_id=? AND p.image_id IS NOT NULL",
            params![pagina as i64, capitulo],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((imagem, obra)) = achada else {
        return Ok(None);
    };
    let relatorio = json!({
        "image": imagem,
        "page": crate::biblioteca::numero(pagina),
        "chapter": capitulo,
        "work": obra,
        "kind": tipo,
        "note": fatiar(trim(nota), 500),
        "balloon": balao.map_or(Value::Null, crate::biblioteca::numero),
        "at": iso(agora_ms()),
    });
    // O mesmo tipo de erro na mesma página conta uma vez (a nota mais recente fica).
    let mut lista: Vec<Value> = relatorios(c)?
        .into_iter()
        .filter(|item| {
            !(item.get("image").and_then(Value::as_f64) == Some(imagem as f64)
                && item.get("kind").and_then(Value::as_str) == Some(tipo)
                && !verdadeiro(item.get("fixed")))
        })
        .collect();
    lista.push(relatorio.clone());
    let sobra = lista.len().saturating_sub(500);
    crate::kv::gravar(
        c,
        CHAVE,
        &stringify(&Value::Array(lista.split_off(sobra))),
        Some(0),
    )?;
    Ok(Some(relatorio))
}

/// Letra de palavra do `\b` do JS (sem a flag `u`).
fn palavra(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Os dois `replace` de `scrubText`: endereços viram `[link]` e domínios `[site]`.
pub fn limpar_texto(texto: &str) -> String {
    // `/https?:\/\/\S+/gi`
    let mut s = String::new();
    let mut resto = texto;
    while !resto.is_empty() {
        let minus = resto
            .chars()
            .take(8)
            .collect::<String>()
            .to_ascii_lowercase();
        if minus.starts_with("http://") || minus.starts_with("https://") {
            let corpo = if minus.starts_with("https") { 8 } else { 7 };
            let fim = resto[corpo..]
                .find(branco)
                .map_or(resto.len(), |i| i + corpo);
            if fim > corpo {
                s.push_str("[link]");
                resto = &resto[fim..];
                continue;
            }
        }
        let c = resto.chars().next().unwrap_or_default();
        s.push(c);
        resto = &resto[c.len_utf8()..];
    }
    // `/\b[a-z0-9-]{2,}(\.[a-z0-9-]{2,})*\.(com|org|…|br)\b/gi`
    const FINAIS: [&str; 18] = [
        "com", "org", "net", "io", "to", "me", "cc", "xyz", "top", "site", "club", "online",
        "info", "live", "moe", "ink", "fun", "br",
    ];
    let c: Vec<char> = s.chars().collect();
    let rotulo = |i: usize| {
        c.get(i)
            .is_some_and(|x| x.is_ascii_alphanumeric() || *x == '-')
    };
    // Fim do rótulo que começa em `i` (só letras, dígitos e hífen).
    let fim_rotulo = |mut i: usize| {
        while rotulo(i) {
            i += 1;
        }
        i
    };
    // O domínio final em `i` (logo depois do ponto) e onde acaba, com o `\b` depois dele.
    let final_em = |i: usize| {
        FINAIS.iter().find_map(|f| {
            let n = f.len();
            let igual = (0..n).all(|k| {
                c.get(i + k)
                    .is_some_and(|x| x.to_ascii_lowercase() == f.as_bytes()[k] as char)
            });
            (igual && !palavra(c.get(i + n).copied())).then_some(i + n)
        })
    };
    let mut saida = String::new();
    let mut i = 0;
    while i < c.len() {
        let limite = palavra(i.checked_sub(1).map(|j| c[j])) != palavra(Some(c[i]));
        let primeiro = fim_rotulo(i);
        let mut achado = None;
        if limite && primeiro >= i + 2 {
            // Os rótulos seguintes (cada um com 2 ou mais), do mais longo ao mais curto.
            let mut pontos = vec![primeiro];
            let mut p = primeiro;
            while c.get(p) == Some(&'.') && fim_rotulo(p + 1) >= p + 3 {
                p = fim_rotulo(p + 1);
                pontos.push(p);
            }
            achado = pontos
                .iter()
                .rev()
                .find_map(|&p| (c.get(p) == Some(&'.')).then(|| final_em(p + 1)).flatten());
        }
        match achado {
            Some(fim) => {
                saida.push_str("[site]");
                i = fim;
            }
            None => {
                saida.push(c[i]);
                i += 1;
            }
        }
    }
    saida
}

/// `process.platform` e `process.arch` como o Node escreve.
fn sistema() -> String {
    let so = match std::env::consts::OS {
        "linux" => "Linux",
        "windows" => "Windows",
        "macos" => "macOS",
        outro => outro,
    };
    let arq = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        outro => outro,
    };
    format!("{so} {arq}")
}

/// `issueLink(database, imageId, kind, note, chapter)`: o endereço de uma issue já preenchida no
/// GitHub do KOMA. Só monta o link; quem envia é a pessoa, no navegador.
pub fn link_da_issue(
    c: &Connection,
    imagem: i64,
    tipo: &str,
    nota: &str,
    idioma: &str,
    alvo: &str,
) -> rusqlite::Result<String> {
    const REPOSITORIO: &str = "https://github.com/mnstechbr/KOMA/issues/new";
    const LIMITE: usize = 6000;
    let nome = TIPOS
        .iter()
        .find(|(t, _)| *t == tipo)
        .map_or("", |(_, n)| n);
    let mut q = c.prepare(
        "SELECT ocr_text, translated_text FROM section_image_ocr_items WHERE section_image_id=? ORDER BY id",
    )?;
    let linhas: Vec<(String, String)> = q
        .query_map([imagem], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|(o, _)| !trim(o).is_empty() && !propaganda(o))
        .collect();
    let curto = |t: &str| fatiar(&limpar_texto(trim(&espacos(t))), 300).to_string();
    let mut quantos = linhas.len();
    loop {
        let mostradas = &linhas[..quantos];
        let numerar = |f: &dyn Fn(&(String, String)) -> String| {
            mostradas
                .iter()
                .enumerate()
                .map(|(i, l)| format!("{}. {}", i + 1, f(l)))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let consulta = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("template", "erro-de-traducao.yml")
            .append_pair("title", &format!("[Tradução] {nome}"))
            .append_pair("versao", env!("CARGO_PKG_VERSION"))
            .append_pair("sistema", &sistema())
            .append_pair("tipo", nome)
            .append_pair("idiomas", &format!("{idioma} → {alvo}"))
            .append_pair("ocr", &numerar(&|l| curto(&l.0)))
            .append_pair("traducao", &numerar(&|l| curto(&l.1)))
            .append_pair("descricao", fatiar(&limpar_texto(nota), 1000))
            .finish();
        let url = format!("{REPOSITORIO}?{consulta}");
        // Corta as falas do fim até caber no limite de tamanho do link.
        if url.len() <= LIMITE || quantos <= 1 {
            return Ok(url);
        }
        quantos -= 1;
    }
}

/// Um objeto vazio para corpos que não são objeto (`request.json().catch(() => ({}))`).
pub fn corpo(valor: Option<Value>) -> Map<String, Value> {
    match valor {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste::banco;

    fn semear(c: &Connection) {
        c.execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO works (id,user_id,source,source_id,title,metadata_json,created_at,updated_at) VALUES (1,1,'s','1','Obra','{}','t','t');
             INSERT INTO work_chapters (id,work_id,chapter_key,source_id,title,language,position,page_count,created_at,updated_at) VALUES (2,1,'a','a','A','en',1,2,'t','t');
             INSERT INTO work_pages (id,chapter_id,page_index,source_file,image_id,state,ocr_json) VALUES
               (10,2,0,'1',7,'ready','[]'), (11,2,1,'2',NULL,'ready','[]');
             INSERT INTO section_image_ocr_items (section_image_id,det_id,x1,y1,x2,y2,ocr_text,translated_text,created_at) VALUES
               (7,0,0,0,1,1,'Hello  there','Olá','t'), (7,1,0,0,1,1,'  ','x','t'), (7,2,0,0,1,1,'see https://x.io/a now','ver','t');",
        )
        .unwrap();
    }

    #[test]
    fn relatorio_conta_uma_vez_por_pagina_e_tipo() {
        let c = banco();
        semear(&c);
        assert!(relatar(&c, 2, 11.0, "name", "", None).unwrap().is_none());
        assert!(relatar(&c, 3, 10.0, "name", "", None).unwrap().is_none());
        let r = relatar(&c, 2, 10.0, "name", "  nota  ", Some(3.0))
            .unwrap()
            .unwrap();
        assert_eq!(r["note"], "nota");
        assert_eq!(r["balloon"], 3);
        assert_eq!(r["image"], 7);
        relatar(&c, 2, 10.0, "name", "outra", None).unwrap();
        relatar(&c, 2, 10.0, "english", "", None).unwrap();
        let lista = relatorios(&c).unwrap();
        assert_eq!(lista.len(), 2);
        assert_eq!(lista[0]["note"], "outra");
        // Corrigido: o mesmo tipo volta como novo.
        let mut corrigida = lista.clone();
        corrigida[0]["fixed"] = json!(true);
        crate::kv::gravar(&c, CHAVE, &stringify(&Value::Array(corrigida)), Some(0)).unwrap();
        relatar(&c, 2, 10.0, "name", "", None).unwrap();
        assert_eq!(relatorios(&c).unwrap().len(), 3);
        let vence: Option<i64> = c
            .query_row(
                "SELECT expires_at FROM kv_store WHERE key=?",
                [CHAVE],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(vence, None);
    }

    #[test]
    fn limpa_enderecos_e_dominios() {
        assert_eq!(limpar_texto("veja https://a.b/c?d e"), "veja [link] e");
        assert_eq!(limpar_texto("HTTP://X"), "[link]");
        assert_eq!(limpar_texto("http:// x"), "http:// x");
        assert_eq!(
            limpar_texto("leia em Site.COM.br hoje"),
            "leia em [site] hoje"
        );
        assert_eq!(limpar_texto("foo.com-bar"), "[site]-bar");
        assert_eq!(
            limpar_texto("foo.comx a.com ab.top_"),
            "foo.comx a.com ab.top_"
        );
        assert_eq!(limpar_texto("my-scans.xyz."), "[site].");
        assert_eq!(fatiar("aé😀b", 3), "aé");
        assert_eq!(espacos(" a \n\t b "), " a b ");
    }

    #[test]
    fn link_da_issue_sem_propaganda_e_cortado() {
        let c = banco();
        semear(&c);
        let url = link_da_issue(&c, 7, "too-big", "ver em xx.com", "en", "pt-br").unwrap();
        assert!(url.starts_with("https://github.com/mnstechbr/KOMA/issues/new?template=erro-de-traducao.yml&title=%5BTradu%C3%A7%C3%A3o%5D+Letra+grande+demais&versao="));
        assert!(url.contains("&ocr=1.+Hello+there%0A2.+see+%5Blink%5D+now&traducao=1.+Ol%C3%A1%0A2.+ver&descricao=ver+em+%5Bsite%5D"));
        assert!(url.contains("&idiomas=en+%E2%86%92+pt-br&"));
        let longa = "palavra ".repeat(40);
        for i in 0..40 {
            c.execute(
                "INSERT INTO section_image_ocr_items (section_image_id,det_id,x1,y1,x2,y2,ocr_text,translated_text,created_at) VALUES (7,?,0,0,1,1,?,?,'t')",
                params![10 + i, longa, longa],
            )
            .unwrap();
        }
        let url = link_da_issue(&c, 7, "other", "", "en", "pt-br").unwrap();
        assert!(url.len() <= 6000, "{}", url.len());
        assert!(url.contains("%0A3.+"));
    }
}
