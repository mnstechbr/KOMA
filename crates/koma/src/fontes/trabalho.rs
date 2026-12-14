//! O trabalho em segundo plano (§6, worker.ts): a trava `automation_lock`, o ciclo de 2 s e as
//! fases da fila inteira em Rust (D-021): sincronizar, baixar (com OCR), preparar (tradução),
//! reler e desenhar.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params, params_from_iter};
use serde_json::{Value, json};

use super::{Cancelar, downloads, fantasmas, obras, sincronizar, usuario};
use crate::banco::{self, agora_ms, iso};
use crate::desempenho::ritmo::{Tipo, ritmo};
use crate::fila::{self, OcrLocal, erros, limites, preparar, releitura, sinopse};
use crate::{configuracoes, kv};

const VERIFICACAO: &str = "koma:background-check:v1";

/// Que tipo de tarefa está rodando (o prefixo da chave na ponte).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fase {
    Sincronizar,
    Baixar,
    Preparar,
    Reler,
}

struct Tarefa {
    obra: i64,
    capitulo: Option<i64>,
    fase: Fase,
    cancelar: Cancelar,
}

struct Estado {
    dono: String,
    dados: PathBuf,
    ativas: Mutex<HashMap<String, Tarefa>>,
    /// `state.rendering` e `state.renderFailed`: páginas desenhando e as que falharam.
    desenhando: Mutex<HashSet<i64>>,
    falhas: Mutex<HashSet<i64>>,
    /// `state.upgrading` e `state.upgradeDeferred` (página → quando tentar de novo).
    releendo: Mutex<HashSet<i64>>,
    adiadas: Mutex<HashMap<i64, i64>>,
    /// A detecção da placa de vídeo terminou e o perfil já foi aplicado com ela.
    gpu_conferida: AtomicBool,
    /// `state.synopsis` e `state.synopsisRetryAt`: uma sinopse por vez, e quando tentar de novo.
    sinopse: AtomicBool,
    sinopse_depois: AtomicI64,
    ciclo: Mutex<Option<(Sender<()>, JoinHandle<()>)>>,
}

static ESTADO: OnceLock<Estado> = OnceLock::new();

fn trava<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `crypto.randomUUID()`.
fn uuid() -> String {
    let mut b = [0u8; 16];
    // Sem entropia o dono só precisa ser diferente do de outro processo.
    if getrandom::fill(&mut b).is_err() {
        b[..8].copy_from_slice(&agora_ms().to_le_bytes());
        b[8..12].copy_from_slice(&std::process::id().to_le_bytes());
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// `Number(process.env.KOMA_WARMUP_MS ?? 120000)`: `None` quando não é número (nunca aquece).
fn aquecimento(valor: Option<&str>) -> Option<f64> {
    let Some(v) = valor else {
        return Some(120_000.0);
    };
    let v = v.trim();
    if v.is_empty() {
        return Some(0.0);
    }
    v.parse::<f64>().ok().filter(|n| !n.is_nan())
}

/// `startWorkAutomation()`: uma vez por processo; não liga com `KOMA_AUTOMATION_DISABLED=1`.
pub fn iniciar(dados: &Path) {
    if std::env::var("KOMA_AUTOMATION_DISABLED").as_deref() == Ok("1") {
        return;
    }
    let mut novo = false;
    let estado = ESTADO.get_or_init(|| {
        novo = true;
        Estado {
            dono: uuid(),
            dados: dados.to_path_buf(),
            ativas: Mutex::default(),
            desenhando: Mutex::default(),
            falhas: Mutex::default(),
            releendo: Mutex::default(),
            adiadas: Mutex::default(),
            gpu_conferida: AtomicBool::new(false),
            sinopse: AtomicBool::new(false),
            sinopse_depois: AtomicI64::new(0),
            ciclo: Mutex::default(),
        }
    });
    if !novo {
        return;
    }
    // shortcut: a prioridade do processo não é baixada (a ponte usa os.setPriority); sem libc.
    let quente = aquecimento(std::env::var("KOMA_WARMUP_MS").ok().as_deref())
        .map(|ms| agora_ms() as f64 + ms);
    // Os modelos ficam carregados enquanto houver leitura, tradução ou desenho em andamento.
    let manter: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
        trava(&estado.ativas)
            .values()
            .any(|t| matches!(t.fase, Fase::Preparar | Fase::Reler))
            || !trava(&estado.desenhando).is_empty()
            || !trava(&estado.releendo).is_empty()
    });
    fila::leitura().manter_enquanto(Some(manter.clone()));
    crate::desenho::sessoes::desenho().manter_enquanto(Some(manter));
    thread::spawn(move || {
        crate::desempenho::perfis::GPU.detectar(|| Ok(crate::leitura::sessoes::sondar_gpu()));
        if let Ok(c) = banco::abrir(&estado.dados) {
            let _ = limites::aplicar(&c);
        }
        estado.gpu_conferida.store(true, Ordering::Relaxed);
    });
    let (tx, rx) = mpsc::channel::<()>();
    let laco = thread::spawn(move || {
        let mut conexao = banco::abrir(&estado.dados).ok();
        if let Some(c) = conexao.as_mut() {
            marcar_fantasmas(c);
            // Erro aqui só adia o pedido para a próxima abertura.
            let _ = releitura::pedido_de_refazer(c);
        }
        let mut espera = 1000;
        loop {
            match rx.recv_timeout(Duration::from_millis(espera)) {
                Err(RecvTimeoutError::Timeout) => {}
                _ => return,
            }
            espera = 2000;
            if conexao.is_none() {
                conexao = banco::abrir(&estado.dados).ok();
            }
            if let Some(c) = conexao.as_mut() {
                // Como o `catch` da ponte: a fila fica no banco e a próxima volta continua.
                let _ = catch_unwind(AssertUnwindSafe(|| volta(estado, c, quente)));
            }
        }
    });
    *trava(&estado.ciclo) = Some((tx, laco));
}

