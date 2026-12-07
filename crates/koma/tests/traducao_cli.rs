//! Camada D da tradução: o Claude Code e o Codex do Rust contra os casos gravados da versão anterior do KOMA
//! por `scripts/goldens_cli_traducao.mjs`, com o mesmo programa falso no lugar do binário. Confere
//! argumentos, entrada, pasta, ambiente, imagens gravadas e o resultado ou o erro.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use koma::traducao::{Perfil, claude_code, codex};
use serde_json::{Value, json};

fn ler(pasta: &Path, nome: &str) -> Value {
    std::fs::read_to_string(pasta.join(nome)).map_or(Value::Null, Value::String)
}

#[test]
fn claude_code_e_codex_iguais_ao_koma_atual() {
    // SAFETY: único teste deste binário; nenhuma outra thread lê o ambiente agora. A versão anterior do KOMA
    // gravou os casos sem estas duas variáveis herdadas.
    unsafe {
        std::env::remove_var("MAX_THINKING_TOKENS");
        std::env::remove_var("ELECTRON_RUN_AS_NODE");
    }
    let arquivo = format!("{}/tests/traducao/cli.json", env!("CARGO_MANIFEST_DIR"));
    let golden: Value = serde_json::from_str(&std::fs::read_to_string(arquivo).unwrap()).unwrap();
    let grava = golden["grava"].as_str().unwrap();
    let casos = golden["casos"].as_array().unwrap();
    assert!(casos.len() >= 20);
    let raiz = std::env::temp_dir().join(format!("koma-cli-camada-d-{}", std::process::id()));
    for (i, caso) in casos.iter().enumerate() {
        let nome = caso["nome"].as_str().unwrap();
        let pasta = raiz.join(format!("caso-{i}"));
        std::fs::create_dir_all(&pasta).unwrap();
        let programa = pasta.join("programa");
        let script = caso["script"].as_str().unwrap();
        std::fs::write(
            &programa,
            format!("#!/bin/sh\nR='{}'\n{grava}{script}\n", pasta.display()),
        )
        .unwrap();
        std::fs::set_permissions(&programa, std::fs::Permissions::from_mode(0o755)).unwrap();
        let provedor = caso["provedor"].as_str().unwrap();
        let perfil = Perfil {
            provedor: provedor.into(),
            modelo: caso["modelo"].as_str().unwrap().into(),
            credencial: String::new(),
        };
        let r = if provedor == "claude-code" {
            claude_code::traduzir(&programa, &perfil, &caso["corpo"])
        } else {
            codex::traduzir(&programa, &perfil, &caso["corpo"])
        };
        let (resultado, erro) = match r {
            Ok(v) => (v, Value::Null),
            Err(e) => (
                Value::Null,
                json!({"code": e.codigo, "message": e.mensagem, "status": e.status}),
            ),
        };
        assert_eq!(resultado, caso["resultado"], "{nome}: resultado");
        assert_eq!(erro, caso["erro"], "{nome}: erro");
        let cwd = ler(&pasta, "cwd").as_str().unwrap().trim().to_string();
        let trocar = |t: &str| {
            if provedor == "claude-code" {
                t.to_string()
            } else {
                t.replace(&cwd, "<PASTA>")
            }
        };
        if provedor == "claude-code" {
            assert_eq!(PathBuf::from(&cwd), std::env::temp_dir(), "{nome}: pasta");
        } else {
            assert!(!Path::new(&cwd).exists(), "{nome}: a pasta do Codex ficou");
        }
        let argv: Vec<Value> = ler(&pasta, "argv")
            .as_str()
            .unwrap()
            .split('\0')
            .collect::<Vec<_>>()
            .split_last()
            .unwrap()
            .1
            .iter()
            .map(|a| Value::String(trocar(a)))
            .collect();
        assert_eq!(Value::Array(argv), caso["argv"], "{nome}: argumentos");
        assert_eq!(ler(&pasta, "stdin"), caso["stdin"], "{nome}: entrada");
        assert_eq!(ler(&pasta, "env"), caso["env"], "{nome}: ambiente");
        assert_eq!(ler(&pasta, "fotos"), caso["fotos"], "{nome}: imagens");
    }
    let _ = std::fs::remove_dir_all(&raiz);
}
