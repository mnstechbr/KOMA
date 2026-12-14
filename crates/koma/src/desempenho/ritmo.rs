//! Limite de uso (`spec-reading.md` §17): o tempo em que leitura ou desenho rodam (somados como
//! um trabalho só) é seguido de uma pausa geral proporcional, e a guarda de temperatura passa a
//! metade do ritmo e metade das vagas quando o computador esquenta. Primitivas bloqueantes:
//! quem chama roda numa thread e espera aqui.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::arredondar_js;
use crate::biblioteca::numero;

pub struct LimitesDeCalor {
    pub cpu: f64,
    pub gpu: f64,
    pub margem: f64,
}

/// CPU a partir de 95 °C ou placa a partir de 93 °C; volta ao normal 5 graus abaixo. Placas de
/// notebook passam dos 90 °C em jogo, e a própria placa se segura perto disso: o KOMA só freia antes
/// do limite dela.
pub const LIMITES_DE_CALOR: LimitesDeCalor = LimitesDeCalor {
    cpu: 95.0,
    gpu: 93.0,
    margem: 5.0,
};
const FATIA_QUENTE: f64 = 0.5;
const LER_A_CADA_MS: f64 = 5000.0;
const DESCANSO_MAXIMO_MS: f64 = 60000.0;
const PAUSA_MINIMA_MS: f64 = 250.0;

/// Temperatura mais alta do processador e da placa (°C); `None` quando não há leitura.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Temperaturas {
    pub cpu: Option<f64>,
    pub gpu: Option<f64>,
}

impl Temperaturas {
    pub fn json(&self) -> Value {
        let n = |v: Option<f64>| v.map_or(Value::Null, numero);
        json!({ "cpu": n(self.cpu), "gpu": n(self.gpu) })
    }
}

/// `nextHot`: esquenta no limite e só esfria `margem` graus abaixo dele.
pub fn proximo_quente(quente: bool, t: &Temperaturas) -> bool {
    let l = &LIMITES_DE_CALOR;
    let acima = |v: Option<f64>, max: f64| v.is_some_and(|v| v >= max);
    let frio = |v: Option<f64>, max: f64| v.is_none_or(|v| v <= max - l.margem);
    if !quente {
        return acima(t.cpu, l.cpu) || acima(t.gpu, l.gpu);
    }
    !(frio(t.cpu, l.cpu) && frio(t.gpu, l.gpu))
}

