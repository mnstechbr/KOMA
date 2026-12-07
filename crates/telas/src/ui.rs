//! Peças visuais repetidas entre as telas: ícone com tamanho, capa, barra de pincel,
//! esqueletos de carregamento e as caixas de preferência.

use leptos::prelude::*;

use crate::i18n::{t, tv};
use crate::obras::Obra;

/// Ícone do Lucide no tamanho pedido; `cheio` pinta o miolo (coração marcado).
pub fn icone(
    icone: (&'static str, &'static str),
    tamanho: u32,
    cls: &'static str,
    cheio: bool,
) -> impl IntoView {
    let classe = if cls.is_empty() {
        format!("lucide lucide-{}", icone.0)
    } else {
        format!("lucide lucide-{} {cls}", icone.0)
    };
    view! {
        <svg xmlns="http://www.w3.org/2000/svg" width=tamanho height=tamanho viewBox="0 0 24 24"
            fill=if cheio { "currentColor" } else { "none" } stroke="currentColor" stroke-width="2"
            stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" class=classe
            inner_html=icone.1></svg>
    }
}

/// Imagem que ocupa a caixa inteira (a capa dentro do cartão).
pub const IMG_CHEIA: &str =
    "position:absolute;height:100%;width:100%;left:0;top:0;right:0;bottom:0;color:transparent";

pub fn capa(titulo: String, url: Option<String>, tamanhos: &'static str) -> AnyView {
    match url {
        Some(src) => {
            let alt = tv("Capa de {title}", &[("title", &titulo)]);
            view! { <img alt=alt loading="lazy" decoding="async" data-nimg="fill" style=IMG_CHEIA sizes=tamanhos src=src /> }
                .into_any()
        }
        None => view! { <span class="koma-cover-placeholder" aria-hidden="true">"コマ"</span> }
            .into_any(),
    }
}

pub fn capa_obra(o: &Obra, tamanhos: &'static str) -> AnyView {
    capa(o.title.clone(), o.cover_url.clone(), tamanhos)
}

