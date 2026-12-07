//! Fontes do usuário, catálogo (busca, destaques, ficha, capítulos, capa), adicionar obra,
//! atualizar todas e ligar fonte por link (`PATCH works/[id]` com `action: "source"`).
//! Roda antes de `biblioteca::atender`. O trabalho de fundo não é ligado aqui.

use std::sync::Arc;

use hyper::{Method, StatusCode};
use koma::biblioteca as b;
use koma::configuracoes;
use koma::fontes::mangadex::Filtros;
use koma::fontes::obras::{self, Pedido as Escolhas};
use koma::fontes::{Cancelar, ErroFonte, catalogo, registro, usuario};
use serde_json::{Value, json};

use super::{Motor, Pedido, Resposta, acesso_pessoal, dono, mensagem, ok, sem_cache};

macro_rules! guarda {
    ($g:expr) => {
        match $g {
            Ok(u) => u,
            Err(r) => return Some(r),
        }
    };
}

const GENERICO: &str = "Não foi possível consultar a fonte agora. Tente novamente.";

/// A resposta do Rust, ou `None` quando a rota não é desta parte.
pub fn atender(m: &Arc<Motor>, p: &Pedido) -> Option<Resposta> {
    let partes = p.partes();
    // Segmento vazio (barra no fim) ou codificado (`%..`): o Next decide.
    if partes.iter().any(|s| s.is_empty() || s.contains('%')) {
        return None;
    }
    let metodo = &p.metodo;
    match partes.as_slice() {
        ["api", "local", "sources"] => match *metodo {
            Method::GET => fontes(m, p),
            Method::POST => adicionar_fonte(m, p),
            Method::DELETE => remover_fonte(m, p),
            _ => None,
        },
        ["api", "local", "catalog"] if metodo == Method::GET => busca(m, p),
        ["api", "local", "catalog", "featured"] if metodo == Method::GET => destaques(m, p),
        ["api", "local", "catalog", id] if metodo == Method::GET => ficha(m, p, id),
        ["api", "local", "catalog", id, "chapters"] if metodo == Method::GET => capitulos(m, p, id),
        ["api", "local", "catalog", id, "cover"] if metodo == Method::GET => capa(m, p, id),
        ["api", "local", "works"] if metodo == Method::POST => adicionar_obra(m, p),
        ["api", "local", "works", "refresh"] if metodo == Method::POST => atualizar(m, p),
        ["api", "local", "works", id] if metodo == Method::PATCH && *id != "refresh" => {
            ligar(m, p, id)
        }
        _ => None,
    }
}

/// `sourceFailure(error)`: 400 quando a fonte diz que não adianta repetir, 502 no resto.
fn falha_da_fonte(e: &ErroFonte) -> Resposta {
    let status = if e.retentavel {
        StatusCode::BAD_GATEWAY
    } else {
        StatusCode::BAD_REQUEST
    };
    mensagem(status, &e.mensagem)
}

fn generico() -> Resposta {
    mensagem(StatusCode::BAD_GATEWAY, GENERICO)
}

