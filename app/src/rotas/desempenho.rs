//! Desempenho: perfil e limite de uso e tempo das etapas
//! (`/api/local/performance` e `/stages`).
//!
//! A medição da placa é a da leitura em Rust (`sondar_gpu`), rodada uma vez como a da ponte.

use std::sync::Arc;

use hyper::{Method, StatusCode};
use koma::desempenho::{etapas, perfis, placas, ritmo};
use serde_json::{Value, json};

use super::{Motor, Pedido, Resposta, dono, erro_interno, mensagem, ok, sem_cache};

const NEGADO: &str = "Ação não autorizada.";

pub fn atender(m: &Arc<Motor>, p: &Pedido) -> Option<Resposta> {
    let r = match (&p.metodo, p.caminho.as_str()) {
        (&Method::GET, "/api/local/performance/stages") => etapas_da_pessoa(m, p),
        (&Method::GET, "/api/local/performance") => desempenho(m, p),
        (&Method::PUT, "/api/local/performance") => salvar_desempenho(m, p),
        _ => return None,
    };
    Some(r.unwrap_or_else(|e| e))
}

type Saida = Result<Resposta, Resposta>;

fn banco<T>(r: rusqlite::Result<T>) -> Result<T, Resposta> {
    r.map_err(|_| erro_interno())
}

/// Exceção não tratada na versão anterior do KOMA: 500 sem corpo.
fn excecao() -> Resposta {
    Resposta {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        corpo: Vec::new(),
        cab: Vec::new(),
    }
}

/// `requireAdmin` e, para gravar, a origem confiável (o app é sempre o desktop aqui).
fn dono_que_grava(m: &Motor, p: &Pedido) -> Result<(), Resposta> {
    dono(m, p)?;
    if !p.origem_confiavel() {
        return Err(mensagem(StatusCode::FORBIDDEN, NEGADO));
    }
    Ok(())
}

/// `await request.json().catch(() => ({}))` seguido de desestruturação: `null` lança (500).
fn corpo(p: &Pedido) -> Result<Value, Resposta> {
    match p.json().unwrap_or_else(|| json!({})) {
        Value::Null => Err(excecao()),
        v => Ok(v),
    }
}

// ------------------------------------------------------------------ perfil

fn atual(m: &Motor) -> Saida {
    perfis::GPU.detectar(|| Ok(koma::leitura::sessoes::sondar_gpu()));
    let v = perfis::desempenho_atual(
        &m.banco(),
        &perfis::GPU.estado(),
        ritmo::ritmo(),
        placas::cartoes_da_maquina(),
        &perfis::maquina(),
    );
    Ok(ok(&banco(v)?))
}

fn desempenho(m: &Motor, p: &Pedido) -> Saida {
    dono(m, p)?;
    Ok(sem_cache(atual(m)?))
}

fn salvar_desempenho(m: &Motor, p: &Pedido) -> Saida {
    dono_que_grava(m, p)?;
    let v = corpo(p)?;
    let falha = |e| match e {
        perfis::Falha::Invalido(t) => mensagem(StatusCode::BAD_REQUEST, t),
        perfis::Falha::Banco(_) => erro_interno(),
    };
    {
        let c = m.banco();
        if let Some(modo) = v.get("mode") {
            perfis::salvar_modo(&c, modo).map_err(falha)?;
        }
        let (uso, guarda) = (v.get("usage"), v.get("guard"));
        if uso.is_some() || guarda.is_some() {
            perfis::salvar_limite_de_uso(&c, uso, guarda).map_err(falha)?;
        }
    }
    atual(m)
}

// ------------------------------------------------------------------ etapas

fn etapas_da_pessoa(m: &Motor, p: &Pedido) -> Saida {
    let u = dono(m, p)?;
    let v = etapas::relatorio_etapas(&m.banco(), u.id).map_err(|_| excecao())?;
    Ok(sem_cache(ok(&v)))
}
