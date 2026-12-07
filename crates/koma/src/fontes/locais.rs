//! Conectores locais (`<dados>/connectors/*.mjs`): cada arquivo roda num QuickJS próprio, num
//! fio próprio, com um `kit` de mesmos nomes e comportamento da versão anterior (htmlparser2 e
//! domutils empacotados) e a rede de `fontes::rede`. O fio é um laço de eventos: as chamadas
//! chegam por canal e várias andam juntas, como no Node.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rquickjs::{Context, Ctx, Function, Module, Object, Promise, Runtime, TypedArray};
use serde_json::Value;

use super::rede::{self, Corpo, Opcoes, RegraHosts};
use super::{Achado, Agregador, Cancelar, Capitulo, Codigo, ErroFonte, Ordem, Pagina, Resultado};

const JS_DOM: &str = include_str!("js/dom.mjs");
const JS_PRELUDIO: &str = include_str!("js/preludio.js");
const JS_INTERNO: &str = include_str!("js/interno.mjs");
const JS_KIT: &str = include_str!("js/kit.mjs");
const JS_PONTE: &str = include_str!("js/ponte.mjs");

const MEMORIA: usize = 256 << 20;
const PILHA_JS: usize = 8 << 20;
const PILHA_FIO: usize = 16 << 20;
/// Um trecho de JS sem devolver o controle (sem esperar a rede) não passa disso.
const TRECHO: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 30 });
/// Uma chamada inteira (um capítulo paginado faz dezenas de pedidos em sequência).
const CHAMADA: Duration = Duration::from_secs(600);
const CARGA: Duration = Duration::from_secs(60);
const TRABALHADORES: usize = 4;
const DEMOROU: &str = "O conector local demorou demais para responder.";
const SEM_MEMORIA: &str = "O conector local ficou sem memória.";

/// Um arquivo carregado: conectores (com `official: false`) e regras de hosts na ordem do
/// arquivo (registradas como `local:<arquivo>:<i>` por quem chama).
pub struct Carregado {
    pub arquivo: String,
    pub conectores: Vec<Arc<dyn Agregador>>,
    pub hosts: Vec<RegraHosts>,
}

/// O que o fio usa da rede; os testes trocam por uma rede falsa.
pub(crate) trait Rede: Send + Sync {
    fn bytes(
        &self,
        url: &str,
        imagem: bool,
        cancelar: &Cancelar,
        opcoes: &Opcoes,
    ) -> Resultado<Corpo>;
    /// `checkedSourceUrl(url).href`.
    fn conferida(&self, url: &str) -> Resultado<String>;
}

struct RedeReal;

impl Rede for RedeReal {
    fn bytes(
        &self,
        url: &str,
        imagem: bool,
        cancelar: &Cancelar,
        opcoes: &Opcoes,
    ) -> Resultado<Corpo> {
        rede::bytes(url, imagem, cancelar, opcoes)
    }
    fn conferida(&self, url: &str) -> Resultado<String> {
        rede::url_conferida(url).map(|u| u.to_string())
    }
}

/// Carrega os `.mjs` da pasta, em ordem de nome. Um arquivo que falha é registrado no log
/// (`[KOMA] Conector local não carregou`) e pulado; regras de host e conectores aceitos
/// antes da falha continuam valendo, como na versão anterior.
pub fn carregar(pasta: &Path) -> Vec<Carregado> {
    carregar_com(pasta, Arc::new(RedeReal))
}

pub(crate) fn carregar_com(pasta: &Path, rede: Arc<dyn Rede>) -> Vec<Carregado> {
    let Ok(itens) = std::fs::read_dir(pasta) else {
        return Vec::new();
    };
    let mut arquivos: Vec<String> = itens
        .filter_map(|item| item.ok()?.file_name().into_string().ok())
        .filter(|nome| nome.ends_with(".mjs"))
        .collect();
    arquivos.sort();
    arquivos
        .into_iter()
        .filter_map(|arquivo| um(pasta, arquivo, rede.clone()))
        .collect()
}

fn nao_carregou(arquivo: &str, erro: &str) {
    eprintln!("[KOMA] Conector local não carregou {{ file: '{arquivo}', error: '{erro}' }}");
}

