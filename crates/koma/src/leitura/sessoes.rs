//! Os modelos da leitura (spec-reading §2.3, §15, §16.1), em Rust puro: na placa de vídeo pelo
//! `koma_motor::Auto` (as formas novas rodam na CPU enquanto a placa aquece) ou só na CPU, a volta
//! para a CPU quando a placa falha, a liberação dos modelos com a fila parada e a sonda da placa.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use koma_motor::{Auto, Qual, Rede};

use super::ctc::ler_dicionario;
use super::recursos::{self, Modelos};
use super::tensores::{Entrada, padrao_sonda};
use super::{ErroLeitura, Res};
use crate::desempenho::arredondar_js;
use crate::desempenho::perfis::SondaGpu;

fn erro(e: impl std::fmt::Display) -> ErroLeitura {
    ErroLeitura(e.to_string())
}

static PASTA_KERNELS: OnceLock<PathBuf> = OnceLock::new();

/// Onde a placa guarda os kernels já compilados (a pasta de cache do app). Vale da primeira
/// chamada em diante e precisa vir antes do primeiro uso da placa.
pub fn fixar_pasta_kernels(pasta: PathBuf) {
    let _ = PASTA_KERNELS.set(pasta);
}

/// Liga o cache dos kernels uma vez, antes do primeiro uso da placa. Sem pasta fixada, a pasta
/// temporária do sistema.
pub fn ligar_placa() {
    static LIGADA: OnceLock<()> = OnceLock::new();
    LIGADA.get_or_init(|| {
        let pasta = PASTA_KERNELS
            .get()
            .cloned()
            .unwrap_or_else(|| std::env::temp_dir().join("koma-kernels"));
        koma_motor::ligar_cache(&pasta);
    });
}

/// Onde a leitura roda.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispositivo {
    Cpu,
    WebGpu,
}

/// `configureOcr`: dispositivo e threads por sessão (0 = `resolveIntraOpThreads`).
// shortcut: o motor em Rust usa as threads que ele mesmo escolhe e ignora `threads`; ligar ao
// motor se a divisão da CPU entre leitura e desenho voltar a importar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    pub dispositivo: Dispositivo,
    pub threads: usize,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            dispositivo: Dispositivo::Cpu,
            threads: 0,
        }
    }
}

/// Saída crua de um modelo: forma e valores da primeira saída.
#[derive(Debug, Clone, PartialEq)]
pub struct Saida {
    pub forma: Vec<i64>,
    pub dados: Vec<f32>,
}

enum Motor {
    Cpu(Rede),
    Auto(Auto),
}

/// Um modelo carregado: só na CPU, ou na placa com a CPU de reserva.
pub struct Sessao(Motor);

impl Sessao {
    pub fn nova(qual: Qual, dispositivo: Dispositivo) -> Res<Sessao> {
        Ok(Sessao(match dispositivo {
            Dispositivo::Cpu => Motor::Cpu(Rede::nova(qual, koma_motor::cpu()).map_err(erro)?),
            Dispositivo::WebGpu => {
                ligar_placa();
                Motor::Auto(Auto::novo(qual).map_err(erro)?)
            }
        }))
    }

    /// Roda o modelo numa entrada e devolve a saída.
    pub fn rodar(&self, e: Entrada) -> Res<Saida> {
        let r = match &self.0 {
            Motor::Cpu(r) => r.rodar(e.forma, e.dados),
            Motor::Auto(a) => a.rodar(e.forma, e.dados),
        };
        let (forma, dados) = r.map_err(erro)?;
        Ok(Saida {
            forma: forma.into_iter().map(|n| n as i64).collect(),
            dados,
        })
    }
}

/// As sessões da leitura e os dicionários dos reconhecedores.
pub struct Sessoes {
    /// Balões, texto e linhas da página (o modelo próprio do KOMA).
    pub pagina: Sessao,
    pub rec: Sessao,
    pub latino: Option<Sessao>,
    pub coreano: Option<Sessao>,
    pub det: Option<Sessao>,
    pub dic: Dicionarios,
}

