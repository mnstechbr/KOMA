//! Preferências: tradução (quem traduz, revisão, glossário e teste) e os grupos das outras
//! partes do KOMA, cada um numa caixa que abre e fecha.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

use crate::api;
use crate::i18n::{t, tv};
use crate::ui::{ENTRADA, ROTULO, esqueleto_prefs, mensagem, numero, secao_pref};
use crate::{ajustes, armazenamento, desempenho};

pub const SELECAO: &str =
    "h-10 w-full rounded-[4px] border-2 border-input bg-background px-3 text-sm";
const CAIXA_TEXTO: &str =
    "min-h-24 w-full rounded-[4px] border-2 border-input bg-background p-3 text-sm";

struct Modelo {
    id: &'static str,
    rotulo: &'static str,
    nivel: &'static str,
    nota: &'static str,
}

struct Provedor {
    id: &'static str,
    nome: &'static str,
    /// free, cli, openai, anthropic ou koma-key.
    via: &'static str,
    modelos: &'static [Modelo],
}

const fn m(
    id: &'static str,
    rotulo: &'static str,
    nivel: &'static str,
    nota: &'static str,
) -> Modelo {
    Modelo {
        id,
        rotulo,
        nivel,
        nota,
    }
}

const ECO: &str = "econômico";
const EQU: &str = "equilíbrio";
const QUA: &str = "qualidade";

/// Provedores que o KOMA sabe chamar e modelos sugeridos (o ID continua livre). Preços mudam.
const PROVEDORES: &[Provedor] = &[
    Provedor {
        id: "google-free",
        nome: "Google Tradutor (grátis)",
        via: "free",
        modelos: &[m(
            "google-translate",
            "Google Tradutor",
            ECO,
            "Grátis e rápido; tradução literal, sem contexto entre as falas.",
        )],
    },
    Provedor {
        id: "deepl-free",
        nome: "DeepL API Free (chave guardada no KOMA)",
        via: "free",
        modelos: &[m(
            "deepl-free",
            "DeepL",
            ECO,
            "Grátis dentro da franquia mensal da conta; tradução fala por fala, sem contexto entre as falas.",
        )],
    },
    Provedor {
        id: "deepseek",
        nome: "DeepSeek",
        via: "openai",
        modelos: &[
            m(
                "deepseek-v4-flash",
                "DeepSeek V4.1 Flash",
                ECO,
                "Recomendado para tradução; responde como deepseek-flash.",
            ),
            m("deepseek-flash", "DeepSeek Flash (alias)", ECO, ""),
            m(
                "deepseek-v4-pro",
                "DeepSeek V4 Pro",
                QUA,
                "Cerca de 12× o custo do Flash.",
            ),
        ],
    },
    Provedor {
        id: "mimo",
        nome: "Xiaomi MiMo",
        via: "openai",
        modelos: &[
            m(
                "mimo-v2.6-flash",
                "MiMo V2.6 Flash",
                ECO,
                "Recomendado para revisão.",
            ),
            m("mimo-v2.6-pro", "MiMo V2.6 Pro", QUA, ""),
        ],
    },
    Provedor {
        id: "openai",
        nome: "OpenAI (GPT)",
        via: "openai",
        modelos: &[
            m("gpt-6-luna", "GPT-6 Luna", ECO, ""),
            m("gpt-5.6-luna", "GPT-5.6 Luna", ECO, ""),
            m("gpt-5.4-nano", "GPT-5.4 nano", ECO, ""),
            m("gpt-5.4-mini", "GPT-5.4 mini", EQU, ""),
            m("gpt-5.6-terra", "GPT-5.6 Terra", EQU, ""),
            m("gpt-6.1-sol", "GPT-6.1 Sol", QUA, ""),
            m("gpt-6-astra", "GPT-6 Astra", QUA, ""),
            m("gpt-5.5", "GPT-5.5", QUA, ""),
        ],
    },
    Provedor {
        id: "anthropic",
        nome: "Anthropic (Claude)",
        via: "anthropic",
        modelos: &[
            m("claude-haiku-5-5", "Claude Haiku 5.5", ECO, ""),
            m("claude-sonnet-5-5", "Claude Sonnet 5.5", EQU, ""),
            m("claude-opus-5-5", "Claude Opus 5.5", QUA, ""),
            m("claude-fable-5-1", "Claude Fable 5.1", QUA, ""),
            m("claude-haiku-4-5", "Claude Haiku 4.5", ECO, ""),
            m("claude-sonnet-4-5", "Claude Sonnet 4.5", EQU, ""),
        ],
    },
    Provedor {
        id: "zai",
        nome: "Z.ai (GLM)",
        via: "openai",
        modelos: &[
            m(
                "glm-4.7-flash",
                "GLM-4.7 Flash",
                ECO,
                "Gratuito na API segundo a Z.ai (sujeito a limites).",
            ),
            m("glm-5.3-flash", "GLM-5.3 Flash", ECO, ""),
            m("glm-5", "GLM-5", QUA, ""),
            m("glm-4.6v-flash", "GLM-4.6V Flash (visão)", ECO, ""),
        ],
    },
    Provedor {
        id: "openrouter",
        nome: "OpenRouter (chave guardada no KOMA)",
        via: "koma-key",
        modelos: &[
            m("deepseek/deepseek-v4-flash", "DeepSeek V4 Flash", ECO, ""),
            m("google/gemma-4-31b-it", "Gemma 4 31B", ECO, ""),
            m(
                "z-ai/glm-4.7-flash:free",
                "GLM-4.7 Flash (grátis, com limite)",
                ECO,
                "",
            ),
        ],
    },
    Provedor {
        id: "claude-code",
        nome: "Assinatura Claude (Claude Code)",
        via: "cli",
        modelos: &[
            m(
                "haiku",
                "Claude Haiku (mais recente)",
                ECO,
                "Rápido; consome pouco do limite da assinatura.",
            ),
            m("sonnet", "Claude Sonnet (mais recente)", EQU, ""),
            m(
                "opus",
                "Claude Opus (mais recente)",
                QUA,
                "Consome o limite da assinatura bem mais rápido.",
            ),
        ],
    },
    Provedor {
        id: "chatgpt-codex",
        nome: "Assinatura ChatGPT (Codex)",
        via: "cli",
        modelos: &[
            m(
                "gpt-6-luna",
                "GPT-6 Luna",
                ECO,
                "Rápido; consome pouco do limite da assinatura.",
            ),
            m("gpt-5.6-luna", "GPT-5.6 Luna", ECO, ""),
            m("gpt-6.1-sol", "GPT-6.1 Sol", EQU, "Padrão do Codex."),
            m(
                "gpt-6-astra",
                "GPT-6 Astra",
                QUA,
                "Consome o limite da assinatura bem mais rápido.",
            ),
        ],
    },
];

