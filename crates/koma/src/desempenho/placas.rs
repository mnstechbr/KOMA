//! Nomes das placas de vídeo para a tela de Preferências (`spec-reading.md` §16.3). Sem a janela do
//! Electron, a lista vem do sistema: no Linux, `/sys/class/drm` com os nomes do `pci.ids`; no
//! Windows, `Win32_VideoController`. Ela sai no mesmo formato de `KOMA_GPUS` e passa pelas mesmas
//! regras de nome e tipo (`graphicsCards`).

use std::path::Path;
use std::sync::OnceLock;

use serde_json::{Value, json};

use crate::biblioteca::{numero_js, verdade};
use crate::chaves::trim_js;

#[derive(Clone, Debug, PartialEq)]
pub struct Cartao {
    pub name: String,
    /// `dedicated`, `integrated` ou nenhum.
    pub kind: Option<&'static str>,
    pub active: bool,
}

impl Cartao {
    pub fn json(&self) -> Value {
        json!({ "name": self.name, "kind": self.kind, "active": self.active })
    }
}

/// Uma placa como o Electron a descreve (`app.getGPUInfo('basic').gpuDevice`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlacaBruta {
    pub vendor_id: u32,
    pub device_id: u32,
    pub vendor_string: String,
    pub device_string: String,
    pub active: bool,
}

impl PlacaBruta {
    fn json(&self) -> Value {
        json!({
            "vendorId": self.vendor_id,
            "deviceId": self.device_id,
            "vendorString": self.vendor_string,
            "deviceString": self.device_string,
            "active": self.active,
        })
    }
}

/// A lista no formato de `KOMA_GPUS`.
pub fn json_electron(placas: &[PlacaBruta]) -> String {
    Value::Array(placas.iter().map(PlacaBruta::json).collect()).to_string()
}

/// `Number(x)` do JavaScript para um valor JSON.
fn numero_de(v: &Value) -> f64 {
    match v {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => numero_js(s),
        Value::Array(a) if a.is_empty() => 0.0,
        Value::Array(a) if a.len() == 1 => numero_de(&a[0]),
        Value::Object(_) | Value::Array(_) => f64::NAN,
    }
}

/// `String(x)` para números e textos (o que a placa pode trazer).
fn texto_de(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e21 => format!("{}", f as i64),
            _ => n.to_string(),
        },
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".into(),
        Value::Array(_) => String::new(),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// `(x || 0).toString(16).padStart(4, '0')`.
fn hex4(v: Option<&Value>) -> String {
    let h = match v.filter(|v| verdade(v)) {
        None => "0".to_string(),
        Some(Value::Number(n)) => match n.as_f64() {
            // shortcut: números com fração saem em decimal; a janela e o sistema só dão inteiros.
            Some(f) if f.fract() == 0.0 && f.abs() < 9e15 => {
                let i = f as i64;
                if i < 0 {
                    format!("-{:x}", -i)
                } else {
                    format!("{i:x}")
                }
            }
            _ => n.to_string(),
        },
        Some(outro) => texto_de(outro),
    };
    format!("{h:0>4}")
}

fn palavra(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Posições onde `agulha` (minúscula) começa em `s` (já em minúsculas ASCII).
fn posicoes<'a>(s: &'a [u8], agulha: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    (0..s.len()).filter(move |&i| s[i..].starts_with(agulha))
}

/// `/\bArc\b/i`
fn tem_arc(s: &[u8]) -> bool {
    posicoes(s, b"arc")
        .any(|i| (i == 0 || !palavra(s[i - 1])) && s.get(i + 3).is_none_or(|&b| !palavra(b)))
}

/// `/Radeon(\(TM\))? Graphics|Vega \d+ Graphics|Radeon \d{3}M\b/i`
fn amd_integrada(s: &[u8]) -> bool {
    let radeon = posicoes(s, b"radeon").any(|i| {
        let r = &s[i + 6..];
        if r.starts_with(b" graphics") || r.starts_with(b"(tm) graphics") {
            return true;
        }
        r.len() >= 5
            && r[0] == b' '
            && r[1..4].iter().all(u8::is_ascii_digit)
            && r[4] == b'm'
            && r.get(5).is_none_or(|&b| !palavra(b))
    });
    radeon
        || posicoes(s, b"vega ").any(|i| {
            let r = &s[i + 5..];
            let d = r.iter().take_while(|b| b.is_ascii_digit()).count();
            d > 0 && r[d..].starts_with(b" graphics")
        })
}

