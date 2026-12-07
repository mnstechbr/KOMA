//! A detecção guardada em `work_pages.ocr_json` (§14.2), o `ocr.json` do bench (§20) e a regra
//! de detecção legível (§14.3).

use serde_json::{Map, Value};

use super::filtros::Retangulo;
use crate::biblioteca::numero;
use crate::traducao::json_js::{stringify, trim};

/// Um balão ou texto livre lido. `extras` guarda, na ordem, campos postos depois (tradução,
/// balões partidos, revisão: `doubtful`, `continued`, `continues`, `seen`).
#[derive(Debug, Clone, PartialEq)]
pub struct Deteccao {
    pub det_id: usize,
    pub cls_name: String,
    pub conf: f64,
    pub caixa: Retangulo,
    pub ocr_text: String,
    pub ocr_error: String,
    pub linhas: Option<Vec<Retangulo>>,
    pub background: Option<String>,
    pub foreground: Option<String>,
    pub extras: Map<String, Value>,
}

fn retangulo(r: &Retangulo) -> Value {
    Value::Array(r.iter().map(|&v| numero(v)).collect())
}

fn ler_retangulo(v: &Value) -> Option<Retangulo> {
    let l = v.as_array()?;
    if l.len() != 4 {
        return None;
    }
    let mut r = [0.0; 4];
    for (i, x) in l.iter().enumerate() {
        r[i] = x.as_f64()?;
    }
    Some(r)
}

impl Deteccao {
    /// O objeto JSON com as chaves na ordem da versão anterior do KOMA.
    pub fn valor(&self) -> Value {
        let mut m = Map::new();
        m.insert("det_id".into(), Value::from(self.det_id));
        m.insert("cls_name".into(), Value::String(self.cls_name.clone()));
        m.insert("conf".into(), numero(self.conf));
        m.insert("box".into(), retangulo(&self.caixa));
        m.insert("ocr_text".into(), Value::String(self.ocr_text.clone()));
        m.insert("ocr_error".into(), Value::String(self.ocr_error.clone()));
        if let Some(l) = &self.linhas {
            m.insert(
                "lines".into(),
                Value::Array(l.iter().map(retangulo).collect()),
            );
        }
        if let Some(b) = &self.background {
            m.insert("background".into(), Value::String(b.clone()));
        }
        if let Some(f) = &self.foreground {
            m.insert("foreground".into(), Value::String(f.clone()));
        }
        for (k, v) in &self.extras {
            m.insert(k.clone(), v.clone());
        }
        Value::Object(m)
    }

