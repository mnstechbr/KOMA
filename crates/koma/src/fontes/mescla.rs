//! `mergeChapterSources(groups, existing, target)`. Parte C.
//!
//! Só junta números entre fontes quando há uma correspondência única; volumes com numeração
//! que recomeça e especiais mantêm a própria identidade.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use super::Capitulo;
use crate::biblioteca::numero_js;

/// Número verdadeiro em JS (`chapter.number &&`).
fn com_numero(c: &Capitulo) -> Option<&str> {
    c.number.as_deref().filter(|n| !n.is_empty())
}

/// Mapa por chave na ordem de inserção, como o `Map` do JS.
#[derive(Default)]
struct Mapa {
    itens: Vec<Capitulo>,
    indice: HashMap<String, usize>,
}

impl Mapa {
    /// `map.set(c.key, c)`: chave repetida fica no lugar da primeira com o valor da última.
    fn por(&mut self, c: Capitulo) {
        match self.indice.get(&c.key) {
            Some(&i) => self.itens[i] = c,
            None => {
                self.indice.insert(c.key.clone(), self.itens.len());
                self.itens.push(c);
            }
        }
    }
}

/// `rank` é o `versionRank` (`registro::rank_da_versao`), passado para manter este módulo puro.
pub fn mesclar(
    grupos: Vec<Vec<Capitulo>>,
    existentes: Vec<Capitulo>,
    alvo: &str,
    rank: &dyn Fn(&Capitulo, &str) -> i64,
) -> Vec<Capitulo> {
    let mut resultado = Mapa::default();
    for c in existentes {
        resultado.por(c);
    }
    for capitulos in grupos {
        // Fonte que recomeça a numeração por volume: o volume faz parte da identidade.
        let mut volumes: HashMap<&str, HashSet<&str>> = HashMap::new();
        for c in &capitulos {
            if let (Some(n), Some(v)) =
                (com_numero(c), c.volume.as_deref().filter(|v| !v.is_empty()))
            {
                volumes.entry(n).or_default().insert(v);
            }
        }
        for c in &capitulos {
            let numerados: Vec<usize> = match com_numero(c) {
                Some(n) => (0..resultado.itens.len())
                    .filter(|&i| resultado.itens[i].number.as_deref() == Some(n))
                    .collect(),
                None => Vec::new(),
            };
            let sem_volume = c.volume.as_deref().is_none_or(str::is_empty);
            let juntavel = numerados.len() == 1
                && (sem_volume
                    || com_numero(c)
                        .and_then(|n| volumes.get(n))
                        .map_or(0, HashSet::len)
                        <= 1);
            let key = if resultado.indice.contains_key(&c.key) || !juntavel {
                c.key.clone()
            } else {
                resultado.itens[numerados[0]].key.clone()
            };
            let Some(&i) = resultado.indice.get(&key) else {
                resultado.por(c.clone());
                continue;
            };
            let anterior = &resultado.itens[i];
            let mut alternativas = Mapa::default();
            let candidatos = anterior
                .alternatives
                .iter()
                .flatten()
                .chain([c])
                .chain(c.alternatives.iter().flatten());
            for item in candidatos.filter(|item| item.source_id != anterior.source_id) {
                // Indexado pelo `sourceId`, não pela chave.
                let copia = Capitulo {
                    key: key.clone(),
                    alternatives: None,
                    ..item.clone()
                };
                match alternativas.indice.get(&item.source_id) {
                    Some(&j) => alternativas.itens[j] = copia,
                    None => {
                        alternativas
                            .indice
                            .insert(item.source_id.clone(), alternativas.itens.len());
                        alternativas.itens.push(copia);
                    }
                }
            }
            resultado.itens[i].alternatives = Some(alternativas.itens);
        }
    }
    // A versão principal segue a prioridade de fontes; empate mantém a ordem.
    let classificados = resultado.itens.into_iter().map(|c| {
        let key = c.key.clone();
        let mut versoes: Vec<Capitulo> = std::iter::once(Capitulo {
            alternatives: None,
            ..c.clone()
        })
        .chain(c.alternatives.into_iter().flatten().map(|v| Capitulo {
            alternatives: None,
            ..v
        }))
        .collect();
        versoes.sort_by_key(|v| rank(v, alvo));
        let mut versoes = versoes.into_iter();
        let principal = versoes.next().unwrap();
        let outras = versoes
            .map(|v| Capitulo {
                key: key.clone(),
                ..v
            })
            .collect();
        Capitulo {
            key,
            alternatives: Some(outras),
            ..principal
        }
    });
    let numero = |c: &Capitulo| com_numero(c).map_or(1e9, numero_js);
    let mut saida = ordenar(classificados, |a, b| {
        let d = numero(a) - numero(b);
        let d = if d == 0.0 || d.is_nan() {
            a.position - b.position
        } else {
            d
        };
        // `sort` do JS: NaN conta como empate.
        d.partial_cmp(&0.0).unwrap_or(Ordering::Equal)
    });
    for (i, c) in saida.iter_mut().enumerate() {
        c.position = i as f64;
    }
    saida
}