/// Grupos da escolha do tradutor, na ordem em que aparecem.
const GRUPOS: [(&str, &[&str]); 4] = [
    ("Grátis", &["free"]),
    ("Assinatura, sem chave", &["cli"]),
    ("Chave de API pelo KPassword", &["openai", "anthropic"]),
    ("Chave de API guardada no KOMA", &["koma-key"]),
];

fn provedor(id: &str) -> &'static Provedor {
    PROVEDORES
        .iter()
        .find(|p| p.id == id)
        .unwrap_or(&PROVEDORES[0])
}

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

/// Escolha de provedor e modelo; `perfil` é `/translation` ou `/review` dentro das preferências.
fn escolher(
    id: &'static str,
    rotulo: &'static str,
    perfil: &'static str,
    prefs: RwSignal<Option<Value>>,
    ocupado: RwSignal<bool>,
    excluir: &'static [&'static str],
    mudar: impl Fn(Box<dyn FnOnce(&mut Value)>) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let atual = move || {
        prefs.with(|p| {
            p.as_ref()
                .map(|p| texto(p, &format!("{perfil}/provider")))
                .unwrap_or_default()
        })
    };
    let modelo = move || {
        prefs.with(|p| {
            p.as_ref()
                .map(|p| texto(p, &format!("{perfil}/model")))
                .unwrap_or_default()
        })
    };
    view! {
        <div class="grid gap-3 md:grid-cols-2">
            <div class="space-y-1">
                <label data-slot="label" class=ROTULO for=format!("{id}-provider")>{t(rotulo)}</label>
                <select id=format!("{id}-provider") class=SELECAO prop:value=atual disabled=move || ocupado.get()
                    on:change=move |ev| {
                        let p = provedor(&event_target_value(&ev));
                        // Um modelo só (Google) ou assinatura: já vem preenchido com o primeiro sugerido.
                        let modelo = if p.via == "free" || p.via == "cli" { p.modelos[0].id } else { "" };
                        mudar(Box::new(move |v| {
                            if let Some(o) = v.pointer_mut(perfil) {
                                o["provider"] = json!(p.id);
                                o["model"] = json!(modelo);
                                o["credentialId"] = json!("");
                            }
                        }));
                    }>
                    {GRUPOS.iter().map(|&(grupo, vias)| view! {
                        <optgroup label=t(grupo)>
                            {PROVEDORES.iter()
                                .filter(|p| vias.contains(&p.via) && !excluir.contains(&p.id))
                                .map(|p| view! { <option value=p.id>{t(p.nome)}</option> })
                                .collect_view()}
                        </optgroup>
                    }).collect_view()}
                </select>
            </div>
            {move || {
                let p = provedor(&atual());
                (p.via != "free").then(|| view! {
                    <div class="space-y-1">
                        <label data-slot="label" class=ROTULO for=format!("{id}-model")>{t("Modelo")}</label>
                        <input data-slot="input" class=ENTRADA id=format!("{id}-model") list=format!("{id}-models")
                            prop:value=modelo maxlength="128" disabled=move || ocupado.get()
                            placeholder=tv("Ex.: {id}", &[("id", &p.modelos[0].id)])
                            on:input=move |ev| {
                                let novo = event_target_value(&ev).trim().to_string();
                                mudar(Box::new(move |v| {
                                    if let Some(o) = v.pointer_mut(perfil) {
                                        o["model"] = json!(novo);
                                    }
                                }));
                            } />
                        <datalist id=format!("{id}-models")>
                            {p.modelos.iter().map(|x| view! {
                                <option value=x.id>{format!("{} · {}", x.rotulo, t(x.nivel))}</option>
                            }).collect_view()}
                        </datalist>
                    </div>
                })
            }}
            <p class="text-xs text-muted-foreground md:col-span-2">
                {move || {
                    let p = provedor(&atual());
                    let id = modelo();
                    match p.modelos.iter().find(|x| x.id == id) {
                        Some(x) if x.nota.is_empty() => format!("{} · {}", x.rotulo, t(x.nivel)),
                        Some(x) => format!("{} · {} · {}", x.rotulo, t(x.nivel), t(x.nota)),
                        None if p.via == "free" => String::new(),
                        None => t("Escolha um modelo sugerido ou digite qualquer ID disponível na sua conta."),
                    }
                }}
            </p>
        </div>
    }
}