/// `graphicsCards`: a lista de `KOMA_GPUS` (texto JSON) com nome, tipo e se é a da tela.
pub fn cartoes(bruto: Option<&str>) -> Vec<Cartao> {
    let bruto = bruto.filter(|b| !b.is_empty()).unwrap_or("[]");
    let Ok(Value::Array(lista)) = serde_json::from_str::<Value>(bruto) else {
        return Vec::new();
    };
    lista
        .iter()
        .filter_map(|v| v.as_object())
        .filter(|c| {
            c.get("vendorId").is_some_and(verdade) || c.get("deviceString").is_some_and(verdade)
        })
        .map(|c| {
            let vendor_id = c.get("vendorId").filter(|v| verdade(v));
            let chave = vendor_id.map_or("0".into(), texto_de);
            let vendor = match chave.as_str() {
                "4318" => "NVIDIA".to_string(),
                "4098" => "AMD".to_string(),
                "32902" => "Intel".to_string(),
                _ => c
                    .get("vendorString")
                    .filter(|v| verdade(v))
                    .map_or(String::new(), texto_de),
            };
            // shortcut: um deviceString que não é texto lança na versão anterior do KOMA; aqui vale vazio.
            let nome = match c.get("deviceString") {
                Some(Value::String(s)) => trim_js(s).to_string(),
                _ => String::new(),
            };
            let nome = if nome.is_empty() {
                let hex = hex4(c.get("deviceId"));
                [vendor, hex]
                    .into_iter()
                    .filter(|p| !p.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            } else {
                nome
            };
            let device = c
                .get("deviceId")
                .filter(|v| verdade(v))
                .map_or(0.0, numero_de);
            let id = c.get("vendorId").and_then(Value::as_f64);
            let baixo = nome.to_ascii_lowercase();
            let b = baixo.as_bytes();
            let kind = match id {
                Some(4318.0) => Some("dedicated"),
                Some(32902.0) => Some(
                    if tem_arc(b)
                        || (0x5690 as f64..=0x56ff as f64).contains(&device)
                        || (0xe200 as f64..=0xe2ff as f64).contains(&device)
                    {
                        "dedicated"
                    } else {
                        "integrated"
                    },
                ),
                Some(4098.0) => {
                    if amd_integrada(b) {
                        Some("integrated")
                    } else if posicoes(b, b"radeon").next().is_some()
                        || posicoes(b, b"firepro").next().is_some()
                    {
                        Some("dedicated")
                    } else {
                        None
                    }
                }
                _ => None,
            };
            Cartao {
                name: nome,
                kind,
                active: c.get("active").is_some_and(verdade),
            }
        })
        .collect()
}

// ------------------------------------------------------------------ o sistema

/// As placas desta máquina, lidas uma vez por abertura do app.
pub fn placas() -> &'static [PlacaBruta] {
    static PLACAS: OnceLock<Vec<PlacaBruta>> = OnceLock::new();
    PLACAS.get_or_init(ler_placas)
}

/// O que a tela mostra, das placas desta máquina.
pub fn cartoes_da_maquina() -> &'static [Cartao] {
    static CARTOES: OnceLock<Vec<Cartao>> = OnceLock::new();
    CARTOES.get_or_init(|| cartoes(Some(&json_electron(placas()))))
}

#[cfg(target_os = "linux")]
fn ler_placas() -> Vec<PlacaBruta> {
    let ids = ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids"]
        .into_iter()
        .find(|p| Path::new(p).is_file());
    placas_linux(Path::new("/sys/class/drm"), ids.map(Path::new))
}

#[cfg(windows)]
fn ler_placas() -> Vec<PlacaBruta> {
    placas_windows().unwrap_or_default()
}

#[cfg(not(any(target_os = "linux", windows)))]
fn ler_placas() -> Vec<PlacaBruta> {
    Vec::new()
}

