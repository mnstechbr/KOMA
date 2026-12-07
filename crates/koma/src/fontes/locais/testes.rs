use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Carregado, Rede, carregar_com};
use crate::fontes::rede::{Corpo, Opcoes};
use crate::fontes::{Agregador, Cancelar, Codigo, ErroFonte, Ordem, Resultado};

const FONTES: &str = include_str!("../testes/locais/fontes-locais.mjs");
const SERIE: &str = "https://leitor-dois.example/series/01J76XYC8VQ0000000000000AA/Solo-Leveling";
const LENTO: &str = "https://lento.test/";

/// Respostas de arquivo; `LENTO` só termina quando a chamada é cancelada.
#[derive(Default)]
struct RedeFalsa {
    paginas: Vec<(String, String)>,
    pedidos: Mutex<Vec<(String, Opcoes)>>,
}

impl RedeFalsa {
    fn com(paginas: &[(&str, &str)]) -> Arc<Self> {
        let paginas = paginas
            .iter()
            .map(|(u, c)| (u.to_string(), c.to_string()))
            .collect();
        Arc::new(Self {
            paginas,
            ..Self::default()
        })
    }
}

impl Rede for RedeFalsa {
    fn bytes(
        &self,
        url: &str,
        _imagem: bool,
        cancelar: &Cancelar,
        opcoes: &Opcoes,
    ) -> Resultado<Corpo> {
        self.pedidos
            .lock()
            .unwrap()
            .push((url.to_string(), opcoes.clone()));
        if url == LENTO {
            while !cancelar.cancelado() {
                thread::sleep(Duration::from_millis(10));
            }
            return Err(ErroFonte::pausado());
        }
        match self.paginas.iter().find(|(u, _)| u == url) {
            Some((_, corpo)) => Ok(Corpo {
                bytes: corpo.clone().into_bytes(),
                mime: "text/html".into(),
            }),
            None => Err(ErroFonte::retentavel(format!("sem resposta para {url}"))),
        }
    }
    fn conferida(&self, url: &str) -> Resultado<String> {
        match url::Url::parse(url) {
            Ok(u) if u.scheme() == "https" => Ok(u.to_string()),
            _ => Err(ErroFonte::destino_bloqueado()),
        }
    }
}

/// Uma pasta temporária com os arquivos dados, apagada no fim.
struct Pasta(PathBuf);

impl Pasta {
    fn nova(arquivos: &[(&str, &str)]) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("koma-locais-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (nome, codigo) in arquivos {
            std::fs::write(dir.join(nome), codigo).unwrap();
        }
        Self(dir)
    }
}