/// Chave guardada no KOMA (DeepL ou OpenRouter). A chave nunca volta para a tela.
fn chave(
    url: &'static str,
    id: &'static str,
    rotulo: &'static str,
    exemplo: &'static str,
    nome: &'static str,
    nota: Option<&'static str>,
) -> impl IntoView {
    let deepl = nome == "DeepL";
    let valor = RwSignal::new(String::new());
    let estado = RwSignal::new(None::<Value>);
    let ocupado = RwSignal::new(false);
    let aviso = RwSignal::new(String::new());
    spawn_local(async move {
        match api::obter(url).await {
            Ok((_, v)) if v.is_object() => estado.set(Some(v)),
            _ => aviso.set(t(if deepl {
                "Não foi possível consultar a chave do DeepL."
            } else {
                "Não foi possível consultar a chave do OpenRouter."
            })),
        }
    });
    let chamar = move |metodo: &'static str| {
        ocupado.set(true);
        aviso.set(String::new());
        let corpo = json!({ "apiKey": valor.get_untracked().trim() });
        spawn_local(async move {
            let r = api::pedir(metodo, url, (metodo == "PUT").then_some(&corpo)).await;
            match r {
                Ok((200..=299, v)) => {
                    aviso.set(t(v
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or_default()));
                    estado.set(Some(v));
                    valor.set(String::new());
                }
                Ok((_, v)) => aviso.set(match v.get("message").and_then(Value::as_str) {
                    Some(m) if !m.is_empty() => t(m),
                    _ => t("Não foi possível salvar."),
                }),
                Err(()) => aviso.set(t("Não foi possível salvar.")),
            }
            ocupado.set(false);
        });
    };
    let tem = move || estado.with(|e| e.as_ref().is_some_and(|e| sim(e, "/hasApiKey")));
    view! {
        <div class="space-y-2">
            {nota.map(|n| view! { <p class="koma-note">{t(n)}</p> })}
            <label data-slot="label" class=ROTULO for=id>{t(rotulo)}</label>
            <input data-slot="input" class=ENTRADA id=id type="password" autocomplete="off" placeholder=exemplo
                prop:value=move || valor.get() disabled=move || ocupado.get()
                on:input=move |ev| valor.set(event_target_value(&ev)) />
            <p class="koma-note">
                {move || estado.with(|e| match e {
                    None => t("Consultando…"),
                    Some(e) if !sim(e, "/hasApiKey") => t("Nenhuma chave salva."),
                    Some(e) if sim(e, "/isValid") => t(if deepl { "Chave salva e aceita pelo DeepL." } else { "Chave salva e aceita pelo OpenRouter." }),
                    Some(_) => t(if deepl { "Há uma chave salva, mas o DeepL não a aceitou." } else { "Há uma chave salva, mas o OpenRouter não a aceitou." }),
                })}
            </p>
            {move || estado.with(|e| {
                let u = e.as_ref()?.get("usage").filter(|u| u.is_object())?;
                let n = |k: &str| numero(u.get(k).and_then(Value::as_f64).unwrap_or(0.0));
                Some(view! {
                    <p class="text-sm" data-deepl-usage="">
                        {tv("Franquia deste mês: {used} de {limit} caracteres usados.", &[("used", &n("used")), ("limit", &n("limit"))])}
                    </p>
                })
            })}
            <div class="flex flex-wrap gap-2">
                <button type="button" class="koma-outline-button" on:click=move |_| chamar("PUT")
                    disabled=move || ocupado.get() || valor.with(|v| v.trim().is_empty())>
                    {t("Salvar chave")}
                </button>
                {move || tem().then(|| view! {
                    <button type="button" class="koma-outline-button" disabled=move || ocupado.get()
                        on:click=move |_| chamar("DELETE")>
                        {t("Remover chave")}
                    </button>
                })}
            </div>
            <p role="status" class="text-sm">{move || aviso.get()}</p>
        </div>
    }
}

