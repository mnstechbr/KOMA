//! O que o motor precisa do JavaScript byte a byte: `JSON.stringify`, `String.prototype.trim`,
//! `String(valor)` e o SHA-256 da chave dos checkpoints (a crate não tem `sha2`).
//!
//! Texto lido do SQLite não guarda surrogate solto em Rust: vira U+FFFD na leitura, e a chave
//! desse checkpoint deixa de bater com a do bridge (que escreveria `\udXXX`).

use serde_json::{Map, Value};

/// `JSON.stringify(valor)`: sem espaços, chaves na ordem de inserção, número inteiro sem `.0`.
pub fn stringify(valor: &Value) -> String {
    let mut saida = String::new();
    escrever(valor, &mut saida);
    saida
}

fn escrever(valor: &Value, saida: &mut String) {
    match valor {
        Value::Null => saida.push_str("null"),
        Value::Bool(b) => saida.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => saida.push_str(&i.to_string()),
            (_, Some(u), _) => saida.push_str(&u.to_string()),
            (_, _, Some(f)) => saida.push_str(&numero(f)),
            _ => saida.push_str("null"),
        },
        // As escapas do serde_json são as do JS: `\"`, `\\`, `\b\f\n\r\t`, demais controles
        // como `\u00xx` minúsculo; `/`, U+2028 e não ASCII saem crus.
        Value::String(s) => saida.push_str(&Value::String(s.clone()).to_string()),
        Value::Array(lista) => {
            saida.push('[');
            for (i, item) in lista.iter().enumerate() {
                if i > 0 {
                    saida.push(',');
                }
                escrever(item, saida);
            }
            saida.push(']');
        }
        Value::Object(mapa) => {
            saida.push('{');
            // Ordem de `Object.keys`: chave que é índice de array vem antes.
            for (i, chave) in chaves(mapa).into_iter().enumerate() {
                if i > 0 {
                    saida.push(',');
                }
                saida.push_str(&Value::String(chave.clone()).to_string());
                saida.push(':');
                escrever(&mapa[chave], saida);
            }
            saida.push('}');
        }
    }
}

/// `Number.prototype.toString()` (ECMA-262 Number::toString, base 10).
pub fn numero(f: f64) -> String {
    if f.is_nan() || f.is_infinite() {
        return "null".into();
    }
    if f == 0.0 {
        return "0".into();
    }
    // `{:e}` do Rust dá os dígitos mais curtos que voltam ao mesmo número, como o JS.
    let cientifico = format!("{:e}", f.abs());
    let (mantissa, expoente) = cientifico.split_once('e').unwrap_or((&cientifico, "0"));
    let digitos: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let k = digitos.len() as i32;
    let n = expoente.parse::<i32>().unwrap_or(0) + 1;
    let corpo = if k <= n && n <= 21 {
        format!("{digitos}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digitos[..n as usize], &digitos[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digitos}", "0".repeat((-n) as usize))
    } else {
        let sinal = if n - 1 < 0 { '-' } else { '+' };
        let resto = if k > 1 {
            format!(".{}", &digitos[1..])
        } else {
            String::new()
        };
        format!("{}{resto}e{sinal}{}", &digitos[..1], (n - 1).abs())
    };
    if f < 0.0 { format!("-{corpo}") } else { corpo }
}

/// Espaço em branco do JS (`\s` e `trim`): difere do `char::is_whitespace` em U+0085 (não é)
/// e U+FEFF (é).
pub fn branco(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// `texto.trim()`.
pub fn trim(texto: &str) -> &str {
    texto.trim_matches(branco)
}

/// `texto.length`: unidades UTF-16.
pub fn tamanho(texto: &str) -> usize {
    texto.encode_utf16().count()
}

/// `String(valor)` para o que vem de `JSON.parse`; `None` é `undefined`.
pub fn texto(valor: Option<&Value>) -> String {
    match valor {
        None => "undefined".into(),
        Some(Value::Null) => "null".into(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.as_f64().map_or_else(|| n.to_string(), numero),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(lista)) => lista
            .iter()
            .map(|v| match v {
                Value::Null => String::new(),
                v => texto(Some(v)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".into(),
    }
}

/// Verdadeiro no sentido do JS (`if (valor)`).
pub fn verdadeiro(valor: Option<&Value>) -> bool {
    match valor {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `Object.keys(objeto)`: chaves que são índice de array primeiro, em ordem numérica; o resto na
/// ordem de inserção.
pub fn chaves(objeto: &Map<String, Value>) -> Vec<&String> {
    let indice = |k: &str| -> Option<u32> {
        let ok = !k.is_empty()
            && k.bytes().all(|b| b.is_ascii_digit())
            && (k == "0" || !k.starts_with('0'));
        ok.then(|| k.parse::<u32>().ok())
            .flatten()
            .filter(|n| *n != u32::MAX)
    };
    let mut numericas: Vec<(u32, &String)> = objeto
        .keys()
        .filter_map(|k| indice(k).map(|n| (n, k)))
        .collect();
    numericas.sort_by_key(|p| p.0);
    numericas
        .into_iter()
        .map(|p| p.1)
        .chain(objeto.keys().filter(|k| indice(k).is_none()))
        .collect()
}

/// SHA-256 em hexadecimal minúsculo (`createHash('sha256').update(texto).digest('hex')`).
pub fn sha256_hex(dados: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = dados.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((dados.len() as u64).wrapping_mul(8)).to_be_bytes());
    for bloco in msg.chunks(64) {
        let mut w = [0u32; 64];
        for (i, p) in bloco.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([p[0], p[1], p[2], p[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sha256_vetores_conhecidos() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // Dois blocos (56 bytes exatos de mensagem).
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn numeros_como_o_js() {
        let casos = [
            (1.0, "1"),
            (-0.0, "0"),
            (1.5, "1.5"),
            (0.1, "0.1"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (123456789012.5, "123456789012.5"),
            (0.000001, "0.000001"),
            (1e-7, "1e-7"),
            (1.5e-7, "1.5e-7"),
            (-2.25e30, "-2.25e+30"),
            (2.4, "2.4"),
        ];
        for (f, esperado) in casos {
            assert_eq!(numero(f), esperado, "{f}");
        }
    }

    #[test]
    fn stringify_como_o_js() {
        let v = json!({"b": 1.0, "a": [true, null, "x\u{1}\"\\/\n\u{2028}é"], "c": {}});
        assert_eq!(
            stringify(&v),
            "{\"b\":1,\"a\":[true,null,\"x\\u0001\\\"\\\\/\\n\u{2028}é\"],\"c\":{}}"
        );
    }

    #[test]
    fn trim_do_js() {
        assert_eq!(trim("\u{FEFF} a \u{85}"), "a \u{85}");
        assert_eq!(trim("\u{3000}\n"), "");
    }

    #[test]
    fn chaves_na_ordem_do_js() {
        let v = json!({"b": 1, "10": 1, "a": 1, "2": 1, "01": 1});
        let m = v.as_object().unwrap();
        let k: Vec<&str> = chaves(m).into_iter().map(String::as_str).collect();
        assert_eq!(k, ["2", "10", "b", "a", "01"]);
    }
}
