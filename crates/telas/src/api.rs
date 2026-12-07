//! Pedidos às rotas da casca, sempre sem cache.

use serde_json::Value;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Request, RequestCache, RequestInit, Response};

/// Faz o pedido e devolve o código e o corpo em JSON (`Null` quando não é JSON).
/// `Err` só quando nem houve resposta.
pub async fn pedir(metodo: &str, url: &str, corpo: Option<&Value>) -> Result<(u16, Value), ()> {
    let init = RequestInit::new();
    init.set_method(metodo);
    init.set_cache(RequestCache::NoStore);
    if let Some(c) = corpo {
        let h = web_sys::Headers::new().map_err(|_| ())?;
        h.set("Content-Type", "application/json").map_err(|_| ())?;
        init.set_headers(&h);
        init.set_body(&c.to_string().into());
    }
    responder(url, &init).await
}

async fn responder(url: &str, init: &RequestInit) -> Result<(u16, Value), ()> {
    let req = Request::new_with_str_and_init(url, init).map_err(|_| ())?;
    let janela = web_sys::window().ok_or(())?;
    let resp: Response = JsFuture::from(janela.fetch_with_request(&req))
        .await
        .map_err(|_| ())?
        .dyn_into()
        .map_err(|_| ())?;
    let texto = match resp.text() {
        Ok(p) => JsFuture::from(p).await.ok().and_then(|t| t.as_string()),
        Err(_) => None,
    };
    let json = texto
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    Ok((resp.status(), json))
}

pub async fn obter(url: &str) -> Result<(u16, Value), ()> {
    pedir("GET", url, None).await
}

/// Envia um arquivo no campo `file` de um formulário (POST).
pub async fn enviar_arquivo(
    url: &str,
    arquivo: &web_sys::Blob,
    nome: &str,
) -> Result<(u16, Value), ()> {
    let form = web_sys::FormData::new().map_err(|_| ())?;
    form.append_with_blob_and_filename("file", arquivo, nome)
        .map_err(|_| ())?;
    enviar_formulario(url, &form).await
}

/// Envia um formulário já montado (POST).
pub async fn enviar_formulario(url: &str, form: &web_sys::FormData) -> Result<(u16, Value), ()> {
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_cache(RequestCache::NoStore);
    init.set_body(form);
    responder(url, &init).await
}

/// Pergunta sim/não. No app, o `confirm` da página devolve uma promessa (a janela é nativa);
/// num navegador comum, devolve na hora.
pub async fn confirmar(pergunta: &str) -> bool {
    let Some(janela) = web_sys::window() else {
        return false;
    };
    let Ok(f) = js_sys::Reflect::get(&janela, &"confirm".into())
        .and_then(|f| f.dyn_into::<js_sys::Function>())
    else {
        return false;
    };
    let Ok(r) = f.call1(&janela, &pergunta.into()) else {
        return false;
    };
    let r = match r.dyn_into::<js_sys::Promise>() {
        Ok(p) => JsFuture::from(p).await.unwrap_or_default(),
        Err(v) => v,
    };
    r.as_bool().unwrap_or(false)
}

pub async fn esperar(ms: i32) {
    let p = js_sys::Promise::new(&mut |ok, _| {
        if let Some(j) = web_sys::window() {
            let _ = j.set_timeout_with_callback_and_timeout_and_arguments_0(&ok, ms);
        }
    });
    let _ = JsFuture::from(p).await;
}

/// Espera os dois pedidos ao mesmo tempo.
pub async fn juntos<A, B>(a: A, b: B) -> (A::Output, B::Output)
where
    A: std::future::Future,
    B: std::future::Future,
{
    let a = std::pin::pin!(a);
    let b = std::pin::pin!(b);
    let mut a = Some(a);
    let mut b = Some(b);
    let mut ra = None;
    let mut rb = None;
    std::future::poll_fn(move |cx| {
        use std::task::Poll;
        if let Some(f) = a.as_mut()
            && let Poll::Ready(v) = f.as_mut().poll(cx)
        {
            ra = Some(v);
            a = None;
        }
        if let Some(f) = b.as_mut()
            && let Poll::Ready(v) = f.as_mut().poll(cx)
        {
            rb = Some(v);
            b = None;
        }
        if ra.is_some() && rb.is_some() {
            Poll::Ready((ra.take().unwrap(), rb.take().unwrap()))
        } else {
            Poll::Pending
        }
    })
    .await
}
