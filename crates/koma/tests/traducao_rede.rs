//! Camada A da tradução para o Google grátis e o DeepL: repete no Rust os casos gravados do KOMA
//! atual por `scripts/goldens_rede_traducao.mjs` e confere, byte a byte, cada pedido (URL com a
//! consulta, método, cabeçalhos em ordem, corpo), a ordem dos pedidos e o resultado ou o erro.

use std::sync::Mutex;
use std::time::Duration;

use koma::traducao::provedores::{PedidoHttp, Rede};
use koma::traducao::{deepl, google};
use serde_json::{Value, json};

/// Responde com o que a versão anterior do KOMA recebeu, na mesma ordem, e guarda os pedidos.
struct Roteiro {
    respostas: Mutex<Vec<Value>>,
    pedidos: Mutex<Vec<PedidoHttp>>,
}

impl Rede for Roteiro {
    fn post(&self, p: &PedidoHttp) -> Result<(u16, Vec<u8>), ()> {
        self.pedidos.lock().unwrap().push(p.clone());
        let mut r = self.respostas.lock().unwrap();
        assert!(
            !r.is_empty(),
            "o Rust fez mais pedidos que a versão anterior do KOMA"
        );
        match r.remove(0) {
            Value::Null => Err(()),
            v => Ok((
                v["status"].as_u64().unwrap() as u16,
                v["body"].as_str().unwrap().as_bytes().to_vec(),
            )),
        }
    }
}

fn conferir(
    arquivo: &str,
    rodar: impl Fn(&Roteiro, &Value) -> Result<Value, koma::traducao::ErroTraducao>,
    prazo: u64,
) {
    let caminho = format!("{}/tests/traducao/{arquivo}", env!("CARGO_MANIFEST_DIR"));
    let casos: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(caminho).unwrap()).unwrap();
    assert!(casos.len() >= 15);
    for caso in &casos {
        let nome = caso["nome"].as_str().unwrap();
        let trocas = caso["trocas"].as_array().unwrap();
        let rede = Roteiro {
            respostas: Mutex::new(trocas.iter().map(|t| t["resposta"].clone()).collect()),
            pedidos: Mutex::new(Vec::new()),
        };
        let obtido = match rodar(&rede, caso) {
            Ok(v) => json!({"resultado": v, "erro": null}),
            Err(e) => json!({
                "resultado": null,
                "erro": {"code": e.codigo, "message": e.mensagem, "status": e.status},
            }),
        };
        let esperado = json!({"resultado": caso["resultado"], "erro": caso["erro"]});
        assert_eq!(obtido, esperado, "{arquivo} {nome}: resultado");
        let pedidos = rede.pedidos.lock().unwrap();
        assert_eq!(
            pedidos.len(),
            trocas.len(),
            "{arquivo} {nome}: número de pedidos"
        );
        for (i, (p, t)) in pedidos.iter().zip(trocas).enumerate() {
            let e = &t["pedido"];
            assert_eq!(e["method"], "POST", "{nome} #{i}");
            assert_eq!(p.url, e["url"].as_str().unwrap(), "{nome} #{i}: url");
            let cab: Vec<Value> = p.cab.iter().map(|(k, v)| json!([k, v])).collect();
            assert_eq!(Value::Array(cab), e["headers"], "{nome} #{i}: cabeçalhos");
            assert_eq!(
                String::from_utf8(p.corpo.clone()).unwrap(),
                e["body"].as_str().unwrap(),
                "{nome} #{i}: corpo"
            );
            // `AbortSignal.timeout(30000)` nos dois.
            assert_eq!(p.prazo, Duration::from_secs(prazo), "{nome} #{i}: prazo");
        }
    }
}

const ZERO: [Duration; 3] = [Duration::ZERO; 3];

fn texto<'a>(caso: &'a Value, campo: &str) -> &'a str {
    caso[campo].as_str().unwrap()
}

#[test]
fn google_igual_ao_koma_atual() {
    conferir(
        "rede-google.json",
        |rede, caso| {
            google::traduzir(
                rede,
                &caso["corpo"],
                texto(caso, "origem"),
                texto(caso, "destino"),
                &ZERO,
                Duration::ZERO,
            )
        },
        30,
    );
}

#[test]
fn deepl_igual_ao_koma_atual() {
    conferir(
        "rede-deepl.json",
        |rede, caso| {
            deepl::traduzir(
                rede,
                &caso["corpo"],
                texto(caso, "origem"),
                texto(caso, "destino"),
                &ZERO,
                texto(caso, "chave"),
            )
        },
        30,
    );
}
