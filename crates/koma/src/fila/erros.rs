//! O que fazer quando a preparação falha: o `catch` de `prepare` no modo de tradução, a espera
//! do tradutor (`translation_cooldown`) e os códigos que mandam a página para revisão.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;

use crate::banco::agora_ms;
use crate::configuracoes;
use crate::fontes::downloads::{estado_secao, estagio, estagio_cap};
use crate::traducao::ErroTraducao;

/// Códigos que mandam as páginas do lote para revisão em vez de derrubar o capítulo.
pub const REVISAO: [&str; 4] = [
    "ocr_uncertain",
    "manual_review_required",
    "invalid_response",
    "incomplete_response",
];

/// Códigos que bloqueiam a fila até alguém mexer nas preferências ou a cota voltar.
const BLOQUEIO: [&str; 15] = [
    "bridge_unavailable",
    "bridge_timeout",
    "consent_required",
    "not_configured",
    "settings_changed",
    "user_denied",
    "approval_expired",
    "session_expired",
    "permission_revoked",
    "key_not_found",
    "credential_ambiguous",
    "quota_exceeded",
    "bridge_busy",
    "provider_http_error",
    "unsupported_operation",
];

/// Falhas passageiras do provedor: o capítulo volta sozinho para a fila.
const AUTOMATICO: [&str; 3] = [
    "provider_unavailable",
    "provider_failed",
    "translation_busy",
];

/// Só voltam quando a pessoa age (espera "para sempre", `Number.MAX_SAFE_INTEGER`).
const MANUAIS: [&str; 4] = [
    "user_denied",
    "permission_revoked",
    "provider_http_error",
    "unsupported_operation",
];

/// O que derruba a preparação.
#[derive(Debug)]
pub enum Erro {
    Traducao(ErroTraducao),
    /// Cancelada ou obra pausada (o `SourceError` `paused` do `guard`).
    Pausado,
    /// Banco, disco, OCR ou imagem: vira a mensagem genérica.
    Outro,
}

impl From<ErroTraducao> for Erro {
    fn from(e: ErroTraducao) -> Self {
        Erro::Traducao(e)
    }
}
impl From<rusqlite::Error> for Erro {
    fn from(_: rusqlite::Error) -> Self {
        Erro::Outro
    }
}
impl From<std::io::Error> for Erro {
    fn from(_: std::io::Error) -> Self {
        Erro::Outro
    }
}
impl From<crate::leitura::ErroLeitura> for Erro {
    fn from(_: crate::leitura::ErroLeitura) -> Self {
        Erro::Outro
    }
}

