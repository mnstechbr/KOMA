//! A biblioteca na nuvem ou no dispositivo externo (`lib/backend/storage/cloud.ts`): cada capítulo
//! pronto vira um `.cbz` com as páginas traduzidas na raiz, os originais em `originais.zip` e o mapa
//! `koma.json` para devolver cada arquivo ao lugar. O banco continua no computador.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use super::cbz::{self, Entrada};
use super::disco::{self, FALTANDO, com_sufixo};
use super::rclone::{self, Saida};
use super::{Ajustes, ler};
use crate::banco::{agora_ms, iso};

/// `Runner`: o rclone ou a cópia direta para o dispositivo.
pub type Executor<'a> = &'a dyn Fn(&Ajustes, &[String]) -> Saida;

/// `runStorage`: nuvem pelo rclone (10 min de prazo); dispositivo externo por cópia de arquivo.
pub fn executor_padrao(dados: &Path) -> impl Fn(&Ajustes, &[String]) -> Saida + use<> {
    let dados = dados.to_path_buf();
    move |a: &Ajustes, args: &[String]| {
        if a.provedor == "disk" {
            return disco::rodar(a, args);
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        rclone::rodar(&dados, &a.provedor, &args, Duration::from_secs(600))
    }
}

/// O erro de uma operação; `disco_ausente` é o `DiskMissingError`.
#[derive(Debug)]
pub struct Falha {
    pub mensagem: String,
    pub disco_ausente: bool,
    /// O nome do dispositivo ausente (`DiskMissingError.label`), vazio quando não tem.
    pub disco: String,
}

fn falha(m: &str) -> Falha {
    Falha {
        mensagem: m.into(),
        disco_ausente: false,
        disco: String::new(),
    }
}

/// `cloudFailure(result, settings)`.
fn falha_da_nuvem(r: &Saida, a: &Ajustes) -> Falha {
    if r.stderr == FALTANDO {
        let nome = if a.disco_nome.is_empty() {
            "externo"
        } else {
            &a.disco_nome
        };
        return Falha {
            mensagem: format!("O dispositivo {nome} não está conectado."),
            disco_ausente: true,
            disco: a.disco_nome.clone(),
        };
    }
    falha(erro_da_nuvem(r))
}

/// `cloudError(result)`.
fn erro_da_nuvem(r: &Saida) -> &'static str {
    if r.faltando {
        return "O rclone não está instalado neste computador.";
    }
    let texto = if r.stderr.is_empty() {
        &r.stdout
    } else {
        &r.stderr
    };
    match texto.as_str() {
        "read-only" => return "O dispositivo externo está protegido contra gravação.",
        "disk error" => return "Falha ao gravar no dispositivo externo.",
        _ => {}
    }
    let t = texto.to_lowercase();
    let tem = |l: &[&str]| l.iter().any(|x| t.contains(x));
    if tem(&["didn't find section in config file", "not found in config"]) {
        "A conta da nuvem não está conectada."
    } else if tem(&["quota", "insufficient"]) {
        "Sem espaço na nuvem."
    } else if tem(&[
        "token",
        "unauthorized",
        "unauthorised",
        "invalid_grant",
        "401",
    ]) {
        "O login da nuvem expirou. Conecte a conta de novo."
    } else if tem(&["no such host", "timeout", "connection"]) {
        "Sem conexão com a nuvem."
    } else {
        "A nuvem recusou o envio do capítulo."
    }
}

/// `ChapterInfo`.
pub struct Capitulo {
    pub id: i64,
    pub numero: Option<String>,
    pub titulo: String,
    pub idioma: String,
    pub secao: i64,
    pub obra: String,
}

fn info_capitulo(c: &Connection, id: i64) -> rusqlite::Result<Option<Capitulo>> {
    c.query_row(
        "SELECT c.id,c.number,c.title,c.language,c.section_id,w.title FROM work_chapters c JOIN works w ON w.id=c.work_id WHERE c.id=? AND c.section_id IS NOT NULL",
        [id],
        |r| {
            Ok(Capitulo {
                id: r.get(0)?,
                numero: r.get(1)?,
                titulo: r.get(2)?,
                idioma: r.get(3)?,
                secao: r.get(4)?,
                obra: r.get(5)?,
            })
        },
    )
    .optional()
}

/// `sectionDirectory(database, sectionId)`: a pasta `sections/<id>`, pela primeira imagem.
pub fn pasta_da_secao(c: &Connection, secao: i64) -> rusqlite::Result<Option<PathBuf>> {
    let original: Option<String> = c
        .query_row(
            "SELECT original_path FROM section_images WHERE section_id=? ORDER BY order_index LIMIT 1",
            [secao],
            |r| r.get(0),
        )
        .optional()?;
    Ok(original.map(|o| {
        let p = Path::new(&o);
        p.parent()
            .and_then(Path::parent)
            .unwrap_or(Path::new("."))
            .to_path_buf()
    }))
}

/// `listFiles(directory)`: todos os arquivos, menos os `.partial`.
fn listar_arquivos(pasta: &Path) -> Vec<PathBuf> {
    let Ok(lidas) = std::fs::read_dir(pasta) else {
        return Vec::new();
    };
    let mut lidas: Vec<_> = lidas.flatten().collect();
    lidas.sort_by_key(|e| e.file_name());
    let mut saida = Vec::new();
    for e in lidas {
        match e.file_type() {
            Ok(t) if t.is_dir() => saida.extend(listar_arquivos(&e.path())),
            Ok(t) if t.is_file() && !e.file_name().to_string_lossy().ends_with(".partial") => {
                saida.push(e.path())
            }
            _ => {}
        }
    }
    saida
}

