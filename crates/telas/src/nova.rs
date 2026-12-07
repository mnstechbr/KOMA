//! A tela de nova seção: envia um PDF, vários PDFs (um por seção) ou imagens soltas,
//! escolhe idiomas e categoria e cria a seção. O PDF vira imagens no navegador, pela
//! função que a casca empresta (`paginas`), e a capa sai do mesmo jeito (`capa`).

use std::cell::RefCell;
use std::collections::HashMap;

use leptos::portal::Portal;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

use crate::api::{enviar_formulario, obter, pedir};
use crate::estilo::*;
use crate::icones as i;
use crate::leitor::{DIALOGO_FUNDO, ITEM_CMD, dialogo, ic};
use crate::modelo::{chave_categoria, mensagem, normalizar_categoria, opcoes_categoria};
use crate::tour::{Lado, Passo, passeio};

const PASSOS: (&str, &[Passo]) = (
    "tour-create-v2",
    &[
        Passo {
            titulo: "Criar uma nova tradução",
            texto: "Nesta tela você prepara um capítulo ou lote de páginas para tradução automática com IA. São apenas 3 passos: enviar arquivos, configurar idiomas e criar.",
            alvo: None,
            lado: Lado::Baixo,
        },
        Passo {
            titulo: "Envie seus arquivos",
            texto: "Arraste imagens (JPG, PNG, WEBP…) ou um único PDF. O PDF é processado localmente: cada página vira uma imagem enviada para tradução.",
            alvo: Some("upload-area"),
            lado: Lado::Baixo,
        },
        Passo {
            titulo: "Configure os idiomas",
            texto: "Escolha o idioma de origem do mangá (ex: Inglês ou Japonês) e o idioma de destino (ex: Português). Você também pode trocar o provedor de tradução nessa seção.",
            alvo: Some("lang-config"),
            lado: Lado::Baixo,
        },
        Passo {
            titulo: "Criar e traduzir",
            texto: "Com arquivos e idiomas prontos, toque aqui para criar a seção. Depois, use o botão Processar para enviar para a fila de tradução.",
            alvo: Some("submit-btn"),
            lado: Lado::Cima,
        },
    ],
);

const IDIOMAS: &[(&str, &str)] = &[
    ("auto", "Detectar automaticamente"),
    ("en", "Inglês"),
    ("pt-BR", "Português (Brasil)"),
    ("es", "Espanhol"),
    ("fr", "Francês"),
    ("de", "Alemão"),
    ("it", "Italiano"),
    ("ja", "Japonês"),
    ("ko", "Coreano"),
    ("zh-cn", "Chinês Simplificado"),
    ("zh-tw", "Chinês Tradicional"),
    ("ru", "Russo"),
    ("ar", "Árabe"),
    ("hi", "Hindi"),
    ("tr", "Turco"),
    ("nl", "Holandês"),
    ("pl", "Polonês"),
    ("uk", "Ucraniano"),
    ("vi", "Vietnamita"),
    ("id", "Indonésio"),
    ("th", "Tailandês"),
];

const LOTE_MAX: u32 = 3;
const LOTE_MAX_ADMIN: u32 = 10;
const SELECT_ITEM: &str = "focus:bg-accent focus:text-accent-foreground [&_svg:not([class*='text-'])]:text-muted-foreground relative flex w-full cursor-default items-center gap-2 rounded-sm py-1.5 pr-8 pl-2 text-sm outline-hidden select-none data-[disabled]:pointer-events-none data-[disabled]:opacity-50 [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4 *:[span]:last:flex *:[span]:last:items-center *:[span]:last:gap-2";

// ---------- regras puras ----------

/// Troca `_` e `-` por espaço e junta os espaços.
fn limpar_nome(base: &str) -> String {
    base.replace(['_', '-'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn sugestao_pdf(arquivo: &str) -> String {
    let base = if arquivo.to_lowercase().ends_with(".pdf") {
        &arquivo[..arquivo.len() - 4]
    } else {
        arquivo
    };
    limpar_nome(base)
}

pub fn sugestao_imagem(arquivo: &str) -> String {
    let base = match arquivo.rfind('.') {
        Some(p) if p + 1 < arquivo.len() => &arquivo[..p],
        _ => arquivo,
    };
    limpar_nome(base)
}

pub fn eh_pdf(tipo: &str, nome: &str) -> bool {
    tipo == "application/pdf" || nome.to_lowercase().ends_with(".pdf")
}

pub fn eh_imagem(tipo: &str, nome: &str) -> bool {
    let nome = nome.to_lowercase();
    tipo.starts_with("image/")
        || [
            ".jpg", ".jpeg", ".png", ".webp", ".gif", ".bmp", ".tif", ".tiff",
        ]
        .iter()
        .any(|e| nome.ends_with(e))
}

/// Seções que ainda cabem no mês; `None` quando não há limite.
pub fn cota_restante(limite: Option<f64>, gerado: Option<f64>) -> Option<u32> {
    match (limite, gerado) {
        (Some(l), Some(g)) if l > 0.0 => Some((l - g).floor().max(0.0) as u32),
        _ => None,
    }
}

pub fn lote_agora(admin: bool, restante: Option<u32>) -> u32 {
    let teto = if admin { LOTE_MAX_ADMIN } else { LOTE_MAX };
    restante.map_or(teto, |r| r.min(teto))
}

/// Andamento geral da preparação, de 0 a 100.
pub fn progresso_geral(arquivo: u32, arquivos: u32, feitas: u32, paginas: u32) -> f64 {
    if arquivos == 0 {
        return 0.0;
    }
    let antes = f64::from(arquivo.saturating_sub(1));
    let atual = if paginas > 0 {
        (f64::from(feitas) / f64::from(paginas)).min(1.0)
    } else {
        0.0
    };
    ((antes + atual) / f64::from(arquivos) * 100.0).clamp(0.0, 100.0)
}

/// Número como o `Number()` do navegador aceitaria (texto ou número).
pub fn numero(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) if s.trim().is_empty() => Some(0.0),
        Value::String(s) => s.trim().parse().ok().filter(|x: &f64| x.is_finite()),
        _ => None,
    }
}

/// O id devolvido ao criar (só o do topo da resposta, como antes).
pub fn id_criado(v: &Value) -> Option<u64> {
    numero(v.get("id")).filter(|n| *n >= 0.0).map(|n| n as u64)
}

pub fn nomes_categorias(v: &Value) -> Vec<String> {
    let lista = opcoes_categoria(&v["categories"]);
    if !lista.is_empty() {
        return lista;
    }
    let nomes: Vec<Value> = v["category_items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| i.get("name").cloned())
        .collect();
    opcoes_categoria(&Value::Array(nomes))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fase {
    Fila,
    Extraindo,
    Enviando,
    Categorizando,
    Feita,
    Erro,
}

impl Fase {
    pub fn rotulo(self) -> (&'static str, &'static str) {
        match self {
            Fase::Extraindo => ("Extraindo", "text-violet-600 dark:text-violet-400"),
            Fase::Enviando => ("Enviando", "text-blue-600 dark:text-blue-400"),
            Fase::Categorizando => ("Categorizando", "text-indigo-600 dark:text-indigo-400"),
            Fase::Feita => ("Concluído", "text-emerald-600 dark:text-emerald-400"),
            Fase::Erro => ("Erro", "text-red-600 dark:text-red-400"),
            Fase::Fila => ("Na fila", "text-muted-foreground"),
        }
    }
    fn rodando(self) -> bool {
        matches!(self, Fase::Extraindo | Fase::Enviando | Fase::Categorizando)
    }
}

#[derive(Clone, PartialEq)]
struct Andamento {
    fase: Fase,
    texto: String,
    feitas: u32,
    paginas: u32,
}

impl Andamento {
    fn novo(fase: Fase, texto: impl Into<String>) -> Self {
        Self {
            fase,
            texto: texto.into(),
            feitas: 0,
            paginas: 0,
        }
    }
}

// ---------- estado ----------

#[derive(Clone, Copy, PartialEq)]
enum Modo {
    Pdf,
    Lote,
    Imagens,
}

#[derive(Clone)]
struct Item {
    id: u32,
    nome: String,
    arquivos: Vec<web_sys::File>,
    pdf: Option<web_sys::File>,
    capa: Option<String>,
}

#[derive(Clone, PartialEq)]
struct Preparo {
    nome: String,
    arquivo: u32,
    arquivos: u32,
    feitas: u32,
    paginas: u32,
}

thread_local! {
    // A função que reposiciona os itens flutuantes, guardada para ser retirada ao desmontar.
    static MOVER: RefCell<Option<Closure<dyn FnMut()>>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy)]
struct N {
    modo: RwSignal<Modo>,
    nome: RwSignal<String>,
    sugestao: RwSignal<String>,
    origem: RwSignal<String>,
    destino: RwSignal<String>,
    itens: RwSignal<Vec<Item>, LocalStorage>,
    lote: RwSignal<HashMap<u32, Andamento>>,
    arrastando: RwSignal<bool>,
    preparo: RwSignal<Option<Preparo>>,
    preparando: RwSignal<bool>,
    criando: RwSignal<bool>,
    papel: RwSignal<Option<i64>>,
    limite_paginas: RwSignal<Option<f64>>,
    uso: RwSignal<(Option<f64>, Option<f64>)>,
    carregando_papel: RwSignal<bool>,
    erro_papel: RwSignal<String>,
    config: RwSignal<bool>,
    categoria: RwSignal<String>,
    opcoes: RwSignal<Vec<String>>,
    cat_busca: RwSignal<String>,
    cat_aberta: RwSignal<bool>,
    cat_destaque: RwSignal<usize>,
    cat_carregando: RwSignal<bool>,
    cat_salvando: RwSignal<bool>,
    cat_pular: StoredValue<bool>,
    cat_dialogo: RwSignal<bool>,
    cat_excluir: RwSignal<String>,
    cat_excluindo: RwSignal<bool>,
    lista: RwSignal<Option<&'static str>>,
    proximo_id: StoredValue<u32>,
    entrada_pdf: NodeRef<leptos::html::Input>,
    entrada_img: NodeRef<leptos::html::Input>,
}

impl N {
    fn admin(&self) -> bool {
        self.papel.get().is_some_and(|p| p >= 4)
    }
    fn prioridade(&self) -> &'static str {
        if self.admin() { "10" } else { "2" }
    }
    fn restante(&self) -> Option<u32> {
        let (l, g) = self.uso.get();
        cota_restante(l, g)
    }
    fn lote_agora(&self) -> u32 {
        lote_agora(self.admin(), self.restante())
    }
    fn paginas(&self) -> Vec<web_sys::File> {
        self.itens
            .with(|l| l.iter().flat_map(|i| i.arquivos.clone()).collect())
    }
    fn total_paginas(&self) -> usize {
        self.itens
            .with(|l| l.iter().map(|i| i.arquivos.len()).sum())
    }
    fn andamento(&self, id: u32) -> Andamento {
        self.lote
            .with(|m| m.get(&id).cloned())
            .unwrap_or_else(|| Andamento::novo(Fase::Fila, "Aguardando envio."))
    }
    fn marcar(&self, id: u32, a: Andamento) {
        self.lote.update(|m| {
            m.insert(id, a);
        });
    }
    fn ocupado(&self) -> bool {
        self.preparando.get() || self.criando.get()
    }
}

fn erro_js(e: &JsValue, padrao: &str) -> String {
    e.dyn_ref::<js_sys::Error>()
        .map(|e| String::from(e.message()))
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| padrao.into())
}