/// `repository.cooldown()`: `(retryAt, code, message)` enquanto o tradutor pede espera.
pub fn espera(c: &Connection) -> rusqlite::Result<Option<(i64, String, String)>> {
    c.query_row(
        "SELECT retry_after,code,message FROM translation_cooldown WHERE id=1 AND retry_after>?",
        [agora_ms()],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
}

/// `repository.deferTranslation(code, message)`: a cota do cofre é por hora; o resto, um minuto.
pub fn adiar_traducao(c: &Connection, codigo: &str, mensagem: &str) -> rusqlite::Result<i64> {
    let ate = if MANUAIS.contains(&codigo) {
        9_007_199_254_740_991
    } else {
        agora_ms()
            + if codigo == "quota_exceeded" {
                3_600_000
            } else {
                60_000
            }
    };
    c.execute(
        "INSERT INTO translation_cooldown VALUES(1,?,?,?) ON CONFLICT(id) DO UPDATE SET retry_after=excluded.retry_after,code=excluded.code,message=excluded.message",
        params![ate, codigo, mensagem],
    )?;
    Ok(ate)
}

/// `translationSettings().enabled`: a tradução foi ativada nas preferências.
pub fn autorizada(c: &Connection) -> rusqlite::Result<bool> {
    Ok(configuracoes::traducao(c)?["enabled"] == json!(true))
}

/// O `catch` de `prepare(chapter, signal)` no modo de tradução.
pub fn falhou(
    c: &Connection,
    capitulo: i64,
    obra: i64,
    secao: Option<i64>,
    cancelado: bool,
    erro: &Erro,
) -> rusqlite::Result<()> {
    if let Some(s) = secao {
        estado_secao(c, s, "partial")?;
    }
    if cancelado || matches!(erro, Erro::Pausado) {
        return estagio_cap(c, capitulo, "queued", "", 0);
    }
    let traducao = match erro {
        Erro::Traducao(e) => Some(e),
        _ => None,
    };
    let mensagem = traducao
        .map(|e| e.mensagem.as_str())
        .filter(|m| !m.is_empty())
        .unwrap_or(
            "Não foi possível preparar o capítulo. Os arquivos e etapas concluídas foram preservados.",
        );
    let bloqueado = traducao.is_some_and(|e| BLOQUEIO.contains(&e.codigo.as_str()));
    let automatico = traducao.is_some_and(|e| AUTOMATICO.contains(&e.codigo.as_str()));
    c.execute(
        "UPDATE work_chapters SET attempts=attempts+1 WHERE id=?",
        [capitulo],
    )?;
    let depois = match traducao {
        Some(e) if bloqueado || automatico => adiar_traducao(c, &e.codigo, mensagem)?,
        _ => 0,
    };
    let estado = if bloqueado {
        "blocked"
    } else if automatico {
        "queued"
    } else {
        "error"
    };
    estagio_cap(c, capitulo, estado, mensagem, depois)?;
    estagio(
        c,
        obra,
        if bloqueado { "blocked" } else { "error" },
        mensagem,
    )
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::banco::teste;

    fn base() -> Connection {
        let c = teste::banco();
        c.execute_batch(
            "INSERT INTO users(id,name,email,password_hash,created_at,updated_at) VALUES (1,'u','u@x','h','t','t');
             INSERT INTO works(id,user_id,source,source_id,title,metadata_json,created_at,updated_at) VALUES (1,1,'s','x','Obra','{}','t','t');
             INSERT INTO work_chapters(id,work_id,chapter_key,source_id,title,language,position,page_count,attempts,created_at,updated_at) VALUES (1,1,'k','x','t','en',1,1,0,'t','t');",
        )
        .unwrap();
        c
    }

    fn estado(c: &Connection) -> (String, String, i64, i64, String) {
        c.query_row(
            "SELECT c.state,c.message,c.retry_after,c.attempts,w.stage FROM work_chapters c JOIN works w ON w.id=c.work_id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap()
    }

    fn traducao(codigo: &str) -> Erro {
        Erro::Traducao(ErroTraducao::novo(codigo, "falhou", 500))
    }

    #[test]
    fn cada_ramo_do_catch() {
        let c = base();
        // Pausado: volta para a fila sem contar tentativa.
        falhou(&c, 1, 1, None, false, &Erro::Pausado).unwrap();
        assert_eq!(
            estado(&c),
            ("queued".into(), "".into(), 0, 0, "discovering".into())
        );
        falhou(&c, 1, 1, None, true, &Erro::Outro).unwrap();
        assert_eq!(estado(&c).3, 0);

        // Outro erro: mensagem genérica, sem nova tentativa.
        falhou(&c, 1, 1, None, false, &Erro::Outro).unwrap();
        let e = estado(&c);
        assert_eq!(
            (e.0.as_str(), e.2, e.3, e.4.as_str()),
            ("error", 0, 1, "error")
        );
        assert!(e.1.starts_with("Não foi possível preparar"));
        assert!(espera(&c).unwrap().is_none());

        // Passageiro: volta em um minuto e a fila inteira espera.
        let antes = agora_ms();
        falhou(&c, 1, 1, None, false, &traducao("provider_failed")).unwrap();
        let e = estado(&c);
        assert_eq!(
            (e.0.as_str(), e.1.as_str(), e.4.as_str()),
            ("queued", "falhou", "error")
        );
        assert!(e.2 >= antes + 60_000 && e.2 < antes + 70_000);
        assert_eq!(espera(&c).unwrap().unwrap().1, "provider_failed");

        // Cota: bloqueia por uma hora.
        falhou(&c, 1, 1, None, false, &traducao("quota_exceeded")).unwrap();
        let e = estado(&c);
        assert_eq!((e.0.as_str(), e.4.as_str()), ("blocked", "blocked"));
        assert!(e.2 >= antes + 3_600_000 && e.2 < antes + 3_700_000);

        // Recusa da pessoa: só volta quando ela agir.
        falhou(&c, 1, 1, None, false, &traducao("user_denied")).unwrap();
        assert_eq!(estado(&c).2, 9_007_199_254_740_991);
        assert_eq!(estado(&c).3, 4);

        // Erro de tradução fora das listas: erro comum, sem espera nova.
        c.execute("DELETE FROM translation_cooldown", []).unwrap();
        falhou(&c, 1, 1, None, false, &traducao("unsupported_language")).unwrap();
        assert_eq!(estado(&c).0, "error");
        assert!(espera(&c).unwrap().is_none());
    }

    #[test]
    fn autorizada_segue_as_preferencias() {
        let c = base();
        // O padrão vem ligado; desligada nas preferências, não.
        assert!(autorizada(&c).unwrap());
        let mut t = configuracoes::traducao_padrao();
        t["enabled"] = false.into();
        configuracoes::salvar_traducao(&c, &t).unwrap();
        assert!(!autorizada(&c).unwrap());
    }
}
