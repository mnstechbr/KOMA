//! Propaganda de sites, marcas d'água e créditos de grupos (`isPromoText`, `setPromoNames`).
//! As expressões regulares da versão anterior do KOMA são casadas à mão (o projeto não tem `regex`, e a
//! segunda alternativa de `SITE` usa um lookahead negativo). Sem a flag `u`, maiúsculas e
//! minúsculas só se igualam em ASCII, e `\b` só conhece `[A-Za-z0-9_]`.

use std::sync::RwLock;

use crate::traducao::json_js::branco;

/// Nomes das fontes do usuário, já limpos (`setPromoNames`). Vazio desliga.
static NOMES: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// `setPromoNames`: minúsculas, só `[a-z0-9]`, pelo menos 5 letras, sem repetir.
pub fn definir_nomes(lista: &[String]) {
    *NOMES.write().unwrap_or_else(|e| e.into_inner()) = limpar_nomes(lista);
}

/// Os nomes como `setPromoNames` os guarda.
pub fn limpar_nomes(lista: &[String]) -> Vec<String> {
    let mut nomes: Vec<String> = Vec::new();
    for item in lista {
        let limpo: String = item
            .to_lowercase()
            .chars()
            .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            .collect();
        if limpo.chars().count() >= 5 && !nomes.contains(&limpo) {
            nomes.push(limpo);
        }
    }
    nomes
}

/// `isPromoText`, com os nomes de `definir_nomes`.
pub fn propaganda(texto: &str) -> bool {
    propaganda_com(texto, &NOMES.read().unwrap_or_else(|e| e.into_inner()))
}

/// `isPromoText` com uma lista de nomes já limpa (`limpar_nomes`), sem o estado global.
pub fn propaganda_com(texto: &str, nomes_limpos: &[String]) -> bool {
    // `text.replace(/\s+/g, ' ')`, já em minúsculas ASCII.
    let mut c: Vec<char> = Vec::with_capacity(texto.len());
    for ch in texto.chars() {
        if branco(ch) {
            if c.last() != Some(&' ') {
                c.push(' ');
            }
        } else {
            c.push(ch.to_ascii_lowercase());
        }
    }
    site(&c) || grupos(&c) || nomes(&c, nomes_limpos)
}

fn palavra(c: &[char], i: isize) -> bool {
    i >= 0 && (i as usize) < c.len() && {
        let ch = c[i as usize];
        ch.is_ascii_alphanumeric() || ch == '_'
    }
}

/// `\b` na posição `i`.
fn borda(c: &[char], i: usize) -> bool {
    palavra(c, i as isize - 1) != palavra(c, i as isize)
}

/// O texto em `i` começa com `lit`? (`lit` em minúsculas; `0`, `6` e `?` como em `c[o0]m`.)
fn em(c: &[char], i: usize, lit: &str) -> bool {
    let mut resto = c.get(i..).unwrap_or(&[]).iter();
    lit.chars().all(|l| {
        resto.next().is_some_and(|&ch| match l {
            'O' => ch == 'o' || ch == '0',
            'G' => ch == 'g' || ch == '6',
            _ => ch == l,
        })
    })
}

/// Tamanho de `[a-z0-9-]*` a partir de `i`.
fn dominio(c: &[char], i: usize) -> usize {
    c[i..]
        .iter()
        .take_while(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || **ch == '-')
        .count()
}

fn brancos(c: &[char], i: usize) -> usize {
    c[i.min(c.len())..]
        .iter()
        .take_while(|ch| branco(**ch))
        .count()
}

/// `tld` em `p` seguido de `\b`, para alguma das alternativas.
fn tld(c: &[char], p: usize, opcoes: &[&str]) -> Vec<usize> {
    opcoes
        .iter()
        .filter(|t| em(c, p, t) && borda(c, p + t.chars().count()))
        .map(|t| p + t.chars().count())
        .collect()
}

const TLD_1: [&str; 13] = [
    "cOm", "OrG", "net", "ink", "xyz", "top", "site", "club", "online", "info", "live", "lol",
    "moe",
];
const TLD_2: [&str; 5] = ["io", "to", "me", "cc", "fun"];
const TLD_3: [&str; 3] = ["OrG", "ink", "xyz"];

/// `SITE`.
fn site(c: &[char]) -> bool {
    for i in 0..c.len() {
        if !borda(c, i) {
            continue;
        }
        let n = dominio(c, i);
        if n < 3 {
            continue;
        }
        let fim = i + n;
        if c.get(fim) == Some(&'.') {
            if !tld(c, fim + 1, &TLD_1).is_empty() {
                return true;
            }
            // `(?![.,]?\s+[a-z])`
            let segue_palavra = |p: usize| {
                let tenta = |q: usize| {
                    let b = brancos(c, q);
                    b > 0 && c.get(q + b).is_some_and(|ch| ch.is_ascii_lowercase())
                };
                tenta(p) || (matches!(c.get(p), Some('.' | ',')) && tenta(p + 1))
            };
            if tld(c, fim + 1, &TLD_2)
                .into_iter()
                .any(|p| !segue_palavra(p))
            {
                return true;
            }
        }
        let p = fim + brancos(c, fim);
        if c.get(p) == Some(&'.') {
            let b = brancos(c, p + 1);
            if b > 0 && !tld(c, p + 1 + b, &TLD_3).is_empty() {
                return true;
            }
        }
    }
    false
}