/// As páginas do PDF como imagens.
async fn extrair(
    pdf: &web_sys::File,
    progresso: impl FnMut(u32, u32) + 'static,
) -> Result<Vec<web_sys::File>, String> {
    let mut progresso = progresso;
    let cb =
        Closure::<dyn FnMut(f64, f64)>::new(move |a: f64, b: f64| progresso(a as u32, b as u32));
    let promessa = crate::pdf::paginas(pdf, cb.as_ref().unchecked_ref())
        .map_err(|e| erro_js(&e, "Erro ao processar o PDF."))?;
    let lista = JsFuture::from(promessa)
        .await
        .map_err(|e| erro_js(&e, "Erro ao processar o PDF."))?;
    drop(cb);
    Ok(js_sys::Array::from(&lista)
        .iter()
        .filter_map(|v| v.dyn_into::<web_sys::File>().ok())
        .collect())
}

async fn capa(pdf: &web_sys::File) -> Option<String> {
    JsFuture::from(crate::pdf::capa(pdf))
        .await
        .ok()?
        .as_string()
}

fn revogar(url: &Option<String>) {
    if let Some(u) = url.as_deref().filter(|u| u.starts_with("blob:")) {
        let _ = web_sys::Url::revoke_object_url(u);
    }
}

fn limpar_entradas(n: N) {
    for r in [n.entrada_pdf, n.entrada_img] {
        if let Some(el) = r.get_untracked() {
            el.set_value("");
        }
    }
}

fn novo_id(n: N) -> u32 {
    let id = n.proximo_id.get_value() + 1;
    n.proximo_id.set_value(id);
    id
}

// ---------- arquivos ----------

async fn adicionar(n: N, escolhidos: Vec<web_sys::File>) {
    if escolhidos.is_empty() {
        return;
    }
    let modo = n.modo.get_untracked();
    let atuais = n.itens.with_untracked(Vec::len);
    if modo == Modo::Imagens {
        if escolhidos.iter().any(|f| !eh_imagem(&f.type_(), &f.name())) {
            crate::avisar(
                "error",
                "Somente imagens são permitidas (JPG, PNG, WEBP, etc.).",
            );
            return;
        }
        if let Some(lim) = n.limite_paginas.get_untracked()
            && (atuais + escolhidos.len()) as f64 > lim
        {
            let falta = lim - atuais as f64;
            crate::avisar(
                "error",
                &if falta > 0.0 {
                    format!(
                        "Limite de {lim} imagens. Você ainda pode adicionar {falta} imagem(ns)."
                    )
                } else {
                    format!("Limite de {lim} imagens atingido.")
                },
            );
            return;
        }
        if atuais == 0 {
            let s = sugestao_imagem(&escolhidos[0].name());
            n.sugestao.set(s.clone());
            n.nome.update(|v| {
                if v.trim().is_empty() {
                    *v = s;
                }
            });
        }
        let novos: Vec<Item> = escolhidos
            .into_iter()
            .map(|f| Item {
                id: novo_id(n),
                nome: f.name(),
                capa: web_sys::Url::create_object_url_with_blob(&f).ok(),
                arquivos: vec![f],
                pdf: None,
            })
            .collect();
        n.itens.update(|l| l.extend(novos));
        return;
    }

    if escolhidos.iter().any(|f| !eh_pdf(&f.type_(), &f.name())) {
        crate::avisar("error", "Somente PDFs são permitidos nesta etapa.");
        return;
    }

    if modo == Modo::Pdf {
        if atuais > 0 {
            crate::avisar(
                "error",
                "Já existe um PDF carregado. Descarte o atual antes de carregar outro.",
            );
            return;
        }
        if escolhidos.len() > 1 {
            crate::avisar("error", "Envie apenas um PDF por vez.");
            return;
        }
        let pdf = escolhidos[0].clone();
        let s = sugestao_pdf(&pdf.name());
        let anterior = n.sugestao.get_untracked();
        n.sugestao.set(s.clone());
        n.nome.update(|v| {
            if v.trim().is_empty() || v.trim() == anterior {
                *v = s;
            }
        });
        let capa = capa(&pdf).await;
        let item = Item {
            id: novo_id(n),
            nome: pdf.name(),
            arquivos: vec![],
            pdf: Some(pdf),
            capa,
        };
        n.itens.set(vec![item]);
        return;
    }

    let agora = untrack(|| n.lote_agora());
    let falta = agora.saturating_sub(atuais as u32);
    if falta == 0 {
        if untrack(|| n.restante()).is_some_and(|r| r == 0) {
            crate::avisar(
                "error",
                "Sem limite disponível para criar novas seções neste momento.",
            );
        } else {
            crate::avisar(
                "error",
                &format!("Limite de {agora} PDF(s) em massa atingido."),
            );
        }
        return;
    }
    if escolhidos.len() > falta as usize {
        crate::avisar(
            "warning",
            &format!(
                "Máximo disponível agora: {agora} PDF(s). Apenas {falta} PDF(s) foram adicionados agora."
            ),
        );
    }
    let mut novos = Vec::new();
    // shortcut: capas uma de cada vez (antes eram juntas); paralelizar se muitos PDFs ficarem lentos.
    for pdf in escolhidos.into_iter().take(falta as usize) {
        let capa = capa(&pdf).await;
        novos.push(Item {
            id: novo_id(n),
            nome: pdf.name(),
            arquivos: vec![],
            pdf: Some(pdf),
            capa,
        });
    }
    n.itens.update(|l| l.extend(novos));
}

fn remover(n: N, id: u32) {
    n.itens.update(|l| {
        if let Some(p) = l.iter().position(|i| i.id == id) {
            revogar(&l[p].capa);
            l.remove(p);
        }
    });
    n.lote.update(|m| {
        m.remove(&id);
    });
    limpar_entradas(n);
}

fn trocar_modo(n: N, modo: Modo) {
    if n.modo.get_untracked() == modo {
        return;
    }
    if n.itens.with_untracked(|l| !l.is_empty()) {
        let nome = match modo {
            Modo::Pdf => "PDF",
            Modo::Lote => "PDF em Massa",
            Modo::Imagens => "Imagens",
        };
        crate::avisar(
            "warning",
            &format!("Remova os arquivos carregados antes de trocar para {nome}."),
        );
        return;
    }
    n.lote.set(HashMap::new());
    n.modo.set(modo);
}

fn arquivos_de(lista: Option<web_sys::FileList>) -> Vec<web_sys::File> {
    let Some(l) = lista else { return vec![] };
    (0..l.length()).filter_map(|k| l.get(k)).collect()
}

// ---------- servidor ----------

async fn carregar_papel(n: N) {
    n.carregando_papel.set(true);
    n.erro_papel.set(String::new());
    n.uso.set((None, None));
    match obter("/api/auth/me").await {
        Ok((401, _)) => n
            .erro_papel
            .set("Sessão inválida. Faça login novamente.".into()),
        Ok((s, v)) if !(200..300).contains(&s) => {
            n.erro_papel
                .set(mensagem(&v, "Não foi possível carregar seu perfil."));
        }
        Ok((_, v)) => {
            let campo = |c: &str| {
                v.get(c)
                    .filter(|x| !x.is_null())
                    .or_else(|| v.get("user").and_then(|u| u.get(c)))
            };
            n.papel.set(numero(campo("role")).map(|p| p.floor() as i64));
            n.uso
                .set((numero(campo("limite")), numero(campo("gerado"))));
            let limite = match campo("limit_page_upload") {
                Some(Value::Number(x)) => x.as_f64(),
                s @ Some(Value::String(_)) => numero(s),
                _ => None,
            };
            if limite.is_some() {
                n.limite_paginas.set(limite);
            }
        }
        Err(_) => {
            n.erro_papel.set("Falha ao obter role do usuário.".into());
            n.uso.set((None, None));
        }
    }
    n.carregando_papel.set(false);
}

async fn carregar_categorias(n: N) {
    n.cat_carregando.set(true);
    let lista = match obter("/api/sections/categories").await {
        Ok((s, v)) if (200..300).contains(&s) => nomes_categorias(&v),
        _ => vec![],
    };
    n.opcoes.set(lista);
    n.cat_carregando.set(false);
}

