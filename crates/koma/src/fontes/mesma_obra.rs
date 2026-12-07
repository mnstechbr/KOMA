//! `same-work.ts`: dois sites falam da mesma obra? Parte C.

use std::collections::HashSet;

use serde_json::{Map, Value};

use super::titulos::{
    self, Casamento, espaco, maiuscula, normalizar, sem_the, tamanho, titulos_seo,
};

fn texto<'a>(v: &'a Value, chave: &str) -> &'a str {
    v.get(chave).and_then(Value::as_str).unwrap_or("")
}

/// `/\b<palavra>\b/` sem `u`: limite de palavra ASCII.
fn palavra_inteira(texto: &str, palavra: &str) -> bool {
    let de_palavra = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    texto.match_indices(palavra).any(|(i, _)| {
        !de_palavra(texto[..i].chars().next_back())
            && !de_palavra(texto[i + palavra.len()..].chars().next())
    })
}

/// `workOrigin(work)`.
fn origem(obra: &Value) -> Option<&'static str> {
    let idioma = texto(obra, "originalLanguage").to_lowercase();
    match idioma.split('-').next() {
        Some("ko") => return Some("ko"),
        Some("zh") => return Some("zh"),
        Some("ja") => return Some("ja"),
        _ => {}
    }
    // `[...genres, description].join(' ')`: `null` vira vazio, o resto vira texto.
    let mut partes: Vec<String> = obra
        .get("genres")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|g| match g {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            outro => outro.to_string(),
        })
        .collect();
    partes.push(texto(obra, "description").to_string());
    let palavras = partes.join(" ").to_lowercase();
    let coreana = palavra_inteira(&palavras, "manhwa");
    let chinesa = palavra_inteira(&palavras, "manhua");
    match (coreana, chinesa) {
        (true, false) => Some("ko"),
        (false, true) => Some("zh"),
        _ => None,
    }
}

const COMUNS: &str = "a an and as at but by for from he her his how i if in into it its of on or our she so that the their then there they this to was we what when where which while who why with you your um uma o os as e de do da dos das no na em ele ela eles seu sua mas quando";

/// `.replace(/\[[^\]]*\]|<[^>]*>|\([^)]*\)/g, ' ')`.
fn sem_parenteses(s: &str) -> String {
    let mut saida = String::with_capacity(s.len());
    let mut resto = s;
    while let Some(c) = resto.chars().next() {
        let fecha = match c {
            '[' => Some(']'),
            '<' => Some('>'),
            '(' => Some(')'),
            _ => None,
        };
        if let Some(fim) = fecha.and_then(|f| resto[1..].find(f)) {
            saida.push(' ');
            resto = &resto[fim + 2..];
        } else {
            saida.push(c);
            resto = &resto[c.len_utf8()..];
        }
    }
    saida
}

