//! Grupos menores das preferências: fontes personalizadas, segundo plano, celular, AniList,
//! idioma e o fundo animado.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use wasm_bindgen::JsCast;

use crate::api;
use crate::i18n::{t, tv};
use crate::icones as i;
use crate::ui::{ENTRADA, ROTULO, esqueleto_prefs, icone};

const SELECAO_CURTA: &str =
    "h-10 w-full max-w-sm rounded-[4px] border-2 border-input bg-background px-3 text-sm";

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

/// Lê uma rota de preferências uma vez e guarda o objeto; em falha, deixa o aviso.
fn consultar(
    url: &'static str,
    valor: RwSignal<Option<Value>>,
    aviso: RwSignal<String>,
    falha: &'static str,
) {
    spawn_local(async move {
        match api::obter(url).await {
            Ok((200..=299, v)) if v.is_object() => valor.set(Some(v)),
            _ => aviso.set(t(falha)),
        }
    });
}

/// Caixa de liga/desliga com título e nota embaixo.
fn chave(
    id: &'static str,
    titulo: &'static str,
    nota: &'static str,
    marcado: impl Fn() -> bool + Send + Sync + 'static,
    travado: impl Fn() -> bool + Send + Sync + 'static,
    mudar: impl Fn(bool) + 'static,
) -> impl IntoView {
    view! {
        <label class="koma-switch">
            <input id=(!id.is_empty()).then_some(id) type="checkbox" prop:checked=marcado disabled=travado
                on:change=move |ev| mudar(event_target_checked(&ev)) />
            <span>
                {t(titulo)}
                <br />
                <span class="koma-note">{t(nota)}</span>
            </span>
        </label>
    }
}