/// Ordenação estável por inserção binária, que não entra em pânico com comparação inconsistente.
// shortcut: com número não numérico (NaN) a comparação não é transitiva e a ordem pode diferir
// do TimSort do V8; trocar se aparecer capítulo assim em dados reais.
fn ordenar(
    itens: impl Iterator<Item = Capitulo>,
    cmp: impl Fn(&Capitulo, &Capitulo) -> Ordering,
) -> Vec<Capitulo> {
    let mut saida: Vec<Capitulo> = Vec::new();
    for c in itens {
        let i = saida.partition_point(|x| cmp(x, &c) != Ordering::Greater);
        saida.insert(i, c);
    }
    saida
}

#[cfg(test)]
mod testes {
    use super::*;

    fn cap(key: &str, numero: &str, volume: Option<&str>) -> Capitulo {
        Capitulo {
            source_id: key.into(),
            key: key.into(),
            title: String::new(),
            number: Some(numero.into()),
            volume: volume.map(Into::into),
            alternatives: None,
            language: "en".into(),
            position: 0.0,
            page_count: 0,
            ordem: Default::default(),
        }
    }

    fn rank(c: &Capitulo, alvo: &str) -> i64 {
        if c.language == alvo {
            10
        } else if c.language == "en" {
            30
        } else {
            60
        }
    }

    fn mesclar(g: Vec<Vec<Capitulo>>, e: Vec<Capitulo>) -> Vec<Capitulo> {
        super::mesclar(g, e, "pt-br", &rank)
    }

    fn chaves(v: &[Capitulo]) -> Vec<&str> {
        v.iter().map(|c| c.key.as_str()).collect()
    }

    fn fontes(v: &Option<Vec<Capitulo>>) -> Vec<&str> {
        v.iter().flatten().map(|c| c.source_id.as_str()).collect()
    }

    #[test]
    fn mantem_volume_salvo() {
        let salvo = cap("chapter:1:volume:1", "1", Some("1"));
        let r = mesclar(
            vec![vec![
                cap("chapter:1", "1", None),
                cap("chapter:2", "2", None),
            ]],
            vec![salvo.clone()],
        );
        assert_eq!(chaves(&r), ["chapter:1:volume:1", "chapter:2"]);
        assert_eq!(r[0].source_id, salvo.source_id);
        assert_eq!(fontes(&r[0].alternatives), ["chapter:1"]);
        assert_eq!(r[1].alternatives, Some(vec![]));
        assert_eq!((r[0].position, r[1].position), (0.0, 1.0));
        assert_eq!(mesclar(vec![r.clone()], r).len(), 2);
    }

