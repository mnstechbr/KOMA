//! Onde ficam os capítulos prontos: no computador, num dispositivo externo
//! (HD, SSD, pendrive, cartão, pasta de rede) ou na nuvem do próprio usuário.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

use crate::api;
use crate::i18n::{locale, t, tv};
use crate::ui::sondar;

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

fn num(v: &Value, ponteiro: &str) -> f64 {
    v.pointer(ponteiro).and_then(Value::as_f64).unwrap_or(0.0)
}

fn gb(bytes: Option<f64>) -> String {
    let Some(b) = bytes else { return "—".into() };
    // toLocaleString com casas decimais: o Number do js-sys não aceita opções, então passa pelo Intl.
    let opcoes = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&opcoes, &"maximumFractionDigits".into(), &1.into());
    let n = js_sys::Intl::NumberFormat::new(&js_sys::Array::of1(&locale().into()), &opcoes)
        .format()
        .call1(&wasm_bindgen::JsValue::NULL, &(b / 1024f64.powi(3)).into())
        .ok()
        .and_then(|s| s.as_string())
        .unwrap_or_default();
    format!("{n} GB")
}

/// Campos digitados livremente: ficam fora do que redesenha a tela, para o cursor não sair do campo.
const DIGITADOS: [&str; 3] = ["folder", "cacheGb", "keepChapters"];

const CONTAS: [(&str, &str); 2] = [("gdrive", "Google Drive"), ("onedrive", "OneDrive")];
const CAMPO: &str = "h-10 rounded-[4px] border-2 border-input bg-background px-3 text-sm";
const NUMERO: &str = "h-10 w-32 rounded-[4px] border-2 border-input bg-background px-3 text-sm";