    /// Lê uma detecção guardada. `None` quando falta um campo obrigatório ou ele tem outro tipo.
    pub fn de_valor(v: &Value) -> Option<Deteccao> {
        let m = v.as_object()?;
        let texto = |k: &str| m.get(k).and_then(Value::as_str).map(str::to_string);
        let linhas = match m.get("lines") {
            Some(l) => Some(
                l.as_array()?
                    .iter()
                    .map(ler_retangulo)
                    .collect::<Option<Vec<_>>>()?,
            ),
            None => None,
        };
        const CONHECIDAS: [&str; 9] = [
            "det_id",
            "cls_name",
            "conf",
            "box",
            "ocr_text",
            "ocr_error",
            "lines",
            "background",
            "foreground",
        ];
        Some(Deteccao {
            det_id: usize::try_from(m.get("det_id")?.as_u64()?).ok()?,
            cls_name: texto("cls_name")?,
            conf: m.get("conf")?.as_f64()?,
            caixa: ler_retangulo(m.get("box")?)?,
            ocr_text: texto("ocr_text")?,
            ocr_error: texto("ocr_error")?,
            linhas,
            background: texto("background"),
            foreground: texto("foreground"),
            extras: m
                .iter()
                .filter(|(k, _)| !CONHECIDAS.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        })
    }
}

/// `JSON.stringify(detecções)` como vai para `work_pages.ocr_json`.
pub fn ocr_json(deteccoes: &[Deteccao]) -> String {
    stringify(&Value::Array(
        deteccoes.iter().map(Deteccao::valor).collect(),
    ))
}

/// O `ocr.json` do bench: `[{file, detections: [{box, lines?, text, cls, error?}]}]`, escrito
/// como `JSON.stringify(v, null, 1)` mais `\n`.
pub fn ocr_json_bench(paginas: &[(String, Vec<Deteccao>)]) -> String {
    let lista = paginas
        .iter()
        .map(|(arquivo, deteccoes)| {
            let mut p = Map::new();
            p.insert("file".into(), Value::String(arquivo.clone()));
            let itens = deteccoes
                .iter()
                .map(|d| {
                    let mut m = Map::new();
                    m.insert("box".into(), retangulo(&d.caixa));
                    if let Some(l) = &d.linhas {
                        m.insert(
                            "lines".into(),
                            Value::Array(l.iter().map(retangulo).collect()),
                        );
                    }
                    m.insert("text".into(), Value::String(d.ocr_text.clone()));
                    m.insert("cls".into(), Value::String(d.cls_name.clone()));
                    if !d.ocr_error.is_empty() {
                        m.insert("error".into(), Value::String(d.ocr_error.clone()));
                    }
                    Value::Object(m)
                })
                .collect();
            p.insert("detections".into(), Value::Array(itens));
            Value::Object(p)
        })
        .collect();
    let mut s = String::new();
    identado(&Value::Array(lista), 0, &mut s);
    s.push('\n');
    s
}

/// `JSON.stringify(v, null, 1)`: um espaço por nível; `[]` e `{}` vazios ficam numa linha.
pub fn identado(v: &Value, nivel: usize, s: &mut String) {
    let quebra = |s: &mut String, n: usize| {
        s.push('\n');
        s.extend(std::iter::repeat_n(' ', n));
    };
    match v {
        Value::Array(l) if !l.is_empty() => {
            s.push('[');
            for (i, x) in l.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                quebra(s, nivel + 1);
                identado(x, nivel + 1, s);
            }
            quebra(s, nivel);
            s.push(']');
        }
        Value::Object(m) if !m.is_empty() => {
            s.push('{');
            for (i, (k, x)) in m.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                quebra(s, nivel + 1);
                s.push_str(&stringify(&Value::String(k.clone())));
                s.push_str(": ");
                identado(x, nivel + 1, s);
            }
            quebra(s, nivel);
            s.push('}');
        }
        _ => s.push_str(&stringify(v)),
    }
}

/// §14.3: sem erro e com texto depois do `trim`.
pub fn legivel(d: &Deteccao) -> bool {
    d.ocr_error.is_empty() && !trim(&d.ocr_text).is_empty()
}

/// A mensagem de uma página sem nada legível (`work-automation.ts:331–365`).
pub fn mensagem_sem_fala(deteccoes: &[Deteccao]) -> &'static str {
    if deteccoes
        .iter()
        .any(|d| !d.ocr_error.is_empty() || trim(&d.ocr_text).is_empty())
    {
        "Balão sem texto legível; original preservado."
    } else {
        "Nenhum diálogo foi detectado nesta página; original preservado."
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    const GUARDADO: &str = r##"[{"det_id":1,"cls_name":"class_0","conf":0.8712345361709595,"box":[381,1010,646,1161],"ocr_text":"남궁세가","ocr_error":"","lines":[[415,1047,611,1128]],"background":"#ffffff","foreground":"#111111","doubtful":true},{"det_id":0,"cls_name":"text","conf":0.7431118488311768,"box":[2,2214,519,2317],"ocr_text":"SUPPORT THE TEAM BY\nREADING THE SERIES ON OUR","ocr_error":"","lines":[[2,2214,519,2262],[10,2268,500,2317]],"background":"#1a1a1a","foreground":"#ffffff"}]"##;

    #[test]
    fn ocr_json_ida_e_volta() {
        let v: Value = serde_json::from_str(GUARDADO).unwrap();
        let d: Vec<Deteccao> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|x| Deteccao::de_valor(x).unwrap())
            .collect();
        assert_eq!(ocr_json(&d), GUARDADO);
        assert!(legivel(&d[0]));
        assert_eq!(
            mensagem_sem_fala(&d),
            "Nenhum diálogo foi detectado nesta página; original preservado."
        );
    }

    #[test]
    fn bench_identado_como_o_js() {
        let d = Deteccao {
            det_id: 0,
            cls_name: "text".into(),
            conf: 0.5,
            caixa: [1.0, 2.0, 3.0, 4.0],
            ocr_text: " ".into(),
            ocr_error: "falhou".into(),
            linhas: Some(vec![]),
            background: None,
            foreground: None,
            extras: Map::new(),
        };
        let s = ocr_json_bench(&[("a.png".into(), vec![d.clone()]), ("b.png".into(), vec![])]);
        let esperado = "[\n {\n  \"file\": \"a.png\",\n  \"detections\": [\n   {\n    \"box\": [\n     1,\n     2,\n     3,\n     4\n    ],\n    \"lines\": [],\n    \"text\": \" \",\n    \"cls\": \"text\",\n    \"error\": \"falhou\"\n   }\n  ]\n },\n {\n  \"file\": \"b.png\",\n  \"detections\": []\n }\n]\n";
        assert_eq!(s, esperado);
        assert!(!legivel(&d));
        assert_eq!(
            mensagem_sem_fala(&[d]),
            "Balão sem texto legível; original preservado."
        );
    }
}