fn unidades(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `list()` da rota de fontes.
fn lista(m: &Motor) -> Value {
    let c = m.banco();
    usuario::garantir(&c, &m.dados, true);
    let sites = usuario::listar(&c);
    let ids: Vec<&str> = sites.iter().map(|s| s.id.as_str()).collect();
    // shortcut: os conectores locais saem do registro (WEBTOON, sites, locais); um local com o
    // id de um site do usuário não aparece, na ponte aparece. Pedir à parte A a lista se importar.
    let locais: Vec<Value> = registro::todos()
        .iter()
        .skip(1)
        .filter(|a| !ids.contains(&a.id()))
        .map(|a| json!({ "id": a.id(), "name": a.nome() }))
        .collect();
    json!({
        "custom": sites.iter().map(|s| json!({ "id": s.id, "name": s.name, "origin": s.origin })).collect::<Vec<_>>(),
        "local": locais,
        "folder": m.dados.join("connectors").to_string_lossy(),
    })
}

/// O `guard(request)` da rota de fontes: dono e, nas escritas, origem da própria janela.
fn guarda_fontes(m: &Motor, p: &Pedido, escrita: bool) -> Result<(), Resposta> {
    dono(m, p)?;
    if escrita && !p.origem_confiavel() {
        return Err(mensagem(StatusCode::FORBIDDEN, "Ação não autorizada."));
    }
    Ok(())
}

/// GET `/api/local/sources`.
fn fontes(m: &Motor, p: &Pedido) -> Option<Resposta> {
    guarda!(guarda_fontes(m, p, false));
    Some(sem_cache(ok(&lista(m))))
}

/// O corpo das escritas de fontes: inválido vira `{}`; `null` vira 500, como no atual (que quebra).
fn corpo_ou_vazio(p: &Pedido) -> Option<Value> {
    let corpo = p.json().unwrap_or_else(|| json!({}));
    (!corpo.is_null()).then_some(corpo)
}

/// POST `/api/local/sources`: um site Madara pelo link de uma obra.
fn adicionar_fonte(m: &Motor, p: &Pedido) -> Option<Resposta> {
    guarda!(guarda_fontes(m, p, true));
    let corpo = corpo_ou_vazio(p)?;
    let Some(url) = corpo
        .get("url")
        .and_then(Value::as_str)
        .filter(|u| unidades(u) <= 500)
    else {
        return Some(mensagem(
            StatusCode::BAD_REQUEST,
            "Cole o link de uma obra no site.",
        ));
    };
    let nome = corpo.get("name").and_then(Value::as_str);
    Some(
        match usuario::adicionar(&m.banco, &m.dados, url, nome, &Cancelar::novo()) {
            Ok((site, capitulos)) => {
                let mut v = lista(m);
                v["added"] = json!({ "name": site.name, "chapters": capitulos });
                ok(&v)
            }
            Err(e) => mensagem(StatusCode::BAD_REQUEST, &e.mensagem),
        },
    )
}

/// DELETE `/api/local/sources`.
fn remover_fonte(m: &Motor, p: &Pedido) -> Option<Resposta> {
    guarda!(guarda_fontes(m, p, true));
    let corpo = corpo_ou_vazio(p)?;
    let removida = corpo
        .get("id")
        .and_then(Value::as_str)
        .is_some_and(|id| usuario::remover(&m.banco, &m.dados, id));
    Some(if removida {
        ok(&lista(m))
    } else {
        mensagem(StatusCode::NOT_FOUND, "Fonte não encontrada.")
    })
}

/// GET `/api/local/catalog?q=&genre=&demographic=&status=`: MangaDex e os sites do usuário; com
/// filtro, só o MangaDex. O +18 vem das preferências, nunca do pedido.
fn busca(m: &Motor, p: &Pedido) -> Option<Resposta> {
    guarda!(dono(m, p));
    let consulta = p.param("q").unwrap_or_default();
    let adulto = match configuracoes::adulto(&m.banco()) {
        Ok(a) => a,
        Err(_) => return Some(generico()),
    };
    let campo = |nome: &str| p.param(nome).unwrap_or_default();
    let filtros = match Filtros::novos(
        &campo("genre"),
        &campo("demographic"),
        &campo("status"),
        adulto,
    ) {
        Ok(f) => f,
        Err(e) => return Some(falha_da_fonte(&e)),
    };
    usuario::garantir(&m.banco(), &m.dados, false);
    Some(
        match catalogo::buscar(&consulta, &filtros, &Cancelar::novo()) {
            Ok(v) => {
                let c = m.banco();
                for obra in v["results"].as_array().into_iter().flatten() {
                    if catalogo::guardar(&c, obra).is_err() {
                        return Some(generico());
                    }
                }
                sem_cache(ok(&v))
            }
            Err(e) => falha_da_fonte(&e),
        },
    )
}

/// GET `/api/local/catalog/featured`.
fn destaques(m: &Motor, p: &Pedido) -> Option<Resposta> {
    guarda!(dono(m, p));
    Some(sem_cache(ok(&catalogo::destaques(&m.banco))))
}

/// GET `/api/local/catalog/[id]`: a ficha com a sinopse no idioma da interface.
fn ficha(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    guarda!(dono(m, p));
    usuario::garantir(&m.banco(), &m.dados, false);
    let obra = match catalogo::obra(&m.banco, id) {
        Ok(o) => o,
        Err(e) => return Some(falha_da_fonte(&e)),
    };
    let ui = b::idioma(&m.banco());
    Some(match ui.and_then(|ui| b::localizar(obra, &ui)) {
        Ok(work) => ok(&json!({ "work": work })),
        Err(_) => generico(),
    })
}

/// GET `/api/local/catalog/[id]/chapters`.
fn capitulos(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    guarda!(dono(m, p));
    usuario::garantir(&m.banco(), &m.dados, false);
    Some(match catalogo::capitulos(id, &Cancelar::novo()) {
        Ok(lista) => sem_cache(ok(&json!({
            "chapters": lista.iter().map(|c| c.json()).collect::<Vec<_>>(),
            "total": lista.len(),
        }))),
        Err(e) => falha_da_fonte(&e),
    })
}

/// GET `/api/local/catalog/[id]/cover`.
fn capa(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    guarda!(dono(m, p));
    usuario::garantir(&m.banco(), &m.dados, false);
    Some(match catalogo::capa(&m.banco, &m.dados, id) {
        Ok(Some(bytes)) => Resposta {
            status: StatusCode::OK,
            corpo: bytes,
            cab: vec![
                ("content-type", "image/jpeg".into()),
                ("cache-control", "private, max-age=86400".into()),
            ],
        },
        Ok(None) => Resposta {
            status: StatusCode::NOT_FOUND,
            corpo: Vec::new(),
            cab: Vec::new(),
        },
        Err(e) => falha_da_fonte(&e),
    })
}

/// `^\d{1,5}(\.\d{1,3})?$`.
fn numero_de_inicio(s: &str) -> Option<f64> {
    let (inteiro, fracao) = match s.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (s, None),
    };
    let digitos =
        |t: &str, max: usize| (1..=max).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_digit());
    (digitos(inteiro, 5) && fracao.is_none_or(|f| digitos(f, 3)))
        .then(|| s.parse().ok())
        .flatten()
}