impl Drop for Pasta {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn carregar(arquivos: &[(&str, &str)], rede: Arc<RedeFalsa>) -> Vec<Carregado> {
    let pasta = Pasta::nova(arquivos);
    carregar_com(&pasta.0, rede)
}

/// Um conector só, com `search` que devolve o que `corpo` calcula (com `kit` à mão).
fn conector(corpo: &str) -> Arc<dyn Agregador> {
    let codigo = format!(
        "export default (kit) => ({{ connectors: [{{ id: 't', name: 'Teste', owns: () => true, \
         async search(q, signal) {{ {corpo} }} }}] }})"
    );
    let mut lista = carregar(&[("t.mjs", &codigo)], RedeFalsa::com(&[]));
    assert_eq!(lista.len(), 1);
    lista.remove(0).conectores.remove(0)
}

fn buscar(corpo: &str) -> Resultado<Vec<(String, String)>> {
    let c = conector(corpo);
    Ok(c.buscar("q", &Cancelar::novo())?
        .into_iter()
        .map(|a| (a.title, a.url))
        .collect())
}

/// O primeiro título de `search`, para conferir um valor do kit.
fn valor(expressao: &str) -> String {
    buscar(&format!(
        "return [{{ title: JSON.stringify({expressao}), url: '' }}]"
    ))
    .unwrap_or_else(|e| panic!("{expressao}: {e:?}"))
    .remove(0)
    .0
}

fn fontes(paginas: &[(&str, &str)]) -> (Carregado, Arc<RedeFalsa>) {
    let rede = RedeFalsa::com(paginas);
    let mut lista = carregar(&[("fontes-locais.mjs", FONTES)], rede.clone());
    assert_eq!(lista.len(), 1);
    (lista.remove(0), rede)
}

#[test]
fn carrega_o_arquivo_do_dono_com_conectores_e_hosts() {
    let (c, _) = fontes(&[]);
    assert_eq!(c.arquivo, "fontes-locais.mjs");
    let ids: Vec<_> = c
        .conectores
        .iter()
        .map(|c| (c.id().to_string(), c.nome().to_string()))
        .collect();
    assert_eq!(
        ids,
        [
            ("leitor-dois", "Leitor Dois"),
            ("leitor-tres", "Leitor Tres"),
            ("leitor-quatro", "Leitor Quatro")
        ]
        .map(|(a, b)| (a.to_string(), b.to_string()))
    );
    assert!(c.conectores.iter().all(|c| !c.oficial() && !c.tem_ficha()));
    assert!(c.conectores[0].ficha(SERIE, &Cancelar::novo()).is_none());
    let h = &c.hosts;
    assert_eq!(h.len(), 4);
    assert!((h[0].permite)("leitor-dois.example") && !(h[0].permite)("x.leitor-dois.example"));
    assert!(
        (h[1].permite)("hot-1.beta.leitor-dois.example")
            && !(h[1].permite)("beta.leitor-dois.example")
    );
    assert!(!(h[1].permite)("x.beta.leitor-dois.example.evil.com"));
    assert!((h[2].permite)("cdn.leitor-tres.example") && !(h[2].permite)("leitor-quatro.example"));
    assert!((h[3].permite)("img2.leitor-quatro.example"));
    let referers: Vec<_> = h.iter().map(|r| r.referer.clone().unwrap()).collect();
    assert_eq!(referers[1], "https://leitor-dois.example/");
    assert_eq!(referers[3], "https://www.leitor-quatro.example/");
}

#[test]
fn obra_e_possui_seguem_as_expressoes_do_conector() {
    let (c, _) = fontes(&[]);
    let [dois, tres, quatro] = [&c.conectores[0], &c.conectores[1], &c.conectores[2]];
    assert!(dois.obra(SERIE) && !dois.obra("https://leitor-dois.example/series/curto"));
    assert!(dois.possui("https://leitor-dois.example/chapters/01J76XYD000000000000000002"));
    assert!(
        tres.obra("https://leitor-tres.example/manga/2/one-piece")
            && !tres.possui("https://leitor-tres.example/manga/2/x")
    );
    assert!(quatro.possui("https://www.leitor-quatro.example/manga/abc_d/v01/c001.5/"));
    assert!(!quatro.obra("https://www.leitor-quatro.example/manga/abc/c001/"));
}

#[test]
fn capitulos_do_leitor_dois() {
    let lista = "https://leitor-dois.example/series/01J76XYC8VQ0000000000000AA/full-chapter-list"
        .to_string();
    let (c, rede) = fontes(&[(
        &lista,
        include_str!("../testes/locais/leitor-dois-lista.html"),
    )]);
    let caps = c.conectores[0]
        .capitulos(SERIE, &Cancelar::novo(), &HashSet::new())
        .unwrap();
    let base = "https://leitor-dois.example/chapters/01J76XYD0000000000000000";
    let resumo: Vec<_> = caps
        .iter()
        .map(|c| (c.source_id.as_str(), c.key.clone(), c.number.clone()))
        .collect();
    let id = |fim: &str| format!("{base}{fim}");
    assert_eq!(
        resumo
            .iter()
            .map(|(s, k, n)| (s.to_string(), k.clone(), n.clone()))
            .collect::<Vec<_>>(),
        vec![
            (id("01"), "chapter:1".into(), Some("1".into())),
            (id("1X"), "chapter:1.5".into(), Some("1.5".into())),
            (id("02"), "chapter:2".into(), Some("2".into())),
            (id("0S"), format!("special:{}", id("0S")), None),
        ]
    );
    assert_eq!(
        caps.iter().map(|c| c.position).collect::<Vec<_>>(),
        [0.0, 1.0, 2.0, 3.0]
    );
    assert!(
        caps.iter()
            .all(|c| c.ordem == Ordem::Padrao && c.language == "en" && c.page_count == 0)
    );
    assert_eq!(
        caps[0].json().to_string(),
        json!({"sourceId": id("01"), "key": "chapter:1", "number": "1", "volume": null, "title": "",
               "language": "en", "position": 0, "pageCount": 0})
        .to_string()
    );
    let pedidos = rede.pedidos.lock().unwrap();
    assert_eq!(pedidos[0].0, lista);
    assert_eq!(
        pedidos[0].1.cab,
        [("HX-Request".to_string(), "true".to_string())]
    );
    assert!(!pedidos[0].1.post && pedidos[0].1.form.is_none());
}

#[test]
fn paginas_do_leitor_dois_e_imagem_de_fora() {
    let capitulo = "https://leitor-dois.example/chapters/01J76XYD000000000000000002";
    let imagens =
        format!("{capitulo}/images?is_prev=False&current_page=1&reading_style=long_strip");
    let (c, _) = fontes(&[(
        &imagens,
        include_str!("../testes/locais/leitor-dois-imagens.html"),
    )]);
    let paginas = c.conectores[0]
        .paginas(capitulo, &Cancelar::novo())
        .unwrap_or_else(|e| panic!("{e:?}"));
    let nomes: Vec<_> = paginas
        .iter()
        .map(|p| (p.name.as_str(), p.url.as_str()))
        .collect();
    assert_eq!(
        nomes,
        [
            (
                "page-0001.png",
                "https://hot.beta.leitor-dois.example/manga/X/0001-001.png"
            ),
            (
                "page-0002.webp",
                "https://hot.beta.leitor-dois.example/manga/X/0001-002.webp"
            ),
        ]
    );
    let fora = r#"<img src="https://outro.com/a.png" alt="Page 1">"#;
    let (c, _) = fontes(&[(&imagens, fora)]);
    let erro = c.conectores[0]
        .paginas(capitulo, &Cancelar::novo())
        .unwrap_err();
    assert_eq!(
        erro.mensagem,
        "Leitor Dois retornou uma imagem de outro serviço."
    );
    assert_eq!(
        (erro.retentavel, erro.codigo),
        (false, Codigo::DestinoBloqueado)
    );
    let http = r#"<img src="http://hot.beta.leitor-dois.example/a.png" alt="Page 1">"#;
    let (c, _) = fontes(&[(&imagens, http)]);
    let erro = c.conectores[0]
        .paginas(capitulo, &Cancelar::novo())
        .unwrap_err();
    assert_eq!(erro, ErroFonte::destino_bloqueado());
    let (c, _) = fontes(&[(&imagens, "<p>nada</p>")]);
    let erro = c.conectores[0]
        .paginas(capitulo, &Cancelar::novo())
        .unwrap_err();
    assert_eq!(
        erro.mensagem,
        "Leitor Dois lista este capítulo, mas não disponibilizou as páginas."
    );
    assert_eq!(
        (erro.retentavel, erro.codigo),
        (true, Codigo::ConteudoIndisponivel)
    );
}

#[test]
fn paginas_do_leitor_quatro_uma_por_endereco() {
    let capitulo = "https://www.leitor-quatro.example/manga/abc_d/c001/";
    let (c, rede) = fontes(&[
        (
            capitulo,
            include_str!("../testes/locais/leitor-quatro-capitulo.html"),
        ),
        (
            "https://www.leitor-quatro.example/manga/abc_d/c001/2.html",
            include_str!("../testes/locais/leitor-quatro-pagina2.html"),
        ),
    ]);
    let paginas = c.conectores[2]
        .paginas(capitulo, &Cancelar::novo())
        .unwrap_or_else(|e| panic!("{e:?}"));
    let urls: Vec<_> = paginas
        .iter()
        .map(|p| (p.name.as_str(), p.url.as_str()))
        .collect();
    assert_eq!(
        urls,
        [
            (
                "page-0001.jpg",
                "https://img1.leitor-quatro.example/store/manga/1/01-001.jpg"
            ),
            (
                "page-0002.jpg",
                "https://img1.leitor-quatro.example/store/manga/1/01-002.jpg"
            ),
        ]
    );
    assert_eq!(rede.pedidos.lock().unwrap().len(), 2);
}

#[test]
fn buscas_do_leitor_dois_e_do_leitor_tres() {
    let url = "https://leitor-dois.example/search/data?text=solo%20lev%26&sort=Best%20Match&order=Descending&official=Any&display_mode=Minimal%20Display";
    let (c, _) = fontes(&[
        (url, include_str!("../testes/locais/leitor-dois-busca.html")),
        (
            "https://leitor-tres.example/search?q=one",
            include_str!("../testes/locais/leitor-tres-busca.html"),
        ),
    ]);
    let achados: Vec<_> = c.conectores[0]
        .buscar("solo lev&", &Cancelar::novo())
        .unwrap()
        .into_iter()
        .map(|a| (a.title, a.url))
        .collect();
    assert_eq!(
        achados,
        [
            ("Solo Leveling".to_string(), SERIE.to_string()),
            (
                "Solo Max-Level".to_string(),
                "https://leitor-dois.example/series/01J76XYC8VQ0000000000000BB".to_string()
            ),
        ]
    );
    let achados: Vec<_> = c.conectores[1]
        .buscar("one", &Cancelar::novo())
        .unwrap()
        .into_iter()
        .map(|a| a.title)
        .collect();
    assert_eq!(achados, ["One Piece", "ワンピース", "One Shot"]);
}

#[test]
fn erros_do_conector_chegam_como_na_versao_anterior() {
    let (c, rede) = fontes(&[]);
    let erro = c.conectores[0]
        .capitulos(
            "https://leitor-dois.example/x",
            &Cancelar::novo(),
            &HashSet::new(),
        )
        .unwrap_err();
    assert_eq!(
        erro,
        ErroFonte::novo("Link de obra inválido para Leitor Dois.")
    );
    // Erro de rede vira rejeição com a mensagem, o `retentavel` e o código da rede.
    let erro = c.conectores[1]
        .capitulos(
            "https://leitor-tres.example/manga/2/x",
            &Cancelar::novo(),
            &HashSet::new(),
        )
        .unwrap_err();
    assert_eq!(
        erro,
        ErroFonte::retentavel("sem resposta para https://leitor-tres.example/manga/2/x")
    );
    assert_eq!(rede.pedidos.lock().unwrap().len(), 1);
    // Um erro que não é `SourceError` vira a mensagem genérica de quem chama.
    let erro = buscar("null.x").unwrap_err();
    assert_eq!(erro, ErroFonte::novo("Falha na consulta ao Teste."));
    let erro = buscar("return 'texto'").unwrap_err();
    assert_eq!(erro, ErroFonte::novo("Falha na consulta ao Teste."));
    let erro = buscar("throw new kit.SourceError('Fora do ar.', true, 'content_unavailable')")
        .unwrap_err();
    assert_eq!(
        erro,
        ErroFonte::com("Fora do ar.", true, Codigo::ConteudoIndisponivel)
    );
    let erro = buscar("throw new kit.SourceError('Só a mensagem.')").unwrap_err();
    assert_eq!(erro, ErroFonte::novo("Só a mensagem."));
}

#[test]
fn ajudantes_do_kit() {
    assert_eq!(
        valor(
            "['Chapter 012.50', 'ep. 7', 'Capítulo 3', '#04', ' 5 ', 'Vol 2', 'x'].map(kit.chapterNumber)"
        ),
        r#"["12.50","7","3","4","5",null,null]"#
    );
    assert_eq!(
        valor("kit.chapter('u', null, 'T', 'pt')"),
        r#"{"sourceId":"u","key":"special:u","number":null,"volume":null,"title":"T","language":"pt","position":0,"pageCount":0}"#
    );
    // Um por sourceId: a posição do primeiro, o conteúdo do último; sem número vai por último.
    assert_eq!(
        valor(
            "kit.ordered([kit.chapter('a', '2', 'velho'), kit.chapter('s', null), kit.chapter('b', '1'), kit.chapter('a', '2', 'novo')], 'X').map((c) => [c.sourceId, c.title, c.position])"
        ),
        r#"[["b","",0],["a","novo",1],["s","",2]]"#
    );
    assert_eq!(
        buscar("kit.ordered([], 'Rótulo')").unwrap_err(),
        ErroFonte::retentavel("Rótulo não retornou o índice de capítulos.")
    );
    assert_eq!(
        valor(
            "kit.pageList(['https://a.com/1.JPEG?x', 'https://a.com/2.avif', 'https://a.com/3'], 'X').map((p) => p.name)"
        ),
        r#"["page-0001.jpeg","page-0002.avif","page-0003.jpg"]"#
    );
    assert_eq!(
        buscar("kit.pageList(['https://a.com/1', 'https://a.com/1'], 'X')").unwrap_err(),
        ErroFonte::retentavel("X retornou páginas repetidas.")
    );
    assert_eq!(
        buscar("kit.pageList(Array.from({ length: 2001 }, (_, i) => 'https://a.com/' + i), 'X')")
            .unwrap_err(),
        ErroFonte::com(
            "X lista este capítulo, mas não disponibilizou as páginas.",
            true,
            Codigo::ConteudoIndisponivel
        )
    );
    assert_eq!(
        valor(
            "kit.allowedImage(' /img/1.png ', 'https://a.com/cap/1', (host) => host === 'a.com', 'X')"
        ),
        r#""https://a.com/img/1.png""#
    );
    let doc = "kit.dom.parseDocument('<p class=\" a  b \">oi<br> <b>tudo</b>\\n bem</p>')";
    assert_eq!(
        valor(&format!(
            "[kit.text({doc}), kit.hasClass({doc}.children[0], 'b'), kit.text(null)]"
        )),
        r#"["oi tudo bem",true,""]"#
    );
    assert_eq!(
        valor(&format!(
            "kit.dom.DomUtils.getOuterHTML(kit.dom.DomUtils.findOne((n) => n.name === 'b', {doc}.children))"
        )),
        r#""<b>tudo</b>""#
    );
}

#[test]
fn url_console_e_bytes() {
    assert_eq!(
        valor(
            "(({ href, origin, protocol, host, hostname, port, pathname, search, hash }) => [href, origin, protocol, host, hostname, port, pathname, search, hash])(new URL('../x y?a=1#h', 'https://a.com:8443/b/c/d'))"
        ),
        r##"["https://a.com:8443/b/x%20y?a=1#h","https://a.com:8443","https:","a.com:8443","a.com","8443","/b/x%20y","?a=1","#h"]"##
    );
    assert_eq!(
        valor("[String(new URL('HTTPS://A.com')), new URL('https://a.com:443/').port]"),
        r#"["https://a.com/",""]"#
    );
    assert_eq!(
        valor(
            "(() => { try { new URL('/sem-base') } catch (e) { return e instanceof TypeError } })()"
        ),
        "true"
    );
    assert_eq!(
        valor("(console.log('teste', { a: 1 }), typeof console.error)"),
        r#""function""#
    );
    assert_eq!(
        valor("[typeof encodeURIComponent, typeof atob, typeof __koma]"),
        r#"["function","function","undefined"]"#
    );
}

#[test]
fn sourcebytes_manda_metodo_formulario_e_cabecalhos() {
    let rede = RedeFalsa::com(&[("https://a.com/p", "ação")]);
    let codigo = "export default (kit) => ({ connectors: [{ id: 't', name: 'T', owns: () => true, async search(q, signal) {
        const { bytes, mime } = await kit.sourceBytes('https://a.com/p', false, signal, 0, { method: 'POST', form: { a: 1, b: 'c d' }, headers: { 'X-A': 'v' } })
        return [{ title: bytes.toString('utf8') + ' ' + mime + ' ' + (bytes instanceof Uint8Array) + ' ' + bytes.length, url: '' }]
    } }] })";
    let c = carregar(&[("t.mjs", codigo)], rede.clone())
        .remove(0)
        .conectores
        .remove(0);
    assert_eq!(
        c.buscar("q", &Cancelar::novo()).unwrap()[0].title,
        "ação text/html true 6"
    );
    let pedidos = rede.pedidos.lock().unwrap();
    let opcoes = &pedidos[0].1;
    assert!(opcoes.post);
    assert_eq!(
        opcoes.form,
        Some(vec![("a".into(), "1".into()), ("b".into(), "c d".into())])
    );
    assert_eq!(opcoes.cab, [("X-A".to_string(), "v".to_string())]);
}

