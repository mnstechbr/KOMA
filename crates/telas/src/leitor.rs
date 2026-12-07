//! A tela da seção: cabeçalho, informações, categoria, estatísticas e a grade de páginas.
//! O modo de leitura fica em `leitura.rs`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use wasm_bindgen::JsCast;

use crate::api::{obter, pedir};
use crate::baloes::{Interacao, efeito_cores, sobreposicao};
use crate::estilo::*;
use crate::icones as i;
use crate::leitura::leitura;
use crate::modelo::*;
use crate::sugestoes::{Sugestao, buscar as buscar_sugestoes, fim_da_grade};
use crate::tour::{LEITOR, passeio};

const GRADE_INICIAL: usize = 20;
const GRADE_LOTE: usize = 20;
pub(crate) const DIALOGO_FUNDO: &str = "data-[state=open]:animate-in data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=open]:fade-in-0 fixed inset-0 z-90 bg-black/50";
const DIALOGO: &str = "bg-background data-[state=open]:animate-in data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=open]:fade-in-0 data-[state=closed]:zoom-out-95 data-[state=open]:zoom-in-95 fixed top-[50%] left-[50%] z-90 grid w-full max-w-[calc(100%-2rem)] translate-x-[-50%] translate-y-[-50%] gap-4 rounded-lg border p-6 shadow-lg duration-200 sm:max-w-lg";
pub(crate) const ITEM_CMD: &str = "data-[selected=true]:bg-accent data-[selected=true]:text-accent-foreground [&_svg:not([class*='text-'])]:text-muted-foreground relative flex cursor-default items-center gap-2 rounded-sm px-2 py-1.5 text-sm outline-hidden select-none data-[disabled=true]:pointer-events-none data-[disabled=true]:opacity-50 [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4";

/// Um ícone do Lucide com as classes que o React punha.
pub fn ic(icone: (&'static str, &'static str), cls: impl Into<String>) -> impl IntoView {
    let classe = format!("lucide lucide-{} {}", icone.0, cls.into());
    view! {
        <svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none"
            stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"
            aria-hidden="true" class=classe inner_html=icone.1></svg>
    }
}

/// Todo o estado da tela; só sinais, então copiar é de graça.
#[derive(Clone, Copy)]
pub struct Estado {
    pub id: u64,
    pub voltar: StoredValue<String>,
    pub secao: RwSignal<Option<Secao>>,
    pub imagens: Memo<Vec<Imagem>>,
    pub carregando: RwSignal<bool>,
    pub consultando: RwSignal<bool>,
    pub erro: RwSignal<String>,
    pub sucesso: RwSignal<String>,
    pub sinc: RwSignal<Option<f64>>,
    pub forcar_ate: StoredValue<f64>,
    pub auto: RwSignal<bool>,
    pub auto_tentou: StoredValue<(bool, bool)>,
    pub acao_fila: RwSignal<Option<&'static str>>,
    pub estat: RwSignal<Option<Estatisticas>>,
    pub estat_aberta: RwSignal<bool>,
    pub estat_carregando: RwSignal<bool>,
    pub estat_erro: RwSignal<String>,
    pub categoria: RwSignal<String>,
    pub opcoes: RwSignal<Vec<String>>,
    pub prefs: RwSignal<Value>,
    pub cat_carregando: RwSignal<bool>,
    pub cat_salvando: RwSignal<bool>,
    pub cat_aberta: RwSignal<bool>,
    pub cat_busca: RwSignal<String>,
    pub cat_destaque: RwSignal<usize>,
    pub cat_pular: StoredValue<bool>,
    pub cat_excluir: RwSignal<String>,
    pub cat_dialogo: RwSignal<bool>,
    pub cat_excluindo: RwSignal<bool>,
    pub editando_nome: RwSignal<bool>,
    pub nome: RwSignal<String>,
    pub renomeando: RwSignal<bool>,
    pub excluir_dialogo: RwSignal<bool>,
    pub excluindo: RwSignal<bool>,
    pub visiveis: RwSignal<usize>,
    pub lidas: RwSignal<BTreeSet<u64>>,
    pub progresso_sinc: StoredValue<Option<bool>>,
    pub leitura: RwSignal<bool>,
    pub pagina: RwSignal<usize>,
    pub zoom: RwSignal<i32>,
    pub modo: RwSignal<Modo>,
    pub texto: RwSignal<Texto>,
    pub aa_aberto: RwSignal<bool>,
    pub baloes: RwSignal<EstadoBaloes>,
    pub baloes_prontos: RwSignal<bool>,
    pub baloes_do_servidor: StoredValue<bool>,
    pub prefs_aplicadas: StoredValue<bool>,
    pub ultimo_salvo: StoredValue<String>,
    pub carregadas: RwSignal<HashSet<String>>,
    pub tamanhos: RwSignal<HashMap<u64, (f64, f64)>>,
    pub reveladas: RwSignal<HashSet<u64>>,
    pub ia: Interacao,
    pub sugestoes: RwSignal<Vec<Sugestao>>,
    pub sug_aberta: RwSignal<bool>,
    /// Título, descrição e detalhes do aviso de limite (nada o abre hoje).
    pub limite: RwSignal<Option<(String, String, String)>>,
}

pub fn url(secao: u64, img: &Imagem) -> String {
    let tipo = if traduzida(img) {
        "translated"
    } else {
        "original"
    };
    format!("/api/sections/{secao}/images/{}/{tipo}/view", img.id)
}

/// O tamanho em que as caixas do OCR foram medidas: o da imagem carregada, senão o guardado.
pub fn referencia(e: Estado, img: &Imagem) -> (f64, f64) {
    e.tamanhos.with(|t| t.get(&img.id).copied()).unwrap_or((
        img.translated_width.unwrap_or(0.0),
        img.translated_height.unwrap_or(0.0),
    ))
}

pub fn data_br(v: &str) -> String {
    let d = js_sys::Date::new(&v.into());
    if d.get_time().is_nan() {
        return v.to_string();
    }
    d.to_locale_string("pt-BR", &wasm_bindgen::JsValue::UNDEFINED)
        .into()
}

fn hora_br(ms: f64) -> String {
    js_sys::Date::new(&ms.into())
        .to_locale_time_string("pt-BR")
        .into()
}

pub fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

pub fn sem_acesso() {
    let local = web_sys::window().map(|w| w.location());
    let caminho = local
        .map(|l| {
            format!(
                "{}{}",
                l.pathname().unwrap_or_default(),
                l.search().unwrap_or_default()
            )
        })
        .unwrap_or_default();
    let mut href = "/inicio/secoes?expired=1".to_string();
    if caminho.starts_with('/') {
        href.push_str("&redirect=");
        href.push_str(&String::from(js_sys::encode_uri_component(&caminho)));
    }
    crate::trocar(&href);
}

/// Marca as páginas como lidas e guarda no navegador, como antes.
pub fn marcar_lidas(e: Estado, ids: &[u64]) {
    let mut mudou = false;
    e.lidas.update(|l| {
        for id in ids {
            mudou |= l.insert(*id);
        }
    });
    if mudou {
        let lista: Vec<u64> = e.lidas.get_untracked().into_iter().collect();
        if let Some(s) = storage() {
            let _ = s.set_item(
                &format!("{PREFIXO_PAGINAS_LIDAS}{}", e.id),
                &serde_json::to_string(&lista).unwrap_or_default(),
            );
        }
    }
}

pub fn agora() -> f64 {
    js_sys::Date::now()
}

async fn carregar(e: Estado, silencioso: bool) {
    if silencioso {
        e.consultando.set(true);
    } else {
        e.carregando.set(true);
    }
    match obter(&format!("/api/sections/{}", e.id)).await {
        Ok((401, _)) => sem_acesso(),
        Ok((s, v)) if (200..300).contains(&s) => match serde_json::from_value::<Secao>(v) {
            Ok(secao) => {
                e.secao.set(Some(secao));
                e.sinc.set(Some(agora()));
            }
            Err(_) if !silencioso => e.erro.set("Erro ao carregar seção.".into()),
            Err(_) => {}
        },
        Ok((_, v)) => {
            if !silencioso {
                e.erro
                    .set(mensagem(&v, "Não foi possível carregar a seção."));
            }
        }
        Err(_) if !silencioso => e.erro.set("Erro ao carregar seção.".into()),
        Err(_) => {}
    }
    e.consultando.set(false);
    e.carregando.set(false);
}

