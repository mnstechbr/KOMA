//! AniList: estado, conectar, desconectar, e o envio do maior capítulo lido.

use std::sync::Arc;

use hyper::{Method, StatusCode};
use koma::anilist as al;
use serde_json::{Value, json};

use super::{Motor, Pedido, Resposta, dono, erro_interno, mensagem, ok, sem_cache};

/// A resposta do Rust, ou `None` quando a rota não é desta parte.
pub fn atender(m: &Arc<Motor>, p: &Pedido) -> Option<Resposta> {
    if p.caminho != "/api/local/anilist" {
        return None;
    }
    match p.metodo {
        Method::GET => Some(match dono(m, p) {
            Ok(_) => estado(m).map_or_else(|r| r, sem_cache),
            Err(r) => r,
        }),
        Method::POST => {
            let corpo = p.json().unwrap_or_else(|| json!({}));
            Some(guarda(m, p).unwrap_or_else(|| conectar(m, p, &corpo)))
        }
        Method::DELETE => {
            Some(guarda(m, p).unwrap_or_else(|| {
                // Solta o banco antes de `estado`, que trava de novo.
                let feito = al::desconectar(&mut m.banco());
                match feito {
                    Ok(()) => estado(m).unwrap_or_else(|r| r),
                    Err(_) => erro_interno(),
                }
            }))
        }
        _ => None,
    }
}

/// `guard(request)` no desktop: dono, e origem confiável. `Some` é a recusa.
fn guarda(m: &Motor, p: &Pedido) -> Option<Resposta> {
    if let Err(r) = dono(m, p) {
        return Some(r);
    }
    (!p.origem_confiavel()).then(|| mensagem(StatusCode::FORBIDDEN, "Ação não autorizada."))
}

fn estado(m: &Motor) -> Result<Resposta, Resposta> {
    al::estado(&m.banco())
        .map(|v| ok(&v))
        .map_err(|_| erro_interno())
}

/// `clientId` e depois `token`, cada um só quando é texto; `sync: true` envia o progresso de
/// todas as obras (`synced` na resposta). Um erro vira 400 com a mensagem.
fn conectar(m: &Motor, p: &Pedido, corpo: &Value) -> Resposta {
    let feito = (|| -> Result<(), String> {
        if corpo.is_null() {
            // `body.clientId` com o corpo `null` quebra dentro do `try` do atual.
            return Err("Cannot read properties of null (reading 'clientId')".into());
        }
        if let Some(id) = corpo.get("clientId").and_then(Value::as_str) {
            al::salvar_cliente(&mut m.banco(), al::aparar(id))?;
        }
        if let Some(t) = corpo.get("token").and_then(Value::as_str) {
            let t = al::conferir_token(t)?;
            // A rede sem o banco travado.
            let nome = al::quem_e(al::API, &t)?;
            al::guardar_token(&mut m.banco(), &m.cofre, &t, nome)
                .map_err(|_| al::SEM_SALVAR.to_string())?;
        }
        Ok(())
    })();
    if let Err(e) = feito {
        return mensagem(StatusCode::BAD_REQUEST, &e);
    }
    if corpo.get("sync") != Some(&Value::Bool(true)) {
        return estado(m).unwrap_or_else(|r| r);
    }
    let Ok(u) = dono(m, p) else {
        return erro_interno();
    };
    let enviadas = al::sincronizar_tudo(&m.banco, &m.cofre, al::API, u.id);
    match al::estado(&m.banco()) {
        Ok(Value::Object(mut v)) => {
            v.insert("synced".into(), enviadas);
            ok(&Value::Object(v))
        }
        _ => erro_interno(),
    }
}

/// `void syncAniListWork(db, workId).catch(() => undefined)`: envia em segundo plano, sem segurar
/// quem chamou, e engole os erros. Chamado depois de marcar um capítulo como lido.
pub fn sincronizar_obra(m: &Arc<Motor>, obra: i64) {
    let m = Arc::clone(m);
    std::thread::spawn(move || {
        let _ = al::sincronizar_obra(&m.banco, &m.cofre, al::API, obra);
    });
}