/// `synopsisNames(work)`.
fn nomes_da_sinopse(obra: &Value) -> HashSet<String> {
    let do_titulo: HashSet<String> = titulos::nomes(obra)
        .into_iter()
        .flat_map(|t| {
            normalizar(t)
                .split(' ')
                .filter(|p| !p.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect();
    let comuns: HashSet<&str> = COMUNS.split(' ').collect();
    let texto = sem_parenteses(texto(obra, "description"));
    let mut nomes = HashSet::new();
    for frase in texto.split(['.', '!', '?', '…', ':', ';', '\n']) {
        let palavras = frase
            .split(|c| espaco(c) || matches!(c, ',' | '"' | '“' | '”' | '\'' | '‘' | '’'))
            .filter(|p| !p.is_empty());
        for (i, palavra) in palavras.enumerate() {
            // Nomes com hífen ("Hyung-woo") contam como uma palavra só.
            let valor = normalizar(palavra).replace(' ', "");
            if i == 0
                || !palavra.chars().next().is_some_and(maiuscula)
                || tamanho(&valor) < 3
                || comuns.contains(valor.as_str())
                || do_titulo.contains(&valor)
            {
                continue;
            }
            nomes.insert(valor);
        }
    }
    nomes
}

fn parecidos(a: &str, b: &str) -> bool {
    a == b || (tamanho(a).min(tamanho(b)) >= 4 && (a.starts_with(b) || b.starts_with(a)))
}

/// `sameWork(work, candidate, match)`. As fichas são `WorkIdentity` em JSON.
pub fn mesma_obra(obra: &Value, candidata: &Value, casamento: Casamento) -> bool {
    let (a, b) = (origem(obra), origem(candidata));
    let nossos = nomes_da_sinopse(obra);
    let deles = nomes_da_sinopse(candidata);
    let em_comum = nossos.iter().any(|n| deles.iter().any(|o| parecidos(n, o)));
    let origem_diverge = a.is_some() && b.is_some() && a != b;
    let mesma_origem = a.is_some() && a == b;
    let nomes_divergem = nossos.len() >= 2 && deles.len() >= 2 && !em_comum;
    match casamento {
        Casamento::Exato => !(origem_diverge && !em_comum),
        Casamento::Artigo => !origem_diverge && !nomes_divergem && (mesma_origem || em_comum),
    }
}

/// `workMatch(ficha, searchTitles(obra))` de `chapter-sources.ts`: como algum nome da ficha (do
/// MangaDex) bate com os títulos de busca da obra.
pub fn casa_obra(obra: &Value, ficha: &Value) -> Option<Casamento> {
    let titulos = titulos::titulos_de_busca(obra);
    let tipos: Vec<Option<Casamento>> = titulos::nomes(ficha)
        .into_iter()
        .filter(|n| !n.is_empty())
        .map(|n| titulos::casamento(n, &titulos))
        .collect();
    [Casamento::Exato, Casamento::Artigo]
        .into_iter()
        .find(|t| tipos.contains(&Some(*t)))
}

/// Os nomes de `groupSameWork`: sem o "the", com 3 ou mais letras.
fn nomes_do_grupo(obra: &Value) -> HashSet<String> {
    let (seo, _) = titulos_seo(texto(obra, "description"));
    titulos::nomes(obra)
        .into_iter()
        .map(str::to_string)
        .chain(seo)
        .filter(|n| !n.is_empty())
        .map(|n| sem_the(&normalizar(&n)).to_string())
        .filter(|n| tamanho(n) >= 3)
        .collect()
}

/// `groupSameWork(results)` do catálogo.
pub fn agrupar(resultados: Vec<Value>) -> Vec<Value> {
    let mut grupos: Vec<(Vec<usize>, HashSet<String>)> = Vec::new();
    for (i, obra) in resultados.iter().enumerate() {
        let proprios = nomes_do_grupo(obra);
        let grupo = grupos.iter_mut().find(|(itens, nomes)| {
            itens
                .iter()
                .all(|&o| resultados[o].get("source") != obra.get("source"))
                && proprios.iter().any(|n| nomes.contains(n))
        });
        match grupo {
            Some((itens, nomes)) => {
                itens.push(i);
                nomes.extend(proprios);
            }
            None => grupos.push((vec![i], proprios)),
        }
    }
    grupos
        .into_iter()
        .map(|(itens, _)| {
            let principal = itens
                .iter()
                .copied()
                .find(|&i| resultados[i].get("source").and_then(Value::as_str) == Some("mangadex"))
                .unwrap_or(itens[0]);
            let mut obra = resultados[principal].clone();
            let outros: Vec<Value> = itens
                .iter()
                .filter(|&&i| i != principal)
                .map(|&i| {
                    // `{source, sourceName, sourceId}`: o que falta (undefined) não sai no JSON.
                    let mut m = Map::new();
                    for k in ["source", "sourceName", "sourceId"] {
                        if let Some(v) = resultados[i].get(k) {
                            m.insert(k.into(), v.clone());
                        }
                    }
                    Value::Object(m)
                })
                .collect();
            if let (false, Some(m)) = (outros.is_empty(), obra.as_object_mut()) {
                m.insert("alsoIn".into(), Value::Array(outros));
            }
            obra
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Sinopses dos testes da ponte (duas obras diferentes com quase o mesmo nome).
    fn demon_god() -> Value {
        json!({
            "title": "The Demon God",
            "originalLanguage": "und",
            "genres": [],
            "description": "A brief description of the manhwa The Demon God: A hundred children were trapped on Hengshan. Only one walked out alive, a boy named Dan Hyeongwoo. He survived the hell created by the Cheon Gija. [By the Author that brought you <The Heavenly Demon Wants a Quiet Life>!]"
        })
    }
    fn outro_demon_god() -> Value {
        json!({
            "title": "Demon God",
            "originalLanguage": "zh",
            "genres": ["Action"],
            "description": "Thousands of years ago, the immortal clan and demon clan were battling for the universe. And Lu Xiaofei inherit a piece of the fighter."
        })
    }

    #[test]
    fn origem_pelos_generos_e_pela_sinopse() {
        assert_eq!(origem(&demon_god()), Some("ko"));
        assert_eq!(origem(&json!({"genres": ["Manhua", "Action"]})), Some("zh"));
        assert_eq!(origem(&json!({"genres": ["Manga"]})), None);
        assert_eq!(origem(&json!({"originalLanguage": "ZH-HK"})), Some("zh"));
        assert_eq!(origem(&json!({"description": "manhwa e manhua"})), None);
        assert_eq!(origem(&json!({"description": "manhwas"})), None);
    }

    #[test]
    fn nomes_da_sinopse_sem_titulo_nem_propaganda() {
        let nomes = nomes_da_sinopse(&demon_god());
        for n in ["hengshan", "dan", "hyeongwoo", "gija"] {
            assert!(nomes.contains(n), "{n}");
        }
        assert!(!nomes.contains("heavenly"));
        assert!(!nomes.contains("demon"));
        // Primeira palavra da frase, palavras comuns e hífen.
        let nomes = nomes_da_sinopse(
            &json!({"description": "Hyung-woo vê The Hyung-Woo. Ana (Bela) e Ela!"}),
        );
        assert_eq!(nomes, HashSet::from(["hyungwoo".to_string()]));
    }

    #[test]
    fn recusa_a_outra_obra_de_mesmo_nome() {
        assert!(!mesma_obra(
            &demon_god(),
            &outro_demon_god(),
            Casamento::Artigo
        ));
        assert!(!mesma_obra(
            &demon_god(),
            &outro_demon_god(),
            Casamento::Exato
        ));
    }

    #[test]
    fn nao_recusa_a_mesma_obra_com_genero_errado() {
        let heavenly = json!({"title": "Heavenly Martial God", "originalLanguage": "ko", "description": "Namgoong Hyuk, the Matchless Sword."});
        let outra = json!({"title": "Heavenly Martial God", "genres": ["Manhua"], "description": "Namgoong Hyuk returns."});
        assert!(mesma_obra(&heavenly, &outra, Casamento::Exato));
        let pt = json!({"title": "Divine Demon", "originalLanguage": "ko", "description": "Ele domina o Caminho Demoníaco e as Seitas Demoníacas."});
        let en = json!({"title": "Divine Demon", "genres": ["Manhwa"], "description": "Eunseol enters the Studio of Shadows."});
        assert!(mesma_obra(&pt, &en, Casamento::Exato));
    }

    #[test]
    fn sem_o_the_precisa_de_sinal_a_favor() {
        let obra = demon_god();
        assert!(mesma_obra(
            &obra,
            &json!({"title": "Demon God", "genres": ["Manhwa"]}),
            Casamento::Artigo
        ));
        assert!(mesma_obra(
            &obra,
            &json!({"title": "Demon God", "description": "Dan Hyeongwoo walks out of Hengshan alone."}),
            Casamento::Artigo
        ));
        assert!(!mesma_obra(
            &obra,
            &json!({"title": "Demon God"}),
            Casamento::Artigo
        ));
    }

    #[test]
    fn ficha_do_mangadex() {
        let obra =
            json!({"title": "The Demon God", "aliases": [{"language": "en", "title": "Cheonma"}]});
        let ficha = |t: &str| json!({"title": "X", "originalTitle": "", "aliases": [{"title": t}]});
        assert_eq!(
            casa_obra(&obra, &ficha("Demon God")),
            Some(Casamento::Artigo)
        );
        assert_eq!(casa_obra(&obra, &ficha("cheonma!")), Some(Casamento::Exato));
        assert_eq!(casa_obra(&obra, &ficha("Outra")), None);
    }

    #[test]
    fn junta_com_o_mangadex_a_frente() {
        let base = |extra: Value| {
            let mut b = json!({"originalTitle": "", "aliases": [], "description": "", "originalLanguage": "ko", "genres": []});
            for (k, v) in extra.as_object().unwrap() {
                b[k] = v.clone();
            }
            b
        };
        let grupos = agrupar(vec![
            base(
                json!({"source": "leitor-cinco", "sourceName": "Leitor Cinco", "sourceId": "leitor-cinco:barbarian",
                "title": "Barbarian’s Adventure in a Fantasy World",
                "description": "Read manhwa online Surviving as a Barbarian in a Fantasy World, Barbarian’s Adventure in a Fantasy World at manhwa website"}),
            ),
            base(
                json!({"source": "mangadex", "sourceId": "d6cf150f-7e90-43f3-9555-d1bc9ed78f73", "title": "Surviving as a Barbarian in a Fantasy World"}),
            ),
            base(
                json!({"source": "leitor-um", "sourceName": "Leitor Um", "sourceId": "leitor-um:surviving", "title": "Surviving As A Barbarian In A Fantasy World"}),
            ),
            base(
                json!({"source": "mangadex", "sourceId": "11111111-1111-4111-8111-111111111111", "title": "Outra obra"}),
            ),
        ]);
        assert_eq!(grupos.len(), 2);
        assert_eq!(grupos[0]["source"], "mangadex");
        assert_eq!(
            grupos[0]["alsoIn"],
            json!([
                {"source": "leitor-cinco", "sourceName": "Leitor Cinco", "sourceId": "leitor-cinco:barbarian"},
                {"source": "leitor-um", "sourceName": "Leitor Um", "sourceId": "leitor-um:surviving"}
            ])
        );
        assert!(grupos[1].get("alsoIn").is_none());
    }
}