pub fn armazenamento() -> impl IntoView {
    let dados = RwSignal::new(None::<Value>);
    let rascunho = RwSignal::new(None::<Value>);
    let ocupado = RwSignal::new(false);
    let aviso = RwSignal::new(String::new());

    let atualizar = move || async move {
        match api::obter("/api/local/storage").await {
            Ok((200..=299, v)) if v.is_object() => {
                if rascunho.with_untracked(|r| r.is_none()) {
                    rascunho.set(v.get("settings").cloned());
                }
                // Igual ao que já está na tela: não redesenha (menus abertos e foco ficam).
                if dados.with_untracked(|d| d.as_ref() != Some(&v)) {
                    dados.set(Some(v));
                }
            }
            _ => aviso.set(t("Não foi possível consultar o armazenamento.")),
        }
    };
    let _vida = sondar(15000, 0, move |vivo| async move {
        if vivo.get() {
            atualizar().await;
        }
    });

    let mexer = move |f: Box<dyn FnOnce(&mut Value)>| {
        rascunho.update(|r| {
            if let Some(r) = r {
                f(r);
            }
        })
    };

    // Prepara a pasta do KOMA no dispositivo; a troca só vale depois de "Salvar".
    let escolher_disco = move |caminho: String| {
        ocupado.set(true);
        aviso.set(String::new());
        spawn_local(async move {
            match api::pedir(
                "POST",
                "/api/local/storage",
                Some(&json!({ "action": "disk-setup", "path": caminho })),
            )
            .await
            {
                Ok((200..=299, r)) => {
                    let rotulo = texto(&r, "/label");
                    rascunho.update(|d| {
                        if let Some(d) = d {
                            d["provider"] = json!("disk");
                            d["diskId"] = r.get("id").cloned().unwrap_or(Value::Null);
                            d["diskLabel"] = json!(rotulo);
                            d["diskPath"] = r.get("path").cloned().unwrap_or(Value::Null);
                        }
                    });
                    aviso.set(tv(
                        "Dispositivo {name} escolhido. Clique em Salvar para começar.",
                        &[("name", &rotulo)],
                    ));
                }
                Ok((_, r)) => aviso.set(
                    Some(texto(&r, "/message"))
                        .filter(|m| !m.is_empty())
                        .map_or_else(|| t("Não foi possível concluir."), |m| t(&m)),
                ),
                Err(()) => aviso.set(t("Não foi possível concluir.")),
            }
            ocupado.set(false);
        });
    };

    let chamar = move |metodo: &'static str, corpo: Value, pronto: String| {
        ocupado.set(true);
        aviso.set(String::new());
        spawn_local(async move {
            match api::pedir(metodo, "/api/local/storage", Some(&corpo)).await {
                Ok((200..=299, r)) => {
                    if metodo == "PUT" {
                        rascunho.set(r.get("settings").cloned());
                        dados.set(Some(r));
                    }
                    aviso.set(pronto);
                    if metodo == "POST" {
                        atualizar().await;
                    }
                }
                Ok((_, r)) => aviso.set(
                    Some(texto(&r, "/message"))
                        .filter(|m| !m.is_empty())
                        .unwrap_or_else(|| t("Não foi possível concluir.")),
                ),
                Err(()) => aviso.set(t("Não foi possível concluir.")),
            }
            ocupado.set(false);
        });
    };

    let tela = move |d: Value, r: Value| {
        let status = d.get("status").cloned().unwrap_or(Value::Null);
        let salvo = d.get("settings").cloned().unwrap_or(Value::Null);
        let provedor = texto(&r, "/provider");
        let disco = provedor == "disk";
        let disco_salvo = texto(&salvo, "/provider") == "disk";
        let rclone = sim(&d, "/rclone/installed");
        let conectado = |p: &str| sim(&d, &format!("/connected/{p}"));
        let pode = |p: &str| matches!(p, "local" | "rclone" | "disk") || conectado(p);
        let modo = texto(&r, "/mode");
        let pasta = move || {
            rascunho.with(|r| {
                r.as_ref()
                    .map(|r| texto(r, "/folder"))
                    .filter(|f| !f.is_empty())
                    .unwrap_or_else(|| "KOMA".into())
            })
        };
        let mudou = {
            let salvo = salvo.clone();
            move || rascunho.with(|r| r.as_ref() != Some(&salvo))
        };
        let sem_disco = disco && texto(&r, "/diskId").is_empty();
        let espaco = d.get("space").filter(|s| s.is_object()).cloned();
        let livre = |v: &Value, k: &str| v.pointer(k).and_then(Value::as_f64);

        let contas = CONTAS.map(|(id, nome)| {
            let ligado = conectado(id);
            let esperando = sim(&d, &format!("/connecting/{id}/running"));
            let erro = texto(&d, &format!("/connecting/{id}/error"));
            let em_uso = texto(&salvo, "/provider") == id;
            view! {
                <li class="flex flex-wrap items-center justify-between gap-3">
                    <div>
                        <p class="font-medium">{nome}</p>
                        <p class="text-sm text-muted-foreground">
                            <span aria-hidden="true">{if ligado { "● " } else { "○ " }}</span>
                            {if ligado { t("Conectado") } else if esperando { t("Aguardando o login no navegador…") } else { t("Não conectado") }}
                        </p>
                        {(!ligado && !erro.is_empty()).then(|| view! { <p class="text-sm font-semibold">{t(&erro)}</p> })}
                    </div>
                    {if ligado {
                        view! {
                            <button type="button" class="koma-outline-button" disabled=move || ocupado.get() || em_uso
                                on:click=move |_| chamar("POST", json!({ "action": "disconnect", "provider": id }), tv("{name} desconectado.", &[("name", &nome)]))>
                                {t("Desconectar")}
                            </button>
                        }.into_any()
                    } else {
                        view! {
                            <button type="button" class="koma-button" disabled=move || ocupado.get() || !rclone
                                on:click=move |_| chamar("POST", json!({ "action": "connect", "provider": id }),
                                    tv("Abrimos o login do {name} no navegador. Depois de entrar, aguarde alguns segundos.", &[("name", &nome)]))>
                                {t("Conectar")}
                            </button>
                        }.into_any()
                    }}
                </li>
            }
        });

        let destinos = ["local", "disk", "gdrive", "onedrive", "rclone"].map(|p| {
            let rotulo = match p {
                "local" => t("Só neste computador"),
                "disk" => t("Dispositivo externo (HD, SSD, pendrive, cartão de memória)"),
                "gdrive" => "Google Drive".into(),
                "onedrive" => "OneDrive".into(),
                _ => t("Outro serviço do rclone (Dropbox, MEGA, Nextcloud…)"),
            };
            let livre_p = pode(p);
            view! {
                <label class="koma-switch">
                    <input type="radio" name="storage-provider" prop:checked=provedor == p disabled=move || ocupado.get() || !livre_p
                        on:change=move |_| mexer(Box::new(move |r| r["provider"] = json!(p))) />
                    <span>
                        {rotulo}
                        {(!livre_p).then(|| view! { <span class="koma-note">" · "{t("conecte a conta primeiro")}</span> })}
                    </span>
                </label>
            }
        });

        let modo_cl = modo.clone();
        let modo_radio = move |valor: &'static str, titulo: String, nota: Signal<String>| {
            view! {
                <label class="koma-switch">
                    <input type="radio" name="storage-mode" prop:checked=modo_cl == valor disabled=move || ocupado.get()
                        on:change=move |_| mexer(Box::new(move |r| r["mode"] = json!(valor))) />
                    <span>{titulo}<br /><span class="koma-note">{nota}</span></span>
                </label>
            }
        };
        let campo_numero = move |rotulo: String,
                                 chave: &'static str,
                                 min: &'static str,
                                 max: &'static str,
                                 passo: &'static str| {
            view! {
                <label class="flex flex-col gap-1 text-sm">
                    {rotulo}
                    <input type="number" min=min max=max step=passo class=NUMERO disabled=move || ocupado.get()
                        prop:value=move || rascunho.with(|r| r.as_ref().map(|r| num(r, &format!("/{chave}")).to_string()).unwrap_or_default())
                        on:input=move |ev| {
                            let v: f64 = event_target_value(&ev).parse().unwrap_or(0.0);
                            mexer(Box::new(move |r| r[chave] = json!(v)));
                        } />
                </label>
            }
        };

        let rclone_campo = (provedor == "rclone").then(|| {
            let remotos: Vec<String> = d.get("userRemotes").and_then(Value::as_array)
                .map(|l| l.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
            let atual = texto(&r, "/remote");
            view! {
                <label class="flex flex-col gap-1 text-sm">
                    {t("Remoto do seu rclone")}
                    <select class=CAMPO prop:value=atual disabled=move || ocupado.get()
                        on:change=move |ev| { let v = event_target_value(&ev); mexer(Box::new(move |r| r["remote"] = json!(v))) }>
                        <option value="">{t("Escolha…")}</option>
                        {remotos.into_iter().map(|x| { let v = x.clone(); view! { <option value=v>{x}</option> } }).collect_view()}
                    </select>
                    <span class="koma-note">{t("Configure novos serviços com")}" "<code>"rclone config"</code>" "{t("no terminal.")}</span>
                </label>
            }
        });

        let discos = disco.then(|| {
            let escolhido = texto(&r, "/diskId");
            let caminho_escolhido = texto(&r, "/diskPath");
            let montado = d.pointer("/disk/mount").is_some_and(|m| !m.is_null());
            let opcoes = d.pointer("/disk/choices").and_then(Value::as_array).cloned().unwrap_or_default();
            view! {
                <div class="flex flex-col gap-2 text-sm" data-storage-disks="">
                    {if escolhido.is_empty() {
                        view! { <p class="koma-note">{t("Conecte o dispositivo e escolha ele na lista.")}</p> }.into_any()
                    } else {
                        view! {
                            <p>
                                {t("Dispositivo escolhido:")}" "<strong>{texto(&r, "/diskLabel")}</strong>
                                {(disco_salvo && texto(&salvo, "/diskId") == escolhido).then(|| view! {
                                    <span class="koma-note">" · "{if montado { t("conectado") } else { t("desconectado") }}</span>
                                })}
                            </p>
                        }.into_any()
                    }}
                    {if opcoes.is_empty() {
                        view! { <p class="koma-note">{t("Nenhum dispositivo externo conectado agora.")}</p> }.into_any()
                    } else {
                        view! {
                            <ul class="flex flex-col gap-2">
                                {opcoes.into_iter().map(|c| {
                                    let caminho = texto(&c, "/path");
                                    let este = caminho == caminho_escolhido && !escolhido.is_empty();
                                    let tamanho = match livre(&c, "/free") {
                                        Some(f) => tv("{free} livres de {total}", &[("free", &gb(Some(f))), ("total", &gb(livre(&c, "/total")))]),
                                        None => caminho.clone(),
                                    };
                                    let tem = if sim(&c, "/hasKoma") { format!(" · {}", t("já tem a pasta do KOMA")) } else { String::new() };
                                    view! {
                                        <li class="flex flex-wrap items-center justify-between gap-3">
                                            <div>
                                                <p class="font-medium">{texto(&c, "/label")}</p>
                                                <p class="koma-note">{tamanho}{tem}</p>
                                            </div>
                                            <button type="button" class="koma-outline-button" disabled=move || ocupado.get() || este
                                                on:click=move |_| escolher_disco(caminho.clone())>
                                                {if este { t("Escolhido") } else { t("Usar este") }}
                                            </button>
                                        </li>
                                    }
                                }).collect_view()}
                            </ul>
                        }.into_any()
                    }}
                </div>
                {modo_radio("cloud", t("Só os capítulos recentes no computador"),
                    Signal::derive(move || tv("De cada obra, ficam no computador os {n} capítulos mais novos e os {n} próximos que você ainda não leu. Os outros ficam só no dispositivo, depois de conferidos byte a byte. Com o dispositivo conectado, um capítulo antigo abre em segundos e fica no computador por 2 dias; sem ele, o KOMA pede para conectar.",
                        &[("n", &rascunho.with(|r| r.as_ref().map_or(0.0, |r| num(r, "/keepChapters"))))])))}
                {modo_radio("mirror", t("No computador e no dispositivo"),
                    Signal::stored(t("O dispositivo funciona como cópia de segurança. Ocupa o mesmo espaço de hoje no computador.")))}
                {(modo == "cloud").then(|| campo_numero(t("Capítulos mais novos e próximos que ficam no computador"), "keepChapters", "1", "50", "1"))}
            }
        });

        let nuvem = (provedor != "local" && !disco).then(|| view! {
            <label class="flex flex-col gap-1 text-sm">
                {t("Nome da pasta na nuvem")}
                <input class=CAMPO maxlength="80" disabled=move || ocupado.get() prop:value=move || rascunho.with(|r| r.as_ref().map(|r| texto(r, "/folder")).unwrap_or_default())
                    on:input=move |ev| { let v = event_target_value(&ev); mexer(Box::new(move |r| r["folder"] = json!(v))) } />
            </label>
            {modo_radio("mirror", t("No computador e na nuvem"),
                Signal::stored(t("A nuvem funciona como cópia de segurança. Ocupa o mesmo espaço de hoje no computador.")))}
            {modo_radio("cloud", t("Só na nuvem, com espaço limitado no computador"),
                Signal::stored(t("Os capítulos já conferidos na nuvem saem do computador quando passam do limite. Os 3 próximos de cada obra ficam sempre aqui. Ao abrir um capítulo que está só na nuvem, ele é baixado em alguns segundos.")))}
            {(modo == "cloud").then(|| campo_numero(t("Espaço máximo no computador (GB)"), "cacheGb", "0.5", "500", "0.5"))}
        });

        let (enviados, pendentes, fora) = (
            num(&status, "/uploaded"),
            num(&status, "/pending"),
            num(&status, "/evicted"),
        );
        let prontos = num(&status, "/ready");
        let enviando = status.get("uploading").is_some_and(|u| !u.is_null());
        let ultimo_erro = texto(&status, "/lastError");
        let fila = |onde: &str| {
            let mut s = String::new();
            if pendentes != 0.0 {
                s += &format!(" · {}", tv("{n} na fila", &[("n", &pendentes)]));
            }
            if fora != 0.0 {
                s += &format!(" · {}", tv(onde, &[("n", &fora)]));
            }
            s + "."
        };
        let situacao = if disco_salvo {
            let liberados = num(&status, "/localBytes");
            Some(view! {
                <div class="flex flex-col gap-1 text-sm" data-storage-status="">
                    <p><strong>{enviados}</strong>" "{tv("de {total} capítulos prontos guardados no dispositivo", &[("total", &prontos)])}{fila("{n} só no dispositivo")}</p>
                    {(liberados != 0.0).then(|| view! { <p class="koma-note">{tv("{size} liberados no computador.", &[("size", &gb(Some(liberados)))])}</p> })}
                    {d.pointer("/disk/mount").is_none_or(Value::is_null).then(|| view! {
                        <p class="font-semibold">{tv("{name} está desconectado. A cópia continua quando ele for conectado de novo.", &[("name", &texto(&salvo, "/diskLabel"))])}</p>
                    })}
                    {enviando.then(|| view! { <p class="koma-note">{t("Copiando um capítulo agora…")}</p> })}
                    {espaco.clone().map(|e| view! {
                        <p class="koma-note">{tv("Espaço no dispositivo: {free} livres de {total}.", &[("free", &gb(livre(&e, "/free"))), ("total", &gb(livre(&e, "/total")))])}</p>
                    })}
                    {(!ultimo_erro.is_empty()).then(|| view! {
                        <p class="text-sm font-semibold">{tv("Último problema: {error} O KOMA tenta de novo em alguns minutos.", &[("error", &ultimo_erro)])}</p>
                    })}
                </div>
            }.into_any())
        } else if texto(&salvo, "/provider") != "local" {
            Some(view! {
                <div class="flex flex-col gap-1 text-sm" data-storage-status="">
                    <p><strong>{enviados}</strong>" "{tv("de {total} capítulos prontos guardados na nuvem", &[("total", &prontos)])}{fila("{n} só na nuvem")}</p>
                    {enviando.then(|| view! { <p class="koma-note">{t("Enviando um capítulo agora…")}</p> })}
                    {espaco.clone().map(|e| view! {
                        <p class="koma-note">{tv("Espaço da conta: {used} usados de {total} · {free} livres.", &[
                            ("used", &gb(livre(&e, "/used"))), ("total", &gb(livre(&e, "/total"))), ("free", &gb(livre(&e, "/free"))),
                        ])}</p>
                    })}
                    {(!ultimo_erro.is_empty()).then(|| view! {
                        <p class="text-sm font-semibold">
                            {tv("Último problema: {error} O KOMA tenta de novo em alguns minutos.", &[("error", &ultimo_erro)])}" "
                            <button type="button" class="koma-text-link" disabled=move || ocupado.get()
                                on:click=move |_| chamar("POST", json!({ "action": "sync" }), t("Tentando de novo."))>
                                {t("Tentar agora")}
                            </button>
                        </p>
                    })}
                </div>
            }.into_any())
        } else {
            None
        };

        view! {
            <p class="text-sm text-muted-foreground">
                {t("O KOMA cria a pasta")}" "<strong>{pasta}</strong>" "
                {t("no dispositivo externo ou na raiz da sua nuvem. Cada capítulo pronto vai para lá como um arquivo .cbz, com as páginas traduzidas na frente e os originais guardados junto. Esse arquivo abre em qualquer leitor de quadrinhos. O banco da biblioteca e o progresso de leitura continuam no computador.")}
            </p>
            {(!rclone && !disco).then(|| view! {
                <p class="text-sm font-semibold">
                    {t("Para usar a nuvem, instale o rclone, por exemplo com")}" "<code>"sudo dnf install rclone"</code>
                    {t(", e reabra esta tela.")}
                </p>
            })}
            <h3 class="koma-pref-sub">{t("Contas")}</h3>
            <ul class="flex flex-col gap-2">{contas.into_iter().collect_view()}</ul>
            <h3 class="koma-pref-sub">{t("Onde guardar os capítulos")}</h3>
            <div class="flex flex-col gap-2">{destinos.into_iter().collect_view()}</div>
            {rclone_campo}
            {discos}
            {nuvem}
            <div class="flex flex-wrap gap-2">
                <button type="button" class="koma-button" disabled=move || ocupado.get() || !mudou() || sem_disco
                    on:click=move |_| {
                        if let Some(r) = rascunho.get_untracked() {
                            chamar("PUT", r, t("Armazenamento salvo. O envio começa em segundo plano."));
                        }
                    }>
                    {t("Salvar")}
                </button>
                {(fora > 0.0).then(|| view! {
                    <button type="button" class="koma-outline-button" disabled=move || ocupado.get()
                        on:click=move |_| chamar("POST", json!({ "action": "restore-all" }), t("Baixando os capítulos de volta para o computador."))>
                        {t("Trazer tudo para o computador")}
                    </button>
                })}
            </div>
            {situacao}
            <p role="status" aria-live="polite" class="text-sm">{move || aviso.get()}</p>
        }
    };
    let forma = Memo::new(move |_| {
        rascunho.with(|r| {
            r.clone().map(|mut r| {
                if let Some(o) = r.as_object_mut() {
                    for k in DIGITADOS {
                        o.remove(k);
                    }
                }
                r
            })
        })
    });

    move || match (dados.get(), forma.get()) {
        (Some(d), Some(r)) => tela(d, r).into_any(),
        _ => view! { <p class="koma-note">{t("Consultando…")}</p> }.into_any(),
    }
}