/// Dicionários de cada reconhecedor (vazio quando o modelo não existe).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dicionarios {
    pub rec: Vec<String>,
    pub latino: Vec<String>,
    pub coreano: Vec<String>,
}

/// `readPaddleDict`: o arquivo em UTF-8 (bytes ruins viram U+FFFD, como no Node).
fn ler_dic(caminho: &Path) -> Res<Vec<String>> {
    let bytes = std::fs::read(caminho).map_err(erro)?;
    Ok(ler_dicionario(&String::from_utf8_lossy(&bytes)))
}

impl Sessoes {
    /// `NodeOcrRuntime.create`: os modelos vêm dentro do programa; os leitores latino e coreano
    /// entram quando o dicionário deles existe.
    pub fn criar(m: &Modelos, config: Config) -> Res<Sessoes> {
        recursos::exigir_modelo(&m.rec_dict, "PP-OCR dictionary")?;
        let d = config.dispositivo;
        // Os leitores de linha ficam na CPU mesmo no Máximo: são pequenos, e na placa cada linha
        // espera a vez (um trabalho por vez); na CPU várias páginas leem ao mesmo tempo enquanto
        // a placa faz a página e as caixas (18 ms por linha na fila da placa contra 11 ms com 6
        // linhas na CPU, medido numa RTX 3070 com i7-11800H).
        let linhas = Dispositivo::Cpu;
        let mut dic = Dicionarios::default();
        let pagina = Sessao::nova(Qual::Pagina, d)?;
        let rec = Sessao::nova(Qual::Rec, linhas)?;
        dic.rec = ler_dic(&m.rec_dict)?;
        let latino = if m.tem_latino() {
            let s = Sessao::nova(Qual::Latino, linhas)?;
            dic.latino = ler_dic(&m.latin_dict)?;
            Some(s)
        } else {
            None
        };
        let coreano = if m.tem_coreano() {
            let s = Sessao::nova(Qual::Coreano, linhas)?;
            dic.coreano = ler_dic(&m.korean_dict)?;
            Some(s)
        } else {
            None
        };
        Ok(Sessoes {
            pagina,
            rec,
            latino,
            coreano,
            det: Some(Sessao::nova(Qual::Det, d)?),
            dic,
        })
    }
}

/// `getRuntime`: cria com a configuração; se a placa de vídeo falhar, avisa e cria na CPU. Devolve
/// as sessões e o dispositivo que ficou valendo.
pub fn criar_com_volta(m: &Modelos, config: Config) -> (Res<Sessoes>, Config) {
    match Sessoes::criar(m, config) {
        Err(_) if config.dispositivo == Dispositivo::WebGpu => {
            eprintln!("[KOMA] Placa de vídeo indisponível para o OCR; usando a CPU");
            let cpu = Config {
                dispositivo: Dispositivo::Cpu,
                ..config
            };
            (Sessoes::criar(m, cpu), cpu)
        }
        r => (r, config),
    }
}

// ---------- Liberação com a fila parada (§15.3) ----------

type Manter = Arc<dyn Fn() -> bool + Send + Sync>;

/// O que a `Ociosa` guarda.
enum Valor<T> {
    Vazio,
    /// Um pedido está criando, sem a trava do estado; os outros esperam no `sinal`.
    Carregando,
    Pronto(Arc<T>),
}

struct Estado<T> {
    valor: Valor<T>,
    pendentes: usize,
    prazo: Option<Instant>,
    /// Muda a cada carga e a cada liberação: um prazo de uma carga antiga não solta a nova, e uma
    /// carga que começou antes de `soltar` não fica guardada.
    geracao: u64,
    vigia: bool,
    fechada: bool,
    manter: Option<Manter>,
}

struct Comum<T> {
    estado: Mutex<Estado<T>>,
    sinal: Condvar,
    rotulo: &'static str,
    /// Tempo parado até soltar; zero desliga.
    ocioso: Duration,
}

