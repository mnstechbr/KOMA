//! Chamadas pelo cofre do KPassword (`requestThroughBridge`): o conector oficial (MCP por
//! stdin/stdout) leva o corpo ao provedor com a chave guardada no cofre, que nunca sai de lá.
//! A sessão fica aberta entre chamadas, para a aprovação por modelo e credencial valer.
//! Contrato: `spec-translation.md` §2.4.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::provedores::{falhou, json_js, verdadeiro};
use super::{ErroTraducao, Perfil};

const PYTHON: &str = "/usr/bin/python3";
const AJUDANTE: &str = "/usr/lib/KPassword/bridge/kpassword_mcp.py";
const MAIOR_BUFFER: usize = 3 * 4 * 1024 * 1024;
const MAIOR_CORPO: usize = 1024 * 1024 - 2048;

/// `ERRORS`: os únicos códigos do conector que saem do transporte com a própria mensagem.
const ERROS: [(&str, &str); 14] = [
    (
        "bridge_inactive",
        "Ative a sessão do Secrets Bridge no KPassword.",
    ),
    (
        "session_expired",
        "A sessão do KPassword expirou. Ative a ponte novamente.",
    ),
    ("user_denied", "A chamada foi recusada no KPassword."),
    (
        "approval_expired",
        "A autorização no KPassword expirou. Tente novamente.",
    ),
    (
        "permission_revoked",
        "A autorização foi revogada no KPassword.",
    ),
    (
        "key_not_found",
        "A credencial não está disponível na ponte. Confira o ID e a sessão do KPassword.",
    ),
    (
        "credential_ambiguous",
        "Há mais de uma credencial desse provedor no cofre. Informe o ID UUID da credencial nas preferências.",
    ),
    (
        "quota_exceeded",
        "O limite de chamadas do KPassword foi atingido. Aguarde antes de tentar novamente.",
    ),
    (
        "bridge_busy",
        "O KPassword está aguardando outra autorização. Tente novamente depois.",
    ),
    (
        "provider_unavailable",
        "O KPassword não conseguiu conectar ao provedor.",
    ),
    (
        "provider_http_error",
        "O provedor recusou a chamada. Confira modelo, credencial e cota no KPassword.",
    ),
    (
        "unsupported_operation",
        "A credencial do KPassword não é compatível com esta operação.",
    ),
    (
        "endpoint_unsafe",
        "O conector do KPassword não passou na verificação de permissões.",
    ),
    (
        "vault_changed",
        "O cofre foi alterado. Reative a sessão do KPassword.",
    ),
];

fn mensagem(codigo: &str) -> Option<&'static str> {
    ERROS.iter().find(|(c, _)| *c == codigo).map(|(_, m)| *m)
}

/// Os nomes da chave no cofre (na ordem de tentativa) e a operação de cada provedor do catálogo.
fn catalogo(provedor: &str) -> Option<(&'static [&'static str], &'static str)> {
    Some(match provedor {
        "deepseek" => (&["DEEPSEEK_API_KEY"], "chat"),
        "mimo" => (&["MIMO_API_KEY", "XIAOMI_API_KEY"], "chat"),
        "openai" => (&["OPENAI_API_KEY"], "chat"),
        "anthropic" => (&["ANTHROPIC_API_KEY"], "messages"),
        "zai" => (&["ZAI_API_KEY", "ZHIPU_API_KEY", "GLM_API_KEY"], "chat"),
        _ => return None,
    })
}

fn indisponivel() -> ErroTraducao {
    ErroTraducao::novo(
        "bridge_unavailable",
        "A sessão do KPassword está indisponível. Ative a ponte e tente novamente.",
        503,
    )
}

fn invalida() -> ErroTraducao {
    ErroTraducao::novo(
        "invalid_response",
        "O KPassword retornou uma resposta inválida.",
        502,
    )
}

fn trava<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Config {
    pub python: PathBuf,
    pub ajudante: PathBuf,
    pub prazo: Duration,
    pub inspecionar: fn() -> Value,
}

