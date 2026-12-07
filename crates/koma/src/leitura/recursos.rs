//! Onde ficam os dicionários dos leitores (spec-reading §2.3, §19) e os números que o KOMA
//! lê do ambiente para a leitura. Os modelos vão dentro do programa (`koma_motor`).
//!
//! No app instalado os dicionários ficam em `models/` na pasta do programa (`fixar_raiz`, D-026).
//! Em desenvolvimento os caminhos padrão apontam para `models/` do repositório (git LFS).

use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::{ErroLeitura, Res};
use crate::biblioteca::numero_js;

/// Valor da variável quando existe e não é vazio (o `process.env.X || ...` do JavaScript).
pub fn variavel(nome: &str) -> Option<String> {
    env::var_os(nome)
        .map(|v| v.to_string_lossy().into_owned())
        .filter(|v| !v.is_empty())
}

/// `Number(process.env.X || padrao)`: vazio ou ausente vale o padrão; texto ruim vale NaN.
// peculiaridade: o NaN não vira padrão; segue adiante e cada uso quebra como na versão anterior do KOMA.
pub fn numero_ambiente(nome: &str, padrao: f64) -> f64 {
    variavel(nome).map_or(padrao, |v| numero_js(&v))
}

static RAIZ: OnceLock<PathBuf> = OnceLock::new();

/// A pasta do programa instalado, com `models/`. Vale da primeira chamada em diante.
pub fn fixar_raiz(pasta: PathBuf) {
    let _ = RAIZ.set(pasta);
}

/// Pasta dos modelos: `KOMA_MODELS_DIR`, senão a do app instalado, senão `models/` do repositório.
pub fn pasta_modelos() -> Option<PathBuf> {
    variavel("KOMA_MODELS_DIR")
        .map(PathBuf::from)
        .or_else(|| RAIZ.get().map(|r| r.join("models")))
        .or_else(|| {
            Some(PathBuf::from(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../models"
            )))
        })
}

/// `resolveModelPath`: a variável quando não é vazia, senão `<pasta dos modelos>/arquivo`. Sem
/// pasta, devolve o caminho vazio, que nunca existe: o erro de "não encontrado" vem no uso.
pub fn caminho_modelo(chave: &str, arquivo: &str) -> PathBuf {
    variavel(chave)
        .map(PathBuf::from)
        .or_else(|| pasta_modelos().map(|p| p.join(arquivo)))
        .unwrap_or_default()
}

/// Os dicionários da leitura (§2.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Modelos {
    pub rec_dict: PathBuf,
    pub latin_dict: PathBuf,
    pub korean_dict: PathBuf,
}

impl Modelos {
    pub fn do_ambiente() -> Self {
        Modelos {
            rec_dict: caminho_modelo("OCR_REC_DICT_PATH", "paddleocr_v5_dict.txt"),
            latin_dict: caminho_modelo("OCR_LATIN_REC_DICT_PATH", "paddleocr_v5_latin_dict.txt"),
            korean_dict: caminho_modelo("OCR_KOREAN_REC_DICT_PATH", "paddleocr_v5_korean_dict.txt"),
        }
    }

    /// O reconhecedor latino entra quando o dicionário existe.
    pub fn tem_latino(&self) -> bool {
        self.latin_dict.exists()
    }

    /// O reconhecedor coreano entra quando o dicionário existe.
    pub fn tem_coreano(&self) -> bool {
        self.korean_dict.exists()
    }
}

/// `assertModelFile`: o arquivo existe e não é um ponteiro do Git LFS.
pub fn exigir_modelo(caminho: &Path, rotulo: &str) -> Res<()> {
    let mostrar = caminho.display();
    if !caminho.exists() {
        return Err(ErroLeitura(format!("{rotulo} não encontrado: {mostrar}")));
    }
    let mut cabeca = Vec::with_capacity(48);
    fs::File::open(caminho)
        .and_then(|f| f.take(48).read_to_end(&mut cabeca))
        .map_err(|e| ErroLeitura(e.to_string()))?;
    if String::from_utf8_lossy(&cabeca).starts_with("version https://git-lfs.github.com/spec/v1") {
        return Err(ErroLeitura(format!(
            "{rotulo} parece ser ponteiro Git LFS, não modelo real: {mostrar}"
        )));
    }
    Ok(())
}

/// `LIMIT_SIDE` do DBNet.
pub fn limite_dbnet() -> f64 {
    numero_ambiente("NODE_OCR_DET_LIMIT_SIDE", 960.0)
}

/// `OCR_LINE_HEIGHT`: altura da entrada do reconhecedor.
pub fn altura_linha() -> f64 {
    numero_ambiente("NODE_OCR_LINE_HEIGHT", 48.0)
}

/// `OCR_MAX_LINE_WIDTH`: largura máxima da entrada do reconhecedor.
pub fn largura_max_linha() -> f64 {
    numero_ambiente("NODE_OCR_MAX_LINE_WIDTH", 960.0)
}

/// `KOMA_ML_IDLE_MS`: tempo parado até soltar os modelos (`ml.ts`); 0 desliga.
pub fn ocioso_ms() -> u64 {
    let Some(v) = env::var_os("KOMA_ML_IDLE_MS").map(|v| v.to_string_lossy().into_owned()) else {
        return 600_000;
    };
    if v.is_empty() {
        return 600_000;
    }
    let n = numero_js(&v);
    if n.is_finite() && n >= 0.0 {
        n as u64
    } else {
        600_000
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn modelo_ausente_e_ponteiro_lfs() {
        let pasta = env::temp_dir().join(format!("koma-recursos-{}", std::process::id()));
        fs::create_dir_all(&pasta).unwrap();
        let falta = pasta.join("nada.onnx");
        assert_eq!(
            exigir_modelo(&falta, "PP-OCR dictionary").unwrap_err().0,
            format!("PP-OCR dictionary não encontrado: {}", falta.display())
        );
        let lfs = pasta.join("lfs.onnx");
        fs::write(
            &lfs,
            "version https://git-lfs.github.com/spec/v1\noid sha256:abc\nsize 10\n",
        )
        .unwrap();
        assert_eq!(
            exigir_modelo(&lfs, "PP-OCR coreano").unwrap_err().0,
            format!(
                "PP-OCR coreano parece ser ponteiro Git LFS, não modelo real: {}",
                lfs.display()
            )
        );
        let bom = pasta.join("bom.onnx");
        fs::write(&bom, [8u8, 1, 2, 3]).unwrap();
        assert!(exigir_modelo(&bom, "PP-OCR dictionary").is_ok());
        fs::remove_dir_all(&pasta).unwrap();
    }
}
