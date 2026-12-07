//! "Reportar erro" e o editor de balões do leitor, mais `bootstrap` e `health` do aplicativo.

use std::sync::Arc;

use hyper::{Method, StatusCode};
use koma::biblioteca as b;
use koma::revisao::{self as r, balao};
use serde_json::{Value, json};

use super::{Motor, Pedido, Resposta, acesso_pessoal, mensagem, ok, sem_cache};

/// A resposta do Rust, ou `None` quando a rota não é desta parte.
pub fn atender(m: &Arc<Motor>, p: &Pedido) -> Option<Resposta> {
    let partes = p.partes();
    if partes.iter().any(|s| s.is_empty() || s.contains('%')) {
        return None;
    }
    match (partes.as_slice(), &p.metodo) {
        (["api", "local", "works", id, "chapters", cap, "report"], &Method::POST) => {
            Some(relatar(m, p, id, cap))
        }
        (["api", "local", "works", id, "chapters", cap, "balloons"], &Method::PATCH) => {
            Some(editar(m, p, id, cap))
        }
        (["api", "local", "bootstrap"], &Method::POST) => Some(inicio(m, p)),
        (["api", "local", "health"], &Method::GET) => Some(saude(m)),
        _ => None,
    }
}

/// O detalhe da obra e o capítulo, ou o 404 das duas rotas.
fn capitulo(m: &Motor, usuario: i64, id: &str, cap: &str) -> Result<(Value, Value), Resposta> {
    let falta = || mensagem(StatusCode::NOT_FOUND, "Capítulo não encontrado.");
    let detalhe = b::detalhe(&m.banco(), b::id_numerico(id), usuario)
        .map_err(|_| super::erro_interno())?
        .ok_or_else(falta)?;
    let alvo = b::id_numerico(cap);
    let capitulo = detalhe["chapters"]
        .as_array()
        .and_then(|l| l.iter().find(|x| x["id"].as_i64() == Some(alvo)))
        .cloned()
        .ok_or_else(falta)?;
    Ok((detalhe, capitulo))
}

/// `POST /api/local/works/[id]/chapters/[chapterId]/report`.
fn relatar(m: &Motor, p: &Pedido, id: &str, cap: &str) -> Resposta {
    let u = match acesso_pessoal(m, p) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let (detalhe, capitulo) = match capitulo(m, u.id, id, cap) {
        Ok(x) => x,
        Err(e) => return e,
    };
    let corpo = r::corpo(p.json());
    let tipo = corpo.get("kind").and_then(Value::as_str);
    let nota = corpo.get("note");
    let pagina = r::inteiro(corpo.get("pageId"));
    let (Some(pagina), Some(tipo)) = (
        pagina,
        tipo.filter(|t| r::TIPOS.iter().any(|(k, _)| k == t)),
    ) else {
        return mensagem(
            StatusCode::BAD_REQUEST,
            "Informe a página e o tipo de erro.",
        );
    };
    let nota = match nota {
        None => "",
        Some(Value::String(s)) if koma::traducao::json_js::tamanho(s) <= 500 => s,
        Some(_) => {
            return mensagem(
                StatusCode::BAD_REQUEST,
                "Informe a página e o tipo de erro.",
            );
        }
    };
    let c = m.banco();
    let id_cap = capitulo["id"].as_i64().unwrap_or(0);
    let relatorio = match r::relatar(
        &c,
        id_cap,
        pagina,
        tipo,
        nota,
        r::inteiro(corpo.get("balloonId")),
    ) {
        Ok(Some(x)) => x,
        Ok(None) => return mensagem(StatusCode::NOT_FOUND, "Página não encontrada."),
        Err(_) => return super::erro_interno(),
    };
    // "Enviar para o GitHub": só o link da issue preenchida; quem envia é a pessoa, no navegador.
    if corpo.get("github") != Some(&Value::Bool(true)) {
        return ok(&json!({ "ok": true }));
    }
    let texto = |v: &Value| koma::traducao::json_js::texto((!v.is_null()).then_some(v));
    match r::link_da_issue(
        &c,
        relatorio["image"].as_i64().unwrap_or(0),
        tipo,
        relatorio["note"].as_str().unwrap_or(""),
        &texto(&capitulo["language"]),
        &texto(&detalhe["work"]["targetLanguage"]),
    ) {
        Ok(url) => ok(&json!({ "ok": true, "issueUrl": url })),
        Err(_) => super::erro_interno(),
    }
}

