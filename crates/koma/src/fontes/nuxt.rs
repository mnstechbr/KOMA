//! `public-data.ts`: lê o `window.__NUXT__` de uma página sem executar nada. Parte C.
//!
//! Lê só valores serializados: literais, listas, objetos, `Array(n)` e a função imediata que o
//! Nuxt escreve (`(function(a,b){a.x=b;return {...}})(...)`), com as mesmas recusas da ponte.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use scraper::{Html, Selector};
use serde_json::{Map, Value};

use super::titulos::{aparar, espaco};
use super::{ErroFonte, Resultado};
use crate::biblioteca::numero;

const SEM_DADOS: &str = "A fonte não retornou seus dados públicos de catálogo.";
const LIMITE: &str = "Os dados da fonte excederam o limite de leitura.";
const FORMATO: &str = "Formato público não suportado.";
const CHAVE: &str = "Chave de catálogo inválida.";
const SERIALIZACAO: &str = "Serialização de catálogo não suportada.";
const REFERENCIA: &str = "Referência de catálogo inválida.";
const MUDOU: &str = "A fonte mudou o formato de dados públicos; nenhum script foi executado.";
const PROIBIDAS: [&str; 3] = ["__proto__", "constructor", "prototype"];
/// Aninhamento máximo no texto; acima de 100 a leitura recusaria de qualquer jeito.
const ANINHAMENTO: usize = 128;

type R<T> = Result<T, &'static str>;

/// `readNuxtData(html)`, sem a mensagem do erro.
pub fn ler(html: &str) -> Option<Value> {
    ler_ou_erro(html).ok()
}

/// `readNuxtData(html)` com a mensagem de erro da ponte (ela vai para o banco).
// Texto que a ponte nem conseguiria analisar (erro de sintaxe) sai com a mensagem de formato
// mudado; um valor cíclico ou grande demais para virar JSON sai com a de limite de leitura.
pub fn ler_ou_erro(html: &str) -> Resultado<Value> {
    let documento = Html::parse_document(html);
    let seletor = Selector::parse("script").unwrap();
    let script = documento
        .select(&seletor)
        .map(|e| e.text().collect::<String>())
        .find(|t| aparar(t).starts_with("window.__NUXT__="))
        .ok_or_else(|| ErroFonte::novo(SEM_DADOS))?;
    let texto: Vec<char> = script[script.find('=').unwrap() + 1..].chars().collect();
    let no = Analisador {
        c: &texto,
        i: 0,
        prox: None,
        nivel: 0,
    }
    .seq()
    .map_err(ErroFonte::novo)?;
    let valor = Leitor { vistos: 0 }
        .ler(&no, &HashMap::new(), 0)
        .map_err(ErroFonte::novo)?;
    json(&valor, 0, &mut 0).map_err(ErroFonte::novo)
}

/// `findData(value, predicate)`: busca em profundidade, do último filho para o primeiro.
pub fn achar<'a>(valor: &'a Value, teste: &dyn Fn(&Value) -> bool) -> Option<&'a Value> {
    let mut pendentes = vec![valor];
    let mut vistos = 0;
    while !pendentes.is_empty() && vistos < 100_000 {
        vistos += 1;
        let item = pendentes.pop().unwrap();
        match item {
            Value::Array(a) => {
                if teste(item) {
                    return Some(item);
                }
                pendentes.extend(a);
            }
            Value::Object(m) => {
                if teste(item) {
                    return Some(item);
                }
                pendentes.extend(valores_js(m));
            }
            _ => {}
        }
    }
    None
}

/// `Object.values`: chaves que são índices primeiro, em ordem crescente.
fn valores_js(m: &Map<String, Value>) -> impl Iterator<Item = &Value> {
    let mut indices: Vec<(u32, &Value)> = m
        .iter()
        .filter_map(|(k, v)| Some((indice(k)?, v)))
        .collect();
    indices.sort_by_key(|p| p.0);
    let resto = m.iter().filter(|(k, _)| indice(k).is_none()).map(|p| p.1);
    indices.into_iter().map(|p| p.1).chain(resto)
}

/// Chave que o JavaScript trata como índice (`"0"`..`"4294967294"`, sem zero à esquerda).
fn indice(k: &str) -> Option<u32> {
    let ok =
        !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()) && (k == "0" || !k.starts_with('0'));
    k.parse::<u32>().ok().filter(|&n| ok && n < u32::MAX)
}