    #[test]
    fn volume_do_mangadex_e_numeracao_que_recomeca() {
        let salvos = vec![cap("chapter:128", "128", None), cap("chapter:1", "1", None)];
        let md = Capitulo {
            source_id: "md-128".into(),
            language: "pl".into(),
            ..cap("chapter:128:volume:1", "128", Some("1"))
        };
        let m = mesclar(vec![vec![md]], salvos);
        assert_eq!(chaves(&m), ["chapter:1", "chapter:128"]);
        assert_eq!(fontes(&m[1].alternatives), ["md-128"]);
        assert_eq!(m[1].alternatives.as_ref().unwrap()[0].key, "chapter:128");

        let misto = mesclar(
            vec![vec![
                Capitulo {
                    source_id: "md-ro".into(),
                    ..cap("chapter:1:volume:1", "1", Some("1"))
                },
                Capitulo {
                    source_id: "md-en".into(),
                    ..cap("chapter:1", "1", None)
                },
            ]],
            vec![cap("chapter:1", "1", None)],
        );
        assert_eq!(misto.len(), 1);
        assert_eq!(fontes(&misto[0].alternatives), ["md-ro", "md-en"]);

        let recomeca = mesclar(
            vec![vec![
                cap("chapter:1:volume:1", "1", Some("1")),
                cap("chapter:1:volume:2", "1", Some("2")),
            ]],
            vec![cap("chapter:1", "1", None)],
        );
        assert_eq!(recomeca.len(), 3);
    }

    #[test]
    fn numeracao_ambigua_nao_escolhe_volume() {
        let r = mesclar(
            vec![vec![cap("chapter:1", "1", None)]],
            vec![cap("v1", "1", Some("1")), cap("v2", "1", Some("2"))],
        );
        assert_eq!(r.len(), 3);
    }

    #[test]
    fn prioridade_ordem_e_duplicados() {
        // Duas fontes; a de pt-br vira principal com a posição dela; duplicado fica com o último valor.
        let a = vec![
            Capitulo {
                position: 7.0,
                ..cap("chapter:10.5", "10.5", None)
            },
            cap("chapter:2", "2", None),
            Capitulo {
                number: None,
                ..cap("special:x", "", None)
            },
            cap("chapter:10", "10", None),
        ];
        let mut b10 = Capitulo {
            source_id: "b10".into(),
            language: "pt-br".into(),
            position: 3.0,
            ..cap("chapter:10", "10", None)
        };
        let b2 = Capitulo {
            source_id: "b2".into(),
            title: "velho".into(),
            ..cap("chapter:2", "2", None)
        };
        b10.alternatives = Some(vec![
            Capitulo {
                title: "novo".into(),
                ..b2.clone()
            },
            cap("chapter:10", "10", None),
        ]);
        let r = mesclar(vec![a, vec![b2, b10]], vec![]);
        assert_eq!(
            chaves(&r),
            ["chapter:2", "chapter:10", "chapter:10.5", "special:x"]
        );
        assert_eq!(fontes(&r[0].alternatives), ["b2"]);
        assert_eq!(r[0].alternatives.as_ref().unwrap()[0].title, "velho");
        assert_eq!(r[1].source_id, "b10");
        assert_eq!(r[1].language, "pt-br");
        // A alternativa b2 vinda dentro do b10 entra no capítulo 10 com a chave dele.
        assert_eq!(fontes(&r[1].alternatives), ["chapter:10", "b2"]);
        assert!(
            r[1].alternatives
                .as_ref()
                .unwrap()
                .iter()
                .all(|c| c.key == "chapter:10" && c.alternatives.is_none())
        );
        let pos: Vec<f64> = r.iter().map(|c| c.position).collect();
        assert_eq!(pos, [0.0, 1.0, 2.0, 3.0]);
    }

    #[test]
    fn numero_invalido_desempata_pela_posicao() {
        let r = mesclar(
            vec![vec![
                Capitulo {
                    position: 5.0,
                    ..cap("a", "x", None)
                },
                Capitulo {
                    position: 1.0,
                    ..cap("b", "x", None)
                },
                cap("c", "0x10", None),
                cap("d", "3", None),
            ]],
            vec![],
        );
        // "x" e "x" são o mesmo número: viram um capítulo só com o b de alternativa.
        assert_eq!(chaves(&r), ["d", "c", "a"]);
        assert_eq!(fontes(&r[2].alternatives), ["b"]);
    }
}
