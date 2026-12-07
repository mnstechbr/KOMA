//! Preferências e chaves: idioma, segundo plano, tradução (leitura, gravação e teste),
//! assinaturas, DeepL e OpenRouter.

use std::sync::Arc;

use hyper::{Method, StatusCode};
use koma::{assinaturas, chaves, configuracoes, kpassword};
use serde_json::{Value, json};

use super::{Motor, Pedido, Resposta, dono, erro_interno, mensagem, ok, sem_cache, sem_sessao};

/// A resposta do Rust, ou `None` quando a rota não é desta parte (ou falhou: vira 500).
pub fn atender(m: &Arc<Motor>, p: &Pedido) -> Option<Resposta> {
    let r = match (&p.metodo, p.caminho.as_str()) {
        (&Method::GET, "/api/local/language") => idioma(m, p),
        (&Method::PUT, "/api/local/language") => salvar_idioma(m, p),
        (&Method::GET, "/api/local/background") => segundo_plano(m, p),
        (&Method::PUT, "/api/local/background") => salvar_segundo_plano(m, p),
        (&Method::GET, "/api/local/adult") => adulto(m, p),
        (&Method::PUT, "/api/local/adult") => salvar_adulto(m, p),
        (&Method::GET, "/api/local/translation") => traducao(m, p),
        (&Method::PUT, "/api/local/translation") => salvar_traducao(m, p),
        (&Method::POST, "/api/local/translation/check") => verificar_kpassword(m, p),
        (&Method::GET, "/api/local/subscriptions") => assinaturas_estado(m, p),
        (&Method::POST, "/api/local/subscriptions") => conectar_assinatura(m, p),
        (&Method::GET, "/api/deepl") => deepl(m, p),
        (&Method::PUT, "/api/deepl") => salvar_deepl(m, p, chaves::DEEPL_API),
        (&Method::DELETE, "/api/deepl") => apagar_deepl(m, p),
        (&Method::GET, "/api/openrouter") => openrouter(m, p, chaves::OPENROUTER_API),
        (&Method::PUT, "/api/openrouter") => salvar_openrouter(m, p, chaves::OPENROUTER_API),
        (&Method::DELETE, "/api/openrouter") => apagar_openrouter(m, p),
        _ => return None,
    };
    Some(r.unwrap_or_else(|e| e))
}

type Saida = Result<Resposta, Resposta>;

fn banco<T>(r: rusqlite::Result<T>) -> Result<T, Resposta> {
    r.map_err(|_| erro_interno())
}

/// `requireAdmin` e, para gravar, a origem confiável (o app é sempre o desktop aqui).
fn dono_que_grava(m: &Motor, p: &Pedido, negado: &str) -> Result<(), Resposta> {
    dono(m, p)?;
    if !p.origem_confiavel() {
        return Err(mensagem(StatusCode::FORBIDDEN, negado));
    }
    Ok(())
}

/// `request.json().catch(() => ({}))`: corpo inválido vira objeto vazio.
fn corpo(p: &Pedido) -> Value {
    p.json().unwrap_or_else(|| json!({}))
}

/// Exceção não tratada na versão anterior do KOMA: 500 sem corpo.
fn excecao() -> Resposta {
    Resposta {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        corpo: Vec::new(),
        cab: Vec::new(),
    }
}

/// Corpo JSON `null`: a versão anterior do KOMA lê um campo dele e lança.
fn objeto_ou_500(p: &Pedido) -> Result<Value, Resposta> {
    let v = corpo(p);
    if v.is_null() {
        return Err(excecao());
    }
    Ok(v)
}

// ------------------------------------------------------------------ idioma

fn idioma(m: &Motor, p: &Pedido) -> Saida {
    dono(m, p)?;
    Ok(sem_cache(ok(&banco(configuracoes::idioma(&m.banco()))?)))
}

fn salvar_idioma(m: &Motor, p: &Pedido) -> Saida {
    dono_que_grava(m, p, "Ação não autorizada.")?;
    let v = match configuracoes::salvar_idioma(&mut m.banco(), &corpo(p)) {
        Ok(v) => v,
        Err(configuracoes::Falha::Invalido(t)) => {
            return Err(mensagem(StatusCode::BAD_REQUEST, t));
        }
        Err(configuracoes::Falha::Banco(_)) => return Err(erro_interno()),
    };
    let ui = v["ui"].as_str().unwrap_or_default();
    let mut r = ok(&v);
    r.cab.push((
        "set-cookie",
        cookie_idioma(ui, std::time::SystemTime::now()),
    ));
    Ok(r)
}

