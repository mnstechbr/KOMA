//! Dispositivo externo (`lib/backend/storage/disk.ts`): HD, SSD, pendrive ou pasta de rede. A pasta
//! do KOMA nele leva um `koma-disco.json` com um código único, e é por ele que o KOMA o reconhece
//! mesmo se o ponto de montagem mudar. As cópias são diretas, sem rclone.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::Ajustes;
use super::rclone::Saida;

pub const PREFIXO: &str = "koma-disk:";
pub const MARCADOR: &str = "koma-disco.json";
/// `DISK_MISSING`: a resposta quando o dispositivo não está conectado.
pub const FALTANDO: &str = "KOMA_DISK_MISSING";

/// `${arquivo}.partial` e afins.
pub fn com_sufixo(p: &Path, sufixo: &str) -> PathBuf {
    let mut s = p.as_os_str().to_os_string();
    s.push(sufixo);
    s.into()
}

/// `subdirectories(root)`: pastas de verdade (sem seguir atalhos), em ordem de nome.
fn subpastas(raiz: &Path) -> Vec<PathBuf> {
    let Ok(lidas) = std::fs::read_dir(raiz) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = lidas
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

/// `candidateMounts()`: onde o sistema monta dispositivos removíveis; `KOMA_DISK_ROOTS` troca a lista.
pub fn pontos() -> Vec<PathBuf> {
    if let Some(raizes) = std::env::var_os("KOMA_DISK_ROOTS").filter(|r| !r.is_empty()) {
        return std::env::split_paths(&raizes)
            .filter(|r| !r.as_os_str().is_empty())
            .flat_map(|r| subpastas(&r))
            .collect();
    }
    if cfg!(windows) {
        let sistema = std::env::var("SystemDrive")
            .unwrap_or_else(|_| "C:".into())
            .to_uppercase();
        return ('D'..='Z')
            .map(|l| PathBuf::from(format!("{l}:\\")))
            .filter(|r| !r.to_string_lossy().starts_with(&sistema) && r.is_dir())
            .collect();
    }
    if cfg!(target_os = "macos") {
        return subpastas(Path::new("/Volumes"));
    }
    // shortcut: o nome do usuário vem de $USER (a versão anterior do KOMA pergunta ao sistema); basta no desktop.
    let usuario = std::env::var("USER").unwrap_or_default();
    let mut v = subpastas(&Path::new("/run/media").join(&usuario));
    v.extend(subpastas(&Path::new("/media").join(&usuario)));
    v.extend(
        subpastas(Path::new("/media"))
            .into_iter()
            .filter(|d| d.file_name().is_none_or(|n| n.to_string_lossy() != usuario)),
    );
    v.extend(subpastas(Path::new("/mnt")));
    v
}

/// `readMarker(mount, folder)`: o código do dispositivo, se a pasta tem um marcador válido.
pub fn ler_marcador(ponto: &Path, pasta: &str) -> Option<String> {
    let texto = std::fs::read_to_string(ponto.join(pasta).join(MARCADOR)).ok()?;
    let v: Value = serde_json::from_str(&texto).ok()?;
    let id = v["id"].as_str()?;
    (v["format"] == "koma-disco/1" && super::id_valido(id)).then(|| id.to_string())
}

/// `mountedPaths()`: a tabela de montagem do Linux, sem tocar no disco.
fn montados() -> Option<Vec<PathBuf>> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let texto = std::fs::read_to_string("/proc/self/mounts").ok()?;
    let desfazer = |campo: &str| {
        let b = campo.as_bytes();
        let mut saida = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            let octal = b
                .get(i + 1..i + 4)
                .filter(|o| b[i] == b'\\' && o.iter().all(|c| (b'0'..=b'7').contains(c)));
            if let Some(o) = octal {
                saida.push(
                    o.iter()
                        .fold(0u8, |n, c| n.wrapping_mul(8).wrapping_add(c - b'0')),
                );
                i += 4;
            } else {
                saida.push(b[i]);
                i += 1;
            }
        }
        PathBuf::from(String::from_utf8_lossy(&saida).into_owned())
    };
    Some(
        texto
            .split('\n')
            .filter_map(|l| l.split(' ').nth(1))
            .filter(|c| !c.is_empty())
            .map(desfazer)
            .collect(),
    )
}

