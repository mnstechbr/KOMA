//! Biblioteca, obras, capítulos e marcas de leitura.
//!
//! Criar obra, atualizar todas e ligar fonte (`action: "source"`) são de `fontes.rs`, que roda
//! antes. Capítulo guardado fora (nuvem ou disco externo) volta para o computador antes de abrir.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use hyper::{Method, StatusCode};
use koma::armazenamento::nuvem::{self, Falha};
use koma::biblioteca as b;
use serde_json::{Value, json};

use super::{
    Motor, Pedido, Resposta, acesso_pessoal, dono, erro_interno, mensagem, ok, sem_cache, usuario,
};

macro_rules! guarda {
    ($g:expr) => {
        match $g {
            Ok(u) => u,
            Err(r) => return Some(r),
        }
    };
}

/// A resposta do Rust, ou `None` quando a rota não é desta parte (ou falhou: vira 500).
pub fn atender(m: &Arc<Motor>, p: &Pedido) -> Option<Resposta> {
    let partes = p.partes();
    // Segmento vazio (barra no fim) ou codificado (`%..`): o Next decide, como sempre decidiu.
    if partes.iter().any(|s| s.is_empty() || s.contains('%')) {
        return None;
    }
    let metodo = &p.metodo;
    match partes.as_slice() {
        ["api", "local", "library"] if metodo == Method::GET => biblioteca(m, p),
        ["api", "local", "library", id] if metodo == Method::PATCH => preferencia(m, p, id),
        ["api", "local", "works"] if metodo == Method::GET => obras(m, p),
        ["api", "local", "works", id] if *id != "refresh" => match *metodo {
            Method::GET => obra(m, p, id),
            Method::PATCH => controlar(m, p, id),
            Method::DELETE => Some(remover(m, p, id)),
            _ => None,
        },
        ["api", "local", "works", id, "chapters", cap] => match *metodo {
            Method::GET => capitulo(m, p, id, cap),
            Method::POST => lido(m, p, id, cap),
            Method::PATCH => acao_capitulo(m, p, id, cap),
            _ => None,
        },
        ["api", "sections", id, "read-progress"] if *id != "categories" => match *metodo {
            Method::GET => progresso(m, p, id),
            Method::PUT => marcar_progresso(m, p, id),
            _ => None,
        },
        _ => None,
    }
}

fn certo() -> Resposta {
    ok(&json!({ "ok": true }))
}

/// GET `/api/local/library`.
fn biblioteca(m: &Motor, p: &Pedido) -> Option<Resposta> {
    let u = guarda!(usuario(m, p));
    Some(sem_cache(ok(&b::biblioteca(&m.banco(), u.id).ok()?)))
}

/// PATCH `/api/local/library/[id]`: favorito e último aberto.
fn preferencia(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    let u = guarda!(usuario(m, p));
    if !p.origem_confiavel() {
        return Some(mensagem(StatusCode::FORBIDDEN, "Origem não autorizada."));
    }
    let secao = b::numero_js(id);
    let corpo = p.json().unwrap_or(Value::Null);
    let favorita = corpo.get("favorite").and_then(Value::as_bool);
    let aberta = corpo.get("opened") == Some(&Value::Bool(true));
    if secao.fract() != 0.0
        || !secao.is_finite()
        || secao < 1.0
        || !b::verdade(&corpo)
        || (favorita.is_none() && !aberta)
    {
        return Some(mensagem(StatusCode::BAD_REQUEST, "Preferência inválida."));
    }
    Some(
        match b::atualizar_preferencia(&mut m.banco(), u.id, secao as i64, favorita, aberta).ok()? {
            Some(v) => ok(&v),
            None => mensagem(StatusCode::NOT_FOUND, "Capítulo não encontrado."),
        },
    )
}

/// GET `/api/local/works`.
fn obras(m: &Motor, p: &Pedido) -> Option<Resposta> {
    let u = guarda!(dono(m, p));
    let lista = b::obras(&m.banco(), u.id).ok()?;
    Some(sem_cache(ok(&json!({ "works": lista }))))
}