/// Fontes personalizadas: sites que o próprio usuário adiciona. Nenhum site não oficial vem junto.
pub fn fontes() -> impl IntoView {
    let fontes = RwSignal::new(None::<Value>);
    let url = RwSignal::new(String::new());
    let nome = RwSignal::new(String::new());
    let ocupado = RwSignal::new(false);
    let aviso = RwSignal::new(String::new());
    consultar(
        "/api/local/sources",
        fontes,
        aviso,
        "Não foi possível consultar as fontes.",
    );
    let enviar = move |metodo: &'static str, corpo: Value| {
        ocupado.set(true);
        aviso.set(String::new());
        spawn_local(async move {
            match api::pedir(metodo, "/api/local/sources", Some(&corpo)).await {
                Ok((200..=299, v)) => {
                    if let Some(a) = v.get("added") {
                        url.set(String::new());
                        nome.set(String::new());
                        aviso.set(tv(
                            "{name} adicionado: {n} capítulos encontrados na obra de teste. O site entra na busca e na próxima atualização de cada obra.",
                            &[("name", &texto(a, "/name")), ("n", &a.get("chapters").cloned().unwrap_or(Value::Null))],
                        ));
                    }
                    fontes.set(Some(v));
                }
                Ok((_, v)) => aviso.set(crate::ui::mensagem(&v, "Não foi possível salvar.")),
                Err(()) => aviso.set(t("Não foi possível salvar.")),
            }
            ocupado.set(false);
        });
    };
    let lista = move |chave: &'static str| {
        fontes.with(|f| {
            f.as_ref()
                .and_then(|f| f.get(chave))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        })
    };
    view! {
        <p class="text-sm text-muted-foreground">
            {t("O KOMA usa as publicações originais e as fontes abertas: Naver Webtoon, Shonen Jump+, WEBTOON e MangaDex. Nenhum site não oficial vem incluído.")}
        </p>
        <p class="text-sm text-muted-foreground">
            {t("Você pode adicionar outros sites por conta própria. Cole o link de uma obra num site feito com o tema Madara (WordPress), o mais comum entre sites de leitura. O KOMA confere se o site responde nesse formato antes de adicionar.")}
        </p>
        {move || {
            let custom = lista("custom");
            (!custom.is_empty()).then(|| view! {
                <ul class="koma-pref-list" data-custom-sources="">
                    {custom.into_iter().map(|s| {
                        let (id, nome) = (texto(&s, "/id"), texto(&s, "/name"));
                        view! {
                            <li class="flex items-center justify-between gap-3">
                                <span>
                                    <strong>{nome.clone()}</strong>
                                    <br />
                                    <span class="koma-note">{texto(&s, "/origin")}</span>
                                </span>
                                <button type="button" class="koma-outline-button" disabled=move || ocupado.get()
                                    on:click=move |_| {
                                        let pergunta = tv("Remover {name} das suas fontes? Capítulos já baixados continuam na biblioteca.", &[("name", &nome)]);
                                        let id = id.clone();
                                        spawn_local(async move {
                                            if api::confirmar(&pergunta).await {
                                                enviar("DELETE", json!({ "id": id }));
                                            }
                                        });
                                    }>
                                    {icone(i::TRASH, 16, "", false)}
                                    {t("Remover")}
                                </button>
                            </li>
                        }
                    }).collect_view()}
                </ul>
            })
        }}
        <form class="flex flex-wrap gap-2" on:submit=move |ev| {
            ev.prevent_default();
            enviar("POST", json!({ "url": url.get_untracked(), "name": nome.get_untracked() }));
        }>
            <input id="custom-source-url" type="url" required maxlength="500" placeholder=t("Link de uma obra no site")
                aria-label=t("Link de uma obra no site") class="koma-input min-w-0 flex-[2]"
                prop:value=move || url.get() on:input=move |ev| url.set(event_target_value(&ev)) />
            <input id="custom-source-name" maxlength="40" placeholder=t("Nome (opcional)") aria-label=t("Nome da fonte")
                class="koma-input min-w-0 flex-1"
                prop:value=move || nome.get() on:input=move |ev| nome.set(event_target_value(&ev)) />
            <button class="koma-button" disabled=move || ocupado.get() || url.with(|u| u.trim().is_empty())>
                {move || if ocupado.get() { icone(i::LOADER, 18, "animate-spin", false).into_any() } else { icone(i::PLUS, 18, "", false).into_any() }}
                {t("Adicionar fonte")}
            </button>
        </form>
        {move || {
            let locais: Vec<String> = lista("local").iter().map(|l| texto(l, "/name")).collect();
            (!locais.is_empty()).then(|| view! {
                <p class="koma-note">{tv("Conectores locais carregados: {names}.", &[("names", &locais.join(", "))])}</p>
            })
        }}
        <p class="koma-note">
            {t("Ao usar sites não oficiais, você assume a responsabilidade pelo uso e deve respeitar os direitos autorais e os termos de cada site. Sempre que puder, apoie os autores nas plataformas oficiais.")}
        </p>
        <p role="status" aria-live="polite" class="text-sm">{move || aviso.get()}</p>
    }
}