type Achado = (Option<PathBuf>, Instant);
static ACHADOS: Mutex<BTreeMap<String, Achado>> = Mutex::new(BTreeMap::new());
static LISTADOS: Mutex<Option<(String, Instant, Vec<Value>)>> = Mutex::new(None);

/// `findDisk(settings)`: onde o dispositivo está agora, ou `None`. Depois de achado, só olha a
/// tabela de montagem enquanto ele continuar montado (um HD parado pode dormir).
pub fn achar(a: &Ajustes) -> Option<PathBuf> {
    if a.disco_id.is_empty() {
        return None;
    }
    let guardado = ACHADOS.lock().unwrap().get(&a.disco_id).cloned();
    if let Some((Some(ponto), _)) = &guardado
        && montados().is_some_and(|m| m.contains(ponto))
    {
        return Some(ponto.clone());
    }
    if let Some((ponto, quando)) = &guardado
        && quando.elapsed() < Duration::from_secs(5)
    {
        return ponto.clone();
    }
    let lugares = [
        Some(PathBuf::from(&a.disco_caminho)),
        guardado.and_then(|g| g.0),
    ]
    .into_iter()
    .flatten()
    .filter(|p| !p.as_os_str().is_empty())
    .chain(pontos());
    let ponto = lugares
        .into_iter()
        .find(|p| ler_marcador(p, &a.pasta).as_deref() == Some(a.disco_id.as_str()));
    ACHADOS
        .lock()
        .unwrap()
        .insert(a.disco_id.clone(), (ponto.clone(), Instant::now()));
    ponto
}

/// `forgetDiskCache()`.
pub fn esquecer() {
    ACHADOS.lock().unwrap().clear();
    *LISTADOS.lock().unwrap() = None;
}