/// GET `/api/local/works/[id]`.
fn obra(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    let u = guarda!(dono(m, p));
    Some(
        match b::detalhe(&m.banco(), b::id_numerico(id), u.id).ok()? {
            Some(d) => sem_cache(ok(&d)),
            None => mensagem(StatusCode::NOT_FOUND, "Obra não encontrada."),
        },
    )
}

/// PATCH `/api/local/works/[id]`: atualizar, pausar, retomar, favoritar. `pause` também
/// interrompe as tarefas da obra que o trabalho de fundo está rodando.
fn controlar(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    let u = guarda!(acesso_pessoal(m, p));
    let corpo = p.json().unwrap_or_else(|| json!({}));
    if corpo.is_null() {
        return None;
    }
    let acao = corpo.get("action").and_then(Value::as_str);
    if acao == Some("source") {
        return None;
    }
    let favorita = corpo.get("favorite").and_then(Value::as_bool);
    let Some(acao) = acao.filter(|a| {
        ["refresh", "pause", "resume", "favorite"].contains(a)
            && (*a != "favorite" || favorita.is_some())
    }) else {
        return Some(mensagem(StatusCode::BAD_REQUEST, "Ação inválida."));
    };
    let achou = b::controlar(
        &mut m.banco(),
        b::id_numerico(id),
        u.id,
        acao,
        favorita.unwrap_or(false),
    )
    .ok()?;
    if achou && acao == "pause" {
        koma::fontes::trabalho::pausar_obra(b::id_numerico(id));
    }
    Some(if achou {
        certo()
    } else {
        mensagem(StatusCode::NOT_FOUND, "Obra não encontrada.")
    })
}

/// DELETE `/api/local/works/[id]`: a obra, os capítulos e as pastas das imagens.
fn remover(m: &Motor, p: &Pedido, id: &str) -> Resposta {
    let u = match acesso_pessoal(m, p) {
        Ok(u) => u,
        Err(r) => return r,
    };
    koma::fontes::trabalho::pausar_obra(b::id_numerico(id));
    match b::remover_obra(&mut m.banco(), &m.dados, b::id_numerico(id), u.id) {
        Ok(true) => certo(),
        Ok(false) => mensagem(StatusCode::NOT_FOUND, "Obra não encontrada."),
        // A obra pode já ter saído do banco: devolver à ponte daria um 404 enganoso.
        Err(_) => erro_interno(),
    }
}