/// `String(numero)` do JavaScript.
fn texto_numero(f: f64) -> String {
    if f == 0.0 {
        return "0".into();
    }
    if !f.is_finite() {
        return if f.is_nan() {
            "NaN"
        } else if f > 0.0 {
            "Infinity"
        } else {
            "-Infinity"
        }
        .into();
    }
    let sinal = if f < 0.0 { "-" } else { "" };
    let e = format!("{:e}", f.abs());
    let (mantissa, exp) = e.split_once('e').unwrap();
    let d: String = mantissa.chars().filter(|c| *c != '.').collect();
    let (k, n) = (d.len() as i32, exp.parse::<i32>().unwrap() + 1);
    let corpo = if k <= n && n <= 21 {
        format!("{d}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &d[..n as usize], &d[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{d}", "0".repeat(-n as usize))
    } else {
        let resto = if k > 1 {
            format!(".{}", &d[1..])
        } else {
            String::new()
        };
        format!(
            "{}{resto}e{}{}",
            &d[..1],
            if n > 0 { "+" } else { "-" },
            (n - 1).abs()
        )
    };
    format!("{sinal}{corpo}")
}

// ---------- Texto -> árvore ----------

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Id(String),
    Str(String),
    Num(f64),
    BigInt,
    P(&'static str),
    Fim,
}

enum No {
    Valor(Val),
    Id(String),
    Lista(Vec<Option<No>>),
    Objeto(Vec<Option<(String, No)>>),
    Unario(&'static str, Box<No>),
    Chamada(Box<No>, Vec<No>),
    Funcao(Funcao),
    /// `a.b` ou `a[x]`: só vale como alvo de atribuição.
    Membro(Box<No>, Option<Val>),
    Atrib(Box<No>, Box<No>),
    /// Sintaxe válida que a leitura recusa (`this`, `...x`, BigInt, sequência).
    Outro,
}

struct Funcao {
    params: Vec<String>,
    corpo: Vec<Instr>,
}

enum Instr {
    Expr(No),
    Retorno(Option<No>),
    Outra,
}

const PALAVRAS: [&str; 24] = [
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "finally",
    "for",
    "if",
    "import",
    "in",
    "instanceof",
    "new",
    "super",
    "switch",
    "try",
    "while",
];
const INSTRUCOES: [&str; 17] = [
    "var", "let", "const", "if", "for", "while", "do", "switch", "try", "throw", "function",
    "class", "break", "continue", "with", "debugger", "import",
];

fn quebra(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

struct Analisador<'a> {
    c: &'a [char],
    i: usize,
    /// Próximo token já lido: (token, quebra de linha antes, fim).
    prox: Option<(Tok, bool, usize)>,
    nivel: usize,
}

impl Analisador<'_> {
    fn ch(&self, i: usize) -> Option<char> {
        self.c.get(i).copied()
    }

    fn espiar(&mut self) -> R<(Tok, bool)> {
        if self.prox.is_none() {
            self.prox = Some(self.lexar()?);
        }
        let (t, nl, _) = self.prox.as_ref().unwrap();
        Ok((t.clone(), *nl))
    }

    fn pegar(&mut self) -> R<Tok> {
        self.espiar()?;
        let (t, _, fim) = self.prox.take().unwrap();
        self.i = fim;
        Ok(t)
    }

    fn esperar(&mut self, p: &'static str) -> R<()> {
        if self.pegar()? == Tok::P(p) {
            Ok(())
        } else {
            Err(MUDOU)
        }
    }

