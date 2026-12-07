//! Capítulos importados (`/api/sections/*`), a preferência de processar sozinho, o trabalho de
//! OCR guardado e a leitura de uma imagem solta (`/api/translate/extract`).
//!
//! A leitura da área marcada (`/api/ocr-image/queue`) roda na hora, como na ponte; a marca de
//! leitura fica em `biblioteca.rs`.

use std::sync::Arc;
use std::time::Instant;

use hyper::{Method, StatusCode};
use koma::biblioteca::{numero, numero_js};
use koma::secoes::{self as s, Linguas, envio, sobreposicao};
use koma::traducao::json_js;
use serde_json::{Value, json};

use super::{Motor, Pedido, Resposta, erro_interno, mensagem, ok, sem_sessao, usuario};

macro_rules! guarda {
    ($g:expr) => {
        match $g {
            Ok(u) => u,
            Err(r) => return Some(r),
        }
    };
}

/// O maior id que o `Number` do JS guarda sem perder dígito.
const MAIOR_ID: f64 = 9e15;

/// A resposta do Rust, ou `None` quando a rota não é desta parte (ou falhou: vira 500).
pub fn atender(m: &Arc<Motor>, p: &Pedido) -> Option<Resposta> {
    let partes = p.partes();
    if partes.iter().any(|s| s.is_empty() || s.contains('%')) {
        return None;
    }
    let metodo = &p.metodo;
    let get = *metodo == Method::GET;
    match partes.as_slice() {
        ["api", "user", "preferences", "auto-processing"] => match *metodo {
            Method::GET => automatico(m, p),
            Method::PUT => gravar_automatico(m, p),
            _ => None,
        },
        ["api", "ocr-image", "job"] if get => trabalho(m, p),
        ["api", "ocr-image", "queue"] if *metodo == Method::POST => ocr_da_area(m, p),
        ["api", "translate", "extract"] if *metodo == Method::POST => extrair(p),
        ["api", "sections"] => match *metodo {
            Method::GET => lista(m, p),
            Method::POST => criar(m, p),
            _ => None,
        },
        ["api", "sections", "categories"] => {
            let u = guarda!(usuario(m, p));
            let _ = u;
            match *metodo {
                Method::GET => Some(ok(&json!({
                    "categories": [], "category_items": [], "section_categories_by_id": {},
                    "updated_at": koma::banco::iso(koma::banco::agora_ms()),
                }))),
                Method::PUT => Some(ok(&json!({
                    "message": SEM_CATEGORIAS, "categories": [], "category_items": [],
                }))),
                Method::DELETE => Some(ok(
                    &json!({ "message": SEM_CATEGORIAS, "deleted_sections_count": 0 }),
                )),
                _ => None,
            }
        }
        ["api", "sections", "categories", _] => match *metodo {
            Method::PATCH | Method::DELETE => {
                guarda!(usuario(m, p));
                Some(ok(&json!({ "message": SEM_CATEGORIAS })))
            }
            _ => None,
        },
        ["api", "sections", "categories", _, "preferences"] => match *metodo {
            Method::GET | Method::PUT => {
                guarda!(usuario(m, p));
                Some(ok(&json!({ "preferences": null })))
            }
            _ => None,
        },
        ["api", "sections", id] => match *metodo {
            Method::GET => detalhe(m, p, id),
            Method::DELETE => remover(m, p, id),
            _ => None,
        },
        ["api", "sections", id, rota] if *id != "categories" => match (*rota, metodo) {
            ("name", &Method::PATCH) => renomear(m, p, id),
            ("stats", &Method::GET) => estatisticas(m, p, id),
            ("queue", &Method::POST) => enfileirar(m, p, id),
            ("queue", &Method::DELETE) => cancelar(m, p, id),
            ("reprocess", &Method::POST) => reprocessar(m, p, id),
            ("category", &Method::GET) => {
                guarda!(usuario(m, p));
                Some(ok(
                    &json!({ "category": null, "categories": [], "category_items": [] }),
                ))
            }
            ("category", &Method::PUT | &Method::DELETE) => {
                guarda!(usuario(m, p));
                Some(ok(&json!({ "category": null, "message": SEM_CATEGORIAS })))
            }
            ("ocr-overlay-state", &Method::GET) => sobreposicao_ler(m, p, id),
            ("ocr-overlay-state", &Method::PUT) => sobreposicao_gravar(m, p, id),
            _ => None,
        },
        ["api", "sections", id, "images", imagem, tipo, "view"] if get && *id != "categories" => {
            ver(m, p, id, imagem, tipo)
        }
        _ => None,
    }
}