/// Assinaturas Claude e ChatGPT: mostra se o login dos programas oficiais está ativo.
fn assinaturas(so: &'static str) -> impl IntoView {
    let itens = RwSignal::new(None::<Vec<Value>>);
    let aviso = RwSignal::new(String::new());
    let atualizar = move || {
        spawn_local(async move {
            match api::obter("/api/local/subscriptions").await {
                Ok((200..=299, v)) => itens.set(Some(
                    v.get("subscriptions")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                )),
                _ => aviso.set(t("Não foi possível verificar as assinaturas.")),
            }
        })
    };
    atualizar();
    let conectar = move |id: String| {
        aviso.set(t(
            "Abrindo o login no navegador. Depois de entrar, clique em Verificar.",
        ));
        spawn_local(async move {
            let r = api::pedir(
                "POST",
                "/api/local/subscriptions",
                Some(&json!({ "id": id })),
            )
            .await;
            if !matches!(r, Ok((200..=299, _))) {
                aviso.set(t("Não foi possível abrir o login."));
            }
        });
    };
    view! {
        <p class="koma-note">{t("Usa o login do Claude Code ou do Codex deste computador e consome o limite de uso do seu plano.")}</p>
        <ul class="space-y-2">
            {move || itens.get().unwrap_or_default().into_iter()
                .filter(|i| texto(i, "/id") == so)
                .map(|i| {
                    let ligada = sim(&i, "/connected");
                    let id = texto(&i, "/id");
                    view! {
                        <li class="flex flex-wrap items-center justify-between gap-3">
                            <div>
                                <p class="font-medium">{t(&texto(&i, "/name"))}</p>
                                <p class="text-sm text-muted-foreground">
                                    <span aria-hidden="true">{if ligada { "● " } else { "○ " }}</span>
                                    {if ligada { t("Conectada") } else { t("Não conectada") }}" · "{t(&texto(&i, "/detail"))}
                                </p>
                            </div>
                            {(!ligada).then(|| view! {
                                <button type="button" class="koma-button" disabled=!sim(&i, "/installed")
                                    on:click=move |_| conectar(id.clone())>
                                    {t("Conectar")}
                                </button>
                            })}
                        </li>
                    }
                }).collect_view()}
        </ul>
        {move || itens.with(|i| i.is_none()).then(|| view! {
            <p class="text-sm text-muted-foreground">{t("Verificando…")}</p>
        })}
        <button type="button" class="koma-outline-button" on:click=move |_| {
            aviso.set(String::new());
            atualizar();
        }>
            {t("Verificar novamente")}
        </button>
        <p role="status" class="text-sm">{move || aviso.get()}</p>
    }
}