    fn lexar(&self) -> R<(Tok, bool, usize)> {
        let mut i = self.i;
        let mut nl = false;
        loop {
            match (self.ch(i), self.ch(i + 1)) {
                (Some(c), _) if espaco(c) => {
                    nl |= quebra(c);
                    i += 1;
                }
                (Some('/'), Some('/')) => {
                    while self.ch(i).is_some_and(|c| !quebra(c)) {
                        i += 1;
                    }
                }
                (Some('/'), Some('*')) => {
                    i += 2;
                    while !(self.ch(i) == Some('*') && self.ch(i + 1) == Some('/')) {
                        nl |= quebra(self.ch(i).ok_or(MUDOU)?);
                        i += 1;
                    }
                    i += 2;
                }
                _ => break,
            }
        }
        let Some(c) = self.ch(i) else {
            return Ok((Tok::Fim, nl, i));
        };
        let prox = self.ch(i + 1);
        let inicio_id = |c: char| {
            c == '$' || c == '_' || c.is_ascii_alphabetic() || (!c.is_ascii() && c.is_alphabetic())
        };
        if inicio_id(c) {
            let mut j = i;
            while self.ch(j).is_some_and(|c| {
                inicio_id(c)
                    || c.is_ascii_digit()
                    || (!c.is_ascii() && c.is_alphanumeric())
                    || c == '\u{200c}'
                    || c == '\u{200d}'
            }) {
                j += 1;
            }
            if self.ch(j) == Some('\\') {
                return Err(MUDOU);
            }
            return Ok((Tok::Id(self.c[i..j].iter().collect()), nl, j));
        }
        if c.is_ascii_digit() || (c == '.' && prox.is_some_and(|p| p.is_ascii_digit())) {
            return self.numero(i).map(|(t, j)| (t, nl, j));
        }
        if c == '"' || c == '\'' {
            return self.string(i).map(|(t, j)| (Tok::Str(t), nl, j));
        }
        let tres = (prox, self.ch(i + 2));
        let (p, n): (&'static str, usize) = match (c, tres) {
            ('.', (Some('.'), Some('.'))) => ("...", 3),
            ('=', (Some('>'), _)) => ("=>", 2),
            ('=', (Some('='), _)) | ('!', (Some('='), _)) => ("==", 2),
            ('-', (Some('-' | '='), _)) | ('+', (Some('+' | '='), _)) => ("+=", 2),
            _ => match c {
                '(' => ("(", 1),
                ')' => (")", 1),
                '[' => ("[", 1),
                ']' => ("]", 1),
                '{' => ("{", 1),
                '}' => ("}", 1),
                ',' => (",", 1),
                ';' => (";", 1),
                ':' => (":", 1),
                '.' => (".", 1),
                '=' => ("=", 1),
                '!' => ("!", 1),
                '-' => ("-", 1),
                '+' => ("+", 1),
                '~' => ("~", 1),
                '*' => ("*", 1),
                // Operadores, modelos e o resto: nada disso é lido.
                _ => ("?", 1),
            },
        };
        Ok((Tok::P(p), nl, i + n))
    }

    fn numero(&self, i: usize) -> R<(Tok, usize)> {
        let mut j = i;
        let radical =
            self.ch(i) == Some('0') && self.ch(i + 1).is_some_and(|c| "xXoObB".contains(c));
        while let Some(c) = self.ch(j) {
            let sinal = (c == '+' || c == '-')
                && !radical
                && j > i
                && matches!(self.ch(j - 1), Some('e' | 'E'));
            if !(c.is_ascii_alphanumeric() || c == '_' || c == '.' || sinal) {
                break;
            }
            j += 1;
        }
        let s: String = self.c[i..j].iter().filter(|c| **c != '_').collect();
        if s.ends_with('n') {
            return Ok((Tok::BigInt, j));
        }
        let base = |r: u32, d: &str| -> R<f64> {
            if d.is_empty() {
                return Err(MUDOU);
            }
            d.chars().try_fold(0.0, |acc, c| {
                c.to_digit(r)
                    .map(|v| acc * r as f64 + v as f64)
                    .ok_or(MUDOU)
            })
        };
        let n = if radical {
            let r = match &s[1..2] {
                "x" | "X" => 16,
                "o" | "O" => 8,
                _ => 2,
            };
            base(r, &s[2..])?
        } else if s.len() > 1
            && s.starts_with('0')
            && s.bytes().all(|b| b.is_ascii_digit())
            && s.bytes().all(|b| b < b'8')
        {
            base(8, &s[1..])?
        } else {
            s.parse::<f64>().map_err(|_| MUDOU)?
        };
        Ok((Tok::Num(n), j))
    }