const SEM_CATEGORIAS: &str = "Categorias não estão disponíveis nesta instância local.";

fn texto_json(status: StatusCode, v: &Value) -> Resposta {
    Resposta {
        status,
        corpo: json_js::stringify(v).into_bytes(),
        cab: vec![("content-type", "application/json".into())],
    }
}

fn nao_achada() -> Resposta {
    super::json(
        StatusCode::NOT_FOUND,
        &json!({ "message": "Seção não encontrada", "error": "Not Found", "statusCode": 404 }),
    )
}

/// `z.coerce.number().int().positive('ID inválido')`, com o 400 do zod; id maior que o
/// `Number` guarda não existe no banco.
fn id_zod(id: &str) -> Result<i64, Resposta> {
    let f = numero_js(id);
    if f.is_finite() && f.fract() == 0.0 && f > 0.0 && f <= MAIOR_ID {
        return Ok(f as i64);
    }
    let d = avisos_zod("id", id, (0.0, false, "ID inválido"), None);
    Err(if d.is_empty() {
        nao_achada()
    } else {
        invalidos(d)
    })
}

/// Os avisos do zod 3 para `z.coerce.number().int()` com mínimo e máximo, na ordem dele.
/// `minimo` é (limite, inclusivo, mensagem).
fn avisos_zod(campo: &str, v: &str, minimo: (f64, bool, &str), max: Option<f64>) -> Vec<Value> {
    let aviso =
        |message: &str, code: &str| json!({ "path": campo, "message": message, "code": code });
    let f = numero_js(v);
    if f.is_nan() {
        return vec![aviso("Expected number, received nan", "invalid_type")];
    }
    let mut r = Vec::new();
    if f.fract() != 0.0 {
        r.push(aviso("Expected integer, received float", "invalid_type"));
    }
    let (limite, inclusivo, texto) = minimo;
    if f < limite || (!inclusivo && f == limite) {
        r.push(aviso(texto, "too_small"));
    }
    if let Some(max) = max.filter(|m| f > *m) {
        r.push(aviso(
            &format!("Number must be less than or equal to {max}"),
            "too_big",
        ));
    }
    r
}

/// `validationErrorResponse`.
fn invalidos(detalhes: Vec<Value>) -> Resposta {
    super::json(
        StatusCode::BAD_REQUEST,
        &json!({
            "message": "Dados inválidos na requisição", "error": "Bad Request",
            "statusCode": 400, "details": detalhes,
        }),
    )
}

/// `Number(id)` com o 400 `ID inválido.` das rotas que não usam o zod.
fn id_numero(id: &str) -> Option<Result<f64, Resposta>> {
    let f = numero_js(id);
    if !f.is_finite() || f <= 0.0 {
        return Some(Err(mensagem(StatusCode::BAD_REQUEST, "ID inválido.")));
    }
    (f <= MAIOR_ID).then_some(Ok(f))
}

/// `Number.parseInt(s, 10)`: `None` para `NaN`.
fn parse_int(s: &str) -> Option<f64> {
    let t = json_js::trim(s);
    let (sinal, resto) = match t.as_bytes().first() {
        Some(b'-') => (-1.0, &t[1..]),
        Some(b'+') => (1.0, &t[1..]),
        _ => (1.0, t),
    };
    let fim = resto
        .bytes()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(resto.len());
    resto[..fim].parse::<f64>().ok().map(|n| sinal * n)
}