async fn carregar_estat(e: Estado) {
    e.estat_carregando.set(true);
    e.estat_erro.set(String::new());
    match obter(&format!("/api/sections/{}/stats", e.id)).await {
        Ok((401, _)) => sem_acesso(),
        Ok((s, v)) if (200..300).contains(&s) => e.estat.set(Some(Estatisticas::de(&v))),
        Ok((_, v)) => e.estat_erro.set(mensagem(
            &v,
            "Não foi possível carregar estatísticas da seção.",
        )),
        Err(_) => e
            .estat_erro
            .set("Erro ao carregar estatísticas da seção.".into()),
    }
    e.estat_carregando.set(false);
}

fn aplicar_categoria(e: Estado, v: &Value) {
    e.categoria.set(normalizar_categoria(
        v.get("category").and_then(Value::as_str).unwrap_or(""),
    ));
    e.opcoes.set(opcoes_categoria(v));
    if let Some(p) = v.get("category_preferences") {
        e.prefs.set(p.clone());
    }
}

async fn carregar_categoria(e: Estado) {
    e.cat_carregando.set(true);
    match obter(&format!("/api/sections/{}/category", e.id)).await {
        Ok((401, _)) => sem_acesso(),
        Ok((s, v)) if (200..300).contains(&s) => aplicar_categoria(e, &v),
        _ => {
            e.categoria.set(String::new());
            e.opcoes.set(Vec::new());
        }
    }
    e.cat_carregando.set(false);
}

async fn salvar_categoria(e: Estado, valor: String) {
    e.cat_salvando.set(true);
    let corpo =
        json!({ "category": if valor.is_empty() { Value::Null } else { Value::String(valor) } });
    match pedir(
        "PUT",
        &format!("/api/sections/{}/category", e.id),
        Some(&corpo),
    )
    .await
    {
        Ok((401, _)) => sem_acesso(),
        Ok((s, v)) if (200..300).contains(&s) => {
            aplicar_categoria(e, &v);
            e.cat_busca.set(String::new());
            crate::avisar("success", &mensagem(&v, "Categoria salva com sucesso."));
        }
        Ok((_, v)) => crate::avisar(
            "error",
            &mensagem(&v, "Não foi possível salvar a categoria."),
        ),
        Err(_) => crate::avisar("error", "Erro ao salvar categoria."),
    }
    e.cat_salvando.set(false);
}

async fn excluir_categoria(e: Estado) {
    let alvo = normalizar_categoria(&e.cat_excluir.get_untracked());
    if alvo.is_empty() {
        e.cat_dialogo.set(false);
        return;
    }
    e.cat_excluindo.set(true);
    let corpo = json!({ "category": alvo });
    match pedir(
        "DELETE",
        &format!("/api/sections/{}/category", e.id),
        Some(&corpo),
    )
    .await
    {
        Ok((401, _)) => sem_acesso(),
        Ok((s, v)) if (200..300).contains(&s) => {
            aplicar_categoria(e, &v);
            e.cat_busca.set(String::new());
            e.cat_dialogo.set(false);
            e.cat_excluir.set(String::new());
            let n = v
                .get("deleted_sections_count")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .max(0.0)
                .floor();
            let padrao = if n > 0.0 {
                format!("Categoria removida. {n} seção(ões) ficaram sem categoria.")
            } else {
                "Categoria removida com sucesso.".into()
            };
            let texto = v
                .get("message")
                .and_then(Value::as_str)
                .filter(|m| !m.is_empty());
            crate::avisar("success", texto.unwrap_or(&padrao));
        }
        Ok((_, v)) => crate::avisar(
            "error",
            &mensagem(&v, "Não foi possível excluir a categoria."),
        ),
        Err(_) => crate::avisar("error", "Erro ao excluir categoria."),
    }
    e.cat_excluindo.set(false);
}

fn escolher_categoria(e: Estado, valor: &str) {
    let valor = normalizar_categoria(valor);
    e.cat_pular.set_value(true);
    fechar_categoria(e);
    spawn_local(salvar_categoria(e, valor));
}

/// Fechar o seletor salva o que foi digitado, a não ser que um item tenha sido escolhido.
fn fechar_categoria(e: Estado) {
    if !e.cat_aberta.get_untracked() {
        return;
    }
    if e.cat_pular.get_value() {
        e.cat_pular.set_value(false);
    } else {
        let busca = normalizar_categoria(&e.cat_busca.get_untracked());
        if !busca.is_empty() {
            spawn_local(salvar_categoria(e, busca));
        }
    }
    e.cat_busca.set(String::new());
    e.cat_aberta.set(false);
}

async fn acao_fila(e: Estado, reprocessar: bool, silencioso: bool) -> bool {
    let Some(s) = e.secao.get_untracked() else {
        return false;
    };
    e.erro.set(String::new());
    if !silencioso {
        e.sucesso.set(String::new());
    }
    e.acao_fila
        .set(Some(if reprocessar { "reprocess" } else { "queue" }));
    let (url, nao_deu, deu, falha) = if reprocessar {
        let p = if s.provider_lang.trim().is_empty() {
            "google"
        } else {
            s.provider_lang.trim()
        };
        (
            format!(
                "/api/sections/{}/reprocess?v2=true&provider_lang={}",
                s.id,
                js_sys::encode_uri_component(p)
            ),
            "Não foi possível reprocessar a seção.",
            "Reprocessamento iniciado com sucesso.",
            "Erro ao reprocessar seção.",
        )
    } else {
        (
            format!("/api/sections/{}/queue?v2=true", s.id),
            "Não foi possível processar a seção.",
            "Seção enviada para processamento com sucesso.",
            "Erro ao processar seção.",
        )
    };
    let ok = match pedir("POST", &url, None).await {
        Ok((401, _)) => {
            sem_acesso();
            false
        }
        Ok((st, v)) if (200..300).contains(&st) => {
            if !silencioso {
                e.sucesso.set(mensagem(&v, deu));
            }
            e.forcar_ate.set_value(agora() + 90_000.0);
            carregar(e, true).await;
            true
        }
        Ok((_, v)) => {
            e.erro.set(mensagem(&v, nao_deu));
            false
        }
        Err(_) => {
            e.erro.set(falha.into());
            false
        }
    };
    e.acao_fila.set(None);
    ok
}

async fn renomear(e: Estado) {
    let Some(s) = e.secao.get_untracked() else {
        return;
    };
    let nome = e.nome.get_untracked().trim().to_string();
    if nome.is_empty() {
        e.erro.set("Informe o nome da seção.".into());
        return;
    }
    if nome == s.name {
        e.editando_nome.set(false);
        return;
    }
    e.erro.set(String::new());
    e.sucesso.set(String::new());
    e.renomeando.set(true);
    match pedir(
        "PATCH",
        &format!("/api/sections/{}/name", s.id),
        Some(&json!({ "name": nome })),
    )
    .await
    {
        Ok((401, _)) => sem_acesso(),
        Ok((st, v)) if (200..300).contains(&st) => {
            let texto = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
            let novo = texto("name").unwrap_or(nome);
            e.secao.update(|s| {
                if let Some(s) = s {
                    s.name = novo.clone();
                    if let Some(x) = texto("status") {
                        s.status = x;
                    }
                    if let Some(x) = texto("updated_at") {
                        s.updated_at = x;
                    }
                }
            });
            e.nome.set(novo);
            e.sucesso
                .set(mensagem(&v, "Nome da seção atualizado com sucesso."));
            e.editando_nome.set(false);
        }
        Ok((_, v)) => e
            .erro
            .set(mensagem(&v, "Não foi possível atualizar o nome da seção.")),
        Err(_) => e.erro.set("Erro ao atualizar nome da seção.".into()),
    }
    e.renomeando.set(false);
}