#[test]
fn arquivos_quebrados_sao_pulados_como_antes() {
    let rede = RedeFalsa::com(&[]);
    let lista = carregar(
        &[
            ("a-sintaxe.mjs", "export default (kit => {"),
            ("b-lanca.mjs", "throw new Error('na importação')"),
            (
                "c-padrao-lanca.mjs",
                "export default () => { throw 'texto' }",
            ),
            (
                "d-campos.mjs",
                "export default () => ({ connectors: [{ id: 1, owns() {} }, { id: 'sem-owns' }, null, { id: 'ok', owns: () => 1 }] })",
            ),
            (
                "e-hosts.mjs",
                "export default () => ({ hosts: [{ match: ['h.com'], referer: 5 }, null, { match: ['x.com'] }], connectors: [{ id: 'nunca', owns() {} }] })",
            ),
            ("f-vazio.mjs", "export const nada = 1"),
            (
                "g-assincrono.mjs",
                "export default async () => { await null; return { connectors: [{ id: 'async', name: 'A', owns() {}, about() {} }] } }",
            ),
            (
                "h-sem-nome.mjs",
                "export default () => ({ connectors: [{ id: 'sem-nome', owns() {} }] })",
            ),
            ("leia-me.txt", "nada"),
        ],
        rede,
    );
    let resumo: Vec<_> = lista
        .iter()
        .map(|c| {
            (
                c.arquivo.as_str(),
                c.conectores
                    .iter()
                    .map(|c| c.id().to_string())
                    .collect::<Vec<_>>(),
                c.hosts.len(),
            )
        })
        .collect();
    assert_eq!(
        resumo,
        [
            ("d-campos.mjs", vec!["ok".to_string()], 0),
            ("e-hosts.mjs", vec![], 1),
            ("g-assincrono.mjs", vec!["async".to_string()], 0),
            ("h-sem-nome.mjs", vec!["sem-nome".to_string()], 0),
        ]
    );
    let e = &lista[1].hosts[0];
    assert!((e.permite)("h.com") && e.referer.is_none());
    assert!(lista[2].conectores[0].tem_ficha());
    assert_eq!(lista[3].conectores[0].nome(), "undefined");
}

