//! Preferências → Armazenamento (`app/api/local/storage/route.ts`): onde ficam os capítulos
//! prontos, a conexão das contas e o dispositivo externo.

use std::sync::Arc;

use hyper::{Method, StatusCode};
use koma::armazenamento::{self as arm, disco, nuvem, rclone};
use serde_json::{Value, json};

use super::{Motor, Pedido, Resposta, dono, erro_interno, mensagem, ok, sem_cache};

/// A resposta do Rust, ou `None` quando a rota não é desta parte.
pub fn atender(m: &Arc<Motor>, p: &Pedido) -> Option<Resposta> {
    if p.caminho != "/api/local/storage" {
        return None;
    }
    let r = match p.metodo {
        Method::GET => dono(m, p).and_then(|_| foto(m)).map(sem_cache),
        Method::PUT => guarda(m, p).and_then(|_| trocar(m, p)),
        Method::POST => guarda(m, p).and_then(|_| acao(m, p)),
        _ => return None,
    };
    Some(r.unwrap_or_else(|e| e))
}

/// `requireAdmin` e `isTrustedOrigin`.
fn guarda(m: &Motor, p: &Pedido) -> Result<(), Resposta> {
    dono(m, p)?;
    if !p.origem_confiavel() {
        return Err(mensagem(StatusCode::FORBIDDEN, "Ação não autorizada."));
    }
    Ok(())
}

fn conflito(texto: &str) -> Resposta {
    mensagem(StatusCode::CONFLICT, texto)
}

/// `snapshot()`.
fn foto(m: &Motor) -> Result<Resposta, Resposta> {
    let a = arm::ler(&m.banco());
    let instalado = rclone::instalado(&m.dados);
    let do_koma = rclone::remotos(&m.dados, "gdrive");
    let do_usuario: Vec<String> = if instalado["installed"] == true {
        rclone::remotos(&m.dados, "rclone")
            .into_iter()
            .filter(|n| !matches!(n.as_str(), "koma-gdrive:" | "koma-onedrive:"))
            .collect()
    } else {
        Vec::new()
    };
    let conectado = |p: &str| {
        let nome = format!("{}:", rclone::remoto_do_koma(p).unwrap_or_default());
        do_koma.contains(&nome) && rclone::pronto(&m.dados, p)
    };
    let (gdrive, onedrive) = (conectado("gdrive"), conectado("onedrive"));
    let ponto = (a.provedor == "disk").then(|| disco::achar(&a)).flatten();
    let ativo = match a.provedor.as_str() {
        "local" => false,
        "disk" => ponto.is_some(),
        "rclone" => do_usuario.contains(&a.remoto),
        "gdrive" => gdrive,
        _ => onedrive,
    };
    let espaco = match (&ponto, ativo) {
        (_, false) => Value::Null,
        (Some(p), _) => disco::espaco(p).unwrap_or(Value::Null),
        (None, _) => rclone::espaco_da_conta(&m.dados, &a),
    };
    let status = nuvem::status(&m.banco()).map_err(|_| erro_interno())?;
    Ok(ok(&json!({
        "settings": a.json(),
        "rclone": instalado,
        "connected": { "gdrive": gdrive, "onedrive": onedrive },
        "connecting": { "gdrive": rclone::conexao("gdrive"), "onedrive": rclone::conexao("onedrive") },
        "userRemotes": do_usuario,
        "active": ativo,
        "disk": { "mount": ponto.map(|p| p.to_string_lossy().into_owned()), "choices": disco::listar(&a.pasta) },
        "status": status,
        "space": espaco,
    })))
}

fn guardados(m: &Motor) -> Result<i64, Resposta> {
    m.banco()
        .query_row(
            "SELECT COUNT(*) FROM work_chapter_cloud WHERE evicted=1",
            [],
            |r| r.get(0),
        )
        .map_err(|_| erro_interno())
}