/// O que a tela de adicionar manda além do `sourceId`.
fn escolhas(corpo: &Value) -> Escolhas {
    let escolha = corpo
        .get("chapters")
        .and_then(Value::as_array)
        .map(|lista| {
            lista
                .iter()
                .filter_map(|item| {
                    let key = item.get("key")?.as_str()?;
                    let number = item.get("number").and_then(Value::as_str);
                    Some((key.to_string(), number.map(String::from)))
                })
                .take(5000)
                .collect()
        })
        .unwrap_or_default();
    let tambem = corpo
        .get("also")
        .and_then(Value::as_array)
        .map(|lista| {
            lista
                .iter()
                .filter_map(Value::as_str)
                .take(10)
                .filter_map(|id| catalogo::validar_id(id).ok())
                .collect()
        })
        .unwrap_or_default();
    Escolhas {
        escolha,
        inicio: corpo
            .get("startFrom")
            .and_then(Value::as_str)
            .and_then(numero_de_inicio),
        tambem,
    }
}

/// POST `/api/local/works`: adiciona a obra do catálogo à biblioteca.
fn adicionar_obra(m: &Motor, p: &Pedido) -> Option<Resposta> {
    let u = guarda!(acesso_pessoal(m, p));
    // JSON inválido ou `null` (o `body.sourceId` quebra na ponte): falha genérica, 502.
    let Some(corpo) = p.json().filter(|c| !c.is_null()) else {
        if p.json().is_some() {
            usuario::garantir(&m.banco(), &m.dados, false);
        }
        return Some(generico());
    };
    usuario::garantir(&m.banco(), &m.dados, false);
    let id = corpo.get("sourceId").and_then(Value::as_str).unwrap_or("");
    let ficha = match catalogo::obra(&m.banco, id) {
        Ok(f) => f,
        Err(e) => return Some(falha_da_fonte(&e)),
    };
    let pedido = escolhas(&corpo);
    Some(
        match obras::adicionar(&mut m.banco(), u.id, &ficha, &pedido) {
            Ok(id) => json_201(id),
            Err(_) => generico(),
        },
    )
}

fn json_201(id: i64) -> Resposta {
    super::json(StatusCode::CREATED, &json!({ "id": id }))
}

/// POST `/api/local/works/refresh`.
fn atualizar(m: &Motor, p: &Pedido) -> Option<Resposta> {
    let u = guarda!(acesso_pessoal(m, p));
    let n = obras::atualizar_todas(&mut m.banco(), u.id).ok()?;
    Some(ok(&json!({ "updated": n })))
}

/// PATCH `/api/local/works/[id]` com `action: "source"`; as outras ações seguem adiante.
fn ligar(m: &Motor, p: &Pedido, id: &str) -> Option<Resposta> {
    let u = guarda!(acesso_pessoal(m, p));
    let corpo = p.json().unwrap_or_else(|| json!({}));
    if corpo.get("action").and_then(Value::as_str) != Some("source") {
        return None;
    }
    let Some(url) = corpo
        .get("url")
        .and_then(Value::as_str)
        .filter(|u| unidades(u) <= 500)
    else {
        return Some(mensagem(StatusCode::BAD_REQUEST, "Informe o link da obra."));
    };
    usuario::garantir(&m.banco(), &m.dados, false);
    Some(
        match obras::ligar_fonte(&mut m.banco(), b::id_numerico(id), u.id, url) {
            Ok(true) => ok(&json!({ "ok": true })),
            Ok(false) => mensagem(StatusCode::NOT_FOUND, "Obra não encontrada."),
            Err(e) => mensagem(StatusCode::BAD_REQUEST, &e.mensagem),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numero_de_inicio_como_a_ponte() {
        assert_eq!(numero_de_inicio("12"), Some(12.0));
        assert_eq!(numero_de_inicio("00012.500"), Some(12.5));
        for ruim in ["", ".5", "1.", "123456", "1.2345", "1e3", "-1", " 1", "١"] {
            assert_eq!(numero_de_inicio(ruim), None, "{ruim:?}");
        }
    }

    #[test]
    fn escolhas_do_corpo() {
        let e = escolhas(&json!({
            "chapters": [{ "key": "a", "number": "1" }, { "key": 1 }, null, { "key": "b", "number": 2 }],
            "startFrom": "3",
            "also": ["x:y", 5, "ruim", "A1C7C817-4E59-43B7-9365-09675A149A6F"],
        }));
        assert_eq!(
            e.escolha,
            vec![("a".into(), Some("1".into())), ("b".into(), None)]
        );
        assert_eq!(e.inicio, Some(3.0));
        assert_eq!(
            e.tambem,
            vec![
                "x:y".to_string(),
                "A1C7C817-4E59-43B7-9365-09675A149A6F".into()
            ]
        );
        let vazio = escolhas(&json!("texto"));
        assert!(vazio.escolha.is_empty() && vazio.inicio.is_none() && vazio.tambem.is_empty());
    }
}