    fn string(&self, i: usize) -> R<(String, usize)> {
        let aspa = self.c[i];
        let mut j = i + 1;
        let mut u: Vec<u16> = Vec::new();
        let hex = |de: usize, n: usize| -> R<u32> {
            let d: String = self.c.get(de..de + n).ok_or(MUDOU)?.iter().collect();
            if d.len() != n {
                return Err(MUDOU);
            }
            u32::from_str_radix(&d, 16).map_err(|_| MUDOU)
        };
        loop {
            let c = self.ch(j).ok_or(MUDOU)?;
            j += 1;
            if c == aspa {
                return Ok((String::from_utf16_lossy(&u), j));
            }
            if c == '\n' || c == '\r' {
                return Err(MUDOU);
            }
            if c != '\\' {
                let mut b = [0; 2];
                u.extend_from_slice(c.encode_utf16(&mut b));
                continue;
            }
            let e = self.ch(j).ok_or(MUDOU)?;
            j += 1;
            let ponto: Option<u32> = match e {
                'b' => Some(8),
                'f' => Some(12),
                'n' => Some(10),
                'r' => Some(13),
                't' => Some(9),
                'v' => Some(11),
                '\r' => {
                    if self.ch(j) == Some('\n') {
                        j += 1;
                    }
                    None
                }
                '\n' | '\u{2028}' | '\u{2029}' => None,
                'x' => {
                    j += 2;
                    Some(hex(j - 2, 2)?)
                }
                'u' if self.ch(j) == Some('{') => {
                    let fim = (j..self.c.len()).find(|&k| self.c[k] == '}').ok_or(MUDOU)?;
                    let v = hex(j + 1, fim - j - 1)?;
                    j = fim + 1;
                    Some(v).filter(|v| *v <= 0x10ffff).map(Some).ok_or(MUDOU)?
                }
                'u' => {
                    j += 4;
                    Some(hex(j - 4, 4)?)
                }
                '0'..='7' => {
                    // Octal antigo: até 3 dígitos, no máximo 255.
                    let mut v = e.to_digit(8).unwrap();
                    let max = if e <= '3' { 2 } else { 1 };
                    for _ in 0..max {
                        match self.ch(j).and_then(|c| c.to_digit(8)) {
                            Some(d) => {
                                v = v * 8 + d;
                                j += 1;
                            }
                            None => break,
                        }
                    }
                    Some(v)
                }
                c => Some(c as u32),
            };
            if let Some(p) = ponto {
                match char::from_u32(p) {
                    Some(c) => {
                        let mut b = [0; 2];
                        u.extend_from_slice(c.encode_utf16(&mut b));
                    }
                    // Metade de par substituto: junta com a outra se vier.
                    None => u.push(p as u16),
                }
            }
        }
    }

    fn seq(&mut self) -> R<No> {
        let primeiro = self.atrib()?;
        if self.espiar()?.0 != Tok::P(",") {
            return Ok(primeiro);
        }
        while self.espiar()?.0 == Tok::P(",") {
            self.pegar()?;
            self.atrib()?;
        }
        Ok(No::Outro)
    }

    fn entrar(&mut self) -> R<()> {
        self.nivel += 1;
        if self.nivel > ANINHAMENTO {
            Err(LIMITE)
        } else {
            Ok(())
        }
    }

    fn atrib(&mut self) -> R<No> {
        self.entrar()?;
        let esq = self.unario()?;
        let no = match self.espiar()?.0 {
            Tok::P("=") => {
                self.pegar()?;
                No::Atrib(Box::new(esq), Box::new(self.atrib()?))
            }
            Tok::P("=>" | "==" | "+=" | "-" | "+" | "*" | "?") => return Err(MUDOU),
            Tok::Id(p) if p == "in" || p == "instanceof" => return Err(MUDOU),
            _ => esq,
        };
        self.nivel -= 1;
        Ok(no)
    }

    fn unario(&mut self) -> R<No> {
        let op = match self.espiar()?.0 {
            Tok::P("!") => "!",
            Tok::P("-") => "-",
            Tok::P("+") => "+",
            Tok::P("~") => "~",
            Tok::P("+=") => return Err(MUDOU),
            Tok::Id(p) if p == "void" => "void",
            Tok::Id(p) if p == "typeof" || p == "delete" => "typeof",
            _ => return self.posfixo(),
        };
        self.pegar()?;
        self.entrar()?;
        let arg = self.unario()?;
        self.nivel -= 1;
        Ok(No::Unario(op, Box::new(arg)))
    }

    fn posfixo(&mut self) -> R<No> {
        let mut no = self.primario()?;
        loop {
            no = match self.espiar()?.0 {
                Tok::P("(") => {
                    self.pegar()?;
                    let mut args = Vec::new();
                    while self.espiar()?.0 != Tok::P(")") {
                        args.push(if self.espiar()?.0 == Tok::P("...") {
                            self.pegar()?;
                            self.atrib()?;
                            No::Outro
                        } else {
                            self.atrib()?
                        });
                        if self.espiar()?.0 != Tok::P(")") {
                            self.esperar(",")?;
                        }
                    }
                    self.pegar()?;
                    No::Chamada(Box::new(no), args)
                }
                Tok::P(".") => {
                    self.pegar()?;
                    let Tok::Id(nome) = self.pegar()? else {
                        return Err(MUDOU);
                    };
                    No::Membro(Box::new(no), Some(Val::Str(nome)))
                }
                Tok::P("[") => {
                    self.pegar()?;
                    let indice = match self.seq()? {
                        No::Valor(v) => Some(v),
                        _ => None,
                    };
                    self.esperar("]")?;
                    No::Membro(Box::new(no), indice)
                }
                _ => return Ok(no),
            };
        }
    }

