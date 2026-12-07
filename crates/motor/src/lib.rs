//! KOMA: os modelos da leitura e do desenho rodando em Rust puro, na placa de vídeo (wgpu)
//! ou na CPU. O código dos modelos do PaddleOCR é gerado do ONNX no build (`build.rs`); os
//! modelos próprios (página e borracha) estão em [`proprios`]. Todos os pesos vão dentro do
//! programa.

pub mod proprios;

use std::io::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use burn::tensor::{Device, DeviceKind, Tensor, TensorData};
use cubecl_runtime::config::cache::CacheConfig;
use cubecl_runtime::config::streaming::StreamPolicy;
use cubecl_runtime::config::{CubeClRuntimeConfig, RuntimeConfig};

macro_rules! modelo {
    ($modulo:ident, $arquivo:literal) => {
        #[allow(clippy::all, warnings)]
        pub mod $modulo {
            include!(concat!(env!("OUT_DIR"), "/modelos/", $arquivo, ".rs"));

            pub fn carregar(dispositivo: &Device) -> Model {
                Model::from_embedded(dispositivo)
            }
        }
    };
}

modelo!(det, "paddleocr_v5_det");
modelo!(rec, "paddleocr_v5_rec");
modelo!(latino, "paddleocr_v5_latin_rec");
modelo!(coreano, "paddleocr_v5_korean_rec");

/// Qual modelo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Qual {
    Det,
    Rec,
    Latino,
    Coreano,
    Pagina,
    /// Entrada de 4 canais: RGB 0..1 e a máscara (1 onde apagar).
    Borracha,
}

impl Qual {
    pub fn nome(self) -> &'static str {
        match self {
            Qual::Det => "det",
            Qual::Rec => "rec",
            Qual::Latino => "latino",
            Qual::Coreano => "coreano",
            Qual::Pagina => "pagina",
            Qual::Borracha => "borracha",
        }
    }
}

// Os modelos gerados têm dezenas de KB de campos: ficam numa caixa.
enum Modelo {
    Det(Box<det::Model>),
    Rec(Box<rec::Model>),
    Latino(Box<latino::Model>),
    Coreano(Box<coreano::Model>),
    Pagina(Box<proprios::Pagina>),
    Borracha(Box<proprios::Borracha>),
}

/// Um modelo carregado num dispositivo.
pub struct Rede {
    modelo: Modelo,
    dispositivo: Device,
}

impl Rede {
    /// Carrega os pesos embutidos. Na placa, um pânico do wgpu (sem placa, sem driver) vira erro.
    pub fn nova(qual: Qual, dispositivo: Device) -> Result<Rede, String> {
        let d = &dispositivo;
        let na_cpu = *d == cpu();
        let modelo = protegido(|| {
            Ok(match qual {
                Qual::Det => Modelo::Det(Box::new(det::carregar(d))),
                Qual::Rec => Modelo::Rec(Box::new(rec::carregar(d))),
                Qual::Latino => Modelo::Latino(Box::new(latino::carregar(d))),
                Qual::Coreano => Modelo::Coreano(Box::new(coreano::carregar(d))),
                Qual::Pagina => {
                    let m = proprios::Pagina::embutida(d)?;
                    Modelo::Pagina(Box::new(if na_cpu { m } else { m.meia() }))
                }
                Qual::Borracha => {
                    let m = proprios::Borracha::embutida(d)?;
                    Modelo::Borracha(Box::new(if na_cpu { m } else { m.meia() }))
                }
            })
        })?;
        Ok(Rede {
            modelo,
            dispositivo,
        })
    }

    /// Roda numa entrada `[n, c, h, w]` e devolve forma e valores da saída.
    pub fn rodar(
        &self,
        forma: [i64; 4],
        dados: Vec<f32>,
    ) -> Result<(Vec<usize>, Vec<f32>), String> {
        let esperado: i64 = forma.iter().product();
        if forma.iter().any(|&d| d <= 0) || esperado as usize != dados.len() {
            return Err(format!("entrada {forma:?} com {} valores", dados.len()));
        }
        protegido(|| {
            let x = entrada(forma, dados, &self.dispositivo);
            match &self.modelo {
                Modelo::Det(m) => saida(m.forward(x)),
                Modelo::Rec(m) => saida(m.forward(x)),
                Modelo::Latino(m) => saida(m.forward(x)),
                Modelo::Coreano(m) => saida(m.forward(x)),
                Modelo::Pagina(m) => saida(m.rodar(x)),
                Modelo::Borracha(m) => {
                    let img = x.clone().narrow(1, 0, 3);
                    let mascara = x.narrow(1, 3, 1);
                    saida(m.rodar(img, mascara))
                }
            }
        })
    }
}

