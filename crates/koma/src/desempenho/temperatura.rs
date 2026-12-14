//! Temperaturas do processador e da placa de vídeo para a guarda (`spec-reading.md` §17.3).
//! Sem administrador: no Linux, os sensores do kernel (hwmon); no Windows só a placa NVIDIA
//! (nvidia-smi). Uma leitura que falha vira `None` e a guarda ignora aquele sensor.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::ritmo::Temperaturas;
use crate::biblioteca::numero_js;
use crate::chaves::trim_js;

const SENSORES_CPU: [&str; 4] = ["coretemp", "k10temp", "zenpower", "cpu_thermal"];
const CONSULTA: [&str; 2] = [
    "--query-gpu=temperature.gpu",
    "--format=csv,noheader,nounits",
];
const PRAZO_NVIDIA: Duration = Duration::from_millis(3000);
/// Depois de tantas consultas seguidas estourando o prazo, o shell descansa por `PAUSA`.
const ESTOUROS_ATE_PAUSAR: u32 = 3;
const PAUSA: Duration = Duration::from_secs(300);
#[cfg(windows)]
const SEM_JANELA: u32 = 0x0800_0000;

fn ler(arquivo: &Path) -> Option<String> {
    fs::read_to_string(arquivo)
        .ok()
        .map(|t| trim_js(&t).to_string())
}

fn listar(pasta: &Path) -> Vec<String> {
    fs::read_dir(pasta)
        .map(|l| {
            l.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn maior(atual: Option<f64>, v: f64) -> Option<f64> {
    Some(atual.unwrap_or(0.0).max(v))
}

/// Maior temperatura (°C) dos arquivos `temp*_input` de um sensor hwmon.
fn mais_quente(pasta: &Path) -> Option<f64> {
    let mut max = None;
    for nome in listar(pasta) {
        let Some(meio) = nome
            .strip_prefix("temp")
            .and_then(|n| n.strip_suffix("_input"))
        else {
            continue;
        };
        if meio.is_empty() || !meio.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let v = ler(&pasta.join(&nome)).map_or(0.0, |t| numero_js(&t));
        if v.is_finite() && v > 0.0 {
            max = maior(max, v / 1000.0);
        }
    }
    max
}

/// Placa em suspensão (economia de energia do kernel): qualquer consulta a acordaria.
fn acordada(dispositivo: &Path) -> bool {
    ler(&dispositivo.join("power").join("runtime_status")).is_none_or(|s| s == "active")
}

fn valor_mais_alto<'a>(linhas: impl IntoIterator<Item = &'a str>) -> Option<f64> {
    linhas
        .into_iter()
        .map(numero_js)
        .filter(|v| v.is_finite() && *v > 0.0)
        .fold(None, |m, v| Some(m.map_or(v, |m: f64| m.max(v))))
}

/// `readTemperatures`, com a raiz do sysfs, a plataforma e a consulta à NVIDIA injetadas.
pub fn ler_temperaturas(
    gpu: bool,
    raiz: &Path,
    plataforma: &str,
    nvidia: &dyn Fn() -> Option<f64>,
) -> Temperaturas {
    if plataforma != "linux" {
        let placa = if gpu && plataforma == "win32" {
            nvidia()
        } else {
            None
        };
        return Temperaturas {
            cpu: None,
            gpu: placa,
        };
    }
    let (mut cpu, mut placa) = (None, None);
    let hwmon = raiz.join("class").join("hwmon");
    for entrada in listar(&hwmon) {
        let pasta = hwmon.join(entrada);
        let nome = ler(&pasta.join("name"));
        if nome.as_deref().is_some_and(|n| SENSORES_CPU.contains(&n)) {
            if let Some(v) = mais_quente(&pasta) {
                cpu = maior(cpu, v);
            }
        } else if gpu
            && nome.as_deref() == Some("amdgpu")
            && acordada(&pasta.join("device"))
            && let Some(v) = mais_quente(&pasta)
        {
            placa = maior(placa, v);
        }
    }
    if gpu {
        // NVIDIA: o nvidia-smi acorda a placa; só consultar se todas estiverem acordadas.
        let pci = raiz.join("bus").join("pci").join("devices");
        let nvidias: Vec<_> = listar(&pci)
            .into_iter()
            .map(|e| pci.join(e))
            .filter(|d| {
                ler(&d.join("vendor")).as_deref() == Some("0x10de")
                    && ler(&d.join("class")).is_some_and(|c| c.starts_with("0x03"))
            })
            .collect();
        if !nvidias.is_empty()
            && nvidias.iter().all(|d| acordada(d))
            && let Some(v) = nvidia()
        {
            placa = maior(placa, v);
        }
    }
    Temperaturas { cpu, gpu: placa }
}

/// As temperaturas desta máquina.
pub fn ler_do_sistema(gpu: bool) -> Temperaturas {
    ler_temperaturas(
        gpu,
        Path::new("/sys"),
        super::plataforma(),
        &consultar_nvidia_smi,
    )
}

/// Espera o processo terminar dentro do prazo e devolve a saída, ou `None` se demorar
/// (o processo é encerrado) ou sair com erro.
pub fn esperar_saida(mut filho: Child, prazo: Duration) -> Option<Vec<u8>> {
    let leitor = filho.stdout.take().map(|mut s| {
        thread::spawn(move || {
            let mut b = Vec::new();
            let _ = s.read_to_end(&mut b);
            b
        })
    });
    let limite = Instant::now() + prazo;
    let status = loop {
        match filho.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < limite => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = filho.kill();
                let _ = filho.wait();
                break None;
            }
        }
    };
    let saida = leitor.and_then(|h| h.join().ok()).unwrap_or_default();
    status.filter(|s| s.success()).map(|_| saida)
}