    fn primario(&mut self) -> R<No> {
        Ok(match self.pegar()? {
            Tok::Num(n) => No::Valor(Val::Num(n)),
            Tok::Str(s) => No::Valor(Val::Str(s)),
            Tok::BigInt => No::Outro,
            Tok::Id(p) => match p.as_str() {
                "true" => No::Valor(Val::Bool(true)),
                "false" => No::Valor(Val::Bool(false)),
                "null" => No::Valor(Val::Nulo),
                "this" => No::Outro,
                "function" => No::Funcao(self.funcao()?),
                _ if PALAVRAS.contains(&p.as_str())
                    || INSTRUCOES.contains(&p.as_str()) && p != "let" =>
                {
                    return Err(MUDOU);
                }
                _ => No::Id(p),
            },
            Tok::P("(") => {
                let no = self.seq()?;
                self.esperar(")")?;
                if self.espiar()?.0 == Tok::P("=>") {
                    return Err(MUDOU);
                }
                no
            }
            Tok::P("[") => {
                let mut itens = Vec::new();
                loop {
                    match self.espiar()?.0 {
                        Tok::P("]") => {
                            self.pegar()?;
                            break;
                        }
                        Tok::P(",") => {
                            self.pegar()?;
                            itens.push(None);
                            continue;
                        }
                        Tok::P("...") => {
                            self.pegar()?;
                            self.atrib()?;
                            itens.push(Some(No::Outro));
                        }
                        _ => itens.push(Some(self.atrib()?)),
                    }
                    match self.pegar()? {
                        Tok::P(",") => {}
                        Tok::P("]") => break,
                        _ => return Err(MUDOU),
                    }
                }
                No::Lista(itens)
            }
            Tok::P("{") => {
                let mut props = Vec::new();
                loop {
                    if self.espiar()?.0 == Tok::P("}") {
                        self.pegar()?;
                        break;
                    }
                    props.push(self.propriedade()?);
                    match self.pegar()? {
                        Tok::P(",") => {}
                        Tok::P("}") => break,
                        _ => return Err(MUDOU),
                    }
                }
                No::Objeto(props)
            }
            _ => return Err(MUDOU),
        })
    }

    /// Propriedade de objeto; `None` é a que a ponte recusa como formato não suportado.
    fn propriedade(&mut self) -> R<Option<(String, No)>> {
        let chave = match self.pegar()? {
            Tok::P("...") => {
                self.atrib()?;
                return Ok(None);
            }
            Tok::P("[") => {
                self.atrib()?;
                self.esperar("]")?;
                if self.espiar()?.0 == Tok::P("(") {
                    return Err(FORMATO);
                }
                self.esperar(":")?;
                self.atrib()?;
                return Ok(None);
            }
            Tok::P("*") => return Err(FORMATO),
            Tok::Id(n) => {
                match self.espiar()?.0 {
                    Tok::P(":" | "(") => {}
                    Tok::P("," | "}")
                        if PALAVRAS.contains(&n.as_str())
                            || ["true", "false", "null", "this"].contains(&n.as_str()) =>
                    {
                        return Err(MUDOU);
                    }
                    Tok::P("," | "}") => return Ok(Some((n.clone(), No::Id(n)))),
                    _ if ["get", "set", "async"].contains(&n.as_str()) => return Err(FORMATO),
                    _ => return Err(MUDOU),
                }
                n
            }
            Tok::Str(s) => s,
            Tok::Num(f) => texto_numero(f),
            _ => return Err(MUDOU),
        };
        if self.espiar()?.0 == Tok::P("(") {
            return Err(FORMATO);
        }
        self.esperar(":")?;
        Ok(Some((chave, self.atrib()?)))
    }

    fn funcao(&mut self) -> R<Funcao> {
        if self.espiar()?.0 == Tok::P("*") {
            self.pegar()?;
        }
        if let Tok::Id(_) = self.espiar()?.0 {
            self.pegar()?;
        }
        self.esperar("(")?;
        let mut params = Vec::new();
        while self.espiar()?.0 != Tok::P(")") {
            // Padrões, valores padrão e `...resto` não são lidos.
            let Tok::Id(p) = self.pegar()? else {
                return Err(SERIALIZACAO);
            };
            params.push(p);
            match self.espiar()?.0 {
                Tok::P(",") => {
                    self.pegar()?;
                }
                Tok::P(")") => {}
                _ => return Err(SERIALIZACAO),
            }
        }
        self.pegar()?;
        self.esperar("{")?;
        let mut corpo = Vec::new();
        loop {
            let (t, _) = self.espiar()?;
            match t {
                Tok::P("}") => {
                    self.pegar()?;
                    break;
                }
                Tok::P(";") => {
                    self.pegar()?;
                    corpo.push(Instr::Outra);
                }
                Tok::Id(p) if p == "return" => {
                    self.pegar()?;
                    let (t, nl) = self.espiar()?;
                    let arg = if nl || matches!(t, Tok::P(";" | "}") | Tok::Fim) {
                        None
                    } else {
                        Some(self.seq()?)
                    };
                    self.fim_instr()?;
                    corpo.push(Instr::Retorno(arg));
                }
                Tok::Id(p) if INSTRUCOES.contains(&p.as_str()) => return Err(SERIALIZACAO),
                Tok::P("{") => return Err(SERIALIZACAO),
                _ => {
                    let e = self.seq()?;
                    self.fim_instr()?;
                    corpo.push(Instr::Expr(e));
                }
            }
        }
        Ok(Funcao { params, corpo })
    }