/// Roda `f` e transforma um pânico (o wgpu entra em pânico quando a placa falha) em erro.
/// shortcut: com `panic = "abort"` (perfil release) o pânico derruba o programa mesmo assim;
/// trocar para `unwind` se a placa falhar no meio em máquinas reais.
fn protegido<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|p| {
        let msg = p
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .unwrap_or_default();
        Err(format!("a placa de vídeo falhou: {msg}"))
    })
}

/// Na placa, com a CPU de reserva: falta de memória roda aquela vez na CPU; outra falha deixa o
/// modelo na CPU dali em diante. Formas novas vão direto para a placa: sem o autotune, compilar
/// uma forma nova custa poucos milissegundos.
pub struct Auto {
    qual: Qual,
    cpu: Rede,
    placa: Rede,
    quebrou: AtomicBool,
}

impl Auto {
    /// Carrega o modelo nos dois lados; erro quando a placa não abre.
    pub fn novo(qual: Qual) -> Result<Auto, String> {
        if !tem_placa() {
            return Err("nenhuma placa de vídeo com Vulkan".into());
        }
        Ok(Auto {
            qual,
            placa: Rede::nova(qual, placa())?,
            cpu: Rede::nova(qual, cpu())?,
            quebrou: AtomicBool::new(false),
        })
    }

    pub fn rodar(
        &self,
        forma: [i64; 4],
        dados: Vec<f32>,
    ) -> Result<(Vec<usize>, Vec<f32>), String> {
        if self.quebrou.load(Ordering::Relaxed) {
            return self.cpu.rodar(forma, dados);
        }
        match na_placa(|| self.placa.rodar(forma, dados.clone())) {
            Ok(r) => Ok(r),
            Err(e) if sem_memoria(&e) => {
                eprintln!(
                    "[KOMA] Placa de vídeo sem memória; {} roda esta vez na CPU",
                    self.qual.nome()
                );
                self.cpu.rodar(forma, dados)
            }
            Err(e) => {
                eprintln!("[KOMA] {e}; {} segue na CPU", self.qual.nome());
                self.quebrou.store(true, Ordering::Relaxed);
                self.cpu.rodar(forma, dados)
            }
        }
    }
}

static PLACA: Mutex<()> = Mutex::new(());

/// Um trabalho por vez na placa: vários ao mesmo tempo (a leitura de várias páginas e a borracha)
/// enchiam a memória dela, que a reserva e não devolve, e tudo caía para a CPU.
fn na_placa<T>(f: impl FnOnce() -> T) -> T {
    let _vez = PLACA
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let r = f();
    soltar_sobra(&placa());
    r
}

/// Memória livre que a placa pode guardar para reusar.
const SOBRA: u64 = 1 << 30;

/// A reserva da placa cresce com cada tamanho novo de entrada e não volta sozinha: com páginas
/// de tamanhos variados ela enchia a placa e derrubava o programa. Acima de [`SOBRA`] livre
/// guardada, devolve ao driver.
fn soltar_sobra(d: &Device) {
    if d.memory_pool_usage()
        .is_some_and(|u| u.bytes_reserved.saturating_sub(u.bytes_in_use) > SOBRA)
    {
        d.memory_cleanup();
    }
}

/// Falta de memória passa (o próximo trabalho pode caber); outras falhas desligam a placa.
fn sem_memoria(erro: &str) -> bool {
    let e = erro.to_lowercase();
    e.contains("out of device memory") || e.contains("outofmemory") || e.contains("out of memory")
}

/// Blocos de lado `t` num eixo de tamanho `n`, sobrepostos em `sobra`: (início do bloco, de,
/// até), onde [de, até) é a parte do eixo que o bloco entrega (corte no meio de cada sobreposição).
pub fn faixas(n: usize, t: usize, sobra: usize) -> Vec<(usize, usize, usize)> {
    if n <= t {
        return vec![(0, 0, n)];
    }
    let passo = t - sobra;
    let mut ini: Vec<usize> = (0..)
        .map(|i| i * passo)
        .take_while(|&s| s + t < n)
        .collect();
    ini.push(n - t);
    let cortes: Vec<usize> = ini.windows(2).map(|w| (w[1] + w[0] + t) / 2).collect();
    ini.iter()
        .enumerate()
        .map(|(i, &s)| {
            let de = if i == 0 { 0 } else { cortes[i - 1] };
            let ate = if i + 1 == ini.len() { n } else { cortes[i] };
            (s, de, ate)
        })
        .collect()
}

