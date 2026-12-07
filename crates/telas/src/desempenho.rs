//! Desempenho: quanto do computador o KOMA usa e o tempo de cada etapa.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use wasm_bindgen::JsValue;

use crate::api;
use crate::i18n::{locale, t, tv};
use crate::ui::{esqueleto_prefs, numero};

fn texto(v: &Value, ponteiro: &str) -> String {
    v.pointer(ponteiro)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn sim(v: &Value, ponteiro: &str) -> bool {
    v.pointer(ponteiro)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn num(v: &Value, ponteiro: &str) -> Option<f64> {
    v.pointer(ponteiro).and_then(Value::as_f64)
}

/// Número no jeito do idioma, com no máximo `casas` decimais.
fn decimal(v: f64, casas: u32) -> String {
    let opcoes = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&opcoes, &"maximumFractionDigits".into(), &casas.into());
    let idiomas = js_sys::Array::of1(&locale().into());
    js_sys::Intl::NumberFormat::new(&idiomas, &opcoes)
        .format()
        .call1(&JsValue::NULL, &v.into())
        .ok()
        .and_then(|s| s.as_string())
        .unwrap_or_else(|| v.to_string())
}

const PERFIS: [(&str, &str); 3] = [
    ("leve", "Leve"),
    ("equilibrado", "Equilibrado"),
    ("maximo", "Máximo"),
];

/// Quanto do computador o KOMA usa para preparar capítulos.
pub fn desempenho() -> impl IntoView {
    let dados = RwSignal::new(None::<Value>);
    let ocupado = RwSignal::new(false);
    let aviso = RwSignal::new(String::new());
    spawn_local(async move {
        match api::obter("/api/local/performance").await {
            Ok((_, v)) if v.is_object() => dados.set(Some(v)),
            _ => aviso.set(t("Não foi possível consultar o desempenho.")),
        }
    });
    let escolher = move |mudanca: Value| {
        ocupado.set(true);
        aviso.set(String::new());
        spawn_local(async move {
            match api::pedir("PUT", "/api/local/performance", Some(&mudanca)).await {
                Ok((200..=299, v)) => {
                    dados.set(Some(v));
                    aviso.set(t(
                        "Salvo. A preparação passa a usar este perfil em alguns segundos.",
                    ));
                }
                _ => aviso.set(t("Não foi possível salvar.")),
            }
            ocupado.set(false);
        });
    };
    let corpo = move |d: Value| {
        let gpu = d.get("gpu").and_then(Value::as_bool);
        let (errada, lenta) = (sim(&d, "/wrongGpu"), sim(&d, "/slowGpu"));
        let perfil = texto(&d, "/profile");
        let nome_perfil = PERFIS
            .iter()
            .find(|p| p.0 == perfil)
            .map_or(String::new(), |p| t(p.1));
        let modo = texto(&d, "/mode");
        let opcoes = [
            (
                "auto",
                t("Automático (recomendado)"),
                tv(
                    "O KOMA escolhe pelo computador. Agora: {profile}.",
                    &[("profile", &nome_perfil)],
                ),
                false,
            ),
            (
                "leve",
                t("Leve"),
                t(
                    "Para computadores com até 4 núcleos ou até 8 GB de memória. Prepara devagar e deixa o computador livre.",
                ),
                false,
            ),
            (
                "equilibrado",
                t("Equilibrado"),
                t("Usa só o processador, com várias páginas ao mesmo tempo."),
                false,
            ),
            (
                "maximo",
                t("Máximo"),
                if gpu == Some(false) {
                    if errada {
                        t(
                            "A placa de vídeo deste computador dá resultados diferentes do processador e perderia falas.",
                        )
                    } else if lenta {
                        t("A placa de vídeo deste computador é mais lenta que o processador.")
                    } else {
                        t("Placa de vídeo não disponível neste computador.")
                    }
                } else {
                    t(
                        "Lê e desenha as páginas na placa de vídeo, várias vezes mais rápido que o Equilibrado.",
                    )
                },
                gpu == Some(false),
            ),
        ];
        let placa = match gpu {
            None => t("verificando a placa de vídeo…"),
            Some(true) => match num(&d, "/gpuSpeedup").filter(|n| *n != 0.0) {
                Some(n) => tv(
                    "placa de vídeo {n}× mais rápida que o processador",
                    &[("n", &numero(n))],
                ),
                None => t("placa de vídeo disponível"),
            },
            Some(false) if errada => t("a placa de vídeo dá resultados errados e fica sem uso"),
            Some(false) if lenta => {
                t("a placa de vídeo é mais lenta que o processador e fica sem uso")
            }
            Some(false) => t("sem placa de vídeo compatível"),
        };
        let placas: Vec<String> = d
            .get("cards")
            .and_then(Value::as_array)
            .map(|c| {
                c.iter()
                    .map(|p| {
                        let nome = texto(p, "/name");
                        match p.get("kind").and_then(Value::as_str) {
                            Some(k) => format!(
                                "{nome} ({})",
                                if k == "dedicated" {
                                    t("dedicada")
                                } else {
                                    t("integrada")
                                }
                            ),
                            None => nome,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let uso = num(&d, "/usage").unwrap_or(100.0) as i64;
        let guarda = d.get("guard").and_then(Value::as_bool) != Some(false);
        let (cpu, gpu_t) = (num(&d, "/temps/cpu"), num(&d, "/temps/gpu"));
        let temperaturas = (guarda && (cpu.is_some() || gpu_t.is_some())).then(|| {
            let partes: Vec<String> = [
                cpu.map(|n| tv("processador {n} °C", &[("n", &(n.round() as i64))])),
                gpu_t.map(|n| tv("placa de vídeo {n} °C", &[("n", &(n.round() as i64))])),
            ]
            .into_iter()
            .flatten()
            .collect();
            let quente = if sim(&d, "/hot") {
                format!(" · {}", t("desacelerado para esfriar"))
            } else {
                String::new()
            };
            view! { <br />{partes.join(" · ")}{quente} }
        });
        let limite_cpu = num(&d, "/heatLimits/cpu").unwrap_or(95.0);
        let limite_gpu = num(&d, "/heatLimits/gpu").unwrap_or(83.0);
        view! {
            <p class="text-sm text-muted-foreground">
                {tv("{cores} núcleos · {memory} GB de memória", &[
                    ("cores", &num(&d, "/machine/cores").unwrap_or(0.0)),
                    ("memory", &numero(num(&d, "/machine/memoryGb").unwrap_or(0.0))),
                ])}" · "{placa}
            </p>
            {(!placas.is_empty()).then(|| view! { <p class="koma-note">{placas.join(" · ")}</p> })}
            <div class="flex flex-col gap-2">
                {opcoes.into_iter().map(|(m, titulo, nota, travado)| view! {
                    <label class="koma-switch">
                        <input type="radio" name="performance-mode" id=format!("performance-{m}") prop:checked=modo == m
                            disabled=move || ocupado.get() || travado on:change=move |_| escolher(json!({ "mode": m })) />
                        <span>{titulo}<br /><span class="koma-note">{nota}</span></span>
                    </label>
                }).collect_view()}
            </div>
            <p class="koma-note">{t("Em qualquer perfil, o KOMA trabalha com prioridade baixa: o que você estiver usando vem primeiro.")}</p>
            <p class="text-sm">{t("Uso máximo")}</p>
            <div class="flex flex-wrap gap-4">
                {[100i64, 75, 50].into_iter().map(|u| view! {
                    <label class="koma-switch">
                        <input type="radio" name="performance-usage" id=format!("performance-usage-{u}") prop:checked=uso == u
                            disabled=move || ocupado.get() on:change=move |_| escolher(json!({ "usage": u })) />
                        <span>{numero(u as f64)}"%"</span>
                    </label>
                }).collect_view()}
            </div>
            <p class="koma-note">
                {t("Abaixo de 100%, o KOMA descansa entre as páginas: prepara mais devagar e o computador fica mais frio e silencioso.")}
            </p>
            <label class="koma-switch">
                <input type="checkbox" id="performance-guard" prop:checked=guarda disabled=move || ocupado.get()
                    on:change=move |ev| escolher(json!({ "guard": event_target_checked(&ev) })) />
                <span>
                    {t("Desacelerar quando o computador esquentar")}
                    <br />
                    <span class="koma-note">
                        {tv("Processador a partir de {cpu} °C ou placa de vídeo a partir de {gpu} °C: metade do ritmo até esfriar. Nunca para de vez.",
                            &[("cpu", &limite_cpu), ("gpu", &limite_gpu)])}
                        {temperaturas}
                    </span>
                </span>
            </label>
        }
    };
    move || match dados.get() {
        None if aviso.with(|a| a.is_empty()) => esqueleto_prefs().into_any(),
        None => view! { <p class="koma-note">{move || aviso.get()}</p> }.into_any(),
        Some(d) => view! {
            {corpo(d)}
            <p role="status" aria-live="polite" class="text-sm">{move || aviso.get()}</p>
        }
        .into_any(),
    }
}

/// Segundos no jeito do idioma, com uma casa decimal no máximo.
fn segundos(ms: f64) -> String {
    format!("{} s", decimal(ms / 1000.0, 1))
}

fn data_curta(quando: &str) -> String {
    let opcoes = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&opcoes, &"dateStyle".into(), &"short".into());
    let _ = js_sys::Reflect::set(&opcoes, &"timeStyle".into(), &"short".into());
    js_sys::Date::new(&JsValue::from_str(quando))
        .to_locale_string(locale(), &opcoes)
        .as_string()
        .unwrap_or_default()
}

/// Quanto tempo cada etapa levou nos últimos capítulos preparados.
pub fn etapas() -> impl IntoView {
    let relatorio = RwSignal::new(None::<Value>);
    spawn_local(async move {
        if let Ok((_, v)) = api::obter("/api/local/performance/stages").await
            && v.get("chapters").is_some_and(Value::is_array)
        {
            relatorio.set(Some(v));
        }
    });
    move || {
        relatorio.get().map(|r| {
            let capitulos = r["chapters"].as_array().cloned().unwrap_or_default();
            if capitulos.is_empty() {
                return view! {
                    <p class="koma-note">{t("O tempo de cada etapa aparece aqui quando os próximos capítulos ficarem prontos.")}</p>
                }
                .into_any();
            }
            let media = |c: &str| segundos(num(&r, &format!("/average/{c}")).unwrap_or(0.0));
            view! {
                <details class="koma-subdetails" data-stage-times="">
                    <summary>{t("Tempo das etapas nos últimos capítulos")}</summary>
                    <div class="flex flex-col gap-3 pt-3">
                        <p class="text-sm">
                            {tv("Média por página: baixar {download}, ler o texto {ocr}, traduzir {translate}.", &[
                                ("download", &media("downloadMs")), ("ocr", &media("ocrMs")), ("translate", &media("translateMs")),
                            ])}
                        </p>
                        <div class="koma-table-wrap">
                            <table class="koma-table">
                                <thead>
                                    <tr>
                                        <th>{t("Capítulo")}</th>
                                        <th>{t("Páginas")}</th>
                                        <th>{t("Baixar")}</th>
                                        <th>{t("Ler o texto")}</th>
                                        <th>{t("Traduzir")}</th>
                                    </tr>
                                </thead>
                                <tbody>
                                    {capitulos.into_iter().map(|c| {
                                        let numero_cap = Some(texto(&c, "/number")).filter(|n| !n.is_empty());
                                        let ms = |k: &str| segundos(num(&c, &format!("/{k}")).unwrap_or(0.0));
                                        view! {
                                            <tr>
                                                <td>
                                                    <strong>{texto(&c, "/work")}</strong>
                                                    <p>
                                                        {numero_cap.map_or_else(|| t("Especial"), |n| tv("Cap. {n}", &[("n", &n)]))}" · "
                                                        {data_curta(&texto(&c, "/at"))}
                                                    </p>
                                                </td>
                                                <td>{num(&c, "/pages").unwrap_or(0.0)}</td>
                                                <td>{ms("downloadMs")}</td>
                                                <td>{ms("ocrMs")}</td>
                                                <td>{ms("translateMs")}</td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>
                        <p class="koma-note">
                            {t("Ler o texto soma o tempo de cada página; com vários capítulos ao mesmo tempo, as etapas dividem o computador.")}
                        </p>
                    </div>
                </details>
            }
            .into_any()
        })
    }
}
