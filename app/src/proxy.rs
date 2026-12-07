//! O endereço que as telas usam: `/api/` vai às rotas; o resto são os arquivos das telas (D-024).

use std::convert::Infallible;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited, combinators::BoxBody};
use hyper::body::Incoming;
use hyper::header::{HeaderName, HeaderValue};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto;

use crate::rotas::{self, Motor, Pedido};

/// Maior corpo lido para uma rota (o estado do balão chega antes de ser enxugado).
const MAIOR_CORPO: usize = 64 << 20;
/// Importar um capítulo manda todas as imagens de uma vez: o mesmo teto da versão anterior do KOMA (`2gb`).
const MAIOR_IMPORTACAO: usize = 2 << 30;

type Corpo = BoxBody<Bytes, hyper::Error>;

fn cheio(b: impl Into<Bytes>) -> Corpo {
    Full::new(b.into()).map_err(|n| match n {}).boxed()
}

fn erro(status: StatusCode, texto: &'static str) -> Response<Corpo> {
    let mut r = Response::new(cheio(texto));
    *r.status_mut() = status;
    rotas::cabecalhos_de_seguranca(r.headers_mut());
    r
}

fn resposta(r: rotas::Resposta) -> Response<Corpo> {
    let mut saida = Response::new(cheio(r.corpo));
    *saida.status_mut() = r.status;
    let cab = saida.headers_mut();
    for (n, v) in r.cab {
        if let Ok(v) = HeaderValue::from_str(&v) {
            cab.insert(HeaderName::from_static(n), v);
        }
    }
    rotas::cabecalhos_de_seguranca(cab);
    saida
}

async fn atender(
    motor: &Arc<Motor>,
    telas: &Arc<PathBuf>,
    req: Request<Incoming>,
) -> Response<Corpo> {
    let caminho = req.uri().path().to_string();
    let (partes, corpo) = req.into_parts();
    if let Some(r) = rotas::guarda_global(&partes.method, &caminho, &partes.headers) {
        return resposta(r);
    }
    if !rotas::talvez_rust(&caminho) {
        let pedido = Pedido {
            metodo: partes.method.clone(),
            caminho,
            consulta: String::new(),
            cab: partes.headers.clone(),
            corpo: Bytes::new(),
        };
        let (m, t) = (motor.clone(), telas.clone());
        return match tokio::task::spawn_blocking(move || crate::telas::servir(&m, &t, &pedido))
            .await
        {
            Ok(r) => resposta(r),
            Err(_) => resposta(rotas::erro_interno()),
        };
    }
    let importacao = partes.method == hyper::Method::POST && caminho == "/api/sections";
    // A importação aceita até 2 GiB: a sessão é conferida antes de guardar o corpo.
    if importacao {
        let (m, p) = (
            motor.clone(),
            Pedido {
                metodo: partes.method.clone(),
                caminho: caminho.clone(),
                consulta: String::new(),
                cab: partes.headers.clone(),
                corpo: Bytes::new(),
            },
        );
        if let Ok(Err(r)) = tokio::task::spawn_blocking(move || rotas::usuario(&m, &p)).await {
            return resposta(r);
        }
    }
    let teto = if importacao {
        MAIOR_IMPORTACAO
    } else {
        MAIOR_CORPO
    };
    let Ok(corpo) = Limited::new(corpo, teto)
        .collect()
        .await
        .map(|c| c.to_bytes())
    else {
        return erro(StatusCode::PAYLOAD_TOO_LARGE, "pedido grande demais");
    };
    let pedido = Pedido {
        metodo: partes.method.clone(),
        caminho,
        consulta: partes.uri.query().unwrap_or("").to_string(),
        cab: partes.headers.clone(),
        corpo: corpo.clone(),
    };
    let m = motor.clone();
    match tokio::task::spawn_blocking(move || rotas::despachar(&m, &pedido)).await {
        Ok(Some(r)) => resposta(r),
        Ok(None) => resposta(rotas::mensagem(
            StatusCode::NOT_FOUND,
            "Rota não encontrada.",
        )),
        Err(_) => resposta(rotas::erro_interno()),
    }
}

/// Recebe na porta da frente.
pub async fn servir(frente: TcpListener, motor: Arc<Motor>, telas: PathBuf) {
    frente.set_nonblocking(true).expect("porta da frente");
    let frente = tokio::net::TcpListener::from_std(frente).expect("porta da frente");
    let telas = Arc::new(telas);
    loop {
        let Ok((conexao, _)) = frente.accept().await else {
            // Falha de aceitar (como limite de arquivos abertos) não vira laço que trava o processador.
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let (motor, telas) = (motor.clone(), telas.clone());
        tokio::spawn(async move {
            let servico = service_fn(move |req: Request<Incoming>| {
                let (motor, telas) = (motor.clone(), telas.clone());
                async move { Ok::<_, Infallible>(atender(&motor, &telas, req).await) }
            });
            let _ = auto::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(conexao), servico)
                .await;
        });
    }
}