/// Se existe alguma placa com Vulkan. Sem nenhuma, abrir a placa entra em pânico, e com
/// `panic = "abort"` (perfil release) o programa inteiro cai: confira antes de usar `placa()`.
pub fn tem_placa() -> bool {
    static TEM: OnceLock<bool> = OnceLock::new();
    *TEM.get_or_init(|| !placas().is_empty())
}

/// A placa de vídeo que o wgpu escolhe (a dedicada, quando existe).
pub fn placa() -> Device {
    Device::wgpu(DeviceKind::DefaultDevice)
}

/// A CPU, em Rust puro.
pub fn cpu() -> Device {
    Device::flex()
}

/// Entrada `[n, c, h, w]` em f32, como a do ONNX.
pub fn entrada(forma: [i64; 4], dados: Vec<f32>, dispositivo: &Device) -> Tensor<4> {
    let forma = forma.map(|d| usize::try_from(d).unwrap_or(0));
    Tensor::from_data(TensorData::new(dados, forma), dispositivo)
}

/// Forma e valores de uma saída, já de volta na memória do programa. Uma falha da placa (sem
/// memória, por exemplo) vira erro, para quem chama poder seguir na CPU.
pub fn saida<const D: usize>(t: Tensor<D>) -> Result<(Vec<usize>, Vec<f32>), String> {
    let dados = t
        .try_into_data()
        .map_err(|e| format!("a placa de vídeo falhou: {e:?}"))?;
    let forma = dados.shape().to_vec();
    Ok((forma, dados.try_to_vec::<f32>().unwrap_or_default()))
}

/// Versões que mudam o código dos kernels: trocar qualquer uma começa um cache novo.
const VERSOES: &str = "burn=0.22.1 cubecl=0.11.4";

/// Liga o cache dos kernels compilados (e do autotune) numa pasta dentro de `raiz`.
///
/// A pasta leva o nome de um resumo da placa, do driver e das versões: driver novo
/// ou placa nova caem numa pasta nova, e a antiga fica sem uso. Precisa ser chamada
/// antes de abrir a placa; devolve a pasta usada.
pub fn ligar_cache(raiz: &Path) -> PathBuf {
    let pasta = raiz.join(format!("{:016x}", resumo(&placas())));
    let mut config = CubeClRuntimeConfig::default();
    config.compilation.cache = true;
    config.environment.path = CacheConfig::Directory(pasta.clone());
    // Uma fila só na placa: com uma por linha de trabalho, cada uma guarda a própria reserva de
    // memória e a soma estoura a placa (6,6 GB numa de 8 GB no teste de aceite).
    config.streaming.policy = StreamPolicy::Single;
    if !CubeClRuntimeConfig::try_set(config) {
        eprintln!(
            "cache dos kernels: a configuração já estava definida, a pasta pode não ser {pasta:?}"
        );
    }
    pasta
}

/// Nome, fabricante, aparelho e driver de cada placa Vulkan, uma por linha.
fn placas() -> String {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instancia = wgpu::Instance::new(desc);
    // No desktop a lista sai pronta; o futuro só embrulha o valor.
    let mut futuro = std::pin::pin!(instancia.enumerate_adapters(wgpu::Backends::VULKAN));
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let std::task::Poll::Ready(placas) = futuro.as_mut().poll(&mut cx) else {
        return String::new();
    };
    let mut linhas: Vec<String> = placas
        .iter()
        .map(|p| {
            let i = p.get_info();
            format!(
                "{} {:x}:{:x} {:?} {} {}",
                i.name, i.vendor, i.device, i.device_type, i.driver, i.driver_info
            )
        })
        .collect();
    linhas.sort();
    linhas.join("\n")
}

/// FNV-1a de 64 bits: estável entre versões do Rust, ao contrário do `DefaultHasher`.
fn resumo(placas: &str) -> u64 {
    format!("{placas}\n{VERSOES}")
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
}

