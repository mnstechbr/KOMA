//! Glossário de cada obra (`lib/backend/works/names.ts`): nomes próprios colhidos das traduções
//! já feitas e as correções do leitor, enviados junto com os próximos capítulos.
//!
//! shortcut: `\p{L}` vira `is_alphabetic() && !is_numeric()` (conta também as marcas
//! Other_Alphabetic, como sinais de vogal índicos) e `\p{N}` vira `is_numeric()`; trocar por uma
//! tabela Unicode se aparecer obra em escrita com essas marcas.

use rusqlite::Connection;
use serde_json::{Map, Value};

use super::json_js::{self, chaves, stringify};
use super::prompts;
use crate::kv;

const LIMITE: usize = 60;

/// Palavras iguais nas duas línguas que não são nomes.
const COMUNS: [&str; 42] = [
    "THE", "AND", "NOT", "HAH", "HUH", "HMM", "UGH", "TSK", "WOW", "HEH", "OKAY", "NORMAL",
    "TOTAL", "IDEAL", "REAL", "MORAL", "HORROR", "DRAMA", "ZERO", "NO", "SIR", "LORD", "MANA",
    "AURA", "QI", "ERA", "CAPITAL", "FINAL", "IMPERIAL", "ANIMAL", "METAL", "CRUEL", "LOCAL",
    "NATURAL", "CENTRAL", "VITAL", "MENTAL", "HUMOR", "SOCIAL", "GLOBAL", "LEGAL", "FATAL",
];

fn chave_nomes(obra: i64) -> String {
    format!("koma:work-names:v1:{obra}")
}

fn chave_correcoes(obra: i64) -> String {
    format!("koma:work-corrections:v1:{obra}")
}

/// `\p{L}`.
pub fn letra(c: char) -> bool {
    c.is_alphabetic() && !c.is_numeric()
}

/// `\p{L}` ou `\p{N}`.
fn letra_ou_numero(c: char) -> bool {
    c.is_alphanumeric()
}

/// `\p{Lu}`: a propriedade Uppercase do Rust menos as Other_Uppercase (números romanos e letras
/// em círculo ou quadrado, que não são letras).
pub fn maiuscula(c: char) -> bool {
    c.is_uppercase()
        && !matches!(c as u32,
            0x2160..=0x216F | 0x24B6..=0x24CF | 0x1F130..=0x1F149 | 0x1F150..=0x1F169 | 0x1F170..=0x1F189)
}

/// `value.toUpperCase().replace(/[^\p{L}\p{N}]/gu, '')`.
fn simples(texto: &str) -> String {
    texto
        .to_uppercase()
        .chars()
        .filter(|c| letra_ou_numero(*c))
        .collect()
}

/// Mesmo caractere com a flag `iu` do JS: as letras ASCII também casam com K (U+212A) e ſ (U+017F).
fn casa(padrao: char, c: char) -> bool {
    padrao.eq_ignore_ascii_case(&c)
        || (padrao.eq_ignore_ascii_case(&'k') && c == '\u{212A}')
        || (padrao.eq_ignore_ascii_case(&'s') && c == '\u{17F}')
}

/// `translation.match(/(?<![\p{L}])word(?![\p{L}])/iu)?.[0]`: a primeira ocorrência inteira.
fn achar_palavra(traducao: &[char], palavra: &[char]) -> Option<String> {
    let n = palavra.len();
    (0..traducao.len())
        .filter(|&i| i + n <= traducao.len())
        .find(|&i| {
            (i == 0 || !letra(traducao[i - 1]))
                && traducao.get(i + n).is_none_or(|c| !letra(*c))
                && palavra
                    .iter()
                    .zip(&traducao[i..i + n])
                    .all(|(p, c)| casa(*p, *c))
        })
        .map(|i| traducao[i..i + n].iter().collect())
}

/// `harvestNames(pairs)`: `(origem, tradução)` → nome com a grafia da tradução e quantas vezes
/// apareceu, na ordem em que foi achado.
pub fn colher_nomes(pares: &[(String, String)]) -> Vec<(String, u64)> {
    let mut achados: Vec<(String, u64)> = Vec::new();
    for (origem, traducao) in pares {
        if json_js::trim(traducao).is_empty() || simples(origem) == simples(traducao) {
            continue;
        }
        let mut palavras: Vec<String> = Vec::new();
        for pedaco in origem.split(|c: char| !(c.is_ascii_alphabetic() || c == '\'' || c == '-')) {
            let sem_aspas = pedaco.trim_matches('\'');
            let palavra = match sem_aspas.len().checked_sub(2) {
                Some(corte) if sem_aspas[corte..].eq_ignore_ascii_case("'s") => &sem_aspas[..corte],
                _ => sem_aspas,
            };
            let b = palavra.as_bytes();
            let tripla = b
                .windows(3)
                .any(|w| w[0].eq_ignore_ascii_case(&w[1]) && w[1].eq_ignore_ascii_case(&w[2]));
            if palavra.len() >= 3 && !tripla && !palavras.iter().any(|p| p == palavra) {
                palavras.push(palavra.to_string());
            }
        }
        let texto: Vec<char> = traducao.chars().collect();
        for palavra in palavras {
            if COMUNS.contains(&palavra.to_ascii_uppercase().as_str()) {
                continue;
            }
            let padrao: Vec<char> = palavra.chars().collect();
            let Some(achado) = achar_palavra(&texto, &padrao) else {
                continue;
            };
            let inicial = achado.chars().next().is_some_and(maiuscula);
            let toda = achado.chars().all(maiuscula);
            if (inicial && !toda) || (toda && palavra.len() > 3) {
                match achados.iter_mut().find(|a| a.0 == achado) {
                    Some(a) => a.1 += 1,
                    None => achados.push((achado, 1)),
                }
            }
        }
    }
    achados
}