async fn excluir_secao(e: Estado) {
    e.erro.set(String::new());
    e.sucesso.set(String::new());
    e.excluindo.set(true);
    match pedir("DELETE", &format!("/api/sections/{}", e.id), None).await {
        Ok((401, _)) => sem_acesso(),
        Ok((st, _)) if (200..300).contains(&st) => {
            e.excluir_dialogo.set(false);
            crate::trocar(&e.voltar.get_value());
        }
        Ok((_, v)) => e
            .erro
            .set(mensagem(&v, "Não foi possível remover a seção.")),
        Err(_) => e.erro.set("Erro ao remover seção.".into()),
    }
    e.excluindo.set(false);
}

pub fn abrir_leitura(e: Estado, pagina: usize) {
    if let Some(m) = e.prefs.with_untracked(modo_padrao) {
        e.modo.set(m);
    }
    e.pagina.set(pagina);
    e.zoom.set(100);
    e.aa_aberto.set(false);
    e.ia.reiniciar();
    e.leitura.set(true);
}

fn criar_estado(id: u64) -> Estado {
    let secao = RwSignal::new(None::<Secao>);
    let imagens = Memo::new(move |_| {
        secao.with(|s| {
            let mut v = s.as_ref().map(|s| s.images.clone()).unwrap_or_default();
            v.sort_by(|a, b| a.order_index.total_cmp(&b.order_index));
            v
        })
    });
    let busca = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .unwrap_or_default();
    let lidas = storage()
        .and_then(|s| {
            s.get_item(&format!("{PREFIXO_PAGINAS_LIDAS}{id}"))
                .ok()
                .flatten()
        })
        .map(|t| ler_paginas_lidas(&t))
        .unwrap_or_default();
    Estado {
        id,
        voltar: StoredValue::new(endereco_biblioteca(&busca)),
        secao,
        imagens,
        carregando: RwSignal::new(true),
        consultando: RwSignal::new(false),
        erro: RwSignal::new(String::new()),
        sucesso: RwSignal::new(String::new()),
        sinc: RwSignal::new(None),
        forcar_ate: StoredValue::new(0.0),
        auto: RwSignal::new(false),
        auto_tentou: StoredValue::new((false, false)),
        acao_fila: RwSignal::new(None),
        estat: RwSignal::new(None),
        estat_aberta: RwSignal::new(false),
        estat_carregando: RwSignal::new(false),
        estat_erro: RwSignal::new(String::new()),
        categoria: RwSignal::new(String::new()),
        opcoes: RwSignal::new(Vec::new()),
        prefs: RwSignal::new(Value::Null),
        cat_carregando: RwSignal::new(false),
        cat_salvando: RwSignal::new(false),
        cat_aberta: RwSignal::new(false),
        cat_busca: RwSignal::new(String::new()),
        cat_destaque: RwSignal::new(0),
        cat_pular: StoredValue::new(false),
        cat_excluir: RwSignal::new(String::new()),
        cat_dialogo: RwSignal::new(false),
        cat_excluindo: RwSignal::new(false),
        editando_nome: RwSignal::new(false),
        nome: RwSignal::new(String::new()),
        renomeando: RwSignal::new(false),
        excluir_dialogo: RwSignal::new(false),
        excluindo: RwSignal::new(false),
        visiveis: RwSignal::new(GRADE_INICIAL),
        lidas: RwSignal::new(lidas),
        progresso_sinc: StoredValue::new(None),
        leitura: RwSignal::new(false),
        pagina: RwSignal::new(0),
        zoom: RwSignal::new(100),
        modo: RwSignal::new(Modo::Paginado),
        texto: RwSignal::new(Texto::Traduzido),
        aa_aberto: RwSignal::new(false),
        baloes: RwSignal::new(EstadoBaloes::default()),
        baloes_prontos: RwSignal::new(false),
        baloes_do_servidor: StoredValue::new(false),
        prefs_aplicadas: StoredValue::new(false),
        ultimo_salvo: StoredValue::new(String::new()),
        carregadas: RwSignal::new(HashSet::new()),
        tamanhos: RwSignal::new(HashMap::new()),
        reveladas: RwSignal::new(HashSet::new()),
        ia: Interacao::nova(),
        sugestoes: RwSignal::new(Vec::new()),
        sug_aberta: RwSignal::new(false),
        limite: RwSignal::new(None),
    }
}

/// Os efeitos que vivem enquanto a tela está montada: consulta periódica, preferências,
/// estado dos balões, progresso de leitura e processamento automático.
fn efeitos(e: Estado) {
    efeito_cores(e);
    buscar_sugestoes(e);
    spawn_local(carregar(e, false));
    spawn_local(carregar_categoria(e));
    spawn_local(async move {
        let ligado = matches!(
            obter("/api/user/preferences/auto-processing").await,
            Ok((s, v)) if (200..300).contains(&s) && v.get("auto_processing_enabled") == Some(&Value::Bool(true))
        );
        e.auto.set(ligado);
    });
    spawn_local(async move {
        if let Ok((s, v)) = obter(&format!("/api/sections/{}/ocr-overlay-state", e.id)).await {
            if s == 401 {
                sem_acesso();
                return;
            }
            if let Some(estado) = v.get("state").and_then(EstadoBaloes::de) {
                e.baloes_do_servidor.set_value(true);
                e.ultimo_salvo.set_value(estado.corpo().to_string());
                e.baloes.set(estado);
            }
        }
        e.baloes_prontos.set(true);
    });

    // Consulta a cada 4 s enquanto há páginas na fila ou logo depois de mandar processar.
    let ativo = move || {
        let (f, p) = e
            .secao
            .with_untracked(|s| s.as_ref().map(contagem_fila).unwrap_or_default());
        f + p > 0 || agora() < e.forcar_ate.get_value()
    };
    if let Ok(h) = set_interval_with_handle(
        move || {
            if ativo() && !e.consultando.get_untracked() {
                spawn_local(carregar(e, true));
            }
        },
        Duration::from_millis(4000),
    ) {
        on_cleanup(move || h.clear());
    }
    // Quando o processamento acaba, uma última consulta para pegar o resultado.
    let antes = StoredValue::new(false);
    Effect::new(move |_| {
        let (f, p) = e
            .secao
            .with(|s| s.as_ref().map(contagem_fila).unwrap_or_default());
        let agora_ativo = f + p > 0;
        if antes.get_value() && !agora_ativo && agora() >= e.forcar_ate.get_value() {
            set_timeout(
                move || spawn_local(carregar(e, true)),
                Duration::from_millis(1500),
            );
        }
        antes.set_value(agora_ativo);
    });

    // Estatísticas: ao carregar a seção e ao abrir o painel.
    let estat_pedida = StoredValue::new(false);
    Effect::new(move |_| {
        let tem = e.secao.with(Option::is_some);
        let aberta = e.estat_aberta.get();
        if tem && (aberta || !estat_pedida.get_value()) {
            estat_pedida.set_value(true);
            spawn_local(carregar_estat(e));
        }
    });

    // Ajustes da categoria valem só se a seção ainda não tem os seus.
    Effect::new(move |_| {
        let prefs = e.prefs.get();
        if !e.baloes_prontos.get()
            || e.baloes_do_servidor.get_value()
            || e.prefs_aplicadas.get_value()
            || prefs.is_null()
        {
            return;
        }
        e.prefs_aplicadas.set_value(true);
        if let Some(a) = Ajustes::de(&prefs) {
            e.baloes.update(|b| b.ajustes = a);
            e.ultimo_salvo
                .set_value(e.baloes.with_untracked(|b| b.corpo().to_string()));
        }
    });

    // Guarda o estado dos balões 700 ms depois da última mudança.
    let espera = StoredValue::new(None::<TimeoutHandle>);
    Effect::new(move |_| {
        let corpo = e.baloes.with(|b| b.corpo());
        if !e.baloes_prontos.get() {
            return;
        }
        let texto = corpo.to_string();
        if texto == e.ultimo_salvo.get_value() {
            return;
        }
        if let Some(h) = espera.get_value() {
            h.clear();
        }
        let h = set_timeout_with_handle(
            move || {
                spawn_local(async move {
                    let url = format!("/api/sections/{}/ocr-overlay-state", e.id);
                    match pedir("PUT", &url, Some(&json!({ "state": corpo }))).await {
                        Ok((401, _)) => sem_acesso(),
                        Ok((s, _)) if (200..300).contains(&s) => e.ultimo_salvo.set_value(texto),
                        _ => {}
                    }
                });
            },
            Duration::from_millis(700),
        )
        .ok();
        espera.set_value(h);
    });

    // Seção lida a partir de 70%: avisa a biblioteca e o servidor.
    Effect::new(move |_| {
        let imagens = e.imagens.get();
        if imagens.is_empty() {
            return;
        }
        let feita = e.lidas.with(|l| secao_lida(l, &imagens));
        if let Some(s) = storage() {
            let chave = format!("{PREFIXO_SECAO_LIDA}{}", e.id);
            let _ = if feita {
                s.set_item(&chave, "done")
            } else {
                s.remove_item(&chave)
            };
        }
        if let Some(w) = web_sys::window() {
            let init = web_sys::CustomEventInit::new();
            init.set_detail(&serde_wasm(&json!({ "sectionId": e.id, "done": feita })));
            if let Ok(ev) = web_sys::CustomEvent::new_with_event_init_dict(
                "section-read-progress-updated",
                &init,
            ) {
                let _ = w.dispatch_event(&ev);
            }
        }
        if e.progresso_sinc.get_value() == Some(feita) {
            return;
        }
        e.progresso_sinc.set_value(Some(feita));
        spawn_local(async move {
            let url = format!("/api/sections/{}/read-progress", e.id);
            if pedir("PUT", &url, Some(&json!({ "done": feita })))
                .await
                .is_err()
            {
                e.progresso_sinc.set_value(None);
            }
        });
    });

    // Processamento automático: tenta uma vez reprocessar as falhas ou mandar para a fila.
    Effect::new(move |_| {
        if !e.auto.get() || e.carregando.get() || e.acao_fila.get().is_some() {
            return;
        }
        let Some((fila, falha)) = e.secao.with(|s| {
            s.as_ref()
                .map(|s| (estado_fila(s), s.images.iter().any(falhou)))
        }) else {
            return;
        };
        if fila.na_fila {
            return;
        }
        let (reproc, enviou) = e.auto_tentou.get_value();
        if falha {
            if !reproc {
                e.auto_tentou.set_value((true, enviou));
                spawn_local(async move {
                    acao_fila(e, true, true).await;
                });
            }
        } else if fila.pode_enviar && !enviou {
            e.auto_tentou.set_value((reproc, true));
            spawn_local(async move {
                acao_fila(e, false, true).await;
            });
        }
    });

    // Fecha o seletor de categoria ao clicar fora; Esc fecha seletor e diálogos.
    let fora = window_event_listener(leptos::ev::pointerdown, move |ev| {
        if !e.cat_aberta.get_untracked() {
            return;
        }
        let dentro = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|el| el.closest("[data-cat-raiz]").ok().flatten())
            .is_some();
        if !dentro {
            fechar_categoria(e);
        }
    });
    let esc = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() != "Escape" {
            return;
        }
        if e.cat_aberta.get_untracked() {
            fechar_categoria(e);
        } else if e.cat_dialogo.get_untracked() && !e.cat_excluindo.get_untracked() {
            e.cat_dialogo.set(false);
            e.cat_excluir.set(String::new());
        } else if e.excluir_dialogo.get_untracked() && !e.excluindo.get_untracked() {
            e.excluir_dialogo.set(false);
        }
    });
    on_cleanup(move || {
        fora.remove();
        esc.remove();
    });
}