const TRECHOS: [&str; 15] = [
    "discord",
    "patreon",
    "kofi",
    "ko-fi",
    "read the chapter",
    "read the latest",
    "fastest release",
    "웹툰왕국",
    "웹툰제공",
    "scanlat",
    "http/",
    "https/",
    "www.",
    "dear readers",
    "happy reading",
];
const TRECHOS_2: [&str; 3] = ["brought to you by", "show your support", "read this series"];

/// `GROUPS`.
fn grupos(c: &[char]) -> bool {
    for i in 0..c.len() {
        if TRECHOS.iter().chain(TRECHOS_2.iter()).any(|t| em(c, i, t)) {
            return true;
        }
        // `latest chapters?\b`
        if em(c, i, "latest chapter") {
            let p = i + 14;
            if borda(c, p) || (c.get(p) == Some(&'s') && borda(c, p + 1)) {
                return true;
            }
        }
        if !borda(c, i) {
            continue;
        }
        // `\bread (it )?(at|on)\b`
        if em(c, i, "read ") {
            for p in [i + 5, i + 8] {
                if (p == i + 5 || em(c, i + 5, "it "))
                    && (em(c, p, "at") || em(c, p, "on"))
                    && borda(c, p + 2)
                {
                    return true;
                }
            }
        }
        // `\b[a-z]{3,} ?scans?\b`
        let letras = c[i..]
            .iter()
            .take_while(|ch| ch.is_ascii_lowercase())
            .count();
        for n in 3..=letras {
            let p = i + n;
            for q in [p, p + 1] {
                if q == p + 1 && c.get(p) != Some(&' ') {
                    continue;
                }
                if em(c, q, "scan")
                    && (borda(c, q + 4) || (c.get(q + 4) == Some(&'s') && borda(c, q + 5)))
                {
                    return true;
                }
            }
        }
    }
    false
}

/// `names.pattern`: cada nome com um branco opcional entre as letras.
fn nomes(c: &[char], nomes: &[String]) -> bool {
    nomes.iter().any(|nome| {
        let letras: Vec<char> = nome.chars().collect();
        (0..c.len()).any(|i| {
            if c[i] != letras[0] {
                return false;
            }
            let mut p = i + 1;
            for &l in &letras[1..] {
                if c.get(p).is_some_and(|ch| branco(*ch)) {
                    p += 1;
                }
                if c.get(p) != Some(&l) {
                    return false;
                }
                p += 1;
            }
            true
        })
    })
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn reconhece_propaganda_de_sites_e_grupos() {
        for t in [
            "Read at LENDOSCANS.COM",
            "leitorx. org",
            "LeitorX.Org",
            "join our discord",
            "read on leitorpar.to",
            "patreon.me",
            "ScanLator.Ink",
            "SCANLATION.I NK",
            "OUR\nDISCORD\n.GG",
            "LEITORL69.COM",
            "HTTPS//LEITK.COM",
            "NDOSCANS.CM",
        ] {
            assert!(propaganda(t), "{t}");
        }
    }

    #[test]
    fn nao_confunde_fala_com_endereco() {
        for t in [
            "...A LIFE BY THE BLADE LEAVES ITS MARK. TO THINK I STILL FEEL THE URGE TO COMPETE.",
            "DON'T TELL ME... THE GOD OF BATTLE?",
            "WAIT, ME TOO?",
            "I GAVE IT TO HIM. ME? NEVER.",
            "ALL THE WAY. TO THE TOP!",
            "HE SAID. IO SONO.",
            "EU VOU TE ESMAGAR EM PEDACINHOS, COM CERTEZA!",
            "ISSO QUER DIZER QUE, COM A UNIFICAÇÃO DE PUNHO-MAGIA, ATÉ SETE CAMADAS É POSSÍVEL!",
            "Ele parou. Com isso, acabou.",
            "Valha-me Deus... Como ele pôde?",
            "Entrei no site. Nada.",
        ] {
            assert!(!propaganda(t), "{t}");
        }
    }
}

#[cfg(test)]
mod goldens {
    use super::*;
    use crate::leitura::filtros::golden::*;

    #[test]
    fn igual_ao_koma_atual() {
        let g = ler(include_str!("goldens/promo.json"));
        for (i, c) in lista(&g["casos"]).iter().enumerate() {
            let nomes: Vec<String> = lista(&c["names"])
                .iter()
                .map(|v| s(v).to_string())
                .collect();
            let out = propaganda_com(s(&c["text"]), &limpar_nomes(&nomes));
            assert_eq!(Some(out), c["out"].as_bool(), "promo {i}: {c}");
        }
    }
}