fn um(pasta: &Path, arquivo: String, rede: Arc<dyn Rede>) -> Option<Carregado> {
    let codigo = match std::fs::read(pasta.join(&arquivo)) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(erro) => {
            nao_carregou(&arquivo, &erro.to_string());
            return None;
        }
    };
    let (tx, rx) = mpsc::channel();
    let (pronto_tx, pronto_rx) = mpsc::channel();
    let parar = Arc::new(AtomicBool::new(false));
    let fio = {
        let (arquivo, tx, parar) = (arquivo.clone(), tx.clone(), parar.clone());
        thread::Builder::new()
            .name(format!("conector {arquivo}"))
            .stack_size(PILHA_FIO)
            .spawn(move || laco(&arquivo, &codigo, rx, tx, parar, pronto_tx, rede))
    };
    if let Err(erro) = fio {
        nao_carregou(&arquivo, &erro.to_string());
        return None;
    }
    let inicio = match pronto_rx.recv_timeout(CARGA) {
        Ok(Ok(inicio)) => inicio,
        Ok(Err(erro)) => {
            nao_carregou(&arquivo, &erro);
            return None;
        }
        Err(_) => {
            parar.store(true, Ordering::SeqCst);
            let _ = tx.send(Msg::Fim);
            nao_carregou(&arquivo, DEMOROU);
            return None;
        }
    };
    if let Some(erro) = &inicio.erro {
        nao_carregou(&arquivo, erro);
    }
    let fio = Arc::new(Fio { tx });
    let conectores: Vec<Arc<dyn Agregador>> = inicio
        .conectores
        .into_iter()
        .enumerate()
        .map(|(indice, (id, nome, ficha))| {
            Arc::new(Conector {
                fio: fio.clone(),
                indice,
                id,
                nome,
                ficha,
            }) as Arc<dyn Agregador>
        })
        .collect();
    let hosts = regras(&arquivo, &inicio.regras);
    if conectores.is_empty() && hosts.is_empty() {
        return None;
    }
    Some(Carregado {
        arquivo,
        conectores,
        hosts,
    })
}

// ---------------------------------------------------------------- lado de quem chama

#[derive(Clone)]
enum Falha {
    Fonte(ErroFonte),
    /// Erro que não é `SourceError`: quem chama mostra uma mensagem genérica.
    Outro(String),
}

enum Msg {
    Chamar {
        indice: usize,
        metodo: &'static str,
        valor: String,
        conhecidos: Option<Vec<String>>,
        cancelar: Cancelar,
        resposta: Sender<Result<Value, Falha>>,
    },
    Testar {
        indice: usize,
        metodo: &'static str,
        valor: String,
        resposta: Sender<bool>,
    },
    Rede {
        pedido: u64,
        resultado: Resultado<Corpo>,
    },
    Fim,
}

/// O fio de um arquivo; quando o último conector dele some, o fio termina.
struct Fio {
    tx: Sender<Msg>,
}

impl Drop for Fio {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Fim);
    }
}

struct Conector {
    fio: Arc<Fio>,
    indice: usize,
    id: String,
    nome: String,
    ficha: bool,
}

impl Conector {
    fn testar(&self, metodo: &'static str, valor: &str) -> bool {
        let (resposta, rx) = mpsc::channel();
        let msg = Msg::Testar {
            indice: self.indice,
            metodo,
            valor: valor.to_string(),
            resposta,
        };
        self.fio.tx.send(msg).is_ok() && rx.recv().unwrap_or(false)
    }

    fn chamar(
        &self,
        metodo: &'static str,
        valor: &str,
        conhecidos: Option<Vec<String>>,
        cancelar: &Cancelar,
    ) -> Resultado<Value> {
        cancelar.conferir()?;
        let (resposta, rx) = mpsc::channel();
        let msg = Msg::Chamar {
            indice: self.indice,
            metodo,
            valor: valor.to_string(),
            conhecidos,
            cancelar: cancelar.clone(),
            resposta,
        };
        let falha = match self.fio.tx.send(msg).ok().and_then(|_| rx.recv().ok()) {
            Some(Ok(valor)) => return Ok(valor),
            Some(Err(Falha::Fonte(erro))) => return Err(erro),
            Some(Err(Falha::Outro(erro))) => erro,
            None => "o conector parou".to_string(),
        };
        self.falhou(&falha);
        Err(self.generica())
    }

    fn falhou(&self, erro: &str) {
        eprintln!(
            "[KOMA] Conector local falhou {{ id: '{}', error: '{erro}' }}",
            self.id
        );
    }