/// Conexão que o provedor escolhido usa: chave, login da assinatura ou ponte do KPassword.
fn conexao(
    id: String,
    ponte: RwSignal<Option<Value>>,
    ocupado: RwSignal<bool>,
    verificar: impl Fn() + Copy + 'static,
) -> AnyView {
    let p = provedor(&id);
    if p.id == "deepl-free" {
        return chave(
            "/api/deepl",
            "deepl-api-key",
            "Chave do DeepL API Free",
            "xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx:fx",
            "DeepL",
            Some("Grátis dentro da franquia mensal de uma conta DeepL API Free. Crie a conta em deepl.com/pro-api e copie a chave de autenticação (termina em :fx). O DeepL traduz fala por fala, sem o contexto do capítulo."),
        )
        .into_any();
    }
    match p.via {
        "free" => view! {
            <p class="koma-note">{t("Grátis e sem conta. O Google traduz fala por fala, sem o contexto do capítulo, e pode bloquear por um tempo se receber pedidos demais.")}</p>
        }
        .into_any(),
        "cli" => assinaturas(p.id).into_any(),
        "koma-key" => chave("/api/openrouter", "openrouter-api-key", "Chave do OpenRouter", "sk-or-v1-...", "OpenRouter", None)
            .into_any(),
        _ => view! {
            <div class="space-y-2">
                <p class="text-sm" data-bridge-status=move || {
                    if ponte.with(|b| b.as_ref().is_some_and(|b| sim(b, "/available"))) { "available" } else { "unavailable" }
                }>
                    {move || ponte.with(|b| b.as_ref().map(|b| texto(b, "/message")).filter(|m| !m.is_empty()))
                        .unwrap_or_else(|| t("Consultando o conector local…"))}
                </p>
                <p class="koma-note">{t("A chave fica no KPassword: abra o cofre, ative o Secrets Bridge e autorize na primeira chamada.")}</p>
                <button type="button" id="check-kpassword-connection" class="koma-outline-button"
                    disabled=move || ocupado.get() on:click=move |_| verificar()>
                    {t("Verificar conexão, sem consumir cota")}
                </button>
            </div>
        }
        .into_any(),
    }
}