/// Só o cookie da sessão (as rotas que leem `cookies()` direto, sem o `Bearer`).
fn usuario_do_cookie(m: &Motor, p: &Pedido) -> Result<i64, Resposta> {
    let token = p.cookie("koma-session").unwrap_or_default();
    match koma::sessao::usuario(&m.banco(), &token) {
        Ok(Some(u)) => Ok(u.id),
        Ok(None) => Err(sem_sessao()),
        Err(_) => Err(erro_interno()),
    }
}

/// Lê e traduz a seção num fio próprio; uma vez anterior da mesma seção é cancelada.
fn processar_ao_fundo(m: &Arc<Motor>, secao: i64, l: Linguas) {
    let sinal = s::vez(secao);
    let m = m.clone();
    std::thread::spawn(move || s::processar_de_verdade(&m.banco, &m.tradutor, secao, &l, &sinal));
}

/// GET `/api/sections`.
fn lista(m: &Motor, p: &Pedido) -> Option<Resposta> {
    let u = guarda!(usuario(m, p));
    let mut detalhes = Vec::new();
    let mut campo = |nome: &str, padrao: f64, max: Option<f64>| -> f64 {
        let Some(v) = p.param(nome) else {
            return padrao;
        };
        let minimo = (1.0, true, "Number must be greater than or equal to 1");
        detalhes.extend(avisos_zod(nome, &v, minimo, max));
        numero_js(&v)
    };
    let pagina = campo("page", 1.0, None);
    let por = campo("per_page", 12.0, Some(100.0));
    if !detalhes.is_empty() {
        return Some(invalidos(detalhes));
    }
    let todas = koma::biblioteca::secoes(&m.banco(), u.id).ok()?;
    let total = todas.len() as f64;
    let inicio = (pagina - 1.0) * por;
    let fatia: Vec<Value> = todas
        .into_iter()
        .skip(inicio.min(total) as usize)
        .take(por as usize)
        .collect();
    let ultima = (total / por).ceil().max(1.0);
    let vazio = total == 0.0;
    Some(ok(&json!({
        "sections": fatia,
        "meta": {
            "current_page": numero(pagina),
            "per_page": numero(por),
            "total": numero(total),
            "last_page": numero(ultima),
            "from": if vazio { Value::Null } else { numero(inicio + 1.0) },
            "to": if vazio { Value::Null } else { numero((inicio + por).min(total)) },
        },
        "links": {
            "first": null,
            "last": null,
            "prev": if pagina > 1.0 { "#".into() } else { Value::Null },
            "next": if pagina < ultima { "#".into() } else { Value::Null },
        },
    })))
}

/// POST `/api/sections`: as páginas vão para `sections/<id>/images/0001.<ext>`, com o nome feito
/// aqui (o enviado só fica no banco). Formulário que o leitor daqui recusa vira 500.
fn criar(m: &Arc<Motor>, p: &Pedido) -> Option<Resposta> {
    let u = guarda!(usuario(m, p));
    let tipo = p
        .cab
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let partes = envio::formulario(tipo, &p.corpo)?;
    let erro = |texto: &str| {
        super::json(
            StatusCode::BAD_REQUEST,
            &json!({ "message": texto, "error": "Bad Request", "statusCode": 400 }),
        )
    };
    let arquivos = envio::arquivos(&partes, "files");
    if arquivos.is_empty() {
        return Some(erro("Envie ao menos um arquivo de imagem."));
    }
    let campo = |nome: &str, padrao: &str| {
        let v = envio::campo(&partes, nome).unwrap_or_else(|| padrao.into());
        let t = json_js::trim(&v);
        if t.is_empty() {
            padrao.to_string()
        } else {
            t.to_string()
        }
    };
    let l = Linguas {
        origem: campo("source_lang", "auto"),
        destino: campo("target_lang", "pt-BR"),
        provedor: "kpassword".into(),
    };
    let adiar = matches!(
        campo("defer_processing", "").to_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    );
    let criada = {
        let c = m.banco();
        let nome = match campo("name", "") {
            n if n.is_empty() => s::nome_padrao(&c).ok()?,
            n => n,
        };
        s::criar(&c, &m.dados, u.id, &nome, &l, &arquivos)
    };
    let id = match criada {
        Ok(id) => id,
        Err(e) if e.0.is_empty() => return Some(erro("Erro ao criar seção")),
        Err(e) => return Some(erro(&e.0)),
    };
    if !adiar {
        processar_ao_fundo(m, id, l);
    }
    Some(ok(
        &json!({ "message": "Seção criada com sucesso", "section": { "id": id } }),
    ))
}

