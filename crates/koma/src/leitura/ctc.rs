//! Reconhecimento de texto: dicionário (§2.2), decodificação CTC (§9.2), largura da entrada do
//! reconhecedor (§9.1.1) e a limpeza e nota do texto lido (§A.5).

use super::filtros::{max_js, min_js, round_js};
use crate::fontes::titulos::{letra, numero};
use crate::traducao::json_js::trim;

/// `readPaddleDict`: uma entrada por linha (`\r?\n`), sem as linhas vazias do fim, com
/// `<blank>` no índice 0 e o espaço no último.
pub fn ler_dicionario(texto: &str) -> Vec<String> {
    let partes: Vec<&str> = texto.split('\n').collect();
    let ultima = partes.len() - 1;
    let mut entradas: Vec<String> = partes
        .iter()
        .enumerate()
        // `split(/\r?\n/)` tira o `\r` antes de cada `\n`; o `replace(/\r$/, '')` tira mais um.
        .map(|(i, l)| {
            if i < ultima {
                l.strip_suffix('\r').unwrap_or(l)
            } else {
                l
            }
        })
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect();
    while entradas.last().is_some_and(|e| e.is_empty()) {
        entradas.pop();
    }
    let mut dic = Vec::with_capacity(entradas.len() + 2);
    dic.push("<blank>".to_string());
    dic.extend(entradas);
    dic.push(" ".to_string());
    dic
}

/// `ctcDecodeScored`: a classe mais provável por passo (a primeira, em empate), sem repetir nem
/// emitir o branco; a nota é a média das probabilidades emitidas. O texto sai normalizado.
pub fn ctc_decodificar(dados: &[f32], dims: &[usize], dicionario: &[String]) -> (String, f64) {
    let (passos, classes) = if dims.len() == 3 {
        (dims[1], dims[2])
    } else {
        (
            dims.first().copied().unwrap_or(0),
            dims.get(1).copied().unwrap_or(0),
        )
    };
    let mut anterior: Option<usize> = None;
    let mut texto = String::new();
    let mut conf = 0.0f64;
    let mut emitidas = 0usize;
    for t in 0..passos {
        let (mut melhor, mut valor_melhor, mut soma) = (0usize, f64::NEG_INFINITY, 0.0f64);
        for c in 0..classes {
            let v = dados.get(t * classes + c).map_or(f64::NAN, |&v| v as f64);
            soma += v;
            if v > valor_melhor {
                valor_melhor = v;
                melhor = c;
            }
        }
        if melhor != 0 && Some(melhor) != anterior {
            if let Some(s) = dicionario.get(melhor) {
                texto.push_str(s);
            }
            conf += if (soma - 1.0).abs() < 0.05 {
                valor_melhor
            } else {
                valor_melhor / max_js(1e-6, soma)
            };
            emitidas += 1;
        }
        anterior = Some(melhor);
    }
    (
        normalizar(&texto),
        if emitidas > 0 {
            conf / emitidas as f64
        } else {
            0.0
        },
    )
}

/// Largura da linha na entrada do reconhecedor (`prepareRecognitionInput`): proporcional à altura
/// `altura_linha`, em múltiplos de 8, entre 16 e `largura_max`. Dimensão ausente (ou 0) vale
/// `altura_linha`, como `metadata.width || OCR_LINE_HEIGHT`.
pub fn largura_reconhecedor(
    largura: Option<u32>,
    altura: Option<u32>,
    altura_linha: f64,
    largura_max: f64,
) -> f64 {
    let dim = |v: Option<u32>| match v {
        Some(v) if v > 0 => v as f64,
        _ => altura_linha,
    };
    let (sw, sh) = (max_js(1.0, dim(largura)), max_js(1.0, dim(altura)));
    let w = max_js(16.0, round_js(sw / sh * altura_linha));
    min_js(largura_max, max_js(16.0, (w / 8.0).ceil() * 8.0))
}