/// `pauseRunningWork(id)`: cancela as tarefas da obra.
pub fn pausar_obra(obra: i64) {
    if let Some(e) = ESTADO.get() {
        for t in trava(&e.ativas).values().filter(|t| t.obra == obra) {
            t.cancelar.cancelar();
        }
    }
}

/// Na saída: cancela tudo e solta a trava.
pub fn parar() {
    let Some(e) = ESTADO.get() else {
        return;
    };
    if let Some((tx, laco)) = trava(&e.ciclo).take() {
        drop(tx);
        let _ = laco.join();
    }
    for t in trava(&e.ativas).values() {
        t.cancelar.cancelar();
    }
    if let Ok(c) = banco::abrir(&e.dados) {
        let _ = c.execute("DELETE FROM automation_lock WHERE owner=?", [&e.dono]);
    }
}

/// Capítulos fantasma de obras sincronizadas antes dessa verificação existir.
fn marcar_fantasmas(c: &mut Connection) {
    let Ok(obras) = c.prepare("SELECT id FROM works").and_then(|mut s| {
        s.query_map([], |r| r.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()
    }) else {
        return;
    };
    for obra in obras {
        let _ = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .and_then(|tx| {
                fantasmas::marcar(&tx, obra)?;
                tx.commit()
            });
    }
}

/// Quando o processo começou (`GetProcessTimes`, em intervalos de 100 ns), ou vazio se ele não
/// existe mais. Junto com o pid, distingue o KOMA vivo de um pid reaproveitado.
#[cfg(windows)]
fn processo_iniciado(pid: i64) -> String {
    #[repr(C)]
    #[derive(Default)]
    struct Tempo {
        baixo: u32,
        alto: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(acesso: u32, herdar: i32, pid: u32) -> isize;
        fn GetProcessTimes(
            processo: isize,
            criado: *mut Tempo,
            saiu: *mut Tempo,
            nucleo: *mut Tempo,
            usuario: *mut Tempo,
        ) -> i32;
        fn GetExitCodeProcess(processo: isize, codigo: *mut u32) -> i32;
        fn CloseHandle(processo: isize) -> i32;
    }
    const CONSULTA_LIMITADA: u32 = 0x1000; // PROCESS_QUERY_LIMITED_INFORMATION
    const AINDA_RODANDO: u32 = 259; // STILL_ACTIVE
    let Ok(pid) = u32::try_from(pid) else {
        return String::new();
    };
    // SAFETY: chamadas do kernel32 com ponteiros para estruturas locais válidas; a alça é fechada.
    unsafe {
        let h = OpenProcess(CONSULTA_LIMITADA, 0, pid);
        if h == 0 {
            return String::new();
        }
        let (mut criado, mut a, mut b, mut c) =
            (Tempo::default(), Tempo::default(), Tempo::default(), Tempo::default());
        let mut codigo = 0u32;
        let vivo = GetExitCodeProcess(h, &mut codigo) != 0 && codigo == AINDA_RODANDO;
        let ok = GetProcessTimes(h, &mut criado, &mut a, &mut b, &mut c) != 0;
        CloseHandle(h);
        if !vivo || !ok {
            return String::new();
        }
        let Tempo { baixo, alto } = criado;
        ((u64::from(alto) << 32) | u64::from(baixo)).to_string()
    }
}

/// O `start` da linha `/proc/<pid>/stat` (campo 22), ou vazio.
#[cfg(not(windows))]
fn processo_iniciado(pid: i64) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| {
            let resto = &s[s.rfind(')')? + 1..];
            resto.split_whitespace().nth(19).map(String::from)
        })
        .unwrap_or_default()
}