/// GET `/api/sections/[id]`.
fn detalhe(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    let u = guarda!(usuario(m, p));
    let id = guarda!(id_zod(id));
    Some(match s::detalhe(&m.banco(), id, u.id).ok()? {
        Some(d) => ok(&d),
        None => nao_achada(),
    })
}

/// DELETE `/api/sections/[id]`: apaga a seção e as páginas e para a leitura em andamento.
fn remover(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    let u = guarda!(usuario(m, p));
    let id = guarda!(id_zod(id));
    Some(if s::remover(&m.banco(), &m.dados, id, u.id).ok()? {
        ok(&json!({ "message": "Seção removida com sucesso" }))
    } else {
        nao_achada()
    })
}

/// PATCH `/api/sections/[id]/name`.
fn renomear(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    let u = guarda!(usuario_do_cookie(m, p));
    let id = guarda!(id_numero(id)?);
    let corpo = p.json().unwrap_or_else(|| json!({}));
    if corpo.is_null() {
        // O atual quebra em `null.name` (500 vazio); aqui é o mesmo aviso do nome vazio.
        return Some(mensagem(StatusCode::BAD_REQUEST, "Nome obrigatório."));
    }
    let nome = corpo
        .get("name")
        .and_then(Value::as_str)
        .map(json_js::trim)
        .unwrap_or("");
    if nome.is_empty() {
        return Some(mensagem(StatusCode::BAD_REQUEST, "Nome obrigatório."));
    }
    Some(if s::renomear(&m.banco(), id, u, nome).ok()? {
        ok(&json!({ "id": numero(id), "name": nome }))
    } else {
        mensagem(StatusCode::NOT_FOUND, "Seção não encontrada.")
    })
}

/// GET `/api/sections/[id]/stats`.
fn estatisticas(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    let u = guarda!(usuario(m, p));
    let id = match parse_int(id) {
        Some(f) if f > 0.0 => f,
        _ => return Some(mensagem(StatusCode::BAD_REQUEST, "ID inválido.")),
    };
    if id > MAIOR_ID {
        return Some(mensagem(StatusCode::NOT_FOUND, "Seção não encontrada."));
    }
    Some(match s::estatisticas(&m.banco(), id as i64, u.id).ok()? {
        Some(e) => ok(&e),
        None => mensagem(StatusCode::NOT_FOUND, "Seção não encontrada."),
    })
}

/// `reprocessSection`: zera as páginas e lê de novo; `None` quando a seção não é do usuário.
fn recomecar(m: &Arc<Motor>, id: i64, usuario: i64) -> Option<bool> {
    let l = {
        let c = m.banco();
        let Some(l) = s::linguas(&c, id, usuario).ok()? else {
            return Some(false);
        };
        s::zerar(&c, id).ok()?;
        l
    };
    processar_ao_fundo(m, id, l);
    Some(true)
}

/// POST `/api/sections/[id]/queue`.
fn enfileirar(m: &Arc<Motor>, p: &Pedido, id: &str) -> Option<Resposta> {
    let u = guarda!(usuario(m, p));
    let id = guarda!(id_zod(id));
    Some(if recomecar(m, id, u.id)? {
        ok(&json!({ "id": id, "queued": true, "status": "processing" }))
    } else {
        mensagem(StatusCode::NOT_FOUND, "Seção não encontrada.")
    })
}

