//! Roda a descoberta de capítulos numa CÓPIA da biblioteca de teste e compara com o que a ponte
//! gravou. Uso: `cargo run -p koma --example descoberta -- <cópia> [id,id…|todas] [inteira]`.
//!
//! `inteira` tira o atalho dos capítulos já conhecidos (Naver e agregadores param no primeiro
//! conhecido): assim a lista sai completa e dá para comparar com todas as versões gravadas.
//!
//! A descoberta grava na cópia (checagens, vínculos, pode desfazer uma ligação errada): nunca
//! aponte para a biblioteca real.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use koma::banco;
use koma::fontes::descoberta::{Fontes, descobrir_com};
use koma::fontes::sincronizar::ler_obra;
use koma::fontes::{
    Achado, Agregador, Cancelar, Capitulo, Pagina, Resultado, mangadex, naver, registro, usuario,
};

/// A rede de verdade, com o catálogo das fontes do usuário feito aqui (o `catalogo` ainda não
/// existe nesta branch): `catalogChapters` = `connector.chapters(workUrl(slug))`.
struct Exemplo {
    inteira: bool,
}

/// Um agregador que sempre lê a lista inteira (`known` vazio).
struct Inteira(Arc<dyn Agregador>);

impl Agregador for Inteira {
    fn id(&self) -> &str {
        self.0.id()
    }
    fn nome(&self) -> &str {
        self.0.nome()
    }
    fn oficial(&self) -> bool {
        self.0.oficial()
    }
    fn obra(&self, url: &str) -> bool {
        self.0.obra(url)
    }
    fn possui(&self, source_id: &str) -> bool {
        self.0.possui(source_id)
    }
    fn buscar(&self, consulta: &str, cancelar: &Cancelar) -> Resultado<Vec<Achado>> {
        self.0.buscar(consulta, cancelar)
    }
    fn capitulos(
        &self,
        url_obra: &str,
        cancelar: &Cancelar,
        _conhecidos: &HashSet<String>,
    ) -> Resultado<Vec<Capitulo>> {
        self.0.capitulos(url_obra, cancelar, &HashSet::new())
    }
    fn paginas(&self, source_id: &str, cancelar: &Cancelar) -> Resultado<Vec<Pagina>> {
        self.0.paginas(source_id, cancelar)
    }
    fn ficha(&self, url_obra: &str, cancelar: &Cancelar) -> Option<Resultado<serde_json::Value>> {
        self.0.ficha(url_obra, cancelar)
    }
    fn tem_ficha(&self) -> bool {
        self.0.tem_ficha()
    }
}

impl Fontes for Exemplo {
    fn naver(
        &self,
        url: &str,
        cancelar: &Cancelar,
        conhecidos: &HashSet<String>,
    ) -> Resultado<(Vec<Capitulo>, i64, i64)> {
        let vazio = HashSet::new();
        naver::capitulos(
            url,
            cancelar,
            if self.inteira { &vazio } else { conhecidos },
        )
    }
    fn agregadores(&self) -> Vec<Arc<dyn Agregador>> {
        let todos = registro::todos();
        if !self.inteira {
            return todos;
        }
        todos
            .into_iter()
            .map(|a| Arc::new(Inteira(a)) as Arc<dyn Agregador>)
            .collect()
    }
    fn url_da_obra(&self, id: &str) -> Option<(String, String, String)> {
        let (site, slug) = id.split_once(':')?;
        let m = usuario::catalogos()
            .into_iter()
            .find(|m| m.site.id == site)?;
        Some((m.site.name.clone(), m.site.id.clone(), m.url_da_obra(slug)))
    }
    fn capitulos_do_catalogo(&self, id: &str, cancelar: &Cancelar) -> Resultado<Vec<Capitulo>> {
        let Some((site, slug)) = id.split_once(':') else {
            return mangadex::capitulos(id, cancelar);
        };
        let m = usuario::catalogos()
            .into_iter()
            .find(|m| m.site.id == site)
            .expect("fonte do usuário");
        m.capitulos(&m.url_da_obra(slug), cancelar, &HashSet::new())
    }
}

