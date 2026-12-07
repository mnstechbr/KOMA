//! Mede a leitura de um capítulo de referência como o `tests/pipeline-benchmark.real.test.ts` da
//! versão anterior do KOMA com `KOMA_BENCH_ONLY=ocr`: aquece numa página, lê todas com `slots` páginas ao mesmo
//! tempo e grava `ocr.json` e `report.json` no mesmo formato.
//!
//! Uso: `bench_leitura <pasta do capítulo> <pasta de saída> <cpu|webgpu> <vagas> <threads>`.
//! Na placa, os kernels compilados ficam em `kernels/` ao lado da pasta de saída.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use koma::banco::{agora_ms, iso};
use koma::desempenho::ritmo::{Ajustes, Tipo, VAGAS_OCR, ritmo};
use koma::leitura::filtros::round_js;
use koma::leitura::pagina::Leitor;
use koma::leitura::recursos::Modelos;
use koma::leitura::saida::{Deteccao, identado, ocr_json_bench};
use koma::leitura::sessoes::{Config, Dispositivo, Sessoes, fixar_pasta_kernels};
use serde_json::{Value, json};

/// Tempo da página em ms e o que ela leu.
type Medida = (f64, Vec<Deteccao>);

fn sair(m: impl std::fmt::Display) -> ! {
    eprintln!("bench_leitura: {m}");
    std::process::exit(1)
}

fn gravar(caminho: &Path, v: &Value) {
    let mut s = String::new();
    identado(v, 0, &mut s);
    s.push('\n');
    fs::write(caminho, s).unwrap_or_else(|e| sair(format!("{}: {e}", caminho.display())));
}

/// Tempo de CPU do processo (usuário + sistema) em ms, de `/proc/self/stat`.
// shortcut: só Linux e supõe 100 ticks por segundo (o padrão do kernel); noutro sistema dá 0.
fn cpu_ms() -> f64 {
    let Ok(s) = fs::read_to_string("/proc/self/stat") else {
        return 0.0;
    };
    // Os campos depois do nome entre parênteses; utime e stime são o 14º e o 15º.
    let resto = s.rsplit_once(')').map_or("", |(_, r)| r);
    let campos: Vec<f64> = resto
        .split_whitespace()
        .map(|c| c.parse().unwrap_or(0.0))
        .collect();
    (campos.get(11).unwrap_or(&0.0) + campos.get(12).unwrap_or(&0.0)) * 10.0
}

/// Uma linha de `/proc/<arquivo>` no formato `Chave:   123 kB`, em kB.
fn proc_kb(arquivo: &str, chave: &str) -> f64 {
    fs::read_to_string(arquivo)
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix(chave))
                .and_then(|r| r.split_whitespace().next()?.parse().ok())
        })
        .unwrap_or(0.0)
}

