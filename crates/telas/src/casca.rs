//! A casca da página: trilho de navegação, fundo vivo e a tela do endereço aberto. As telas de
//! leitura ocupam a janela inteira, sem trilho nem fundo; as do celular (`/movel`) não usam a casca.

use leptos::prelude::*;

use crate::i18n::t;
use crate::icones as i;
use crate::rota::caminho;
use crate::ui::icone;

/// Leitura (obra ou importação avulsa) fica em tela cheia.
pub fn lendo(p: &str) -> bool {
    let s: Vec<&str> = p.split('/').collect();
    let numero = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
    match s[..] {
        ["", "inicio", "obras", id, "ler", ..] => numero(id),
        ["", "inicio", "secoes", id, ..] => numero(id),
        _ => false,
    }
}

fn numero(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn biblioteca_ativa(p: &str) -> bool {
    ["/inicio/secoes", "/inicio/importados", "/inicio/fontes"]
        .iter()
        .any(|x| p.starts_with(x))
        || p.strip_prefix("/inicio/obras/")
            .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
}

struct Item {
    href: &'static str,
    rotulo: &'static str,
    icone: (&'static str, &'static str),
    ativo: fn(&str) -> bool,
    adicionar: bool,
}

const NAVEGACAO: [Item; 4] = [
    Item {
        href: "/inicio/secoes",
        rotulo: "Biblioteca",
        icone: i::BOOK,
        ativo: biblioteca_ativa,
        adicionar: false,
    },
    Item {
        href: "/inicio/obras/nova",
        rotulo: "Adicionar",
        icone: i::PLUS,
        ativo: |p| p.starts_with("/inicio/obras/nova"),
        adicionar: true,
    },
    Item {
        href: "/inicio/fila-global",
        rotulo: "Processa\u{ad}mento",
        icone: i::LAYERS,
        ativo: |p| p.starts_with("/inicio/fila-global"),
        adicionar: false,
    },
    Item {
        href: "/inicio/preferencias",
        rotulo: "Preferên\u{ad}cias",
        icone: i::SETTINGS,
        ativo: |p| p.starts_with("/inicio/preferencias"),
        adicionar: false,
    },
];

/// Quem serve a página marca `<html data-sem-sessao>` quando o pedido chega sem a sessão local.
fn sem_sessao_marcada() -> bool {
    web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
        .is_some_and(|e| e.has_attribute("data-sem-sessao"))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tela {
    Biblioteca,
    NovaSecao,
    Secao(u64),
    Importados,
    Fontes,
    Fila,
    Preferencias,
    Sobre,
    Busca,
    Obra(u64),
    Leitura(u64, u64),
    Movel,
    MovelObra(u64),
    MovelLeitura(u64, u64),
}

fn rota(p: &str) -> Option<Tela> {
    let s: Vec<&str> = p.split('/').collect();
    Some(match s[..] {
        ["", "inicio", "secoes"] => Tela::Biblioteca,
        ["", "inicio", "secoes", "nova"] => Tela::NovaSecao,
        ["", "inicio", "secoes", id] => Tela::Secao(numero(id)?),
        ["", "inicio", "importados"] => Tela::Importados,
        ["", "inicio", "fontes"] => Tela::Fontes,
        ["", "inicio", "fila-global"] => Tela::Fila,
        ["", "inicio", "preferencias"] => Tela::Preferencias,
        ["", "inicio", "sobre"] => Tela::Sobre,
        ["", "inicio", "obras", "nova"] => Tela::Busca,
        ["", "inicio", "obras", id] => Tela::Obra(numero(id)?),
        ["", "inicio", "obras", id, "ler", cap] => Tela::Leitura(numero(id)?, numero(cap)?),
        ["", "movel"] => Tela::Movel,
        ["", "movel", "obra", id] => Tela::MovelObra(numero(id)?),
        ["", "movel", "ler", id, cap] => Tela::MovelLeitura(numero(id)?, numero(cap)?),
        _ => return None,
    })
}

fn ver(tela: Tela) -> AnyView {
    use crate::*;
    match tela {
        Tela::Biblioteca => biblioteca::biblioteca().into_any(),
        Tela::NovaSecao => nova::nova().into_any(),
        Tela::Secao(id) => leitor::leitor(id).into_any(),
        Tela::Importados => importados::importados().into_any(),
        Tela::Fontes => fontes::fontes().into_any(),
        Tela::Fila => fila::fila().into_any(),
        Tela::Preferencias => prefs::prefs().into_any(),
        Tela::Sobre => sobre::sobre().into_any(),
        Tela::Busca => busca::busca().into_any(),
        Tela::Obra(id) => obra::obra(id).into_any(),
        Tela::Leitura(id, cap) => leitor_obra::leitor_obra(id, cap).into_any(),
        Tela::Movel => movel::biblioteca().into_any(),
        Tela::MovelObra(id) => movel::obra(id).into_any(),
        Tela::MovelLeitura(id, cap) => movel::leitor(id, cap).into_any(),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Parte {
    SemSessao,
    Inicio,
    Movel,
    NaoAchou,
}

pub fn raiz() -> impl IntoView {
    let atual = Memo::new(move |_| caminho().get().trim_end_matches('/').to_string());
    let sem_sessao = sem_sessao_marcada();
    let parte = Memo::new(move |_| {
        let p = atual.get();
        if sem_sessao && (p == "/inicio" || p.starts_with("/inicio/")) || p == "/sem-sessao" {
            return Parte::SemSessao;
        }
        match rota(&p) {
            Some(Tela::Movel | Tela::MovelObra(_) | Tela::MovelLeitura(..)) => Parte::Movel,
            Some(_) => Parte::Inicio,
            None => Parte::NaoAchou,
        }
    });
    view! {
        {move || match parte.get() {
            Parte::SemSessao => pagina_sem_sessao().into_any(),
            Parte::Inicio => casca(atual).into_any(),
            Parte::Movel => (move || rota(&atual.get()).map(ver)).into_any(),
            Parte::NaoAchou => nao_achou().into_any(),
        }}
        {crate::aviso::avisos()}
    }
}

/// A casca fica montada entre uma tela e outra (o fundo vivo não recomeça); só a tela troca.
fn casca(atual: Memo<String>) -> impl IntoView {
    let leitura = Memo::new(move |_| lendo(&atual.get()));
    let trilho = move || {
        (!leitura.get()).then(|| {
            let links = NAVEGACAO
                .iter()
                .map(|n| {
                    let ativo = n.ativo;
                    let marcado = move || ativo(&atual.get()).then_some("page");
                    view! {
                        <a href=n.href aria-current=marcado class=n.adicionar.then_some("is-add")>
                            {icone(n.icone, 22, "", false)}
                            <span>{t(n.rotulo)}</span>
                        </a>
                    }
                })
                .collect_view();
            let sobre = move || atual.get().starts_with("/inicio/sobre").then_some("page");
            view! {
                {crate::fundo::fundo()}
                <aside class="koma-rail" aria-label=t("Navegação principal")>
                    <a href="/inicio/secoes" class="koma-wordmark" aria-label=t("KOMA, minha biblioteca")>
                        "KOMA"
                        <span aria-hidden="true"><b>"コ"</b><b>"マ"</b></span>
                    </a>
                    <nav>{links}</nav>
                    <div class="koma-rail-bottom">
                        <span class="koma-local-dot">{t("Neste computador")}</span>
                        <a href="/inicio/sobre" aria-current=sobre>
                            {icone(i::INFO, 20, "", false)}
                            <span>{t("Sobre")}</span>
                        </a>
                    </div>
                </aside>
            }
        })
    };
    view! {
        <div class=move || if leitura.get() { "koma-desktop is-reading" } else { "koma-desktop " }>
            <a href="#koma-content" class="koma-skip-link">{t("Ir para o conteúdo")}</a>
            {trilho}
            <div class="koma-main-column">
                <main id="koma-content" class="koma-content">
                    {move || {
                        let p = atual.get();
                        let leitura = lendo(&p);
                        rota(&p).map(|tela| view! {
                            <div class=(!leitura).then_some("koma-page-enter")>{ver(tela)}</div>
                        })
                    }}
                </main>
            </div>
        </div>
    }
}

fn pagina_sem_sessao() -> impl IntoView {
    view! {
        <main class="grid min-h-screen place-items-center p-6 text-center">
            {t("Abra o KOMA pelo aplicativo para acessar sua biblioteca.")}
        </main>
    }
}

fn nao_achou() -> impl IntoView {
    view! {
        <main class="grid min-h-screen place-items-center p-6">
            <div class="koma-box max-w-md space-y-4 text-center">
                <p class="koma-section-title">"404"</p>
                <h1 class="text-xl font-bold">{t("Página não encontrada")}</h1>
                <p class="text-sm text-muted-foreground">
                    {t("Esta página não existe no KOMA. Volte para a biblioteca e continue a leitura.")}
                </p>
                <a href="/inicio/secoes" class="koma-button">{t("Ir para a biblioteca")}</a>
            </div>
        </main>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leitura_ocupa_a_janela() {
        assert!(lendo("/inicio/secoes/12"));
        assert!(lendo("/inicio/obras/3/ler/9"));
        assert!(!lendo("/inicio/secoes/nova"));
        assert!(!lendo("/inicio/secoes"));
        assert!(!lendo("/inicio/obras/3"));
        assert!(biblioteca_ativa("/inicio/obras/3"));
        assert!(!biblioteca_ativa("/inicio/obras/nova"));
        assert_eq!(rota("/inicio/obras/3/ler/9"), Some(Tela::Leitura(3, 9)));
        assert_eq!(rota("/inicio/secoes/nova"), Some(Tela::NovaSecao));
        assert_eq!(rota("/movel/ler/1/2"), Some(Tela::MovelLeitura(1, 2)));
        assert_eq!(rota("/inicio/obras/x"), None);
        assert_eq!(rota("/inicio/nada"), None);
    }
}