    /// A mensagem de quem chama quando o erro não é `SourceError` (`chapter-sources.ts`).
    fn generica(&self) -> ErroFonte {
        ErroFonte::novo(format!("Falha na consulta ao {}.", self.nome))
    }

    fn lista(&self, valor: Value) -> Resultado<Vec<Value>> {
        match valor {
            Value::Array(itens) => Ok(itens),
            _ => {
                self.falhou("o resultado não é uma lista");
                Err(self.generica())
            }
        }
    }
}

/// `String(valor)` para campos de texto; ausente ou `null` vira vazio.
fn campo(item: &Value, nome: &str) -> String {
    match item.get(nome) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(texto)) => texto.clone(),
        Some(outro) => outro.to_string(),
    }
}

fn opcional(item: &Value, nome: &str) -> Option<String> {
    match item.get(nome) {
        None | Some(Value::Null) => None,
        Some(_) => Some(campo(item, nome)),
    }
}

fn capitulo(item: &Value) -> Capitulo {
    let chaves: Vec<&str> = item
        .as_object()
        .map(|o| o.keys().map(String::as_str).collect())
        .unwrap_or_default();
    let posicao = |nome| chaves.iter().position(|chave| *chave == nome);
    let ordem = match (posicao("title"), posicao("number")) {
        (Some(titulo), Some(numero)) if titulo < numero => Ordem::Kit,
        _ => Ordem::Padrao,
    };
    Capitulo {
        source_id: campo(item, "sourceId"),
        key: campo(item, "key"),
        title: campo(item, "title"),
        number: opcional(item, "number"),
        volume: opcional(item, "volume"),
        alternatives: None,
        language: campo(item, "language"),
        position: item.get("position").and_then(Value::as_f64).unwrap_or(0.0),
        page_count: item
            .get("pageCount")
            .and_then(Value::as_f64)
            .map_or(0, |n| n as i64),
        ordem,
    }
}

impl Agregador for Conector {
    fn id(&self) -> &str {
        &self.id
    }
    fn nome(&self) -> &str {
        &self.nome
    }
    fn oficial(&self) -> bool {
        false
    }
    fn obra(&self, url: &str) -> bool {
        self.testar("work", url)
    }
    fn possui(&self, source_id: &str) -> bool {
        self.testar("owns", source_id)
    }
    fn buscar(&self, consulta: &str, cancelar: &Cancelar) -> Resultado<Vec<Achado>> {
        let itens = self.lista(self.chamar("search", consulta, None, cancelar)?)?;
        Ok(itens
            .iter()
            .map(|item| Achado {
                title: campo(item, "title"),
                url: campo(item, "url"),
            })
            .collect())
    }
    fn capitulos(
        &self,
        url_obra: &str,
        cancelar: &Cancelar,
        conhecidos: &HashSet<String>,
    ) -> Resultado<Vec<Capitulo>> {
        let conhecidos = conhecidos.iter().cloned().collect();
        let itens = self.lista(self.chamar("chapters", url_obra, Some(conhecidos), cancelar)?)?;
        Ok(itens.iter().map(capitulo).collect())
    }
    fn paginas(&self, source_id: &str, cancelar: &Cancelar) -> Resultado<Vec<Pagina>> {
        let itens = self.lista(self.chamar("pages", source_id, None, cancelar)?)?;
        Ok(itens
            .iter()
            .map(|item| Pagina {
                name: campo(item, "name"),
                url: campo(item, "url"),
            })
            .collect())
    }
    fn ficha(&self, url_obra: &str, cancelar: &Cancelar) -> Option<Resultado<Value>> {
        self.ficha
            .then(|| self.chamar("about", url_obra, None, cancelar))
    }
    fn tem_ficha(&self) -> bool {
        self.ficha
    }
}

// ---------------------------------------------------------------- regras de host