/// Saídas reais dos modelos em páginas do bench, gravadas pela implementação anterior e mantidas como dados fixos de referência:
/// `KOMA_LEITURA_REAIS=<pasta> cargo test -p koma reais -- --ignored`.
#[cfg(test)]
mod reais {
    use std::path::{Path, PathBuf};

    use serde_json::Value;

    use super::*;
    use crate::leitura::Pixels;
    use crate::leitura::cores::{cores, recorte};
    use crate::leitura::ctc::{ctc_decodificar, largura_reconhecedor, ler_dicionario};
    use crate::leitura::filtros::Retangulo;
    use crate::leitura::filtros::golden::*;
    use crate::leitura::linhas::{
        CaixaTexto, agrupar, componentes, fileiras_de_leitura, mapa_de_fileiras, tamanho_dbnet,
    };
    use crate::leitura::segmentar::segmentar_linhas;

    fn f32_de(pasta: &Path, v: &Value) -> Vec<f32> {
        let b = std::fs::read(pasta.join(s(v))).expect("arquivo .f32");
        b.as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect()
    }

    fn caixas_iguais(a: &[[f64; 5]], b: &Value) -> bool {
        let b = lista(b);
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| iguais(x, &ns(y)))
    }

    fn texto5(c: &[CaixaTexto]) -> Vec<[f64; 5]> {
        c.iter()
            .map(|c| [c.x1, c.y1, c.x2, c.y2, c.score])
            .collect()
    }

    #[test]
    #[ignore = "precisa das saídas reais gravadas (KOMA_LEITURA_REAIS)"]
    fn igual_ao_koma_atual_com_modelos() {
        let pasta = PathBuf::from(std::env::var("KOMA_LEITURA_REAIS").expect("KOMA_LEITURA_REAIS"));
        let ler_arq = |n: &str| std::fs::read_to_string(pasta.join(n)).expect(n);
        let mut contagem = std::collections::BTreeMap::<&str, usize>::new();
        let mut conta = |k: &'static str, n: usize| *contagem.entry(k).or_default() += n;

        let dics = ler(&ler_arq("dicionarios.json"));
        let mut dicionarios = std::collections::HashMap::new();
        for (k, d) in dics.as_object().unwrap() {
            let dic = ler_dicionario(&ler_arq(s(&d["arquivo"])));
            let esperado: Vec<&str> = lista(&d["dict"]).iter().map(s).collect();
            assert_eq!(dic, esperado, "dicionário {k}");
            conta("dicionários", 1);
            dicionarios.insert(k.clone(), dic);
        }

        let r = ler(&ler_arq("reais.json"));
        for p in lista(&r["paginas"]) {
            let nome = s(&p["nome"]);
            let (w, h) = (n(&p["w"]), n(&p["h"]));
            let d = &p["dbnet"];
            let dims = us(&d["dims"]);
            let (mw, mh) = tamanho_dbnet(w, h, 960.0);
            assert_eq!(
                (mw as usize, mh as usize),
                (dims[3], dims[2]),
                "{nome}: tamanho dbnet"
            );
            let l = componentes(&f32_de(&pasta, &d["map"]), dims[3], dims[2], w, h);
            assert!(caixas_iguais(&texto5(&l), &d["boxes"]), "{nome}: linhas");
            assert_eq!(
                fileiras_de_leitura(&l),
                lista(&d["rows"]).iter().map(us).collect::<Vec<_>>(),
                "{nome}: fileiras"
            );
            let blocos = agrupar(&l, Some(w));
            let esperado = lista(&d["blocks"]);
            assert_eq!(blocos.len(), esperado.len(), "{nome}: blocos");
            for (a, b) in blocos.iter().zip(esperado) {
                assert!(
                    iguais(&texto5(&[a.caixa])[0], &ns(&b["box"])),
                    "{nome}: bloco"
                );
                assert_eq!(a.linhas, us(&b["lines"]), "{nome}: bloco");
            }
            let m = mapa_de_fileiras(&l, Some(w));
            let de: Vec<Vec<usize>> = (0..l.len()).map(|k| m.fileira(k).to_vec()).collect();
            assert_eq!(
                de,
                lista(&d["rowOf"]).iter().map(us).collect::<Vec<_>>(),
                "{nome}: rowOf"
            );
            conta("dbnet: páginas", 1);
            conta("dbnet: linhas", l.len());

            for b in lista(&p["baloes"]) {
                let caixa: Retangulo = ret(&b["box"]);
                let (e, t, rw, rh) = recorte(&caixa, w, h);
                assert!(
                    iguais(&[e, t, rw, rh], &ns(&b["extract"])),
                    "{nome}: recorte"
                );
                let amostra = Pixels {
                    dados: bytes(&b["sample"]),
                    largura: 24,
                    altura: 24,
                    canais: 3,
                };
                let (fundo, frente) = cores(&amostra).expect("cores");
                let esperado: Vec<&str> = lista(&b["cores"]).iter().map(s).collect();
                assert_eq!(
                    [fundo.as_str(), frente.as_str()],
                    esperado[..],
                    "{nome}: cores"
                );
                let g = &b["seg"];
                let px = Pixels {
                    dados: bytes(&g["dados"]),
                    largura: u(&g["w"]) as u32,
                    altura: u(&g["h"]) as u32,
                    canais: u(&g["canais"]) as u8,
                };
                let faixas: Vec<Vec<usize>> = segmentar_linhas(&px)
                    .iter()
                    .map(|f| [f.x1, f.x2, f.y1, f.y2].map(|v| v as usize).to_vec())
                    .collect();
                assert_eq!(
                    faixas,
                    lista(&g["out"]).iter().map(us).collect::<Vec<_>>(),
                    "{nome}: segmentar"
                );
                conta("balões (cores e linhas)", 1);
            }

            for c in lista(&p["leituras"]) {
                let lw = largura_reconhecedor(
                    Some(u(&c["w"]) as u32),
                    Some(u(&c["h"]) as u32),
                    48.0,
                    960.0,
                );
                assert_eq!(lw, n(&c["largura"]), "{nome}: largura");
                let (texto, nota) = ctc_decodificar(
                    &f32_de(&pasta, &c["data"]),
                    &us(&c["dims"]),
                    &dicionarios[s(&c["dict"])],
                );
                assert_eq!(texto, s(&c["text"]), "{nome}: ctc");
                assert!(
                    igual(nota, n(&c["score"])),
                    "{nome}: nota {nota} != {}",
                    c["score"]
                );
                conta("ctc: linhas", 1);
            }
        }

        for nome in [
            "ocr-chines.json",
            "ocr-ingles.json",
            "ocr-manhwa.json",
            "ocr-texto.json",
        ] {
            let original = ler_arq(nome);
            let v: Value = serde_json::from_str(&original).unwrap();
            let paginas: Vec<(String, Vec<Deteccao>)> = v
                .as_array()
                .unwrap()
                .iter()
                .map(|p| {
                    let dets = p["detections"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .enumerate()
                        .map(|(i, d)| Deteccao {
                            det_id: i,
                            cls_name: d["cls"].as_str().unwrap().into(),
                            conf: 0.0,
                            caixa: ler_retangulo(&d["box"]).unwrap(),
                            ocr_text: d["text"].as_str().unwrap().into(),
                            ocr_error: d.get("error").and_then(Value::as_str).unwrap_or("").into(),
                            linhas: d.get("lines").map(|l| {
                                l.as_array()
                                    .unwrap()
                                    .iter()
                                    .map(|x| ler_retangulo(x).unwrap())
                                    .collect()
                            }),
                            background: None,
                            foreground: None,
                            extras: Map::new(),
                        })
                        .collect();
                    (p["file"].as_str().unwrap().to_string(), dets)
                })
                .collect();
            assert_eq!(ocr_json_bench(&paginas), original, "{nome}");
            conta("ocr.json do bench", 1);
        }
        eprintln!("{contagem:#?}");
    }
}
