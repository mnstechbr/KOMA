//! `balloonColors` (§12.3): a cor de fundo dominante no miolo do balão e a cor do texto.

use super::Pixels;
use super::filtros::{Retangulo, max_js, min_js, round_js};

/// Recorte do miolo (72% central) da caixa, em pixels da página `largura × altura`:
/// `(esquerda, topo, largura, altura)`.
pub fn recorte(caixa: &Retangulo, largura: f64, altura: f64) -> (f64, f64, f64, f64) {
    let (bw, bh) = (caixa[2] - caixa[0], caixa[3] - caixa[1]);
    let esq = max_js(0.0, round_js(caixa[0] + bw * 0.14));
    let topo = max_js(0.0, round_js(caixa[1] + bh * 0.14));
    let w = max_js(1.0, min_js(largura - esq, round_js(bw * 0.72)));
    let h = max_js(1.0, min_js(altura - topo, round_js(bh * 0.72)));
    (esq, topo, w, h)
}

/// Fundo e frente (`#rrggbb`) da amostra 24×24 RGB. `None` sem pixels (o JS lança erro).
pub fn cores(amostra: &Pixels) -> Option<(String, String)> {
    // (chave, contagem, somas), na ordem em que a chave aparece.
    let mut hist: Vec<([u8; 3], usize, [f64; 3])> = Vec::new();
    for px in amostra.dados.as_chunks::<3>().0 {
        let chave = [0, 1, 2].map(|c| round_js(px[c] as f64 / 32.0) as u8);
        let i = match hist.iter().position(|e| e.0 == chave) {
            Some(i) => i,
            None => {
                hist.push((chave, 0, [0.0; 3]));
                hist.len() - 1
            }
        };
        hist[i].1 += 1;
        for c in 0..3 {
            hist[i].2[c] += px[c] as f64;
        }
    }
    // Ordenação estável por contagem decrescente: no empate vence a chave vista primeiro.
    let maior = hist.iter().map(|e| e.1).max()?;
    let (_, n, soma) = hist.iter().find(|e| e.1 == maior)?;
    let rgb = soma.map(|s| round_js(s / *n as f64));
    let fundo = format!(
        "#{:02x}{:02x}{:02x}",
        rgb[0] as u8, rgb[1] as u8, rgb[2] as u8
    );
    let luz = rgb[0] * 0.299 + rgb[1] * 0.587 + rgb[2] * 0.114;
    Some((
        fundo,
        if luz < 128.0 { "#ffffff" } else { "#111111" }.to_string(),
    ))
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn miolo_e_cor_dominante() {
        assert_eq!(
            recorte(&[100.0, 50.0, 200.0, 150.0], 150.0, 1000.0),
            (114.0, 64.0, 36.0, 72.0)
        );
        let mut dados = vec![250u8; 24 * 24 * 3];
        dados[..30].fill(10);
        let p = Pixels {
            dados,
            largura: 24,
            altura: 24,
            canais: 3,
        };
        assert_eq!(
            cores(&p),
            Some(("#fafafa".to_string(), "#111111".to_string()))
        );
        let p = Pixels {
            dados: vec![10, 20, 30, 250, 250, 250],
            largura: 2,
            altura: 1,
            canais: 3,
        };
        assert_eq!(
            cores(&p),
            Some(("#0a141e".to_string(), "#ffffff".to_string()))
        );
    }
}

#[cfg(test)]
mod goldens {
    use super::*;
    use crate::leitura::filtros::golden::*;

    #[test]
    fn igual_ao_koma_atual() {
        let g = ler(include_str!("goldens/cores.json"));
        for (i, c) in lista(&g["casos"]).iter().enumerate() {
            if !c["extract"].is_null() {
                let (e, t, w, h) = recorte(&ret(&c["box"]), n(&c["w"]), n(&c["h"]));
                assert!(iguais(&[e, t, w, h], &ns(&c["extract"])), "recorte {i}");
            }
            if !c["sample"].is_null() {
                let amostra = Pixels {
                    dados: bytes(&c["sample"]),
                    largura: 24,
                    altura: 24,
                    canais: 3,
                };
                let esperado: Vec<&str> = lista(&c["out"]).iter().map(s).collect();
                let (fundo, frente) = cores(&amostra).expect("cores");
                assert_eq!([fundo.as_str(), frente.as_str()], esperado[..], "cores {i}");
            }
        }
    }
}