#[test]
fn testar_que_lanca_da_falso_e_ficha_volta_o_objeto() {
    let codigo = "export default () => ({ hosts: [{ match: 'imagens.a.com.br' }, { match: /^x\\.com$/i }], connectors: [{ id: 't', name: 'T',
        work: () => { throw new Error('x') }, owns: (id) => id.length,
        async about(url) { return { titulo: url, b: [1, 2.5], a: null } } }] })";
    let c = carregar(&[("t.mjs", codigo)], RedeFalsa::com(&[])).remove(0);
    assert!(
        !c.conectores[0].obra("u") && c.conectores[0].possui("u") && !c.conectores[0].possui("")
    );
    let ficha = c.conectores[0]
        .ficha("https://a.com", &Cancelar::novo())
        .unwrap()
        .unwrap();
    assert_eq!(
        ficha.to_string(),
        r#"{"titulo":"https://a.com","b":[1,2.5],"a":null}"#
    );
    assert!((c.hosts[0].permite)("a.com") && !(c.hosts[0].permite)("b.com"));
    assert!((c.hosts[1].permite)("X.COM") && !(c.hosts[1].permite)("y.x.com"));
}

#[test]
fn ordem_das_chaves_do_capitulo_vem_do_conector() {
    let c = carregar(
        &[("t.mjs", "export default () => ({ connectors: [{ id: 't', owns() {}, chapters: (url, signal, conhecidos) => [
            { sourceId: 'a', key: 'k', title: 'T', number: 3, volume: '1', language: 'pt', position: 1.5, pageCount: 4, extra: conhecidos.has('x') }] }] })")],
        RedeFalsa::com(&[]),
    )
    .remove(0);
    let conhecidos = HashSet::from(["x".to_string()]);
    let cap = c.conectores[0]
        .capitulos("u", &Cancelar::novo(), &conhecidos)
        .unwrap()
        .remove(0);
    assert_eq!(cap.ordem, Ordem::Kit);
    assert_eq!(
        (
            cap.number.as_deref(),
            cap.volume.as_deref(),
            cap.position,
            cap.page_count
        ),
        (Some("3"), Some("1"), 1.5, 4)
    );
}