/// `restMs`: descanso para um trabalho de `ms` ocupar só `fatia` do tempo.
pub fn descanso_ms(ms: f64, fatia: f64) -> f64 {
    if fatia >= 1.0 || ms <= 0.0 {
        return 0.0;
    }
    DESCANSO_MAXIMO_MS.min(arredondar_js(ms * (1.0 - fatia) / fatia.max(0.05)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tipo {
    Ocr,
    Render,
}

/// Leitura dos sensores; o argumento diz se a placa de vídeo conta.
pub type Leitor = Arc<dyn Fn(bool) -> Result<Temperaturas, String> + Send + Sync>;

/// O que mudar (`configureUsage`); `None` mantém.
#[derive(Default)]
pub struct Ajustes {
    pub uso: Option<f64>,
    pub guarda: Option<bool>,
    pub gpu: Option<bool>,
    pub vagas_ocr: Option<u32>,
    pub vagas_render: Option<u32>,
    pub leitor: Option<Leitor>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EstadoUso {
    pub uso: f64,
    pub guarda: bool,
    pub hot: bool,
    pub temps: Temperaturas,
}

struct Estado {
    uso: f64,
    guarda: bool,
    gpu: bool,
    quente: bool,
    temps: Temperaturas,
    lido_em: f64,
    lendo: bool,
    leitor: Leitor,
    // Tempo ocupado desde a última pausa (união dos intervalos), fim do último trabalho,
    // pausa devida (começa quando nada estiver rodando) e fim da pausa em curso.
    ocupado: f64,
    ultimo_fim: f64,
    divida: f64,
    ate: f64,
    vagas: [u32; 2],
    rodando: [u32; 2],
}

impl Estado {
    fn teto(&self, k: usize) -> u32 {
        if self.guarda && self.quente {
            self.vagas[k].div_ceil(2).max(1)
        } else {
            u32::MAX
        }
    }

    fn fatia(&self) -> f64 {
        let manual = self.uso / 100.0;
        if self.guarda && self.quente {
            manual.min(FATIA_QUENTE)
        } else {
            manual
        }
    }

    /// `setHot`; devolve se mudou (quem chama acorda a fila).
    fn definir_quente(&mut self, quente: bool) -> bool {
        if quente == self.quente {
            return false;
        }
        self.quente = quente;
        let texto = if quente {
            "Computador quente: preparação desacelerada"
        } else {
            "Temperatura normal: preparação no ritmo normal"
        };
        eprintln!("[KOMA] {texto} {}", self.temps.json());
        true
    }
}

struct Interno {
    estado: Mutex<Estado>,
    fila: Condvar,
    base: Instant,
}

#[derive(Clone)]
pub struct Ritmo(Arc<Interno>);

fn agora_epoca() -> f64 {
    crate::banco::agora_ms() as f64
}

impl Ritmo {
    /// Uso 100%, guarda ligada, uma vaga de cada, sensores do sistema.
    pub fn novo(leitor: Leitor) -> Self {
        Ritmo(Arc::new(Interno {
            estado: Mutex::new(Estado {
                uso: 100.0,
                guarda: true,
                gpu: false,
                quente: false,
                temps: Temperaturas::default(),
                lido_em: 0.0,
                lendo: false,
                leitor,
                ocupado: 0.0,
                ultimo_fim: 0.0,
                divida: 0.0,
                ate: 0.0,
                vagas: [1, 1],
                rodando: [0, 0],
            }),
            fila: Condvar::new(),
            base: Instant::now(),
        }))
    }

    fn trava(&self) -> MutexGuard<'_, Estado> {
        self.0.estado.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Relógio monotônico em ms (o `performance.now()`).
    fn agora(&self) -> f64 {
        self.0.base.elapsed().as_secs_f64() * 1000.0
    }

    pub fn configurar(&self, a: Ajustes) {
        let mut g = self.trava();
        if let Some(u) = a.uso {
            g.uso = u;
        }
        if let Some(v) = a.guarda {
            g.guarda = v;
        }
        if let Some(v) = a.gpu {
            g.gpu = v;
        }
        if let Some(v) = a.vagas_ocr {
            g.vagas[0] = v;
        }
        if let Some(v) = a.vagas_render {
            g.vagas[1] = v;
        }
        if let Some(l) = a.leitor {
            g.leitor = l;
            g.lido_em = 0.0;
        }
        if !g.guarda {
            g.definir_quente(false);
        }
        drop(g);
        self.0.fila.notify_all();
    }

    /// `usageShare`: parte do tempo em que o KOMA pode trabalhar agora (1 = sem descanso).
    pub fn fatia_de_uso(&self) -> f64 {
        self.trava().fatia()
    }

    /// `usageState`.
    pub fn estado_uso(&self) -> EstadoUso {
        let g = self.trava();
        EstadoUso {
            uso: g.uso,
            guarda: g.guarda,
            hot: g.guarda && g.quente,
            temps: g.temps,
        }
    }

    /// `refreshHeat`: lê os sensores numa thread se a última leitura tiver 5 s ou mais.
    /// Devolve a thread da leitura (os testes esperam por ela).
    pub fn atualizar_calor(&self, agora_ms: f64) -> Option<JoinHandle<()>> {
        let mut g = self.trava();
        if !g.guarda || g.lendo || agora_ms - g.lido_em < LER_A_CADA_MS {
            return None;
        }
        g.lido_em = agora_ms;
        g.lendo = true;
        let (leitor, gpu) = (g.leitor.clone(), g.gpu);
        drop(g);
        let r = self.clone();
        Some(thread::spawn(move || {
            let lido = catch_unwind(AssertUnwindSafe(|| leitor(gpu)));
            let mut g = r.trava();
            let mudou = match lido {
                Ok(Ok(t)) => {
                    g.temps = t;
                    let q = proximo_quente(g.quente, &t);
                    g.definir_quente(q)
                }
                _ => false,
            };
            g.lendo = false;
            drop(g);
            if mudou {
                r.0.fila.notify_all();
            }
        }))
    }

    /// `paced`: espera a pausa geral e uma vaga (menos vagas com o computador quente), roda o
    /// trabalho e marca a pausa proporcional ao tempo ocupado.
    pub fn paced<T>(&self, tipo: Tipo, trabalho: impl FnOnce() -> T) -> T {
        let k = tipo as usize;
        let mut g = self.trava();
        loop {
            let espera = g.ate - self.agora();
            if espera > 0.0 {
                g = self
                    .0
                    .fila
                    .wait_timeout(g, Duration::from_secs_f64(espera / 1000.0))
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            } else if g.divida > 0.0 || g.rodando[k] >= g.teto(k) {
                g = self.0.fila.wait(g).unwrap_or_else(|e| e.into_inner());
            } else {
                break;
            }
        }
        g.rodando[k] += 1;
        drop(g);
        let _fim = Fim {
            ritmo: self,
            k,
            inicio: self.agora(),
        };
        trabalho()
    }
}

/// O `finally` do `paced`: roda também se o trabalho entrar em pânico.
struct Fim<'a> {
    ritmo: &'a Ritmo,
    k: usize,
    inicio: f64,
}

impl Drop for Fim<'_> {
    fn drop(&mut self) {
        let r = self.ritmo;
        let fim = r.agora();
        let mut g = r.trava();
        g.ocupado += (fim - self.inicio.max(g.ultimo_fim)).max(0.0);
        g.ultimo_fim = g.ultimo_fim.max(fim);
        let fatia = g.fatia();
        let descanso = descanso_ms(g.ocupado, fatia);
        if fatia >= 1.0 {
            g.ocupado = 0.0;
        } else if descanso >= PAUSA_MINIMA_MS {
            g.divida += descanso;
            g.ocupado = 0.0;
        }
        g.rodando[self.k] -= 1;
        if g.divida > 0.0 && g.rodando[0] + g.rodando[1] == 0 {
            g.ate = r.agora() + g.divida;
            g.divida = 0.0;
        }
        drop(g);
        r.0.fila.notify_all();
        drop(r.atualizar_calor(agora_epoca()));
    }
}

/// O ritmo do processo, lendo os sensores do sistema.
pub fn ritmo() -> &'static Ritmo {
    static R: LazyLock<Ritmo> =
        LazyLock::new(|| Ritmo::novo(Arc::new(|gpu| Ok(super::temperatura::ler_do_sistema(gpu)))));
    &R
}

/// Vagas de OCR entre as filas (`withOcrSlot`); o número vem do perfil.
pub struct VagasOcr {
    estado: Mutex<(u32, u32)>,
    fila: Condvar,
}

impl Default for VagasOcr {
    fn default() -> Self {
        VagasOcr {
            estado: Mutex::new((0, 4)),
            fila: Condvar::new(),
        }
    }
}

pub static VAGAS_OCR: LazyLock<VagasOcr> = LazyLock::new(VagasOcr::default);

impl VagasOcr {
    fn trava(&self) -> MutexGuard<'_, (u32, u32)> {
        self.estado.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Quantas leituras podem rodar juntas agora.
    pub fn vagas(&self) -> u32 {
        self.trava().1
    }

    /// Vagas novas liberam quem esperava.
    pub fn definir(&self, vagas: u32) {
        self.trava().1 = vagas;
        self.fila.notify_all();
    }

    /// Espera uma vaga e roda a leitura dentro do limite de uso.
    pub fn com_vaga<T>(&self, ritmo: &Ritmo, trabalho: impl FnOnce() -> T) -> T {
        let mut g = self.trava();
        while g.0 >= g.1 {
            g = self.fila.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        g.0 += 1;
        drop(g);
        struct Solta<'a>(&'a VagasOcr);
        impl Drop for Solta<'_> {
            fn drop(&mut self) {
                self.0.trava().0 -= 1;
                self.0.fila.notify_all();
            }
        }
        let _solta = Solta(self);
        ritmo.paced(Tipo::Ocr, trabalho)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc;

    fn opcional(v: &Value) -> Option<f64> {
        v.as_f64()
    }

    fn fixo(t: Temperaturas) -> Leitor {
        Arc::new(move |_| Ok(t))
    }

    fn t(cpu: f64, gpu: f64) -> Temperaturas {
        Temperaturas {
            cpu: Some(cpu),
            gpu: Some(gpu),
        }
    }

    #[test]
    fn regras_iguais_ao_koma_atual() {
        let quente: Vec<Value> = serde_json::from_str(include_str!("testes/quente.json")).unwrap();
        for c in &quente {
            let temps = Temperaturas {
                cpu: opcional(&c[1]),
                // A tabela veio do KOMA anterior, que freava a placa a 83 °C.
                gpu: opcional(&c[2]).map(|g| g + LIMITES_DE_CALOR.gpu - 83.0),
            };
            assert_eq!(
                Value::Bool(proximo_quente(c[0].as_bool().unwrap(), &temps)),
                c[3],
                "{c}"
            );
        }
        let descanso: Vec<Value> =
            serde_json::from_str(include_str!("testes/descanso.json")).unwrap();
        for c in &descanso {
            let r = descanso_ms(c[0].as_f64().unwrap(), c[1].as_f64().unwrap());
            assert_eq!(numero(r), c[2], "{c}");
        }
        let fatia: Vec<Value> = serde_json::from_str(include_str!("testes/fatia.json")).unwrap();
        for c in &fatia {
            let r = Ritmo::novo(fixo(Temperaturas::default()));
            r.configurar(Ajustes {
                uso: c[0].as_f64(),
                guarda: c[1].as_bool(),
                ..Default::default()
            });
            r.trava().quente = c[2].as_bool().unwrap();
            assert_eq!(numero(r.fatia_de_uso()), c[3], "{c}");
            assert_eq!(r.estado_uso().hot, c[1] == true && c[2] == true);
        }
        assert!(quente.len() > 50 && descanso.len() > 10 && fatia.len() == 12);
    }

    #[test]
    fn casos_do_koma_atual() {
        assert!(!proximo_quente(false, &t(94.0, 70.0)));
        assert!(proximo_quente(false, &t(95.0, 70.0)));
        assert!(proximo_quente(false, &t(60.0, 93.0)));
        assert!(!proximo_quente(false, &t(60.0, 92.0)));
        assert!(proximo_quente(true, &t(91.0, 70.0)));
        assert!(proximo_quente(true, &t(90.0, 89.0)));
        assert!(!proximo_quente(true, &t(90.0, 88.0)));
        assert!(!proximo_quente(false, &Temperaturas::default()));
        assert!(!proximo_quente(
            true,
            &Temperaturas {
                cpu: None,
                gpu: Some(70.0)
            }
        ));
        assert_eq!(descanso_ms(1200.0, 1.0), 0.0);
        assert_eq!(descanso_ms(1200.0, 0.75), 400.0);
        assert_eq!(descanso_ms(1200.0, 0.5), 1200.0);
        assert_eq!(descanso_ms(0.0, 0.5), 0.0);
        assert_eq!(descanso_ms(600000.0, 0.5), 60000.0);
    }

    #[test]
    fn quente_metade_do_ritmo_e_das_vagas() {
        let temps = Arc::new(Mutex::new(t(97.0, 70.0)));
        let lidas = temps.clone();
        let r = Ritmo::novo(Arc::new(move |_| Ok(*lidas.lock().unwrap())));
        r.configurar(Ajustes {
            uso: Some(100.0),
            vagas_ocr: Some(4),
            ..Default::default()
        });
        r.atualizar_calor(agora_epoca()).unwrap().join().unwrap();
        assert!(r.estado_uso().hot);
        assert_eq!(r.fatia_de_uso(), 0.5);
        r.configurar(Ajustes {
            uso: Some(75.0),
            ..Default::default()
        });
        assert_eq!(r.fatia_de_uso(), 0.5);
        r.configurar(Ajustes {
            uso: Some(100.0),
            ..Default::default()
        });
        let comecaram = Arc::new(AtomicU32::new(0));
        let (abrir, portao) = mpsc::channel::<()>();
        let portao = Arc::new(Mutex::new(portao));
        let tarefas: Vec<_> = (0..4)
            .map(|_| {
                let (r, c, p) = (r.clone(), comecaram.clone(), portao.clone());
                thread::spawn(move || {
                    r.paced(Tipo::Ocr, || {
                        c.fetch_add(1, Ordering::SeqCst);
                        p.lock().unwrap().recv().unwrap();
                    })
                })
            })
            .collect();
        thread::sleep(Duration::from_millis(50));
        assert_eq!(comecaram.load(Ordering::SeqCst), 2);
        *temps.lock().unwrap() = t(80.0, 70.0);
        r.atualizar_calor(agora_epoca() + 10000.0)
            .unwrap()
            .join()
            .unwrap();
        assert!(!r.estado_uso().hot);
        thread::sleep(Duration::from_millis(50));
        assert_eq!(comecaram.load(Ordering::SeqCst), 4);
        for _ in 0..4 {
            abrir.send(()).unwrap();
        }
        for h in tarefas {
            h.join().unwrap();
        }
    }

    #[test]
    fn pausa_geral_com_metade_do_uso() {
        let r = Ritmo::novo(fixo(Temperaturas::default()));
        r.configurar(Ajustes {
            uso: Some(50.0),
            guarda: Some(false),
            vagas_ocr: Some(4),
            vagas_render: Some(4),
            ..Default::default()
        });
        let trabalho = || thread::sleep(Duration::from_millis(300));
        thread::scope(|s| {
            s.spawn(|| r.paced(Tipo::Ocr, trabalho));
            s.spawn(|| r.paced(Tipo::Render, trabalho));
        });
        let inicio = Instant::now();
        r.paced(Tipo::Render, || ());
        let esperou = inicio.elapsed().as_millis();
        assert!((250..500).contains(&esperou), "{esperou}");
        r.configurar(Ajustes {
            uso: Some(100.0),
            ..Default::default()
        });
        let livre = Instant::now();
        r.paced(Tipo::Ocr, || ());
        assert!(livre.elapsed().as_millis() < 50);
    }

    #[test]
    fn guarda_desligada_nao_le() {
        let lidas = Arc::new(AtomicU32::new(0));
        let l = lidas.clone();
        let r = Ritmo::novo(Arc::new(move |_| {
            l.fetch_add(1, Ordering::SeqCst);
            Ok(t(99.0, 90.0))
        }));
        r.configurar(Ajustes {
            uso: Some(50.0),
            guarda: Some(false),
            ..Default::default()
        });
        assert!(r.atualizar_calor(agora_epoca() + 20000.0).is_none());
        assert_eq!(lidas.load(Ordering::SeqCst), 0);
        assert!(!r.estado_uso().hot);
        assert_eq!(r.fatia_de_uso(), 0.5);
    }

    #[test]
    fn le_no_maximo_a_cada_cinco_segundos() {
        let lidas = Arc::new(AtomicU32::new(0));
        let l = lidas.clone();
        let r = Ritmo::novo(Arc::new(move |_| {
            l.fetch_add(1, Ordering::SeqCst);
            Ok(Temperaturas {
                cpu: Some(50.0),
                gpu: None,
            })
        }));
        let agora = agora_epoca() + 30000.0;
        let esperar = |h: Option<JoinHandle<()>>| {
            if let Some(h) = h {
                h.join().unwrap();
            }
        };
        esperar(r.atualizar_calor(agora));
        esperar(r.atualizar_calor(agora + 1000.0));
        assert_eq!(lidas.load(Ordering::SeqCst), 1);
        esperar(r.atualizar_calor(agora + 5000.0));
        assert_eq!(lidas.load(Ordering::SeqCst), 2);
        assert_eq!(
            r.estado_uso().temps.json().to_string(),
            r#"{"cpu":50,"gpu":null}"#
        );
    }

    #[test]
    fn leitura_que_falha_ou_entra_em_panico_e_ignorada() {
        let r = Ritmo::novo(Arc::new(|_| Err("sem sensor".into())));
        r.atualizar_calor(agora_epoca()).unwrap().join().unwrap();
        r.configurar(Ajustes {
            leitor: Some(Arc::new(|_| panic!("sensor"))),
            ..Default::default()
        });
        r.atualizar_calor(agora_epoca()).unwrap().join().unwrap();
        assert_eq!(r.estado_uso().temps, Temperaturas::default());
        assert!(r.atualizar_calor(agora_epoca()).is_none());
    }

    #[test]
    fn vagas_de_ocr() {
        let v = VagasOcr::default();
        v.definir(1);
        let r = Ritmo::novo(fixo(Temperaturas::default()));
        r.configurar(Ajustes {
            vagas_ocr: Some(4),
            guarda: Some(false),
            ..Default::default()
        });
        let juntas = AtomicU32::new(0);
        let maximo = AtomicU32::new(0);
        thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| {
                    v.com_vaga(&r, || {
                        let n = juntas.fetch_add(1, Ordering::SeqCst) + 1;
                        maximo.fetch_max(n, Ordering::SeqCst);
                        thread::sleep(Duration::from_millis(20));
                        juntas.fetch_sub(1, Ordering::SeqCst);
                    })
                });
            }
        });
        assert_eq!(maximo.load(Ordering::SeqCst), 1);
        assert_eq!(*v.trava(), (0, 1));
    }
}