/// `workNames(database, workId)`: `{}` quando falta ou não é JSON.
pub fn nomes_da_obra(c: &Connection, obra: i64) -> rusqlite::Result<Map<String, Value>> {
    Ok(kv::ler_direto(c, &chave_nomes(obra))?
        .and_then(|v| serde_json::from_str::<Value>(&v).ok())
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default())
}

/// `rememberNames(database, workId, pairs)`: soma aos nomes guardados, junta grafias que só
/// diferem na caixa e guarda os 60 mais vistos.
pub fn lembrar_nomes(
    c: &Connection,
    obra: i64,
    pares: &[(String, String)],
) -> rusqlite::Result<()> {
    let achados = colher_nomes(pares);
    if achados.is_empty() {
        return Ok(());
    }
    let guardados = nomes_da_obra(c, obra)?;
    // shortcut: contagem guardada que não é número conta como 0 (o JS concatenaria texto);
    // só acontece com o kv editado à mão.
    let mut atual: Vec<(String, f64)> = chaves(&guardados)
        .into_iter()
        .map(|k| (k.clone(), guardados[k].as_f64().unwrap_or(0.0)))
        .collect();
    for (nome, conta) in achados {
        let existente = atual
            .iter()
            .position(|(k, _)| k.to_uppercase() == nome.to_uppercase());
        match existente {
            // Grafia guardada em caixa mista ("McLain") vence a nova.
            Some(i) if atual[i].0 != atual[i].0.to_uppercase() => atual[i].1 += conta as f64,
            Some(i) if atual[i].0 == nome => atual[i].1 += conta as f64,
            // Grafia guardada toda em maiúsculas cede o lugar à nova (vai para o fim, como no JS).
            Some(i) => {
                let (_, antes) = atual.remove(i);
                match atual.iter_mut().find(|(k, _)| *k == nome) {
                    Some(outra) => outra.1 = antes + conta as f64,
                    None => atual.push((nome, antes + conta as f64)),
                }
            }
            None => atual.push((nome, conta as f64)),
        }
    }
    // Ordenação estável, maior contagem primeiro, como `sort((a, b) => b[1] - a[1])`.
    atual.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    atual.truncate(LIMITE);
    let guardar: Map<String, Value> = atual
        .into_iter()
        .map(|(k, v)| (k, Value::from(v)))
        .collect();
    kv::gravar(
        c,
        &chave_nomes(obra),
        &stringify(&Value::Object(guardar)),
        Some(0),
    )
}

/// `workCorrections(database, workId)`: `(terms, lines)`.
pub fn correcoes_da_obra(
    c: &Connection,
    obra: i64,
) -> rusqlite::Result<(Map<String, Value>, Vec<Value>)> {
    let valor = kv::ler_direto(c, &chave_correcoes(obra))?
        .and_then(|v| serde_json::from_str::<Value>(&v).ok())
        .unwrap_or_else(|| Value::Object(Map::new()));
    // shortcut: `terms` que não é objeto vale `{}` (o JS listaria os caracteres de um texto);
    // só com o kv editado à mão.
    let termos = valor
        .get("terms")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let falas = valor
        .get("lines")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok((termos, falas))
}

/// `workGlossary(database, workId)`: o texto enviado ao modelo como glossário da obra.
pub fn glossario_da_obra(c: &Connection, obra: i64) -> rusqlite::Result<String> {
    let nomes = nomes_da_obra(c, obra)?;
    let (termos, falas) = correcoes_da_obra(c, obra)?;
    Ok(montar_glossario(&nomes, &termos, &falas))
}

/// A parte pura de `workGlossary`.
pub fn montar_glossario(
    nomes: &Map<String, Value>,
    termos: &Map<String, Value>,
    falas: &[Value],
) -> String {
    // Palavras minúsculas de versões antigas não são nomes; criaturas têm nome em português.
    let nomes: Vec<&str> = chaves(nomes)
        .into_iter()
        .map(String::as_str)
        .filter(|n| n.chars().next().is_some_and(maiuscula))
        .filter(|n| {
            !["phoenix", "dragon", "demon", "lady", "lord"]
                .iter()
                .any(|p| p.eq_ignore_ascii_case(n))
        })
        .collect();
    let termos: Vec<String> = chaves(termos)
        .into_iter()
        .map(|antes| prompts::glossario_termo(antes, &json_js::texto(termos.get(antes))))
        .collect();
    let falas: Vec<String> = falas
        .iter()
        .map(|f| {
            prompts::glossario_fala(
                &json_js::texto(f.get("source")),
                &json_js::texto(f.get("after")),
            )
        })
        .collect();
    let mut partes = Vec::new();
    if !nomes.is_empty() {
        partes.push(prompts::glossario_nomes(&nomes.join(", ")));
    }
    if !termos.is_empty() {
        partes.push(prompts::glossario_termos(&termos.join("; ")));
    }
    if !falas.is_empty() {
        partes.push(prompts::glossario_falas(&falas.join("; ")));
    }
    partes.join("\n")
}