/// `claimAutomationLock`: um só processo trabalha por biblioteca.
fn reivindicar(c: &mut Connection, dono: &str, pid: i64) -> rusqlite::Result<bool> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let atual = tx
        .query_row(
            "SELECT owner,pid,process_started FROM automation_lock WHERE id=1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    if let Some((outro, pid_dele, inicio)) = atual {
        if outro == dono {
            return Ok(true);
        }
        if !inicio.is_empty() && processo_iniciado(pid_dele) == inicio {
            return Ok(false);
        }
    }
    tx.execute(
        "INSERT INTO automation_lock VALUES (1,?,?,?) ON CONFLICT(id) DO UPDATE SET owner=excluded.owner,pid=excluded.pid,process_started=excluded.process_started",
        params![dono, pid, processo_iniciado(pid)],
    )?;
    tx.commit()?;
    Ok(true)
}

/// `scheduledCheck`: depois da hora marcada, uma vez por dia, pede a atualização de todas as
/// obras. A hora local vem do próprio SQLite.
fn verificacao_agendada(
    c: &mut Connection,
    atualizar: &mut dyn FnMut(&mut Connection, i64) -> rusqlite::Result<i64>,
) -> rusqlite::Result<i64> {
    let Some(hora) = configuracoes::segundo_plano(c)?["checkHour"].as_i64() else {
        return Ok(0);
    };
    let agora = agora_ms();
    let marco: i64 = c.query_row(
        "SELECT CAST(strftime('%s', date(?/1000,'unixepoch','localtime')||printf(' %02d:00:00',?),'utc') AS INTEGER)*1000",
        params![agora, hora],
        |r| r.get(0),
    )?;
    if agora < marco {
        return Ok(0);
    }
    let ultima = kv::ler_direto(c, VERIFICACAO)?
        .and_then(|v| serde_json::from_str::<Value>(&v).ok())
        .and_then(|v| v["at"].as_str().map(String::from));
    if let Some(at) = ultima {
        let feita: Option<f64> =
            c.query_row("SELECT unixepoch(?,'subsec')*1000", [at], |r| r.get(0))?;
        if feita.is_some_and(|f| f >= marco as f64) {
            return Ok(0);
        }
    }
    kv::gravar(
        c,
        VERIFICACAO,
        &json!({"at": iso(agora)}).to_string(),
        Some(0),
    )?;
    let usuarios: Vec<i64> = c
        .prepare("SELECT DISTINCT user_id FROM works")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut total = 0;
    for u in usuarios {
        total += atualizar(c, u)?;
    }
    Ok(total)
}

fn marcadores(n: usize) -> String {
    vec!["?"; n].join(",")
}

/// `repository.pendingSync(excluded)`.
fn sincronizacao_pendente(c: &Connection, excluidas: &[i64]) -> rusqlite::Result<Option<i64>> {
    let filtro = if excluidas.is_empty() {
        String::new()
    } else {
        format!("AND id NOT IN ({})", marcadores(excluidas.len()))
    };
    let valores = std::iter::once(agora_ms()).chain(excluidas.iter().copied());
    c.query_row(
        &format!("SELECT id FROM works WHERE sync_requested=1 AND sync_retry_after<=? {filtro} ORDER BY updated_at,id LIMIT 1"),
        params_from_iter(valores),
        |r| r.get(0),
    )
    .optional()
}

