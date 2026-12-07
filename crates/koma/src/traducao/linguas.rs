//! Idiomas de destino (`lib/languages.ts`) e o código de origem aceito pelo motor.

/// `TargetInfo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Destino {
    pub codigo: &'static str,
    pub nome: &'static str,
    pub curto: &'static str,
    pub prompt: &'static str,
}

const fn destino(
    codigo: &'static str,
    nome: &'static str,
    curto: &'static str,
    prompt: &'static str,
) -> Destino {
    Destino {
        codigo,
        nome,
        curto,
        prompt,
    }
}

/// `TARGET_LANGUAGES`: só idiomas de alfabeto latino, porque o desenho usa fontes latinas.
pub const DESTINOS: [Destino; 6] = [
    destino(
        "pt-br",
        "Português (Brasil)",
        "PT-BR",
        "Brazilian Portuguese",
    ),
    destino("en", "English", "EN", "English"),
    destino("es", "Español", "ES", "Spanish (neutral Latin American)"),
    destino("fr", "Français", "FR", "French"),
    destino("de", "Deutsch", "DE", "German"),
    destino("it", "Italiano", "IT", "Italian"),
];

/// `isTargetLanguage(valor)`.
pub fn e_destino(valor: &str) -> bool {
    DESTINOS.iter().any(|d| d.codigo == valor)
}

/// `targetInfo(code)`: `pt` vale `pt-br`; código desconhecido também cai em `pt-br`.
pub fn destino_info(codigo: &str) -> Destino {
    let normal = codigo.to_lowercase();
    DESTINOS
        .iter()
        .find(|d| d.codigo == normal || (normal == "pt" && d.codigo == "pt-br"))
        .copied()
        .unwrap_or(DESTINOS[0])
}

/// `sameLanguage(chapterLanguage, target)`: `es-la` conta como `es`; `pt` não conta como `pt-br`.
pub fn mesma_lingua(lingua_capitulo: &str, destino: &str) -> bool {
    let lingua = lingua_capitulo.to_lowercase();
    let quer = destino.to_lowercase();
    lingua == quer || (!quer.contains('-') && lingua.starts_with(&format!("{quer}-")))
}

/// `^(auto|[a-z]{2,3}(?:-[a-zA-Z]{2,8})?)$`.
pub fn origem_valida(origem: &str) -> bool {
    if origem == "auto" {
        return true;
    }
    let (base, regiao) = match origem.split_once('-') {
        Some((b, r)) => (b, Some(r)),
        None => (origem, None),
    };
    (2..=3).contains(&base.len())
        && base.bytes().all(|b| b.is_ascii_lowercase())
        && regiao.is_none_or(|r| {
            (2..=8).contains(&r.len()) && r.bytes().all(|b| b.is_ascii_alphabetic())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origem_como_a_regex() {
        for ok in [
            "auto",
            "en",
            "es-la",
            "zh-hk",
            "pt-BR",
            "fil",
            "en-Abcdefgh",
        ] {
            assert!(origem_valida(ok), "{ok}");
        }
        for ruim in [
            "",
            "AUTO",
            "e",
            "engl",
            "es-419",
            "es-",
            "es-l",
            "en-abcdefghi",
            "en-US-x",
            "en\n",
            "ko-ㄱㄴ",
        ] {
            assert!(!origem_valida(ruim), "{ruim}");
        }
    }

    #[test]
    fn destino_e_mesma_lingua() {
        assert_eq!(destino_info("PT").codigo, "pt-br");
        assert_eq!(destino_info("xx").codigo, "pt-br");
        assert_eq!(
            destino_info("Es").prompt,
            "Spanish (neutral Latin American)"
        );
        assert!(mesma_lingua("es-la", "es"));
        assert!(!mesma_lingua("pt", "pt-br"));
        assert!(mesma_lingua("PT-BR", "pt-br"));
    }
}
