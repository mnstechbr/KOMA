//! Os dados que o leitor de seções recebe das rotas e as contas que não dependem do navegador
//! (estados da fila, rótulos, a caixa e a letra de cada balão). Tudo aqui roda e é testado fora do
//! wasm.

use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::collections::BTreeSet;

/// Texto que pode vir nulo: nulo vira vazio.
fn texto<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

/// Número que pode vir nulo, texto ou ausente: o que não for número vira 0.
fn numero<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    })
}

fn numero_opcional<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_f64().filter(|v| v.is_finite()),
        Value::String(s) => s.trim().parse().ok().filter(|v: &f64| v.is_finite()),
        _ => None,
    })
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Secao {
    pub id: u64,
    #[serde(deserialize_with = "texto")]
    pub name: String,
    #[serde(deserialize_with = "numero")]
    pub priority: f64,
    #[serde(deserialize_with = "texto")]
    pub status: String,
    #[serde(deserialize_with = "texto")]
    pub internal_status: String,
    #[serde(deserialize_with = "texto")]
    pub source_lang: String,
    #[serde(deserialize_with = "texto")]
    pub target_lang: String,
    #[serde(deserialize_with = "texto")]
    pub provider_lang: String,
    #[serde(deserialize_with = "numero")]
    pub queued_images_count: f64,
    #[serde(deserialize_with = "numero")]
    pub processing_images_count: f64,
    #[serde(deserialize_with = "texto")]
    pub created_at: String,
    #[serde(deserialize_with = "texto")]
    pub updated_at: String,
    pub queue: Option<Fila>,
    pub jobs: Vec<Value>,
    pub images: Vec<Imagem>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Fila {
    #[serde(deserialize_with = "numero_opcional")]
    pub active_job_id: Option<f64>,
    #[serde(deserialize_with = "texto")]
    pub active_job_status: String,
    #[serde(deserialize_with = "numero_opcional")]
    pub queue_position: Option<f64>,
    #[serde(deserialize_with = "numero")]
    pub jobs_ahead: f64,
    #[serde(deserialize_with = "numero")]
    pub estimated_wait_minutes: f64,
    #[serde(deserialize_with = "texto")]
    pub estimated_start_at: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Imagem {
    pub id: u64,
    #[serde(deserialize_with = "numero")]
    pub order_index: f64,
    #[serde(deserialize_with = "texto")]
    pub original_name: String,
    #[serde(deserialize_with = "texto")]
    pub status: String,
    #[serde(deserialize_with = "texto")]
    pub translation_status: String,
    pub selected_for_processing: bool,
    #[serde(deserialize_with = "numero_opcional")]
    pub translated_width: Option<f64>,
    #[serde(deserialize_with = "numero_opcional")]
    pub translated_height: Option<f64>,
    #[serde(deserialize_with = "texto")]
    pub translated_url: String,
    pub translation_error: Value,
    #[serde(deserialize_with = "texto")]
    pub source_lang: String,
    #[serde(deserialize_with = "texto")]
    pub target_lang: String,
    pub ocr: Option<Ocr>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Ocr {
    pub items: Vec<Value>,
}

impl Imagem {
    pub fn pagina(&self) -> u64 {
        self.order_index.max(0.0) as u64 + 1
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Estatisticas {
    pub total_pages: f64,
    pub completed_pages: f64,
    pub ocr_completed_pages: f64,
    pub pages_with_elapsed_ms: f64,
    pub total_elapsed_minutes: f64,
    pub avg_elapsed_seconds_per_page: f64,
    pub total_detections: f64,
    pub cost_model: String,
    pub estimated_input_tokens: f64,
    pub estimated_output_tokens: f64,
    pub estimated_total_cost_usd: Option<f64>,
    pub generated_at: String,
}

fn campo_numero(v: &Value, chave: &str) -> Option<f64> {
    match v.get(chave)? {
        Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        Value::String(s) => s.trim().parse().ok().filter(|x: &f64| x.is_finite()),
        _ => None,
    }
}

fn campo_texto(v: &Value, chave: &str) -> String {
    v.get(chave)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

impl Estatisticas {
    pub fn de(v: &Value) -> Self {
        let n = |c| campo_numero(v, c).unwrap_or(0.0).max(0.0);
        Self {
            total_pages: n("total_pages"),
            completed_pages: n("completed_pages"),
            ocr_completed_pages: n("ocr_completed_pages"),
            pages_with_elapsed_ms: n("pages_with_elapsed_ms"),
            total_elapsed_minutes: n("total_elapsed_minutes"),
            avg_elapsed_seconds_per_page: n("avg_elapsed_seconds_per_page"),
            total_detections: n("total_detections"),
            cost_model: campo_texto(v, "cost_model"),
            estimated_input_tokens: n("estimated_input_tokens"),
            estimated_output_tokens: n("estimated_output_tokens"),
            estimated_total_cost_usd: campo_numero(v, "estimated_total_cost_usd"),
            generated_at: campo_texto(v, "generated_at"),
        }
    }
}

/// Minúsculas, sem acento, espaço e hífen viram `_`.
pub fn normalizar(valor: &str) -> String {
    let mut s = String::new();
    let mut separador = false;
    for c in valor.trim().to_lowercase().chars() {
        let c = sem_acento(c);
        if c.is_some_and(|c| c.is_whitespace() || c == '-') {
            separador = true;
            continue;
        }
        if separador {
            s.push('_');
            separador = false;
        }
        if let Some(c) = c {
            s.push(c);
        }
    }
    if separador {
        s.push('_');
    }
    s
}

/// Tira o acento das letras do português e do espanhol; marcas soltas somem.
fn sem_acento(c: char) -> Option<char> {
    Some(match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        '\u{300}'..='\u{36f}' => return None,
        c => c,
    })
}

pub fn formatar_status(valor: &str) -> String {
    let n = normalizar(valor);
    if n.is_empty() {
        "desconhecido".into()
    } else {
        n.replace('_', " ")
    }
}

/// O rótulo da prioridade e se ela é a de administrador (que ganha a cor de destaque).
pub fn prioridade(valor: f64) -> (String, bool) {
    let p = if valor.is_finite() {
        valor.max(0.0).floor() as u64
    } else {
        0
    };
    let rotulo = match p {
        10 => "P10 - Admin".to_string(),
        7 => "P7 - Maxima (Impulso)".into(),
        8 => "P8 - Ultra (Elite)".into(),
        5 => "P5 - Alta (Essencial)".into(),
        2 => "P2 - Baixa".into(),
        n => format!("P{n} - Personalizada"),
    };
    (rotulo, p == 10)
}

pub fn rotulo_tradutor(provider: &str) -> String {
    let p = provider.trim();
    if p.is_empty() {
        return "Google Translate".into();
    }
    if p == "kpassword" {
        return "KPassword · adaptação PT-BR".into();
    }
    match p.strip_prefix("openrouter:") {
        Some(modelo) => format!("OpenRouter ({modelo})"),
        None => p.into(),
    }
}

const TRADUZIDA: &[&str] = &[
    "translated",
    "done",
    "completed",
    "success",
    "sucesso",
    "concluido",
    "concluida",
];
const PROCESSANDO: &[&str] = &[
    "processing",
    "processando",
    "in_progress",
    "running",
    "traduzindo",
    "translating",
];
const NA_FILA: &[&str] = &[
    "queued",
    "queue",
    "em_fila",
    "na_fila",
    "processing",
    "processando",
    "in_progress",
    "running",
    "em_andamento",
    "translating",
    "traduzindo",
];
const SECAO_PRONTA: &[&str] = &[
    "completed",
    "done",
    "finished",
    "success",
    "sucesso",
    "concluido",
    "concluida",
    "all_done",
];
const FALHOU: &[&str] = &["failed", "error", "erro", "timeout", "timed_out"];

fn em(lista: &[&str], valor: &str) -> bool {
    lista.contains(&normalizar(valor).as_str())
}

pub fn traduzida(img: &Imagem) -> bool {
    !img.translated_url.trim().is_empty() || em(TRADUZIDA, &img.translation_status)
}

pub fn processando(img: &Imagem) -> bool {
    !traduzida(img) && (em(PROCESSANDO, &img.status) || em(PROCESSANDO, &img.translation_status))
}

/// Tradução que falhou: é o que libera o "Reprocessar".
pub fn falhou(img: &Imagem) -> bool {
    let erro = match &img.translation_error {
        Value::Null | Value::Bool(false) => false,
        Value::String(s) => !s.is_empty(),
        _ => true,
    };
    erro || em(FALHOU, &img.translation_status)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EstadoFila {
    pub pode_enviar: bool,
    pub na_fila: bool,
    pub pronta: bool,
}

pub fn estado_fila(s: &Secao) -> EstadoFila {
    let na_fila = s.queued_images_count > 0.0
        || s.processing_images_count > 0.0
        || em(NA_FILA, &s.status)
        || em(NA_FILA, &s.internal_status);
    let pronta = em(SECAO_PRONTA, &s.status)
        || em(SECAO_PRONTA, &s.internal_status)
        || (!s.images.is_empty() && s.images.iter().all(traduzida));
    EstadoFila {
        pode_enviar: !na_fila && !pronta,
        na_fila,
        pronta,
    }
}

/// Quantas páginas escolhidas estão na fila e quantas estão sendo traduzidas agora.
pub fn contagem_fila(s: &Secao) -> (usize, usize) {
    let escolhidas = || s.images.iter().filter(|i| i.selected_for_processing);
    let fila = escolhidas()
        .filter(|i| matches!(i.translation_status.as_str(), "queued" | "pending"))
        .count();
    (fila, escolhidas().filter(|i| processando(i)).count())
}

/// A fila da seção; sem a fila ao vivo, a do job mais recente (o de maior id).
pub fn fila_efetiva(s: &Secao) -> Fila {
    if let Some(q) = &s.queue {
        return q.clone();
    }
    let mut job: Option<&Value> = None;
    for j in &s.jobs {
        let (atual, novo) = (
            job.and_then(|m| campo_numero(m, "id")),
            campo_numero(j, "id"),
        );
        if job.is_none() || (novo.is_some() && (atual.is_none() || novo > atual)) {
            job = Some(j);
        }
    }
    let Some(job) = job else {
        return Fila::default();
    };
    let q = job.get("queue").cloned().unwrap_or(Value::Null);
    let inicio = campo_texto(&q, "estimated_start_at");
    Fila {
        active_job_id: campo_numero(job, "id"),
        active_job_status: campo_texto(job, "status"),
        queue_position: campo_numero(&q, "queue_position"),
        jobs_ahead: campo_numero(&q, "jobs_ahead").unwrap_or(0.0),
        estimated_wait_minutes: campo_numero(&q, "estimated_wait_minutes").unwrap_or(0.0),
        estimated_start_at: if inicio.is_empty() {
            campo_texto(job, "estimated_start_at")
        } else {
            inicio
        },
    }
}

/// A mensagem do servidor (`message`, senão `error`), senão a padrão.
pub fn mensagem(v: &Value, padrao: &str) -> String {
    ["message", "error"]
        .iter()
        .find_map(|c| v.get(*c).and_then(Value::as_str).filter(|s| !s.is_empty()))
        .unwrap_or(padrao)
        .to_string()
}

/// Categoria: espaços juntos e no máximo 64 letras.
pub fn normalizar_categoria(valor: &str) -> String {
    valor
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(64)
        .collect()
}

pub fn chave_categoria(valor: &str) -> String {
    normalizar_categoria(valor).to_lowercase()
}

/// Lista sem repetidas (sem diferenciar maiúsculas), em ordem alfabética.
pub fn opcoes_categoria(v: &Value) -> Vec<String> {
    let mut vistas = BTreeSet::new();
    let mut lista: Vec<String> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(normalizar_categoria)
        .filter(|c| !c.is_empty() && vistas.insert(chave_categoria(c)))
        .take(200)
        .collect();
    lista.sort_by_key(|c| chave_categoria(c));
    lista
}

/// Número com vírgula decimal e ponto de milhar, como o navegador em pt-BR.
pub fn numero_br(valor: f64, casas: usize) -> String {
    let texto = format!("{:.*}", casas, valor.abs());
    let (inteiro, fracao) = texto.split_once('.').unwrap_or((&texto, ""));
    let mut com_pontos = String::new();
    for (i, c) in inteiro.chars().enumerate() {
        if i > 0 && (inteiro.len() - i) % 3 == 0 {
            com_pontos.push('.');
        }
        com_pontos.push(c);
    }
    let sinal = if valor < 0.0 && texto.chars().any(|c| matches!(c, '1'..='9')) {
        "-"
    } else {
        ""
    };
    if fracao.is_empty() {
        format!("{sinal}{com_pontos}")
    } else {
        format!("{sinal}{com_pontos},{fracao}")
    }
}

/// Dólar com seis casas, como `toLocaleString('en-US', currency)`.
pub fn dolar(valor: f64) -> String {
    let t = format!("{:.6}", valor.abs());
    let (inteiro, fracao) = t.split_once('.').unwrap_or((&t, ""));
    let mut s = String::new();
    for (i, c) in inteiro.chars().enumerate() {
        if i > 0 && (inteiro.len() - i) % 3 == 0 {
            s.push(',');
        }
        s.push(c);
    }
    format!("{}${s}.{fracao}", if valor < 0.0 { "-" } else { "" })
}

// ---- Leitura e balões ----

pub const ZOOM_MIN: i32 = 25;
pub const ZOOM_MAX: i32 = 300;
pub const PROGRESSO_LIDA: f64 = 0.7;
pub const PREFIXO_PAGINAS_LIDAS: &str = "manga-read-";
pub const PREFIXO_SECAO_LIDA: &str = "manga-section-read-";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modo {
    Paginado,
    Rolagem,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Texto {
    Traduzido,
    Original,
}

pub const FONTES: &[(&str, &str, &str)] = &[
    (
        "sans",
        "Wild Words",
        "var(--font-bangers), \"CC Wild Words\", \"Anime Ace 2.0 BB\", \"Komika Axis\", cursive",
    ),
    (
        "serif",
        "Retro Hero",
        "var(--font-carter-one), var(--font-righteous), \"Trebuchet MS\", sans-serif",
    ),
    (
        "mono",
        "Tech Scan",
        "var(--font-rubik-mono-one), var(--font-audiowide), \"Arial Black\", sans-serif",
    ),
    (
        "comic",
        "Ink Brush",
        "var(--font-permanent-marker), var(--font-kalam), \"Comic Sans MS\", cursive",
    ),
    (
        "manga",
        "Shonen Blast",
        "var(--font-luckiest-guy), var(--font-bangers), var(--font-changa-one), \"Arial Black\", sans-serif",
    ),
    (
        "anime",
        "Anime Title",
        "var(--font-bebas-neue), var(--font-anton), var(--font-teko), Impact, sans-serif",
    ),
    (
        "manhwa",
        "Manhwa Clean Pro",
        "var(--font-noto-sans-kr), \"Nanum Gothic\", \"Apple SD Gothic Neo\", \"Malgun Gothic\", Arial, sans-serif",
    ),
    (
        "condensed",
        "Action Condensed",
        "var(--font-teko), var(--font-bebas-neue), \"Arial Narrow\", Impact, sans-serif",
    ),
];

pub fn css_fonte(chave: &str) -> &'static str {
    FONTES
        .iter()
        .find(|f| f.0 == chave)
        .map_or(FONTES[7].2, |f| f.2)
}

pub const ESCALA_FONTE: (f64, f64, f64, f64) = (0.1, 1.5, 0.05, 0.3); // mín, máx, passo, padrão
pub const MARGEM_CAIXA: (f64, f64, f64) = (-20.0, 30.0, 6.0);
pub const DENSIDADE: (f64, f64, f64, f64) = (0.35, 2.2, 0.1, 2.0);
pub const OPACIDADE: (f64, f64, f64, f64) = (0.08, 1.0, 0.05, 1.0);

pub fn limitar(v: f64, min: f64, max: f64) -> f64 {
    if v.is_finite() {
        v.clamp(min, max)
    } else {
        min
    }
}

/// O jeito de mostrar os balões: o que o leitor guarda por seção e o padrão de cada categoria.
#[derive(Clone, Debug, PartialEq)]
pub struct Ajustes {
    pub fonte: String,
    pub escala: f64,
    pub margem: f64,
    pub densidade: f64,
    pub opacidade: f64,
    pub oval: bool,
}

impl Default for Ajustes {
    fn default() -> Self {
        Self {
            fonte: "condensed".into(),
            escala: ESCALA_FONTE.3,
            margem: MARGEM_CAIXA.2,
            densidade: DENSIDADE.3,
            opacidade: OPACIDADE.3,
            oval: false,
        }
    }
}

impl Ajustes {
    /// Lê `state` (ou `category_preferences`); o que faltar ou vier fora da faixa volta ao padrão.
    pub fn de(v: &Value) -> Option<Self> {
        if !v.is_object() {
            return None;
        }
        let p = Self::default();
        let fonte = campo_texto(v, "font_family").to_lowercase();
        Some(Self {
            fonte: if FONTES.iter().any(|f| f.0 == fonte) {
                fonte
            } else {
                p.fonte
            },
            escala: limitar(
                campo_numero(v, "font_scale").unwrap_or(p.escala),
                ESCALA_FONTE.0,
                ESCALA_FONTE.1,
            ),
            margem: limitar(
                campo_numero(v, "box_inset_percent").unwrap_or(p.margem),
                MARGEM_CAIXA.0,
                MARGEM_CAIXA.1,
            ),
            densidade: limitar(
                campo_numero(v, "density").unwrap_or(p.densidade),
                DENSIDADE.0,
                DENSIDADE.1,
            ),
            opacidade: limitar(
                campo_numero(v, "overlay_opacity").unwrap_or(p.opacidade),
                OPACIDADE.0,
                OPACIDADE.1,
            ),
            oval: campo_texto(v, "global_shape").eq_ignore_ascii_case("oval"),
        })
    }
}

/// O modo de leitura padrão da categoria (só existe quando a categoria tem preferências).
pub fn modo_padrao(preferencias: &Value) -> Option<Modo> {
    preferencias.is_object().then(|| {
        if campo_texto(preferencias, "default_reading_mode").eq_ignore_ascii_case("scroll") {
            Modo::Rolagem
        } else {
            Modo::Paginado
        }
    })
}

/// O que o leitor guarda por seção: os ajustes e as mudanças por balão, que ele preserva como
/// vieram (o editor de balões ainda não foi reescrito).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EstadoBaloes {
    pub ajustes: Ajustes,
    pub mudancas: Value,
    pub manuais: Value,
    pub ocultos: Value,
}

impl EstadoBaloes {
    pub fn de(v: &Value) -> Option<Self> {
        let objeto = |c: &str| {
            v.get(c)
                .filter(|x| x.is_object())
                .cloned()
                .unwrap_or_else(|| Value::Object(Default::default()))
        };
        Some(Self {
            ajustes: Ajustes::de(v)?,
            mudancas: objeto("overrides_by_image_id"),
            manuais: objeto("manual_items_by_image_id"),
            ocultos: objeto("hidden_item_ids_by_image_id"),
        })
    }

    pub fn corpo(&self) -> Value {
        let a = &self.ajustes;
        serde_json::json!({
            "font_family": a.fonte,
            "font_scale": limitar(a.escala, ESCALA_FONTE.0, ESCALA_FONTE.1),
            "box_inset_percent": limitar(a.margem, MARGEM_CAIXA.0, MARGEM_CAIXA.1),
            "density": limitar(a.densidade, DENSIDADE.0, DENSIDADE.1),
            "overlay_opacity": limitar(a.opacidade, OPACIDADE.0, OPACIDADE.1),
            "global_shape": if a.oval { "oval" } else { "rect" },
            "overrides_by_image_id": self.mudancas,
            "manual_items_by_image_id": self.manuais,
            "hidden_item_ids_by_image_id": self.ocultos,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Balao {
    pub id: i64,
    pub caixa: [f64; 4],
    pub original: String,
    pub traduzido: String,
}

fn balao(v: &Value, chave_original: &str) -> Option<Balao> {
    let caixa = v.get("box")?.as_array()?;
    if caixa.len() != 4 {
        return None;
    }
    let n: Vec<f64> = caixa.iter().filter_map(Value::as_f64).collect();
    if n.len() != 4 {
        return None;
    }
    let (x1, x2) = (n[0].min(n[2]), n[0].max(n[2]));
    let (y1, y2) = (n[1].min(n[3]), n[1].max(n[3]));
    let original = campo_texto(v, chave_original);
    if x2 <= x1 || y2 <= y1 || original.is_empty() {
        return None;
    }
    Some(Balao {
        id: v.get("id")?.as_i64()?,
        caixa: [x1, y1, x2, y2],
        original,
        traduzido: campo_texto(v, "translated_text"),
    })
}

/// Os balões da página: os que o OCR achou, trocados ou somados aos feitos à mão, menos os
/// escondidos.
pub fn baloes(img: &Imagem, estado: &EstadoBaloes) -> Vec<Balao> {
    let chave = img.id.to_string();
    let mut lista: Vec<Balao> = img
        .ocr
        .iter()
        .flat_map(|o| &o.items)
        .filter_map(|v| balao(v, "ocr_text"))
        .collect();
    for v in estado
        .manuais
        .get(&chave)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(b) = balao(v, "ocr_text") {
            match lista.iter_mut().find(|x| x.id == b.id) {
                Some(x) => *x = b,
                None => lista.push(b),
            }
        }
    }
    let ocultos: BTreeSet<i64> = estado
        .ocultos
        .get(&chave)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect();
    lista.retain(|b| !ocultos.contains(&b.id));
    lista
}

/// O ajuste de um balão (arrastado, aumentado, outra forma), lido do estado guardado.
#[derive(Clone, Debug, PartialEq)]
pub struct AjusteBalao {
    pub dx: f64,
    pub dy: f64,
    pub oval: Option<bool>,
    pub fonte: f64,
    pub tamanho: f64,
    pub largura: f64,
    pub altura: f64,
    pub densidade: f64,
}

impl AjusteBalao {
    pub fn de(estado: &EstadoBaloes, imagem: u64, balao: i64) -> Self {
        let v = estado
            .mudancas
            .get(imagem.to_string())
            .and_then(|m| m.get(balao.to_string()))
            .cloned()
            .unwrap_or(Value::Null);
        let n = |c, padrao, min, max| limitar(campo_numero(&v, c).unwrap_or(padrao), min, max);
        Self {
            dx: campo_numero(&v, "dx").unwrap_or(0.0),
            dy: campo_numero(&v, "dy").unwrap_or(0.0),
            oval: match campo_texto(&v, "shape").as_str() {
                "oval" => Some(true),
                "rect" => Some(false),
                _ => None,
            },
            fonte: n("fontScale", 1.0, 0.45, 5.0),
            tamanho: n("sizeScale", 1.0, 0.55, 1.85),
            largura: n("widthScale", 1.0, 0.25, 4.0),
            altura: n("heightScale", 1.0, 0.25, 4.0),
            densidade: n("density", 1.0, 0.45, 2.5),
        }
    }
}

/// Onde e como desenhar um balão, em porcentagem da página. `letra` é a altura da letra como
/// fração da largura da página (vira `cqw` na tela, então acompanha o tamanho dela).
#[derive(Clone, Debug, PartialEq)]
pub struct Desenho {
    pub esquerda: f64,
    pub topo: f64,
    pub largura: f64,
    pub altura: f64,
    pub letra: f64,
    pub alfa: f64,
    pub oval: bool,
    pub texto: String,
    /// Fundo e letra em CSS: a cor tirada da página, senão branco com letra escura.
    pub fundo: String,
    pub cor_letra: &'static str,
    /// A caixa depois da margem e antes do arrasto, e a caixa final, em pixels da referência.
    pub base: [f64; 4],
    pub caixa: [f64; 4],
}

/// Empurra o intervalo [a, b] para dentro de [0, max] sem mudar o tamanho, e corta o que sobrar.
fn encaixar(a: f64, b: f64, max: f64) -> (f64, f64) {
    let (mut a, mut b) = (a, b);
    if a < 0.0 {
        b -= a;
        a = 0.0;
    }
    if b > max {
        a -= b - max;
        b = max;
    }
    (a.clamp(0.0, max), b.clamp(0.0, max))
}

/// `referencia` é o tamanho da imagem em que as caixas foram medidas; `zoom` é a escala que o
/// leitor aplica (1 = 100%).
#[allow(clippy::too_many_arguments)]
pub fn desenhar(
    b: &Balao,
    referencia: (f64, f64),
    ajustes: &Ajustes,
    ajuste: &AjusteBalao,
    modo: Texto,
    zoom: f64,
    cor: Option<&Cor>,
    traduzindo: bool,
) -> Option<Desenho> {
    let (rw, rh) = referencia;
    if rw <= 0.0 || rh <= 0.0 {
        return None;
    }
    let [x1, y1, x2, y2] = b.caixa;
    let (w, h) = (x2 - x1, y2 - y1);
    let margem = limitar(ajustes.margem, MARGEM_CAIXA.0, MARGEM_CAIXA.1) / 100.0;
    let (mut ax1, mut ay1) = (
        (x1 + w * margem).clamp(0.0, rw),
        (y1 + h * margem).clamp(0.0, rh),
    );
    let (mut ax2, mut ay2) = (
        (x2 - w * margem).clamp(0.0, rw),
        (y2 - h * margem).clamp(0.0, rh),
    );
    if ax2 - ax1 < 2.0 || ay2 - ay1 < 2.0 {
        (ax1, ay1, ax2, ay2) = (x1, y1, x2, y2);
    }
    if ax2 <= ax1 || ay2 <= ay1 {
        return None;
    }
    let (mx1, mx2) = encaixar(ax1 + ajuste.dx, ax2 + ajuste.dx, rw);
    let (my1, my2) = encaixar(ay1 + ajuste.dy, ay2 + ajuste.dy, rh);
    if mx2 <= mx1 || my2 <= my1 {
        return None;
    }
    let (cx, cy) = ((mx1 + mx2) / 2.0, (my1 + my2) / 2.0);
    let nw = (mx2 - mx1) * ajuste.tamanho * ajuste.largura;
    let nh = (my2 - my1) * ajuste.tamanho * ajuste.altura;
    let (mx1, mx2) = encaixar(cx - nw / 2.0, cx + nw / 2.0, rw);
    let (my1, my2) = encaixar(cy - nh / 2.0, cy + nh / 2.0, rh);
    let (mw, mh) = (mx2 - mx1, my2 - my1);
    if mw <= 0.0 || mh <= 0.0 {
        return None;
    }

    let texto = match modo {
        Texto::Original if !b.original.is_empty() => b.original.clone(),
        Texto::Original => b.traduzido.clone(),
        Texto::Traduzido if !b.traduzido.trim().is_empty() => b.traduzido.clone(),
        Texto::Traduzido if traduzindo && !b.original.trim().is_empty() => "Traduzindo...".into(),
        Texto::Traduzido => b.original.clone(),
    };
    // As contas da letra em pixels da página, já na escala do zoom; no fim vira fração da largura.
    let z = limitar(zoom, 0.1, 6.0);
    let (largura_px, altura_px) = ((mw * z).max(1.0), (mh * z).max(1.0));
    let escala = limitar(ajustes.escala, ESCALA_FONTE.0, ESCALA_FONTE.1);
    let base_padrao = mh * 0.23 * z * ESCALA_FONTE.3;
    let base = mh * 0.23 * z * escala;
    let junto = texto.split_whitespace().collect::<Vec<_>>().join(" ");
    let linhas_explicitas = texto.split('\n').count().max(1) as f64;
    let por_linha = (largura_px / (base_padrao * 0.56).max(1.0))
        .floor()
        .max(1.0);
    let maior_palavra = junto
        .split(' ')
        .map(|p| p.chars().count())
        .max()
        .unwrap_or(1)
        .max(1) as f64;
    let linhas = linhas_explicitas.max((junto.chars().count().max(1) as f64 / por_linha).ceil());
    let cabe = base
        .min(altura_px / (linhas * 1.2).max(1.0))
        .min(largura_px / (maior_palavra * 0.62).max(2.0));
    let letra_px = (cabe * ajuste.fonte).clamp(2.0, 120.0);

    let densidade = limitar(
        limitar(ajustes.densidade, DENSIDADE.0, DENSIDADE.1) * ajuste.densidade,
        DENSIDADE.0,
        DENSIDADE.1 * 2.5,
    );
    let alfa = limitar(
        cor.map_or(0.88, |c| c.alfa_base)
            * densidade
            * limitar(ajustes.opacidade, OPACIDADE.0, OPACIDADE.1),
        0.08,
        0.98,
    );
    let [r, g, bl] = cor.map_or([255; 3], |c| c.rgb);
    Some(Desenho {
        esquerda: mx1 / rw * 100.0,
        topo: my1 / rh * 100.0,
        largura: mw / rw * 100.0,
        altura: mh / rh * 100.0,
        letra: letra_px / rw,
        alfa,
        oval: ajuste.oval.unwrap_or(ajustes.oval),
        texto,
        fundo: format!("rgba({r}, {g}, {bl}, {alfa})"),
        cor_letra: cor.map_or("rgba(15,23,42,0.96)", Cor::css_letra),
        base: [ax1, ay1, ax2, ay2],
        caixa: [mx1, my1, mx2, my2],
    })
}

/// As línguas da seleção de área (código, nome); a de saída não tem "auto".
pub const LINGUAS: &[(&str, &str)] = &[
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

/// O código da lista que bate com `valor` (sem caixa), senão `padrao`.
pub fn lingua(valor: &str, padrao: &str, saida: bool) -> String {
    let opcoes = || LINGUAS.iter().filter(|l| !saida || l.0 != "auto");
    let v = valor.trim();
    opcoes()
        .find(|l| !v.is_empty() && l.0.eq_ignore_ascii_case(v))
        .or_else(|| opcoes().find(|l| l.0 == padrao))
        .map_or(padrao, |l| l.0)
        .to_string()
}

/// A língua de entrada e a de saída da página: a da imagem, senão a da seção, senão o padrão.
pub fn linguas_da_pagina(s: &Secao, img: &Imagem) -> (String, String) {
    let ou = |a: &str, b: &str| {
        if a.trim().is_empty() {
            b.to_string()
        } else {
            a.trim().to_string()
        }
    };
    (
        lingua(&ou(&img.source_lang, &s.source_lang), "auto", false),
        lingua(&ou(&img.target_lang, &s.target_lang), "pt-BR", true),
    )
}

/// O tradutor dos balões: o da seção, senão o Google.
pub fn tradutor(s: &Secao) -> String {
    let p = s.provider_lang.trim();
    if p.is_empty() {
        "google".into()
    } else {
        p.into()
    }
}

/// O OCR da página terminou (no status dela ou no da tradução).
pub fn ocr_pronto(img: &Imagem) -> bool {
    ["ocr_concluido", "ocr_completed"]
        .iter()
        .any(|v| normalizar(&img.status) == *v || normalizar(&img.translation_status) == *v)
}

/// Limite de quanto um balão pode ser arrastado, para o estado não crescer sem fim.
pub const DESLOCAMENTO_MAX: f64 = 5000.0;
pub const FONTE_BALAO: (f64, f64, f64) = (0.45, 5.0, 0.1);
pub const TAMANHO_BALAO: (f64, f64, f64) = (0.55, 1.85, 0.05);
pub const DENSIDADE_BALAO: (f64, f64, f64) = (0.45, 2.5, 0.1);
pub const EIXO_BALAO: (f64, f64) = (0.25, 4.0);

/// O mapa como objeto; o estado vazio (`Default`) guarda `Null`, que vira `{}` aqui.
fn objeto(v: &mut Value) -> &mut serde_json::Map<String, Value> {
    if !v.is_object() {
        *v = serde_json::json!({});
    }
    v.as_object_mut().expect("objeto")
}

fn lista_de(mapa: &mut Value, img: u64) -> &mut Vec<Value> {
    let m = objeto(mapa);
    let v = m
        .entry(img.to_string())
        .or_insert_with(|| Value::Array(vec![]));
    if !v.is_array() {
        *v = Value::Array(vec![]);
    }
    v.as_array_mut().expect("lista")
}

fn limpar_vazio(mapa: &mut Value, img: u64) {
    if let Some(m) = mapa.as_object_mut() {
        let vazio = m.get(&img.to_string()).is_some_and(|v| {
            v.as_array().is_some_and(Vec::is_empty) || v.as_object().is_some_and(|o| o.is_empty())
        });
        if vazio {
            m.remove(&img.to_string());
        }
    }
}

impl EstadoBaloes {
    /// Grava campos no ajuste do balão (dx e dy ficam dentro do limite).
    pub fn ajustar(&mut self, img: u64, id: i64, campos: &[(&str, Value)]) {
        let da_imagem = objeto(&mut self.mudancas)
            .entry(img.to_string())
            .or_insert_with(|| serde_json::json!({}));
        let item = objeto(da_imagem)
            .entry(id.to_string())
            .or_insert_with(|| serde_json::json!({}));
        let o = objeto(item);
        for (c, v) in campos {
            let v = match (*c, v.as_f64()) {
                ("dx" | "dy", Some(n)) => {
                    serde_json::json!(limitar(n, -DESLOCAMENTO_MAX, DESLOCAMENTO_MAX))
                }
                _ => v.clone(),
            };
            o.insert((*c).to_string(), v);
        }
    }

    /// Põe (ou troca, pelo id) um balão feito à mão.
    pub fn por_manual(&mut self, img: u64, item: Value) {
        let id = item.get("id").and_then(Value::as_i64);
        let lista = lista_de(&mut self.manuais, img);
        match lista
            .iter_mut()
            .find(|x| x.get("id").and_then(Value::as_i64) == id)
        {
            Some(x) => *x = item,
            None => lista.push(item),
        }
    }

    pub fn tirar_manual(&mut self, img: u64, id: i64) {
        lista_de(&mut self.manuais, img)
            .retain(|x| x.get("id").and_then(Value::as_i64) != Some(id));
        limpar_vazio(&mut self.manuais, img);
    }

    pub fn desocultar(&mut self, img: u64, id: i64) {
        if self.ocultos.get(img.to_string()).is_none() {
            return;
        }
        lista_de(&mut self.ocultos, img).retain(|x| x.as_i64() != Some(id));
        limpar_vazio(&mut self.ocultos, img);
    }

    /// Tira o balão da página: sai dos feitos à mão e dos ajustes, e entra nos escondidos.
    pub fn excluir(&mut self, img: u64, id: i64) {
        self.tirar_manual(img, id);
        if let Some(m) = self
            .mudancas
            .get_mut(img.to_string())
            .and_then(Value::as_object_mut)
        {
            m.remove(&id.to_string());
        }
        limpar_vazio(&mut self.mudancas, img);
        let ocultos = lista_de(&mut self.ocultos, img);
        if !ocultos.iter().any(|x| x.as_i64() == Some(id)) {
            ocultos.push(id.into());
        }
        ocultos.sort_by_key(|x| x.as_i64().unwrap_or(0));
    }

    /// O id de um balão novo: um acima de todos os que a página já teve.
    pub fn proximo_id(&self, img: &Imagem) -> i64 {
        let chave = img.id.to_string();
        let ids = |v: &Value| -> Vec<i64> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_i64().or_else(|| x.get("id").and_then(Value::as_i64)))
                .collect()
        };
        let sementes = img
            .ocr
            .iter()
            .flat_map(|o| &o.items)
            .filter_map(|x| x.get("id").and_then(Value::as_i64));
        sementes
            .chain(self.manuais.get(&chave).map(ids).unwrap_or_default())
            .chain(self.ocultos.get(&chave).map(ids).unwrap_or_default())
            .fold(0, i64::max)
            + 1
    }
}

/// A cor de fundo de um balão, tirada da página, e a cor de letra que contrasta com ela.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cor {
    pub rgb: [u8; 3],
    pub alfa_base: f64,
    pub letra_escura: bool,
}

fn luminancia(r: f64, g: f64, b: f64) -> f64 {
    let c = |v: f64| {
        let v = v / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * c(r) + 0.7152 * c(g) + 0.0722 * c(b)
}

fn contraste(a: f64, b: f64) -> f64 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

impl Cor {
    pub fn de(r: f64, g: f64, b: f64) -> Self {
        let [r, g, b] = [r, g, b].map(|v| limitar(v, 0.0, 255.0).round());
        let l = luminancia(r, g, b);
        let escura = contraste(l, 0.0) >= contraste(l, 1.0);
        let neutra = r.max(g).max(b) - r.min(g).min(b) <= 24.0;
        let muito_clara = l >= 0.92;
        let mistura = if muito_clara && neutra { 0.08 } else { 0.0 };
        let rgb = [r, g, b].map(|c| limitar(c + (255.0 - c) * mistura, 0.0, 255.0).round() as u8);
        Self {
            rgb,
            alfa_base: if muito_clara && neutra {
                0.66
            } else if l >= 0.82 {
                0.72
            } else if escura {
                0.84
            } else {
                0.74
            },
            letra_escura: escura,
        }
    }

    pub fn css_letra(&self) -> &'static str {
        if self.letra_escura {
            "rgba(15,23,42,0.96)"
        } else {
            "rgba(226,232,240,0.92)"
        }
    }
}

/// A cor que domina um pedaço RGBA (`px` tem `largura` x `altura` pontos): agrupa tons
/// parecidos, dá menos peso ao branco puro e ao escuro (letra) e mais às cores vivas.
pub fn cor_dominante(px: &[u8], largura: usize, altura: usize) -> [f64; 3] {
    let (w, h) = (largura.max(1), altura.max(1));
    let passo = (w.min(h) / 10).max(1);
    let mut grupos: Vec<((i64, i64, i64), [f64; 4])> = Vec::new();
    for linha in (0..h).step_by(passo) {
        for col in (0..w).step_by(passo) {
            let i = (linha * w + col) * 4;
            let Some(p) = px.get(i..i + 4) else { continue };
            if p[3] < 20 {
                continue;
            }
            let (r, g, b) = (f64::from(p[0]), f64::from(p[1]), f64::from(p[2]));
            let l = luminancia(r, g, b);
            let (max, min) = (r.max(g).max(b), r.min(g).min(b));
            let sat = if max <= 0.0 { 0.0 } else { (max - min) / max };
            let mut peso = 1.0;
            if sat >= 0.14 {
                peso *= 1.35;
            }
            if l > 0.96 && sat < 0.08 {
                peso *= 0.22;
            }
            if l < 0.16 {
                peso *= 0.18;
            }
            let q = |c: f64| ((c / 24.0).round() * 24.0) as i64;
            let chave = (q(r), q(g), q(b));
            let pos = match grupos.iter().position(|x| x.0 == chave) {
                Some(p) => p,
                None => {
                    grupos.push((chave, [0.0; 4]));
                    grupos.len() - 1
                }
            };
            let s = &mut grupos[pos].1;
            *s = [
                s[0] + peso,
                s[1] + r * peso,
                s[2] + g * peso,
                s[3] + b * peso,
            ];
        }
    }
    // O primeiro grupo de maior peso ganha, como na ordem estável do antigo.
    let mut melhor: Option<[f64; 4]> = None;
    for (_, s) in &grupos {
        if melhor.is_none_or(|m| s[0] > m[0]) {
            melhor = Some(*s);
        }
    }
    match melhor {
        Some(s) if s[0] > 0.0 => [s[1] / s[0], s[2] / s[0], s[3] / s[0]],
        _ => [255.0; 3],
    }
}

/// O pedaço da página (em pixels da referência) de onde sai a cor do balão: o miolo da caixa
/// ajustada (sem os cantos, onde costuma haver contorno).
pub fn caixa_amostra(
    b: &Balao,
    referencia: (f64, f64),
    ajustes: &Ajustes,
    ajuste: &AjusteBalao,
) -> Option<[f64; 4]> {
    let (rw, rh) = referencia;
    let [x1, y1, x2, y2] = b.caixa;
    let (w, h) = (x2 - x1, y2 - y1);
    let margem = limitar(ajustes.margem, MARGEM_CAIXA.0, MARGEM_CAIXA.1) / 100.0;
    let ax1 = (x1 + w * margem + ajuste.dx).clamp(0.0, rw);
    let ay1 = (y1 + h * margem + ajuste.dy).clamp(0.0, rh);
    let ax2 = (x2 - w * margem + ajuste.dx).clamp(0.0, rw);
    let ay2 = (y2 - h * margem + ajuste.dy).clamp(0.0, rh);
    if ax2 <= ax1 || ay2 <= ay1 {
        return None;
    }
    let (cx, cy) = ((ax1 + ax2) / 2.0, (ay1 + ay2) / 2.0);
    let nw = (ax2 - ax1) * ajuste.tamanho * ajuste.largura;
    let nh = (ay2 - ay1) * ajuste.tamanho * ajuste.altura;
    let (mx1, mx2) = encaixar(cx - nw / 2.0, cx + nw / 2.0, rw);
    let (my1, my2) = encaixar(cy - nh / 2.0, cy + nh / 2.0, rh);
    let (mw, mh) = (mx2 - mx1, my2 - my1);
    if mw <= 0.0 || mh <= 0.0 {
        return None;
    }
    Some([
        mx1 + mw * 0.18,
        my1 + mh * 0.18,
        (mw * 0.64).max(1.0),
        (mh * 0.64).max(1.0),
    ])
}

/// Novo ajuste ao puxar um canto do balão selecionado. `canto_inicio` é o de cima à esquerda;
/// `ponteiro` e `minimo` em pixels da referência. Devolve (dx, dy, largura, altura).
pub fn redimensionar(
    d: &Desenho,
    ajuste: &AjusteBalao,
    referencia: (f64, f64),
    canto_inicio: bool,
    ponteiro: (f64, f64),
    minimo: (f64, f64),
) -> (f64, f64, f64, f64) {
    let (rw, rh) = referencia;
    let [bx1, by1, bx2, by2] = d.base;
    let [fx1, fy1, fx2, fy2] = d.caixa;
    let (ancora_x, ancora_y) = if canto_inicio { (fx2, fy2) } else { (fx1, fy1) };
    let (px, py) = (limitar(ponteiro.0, 0.0, rw), limitar(ponteiro.1, 0.0, rh));
    let (alvo_w, alvo_h) = if canto_inicio {
        (
            limitar(ancora_x - px, minimo.0, rw),
            limitar(ancora_y - py, minimo.1, rh),
        )
    } else {
        (
            limitar(px - ancora_x, minimo.0, rw),
            limitar(py - ancora_y, minimo.1, rh),
        )
    };
    let (base_w, base_h) = ((bx2 - bx1).max(1.0), (by2 - by1).max(1.0));
    let ew = limitar(
        alvo_w / (base_w * ajuste.tamanho).max(1.0),
        EIXO_BALAO.0,
        EIXO_BALAO.1,
    );
    let eh = limitar(
        alvo_h / (base_h * ajuste.tamanho).max(1.0),
        EIXO_BALAO.0,
        EIXO_BALAO.1,
    );
    let (nw, nh) = (base_w * ajuste.tamanho * ew, base_h * ajuste.tamanho * eh);
    let (x1, y1) = if canto_inicio {
        (ancora_x - nw, ancora_y - nh)
    } else {
        (ancora_x, ancora_y)
    };
    let (x1, x2) = encaixar(x1, x1 + nw, rw);
    let (y1, y2) = encaixar(y1, y1 + nh, rh);
    (
        limitar(
            (x1 + x2) / 2.0 - (bx1 + bx2) / 2.0,
            -DESLOCAMENTO_MAX,
            DESLOCAMENTO_MAX,
        ),
        limitar(
            (y1 + y2) / 2.0 - (by1 + by2) / 2.0,
            -DESLOCAMENTO_MAX,
            DESLOCAMENTO_MAX,
        ),
        ew,
        eh,
    )
}

/// A área escolhida com um canto puxado: o canto oposto fica parado e o tamanho não cai abaixo
/// do mínimo. Tudo em pixels da referência, arredondado.
pub fn ajustar_rascunho(
    caixa: [f64; 4],
    referencia: (f64, f64),
    canto_inicio: bool,
    ponteiro: (f64, f64),
    minimo: (f64, f64),
) -> [f64; 4] {
    let (rw, rh) = referencia;
    let [x1, y1, x2, y2] = caixa;
    let (px, py) = (limitar(ponteiro.0, 0.0, rw), limitar(ponteiro.1, 0.0, rh));
    let r = if canto_inicio {
        [
            limitar(px, 0.0, (x2 - minimo.0).max(0.0)),
            limitar(py, 0.0, (y2 - minimo.1).max(0.0)),
            x2,
            y2,
        ]
    } else {
        [
            x1,
            y1,
            limitar(px, (x1 + minimo.0).min(rw), rw),
            limitar(py, (y1 + minimo.1).min(rh), rh),
        ]
    };
    r.map(f64::round)
}

/// As páginas lidas, guardadas como lista de ids.
pub fn ler_paginas_lidas(texto: &str) -> BTreeSet<u64> {
    serde_json::from_str::<Vec<Value>>(texto)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_u64)
        .collect()
}

/// A seção conta como lida a partir de 70% das páginas.
pub fn secao_lida(lidas: &BTreeSet<u64>, imagens: &[Imagem]) -> bool {
    if imagens.is_empty() {
        return false;
    }
    let n = imagens.iter().filter(|i| lidas.contains(&i.id)).count();
    n as f64 / imagens.len() as f64 >= PROGRESSO_LIDA
}

/// `?page=N` da biblioteca, para voltar à mesma página dela.
pub fn endereco_biblioteca(busca: &str) -> String {
    let pagina = busca
        .trim_start_matches('?')
        .split('&')
        .find_map(|par| par.strip_prefix("page="))
        .and_then(|v| v.parse::<i64>().ok());
    match pagina {
        Some(p) if p > 1 => format!("/inicio/secoes?page={p}"),
        _ => "/inicio/secoes".into(),
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;

    fn img(v: Value) -> Imagem {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn status_sem_acento_e_com_traco() {
        assert_eq!(normalizar(" Concluído "), "concluido");
        assert_eq!(normalizar("Em-Fila agora"), "em_fila_agora");
        assert_eq!(formatar_status("in_progress"), "in progress");
        assert_eq!(formatar_status(""), "desconhecido");
    }

    #[test]
    fn rotulos() {
        assert_eq!(prioridade(10.0), ("P10 - Admin".into(), true));
        assert_eq!(prioridade(0.0).0, "P0 - Personalizada");
        assert_eq!(rotulo_tradutor(""), "Google Translate");
        assert_eq!(rotulo_tradutor("kpassword"), "KPassword · adaptação PT-BR");
        assert_eq!(rotulo_tradutor("openrouter:x/y"), "OpenRouter (x/y)");
        assert_eq!(numero_br(1234.5, 1), "1.234,5");
        assert_eq!(numero_br(12.0, 0), "12");
        // 0,0012345 não existe exato em binário (fica 0,00123449…); 0,0012346 arredonda sem ambiguidade.
        assert_eq!(dolar(0.0012346), "$0.001235");
        assert_eq!(dolar(1234.0), "$1,234.000000");
    }

    #[test]
    fn secao_aceita_nulos_e_textos() {
        let s: Secao = serde_json::from_value(json!({
            "id": 3, "name": null, "priority": "7", "status": "Concluída",
            "images": [{"id": 9, "order_index": 0, "translation_status": "extracted", "translated_url": null}]
        }))
        .unwrap();
        assert_eq!(s.name, "");
        assert_eq!(prioridade(s.priority).0, "P7 - Maxima (Impulso)");
        let e = estado_fila(&s);
        assert!(e.pronta && !e.na_fila && !e.pode_enviar);
        assert!(!traduzida(&s.images[0]));
    }

    #[test]
    fn fila_e_falha() {
        let mut s = Secao {
            status: "idle".into(),
            images: vec![img(
                json!({"id": 1, "status": "processing", "translation_status": "queued", "selected_for_processing": true}),
            )],
            ..Default::default()
        };
        assert!(estado_fila(&s).pode_enviar);
        assert_eq!(contagem_fila(&s), (1, 1));
        s.queued_images_count = 1.0;
        assert!(estado_fila(&s).na_fila);
        assert!(falhou(&img(
            json!({"id": 2, "translation_status": "Timed-Out"})
        )));
        assert!(falhou(&img(json!({"id": 3, "translation_error": "x"}))));
        assert!(!falhou(&img(json!({"id": 4, "status": "failed"}))));
        assert_eq!(
            modo_padrao(&json!({"default_reading_mode": "scroll"})),
            Some(Modo::Rolagem)
        );
        assert_eq!(modo_padrao(&json!({})), Some(Modo::Paginado));
        assert_eq!(modo_padrao(&Value::Null), None);
    }

    #[test]
    fn categorias() {
        assert_eq!(normalizar_categoria("  Ação   e  Luta "), "Ação e Luta");
        assert_eq!(normalizar_categoria(&"a".repeat(80)).len(), 64);
        assert_eq!(
            opcoes_categoria(&json!(["b", "A", "a", " ", 3])),
            vec!["A".to_string(), "b".into()]
        );
    }

    #[test]
    fn baloes_somam_manuais_e_tiram_ocultos() {
        let imagem = img(json!({"id": 5, "ocr": {"items": [
            {"id": 1, "box": [10, 10, 50, 40], "ocr_text": "olá", "translated_text": "hi"},
            {"id": 2, "box": [60, 10, 90, 40], "ocr_text": "x"},
            {"id": 3, "box": [0, 0, 0, 0], "ocr_text": "vazio"}
        ]}}));
        let estado = EstadoBaloes::de(&json!({
            "manual_items_by_image_id": {"5": [{"id": 1, "box": [0, 0, 20, 20], "ocr_text": "novo"}, {"id": 7, "box": [1, 1, 9, 9], "ocr_text": "m"}]},
            "hidden_item_ids_by_image_id": {"5": [2]}
        }))
        .unwrap();
        let lista = baloes(&imagem, &estado);
        assert_eq!(lista.iter().map(|b| b.id).collect::<Vec<_>>(), vec![1, 7]);
        assert_eq!(lista[0].original, "novo");
        // E o estado volta como veio, com os ajustes no lugar.
        let corpo = estado.corpo();
        assert_eq!(corpo["hidden_item_ids_by_image_id"]["5"], json!([2]));
        assert_eq!(corpo["font_family"], "condensed");
    }

    #[test]
    fn desenho_do_balao() {
        let b = Balao {
            id: 1,
            caixa: [100.0, 100.0, 300.0, 200.0],
            original: "Olá mundo".into(),
            traduzido: String::new(),
        };
        let ajustes = Ajustes::default();
        let ajuste = AjusteBalao::de(&EstadoBaloes::default(), 1, 1);
        let d = desenhar(
            &b,
            (1000.0, 1000.0),
            &ajustes,
            &ajuste,
            Texto::Traduzido,
            1.0,
            None,
            false,
        )
        .unwrap();
        // 6% de margem de cada lado: 112..288 x 106..194.
        assert!((d.esquerda - 11.2).abs() < 1e-9 && (d.largura - 17.6).abs() < 1e-9);
        assert!((d.topo - 10.6).abs() < 1e-9 && (d.altura - 8.8).abs() < 1e-9);
        assert_eq!(d.texto, "Olá mundo");
        // Letra: 88 * 0.23 * 0.3 = 6.072 px, numa página de 1000 px.
        assert!((d.letra - 0.006072).abs() < 1e-9);
        assert!((d.alfa - 0.98).abs() < 1e-9);
        // Arrastado para fora, volta para dentro da página.
        let estado = EstadoBaloes::de(
            &json!({"overrides_by_image_id": {"1": {"1": {"dx": 5000, "shape": "oval"}}}}),
        )
        .unwrap();
        let fora = AjusteBalao::de(&estado, 1, 1);
        let d = desenhar(
            &b,
            (1000.0, 1000.0),
            &ajustes,
            &fora,
            Texto::Original,
            1.0,
            None,
            false,
        )
        .unwrap();
        assert!((d.esquerda + d.largura - 100.0).abs() < 1e-9 && d.oval);
    }

    #[test]
    fn fila_do_job_mais_recente() {
        let s: Secao = serde_json::from_value(json!({"id": 1, "jobs": [
            {"id": 3, "status": "processing", "queue": {"queue_position": 2}},
            {"id": "9", "status": "queued", "estimated_start_at": "2026-01-01T00:00:00Z", "queue": {"jobs_ahead": 4}},
            {"status": "x"}
        ]}))
        .unwrap();
        let q = fila_efetiva(&s);
        assert_eq!(q.active_job_id, Some(9.0));
        assert_eq!(q.active_job_status, "queued");
        assert_eq!((q.queue_position, q.jobs_ahead), (None, 4.0));
        assert_eq!(q.estimated_start_at, "2026-01-01T00:00:00Z");
        assert_eq!(fila_efetiva(&Secao::default()), Fila::default());
    }

    #[test]
    fn linguas() {
        assert_eq!(lingua("PT-br", "auto", false), "pt-BR");
        assert_eq!(lingua("auto", "pt-BR", true), "pt-BR");
        assert_eq!(lingua(" ", "auto", false), "auto");
        let s = Secao {
            source_lang: "ja".into(),
            target_lang: "xx".into(),
            ..Default::default()
        };
        let i = img(json!({"id": 1, "source_lang": " ko "}));
        assert_eq!(linguas_da_pagina(&s, &i), ("ko".into(), "pt-BR".into()));
        assert_eq!(tradutor(&s), "google");
        assert!(ocr_pronto(&img(
            json!({"id": 1, "translation_status": "OCR concluído"})
        )));
    }

    #[test]
    fn editar_baloes() {
        let imagem = img(
            json!({"id": 5, "ocr": {"items": [{"id": 4, "box": [0, 0, 9, 9], "ocr_text": "a"}]}}),
        );
        let mut e = EstadoBaloes::de(&json!({})).unwrap();
        e.ajustar(5, 4, &[("dx", json!(9000.0)), ("shape", json!("oval"))]);
        assert_eq!(e.mudancas["5"]["4"]["dx"], json!(5000.0));
        assert_eq!(AjusteBalao::de(&e, 5, 4).oval, Some(true));
        e.por_manual(
            5,
            json!({"id": 8, "box": [1, 1, 5, 5], "ocr_text": "OCR..."}),
        );
        e.por_manual(
            5,
            json!({"id": 8, "box": [1, 1, 5, 5], "ocr_text": "pronto"}),
        );
        assert_eq!(e.manuais["5"].as_array().unwrap().len(), 1);
        assert_eq!(e.proximo_id(&imagem), 9);
        e.excluir(5, 8);
        e.excluir(5, 4);
        assert!(e.manuais.get("5").is_none() && e.mudancas.get("5").is_none());
        assert_eq!(e.ocultos["5"], json!([4, 8]));
        assert!(baloes(&imagem, &e).is_empty());
        // Os escondidos contam para o próximo id, para não reaproveitar um número.
        assert_eq!(e.proximo_id(&imagem), 9);
        e.desocultar(5, 4);
        e.desocultar(5, 8);
        assert!(e.ocultos.get("5").is_none());
    }

    #[test]
    fn cor_do_balao() {
        let branco = Cor::de(250.0, 250.0, 250.0);
        assert_eq!(
            (branco.rgb, branco.alfa_base, branco.letra_escura),
            ([250, 250, 250], 0.66, true)
        );
        let escuro = Cor::de(20.0, 20.0, 40.0);
        assert_eq!(
            (escuro.alfa_base, escuro.css_letra()),
            (0.74, "rgba(226,232,240,0.92)")
        );
        assert_eq!(Cor::de(200.0, 60.0, 60.0).alfa_base, 0.74);
        assert_eq!(Cor::de(90.0, 200.0, 90.0).alfa_base, 0.84);
        // Fundo amarelo com letra preta: o amarelo ganha, o preto quase não pesa.
        let mut px = Vec::new();
        for i in 0..100 {
            px.extend_from_slice(if i % 4 == 0 {
                &[0, 0, 0, 255]
            } else {
                &[240, 220, 40, 255]
            });
        }
        let [r, g, b] = cor_dominante(&px, 10, 10);
        assert!((r - 240.0).abs() < 1e-9 && (g - 220.0).abs() < 1e-9 && (b - 40.0).abs() < 1e-9);
        assert_eq!(cor_dominante(&[0, 0, 0, 0], 1, 1), [255.0; 3]);
        let caixa = caixa_amostra(
            &Balao {
                id: 1,
                caixa: [100.0, 100.0, 200.0, 200.0],
                original: "a".into(),
                traduzido: String::new(),
            },
            (1000.0, 1000.0),
            &Ajustes {
                margem: 0.0,
                ..Default::default()
            },
            &AjusteBalao::de(&EstadoBaloes::default(), 1, 1),
        )
        .unwrap();
        assert_eq!(caixa, [118.0, 118.0, 64.0, 64.0]);
    }

    #[test]
    fn puxar_cantos() {
        let b = Balao {
            id: 1,
            caixa: [100.0, 100.0, 200.0, 200.0],
            original: "abc".into(),
            traduzido: String::new(),
        };
        let ajustes = Ajustes {
            margem: 0.0,
            ..Default::default()
        };
        let ajuste = AjusteBalao::de(&EstadoBaloes::default(), 1, 1);
        let d = desenhar(
            &b,
            (1000.0, 1000.0),
            &ajustes,
            &ajuste,
            Texto::Traduzido,
            1.0,
            None,
            true,
        )
        .unwrap();
        assert_eq!(d.texto, "Traduzindo...");
        assert_eq!(d.fundo, "rgba(255, 255, 255, 0.98)");
        // Puxa o canto de baixo para (300, 250): dobra a largura, 1,5x a altura, e o centro anda.
        let (dx, dy, w, h) = redimensionar(
            &d,
            &ajuste,
            (1000.0, 1000.0),
            false,
            (300.0, 250.0),
            (1.0, 1.0),
        );
        assert_eq!((dx, dy, w, h), (50.0, 25.0, 2.0, 1.5));
        assert_eq!(
            ajustar_rascunho(
                [10.0, 10.0, 50.0, 50.0],
                (100.0, 100.0),
                true,
                (49.0, 0.0),
                (5.0, 5.0)
            ),
            [45.0, 0.0, 50.0, 50.0]
        );
        assert_eq!(
            ajustar_rascunho(
                [10.0, 10.0, 50.0, 50.0],
                (100.0, 100.0),
                false,
                (120.4, 12.0),
                (5.0, 5.0)
            ),
            [10.0, 10.0, 100.0, 15.0]
        );
    }

    #[test]
    fn progresso_e_volta() {
        let lidas = ler_paginas_lidas("[1, 2, \"x\"]");
        assert_eq!(lidas.len(), 2);
        let imagens: Vec<Imagem> = (1..=3).map(|id| img(json!({"id": id}))).collect();
        assert!(!secao_lida(&lidas, &imagens));
        assert!(secao_lida(&[1, 2, 3].into(), &imagens));
        assert_eq!(endereco_biblioteca("?page=3"), "/inicio/secoes?page=3");
        assert_eq!(endereco_biblioteca("?page=1"), "/inicio/secoes");
        assert_eq!(endereco_biblioteca(""), "/inicio/secoes");
    }

    #[test]
    fn estado_vazio_aceita_edicao() {
        let mut e = EstadoBaloes::default();
        e.ajustar(7, 3, &[("dx", json!(9e9))]);
        e.por_manual(7, json!({"id": 4, "box": [0, 0, 10, 10], "ocr_text": "a"}));
        e.excluir(7, 4);
        assert_eq!(e.mudancas["7"]["3"]["dx"], json!(DESLOCAMENTO_MAX));
        assert_eq!(e.ocultos["7"], json!([4]));
        assert!(e.manuais.get("7").is_none());
    }
}