/// `normalizeOcrText`: U+3000 vira espaço, espaço ou tab antes de `\n` sai, três ou mais `\n`
/// viram dois, e o `trim` do JS.
pub fn normalizar(valor: &str) -> String {
    let mut s = String::with_capacity(valor.len());
    let mut pendente = String::new();
    for ch in valor.chars() {
        let ch = if ch == '\u{3000}' { ' ' } else { ch };
        match ch {
            ' ' | '\t' => pendente.push(ch),
            '\n' => {
                pendente.clear();
                s.push('\n');
            }
            _ => {
                s.push_str(&pendente);
                pendente.clear();
                s.push(ch);
            }
        }
    }
    s.push_str(&pendente);
    let mut t = String::with_capacity(s.len());
    let mut quebras = 0;
    for ch in s.chars() {
        if ch == '\n' {
            quebras += 1;
            continue;
        }
        t.extend(std::iter::repeat_n(
            '\n',
            if quebras >= 3 { 2 } else { quebras },
        ));
        quebras = 0;
        t.push(ch);
    }
    t.extend(std::iter::repeat_n(
        '\n',
        if quebras >= 3 { 2 } else { quebras },
    ));
    trim(&t).to_string()
}

/// `scoreText`: letras e números (em unidades UTF-16) menos 4 por `�` ou `□`.
pub fn pontuar_texto(valor: &str) -> i64 {
    let n = normalizar(valor);
    if n.is_empty() {
        return 0;
    }
    let letras: usize = n
        .chars()
        .filter(|&c| letra(c) || numero(c))
        .map(char::len_utf16)
        .sum();
    let trocas = n.chars().filter(|&c| c == '\u{FFFD}' || c == '□').count();
    letras as i64 - 4 * trocas as i64
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn dicionario_e_texto() {
        assert_eq!(ler_dicionario("a\r\nb\n\n"), ["<blank>", "a", "b", " "]);
        assert_eq!(ler_dicionario(""), ["<blank>", " "]);
        assert_eq!(ler_dicionario("a\r\r\nb\r\r"), ["<blank>", "a", "b\r", " "]);
        assert_eq!(normalizar("\u{3000}a \t\n\n\n\nb  \n"), "a\n\nb");
        assert_eq!(pontuar_texto("ab□ 𠀀"), 4 - 4);
        assert_eq!(
            largura_reconhecedor(Some(100), Some(48), 48.0, 960.0),
            104.0
        );
        assert_eq!(largura_reconhecedor(None, Some(0), 48.0, 960.0), 48.0);
    }

    #[test]
    fn ctc_sem_repetir() {
        let dic = ler_dicionario("a\nb");
        // passos: a, a, branco, a, b → "aab"
        let p = |i: usize| (0..4).map(move |c| if c == i { 0.9f32 } else { 0.1 / 3.0 });
        let dados: Vec<f32> = [1, 1, 0, 1, 2].into_iter().flat_map(p).collect();
        let (t, s) = ctc_decodificar(&dados, &[1, 5, 4], &dic);
        assert_eq!(t, "aab");
        assert!((s - 0.9f32 as f64).abs() < 1e-12);
    }
}

#[cfg(test)]
mod goldens {
    use super::*;
    use crate::leitura::filtros::golden::*;

    #[test]
    fn igual_ao_koma_atual() {
        let g = ler(include_str!("goldens/ctc.json"));
        for (i, c) in lista(&g["decode"]).iter().enumerate() {
            let dic: Vec<String> = lista(&c["dict"]).iter().map(|v| s(v).to_string()).collect();
            let (texto, nota) = ctc_decodificar(&f32s(&c["data"]), &us(&c["dims"]), &dic);
            assert_eq!(texto, s(&c["text"]), "decode {i}");
            assert!(
                igual(nota, n(&c["score"])),
                "decode {i}: {nota} != {}",
                c["score"]
            );
        }
        for (i, c) in lista(&g["dict"]).iter().enumerate() {
            let esperado: Vec<&str> = lista(&c["out"]).iter().map(s).collect();
            assert_eq!(ler_dicionario(s(&c["content"])), esperado, "dict {i}");
        }
        for (i, c) in lista(&g["textos"]).iter().enumerate() {
            assert_eq!(normalizar(s(&c["s"])), s(&c["norm"]), "normalizar {i}");
            assert_eq!(pontuar_texto(s(&c["s"])) as f64, n(&c["score"]), "nota {i}");
        }
        for (i, c) in lista(&g["larguras"]).iter().enumerate() {
            let (w, h) = (u(&c["w"]) as u32, u(&c["h"]) as u32);
            assert_eq!(
                largura_reconhecedor(Some(w), Some(h), 48.0, 960.0),
                n(&c["out"]),
                "largura {i}"
            );
        }
    }
}