pub struct Ponte {
    config: Config,
    cliente: Arc<Mutex<Option<Arc<Sessao>>>>,
}

static PONTE: LazyLock<Ponte> = LazyLock::new(|| {
    Ponte::nova(Config {
        python: PYTHON.into(),
        ajudante: AJUDANTE.into(),
        prazo: Duration::from_secs(165),
        inspecionar: crate::kpassword::inspecionar,
    })
});

/// `requestThroughBridge` com a sessão do app.
pub fn pedir(perfil: &Perfil, corpo: &Value) -> Result<Value, ErroTraducao> {
    PONTE.pedir(perfil, corpo)
}

/// `closeBridge`: a configuração mudou; a próxima chamada abre outra sessão.
pub fn fechar() {
    // A trava da vaga sai antes do `fechar`, que a pega de novo.
    let sessao = trava(&PONTE.cliente).clone();
    if let Some(s) = sessao {
        s.fechar(indisponivel());
    }
}

impl Ponte {
    pub fn nova(config: Config) -> Self {
        Self {
            config,
            cliente: Arc::new(Mutex::new(None)),
        }
    }

    pub fn pedir(&self, perfil: &Perfil, corpo: &Value) -> Result<Value, ErroTraducao> {
        let estado = (self.config.inspecionar)();
        if estado["available"] != Value::Bool(true) {
            let texto = estado["message"].as_str().unwrap_or_default();
            return Err(ErroTraducao::novo("bridge_unavailable", texto, 503));
        }
        // `Buffer.byteLength(JSON.stringify(body))`: o JSON igual ao do JS, contado em bytes UTF-8.
        if json_js(corpo).len() > MAIOR_CORPO {
            return Err(ErroTraducao::novo(
                "request_too_large",
                "A cena ultrapassa o limite de envio do KPassword.",
                400,
            ));
        }
        let sessao = {
            let mut vaga = trava(&self.cliente);
            match &*vaga {
                Some(s) => s.clone(),
                None => {
                    let s = Sessao::abrir(&self.config, self.cliente.clone())?;
                    *vaga = Some(s.clone());
                    s
                }
            }
        };
        sessao.chamar(perfil, corpo)
    }
}

type Resposta = Result<Value, ErroTraducao>;

struct Pendentes {
    fechada: bool,
    mapa: HashMap<u64, Sender<Resposta>>,
}

/// `BridgeClient`: um conector aberto, com os pedidos esperando resposta.
struct Sessao {
    estado: Mutex<Pendentes>,
    entrada: Mutex<Option<ChildStdin>>,
    filho: Mutex<Child>,
    proximo: AtomicU64,
    pronta: Mutex<Option<Result<(), ErroTraducao>>>,
    vaga: Arc<Mutex<Option<Arc<Sessao>>>>,
    prazo: Duration,
}

