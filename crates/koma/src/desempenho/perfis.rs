//! Perfis de desempenho e o limite de uso guardados em `koma:performance:v1`, a escolha do perfil
//! automático, os limites de cada perfil e o teste único da placa de vídeo (`spec-reading.md` §16.2,
//! `spec-settings.md` §6).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Condvar, Mutex};

use rusqlite::Connection;
use serde_json::{Map, Value, json};

use super::arredondar_js;
use super::placas::Cartao;
use super::ritmo::{LIMITES_DE_CALOR, Ritmo};
use crate::biblioteca::numero;
use crate::kv;

const CHAVE: &str = "koma:performance:v1";
pub const NIVEIS_DE_USO: [f64; 3] = [100.0, 75.0, 50.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Perfil {
    Leve,
    Equilibrado,
    Maximo,
}

impl Perfil {
    pub fn nome(self) -> &'static str {
        match self {
            Perfil::Leve => "leve",
            Perfil::Equilibrado => "equilibrado",
            Perfil::Maximo => "maximo",
        }
    }

    pub fn de(nome: &str) -> Option<Perfil> {
        match nome {
            "leve" => Some(Perfil::Leve),
            "equilibrado" => Some(Perfil::Equilibrado),
            "maximo" => Some(Perfil::Maximo),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modo {
    Auto,
    Fixo(Perfil),
}

impl Modo {
    pub fn nome(self) -> &'static str {
        match self {
            Modo::Auto => "auto",
            Modo::Fixo(p) => p.nome(),
        }
    }

    pub fn de(nome: &str) -> Option<Modo> {
        if nome == "auto" {
            return Some(Modo::Auto);
        }
        Perfil::de(nome).map(Modo::Fixo)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limites {
    pub downloads: u32,
    pub ocr_slots: u32,
    pub ocr_threads: u32,
    /// `cpu` ou `webgpu`.
    pub ocr_device: &'static str,
    pub translation: u32,
    pub render: u32,
    pub upgrade: u32,
    pub image_threads: u32,
    /// 0 = o padrão do runtime de inferência.
    pub draw_threads: u32,
}

impl Limites {
    pub fn json(&self) -> Value {
        json!({
            "downloads": self.downloads,
            "ocrSlots": self.ocr_slots,
            "ocrThreads": self.ocr_threads,
            "ocrDevice": self.ocr_device,
            "translation": self.translation,
            "render": self.render,
            "upgrade": self.upgrade,
            "imageThreads": self.image_threads,
            "drawThreads": self.draw_threads,
        })
    }
}

pub fn limites_para(perfil: Perfil, nucleos: u32) -> Limites {
    match perfil {
        Perfil::Leve => Limites {
            downloads: 2,
            ocr_slots: if nucleos >= 4 { 2 } else { 1 },
            ocr_threads: nucleos.min(2),
            ocr_device: "cpu",
            translation: 2,
            render: 1,
            upgrade: 1,
            image_threads: nucleos.min(2),
            draw_threads: 0,
        },
        Perfil::Maximo => Limites {
            downloads: 6,
            ocr_slots: 6,
            ocr_threads: 2,
            ocr_device: "webgpu",
            translation: 6,
            render: 4,
            upgrade: 4,
            image_threads: 0,
            draw_threads: 0,
        },
        Perfil::Equilibrado => Limites {
            downloads: 4,
            ocr_slots: 4,
            ocr_threads: (nucleos / 4).clamp(1, 4),
            ocr_device: "cpu",
            translation: 4,
            render: 4,
            upgrade: 4,
            image_threads: 0,
            draw_threads: 0,
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Maquina {
    pub nucleos: u32,
    /// Uma casa decimal, como a tela mostra.
    pub memoria_gb: f64,
}

impl Maquina {
    pub fn json(&self) -> Value {
        json!({ "cores": self.nucleos, "memoryGb": numero(self.memoria_gb) })
    }
}

/// Núcleos disponíveis ao processo e a memória total.
pub fn maquina() -> Maquina {
    let nucleos = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
    let bytes = memoria_total() as f64;
    Maquina {
        nucleos,
        memoria_gb: arredondar_js(bytes / 1024f64.powi(3) * 10.0) / 10.0,
    }
}

#[cfg(target_os = "linux")]
fn memoria_total() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                let resto = l.strip_prefix("MemTotal:")?;
                resto.split_whitespace().next()?.parse::<u64>().ok()
            })
        })
        .map_or(0, |kb| kb * 1024)
}

#[cfg(windows)]
fn memoria_total() -> u64 {
    #[repr(C)]
    struct EstadoMemoria {
        tamanho: u32,
        carga: u32,
        total_fisica: u64,
        livre_fisica: u64,
        total_paginacao: u64,
        livre_paginacao: u64,
        total_virtual: u64,
        livre_virtual: u64,
        livre_estendida: u64,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(estado: *mut EstadoMemoria) -> i32;
    }
    let mut e = EstadoMemoria {
        tamanho: std::mem::size_of::<EstadoMemoria>() as u32,
        carga: 0,
        total_fisica: 0,
        livre_fisica: 0,
        total_paginacao: 0,
        livre_paginacao: 0,
        total_virtual: 0,
        livre_virtual: 0,
        livre_estendida: 0,
    };
    // SAFETY: a estrutura tem o layout de MEMORYSTATUSEX e o tamanho vai preenchido.
    if unsafe { GlobalMemoryStatusEx(&mut e) } != 0 {
        e.total_fisica
    } else {
        0
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn memoria_total() -> u64 {
    0
}

/// PC pequeno fica no Leve; com placa de vídeo que funciona, Máximo; senão Equilibrado.
pub fn perfil_auto(gpu: bool, m: &Maquina) -> Perfil {
    if m.nucleos <= 4 || m.memoria_gb <= 8.5 {
        Perfil::Leve
    } else if gpu {
        Perfil::Maximo
    } else {
        Perfil::Equilibrado
    }
}

/// O escolhido, ou o automático. Máximo sem placa de vídeo vira Equilibrado.
pub fn resolver_perfil(modo: Modo, gpu: bool, m: &Maquina) -> Perfil {
    match modo {
        Modo::Auto => perfil_auto(gpu, m),
        Modo::Fixo(Perfil::Maximo) if !gpu => Perfil::Equilibrado,
        Modo::Fixo(p) => p,
    }
}

// ------------------------------------------------------------------ ajustes guardados

/// O objeto guardado; o que não for objeto (ou não ler) vale `{}`. Uma lista conta como objeto
/// de índices, como no JavaScript.
fn ler_ajustes(c: &Connection) -> rusqlite::Result<Map<String, Value>> {
    let valor = kv::ler_direto(c, CHAVE)?
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .unwrap_or(Value::Null);
    Ok(match valor {
        Value::Object(m) => m,
        Value::Array(l) => l
            .into_iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect(),
        _ => Map::new(),
    })
}

// shortcut: chaves que parecem números não vão para a frente como no JavaScript; o KOMA só grava
// mode, usage e guard, então isso só muda a ordem de um valor escrito à mão no banco.
fn gravar_ajustes(c: &Connection, mudancas: Map<String, Value>) -> rusqlite::Result<()> {
    let mut atual = ler_ajustes(c)?;
    for (k, v) in mudancas {
        atual.insert(k, v);
    }
    kv::gravar(c, CHAVE, &Value::Object(atual).to_string(), Some(0))
}

pub fn modo(c: &Connection) -> rusqlite::Result<Modo> {
    Ok(match ler_ajustes(c)?.get("mode") {
        Some(Value::String(s)) => Modo::de(s).unwrap_or(Modo::Auto),
        _ => Modo::Auto,
    })
}

/// Erro de validação (vira 400 na rota) ou do banco.
#[derive(Debug)]
pub enum Falha {
    Invalido(&'static str),
    Banco(rusqlite::Error),
}

impl From<rusqlite::Error> for Falha {
    fn from(e: rusqlite::Error) -> Self {
        Falha::Banco(e)
    }
}

pub fn salvar_modo(c: &Connection, modo: &Value) -> Result<Modo, Falha> {
    let m = modo
        .as_str()
        .and_then(Modo::de)
        .ok_or(Falha::Invalido("Perfil de desempenho inválido."))?;
    let mut mudanca = Map::new();
    mudanca.insert("mode".into(), Value::from(m.nome()));
    gravar_ajustes(c, mudanca)?;
    Ok(m)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LimiteDeUso {
    pub uso: f64,
    pub guarda: bool,
}

fn nivel(v: &Value) -> Option<f64> {
    v.as_f64().filter(|f| NIVEIS_DE_USO.contains(f))
}

pub fn limite_de_uso(c: &Connection) -> rusqlite::Result<LimiteDeUso> {
    let a = ler_ajustes(c)?;
    Ok(LimiteDeUso {
        uso: a.get("usage").and_then(nivel).unwrap_or(100.0),
        guarda: a.get("guard") != Some(&Value::Bool(false)),
    })
}

/// `None` é o campo ausente do pedido (`undefined`); `Some(null)` é inválido.
pub fn salvar_limite_de_uso(
    c: &Connection,
    uso: Option<&Value>,
    guarda: Option<&Value>,
) -> Result<LimiteDeUso, Falha> {
    let invalido = Falha::Invalido("Limite de uso inválido.");
    let uso = match uso {
        None => None,
        Some(v) => Some(nivel(v).ok_or(invalido)?),
    };
    let guarda = match guarda {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(Falha::Invalido("Limite de uso inválido.")),
    };
    let mut mudanca = Map::new();
    if let Some(u) = uso {
        mudanca.insert("usage".into(), numero(u));
    }
    if let Some(g) = guarda {
        mudanca.insert("guard".into(), Value::Bool(g));
    }
    gravar_ajustes(c, mudanca)?;
    Ok(limite_de_uso(c)?)
}

// ------------------------------------------------------------------ placa de vídeo

/// Resultado da medição da placa (`GpuProbe`): ela só conta se for mais rápida que o
/// processador e der o mesmo resultado.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SondaGpu {
    pub available: bool,
    pub ms: Option<f64>,
    pub cpu_ms: Option<f64>,
    pub drift: Option<f64>,
    /// Modelo que deu resultado diferente do processador.
    pub wrong: Option<String>,
    /// Falso quando o detector nem abriu na placa: o JSON só tem as três primeiras chaves.
    pub conferida: bool,
}

impl SondaGpu {
    /// O `GpuProbe` da versão anterior do KOMA, na mesma ordem de chaves.
    pub fn json(&self) -> Value {
        let num = |v: Option<f64>| v.map_or(Value::Null, numero);
        let mut m = Map::new();
        m.insert("available".into(), Value::Bool(self.available));
        m.insert("ms".into(), num(self.ms));
        m.insert("cpuMs".into(), num(self.cpu_ms));
        if self.conferida {
            m.insert("drift".into(), num(self.drift));
            m.insert(
                "wrong".into(),
                self.wrong.clone().map_or(Value::Null, Value::from),
            );
        }
        Value::Object(m)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EstadoGpu {
    /// `None` até a medição terminar.
    pub gpu: Option<bool>,
    pub speedup: Option<f64>,
    pub slow_gpu: bool,
    pub wrong_gpu: bool,
}

enum Fase {
    Nunca,
    Rodando,
    Pronto(bool),
}

/// A medição roda uma vez por abertura do app; quem pedir durante ela espera o mesmo resultado.
pub struct DetectorGpu {
    fase: Mutex<(Fase, EstadoGpu)>,
    pronto: Condvar,
}

pub static GPU: DetectorGpu = DetectorGpu::novo();

impl Default for DetectorGpu {
    fn default() -> Self {
        Self::novo()
    }
}

impl DetectorGpu {
    pub const fn novo() -> DetectorGpu {
        DetectorGpu {
            fase: Mutex::new((
                Fase::Nunca,
                EstadoGpu {
                    gpu: None,
                    speedup: None,
                    slow_gpu: false,
                    wrong_gpu: false,
                },
            )),
            pronto: Condvar::new(),
        }
    }

    fn trava(&self) -> std::sync::MutexGuard<'_, (Fase, EstadoGpu)> {
        self.fase.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn estado(&self) -> EstadoGpu {
        self.trava().1
    }

    /// A placa funciona (`gpuAvailable`): só depois da medição e só se ela passou.
    pub fn disponivel(&self) -> bool {
        self.estado().gpu == Some(true)
    }

    /// `detectGpu`: mede com `sonda` na primeira chamada; as outras esperam ou reaproveitam.
    pub fn detectar(&self, sonda: impl FnOnce() -> Result<SondaGpu, String>) -> bool {
        let mut g = self.trava();
        loop {
            match g.0 {
                Fase::Pronto(r) => return r,
                Fase::Rodando => g = self.pronto.wait(g).unwrap_or_else(|e| e.into_inner()),
                Fase::Nunca => break,
            }
        }
        g.0 = Fase::Rodando;
        drop(g);
        let resultado = catch_unwind(AssertUnwindSafe(sonda))
            .unwrap_or_else(|_| Err("a medição da placa parou".into()));
        let mut g = self.trava();
        let r = match resultado {
            Ok(s) => {
                let e = &mut g.1;
                e.gpu = Some(s.available);
                e.speedup = match (s.ms, s.cpu_ms) {
                    (Some(ms), Some(cpu))
                        if ms != 0.0 && !ms.is_nan() && cpu != 0.0 && !cpu.is_nan() =>
                    {
                        Some(arredondar_js(cpu / ms * 10.0) / 10.0)
                    }
                    _ => None,
                };
                e.wrong_gpu = !s.available && s.wrong.as_deref().is_some_and(|w| !w.is_empty());
                e.slow_gpu = !s.available && !e.wrong_gpu && s.ms.is_some();
                if e.wrong_gpu {
                    let num = |v: Option<f64>| v.map_or(Value::Null, numero);
                    eprintln!(
                        "[KOMA] Placa de vídeo recusada: resultado diferente do processador {}",
                        json!({ "model": s.wrong, "drift": num(s.drift), "ms": num(s.ms), "cpuMs": num(s.cpu_ms) })
                    );
                } else {
                    eprintln!("[KOMA] Teste da placa de vídeo {}", s.json());
                }
                s.available
            }
            Err(_) => {
                g.1.gpu = Some(false);
                false
            }
        };
        g.0 = Fase::Pronto(r);
        drop(g);
        self.pronto.notify_all();
        r
    }
}

// ------------------------------------------------------------------ a tela

/// O que `GET /api/local/performance` responde (`currentPerformance`).
pub fn desempenho_atual(
    c: &Connection,
    gpu: &EstadoGpu,
    ritmo: &Ritmo,
    cartoes: &[Cartao],
    m: &Maquina,
) -> rusqlite::Result<Value> {
    let modo = modo(c)?;
    let perfil = resolver_perfil(modo, gpu.gpu == Some(true), m);
    let uso = limite_de_uso(c)?;
    let estado = ritmo.estado_uso();
    Ok(json!({
        "mode": modo.nome(),
        "profile": perfil.nome(),
        "limits": limites_para(perfil, m.nucleos).json(),
        "machine": m.json(),
        "gpu": gpu.gpu,
        "gpuSpeedup": gpu.speedup.map_or(Value::Null, numero),
        "slowGpu": gpu.slow_gpu,
        "wrongGpu": gpu.wrong_gpu,
        "cards": cartoes.iter().map(Cartao::json).collect::<Vec<_>>(),
        "usage": numero(uso.uso),
        "guard": uso.guarda,
        "hot": estado.hot,
        "temps": estado.temps.json(),
        "heatLimits": { "cpu": numero(LIMITES_DE_CALOR.cpu), "gpu": numero(LIMITES_DE_CALOR.gpu) },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste::banco;

    fn m(nucleos: u32, memoria_gb: f64) -> Maquina {
        Maquina {
            nucleos,
            memoria_gb,
        }
    }

    #[test]
    fn resposta_da_tela() {
        let c = banco();
        let v = desempenho_atual(
            &c,
            &EstadoGpu::default(),
            super::super::ritmo::ritmo(),
            &[],
            &m(16, 15.3),
        )
        .unwrap();
        let chaves: Vec<_> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            chaves,
            [
                "mode",
                "profile",
                "limits",
                "machine",
                "gpu",
                "gpuSpeedup",
                "slowGpu",
                "wrongGpu",
                "cards",
                "usage",
                "guard",
                "hot",
                "temps",
                "heatLimits"
            ]
        );
        // Números inteiros saem sem ".0", como no JavaScript.
        assert_eq!(v["heatLimits"].to_string(), r#"{"cpu":95,"gpu":83}"#);
        assert_eq!(v["machine"].to_string(), r#"{"cores":16,"memoryGb":15.3}"#);
        assert_eq!(v["usage"].to_string(), "100");
    }

    #[test]
    fn perfil_automatico() {
        assert_eq!(perfil_auto(true, &m(4, 16.0)), Perfil::Leve);
        assert_eq!(perfil_auto(true, &m(8, 8.0)), Perfil::Leve);
        assert_eq!(perfil_auto(true, &m(16, 15.4)), Perfil::Maximo);
        assert_eq!(perfil_auto(false, &m(16, 15.4)), Perfil::Equilibrado);
        assert_eq!(perfil_auto(true, &m(5, 8.5)), Perfil::Leve);
        assert_eq!(perfil_auto(true, &m(5, 8.6)), Perfil::Maximo);
        let x = m(16, 15.4);
        assert_eq!(
            resolver_perfil(Modo::Fixo(Perfil::Maximo), false, &x),
            Perfil::Equilibrado
        );
        assert_eq!(
            resolver_perfil(Modo::Fixo(Perfil::Leve), true, &x),
            Perfil::Leve
        );
        assert_eq!(resolver_perfil(Modo::Auto, true, &x), Perfil::Maximo);
    }

    /// Tabela tirada da versão anterior do KOMA (`limitsFor` em 1, 2, 3, 4, 7, 8, 16 e 64 núcleos).
    #[test]
    fn limites_iguais_ao_koma_atual() {
        let ouro = include_str!("testes/limites.json");
        let ouro: Value = serde_json::from_str(ouro).unwrap();
        for caso in ouro.as_array().unwrap() {
            let p = Perfil::de(caso["profile"].as_str().unwrap()).unwrap();
            let n = caso["cores"].as_u64().unwrap() as u32;
            assert_eq!(limites_para(p, n).json(), caso["limits"], "{p:?} {n}");
            assert_eq!(
                serde_json::to_string(&limites_para(p, n).json()).unwrap(),
                serde_json::to_string(&caso["limits"]).unwrap()
            );
        }
    }

    #[test]
    fn modo_guardado() {
        let c = banco();
        assert_eq!(modo(&c).unwrap(), Modo::Auto);
        salvar_modo(&c, &json!("leve")).unwrap();
        assert_eq!(modo(&c).unwrap(), Modo::Fixo(Perfil::Leve));
        assert!(matches!(
            salvar_modo(&c, &json!("turbo")),
            Err(Falha::Invalido("Perfil de desempenho inválido."))
        ));
        assert!(salvar_modo(&c, &Value::Null).is_err());
        kv::gravar(&c, CHAVE, r#"{"mode":"turbo"}"#, Some(0)).unwrap();
        assert_eq!(modo(&c).unwrap(), Modo::Auto);
        kv::gravar(&c, CHAVE, "nada", Some(0)).unwrap();
        assert_eq!(modo(&c).unwrap(), Modo::Auto);
    }

    #[test]
    fn limite_de_uso_guardado() {
        let c = banco();
        let lu = |uso, guarda| LimiteDeUso { uso, guarda };
        assert_eq!(limite_de_uso(&c).unwrap(), lu(100.0, true));
        salvar_modo(&c, &json!("maximo")).unwrap();
        assert_eq!(
            salvar_limite_de_uso(&c, Some(&json!(75)), None).unwrap(),
            lu(75.0, true)
        );
        assert_eq!(
            salvar_limite_de_uso(&c, None, Some(&json!(false))).unwrap(),
            lu(75.0, false)
        );
        assert_eq!(modo(&c).unwrap(), Modo::Fixo(Perfil::Maximo));
        salvar_modo(&c, &json!("leve")).unwrap();
        assert_eq!(limite_de_uso(&c).unwrap(), lu(75.0, false));
        assert!(salvar_limite_de_uso(&c, Some(&json!(30)), None).is_err());
        assert!(salvar_limite_de_uso(&c, None, Some(&json!("sim"))).is_err());
        assert!(salvar_limite_de_uso(&c, Some(&json!("75")), None).is_err());
        assert_eq!(
            kv::ler_direto(&c, CHAVE).unwrap().unwrap(),
            r#"{"mode":"leve","usage":75,"guard":false}"#
        );
        salvar_limite_de_uso(&c, Some(&json!(50.0)), None).unwrap();
        assert_eq!(
            kv::ler_direto(&c, CHAVE).unwrap().unwrap(),
            r#"{"mode":"leve","usage":50,"guard":false}"#
        );
    }

    #[test]
    fn lista_guardada_vira_objeto_de_indices() {
        let c = banco();
        kv::gravar(&c, CHAVE, "[7]", Some(0)).unwrap();
        salvar_modo(&c, &json!("auto")).unwrap();
        assert_eq!(
            kv::ler_direto(&c, CHAVE).unwrap().unwrap(),
            r#"{"0":7,"mode":"auto"}"#
        );
    }

    /// Tabela tirada da versão anterior do KOMA (`autoProfile` e `resolveProfile` por núcleos, memória e placa).
    #[test]
    fn perfis_iguais_ao_koma_atual() {
        let ouro: Value = serde_json::from_str(include_str!("testes/perfis.json")).unwrap();
        let casos = ouro.as_array().unwrap();
        assert_eq!(casos.len(), 60);
        for caso in casos {
            let x = m(
                caso["cores"].as_u64().unwrap() as u32,
                caso["memoryGb"].as_f64().unwrap(),
            );
            let gpu = caso["gpu"].as_bool().unwrap();
            assert_eq!(perfil_auto(gpu, &x).nome(), caso["auto"], "{caso}");
            assert_eq!(
                resolver_perfil(Modo::Auto, gpu, &x).nome(),
                caso["auto"],
                "{caso}"
            );
            for nome in ["leve", "equilibrado", "maximo"] {
                let modo = Modo::Fixo(Perfil::de(nome).unwrap());
                assert_eq!(
                    resolver_perfil(modo, gpu, &x).nome(),
                    caso[nome],
                    "{caso} {nome}"
                );
            }
        }
    }

    #[test]
    fn json_da_sonda() {
        assert_eq!(
            SondaGpu::default().json().to_string(),
            r#"{"available":false,"ms":null,"cpuMs":null}"#
        );
        let s = SondaGpu {
            available: true,
            ms: Some(61.0),
            cpu_ms: Some(1200.0),
            drift: Some(0.000018),
            wrong: None,
            conferida: true,
        };
        assert_eq!(
            s.json().to_string(),
            r#"{"available":true,"ms":61,"cpuMs":1200,"drift":0.000018,"wrong":null}"#
        );
    }

    #[test]
    fn placa_lenta_e_uma_medicao_so() {
        let d = DetectorGpu::novo();
        let r = d.detectar(|| {
            Ok(SondaGpu {
                available: false,
                ms: Some(1163.0),
                cpu_ms: Some(27.0),
                ..Default::default()
            })
        });
        assert!(!r);
        let e = d.estado();
        assert_eq!(e.gpu, Some(false));
        assert!(e.slow_gpu && !e.wrong_gpu);
        assert_eq!(e.speedup, Some(0.0));
        // A segunda chamada não mede de novo.
        assert!(!d.detectar(|| panic!("mediu duas vezes")));

        let d = DetectorGpu::novo();
        assert!(d.detectar(|| Ok(SondaGpu {
            available: true,
            ms: Some(10.0),
            cpu_ms: Some(73.0),
            ..Default::default()
        })));
        assert_eq!(d.estado().speedup, Some(7.3));
        assert!(d.disponivel());

        let d = DetectorGpu::novo();
        assert!(!d.detectar(|| Ok(SondaGpu {
            wrong: Some("ocr".into()),
            ms: Some(5.0),
            ..Default::default()
        })));
        let e = d.estado();
        assert!(e.wrong_gpu && !e.slow_gpu);
        assert_eq!(e.speedup, None);

        let d = DetectorGpu::novo();
        assert!(!d.detectar(|| Err("falhou".into())));
        assert_eq!(d.estado().gpu, Some(false));
        let d = DetectorGpu::novo();
        assert!(!d.detectar(|| panic!("caiu")));
        assert_eq!(d.estado().gpu, Some(false));
    }

    #[test]
    fn quem_chega_durante_a_medicao_espera_a_mesma() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};
        let d = Arc::new(DetectorGpu::novo());
        let vezes = Arc::new(AtomicU32::new(0));
        let fios: Vec<_> = (0..4)
            .map(|_| {
                let (d, vezes) = (d.clone(), vezes.clone());
                std::thread::spawn(move || {
                    d.detectar(|| {
                        vezes.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        Ok(SondaGpu {
                            available: true,
                            ..Default::default()
                        })
                    })
                })
            })
            .collect();
        for f in fios {
            assert!(f.join().unwrap());
        }
        assert_eq!(vezes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn maquina_desta_maquina() {
        let x = maquina();
        assert!(x.nucleos >= 1);
        assert!(x.memoria_gb > 0.0);
    }
}