/// DELETE `/api/sections/[id]/queue`: para de verdade a leitura da seção (D-023), só do dono.
fn cancelar(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    let u = guarda!(usuario(m, p));
    let id = guarda!(id_zod(id));
    if s::linguas(&m.banco(), id, u.id).ok()?.is_some() {
        s::cancelar(id);
    }
    Some(ok(&json!({ "id": id, "cancelled": true })))
}

/// POST `/api/sections/[id]/reprocess`.
fn reprocessar(m: &Arc<Motor>, p: &Pedido, id: &str) -> Option<Resposta> {
    let u = guarda!(usuario(m, p));
    let id = guarda!(id_numero(id)?);
    let achou = id.fract() == 0.0 && recomecar(m, id as i64, u.id)?;
    Some(if achou {
        ok(&json!({ "id": numero(id), "status": "processing" }))
    } else {
        mensagem(StatusCode::NOT_FOUND, "Seção não encontrada.")
    })
}

/// GET `/api/sections/[id]/images/[imageId]/[kind]/view`.
fn ver(m: &Motor, p: &Pedido, id: &str, imagem: &str, tipo: &str) -> Option<Resposta> {
    let u = guarda!(usuario_do_cookie(m, p));
    let ruim = |texto: &str| {
        super::json(
            StatusCode::BAD_REQUEST,
            &json!({ "message": texto, "error": "Bad Request", "statusCode": 400 }),
        )
    };
    if tipo != "original" && tipo != "translated" {
        return Some(ruim("Tipo de imagem inválido"));
    }
    let (Some(secao), Some(imagem)) = (parse_int(id), parse_int(imagem)) else {
        return Some(ruim("Parâmetros inválidos"));
    };
    let achada = s::arquivo_da_imagem(
        &m.banco(),
        secao as i64,
        imagem as i64,
        tipo == "translated",
        u,
    )
    .ok()?;
    let Some((caminho, mime)) = achada else {
        return Some(super::json(
            StatusCode::NOT_FOUND,
            &json!({ "message": "Imagem não encontrada", "error": "Not Found", "statusCode": 404 }),
        ));
    };
    Some(Resposta {
        status: StatusCode::OK,
        corpo: std::fs::read(caminho).ok()?,
        cab: vec![
            // Só imagem volta com o tipo gravado: um envio "text/html" não vira página no app.
            (
                "content-type",
                if mime.starts_with("image/") && !mime.contains("svg") {
                    mime
                } else {
                    "application/octet-stream".into()
                },
            ),
            ("x-content-type-options", "nosniff".into()),
            (
                "cache-control",
                "private, max-age=86400, stale-while-revalidate=604800".into(),
            ),
            ("vary", "Cookie".into()),
        ],
    })
}

/// GET `/api/sections/[id]/ocr-overlay-state`.
fn sobreposicao_ler(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    let u = guarda!(usuario(m, p));
    let estado = koma::kv::ler_json(&m.banco(), &sobreposicao::chave(id, u.id)).ok()?;
    Some(texto_json(
        StatusCode::OK,
        &json!({ "state": estado.unwrap_or(Value::Null) }),
    ))
}

/// PUT `/api/sections/[id]/ocr-overlay-state`.
fn sobreposicao_gravar(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    let u = guarda!(usuario(m, p));
    let Some(corpo) = p.json() else {
        return Some(mensagem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Erro ao salvar estado do overlay.",
        ));
    };
    let bruto = match corpo.as_object().and_then(|o| o.get("state")) {
        Some(estado) => estado,
        None => &corpo,
    };
    let agora = koma::banco::iso(koma::banco::agora_ms());
    let Some(estado) = sobreposicao::sanear(bruto, &agora) else {
        return Some(mensagem(
            StatusCode::BAD_REQUEST,
            "Payload de estado inválido.",
        ));
    };
    let texto = json_js::stringify(&estado);
    if texto.len() > sobreposicao::MAIOR {
        return Some(mensagem(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Estado do overlay excede o tamanho máximo permitido.",
        ));
    }
    koma::kv::gravar(&m.banco(), &sobreposicao::chave(id, u.id), &texto, Some(0)).ok()?;
    Some(texto_json(
        StatusCode::OK,
        &json!({ "ok": true, "state": estado }),
    ))
}