    /// Fim de instrução: `;`, `}` ou quebra de linha.
    fn fim_instr(&mut self) -> R<()> {
        match self.espiar()? {
            (Tok::P(";"), _) => self.pegar().map(drop),
            (Tok::P("}"), _) => Ok(()),
            (Tok::Fim, _) => Err(MUDOU),
            (_, true) => Ok(()),
            _ => Err(MUDOU),
        }
    }
}

// ---------- Árvore -> valor ----------

/// Valor lido; listas e objetos são compartilhados como no JavaScript.
#[derive(Clone, Debug)]
enum Val {
    Nulo,
    Bool(bool),
    Num(f64),
    Str(String),
    Lista(Rc<RefCell<Vec<Val>>>),
    Objeto(Rc<RefCell<Vec<(String, Val)>>>),
}

fn definir(o: &RefCell<Vec<(String, Val)>>, k: String, v: Val) {
    let mut o = o.borrow_mut();
    match o.iter_mut().find(|p| p.0 == k) {
        Some(p) => p.1 = v,
        None => o.push((k, v)),
    }
}

struct Leitor {
    vistos: usize,
}

impl Leitor {
    fn ler(&mut self, no: &No, escopo: &HashMap<String, Val>, prof: usize) -> R<Val> {
        self.vistos += 1;
        if self.vistos > 200_000 || prof > 100 {
            return Err(LIMITE);
        }
        match no {
            No::Valor(v) => Ok(v.clone()),
            No::Id(n) if n == "undefined" => Ok(Val::Nulo),
            No::Id(n) => escopo.get(n).cloned().ok_or(MUDOU),
            No::Lista(itens) => {
                let mut v = Vec::with_capacity(itens.len());
                for item in itens {
                    v.push(match item {
                        Some(i) => self.ler(i, escopo, prof + 1)?,
                        None => Val::Nulo,
                    });
                }
                Ok(Val::Lista(Rc::new(RefCell::new(v))))
            }
            No::Objeto(props) => {
                let o = Rc::new(RefCell::new(Vec::new()));
                for p in props {
                    let Some((k, v)) = p else { return Err(FORMATO) };
                    if PROIBIDAS.contains(&k.as_str()) {
                        return Err(CHAVE);
                    }
                    let v = self.ler(v, escopo, prof + 1)?;
                    definir(&o, k.clone(), v);
                }
                Ok(Val::Objeto(o))
            }
            No::Unario(op, arg) => {
                let v = self.ler(arg, escopo, prof + 1)?;
                match (*op, v) {
                    ("void", _) => Ok(Val::Nulo),
                    ("!", v) => Ok(Val::Bool(!verdade(&v))),
                    ("-", Val::Num(n)) => Ok(Val::Num(-n)),
                    _ => Err(MUDOU),
                }
            }
            No::Chamada(f, args) => match &**f {
                No::Id(n) if n == "Array" && args.len() == 1 => {
                    match self.ler(&args[0], escopo, prof + 1)? {
                        Val::Num(n) if n.fract() == 0.0 && (0.0..=10_000.0).contains(&n) => {
                            Ok(Val::Lista(Rc::new(RefCell::new(vec![
                                Val::Nulo;
                                n as usize
                            ]))))
                        }
                        _ => Err(MUDOU),
                    }
                }
                No::Funcao(f) => self.chamar(f, args, escopo, prof),
                _ => Err(MUDOU),
            },
            No::Funcao(_) | No::Membro(..) | No::Atrib(..) | No::Outro => Err(MUDOU),
        }
    }