#[test]
fn cancelar_devolve_pausado_e_para_a_rede() {
    let rede = RedeFalsa::com(&[]);
    let codigo = format!(
        "export default (kit) => ({{ connectors: [{{ id: 't', name: 'T', owns() {{}},
            search: (q, signal) => kit.html('{LENTO}', signal), work: () => true }}] }})"
    );
    let c = carregar(&[("t.mjs", &codigo)], rede.clone())
        .remove(0)
        .conectores
        .remove(0);
    let cancelar = Cancelar::novo();
    let fio = {
        let (c, cancelar) = (c.clone(), cancelar.clone());
        thread::spawn(move || c.buscar("q", &cancelar))
    };
    thread::sleep(Duration::from_millis(200));
    // Enquanto a busca espera a rede, o fio do arquivo continua atendendo.
    assert!(c.obra("u"));
    cancelar.cancelar();
    let inicio = Instant::now();
    assert_eq!(fio.join().unwrap().unwrap_err().codigo, Codigo::Pausado);
    assert!(inicio.elapsed() < Duration::from_secs(2));
    assert_eq!(
        c.buscar("q", &cancelar).unwrap_err().codigo,
        Codigo::Pausado
    );
}

#[test]
fn laco_sem_fim_e_interrompido() {
    let codigo = "let vezes = 0
        export default () => ({ connectors: [{ id: 't', name: 'T', owns() {}, async search() { if (vezes++ === 0) for (;;) {} return [] } }] })";
    let c = carregar(&[("t.mjs", codigo)], RedeFalsa::com(&[]))
        .remove(0)
        .conectores
        .remove(0);
    let inicio = Instant::now();
    let erro = c.buscar("q", &Cancelar::novo()).unwrap_err();
    assert_eq!(
        erro,
        ErroFonte::novo("O conector local demorou demais para responder.")
    );
    assert!(inicio.elapsed() < super::TRECHO + Duration::from_secs(5));
    // O conector continua de pé depois.
    assert!(c.buscar("q", &Cancelar::novo()).unwrap().is_empty());
    let parado = carregar(
        &[(
            "p.mjs",
            "for (;;) {}\nexport default () => ({ connectors: [{ id: 'p', owns() {} }] })",
        )],
        RedeFalsa::com(&[]),
    );
    assert!(parado.is_empty());
}