/// `requireUser` com o 401 curto das preferências.
fn usuario_preferencia(m: &Motor, p: &Pedido) -> Result<i64, Resposta> {
    usuario(m, p).map(|u| u.id).map_err(|r| {
        if r.status == StatusCode::UNAUTHORIZED {
            super::json(
                StatusCode::UNAUTHORIZED,
                &json!({ "error": "Unauthorized" }),
            )
        } else {
            r
        }
    })
}

/// GET `/api/user/preferences/auto-processing`.
fn automatico(m: &Motor, p: &Pedido) -> Option<Resposta> {
    let u = guarda!(usuario_preferencia(m, p));
    let v = s::processamento_automatico(&m.banco(), u).ok()?;
    Some(ok(&json!({ "auto_processing_enabled": v })))
}

/// PUT `/api/user/preferences/auto-processing`.
fn gravar_automatico(m: &Motor, p: &Pedido) -> Option<Resposta> {
    let u = guarda!(usuario_preferencia(m, p));
    let Some(corpo) = p.json().filter(|c| !c.is_null()) else {
        return Some(super::json(
            StatusCode::BAD_REQUEST,
            &json!({ "error": "Payload inválido." }),
        ));
    };
    let ligado = corpo.get("auto_processing_enabled") == Some(&Value::Bool(true));
    s::gravar_processamento_automatico(&m.banco(), u, ligado).ok()?;
    Some(ok(
        &json!({ "ok": true, "auto_processing_enabled": ligado }),
    ))
}

/// GET `/api/ocr-image/job`.
fn trabalho(m: &Motor, p: &Pedido) -> Option<Resposta> {
    guarda!(usuario(m, p));
    let param = |n: &str| {
        p.param(n)
            .map(|v| json_js::trim(&v).to_string())
            .unwrap_or_default()
    };
    let (chave, fila) = (param("job_key"), param("queue_key"));
    if chave.is_empty() {
        return Some(mensagem(
            StatusCode::BAD_REQUEST,
            "Parâmetro job_key é obrigatório.",
        ));
    }
    let job = s::trabalho(&m.banco(), &chave).ok()?;
    let Some(job) = job.filter(koma::biblioteca::verdade) else {
        return Some(texto_json(
            StatusCode::NOT_FOUND,
            &json!({ "job_key": chave, "status": "not_found",
                     "message": "Job não encontrado no armazenamento local." }),
        ));
    };
    let campo = |k: &str, padrao: &str| match job.get(k) {
        Some(v) if koma::biblioteca::verdade(v) => json_js::texto(Some(v)),
        _ => padrao.to_string(),
    };
    let fila = if fila.is_empty() {
        campo("queue_key", "local:ocr-queue")
    } else {
        fila
    };
    Some(texto_json(
        StatusCode::OK,
        &json!({
            "job_key": chave, "queue_key": fila, "status": campo("status", "unknown"),
            "queue_position": 0, "queue_length": 1, "lock_value": null, "job": job,
        }),
    ))
}

/// `^(auto|[a-z]{2,3}(?:-[a-zA-Z]{2,8})?)$`.
fn lingua_valida(l: &str) -> bool {
    if l == "auto" {
        return true;
    }
    let (base, resto) = match l.split_once('-') {
        Some((b, r)) => (b, Some(r)),
        None => (l, None),
    };
    (2..=3).contains(&base.len())
        && base.bytes().all(|b| b.is_ascii_lowercase())
        && resto.is_none_or(|r| {
            (2..=8).contains(&r.len()) && r.bytes().all(|b| b.is_ascii_alphabetic())
        })
}