fn serde_wasm(v: &Value) -> wasm_bindgen::JsValue {
    js_sys::JSON::parse(&v.to_string()).unwrap_or(wasm_bindgen::JsValue::NULL)
}

pub fn leitor(id: u64) -> impl IntoView {
    let e = criar_estado(id);
    efeitos(e);
    // Um Memo: a atualização periódica da seção não pode redesenhar o modo de leitura inteiro.
    let lendo = Memo::new(move |_| {
        e.leitura.get() && e.secao.with(Option::is_some) && !e.imagens.with(Vec::is_empty)
    });
    let corpo = move || {
        if lendo.get() {
            leitura(e).into_any()
        } else {
            tela(e).into_any()
        }
    };
    view! { {corpo} {passeio(LEITOR)} }
}

fn tela(e: Estado) -> impl IntoView {
    view! {
        <div class="space-y-4">
            {topo(e)}
            {move || {
                let t = e.erro.get();
                (!t.is_empty()).then(|| view! { <div data-slot="card" class=CARD_ERRO>{t}</div> })
            }}
            {move || {
                let t = e.sucesso.get();
                (!t.is_empty()).then(|| view! { <div data-slot="card" class=CARD_OK>{t}</div> })
            }}
            {move || {
                if e.carregando.get() {
                    view! {
                        <div data-slot="card" class=CARD_P8>
                            <div class="flex items-center justify-center text-muted-foreground">
                                {ic(i::LOADER, "h-5 w-5 animate-spin mr-2")} "Carregando seção..."
                            </div>
                        </div>
                    }
                    .into_any()
                } else if e.secao.with(Option::is_none) {
                    view! { <div data-slot="card" class=CARD_P6>"Não foi possível carregar a seção."</div> }.into_any()
                } else {
                    view! { {info(e)} {grade(e)} {fim_da_grade(e)} }.into_any()
                }
            }}
            {dialogos(e)}
        </div>
    }
}

fn topo(e: Estado) -> impl IntoView {
    let fila = move || {
        e.secao
            .with(|s| s.as_ref().map(estado_fila))
            .unwrap_or_default()
    };
    let tem_secao = move || e.secao.with(Option::is_some);
    let processar = move || !e.auto.get() && tem_secao() && fila().pode_enviar;
    let reprocessar = move || {
        !e.auto.get() && tem_secao() && !fila().na_fila && e.imagens.with(|v| v.iter().any(falhou))
    };
    let voltar = e.voltar.get_value();
    view! {
        <div data-slot="card" class=CARD_TOPO>
            <div class="flex flex-col gap-2">
                <div class="flex items-center gap-2">
                    <a data-slot="button" class=B_VOLTAR href=voltar.clone()
                        on:click=move |ev| { ev.prevent_default(); crate::trocar(&voltar); }>
                        {ic(i::ARROW_LEFT, "h-4 w-4")}
                        <span class="hidden sm:inline">"Voltar para biblioteca"</span>
                    </a>
                    <div class="flex-1"></div>
                    <button data-slot="button" type="button" class=B_TOPO title="Atualizar"
                        on:click=move |_| spawn_local(carregar(e, false))>
                        {ic(i::REFRESH, "h-4 w-4")}
                        <span class="hidden sm:inline">"Atualizar"</span>
                    </button>
                    {move || processar().then(|| {
                        let indo = move || e.acao_fila.get() == Some("queue");
                        view! {
                            <button data-slot="button" type="button" class=B_PROCESSAR title="Processar seção"
                                disabled=move || e.acao_fila.get().is_some()
                                on:click=move |_| spawn_local(async move { acao_fila(e, false, false).await; })>
                                {move || if indo() { ic(i::LOADER, "h-4 w-4 animate-spin").into_any() } else { ic(i::PLAY, "h-4 w-4").into_any() }}
                                <span>{move || if indo() { "Processando..." } else { "Processar" }}</span>
                            </button>
                        }
                    })}
                    {move || reprocessar().then(|| {
                        let indo = move || e.acao_fila.get() == Some("reprocess");
                        view! {
                            <button data-slot="button" type="button" class=B_TOPO title="Reprocessar seção"
                                disabled=move || e.acao_fila.get().is_some()
                                on:click=move |_| spawn_local(async move { acao_fila(e, true, false).await; })>
                                {move || if indo() { ic(i::LOADER, "h-4 w-4 animate-spin").into_any() } else { ic(i::ROTATE, "h-4 w-4").into_any() }}
                                <span>{move || if indo() { "Reprocessando..." } else { "Reprocessar" }}</span>
                            </button>
                        }
                    })}
                    {move || (!e.imagens.with(Vec::is_empty)).then(|| view! {
                        <button data-tour="reading-btn" data-slot="button" type="button" class=B_TOPO title="Modo Leitura"
                            on:click=move |_| abrir_leitura(e, 0)>
                            {ic(i::BOOK, "h-4 w-4")}
                            <span class=move || if processar() || reprocessar() { "hidden sm:inline" } else { "inline" }>"Modo Leitura"</span>
                        </button>
                    })}
                </div>
            </div>
        </div>
    }
}