/// O cookie `koma-lang` como o Next escreve: dez anos, `Path=/`, `SameSite=lax`.
fn cookie_idioma(ui: &str, agora: std::time::SystemTime) -> String {
    const IDADE: u64 = 10 * 365 * 24 * 3600;
    let vence = agora + std::time::Duration::from_secs(IDADE);
    format!(
        "koma-lang={ui}; Path=/; Expires={}; Max-Age={IDADE}; SameSite=lax",
        data_http(vence)
    )
}

/// Data no formato de `Date.toUTCString()` (`Thu, 01 Jan 1970 00:00:00 GMT`).
fn data_http(t: std::time::SystemTime) -> String {
    let s = t
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()) as i64;
    let (dias, resto) = (s.div_euclid(86400), s.rem_euclid(86400));
    // Data civil a partir dos dias desde 1970 (algoritmo de Howard Hinnant).
    let z = dias + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dia = doy - (153 * mp + 2) / 5 + 1;
    let mes = if mp < 10 { mp + 3 } else { mp - 9 };
    let ano = yoe + era * 400 + i64::from(mes <= 2);
    const SEMANA: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MESES: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{}, {dia:02} {} {ano} {:02}:{:02}:{:02} GMT",
        SEMANA[dias.rem_euclid(7) as usize],
        MESES[(mes - 1) as usize],
        resto / 3600,
        resto % 3600 / 60,
        resto % 60
    )
}

// ----------------------------------------------------------- segundo plano

fn segundo_plano(m: &Motor, p: &Pedido) -> Saida {
    dono(m, p)?;
    let mut c = m.banco();
    let mut v = banco(configuracoes::segundo_plano(&c))?;
    if p.param("notices").as_deref() == Some("1") {
        v["notices"] = configuracoes::avisos(&mut c).map_err(|_| excecao())?;
    }
    Ok(sem_cache(ok(&v)))
}

fn salvar_segundo_plano(m: &Motor, p: &Pedido) -> Saida {
    dono_que_grava(m, p, "Ação não autorizada.")?;
    let v = objeto_ou_500(p)?;
    if !configuracoes::hora_aceita(&v) {
        return Err(mensagem(StatusCode::BAD_REQUEST, "Horário inválido."));
    }
    Ok(ok(&banco(configuracoes::salvar_segundo_plano(
        &mut m.banco(),
        &v,
    ))?))
}

// --------------------------------------------------------------------- +18

fn adulto(m: &Motor, p: &Pedido) -> Saida {
    dono(m, p)?;
    let ligado = banco(configuracoes::adulto(&m.banco()))?;
    Ok(sem_cache(ok(&json!({ "adult": ligado }))))
}

/// `PUT /api/local/adult` com `{adult: bool}`; a confirmação de idade fica na tela.
fn salvar_adulto(m: &Motor, p: &Pedido) -> Saida {
    dono_que_grava(m, p, "Alteração não autorizada.")?;
    let Some(ligado) = corpo(p).get("adult").and_then(Value::as_bool) else {
        return Err(mensagem(StatusCode::BAD_REQUEST, "Preferência inválida."));
    };
    Ok(sem_cache(ok(&banco(configuracoes::salvar_adulto(
        &m.banco(),
        ligado,
    ))?)))
}

// ---------------------------------------------------------------- tradução

fn traducao(m: &Motor, p: &Pedido) -> Saida {
    dono(m, p)?;
    let ajustes = banco(configuracoes::traducao(&m.banco()))?;
    Ok(sem_cache(ok(&json!({
        "desktop": true,
        "settings": ajustes,
        "bridge": kpassword::inspecionar(),
    }))))
}