impl Sessao {
    fn abrir(
        config: &Config,
        vaga: Arc<Mutex<Option<Arc<Sessao>>>>,
    ) -> Result<Arc<Self>, ErroTraducao> {
        let mut filho = Command::new(&config.python)
            .arg("-I")
            .arg(&config.ajudante)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Nunca registrar diagnósticos nem conteúdo do provedor.
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| indisponivel())?;
        let (entrada, saida) = (filho.stdin.take(), filho.stdout.take());
        let sessao = Arc::new(Self {
            estado: Mutex::new(Pendentes {
                fechada: false,
                mapa: HashMap::new(),
            }),
            entrada: Mutex::new(entrada),
            filho: Mutex::new(filho),
            proximo: AtomicU64::new(0),
            pronta: Mutex::new(None),
            vaga,
            prazo: config.prazo,
        });
        let Some(mut saida) = saida else {
            sessao.fechar(indisponivel());
            return Err(indisponivel());
        };
        let leitor = sessao.clone();
        std::thread::spawn(move || {
            let mut buffer = Vec::new();
            let mut bloco = vec![0; 64 * 1024];
            loop {
                match saida.read(&mut bloco) {
                    Ok(n) if n > 0 => buffer.extend_from_slice(&bloco[..n]),
                    _ => break,
                }
                if buffer.len() > MAIOR_BUFFER {
                    break;
                }
                while let Some(fim) = buffer.iter().position(|&b| b == b'\n') {
                    let linha: Vec<u8> = buffer.drain(..=fim).collect();
                    if !leitor.receber(&linha[..fim]) {
                        leitor.fechar(indisponivel());
                        return;
                    }
                }
            }
            // Fim da saída (o conector saiu) ou buffer grande demais: `close()`.
            leitor.fechar(indisponivel());
        });
        Ok(sessao)
    }

    /// Uma linha do conector; `false` fecha a sessão (JSON quebrado, `null`).
    fn receber(&self, linha: &[u8]) -> bool {
        let Ok(resposta) = serde_json::from_str::<Value>(&String::from_utf8_lossy(linha)) else {
            return false;
        };
        if resposta.is_null() {
            return false;
        }
        let Some(id) = resposta
            .get("id")
            .and_then(Value::as_f64)
            .filter(|n| n.fract() == 0.0 && *n >= 1.0)
            .map(|n| n as u64)
        else {
            return true;
        };
        let Some(tx) = trava(&self.estado).mapa.remove(&id) else {
            return true;
        };
        if verdadeiro(resposta.get("error")) {
            // Fecha antes de responder: quem chamar em seguida já abre outra sessão, como no JS.
            self.fechar(indisponivel());
            let _ = tx.send(Err(ErroTraducao::novo(
                "bridge_unavailable",
                "A sessão do KPassword foi interrompida. Reative a ponte e tente novamente.",
                503,
            )));
            return false;
        }
        let _ = tx.send(Ok(resposta));
        true
    }

    fn escrever(&self, linha: &Value) -> bool {
        let mut e = trava(&self.entrada);
        let ok = e
            .as_mut()
            .is_some_and(|e| writeln!(e, "{linha}").and_then(|_| e.flush()).is_ok());
        drop(e);
        if !ok {
            self.fechar(indisponivel());
        }
        ok
    }

    fn rpc(&self, metodo: &str, params: Value) -> Resposta {
        let (tx, rx) = mpsc::channel();
        let id = {
            let mut e = trava(&self.estado);
            if e.fechada {
                return Err(ErroTraducao::novo(
                    "bridge_unavailable",
                    mensagem("bridge_inactive").unwrap_or_default(),
                    503,
                ));
            }
            let id = self.proximo.fetch_add(1, Ordering::Relaxed) + 1;
            e.mapa.insert(id, tx);
            id
        };
        self.escrever(&json!({"jsonrpc": "2.0", "id": id, "method": metodo, "params": params}));
        match rx.recv_timeout(self.prazo) {
            Ok(r) => r,
            Err(RecvTimeoutError::Timeout) => {
                let demorou = ErroTraducao::novo(
                    "bridge_timeout",
                    "O KPassword não respondeu a tempo. Confira a autorização no cofre.",
                    504,
                );
                self.fechar(demorou.clone());
                rx.try_recv().unwrap_or(Err(demorou))
            }
            Err(RecvTimeoutError::Disconnected) => Err(indisponivel()),
        }
    }

    /// `close(error)`: responde os pedidos pendentes com o erro, mata o conector e libera a vaga.
    fn fechar(&self, erro: ErroTraducao) {
        let pendentes = {
            let mut e = trava(&self.estado);
            if e.fechada {
                return;
            }
            e.fechada = true;
            std::mem::take(&mut e.mapa)
        };
        for tx in pendentes.into_values() {
            let _ = tx.send(Err(erro.clone()));
        }
        // Mata antes de pegar a entrada: quem estiver preso escrevendo num cano cheio recebe
        // erro e solta a trava; na ordem inversa os dois ficariam presos para sempre.
        {
            let mut f = trava(&self.filho);
            let _ = f.kill();
            let _ = f.wait();
        }
        trava(&self.entrada).take();
        let mut vaga = trava(&self.vaga);
        if vaga.as_ref().is_some_and(|s| std::ptr::eq(&**s, self)) {
            *vaga = None;
        }
    }

    /// `ready`: o `initialize` roda uma vez; quem chega depois recebe o mesmo resultado.
    fn pronta(&self) -> Result<(), ErroTraducao> {
        let mut p = trava(&self.pronta);
        if p.is_none() {
            let r = self
                .rpc(
                    "initialize",
                    json!({
                        "protocolVersion": "2025-11-25",
                        "capabilities": {},
                        "clientInfo": {"name": "KOMA", "version": "1.0.6"},
                    }),
                )
                .and_then(|resposta| {
                    if resposta["result"]["serverInfo"]["name"] != "KPassword Secrets Bridge" {
                        return Err(ErroTraducao::novo(
                            "invalid_bridge",
                            "O conector não identificou o KPassword.",
                            503,
                        ));
                    }
                    self.escrever(
                        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                    );
                    Ok(())
                });
            if r.is_err() {
                self.fechar(indisponivel());
            }
            *p = Some(r);
        }
        p.clone().unwrap_or(Ok(()))
    }

    /// `call`: tenta os nomes da chave na ordem até um que exista no cofre.
    fn chamar(&self, perfil: &Perfil, corpo: &Value) -> Resposta {
        self.pronta()?;
        let (nomes, operacao) = catalogo(&perfil.provedor).ok_or_else(falhou)?;
        let mut resultado = Value::Null;
        for nome in nomes {
            let mut args = Map::new();
            args.insert("provider".into(), json!(nome));
            if !perfil.credencial.is_empty() {
                args.insert("credential_id".into(), json!(perfil.credencial));
            }
            args.insert("operation".into(), json!(operacao));
            args.insert("body".into(), corpo.clone());
            let resposta = self.rpc(
                "tools/call",
                json!({"name": "api_request", "arguments": args}),
            )?;
            resultado = resposta.get("result").cloned().unwrap_or(Value::Null);
            // Só outro nome quando nenhuma chave correspondeu; nunca repetir uma chamada
            // recusada ou já enviada ao provedor.
            let primeiro = resultado
                .get("content")
                .and_then(|c| c.get(0))
                .and_then(|p| p.get("text"));
            if !(verdadeiro(resultado.get("isError")) && primeiro == Some(&json!("key_not_found")))
            {
                break;
            }
        }
        // `content?.find(part => part.type === 'text')`: o que daria TypeError vira `falhou`.
        let texto = match resultado.get("content") {
            None | Some(Value::Null) => None,
            Some(Value::Array(partes)) => {
                let mut achado = None;
                for parte in partes {
                    if parte.is_null() {
                        return Err(falhou());
                    }
                    if parte.get("type").and_then(Value::as_str) == Some("text") {
                        achado = parte.get("text");
                        break;
                    }
                }
                achado
            }
            Some(_) => return Err(falhou()),
        };
        if verdadeiro(resultado.get("isError")) {
            // Só códigos conhecidos saem do transporte; nunca a resposta crua.
            let (codigo, msg) = texto
                .and_then(Value::as_str)
                .and_then(|t| mensagem(t).map(|m| (t, m)))
                .unwrap_or((
                    "provider_http_error",
                    mensagem("provider_http_error").unwrap_or_default(),
                ));
            return Err(ErroTraducao::novo(codigo, msg, 502));
        }
        let valor: Value = texto
            .and_then(Value::as_str)
            .and_then(|t| serde_json::from_str(t).ok())
            .ok_or_else(invalida)?;
        let status = valor.get("status").and_then(Value::as_f64);
        let certo = valor.get("ok") == Some(&Value::Bool(true))
            && status.is_some_and(|s| s.fract() == 0.0 && (200.0..300.0).contains(&s))
            && verdadeiro(valor.get("body"));
        if !certo {
            return Err(invalida());
        }
        Ok(valor["body"].clone())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::path::Path;

    /// Conector falso em Python: responde conforme `plano.json` e grava cada linha recebida em
    /// `log`. `respostas[nome]` é o `result` do `tools/call`, `"calar"` (não responde) ou
    /// `"erro"` (`reply.error`); nome ausente responde `key_not_found`.
    const FALSO: &str = r#"
import json, sys
pasta = sys.argv[0].rsplit('/', 1)[0]
plano = json.load(open(pasta + '/plano.json'))
def responder(r):
    sys.stdout.write(json.dumps(r) + '\n'); sys.stdout.flush()
while True:
    linha = sys.stdin.readline()
    if not linha: break
    m = json.loads(linha)
    with open(pasta + '/log', 'a') as f: f.write(json.dumps(m) + '\n')
    if 'id' not in m: continue
    metodo = m.get('method')
    if metodo == 'initialize':
        responder({'jsonrpc': '2.0', 'id': m['id'], 'result': {'serverInfo': {'name': plano.get('nome', 'KPassword Secrets Bridge')}}})
    elif metodo == 'tools/call':
        nome = m['params']['arguments']['provider']
        acao = plano['respostas'].get(nome, {'isError': True, 'content': [{'type': 'text', 'text': 'key_not_found'}]})
        if acao == 'calar': continue
        if acao == 'erro': responder({'jsonrpc': '2.0', 'id': m['id'], 'error': {'code': -1}}); continue
        responder({'jsonrpc': '2.0', 'id': 999, 'result': {}})
        responder({'jsonrpc': '2.0', 'id': m['id'], 'result': acao})
"#;

    struct Falso {
        pasta: PathBuf,
        ponte: Ponte,
    }

    impl Drop for Falso {
        fn drop(&mut self) {
            let sessao = trava(&self.ponte.cliente).clone();
            if let Some(s) = sessao {
                s.fechar(indisponivel());
            }
            let _ = std::fs::remove_dir_all(&self.pasta);
        }
    }

    fn disponivel() -> Value {
        json!({"available": true, "message": "ok"})
    }

    fn montar(nome: &str, plano: Value, prazo: Duration) -> Falso {
        let pasta = std::env::temp_dir().join(format!(
            "koma-cofre-falso-{nome}-{}-{}",
            std::process::id(),
            crate::banco::agora_ms()
        ));
        std::fs::create_dir_all(&pasta).unwrap();
        std::fs::write(pasta.join("conector.py"), FALSO).unwrap();
        std::fs::write(pasta.join("plano.json"), plano.to_string()).unwrap();
        let ponte = Ponte::nova(Config {
            python: PYTHON.into(),
            ajudante: pasta.join("conector.py"),
            prazo,
            inspecionar: disponivel,
        });
        Falso { pasta, ponte }
    }

    impl Falso {
        fn log(&self) -> Vec<Value> {
            std::fs::read_to_string(self.pasta.join("log"))
                .unwrap_or_default()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect()
        }
        fn chamadas(&self) -> Vec<Value> {
            self.log()
                .into_iter()
                .filter(|m| m["method"] == "tools/call")
                .map(|m| m["params"]["arguments"].clone())
                .collect()
        }
    }

    fn ok(corpo: Value) -> Value {
        let texto = json!({"ok": true, "status": 200, "body": corpo}).to_string();
        json!({"isError": false, "content": [{"type": "text", "text": texto}]})
    }

    fn perfil(provedor: &str, credencial: &str) -> Perfil {
        Perfil {
            provedor: provedor.into(),
            modelo: "m".into(),
            credencial: credencial.into(),
        }
    }

    const SEGUNDOS: Duration = Duration::from_secs(20);

    #[test]
    fn nomes_em_ordem_e_sessao_reaproveitada() {
        let f = montar(
            "ordem",
            json!({"respostas": {"XIAOMI_API_KEY": ok(json!({"choices": [1]}))}}),
            SEGUNDOS,
        );
        let corpo = json!({"model": "m", "temperature": 0.0});
        assert_eq!(
            f.ponte.pedir(&perfil("mimo", ""), &corpo).unwrap(),
            json!({"choices": [1]})
        );
        assert_eq!(
            f.chamadas(),
            vec![
                json!({"provider": "MIMO_API_KEY", "operation": "chat", "body": {"model": "m", "temperature": 0.0}}),
                json!({"provider": "XIAOMI_API_KEY", "operation": "chat", "body": {"model": "m", "temperature": 0.0}}),
            ]
        );
        let log = f.log();
        assert_eq!(log[0]["method"], "initialize");
        assert_eq!(log[0]["id"], 1);
        assert_eq!(
            log[0]["params"],
            json!({"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "KOMA", "version": "1.0.6"}})
        );
        assert_eq!(
            log[1],
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
        );
        // Mesma sessão: nenhum `initialize` novo; a credencial vai junto quando existe.
        let e = f
            .ponte
            .pedir(&perfil("anthropic", "uuid-1"), &corpo)
            .unwrap_err();
        assert_eq!((e.codigo.as_str(), e.status), ("key_not_found", 502));
        assert_eq!(
            f.chamadas()[2],
            json!({"provider": "ANTHROPIC_API_KEY", "credential_id": "uuid-1", "operation": "messages", "body": corpo})
        );
        assert_eq!(
            f.log()
                .iter()
                .filter(|m| m["method"] == "initialize")
                .count(),
            1
        );
        // Provedor fora do catálogo: só depois da sessão pronta, como na versão anterior do KOMA.
        assert_eq!(
            f.ponte.pedir(&perfil("x", ""), &corpo).unwrap_err().codigo,
            "provider_failed"
        );
    }

    #[test]
    fn erros_do_cofre() {
        let negado = json!({"isError": true, "content": [{"type": "text", "text": "user_denied"}]});
        let cru = json!({"isError": true, "content": [{"type": "image"}, {"type": "text", "text": "HTTP 500 {segredo}"}]});
        let f = montar(
            "erros",
            json!({"respostas": {
                "ZAI_API_KEY": negado,
                "DEEPSEEK_API_KEY": cru,
                "OPENAI_API_KEY": {"isError": false, "content": [{"type": "text", "text": "{\"ok\":true,\"status\":201.5,\"body\":{}}"}]},
            }}),
            SEGUNDOS,
        );
        let corpo = json!({});
        let e = f.ponte.pedir(&perfil("zai", ""), &corpo).unwrap_err();
        assert_eq!(
            e,
            ErroTraducao::novo("user_denied", "A chamada foi recusada no KPassword.", 502)
        );
        // Recusa não tenta o próximo nome.
        assert_eq!(f.chamadas().len(), 1);
        let e = f.ponte.pedir(&perfil("deepseek", ""), &corpo).unwrap_err();
        assert_eq!(e.codigo, "provider_http_error");
        assert_eq!(e.mensagem, mensagem("provider_http_error").unwrap());
        assert_eq!(
            f.ponte.pedir(&perfil("openai", ""), &corpo).unwrap_err(),
            invalida()
        );
    }

    #[test]
    fn respostas_invalidas() {
        for (n, resultado) in [
            json!({"isError": false, "content": [{"type": "text", "text": "{\"ok\":false,\"status\":200,\"body\":{}}"}]}),
            json!({"isError": false, "content": [{"type": "text", "text": "{\"ok\":true,\"status\":300,\"body\":{}}"}]}),
            json!({"isError": false, "content": [{"type": "text", "text": "{\"ok\":true,\"status\":200,\"body\":\"\"}"}]}),
            json!({"isError": false, "content": [{"type": "text", "text": "null"}]}),
            json!({"isError": false, "content": [{"type": "text", "text": "não"}]}),
            json!({"isError": false, "content": []}),
            json!(null),
        ]
        .into_iter()
        .enumerate()
        {
            let f = montar(&format!("inv{n}"), json!({"respostas": {"OPENAI_API_KEY": resultado}}), SEGUNDOS);
            assert_eq!(f.ponte.pedir(&perfil("openai", ""), &json!({})).unwrap_err(), invalida(), "{n}");
        }
        let f = montar(
            "inv-tipo",
            json!({"respostas": {"OPENAI_API_KEY": {"content": "x"}}}),
            SEGUNDOS,
        );
        assert_eq!(
            f.ponte
                .pedir(&perfil("openai", ""), &json!({}))
                .unwrap_err()
                .codigo,
            "provider_failed"
        );
    }

    #[test]
    fn sessao_interrompida_e_prazo() {
        let f = montar(
            "erro",
            json!({"respostas": {"OPENAI_API_KEY": "erro", "DEEPSEEK_API_KEY": "calar"}}),
            Duration::from_millis(500),
        );
        let e = f
            .ponte
            .pedir(&perfil("openai", ""), &json!({}))
            .unwrap_err();
        assert_eq!(
            e,
            ErroTraducao::novo(
                "bridge_unavailable",
                "A sessão do KPassword foi interrompida. Reative a ponte e tente novamente.",
                503
            )
        );
        // A sessão fechou: a próxima abre outra (segundo `initialize`) e espera até o prazo.
        let e = f
            .ponte
            .pedir(&perfil("deepseek", ""), &json!({}))
            .unwrap_err();
        assert_eq!((e.codigo.as_str(), e.status), ("bridge_timeout", 504));
        assert_eq!(
            f.log()
                .iter()
                .filter(|m| m["method"] == "initialize")
                .count(),
            2
        );
        assert!(trava(&f.ponte.cliente).is_none());
    }

    #[test]
    fn antes_de_abrir() {
        let f = montar("antes", json!({"respostas": {}}), SEGUNDOS);
        let grande = json!({"texto": "x".repeat(MAIOR_CORPO)});
        let e = f.ponte.pedir(&perfil("openai", ""), &grande).unwrap_err();
        assert_eq!((e.codigo.as_str(), e.status), ("request_too_large", 400));
        // No limite exato ainda passa da guarda (e o conector responde `key_not_found`).
        let justo = json!({"t": "x".repeat(MAIOR_CORPO - 8)});
        assert_eq!(json_js(&justo).len(), MAIOR_CORPO);
        assert_eq!(
            f.ponte
                .pedir(&perfil("openai", ""), &justo)
                .unwrap_err()
                .codigo,
            "key_not_found"
        );
        let sem = Ponte::nova(Config {
            python: PYTHON.into(),
            ajudante: "/nao/existe.py".into(),
            prazo: SEGUNDOS,
            inspecionar: || json!({"available": false, "message": "Abra o KPassword."}),
        });
        let e = sem.pedir(&perfil("openai", ""), &json!({})).unwrap_err();
        assert_eq!(
            e,
            ErroTraducao::novo("bridge_unavailable", "Abra o KPassword.", 503)
        );
        let quebrado = Ponte::nova(Config {
            python: Path::new("/nao/existe/python3").into(),
            ajudante: "/nao/existe.py".into(),
            prazo: SEGUNDOS,
            inspecionar: disponivel,
        });
        assert_eq!(
            quebrado
                .pedir(&perfil("openai", ""), &json!({}))
                .unwrap_err(),
            indisponivel()
        );
        let estranho = montar("nome", json!({"nome": "Outro", "respostas": {}}), SEGUNDOS);
        let e = estranho
            .ponte
            .pedir(&perfil("openai", ""), &json!({}))
            .unwrap_err();
        assert_eq!((e.codigo.as_str(), e.status), ("invalid_bridge", 503));
    }
}