fn info(e: Estado) -> impl IntoView {
    let s = move || e.secao.get().unwrap_or_default();
    view! {
        <div data-tour="section-info" data-slot="card" class=CARD_INFO>
            <div class="space-y-2">
                <div class="flex items-start justify-between gap-2">
                    <div class="min-w-0">
                        <h1 class="text-xl sm:text-2xl font-semibold text-foreground">{move || s().name}</h1>
                        <p class="text-sm text-muted-foreground">"Seção #" {move || s().id}</p>
                        {categoria(e)}
                    </div>
                    <div class="flex items-center gap-1 shrink-0">
                        <button data-slot="button" type="button"
                            class=move || if e.editando_nome.get() { B_EDITAR_ATIVO } else { B_EDITAR }
                            disabled=move || e.renomeando.get()
                            aria-label=move || if e.editando_nome.get() { "Fechar edição de nome" } else { "Editar nome da seção" }
                            on:click=move |_| {
                                if e.editando_nome.get_untracked() {
                                    e.nome.set(s().name);
                                    e.editando_nome.set(false);
                                } else {
                                    e.nome.set(s().name);
                                    e.editando_nome.set(true);
                                    e.erro.set(String::new());
                                    e.sucesso.set(String::new());
                                }
                            }>
                            {ic(i::PENCIL, "h-4 w-4")}
                        </button>
                        <button data-slot="button" type="button" class=B_EXCLUIR aria-label="Excluir seção"
                            disabled=move || e.excluindo.get()
                            on:click=move |_| e.excluir_dialogo.set(true)>
                            {ic(i::TRASH, "h-4 w-4")}
                        </button>
                    </div>
                </div>
                {move || e.editando_nome.get().then(|| editor_nome(e))}
            </div>
            {selos(e)}
            {fila_caixa(e)}
            <div class="flex items-center justify-between gap-2 flex-wrap">
                <p class="text-xs text-muted-foreground">
                    {move || {
                        let s = s();
                        let monitora = e.secao.with(|x| x.as_ref().map(|x| monitorar(x, &e.imagens.get()))).unwrap_or(false);
                        format!(
                            "Criada em {} • Atualizada em {} • {}{}",
                            data_br(&s.created_at),
                            data_br(&s.updated_at),
                            if monitora { "Monitorando status" } else { "Sem monitoramento ativo" },
                            e.sinc.get().map(|t| format!(" • {}", hora_br(t))).unwrap_or_default()
                        )
                    }}
                </p>
                <div class="flex items-center gap-2">
                    <button data-slot="button" type="button" class=B_ESTAT disabled=move || e.estat_carregando.get()
                        on:click=move |_| {
                            if !e.estat_aberta.get_untracked() {
                                e.estat_carregando.set(true);
                            }
                            e.estat_aberta.update(|a| *a = !*a);
                        }>
                        {move || if e.estat_carregando.get() { ic(i::LOADER, "h-3.5 w-3.5 animate-spin").into_any() } else { ic(i::CHART, "h-3.5 w-3.5").into_any() }}
                        {move || if e.estat_aberta.get() { "Ocultar estatísticas" } else { "Estatísticas" }}
                    </button>
                </div>
            </div>
            {move || e.estat_aberta.get().then(|| estatisticas(e))}
        </div>
    }
}

/// Criada há menos de 5 minutos e ainda sem páginas: as páginas estão chegando.
fn chegando(s: &Secao, imagens: &[Imagem]) -> bool {
    let criada = js_sys::Date::parse(&s.created_at);
    let recente = criada.is_finite() && agora() - criada <= 5.0 * 60.0 * 1000.0;
    imagens.is_empty() && (estado_fila(s).na_fila || recente)
}

fn monitorar(s: &Secao, imagens: &[Imagem]) -> bool {
    estado_fila(s).na_fila || chegando(s, imagens)
}

fn sinais_fila(s: &Secao) -> bool {
    let (f, p) = contagem_fila(s);
    let q = fila_efetiva(s);
    estado_fila(s).na_fila
        && (f + p > 0
            || q.active_job_id.is_some()
            || q.queue_position.is_some()
            || q.jobs_ahead > 0.0)
}

fn selos(e: Estado) -> impl IntoView {
    move || {
        let s = e.secao.get()?;
        let (f, p) = contagem_fila(&s);
        let (rotulo, admin) = prioridade(s.priority);
        let fila = estado_fila(&s);
        let monitora = monitorar(&s, &e.imagens.get());
        let custo = e
            .estat
            .with(|x| x.as_ref().and_then(|x| x.estimated_total_cost_usd));
        Some(view! {
            <div class="flex flex-wrap gap-1">
                <span data-slot="badge" class=BADGE_SEC>{formatar_status(&s.status)}</span>
                <span data-slot="badge" class=BADGE_OUT>{formatar_status(&s.internal_status)}</span>
                <span data-slot="badge" class=if admin { BADGE_ADMIN } else { BADGE_OUT }>{rotulo}</span>
                <span data-slot="badge" class=BADGE_OUT>{format!("{} → {}", s.source_lang, s.target_lang)}</span>
                {(f > 0).then(|| view! { <span data-slot="badge" class=BADGE_OUT>{format!("Fila {f}")}</span> })}
                {(p > 0).then(|| view! { <span data-slot="badge" class=BADGE_OUT>{format!("Processando {p}")}</span> })}
                <span data-slot="badge" class=BADGE_OUT>{rotulo_tradutor(&s.provider_lang)}</span>
                {custo.map(|c| view! { <span data-slot="badge" class=BADGE_SEC>{format!("Custo est.: {}", dolar(c))}</span> })}
                {fila.pronta.then(|| view! { <span data-slot="badge" class=BADGE_SEC>"Concluída"</span> })}
                {sinais_fila(&s).then(|| view! { <span data-slot="badge" class=BADGE_OUT>"Em fila/processando"</span> })}
                {monitora.then(|| view! {
                    <span data-slot="badge" class=BADGE_GAP>
                        {move || ic(i::LOADER, if e.consultando.get() { "h-3 w-3 animate-spin" } else { "h-3 w-3" })}
                        "Monitorando status"
                    </span>
                })}
            </div>
        })
    }
}

fn fila_caixa(e: Estado) -> impl IntoView {
    move || {
        let s = e.secao.get()?;
        if estado_fila(&s).pronta || !sinais_fila(&s) {
            return None;
        }
        let q = fila_efetiva(&s);
        let conteudo = q.active_job_id.map(|_| {
            let rotulo = if q.active_job_status.is_empty() {
                "Sem job ativo".to_string()
            } else {
                formatar_status(&q.active_job_status)
            };
            let inicio = (!q.estimated_start_at.is_empty()).then(|| data_br(&q.estimated_start_at));
            view! {
                <div class="flex items-center gap-2">
                    {ic(i::LOADER, "h-4 w-4 animate-spin text-primary shrink-0")}
                    <span class="text-sm font-medium text-foreground">{rotulo}</span>
                </div>
                <div class="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground">
                    {q.queue_position.map(|p| view! { <span>"Posição na fila: " <span class="font-medium text-foreground">{format!("#{p}")}</span></span> })}
                    {(q.jobs_ahead > 0.0).then(|| view! { <span>"À frente: " <span class="font-medium text-foreground">{q.jobs_ahead}</span></span> })}
                    {(q.estimated_wait_minutes > 0.0).then(|| view! { <span>"Espera: " <span class="font-medium text-foreground">{format!("~{} min", q.estimated_wait_minutes)}</span></span> })}
                    {inicio.map(|d| view! { <span>"Início estimado: " <span class="font-medium text-foreground">{d}</span></span> })}
                </div>
            }
        });
        Some(
            view! { <div class="rounded-lg border border-border bg-muted/20 p-3 space-y-2">{conteudo}</div> },
        )
    }
}