#[test]
fn memoria_tem_limite() {
    let c = conector(
        "if (q === 'muito') { const a = []; for (;;) a.push(new Array(1e6).fill(1)) } return [{ title: q, url: '' }]",
    );
    let erro = c.buscar("muito", &Cancelar::novo()).unwrap_err();
    assert_eq!(erro, ErroFonte::novo("Falha na consulta ao Teste."));
    // A memória volta e o mesmo conector segue respondendo.
    assert_eq!(
        c.buscar("depois", &Cancelar::novo()).unwrap()[0].title,
        "depois"
    );
}

#[test]
fn chamadas_ao_mesmo_tempo() {
    let c = conector("await null; return [{ title: q, url: '' }]");
    let fios: Vec<_> = (0..8)
        .map(|i| {
            let c = c.clone();
            thread::spawn(move || {
                c.buscar(&i.to_string(), &Cancelar::novo()).unwrap()[0]
                    .title
                    .clone()
            })
        })
        .collect();
    let titulos: Vec<_> = fios.into_iter().map(|f| f.join().unwrap()).collect();
    assert_eq!(titulos, (0..8).map(|i| i.to_string()).collect::<Vec<_>>());
}

#[test]
fn json_mantem_a_ordem() {
    let v: Value = serde_json::from_str(&valor("{ b: 1, a: 2 }")).unwrap();
    assert_eq!(v.to_string(), r#"{"b":1,"a":2}"#);
}