impl<T> Comum<T> {
    fn travar(&self) -> MutexGuard<'_, Estado<T>> {
        self.estado.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Guarda os modelos e os solta depois de um tempo sem nenhum pedido em andamento, a menos que
/// `manter` diga que a fila ainda tem trabalho (ou falhe). A carga roda sem a trava do estado:
/// nada além de outro pedido espera por ela.
pub struct Ociosa<T: Send + Sync + 'static> {
    comum: Arc<Comum<T>>,
}

/// Um pedido em andamento: enquanto existir, os modelos não são soltos.
pub struct Uso<T: Send + Sync + 'static> {
    valor: Arc<T>,
    comum: Arc<Comum<T>>,
}

impl<T: Send + Sync + 'static> std::ops::Deref for Uso<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.valor
    }
}

impl<T: Send + Sync + 'static> Drop for Uso<T> {
    fn drop(&mut self) {
        let mut e = self.comum.travar();
        e.pendentes -= 1;
        if e.pendentes == 0 {
            armar(&self.comum, &mut e);
        }
    }
}

/// Uma carga em curso. Ao sair (também por erro ou pânico de `criar`) guarda o valor, se houver e
/// se ninguém soltou no meio, ou volta ao vazio; e acorda quem espera. Com valor, já conta o `Uso`
/// que o pedido vai receber, na mesma trava.
struct Carga<'a, T> {
    comum: &'a Comum<T>,
    geracao: u64,
    valor: Option<Arc<T>>,
}

impl<T> Drop for Carga<'_, T> {
    fn drop(&mut self) {
        let mut e = self.comum.travar();
        if self.valor.is_some() {
            e.pendentes += 1;
        }
        if matches!(e.valor, Valor::Carregando) {
            e.valor = match self.valor.take() {
                Some(v) if e.geracao == self.geracao => Valor::Pronto(v),
                _ => Valor::Vazio,
            };
        }
        self.comum.sinal.notify_all();
    }
}

/// `armIdle`: (re)arma o prazo; 0 desliga.
fn armar<T: Send + Sync + 'static>(comum: &Arc<Comum<T>>, e: &mut Estado<T>) {
    let pronto = matches!(e.valor, Valor::Pronto(_));
    e.prazo = (pronto && !comum.ocioso.is_zero()).then(|| Instant::now() + comum.ocioso);
    if e.prazo.is_some() && !e.vigia {
        e.vigia = true;
        let comum = Arc::clone(comum);
        std::thread::spawn(move || vigiar(&comum));
    } else {
        comum.sinal.notify_all();
    }
}

/// A thread do prazo: dorme até ele e então solta os modelos (ou rearma).
fn vigiar<T: Send + Sync + 'static>(comum: &Arc<Comum<T>>) {
    let mut e = comum.travar();
    loop {
        let Some(prazo) = e.prazo.filter(|_| !e.fechada) else {
            e.vigia = false;
            return;
        };
        let agora = Instant::now();
        if agora < prazo {
            e = comum
                .sinal
                .wait_timeout(e, prazo - agora)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            continue;
        }
        e.prazo = None;
        let (geracao, manter) = (e.geracao, e.manter.clone());
        drop(e);
        // `keep()` que falha conta como fila ocupada.
        let ocupada =
            manter.is_some_and(|f| catch_unwind(AssertUnwindSafe(|| f())).unwrap_or(true));
        e = comum.travar();
        if e.geracao != geracao || e.prazo.is_some() || !matches!(e.valor, Valor::Pronto(_)) {
            continue;
        }
        if e.pendentes > 0 || ocupada {
            armar(comum, &mut e);
            continue;
        }
        let solto = std::mem::replace(&mut e.valor, Valor::Vazio);
        e.geracao += 1;
        drop(e);
        drop(solto);
        eprintln!(
            "[KOMA] Modelos liberados da memória (fila parada) {{ worker: '{}' }}",
            comum.rotulo
        );
        e = comum.travar();
    }
}