fn carga() -> Value {
    let s = fs::read_to_string("/proc/loadavg").unwrap_or_default();
    let v: Vec<f64> = s
        .split_whitespace()
        .take(3)
        .filter_map(|c| c.parse().ok())
        .collect();
    json!(v)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [pasta, saida, dispositivo, vagas, threads] = args.as_slice() else {
        sair("uso: <capítulo> <saída> <cpu|webgpu> <vagas> <threads>")
    };
    let pasta = PathBuf::from(pasta);
    let saida = PathBuf::from(saida);
    let webgpu = match dispositivo.as_str() {
        "cpu" => false,
        "webgpu" => true,
        _ => sair("dispositivo: cpu ou webgpu"),
    };
    let vagas: u32 = vagas.parse().unwrap_or_else(|_| sair("vagas"));
    let threads: usize = threads.parse().unwrap_or_else(|_| sair("threads"));

    let manifesto: Value =
        serde_json::from_slice(&fs::read(pasta.join("manifest.json")).unwrap_or_else(|e| sair(e)))
            .unwrap_or_else(|e| sair(e));
    let lingua = manifesto["language"].as_str().unwrap_or("").to_string();
    let paginas = manifesto["pages"].as_array().cloned().unwrap_or_default();
    let arquivos: Vec<String> = paginas
        .iter()
        .map(|p| p["file"].as_str().unwrap_or("").to_string())
        .collect();
    let bytes: Vec<Vec<u8>> = arquivos
        .iter()
        .map(|a| fs::read(pasta.join(a)).unwrap_or_else(|e| sair(format!("{a}: {e}"))))
        .collect();
    let _ = fs::remove_dir_all(&saida);
    fs::create_dir_all(&saida).unwrap_or_else(|e| sair(e));

    // Os limites do perfil da versão anterior do KOMA (equilibrado na CPU, máximo na placa) com as vagas e
    // threads pedidas, como `KOMA_BENCH_OCR=vagas:threads`.
    let limites = json!({
        "downloads": if webgpu { 6 } else { 4 },
        "ocrSlots": vagas,
        "ocrThreads": threads,
        "ocrDevice": if webgpu { "webgpu" } else { "cpu" },
        "translation": if webgpu { 6 } else { 4 },
        "render": 4,
        "upgrade": 4,
        "imageThreads": 0,
        "drawThreads": 0,
    });
    ritmo().configurar(Ajustes {
        uso: Some(100.0),
        guarda: Some(false),
        gpu: Some(webgpu),
        vagas_ocr: Some(vagas),
        ..Default::default()
    });
    VAGAS_OCR.definir(vagas);

    let config = Config {
        dispositivo: if webgpu {
            Dispositivo::WebGpu
        } else {
            Dispositivo::Cpu
        },
        threads,
    };
    if let Some(pai) = saida.parent() {
        fixar_pasta_kernels(pai.join("kernels"));
    }
    // Aquecimento fora da medição: abre os modelos e lê a primeira página com balões.
    let aquecer = Instant::now();
    let sessoes = Sessoes::criar(&Modelos::do_ambiente(), config).unwrap_or_else(|e| sair(e));
    let leitor = Leitor::novo(&sessoes, &lingua);
    let quente = paginas
        .iter()
        .position(|p| p["items"].as_array().is_some_and(|i| !i.is_empty()))
        .unwrap_or(0);
    leitor
        .ler_pagina(&bytes[quente])
        .unwrap_or_else(|e| sair(format!("aquecimento: {e}")));
    let aquecimento_ms = aquecer.elapsed().as_secs_f64() * 1000.0;

    let n = bytes.len();
    let proxima = AtomicUsize::new(0);
    let resultados: Mutex<Vec<Option<Medida>>> = Mutex::new((0..n).map(|_| None).collect());
    let cpu_antes = cpu_ms();
    let inicio = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..(vagas as usize).min(n).max(1) {
            s.spawn(|| {
                loop {
                    let i = proxima.fetch_add(1, Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    let t = Instant::now();
                    let d = ritmo()
                        .paced(Tipo::Ocr, || leitor.ler_pagina(&bytes[i]))
                        .unwrap_or_else(|e| sair(format!("{}: {e}", arquivos[i])));
                    let ms = t.elapsed().as_secs_f64() * 1000.0;
                    resultados.lock().unwrap_or_else(|e| e.into_inner())[i] = Some((ms, d));
                }
            });
        }
    });
    let total_ms = inicio.elapsed().as_secs_f64() * 1000.0;
    let nucleos = (cpu_ms() - cpu_antes) / total_ms;
    let resultados: Vec<Medida> = resultados
        .into_inner()
        .unwrap_or_else(|e| e.into_inner())
        .into_iter()
        .map(|r| r.expect("toda página é lida"))
        .collect();

    let por_pagina: Vec<(String, Vec<Deteccao>)> = arquivos
        .iter()
        .zip(&resultados)
        .map(|(a, (_, d))| (a.clone(), d.clone()))
        .collect();
    fs::write(saida.join("ocr.json"), ocr_json_bench(&por_pagina)).unwrap_or_else(|e| sair(e));
    let linhas: usize = resultados
        .iter()
        .flat_map(|(_, d)| d)
        .map(|d| d.linhas.as_ref().map_or(0, Vec::len))
        .sum();
    let relatorio = json!({
        "name": "rust",
        "profile": if webgpu { "maximo" } else { "equilibrado" },
        "label": manifesto["label"],
        "chapterId": manifesto["chapterId"],
        "language": lingua,
        "when": iso(agora_ms()),
        "machine": {
            "cpus": std::thread::available_parallelism().map_or(1, |n| n.get()),
            "memoryGb": round_js(proc_kb("/proc/meminfo", "MemTotal:") / 1024.0 / 1024.0) as i64,
            "load": carga(),
        },
        "limits": limites,
        "executionProvider": if webgpu { "webgpu" } else { "cpu" },
        "inpaintThreads": null,
        "pages": n,
        "warmupMs": round_js(aquecimento_ms) as i64,
        "ocr": {
            "totalMs": round_js(total_ms) as i64,
            "msPerPage": round_js(total_ms / n.max(1) as f64) as i64,
            "cpuCores": (nucleos * 100.0).round() / 100.0,
            "lines": linhas,
            "perPage": resultados.iter().map(|(ms, _)| round_js(*ms) as i64).collect::<Vec<_>>(),
        },
        "totalMs": round_js(total_ms) as i64,
        "peakRssMb": round_js(proc_kb("/proc/self/status", "VmHWM:") / 1024.0) as i64,
    });
    gravar(&saida.join("report.json"), &relatorio);
    println!(
        "[bench] rust {dispositivo} {}: {n} págs · OCR {} ms/pág ({:.2} núcleos) · aquecimento {} ms",
        manifesto["label"].as_str().unwrap_or(""),
        round_js(total_ms / n.max(1) as f64),
        nucleos,
        round_js(aquecimento_ms),
    );
    koma::encerrar(0);
}