/// Coleta em segundo plano: bandeja, início com o computador, procura diária e avisos.
pub fn segundo_plano() -> impl IntoView {
    let valor = RwSignal::new(None::<Value>);
    let ocupado = RwSignal::new(false);
    let aviso = RwSignal::new(String::new());
    consultar(
        "/api/local/background",
        valor,
        aviso,
        "Não foi possível consultar as preferências.",
    );
    let salvar = move |mudanca: Value| {
        ocupado.set(true);
        aviso.set(String::new());
        spawn_local(async move {
            match api::pedir("PUT", "/api/local/background", Some(&mudanca)).await {
                Ok((200..=299, v)) => {
                    valor.set(Some(v));
                    aviso.set(t("Salvo."));
                }
                _ => aviso.set(t("Não foi possível salvar.")),
            }
            ocupado.set(false);
        });
    };
    let campo =
        move |c: &'static str| move || valor.with(|v| v.as_ref().is_some_and(|v| sim(v, c)));
    let travado = move || ocupado.get() || valor.with(|v| v.is_none());
    view! {
        <div class="flex flex-col gap-4">
            {chave("background-tray", "Continuar no ícone da bandeja ao fechar a janela",
                "O KOMA segue baixando e preparando capítulos. Para encerrar de vez, use Sair no menu do ícone ou no menu KOMA. Sem ícone na barra do sistema, abra o KOMA pelo menu de aplicativos para ver a janela de novo.",
                campo("/tray"), travado, move |on| salvar(if on { json!({ "tray": true }) } else { json!({ "tray": false, "autostart": false }) }))}
            {chave("background-autostart", "Iniciar com o computador", "Abre escondido na bandeja, sem mostrar a janela.",
                campo("/autostart"), move || travado() || !campo("/tray")(), move |on| salvar(json!({ "autostart": on })))}
            <div class="space-y-1">
                <label for="background-hour" class="text-sm font-medium">{t("Procurar capítulos novos")}</label>
                <select id="background-hour" class=SELECAO_CURTA disabled=travado
                    prop:value=move || valor.with(|v| {
                        v.as_ref().and_then(|v| v.get("checkHour")).and_then(Value::as_i64)
                            .map_or("off".to_string(), |h| h.to_string())
                    })
                    on:change=move |ev| {
                        let v = event_target_value(&ev);
                        salvar(json!({ "checkHour": v.parse::<i64>().ok() }));
                    }>
                    <option value="off">{t("Só quando eu pedir")}</option>
                    {(0..24).map(|h| view! {
                        <option value=h.to_string()>{tv("Todo dia a partir das {hour}h", &[("hour", &format!("{h:02}"))])}</option>
                    }).collect_view()}
                </select>
                <p class="koma-note">
                    {t("Com o computador desligado nesse horário, a procura acontece quando o KOMA abrir depois dele. Os capítulos são preparados com prioridade baixa, no perfil de desempenho escolhido.")}
                </p>
            </div>
            {chave("background-notify", "Avisar quando um capítulo novo ficar pronto", "Clique no aviso para abrir o capítulo no leitor.",
                campo("/notify"), travado, move |on| salvar(json!({ "notify": on })))}
            <p role="status" aria-live="polite" class="text-sm">{move || aviso.get()}</p>
        </div>
    }
}

/// Conteúdo +18: desligado por padrão; para ligar, a pessoa confirma que é maior de idade.
pub fn conteudo_adulto() -> impl IntoView {
    let valor = RwSignal::new(None::<Value>);
    let ocupado = RwSignal::new(false);
    let aviso = RwSignal::new(String::new());
    consultar(
        "/api/local/adult",
        valor,
        aviso,
        "Não foi possível consultar as preferências.",
    );
    // A caixa já mudou na tela; ao recusar ou falhar, volta ao valor salvo direto no elemento,
    // porque o sinal não mudou e a tela não seria redesenhada.
    let voltar = move || {
        let salvo = valor.with(|v| v.as_ref().is_some_and(|v| sim(v, "/adult")));
        if let Some(e) = document()
            .get_element_by_id("content-adult")
            .and_then(|e| e.dyn_into::<web_sys::HtmlInputElement>().ok())
        {
            e.set_checked(salvo);
        }
    };
    let mudar = move |ligar: bool| {
        ocupado.set(true);
        aviso.set(String::new());
        spawn_local(async move {
            if ligar
                && !api::confirmar(&t(
                    "Mostrar obras +18 na busca? Confirme só se você tem 18 anos ou mais e se esse conteúdo é permitido onde você mora.",
                ))
                .await
            {
                voltar();
                ocupado.set(false);
                return;
            }
            match api::pedir("PUT", "/api/local/adult", Some(&json!({ "adult": ligar }))).await {
                Ok((200..=299, v)) => {
                    valor.set(Some(v));
                    aviso.set(t("Salvo."));
                }
                _ => {
                    voltar();
                    aviso.set(t("Não foi possível salvar."));
                }
            }
            ocupado.set(false);
        });
    };
    view! {
        <div class="flex flex-col gap-4">
            {chave("content-adult", "Mostrar obras +18 na busca",
                "Inclui obras eróticas e pornográficas do MangaDex nos resultados. Vem desligado; ao ligar, o KOMA pede a confirmação de idade.",
                move || valor.with(|v| v.as_ref().is_some_and(|v| sim(v, "/adult"))),
                move || ocupado.get() || valor.with(|v| v.is_none()), mudar)}
            <p role="status" aria-live="polite" class="text-sm">{move || aviso.get()}</p>
        </div>
    }
}