/// Garante que a categoria exista na lista geral.
async fn garantir_categoria(n: N, valor: String) {
    let valor = normalizar_categoria(&valor);
    if valor.is_empty()
        || n.opcoes.with_untracked(|o| {
            o.iter()
                .any(|c| chave_categoria(c) == chave_categoria(&valor))
        })
    {
        return;
    }
    n.cat_salvando.set(true);
    match pedir(
        "PUT",
        "/api/sections/categories",
        Some(&json!({ "category": valor })),
    )
    .await
    {
        Ok((401, _)) => {}
        Ok((s, v)) if (200..300).contains(&s) => n.opcoes.set(nomes_categorias(&v)),
        Ok((_, v)) => crate::avisar(
            "error",
            &mensagem(&v, "Não foi possível salvar a categoria."),
        ),
        Err(_) => crate::avisar("error", "Erro ao salvar categoria."),
    }
    n.cat_salvando.set(false);
}

async fn excluir_categoria(n: N) {
    let alvo = normalizar_categoria(&n.cat_excluir.get_untracked());
    if alvo.is_empty() {
        n.cat_dialogo.set(false);
        return;
    }
    n.cat_excluindo.set(true);
    match pedir(
        "DELETE",
        "/api/sections/categories",
        Some(&json!({ "category": alvo })),
    )
    .await
    {
        Ok((401, _)) => {}
        Ok((s, v)) if (200..300).contains(&s) => {
            n.opcoes.set(nomes_categorias(&v));
            if chave_categoria(&n.categoria.get_untracked()) == chave_categoria(&alvo) {
                n.categoria.set(String::new());
            }
            n.cat_busca.set(String::new());
            n.cat_dialogo.set(false);
            n.cat_excluir.set(String::new());
            let apagadas = numero(v.get("deleted_sections_count"))
                .unwrap_or(0.0)
                .floor()
                .max(0.0);
            let padrao = if apagadas > 0.0 {
                format!("Categoria removida. {apagadas} seção(ões) ficaram sem categoria.")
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
    n.cat_excluindo.set(false);
}

enum Aplicada {
    Sim,
    Nao(String),
    SemSessao,
}

async fn aplicar_categoria(id: u64, categoria: &str) -> Aplicada {
    let r = pedir(
        "PUT",
        &format!("/api/sections/{id}/category"),
        Some(&json!({ "category": categoria })),
    )
    .await;
    let padrao = format!("A seção #{id} foi criada, mas não foi possível aplicar a categoria.");
    match r {
        Ok((401, _)) => Aplicada::SemSessao,
        Ok((s, _)) if (200..300).contains(&s) => Aplicada::Sim,
        Ok((_, v)) => Aplicada::Nao(mensagem(&v, &padrao)),
        Err(_) => Aplicada::Nao(padrao),
    }
}

fn formulario(
    nome: &str,
    prioridade: &str,
    origem: &str,
    destino: &str,
    arquivos: &[web_sys::File],
) -> Option<web_sys::FormData> {
    let f = web_sys::FormData::new().ok()?;
    for (c, v) in [
        ("name", nome),
        ("priority", prioridade),
        ("source_lang", origem),
        ("target_lang", destino),
    ] {
        f.append_with_str(c, v).ok()?;
    }
    for a in arquivos {
        f.append_with_blob_and_filename("files", a, &a.name())
            .ok()?;
    }
    Some(f)
}

async fn criar(n: N) {
    let lote = n.modo.get_untracked() == Modo::Lote;
    let itens = n.itens.get_untracked();
    let agora = untrack(|| n.lote_agora());
    if lote && agora == 0 {
        crate::avisar(
            "error",
            "Sem limite disponível para criar seções em massa neste momento.",
        );
        return;
    }
    if lote && itens.len() > agora as usize {
        crate::avisar(
            "error",
            &format!("Você pode criar no máximo {agora} seção(ões) em massa agora."),
        );
        return;
    }
    let nome = n.nome.get_untracked().trim().to_string();
    if !lote && nome.is_empty() {
        crate::avisar("error", "Informe o nome da seção.");
        return;
    }
    let mut paginas = untrack(|| n.paginas());
    if paginas.is_empty() && !itens.iter().any(|i| i.pdf.is_some()) {
        crate::avisar("error", "Carregue um arquivo para criar a seção.");
        return;
    }
    let origem = {
        let o = n.origem.get_untracked();
        if o.is_empty() { "en".to_string() } else { o }
    };
    let destino = n.destino.get_untracked();
    let categoria = normalizar_categoria(&n.categoria.get_untracked());
    if destino.is_empty() {
        crate::avisar("error", "Selecione os idiomas de origem e destino.");
        return;
    }
    let limite = n.limite_paginas.get_untracked();
    if n.modo.get_untracked() == Modo::Imagens
        && let Some(lim) = limite
        && let Some(i) = itens.iter().find(|i| i.arquivos.len() as f64 > lim)
    {
        crate::avisar(
            "error",
            &format!(
                "O arquivo \"{}\" gerou {} páginas, acima do limite de {lim} por seção.",
                i.nome,
                i.arquivos.len()
            ),
        );
        return;
    }
    let prioridade = untrack(|| n.prioridade());

    if n.modo.get_untracked() == Modo::Pdf
        && let Some(item) = itens.first()
        && let Some(pdf) = item.pdf.clone()
    {
        n.preparando.set(true);
        let base = Preparo {
            nome: item.nome.clone(),
            arquivo: 1,
            arquivos: 1,
            feitas: 0,
            paginas: 0,
        };
        n.preparo.set(Some(base.clone()));
        let r = extrair(&pdf, move |feitas, total| {
            n.preparo.set(Some(Preparo {
                feitas,
                paginas: total,
                ..base.clone()
            }));
        })
        .await;
        n.preparo.set(None);
        n.preparando.set(false);
        match r {
            Ok(p) if p.is_empty() => {
                crate::avisar("error", "Nenhuma página foi extraída do PDF.");
                return;
            }
            Ok(p) => {
                if let Some(lim) = limite
                    && p.len() as f64 > lim.floor().max(1.0)
                {
                    crate::avisar(
                        "error",
                        &format!(
                            "PDF possui {} páginas e excede o limite de {} páginas por seção.",
                            p.len(),
                            lim.floor().max(1.0)
                        ),
                    );
                    return;
                }
                paginas = p;
            }
            Err(e) => {
                crate::avisar("error", &e);
                return;
            }
        }
    }

    n.criando.set(true);
    if lote {
        criar_lote(n, itens, &categoria, &origem, &destino, prioridade, limite).await;
    } else {
        criar_uma(
            n, &nome, &categoria, &origem, &destino, prioridade, &paginas,
        )
        .await;
    }
    n.criando.set(false);
}

async fn criar_uma(
    _n: N,
    nome: &str,
    categoria: &str,
    origem: &str,
    destino: &str,
    prioridade: &str,
    paginas: &[web_sys::File],
) {
    let Some(form) = formulario(nome, prioridade, origem, destino, paginas) else {
        crate::avisar("error", "Erro ao criar seção.");
        return;
    };
    let (s, v) = match enviar_formulario("/api/sections", &form).await {
        Ok(r) => r,
        Err(_) => {
            crate::avisar("error", "Erro ao criar seção.");
            return;
        }
    };
    if s == 401 {
        return;
    }
    if !(200..300).contains(&s) {
        crate::avisar("error", &mensagem(&v, "Não foi possível criar a seção."));
        return;
    }
    // shortcut: a rota devolve o id em `section.id`, mas a tela antiga só lia o `id` do topo
    // e por isso sempre voltava à lista; mantido igual até alguém decidir abrir a seção criada.
    if let Some(id) = id_criado(&v) {
        if !categoria.is_empty() {
            match aplicar_categoria(id, categoria).await {
                Aplicada::SemSessao => return,
                Aplicada::Nao(m) => crate::avisar("warning", &m),
                Aplicada::Sim => {}
            }
        }
        crate::avisar(
            "success",
            "Seção criada com sucesso. Use o botão Processar para iniciar a fila.",
        );
        crate::navegar(&format!("/inicio/secoes/{id}"));
        return;
    }
    crate::avisar("success", "Seção criada com sucesso.");
    crate::navegar("/inicio/secoes");
}

async fn criar_lote(
    n: N,
    itens: Vec<Item>,
    categoria: &str,
    origem: &str,
    destino: &str,
    prioridade: &str,
    limite: Option<f64>,
) {
    let fazer: Vec<Item> = itens
        .iter()
        .filter(|i| n.andamento(i.id).fase != Fase::Feita)
        .cloned()
        .collect();
    if fazer.is_empty() {
        crate::avisar("info", "Todas as seções já foram criadas com sucesso.");
        crate::navegar("/inicio/secoes");
        return;
    }
    let (mut criadas, mut falhas) = (0usize, 0usize);
    let mut avisos: Vec<String> = Vec::new();
    for item in fazer {
        let id = item.id;
        let nome_secao = {
            let s = sugestao_pdf(&item.nome);
            if s.is_empty() { item.nome.clone() } else { s }
        };
        let paginas = if let Some(pdf) = item.pdf.clone() {
            n.marcar(id, Andamento::novo(Fase::Extraindo, "Convertendo PDF..."));
            let r = extrair(&pdf, move |feitas, total| {
                n.marcar(
                    id,
                    Andamento {
                        feitas,
                        paginas: total,
                        ..Andamento::novo(Fase::Extraindo, "Extraindo páginas...")
                    },
                );
            })
            .await;
            match r {
                Ok(p) => match limite.map(|l| l.floor().max(1.0)) {
                    Some(lim) if p.len() as f64 > lim => {
                        n.marcar(
                            id,
                            Andamento::novo(
                                Fase::Erro,
                                format!(
                                    "PDF possui {} páginas e excede o limite de {lim} páginas por seção.",
                                    p.len()
                                ),
                            ),
                        );
                        falhas += 1;
                        continue;
                    }
                    _ => p,
                },
                Err(e) => {
                    n.marcar(id, Andamento::novo(Fase::Erro, e));
                    falhas += 1;
                    continue;
                }
            }
        } else {
            let total = item.arquivos.len() as u32;
            n.marcar(
                id,
                Andamento {
                    feitas: total,
                    paginas: total,
                    ..Andamento::novo(Fase::Extraindo, "Preparando páginas extraídas...")
                },
            );
            item.arquivos.clone()
        };
        if paginas.is_empty() {
            n.marcar(
                id,
                Andamento::novo(Fase::Erro, "Nenhuma página extraída do PDF."),
            );
            falhas += 1;
            continue;
        }
        n.marcar(
            id,
            Andamento::novo(
                Fase::Enviando,
                format!("Enviando {} página(s)...", paginas.len()),
            ),
        );
        let resposta = match formulario(&nome_secao, prioridade, origem, destino, &paginas) {
            Some(f) => enviar_formulario("/api/sections", &f).await,
            None => Err(()),
        };
        let (s, v) = match resposta {
            Ok(r) => r,
            Err(_) => {
                n.marcar(
                    id,
                    Andamento::novo(
                        Fase::Erro,
                        format!("Erro ao criar a seção \"{nome_secao}\"."),
                    ),
                );
                falhas += 1;
                continue;
            }
        };
        if s == 401 {
            n.marcar(
                id,
                Andamento::novo(Fase::Erro, "Sessão expirada durante o envio."),
            );
            return;
        }
        if !(200..300).contains(&s) {
            n.marcar(
                id,
                Andamento::novo(
                    Fase::Erro,
                    mensagem(
                        &v,
                        &format!("Não foi possível criar a seção \"{nome_secao}\"."),
                    ),
                ),
            );
            falhas += 1;
            continue;
        }
        criadas += 1;
        let Some(secao) = id_criado(&v) else {
            avisos.push(format!(
                "\"{nome_secao}\" criada sem ID válido para acessar direto."
            ));
            n.marcar(
                id,
                Andamento::novo(Fase::Feita, "Seção criada, mas sem ID de retorno válido."),
            );
            continue;
        };
        if categoria.is_empty() {
            n.marcar(
                id,
                Andamento::novo(Fase::Feita, "Seção criada com sucesso."),
            );
            continue;
        }
        n.marcar(
            id,
            Andamento::novo(Fase::Categorizando, "Seção criada. Aplicando categoria..."),
        );
        match aplicar_categoria(secao, categoria).await {
            Aplicada::SemSessao => {
                n.marcar(
                    id,
                    Andamento::novo(Fase::Erro, "Sessão expirada ao aplicar categoria."),
                );
                return;
            }
            Aplicada::Nao(m) => {
                avisos.push(m);
                n.marcar(
                    id,
                    Andamento::novo(Fase::Feita, "Seção criada (categoria não aplicada)."),
                );
            }
            Aplicada::Sim => n.marcar(
                id,
                Andamento::novo(Fase::Feita, "Seção criada e categorizada."),
            ),
        }
    }
    if let Some(a) = avisos.first() {
        crate::avisar("warning", a);
    }
    if criadas > 0 && falhas == 0 {
        crate::avisar(
            "success",
            &if criadas == 1 {
                "1 seção criada com sucesso. Use o botão Processar para iniciar a fila.".to_string()
            } else {
                format!(
                    "{criadas} seção(ões) criada(s) com sucesso. Use o botão Processar em cada seção para iniciar a fila."
                )
            },
        );
        crate::navegar("/inicio/secoes");
    } else if criadas > 0 {
        crate::avisar(
            "success",
            &format!(
                "{criadas} seção(ões) criada(s). {falhas} com erro — corrija e tente novamente."
            ),
        );
    } else {
        crate::avisar(
            "error",
            "Nenhuma seção foi criada. Verifique os erros e tente novamente.",
        );
    }
}

// ---------- itens flutuantes (lista de idiomas e categoria) ----------

/// Põe o item flutuante junto ao gatilho, embaixo ou, sem espaço, em cima.
fn posicionar(gatilho: &str, el: &web_sys::HtmlElement, vao: f64, largura_igual: bool) {
    let Some(g) = document().get_element_by_id(gatilho) else {
        return;
    };
    let r = g.get_bounding_client_rect();
    let janela = window();
    let vw = janela
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(1024.0);
    let vh = janela
        .inner_height()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(768.0);
    let estilo = el.style();
    let _ = estilo.set_property("position", "fixed");
    let _ = estilo.set_property("z-index", "50");
    let largura = format!("{}px", r.width().round());
    let _ = estilo.set_property(if largura_igual { "width" } else { "min-width" }, &largura);
    let (w, h) = (f64::from(el.offset_width()), f64::from(el.offset_height()));
    let baixo = vh - r.bottom() - vao;
    let cima = r.top() - vao;
    let em_cima = h > baixo && cima > baixo;
    let topo = if em_cima {
        r.top() - vao - h
    } else {
        r.bottom() + vao
    };
    let esquerda = r.left().min(vw - w).max(0.0);
    let _ = estilo.set_property("left", &format!("{esquerda}px"));
    let _ = estilo.set_property("top", &format!("{topo}px"));
    let _ = el.set_attribute("data-side", if em_cima { "top" } else { "bottom" });
}

fn reposicionar(n: N) {
    let alvo = if n.cat_aberta.get_untracked() {
        Some(("section-category-select", 6.0, true))
    } else {
        n.lista.get_untracked().map(|id| (id, 0.0, false))
    };
    let Some((id, vao, igual)) = alvo else { return };
    if let Some(el) = document()
        .query_selector("[data-flutua]")
        .ok()
        .flatten()
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
    {
        posicionar(id, &el, vao, igual);
    }
}

fn fechar_categoria(n: N) {
    if !n.cat_aberta.get_untracked() {
        return;
    }
    if n.cat_pular.get_value() {
        n.cat_pular.set_value(false);
    } else {
        let busca = normalizar_categoria(&n.cat_busca.get_untracked());
        if !busca.is_empty() {
            n.categoria.set(busca.clone());
            spawn_local(garantir_categoria(n, busca));
        }
    }
    n.cat_busca.set(String::new());
    n.cat_aberta.set(false);
}

fn escolher_categoria(n: N, valor: &str) {
    let valor = normalizar_categoria(valor);
    n.cat_pular.set_value(true);
    fechar_categoria(n);
    n.categoria.set(valor.clone());
    if !valor.is_empty() {
        spawn_local(garantir_categoria(n, valor));
    }
}

fn fechar_lista(n: N, focar: bool) {
    if let Some(id) = n.lista.get_untracked() {
        n.lista.set(None);
        if focar
            && let Some(g) = document()
                .get_element_by_id(id)
                .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
        {
            let _ = g.focus();
        }
    }
}

fn seletor(
    n: N,
    id: &'static str,
    rotulo: &'static str,
    valor: RwSignal<String>,
    opcoes: &'static [(&'static str, &'static str)],
) -> impl IntoView {
    let nome = move || {
        let v = valor.get();
        opcoes
            .iter()
            .find(|(c, _)| *c == v)
            .map_or(v, |(_, t)| (*t).to_string())
    };
    let aberto = move || n.lista.get() == Some(id);
    view! {
        <div class="space-y-1" data-sel-raiz="">
            <label class="text-sm font-medium text-foreground" for=id>{rotulo}</label>
            <button type="button" role="combobox" id=id data-slot="select-trigger" data-size="default"
                aria-expanded=move || aberto().to_string() aria-autocomplete="none"
                data-state=move || if aberto() { "open" } else { "closed" }
                class=N_TRIG disabled=move || n.criando.get()
                on:click=move |_| {
                    if aberto() { n.lista.set(None) } else { fechar_categoria(n); n.lista.set(Some(id)) }
                }>
                <span data-slot="select-value" style="pointer-events: none;">{nome}</span>
                {ic(i::CHEVRON_DOWN, "size-4 opacity-50")}
            </button>
            {move || aberto().then(|| {
                let caixa = NodeRef::<leptos::html::Div>::new();
                Effect::new(move |_| {
                    let Some(el) = caixa.get() else { return };
                    posicionar(id, &el, 0.0, false);
                    let atual = valor.get_untracked();
                    let marcado = el
                        .query_selector(&format!("[data-valor=\"{atual}\"]"))
                        .ok()
                        .flatten()
                        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok());
                    if let Some(m) = marcado { let _ = m.focus(); }
                });
                view! {
                    <Portal>
                        <div node_ref=caixa role="listbox" data-slot="select-content" data-state="open" data-side="bottom"
                            data-flutua="" data-sel-raiz="" class=N_SEL_CONT
                            on:keydown=move |ev| teclas_lista(n, valor, ev)>
                            <div data-slot="select-viewport" class="p-1 w-full scroll-my-1">
                                {opcoes.iter().map(|&(codigo, texto)| {
                                    let marcado = move || valor.get() == codigo;
                                    view! {
                                        <div role="option" data-slot="select-item" tabindex="-1" data-valor=codigo
                                            aria-selected=move || marcado().to_string()
                                            data-state=move || if marcado() { "checked" } else { "unchecked" }
                                            class=SELECT_ITEM
                                            on:pointermove=move |ev| {
                                                if let Some(el) = ev.current_target().and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok()) {
                                                    let _ = el.focus();
                                                }
                                            }
                                            on:click=move |_| { valor.set(codigo.to_string()); fechar_lista(n, true); }>
                                            <span class="absolute right-2 flex size-3.5 items-center justify-center">
                                                {move || marcado().then(|| ic(i::CHECK, "size-4"))}
                                            </span>
                                            <span>{texto}</span>
                                        </div>
                                    }
                                }).collect_view()}
                            </div>
                        </div>
                    </Portal>
                }
            })}
        </div>
    }
}

fn teclas_lista(n: N, valor: RwSignal<String>, ev: web_sys::KeyboardEvent) {
    let Some(caixa) = ev
        .current_target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    else {
        return;
    };
    let itens: Vec<web_sys::HtmlElement> = caixa
        .query_selector_all("[data-slot=select-item]")
        .map(|l| {
            (0..l.length())
                .filter_map(|k| l.get(k)?.dyn_into().ok())
                .collect()
        })
        .unwrap_or_default();
    let ativo = document().active_element();
    let pos = itens.iter().position(|e| {
        ativo
            .as_ref()
            .is_some_and(|a| a == e.unchecked_ref::<web_sys::Element>())
    });
    match ev.key().as_str() {
        "ArrowDown" | "ArrowUp" => {
            ev.prevent_default();
            let k = match (ev.key().as_str(), pos) {
                ("ArrowDown", Some(p)) => (p + 1).min(itens.len().saturating_sub(1)),
                ("ArrowUp", Some(p)) => p.saturating_sub(1),
                _ => 0,
            };
            if let Some(e) = itens.get(k) {
                let _ = e.focus();
            }
        }
        "Enter" | " " => {
            ev.prevent_default();
            if let Some(c) = pos.and_then(|p| itens[p].get_attribute("data-valor")) {
                valor.set(c);
            }
            fechar_lista(n, true);
        }
        "Tab" => fechar_lista(n, false),
        _ => {}
    }
}

fn categoria(n: N) -> impl IntoView {
    let filtradas = move || {
        let busca = normalizar_categoria(&n.cat_busca.get());
        let chave = chave_categoria(&busca);
        n.opcoes
            .get()
            .into_iter()
            .filter(|c| busca.is_empty() || chave_categoria(c).contains(&chave))
            .collect::<Vec<_>>()
    };
    let pode_criar = move || {
        let busca = normalizar_categoria(&n.cat_busca.get());
        !busca.is_empty()
            && !n.opcoes.with(|o| {
                o.iter()
                    .any(|c| chave_categoria(c) == chave_categoria(&busca))
            })
    };
    let quantos = move || {
        filtradas().len()
            + usize::from(pode_criar())
            + usize::from(!n.categoria.with(String::is_empty))
    };
    let escolher_destaque = move || {
        let k = n.cat_destaque.get_untracked();
        let lista = filtradas();
        if let Some(c) = lista.get(k) {
            escolher_categoria(n, c);
        } else if k == lista.len() && pode_criar() {
            escolher_categoria(n, &n.cat_busca.get_untracked());
        } else if k < quantos() {
            escolher_categoria(n, "");
        }
    };
    let ocupado = move || {
        n.criando.get() || n.preparando.get() || n.cat_carregando.get() || n.cat_salvando.get()
    };
    Effect::new(move |_| {
        n.cat_busca.track();
        n.cat_destaque.set(0);
    });
    view! {
        <div class="space-y-1.5" data-cat-raiz="">
            <label for="section-category-select" class="text-sm font-medium text-foreground">"Categoria (opcional)"</label>
            <button data-slot="popover-trigger" id="section-category-select" type="button" role="combobox"
                aria-expanded=move || n.cat_aberta.get().to_string()
                data-state=move || if n.cat_aberta.get() { "open" } else { "closed" }
                class=N_CAT disabled=ocupado
                on:click=move |_| {
                    if n.cat_aberta.get_untracked() {
                        fechar_categoria(n);
                    } else {
                        n.lista.set(None);
                        n.cat_busca.set(n.categoria.get_untracked());
                        n.cat_aberta.set(true);
                    }
                }>
                <span class=move || if n.categoria.with(String::is_empty) { "truncate text-muted-foreground" } else { "truncate" }>
                    {move || { let c = n.categoria.get(); if c.is_empty() { "Selecione ou crie uma categoria".to_string() } else { c } }}
                </span>
                {move || if n.cat_carregando.get() || n.cat_salvando.get() {
                    ic(i::LOADER, "h-4 w-4 shrink-0 animate-spin text-muted-foreground").into_any()
                } else {
                    ic(i::CHEVRON_DOWN, "h-4 w-4 shrink-0 text-muted-foreground").into_any()
                }}
            </button>
            {move || n.cat_aberta.get().then(|| {
                let campo = NodeRef::<leptos::html::Input>::new();
                let caixa = NodeRef::<leptos::html::Div>::new();
                Effect::new(move |_| {
                    if let Some(el) = caixa.get() { posicionar("section-category-select", &el, 6.0, true); }
                    if let Some(c) = campo.get() { let _ = c.focus(); }
                });
                view! {
                    <Portal>
                        <div node_ref=caixa data-slot="popover-content" data-state="open" data-side="bottom" data-align="start"
                            data-flutua="" data-cat-raiz="" class=POP_CAT>
                            <div data-slot="command" class="bg-popover text-popover-foreground flex h-full w-full flex-col overflow-hidden rounded-md">
                                <div data-slot="command-input-wrapper" class="flex h-9 items-center gap-2 border-b px-3">
                                    {ic(i::SEARCH, "size-4 shrink-0 opacity-50")}
                                    <input node_ref=campo data-slot="command-input" class=CMD_INPUT
                                        placeholder="Buscar ou criar categoria..." maxlength="64"
                                        prop:value=move || n.cat_busca.get()
                                        on:input=move |ev| n.cat_busca.set(event_target_value(&ev))
                                        on:keydown=move |ev| match ev.key().as_str() {
                                            "Enter" => {
                                                ev.prevent_default();
                                                if pode_criar() {
                                                    escolher_categoria(n, &n.cat_busca.get_untracked());
                                                } else {
                                                    escolher_destaque();
                                                }
                                            }
                                            "ArrowDown" => {
                                                ev.prevent_default();
                                                let total = quantos();
                                                if total > 0 { n.cat_destaque.update(|k| *k = (*k + 1).min(total - 1)); }
                                            }
                                            "ArrowUp" => {
                                                ev.prevent_default();
                                                n.cat_destaque.update(|k| *k = k.saturating_sub(1));
                                            }
                                            _ => {}
                                        } />
                                </div>
                                <div data-slot="command-list" role="listbox" class=CMD_LIST>
                                    {move || {
                                        let lista = filtradas();
                                        let criar = pode_criar();
                                        let limpar = !n.categoria.with(String::is_empty);
                                        if lista.is_empty() && !criar && !limpar {
                                            return view! { <div data-slot="command-empty" class="py-6 text-center text-sm">"Nenhuma categoria encontrada."</div> }.into_any();
                                        }
                                        let atual = chave_categoria(&n.categoria.get());
                                        let total = lista.len();
                                        let sel = move |k: usize| move || (n.cat_destaque.get() == k).to_string();
                                        let itens = lista.into_iter().enumerate().map(|(k, c)| {
                                            let ativa = chave_categoria(&c) == atual;
                                            let (c1, c2, c3) = (c.clone(), c.clone(), c.clone());
                                            view! {
                                                <div data-slot="command-item" role="option" data-selected=sel(k) class=format!("{ITEM_CMD} group text-sm")
                                                    on:mouseenter=move |_| n.cat_destaque.set(k)
                                                    on:click=move |_| escolher_categoria(n, &c1)>
                                                    {ic(i::CHECK, if ativa { "h-4 w-4 shrink-0 opacity-100" } else { "h-4 w-4 shrink-0 opacity-0" })}
                                                    <span class="min-w-0 flex-1 truncate">{c.clone()}</span>
                                                    <button type="button" aria-label=format!("Excluir categoria {c2}") title=format!("Excluir categoria {c2}")
                                                        class="ml-1 inline-flex h-6 w-6 items-center justify-center rounded-sm border border-transparent text-muted-foreground/80 transition hover:border-border hover:bg-muted hover:text-destructive"
                                                        on:pointerdown=move |ev| { ev.prevent_default(); ev.stop_propagation(); }
                                                        on:click=move |ev| {
                                                            ev.prevent_default();
                                                            ev.stop_propagation();
                                                            let alvo = normalizar_categoria(&c3);
                                                            if alvo.is_empty() { return; }
                                                            n.cat_pular.set_value(true);
                                                            fechar_categoria(n);
                                                            n.cat_excluir.set(alvo);
                                                            n.cat_dialogo.set(true);
                                                        }>
                                                        {ic(i::X, "h-3.5 w-3.5")}
                                                    </button>
                                                </div>
                                            }
                                        }).collect_view();
                                        let criar_item = criar.then(|| {
                                            let nome = normalizar_categoria(&n.cat_busca.get());
                                            view! {
                                                <div data-slot="command-item" role="option" data-selected=sel(total) class=format!("{ITEM_CMD} text-sm")
                                                    on:mouseenter=move |_| n.cat_destaque.set(total)
                                                    on:click=move |_| escolher_categoria(n, &n.cat_busca.get_untracked())>
                                                    <span class="truncate">{format!("Criar categoria \"{nome}\"")}</span>
                                                </div>
                                            }
                                        });
                                        let limpar_item = limpar.then(|| {
                                            let k = total + usize::from(criar);
                                            view! {
                                                <div data-slot="command-item" role="option" data-selected=sel(k) class=format!("{ITEM_CMD} text-sm text-muted-foreground")
                                                    on:mouseenter=move |_| n.cat_destaque.set(k)
                                                    on:click=move |_| escolher_categoria(n, "")>
                                                    "Remover categoria"
                                                </div>
                                            }
                                        });
                                        view! { {itens} {criar_item} {limpar_item} }.into_any()
                                    }}
                                </div>
                            </div>
                        </div>
                    </Portal>
                }
            })}
            <p class="text-xs text-muted-foreground">"Opcional. Escolha uma categoria existente ou crie uma nova."</p>
        </div>
    }
}

// ---------- tela ----------

fn barra(valor: impl Fn() -> f64 + Send + Sync + 'static, classe: &'static str) -> impl IntoView {
    view! {
        <div data-slot="progress" class=classe>
            <div data-slot="progress-indicator" class="bg-primary h-full w-full flex-1 transition-all"
                style=move || format!("transform: translateX(-{}%);", 100.0 - valor())></div>
        </div>
    }
}

fn botao_modo(
    n: N,
    modo: Modo,
    primeiro: bool,
    icone: (&'static str, &'static str),
    texto: &'static str,
) -> impl IntoView {
    let classe = move || {
        let borda = if primeiro {
            ""
        } else {
            " border-l border-border"
        };
        let cor = if n.modo.get() == modo {
            "bg-primary text-primary-foreground"
        } else {
            "bg-background text-muted-foreground hover:bg-muted/50"
        };
        format!("flex items-center gap-2 px-4 py-1.5 text-sm transition-colors{borda} {cor}")
    };
    view! {
        <button type="button" class=classe disabled=move || n.ocupado() on:click=move |_| trocar_modo(n, modo)>
            {ic(icone, "h-4 w-4")}
            {texto}
        </button>
    }
}

fn arquivos(n: N) -> impl IntoView {
    let modo = move || n.modo.get();
    let lote_agora = move || n.lote_agora();
    let qtd = move || n.itens.with(Vec::len);
    let bloqueio = move || {
        let pdf_um = modo() == Modo::Pdf && qtd() > 0;
        let pdf_lote = modo() == Modo::Lote && qtd() as u32 >= lote_agora();
        let imagens = modo() == Modo::Imagens
            && n.limite_paginas
                .get()
                .is_some_and(|l| n.total_paginas() as f64 >= l);
        (pdf_um, pdf_lote, imagens)
    };
    let bloqueado = move || {
        let (a, b, c) = bloqueio();
        a || b || c
    };
    let classe_area = move || {
        let mut c = String::from("rounded-lg border-2 border-dashed p-5 sm:p-6 transition-colors ");
        if bloqueado() {
            c.push_str("border-border bg-muted/10 cursor-not-allowed opacity-70");
        } else if n.arrastando.get() {
            c.push_str("cursor-pointer border-primary bg-primary/10");
        } else {
            c.push_str("cursor-pointer border-border bg-muted/20 hover:border-primary/50 hover:bg-muted/35");
        }
        c
    };
    let ao_escolher = move |ev: web_sys::Event| {
        let Some(el) = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
        else {
            return;
        };
        let lista = arquivos_de(el.files());
        el.set_value("");
        spawn_local(adicionar(n, lista));
    };
    let texto_area = move || {
        let (pdf_um, pdf_lote, imagens) = bloqueio();
        let lim = n.limite_paginas.get();
        let (a, b) = if imagens {
            (
                "Limite atingido".to_string(),
                format!("{} imagens carregadas.", lim.unwrap_or(0.0)),
            )
        } else if pdf_lote {
            (
                "Limite de PDFs em massa atingido".into(),
                format!(
                    "Você já adicionou o limite disponível ({} PDF(s)). Remova um para adicionar outro.",
                    lote_agora()
                ),
            )
        } else if pdf_um {
            (
                "PDF já carregado".into(),
                "Descarte o PDF atual para carregar outro.".into(),
            )
        } else if modo() == Modo::Lote {
            (
                format!(
                    "Arraste até {} PDF(s) ou clique para selecionar",
                    lote_agora()
                ),
                format!("{} / {} PDF(s) adicionados", qtd(), lote_agora()),
            )
        } else if modo() == Modo::Pdf {
            (
                "Arraste um PDF ou clique para selecionar".into(),
                "Formato aceito: PDF".into(),
            )
        } else {
            let paginas = n.total_paginas();
            (
                if paginas > 0 {
                    "Clique para adicionar mais imagens"
                } else {
                    "Arraste imagens ou clique para selecionar"
                }
                .into(),
                match lim {
                    Some(l) => format!("{paginas} / {l} imagens — JPG, PNG, WEBP…"),
                    None => "JPG, PNG, WEBP e outros formatos de imagem".into(),
                },
            )
        };
        view! {
            <p class="text-sm text-foreground font-medium">{a}</p>
            <p class="text-xs text-muted-foreground">{b}</p>
        }
    };
    let selo = move || {
        if modo() == Modo::Imagens {
            let lim = n
                .limite_paginas
                .get()
                .map(|l| format!(" / {l}"))
                .unwrap_or_default();
            format!("{}{lim} imagem(ns)", qtd())
        } else {
            let paginas = n.total_paginas();
            if paginas > 0 {
                format!("{paginas} página(s)")
            } else if n.itens.with(|l| l.iter().any(|i| i.pdf.is_some())) {
                if modo() == Modo::Lote {
                    format!("{} PDF(s) selecionado(s)", qtd())
                } else {
                    "PDF selecionado".into()
                }
            } else {
                "0 página(s)".into()
            }
        }
    };
    view! {
        <div data-slot="card" data-tour="upload-area" class=CARD_ARQ>
            <div class="flex flex-wrap items-center justify-between gap-2">
                <div>
                    <h2 class="text-base font-semibold text-foreground">"Arquivos para traduzir"</h2>
                    <p class="text-xs text-muted-foreground">{move || match modo() {
                        Modo::Pdf => "Um único PDF — páginas extraídas localmente e enviadas como imagens.",
                        Modo::Lote => "Vários PDFs — cada um vira uma seção, extraído localmente de 1 em 1.",
                        Modo::Imagens => "Várias imagens de uma vez (JPG, PNG, WEBP…).",
                    }}</p>
                </div>
            </div>
            <div class="flex rounded-md border border-border overflow-hidden w-fit">
                {botao_modo(n, Modo::Pdf, true, i::FILE_TEXT, "PDF")}
                {botao_modo(n, Modo::Lote, false, i::FILE_TEXT, "PDF em Massa")}
                {botao_modo(n, Modo::Imagens, false, i::FILE_IMAGE, "Imagens")}
            </div>
            {move || (modo() == Modo::Lote).then(|| view! {
                <div class="rounded-lg border border-primary/25 bg-primary/8 p-3">
                    <p class="text-sm font-medium text-foreground">"Tradução PDF em Massa"</p>
                    <p class="mt-1 text-xs text-muted-foreground">"Cada PDF vira uma seção separada com o nome do arquivo."</p>
                    <p class="mt-1 text-xs text-muted-foreground">
                        "Disponível agora: " <span class="font-medium text-foreground">{lote_agora()}</span>
                        {format!(" / {} PDF(s)", if n.admin() { LOTE_MAX_ADMIN } else { LOTE_MAX })}
                    </p>
                    <p class="mt-1 text-xs text-muted-foreground">
                        "Atual: " <span class="font-medium text-foreground">{qtd()}</span> " PDF(s) carregado(s)"
                    </p>
                    {(qtd() as u32 > lote_agora()).then(|| view! {
                        <p class="mt-1 text-xs text-amber-700 dark:text-amber-400">
                            {format!("Remova {} PDF(s) para respeitar o limite disponível atual.", qtd() as u32 - lote_agora())}
                        </p>
                    })}
                </div>
            })}
            <input node_ref=n.entrada_pdf type="file" data-slot="input" accept=".pdf,application/pdf"
                multiple=move || modo() == Modo::Lote class=format!("{N_INPUT} hidden")
                disabled=move || n.ocupado() || (modo() == Modo::Pdf && qtd() > 0) || (modo() == Modo::Lote && qtd() as u32 >= lote_agora())
                on:change=ao_escolher />
            <input node_ref=n.entrada_img type="file" data-slot="input" accept="image/*" multiple
                class=format!("{N_INPUT} hidden")
                disabled=move || n.ocupado() || modo() != Modo::Imagens
                on:change=ao_escolher />
            <div class=classe_area
                on:click=move |_| {
                    if bloqueado() || n.ocupado() { return; }
                    let r = if modo() == Modo::Imagens { n.entrada_img } else { n.entrada_pdf };
                    if let Some(el) = r.get_untracked() { el.click(); }
                }
                on:dragover=move |ev| { ev.prevent_default(); if !bloqueado() { n.arrastando.set(true); } }
                on:dragleave=move |ev| { ev.prevent_default(); n.arrastando.set(false); }
                on:drop=move |ev| {
                    ev.prevent_default();
                    n.arrastando.set(false);
                    if bloqueado() { return; }
                    let lista = arquivos_de(ev.data_transfer().and_then(|d| d.files()));
                    spawn_local(adicionar(n, lista));
                }>
                <div class="flex flex-col items-center justify-center text-center gap-2">
                    {move || ic(if modo() == Modo::Imagens { i::FILE_IMAGE } else { i::FILE_TEXT }, "h-6 w-6 text-muted-foreground")}
                    {texto_area}
                </div>
            </div>
            {move || n.preparo.get().filter(|_| n.preparando.get()).map(|p| {
                let geral = progresso_geral(p.arquivo, p.arquivos, p.feitas, p.paginas);
                let (feitas, paginas) = (p.feitas, p.paginas);
                view! {
                    <div class="rounded-md border border-border bg-muted/20 p-3 space-y-2">
                        <div class="flex items-center gap-2 text-sm text-foreground">
                            {ic(i::LOADER, "h-4 w-4 animate-spin")}
                            {format!("Preparando anexos... arquivo {} de {}", p.arquivo, p.arquivos)}
                        </div>
                        <p class="text-xs text-muted-foreground truncate" title=p.nome.clone()>{p.nome.clone()}</p>
                        {barra(move || geral, N_BARRA)}
                        {(paginas > 0).then(|| view! {
                            <p class="text-xs text-muted-foreground">{format!("Processando: {feitas} / {paginas}")}</p>
                            {barra(move || f64::from(feitas) / f64::from(paginas) * 100.0, N_BARRA)}
                        })}
                    </div>
                }
            })}
            <div class="flex flex-wrap gap-2">
                <span data-slot="badge" class=BADGE_OUT>{selo}</span>
            </div>
            {move || if qtd() > 0 {
                view! {
                    <div class="rounded-md border border-border bg-muted/20 p-2 max-h-56 overflow-auto space-y-2">
                        <For each=move || n.itens.get() key=|it| it.id let:item>
                            {linha(n, item)}
                        </For>
                    </div>
                }.into_any()
            } else {
                view! {
                    <p class="text-xs text-muted-foreground">
                        {if modo() == Modo::Imagens { "Nenhuma imagem carregada ainda." } else { "Nenhum PDF carregado ainda." }}
                    </p>
                }.into_any()
            }}
        </div>
    }
}

fn linha(n: N, item: Item) -> impl IntoView {
    let id = item.id;
    let modo = n.modo.get_untracked();
    let miniatura = match (&item.capa, modo) {
        (Some(u), _) => view! {
            <img src=u.clone() alt=format!("Preview {}", item.nome) loading="lazy"
                class="h-[100px] w-[70px] rounded-sm border border-border/60 object-cover shrink-0" />
        }.into_any(),
        (None, Modo::Imagens) => ic(i::FILE_IMAGE, "h-3.5 w-3.5 text-muted-foreground shrink-0").into_any(),
        (None, _) => ic(i::FILE_TEXT, "h-3.5 w-3.5 text-muted-foreground shrink-0").into_any(),
    };
    let detalhe = match modo {
        Modo::Pdf => Some(view! {
            <p class="text-xs text-muted-foreground">
                {if item.pdf.is_some() { "Pronto para converter ao criar".to_string() } else { format!("{} página(s) extraída(s)", item.arquivos.len()) }}
            </p>
        }.into_any()),
        Modo::Lote => {
            let secao = {
                let s = sugestao_pdf(&item.nome);
                if s.is_empty() { item.nome.clone() } else { s }
            };
            let a = move || n.andamento(id);
            Some(view! {
                <div class="mt-0.5 space-y-0.5">
                    <p class="flex items-center gap-1.5 text-[11px]">
                        {move || {
                            let f = a().fase;
                            if f.rodando() {
                                ic(i::LOADER, "h-3 w-3 animate-spin text-muted-foreground").into_any()
                            } else {
                                let cor = match f { Fase::Feita => "bg-emerald-500", Fase::Erro => "bg-red-500", _ => "bg-muted-foreground/50" };
                                view! { <span class=format!("h-1.5 w-1.5 rounded-full {cor}")></span> }.into_any()
                            }
                        }}
                        <span class=move || format!("font-medium {}", a().fase.rotulo().1)>{move || a().fase.rotulo().0}</span>
                    </p>
                    <p class="text-[11px] text-muted-foreground truncate" title=move || a().texto>{move || a().texto}</p>
                    {move || {
                        let x = a();
                        (x.fase == Fase::Extraindo && x.paginas > 0)
                            .then(|| barra(move || f64::from(x.feitas) / f64::from(x.paginas) * 100.0, N_BARRA_15))
                    }}
                    <p class="text-[11px] text-muted-foreground truncate">{format!("seção: {secao}")}</p>
                </div>
            }.into_any())
        }
        Modo::Imagens => None,
    };
    view! {
        <div class="flex items-start justify-between gap-2 rounded-md border border-border/70 bg-background/60 px-2 py-1.5">
            <div class="min-w-0 flex items-center gap-2">
                {miniatura}
                <div class="min-w-0">
                    <p class="text-sm text-foreground truncate" title=item.nome.clone()>{item.nome.clone()}</p>
                    {detalhe}
                </div>
            </div>
            <button type="button" data-slot="button" class=N_REMOVER aria-label=format!("Remover {}", item.nome)
                disabled=move || n.ocupado() on:click=move |_| remover(n, id)>
                {ic(i::X, "h-4 w-4")}
            </button>
        </div>
    }
}

fn configuracao(n: N) -> impl IntoView {
    let destinos: &'static [(&str, &str)] = &IDIOMAS[1..];
    view! {
        <div data-slot="card" data-tour="lang-config" class=CARD_CONF>
            <div class="p-4 space-y-3">
                <button type="button" class="w-full flex items-center justify-between hover:opacity-80 transition-opacity text-left"
                    on:click=move |_| n.config.update(|v| *v = !*v)>
                    <h2 class="text-base font-semibold text-foreground">"Configuração"</h2>
                    {move || ic(if n.config.get() { i::CHEVRON_UP } else { i::CHEVRON_DOWN }, "h-4 w-4 text-muted-foreground shrink-0")}
                </button>
                <div class="grid grid-cols-2 sm:grid-cols-3 gap-2">
                    {seletor(n, "section-source-lang", "Origem", n.origem, IDIOMAS)}
                    {seletor(n, "section-target-lang", "Destino", n.destino, destinos)}
                </div>
                {categoria(n)}
            </div>
            {move || n.config.get().then(|| {
                let sugestao = move || {
                    let s = n.sugestao.get();
                    (n.itens.with(|l| !l.is_empty()) && !s.is_empty()).then_some(s)
                };
                view! {
                    <div class="px-4 pb-4 border-t border-border pt-4 space-y-3">
                        <div class="space-y-2">
                            <label class="text-sm font-medium text-foreground" for="section-name">"Nome da seção"</label>
                            <input id="section-name" data-slot="input" class=N_INPUT
                                placeholder=move || sugestao().map_or("Ex: Capítulo 11".to_string(), |s| format!("Sugestão: {s}"))
                                prop:value=move || n.nome.get()
                                on:input=move |ev| n.nome.set(event_target_value(&ev))
                                disabled=move || n.ocupado() />
                            {move || sugestao().map(|s| view! {
                                <p class="text-xs text-muted-foreground">{format!("Sugestão baseada no PDF: {s}")}</p>
                            })}
                        </div>
                        <div class="rounded-md border border-border bg-muted/20 px-3 py-2">
                            <p class="text-xs font-medium text-foreground">"Prioridade automática"</p>
                            <p class="text-sm text-foreground">{move || if n.carregando_papel.get() {
                                "Calculando prioridade..."
                            } else if n.admin() { "Admin (P10)" } else { "Baixa (P2)" }}</p>
                        </div>
                        <p class="text-xs text-muted-foreground">{format!("{} idioma(s) disponível(is).", IDIOMAS.len())}</p>
                        {move || { let e = n.erro_papel.get(); (!e.is_empty()).then(|| view! {
                            <p class="text-xs text-amber-600 dark:text-amber-400">{format!("{e} Aplicando prioridade baixa por segurança.")}</p>
                        })}}
                    </div>
                }
            })}
        </div>
    }
}

fn botoes(n: N) -> impl IntoView {
    let erros_lote = move || {
        n.modo.get() == Modo::Lote
            && n.itens
                .with(|l| l.iter().any(|i| n.andamento(i.id).fase == Fase::Erro))
    };
    let conteudo = move || {
        let lote = n.modo.get() == Modo::Lote;
        let girando =
            |t: &'static str| view! { {ic(i::LOADER, "h-4 w-4 animate-spin")} {t} }.into_any();
        if n.criando.get() {
            girando(if lote {
                "Processando PDFs..."
            } else {
                "Criando seção..."
            })
        } else if n.preparando.get() {
            girando("Preparando anexos...")
        } else if n.carregando_papel.get() {
            girando("Validando prioridade...")
        } else {
            let t = if !lote {
                "Criar Seção"
            } else if erros_lote() {
                "Tentar novamente"
            } else {
                "Criar Seções em Massa"
            };
            view! { {ic(i::SAVE, "h-4 w-4")} {t} }.into_any()
        }
    };
    view! {
        <div class="flex flex-wrap gap-3 justify-center sm:justify-start">
            <button data-slot="button" data-tour="submit-btn" type="submit" class=N_CRIAR
                disabled=move || n.criando.get() || n.carregando_papel.get() || n.preparando.get()>
                {conteudo}
            </button>
            <a data-slot="button" class=N_CANCELAR href="/inicio/secoes" type="button"
                on:click=move |ev| { ev.prevent_default(); crate::navegar("/inicio/secoes"); }>
                "Cancelar"
            </a>
        </div>
    }
}

fn criando(n: N) -> impl IntoView {
    move || {
        (n.criando.get() && n.modo.get() != Modo::Lote).then(|| view! {
            <div data-slot="dialog-overlay" data-state="open" class=DIALOGO_FUNDO.replace("z-90", "z-80")></div>
            <div data-slot="dialog-content" role="dialog" aria-modal="true" data-state="open" class=N_DLG_CRIANDO>
                <div class="flex flex-col items-center gap-6 py-6">
                    <div class="relative flex items-center justify-center w-28 h-28">
                        <div class="absolute inset-0 rounded-full border-4 border-primary/15"></div>
                        <div class="absolute inset-0 rounded-full border-4 border-transparent border-t-primary" style="animation: 0.9s linear 0s infinite normal none running spin;"></div>
                        <div class="absolute inset-2.5 rounded-full border-4 border-transparent border-t-primary/50" style="animation: 1.4s linear 0s infinite reverse none running spin;"></div>
                        <div class="absolute inset-5 rounded-full border-4 border-transparent border-t-primary/25" style="animation: 2s linear 0s infinite normal none running spin;"></div>
                        <div class="h-8 w-8 rounded-full bg-primary/10 animate-pulse flex items-center justify-center">
                            {ic(i::SAVE, "h-4 w-4 text-primary")}
                        </div>
                    </div>
                    <div class="text-center space-y-1.5">
                        <h2 data-slot="dialog-title" class="leading-none text-lg font-semibold text-foreground">"Criando sua seção..."</h2>
                        <p data-slot="dialog-description" class="text-sm text-muted-foreground">"Aguarde enquanto processamos seu pedido."</p>
                    </div>
                    <div class="flex gap-2">
                        {[0, 150, 300].map(|d| view! {
                            <span class="h-2 w-2 rounded-full bg-primary animate-bounce" style=format!("animation-delay: {d}ms;")></span>
                        }).collect_view()}
                    </div>
                </div>
            </div>
        })
    }
}

fn efeitos(n: N) {
    spawn_local(carregar_papel(n));
    spawn_local(carregar_categorias(n));

    let fora = window_event_listener(leptos::ev::pointerdown, move |ev| {
        let dentro = |sel: &str| {
            ev.target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                .and_then(|el| el.closest(sel).ok().flatten())
                .is_some()
        };
        if n.cat_aberta.get_untracked() && !dentro("[data-cat-raiz]") {
            fechar_categoria(n);
        }
        if n.lista.get_untracked().is_some() && !dentro("[data-sel-raiz]") {
            fechar_lista(n, false);
        }
    });
    let esc = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() != "Escape" {
            return;
        }
        if n.cat_aberta.get_untracked() {
            fechar_categoria(n);
        } else if n.lista.get_untracked().is_some() {
            fechar_lista(n, true);
        } else if n.cat_dialogo.get_untracked() && !n.cat_excluindo.get_untracked() {
            n.cat_dialogo.set(false);
            n.cat_excluir.set(String::new());
        }
    });
    let mover = Closure::<dyn FnMut()>::new(move || reposicionar(n));
    let janela = window();
    let _ = janela.add_event_listener_with_callback_and_bool(
        "scroll",
        mover.as_ref().unchecked_ref(),
        true,
    );
    let _ = janela.add_event_listener_with_callback("resize", mover.as_ref().unchecked_ref());
    MOVER.with(|m| *m.borrow_mut() = Some(mover));
    let itens = n.itens;
    on_cleanup(move || {
        fora.remove();
        esc.remove();
        if let Some(mover) = MOVER.with(|m| m.borrow_mut().take()) {
            let janela = window();
            let _ = janela.remove_event_listener_with_callback_and_bool(
                "scroll",
                mover.as_ref().unchecked_ref(),
                true,
            );
            let _ = janela
                .remove_event_listener_with_callback("resize", mover.as_ref().unchecked_ref());
        }
        itens.try_with_untracked(|l| l.iter().for_each(|i| revogar(&i.capa)));
    });
}