/// GET `/api/local/works/[id]/chapters/[chapterId]`: o leitor.
fn capitulo(m: &Arc<Motor>, p: &Pedido, id: &str, cap: &str) -> Option<Resposta> {
    let u = guarda!(dono(m, p));
    let mut c = m.banco();
    let detalhe = b::detalhe(&c, b::id_numerico(id), u.id).ok()?;
    let capitulos = detalhe
        .as_ref()
        .and_then(|d| d["chapters"].as_array())
        .cloned()
        .unwrap_or_default();
    let alvo = b::id_numerico(cap);
    let Some(i) = capitulos
        .iter()
        .position(|x| x["id"].as_i64() == Some(alvo))
    else {
        return Some(mensagem(StatusCode::NOT_FOUND, "Capítulo não encontrado."));
    };
    let legivel = |x: &Value| matches!(x["state"].as_str(), Some("ready" | "partial"));
    let capitulo = &capitulos[i];
    if !legivel(capitulo) {
        return Some(mensagem(
            StatusCode::CONFLICT,
            "Este capítulo ainda está sendo preparado. Acompanhe o andamento na obra.",
        ));
    }
    let proximo = capitulos.get(i + 1);
    let anterior = i.checked_sub(1).and_then(|j| capitulos.get(j));
    // Modo "só na nuvem" ou dispositivo externo: traz as páginas antes de abrir, sem segurar o
    // banco das outras rotas enquanto copia.
    if b::guardado_fora(&c, alvo).ok()? {
        drop(c);
        if let Err(f) = trazer(m, alvo) {
            return Some(if f.disco_ausente {
                disco_ausente(p, &f)
            } else {
                mensagem(
                    StatusCode::SERVICE_UNAVAILABLE,
                    &format!(
                        "Não foi possível baixar o capítulo da nuvem. {}",
                        f.mensagem
                    ),
                )
            });
        }
        c = m.banco();
    }
    let paginas = b::paginas(&c, capitulo).ok()?;
    let detalhe = detalhe?;
    let id_obra = detalhe["work"]["id"].as_i64().unwrap_or(0);
    b::tocar(&mut c, id_obra, u.id).ok()?;
    // Já deixa o próximo capítulo no computador enquanto este é lido.
    if let Some(n) = proximo.filter(|n| n["state"] == "ready")
        && b::guardado_fora(&c, n["id"].as_i64().unwrap_or(0)).ok()?
    {
        let (m, n) = (Arc::clone(m), n["id"].as_i64().unwrap_or(0));
        // Um pedido de cada vez por capítulo: recarregar a página não empilha cópias.
        static ADIANTANDO: Mutex<BTreeSet<i64>> = Mutex::new(BTreeSet::new());
        fn livre(s: &Mutex<BTreeSet<i64>>) -> std::sync::MutexGuard<'_, BTreeSet<i64>> {
            s.lock().unwrap_or_else(|e| e.into_inner())
        }
        if livre(&ADIANTANDO).insert(n) {
            std::thread::spawn(move || {
                let _ = trazer(&m, n);
                livre(&ADIANTANDO).remove(&n);
            });
        }
    }
    let vizinho = |x: Option<&Value>| {
        x.filter(|x| legivel(x))
            .map_or(Value::Null, |x| x["id"].clone())
    };
    Some(sem_cache(ok(&json!({
        "work": detalhe["work"],
        "chapter": capitulo,
        "pages": paginas,
        "nextChapterId": vizinho(proximo),
        "previousChapterId": vizinho(anterior),
    }))))
}

/// `ensureChapterLocal` numa conexão própria: a cópia pode levar minutos.
fn trazer(m: &Motor, capitulo: i64) -> Result<(), Falha> {
    let c = koma::banco::abrir(&m.dados).map_err(|e| Falha {
        mensagem: e.to_string(),
        disco_ausente: false,
        disco: String::new(),
    })?;
    nuvem::garantir_local(&c, capitulo, &nuvem::executor_padrao(&m.dados))
}

/// 503 do `DiskMissingError`, no idioma da interface.
fn disco_ausente(p: &Pedido, f: &Falha) -> Resposta {
    let nome = if f.disco.is_empty() {
        frase(p, "externo")
    } else {
        &f.disco
    };
    let t = frase(
        p,
        "Este capítulo está guardado no dispositivo {disk}. Conecte o dispositivo para ler.",
    );
    mensagem(StatusCode::SERVICE_UNAVAILABLE, &t.replace("{disk}", nome))
}