impl<T: Send + Sync + 'static> Ociosa<T> {
    /// `rotulo` vai no log da liberação (`leitura` ou `desenho`); `ocioso` é o tempo parado até
    /// soltar (`KOMA_ML_IDLE_MS`), e zero desliga.
    pub fn new(rotulo: &'static str, ocioso: Duration) -> Self {
        let estado = Estado {
            valor: Valor::Vazio,
            pendentes: 0,
            prazo: None,
            geracao: 0,
            vigia: false,
            fechada: false,
            manter: None,
        };
        Ociosa {
            comum: Arc::new(Comum {
                estado: Mutex::new(estado),
                sinal: Condvar::new(),
                rotulo,
                ocioso,
            }),
        }
    }

    /// `keepMlWhile`: a fila diz se ainda há capítulo em preparo ou desenho.
    pub fn manter_enquanto(&self, manter: Option<Manter>) {
        self.comum.travar().manter = manter;
    }

    /// Um pedido: usa o que está carregado ou carrega com `criar`. Quem chega durante a carga
    /// espera por ela. Uma carga que falha não fica guardada: o próximo pedido tenta de novo.
    pub fn usar(&self, criar: impl FnOnce() -> Res<T>) -> Res<Uso<T>> {
        let mut e = self.comum.travar();
        // Todo pedido desarma o prazo.
        e.prazo = None;
        loop {
            match &e.valor {
                Valor::Pronto(v) => {
                    let valor = Arc::clone(v);
                    e.pendentes += 1;
                    return Ok(Uso {
                        valor,
                        comum: Arc::clone(&self.comum),
                    });
                }
                Valor::Carregando => {
                    e = self
                        .comum
                        .sinal
                        .wait(e)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                Valor::Vazio => break,
            }
        }
        e.valor = Valor::Carregando;
        e.geracao += 1;
        let mut carga = Carga {
            comum: &self.comum,
            geracao: e.geracao,
            valor: None,
        };
        drop(e);
        // Erro ou pânico aqui: `carga` cai sem valor e devolve o estado ao vazio.
        let valor = Arc::new(criar()?);
        carga.valor = Some(Arc::clone(&valor));
        drop(carga);
        Ok(Uso {
            valor,
            comum: Arc::clone(&self.comum),
        })
    }

    /// Solta já (troca de configuração). Pedidos em andamento terminam com o que já têm; uma carga
    /// em curso termina, mas não fica guardada.
    pub fn soltar(&self) {
        let solto = {
            let mut e = self.comum.travar();
            e.prazo = None;
            e.geracao += 1;
            self.comum.sinal.notify_all();
            if matches!(e.valor, Valor::Pronto(_)) {
                std::mem::replace(&mut e.valor, Valor::Vazio)
            } else {
                Valor::Vazio
            }
        };
        drop(solto);
    }

    /// Os modelos estão na memória?
    pub fn carregada(&self) -> bool {
        matches!(self.comum.travar().valor, Valor::Pronto(_))
    }
}

impl<T: Send + Sync + 'static> Drop for Ociosa<T> {
    fn drop(&mut self) {
        let mut e = self.comum.travar();
        e.fechada = true;
        e.prazo = None;
        self.comum.sinal.notify_all();
    }
}

/// A configuração pedida e a que ficou valendo (a CPU depois da volta).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Configs {
    pedida: Config,
    valendo: Config,
}

/// O OCR inteiro: configuração, sessões e liberação. Sessões compartilhadas por todas as threads.
pub struct Leitura {
    config: Mutex<Configs>,
    sessoes: Ociosa<Sessoes>,
}

impl Default for Leitura {
    fn default() -> Self {
        let c = Config::default();
        Leitura {
            config: Mutex::new(Configs {
                pedida: c,
                valendo: c,
            }),
            sessoes: Ociosa::new("leitura", Duration::from_millis(recursos::ocioso_ms())),
        }
    }
}