/// "Ler no celular": servidor só da rede de casa, com QR code e código de acesso.
pub fn celular() -> impl IntoView {
    let valor = RwSignal::new(None::<Value>);
    let ocupado = RwSignal::new(false);
    let aviso = RwSignal::new(String::new());
    consultar(
        "/api/local/mobile",
        valor,
        aviso,
        "Não foi possível consultar as preferências.",
    );
    let salvar = move |mudanca: Value| {
        ocupado.set(true);
        aviso.set(String::new());
        let renovar = mudanca.get("renew").is_some();
        spawn_local(async move {
            match api::pedir("PUT", "/api/local/mobile", Some(&mudanca)).await {
                Ok((200..=299, v)) => {
                    valor.set(Some(v));
                    if renovar {
                        aviso.set(t(
                            "Código novo. Os celulares conectados precisam entrar de novo.",
                        ));
                    }
                }
                _ => aviso.set(t("Não foi possível salvar.")),
            }
            ocupado.set(false);
        });
    };
    let ligado = move || valor.with(|v| v.as_ref().is_some_and(|v| sim(v, "/enabled")));
    view! {
        <div class="flex flex-col gap-4">
            {chave("mobile-enabled", "Ler no celular pelo Wi-Fi de casa",
                "O celular precisa estar na mesma rede Wi-Fi do computador e o KOMA precisa estar aberto (pode ser na bandeja). Nada fica disponível na internet. No celular só dá para ler e marcar como lido.",
                ligado, move || ocupado.get() || valor.with(|v| v.is_none()), move |on| salvar(json!({ "enabled": on })))}
            {move || valor.get().filter(|v| sim(v, "/enabled")).map(|v| {
                let enderecos: Vec<String> = v.get("addresses").and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
                let qr = v.get("qr").and_then(Value::as_str).filter(|q| !q.is_empty()).map(str::to_string);
                view! {
                    <div class="flex flex-wrap items-start gap-4" data-mobile-access="">
                        {qr.map(|q| view! {
                            <div class="border-2 border-[#141414] bg-white p-1" aria-label=t("QR code para abrir no celular") inner_html=q></div>
                        })}
                        <div class="flex flex-col gap-2 text-sm">
                            <p>{t("Aponte a câmera do celular para o QR code. Ou abra no navegador do celular:")}</p>
                            {if enderecos.is_empty() {
                                view! { <p class="koma-note">{t("Nenhuma rede local encontrada. Conecte o computador ao Wi-Fi ou ao roteador.")}</p> }.into_any()
                            } else {
                                enderecos.into_iter().map(|e| view! { <code class="text-base font-bold">{e}</code> }).collect_view().into_any()
                            }}
                            <p>
                                {t("Código de acesso:")}" "
                                <strong class="text-lg tracking-widest" data-mobile-code="">{texto(&v, "/code")}</strong>
                            </p>
                            <button type="button" class="koma-outline-button self-start" disabled=move || ocupado.get()
                                on:click=move |_| salvar(json!({ "renew": true }))>
                                {t("Trocar o código")}
                            </button>
                            <p class="koma-note">{t("No Windows, permita o KOMA nas redes privadas se o firewall perguntar.")}</p>
                        </div>
                    </div>
                }
            })}
            <p role="status" aria-live="polite" class="text-sm">{move || aviso.get()}</p>
        </div>
    }
}