    fn chamar(
        &mut self,
        f: &Funcao,
        args: &[No],
        escopo: &HashMap<String, Val>,
        prof: usize,
    ) -> R<Val> {
        let Some((Instr::Retorno(retorno), instrucoes)) = f.corpo.split_last() else {
            return Err(SERIALIZACAO);
        };
        if f.params.len() != args.len() {
            return Err(SERIALIZACAO);
        }
        let mut valores = Vec::with_capacity(args.len());
        for a in args {
            valores.push(self.ler(a, escopo, prof + 1)?);
        }
        let mut filho = escopo.clone();
        filho.extend(f.params.iter().cloned().zip(valores));
        for instr in instrucoes {
            let Instr::Expr(No::Atrib(esq, dir)) = instr else {
                return Err(SERIALIZACAO);
            };
            let No::Membro(obj, indice) = &**esq else {
                return Err(SERIALIZACAO);
            };
            let No::Id(nome) = &**obj else {
                return Err(SERIALIZACAO);
            };
            match (filho.get(nome), indice) {
                (Some(Val::Lista(l)), Some(Val::Num(i)))
                    if i.fract() == 0.0 && *i >= 0.0 && *i < l.borrow().len() as f64 =>
                {
                    let (l, i) = (l.clone(), *i as usize);
                    let v = self.ler(dir, &filho, prof + 1)?;
                    l.borrow_mut()[i] = v;
                }
                (Some(Val::Objeto(o)), Some(Val::Str(k))) if !PROIBIDAS.contains(&k.as_str()) => {
                    let o = o.clone();
                    let v = self.ler(dir, &filho, prof + 1)?;
                    definir(&o, k.clone(), v);
                }
                _ => return Err(REFERENCIA),
            }
        }
        match retorno {
            Some(r) => self.ler(r, &filho, prof + 1),
            // Na ponte, `return;` quebra a leitura com um erro de tipo.
            None => Err(MUDOU),
        }
    }
}

fn verdade(v: &Val) -> bool {
    match v {
        Val::Nulo => false,
        Val::Bool(b) => *b,
        Val::Num(n) => *n != 0.0 && !n.is_nan(),
        Val::Str(s) => !s.is_empty(),
        Val::Lista(_) | Val::Objeto(_) => true,
    }
}