static NVIDIA_FALTANDO: AtomicBool = AtomicBool::new(false);

/// Uma execução do nvidia-smi por consulta (Windows, ou sem `/bin/sh`).
fn nvidia_smi_direto() -> Option<f64> {
    if NVIDIA_FALTANDO.load(Ordering::Relaxed) {
        return None;
    }
    let mut cmd = Command::new("nvidia-smi");
    cmd.args(CONSULTA)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(SEM_JANELA);
    }
    let filho = match cmd.spawn() {
        Ok(f) => f,
        Err(e) => {
            if e.kind() == std::io::ErrorKind::NotFound {
                NVIDIA_FALTANDO.store(true, Ordering::Relaxed);
            }
            return None;
        }
    };
    let saida = esperar_saida(filho, PRAZO_NVIDIA)?;
    let texto = String::from_utf8_lossy(&saida);
    valor_mais_alto(texto.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)))
}

struct Aberto {
    filho: Child,
    entrada: ChildStdin,
    linhas: Receiver<String>,
}

#[derive(Default)]
struct Shell {
    aberto: Option<Aberto>,
    faltando: bool,
    direto: bool,
    estouros: u32,
    pausa_ate: Option<Instant>,
}

/// O nvidia-smi por um shell pequeno que fica aberto (Linux): abrir um processo a partir de um
/// servidor com gigabytes de modelos na memória custa caro a cada leitura; a partir do shell
/// custa quase nada. Mesma consulta, mesmo prazo e o mesmo resultado. Uma consulta por vez.
pub struct ShellNvidia {
    comando: String,
    prazo: Duration,
    shell: Mutex<Shell>,
}

impl ShellNvidia {
    pub fn novo(comando: &str, prazo: Duration) -> Self {
        ShellNvidia {
            comando: comando.to_string(),
            prazo,
            shell: Mutex::new(Shell::default()),
        }
    }

    fn abrir(&self) -> std::io::Result<Aberto> {
        let roteiro = format!(
            "while read -r _; do \"$0\" {} 2>/dev/null; echo \"fim $?\"; done",
            CONSULTA.join(" ")
        );
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", &roteiro, &self.comando])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Grupo próprio: ao fechar, o nvidia-smi preso cai junto com o shell.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        let mut filho = cmd.spawn()?;
        let (entrada, saida) = (filho.stdin.take(), filho.stdout.take());
        let (Some(entrada), Some(saida)) = (entrada, saida) else {
            matar_grupo(&mut filho);
            return Err(std::io::Error::other("sem canais"));
        };
        let (tx, linhas) = mpsc::channel();
        thread::spawn(move || {
            for linha in BufReader::new(saida).lines() {
                let Ok(linha) = linha else { break };
                if tx.send(trim_js(&linha).to_string()).is_err() {
                    break;
                }
            }
        });
        Ok(Aberto {
            filho,
            entrada,
            linhas,
        })
    }