fn host(id: &str) -> String {
    url::Url::parse(id)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| {
            if id.contains(':') {
                "outro".into()
            } else {
                "mangadex".into()
            }
        })
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dados = PathBuf::from(args.next().expect("pasta da cópia"));
    let alvo = args.next().unwrap_or_else(|| "todas".into());
    let fontes = Exemplo {
        inteira: args.next().as_deref() == Some("inteira"),
    };
    assert!(
        !dados.starts_with(Path::new(&std::env::var("HOME").unwrap()).join(".local/share/koma")),
        "só cópias da biblioteca de teste"
    );
    let c = banco::abrir(&dados).expect("abrir a cópia");
    usuario::garantir(&c, &dados, true);
    let ids: Vec<i64> = if alvo == "todas" {
        c.prepare("SELECT id FROM works ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    } else {
        alvo.split(',')
            .map(|s| s.parse().expect("id da obra"))
            .collect()
    };
    let banco = Mutex::new(c);
    let mut resumo: BTreeMap<&str, usize> = BTreeMap::new();
    println!(
        "obra\tfonte\tponte\trust\tfaltam\tsobram\terrados\tassinatura\ttempo\tresultado\ttítulo"
    );
    for id in ids {
        let (obra, gravados, assinatura) = {
            let c = banco.lock().unwrap();
            let obra = ler_obra(&c, id).unwrap().expect("obra");
            // A ponte grava as versões já mescladas: compara-se o sourceId e o número.
            let gravados: HashMap<String, Option<String>> = c
                .prepare(
                    "SELECT v.source_id, json_extract(v.metadata_json,'$.number') FROM work_source_versions v WHERE v.work_id=?",
                )
                .unwrap()
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            let assinatura: Option<String> =
                koma::kv::ler_direto(&c, &format!("koma:work-titles:v1:{id}"))
                    .ok()
                    .flatten();
            (obra, gravados, assinatura)
        };
        let inicio = Instant::now();
        let r = descobrir_com(&fontes, &banco, &dados, &obra, &Cancelar::novo());
        let tempo = inicio.elapsed().as_secs();
        let nova =
            koma::kv::ler_direto(&banco.lock().unwrap(), &format!("koma:work-titles:v1:{id}"))
                .ok()
                .flatten();
        let assinou = if assinatura.is_none() {
            "nova"
        } else if assinatura == nova {
            "igual"
        } else {
            "mudou"
        };
        let caps = match r {
            Ok(caps) => caps,
            Err(e) => {
                *resumo.entry("erro").or_default() += 1;
                println!(
                    "{id}\t{}\t{}\t-\t-\t-\t-\t{assinou}\t{tempo}s\terro: {}\t{}",
                    obra.source,
                    gravados.len(),
                    e.mensagem,
                    obra.title
                );
                continue;
            }
        };
        let rust: HashMap<&str, Option<&str>> = caps
            .iter()
            .flat_map(|c| std::iter::once(c).chain(c.alternatives.iter().flatten()))
            .map(|c| (c.source_id.as_str(), c.number.as_deref()))
            .collect();
        let faltam: Vec<&String> = gravados
            .keys()
            .filter(|s| !rust.contains_key(s.as_str()))
            .collect();
        let sobram = rust.keys().filter(|s| !gravados.contains_key(**s)).count();
        let errados: Vec<&String> = gravados
            .iter()
            .filter(|(s, n)| rust.get(s.as_str()).is_some_and(|r| *r != n.as_deref()))
            .map(|(s, _)| s)
            .collect();
        let veredito = match (faltam.is_empty(), errados.is_empty(), sobram) {
            (false, _, _) => "menos",
            (true, false, _) => "errado",
            (true, true, 0) => "igual",
            (true, true, _) => "mais",
        };
        *resumo.entry(veredito).or_default() += 1;
        println!(
            "{id}\t{}\t{}\t{}\t{}\t{sobram}\t{}\t{assinou}\t{tempo}s\t{veredito}\t{}",
            obra.source,
            gravados.len(),
            rust.len(),
            faltam.len(),
            errados.len(),
            obra.title
        );
        let mut por_host: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for s in &faltam {
            por_host.entry(host(s)).or_default().push(s);
        }
        for (h, l) in por_host {
            println!(
                "  faltam {h}: {} (ex.: {})",
                l.len(),
                l[..l.len().min(3)].join(" ")
            );
        }
        for s in errados.iter().take(3) {
            println!(
                "  errado {s}: ponte {:?} rust {:?}",
                gravados[s.as_str()],
                rust[s.as_str()]
            );
        }
        // Educado com os sites: uma obra por vez, com folga.
        std::thread::sleep(Duration::from_secs(2));
    }
    println!("resumo: {resumo:?}");
}