fn editor_nome(e: Estado) -> impl IntoView {
    let campo = NodeRef::<leptos::html::Input>::new();
    Effect::new(move |_| {
        if let Some(c) = campo.get() {
            let _ = c.focus();
        }
    });
    let pendente = move || {
        let n = e.nome.get();
        let n = n.trim();
        !n.is_empty() && e.secao.with(|s| s.as_ref().is_some_and(|s| s.name != n))
    };
    view! {
        <div class="rounded-lg border border-border bg-muted/20 p-3 sm:p-4 space-y-3">
            <label class="text-sm font-medium text-foreground" for="section-name-update">"Alterar nome da seção"</label>
            <div class="grid grid-cols-1 sm:grid-cols-[1fr_auto] gap-2">
                <input node_ref=campo id="section-name-update" data-slot="input" class=INPUT_NOME
                    placeholder="Ex: Capítulo 57 - Parte 2"
                    prop:value=move || e.nome.get()
                    disabled=move || e.renomeando.get()
                    on:input=move |ev| e.nome.set(event_target_value(&ev))
                    on:keydown=move |ev| if ev.key() == "Enter" { ev.prevent_default(); spawn_local(renomear(e)); } />
                <div class="flex items-center gap-2 sm:justify-end">
                    <button data-slot="button" type="button" class=B_CANCELAR disabled=move || e.renomeando.get()
                        on:click=move |_| {
                            e.nome.set(e.secao.with_untracked(|s| s.as_ref().map(|s| s.name.clone()).unwrap_or_default()));
                            e.editando_nome.set(false);
                        }>"Cancelar"</button>
                    <button data-slot="button" type="button" class=B_SALVAR
                        disabled=move || e.renomeando.get() || !pendente()
                        on:click=move |_| spawn_local(renomear(e))>
                        {move || if e.renomeando.get() {
                            view! { {ic(i::LOADER, "h-4 w-4 animate-spin")} "Salvando..." }.into_any()
                        } else {
                            "Salvar".into_any()
                        }}
                    </button>
                </div>
            </div>
        </div>
    }
}

fn categoria(e: Estado) -> impl IntoView {
    let filtradas = move || {
        let busca = normalizar_categoria(&e.cat_busca.get());
        let chave = chave_categoria(&busca);
        e.opcoes
            .get()
            .into_iter()
            .filter(|c| busca.is_empty() || chave_categoria(c).contains(&chave))
            .collect::<Vec<_>>()
    };
    let pode_criar = move || {
        let busca = normalizar_categoria(&e.cat_busca.get());
        !busca.is_empty()
            && !e.opcoes.with(|o| {
                o.iter()
                    .any(|c| chave_categoria(c) == chave_categoria(&busca))
            })
    };
    let ocupado = move || e.cat_carregando.get() || e.cat_salvando.get();
    Effect::new(move |_| {
        e.cat_busca.track();
        e.cat_destaque.set(0);
    });
    view! {
        <div class="mt-2 max-w-sm space-y-1.5">
            <label for="section-category-select" class="text-xs font-medium text-muted-foreground">"Categoria"</label>
            <div class="relative" data-cat-raiz="">
                <button data-slot="popover-trigger" id="section-category-select" type="button" role="combobox"
                    aria-expanded=move || e.cat_aberta.get().to_string()
                    data-state=move || if e.cat_aberta.get() { "open" } else { "closed" }
                    class=B_CATEGORIA disabled=ocupado
                    on:click=move |_| {
                        if e.cat_aberta.get_untracked() {
                            fechar_categoria(e);
                        } else {
                            e.cat_busca.set(e.categoria.get_untracked());
                            e.cat_aberta.set(true);
                        }
                    }>
                    <span class=move || if e.categoria.with(String::is_empty) { "truncate text-muted-foreground" } else { "truncate" }>
                        {move || { let c = e.categoria.get(); if c.is_empty() { "Selecione ou crie uma categoria".to_string() } else { c } }}
                    </span>
                    {move || if ocupado() {
                        ic(i::LOADER, "h-4 w-4 shrink-0 animate-spin text-muted-foreground").into_any()
                    } else {
                        ic(i::CHEVRON_DOWN, "h-4 w-4 shrink-0 text-muted-foreground").into_any()
                    }}
                </button>
                {move || e.cat_aberta.get().then(|| {
                    let campo = NodeRef::<leptos::html::Input>::new();
                    Effect::new(move |_| if let Some(c) = campo.get() { let _ = c.focus(); });
                    view! {
                        <div data-slot="popover-content" data-state="open" data-side="bottom" class=POP_CAT
                            style="position:absolute;left:0;top:calc(100% + 6px);width:100%">
                            <div data-slot="command" class="bg-popover text-popover-foreground flex h-full w-full flex-col overflow-hidden rounded-md">
                                <div data-slot="command-input-wrapper" class="flex h-9 items-center gap-2 border-b px-3">
                                    {ic(i::SEARCH, "size-4 shrink-0 opacity-50")}
                                    <input node_ref=campo data-slot="command-input" class=CMD_INPUT
                                        placeholder="Buscar ou criar categoria..." maxlength="60"
                                        prop:value=move || e.cat_busca.get()
                                        on:input=move |ev| e.cat_busca.set(event_target_value(&ev))
                                        on:keydown=move |ev| {
                                            if ev.key() == "Enter" && pode_criar() {
                                                ev.prevent_default();
                                                escolher_categoria(e, &e.cat_busca.get_untracked());
                                            }
                                        } />
                                </div>
                                <div data-slot="command-list" role="listbox" class=CMD_LIST>
                                    {move || {
                                        let lista = filtradas();
                                        let criar = pode_criar();
                                        let limpar = !e.categoria.with(String::is_empty);
                                        if lista.is_empty() && !criar && !limpar {
                                            return view! { <div data-slot="command-empty" class="py-6 text-center text-sm">"Nenhuma categoria encontrada."</div> }.into_any();
                                        }
                                        let atual = chave_categoria(&e.categoria.get());
                                        let n = lista.len();
                                        let sel = move |k: usize| move || (e.cat_destaque.get() == k).to_string();
                                        let itens = lista.into_iter().enumerate().map(|(k, c)| {
                                            let ativa = chave_categoria(&c) == atual;
                                            let (c1, c2, c3) = (c.clone(), c.clone(), c.clone());
                                            view! {
                                                <div data-slot="command-item" role="option" data-selected=sel(k) class=format!("{ITEM_CMD} group text-sm")
                                                    on:mouseenter=move |_| e.cat_destaque.set(k)
                                                    on:click=move |_| escolher_categoria(e, &c1)>
                                                    {ic(i::CHECK, if ativa { "h-4 w-4 shrink-0 opacity-100" } else { "h-4 w-4 shrink-0 opacity-0" })}
                                                    <span class="min-w-0 flex-1 truncate">{c.clone()}</span>
                                                    <button type="button" aria-label=format!("Excluir categoria {c2}") title=format!("Excluir categoria {c2}")
                                                        class="ml-1 inline-flex h-6 w-6 items-center justify-center rounded-sm border border-transparent text-muted-foreground/80 transition hover:border-border hover:bg-muted hover:text-destructive"
                                                        on:pointerdown=move |ev| { ev.prevent_default(); ev.stop_propagation(); }
                                                        on:click=move |ev| {
                                                            ev.prevent_default();
                                                            ev.stop_propagation();
                                                            e.cat_pular.set_value(true);
                                                            fechar_categoria(e);
                                                            e.cat_excluir.set(normalizar_categoria(&c3));
                                                            e.cat_dialogo.set(true);
                                                        }>
                                                        {ic(i::X, "h-3.5 w-3.5")}
                                                    </button>
                                                </div>
                                            }
                                        }).collect_view();
                                        let criar_item = criar.then(|| {
                                            let nome = normalizar_categoria(&e.cat_busca.get());
                                            let k = n;
                                            view! {
                                                <div data-slot="command-item" role="option" data-selected=sel(k) class=format!("{ITEM_CMD} text-sm")
                                                    on:mouseenter=move |_| e.cat_destaque.set(k)
                                                    on:click=move |_| escolher_categoria(e, &e.cat_busca.get_untracked())>
                                                    <span class="truncate">{format!("Criar categoria \"{nome}\"")}</span>
                                                </div>
                                            }
                                        });
                                        let limpar_item = limpar.then(|| {
                                            let k = n + usize::from(criar);
                                            view! {
                                                <div data-slot="command-item" role="option" data-selected=sel(k) class=format!("{ITEM_CMD} text-sm text-muted-foreground")
                                                    on:mouseenter=move |_| e.cat_destaque.set(k)
                                                    on:click=move |_| escolher_categoria(e, "")>
                                                    "Remover categoria"
                                                </div>
                                            }
                                        });
                                        view! { {itens} {criar_item} {limpar_item} }.into_any()
                                    }}
                                </div>
                            </div>
                        </div>
                    }
                })}
            </div>
            <p class="text-[11px] text-muted-foreground">
                "Digite para filtrar. Se não existir, selecione \"Criar categoria\". Ao fechar, salva automaticamente."
            </p>
        </div>
    }
}