    fn fechar(s: &mut Shell) {
        if let Some(mut a) = s.aberto.take() {
            matar_grupo(&mut a.filho);
        }
    }

    /// Prazo estourado: fecha o shell e, depois de vários seguidos, para de tentar por um tempo.
    fn estourou(s: &mut Shell) {
        Self::fechar(s);
        s.estouros += 1;
        if s.estouros >= ESTOUROS_ATE_PAUSAR {
            s.estouros = 0;
            s.pausa_ate = Some(Instant::now() + PAUSA);
        }
    }

    pub fn consultar(&self) -> Option<f64> {
        let mut s = self.shell.lock().unwrap_or_else(|e| e.into_inner());
        if s.faltando || s.pausa_ate.is_some_and(|p| Instant::now() < p) {
            return None;
        }
        if s.direto {
            return nvidia_smi_direto();
        }
        if s.aberto.is_none() {
            match self.abrir() {
                Ok(a) => s.aberto = Some(a),
                // Sem /bin/sh (não deve acontecer no Linux): volta para a consulta direta.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    s.direto = true;
                    return nvidia_smi_direto();
                }
                Err(_) => return None,
            }
        }
        let limite = Instant::now() + self.prazo;
        let a = s.aberto.as_mut()?;
        if a.entrada
            .write_all(b"\n")
            .and_then(|_| a.entrada.flush())
            .is_err()
        {
            Self::fechar(&mut s);
            return None;
        }
        let mut linhas = Vec::new();
        loop {
            let resto = limite.saturating_duration_since(Instant::now());
            match a.linhas.recv_timeout(resto) {
                Ok(linha) => {
                    let codigo = linha
                        .strip_prefix("fim ")
                        .filter(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()));
                    let Some(codigo) = codigo else {
                        linhas.push(linha);
                        continue;
                    };
                    s.estouros = 0;
                    // 127: o shell não achou o comando (nvidia-smi não instalado).
                    if codigo == "127" {
                        s.faltando = true;
                    }
                    return if codigo == "0" {
                        valor_mais_alto(linhas.iter().map(String::as_str))
                    } else {
                        None
                    };
                }
                Err(RecvTimeoutError::Timeout) => {
                    Self::estourou(&mut s);
                    return None;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    Self::fechar(&mut s);
                    return None;
                }
            }
        }
    }
}