/// `PUT /api/local/translation`: grava e fecha a sessão do cofre, que reabre com a nova
/// configuração na próxima chamada.
fn salvar_traducao(m: &Motor, p: &Pedido) -> Saida {
    dono_que_grava(m, p, "Alteração não autorizada.")?;
    if p.corpo.len() > 32000 {
        return Err(mensagem(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Configuração muito extensa.",
        ));
    }
    // `JSON.parse` lança no corpo inválido e cai no `catch` genérico.
    let Some(corpo) = p.json() else {
        return Err(mensagem(StatusCode::BAD_REQUEST, "Configuração inválida."));
    };
    let ajustes =
        configuracoes::salvar_traducao(&m.banco(), &corpo).map_err(|(status, texto)| {
            mensagem(
                StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
                &texto,
            )
        })?;
    koma::traducao::cofre::fechar();
    Ok(sem_cache(ok(&json!({ "settings": ajustes }))))
}

fn verificar_kpassword(m: &Motor, p: &Pedido) -> Saida {
    dono_que_grava(m, p, "Verificação não autorizada.")?;
    match kpassword::verificar() {
        Ok(v) => Ok(ok(&json!({ "bridge": v }))),
        Err((status, texto)) => Err(mensagem(
            StatusCode::from_u16(status).unwrap_or(StatusCode::SERVICE_UNAVAILABLE),
            &texto,
        )),
    }
}

// ------------------------------------------------------------- assinaturas

fn assinaturas_estado(m: &Motor, p: &Pedido) -> Saida {
    dono(m, p)?;
    Ok(sem_cache(ok(
        &json!({ "subscriptions": assinaturas::estado() }),
    )))
}

fn conectar_assinatura(m: &Motor, p: &Pedido) -> Saida {
    dono_que_grava(m, p, "Ação não autorizada.")?;
    let v = objeto_ou_500(p)?;
    let id = v.get("id").and_then(Value::as_str).unwrap_or_default();
    if !assinaturas::conectar(id) {
        return Err(mensagem(
            StatusCode::BAD_REQUEST,
            "Assinatura desconhecida.",
        ));
    }
    Ok(ok(&json!({ "started": true })))
}

// ------------------------------------------------------------------- chaves

/// `owner(request)` das rotas de chave: a origem só é conferida em quem grava (`com_origem`).
fn dono_da_chave(m: &Motor, p: &Pedido, com_origem: bool) -> Result<(), Resposta> {
    if com_origem && !p.origem_confiavel() {
        return Err(mensagem(StatusCode::FORBIDDEN, "Origem não autorizada."));
    }
    let token = p.token().ok_or_else(sem_sessao)?;
    let u = match koma::sessao::usuario(&m.banco(), &token) {
        Ok(Some(u)) => u,
        Ok(None) => return Err(sem_sessao()),
        Err(_) => return Err(erro_interno()),
    };
    if u.role != 4 {
        return Err(mensagem(StatusCode::FORBIDDEN, "Acesso negado."));
    }
    Ok(())
}

/// `apiKey` do corpo, aparada como no JS; o que não é texto vira vazio.
fn chave_do_corpo(p: &Pedido) -> Result<String, Resposta> {
    let v = objeto_ou_500(p)?;
    Ok(v.get("apiKey")
        .and_then(Value::as_str)
        .map(|s| chaves::trim_js(s).to_string())
        .unwrap_or_default())
}

fn deepl(m: &Motor, p: &Pedido) -> Saida {
    dono_da_chave(m, p, false)?;
    let chave = banco(chaves::chave_deepl(&m.banco(), &m.cofre))?;
    // O banco fica livre enquanto o DeepL responde.
    let uso = chaves::uso_deepl(chaves::DEEPL_API, &chave);
    Ok(sem_cache(ok(&json!({
        "hasApiKey": !chave.is_empty(),
        "isValid": uso.is_some(),
        "usage": uso,
    }))))
}

fn salvar_deepl(m: &Motor, p: &Pedido, base: &str) -> Saida {
    dono_da_chave(m, p, true)?;
    let chave = chave_do_corpo(p)?;
    if chave.is_empty() || chave.encode_utf16().count() > 200 {
        return Err(mensagem(
            StatusCode::BAD_REQUEST,
            "Informe a chave do DeepL API Free.",
        ));
    }
    if !chave.ends_with(":fx") {
        return Err(mensagem(
            StatusCode::BAD_REQUEST,
            "Essa não é uma chave do plano gratuito. A chave do DeepL API Free termina em :fx.",
        ));
    }
    let Some(uso) = chaves::uso_deepl(base, &chave) else {
        return Err(mensagem(
            StatusCode::UNAUTHORIZED,
            "O DeepL não aceitou essa chave.",
        ));
    };
    banco(chaves::salvar_deepl(&mut m.banco(), &m.cofre, &chave))?;
    Ok(ok(&json!({
        "message": "Chave do DeepL salva.", "hasApiKey": true, "isValid": true, "usage": uso,
    })))
}