/// POST `/api/translate/extract`.
/// `POST /api/ocr-image/queue`: o campo `file` é lido na hora e o trabalho já sai pronto.
fn ocr_da_area(m: &Motor, p: &Pedido) -> Option<Resposta> {
    guarda!(usuario(m, p));
    let tipo = p
        .cab
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let falhou = || {
        mensagem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Erro ao enfileirar OCR da área selecionada.",
        )
    };
    let Some(partes) = envio::formulario(tipo, &p.corpo) else {
        return Some(falhou());
    };
    let Some(arquivo) = partes
        .iter()
        .find(|x| x.nome == "file")
        .filter(|x| x.arquivo.is_some())
    else {
        return Some(mensagem(
            StatusCode::BAD_REQUEST,
            "Nenhum arquivo válido para OCR.",
        ));
    };
    let Ok((chave, job)) = s::enfileirar_ocr(&m.banco(), &arquivo.dados) else {
        return Some(falhou());
    };
    let fila = "local:ocr-queue";
    Some(texto_json(
        StatusCode::OK,
        &json!({
            "job_key": chave, "queue_key": fila, "status": "done",
            "queue_position": 0, "queue_length": 1,
            "redis": { "job_key": chave, "queue_key": fila }, "job": job,
        }),
    ))
}

fn extrair(p: &Pedido) -> Option<Resposta> {
    let tipo = p
        .cab
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let erro = |status: StatusCode, texto: &str| super::json(status, &json!({ "error": texto }));
    let Some((bytes, _)) = envio::imagem_enviada(tipo, &p.corpo).ok()? else {
        return Some(erro(
            StatusCode::BAD_REQUEST,
            "Nenhuma imagem enviada. Envie multipart/form-data, uma imagem direta ou JSON com dataUrl/base64.",
        ));
    };
    let lingua = p
        .param("source_lang")
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| "auto".into());
    if !lingua_valida(&lingua) {
        return Some(erro(StatusCode::BAD_REQUEST, "Idioma inválido."));
    }
    let falhou = || {
        erro(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Erro ao processar extração.",
        )
    };
    let inicio = Instant::now();
    let Ok(((largura, altura), deteccoes)) =
        s::extrair(&bytes, &lingua, p.param("recover").as_deref() == Some("1"))
    else {
        return Some(falhou());
    };
    let detections: Vec<Value> = deteccoes.iter().map(|d| d.valor()).collect();
    Some(texto_json(
        StatusCode::OK,
        &json!({
            "width": largura,
            "height": altura,
            "detections_count": detections.len(),
            "elapsed_ms": inicio.elapsed().as_millis() as u64,
            "timings_ms": {},
            "slowest_stage": "ocr",
            "detections": detections,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_como_o_js() {
        assert_eq!(id_zod(" 12 ").ok(), Some(12));
        assert!(id_zod("1.5").is_err());
        assert!(id_zod("0").is_err());
        let codigos = |v: &str| -> Vec<String> {
            avisos_zod("id", v, (0.0, false, "ID inválido"), None)
                .iter()
                .map(|a| a["code"].as_str().unwrap_or("").to_string())
                .collect()
        };
        assert_eq!(codigos("abc"), ["invalid_type"]);
        assert_eq!(codigos("-1.5"), ["invalid_type", "too_small"]);
        assert_eq!(codigos("0"), ["too_small"]);
        assert!(codigos("7").is_empty());
        assert_eq!(parse_int(" -3x"), Some(-3.0));
        assert_eq!(parse_int("12.9"), Some(12.0));
        assert_eq!(parse_int("abc"), None);
        assert_eq!(parse_int("+"), None);
        assert!(matches!(id_numero("1.5"), Some(Ok(f)) if f == 1.5));
        assert!(matches!(id_numero("-1"), Some(Err(_))));
        assert!(id_numero("1e300").is_none());
    }

    #[test]
    fn lingua_como_a_regex() {
        for l in ["auto", "en", "pt-BR", "zh-Hant", "jpn"] {
            assert!(lingua_valida(l), "{l}");
        }
        for l in ["", "EN", "e", "abcd", "pt-", "pt-B", "pt-BR-x", "auto-x"] {
            assert!(!lingua_valida(l), "{l}");
        }
    }
}