/// Cada regra lida no carregamento, pronta para `rede::registrar_hosts`.
fn regras(arquivo: &str, descricoes: &[Value]) -> Vec<RegraHosts> {
    let padroes: Vec<Vec<String>> = descricoes
        .iter()
        .filter_map(|d| d.get("re")?.as_array())
        .map(|re| {
            re.iter()
                .map(|p| p.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .collect();
    let expressoes = (!padroes.is_empty()).then(|| Arc::new(Expressoes::novo(arquivo, padroes)));
    let mut proxima = 0;
    descricoes
        .iter()
        .map(|d| {
            let referer = d.get("referer").and_then(Value::as_str).map(String::from);
            let permite: Box<dyn Fn(&str) -> bool + Send + Sync> = if d.get("re").is_some() {
                let (indice, expressoes) = (proxima, expressoes.clone());
                proxima += 1;
                Box::new(move |host| expressoes.as_ref().is_some_and(|e| e.testar(indice, host)))
            } else if let Some(lista) = d.get("lista").and_then(Value::as_array) {
                let lista: Vec<String> = lista
                    .iter()
                    .filter_map(|h| h.as_str().map(String::from))
                    .collect();
                Box::new(move |host| lista.iter().any(|item| item == host))
            } else if let Some(parte) = d.get("parte").and_then(Value::as_str) {
                // `"texto".includes(host)`: busca de trecho, como na versão anterior.
                let parte = parte.to_string();
                Box::new(move |host| parte.contains(host))
            } else {
                Box::new(|_| false)
            };
            RegraHosts { permite, referer }
        })
        .collect()
}

type Teste = (usize, String, Sender<bool>);

/// As RegExp de `hosts` rodam num QuickJS pequeno e separado: a rede confere hosts de
/// dentro do fio do conector (`allowedImage`), que não pode esperar por ele mesmo.
struct Expressoes {
    tx: Mutex<Sender<Teste>>,
}

impl Expressoes {
    fn novo(arquivo: &str, padroes: Vec<Vec<String>>) -> Self {
        let (tx, rx) = mpsc::channel::<Teste>();
        let _ = thread::Builder::new()
            .name(format!("hosts {arquivo}"))
            .spawn(move || expressoes(padroes, rx));
        Self { tx: Mutex::new(tx) }
    }

    fn testar(&self, indice: usize, host: &str) -> bool {
        let (resposta, rx) = mpsc::channel();
        let enviado = match self.tx.lock() {
            Ok(tx) => tx.send((indice, host.to_string(), resposta)).is_ok(),
            Err(_) => false,
        };
        enviado && rx.recv().unwrap_or(false)
    }
}

fn expressoes(padroes: Vec<Vec<String>>, rx: Receiver<Teste>) {
    let Ok(rt) = Runtime::new() else { return };
    rt.set_memory_limit(16 << 20);
    let inicio = Rc::new(Cell::new(Instant::now()));
    let relogio = inicio.clone();
    rt.set_interrupt_handler(Some(Box::new(move || {
        relogio.get().elapsed() > Duration::from_secs(1)
    })));
    let Ok(cx) = Context::full(&rt) else { return };
    cx.with(|ctx| {
        let preparar = || -> rquickjs::Result<(Function, rquickjs::Value)> {
            let criar: Function =
                ctx.eval("(padroes) => padroes.map(([fonte, flags]) => new RegExp(fonte, flags))")?;
            let testar: Function = ctx.eval("(lista, i, host) => lista[i].test(host)")?;
            inicio.set(Instant::now());
            Ok((testar, criar.call((padroes,))?))
        };
        let preparado = preparar();
        while let Ok((indice, host, resposta)) = rx.recv() {
            inicio.set(Instant::now());
            let ok = match &preparado {
                Ok((testar, lista)) => testar.call((lista.clone(), indice, host)).unwrap_or(false),
                Err(_) => false,
            };
            let _ = ctx.catch();
            let _ = resposta.send(ok);
        }
    });
}

// ---------------------------------------------------------------- o fio do arquivo

struct Inicio {
    regras: Vec<Value>,
    erro: Option<String>,
    /// `(id, nome, tem about)`, na ordem aceita.
    conectores: Vec<(String, String, bool)>,
}

struct Trabalho {
    pedido: u64,
    url: String,
    imagem: bool,
    opcoes: Opcoes,
    cancelar: Cancelar,
}

#[derive(Default)]
struct Estado {
    proximo: u64,
    /// O `signal` de cada chamada em andamento.
    sinais: HashMap<u64, Cancelar>,
    /// `nativo.fim(n, ok, json)` ainda não tratados.
    fins: Vec<(u64, bool, String)>,
}

/// O que o interruptor do QuickJS olha.
#[derive(Default)]
struct Vigia {
    inicio: Cell<Option<Instant>>,
    /// Todo JS vivo é de chamadas já respondidas como canceladas: pode interromper.
    so_canceladas: Cell<bool>,
    /// O interruptor parou o JS desde a última olhada.
    disparou: Cell<bool>,
    /// Algum JS acabou sem memória desde a última olhada (a promessa dele não termina).
    sem_memoria: Cell<bool>,
}

impl Vigia {
    fn em<T>(&self, f: impl FnOnce() -> T) -> T {
        self.inicio.set(Some(Instant::now()));
        let r = f();
        self.inicio.set(None);
        r
    }
}

struct Chamada {
    resposta: Option<Sender<Result<Value, Falha>>>,
    externo: Cancelar,
    interno: Cancelar,
    inicio: Instant,
}

/// `error instanceof Error ? error.message : 'erro'` da exceção pendente.
fn mensagem(ctx: &Ctx<'_>, erro: rquickjs::Error) -> String {
    if !erro.is_exception() {
        return erro.to_string();
    }
    let valor = ctx.catch();
    valor
        .as_object()
        .and_then(|o| o.get::<_, Option<String>>("message").ok().flatten())
        .unwrap_or_else(|| "erro".to_string())
}

/// A mensagem que o QuickJS dá quando o limite de memória estoura.
const OOM_JS: &str = "out of memory";

fn codigo(texto: &str) -> Codigo {
    match texto {
        "paused" => Codigo::Pausado,
        "destination_blocked" => Codigo::DestinoBloqueado,
        "content_unavailable" => Codigo::ConteudoIndisponivel,
        _ => Codigo::Fonte,
    }
}

fn resultado(ok: bool, json: &str) -> Result<Value, Falha> {
    let valor: Value = serde_json::from_str(json).unwrap_or(Value::Null);
    if ok {
        return Ok(valor);
    }
    if let Some(fonte) = valor.get("fonte").and_then(Value::as_array) {
        let texto = |i: usize| fonte.get(i).and_then(Value::as_str).unwrap_or_default();
        let retentavel = fonte.get(1).and_then(Value::as_bool).unwrap_or(false);
        return Err(Falha::Fonte(ErroFonte::com(
            texto(0),
            retentavel,
            codigo(texto(2)),
        )));
    }
    let outro = valor.get("outro").and_then(Value::as_str).unwrap_or("erro");
    Err(Falha::Outro(outro.to_string()))
}

fn inicio(json: &str) -> Inicio {
    let valor: Value = serde_json::from_str(json).unwrap_or(Value::Null);
    let ficha = |c: &Value| c.get("ficha").and_then(Value::as_bool).unwrap_or(false);
    let conectores = valor
        .get("conectores")
        .and_then(Value::as_array)
        .map(|lista| {
            lista
                .iter()
                .map(|c| (campo(c, "id"), campo(c, "nome"), ficha(c)))
                .collect()
        })
        .unwrap_or_default();
    Inicio {
        regras: valor
            .get("regras")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        erro: valor.get("erro").and_then(Value::as_str).map(String::from),
        conectores,
    }
}

fn opcoes(json: &str) -> Opcoes {
    let valor: Value = serde_json::from_str(json).unwrap_or(Value::Null);
    let pares = |v: Option<&Value>| -> Option<Vec<(String, String)>> {
        let pares = v?.as_array()?.iter().filter_map(|par| {
            let par = par.as_array()?;
            Some((
                par.first()?.as_str()?.to_string(),
                par.get(1)?.as_str()?.to_string(),
            ))
        });
        Some(pares.collect())
    };
    Opcoes {
        post: valor.get("post").and_then(Value::as_bool).unwrap_or(false),
        form: pares(valor.get("form")),
        cab: pares(valor.get("cab")).unwrap_or_default(),
        ..Opcoes::default()
    }
}

/// `new URL(entrada, base)`: as partes na ordem de `campos` do prelúdio, ou `null`.
fn url(entrada: String, base: Option<String>) -> Option<Vec<String>> {
    let u = match base {
        Some(base) => url::Url::parse(&base).and_then(|b| b.join(&entrada)),
        None => url::Url::parse(&entrada),
    }
    .ok()?;
    let host = u.host_str().unwrap_or_default();
    let porta = u.port().map(|p| p.to_string()).unwrap_or_default();
    let com_porta = if porta.is_empty() {
        host.to_string()
    } else {
        format!("{host}:{porta}")
    };
    let prefixo = |sinal: char, parte: Option<&str>| match parte {
        Some(p) if !p.is_empty() => format!("{sinal}{p}"),
        _ => String::new(),
    };
    Some(vec![
        u.to_string(),
        u.origin().ascii_serialization(),
        format!("{}:", u.scheme()),
        u.username().to_string(),
        u.password().unwrap_or_default().to_string(),
        com_porta,
        host.to_string(),
        porta,
        u.path().to_string(),
        prefixo('?', u.query()),
        prefixo('#', u.fragment()),
    ])
}

/// Instala `__koma` (lido e apagado por `koma:interno`) e roda o prelúdio.
fn preparar<'js>(
    ctx: &Ctx<'js>,
    arquivo: &str,
    estado: &Rc<RefCell<Estado>>,
    trabalhos: Sender<Trabalho>,
    rede: Arc<dyn Rede>,
) -> rquickjs::Result<()> {
    let nativo = Object::new(ctx.clone())?;
    nativo.set("url", Function::new(ctx.clone(), url)?)?;
    nativo.set(
        "utf8",
        Function::new(ctx.clone(), |bytes: TypedArray<'js, u8>| {
            // SAFETY: nenhum JS roda enquanto a fatia é lida.
            unsafe { bytes.as_bytes() }
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default()
        })?,
    )?;
    let nome = arquivo.to_string();
    nativo.set(
        "log",
        Function::new(ctx.clone(), move |texto: String| {
            eprintln!("[KOMA] conector local {nome}: {texto}")
        })?,
    )?;
    let e = estado.clone();
    nativo.set(
        "cancelado",
        Function::new(ctx.clone(), move |n: f64| {
            e.borrow()
                .sinais
                .get(&(n as u64))
                .is_none_or(Cancelar::cancelado)
        })?,
    )?;
    let e = estado.clone();
    nativo.set(
        "pedir",
        Function::new(
            ctx.clone(),
            move |url: String, imagem: bool, sinal: f64, json: String| {
                let mut estado = e.borrow_mut();
                estado.proximo += 1;
                let pedido = estado.proximo;
                // Sem `signal` o pedido não se cancela; com o de uma chamada já encerrada, sim.
                let cancelar = match sinal as u64 {
                    0 => Cancelar::novo(),
                    n => estado.sinais.get(&n).cloned().unwrap_or_else(|| {
                        let c = Cancelar::novo();
                        c.cancelar();
                        c
                    }),
                };
                let trabalho = Trabalho {
                    pedido,
                    url,
                    imagem,
                    opcoes: opcoes(&json),
                    cancelar,
                };
                let _ = trabalhos.send(trabalho);
                pedido as f64
            },
        )?,
    )?;
    nativo.set(
        "conferir",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, url: String| -> rquickjs::Result<Object<'js>> {
                let resposta = Object::new(ctx)?;
                match rede.conferida(&url) {
                    Ok(href) => resposta.set("href", href)?,
                    Err(erro) => {
                        resposta.set("mensagem", erro.mensagem)?;
                        resposta.set("retentavel", erro.retentavel)?;
                        resposta.set("codigo", erro.codigo.texto())?;
                    }
                }
                Ok(resposta)
            },
        )?,
    )?;
    let e = estado.clone();
    nativo.set(
        "fim",
        Function::new(ctx.clone(), move |n: f64, ok: bool, json: String| {
            e.borrow_mut().fins.push((n as u64, ok, json));
        })?,
    )?;
    ctx.globals().set("__koma", nativo)?;
    ctx.eval::<(), _>(JS_PRELUDIO)
}