/// Valor -> JSON. Ciclos e repetições em excesso viram erro de limite.
fn json(v: &Val, prof: usize, conta: &mut usize) -> R<Value> {
    *conta += 1;
    if prof > 1000 || *conta > 1_000_000 {
        return Err(LIMITE);
    }
    Ok(match v {
        Val::Nulo => Value::Null,
        Val::Bool(b) => Value::Bool(*b),
        Val::Num(n) => numero(*n),
        Val::Str(s) => Value::String(s.clone()),
        Val::Lista(l) => Value::Array(
            l.borrow()
                .iter()
                .map(|x| json(x, prof + 1, conta))
                .collect::<R<_>>()?,
        ),
        Val::Objeto(o) => {
            let o = o.borrow();
            let mut chaves: Vec<usize> = (0..o.len()).collect();
            // Ordem das chaves no JavaScript: índices crescentes primeiro.
            chaves.sort_by_key(|&i| indice(&o[i].0).map_or((1, 0, i), |n| (0, n, 0)));
            let mut m = Map::new();
            for i in chaves {
                m.insert(o[i].0.clone(), json(&o[i].1, prof + 1, conta)?);
            }
            Value::Object(m)
        }
    })
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;

    fn script(js: &str) -> Resultado<Value> {
        ler_ou_erro(&format!("<script>window.__NUXT__={js}</script>"))
    }

    fn erro(js: &str) -> String {
        script(js).unwrap_err().mensagem
    }

    #[test]
    fn casos_da_ponte() {
        let html = "<script>window.__NUXT__=(function(a,b){a[0]=b;return {comics:a}})(Array(1),{id:1})</script>";
        assert_eq!(ler(html).unwrap()["comics"], json!([{"id": 1}]));
        assert!(ler("<script>window.__NUXT__=process.exit()</script>").is_none());
        assert_eq!(erro("process.exit()"), MUDOU);
        assert_eq!(
            erro("(function(a){a.constructor=1;return a})({})"),
            REFERENCIA
        );
    }

    #[test]
    fn formato_do_nuxt() {
        let v = script(
            "(function(a,b,c){c.z=b;c[\"y\"]=void 0;return {data:[{b:\"x\\u0041\\x42\\n\\101\",c,'2':-1.5,1:!0,n:!1,e:[,a,],u:undefined}],t:0x1F,o:017,s:1_000,k:{1e3:true}}}(null,\"s\",{}));\nwindow.x=1",
        )
        .unwrap();
        assert_eq!(
            v,
            json!({"data":[{"1":true,"2":-1.5,"b":"xAB\nA","c":{"z":"s","y":null},"n":false,"e":[null,null],"u":null}],"t":31,"o":15,"s":1000,"k":{"1000":true}})
        );
        let chaves: Vec<_> = v["data"][0].as_object().unwrap().keys().cloned().collect();
        assert_eq!(chaves, ["1", "2", "b", "c", "n", "e", "u"]);
        // Primeiro script que começa com o prefixo, ignorando espaço em volta.
        let html =
            "<script>var a=1</script><script>\n window.__NUXT__={a:'\\uD83D\\uDE00'}; </script>";
        assert_eq!(ler(html).unwrap(), json!({"a": "😀"}));
        assert_eq!(ler_ou_erro("<p>nada</p>").unwrap_err().mensagem, SEM_DADOS);
    }

    #[test]
    fn mutacao_compartilhada() {
        // O mesmo objeto em dois lugares recebe a atribuição nos dois.
        let v = script("(function(a){a.x=1;return [a,a]})({y:2})").unwrap();
        assert_eq!(v, json!([{"y":2,"x":1},{"y":2,"x":1}]));
        let v = script("(function(a){a.x=(function(b){b.y=2;return 3})(a);return a})({})").unwrap();
        assert_eq!(v, json!({"y":2,"x":3}));
    }

    #[test]
    fn recusas() {
        assert_eq!(erro("{__proto__:1}"), CHAVE);
        assert_eq!(erro("{'constructor':1}"), CHAVE);
        assert_eq!(erro("{[a]:1}"), FORMATO);
        assert_eq!(erro("{...a}"), FORMATO);
        assert_eq!(erro("{get a(){return 1}}"), FORMATO);
        assert_eq!(erro("(function(a){return a})()"), SERIALIZACAO);
        assert_eq!(erro("(function(a){a=1;return a})(1)"), SERIALIZACAO);
        assert_eq!(erro("(function(a){var b=1;return a})(1)"), SERIALIZACAO);
        assert_eq!(erro("(function(a){a.x=1})({})"), SERIALIZACAO);
        assert_eq!(erro("(function(a){a[1]=1;return a})(Array(1))"), REFERENCIA);
        assert_eq!(
            erro("(function(a){a['0']=1;return a})(Array(1))"),
            REFERENCIA
        );
        assert_eq!(erro("(function(a){a.x=1;return a})('s')"), REFERENCIA);
        assert_eq!(erro("(function(a){b.x=1;return a})({})"), REFERENCIA);
        assert_eq!(erro("Array(10001)"), MUDOU);
        assert_eq!(erro("Array(-1)"), MUDOU);
        assert_eq!(erro("a"), MUDOU);
        assert_eq!(erro("-'x'"), MUDOU);
        assert_eq!(erro("1+2"), MUDOU);
        assert_eq!(erro("`x`"), MUDOU);
        assert_eq!(erro("(a)=>a"), MUDOU);
        assert_eq!(erro("1n"), MUDOU);
        assert_eq!(erro("this"), MUDOU);
        assert_eq!(erro("'sem fim"), MUDOU);
        assert_eq!(script("Array(3)").unwrap(), json!([null, null, null]));
    }

    #[test]
    fn limites() {
        let fundo = |n: usize| format!("{}1{}", "[".repeat(n), "]".repeat(n));
        assert!(script(&fundo(100)).is_ok());
        assert_eq!(erro(&fundo(101)), LIMITE);
        assert_eq!(erro(&fundo(5000)), LIMITE);
        let muitos = format!("[{}]", vec!["0"; 200_000].join(","));
        assert_eq!(erro(&muitos), LIMITE);
        // Ciclo: a ponte devolveria um objeto circular; aqui vira erro de limite.
        assert_eq!(erro("(function(a){a.x=a;return a})({})"), LIMITE);
    }

    #[test]
    fn numeros_como_texto() {
        for (n, t) in [
            (1.0, "1"),
            (1.5, "1.5"),
            (1e21, "1e+21"),
            (1e-7, "1e-7"),
            (123e-9, "1.23e-7"),
            (0.000001, "0.000001"),
            (-2.5e30, "-2.5e+30"),
            (1e20, "100000000000000000000"),
        ] {
            assert_eq!(texto_numero(n), t);
        }
    }

    #[test]
    fn busca_como_find_data() {
        let v = json!({"b": [{"id": 1, "comics": []}], "2": {"id": 2, "comics": []}, "a": {"id": 1, "comics": [1]}});
        // Do último para o primeiro: "a" antes de "b"; "2" (índice) vem primeiro em Object.values.
        let achado = achar(&v, &|x| x["id"] == 1 && x["comics"].is_array()).unwrap();
        assert_eq!(achado["comics"], json!([1]));
        assert_eq!(achar(&v, &|x| x["id"] == 2).unwrap()["id"], 2);
        assert!(achar(&json!(1), &|_| true).is_none());
        assert!(achar(&json!([]), &|_| true).is_some());
    }
}