/// `path.relative(base, alvo)` sobre caminhos já absolutos.
fn relativo(base: &Path, alvo: &Path) -> String {
    let (b, a) = (
        disco::normalizar(Path::new("/"), base),
        disco::normalizar(Path::new("/"), alvo),
    );
    let (bc, ac): (Vec<Component>, Vec<Component>) =
        (b.components().collect(), a.components().collect());
    let comum = bc.iter().zip(&ac).take_while(|(x, y)| x == y).count();
    let mut r = PathBuf::new();
    for _ in comum..bc.len() {
        r.push("..");
    }
    for c in &ac[comum..] {
        r.push(c);
    }
    r.to_string_lossy().into_owned()
}

/// A assinatura da pasta, o total de bytes e de arquivos (`localSignature`).
pub struct Assinatura {
    pub assinatura: String,
    pub bytes: u64,
    pub arquivos: usize,
}

/// `localSignature(directory)`: muda quando alguma página é refeita.
pub fn assinatura_local(pasta: &Path) -> Assinatura {
    // shortcut: ordena por bytes, não por `localeCompare`; dá o mesmo para os nomes que o KOMA grava
    // (`images/N.jpg`, `translated/N-x.jpg`); trocar se aparecerem nomes com acento ou maiúsculas.
    let mut arquivos: Vec<(String, u64)> = listar_arquivos(pasta)
        .iter()
        .map(|f| {
            (
                relativo(pasta, f),
                std::fs::metadata(f).map_or(0, |m| m.len()),
            )
        })
        .collect();
    arquivos.sort();
    let lista = Value::Array(arquivos.iter().map(|(n, t)| json!([n, t])).collect());
    Assinatura {
        assinatura: cbz::sha1_hex(crate::traducao::json_js::stringify(&lista).as_bytes()),
        bytes: arquivos.iter().map(|(_, t)| t).sum(),
        arquivos: arquivos.len(),
    }
}

/// `safe(value)`: um nome que serve em qualquer sistema de arquivos.
fn seguro(v: &str) -> String {
    let trocado: String = v
        .chars()
        .map(|c| {
            if "\\/:*?\"<>|".contains(c) || (c as u32) < 0x20 {
                '-'
            } else {
                c
            }
        })
        .collect();
    let s = crate::revisao::espacos(&trocado);
    let s = crate::revisao::fatiar(crate::traducao::json_js::trim(&s), 120).to_string();
    if s.is_empty() {
        "sem título".into()
    } else {
        s
    }
}

/// `remoteChapterPath(settings, chapter)`.
pub fn caminho_remoto(a: &Ajustes, cap: &Capitulo) -> String {
    let numero = match cap.numero.as_deref().filter(|n| !n.is_empty()) {
        Some(n) => format!(
            "Capítulo {}{n}",
            "0".repeat(4usize.saturating_sub(crate::traducao::json_js::tamanho(n)))
        ),
        None => format!("Capítulo #{}", cap.id),
    };
    let titulo = if !cap.titulo.is_empty() && Some(cap.titulo.as_str()) != cap.numero.as_deref() {
        format!(" - {}", seguro(&cap.titulo))
    } else {
        String::new()
    };
    format!(
        "{}/{}/{}.cbz",
        rclone::raiz_remota(a),
        seguro(&cap.obra),
        seguro(&format!("{numero}{titulo}"))
    )
}

/// O capítulo empacotado (`packChapter`).
pub struct Pacote {
    pub capitulo: Capitulo,
    pub entradas: Vec<Entrada>,
    pub assinatura: Assinatura,
}