fn ler(p: &Path) -> Option<String> {
    std::fs::read_to_string(p)
        .ok()
        .map(|t| t.trim().to_string())
}

fn hex(t: &str) -> Option<u32> {
    u32::from_str_radix(t.trim_start_matches("0x"), 16).ok()
}

/// `card0`, `card1`… de `drm` (sem os conectores `card0-eDP-1`), na ordem dos números.
pub fn placas_linux(drm: &Path, pci_ids: Option<&Path>) -> Vec<PlacaBruta> {
    let mut cards: Vec<(u32, std::path::PathBuf)> = std::fs::read_dir(drm)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let nome = e.file_name().into_string().ok()?;
            let n = nome.strip_prefix("card")?;
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some((n.parse().ok()?, e.path()))
        })
        .collect();
    cards.sort();
    let texto_ids = pci_ids
        .and_then(|p| std::fs::read(p).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned());
    cards
        .into_iter()
        .filter_map(|(_, card)| {
            let d = card.join("device");
            let vendor = hex(&ler(&d.join("vendor"))?)?;
            let device = ler(&d.join("device")).and_then(|t| hex(&t)).unwrap_or(0);
            let (nome_vendor, nome_device) = texto_ids
                .as_deref()
                .map(|t| nomes_pci(t, vendor, device))
                .unwrap_or_default();
            Some(PlacaBruta {
                vendor_id: vendor,
                device_id: device,
                device_string: nome_amigavel(
                    vendor,
                    nome_vendor.as_deref(),
                    nome_device.as_deref(),
                ),
                vendor_string: nome_vendor.unwrap_or_default(),
                active: ler(&d.join("boot_vga")).as_deref() == Some("1"),
            })
        })
        .collect()
}

/// Nome do fabricante e da placa no `pci.ids` (até a seção de classes, que começa em `C `).
pub fn nomes_pci(texto: &str, vendor: u32, device: u32) -> (Option<String>, Option<String>) {
    let (v, d) = (format!("{vendor:04x}"), format!("{device:04x}"));
    let mut nome_vendor = None;
    for linha in texto.lines() {
        if linha.starts_with("C ") {
            break;
        }
        if linha.starts_with('#') || linha.is_empty() {
            continue;
        }
        if !linha.starts_with('\t') {
            if nome_vendor.is_some() {
                break;
            }
            if let Some(resto) = linha
                .strip_prefix(v.as_str())
                .and_then(|r| r.strip_prefix("  "))
            {
                nome_vendor = Some(resto.trim().to_string());
            }
            continue;
        }
        if nome_vendor.is_none() || linha.starts_with("\t\t") {
            continue;
        }
        if let Some(resto) = linha[1..]
            .strip_prefix(d.as_str())
            .and_then(|r| r.strip_prefix("  "))
        {
            return (nome_vendor, Some(resto.trim().to_string()));
        }
    }
    (nome_vendor, None)
}

/// "GA104M [GeForce RTX 3070 Mobile / Max-Q]" da NVIDIA vira "NVIDIA GeForce RTX 3070 Mobile / Max-Q":
/// a marca curta e o nome comercial (o de colchetes, quando há).
fn nome_amigavel(vendor: u32, nome_vendor: Option<&str>, nome_device: Option<&str>) -> String {
    let Some(dev) = nome_device else {
        return String::new();
    };
    let comercial = match (dev.find('['), dev.rfind(']')) {
        (Some(a), Some(b)) if b > a + 1 => &dev[a + 1..b],
        _ => dev,
    };
    let marca = match vendor {
        0x10de => "NVIDIA",
        0x1002 => "AMD",
        0x8086 => "Intel",
        _ => nome_vendor.unwrap_or(""),
    };
    if marca.is_empty()
        || comercial
            .to_ascii_lowercase()
            .starts_with(&marca.to_ascii_lowercase())
    {
        comercial.to_string()
    } else {
        format!("{marca} {comercial}")
    }
}

