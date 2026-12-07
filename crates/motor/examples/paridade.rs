//! Confere os modelos próprios contra o PyTorch: `paridade <pasta>`, com a pasta que
//! `ferramentas/treino/paridade.py` escreve (pesos e `casos.safetensors`). Roda na CPU e na placa.

use std::path::Path;

use burn::tensor::{Device, Tensor, TensorData};
use koma_motor::{self as motor, proprios};

fn tensor(casos: &safetensors::SafeTensors, nome: &str, d: &Device) -> (Tensor<4>, Vec<f32>) {
    let t = casos.tensor(nome).expect(nome);
    let v: Vec<f32> = t
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    let forma: [usize; 4] = t.shape().try_into().expect("4 dimensões");
    (Tensor::from_data(TensorData::new(v.clone(), forma), d), v)
}

/// Maior diferença e diferença média.
fn diferenca(a: &[f32], b: &[f32]) -> (f32, f32) {
    assert_eq!(a.len(), b.len());
    let d = a.iter().zip(b).map(|(x, y)| (x - y).abs());
    (
        d.clone().fold(0., f32::max),
        d.sum::<f32>() / a.len() as f32,
    )
}

fn main() {
    let pasta = std::env::args().nth(1).expect("uso: paridade <pasta>");
    let pasta = Path::new(&pasta);
    let bytes = std::fs::read(pasta.join("casos.safetensors")).expect("casos.safetensors");
    let casos = safetensors::SafeTensors::deserialize(&bytes).expect("casos");
    let mut pior = 0f32;
    for (nome, d) in [("cpu", motor::cpu()), ("placa", motor::placa())] {
        let (x, _) = tensor(&casos, "x", &d);
        let (m, _) = tensor(&casos, "m", &d);
        let (_, pag) = tensor(&casos, "pagina", &d);
        let (_, bor) = tensor(&casos, "borracha", &d);
        let mut p = proprios::Pagina::carregar(&pasta.join("pagina.safetensors"), &d).unwrap();
        let mut b = proprios::Borracha::carregar(&pasta.join("borracha.safetensors"), &d).unwrap();
        // Na placa o app roda em f16 (`Rede::nova`): a tolerância é a do f16.
        let tolerancia = if nome == "placa" {
            p = p.meia();
            b = b.meia();
            2e-2
        } else {
            1e-3
        };
        let (dp, mp) = diferenca(&motor::saida(p.rodar(x.clone())).unwrap().1, &pag);
        let (db, mb) = diferenca(&motor::saida(b.rodar(x, m)).unwrap().1, &bor);
        println!("{nome}: página {dp:.2e} (média {mp:.1e}), borracha {db:.2e} (média {mb:.1e})");
        pior = pior.max(dp.max(db) / tolerancia);
    }
    let ok = pior < 1.0;
    println!(
        "{}",
        if ok {
            "igual ao PyTorch"
        } else {
            "DIFERENTE do PyTorch"
        }
    );
    motor::encerrar(i32::from(!ok));
}
