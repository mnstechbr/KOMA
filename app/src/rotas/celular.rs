//! A visão do celular: `/api/local/mobile` (GET/PUT) e o servidor que a casca liga e desliga
//! conforme esses ajustes (`syncMobile` de `desktop/main.cjs`).

use std::net::SocketAddr;
use std::sync::Arc;

use hyper::{Method, StatusCode};
use koma::celular::{self, servidor};
use serde_json::{Value, json};

use super::{Motor, Pedido, Resposta, dono, mensagem, ok, sem_cache};

/// Exceção não tratada na versão anterior do KOMA: 500 sem corpo.
fn excecao() -> Resposta {
    Resposta {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        corpo: Vec::new(),
        cab: Vec::new(),
    }
}

/// `GET` e `PUT` de `app/api/local/mobile/route.ts`.
pub fn atender(m: &Arc<Motor>, p: &Pedido) -> Option<Resposta> {
    if p.caminho != "/api/local/mobile" {
        return None;
    }
    let r = match p.metodo {
        Method::GET => ver(m, p),
        Method::PUT => mudar(m, p),
        _ => return None,
    };
    Some(r.unwrap_or_else(|e| e))
}

fn ver(m: &Motor, p: &Pedido) -> Result<Resposta, Resposta> {
    dono(m, p)?;
    let a = celular::ajustes(&m.banco()).map_err(|_| excecao())?;
    Ok(sem_cache(ok(&celular::visao(&a))))
}

fn mudar(m: &Motor, p: &Pedido) -> Result<Resposta, Resposta> {
    dono(m, p)?;
    if !p.origem_confiavel() {
        return Err(mensagem(StatusCode::FORBIDDEN, "Ação não autorizada."));
    }
    let corpo = match p.json().unwrap_or_else(|| json!({})) {
        Value::Null => return Err(excecao()),
        v => v,
    };
    let ativo = corpo["enabled"].as_bool();
    let renovar = corpo["renew"] == Value::Bool(true);
    let a = celular::mudar(&m.banco(), ativo, renovar).map_err(|_| excecao())?;
    Ok(ok(&celular::visao(&a)))
}

/// O servidor do celular ligado agora e a chave dos ajustes com que foi ligado.
#[derive(Default)]
pub struct Celular {
    servidor: Option<servidor::Servidor>,
    chave: String,
}

impl Celular {
    /// `syncMobile`: liga, desliga ou religa quando porta, token ou código mudam. Se falhar ao
    /// ligar, esquece a chave para tentar de novo na próxima volta.
    pub fn sincronizar(
        &mut self,
        ajustes: &Value,
        destino: SocketAddr,
        sessao: &str,
        idioma: &str,
    ) {
        let (porta, token, codigo) = (
            ajustes["port"].as_u64().unwrap_or(0),
            ajustes["token"].as_str().unwrap_or(""),
            ajustes["code"].as_str().unwrap_or(""),
        );
        let chave = if ajustes["enabled"] == Value::Bool(true) {
            format!("{porta}:{token}:{codigo}")
        } else {
            String::new()
        };
        if chave == self.chave {
            return;
        }
        self.servidor = None;
        self.chave = chave;
        if self.chave.is_empty() {
            return;
        }
        let cfg = servidor::Config {
            porta: u16::try_from(porta).unwrap_or(0),
            token: token.into(),
            codigo: codigo.into(),
            destino,
            sessao: sessao.into(),
            idioma: idioma.into(),
        };
        // A porta 0 escolheria uma qualquer; o celular precisa da guardada.
        match (cfg.porta != 0).then(|| servidor::iniciar(cfg)) {
            Some(Ok(s)) => self.servidor = Some(s),
            Some(Err(e)) => {
                eprintln!("[KOMA] celular: não deu para abrir a porta: {e}");
                self.chave.clear();
            }
            None => self.chave.clear(),
        }
    }
}