fn traducao() -> impl IntoView {
    let prefs = RwSignal::new(None::<Value>);
    let ponte = RwSignal::new(None::<Value>);
    let ocupado = RwSignal::new(false);
    let sujo = RwSignal::new(false);
    let aviso = RwSignal::new(String::new());
    let amostra = RwSignal::new("We did it! I knew you would come back.".to_string());
    let resultado = RwSignal::new(None::<Value>);

    spawn_local(async move {
        match api::obter("/api/local/translation").await {
            Ok((200..=299, v)) => {
                prefs.set(v.get("settings").cloned());
                ponte.set(v.get("bridge").cloned());
            }
            _ => aviso.set(t("Não foi possível carregar as preferências. Reabra esta tela para tentar novamente.")),
        }
    });

    let mudar = move |f: Box<dyn FnOnce(&mut Value)>| {
        prefs.update(|p| {
            if let Some(p) = p {
                f(p)
            }
        });
        sujo.set(true);
        resultado.set(None);
        aviso.set(String::new());
    };
    let usados = Memo::new(move |_| {
        prefs.with(|p| {
            let Some(p) = p else { return Vec::new() };
            let mut l = vec![texto(p, "/translation/provider")];
            let r = texto(p, "/review/provider");
            if sim(p, "/review/enabled") && !l.contains(&r) {
                l.push(r);
            }
            l
        })
    });
    let pelo_cofre = move || {
        usados.with(|u| {
            u.iter()
                .any(|id| matches!(provedor(id).via, "openai" | "anthropic"))
        })
    };
    let gratis = move || {
        prefs.with(|p| {
            p.as_ref()
                .is_some_and(|p| provedor(&texto(p, "/translation/provider")).via == "free")
        })
    };
    let ligado = move |ponteiro: &'static str| {
        move || prefs.with(|p| p.as_ref().is_some_and(|p| sim(p, ponteiro)))
    };

    let salvar = move || {
        ocupado.set(true);
        aviso.set(String::new());
        let corpo = prefs.get_untracked().unwrap_or_default();
        spawn_local(async move {
            match api::pedir("PUT", "/api/local/translation", Some(&corpo)).await {
                Ok((200..=299, v)) => {
                    prefs.set(v.get("settings").cloned());
                    sujo.set(false);
                    aviso.set(t("Preferências salvas."));
                }
                Ok((_, v)) => aviso.set(mensagem(&v, "Não foi possível salvar.")),
                Err(()) => aviso.set(t("Não foi possível salvar.")),
            }
            ocupado.set(false);
        });
    };
    let testar = move || {
        ocupado.set(true);
        aviso.set(t("Traduzindo o texto de teste…"));
        resultado.set(None);
        let corpo = json!({ "source_lang": "auto", "texts": [amostra.get_untracked()] });
        spawn_local(async move {
            match api::pedir("POST", "/api/translate/text-batch", Some(&corpo)).await {
                Ok((200..=299, v)) => {
                    resultado.set(Some(v));
                    aviso.set(String::new());
                }
                Ok((_, v)) => aviso.set(mensagem(&v, "O teste não foi concluído.")),
                Err(()) => aviso.set(t("O teste não foi concluído.")),
            }
            ocupado.set(false);
        });
    };
    let verificar = move || {
        ocupado.set(true);
        aviso.set(t("Verificando a conexão local…"));
        spawn_local(async move {
            match api::pedir("POST", "/api/local/translation/check", None).await {
                Ok((200..=299, v)) => {
                    let b = v.get("bridge").cloned();
                    aviso.set(b.as_ref().map(|b| texto(b, "/message")).unwrap_or_default());
                    ponte.set(b);
                }
                Ok((_, v)) => aviso.set(mensagem(&v, "Não foi possível conectar ao KPassword.")),
                Err(()) => aviso.set(t("Não foi possível conectar ao KPassword.")),
            }
            ocupado.set(false);
        });
    };

    let caixa = move |id: &'static str,
                      rotulo: &'static str,
                      campo: &'static str,
                      exemplo: &'static str| {
        view! {
            <div class="space-y-2">
                <label data-slot="label" class=ROTULO for=id>{t(rotulo)}</label>
                <textarea id=id class=CAIXA_TEXTO maxlength="6000" disabled=move || ocupado.get() placeholder=t(exemplo)
                    prop:value=move || prefs.with(|p| p.as_ref().map(|p| texto(p, campo)).unwrap_or_default())
                    on:input=move |ev| {
                        let novo = event_target_value(&ev);
                        mudar(Box::new(move |v| v[&campo[1..]] = json!(novo)));
                    }></textarea>
            </div>
        }
    };

    let formulario = move || {
        view! {
            <div class="flex flex-col gap-4">
                <label class="koma-switch">
                    <input id="kpassword-enabled" type="checkbox" prop:checked=ligado("/enabled") disabled=move || ocupado.get()
                        on:change=move |ev| {
                            let on = event_target_checked(&ev);
                            mudar(Box::new(move |v| v["enabled"] = json!(on)));
                        } />
                    {t("Traduzir as obras automaticamente")}
                </label>
                {escolher("adaptation", "Quem traduz", "/translation", prefs, ocupado, &[], move |f| {
                    mudar(Box::new(move |v| {
                        f(v);
                        if provedor(&texto(v, "/translation/provider")).via == "free" {
                            v["review"]["enabled"] = json!(false);
                        }
                    }))
                })}
                // Tradutor grátis trabalha sozinho: sem revisor nem IA paga junto.
                {move || (!gratis()).then(|| view! {
                    <label class="koma-switch">
                        <input id="review-enabled" type="checkbox" prop:checked=ligado("/review/enabled") disabled=move || ocupado.get()
                            on:change=move |ev| {
                                let on = event_target_checked(&ev);
                                mudar(Box::new(move |v| v["review"]["enabled"] = json!(on)));
                            } />
                        <span>
                            {t("Revisar com um segundo modelo")}
                            <br />
                            <span class="koma-note">{t("Confere a tradução contra o original. Fica melhor, mas cada capítulo leva o dobro do tempo.")}</span>
                        </span>
                    </label>
                })}
                {move || ligado("/review/enabled")().then(|| escolher("review", "Quem revisa", "/review", prefs, ocupado,
                    &["google-free", "deepl-free"], move |f| mudar(Box::new(move |v| {
                        f(v);
                        v["review"]["enabled"] = json!(true);
                    }))))}
                <For each=move || usados.get() key=|id| id.clone()
                    children=move |id| conexao(id, ponte, ocupado, verificar) />
                <fieldset class="space-y-2">
                    <legend class="text-sm font-medium">{t("Envio das falas")}</legend>
                    <For each=move || usados.get() key=|id| id.clone() children=move |id| {
                        let ponteiro = format!("/consent/{id}");
                        let nome = t(provedor(&id).nome);
                        view! {
                            <label class="koma-switch">
                                <input id=format!("consent-{id}") type="checkbox" disabled=move || ocupado.get()
                                    prop:checked=move || prefs.with(|p| p.as_ref().is_some_and(|p| sim(p, &ponteiro)))
                                    on:change={
                                        let id = id.clone();
                                        move |ev| {
                                            let on = event_target_checked(&ev);
                                            let id = id.clone();
                                            mudar(Box::new(move |v| {
                                                v["consent"][&id] = json!(on);
                                                if !on {
                                                    v["enabled"] = json!(false);
                                                }
                                            }));
                                        }
                                    } />
                                {tv("Autorizo enviar as falas para {name}.", &[("name", &nome)])}
                            </label>
                        }
                    } />
                    <p class="koma-note">{t("Só o texto das falas sai do computador, nunca as imagens.")}</p>
                </fieldset>
                <details class="koma-subdetails">
                    <summary>{t("Avançado: glossário, vozes e credencial")}</summary>
                    <div class="flex flex-col gap-3 pt-3">
                        {caixa("translation-glossary", "Glossário", "/glossary", "Nomes, termos e traduções que devem ser mantidos.")}
                        {caixa("translation-voices", "Vozes dos personagens", "/voices", "Ex.: personagem A é formal; personagem B usa linguagem coloquial. Não invente informações ausentes da obra.")}
                        {move || pelo_cofre().then(|| view! {
                            <div class="space-y-1">
                                <label data-slot="label" class=ROTULO for="adaptation-credential">
                                    {t("ID da credencial no KPassword (só se houver mais de uma chave do mesmo provedor)")}
                                </label>
                                <input data-slot="input" class=ENTRADA id="adaptation-credential" maxlength="36" autocomplete="off"
                                    spellcheck="false" disabled=move || ocupado.get() placeholder="xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx"
                                    prop:value=move || prefs.with(|p| p.as_ref().map(|p| texto(p, "/translation/credentialId")).unwrap_or_default())
                                    on:input=move |ev| {
                                        let novo = event_target_value(&ev).trim().to_string();
                                        mudar(Box::new(move |v| v["translation"]["credentialId"] = json!(novo)));
                                    } />
                            </div>
                        })}
                    </div>
                </details>
                <div class="flex flex-wrap gap-2">
                    <button type="button" id="save-kpassword-settings" class="koma-button" on:click=move |_| salvar()
                        disabled=move || ocupado.get() || !sujo.get()>
                        {move || if ocupado.get() { t("Aguarde…") } else { t("Salvar") }}
                    </button>
                </div>
                <details class="koma-subdetails">
                    <summary>{t("Testar o tradutor")}</summary>
                    <div class="flex flex-col gap-2 pt-3">
                        <textarea id="translation-sample" aria-label=t("Texto de teste")
                            class="min-h-20 w-full rounded-[4px] border-2 border-input bg-background p-3 text-sm" maxlength="5000"
                            prop:value=move || amostra.get() disabled=move || ocupado.get()
                            on:input=move |ev| amostra.set(event_target_value(&ev))></textarea>
                        <button type="button" id="test-kpassword-translation" class="koma-outline-button self-start"
                            disabled=move || ocupado.get() || sujo.get() || !ligado("/enabled")() || amostra.with(|a| a.trim().is_empty())
                            on:click=move |_| testar()>
                            {t("Testar (envia o texto ao tradutor)")}
                        </button>
                        {move || sujo.get().then(|| view! { <p class="koma-note">{t("Salve as alterações antes de testar.")}</p> })}
                        {move || resultado.get().map(|r| {
                            let falas: Vec<&str> = r.get("translations").and_then(Value::as_array)
                                .map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
                            let passos = r.get("steps").and_then(Value::as_array).cloned().unwrap_or_default();
                            view! {
                                <div class="space-y-1 rounded-lg bg-muted p-3">
                                    <p class="whitespace-pre-wrap text-sm">{falas.join("\n")}</p>
                                    {passos.into_iter().map(|s| {
                                        let etapa = if texto(&s, "/stage") == "review" { t("Revisão") } else { t("Tradução") };
                                        let modelo = Some(texto(&s, "/actualModel")).filter(|m| !m.is_empty())
                                            .unwrap_or_else(|| texto(&s, "/requestedModel"));
                                        let seg = s.get("durationMs").and_then(Value::as_f64).unwrap_or(0.0) / 1000.0;
                                        view! {
                                            <p class="text-xs text-muted-foreground">
                                                {format!("{etapa}: {} / {modelo} · {seg:.1} s", texto(&s, "/provider"))}
                                            </p>
                                        }
                                    }).collect_view()}
                                </div>
                            }
                        })}
                    </div>
                </details>
                <p role="status" aria-live="polite" class="text-sm">{move || aviso.get()}</p>
            </div>
        }
    };

    move || {
        if prefs.with(|p| p.is_some()) {
            formulario().into_any()
        } else if !aviso.with(|a| a.is_empty()) {
            view! { <p class="koma-note">{move || aviso.get()}</p> }.into_any()
        } else {
            esqueleto_prefs().into_any()
        }
    }
}