impl Leitura {
    fn configs(&self) -> MutexGuard<'_, Configs> {
        self.config.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `configureOcr`: só derruba as sessões quando a configuração pedida mudou. Pedir a placa de
    /// novo depois da volta para a CPU não é mudança. Devolve se mudou.
    pub fn configurar(&self, nova: Config) -> bool {
        let mudou = {
            let mut c = self.configs();
            let mudou = c.pedida != nova;
            if mudou {
                *c = Configs {
                    pedida: nova,
                    valendo: nova,
                };
            }
            mudou
        };
        // Fora da trava da configuração, que a carga das sessões também toma.
        if mudou {
            self.sessoes.soltar();
        }
        mudou
    }

    /// A configuração em uso (vira CPU depois da volta).
    pub fn config(&self) -> Config {
        self.configs().valendo
    }

    pub fn manter_enquanto(&self, manter: Option<Manter>) {
        self.sessoes.manter_enquanto(manter);
    }

    pub fn carregada(&self) -> bool {
        self.sessoes.carregada()
    }

    /// As sessões para um pedido, criando-as se preciso.
    pub fn sessoes(&self) -> Res<Uso<Sessoes>> {
        self.sessoes_com(criar_com_volta)
    }

    /// `sessoes` com a criação trocável (os testes usam uma falsa, sem modelos).
    fn sessoes_com(
        &self,
        criar: impl FnOnce(&Modelos, Config) -> (Res<Sessoes>, Config),
    ) -> Res<Uso<Sessoes>> {
        self.sessoes.usar(|| {
            let antes = *self.configs();
            // Depois da volta, as cargas seguintes já vão direto para a CPU, como na versão anterior do KOMA.
            let (r, valendo) = criar(&Modelos::do_ambiente(), antes.valendo);
            let mut c = self.configs();
            // Uma troca no meio da carga já decidiu o que vale.
            if *c == antes {
                c.valendo = valendo;
            }
            r
        })
    }
}

// ---------- Sonda da placa de vídeo (§16.1) ----------

/// `GPU_MAX_DRIFT`.
pub const DESVIO_MAXIMO: f64 = 0.05;

/// `outputDrift`: maior diferença relativa à escala da saída da CPU; infinito quando os tamanhos
/// diferem ou a placa dá NaN.
pub fn desvio_saida(cpu: &[f32], gpu: &[f32]) -> f64 {
    if cpu.len() != gpu.len() {
        return f64::INFINITY;
    }
    let (mut escala, mut maior) = (0f64, 0f64);
    for (&c, &g) in cpu.iter().zip(gpu) {
        let delta = (f64::from(c) - f64::from(g)).abs();
        if delta.is_nan() {
            return f64::INFINITY;
        }
        maior = maior.max(delta);
        // `Math.max` deixa um NaN da CPU passar adiante.
        escala = if c.is_nan() {
            f64::NAN
        } else {
            escala.max(f64::from(c).abs())
        };
    }
    maior
        / if escala.is_nan() {
            f64::NAN
        } else {
            escala.max(1e-6)
        }
}

/// `gpuFaster`: sem tempo da CPU, a placa vale; senão ela precisa levar até 60% do tempo.
pub fn gpu_mais_rapida(gpu_ms: f64, cpu_ms: Option<f64>) -> bool {
    cpu_ms.is_none_or(|c| gpu_ms <= c * 0.6)
}

/// `measure`: carrega, roda uma vez no padrão, mede `vezes` rodadas e solta o modelo.
fn medir(qual: Qual, forma: [usize; 4], placa: bool, vezes: u32) -> Res<(Vec<f32>, f64)> {
    if placa && !koma_motor::tem_placa() {
        return Err(erro("nenhuma placa de vídeo com Vulkan".to_owned()));
    }
    let dispositivo = if placa {
        // O cache dos kernels precisa estar ligado antes de a placa abrir.
        ligar_placa();
        koma_motor::placa()
    } else {
        koma_motor::cpu()
    };
    let r = Rede::nova(qual, dispositivo).map_err(erro)?;
    let forma_i = forma.map(|n| n as i64);
    let dados = padrao_sonda(forma);
    let saida = r.rodar(forma_i, dados.clone()).map_err(erro)?.1;
    let inicio = Instant::now();
    for _ in 0..vezes {
        r.rodar(forma_i, dados.clone()).map_err(erro)?;
    }
    let ms = if vezes > 0 {
        inicio.elapsed().as_secs_f64() * 1e3 / f64::from(vezes)
    } else {
        0.0
    };
    Ok((saida, ms))
}