/// `diskSpace(mount)`: `{ total, free, used }` em bytes.
#[cfg(unix)]
pub fn espaco(ponto: &Path) -> Option<Value> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(ponto.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` é um caminho terminado em zero e `s` é uma estrutura válida para o sistema preencher.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let (b, blocos) = (s.f_bsize as u64, s.f_blocks as u64);
    Some(
        json!({ "total": blocos * b, "free": s.f_bavail as u64 * b, "used": (blocos - s.f_bfree as u64) * b }),
    )
}

/// `diskSpace(mount)`: no Windows, pelo `GetDiskFreeSpaceExW` da unidade.
#[cfg(windows)]
pub fn espaco(ponto: &Path) -> Option<Value> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            pasta: *const u16,
            livre_para_mim: *mut u64,
            total: *mut u64,
            livre: *mut u64,
        ) -> i32;
    }
    let largo: Vec<u16> = ponto.as_os_str().encode_wide().chain([0]).collect();
    let (mut meu, mut total, mut livre) = (0u64, 0u64, 0u64);
    // SAFETY: `largo` termina em zero e os três ponteiros apontam para u64 válidos.
    if unsafe { GetDiskFreeSpaceExW(largo.as_ptr(), &mut meu, &mut total, &mut livre) } == 0 {
        return None;
    }
    Some(json!({ "total": total, "free": meu, "used": total.saturating_sub(livre) }))
}

/// `diskSpace(mount)`.
#[cfg(not(any(unix, windows)))]
pub fn espaco(_ponto: &Path) -> Option<Value> {
    None
}

/// `diskLabel(mount)`.
pub fn rotulo(ponto: &Path) -> String {
    let texto = ponto.to_string_lossy();
    let sem_barra = texto.trim_end_matches(['/', '\\']);
    match sem_barra.rsplit(['/', '\\']).next() {
        Some(n) if !n.is_empty() => n.to_string(),
        _ => texto.into_owned(),
    }
}

fn caminho(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// `listDisks(folder)`: os dispositivos conectados agora (guardado por 1 min para não acordar HDs).
pub fn listar(pasta: &str) -> Vec<Value> {
    let pontos = pontos();
    let mut lista = LISTADOS.lock().unwrap();
    if let Some((p, quando, discos)) = lista.as_ref()
        && p == pasta
        && quando.elapsed() < Duration::from_secs(60)
        && discos.len() == pontos.len()
        && discos
            .iter()
            .zip(&pontos)
            .all(|(d, m)| d["path"] == caminho(m).as_str())
    {
        return discos.clone();
    }
    let discos: Vec<Value> = pontos
        .iter()
        .map(|m| {
            let e = espaco(m);
            let campo = |k: &str| e.as_ref().map_or(Value::Null, |e| e[k].clone());
            json!({
                "path": caminho(m),
                "label": rotulo(m),
                "total": campo("total"),
                "free": campo("free"),
                "hasKoma": ler_marcador(m, pasta).is_some(),
            })
        })
        .collect();
    *lista = Some((pasta.to_string(), Instant::now(), discos.clone()));
    discos
}

/// `path.resolve` sem tocar no disco.
pub fn normalizar(base: &Path, p: &Path) -> PathBuf {
    let mut saida = PathBuf::new();
    for c in base.join(p).components() {
        match c {
            Component::ParentDir => {
                if saida.parent().is_some() {
                    saida.pop();
                }
            }
            Component::CurDir => {}
            outro => saida.push(outro),
        }
    }
    saida
}

/// `inside(parent, child)`: o mesmo caminho ou algo dentro dele.
fn dentro(pai: &Path, filho: &Path) -> bool {
    filho.starts_with(pai)
}

/// `setupDisk(mount, folder)`: prepara a pasta do KOMA no dispositivo e devolve o código dele;
/// reaproveita o marcador que já estiver lá.
pub fn preparar(dados: &Path, ponto: &str, pasta: &str) -> Result<Value, &'static str> {
    let alvo = normalizar(Path::new("/"), Path::new(ponto));
    if !super::absoluto(ponto) || !alvo.is_dir() {
        return Err("Este dispositivo não está disponível.");
    }
    let biblioteca = normalizar(Path::new("/"), dados);
    if dentro(&biblioteca, &alvo) || dentro(&alvo, &biblioteca) {
        return Err("Escolha um dispositivo diferente da pasta da biblioteca.");
    }
    let resposta = |id: String| json!({ "id": id, "path": caminho(&alvo), "label": rotulo(&alvo) });
    if let Some(id) = ler_marcador(&alvo, pasta) {
        return Ok(resposta(id));
    }
    let pasta_koma = alvo.join(pasta);
    let gravar = || -> std::io::Result<String> {
        std::fs::create_dir_all(&pasta_koma)?;
        let mut b = [0u8; 16];
        getrandom::fill(&mut b).map_err(std::io::Error::other)?;
        b[6] = (b[6] & 0x0f) | 0x40;
        b[8] = (b[8] & 0x3f) | 0x80;
        let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
        let id = format!(
            "{}-{}-{}-{}-{}",
            &h[..8],
            &h[8..12],
            &h[12..16],
            &h[16..20],
            &h[20..]
        );
        let marcador = json!({ "format": "koma-disco/1", "id": id, "createdAt": crate::banco::iso(crate::banco::agora_ms()) });
        let arquivo = pasta_koma.join(MARCADOR);
        let parcial = com_sufixo(&arquivo, ".partial");
        std::fs::write(
            &parcial,
            serde_json::to_string_pretty(&marcador).unwrap_or_default(),
        )?;
        std::fs::rename(parcial, arquivo)?;
        Ok(id)
    };
    match gravar() {
        Ok(id) => {
            esquecer();
            Ok(resposta(id))
        }
        Err(_) => Err(
            "Não foi possível gravar no dispositivo. Confira se ele não está protegido contra gravação.",
        ),
    }
}

/// `resolveRemote(mount, remote)`: o arquivo dentro do dispositivo, nunca fora dele.
fn resolver(ponto: &Path, remoto: &str) -> std::io::Result<PathBuf> {
    let base = normalizar(Path::new("/"), ponto);
    let alvo = normalizar(&base, Path::new(&remoto[PREFIXO.len()..]));
    if !dentro(&base, &alvo) || alvo == base {
        return Err(std::io::Error::other("Caminho inválido no dispositivo."));
    }
    Ok(alvo)
}

/// `sha1File(file)`.
pub fn sha1_arquivo(arquivo: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(arquivo)?;
    let mut s = super::cbz::Sha1::default();
    let mut b = vec![0u8; 1 << 20];
    loop {
        match f.read(&mut b)? {
            0 => return Ok(s.hex()),
            n => s.atualizar(&b[..n]),
        }
    }
}

/// `copyAtomic(from, to)`: grava um `.partial` primeiro; uma cópia interrompida nunca conta.
fn copiar_atomico(de: &Path, para: &Path) -> std::io::Result<()> {
    if let Some(pai) = para.parent() {
        std::fs::create_dir_all(pai)?;
    }
    let parcial = com_sufixo(para, ".partial");
    let r = std::fs::copy(de, &parcial)
        .and_then(|_| {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&parcial)?
                .sync_all()
        })
        .and_then(|_| std::fs::rename(&parcial, para));
    if r.is_err() {
        let _ = std::fs::remove_file(&parcial);
    }
    r
}

fn saida(ok: bool, stdout: String, stderr: &str) -> Saida {
    Saida {
        ok,
        stdout,
        stderr: stderr.into(),
        faltando: false,
    }
}

/// `runDisk(settings, args)`: os mesmos comandos do rclone (`copyto`, `lsjson`) e `sha1`.
pub fn rodar(a: &Ajustes, args: &[String]) -> Saida {
    let Some(ponto) = achar(a) else {
        return saida(false, String::new(), FALTANDO);
    };
    let remoto = |s: &str| s.starts_with(PREFIXO);
    let r = match args {
        [c, de, para, ..] if c == "copyto" && !de.is_empty() && !para.is_empty() => if remoto(para)
        {
            resolver(&ponto, para).and_then(|p| copiar_atomico(Path::new(de), &p))
        } else if remoto(de) {
            resolver(&ponto, de).and_then(|d| copiar_atomico(&d, Path::new(para)))
        } else {
            return saida(false, String::new(), "unexpected");
        }
        .map(|_| String::new()),
        [c, alvo, ..] if c == "lsjson" && remoto(alvo) => {
            resolver(&ponto, alvo).and_then(|f| match std::fs::metadata(&f) {
                Ok(m) => Ok(format!("[{{\"Size\":{}}}]", m.len())),
                Err(_) if !f.exists() => Ok("[]".into()),
                Err(e) => Err(e),
            })
        }
        [c, alvo, ..] if c == "sha1" && remoto(alvo) => {
            resolver(&ponto, alvo).and_then(|f| sha1_arquivo(&f))
        }
        _ => return saida(false, String::new(), "unexpected"),
    };
    match r {
        Ok(texto) => saida(true, texto, ""),
        Err(e) => {
            // Dispositivo removido no meio da operação.
            ACHADOS.lock().unwrap().remove(&a.disco_id);
            if achar(a).is_none() {
                return saida(false, String::new(), FALTANDO);
            }
            use std::io::ErrorKind as K;
            let motivo = match e.kind() {
                K::StorageFull => "insufficient space",
                K::ReadOnlyFilesystem | K::PermissionDenied => "read-only",
                _ => "disk error",
            };
            saida(false, String::new(), motivo)
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Um dispositivo de mentira numa pasta temporária, já com o marcador.
    pub fn dispositivo(nome: &str) -> (PathBuf, Ajustes) {
        let raiz =
            std::env::temp_dir().join(format!("koma-teste-disco-{nome}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&raiz);
        let ponto = raiz.join("HD");
        std::fs::create_dir_all(&ponto).unwrap();
        let v = preparar(&raiz.join("biblioteca"), &ponto.to_string_lossy(), "KOMA").unwrap();
        let a = Ajustes {
            provedor: "disk".into(),
            disco_id: v["id"].as_str().unwrap().into(),
            disco_nome: "HD".into(),
            disco_caminho: ponto.to_string_lossy().into(),
            ..Ajustes::default()
        };
        (raiz, a)
    }

    #[test]
    fn prepara_e_acha_o_dispositivo() {
        let (raiz, a) = dispositivo("achar");
        let ponto = raiz.join("HD");
        assert!(super::super::id_valido(&a.disco_id) && a.disco_id.as_bytes()[14] == b'4');
        let marcador = std::fs::read_to_string(ponto.join("KOMA").join(MARCADOR)).unwrap();
        assert!(
            marcador.starts_with("{\n  \"format\": \"koma-disco/1\",\n  \"id\": "),
            "{marcador}"
        );
        // De novo: reaproveita o mesmo código.
        let v = preparar(&raiz.join("biblioteca"), &ponto.to_string_lossy(), "KOMA").unwrap();
        assert_eq!(
            (v["id"].as_str().unwrap(), v["label"].as_str().unwrap()),
            (a.disco_id.as_str(), "HD")
        );
        assert_eq!(achar(&a), Some(ponto.clone()));
        assert_eq!(
            preparar(&ponto.join("x"), &ponto.to_string_lossy(), "KOMA").unwrap_err(),
            "Escolha um dispositivo diferente da pasta da biblioteca."
        );
        assert_eq!(
            preparar(&raiz, "relativo", "KOMA").unwrap_err(),
            "Este dispositivo não está disponível."
        );
        assert!(espaco(&ponto).is_some_and(|e| e["total"].as_u64() > Some(0)));
        std::fs::remove_dir_all(raiz).unwrap();
    }

    #[test]
    fn copia_confere_e_nao_sai_do_dispositivo() {
        let (raiz, a) = dispositivo("copiar");
        let origem = raiz.join("a.cbz");
        std::fs::write(&origem, b"abc").unwrap();
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let o = origem.to_string_lossy().to_string();
        assert!(rodar(&a, &args(&["copyto", &o, "koma-disk:KOMA/Obra/1.cbz"])).ok);
        assert!(raiz.join("HD/KOMA/Obra/1.cbz").exists());
        assert_eq!(
            rodar(&a, &args(&["lsjson", "koma-disk:KOMA/Obra/1.cbz"])).stdout,
            r#"[{"Size":3}]"#
        );
        assert_eq!(
            rodar(&a, &args(&["lsjson", "koma-disk:KOMA/nada.cbz"])).stdout,
            "[]"
        );
        assert_eq!(
            rodar(&a, &args(&["sha1", "koma-disk:KOMA/Obra/1.cbz"])).stdout,
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        let volta = raiz.join("volta.cbz").to_string_lossy().to_string();
        assert!(rodar(&a, &args(&["copyto", "koma-disk:KOMA/Obra/1.cbz", &volta])).ok);
        assert_eq!(std::fs::read(&volta).unwrap(), b"abc");
        // Nada fora do dispositivo.
        let fora = rodar(&a, &args(&["copyto", &o, "koma-disk:../fora.cbz"]));
        assert_eq!((fora.ok, fora.stderr.as_str()), (false, "disk error"));
        assert!(!raiz.join("fora.cbz").exists());
        assert_eq!(
            rodar(&a, &args(&["lsjson", "koma-disk:"])).stderr,
            "disk error"
        );
        assert_eq!(
            rodar(&a, &args(&["delete", "koma-disk:KOMA"])).stderr,
            "unexpected"
        );
        // Dispositivo desconectado.
        std::fs::remove_dir_all(raiz.join("HD")).unwrap();
        esquecer();
        assert_eq!(
            rodar(&a, &args(&["lsjson", "koma-disk:KOMA/Obra/1.cbz"])).stderr,
            FALTANDO
        );
        std::fs::remove_dir_all(raiz).unwrap();
    }

    #[test]
    fn rotulos_e_caminhos() {
        assert_eq!(
            rotulo(Path::new("/run/media/eu/TOSHIBA EXT/")),
            "TOSHIBA EXT"
        );
        assert_eq!(rotulo(Path::new("/")), "/");
        assert_eq!(
            normalizar(Path::new("/a"), Path::new("b/../../../c")),
            PathBuf::from("/c")
        );
        assert_eq!(
            com_sufixo(Path::new("/a/b.cbz"), ".partial"),
            PathBuf::from("/a/b.cbz.partial")
        );
    }
}
