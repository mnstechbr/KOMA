//! O estado dos balões desenhados por cima da página importada (`overlay-state.service.ts`):
//! fonte, escala, ajustes por balão, balões feitos à mão e balões escondidos.

use serde_json::{Map, Value, json};

use crate::biblioteca::{numero, numero_js};
use crate::traducao::json_js;

/// `MAX_OVERLAY_STATE_BYTES`.
pub const MAIOR: usize = 900_000;

const FONTES: [&str; 8] = [
    "sans",
    "serif",
    "mono",
    "comic",
    "manga",
    "anime",
    "manhwa",
    "condensed",
];

/// `buildCacheKey`.
pub fn chave(secao: &str, usuario: i64) -> String {
    let s = json_js::trim(secao);
    let s = if s.is_empty() {
        "unknown".to_string()
    } else {
        crate::biblioteca::codificar(s)
    };
    format!("manga:overlay-state:v1:section:{s}:user:id:{usuario}")
}

/// `toFiniteNumber`.
fn finito(v: Option<&Value>) -> Option<f64> {
    let f = match v? {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => numero_js(s),
        _ => return None,
    };
    f.is_finite().then_some(f)
}

/// `clampRange`.
fn limitar(v: f64, min: f64, max: f64) -> f64 {
    if v.is_finite() {
        v.min(max).max(min)
    } else {
        min
    }
}

/// `Object.entries(objeto).slice(0, n)`, na ordem do JavaScript.
fn entradas(o: &Map<String, Value>, n: usize) -> Vec<(&String, &Value)> {
    json_js::chaves(o)
        .into_iter()
        .take(n)
        .map(|k| (k, &o[k]))
        .collect()
}

/// `.slice(0, n)` em unidades UTF-16.
/// shortcut: um par substituto cortado no meio some inteiro (o JS guarda a metade), raro demais.
fn fatia(s: &str, n: usize) -> &str {
    let mut usado = 0;
    for (i, c) in s.char_indices() {
        usado += c.len_utf16();
        if usado > n {
            return &s[..i];
        }
    }
    s
}

fn forma(v: Option<&Value>) -> Option<String> {
    let f = json_js::trim(v?.as_str()?).to_lowercase();
    matches!(f.as_str(), "rect" | "oval").then_some(f)
}

/// `sanitizeOverrides`.
fn ajustes(v: Option<&Value>) -> Map<String, Value> {
    let mut saida = Map::new();
    let Some(raiz) = v.and_then(Value::as_object) else {
        return saida;
    };
    for (imagem, itens) in entradas(raiz, 1000) {
        let Some(itens) = itens.as_object() else {
            continue;
        };
        let mut proximos = Map::new();
        for (item, ajuste) in entradas(itens, 5000) {
            let Some(a) = ajuste.as_object() else {
                continue;
            };
            let mut novo = Map::new();
            for k in ["dx", "dy"] {
                let v = limitar(finito(a.get(k)).unwrap_or(0.0), -5000.0, 5000.0);
                novo.insert(k.into(), numero(v));
            }
            if let Some(f) = forma(a.get("shape")) {
                novo.insert("shape".into(), f.into());
            }
            for (k, min, max) in [
                ("fontScale", 0.45, 5.0),
                ("sizeScale", 0.55, 1.85),
                ("widthScale", 0.25, 4.0),
                ("heightScale", 0.25, 4.0),
                ("density", 0.45, 2.5),
            ] {
                if let Some(v) = finito(a.get(k)) {
                    novo.insert(k.into(), numero(limitar(v, min, max)));
                }
            }
            proximos.insert(item.clone(), Value::Object(novo));
        }
        if !proximos.is_empty() {
            saida.insert(imagem.clone(), Value::Object(proximos));
        }
    }
    saida
}

/// `sanitizeManualItems`.
fn manuais(v: Option<&Value>) -> Map<String, Value> {
    let mut saida = Map::new();
    let Some(raiz) = v.and_then(Value::as_object) else {
        return saida;
    };
    for (imagem, itens) in entradas(raiz, 1000) {
        let Some(itens) = itens.as_array() else {
            continue;
        };
        let mut proximos = Vec::new();
        for item in itens.iter().take(5000) {
            let Some(o) = item.as_object() else {
                continue;
            };
            let Some(id) = finito(o.get("id")) else {
                continue;
            };
            let Some(caixa) = o
                .get("box")
                .and_then(Value::as_array)
                .filter(|c| c.len() == 4)
            else {
                continue;
            };
            let c: Vec<f64> = caixa.iter().filter_map(|x| finito(Some(x))).collect();
            if c.len() != 4 {
                continue;
            }
            let lim = |v: f64| limitar(v, 0.0, 100_000.0);
            let (x1, y1) = (lim(c[0].min(c[2])), lim(c[1].min(c[3])));
            let (x2, y2) = (lim(c[0].max(c[2])), lim(c[1].max(c[3])));
            if x2 <= x1 || y2 <= y1 {
                continue;
            }
            let texto = |a: &str, b: &str| {
                let t = o
                    .get(a)
                    .and_then(Value::as_str)
                    .or_else(|| o.get(b).and_then(Value::as_str))
                    .unwrap_or("");
                fatia(json_js::trim(t), 12_000).to_string()
            };
            let (lido, traduzido) = (
                texto("ocr_text", "ocrText"),
                texto("translated_text", "translatedText"),
            );
            if lido.is_empty() && traduzido.is_empty() {
                continue;
            }
            proximos.push(json!({
                "id": numero(id.floor()),
                "box": [numero(x1), numero(y1), numero(x2), numero(y2)],
                "ocr_text": if lido.is_empty() { &traduzido } else { &lido },
                "translated_text": if traduzido.is_empty() { &lido } else { &traduzido },
            }));
        }
        if !proximos.is_empty() {
            saida.insert(imagem.clone(), Value::Array(proximos));
        }
    }
    saida
}

