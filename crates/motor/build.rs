//! Gera o código Rust de cada modelo do PaddleOCR a partir do ONNX, com os pesos embutidos no
//! programa, e copia os pesos dos modelos próprios (página e borracha) para dentro do build.

use std::path::PathBuf;

fn main() {
    // Os modelos ficam em `models/` na raiz do repositório (git LFS); `KOMA_MODELS_DIR` troca a pasta.
    let pasta = std::env::var_os("KOMA_MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../models"));
    println!("cargo:rerun-if-env-changed=KOMA_MODELS_DIR");
    for nome in [
        "paddleocr_v5_det",
        "paddleocr_v5_rec",
        "paddleocr_v5_latin_rec",
        "paddleocr_v5_korean_rec",
    ] {
        let onnx = pasta.join(format!("{nome}.onnx"));
        println!("cargo:rerun-if-changed={}", onnx.display());
        exigir_modelo(&onnx);
        burn_onnx::ModelGen::new()
            .input(onnx.to_str().expect("caminho em UTF-8"))
            .out_dir("modelos/")
            .load_strategy(burn_onnx::LoadStrategy::Embedded)
            .run_from_script();
    }
    let saida = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("modelos");
    std::fs::create_dir_all(&saida).expect("pasta dos modelos");
    for nome in ["koma_pagina", "koma_borracha"] {
        let origem = pasta.join(format!("{nome}.safetensors"));
        println!("cargo:rerun-if-changed={}", origem.display());
        exigir_modelo(&origem);
        std::fs::copy(&origem, saida.join(format!("{nome}.safetensors")))
            .unwrap_or_else(|e| panic!("{}: {e}", origem.display()));
    }
}

/// Para com uma mensagem clara quando o modelo falta ou é só o ponteiro do Git LFS.
fn exigir_modelo(caminho: &std::path::Path) {
    let cabeca = std::fs::read(caminho)
        .map(|b| b.into_iter().take(48).collect::<Vec<_>>())
        .unwrap_or_else(|e| {
            panic!(
                "{}: {e} (os modelos vêm do Git LFS: `git lfs pull`)",
                caminho.display()
            )
        });
    if cabeca.starts_with(b"version https://git-lfs.github.com/spec/v1") {
        panic!(
            "{} é um ponteiro do Git LFS; rode `git lfs install` e `git lfs pull`",
            caminho.display()
        );
    }
}