/// `PUT`: valida, confere a conta ou o dispositivo e grava.
fn trocar(m: &Motor, p: &Pedido) -> Result<Resposta, Resposta> {
    let antes = arm::ler(&m.banco()).json();
    let mut novo = antes.clone();
    if let (Some(Value::Object(corpo)), Value::Object(n)) = (p.json(), &mut novo) {
        n.extend(corpo);
    }
    let mudou = ["provider", "remote", "folder", "diskId"]
        .iter()
        .any(|k| novo.get(k) != antes.get(k));
    if mudou {
        // Capítulos que só existem na nuvem antiga precisam voltar antes da troca.
        let n = guardados(m)?;
        if n > 0 {
            return Err(conflito(&format!(
                "Há {n} capítulo(s) guardados só na nuvem atual. Use \"Trazer tudo para o computador\" antes de trocar."
            )));
        }
    }
    let provedor = novo["provider"].as_str().unwrap_or("");
    if matches!(provedor, "gdrive" | "onedrive") && !rclone::pronto(&m.dados, provedor) {
        return Err(conflito(
            "Conecte a conta antes de escolher onde guardar os capítulos.",
        ));
    }
    let invalido = |e: &str| mensagem(StatusCode::BAD_REQUEST, e);
    let a = arm::validar(&novo).map_err(invalido)?;
    if a.provedor == "disk" {
        disco::esquecer();
        if disco::achar(&a).is_none() {
            return Err(conflito("Conecte o dispositivo externo antes de salvar."));
        }
    }
    {
        let c = m.banco();
        arm::salvar(&c, &a).map_err(|_| erro_interno())?;
        if mudou {
            c.execute("DELETE FROM work_chapter_cloud", [])
                .map_err(|_| erro_interno())?;
        }
    }
    nuvem::tentar_de_novo();
    foto(m)
}

/// `POST`: as ações da tela.
fn acao(m: &Motor, p: &Pedido) -> Result<Resposta, Resposta> {
    // `request.json().catch(() => ({}))`; um `null` quebra a desestruturação (500 sem corpo).
    let corpo = p.json().unwrap_or_else(|| json!({}));
    if corpo.is_null() {
        return Err(Resposta {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            corpo: Vec::new(),
            cab: Vec::new(),
        });
    }
    let campo = |k: &str| corpo.get(k).and_then(Value::as_str);
    let iniciado = || ok(&json!({ "started": true }));
    match (campo("action"), campo("provider")) {
        (Some("disk-setup"), _) => {
            let pasta = arm::ler(&m.banco()).pasta;
            let Some(caminho) =
                campo("path").filter(|c| disco::listar(&pasta).iter().any(|d| d["path"] == *c))
            else {
                return Err(mensagem(
                    StatusCode::BAD_REQUEST,
                    "Escolha um dispositivo conectado da lista.",
                ));
            };
            disco::preparar(&m.dados, caminho, &pasta)
                .map(|v| ok(&v))
                .map_err(conflito)
        }
        (Some("connect"), Some(prov @ ("gdrive" | "onedrive"))) => {
            rclone::conectar(&m.dados, prov);
            Ok(iniciado())
        }
        (Some("disconnect"), Some(prov @ ("gdrive" | "onedrive"))) => {
            if arm::ler(&m.banco()).provedor == prov {
                return Err(conflito(
                    "Escolha outro local de armazenamento antes de desconectar esta conta.",
                ));
            }
            rclone::desconectar(&m.dados, prov);
            Ok(iniciado())
        }
        (Some("sync"), _) => {
            nuvem::tentar_de_novo();
            Ok(iniciado())
        }
        (Some("restore-all"), _) => trazer_tudo(m),
        _ => Err(mensagem(StatusCode::BAD_REQUEST, "Ação desconhecida.")),
    }
}

/// `restore-all`: volta ao modo com cópia no computador e baixa um por vez em segundo plano.
fn trazer_tudo(m: &Motor) -> Result<Resposta, Resposta> {
    let ids: Vec<i64> = {
        let c = m.banco();
        let mut a = arm::ler(&c);
        if a.provedor == "disk" && disco::achar(&a).is_none() {
            return Err(conflito(
                "Conecte o dispositivo externo para trazer os capítulos de volta.",
            ));
        }
        // Senão a limpeza apagaria tudo de novo.
        a.modo = "mirror".into();
        arm::salvar(&c, &a).map_err(|_| erro_interno())?;
        c.prepare("SELECT chapter_id FROM work_chapter_cloud WHERE evicted=1")
            .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
            .map_err(|_| erro_interno())?
    };
    let n = ids.len();
    let dados = m.dados.clone();
    std::thread::spawn(move || {
        let Ok(c) = koma::banco::abrir(&dados) else {
            return;
        };
        let rodar = nuvem::executor_padrao(&dados);
        for id in ids {
            let _ = nuvem::garantir_local(&c, id, &rodar);
        }
    });
    Ok(ok(&json!({ "started": true, "chapters": n })))
}