/// Sai do programa sem quebrar na saída.
///
/// O driver da NVIDIA compila em segundo plano (threads "DSD…"). Se o `exit` normal roda
/// os destrutores do LLVM (carregado pelos drivers Mesa) enquanto essa compilação corre,
/// o processo cai com SIGSEGV/SIGABRT ("NVVM compilation failed"). Aqui esperamos essas
/// threads pararem (assim o cache de disco do driver fica completo) e saímos com `_exit`,
/// que não roda destrutores.
pub fn encerrar(codigo: i32) -> ! {
    esperar_driver(std::time::Duration::from_secs(10));
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn _exit(codigo: i32) -> !;
        }
        // SAFETY: `_exit` só encerra o processo; a saída já foi descarregada acima.
        unsafe { _exit(codigo) }
    }
    #[cfg(not(unix))]
    std::process::exit(codigo)
}

/// Espera o tempo de CPU das threads de compilação do driver parar de subir.
fn esperar_driver(limite: std::time::Duration) {
    let inicio = std::time::Instant::now();
    let mut anterior = None;
    let mut parado = 0;
    while inicio.elapsed() < limite {
        let Some(agora) = tempo_driver() else {
            return;
        };
        if anterior == Some(agora) {
            parado += 1;
            if parado >= 3 {
                return;
            }
        } else {
            parado = 0;
        }
        anterior = Some(agora);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Soma de utime+stime das threads "DSD…"; `None` fora do Linux ou sem essas threads.
fn tempo_driver() -> Option<u64> {
    let mut total = None;
    for t in std::fs::read_dir("/proc/self/task").ok()?.flatten() {
        let nome = std::fs::read_to_string(t.path().join("comm")).unwrap_or_default();
        if !nome.starts_with("DSD") {
            continue;
        }
        let stat = std::fs::read_to_string(t.path().join("stat")).unwrap_or_default();
        // Depois do ")" do nome: campos 3 em diante; utime e stime são o 14 e o 15.
        let campos: Vec<&str> = stat
            .rsplit_once(')')
            .map(|(_, r)| r.split_whitespace().collect())
            .unwrap_or_default();
        let cpu: u64 = campos
            .get(11..13)
            .map_or(0, |c| c.iter().filter_map(|v| v.parse::<u64>().ok()).sum());
        total = Some(total.unwrap_or(0) + cpu);
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn so_falta_de_memoria_deixa_a_placa_ligada() {
        assert!(sem_memoria(
            "IO error: out of device memory allocating 4194304 bytes"
        ));
        assert!(sem_memoria("Allocation(OutOfMemory)"));
        assert!(!sem_memoria("a placa de vídeo falhou: device lost"));
    }

    #[test]
    fn resumo_muda_com_o_driver() {
        assert_eq!(resumo("RTX 3070 580.1"), resumo("RTX 3070 580.1"));
        assert_ne!(resumo("RTX 3070 580.1"), resumo("RTX 3070 580.2"));
    }

    #[test]
    fn faixas_cobrem_o_eixo_sem_buraco() {
        assert_eq!(faixas(700, 1024, 128), vec![(0, 0, 700)]);
        for n in [1025, 1800, 2048, 5000] {
            let f = faixas(n, 1024, 128);
            assert_eq!(f[0].1, 0);
            assert_eq!(f.last().unwrap().2, n);
            for p in f.windows(2) {
                assert_eq!(p[0].2, p[1].1);
            }
            // Cada bloco entrega só a parte que ele cobre, longe da borda de dentro.
            for &(s, de, ate) in &f {
                assert!(s <= de && ate <= s + 1024 && de < ate);
            }
        }
    }

    #[test]
    fn pagina_e_borracha_embutidas_na_cpu() {
        let p = Rede::nova(Qual::Pagina, cpu()).unwrap();
        let (forma, dados) = p.rodar([1, 3, 32, 32], vec![1.0; 3 * 32 * 32]).unwrap();
        assert_eq!(forma, vec![1, 3, 32, 32]);
        assert!(dados.iter().all(|v| (0.0..=1.0).contains(v)));
        let b = Rede::nova(Qual::Borracha, cpu()).unwrap();
        let (forma, _) = b.rodar([1, 4, 32, 32], vec![0.5; 4 * 32 * 32]).unwrap();
        assert_eq!(forma, vec![1, 3, 32, 32]);
        assert!(p.rodar([1, 3, 32, 32], vec![1.0; 5]).is_err());
    }

    #[test]
    fn ida_e_volta_na_cpu() {
        let d = cpu();
        let (forma, dados) =
            saida(entrada([1, 1, 2, 3], vec![1., 2., 3., 4., 5., 6.], &d)).unwrap();
        assert_eq!(forma, vec![1, 1, 2, 3]);
        assert_eq!(dados, vec![1., 2., 3., 4., 5., 6.]);
    }
}