fn estatisticas(e: Estado) -> impl IntoView {
    let rotulo = |t: &'static str| view! { <p class="text-[11px] uppercase tracking-wide">{t}</p> };
    view! {
        <div class="relative rounded-lg border border-border bg-muted/20 p-3">
            {move || e.estat_carregando.get().then(|| view! {
                <div class="absolute inset-0 z-10 flex items-center justify-center rounded-lg bg-background/60 backdrop-blur-[2px]">
                    <div class="flex items-center gap-2 rounded-full border border-border bg-background px-3 py-1.5 text-xs text-muted-foreground shadow-sm">
                        {ic(i::LOADER, "h-3.5 w-3.5 animate-spin text-primary")} "Carregando..."
                    </div>
                </div>
            })}
            {move || {
                let t = e.estat_erro.get();
                (!t.is_empty() && !e.estat_carregando.get()).then(|| view! { <p class="text-xs text-destructive">{t}</p> })
            }}
            {move || (e.estat_carregando.get() && e.estat.with(Option::is_none)).then(|| view! {
                <div class="space-y-2 animate-pulse">
                    <div class="grid grid-cols-2 gap-2 sm:grid-cols-4">
                        {(0..4).map(|_| view! {
                            <div class="space-y-1">
                                <div class="h-2.5 w-20 rounded bg-muted-foreground/20"></div>
                                <div class="h-4 w-12 rounded bg-muted-foreground/20"></div>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="h-2.5 w-48 rounded bg-muted-foreground/15"></div>
                </div>
            })}
            {move || e.estat.get().map(|x| {
                let custo = x.estimated_total_cost_usd;
                view! {
                    <div class="space-y-2">
                        <div class="grid grid-cols-1 gap-2 text-xs text-muted-foreground sm:grid-cols-2 lg:grid-cols-4">
                            <div>{rotulo("Páginas traduzidas")}
                                <p class="text-sm font-semibold text-foreground">{numero_br(x.completed_pages, 0)}
                                    <span class="text-muted-foreground font-normal">{format!(" / {}", numero_br(x.total_pages, 0))}</span></p></div>
                            <div>{rotulo("Tempo total")}
                                <p class="text-sm font-semibold text-foreground">{format!("{} min", numero_br(x.total_elapsed_minutes, 1))}</p></div>
                            <div>{rotulo("Tempo por página")}
                                <p class="text-sm font-semibold text-foreground">{format!("{} s", numero_br(x.avg_elapsed_seconds_per_page, 1))}</p></div>
                            <div>{rotulo("Balões detectados")}
                                <p class="text-sm font-semibold text-foreground">{numero_br(x.total_detections, 0)}</p></div>
                        </div>
                        <div class="flex flex-wrap gap-x-4 gap-y-1 text-[11px] text-muted-foreground">
                            <span>"OCR concluído: " <span class="font-medium text-foreground">{numero_br(x.ocr_completed_pages, 0)}</span></span>
                            <span>"Páginas processadas: " <span class="font-medium text-foreground">{numero_br(x.completed_pages, 0)}</span></span>
                            <span>"Com tempo registrado: " <span class="font-medium text-foreground">{numero_br(x.pages_with_elapsed_ms, 0)}</span></span>
                            {custo.map(|c| view! {
                                <span>"Custo estimado: " <span class="font-medium text-foreground">{dolar(c)}</span>
                                    {(!x.cost_model.is_empty()).then(|| format!(" ({})", x.cost_model))}</span>
                                <span>"Tokens (in/out): " <span class="font-medium text-foreground">
                                    {format!("{} / {}", numero_br(x.estimated_input_tokens, 0), numero_br(x.estimated_output_tokens, 0))}</span></span>
                            })}
                            {(!x.generated_at.is_empty()).then(|| view! {
                                <span>"Atualizado: " <span class="font-medium text-foreground">{data_br(&x.generated_at)}</span></span>
                            })}
                        </div>
                    </div>
                }
            })}
            {move || (!e.estat_carregando.get() && e.estat_erro.with(String::is_empty)
                && e.estat.with(|x| x.as_ref().is_some_and(|x| x.pages_with_elapsed_ms == 0.0))).then(|| view! {
                <p class="mt-2 text-[11px] text-muted-foreground">
                    "Ainda não há tempo de processamento consolidado para calcular média por página."
                </p>
            })}
        </div>
    }
}

fn grade(e: Estado) -> impl IntoView {
    let corpo = move || {
        let total = e.imagens.with(Vec::len);
        if total == 0 {
            let chega = e
                .secao
                .with(|s| s.as_ref().is_some_and(|s| chegando(s, &[])));
            return if chega {
                view! {
                    <div class="flex items-start gap-2 rounded-md border border-blue-500/25 bg-blue-500/10 p-3 text-sm text-blue-700 dark:text-blue-300">
                        {ic(i::LOADER, "mt-0.5 h-4 w-4 animate-spin")}
                        <div class="space-y-1">
                            <p class="font-medium">"Carregando dados da seção..."</p>
                            <p class="text-xs text-blue-700/90 dark:text-blue-300/90">
                                "O upload foi recebido e as páginas estão sendo preparadas em background. Isso pode levar alguns segundos."
                            </p>
                        </div>
                    </div>
                }
                .into_any()
            } else {
                view! { <p class="text-sm text-muted-foreground">"Sem páginas cadastradas nesta seção."</p> }.into_any()
            };
        }
        let lista = move || {
            let n = e.visiveis.get();
            e.imagens
                .get()
                .into_iter()
                .take(n)
                .enumerate()
                .collect::<Vec<_>>()
        };
        view! {
            <div data-tour="images-grid" class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4 gap-3">
                <For
                    each=lista
                    key=|(k, img)| (*k, img.id, img.status.clone(), img.translation_status.clone(), img.translated_url.clone())
                    children=move |(k, img)| cartao(e, k, img)
                />
            </div>
            {move || {
                let (n, t) = (e.visiveis.get(), e.imagens.with(Vec::len));
                (n < t).then(|| view! {
                    <div class="mt-4 flex flex-col items-center gap-2">
                        <p class="text-xs text-muted-foreground">{format!("{n} de {t} páginas")}</p>
                        <button data-slot="button" type="button" class=B_MAIS
                            on:click=move |_| e.visiveis.update(|v| *v = (*v + GRADE_LOTE).min(t))>
                            {ic(i::CHEVRON_DOWN, "h-4 w-4")} "Carregar mais"
                        </button>
                        <div class="h-px w-full max-w-sm bg-border/80"></div>
                    </div>
                })
            }}
        }
        .into_any()
    };
    view! {
        <div data-slot="card" class=CARD_P4>
            <div class="mb-3 flex flex-wrap items-center justify-between gap-2">
                <h2 class="text-base font-semibold text-foreground">"Páginas da seção"</h2>
            </div>
            {corpo}
        </div>
    }
}

fn cartao(e: Estado, k: usize, img: Imagem) -> impl IntoView {
    let endereco = url(e.id, &img);
    let feita = traduzida(&img);
    let trabalhando = processando(&img);
    let n = img.pagina();
    let nome = e
        .secao
        .with_untracked(|s| s.as_ref().map(|s| s.name.clone()).unwrap_or_default());
    let (u1, u2, u3) = (endereco.clone(), endereco.clone(), endereco.clone());
    let carregada = Memo::new(move |_| e.carregadas.with(|c| c.contains(&u1)));
    let carregada = move || carregada.get();
    let id = img.id;
    let status = formatar_status(&img.status);
    let traducao = if feita {
        "Traduzida".to_string()
    } else {
        formatar_status(&img.translation_status)
    };
    view! {
        <article class="rounded-md border border-border p-2 space-y-2">
            <div class="relative min-h-[180px] overflow-hidden rounded-md border border-border bg-muted/30">
                {move || (!carregada()).then(|| view! { <div data-slot="skeleton" class=SK_GRADE></div> })}
                <img src=endereco alt=format!("Página {n} - {nome}") loading="lazy" decoding="async"
                    class=move || format!("block h-auto w-full transition-opacity duration-200 {}",
                        if !carregada() { "opacity-0" } else if trabalhando { "opacity-40" } else { "opacity-100" })
                    on:load=move |ev| {
                        let el: web_sys::HtmlImageElement = event_target(&ev);
                        e.tamanhos.update(|t| { t.insert(id, (el.natural_width() as f64, el.natural_height() as f64)); });
                        e.carregadas.update(|c| { c.insert(u2.clone()); });
                    }
                    on:error=move |_| e.carregadas.update(|c| { c.insert(u3.clone()); }) />
                {(!feita).then(|| sobreposicao(e, img.clone(), || 1.0, false))}
                {(!feita).then_some(move || e.ia.carregando(id).then(|| view! {
                    <div class="absolute right-2 top-2 rounded-full border border-blue-500/35 bg-blue-500/15 px-2 py-1 text-[10px] font-medium text-blue-600 dark:text-blue-300">"OCR..."</div>
                }))}
                {trabalhando.then(|| view! {
                    <div class="pointer-events-none absolute inset-0 z-10 flex items-center justify-center bg-background/65">
                        <div class="rounded-full border border-primary/30 bg-background/90 px-3 py-1.5 text-xs font-medium text-primary shadow-sm">
                            {ic(i::LOADER, "mr-1.5 inline h-3.5 w-3.5 animate-spin align-[-2px]")} "Processando"
                        </div>
                    </div>
                })}
                <button type="button" class="absolute inset-0" aria-label=format!("Ler página {n}")
                    on:click=move |_| abrir_leitura(e, k)></button>
            </div>
            <div class="space-y-1">
                <p class="text-sm font-medium text-foreground truncate" title=img.original_name.clone()>{format!("Pág. {n}")}</p>
                <div class="flex flex-wrap gap-1">
                    {(!feita).then(|| view! { <span data-slot="badge" class=BADGE_OUT>{status}</span> })}
                    <span data-slot="badge" class=if feita { BADGE_SEC } else { BADGE_OUT }>{traducao}</span>
                    {move || e.lidas.with(|l| l.contains(&id)).then(|| view! { <span data-slot="badge" class=BADGE_LIDA>"Lida"</span> })}
                </div>
            </div>
        </article>
    }
}

pub(crate) fn dialogo(
    aberto: RwSignal<bool>,
    ocupado: RwSignal<bool>,
    titulo: &'static str,
    texto: impl Fn() -> String + Send + Sync + 'static,
    (rotulo, rotulo_ocupado): (&'static str, &'static str),
    ao_cancelar: impl Fn() + Copy + Send + Sync + 'static,
    ao_confirmar: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let texto = std::sync::Arc::new(texto);
    move || {
        let texto = texto.clone();
        aberto.get().then(move || view! {
            <div data-slot="alert-dialog-overlay" data-state="open" class=DIALOGO_FUNDO
                on:click=move |_| if !ocupado.get_untracked() { ao_cancelar() }></div>
            <div data-slot="alert-dialog-content" role="alertdialog" aria-modal="true" data-state="open" class=DIALOGO>
                <div data-slot="alert-dialog-header" class="flex flex-col gap-2 text-center sm:text-left">
                    <h2 data-slot="alert-dialog-title" class="text-lg font-semibold">{titulo}</h2>
                    <p data-slot="alert-dialog-description" class="text-muted-foreground text-sm">{move || texto()}</p>
                </div>
                <div data-slot="alert-dialog-footer" class="flex flex-col-reverse gap-2 sm:flex-row sm:justify-end">
                    <button type="button" class=B_CANCELAR disabled=move || ocupado.get() on:click=move |_| ao_cancelar()>"Cancelar"</button>
                    <button type="button" class=B_DIALOGO_OK disabled=move || ocupado.get()
                        on:click=move |ev| { ev.prevent_default(); ao_confirmar(); }>
                        {move || if ocupado.get() {
                            view! { {ic(i::LOADER, "h-4 w-4 animate-spin")} {rotulo_ocupado} }.into_any()
                        } else {
                            rotulo.into_any()
                        }}
                    </button>
                </div>
            </div>
        })
    }
}

fn dialogos(e: Estado) -> impl IntoView {
    view! {
        {dialogo(
            e.cat_dialogo,
            e.cat_excluindo,
            "Excluir categoria",
            move || format!(
                "A categoria \"{}\" será excluída. Todas as seções vinculadas a essa categoria ficarão sem categoria. Esta ação não pode ser desfeita.",
                e.cat_excluir.get()
            ),
            ("Deletar", "Deletando..."),
            move || { e.cat_dialogo.set(false); e.cat_excluir.set(String::new()); },
            move || spawn_local(excluir_categoria(e)),
        )}
        {dialogo(
            e.excluir_dialogo,
            e.excluindo,
            "Excluir seção",
            move || {
                let nome = e.secao.with(|s| s.as_ref().map(|s| s.name.clone())).unwrap_or_else(|| format!("#{}", e.id));
                format!("Esta ação vai remover a seção \"{nome}\" e todos os vínculos dela. Esta ação não pode ser desfeita.")
            },
            ("Confirmar exclusão", "Excluindo..."),
            move || e.excluir_dialogo.set(false),
            move || spawn_local(excluir_secao(e)),
        )}
        {move || e.limite.get().map(|(titulo, texto, detalhes)| view! {
            <div data-slot="dialog-overlay" data-state="open" class=DIALOGO_FUNDO.replace("z-90", "z-80") on:click=move |_| e.limite.set(None)></div>
            <div data-slot="dialog-content" role="dialog" aria-modal="true" data-state="open" class=DIALOGO.replace("z-90", "z-80")>
                <div data-slot="dialog-header" class="flex flex-col gap-2 text-center sm:text-left">
                    <h2 data-slot="dialog-title" class="text-lg leading-none font-semibold">
                        {if titulo.is_empty() { "Limite atingido".to_string() } else { titulo }}
                    </h2>
                    <p data-slot="dialog-description" class="text-muted-foreground text-sm">{texto}</p>
                </div>
                {(!detalhes.is_empty()).then(|| view! { <p class="text-xs text-muted-foreground">{detalhes}</p> })}
                <div class="rounded-md border border-primary/30 bg-primary/10 px-3 py-2">
                    <p class="text-sm font-medium text-foreground">"Quer continuar traduzindo agora?"</p>
                    <p class="text-xs text-muted-foreground">"Ajuste os limites locais da instância para continuar sem pausa."</p>
                </div>
                <div data-slot="dialog-footer" class="flex flex-col-reverse gap-2 sm:flex-row flex-wrap sm:justify-end">
                    <button data-slot="button" type="button" class=BB_FECHAR_DLG on:click=move |_| e.limite.set(None)>"Fechar"</button>
                </div>
                <button type="button" data-slot="dialog-close" on:click=move |_| e.limite.set(None)
                    class="ring-offset-background focus:ring-ring data-[state=open]:bg-accent data-[state=open]:text-muted-foreground absolute top-4 right-4 rounded-xs opacity-70 transition-opacity hover:opacity-100 focus:ring-2 focus:ring-offset-2 focus:outline-hidden disabled:pointer-events-none [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4">
                    {ic(i::X, "")} <span class="sr-only">"Close"</span>
                </button>
            </div>
        })}
    }
}