fn modulo<'js>(
    ctx: &Ctx<'js>,
    nome: &str,
    fonte: &str,
) -> rquickjs::Result<(Object<'js>, Promise<'js>)> {
    let (modulo, avaliado) = Module::declare(ctx.clone(), nome, fonte)?.eval()?;
    Ok((modulo.namespace()?, avaliado))
}

/// Os módulos do kit; devolve `koma:interno` e `koma:ponte`.
fn kit<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<(Object<'js>, Object<'js>)> {
    modulo(ctx, "koma:dom", JS_DOM)?.1.finish::<()>()?;
    let (interno, avaliado) = modulo(ctx, "koma:interno", JS_INTERNO)?;
    avaliado.finish::<()>()?;
    modulo(ctx, "koma:kit", JS_KIT)?.1.finish::<()>()?;
    let (ponte, avaliado) = modulo(ctx, "koma:ponte", JS_PONTE)?;
    avaliado.finish::<()>()?;
    Ok((interno, ponte))
}

fn trabalhadores(fila: Receiver<Trabalho>, tx: &Sender<Msg>, rede: &Arc<dyn Rede>) {
    let fila = Arc::new(Mutex::new(fila));
    for _ in 0..TRABALHADORES {
        let (fila, tx, rede) = (fila.clone(), tx.clone(), rede.clone());
        let _ = thread::Builder::new()
            .name("conector local: rede".into())
            .spawn(move || {
                loop {
                    let proximo = match fila.lock() {
                        Ok(fila) => fila.recv(),
                        Err(_) => return,
                    };
                    let Ok(t) = proximo else { return };
                    let resultado = rede.bytes(&t.url, t.imagem, &t.cancelar, &t.opcoes);
                    if tx
                        .send(Msg::Rede {
                            pedido: t.pedido,
                            resultado,
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            });
    }
}

fn laco(
    arquivo: &str,
    codigo: &str,
    rx: Receiver<Msg>,
    tx: Sender<Msg>,
    parar: Arc<AtomicBool>,
    pronto: Sender<Result<Inicio, String>>,
    rede: Arc<dyn Rede>,
) {
    let rt = match Runtime::new() {
        Ok(rt) => rt,
        Err(erro) => {
            let _ = pronto.send(Err(erro.to_string()));
            return;
        }
    };
    rt.set_memory_limit(MEMORIA);
    rt.set_max_stack_size(PILHA_JS);
    let vigia = Rc::new(Vigia::default());
    {
        let (vigia, parar) = (vigia.clone(), parar.clone());
        rt.set_interrupt_handler(Some(Box::new(move || {
            let sim = parar.load(Ordering::SeqCst)
                || vigia.so_canceladas.get()
                || vigia.inicio.get().is_some_and(|t| t.elapsed() > TRECHO);
            if sim {
                vigia.disparou.set(true);
            }
            sim
        })));
    }
    let cx = match Context::full(&rt) {
        Ok(cx) => cx,
        Err(erro) => {
            let _ = pronto.send(Err(erro.to_string()));
            return;
        }
    };
    let (trabalhos, fila) = mpsc::channel::<Trabalho>();
    trabalhadores(fila, &tx, &rede);
    drop(tx);
    let estado = Rc::new(RefCell::new(Estado::default()));
    cx.with(|ctx| {
        let montar = || -> rquickjs::Result<_> {
            preparar(&ctx, arquivo, &estado, trabalhos, rede)?;
            let (interno, ponte) = kit(&ctx)?;
            Ok((
                ponte.get::<_, Function>("carregar")?,
                ponte.get::<_, Function>("chamar")?,
                ponte.get::<_, Function>("testar")?,
                interno.get::<_, Function>("resolver")?,
                interno.get::<_, Function>("rejeitar")?,
            ))
        };
        let (carregar, chamar, testar, resolver, rejeitar) = match vigia.em(montar) {
            Ok(funcoes) => funcoes,
            Err(erro) => {
                let _ = pronto.send(Err(mensagem(&ctx, erro)));
                return;
            }
        };
        let iniciado = vigia.em(|| {
            let (ns, avaliado) = modulo(&ctx, arquivo, codigo)?;
            carregar.call::<_, ()>((avaliado, ns))
        });
        if let Err(erro) = iniciado {
            let erro = if vigia.disparou.get() {
                DEMOROU.to_string()
            } else {
                mensagem(&ctx, erro)
            };
            let _ = pronto.send(Err(erro));
            return;
        }
        // Anota a falha de uma entrada no JS; falta de memória deixa promessas sem fim.
        let falhou = |erro: rquickjs::Error| {
            if mensagem(&ctx, erro) == OOM_JS {
                vigia.sem_memoria.set(true);
            }
        };
        let mut carga = Some(pronto);
        let mut chamadas: HashMap<u64, Chamada> = HashMap::new();
        loop {
            vigia.so_canceladas.set(false);
            let espera = if carga.is_some() || !chamadas.is_empty() {
                50
            } else {
                1000
            };
            match rx.recv_timeout(Duration::from_millis(espera)) {
                Ok(Msg::Fim) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
                Ok(Msg::Chamar {
                    indice,
                    metodo,
                    valor,
                    conhecidos,
                    cancelar,
                    resposta,
                }) => {
                    let interno = Cancelar::novo();
                    let n = {
                        let mut estado = estado.borrow_mut();
                        estado.proximo += 1;
                        let n = estado.proximo;
                        estado.sinais.insert(n, interno.clone());
                        n
                    };
                    let chamada = Chamada {
                        resposta: Some(resposta),
                        externo: cancelar,
                        interno,
                        inicio: Instant::now(),
                    };
                    chamadas.insert(n, chamada);
                    let args = (n as f64, indice, metodo, valor, conhecidos);
                    if let Err(erro) = vigia.em(|| chamar.call::<_, ()>(args)) {
                        falhou(erro);
                    }
                }
                Ok(Msg::Testar {
                    indice,
                    metodo,
                    valor,
                    resposta,
                }) => {
                    let ok = vigia.em(|| testar.call::<_, bool>((indice, metodo, valor)));
                    let _ = resposta.send(ok.unwrap_or_else(|erro| {
                        falhou(erro);
                        false
                    }));
                }
                Ok(Msg::Rede { pedido, resultado }) => {
                    let erro = match resultado {
                        Ok(corpo) => match TypedArray::<u8>::new(ctx.clone(), corpo.bytes) {
                            Ok(bytes) => {
                                let args = (pedido as f64, bytes, corpo.mime);
                                if let Err(erro) = vigia.em(|| resolver.call::<_, ()>(args)) {
                                    falhou(erro);
                                }
                                None
                            }
                            Err(erro) => {
                                falhou(erro);
                                Some(ErroFonte::novo(SEM_MEMORIA))
                            }
                        },
                        Err(erro) => Some(erro),
                    };
                    if let Some(e) = erro {
                        let args = (pedido as f64, e.mensagem, e.retentavel, e.codigo.texto());
                        if let Err(erro) = vigia.em(|| rejeitar.call::<_, ()>(args)) {
                            falhou(erro);
                        }
                    }
                }
            }
            // Um job que falha (interrupção, falta de memória, exceção solta) já foi limpo;
            // os seguintes continuam na próxima volta.
            while let Err(erro) = vigia.em(|| ctx.drain_jobs()) {
                let valor = erro.into_value(&ctx).ok();
                let texto = valor
                    .as_ref()
                    .and_then(|v| v.as_object())
                    .and_then(|o| o.get::<_, String>("message").ok());
                if texto.as_deref() == Some(OOM_JS) {
                    vigia.sem_memoria.set(true);
                }
                if vigia.disparou.get() {
                    break;
                }
            }
            let fins = std::mem::take(&mut estado.borrow_mut().fins);
            for (n, ok, json) in fins {
                estado.borrow_mut().sinais.remove(&n);
                if n == 0 {
                    if let Some(carga) = carga.take() {
                        let _ = carga.send(Ok(inicio(&json)));
                    }
                } else if let Some(Chamada {
                    resposta: Some(resposta),
                    ..
                }) = chamadas.remove(&n)
                {
                    let _ = resposta.send(resultado(ok, &json));
                }
            }
            // JS parado ou sem memória não chega a `fim`: ninguém mais espera por ele.
            let parado = if vigia.disparou.replace(false) {
                Some((DEMOROU, Falha::Fonte(ErroFonte::novo(DEMOROU))))
            } else if vigia.sem_memoria.replace(false) {
                Some((OOM_JS, Falha::Outro(OOM_JS.to_string())))
            } else {
                None
            };
            if let Some((texto, falha)) = parado {
                if let Some(carga) = carga.take() {
                    let _ = carga.send(Err(texto.to_string()));
                }
                for (n, chamada) in chamadas.drain() {
                    estado.borrow_mut().sinais.remove(&n);
                    chamada.interno.cancelar();
                    if let Some(resposta) = chamada.resposta {
                        let _ = resposta.send(Err(falha.clone()));
                    }
                }
            }
            for chamada in chamadas.values_mut() {
                let erro = if chamada.externo.cancelado() {
                    ErroFonte::pausado()
                } else if chamada.inicio.elapsed() > CHAMADA {
                    ErroFonte::novo(DEMOROU)
                } else {
                    continue;
                };
                chamada.interno.cancelar();
                if let Some(resposta) = chamada.resposta.take() {
                    let _ = resposta.send(Err(Falha::Fonte(erro)));
                }
            }
            if parar.load(Ordering::SeqCst) {
                break;
            }
            // Chamadas já respondidas ficam em `chamadas` até o JS delas parar.
            let canceladas = carga.is_none()
                && !chamadas.is_empty()
                && chamadas.values().all(|c| c.resposta.is_none());
            vigia.so_canceladas.set(canceladas);
        }
    });
}

#[cfg(test)]
mod testes;