/// Progresso de leitura no AniList (opcional), pelo OAuth oficial, sem senha.
pub fn anilist() -> impl IntoView {
    let estado = RwSignal::new(None::<Value>);
    let cliente = RwSignal::new(String::new());
    let token = RwSignal::new(String::new());
    let ocupado = RwSignal::new(false);
    let aviso = RwSignal::new(String::new());
    consultar(
        "/api/local/anilist",
        estado,
        aviso,
        "Não foi possível consultar as preferências.",
    );
    let enviar = move |metodo: &'static str, corpo: Option<Value>| {
        ocupado.set(true);
        aviso.set(String::new());
        spawn_local(async move {
            match api::pedir(metodo, "/api/local/anilist", corpo.as_ref()).await {
                Ok((200..=299, v)) => {
                    token.set(String::new());
                    if let Some(n) = v.pointer("/synced/updated") {
                        aviso.set(tv(
                            "Progresso enviado: {n} obra(s) atualizada(s) no AniList.",
                            &[("n", n)],
                        ));
                    }
                    estado.set(Some(v));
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
    let travado = move || ocupado.get();
    let corpo = move |e: Value| {
        if sim(&e, "/connected") {
            let nome = Some(texto(&e, "/viewer"))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "AniList".into());
            return view! {
                <p class="text-sm">{tv("Conectado como {name}.", &[("name", &nome)])}</p>
                <div class="flex flex-wrap gap-2">
                    <button type="button" class="koma-outline-button" disabled=travado
                        on:click=move |_| enviar("POST", Some(json!({ "sync": true })))>
                        {t("Enviar o progresso agora")}
                    </button>
                    <button type="button" class="koma-outline-button" disabled=travado on:click=move |_| enviar("DELETE", None)>
                        {t("Desconectar")}
                    </button>
                </div>
            }
            .into_any();
        }
        if texto(&e, "/clientId").is_empty() {
            return view! {
                <div class="space-y-1">
                    <label data-slot="label" class=ROTULO for="anilist-client">{t("ID do cliente do AniList")}</label>
                    <p class="koma-note">
                        {t("Crie um cliente em anilist.co/settings/developer com o endereço de retorno https://anilist.co/api/v2/oauth/pin e cole o número dele aqui.")}
                    </p>
                    <div class="flex flex-wrap gap-2">
                        <input data-slot="input" class=format!("{ENTRADA} max-w-48") id="anilist-client" inputmode="numeric"
                            disabled=travado prop:value=move || cliente.get() on:input=move |ev| cliente.set(event_target_value(&ev)) />
                        <button type="button" class="koma-outline-button"
                            disabled=move || travado() || cliente.with(|c| { let c = c.trim(); c.is_empty() || !c.bytes().all(|b| b.is_ascii_digit()) })
                            on:click=move |_| enviar("POST", Some(json!({ "clientId": cliente.get_untracked().trim() })))>
                            {t("Salvar")}
                        </button>
                    </div>
                </div>
            }
            .into_any();
        }
        let autorizar = Some(texto(&e, "/authorizeUrl")).filter(|u| !u.is_empty());
        view! {
            <p class="text-sm">{t("1. Abra o AniList e autorize o KOMA. 2. Copie o token que aparece e cole abaixo.")}</p>
            {autorizar.map(|u| view! {
                <a href=u target="_blank" rel="noreferrer" class="koma-outline-button self-start">{t("Autorizar no AniList")}</a>
            })}
            <div class="space-y-1">
                <label data-slot="label" class=ROTULO for="anilist-token">{t("Token do AniList")}</label>
                <div class="flex flex-wrap gap-2">
                    <input data-slot="input" class=format!("{ENTRADA} min-w-0 flex-1") id="anilist-token" type="password"
                        autocomplete="off" disabled=travado prop:value=move || token.get()
                        on:input=move |ev| token.set(event_target_value(&ev)) />
                    <button type="button" class="koma-outline-button"
                        disabled=move || travado() || token.with(|x| x.trim().chars().count() < 20)
                        on:click=move |_| enviar("POST", Some(json!({ "token": token.get_untracked().trim() })))>
                        {t("Conectar")}
                    </button>
                </div>
            </div>
        }
        .into_any()
    };
    move || {
        match estado.get() {
        None if aviso.with(|a| a.is_empty()) => esqueleto_prefs().into_any(),
        None => view! { <p class="koma-note">{move || aviso.get()}</p> }.into_any(),
        Some(e) => view! {
            <div class="flex flex-col gap-3">
                <p class="koma-note">
                    {t("Opcional. Ao marcar um capítulo como lido, o KOMA atualiza o seu progresso no AniList (só aumenta). Você autoriza no site do AniList; o KOMA nunca vê a sua senha.")}
                </p>
                {corpo(e)}
                <p role="status" aria-live="polite" class="text-sm">{move || aviso.get()}</p>
            </div>
        }
        .into_any(),
    }
    }
}

const IDIOMAS_TELA: [(&str, &str); 3] = [
    ("pt-BR", "Português (Brasil)"),
    ("en", "English"),
    ("es", "Español"),
];
/// O desenho do texto nas páginas usa fontes latinas; por isso só idiomas latinos.
const IDIOMAS_DESTINO: [(&str, &str); 6] = [
    ("pt-br", "Português (Brasil)"),
    ("en", "English"),
    ("es", "Español"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("it", "Italiano"),
];

/// Idioma das telas e idioma para o qual as novas obras são traduzidas.
pub fn idioma() -> impl IntoView {
    let valor = RwSignal::new(None::<Value>);
    let ocupado = RwSignal::new(false);
    let aviso = RwSignal::new(String::new());
    consultar(
        "/api/local/language",
        valor,
        aviso,
        "Não foi possível consultar o idioma.",
    );
    let salvar = move |campo: &'static str, codigo: String| {
        ocupado.set(true);
        aviso.set(String::new());
        spawn_local(async move {
            match api::pedir(
                "PUT",
                "/api/local/language",
                Some(&json!({ campo: codigo })),
            )
            .await
            {
                Ok((200..=299, v)) => {
                    valor.set(Some(v));
                    // Troca de idioma da interface: recarrega para todas as telas mudarem juntas.
                    if campo == "ui" {
                        if let Some(w) = web_sys::window() {
                            let _ = w.location().reload();
                        }
                    } else {
                        aviso.set(t("Salvo. As próximas obras que você adicionar serão traduzidas para este idioma."));
                    }
                }
                _ => aviso.set(t("Não foi possível salvar o idioma.")),
            }
            ocupado.set(false);
        });
    };
    let seletor = move |id: &'static str,
                        rotulo: &'static str,
                        campo: &'static str,
                        opcoes: &'static [(&'static str, &'static str)]| {
        view! {
            <label class="flex flex-col gap-1 text-sm">
                {t(rotulo)}
                <select id=id class=SELECAO_CURTA disabled=move || ocupado.get()
                    prop:value=move || valor.with(|v| v.as_ref().map(|v| texto(v, &format!("/{campo}"))).unwrap_or_default())
                    on:change=move |ev| salvar(campo, event_target_value(&ev))>
                    {opcoes.iter().map(|&(codigo, nome)| view! { <option value=codigo>{nome}</option> }).collect_view()}
                </select>
            </label>
        }
    };
    move || {
        if valor.with(|v| v.is_none()) {
            return view! { <p class="koma-note">{t("Consultando…")}</p> }.into_any();
        }
        view! {
            {seletor("ui-language", "Idioma das telas", "ui", &IDIOMAS_TELA)}
            {seletor("target-language", "Traduzir as novas obras para", "target", &IDIOMAS_DESTINO)}
            <p class="koma-note">
                {t("Cada obra guarda o idioma escolhido quando foi adicionada. As obras que já estão na biblioteca continuam no idioma delas. Capítulos encontrados já nesse idioma são usados sem tradução.")}
            </p>
            <p role="status" aria-live="polite" class="text-sm">{move || aviso.get()}</p>
        }
        .into_any()
    }
}

/// Liga e desliga o fundo que reage ao mouse. Fica só neste computador.
pub fn aparencia() -> impl IntoView {
    let prefs = RwSignal::new(crate::fundo::ler());
    let mudar = move |f: fn(&mut crate::fundo::Prefs, bool), on: bool| {
        prefs.update(|p| f(p, on));
        crate::fundo::salvar(prefs.get_untracked());
    };
    view! {
        {chave("", "Fundo que reage ao mouse",
            "A retícula engrossa em volta do ponteiro. Nunca aparece no leitor, pausa quando a janela perde o foco e fica parada se o sistema pedir menos movimento.",
            move || prefs.get().live, || false, move |on| mudar(|p, on| p.live = on, on))}
        {chave("", "Mancha de tinta seguindo o ponteiro",
            "Uma gota de nanquim acompanha o mouse e espirra respingos em movimentos rápidos.",
            move || prefs.get().ink, move || !prefs.get().live, move |on| mudar(|p, on| p.ink = on, on))}
    }
}