/// `probeGpu`: a placa precisa abrir, ser rápida e dar o mesmo resultado que a CPU no modelo da
/// página (um bloco 1024×1024) e no das caixas. Nunca falha.
pub fn sondar_gpu() -> SondaGpu {
    let lado = super::mapa::LADO;
    let forma_pagina = [1, 3, lado, lado];
    let Ok(gpu) = medir(Qual::Pagina, forma_pagina, true, 2) else {
        return SondaGpu::default();
    };
    let cpu = medir(Qual::Pagina, forma_pagina, false, 2).ok();
    let mut r = SondaGpu {
        ms: Some(arredondar_js(gpu.1)),
        cpu_ms: cpu.as_ref().map(|c| arredondar_js(c.1)),
        conferida: true,
        ..SondaGpu::default()
    };
    // Modelo, saída na CPU e saída na placa.
    type Conferencia = (Qual, Option<Vec<f32>>, Option<Vec<f32>>);
    let mut conferir: Vec<Conferencia> =
        vec![(Qual::Pagina, cpu.as_ref().map(|c| c.0.clone()), Some(gpu.0))];
    // Os leitores de linha rodam sempre na CPU (`Sessoes::criar`): na placa só vão a página e
    // as caixas, e é só delas que a conferência precisa.
    let forma_caixas = [1, 3, 960, 640];
    let na_cpu = medir(Qual::Det, forma_caixas, false, 0).ok().map(|s| s.0);
    let na_gpu = medir(Qual::Det, forma_caixas, true, 0).ok().map(|s| s.0);
    conferir.push((Qual::Det, na_cpu, na_gpu));
    let mut desvio = 0f64;
    for (qual, na_cpu, na_gpu) in &conferir {
        let Some(na_cpu) = na_cpu else { continue };
        let valor = na_gpu
            .as_ref()
            .map_or(f64::INFINITY, |g| desvio_saida(na_cpu, g));
        if valor > desvio {
            desvio = valor;
        }
        // `gpuAccurate`: NaN passa (comparação falsa), como no JavaScript.
        if valor > DESVIO_MAXIMO {
            r.wrong = Some(qual.nome().to_owned());
            break;
        }
    }
    r.drift = desvio
        .is_finite()
        .then(|| arredondar_js(desvio * 1e6) / 1e6);
    r.available = r.wrong.is_none() && gpu_mais_rapida(gpu.1, cpu.map(|c| c.1));
    r
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[test]
    fn desvio_e_velocidade() {
        assert_eq!(desvio_saida(&[1.0, -2.0], &[1.0, -2.0]), 0.0);
        assert_eq!(desvio_saida(&[1.0, -2.0], &[1.5, -2.0]), 0.25);
        assert_eq!(desvio_saida(&[1.0], &[1.0, 2.0]), f64::INFINITY);
        assert_eq!(desvio_saida(&[1.0], &[f32::NAN]), f64::INFINITY);
        assert_eq!(desvio_saida(&[0.0], &[1e-7]), (1e-7f32 as f64) / 1e-6);
        assert!(gpu_mais_rapida(60.0, Some(100.0)));
        assert!(!gpu_mais_rapida(61.0, Some(100.0)));
        assert!(gpu_mais_rapida(1e9, None));
    }

    /// Prazo de 0,1 s, passado direto (sem mexer no ambiente).
    #[test]
    fn ociosa_solta_e_respeita_a_fila() {
        let criadas = Arc::new(AtomicUsize::new(0));
        let o: Ociosa<usize> = Ociosa::new("teste", Duration::from_millis(100));
        let criar = || {
            let c = Arc::clone(&criadas);
            move || Ok(c.fetch_add(1, Ordering::SeqCst))
        };
        {
            let u = o.usar(criar()).unwrap();
            assert_eq!(*u, 0);
            std::thread::sleep(Duration::from_millis(250));
            // Pedido em andamento: nada é solto.
            assert!(o.carregada());
        }
        std::thread::sleep(Duration::from_millis(400));
        assert!(!o.carregada());

        // Fila ocupada mantém; quando ela esvazia, solta.
        let ocupada = Arc::new(AtomicBool::new(true));
        let f = Arc::clone(&ocupada);
        o.manter_enquanto(Some(Arc::new(move || f.load(Ordering::SeqCst))));
        drop(o.usar(criar()).unwrap());
        std::thread::sleep(Duration::from_millis(350));
        assert!(o.carregada());
        ocupada.store(false, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(400));
        assert!(!o.carregada());

        // `keep` que entra em pânico conta como ocupada.
        o.manter_enquanto(Some(Arc::new(|| panic!("fila quebrou"))));
        drop(o.usar(criar()).unwrap());
        std::thread::sleep(Duration::from_millis(350));
        assert!(o.carregada());
        o.manter_enquanto(None);

        // Erro de criação não fica guardado: o próximo pedido tenta de novo.
        o.soltar();
        assert_eq!(
            o.usar(|| Err(ErroLeitura("falhou".into())))
                .err()
                .unwrap()
                .0,
            "falhou"
        );
        assert!(!o.carregada());
        assert_eq!(*o.usar(criar()).unwrap(), 3);
        // Pânico na criação também volta ao vazio.
        o.soltar();
        let p = catch_unwind(AssertUnwindSafe(|| {
            o.usar(|| -> Res<usize> { panic!("criação quebrou") })
        }));
        assert!(p.is_err());
        assert!(!o.carregada());
        assert_eq!(*o.usar(criar()).unwrap(), 4);
    }

    fn cpu(threads: usize) -> Config {
        Config {
            dispositivo: Dispositivo::Cpu,
            threads,
        }
    }

    fn webgpu() -> Config {
        Config {
            dispositivo: Dispositivo::WebGpu,
            threads: 1,
        }
    }

    /// Uma carga lenta não prende quem troca a configuração nem quem pergunta se está carregado.
    #[test]
    fn configurar_durante_carga_lenta_nao_trava() {
        let l = Arc::new(Leitura::default());
        let (comecou, esperar) = std::sync::mpsc::channel();
        let carga = {
            let l = Arc::clone(&l);
            std::thread::spawn(move || {
                l.sessoes_com(|_, _| {
                    comecou.send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(300));
                    // A carga real lê a configuração no meio.
                    let _ = l.config();
                    (Err(ErroLeitura("falsa".into())), cpu(1))
                })
                .err()
                .map(|e| e.0)
            })
        };
        esperar.recv().unwrap();
        let (fim, pronto) = std::sync::mpsc::channel();
        {
            let l = Arc::clone(&l);
            std::thread::spawn(move || {
                let mudou = l.configurar(cpu(3));
                let carregada = l.carregada();
                fim.send((mudou, carregada)).unwrap();
            });
        }
        let (mudou, carregada) = pronto
            .recv_timeout(Duration::from_millis(150))
            .expect("configurar travou durante a carga");
        assert!(mudou && !carregada);
        assert_eq!(carga.join().unwrap().as_deref(), Some("falsa"));
        // A troca no meio vence: a volta da carga antiga não sobrescreve.
        assert_eq!(l.config(), cpu(3));
        assert!(!l.carregada());
    }

    /// Pedida a placa e valendo a CPU: pedir a placa de novo não é mudança.
    #[test]
    fn volta_para_cpu_nao_conta_como_troca() {
        let l = Leitura::default();
        assert!(l.configurar(webgpu()));
        let r = l.sessoes_com(|_, c| {
            assert_eq!(c, webgpu());
            (Err(ErroLeitura("falsa".into())), cpu(1))
        });
        assert!(r.is_err());
        assert_eq!(l.config(), cpu(1));
        assert!(!l.configurar(webgpu()));
        assert_eq!(l.config(), cpu(1));
        // A próxima carga já parte da CPU.
        let _ = l.sessoes_com(|_, c| {
            assert_eq!(c, cpu(1));
            (Err(ErroLeitura("falsa".into())), c)
        });
        assert!(l.configurar(cpu(2)));
        assert_eq!(l.config(), cpu(2));
    }

    fn modelos() -> Option<Modelos> {
        let m = Modelos::do_ambiente();
        let ok = m.rec_dict.exists();
        if !ok {
            eprintln!("pulado: dicionários ausentes");
        }
        ok.then_some(m)
    }

    #[test]
    fn sessoes_na_cpu() {
        let Some(m) = modelos() else { return };
        let s = Sessoes::criar(
            &m,
            Config {
                dispositivo: Dispositivo::Cpu,
                threads: 1,
            },
        )
        .unwrap();
        let forma = [1, 3, 48, 64];
        let saida = s
            .rec
            .rodar(Entrada {
                forma: forma.map(|n| n as i64),
                dados: padrao_sonda(forma),
            })
            .unwrap();
        assert_eq!(saida.forma.len(), 3);
        assert_eq!(saida.forma[2], 18385);
    }

    #[test]
    #[ignore = "precisa do despejo da referência e dos dicionários"]
    fn saidas_iguais_a_referencia() {
        use crate::leitura::tensores::paridade::{Caso, comparar, f32s, indice, linha};
        let (Some(m), Some(indice)) = (modelos(), indice()) else {
            return;
        };
        // As mesmas opções do despejo: CPU, 4 threads (resolveIntraOpThreads numa máquina de 16).
        let s = Sessoes::criar(
            &m,
            Config {
                dispositivo: Dispositivo::Cpu,
                threads: 4,
            },
        )
        .unwrap();
        let saidas = &indice["saidas"];
        let mut falhas = Vec::new();
        println!("| caso | modelo | resultado | maior diferença |");
        for c in indice["casos"].as_array().unwrap() {
            let caso = Caso::de(c);
            for (item, entrada, arquivo) in caso.tensores(c) {
                // O tensor da referência, não o nosso: aqui se confere o runtime, e os pixels
                // (de outra biblioteca) já têm o teste de tolerância em `tensores`.
                let entrada = Entrada {
                    forma: entrada.forma,
                    dados: f32s(&arquivo),
                };
                let modelos: Vec<(&str, &Sessao)> = match item.as_str() {
                    "dbnet" => vec![("det", s.det.as_ref().unwrap())],
                    _ => vec![
                        ("rec", &s.rec),
                        ("latino", s.latino.as_ref().unwrap()),
                        ("coreano", s.coreano.as_ref().unwrap()),
                    ],
                };
                for (modelo, sessao) in modelos {
                    let r = &saidas[format!("{modelo}:{arquivo}")];
                    let saida = sessao.rodar(entrada.clone()).unwrap();
                    let forma: Vec<i64> = r["forma"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|v| v.as_i64().unwrap())
                        .collect();
                    let resultado = if saida.forma == forma {
                        comparar(&saida.dados, &f32s(r["arquivo"].as_str().unwrap()))
                    } else {
                        (false, f64::INFINITY)
                    };
                    linha(
                        &mut falhas,
                        &caso.nome,
                        &format!("{modelo} ({item})"),
                        resultado,
                    );
                }
            }
        }
        assert!(falhas.is_empty(), "{falhas:#?}");
    }

    #[test]
    #[ignore = "abre a placa de vídeo; rodar à mão"]
    fn sonda_da_placa() {
        if modelos().is_none() {
            return;
        }
        println!("{}", sondar_gpu().json());
    }
}