/// `repository.nextDownload(excluded, busy)`, devolvendo `(capítulo, obra)`.
fn proximo_download(
    c: &Connection,
    excluidas: &[i64],
    ocupados: &[i64],
) -> rusqlite::Result<Option<(i64, i64)>> {
    let mut filtro = String::new();
    if !excluidas.is_empty() {
        filtro += &format!("AND w.id NOT IN ({}) ", marcadores(excluidas.len()));
    }
    if !ocupados.is_empty() {
        filtro += &format!("AND c.id NOT IN ({})", marcadores(ocupados.len()));
    }
    let valores = std::iter::once(agora_ms())
        .chain(excluidas.iter().copied())
        .chain(ocupados.iter().copied());
    c.query_row(
        &format!(
            "SELECT c.id,c.work_id FROM work_chapters c JOIN works w ON w.id=c.work_id
      WHERE w.paused=0 AND w.sync_requested=0 AND c.state NOT IN ('ready','partial','error','rendering','skipped')
      AND (c.state='blocked' OR c.retry_after<=?)
      AND (NOT EXISTS(SELECT 1 FROM work_pages p WHERE p.chapter_id=c.id)
        OR EXISTS(SELECT 1 FROM work_pages p WHERE p.chapter_id=c.id AND p.image_id IS NULL)
        OR (NOT {mesma} AND EXISTS(SELECT 1 FROM work_pages p WHERE p.chapter_id=c.id AND p.ocr_json IS NULL AND p.state NOT IN ('ready','review'))))
      {filtro}
      ORDER BY w.last_processed_at,CASE WHEN w.start_number IS NOT NULL AND (c.number IS NULL OR CAST(c.number AS REAL) < w.start_number) THEN 1 ELSE 0 END,c.position,c.id LIMIT 1",
            mesma = downloads::MESMA_LINGUA_SQL
        ),
        params_from_iter(valores),
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

/// O que está rodando agora: quantas por fase, obras sincronizando e capítulos ocupados.
fn ocupacao(e: &Estado, fase: Fase) -> (usize, Vec<i64>, Vec<i64>) {
    let ativas = trava(&e.ativas);
    (
        ativas.values().filter(|t| t.fase == fase).count(),
        ativas
            .values()
            .filter(|t| t.fase == Fase::Sincronizar)
            .map(|t| t.obra)
            .collect(),
        ativas.values().filter_map(|t| t.capitulo).collect(),
    )
}

/// Uma volta do ciclo (o `tick` de worker.ts).
fn volta(e: &'static Estado, c: &mut Connection, quente: Option<f64>) -> rusqlite::Result<()> {
    if !reivindicar(c, &e.dono, std::process::id() as i64)? {
        return Ok(());
    }
    limites::aplicar(c)?;
    usuario::garantir(c, &e.dados, false);
    // O trabalho pesado espera a placa de vídeo ser conferida e o aquecimento passar.
    let pesado =
        e.gpu_conferida.load(Ordering::Relaxed) && quente.is_some_and(|q| agora_ms() as f64 >= q);
    if pesado {
        verificacao_agendada(c, &mut |c, u| obras::atualizar_todas(c, u))?;
    }
    let obras_ativas: Vec<i64> = trava(&e.ativas).values().map(|t| t.obra).collect();
    if let Some(obra) = sincronizacao_pendente(c, &obras_ativas)? {
        lancar(
            e,
            format!("sync:{obra}"),
            obra,
            None,
            Fase::Sincronizar,
            move |dados, cancelar| {
                let Ok(c) = banco::abrir(dados) else { return };
                if let Ok(Some(linha)) = sincronizar::ler_obra(&c, obra) {
                    sincronizar::sincronizar(&Mutex::new(c), dados, &linha, cancelar);
                }
            },
        );
    }
    if !pesado {
        return Ok(());
    }
    loop {
        let (baixando, sincronizando, ocupados) = ocupacao(e, Fase::Baixar);
        if baixando >= limites::downloads() {
            break;
        }
        let Some((cap, obra)) = proximo_download(c, &sincronizando, &ocupados)? else {
            break;
        };
        lancar(
            e,
            format!("download:{cap}"),
            obra,
            Some(cap),
            Fase::Baixar,
            move |dados, cancelar| {
                if let Ok(c) = banco::abrir(dados) {
                    downloads::preparar(&Mutex::new(c), dados, cap, cancelar, &OcrLocal);
                }
            },
        );
    }
    loop {
        let (preparando, sincronizando, ocupados) = ocupacao(e, Fase::Preparar);
        if preparando >= limites::traducao() || erros::espera(c)?.is_some() {
            break;
        }
        let Some((cap, obra)) = preparar::proximo_capitulo(c, &sincronizando, &ocupados)? else {
            break;
        };
        lancar(
            e,
            format!("prepare:{cap}"),
            obra,
            Some(cap),
            Fase::Preparar,
            move |dados, cancelar| {
                if let Ok(c) = banco::abrir(dados) {
                    let tradutor = fila::tradutor(dados);
                    preparar::preparar(&Mutex::new(c), cap, cancelar, &OcrLocal, &*tradutor);
                }
            },
        );
    }
    reler(e, c)?;
    localizar(e, c)?;
    desenhar(e, c)?;
    Ok(())
}

/// Sinopse e gêneros no idioma da interface, uma obra por vez, fora das tarefas das obras.
fn localizar(e: &'static Estado, c: &Connection) -> rusqlite::Result<()> {
    if agora_ms() < e.sinopse_depois.load(Ordering::Relaxed)
        || erros::espera(c)?.is_some()
        || !erros::autorizada(c)?
        || e.sinopse.swap(true, Ordering::SeqCst)
    {
        return Ok(());
    }
    thread::spawn(move || {
        let r = banco::abrir(&e.dados).and_then(|c| {
            sinopse::localizar_proxima_obra(&c, &fila::tradutor(&e.dados), &Cancelar::novo())
        });
        if r.is_err() {
            eprintln!("[KOMA] Falha ao traduzir a sinopse");
        }
        let espera = sinopse::espera_da_sinopse(&r).as_millis() as i64;
        e.sinopse_depois
            .store(agora_ms() + espera, Ordering::Relaxed);
        e.sinopse.store(false, Ordering::SeqCst);
    });
    Ok(())
}

/// A releitura da volta: páginas marcadas, poucas por vez; a que falha espera 10 minutos.
fn reler(e: &'static Estado, c: &Connection) -> rusqlite::Result<()> {
    let ocupadas = trava(&e.releendo).len();
    if ocupadas >= limites::releitura() || erros::espera(c)?.is_some() || !erros::autorizada(c)? {
        return Ok(());
    }
    let agora = agora_ms();
    let mut fora: Vec<i64> = trava(&e.releendo).iter().copied().collect();
    {
        let mut adiadas = trava(&e.adiadas);
        adiadas.retain(|_, ate| *ate > agora);
        fora.extend(adiadas.keys());
    }
    for pagina in releitura::proximas_paginas(c, &fora, limites::releitura() - ocupadas)? {
        trava(&e.releendo).insert(pagina.id);
        lancar(
            e,
            format!("upgrade:{}", pagina.id),
            pagina.obra,
            None,
            Fase::Reler,
            move |dados, cancelar| {
                // Sai da lista mesmo se a releitura entrar em pânico.
                struct Solta(&'static Estado, i64);
                impl Drop for Solta {
                    fn drop(&mut self) {
                        trava(&self.0.releendo).remove(&self.1);
                    }
                }
                let _solta = Solta(e, pagina.id);
                let Ok(c) = banco::abrir(dados) else {
                    return;
                };
                let banco = Mutex::new(c);
                let tradutor = fila::tradutor(dados);
                match releitura::reler_pagina(&banco, &pagina, &OcrLocal, &*tradutor, cancelar) {
                    Ok(_) => {
                        trava(&e.adiadas).remove(&pagina.id);
                        // Última página relida do capítulo: as revisões do capítulo de novo.
                        let c = trava(&banco);
                        let faltam: i64 = c
                            .query_row(
                                "SELECT COUNT(*) FROM work_pages WHERE chapter_id=? AND upgrade_pending=1",
                                [pagina.capitulo],
                                |r| r.get(0),
                            )
                            .unwrap_or(1);
                        if faltam == 0 {
                            fila::revisar_capitulo(
                                &c,
                                &*tradutor,
                                &OcrLocal,
                                pagina.capitulo,
                                &pagina.lingua,
                                cancelar,
                            );
                        }
                    }
                    Err(_) => {
                        trava(&e.adiadas).insert(pagina.id, agora_ms() + 600_000);
                        eprintln!("[KOMA] Falha ao atualizar página traduzida");
                    }
                }
            },
        );
    }
    Ok(())
}

fn falhou(_: crate::desenho::ErroDesenho) -> rusqlite::Error {
    rusqlite::Error::InvalidQuery
}

/// A parte de desenho da volta da ponte: imagens finais e capítulos que terminam de desenhar.
fn desenhar(e: &'static Estado, c: &Connection) -> rusqlite::Result<()> {
    use crate::desenho::pagina;
    pagina::clear_empty_renders(c).map_err(falhou)?;
    let (ocupadas, falhas) = {
        let d = trava(&e.desenhando);
        let f = trava(&e.falhas);
        (d.len(), f.iter().copied().collect::<Vec<_>>())
    };
    let limite = limites::desenho();
    if ocupadas < limite {
        let mut fora: Vec<i64> = trava(&e.desenhando).iter().copied().collect();
        fora.extend(&falhas);
        for imagem in
            pagina::next_pages_to_render(c, &fora, (limite - ocupadas) as i64).map_err(falhou)?
        {
            // D-023: obra pausada não começa desenho novo (filtrada na consulta).
            // shortcut: um desenho já começado termina a página; cancelar no meio pede mexer em
            // `desenho::pagina`.
            trava(&e.desenhando).insert(imagem);
            thread::spawn(move || {
                let certo = banco::abrir(&e.dados).ok().is_some_and(|c| {
                    catch_unwind(AssertUnwindSafe(|| {
                        ritmo().paced(Tipo::Render, || pagina::render_work_page(&c, imagem))
                    }))
                    .is_ok_and(|r| r.is_ok())
                });
                if !certo {
                    trava(&e.falhas).insert(imagem);
                    eprintln!("[KOMA] Falha ao gerar página traduzida {imagem}");
                }
                trava(&e.desenhando).remove(&imagem);
            });
        }
    }
    for capitulo in pagina::chapters_done_rendering(c, &falhas).map_err(falhou)? {
        downloads::concluir_capitulo(c, capitulo, &falhas)?;
    }
    Ok(())
}

/// O `launch` da ponte: registra a tarefa e a tira do mapa quando termina, mesmo em pânico.
fn lancar(
    e: &'static Estado,
    chave: String,
    obra: i64,
    capitulo: Option<i64>,
    fase: Fase,
    rodar: impl FnOnce(&Path, &Cancelar) + Send + 'static,
) {
    struct Sai(&'static Estado, String);
    impl Drop for Sai {
        fn drop(&mut self) {
            trava(&self.0.ativas).remove(&self.1);
        }
    }
    let cancelar = Cancelar::novo();
    trava(&e.ativas).insert(
        chave.clone(),
        Tarefa {
            obra,
            capitulo,
            fase,
            cancelar: cancelar.clone(),
        },
    );
    thread::spawn(move || {
        let _sai = Sai(e, chave);
        rodar(&e.dados, &cancelar);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banco::teste;

    #[test]
    fn trava_de_um_processo_so() {
        let mut c = teste::banco();
        assert!(reivindicar(&mut c, "a", 1).unwrap());
        assert!(reivindicar(&mut c, "a", 1).unwrap());
        // Este processo está vivo e começou quando a linha diz: o outro dono espera.
        let eu = std::process::id() as i64;
        c.execute(
            "UPDATE automation_lock SET owner='vivo',pid=?,process_started=?",
            params![eu, processo_iniciado(eu)],
        )
        .unwrap();
        assert!(!processo_iniciado(eu).is_empty());
        assert!(!reivindicar(&mut c, "b", 2).unwrap());
        // Mesmo pid, outro início: o dono anterior morreu e o pid foi reaproveitado.
        c.execute("UPDATE automation_lock SET process_started='1'", [])
            .unwrap();
        assert!(reivindicar(&mut c, "b", eu).unwrap());
        let (dono, inicio): (String, String) = c
            .query_row(
                "SELECT owner,process_started FROM automation_lock",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((dono.as_str(), inicio), ("b", processo_iniciado(eu)));
    }

    fn obras(c: &Connection) {
        c.execute_batch(
            "INSERT INTO users(id,name,email,password_hash,created_at,updated_at) VALUES (1,'u','u@x','h','t','t'),(2,'v','v@x','h','t','t');
             INSERT INTO works(id,user_id,source,source_id,title,metadata_json,sync_requested,last_processed_at,start_number,created_at,updated_at) VALUES
               (1,1,'s','a','A','{}',0,5,NULL,'t','2'),
               (2,1,'s','b','B','{}',1,0,NULL,'t','1'),
               (3,2,'s','c','C','{}',0,1,10,'t','3');
             INSERT INTO work_chapters(id,work_id,chapter_key,source_id,title,number,language,position,page_count,state,created_at,updated_at) VALUES
               (10,1,'k1','x','t','1','en',1,0,'queued','t','t'),
               (20,2,'k1','x','t','1','en',1,0,'queued','t','t'),
               (30,3,'k1','x','t','1','en',1,0,'queued','t','t'),
               (31,3,'k2','x','t','12','en',2,0,'queued','t','t'),
               (32,3,'k3','x','t','13','en',3,0,'ready','t','t');",
        )
        .unwrap();
    }

    #[test]
    fn filas_de_sincronizar_e_baixar() {
        let c = teste::banco();
        obras(&c);
        assert_eq!(sincronizacao_pendente(&c, &[]).unwrap(), Some(2));
        assert_eq!(sincronizacao_pendente(&c, &[2]).unwrap(), None);
        c.execute(
            "UPDATE works SET sync_retry_after=? WHERE id=2",
            [agora_ms() + 60_000],
        )
        .unwrap();
        assert_eq!(sincronizacao_pendente(&c, &[]).unwrap(), None);

        // Obra 3 primeiro (processada há mais tempo); dentro dela, o capítulo antes do início
        // marcado vai para o fim.
        assert_eq!(proximo_download(&c, &[], &[]).unwrap(), Some((31, 3)));
        assert_eq!(proximo_download(&c, &[], &[31]).unwrap(), Some((30, 3)));
        assert_eq!(proximo_download(&c, &[3], &[]).unwrap(), Some((10, 1)));
        // Capítulo baixado por inteiro sai da fila; com página sem imagem, volta.
        c.execute_batch(
            "INSERT INTO work_pages(chapter_id,page_index,source_file,image_id) VALUES (10,0,'a',NULL);
             UPDATE works SET paused=1 WHERE id=3;",
        )
        .unwrap();
        assert_eq!(proximo_download(&c, &[], &[]).unwrap(), Some((10, 1)));
        c.execute(
            "UPDATE work_chapters SET retry_after=? WHERE id=10",
            [agora_ms() + 60_000],
        )
        .unwrap();
        assert_eq!(proximo_download(&c, &[], &[]).unwrap(), None);
        c.execute("UPDATE work_chapters SET state='blocked' WHERE id=10", [])
            .unwrap();
        assert_eq!(proximo_download(&c, &[], &[]).unwrap(), Some((10, 1)));
    }

    #[test]
    fn procura_diaria_uma_vez_por_dia() {
        let mut c = teste::banco();
        obras(&c);
        let mut chamadas = Vec::new();
        let mut contar = |_: &mut Connection, u: i64| {
            chamadas.push(u);
            Ok(1)
        };
        // Hora 0: o marco de hoje já passou; sem registro anterior, procura.
        kv::gravar(&c, "koma:background:v1", r#"{"checkHour":0}"#, Some(0)).unwrap();
        kv::gravar(
            &c,
            VERIFICACAO,
            r#"{"at":"2000-01-01T00:00:00.000Z"}"#,
            Some(0),
        )
        .unwrap();
        assert_eq!(verificacao_agendada(&mut c, &mut contar).unwrap(), 2);
        // A segunda volta do mesmo dia não procura de novo.
        assert_eq!(verificacao_agendada(&mut c, &mut contar).unwrap(), 0);
        assert_eq!(chamadas, vec![1, 2]);
        let gravado = kv::ler_direto(&c, VERIFICACAO).unwrap().unwrap();
        assert!(gravado.starts_with(r#"{"at":""#) && gravado.ends_with(r#"Z"}"#));
        // Desligada: nada.
        kv::gravar(&c, VERIFICACAO, "lixo", Some(0)).unwrap();
        kv::gravar(&c, "koma:background:v1", r#"{"checkHour":null}"#, Some(0)).unwrap();
        let mut nunca = |_: &mut Connection, _: i64| -> rusqlite::Result<i64> { panic!() };
        assert_eq!(verificacao_agendada(&mut c, &mut nunca).unwrap(), 0);
    }

    #[test]
    fn aquecimento_como_number() {
        assert_eq!(aquecimento(None), Some(120_000.0));
        assert_eq!(aquecimento(Some(" ")), Some(0.0));
        assert_eq!(aquecimento(Some(" 500 ")), Some(500.0));
        assert_eq!(aquecimento(Some("x")), None);
        let u = uuid();
        assert_eq!((u.len(), &u[14..15]), (36, "4"));
    }
}