#[cfg(windows)]
fn placas_windows() -> Option<Vec<PlacaBruta>> {
    use std::os::windows::process::CommandExt;
    let filho = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$v = Get-CimInstance Win32_VideoController | Select-Object Name,PNPDeviceID,AdapterCompatibility,CurrentHorizontalResolution; ConvertTo-Json -Compress -InputObject @($v)",
        ])
        .creation_flags(0x0800_0000)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let saida = super::temperatura::esperar_saida(filho, std::time::Duration::from_secs(10))?;
    Some(placas_de_cim(&String::from_utf8_lossy(&saida)))
}

/// A resposta do `Win32_VideoController` (uma lista JSON) no formato do Electron.
pub fn placas_de_cim(texto: &str) -> Vec<PlacaBruta> {
    let v: Value =
        serde_json::from_str(texto.trim().trim_start_matches('\u{feff}')).unwrap_or(Value::Null);
    let lista = match v {
        Value::Array(l) => l,
        Value::Object(_) => vec![v],
        _ => Vec::new(),
    };
    let id = |pnp: &str, chave: &str| {
        let maiusculo = pnp.to_ascii_uppercase();
        let i = maiusculo.find(chave)? + chave.len();
        u32::from_str_radix(maiusculo.get(i..i + 4)?, 16).ok()
    };
    lista
        .iter()
        .filter_map(|c| {
            let pnp = c.get("PNPDeviceID").and_then(Value::as_str).unwrap_or("");
            let nome = c
                .get("Name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let vendor_id = id(pnp, "VEN_").unwrap_or(0);
            if vendor_id == 0 && nome.is_empty() {
                return None;
            }
            Some(PlacaBruta {
                vendor_id,
                device_id: id(pnp, "DEV_").unwrap_or(0),
                vendor_string: c
                    .get("AdapterCompatibility")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                device_string: nome,
                active: c
                    .get("CurrentHorizontalResolution")
                    .and_then(Value::as_f64)
                    .is_some_and(|r| r > 0.0),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regras_iguais_ao_koma_atual() {
        let ouro: Value = serde_json::from_str(include_str!("testes/placas.json")).unwrap();
        for caso in ouro.as_array().unwrap() {
            let bruto = caso[0].as_str();
            let rust: Vec<Value> = cartoes(bruto).iter().map(Cartao::json).collect();
            assert_eq!(Value::Array(rust), caso[1], "{bruto:?}");
        }
    }

    const IDS: &str = "# comentário\n\
10de  NVIDIA Corporation\n\
\t24dc  GA104M [GeForce RTX 3080 Mobile / Max-Q 8GB/16GB]\n\
\t24dd  GA104M [GeForce RTX 3070 Mobile / Max-Q]\n\
\t\t1028 0a4c  outra coisa\n\
1af4  Red Hat, Inc.\n\
\t1050  Virtio 1.0 GPU\n\
8086  Intel Corporation\n\
\t9a60  TigerLake-H GT1 [UHD Graphics]\n\
C 03  Display controller\n\
\t00  VGA compatible controller\n";

    #[test]
    fn nomes_do_pci_ids() {
        assert_eq!(
            nomes_pci(IDS, 0x10de, 0x24dd),
            (
                Some("NVIDIA Corporation".into()),
                Some("GA104M [GeForce RTX 3070 Mobile / Max-Q]".into())
            )
        );
        assert_eq!(
            nomes_pci(IDS, 0x10de, 0x1111),
            (Some("NVIDIA Corporation".into()), None)
        );
        assert_eq!(nomes_pci(IDS, 0x1234, 0x0003), (None, None));
        assert_eq!(
            nome_amigavel(
                0x10de,
                Some("NVIDIA Corporation"),
                Some("GA104M [GeForce RTX 3070 Mobile / Max-Q]")
            ),
            "NVIDIA GeForce RTX 3070 Mobile / Max-Q"
        );
        assert_eq!(
            nome_amigavel(
                0x8086,
                Some("Intel Corporation"),
                Some("TigerLake-H GT1 [UHD Graphics]")
            ),
            "Intel UHD Graphics"
        );
        assert_eq!(
            nome_amigavel(0x1af4, Some("Red Hat, Inc."), Some("Virtio 1.0 GPU")),
            "Red Hat, Inc. Virtio 1.0 GPU"
        );
        assert_eq!(
            nome_amigavel(0x1002, None, Some("AMD Radeon RX 6800")),
            "AMD Radeon RX 6800"
        );
        assert_eq!(nome_amigavel(0x1002, None, None), "");
    }

    #[test]
    fn placas_do_sysfs() {
        let raiz = std::env::temp_dir().join(format!("koma-drm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&raiz);
        let escreve = |p: &str, v: &str| {
            let f = raiz.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, v).unwrap();
        };
        escreve("card1/device/vendor", "0x8086\n");
        escreve("card1/device/device", "0x9a60\n");
        escreve("card1/device/boot_vga", "1\n");
        escreve("card0/device/vendor", "0x10de\n");
        escreve("card0/device/device", "0x24dd\n");
        escreve("card0/device/boot_vga", "0\n");
        escreve("card0-eDP-1/status", "connected\n");
        escreve("card2/device/uevent", "simpledrm\n");
        escreve("renderD128/dev", "226:128\n");
        let ids = raiz.join("pci.ids");
        std::fs::write(&ids, IDS).unwrap();
        let placas = placas_linux(&raiz, Some(&ids));
        let lidos = cartoes(Some(&json_electron(&placas)));
        assert_eq!(
            lidos,
            vec![
                Cartao {
                    name: "NVIDIA GeForce RTX 3070 Mobile / Max-Q".into(),
                    kind: Some("dedicated"),
                    active: false
                },
                Cartao {
                    name: "Intel UHD Graphics".into(),
                    kind: Some("integrated"),
                    active: true
                },
            ]
        );
        // Sem pci.ids: marca e número da placa.
        let sem = cartoes(Some(&json_electron(&placas_linux(&raiz, None))));
        assert_eq!(sem[0].name, "NVIDIA 24dd");
        assert_eq!(sem[1].name, "Intel 9a60");
        std::fs::remove_dir_all(&raiz).unwrap();
    }

    #[test]
    fn placas_do_windows() {
        let t = "\u{feff}[{\"Name\":\"NVIDIA GeForce RTX 3070 Laptop GPU\",\"PNPDeviceID\":\"PCI\\\\VEN_10DE&DEV_24DD&SUBSYS_0A4C1028&REV_A1\\\\4&1\",\"AdapterCompatibility\":\"NVIDIA\",\"CurrentHorizontalResolution\":null},\
{\"Name\":\"Intel(R) UHD Graphics\",\"PNPDeviceID\":\"PCI\\\\VEN_8086&DEV_9A60&SUBSYS_0A4C1028&REV_01\\\\3&1\",\"AdapterCompatibility\":\"Intel Corporation\",\"CurrentHorizontalResolution\":1920},\
{\"Name\":\"Microsoft Basic Display Adapter\",\"PNPDeviceID\":\"ROOT\\\\BasicDisplay\\\\0000\",\"AdapterCompatibility\":\"(Standard display types)\",\"CurrentHorizontalResolution\":0}]";
        let p = placas_de_cim(t);
        assert_eq!(p.len(), 3);
        assert_eq!(
            (p[0].vendor_id, p[0].device_id, p[0].active),
            (0x10de, 0x24dd, false)
        );
        assert_eq!(
            (p[1].vendor_id, p[1].device_id, p[1].active),
            (0x8086, 0x9a60, true)
        );
        let c = cartoes(Some(&json_electron(&p)));
        assert_eq!(c[0].kind, Some("dedicated"));
        assert_eq!(c[1].kind, Some("integrated"));
        assert_eq!(
            (c[2].name.as_str(), c[2].kind),
            ("Microsoft Basic Display Adapter", None)
        );
        // Uma placa só: o PowerShell devolve um objeto; com @() é lista, mas os dois servem.
        assert_eq!(
            placas_de_cim("{\"Name\":\"X\",\"PNPDeviceID\":\"\"}").len(),
            1
        );
        assert!(placas_de_cim("").is_empty());
    }

    /// Execução de verdade nesta máquina: `cargo test -p koma -- --ignored placas_desta_maquina --nocapture`.
    #[test]
    #[ignore]
    fn placas_desta_maquina() {
        for p in placas() {
            println!("{}", p.json());
        }
        for c in cartoes_da_maquina() {
            println!("{}", c.json());
        }
    }
}