pub fn nova() -> impl IntoView {
    let n = N {
        modo: RwSignal::new(Modo::Pdf),
        nome: RwSignal::new(String::new()),
        sugestao: RwSignal::new(String::new()),
        origem: RwSignal::new("en".into()),
        destino: RwSignal::new("pt-BR".into()),
        itens: RwSignal::new_local(Vec::new()),
        lote: RwSignal::new(HashMap::new()),
        arrastando: RwSignal::new(false),
        preparo: RwSignal::new(None),
        preparando: RwSignal::new(false),
        criando: RwSignal::new(false),
        papel: RwSignal::new(None),
        limite_paginas: RwSignal::new(None),
        uso: RwSignal::new((None, None)),
        carregando_papel: RwSignal::new(true),
        erro_papel: RwSignal::new(String::new()),
        config: RwSignal::new(false),
        categoria: RwSignal::new(String::new()),
        opcoes: RwSignal::new(Vec::new()),
        cat_busca: RwSignal::new(String::new()),
        cat_aberta: RwSignal::new(false),
        cat_destaque: RwSignal::new(0),
        cat_carregando: RwSignal::new(false),
        cat_salvando: RwSignal::new(false),
        cat_pular: StoredValue::new(false),
        cat_dialogo: RwSignal::new(false),
        cat_excluir: RwSignal::new(String::new()),
        cat_excluindo: RwSignal::new(false),
        lista: RwSignal::new(None),
        proximo_id: StoredValue::new(0),
        entrada_pdf: NodeRef::new(),
        entrada_img: NodeRef::new(),
    };
    efeitos(n);
    let abrir_tour = |_| {
        let init = web_sys::CustomEventInit::new();
        let detalhe = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&detalhe, &"force".into(), &JsValue::TRUE);
        init.set_detail(&detalhe);
        if let Ok(ev) = web_sys::CustomEvent::new_with_event_init_dict("open-page-tour", &init) {
            let _ = window().dispatch_event(&ev);
        }
    };
    let cancelar_exclusao = move || {
        if !n.cat_excluindo.get_untracked() {
            n.cat_dialogo.set(false);
            n.cat_excluir.set(String::new());
        }
    };
    view! {
        <form class="space-y-4" on:submit=move |ev| { ev.prevent_default(); spawn_local(criar(n)); }>
            <div data-slot="card" class=CARD_CAB>
                <div class="flex flex-wrap items-center gap-2">
                    <div>
                        <div class="flex items-center gap-2">
                            <h1 class="text-xl sm:text-2xl font-semibold text-foreground">"Nova Tradução"</h1>
                            <button type="button" data-slot="button" class=N_COMO on:click=abrir_tour>
                                {ic(i::HELP, "h-4 w-4 sm:hidden")}
                                {ic(i::PLAY_CIRCLE, "h-4 w-4 hidden sm:block")}
                                <span class="hidden sm:inline">"Como usar"</span>
                            </button>
                        </div>
                        <p class="text-sm text-muted-foreground">"Crie traduções por capítulo com imagens ou PDF único."</p>
                    </div>
                </div>
            </div>
            <div class="grid grid-cols-1 xl:grid-cols-[1.2fr_1fr] gap-4 items-start">
                {arquivos(n)}
                {configuracao(n)}
            </div>
            {botoes(n)}
            {criando(n)}
            {dialogo(
                n.cat_dialogo,
                n.cat_excluindo,
                "Excluir categoria",
                move || format!("A categoria \"{}\" será excluída. Todas as seções vinculadas a essa categoria ficarão sem categoria. Esta ação não pode ser desfeita.", n.cat_excluir.get()),
                ("Deletar", "Deletando..."),
                cancelar_exclusao,
                move || spawn_local(excluir_categoria(n)),
            )}
            {passeio(PASSOS)}
        </form>
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn nomes_sugeridos() {
        assert_eq!(sugestao_pdf("Cap_01--final.PDF"), "Cap 01 final");
        assert_eq!(sugestao_pdf("  a  b .pdf"), "a b");
        assert_eq!(sugestao_imagem("pagina_001.webp"), "pagina 001");
        assert_eq!(sugestao_imagem("a.b.png"), "a.b");
        assert_eq!(sugestao_imagem("sem-ponto"), "sem ponto");
        assert_eq!(sugestao_imagem("fim."), "fim.");
    }

    #[test]
    fn tipos_de_arquivo() {
        assert!(eh_pdf("application/pdf", "x"));
        assert!(eh_pdf("", "X.PDF"));
        assert!(!eh_pdf("image/png", "x.png"));
        assert!(eh_imagem("image/avif", "x"));
        assert!(eh_imagem("", "foto.JPEG"));
        assert!(eh_imagem("", "scan.tif"));
        assert!(!eh_imagem("", "doc.pdf"));
    }

    #[test]
    fn cota_e_lote() {
        assert_eq!(cota_restante(None, Some(1.0)), None);
        assert_eq!(cota_restante(Some(0.0), Some(1.0)), None);
        assert_eq!(cota_restante(Some(5.0), Some(7.0)), Some(0));
        assert_eq!(cota_restante(Some(10.0), Some(2.5)), Some(7));
        assert_eq!(lote_agora(false, None), 3);
        assert_eq!(lote_agora(true, None), 10);
        assert_eq!(lote_agora(true, Some(4)), 4);
        assert_eq!(lote_agora(false, Some(0)), 0);
    }

    #[test]
    fn progresso() {
        assert_eq!(progresso_geral(1, 0, 1, 1), 0.0);
        assert_eq!(progresso_geral(1, 1, 0, 0), 0.0);
        assert_eq!(progresso_geral(1, 1, 5, 10), 50.0);
        assert_eq!(progresso_geral(2, 2, 10, 10), 100.0);
        assert_eq!(progresso_geral(2, 4, 20, 10), 50.0);
    }

    #[test]
    fn numeros_e_id() {
        assert_eq!(numero(Some(&json!("4"))), Some(4.0));
        assert_eq!(numero(Some(&json!(2.5))), Some(2.5));
        assert_eq!(numero(Some(&json!(null))), None);
        assert_eq!(numero(Some(&json!("x"))), None);
        assert_eq!(id_criado(&json!({ "id": 12 })), Some(12));
        assert_eq!(id_criado(&json!({ "section": { "id": 12 } })), None);
    }

    #[test]
    fn fases() {
        assert_eq!(Fase::Extraindo.rotulo().0, "Extraindo");
        assert_eq!(Fase::Fila.rotulo(), ("Na fila", "text-muted-foreground"));
        assert!(Fase::Categorizando.rodando());
        assert!(!Fase::Feita.rodando());
    }

    #[test]
    fn categorias_da_resposta() {
        assert_eq!(
            nomes_categorias(&json!({ "categories": ["b", "A", "a"] })),
            vec!["A", "b"]
        );
        assert_eq!(
            nomes_categorias(
                &json!({ "categories": [], "category_items": [{ "name": " x  y " }] })
            ),
            vec!["x y"]
        );
    }
}