fn apagar_deepl(m: &Motor, p: &Pedido) -> Saida {
    dono_da_chave(m, p, true)?;
    banco(chaves::apagar_deepl(&mut m.banco()))?;
    Ok(ok(&json!({
        "message": "Chave do DeepL removida.", "hasApiKey": false, "isValid": false, "usage": null,
    })))
}

fn openrouter(m: &Motor, p: &Pedido, base: &str) -> Saida {
    dono_da_chave(m, p, false)?;
    let chave = banco(chaves::chave_openrouter(&mut m.banco(), &m.cofre))?;
    let valida = !chave.is_empty() && chaves::openrouter_valida(base, &chave);
    Ok(ok(
        &json!({ "hasApiKey": !chave.is_empty(), "isValid": valida }),
    ))
}

fn salvar_openrouter(m: &Motor, p: &Pedido, base: &str) -> Saida {
    dono_da_chave(m, p, true)?;
    let chave = chave_do_corpo(p)?;
    if chave.is_empty() {
        return Err(mensagem(
            StatusCode::BAD_REQUEST,
            "Informe a chave do OpenRouter.",
        ));
    }
    if !chaves::openrouter_valida(base, &chave) {
        return Err(mensagem(
            StatusCode::UNAUTHORIZED,
            "O OpenRouter não aceitou essa chave.",
        ));
    }
    banco(chaves::salvar_openrouter(&mut m.banco(), &m.cofre, &chave))?;
    Ok(ok(&json!({
        "message": "Chave do OpenRouter salva.", "hasApiKey": true, "isValid": true,
    })))
}

fn apagar_openrouter(m: &Motor, p: &Pedido) -> Saida {
    dono_da_chave(m, p, true)?;
    banco(chaves::apagar_openrouter(&mut m.banco()))?;
    Ok(ok(&json!({
        "message": "Chave do OpenRouter removida.", "hasApiKey": false, "isValid": false,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use hyper::header::HeaderMap;

    #[test]
    fn data_como_o_js() {
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(0);
        assert_eq!(data_http(t), "Thu, 01 Jan 1970 00:00:00 GMT");
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_098_224_000 + 3723);
        assert_eq!(data_http(t), "Sat, 28 Jun 2036 01:02:03 GMT");
        assert_eq!(
            cookie_idioma("en", std::time::UNIX_EPOCH),
            "koma-lang=en; Path=/; Expires=Sun, 30 Dec 1979 00:00:00 GMT; Max-Age=315360000; SameSite=lax"
        );
    }

    fn pedido(metodo: Method, caminho: &str) -> Pedido {
        Pedido {
            metodo,
            caminho: caminho.into(),
            consulta: String::new(),
            cab: HeaderMap::new(),
            corpo: Bytes::new(),
        }
    }

    #[test]
    fn so_caminhos_exatos() {
        let d = std::env::temp_dir().join(format!("koma-rotas-config-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(include_str!("../../../crates/koma/testes/esquema-30.sql"))
            .unwrap();
        let m = Arc::new(Motor {
            banco: std::sync::Mutex::new(c),
            cofre: koma::segredos::Cofre::abrir(&d).unwrap(),
            tradutor: Arc::new(koma::traducao::Tradutor::novo(
                &d,
                Arc::new(koma::traducao::Provedores::novo(&d)),
            )),
            dados: d.clone(),
        });
        for (metodo, caminho) in [
            (Method::GET, "/api/local/backgroundx"),
            (Method::GET, "/api/local/translation/check"),
            (Method::PATCH, "/api/deepl"),
            (Method::GET, "/api/deepl/"),
        ] {
            assert!(atender(&m, &pedido(metodo, caminho)).is_none(), "{caminho}");
        }
        let r = atender(&m, &pedido(Method::GET, "/api/deepl")).unwrap();
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
        let r = atender(&m, &pedido(Method::PUT, "/api/openrouter")).unwrap();
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        assert_eq!(
            String::from_utf8(r.corpo).unwrap(),
            r#"{"message":"Origem não autorizada."}"#
        );
        drop(m);
        let _ = std::fs::remove_dir_all(&d);
    }
}