/// Barra de progresso em traço de pincel.
pub fn pincel(valor: i64, max: i64, rotulo: String, vermelho: bool) -> impl IntoView {
    let razao = if max > 0 {
        (valor as f64 / max as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    view! {
        <div class=if vermelho { "koma-brush is-red" } else { "koma-brush " } role="progressbar"
            aria-label=rotulo aria-valuemin="0" aria-valuemax=max aria-valuenow=valor>
            <span style=format!("transform:scaleX({razao})")></span>
        </div>
    }
}

pub fn tipo_obra(o: &Obra) -> String {
    let l = o.metadata.original_language.as_str();
    if l == "ja" {
        t("MANGÁ")
    } else if l == "ko" {
        "MANHWA".into()
    } else if l.starts_with("zh") {
        "MANHUA".into()
    } else {
        t("QUADRINHOS")
    }
}

pub fn rotulo_capitulo(numero: Option<&str>) -> String {
    match numero.filter(|n| !n.is_empty()) {
        Some(n) => tv("Cap. {n}", &[("n", &n)]),
        None => t("Especial"),
    }
}

pub fn linha(largura: &'static str, altura: u32) -> impl IntoView {
    view! { <span class="koma-line-skeleton" style=format!("width:{largura};height:{altura}px")></span> }
}

pub fn esqueleto_obra() -> impl IntoView {
    view! {
        <section class="koma-work-hero" aria-busy="true" data-skeleton="work">
            <div class="koma-work-cover"><div class="koma-cover-skeleton"></div></div>
            <div class="koma-work-info flex flex-col gap-3">
                {linha("30%", 16)}
                {linha("70%", 40)}
                {linha("100%", 16)}
                {linha("100%", 16)}
                {linha("80%", 16)}
            </div>
        </section>
    }
}

pub fn esqueleto_leitor() -> impl IntoView {
    view! {
        <div class="koma-reader-pages" aria-busy="true" data-skeleton="reader">
            <div class="koma-page-skeleton"></div>
            <div class="koma-page-skeleton"></div>
        </div>
    }
}

pub fn esqueleto_prefs() -> impl IntoView {
    view! {
        <div class="flex flex-col gap-3" data-skeleton="settings">
            {linha("50%", 16)}
            {linha("100%", 40)}
            {linha("70%", 16)}
        </div>
    }
}

/// Grupo de preferências que abre e fecha.
pub fn secao_pref(
    id: &'static str,
    titulo: String,
    nota: Option<String>,
    filhos: impl IntoView + 'static,
) -> impl IntoView {
    view! {
        <details class="koma-details" data-pref-section=id>
            <summary>
                <span class="flex flex-col gap-1">
                    <span class="koma-pref-title">{titulo}</span>
                    {nota.map(|n| view! { <span class="koma-note font-normal">{n}</span> })}
                </span>
            </summary>
            <div>{filhos}</div>
        </details>
    }
}

/// Campo de texto e rótulo no mesmo desenho das outras telas.
pub const ENTRADA: &str = "file:text-foreground placeholder:text-muted-foreground selection:bg-primary selection:text-primary-foreground dark:bg-input/30 border-input h-9 w-full min-w-0 rounded-md border bg-transparent px-3 py-1 text-base shadow-xs transition-[color,box-shadow] outline-none file:inline-flex file:h-7 file:border-0 file:bg-transparent file:text-sm file:font-medium disabled:pointer-events-none disabled:cursor-not-allowed disabled:opacity-50 md:text-sm focus-visible:border-ring focus-visible:ring-ring/50 focus-visible:ring-[3px] aria-invalid:ring-destructive/20 dark:aria-invalid:ring-destructive/40 aria-invalid:border-destructive";
pub const ROTULO: &str = "flex items-center gap-2 text-sm leading-none font-medium select-none group-data-[disabled=true]:pointer-events-none group-data-[disabled=true]:opacity-50 peer-disabled:cursor-not-allowed peer-disabled:opacity-50";

/// Data e hora no jeito do idioma da interface.
pub fn hora_local(ms: f64) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    d.to_locale_time_string(crate::i18n::locale())
        .as_string()
        .unwrap_or_default()
}

/// Número com separador de milhar do idioma.
pub fn numero(v: f64) -> String {
    js_sys::Number::from(v)
        .to_locale_string(crate::i18n::locale())
        .as_string()
        .unwrap_or_else(|| v.to_string())
}

/// A aba está à vista (atualizações periódicas desaceleram com ela escondida).
pub fn visivel() -> bool {
    web_sys::window()
        .and_then(|w| w.document())
        .is_some_and(|d| d.visibility_state() == web_sys::VisibilityState::Visible)
}

/// Diz se a tela ainda está aberta; serve aos pedidos que voltam depois que ela saiu.
#[derive(Clone)]
pub struct Vida(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Vida {
    /// Nasce viva e morre quando o dono atual (a tela) sai.
    pub fn nova() -> Self {
        let v = Vida(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            true,
        )));
        let fim = v.clone();
        on_cleanup(move || fim.0.store(false, std::sync::atomic::Ordering::Relaxed));
        v
    }
    pub fn get(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Roda `f` agora e de novo a cada `normal` ms (mais `oculto` ms se a aba estiver escondida),
/// até a tela sair.
pub fn sondar<F, Fut>(normal: i32, oculto: i32, f: F) -> Vida
where
    F: Fn(Vida) -> Fut + 'static,
    Fut: std::future::Future<Output = ()> + 'static,
{
    let vivo = Vida::nova();
    let v = vivo.clone();
    leptos::task::spawn_local(async move {
        while v.get() {
            f(v.clone()).await;
            if !v.get() {
                break;
            }
            crate::api::esperar(normal).await;
            if !visivel() {
                crate::api::esperar(oculto).await;
            }
        }
    });
    vivo
}

/// A mensagem de erro que a rota devolveu, ou o texto padrão.
pub fn mensagem(corpo: &serde_json::Value, padrao: &str) -> String {
    corpo
        .get("message")
        .and_then(|m| m.as_str())
        .filter(|m| !m.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| t(padrao))
}