/// `sanitizeHiddenItemIds`.
fn escondidos(v: Option<&Value>) -> Map<String, Value> {
    let mut saida = Map::new();
    let Some(raiz) = v.and_then(Value::as_object) else {
        return saida;
    };
    for (imagem, ids) in entradas(raiz, 1000) {
        let Some(ids) = ids.as_array() else {
            continue;
        };
        let mut unicos: Vec<f64> = Vec::new();
        for f in ids.iter().filter_map(|x| finito(Some(x))).map(f64::floor) {
            if !unicos.contains(&f) {
                unicos.push(f);
            }
        }
        unicos.sort_by(f64::total_cmp);
        if !unicos.is_empty() {
            saida.insert(
                imagem.clone(),
                unicos.into_iter().map(|f| numero(f + 0.0)).collect(),
            );
        }
    }
    saida
}

/// `sanitizeOverlayState`: `None` quando não é objeto (400 da rota).
pub fn sanear(bruto: &Value, agora: &str) -> Option<Value> {
    let r = bruto.as_object()?;
    let fonte = r
        .get("font_family")
        .and_then(Value::as_str)
        .map(json_js::trim)
        .filter(|f| FONTES.contains(f))
        .unwrap_or("condensed");
    let numero_ou = |k: &str, padrao: f64, min: f64, max: f64| {
        numero(limitar(finito(r.get(k)).unwrap_or(padrao), min, max))
    };
    Some(json!({
        "font_family": fonte,
        "font_scale": numero_ou("font_scale", 0.3, 0.1, 1.35),
        "box_inset_percent": numero_ou("box_inset_percent", 6.0, -20.0, 30.0),
        "density": numero_ou("density", 1.0, 0.35, 2.2),
        "global_shape": forma(r.get("global_shape")).unwrap_or_else(|| "rect".into()),
        "overrides_by_image_id": ajustes(r.get("overrides_by_image_id")),
        "manual_items_by_image_id": manuais(r.get("manual_items_by_image_id")),
        "hidden_item_ids_by_image_id": escondidos(r.get("hidden_item_ids_by_image_id")),
        "updated_at": agora,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chave_como_o_js() {
        assert_eq!(
            chave(" 12 ", 3),
            "manga:overlay-state:v1:section:12:user:id:3"
        );
        assert_eq!(
            chave("a b/ç", 3),
            "manga:overlay-state:v1:section:a%20b%2F%C3%A7:user:id:3"
        );
        assert_eq!(
            chave("  ", 1),
            "manga:overlay-state:v1:section:unknown:user:id:1"
        );
    }

    #[test]
    fn padrao_e_limites() {
        assert_eq!(sanear(&json!([]), "t"), None);
        assert_eq!(sanear(&json!(null), "t"), None);
        let s = sanear(&json!({"font_family": " manga ", "font_scale": "9", "density": "", "global_shape": " OVAL "}), "t").unwrap();
        assert_eq!(
            json_js::stringify(&s),
            r#"{"font_family":"manga","font_scale":1.35,"box_inset_percent":6,"density":0.35,"global_shape":"oval","overrides_by_image_id":{},"manual_items_by_image_id":{},"hidden_item_ids_by_image_id":{},"updated_at":"t"}"#
        );
    }

    #[test]
    fn mapas_na_ordem_do_js() {
        let bruto: Value = serde_json::from_str(
            r#"{"font_family":"manga","overrides_by_image_id":{"b":{"dx":1},"10":{"x":{"dx":"7000","dy":-1.5,"shape":"Oval","density":9,"fontScale":null}},"2":{"y":5},"3":{}},
               "manual_items_by_image_id":{"5":[{"id":"3.7","box":[10,"20",0,5],"ocrText":"  oi  "},{"id":1,"box":[0,0,0,0],"ocr_text":"x"},{"id":2,"box":[0,0,1,1]}]},
               "hidden_item_ids_by_image_id":{"7":[3,"1",2.9,null,-0.5,1],"8":[]}}"#,
        )
        .unwrap();
        let s = sanear(&bruto, "t").unwrap();
        assert_eq!(
            json_js::stringify(&s),
            r#"{"font_family":"manga","font_scale":0.3,"box_inset_percent":6,"density":1,"global_shape":"rect","overrides_by_image_id":{"10":{"x":{"dx":5000,"dy":-1.5,"shape":"oval","density":2.5}}},"manual_items_by_image_id":{"5":[{"id":3,"box":[0,5,10,20],"ocr_text":"oi","translated_text":"oi"}]},"hidden_item_ids_by_image_id":{"7":[-1,1,2,3]},"updated_at":"t"}"#
        );
    }

    #[test]
    fn texto_cortado_em_utf16() {
        assert_eq!(fatia("ab😀c", 3), "ab");
        assert_eq!(fatia("ab😀c", 4), "ab😀");
        assert_eq!(fatia("abc", 12_000), "abc");
    }
}