/// `serverT` das três frases desta rota (a única que a ponte traduz no servidor), pelo
/// cookie `koma-lang`.
fn frase(p: &Pedido, pt: &'static str) -> &'static str {
    let lingua = p.cookie("koma-lang");
    let [en, es] = match pt {
        "externo" => ["external", "externo"],
        "Este capítulo está guardado no dispositivo {disk}. Conecte o dispositivo para ler." => [
            "This chapter is stored on the device {disk}. Connect the device to read it.",
            "Este capítulo está guardado en el dispositivo {disk}. Conecta el dispositivo para leerlo.",
        ],
        "Não foi possível trazer o capítulo de volta para o computador." => [
            "Could not bring the chapter back to this computer.",
            "No se pudo traer el capítulo de vuelta al equipo.",
        ],
        _ => return pt,
    };
    match lingua.as_deref() {
        Some("en") => en,
        Some("es") => es,
        _ => pt,
    }
}

/// POST `/api/local/works/[id]/chapters/[chapterId]`: marcar como lido.
fn lido(m: &Arc<Motor>, p: &Pedido, id: &str, cap: &str) -> Option<Resposta> {
    let u = guarda!(acesso_pessoal(m, p));
    let (obra, alvo) = (b::id_numerico(id), b::id_numerico(cap));
    {
        let mut c = m.banco();
        let detalhe = b::detalhe(&c, obra, u.id).ok()?;
        let pode = detalhe
            .as_ref()
            .and_then(|d| d["chapters"].as_array())
            .is_some_and(|l| {
                l.iter().any(|x| {
                    x["id"].as_i64() == Some(alvo)
                        && matches!(x["state"].as_str(), Some("ready" | "partial"))
                })
            });
        if !pode {
            return Some(mensagem(StatusCode::NOT_FOUND, "Capítulo não disponível."));
        }
        b::marcar_lido(&mut c, obra, alvo, u.id).ok()?;
    }
    super::anilist::sincronizar_obra(m, obra);
    Some(certo())
}

/// PATCH `/api/local/works/[id]/chapters/[chapterId]`: refazer, baixar, pular, tentar de novo.
fn acao_capitulo(m: &Motor, p: &Pedido, id: &str, cap: &str) -> Option<Resposta> {
    let u = guarda!(acesso_pessoal(m, p));
    let corpo = p.json().unwrap_or_else(|| json!({}));
    if corpo.is_null() {
        return None;
    }
    let Some(acao) = corpo
        .get("action")
        .and_then(Value::as_str)
        .filter(|a| ["redo", "download", "skip", "retry", "delete"].contains(a))
    else {
        return Some(mensagem(StatusCode::BAD_REQUEST, "Ação inválida."));
    };
    let alvo = b::id_numerico(cap);
    let mut c = m.banco();
    // Refazer usa as páginas originais: um capítulo guardado fora precisa voltar antes.
    if acao == "redo" && b::guardado_fora(&c, alvo).ok()? {
        drop(c);
        if let Err(f) = trazer(m, alvo) {
            return Some(if f.disco_ausente {
                disco_ausente(p, &f)
            } else {
                let t = "Não foi possível trazer o capítulo de volta para o computador.";
                mensagem(StatusCode::SERVICE_UNAVAILABLE, frase(p, t))
            });
        }
        c = m.banco();
    }
    let feito = if acao == "delete" {
        b::excluir_capitulo(&mut c, &m.dados, b::id_numerico(id), alvo, u.id)
    } else {
        b::acao_capitulo(&mut c, b::id_numerico(id), alvo, u.id, acao)
    };
    Some(if feito.ok()? {
        certo()
    } else {
        mensagem(StatusCode::NOT_FOUND, "Capítulo não encontrado.")
    })
}

/// `requireUser` destas duas rotas responde `{"error":"Unauthorized"}`.
fn usuario_progresso(m: &Motor, p: &Pedido) -> Result<i64, Resposta> {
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

/// GET `/api/sections/[id]/read-progress`.
fn progresso(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    let u = guarda!(usuario_progresso(m, p));
    let feito = b::lido(&m.banco(), id, u).ok()?;
    Some(ok(&json!({ "done": feito })))
}

/// PUT `/api/sections/[id]/read-progress`.
fn marcar_progresso(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    let u = guarda!(usuario_progresso(m, p));
    let Some(corpo) = p.json().filter(|c| !c.is_null()) else {
        return Some(super::json(
            StatusCode::BAD_REQUEST,
            &json!({ "error": "Payload inválido." }),
        ));
    };
    let feito = corpo.get("done") == Some(&Value::Bool(true));
    b::marcar_secao(&mut m.banco(), id, u, feito).ok()?;
    Some(certo())
}