/// `packChapter(database, chapterId)`.
pub fn empacotar(c: &Connection, id: i64) -> Result<Pacote, Falha> {
    let sem = || falha("Capítulo sem páginas locais.");
    let capitulo = info_capitulo(c, id).map_err(|_| sem())?.ok_or_else(sem)?;
    let pasta = pasta_da_secao(c, capitulo.secao)
        .map_err(|_| sem())?
        .ok_or_else(sem)?;
    let imagens: Vec<(String, Option<String>)> = c
        .prepare("SELECT original_path, translated_path FROM section_images WHERE section_id=? ORDER BY order_index")
        .and_then(|mut s| s.query_map([capitulo.secao], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .map_err(|_| sem())?;
    let mut paginas = Vec::new();
    let mut raiz = Vec::new();
    let mut usados = HashSet::new();
    for (i, (original, traduzida)) in imagens.into_iter().enumerate() {
        let origem = PathBuf::from(
            traduzida
                .filter(|t| !t.is_empty() && Path::new(t).exists())
                .unwrap_or(original),
        );
        let dados =
            std::fs::read(&origem).map_err(|_| falha("Há páginas faltando neste capítulo."))?;
        let extensao = origem.extension().map_or(".jpg".into(), |e| {
            format!(".{}", e.to_string_lossy().to_lowercase())
        });
        let nome = format!("{:04}{extensao}", i + 1);
        paginas.push(json!({ "name": nome, "file": relativo(&pasta, &origem) }));
        raiz.push(Entrada { nome, dados });
        usados.insert(disco::normalizar(Path::new("/"), &origem));
    }
    let resto: Vec<PathBuf> = listar_arquivos(&pasta)
        .into_iter()
        .filter(|f| !usados.contains(&disco::normalizar(Path::new("/"), f)))
        .collect();
    let mut originais = Vec::new();
    for f in &resto {
        let dados = std::fs::read(f).map_err(|_| falha("Há páginas faltando neste capítulo."))?;
        originais.push(Entrada {
            nome: relativo(&pasta, f),
            dados,
        });
    }
    let mapa = json!({
        "format": "koma-cbz/1",
        "work": capitulo.obra,
        "chapter": capitulo.numero,
        "title": capitulo.titulo,
        "language": capitulo.idioma,
        "pages": paginas,
        "files": originais.iter().map(|e| e.nome.clone()).collect::<Vec<_>>(),
    });
    raiz.push(Entrada {
        nome: "originais.zip".into(),
        dados: cbz::montar(&originais),
    });
    raiz.push(Entrada {
        nome: "koma.json".into(),
        dados: serde_json::to_vec_pretty(&mapa).unwrap_or_default(),
    });
    Ok(Pacote {
        capitulo,
        entradas: raiz,
        assinatura: assinatura_local(&pasta),
    })
}

/// `insideDirectory(directory, relative)`.
fn dentro_da_pasta(pasta: &Path, relativo: &str) -> Result<PathBuf, Falha> {
    let base = disco::normalizar(Path::new("/"), pasta);
    let alvo = disco::normalizar(&base, Path::new(relativo));
    if alvo == base || !alvo.starts_with(&base) {
        return Err(falha("Arquivo de capítulo com caminho inválido."));
    }
    Ok(alvo)
}

/// `unpackChapter(buffer, directory)`: devolve as páginas de um `.cbz` do KOMA à pasta do capítulo.
pub fn desempacotar(zip: &[u8], pasta: &Path) -> Result<(), Falha> {
    let mut entradas: HashMap<String, Vec<u8>> = cbz::ler(zip)
        .map_err(|e| falha(&e))?
        .into_iter()
        .map(|e| (e.nome, e.dados))
        .collect();
    let mapa: Value = entradas
        .get("koma.json")
        .and_then(|d| serde_json::from_slice(d).ok())
        .unwrap_or(Value::Null);
    if mapa["format"] != "koma-cbz/1" {
        return Err(falha("Este arquivo não foi criado pelo KOMA."));
    }
    let gravar = |relativo: &str, dados: &[u8]| -> Result<(), Falha> {
        let alvo = dentro_da_pasta(pasta, relativo)?;
        let erro = |_| falha("Não foi possível gravar as páginas do capítulo.");
        if let Some(pai) = alvo.parent() {
            std::fs::create_dir_all(pai).map_err(erro)?;
        }
        let parcial = com_sufixo(&alvo, ".partial");
        std::fs::write(&parcial, dados).map_err(erro)?;
        std::fs::rename(&parcial, &alvo).map_err(erro)
    };
    let texto = |v: &Value| crate::traducao::json_js::texto((!v.is_null()).then_some(v));
    for p in mapa["pages"].as_array().into_iter().flatten() {
        let dados = entradas
            .get(&texto(&p["name"]))
            .ok_or_else(|| falha("Página ausente no arquivo do capítulo."))?;
        gravar(&texto(&p["file"]), dados)?;
    }
    let pacote = entradas
        .remove("originais.zip")
        .unwrap_or_else(|| cbz::montar(&[]));
    let originais: HashMap<String, Vec<u8>> = cbz::ler(&pacote)
        .map_err(|e| falha(&e))?
        .into_iter()
        .map(|e| (e.nome, e.dados))
        .collect();
    for f in mapa["files"].as_array().into_iter().flatten() {
        let nome = texto(f);
        let dados = originais
            .get(&nome)
            .ok_or_else(|| falha("Original ausente no arquivo do capítulo."))?;
        gravar(&nome, dados)?;
    }
    Ok(())
}

/// `tempDir()`: `koma-cloud` na pasta temporária, só para o usuário.
fn pasta_temp() -> PathBuf {
    let p = std::env::temp_dir().join("koma-cloud");
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    let _ = b.create(&p);
    p
}

/// `remoteSize(settings, run, remote)`.
fn tamanho_remoto(a: &Ajustes, rodar: Executor, remoto: &str) -> Option<f64> {
    let r = rodar(a, &["lsjson".into(), remoto.into()]);
    if !r.ok {
        return None;
    }
    serde_json::from_str::<Value>(&r.stdout)
        .ok()?
        .get(0)?
        .get("Size")?
        .as_f64()
}

/// Apaga o arquivo temporário ao sair, como o `finally` da versão anterior do KOMA.
struct Temporario(PathBuf);
impl Drop for Temporario {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// `uploadChapter(database, settings, chapterId, run)`: devolve o caminho remoto e o tamanho.
pub fn enviar(
    c: &Connection,
    a: &Ajustes,
    id: i64,
    rodar: Executor,
) -> Result<(String, u64), Falha> {
    let pacote = empacotar(c, id)?;
    let remoto = caminho_remoto(a, &pacote.capitulo);
    let arquivo = Temporario(pasta_temp().join(format!("{id}-{}.cbz", agora_ms())));
    let local = arquivo.0.to_string_lossy().into_owned();
    let erro_local = |_| falha("Não foi possível preparar o arquivo do capítulo.");
    cbz::gravar(&arquivo.0, &pacote.entradas).map_err(erro_local)?;
    let tamanho = std::fs::metadata(&arquivo.0).map_err(erro_local)?.len();
    let r = rodar(a, &["copyto".into(), local.clone(), remoto.clone()]);
    if !r.ok {
        return Err(falha_da_nuvem(&r, a));
    }
    // Só conta como guardado depois de conferir o tamanho na nuvem.
    if tamanho_remoto(a, rodar, &remoto) != Some(tamanho as f64) {
        return Err(falha("A nuvem não confirmou o envio do capítulo."));
    }
    // No dispositivo externo dá para ler de volta: confere pelo hash.
    if a.provedor == "disk" {
        let conferido = rodar(a, &["sha1".into(), remoto.clone()]);
        if !conferido.ok {
            return Err(falha_da_nuvem(&conferido, a));
        }
        if Some(conferido.stdout) != disco::sha1_arquivo(&arquivo.0).ok() {
            return Err(falha(
                "A cópia no dispositivo externo não confere com o original.",
            ));
        }
    }
    c.execute(
        "INSERT INTO work_chapter_cloud (chapter_id,remote_path,signature,size_bytes,local_bytes,uploaded_at,evicted) VALUES (?,?,?,?,?,?,0)
         ON CONFLICT(chapter_id) DO UPDATE SET remote_path=excluded.remote_path,signature=excluded.signature,size_bytes=excluded.size_bytes,local_bytes=excluded.local_bytes,uploaded_at=excluded.uploaded_at,evicted=0",
        params![id, remoto, pacote.assinatura.assinatura, tamanho as i64, pacote.assinatura.bytes as i64, iso(agora_ms())],
    )
    .map_err(|_| falha("Não foi possível registrar o envio do capítulo."))?;
    Ok((remoto, tamanho))
}

// Uma restauração por capítulo: pedidos do mesmo capítulo esperam e acham `evicted=0`; outros
// capítulos não esperam uma cópia lenta.
static RESTAURANDO: Mutex<Option<HashMap<i64, Arc<Mutex<()>>>>> = Mutex::new(None);

fn vez_do_capitulo(id: i64) -> Arc<Mutex<()>> {
    let mut mapa = RESTAURANDO.lock().unwrap_or_else(|e| e.into_inner());
    let mapa = mapa.get_or_insert_with(HashMap::new);
    mapa.retain(|_, t| Arc::strong_count(t) > 1); // ninguém mais usando: sai
    Arc::clone(mapa.entry(id).or_default())
}

/// `ensureChapterLocal(database, chapterId, run)`: traz as páginas de volta antes de abrir o capítulo.
pub fn garantir_local(c: &Connection, id: i64, rodar: Executor) -> Result<(), Falha> {
    let trava = vez_do_capitulo(id);
    let _vez = trava.lock().unwrap_or_else(|e| e.into_inner());
    let linha: Option<(String, i64)> = c
        .query_row(
            "SELECT remote_path, evicted FROM work_chapter_cloud WHERE chapter_id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| falha("Capítulo não encontrado."))?;
    let Some((remoto, 1..)) = linha else {
        return Ok(());
    };
    let nao_achado = || falha("Capítulo não encontrado.");
    let cap = info_capitulo(c, id)
        .map_err(|_| nao_achado())?
        .ok_or_else(nao_achado)?;
    let pasta = pasta_da_secao(c, cap.secao)
        .map_err(|_| nao_achado())?
        .ok_or_else(nao_achado)?;
    let a = ler(c);
    let arquivo = Temporario(pasta_temp().join(format!("{id}-restore-{}.cbz", agora_ms())));
    let r = rodar(
        &a,
        &[
            "copyto".into(),
            remoto,
            arquivo.0.to_string_lossy().into_owned(),
        ],
    );
    if !r.ok {
        return Err(falha_da_nuvem(&r, &a));
    }
    let zip = std::fs::read(&arquivo.0).map_err(|_| falha("Arquivo de capítulo inválido."))?;
    desempacotar(&zip, &pasta)?;
    c.execute(
        "UPDATE work_chapter_cloud SET evicted=0, restored_at=? WHERE chapter_id=?",
        params![iso(agora_ms()), id],
    )
    .map_err(|_| falha("Não foi possível registrar o capítulo."))?;
    Ok(())
}

/// `chaptersToUpload(database, limit, recheckUploaded)`: prontos sem cópia ou com cópia velha.
pub fn capitulos_para_enviar(
    c: &Connection,
    limite: usize,
    reconferir: bool,
) -> rusqlite::Result<Vec<i64>> {
    let linhas: Vec<(i64, i64, Option<String>)> = c
        .prepare(
            "SELECT c.id, c.section_id, k.signature FROM work_chapters c LEFT JOIN work_chapter_cloud k ON k.chapter_id=c.id
             WHERE c.state='ready' AND c.section_id IS NOT NULL AND COALESCE(k.evicted,0)=0
             AND NOT EXISTS(SELECT 1 FROM work_pages p WHERE p.chapter_id=c.id AND (p.upgrade_pending=1 OR p.state NOT IN ('ready','review')))
             ORDER BY c.work_id, c.position",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let mut saida = Vec::new();
    for (id, secao, assinatura) in linhas {
        // Conferir os já enviados lê todos os arquivos: só de tempos em tempos.
        if assinatura.is_some() && !reconferir {
            continue;
        }
        let Some(pasta) = pasta_da_secao(c, secao)? else {
            continue;
        };
        if assinatura.as_deref() != Some(assinatura_local(&pasta).assinatura.as_str()) {
            saida.push(id);
        }
        if saida.len() >= limite {
            break;
        }
    }
    Ok(saida)
}

/// `RESTORED_HOURS`.
const HORAS_RESTAURADO: i64 = 48;

fn ids(c: &Connection, sql: &str, p: impl rusqlite::Params) -> rusqlite::Result<Vec<i64>> {
    c.prepare(sql)?.query_map(p, |r| r.get(0))?.collect()
}

/// `chaptersKeptLocal(database, keep, now)`: de cada obra, os N mais novos e os N seguintes ao
/// último lido, mais os abertos nas últimas 48 h.
pub fn mantidos_no_computador(
    c: &Connection,
    manter: i64,
    agora: i64,
) -> rusqlite::Result<HashSet<i64>> {
    let mut mantidos = HashSet::new();
    for obra in ids(c, "SELECT DISTINCT work_id FROM work_chapters", [])? {
        mantidos.extend(ids(
            c,
            "SELECT id FROM work_chapters WHERE work_id=? AND state IN ('ready','partial') ORDER BY position DESC LIMIT ?",
            params![obra, manter],
        )?);
        mantidos.extend(ids(
            c,
            "SELECT id FROM work_chapters WHERE work_id=? AND read_done=0 AND state IN ('ready','partial')
             AND position > COALESCE((SELECT MAX(position) FROM work_chapters WHERE work_id=? AND read_done=1), -1e18) ORDER BY position LIMIT ?",
            params![obra, obra, manter],
        )?);
    }
    let desde = iso(agora - HORAS_RESTAURADO * 3_600_000);
    mantidos.extend(ids(
        c,
        "SELECT chapter_id FROM work_chapter_cloud WHERE restored_at IS NOT NULL AND restored_at > ?",
        [desde],
    )?);
    Ok(mantidos)
}

fn apagar_paginas(pasta: &Path) {
    for f in listar_arquivos(pasta) {
        let _ = std::fs::remove_file(f);
    }
}

/// `evictToDisk`: tira do computador o que já está conferido no dispositivo e não precisa ficar.
fn descarregar_no_disco(c: &Connection, a: &Ajustes, rodar: Executor) -> Result<usize, Falha> {
    if disco::achar(a).is_none() {
        return Ok(0);
    }
    let banco = |_| falha("Falha ao ler a biblioteca.");
    let manter = mantidos_no_computador(c, a.manter, agora_ms()).map_err(banco)?;
    let linhas: Vec<(i64, i64, String, String, i64)> = c
        .prepare(
            "SELECT c.id, c.section_id, k.signature, k.remote_path, k.size_bytes FROM work_chapter_cloud k
             JOIN work_chapters c ON c.id=k.chapter_id WHERE k.evicted=0 AND c.state='ready' AND NOT EXISTS(SELECT 1 FROM work_pages p WHERE p.chapter_id=c.id AND p.upgrade_pending=1)
             ORDER BY c.work_id, c.position",
        )
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect())
        .map_err(banco)?;
    let mut tirados = 0;
    for (id, secao, assinatura, remoto, tamanho) in linhas {
        if manter.contains(&id) {
            continue;
        }
        let Some(pasta) = pasta_da_secao(c, secao).map_err(banco)? else {
            continue;
        };
        let local = assinatura_local(&pasta);
        if local.assinatura != assinatura {
            continue;
        }
        // A cópia precisa estar lá agora (alguém pode ter apagado a pasta no dispositivo).
        if tamanho_remoto(a, rodar, &remoto) != Some(tamanho as f64) {
            continue;
        }
        apagar_paginas(&pasta);
        c.execute(
            "UPDATE work_chapter_cloud SET evicted=1, local_bytes=?, restored_at=NULL WHERE chapter_id=?",
            params![local.bytes as i64, id],
        )
        .map_err(banco)?;
        tirados += 1;
    }
    Ok(tirados)
}

/// `restoreKeptFromDisk`: traz de volta os que passaram a ficar no computador.
fn restaurar_mantidos(c: &Connection, a: &Ajustes, rodar: Executor) -> Result<(), Falha> {
    let banco = |_| falha("Falha ao ler a biblioteca.");
    let manter = mantidos_no_computador(c, a.manter, agora_ms()).map_err(banco)?;
    let guardados = ids(
        c,
        "SELECT chapter_id FROM work_chapter_cloud WHERE evicted=1",
        [],
    )
    .map_err(banco)?;
    for id in guardados
        .into_iter()
        .filter(|id| manter.contains(id))
        .take(3)
    {
        garantir_local(c, id, rodar)?;
    }
    Ok(())
}

/// `evictChapters(database, settings)`: modo "só na nuvem", apaga as páginas já conferidas na
/// nuvem até caber no espaço escolhido.
pub fn liberar_espaco(c: &Connection, a: &Ajustes) -> rusqlite::Result<usize> {
    if a.modo != "cloud" || a.provedor == "local" || a.provedor == "disk" {
        return Ok(0);
    }
    let linhas: Vec<(i64, i64, String)> = c
        .prepare(
            "SELECT c.id, c.section_id, k.signature FROM work_chapter_cloud k
             JOIN work_chapters c ON c.id=k.chapter_id JOIN works w ON w.id=c.work_id
             WHERE k.evicted=0 AND c.state='ready' AND NOT EXISTS(SELECT 1 FROM work_pages p WHERE p.chapter_id=c.id AND p.upgrade_pending=1)
             ORDER BY c.read_done DESC, COALESCE(w.last_opened_at,'') ASC, c.position DESC",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    // Os próximos três não lidos de cada obra ficam sempre no computador.
    let mut manter = HashSet::new();
    for obra in ids(c, "SELECT DISTINCT work_id FROM work_chapters", [])? {
        manter.extend(ids(
            c,
            "SELECT id FROM work_chapters WHERE work_id=? AND read_done=0 AND state IN ('ready','partial') ORDER BY position LIMIT 3",
            [obra],
        )?);
    }
    let limite = a.cache_gb * 1024f64.powi(3);
    let mut medidos = Vec::new();
    for (id, secao, assinatura) in linhas {
        let pasta = pasta_da_secao(c, secao)?;
        let local = pasta.as_deref().map(assinatura_local);
        medidos.push((id, assinatura, pasta, local));
    }
    let mut total: f64 = medidos
        .iter()
        .map(|m| m.3.as_ref().map_or(0, |l| l.bytes) as f64)
        .sum();
    let mut tirados = 0;
    for (id, assinatura, pasta, local) in medidos {
        if total <= limite {
            break;
        }
        let (Some(pasta), Some(local)) = (pasta, local) else {
            continue;
        };
        if manter.contains(&id) || local.assinatura != assinatura {
            continue;
        }
        apagar_paginas(&pasta);
        c.execute(
            "UPDATE work_chapter_cloud SET evicted=1, local_bytes=? WHERE chapter_id=?",
            params![local.bytes as i64, id],
        )?;
        total -= local.bytes as f64;
        tirados += 1;
    }
    Ok(tirados)
}

struct Estado {
    enviando: Option<i64>,
    ultimo_erro: String,
    ultimo_envio: Option<String>,
    tentar_em: i64,
    ultima_varredura: i64,
    iniciado: bool,
}

static ESTADO: Mutex<Estado> = Mutex::new(Estado {
    enviando: None,
    ultimo_erro: String::new(),
    ultimo_envio: None,
    tentar_em: 0,
    ultima_varredura: 0,
    iniciado: false,
});

fn estado() -> std::sync::MutexGuard<'static, Estado> {
    ESTADO.lock().unwrap_or_else(|e| e.into_inner())
}

/// `cloudStatus(database)`.
pub fn status(c: &Connection) -> rusqlite::Result<Value> {
    let (pronto, enviados, guardados, bytes): (i64, i64, i64, i64) = c.query_row(
        "SELECT
          (SELECT COUNT(*) FROM work_chapters WHERE state='ready' AND section_id IS NOT NULL),
          (SELECT COUNT(*) FROM work_chapter_cloud k JOIN work_chapters c ON c.id=k.chapter_id),
          (SELECT COUNT(*) FROM work_chapter_cloud k JOIN work_chapters c ON c.id=k.chapter_id WHERE k.evicted=1),
          (SELECT COALESCE(SUM(k.local_bytes),0) FROM work_chapter_cloud k JOIN work_chapters c ON c.id=k.chapter_id WHERE k.evicted=1)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let e = estado();
    Ok(json!({
        "ready": pronto,
        "uploaded": enviados,
        "evicted": guardados,
        "localBytes": bytes,
        "pending": (pronto - enviados).max(0),
        "uploading": e.enviando,
        "lastError": e.ultimo_erro,
        "lastSyncAt": e.ultimo_envio,
    }))
}

/// `retryCloudNow()`.
pub fn tentar_de_novo() {
    estado().tentar_em = 0;
}

/// A varredura completa (que lê todos os arquivos) só a cada 10 min.
fn varredura_completa() -> bool {
    let mut e = estado();
    let completa = agora_ms() - e.ultima_varredura > 600_000;
    if completa {
        e.ultima_varredura = agora_ms();
    }
    completa
}

/// `syncOnce(database, run)`: uma rodada de envio.
pub fn sincronizar_uma_vez(c: &Connection, dados: &Path, rodar: Executor) {
    let a = ler(c);
    {
        let e = estado();
        if a.provedor == "local" || e.enviando.is_some() || agora_ms() < e.tentar_em {
            return;
        }
    }
    if a.provedor == "disk" {
        return sincronizar_disco(c, &a, rodar);
    }
    if matches!(a.provedor.as_str(), "gdrive" | "onedrive") && !rclone::pronto(dados, &a.provedor) {
        estado().ultimo_erro =
            "A conta da nuvem não está conectada. Conecte de novo em Preferências.".into();
        return;
    }
    let completa = varredura_completa();
    for id in capitulos_para_enviar(c, 3, completa).unwrap_or_default() {
        estado().enviando = Some(id);
        let r = enviar(c, &a, id, rodar);
        let mut e = estado();
        e.enviando = None;
        match r {
            Ok(_) => {
                e.ultimo_erro.clear();
                e.ultimo_envio = Some(iso(agora_ms()));
            }
            Err(f) => {
                e.ultimo_erro = f.mensagem;
                e.tentar_em = agora_ms() + 300_000;
                eprintln!("[KOMA] Falha ao enviar capítulo para a nuvem {{ chapterId: {id} }}");
                break;
            }
        }
    }
    let _ = liberar_espaco(c, &a);
}

/// `syncDisk`: só com o dispositivo conectado; vários capítulos por rodada, até ~20 s.
fn sincronizar_disco(c: &Connection, a: &Ajustes, rodar: Executor) {
    if disco::achar(a).is_none() {
        estado().ultimo_erro.clear();
        return;
    }
    let inicio = agora_ms();
    let completa = varredura_completa();
    let rodada = || -> Result<(), Falha> {
        let fila = capitulos_para_enviar(c, 200, completa)
            .map_err(|_| falha("Falha ao ler a biblioteca."))?;
        for id in fila {
            if agora_ms() - inicio > 20_000 {
                break;
            }
            estado().enviando = Some(id);
            let r = enviar(c, a, id, rodar);
            estado().enviando = None;
            r?;
            estado().ultimo_envio = Some(iso(agora_ms()));
        }
        if a.modo == "cloud" {
            restaurar_mantidos(c, a, rodar)?;
            descarregar_no_disco(c, a, rodar)?;
        }
        Ok(())
    };
    let r = rodada();
    let mut e = estado();
    match r {
        Ok(()) => e.ultimo_erro.clear(),
        // Dispositivo removido no meio: continua quando voltar.
        Err(f) if f.disco_ausente => e.ultimo_erro.clear(),
        Err(f) => {
            e.ultimo_erro = f.mensagem;
            e.tentar_em = agora_ms() + 300_000;
            eprintln!("[KOMA] Falha ao copiar capítulo para o dispositivo externo");
        }
    }
}

/// `startCloudSync(database)`: a primeira rodada em 15 s e depois a cada 30 s, numa thread com a
/// própria conexão. Só começa uma vez por processo.
pub fn iniciar_sincronizacao(dados: PathBuf) {
    // Como o `instrumentation.ts`: sem automação, a cópia de fundo também não liga.
    if std::env::var("KOMA_AUTOMATION_DISABLED").as_deref() == Ok("1") {
        return;
    }
    {
        let mut e = estado();
        if e.iniciado {
            return;
        }
        e.iniciado = true;
    }
    std::thread::spawn(move || {
        let Ok(c) = crate::banco::abrir(&dados) else {
            return;
        };
        let rodar = executor_padrao(&dados);
        std::thread::sleep(Duration::from_secs(15));
        loop {
            sincronizar_uma_vez(&c, &dados, &rodar);
            std::thread::sleep(Duration::from_secs(30));
        }
    });
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::banco::teste::banco;

    /// Uma obra com um capítulo pronto de duas páginas (uma traduzida) em `<raiz>/sections/5`.
    fn semear(nome: &str) -> (Connection, PathBuf) {
        let raiz =
            std::env::temp_dir().join(format!("koma-teste-nuvem-{nome}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&raiz);
        let secao = raiz.join("sections/5");
        std::fs::create_dir_all(secao.join("images")).unwrap();
        std::fs::create_dir_all(secao.join("translated")).unwrap();
        std::fs::write(secao.join("images/0.jpg"), b"original 0").unwrap();
        std::fs::write(secao.join("images/1.png"), b"original 1").unwrap();
        std::fs::write(secao.join("translated/0-a.JPG"), b"traduzida 0").unwrap();
        std::fs::write(secao.join("images/2.jpg.partial"), b"x").unwrap();
        let c = banco();
        let s = secao.to_string_lossy();
        c.execute_batch(&format!(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO works (id,user_id,source,source_id,title,metadata_json,created_at,updated_at) VALUES (1,1,'s','1','Obra: A/B','{{}}','t','t');
             INSERT INTO work_chapters (id,work_id,chapter_key,source_id,title,number,language,position,page_count,section_id,state,created_at,updated_at)
               VALUES (2,1,'a','a','Início','7','en',1,2,5,'ready','t','t');
             INSERT INTO section_images (section_id,order_index,original_name,mime,size_bytes,original_path,translated_path,created_at,updated_at) VALUES
               (5,0,'0','image/jpeg',1,'{s}/images/0.jpg','{s}/translated/0-a.JPG','t','t'),
               (5,1,'1','image/png',1,'{s}/images/1.png',NULL,'t','t');"
        ))
        .unwrap();
        (c, raiz)
    }

    #[test]
    fn empacota_e_desempacota_o_capitulo() {
        let (c, raiz) = semear("cbz");
        let secao = raiz.join("sections/5");
        let p = empacotar(&c, 2).unwrap();
        let nomes: Vec<&str> = p.entradas.iter().map(|e| e.nome.as_str()).collect();
        assert_eq!(
            nomes,
            ["0001.jpg", "0002.png", "originais.zip", "koma.json"]
        );
        assert_eq!(p.entradas[0].dados, b"traduzida 0");
        let mapa = String::from_utf8(p.entradas[3].dados.clone()).unwrap();
        assert_eq!(
            mapa,
            "{\n  \"format\": \"koma-cbz/1\",\n  \"work\": \"Obra: A/B\",\n  \"chapter\": \"7\",\n  \"title\": \"Início\",\n  \"language\": \"en\",\n  \"pages\": [\n    {\n      \"name\": \"0001.jpg\",\n      \"file\": \"translated/0-a.JPG\"\n    },\n    {\n      \"name\": \"0002.png\",\n      \"file\": \"images/1.png\"\n    }\n  ],\n  \"files\": [\n    \"images/0.jpg\"\n  ]\n}"
        );
        assert_eq!((p.assinatura.arquivos, p.assinatura.bytes), (3, 31));
        let a = Ajustes {
            provedor: "rclone".into(),
            remoto: "mega:".into(),
            ..Ajustes::default()
        };
        assert_eq!(
            caminho_remoto(&a, &p.capitulo),
            "mega:KOMA/Obra- A-B/Capítulo 0007 - Início.cbz"
        );
        // Apaga as páginas e devolve tudo a partir do zip.
        let zip = cbz::montar(&p.entradas);
        apagar_paginas(&secao);
        assert_eq!(assinatura_local(&secao).arquivos, 0);
        desempacotar(&zip, &secao).unwrap();
        assert_eq!(assinatura_local(&secao).assinatura, p.assinatura.assinatura);
        // Um mapa que tenta sair da pasta.
        let ruim = cbz::montar(&[
            Entrada { nome: "a".into(), dados: vec![1] },
            Entrada { nome: "koma.json".into(), dados: br#"{"format":"koma-cbz/1","pages":[{"name":"a","file":"../../fora"}],"files":[]}"#.to_vec() },
        ]);
        assert_eq!(
            desempacotar(&ruim, &secao).unwrap_err().mensagem,
            "Arquivo de capítulo com caminho inválido."
        );
        assert!(!raiz.join("fora").exists());
        assert_eq!(
            desempacotar(&cbz::montar(&[]), &secao)
                .unwrap_err()
                .mensagem,
            "Este arquivo não foi criado pelo KOMA."
        );
        std::fs::remove_dir_all(raiz).unwrap();
    }

    #[test]
    fn envia_pelo_rclone_falso_e_traz_de_volta() {
        let (c, raiz) = semear("rclone");
        let bin = rclone::tests::falso(&raiz);
        let rodar =
            |_: &Ajustes, args: &[String]| rclone::executar(&bin, args, Duration::from_secs(15));
        let a = Ajustes {
            provedor: "rclone".into(),
            remoto: "mega:".into(),
            modo: "cloud".into(),
            cache_gb: 0.5,
            ..Ajustes::default()
        };
        super::super::salvar(&c, &a).unwrap();
        assert_eq!(capitulos_para_enviar(&c, 3, true).unwrap(), [2]);
        let (remoto, tamanho) = enviar(&c, &a, 2, &rodar).unwrap();
        let enviado =
            std::fs::read(raiz.join("nuvem/KOMA/Obra- A-B/Capítulo 0007 - Início.cbz")).unwrap();
        assert_eq!(enviado.len() as u64, tamanho);
        let dentro = cbz::ler(&enviado).unwrap();
        assert_eq!(
            dentro.iter().map(|e| e.nome.as_str()).collect::<Vec<_>>(),
            ["0001.jpg", "0002.png", "originais.zip", "koma.json"]
        );
        assert!(capitulos_para_enviar(&c, 3, true).unwrap().is_empty());
        let st = status(&c).unwrap();
        assert_eq!(
            (
                st["ready"].as_i64(),
                st["uploaded"].as_i64(),
                st["pending"].as_i64()
            ),
            (Some(1), Some(1), Some(0))
        );
        // Tira do computador à força e traz de volta.
        c.execute("UPDATE work_chapter_cloud SET evicted=1", [])
            .unwrap();
        apagar_paginas(&raiz.join("sections/5"));
        garantir_local(&c, 2, &rodar).unwrap();
        assert_eq!(
            std::fs::read(raiz.join("sections/5/translated/0-a.JPG")).unwrap(),
            b"traduzida 0"
        );
        let (evicted, restaurado): (i64, Option<String>) = c
            .query_row(
                "SELECT evicted, restored_at FROM work_chapter_cloud",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (
                evicted,
                restaurado.is_some(),
                remoto.starts_with("mega:KOMA/")
            ),
            (0, true, true)
        );
        // Falha do serviço vira mensagem para a pessoa.
        let recusa = |_: &Ajustes, _: &[String]| Saida {
            stderr: "Failed: 401 Unauthorized".into(),
            ..Saida::default()
        };
        assert_eq!(
            enviar(&c, &a, 2, &recusa).unwrap_err().mensagem,
            "O login da nuvem expirou. Conecte a conta de novo."
        );
        std::fs::remove_dir_all(raiz).unwrap();
    }

    #[test]
    fn copia_para_o_dispositivo_e_libera_o_computador() {
        let (c, raiz) = semear("disco");
        let (raiz_disco, mut a) = disco::tests::dispositivo("nuvem");
        a.modo = "cloud".into();
        a.manter = 1;
        let rodar = |a: &Ajustes, args: &[String]| disco::rodar(a, args);
        // Dois capítulos: o mais novo fica no computador.
        c.execute(
            "INSERT INTO work_chapters (id,work_id,chapter_key,source_id,title,number,language,position,page_count,state,created_at,updated_at)
             VALUES (3,1,'b','b','B','8','en',2,0,'ready','t','t')",
            [],
        )
        .unwrap();
        c.execute("UPDATE work_chapters SET read_done=1 WHERE id=2", [])
            .unwrap();
        enviar(&c, &a, 2, &rodar).unwrap();
        assert!(
            raiz_disco
                .join("HD/KOMA/Obra- A-B/Capítulo 0007 - Início.cbz")
                .exists()
        );
        let manter = mantidos_no_computador(&c, 1, agora_ms()).unwrap();
        assert!(manter.contains(&3) && !manter.contains(&2));
        assert_eq!(descarregar_no_disco(&c, &a, &rodar).unwrap(), 1);
        assert_eq!(assinatura_local(&raiz.join("sections/5")).arquivos, 0);
        assert_eq!(status(&c).unwrap()["localBytes"], 31);
        garantir_local(&c, 2, &rodar).unwrap_err(); // o ajuste salvo é "local": não acha o disco
        super::super::salvar(&c, &a).unwrap();
        garantir_local(&c, 2, &rodar).unwrap();
        assert_eq!(assinatura_local(&raiz.join("sections/5")).bytes, 31);
        std::fs::remove_dir_all(raiz).unwrap();
        std::fs::remove_dir_all(raiz_disco).unwrap();
    }
}