pub fn prefs() -> impl IntoView {
    let secao = |id, titulo: &str, nota: &str, filhos: AnyView| {
        secao_pref(id, t(titulo), Some(t(nota)), filhos)
    };
    view! {
        <div class="flex w-full max-w-5xl flex-col gap-5" data-preferences="true">
            <header class="koma-page-head !mb-0">
                <div>
                    <h1>{t("Preferências")}</h1>
                </div>
            </header>
            <div class="koma-pref-list">
                {secao("translation", "Tradução", "Quem traduz, revisão, glossário e teste", traducao().into_any())}
                {secao("sources", "Fontes", "Onde o KOMA procura os capítulos", ajustes::fontes().into_any())}
                {secao("content", "Conteúdo adulto", "Obras +18 na busca; vem desligado", ajustes::conteudo_adulto().into_any())}
                {secao("background", "Segundo plano", "Bandeja, iniciar com o computador, procura diária e avisos", ajustes::segundo_plano().into_any())}
                {secao("mobile", "Ler no celular", "Abrir a biblioteca no celular pelo Wi-Fi de casa", ajustes::celular().into_any())}
                {secao("anilist", "AniList", "Atualizar o seu progresso de leitura no AniList", ajustes::anilist().into_any())}
                {secao("storage", "Armazenamento", "Guardar os capítulos num dispositivo externo, no Google Drive, OneDrive ou outra nuvem", armazenamento::armazenamento().into_any())}
                {secao("performance", "Desempenho", "Quanto do computador o KOMA usa para preparar capítulos",
                    view! { {desempenho::desempenho()}{desempenho::etapas()} }.into_any())}
                {secao("language", "Idioma e aparência", "Idioma das telas e das traduções, fundo animado",
                    view! { {ajustes::idioma()}{ajustes::aparencia()} }.into_any())}
            </div>
            <p class="text-sm text-muted-foreground">
                {t("Sobre o projeto: o KOMA é um projeto autoral e software livre (GPL-3.0).")}
                " "
                <a href="/inicio/sobre" class="koma-text-link">{t("Ver autoria e licenças")}</a>
            </p>
        </div>
    }
}