/// `PATCH /api/local/works/[id]/chapters/[chapterId]/balloons`.
fn editar(m: &Motor, p: &Pedido, id: &str, cap: &str) -> Resposta {
    let u = match acesso_pessoal(m, p) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let (_, capitulo) = match capitulo(m, u.id, id, cap) {
        Ok(x) => x,
        Err(e) => return e,
    };
    let corpo = r::corpo(p.json());
    let (Some(pagina), Some(det), Some(Value::String(texto))) = (
        r::inteiro(corpo.get("pageId")),
        r::inteiro(corpo.get("balloonId")),
        corpo.get("text"),
    ) else {
        return mensagem(
            StatusCode::BAD_REQUEST,
            "Informe o balão e o novo texto (até 600 caracteres).",
        );
    };
    if koma::traducao::json_js::tamanho(texto) > 600 {
        return mensagem(
            StatusCode::BAD_REQUEST,
            "Informe o balão e o novo texto (até 600 caracteres).",
        );
    }
    let falhou = || {
        mensagem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Não foi possível desenhar a página de novo.",
        )
    };
    // Conexão própria: o desenho leva segundos e não deve segurar o banco das outras rotas.
    let Ok(c) = koma::banco::abrir(&m.dados) else {
        return falhou();
    };
    let id_cap = capitulo["id"].as_i64().unwrap_or(0);
    let edicao = match balao::editar_balao(&c, id_cap, pagina, det, texto) {
        Ok(Some(e)) => e,
        Ok(None) => return mensagem(StatusCode::NOT_FOUND, "Balão não encontrado."),
        Err(_) => return falhou(),
    };
    for imagem in &edicao.imagens {
        if koma::desenho::pagina::render_work_page(&c, *imagem).is_err() {
            return falhou();
        }
    }
    let secao = match &capitulo["sectionId"] {
        Value::Null => "null".to_string(),
        v => koma::traducao::json_js::texto(Some(v)),
    };
    let mut paginas = Vec::new();
    for imagem in &edicao.imagens {
        let linha: rusqlite::Result<(i64, Option<String>)> = c.query_row(
            "SELECT p.id, i.translated_path FROM work_pages p JOIN section_images i ON i.id=p.image_id WHERE p.image_id=?",
            [imagem],
            |r| Ok((r.get(0)?, r.get(1)?)),
        );
        let Ok((pagina, caminho)) = linha else {
            return falhou();
        };
        let url = caminho.filter(|c| !c.is_empty()).map(|c| {
            let nome = c.rsplit('/').next().unwrap_or("");
            format!(
                "/api/sections/{secao}/images/{imagem}/translated/view?v={}",
                b::codificar(nome)
            )
        });
        paginas.push(json!({ "id": pagina, "translatedUrl": url }));
    }
    let termo = edicao.termo.map_or(
        Value::Null,
        |(antes, depois)| json!({ "before": antes, "after": depois }),
    );
    ok(&json!({ "pages": paginas, "term": termo }))
}

/// `isDesktopBootstrapAuthorized`: só o aplicativo, com o segredo que ele passou ao servidor.
fn autorizado(p: &Pedido) -> bool {
    let esperado = std::env::var("KOMA_BOOTSTRAP_TOKEN").unwrap_or_default();
    let recebido = p
        .cab
        .get("x-koma-bootstrap-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if std::env::var("KOMA_DESKTOP").as_deref() != Ok("1")
        || esperado.is_empty()
        || recebido.is_empty()
    {
        return false;
    }
    // Comparação de tempo constante.
    esperado.len() == recebido.len()
        && esperado
            .bytes()
            .zip(recebido.bytes())
            .fold(0u8, |d, (a, b)| d | (a ^ b))
            == 0
}

/// `POST /api/local/bootstrap`.
fn inicio(m: &Motor, p: &Pedido) -> Resposta {
    if !autorizado(p) {
        return mensagem(
            StatusCode::FORBIDDEN,
            "Inicialização exclusiva do aplicativo KOMA.",
        );
    }
    let mut c = m.banco();
    match koma::sessao::criar(&mut c) {
        Ok((token, usuario)) => sem_cache(ok(&json!({
            "sessionToken": token,
            "userId": usuario,
            "language": koma::configuracoes::idioma_da_interface(&c),
        }))),
        Err(_) => super::erro_interno(),
    }
}

/// `GET /api/local/health`.
fn saude(m: &Motor) -> Resposta {
    if m.banco().query_row("SELECT 1", [], |_| Ok(())).is_err() {
        return super::erro_interno();
    }
    let instancia = std::env::var("KOMA_INSTANCE_ID").unwrap_or_default();
    sem_cache(super::json(
        StatusCode::OK,
        &json!({ "application": "KOMA", "instance": instancia, "status": "ok" }),
    ))
}
