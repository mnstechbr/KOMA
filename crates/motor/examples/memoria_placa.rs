//! Quanto cada modelo ocupa na placa: `memoria_placa`. Roda cada um uma vez nos tamanhos que o
//! app usa e mostra a reserva da placa depois de cada um e depois da limpeza.

use koma_motor::{self as motor, Qual, Rede};

fn mb(b: u64) -> u64 {
    b >> 20
}

/// Memória da placa que este processo ocupa, segundo o driver.
fn driver_mb() -> String {
    let saida = std::process::Command::new("nvidia-smi")
        .args([
            "--query-compute-apps=pid,used_memory",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let eu = std::process::id().to_string();
    saida
        .lines()
        .filter_map(|l| l.split_once(", "))
        .find(|(p, _)| *p == eu)
        .map_or("?".into(), |(_, m)| m.to_owned())
}

/// Seis linhas de trabalho ao mesmo tempo, como a fila do app: `linhas` (uma fila só na placa)
/// ou `linhas-velho` (sem `ligar_cache`, uma fila por linha, como antes).
fn linhas() {
    let d = motor::placa();
    let feitas: Vec<_> = (0..6usize)
        .map(|i| {
            let d = d.clone();
            std::thread::spawn(move || {
                let det = Rede::nova(Qual::Det, d.clone()).expect("carregar");
                let rec = Rede::nova(Qual::Rec, d).expect("carregar");
                for k in 0..4usize {
                    let w = 192 + 64 * ((i + k) % 8) as i64;
                    rec.rodar([1, 3, 48, w], vec![0.5; 3 * 48 * w as usize])
                        .expect("rodar");
                    det.rodar([1, 3, 960, 640], vec![0.5; 3 * 960 * 640])
                        .expect("rodar");
                }
            })
        })
        .collect();
    for f in feitas {
        f.join().expect("linha");
    }
    println!("6 linhas: driver {} MB", driver_mb());
}

fn main() {
    let modo = std::env::args().nth(1).unwrap_or_default();
    if modo == "linhas-velho" {
        return linhas();
    }
    motor::ligar_cache(&std::env::temp_dir().join("koma-memoria-placa"));
    if modo == "linhas" {
        return linhas();
    }
    let d = motor::placa();
    if modo == "paralelo" {
        // 120 linhas: em 1, 3 e 6 threads ao mesmo tempo na placa.
        let dev = if std::env::args().nth(2).as_deref() == Some("cpu") {
            motor::cpu()
        } else {
            d.clone()
        };
        let rec = std::sync::Arc::new(Rede::nova(Qual::Rec, dev).expect("carregar"));
        rec.rodar([1, 3, 48, 320], vec![0.5; 3 * 48 * 320])
            .expect("rodar");
        for t in [1usize, 3, 6, 1] {
            let ini = std::time::Instant::now();
            let feitas: Vec<_> = (0..t)
                .map(|_| {
                    let rec = rec.clone();
                    std::thread::spawn(move || {
                        for _ in 0..120 / t {
                            rec.rodar([1, 3, 48, 320], vec![0.5; 3 * 48 * 320])
                                .expect("rodar");
                        }
                    })
                })
                .collect();
            for f in feitas {
                f.join().expect("linha");
            }
            println!(
                "{t} threads: {} ms por linha",
                ini.elapsed().as_millis() as f64 / 120.0
            );
        }
        return;
    }
    if modo == "tempos" {
        // Mesma forma várias vezes: quanto custa cada chamada depois da primeira.
        for (q, forma) in [
            (Qual::Rec, [1i64, 3, 48, 320]),
            (Qual::Rec, [1, 3, 48, 640]),
            (Qual::Det, [1, 3, 960, 640]),
            (Qual::Pagina, [1, 3, 1024, 1024]),
            (Qual::Pagina, [1, 3, 512, 512]),
            (Qual::Pagina, [2, 3, 1024, 1024]),
            (Qual::Borracha, [1, 4, 512, 512]),
        ] {
            let rede = Rede::nova(q, d.clone()).expect("carregar");
            let n: i64 = forma.iter().product();
            let mut ms = Vec::new();
            for _ in 0..8 {
                let t = std::time::Instant::now();
                rede.rodar(forma, vec![0.5; n as usize]).expect("rodar");
                ms.push(t.elapsed().as_millis());
            }
            let c = motor::cpu();
            let rc = Rede::nova(q, c).expect("carregar");
            let t = std::time::Instant::now();
            rc.rodar(forma, vec![0.5; n as usize]).expect("rodar");
            println!(
                "{} {forma:?}: placa {ms:?} ms, cpu {} ms",
                q.nome(),
                t.elapsed().as_millis()
            );
        }
        return;
    }
    if modo == "larguras" {
        let rec = Rede::nova(Qual::Rec, d.clone()).expect("carregar");
        let desvio: i64 = std::env::args()
            .nth(2)
            .and_then(|a| a.parse().ok())
            .unwrap_or(0);
        for (i, w) in (64 + desvio..=960 + desvio).step_by(16).enumerate() {
            let t = std::time::Instant::now();
            rec.rodar([1, 3, 48, w], vec![0.5; 3 * 48 * w as usize])
                .expect("rodar");
            d.memory_cleanup();
            let u = d.memory_pool_usage().expect("uso");
            if i % 4 == 0 {
                println!(
                    "rec 48x{w}: {} ms, pool {} MB, driver {} MB",
                    t.elapsed().as_millis(),
                    mb(u.bytes_reserved),
                    driver_mb()
                );
            }
        }
        return;
    }
    let casos: &[(Qual, [i64; 4])] = &[
        (Qual::Pagina, [1, 3, 1024, 1024]),
        (Qual::Det, [1, 3, 960, 640]),
        (Qual::Det, [1, 3, 704, 960]),
        (Qual::Rec, [1, 3, 48, 320]),
        (Qual::Rec, [1, 3, 48, 960]),
        (Qual::Latino, [1, 3, 48, 640]),
        (Qual::Borracha, [1, 4, 512, 512]),
    ];
    let mut redes = Vec::new();
    for &(q, forma) in casos {
        if !redes.iter().any(|(k, _)| *k == q) {
            redes.push((q, Rede::nova(q, d.clone()).expect("carregar")));
        }
        let rede = &redes.iter().find(|(k, _)| *k == q).expect("rede").1;
        let n: i64 = forma.iter().product();
        let t = std::time::Instant::now();
        let r = rede.rodar(forma, vec![0.5; n as usize]);
        let u = d.memory_pool_usage().expect("uso");
        print!(
            "{:>8} {:?}: {} ms, em uso {} MB, reservado {} MB",
            q.nome(),
            forma,
            t.elapsed().as_millis(),
            mb(u.bytes_in_use),
            mb(u.bytes_reserved)
        );
        d.memory_cleanup();
        let u = d.memory_pool_usage().expect("uso");
        println!(
            ", depois da limpeza {} MB, driver {} MB{}",
            mb(u.bytes_reserved),
            driver_mb(),
            if r.is_err() { " (ERRO)" } else { "" }
        );
    }
}