/// Tira do começo e do fim tudo que não é letra nem número.
fn nua(palavra: &str) -> &str {
    palavra.trim_matches(|c: char| !letra_ou_numero(c))
}

/// `changedTerm(before, after)`: o trecho trocado entre duas versões da mesma fala, se tiver até
/// 3 palavras dos dois lados. Página em caixa alta dá o termo em minúsculas.
pub fn termo_trocado(antes: &str, depois: &str) -> Option<(String, String)> {
    let palavras = |t: &str| -> Vec<String> {
        t.split(json_js::branco)
            .filter(|p| !p.is_empty())
            .map(String::from)
            .collect()
    };
    let chave = |p: &str| nua(p).to_lowercase();
    let (a, b) = (palavras(antes), palavras(depois));
    let mut inicio = 0;
    while inicio < a.len() && inicio < b.len() && chave(&a[inicio]) == chave(&b[inicio]) {
        inicio += 1;
    }
    let mut fim = 0;
    while fim < a.len() - inicio
        && fim < b.len() - inicio
        && chave(&a[a.len() - 1 - fim]) == chave(&b[b.len() - 1 - fim])
    {
        fim += 1;
    }
    let velho = a[inicio..a.len() - fim]
        .iter()
        .map(|p| chave(p))
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let novo = b[inicio..b.len() - fim]
        .iter()
        .map(|p| nua(p))
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if velho.is_empty()
        || novo.is_empty()
        || velho.split(' ').count() > 3
        || novo.split(' ').count() > 3
        || velho == novo.to_lowercase()
    {
        return None;
    }
    let caixa_alta = novo == novo.to_uppercase() && novo != novo.to_lowercase();
    Some((
        velho,
        if caixa_alta {
            novo.to_lowercase()
        } else {
            novo
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste::banco;

    fn par(a: &str, b: &str) -> (String, String) {
        (a.into(), b.into())
    }

    #[test]
    fn colhe_nomes_com_a_grafia_da_traducao() {
        let achados = colher_nomes(&[
            par("RADIOS, MCLAIN'S SWORD!", "A espada de McLain, Radios!"),
            par("THE CHANCE", "a chance"),
            par("AAAH KANG", "AAAH KANG"),
            par("Run, Tang!", "Corra, TANG!"),
        ]);
        // "TANG" todo em maiúsculas conta porque a palavra tem mais de 3 letras.
        assert_eq!(
            achados,
            vec![
                ("Radios".into(), 1),
                ("McLain".into(), 1),
                ("TANG".into(), 1)
            ]
        );
    }

    #[test]
    fn lembra_e_junta_caixas() {
        let c = banco();
        kv::gravar(
            &c,
            "koma:work-names:v1:7",
            r#"{"MCLAIN":2,"Radios":1}"#,
            Some(0),
        )
        .unwrap();
        lembrar_nomes(&c, 7, &[par("MCLAIN, RADIOS", "McLain e Radios")]).unwrap();
        let v = kv::ler_direto(&c, "koma:work-names:v1:7").unwrap().unwrap();
        assert_eq!(v, r#"{"McLain":3,"Radios":2}"#);
    }

    #[test]
    fn glossario_com_nomes_termos_e_falas() {
        let c = banco();
        kv::gravar(
            &c,
            "koma:work-names:v1:1",
            r#"{"Radios":3,"chance":2,"Phoenix":1}"#,
            Some(0),
        )
        .unwrap();
        kv::gravar(
            &c,
            "koma:work-corrections:v1:1",
            r#"{"terms":{"fenix":"Fênix"},"lines":[{"source":"HI","after":"Oi"}]}"#,
            Some(0),
        )
        .unwrap();
        assert_eq!(
            glossario_da_obra(&c, 1).unwrap(),
            "Nomes desta obra (use a mesma grafia): Radios\n\
             Termos corrigidos pelo leitor (obrigatórios): use \"Fênix\", não \"fenix\"\n\
             Falas revisadas pelo leitor (exemplo de termos e tom): \"HI\" ficou \"Oi\""
        );
        assert_eq!(glossario_da_obra(&c, 2).unwrap(), "");
    }

    #[test]
    fn termo_trocado_como_o_js() {
        assert_eq!(
            termo_trocado("A PHOENIX VOOU!", "A FÊNIX VOOU!"),
            Some(("phoenix".into(), "fênix".into()))
        );
        assert_eq!(termo_trocado("igual", "Igual!"), None);
        assert_eq!(
            termo_trocado("um dois três quatro cinco", "a b c d e"),
            None
        );
    }
}