/// Encerra o shell e tudo o que ele abriu (o grupo inteiro, no Unix).
fn matar_grupo(filho: &mut Child) {
    #[cfg(unix)]
    if let Ok(pid) = libc::pid_t::try_from(filho.id()) {
        // SAFETY: só manda um sinal; o grupo `pid` foi criado por `process_group(0)` em `abrir`
        // e ainda não foi colhido (o `wait` vem depois), então o número não foi reaproveitado.
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
    let _ = filho.kill();
    let _ = filho.wait();
}

impl Drop for ShellNvidia {
    fn drop(&mut self) {
        Self::fechar(self.shell.get_mut().unwrap_or_else(|e| e.into_inner()));
    }
}

/// Temperatura da placa NVIDIA mais quente (Linux pelo shell aberto, os outros direto).
pub fn consultar_nvidia_smi() -> Option<f64> {
    static SHELL: LazyLock<ShellNvidia> =
        LazyLock::new(|| ShellNvidia::novo("nvidia-smi", PRAZO_NVIDIA));
    if super::plataforma() != "linux" {
        return nvidia_smi_direto();
    }
    SHELL.consultar()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::cell::Cell;
    #[cfg(unix)]
    use std::path::PathBuf;

    #[cfg(unix)]
    fn pasta(nome: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("koma-{nome}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    // A árvore do /sys do Linux: os nomes dos aparelhos PCI têm `:`, que o Windows não aceita.
    #[cfg(unix)]
    fn sysfs(nome: &str, nvidia: &str, amd: &str) -> PathBuf {
        let raiz = pasta(nome);
        let escrever = |arquivo: &str, valor: &str| {
            let p = raiz.join(arquivo);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, valor).unwrap();
        };
        escrever("class/hwmon/hwmon8/name", "coretemp\n");
        escrever("class/hwmon/hwmon8/temp1_input", "93000\n");
        escrever("class/hwmon/hwmon8/temp2_input", "77000\n");
        escrever("class/hwmon/hwmon4/name", "alienware_wmi\n");
        escrever("class/hwmon/hwmon4/temp1_input", "99000\n");
        escrever("class/hwmon/hwmon5/name", "amdgpu\n");
        escrever("class/hwmon/hwmon5/temp1_input", "65000\n");
        escrever(
            "class/hwmon/hwmon5/device/power/runtime_status",
            &format!("{amd}\n"),
        );
        escrever("bus/pci/devices/0000:00:02.0/vendor", "0x8086\n");
        escrever("bus/pci/devices/0000:00:02.0/class", "0x030000\n");
        escrever("bus/pci/devices/0000:01:00.0/vendor", "0x10de\n");
        escrever("bus/pci/devices/0000:01:00.0/class", "0x030000\n");
        escrever(
            "bus/pci/devices/0000:01:00.0/power/runtime_status",
            &format!("{nvidia}\n"),
        );
        escrever("bus/pci/devices/0000:01:00.1/vendor", "0x10de\n");
        escrever("bus/pci/devices/0000:01:00.1/class", "0x040300\n");
        raiz
    }

    fn t(cpu: Option<f64>, gpu: Option<f64>) -> Temperaturas {
        Temperaturas { cpu, gpu }
    }

    #[cfg(unix)]
    #[test]
    fn nao_acorda_placa_suspensa() {
        let raiz = sysfs("suspensa", "suspended", "suspended");
        let chamadas = Cell::new(0);
        let smi = || {
            chamadas.set(chamadas.get() + 1);
            Some(72.0)
        };
        assert_eq!(
            ler_temperaturas(true, &raiz, "linux", &smi),
            t(Some(93.0), None)
        );
        assert_eq!(chamadas.get(), 0);
        fs::remove_dir_all(raiz).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn le_a_placa_acordada_so_quando_o_perfil_usa() {
        let raiz = sysfs("acordada", "active", "active");
        let chamadas = Cell::new(0);
        let smi = || {
            chamadas.set(chamadas.get() + 1);
            Some(72.0)
        };
        assert_eq!(
            ler_temperaturas(true, &raiz, "linux", &smi),
            t(Some(93.0), Some(72.0))
        );
        assert_eq!(
            ler_temperaturas(false, &raiz, "linux", &smi),
            t(Some(93.0), None)
        );
        assert_eq!(chamadas.get(), 1);
        // Sem o nvidia-smi, a AMD acordada ainda conta.
        assert_eq!(
            ler_temperaturas(true, &raiz, "linux", &|| None),
            t(Some(93.0), Some(65.0))
        );
        fs::remove_dir_all(raiz).unwrap();
    }

    #[test]
    fn windows_so_a_placa() {
        let raiz = Path::new("/nada");
        assert_eq!(
            ler_temperaturas(true, raiz, "win32", &|| Some(70.0)),
            t(None, Some(70.0))
        );
        assert_eq!(
            ler_temperaturas(false, raiz, "win32", &|| Some(70.0)),
            t(None, None)
        );
        assert_eq!(
            ler_temperaturas(true, raiz, "darwin", &|| Some(70.0)),
            t(None, None)
        );
    }

    #[cfg(unix)]
    fn falso(nome: &str, corpo: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = pasta(nome);
        let script = dir.join("nvidia-smi");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\necho x >> \"{}/calls\"\n[ \"$1\" = --query-gpu=temperature.gpu ] || exit 9\n{corpo}\n",
                dir.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    #[cfg(unix)]
    fn chamadas(script: &Path) -> usize {
        fs::read_to_string(script.with_file_name("calls")).map_or(0, |t| t.lines().count())
    }

    #[cfg(unix)]
    #[test]
    fn shell_aberto_responde_cada_consulta() {
        let script = falso("smi-ok", "echo 61; echo 74");
        let smi = ShellNvidia::novo(script.to_str().unwrap(), PRAZO_NVIDIA);
        assert_eq!(smi.consultar(), Some(74.0));
        let (a, b) = thread::scope(|s| {
            let a = s.spawn(|| smi.consultar());
            let b = s.spawn(|| smi.consultar());
            (a.join().unwrap(), b.join().unwrap())
        });
        assert_eq!((a, b), (Some(74.0), Some(74.0)));
        assert_eq!(chamadas(&script), 3);
        drop(smi);
        fs::remove_dir_all(script.parent().unwrap()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn shell_aberto_erro_vira_nulo_e_continua() {
        let script = falso(
            "smi-erro",
            "[ -e \"$(dirname \"$0\")/ok\" ] || { touch \"$(dirname \"$0\")/ok\"; exit 3; }; echo 70",
        );
        let smi = ShellNvidia::novo(script.to_str().unwrap(), PRAZO_NVIDIA);
        assert_eq!(smi.consultar(), None);
        assert_eq!(smi.consultar(), Some(70.0));
        drop(smi);
        fs::remove_dir_all(script.parent().unwrap()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn shell_aberto_sem_o_comando() {
        let dir = pasta("smi-sem");
        let smi = ShellNvidia::novo(dir.join("nao-existe").to_str().unwrap(), PRAZO_NVIDIA);
        assert_eq!(smi.consultar(), None);
        assert!(smi.shell.lock().unwrap().faltando);
        assert_eq!(smi.consultar(), None);
        drop(smi);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn shell_aberto_demorado_e_recomecado() {
        let script = falso(
            "smi-lento",
            "[ -e \"$(dirname \"$0\")/ok\" ] || { touch \"$(dirname \"$0\")/ok\"; sleep 5; }; echo 66",
        );
        let smi = ShellNvidia::novo(script.to_str().unwrap(), Duration::from_millis(300));
        let inicio = Instant::now();
        assert_eq!(smi.consultar(), None);
        assert!(inicio.elapsed() < Duration::from_secs(2));
        assert_eq!(smi.consultar(), Some(66.0));
        drop(smi);
        fs::remove_dir_all(script.parent().unwrap()).unwrap();
    }

    /// O processo segue vivo (nem morto nem zumbi)?
    #[cfg(unix)]
    fn vivo(pid: &str) -> bool {
        fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|t| {
            t.rsplit(')')
                .next()
                .is_some_and(|r| !r.trim_start().starts_with('Z'))
        })
    }

    #[cfg(unix)]
    #[test]
    fn shell_preso_cai_com_o_grupo_e_descansa() {
        let script = falso(
            "smi-preso",
            "echo $$ > \"$(dirname \"$0\")/pid\"; exec sleep 30",
        );
        let smi = ShellNvidia::novo(script.to_str().unwrap(), Duration::from_millis(300));
        assert_eq!(smi.consultar(), None);
        let pid = fs::read_to_string(script.with_file_name("pid")).unwrap();
        let pid = pid.trim();
        let limite = Instant::now() + Duration::from_secs(2);
        while vivo(pid) && Instant::now() < limite {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(!vivo(pid), "o nvidia-smi preso ficou vivo");
        // Três estouros seguidos: para de tentar por um tempo, sem abrir nada.
        assert_eq!(smi.consultar(), None);
        assert_eq!(smi.consultar(), None);
        assert_eq!(chamadas(&script), 3);
        let inicio = Instant::now();
        assert_eq!(smi.consultar(), None);
        assert!(inicio.elapsed() < Duration::from_millis(100));
        assert_eq!(chamadas(&script), 3);
        assert!(smi.shell.lock().unwrap().aberto.is_none());
        drop(smi);
        fs::remove_dir_all(script.parent().unwrap()).unwrap();
    }

    #[test]
    fn maior_valor_das_linhas() {
        assert_eq!(valor_mais_alto(["61", " 74 ", "", "x", "-3"]), Some(74.0));
        assert_eq!(valor_mais_alto(["", "0"]), None);
    }

    /// `cargo test -p koma -- --ignored temperaturas_desta_maquina --nocapture`
    #[test]
    #[ignore]
    fn temperaturas_desta_maquina() {
        println!("com placa: {}", ler_do_sistema(true).json());
        println!("sem placa: {}", ler_do_sistema(false).json());
        println!("nvidia-smi: {:?}", consultar_nvidia_smi());
    }
}
