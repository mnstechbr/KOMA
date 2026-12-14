//! Peça P: o laço da página (ordem, pulos, apagar, escrever, JPEG), a escrita do arquivo e do
//! banco e as funções da fila (spec-render §1, §4.1, §4.2, §5.5).
//!
//! O laço é o da versão anterior do KOMA: as falas vão da maior caixa para a menor; cada uma é apagada na
//! tela (as seguintes já veem o que as anteriores apagaram) e só depois de apagar todas as
//! traduções são escritas, na mesma ordem.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageEncoder};
use rusqlite::{Connection, OptionalExtension, params_from_iter};

use super::apagar::apagar;
use super::itens::work_page_items;
use super::letras::{Escrita, escrever};
use super::sessoes::modelos_da_pagina;
use super::{Caixa, Diagnostico, ErroDesenho, Item, Lugar, Modelos, Res, Tela, Tipo};
use crate::banco::agora_ms;
use crate::fontes::downloads::MESMA_LINGUA_SQL;
use crate::leitura::pixels::decodificar_rgb;
use crate::leitura::promo::propaganda;
use crate::traducao::json_js::{branco, trim};

fn erro(e: impl std::fmt::Display) -> ErroDesenho {
    ErroDesenho(e.to_string())
}

/// Como desenhar uma página.
#[derive(Clone, Copy, Debug)]
pub struct Opcoes {
    /// Usa o detector de letras e o LaMa quando os arquivos existem (sem eles, nunca).
    pub modelos: bool,
    /// `false` devolve só a página apagada, para comparar.
    pub letras: bool,
    /// Guarda também uma cópia da página apagada, antes das letras (`Desenho::apagada`).
    pub guardar_apagada: bool,
}

impl Default for Opcoes {
    fn default() -> Self {
        Opcoes {
            modelos: true,
            letras: true,
            guardar_apagada: false,
        }
    }
}

/// O resultado do laço da página.
#[derive(Debug)]
pub struct Desenho {
    pub tela: Tela,
    /// A página sem as letras novas (só quando `Opcoes::guardar_apagada`).
    pub apagada: Option<Tela>,
    /// Um diagnóstico por fala desenhada, na ordem do desenho (maior caixa primeiro).
    pub diagnosticos: Vec<Diagnostico>,
    /// De cada diagnóstico, o índice da fala em `itens`.
    pub desenhadas: Vec<usize>,
}

// ---- texto (spec-render §4.1, §4.2, §5.2) ----

/// `upperShare`: fração de A–Z entre as letras A–Z/a–z, ou −1 com 3 letras ou menos.
pub fn parte_maiuscula(texto: &str) -> f64 {
    let letras: Vec<char> = texto.chars().filter(char::is_ascii_alphabetic).collect();
    if letras.len() > 3 {
        letras.iter().filter(|c| c.is_ascii_uppercase()).count() as f64 / letras.len() as f64
    } else {
        -1.0
    }
}

/// `text.toUpperCase().match(/[A-Z]{2,}/g)`.
fn palavras_de(texto: &str) -> Vec<String> {
    let mut saida = Vec::new();
    let mut atual = String::new();
    for c in texto.to_uppercase().chars().chain(std::iter::once('\0')) {
        if c.is_ascii_uppercase() {
            atual.push(c);
        } else {
            if atual.len() >= 2 {
                saida.push(std::mem::take(&mut atual));
            }
            atual.clear();
        }
    }
    saida
}

fn area(c: &Caixa) -> f64 {
    (c[2] - c[0]).max(0.0) * (c[3] - c[1]).max(0.0)
}

fn ou<'a>(a: &'a str, b: &'a str) -> &'a str {
    if a.is_empty() { b } else { a }
}

/// O texto sem os restos de OCR antigo: linhas sem letra nem número saem e um caractere CJK
/// solto em cada ponta da linha também.
pub fn limpar_texto(texto: &str) -> String {
    let cjk = |c: char| ('\u{2E80}'..='\u{9FFF}').contains(&c);
    let tem_letra = |l: &str| {
        l.chars()
            .any(|c| c.is_ascii_alphanumeric() || ('\u{C0}'..='\u{FF}').contains(&c))
    };
    let linhas: Vec<&str> = texto
        .split('\n')
        .map(trim)
        .filter(|l| tem_letra(l))
        .map(|l| {
            // `/^[⺀-鿿]\s*|\s*[⺀-鿿]$/g`
            let mut cs = l.chars();
            let l = match cs.next() {
                Some(c) if cjk(c) => cs.as_str().trim_start_matches(branco),
                _ => l,
            };
            match l.char_indices().next_back() {
                Some((i, c)) if cjk(c) => l[..i].trim_end_matches(branco),
                _ => l,
            }
        })
        .collect();
    trim(&linhas.join(" ")).to_string()
}

/// A página é toda em maiúsculas (a leitura às vezes mistura caixas numa fala assim).
fn pagina_em_maiusculas(itens: &[Item]) -> bool {
    let mut partes: Vec<f64> = itens
        .iter()
        .map(|i| parte_maiuscula(ou(&i.origem, &i.texto)))
        .filter(|p| *p >= 0.0)
        .collect();
    partes.sort_by(f64::total_cmp);
    let palavras: Vec<&str> = itens
        .iter()
        .flat_map(|i| i.origem.split(|c: char| !c.is_ascii_alphabetic()))
        .filter(|p| p.len() > 2)
        .collect();
    let misturadas = palavras
        .iter()
        .filter(|p| {
            let b = p.as_bytes();
            b.windows(2)
                .any(|w| w[0].is_ascii_lowercase() && w[1].is_ascii_uppercase())
                && !(b.len() >= 3 && b.starts_with(b"Mc") && b[2].is_ascii_uppercase())
        })
        .count();
    !partes.is_empty()
        && (partes[partes.len() / 2] >= 0.6
            || misturadas as f64 >= 2f64.max(palavras.len() as f64 * 0.06))
}

/// A tradução vai em maiúsculas quando o original estava (§5.2).
fn em_maiusculas(pagina: bool, juntado: bool, origem: &str) -> bool {
    let igual = origem == origem.to_uppercase();
    if pagina && !juntado {
        parte_maiuscula(origem) != -1.0 || igual
    } else {
        parte_maiuscula(origem) >= 0.6 || (origem.chars().any(|c| c.is_ascii_uppercase()) && igual)
    }
}

// ---- o laço ----

type Apagar<'a> = dyn FnMut(&mut Tela, &Item, &[Item]) -> (Lugar, Diagnostico) + 'a;
/// O desenho de uma página: bytes originais e falas viram os bytes do JPEG.
type Desenhista<'a> = dyn Fn(&[u8], &[Item]) -> Res<Vec<u8>> + 'a;
type Escrever<'a> = dyn FnMut(&mut Tela, &str, &Lugar) -> Escrita + 'a;

/// O laço da página com as etapas dadas (os testes trocam `apagar` e `escrever`).
pub(crate) fn desenhar_com(
    mut tela: Tela,
    itens: &[Item],
    opcoes: &Opcoes,
    apagar: &mut Apagar<'_>,
    escrever: &mut Escrever<'_>,
) -> Desenho {
    let largura = f64::from(tela.largura);
    let maiusculas = pagina_em_maiusculas(itens);
    // As falas chegam ao `apagar` já limpas e `todos` traz a própria fala idêntica à entregue.
    let limpos: Vec<Item> = itens
        .iter()
        .map(|i| Item {
            texto: limpar_texto(&i.texto),
            ..i.clone()
        })
        .collect();
    let mut ordem: Vec<usize> = (0..itens.len()).collect();
    // Estável, como o `sort` do V8: empate de área mantém a ordem de entrada.
    ordem.sort_by(|a, b| area(&itens[*b].caixa).total_cmp(&area(&itens[*a].caixa)));

    struct Feita {
        caixa: Caixa,
        origem: String,
    }
    let mut feitas: Vec<Feita> = Vec::new();
    let mut colocadas: Vec<(usize, Lugar, String)> = Vec::new();
    let mut diagnosticos: Vec<Diagnostico> = Vec::new();
    let mut desenhadas: Vec<usize> = Vec::new();

    for indice in ordem {
        let bruto = &itens[indice];
        let cx = (bruto.caixa[0] + bruto.caixa[2]) / 2.0;
        let cy = (bruto.caixa[1] + bruto.caixa[3]) / 2.0;
        // Pedaço solto dentro de um balão já desenhado: já está na tradução dele.
        let pedaco = feitas.iter().any(|f| {
            let b = &f.caixa;
            if !(cx >= b[0]
                && cx <= b[2]
                && cy >= b[1]
                && cy <= b[3]
                && area(&bruto.caixa) < area(b) * 0.25)
            {
                return false;
            }
            let minhas = palavras_de(ou(&bruto.origem, &bruto.texto));
            let delas: HashSet<String> = palavras_de(&f.origem).into_iter().collect();
            minhas.is_empty()
                || minhas.iter().filter(|p| delas.contains(*p)).count() as f64
                    >= minhas.len() as f64 * 0.6
        });
        if pedaco {
            continue;
        }
        let item = &limpos[indice];
        if item.texto.is_empty() || item.linhas.is_empty() || propaganda(&bruto.origem) {
            continue;
        }
        let mut alturas: Vec<f64> = item.linhas.iter().map(|l| l[3] - l[1]).collect();
        alturas.sort_by(f64::total_cmp);
        let altura_linha = alturas[alturas.len() / 2];
        // Letra miúda solta sobre o desenho é marca d'água ou assinatura.
        if item.tipo == Tipo::Texto && altura_linha < largura * 0.026 {
            continue;
        }
        let (lugar, mut diag) = apagar(&mut tela, item, &limpos);
        diag.caixa = bruto.caixa;
        diag.origem = bruto.origem.clone();
        // Só a fala com miolo achado conta como balão desenhado (a juntada nunca tem miolo).
        if lugar.livre.is_some() && !lugar.juntado {
            feitas.push(Feita {
                caixa: [
                    f64::from(lugar.x1),
                    f64::from(lugar.y1),
                    f64::from(lugar.x2),
                    f64::from(lugar.y2),
                ],
                origem: ou(&bruto.origem, &bruto.texto).to_string(),
            });
        }
        let origem = ou(&bruto.origem, &item.texto);
        let rotulo = if em_maiusculas(maiusculas, item.juntado, origem) {
            item.texto.to_uppercase()
        } else {
            item.texto.clone()
        };
        colocadas.push((diagnosticos.len(), lugar, rotulo));
        diagnosticos.push(diag);
        desenhadas.push(indice);
    }
    let apagada = opcoes.guardar_apagada.then(|| tela.clone());
    if opcoes.letras {
        for (d, lugar, rotulo) in &colocadas {
            let escrita = escrever(&mut tela, rotulo, lugar);
            diagnosticos[*d].size = escrita.tamanho;
            diagnosticos[*d].overflow = escrita.fora;
        }
    }
    Desenho {
        tela,
        apagada,
        diagnosticos,
        desenhadas,
    }
}

/// Desenha a página com as peças de verdade: `apagar` para todas as falas, depois `escrever`.
pub fn desenhar(tela: Tela, itens: &[Item], opcoes: &Opcoes) -> Desenho {
    // O detector lê a página como veio, não a que já foi apagada.
    let original = opcoes.modelos.then(|| tela.clone());
    let mut modelos: Option<Box<dyn Modelos + '_>> = original.as_ref().and_then(modelos_da_pagina);
    desenhar_com(
        tela,
        itens,
        opcoes,
        &mut |t, i, todos| {
            let m: Option<&mut dyn Modelos> = match modelos.as_mut() {
                Some(b) => Some(&mut **b),
                None => None,
            };
            apagar(t, i, todos, m)
        },
        &mut |t, r, l| escrever(t, r, l),
    )
}

/// A página decodificada como a versão anterior do KOMA (`rotate`, sem alfa, sRGB).
pub fn decodificar(bytes: &[u8]) -> Res<Tela> {
    let p = decodificar_rgb(bytes).map_err(|e| ErroDesenho(e.0))?;
    if p.canais != 3 {
        return Err(erro("a página não saiu em RGB"));
    }
    Ok(Tela {
        largura: p.largura,
        altura: p.altura,
        rgb: p.dados,
    })
}

/// JPEG qualidade 90.
// shortcut: o codificador do crate `image`, não o mozjpeg da versão anterior do KOMA (o arquivo sai um pouco
// maior); trocar por um codificador melhor se o tamanho importar.
pub fn jpeg(tela: &Tela) -> Res<Vec<u8>> {
    let mut saida = Vec::new();
    // D-023: o JPEG não passa de 65535 px por lado (a versão anterior do KOMA falha aqui); a tira longa sai PNG.
    if tela.largura > 65_535 || tela.altura > 65_535 {
        image::codecs::png::PngEncoder::new(&mut saida)
            .write_image(
                &tela.rgb,
                tela.largura,
                tela.altura,
                ExtendedColorType::Rgb8,
            )
            .map_err(erro)?;
        return Ok(saida);
    }
    JpegEncoder::new_with_quality(&mut saida, 90)
        .encode(
            &tela.rgb,
            tela.largura,
            tela.altura,
            ExtendedColorType::Rgb8,
        )
        .map_err(erro)?;
    Ok(saida)
}

/// `renderPage`: os bytes originais e as falas viram o JPEG da página traduzida.
pub fn renderizar_pagina(original: &[u8], itens: &[Item]) -> Res<Vec<u8>> {
    let tela = decodificar(original)?;
    jpeg(&desenhar(tela, itens, &Opcoes::default()).tela)
}

// ---- o arquivo e o banco (`renderWorkPage`) ----

/// `Date.now().toString(36)`.
fn base36(mut n: u64) -> String {
    const D: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut s = Vec::new();
    loop {
        s.push(D[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

/// O que foi desenhado: se a tradução ou a leitura mudar durante o desenho, a página continua
/// marcada para desenhar de novo.
fn instantaneo(banco: &Connection, imagem: i64) -> Res<String> {
    let ocr: Option<Option<String>> = banco
        .query_row(
            "SELECT ocr_json FROM work_pages WHERE image_id=?",
            [imagem],
            |r| r.get(0),
        )
        .optional()
        .map_err(erro)?;
    Ok(format!("{:?}|{ocr:?}", work_page_items(banco, imagem)?))
}

/// `renderWorkPage` com o desenho trocável (os testes não passam pelas peças A, L e M).
pub(crate) fn render_com(banco: &Connection, imagem: i64, desenhar: &Desenhista<'_>) -> Res<()> {
    let linha: Option<(String, i64)> = banco
        .query_row(
            "SELECT original_path, order_index FROM section_images WHERE id=?",
            [imagem],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(erro)?;
    let Some((caminho, ordem)) = linha else {
        return Ok(());
    };
    let original = fs::read(&caminho).map_err(erro)?;
    let desenhado = instantaneo(banco, imagem)?;
    let saida = desenhar(&original, &work_page_items(banco, imagem)?)?;
    let pasta = Path::new(&caminho)
        .parent()
        .and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| erro(format!("caminho da página sem pasta: {caminho}")))?
        .join("translated");
    fs::create_dir_all(&pasta).map_err(erro)?;
    let prefixo = format!("{:04}-", ordem + 1);
    // Nome com versão: o leitor guarda imagens em cache pelo endereço.
    let ext = if saida.starts_with(b"\x89PNG") {
        "png"
    } else {
        "jpg"
    };
    let nome = format!("{prefixo}{}.{ext}", base36(agora_ms().max(0) as u64));
    let alvo = pasta.join(&nome);
    let parcial = pasta.join(format!("{nome}.partial"));
    fs::write(&parcial, saida).map_err(erro)?;
    fs::rename(&parcial, &alvo).map_err(erro)?;
    banco
        .execute(
            "UPDATE section_images SET translated_path=? WHERE id=?",
            rusqlite::params![alvo.to_string_lossy(), imagem],
        )
        .map_err(erro)?;
    let velha = i64::from(instantaneo(banco, imagem)? != desenhado);
    banco
        .execute(
            "UPDATE work_pages SET render_stale=? WHERE image_id=?",
            rusqlite::params![velha, imagem],
        )
        .map_err(erro)?;
    // Versões anteriores da mesma página (inclusive de traduções refeitas). Só as mais velhas
    // que esta e que o banco não aponta: outro desenho da mesma página pode estar no meio.
    let atual: Option<String> = banco
        .query_row(
            "SELECT translated_path FROM section_images WHERE id=?",
            [imagem],
            |r| r.get(0),
        )
        .map_err(erro)?;
    let quando = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).ok();
    let meu = quando(&alvo);
    for entrada in fs::read_dir(&pasta).map_err(erro)?.flatten() {
        let outro = entrada.file_name().to_string_lossy().into_owned();
        let caminho = entrada.path();
        if outro.starts_with(&prefixo)
            && !outro.ends_with(".partial")
            && caminho != alvo
            && quando(&caminho) < meu
            && atual.as_deref() != Some(&*caminho.to_string_lossy())
        {
            let _ = fs::remove_file(caminho);
        }
    }
    Ok(())
}

/// `renderWorkPage(db, imageId)`.
pub fn render_work_page(banco: &Connection, imagem: i64) -> Res<()> {
    render_com(banco, imagem, &|original, itens| {
        renderizar_pagina(original, itens)
    })
}

// ---- a fila (render.ts) ----

fn ids(banco: &Connection, sql: &str, parametros: Vec<i64>) -> Res<Vec<i64>> {
    let mut st = banco.prepare(sql).map_err(erro)?;
    st.query_map(params_from_iter(parametros), |r| r.get(0))
        .map_err(erro)?
        .collect::<Result<_, _>>()
        .map_err(erro)
}

fn marcas(excluidas: &[i64]) -> String {
    if excluidas.is_empty() {
        String::new()
    } else {
        vec!["?"; excluidas.len()].join(",")
    }
}

/// `clearEmptyRenders`: página marcada para redesenhar sem fala traduzida não tem o que
/// desenhar e não pode ficar contando como revisão pendente.
pub fn clear_empty_renders(banco: &Connection) -> Res<()> {
    banco
        .execute(
            "UPDATE work_pages SET render_stale=0 WHERE render_stale=1 AND upgrade_pending=0
    AND NOT EXISTS(SELECT 1 FROM section_image_ocr_items o WHERE o.section_image_id=work_pages.image_id AND TRIM(o.translated_text)<>'')",
            [],
        )
        .map_err(erro)?;
    Ok(())
}

/// `nextPagesToRender`: páginas traduzidas cuja imagem final ainda não existe, só depois que o
/// capítulo termina de ser preparado. D-023: obra pausada fica fora já na consulta; filtrar
/// depois do `LIMIT` deixava as páginas dela na frente e travava o desenho das outras obras.
/// O `p.id IN (...)` repete a condição da imagem final pelos índices parciais, para não ler
/// todas as páginas (com o OCR de cada uma) a cada volta.
pub fn next_pages_to_render(banco: &Connection, excluidas: &[i64], limite: i64) -> Res<Vec<i64>> {
    let filtro = if excluidas.is_empty() {
        String::new()
    } else {
        format!("AND i.id NOT IN ({})", marcas(excluidas))
    };
    let sql = format!(
        "SELECT i.id FROM work_pages p JOIN work_chapters c ON c.id=p.chapter_id JOIN works w ON w.id=c.work_id JOIN section_images i ON i.id=p.image_id
    WHERE p.state IN ('ready','review') AND p.upgrade_pending=0 AND p.ocr_json LIKE '%\"lines\"%' AND NOT {MESMA_LINGUA_SQL} AND (i.translated_path IS NULL OR p.render_stale=1)
    AND p.id IN (SELECT pp.id FROM section_images ii JOIN work_pages pp ON pp.image_id=ii.id WHERE ii.translated_path IS NULL UNION ALL SELECT id FROM work_pages WHERE render_stale=1)
    AND c.state NOT IN ('downloading','ocr','translating') AND w.paused=0
    AND EXISTS(SELECT 1 FROM section_image_ocr_items o WHERE o.section_image_id=i.id AND TRIM(o.translated_text)<>'')
    {filtro}
    ORDER BY c.work_id, c.position, p.page_index LIMIT ?"
    );
    let mut parametros = excluidas.to_vec();
    parametros.push(limite);
    ids(banco, &sql, parametros)
}

/// `pendingRenderPages`: páginas do capítulo com tradução que ainda não viraram imagem final.
pub fn pending_render_pages(banco: &Connection, capitulo: i64, excluidas: &[i64]) -> Res<i64> {
    let filtro = if excluidas.is_empty() {
        String::new()
    } else {
        format!("AND i.id NOT IN ({})", marcas(excluidas))
    };
    let sql = format!(
        "SELECT COUNT(*) AS n FROM work_pages p JOIN work_chapters c ON c.id=p.chapter_id JOIN works w ON w.id=c.work_id JOIN section_images i ON i.id=p.image_id
    WHERE p.chapter_id=? AND p.state IN ('ready','review') AND p.ocr_json LIKE '%\"lines\"%' AND NOT {MESMA_LINGUA_SQL} AND i.translated_path IS NULL
    AND EXISTS(SELECT 1 FROM section_image_ocr_items o WHERE o.section_image_id=i.id AND TRIM(o.translated_text)<>'')
    {filtro}"
    );
    let mut parametros = vec![capitulo];
    parametros.extend_from_slice(excluidas);
    banco
        .query_row(&sql, params_from_iter(parametros), |r| r.get(0))
        .map_err(erro)
}

/// `chaptersDoneRendering`: capítulos que esperavam o desenho das páginas e já podem ficar
/// prontos.
pub fn chapters_done_rendering(banco: &Connection, excluidas: &[i64]) -> Res<Vec<i64>> {
    let mut prontos = Vec::new();
    for capitulo in ids(
        banco,
        "SELECT id FROM work_chapters WHERE state='rendering'",
        vec![],
    )? {
        if pending_render_pages(banco, capitulo, excluidas)? == 0 {
            prontos.push(capitulo);
        }
    }
    Ok(prontos)
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::banco::teste::banco;
    use crate::desenho::Metodo;
    use std::cell::RefCell;

    fn item(caixa: Caixa, texto: &str, origem: &str, tipo: Tipo) -> Item {
        Item {
            caixa,
            texto: texto.into(),
            origem: origem.into(),
            tipo,
            linhas: vec![[
                caixa[0] + 2.0,
                caixa[1] + 2.0,
                caixa[2] - 2.0,
                caixa[3] - 2.0,
            ]],
            juntado: false,
        }
    }

    fn tela(l: u32, a: u32) -> Tela {
        Tela {
            largura: l,
            altura: a,
            rgb: vec![255; (l * a * 3) as usize],
        }
    }

    fn lugar(c: Caixa, livre: bool) -> Lugar {
        Lugar {
            x1: c[0] as i32,
            y1: c[1] as i32,
            x2: c[2] as i32,
            y2: c[3] as i32,
            livre: livre.then(Vec::new),
            original: c,
            altura_linha: 10.0,
            fundo: [255; 3],
            tinta: None,
            liso: true,
            juntado: false,
        }
    }

    #[test]
    fn limpa_o_texto_como_o_atual() {
        assert_eq!(limpar_texto("  Olá  \n—\n_\nmundo "), "Olá mundo");
        assert_eq!(limpar_texto("你 Olá 好\n 好 oi"), "Olá oi");
        assert_eq!(limpar_texto("好"), "");
        assert_eq!(limpar_texto("Olá 好 \n"), "Olá");
        assert_eq!(limpar_texto("a\u{FEFF}"), "a");
        assert_eq!(limpar_texto("\n\n"), "");
    }

    #[test]
    fn maiusculas_do_atual() {
        assert_eq!(parte_maiuscula("Hi!"), -1.0);
        assert_eq!(parte_maiuscula("HELLO there"), 5.0 / 10.0);
        assert_eq!(palavras_de("a BC dEf g hij"), ["BC", "DEF", "HIJ"]);
        // Mediana ≥ 0,6 liga a página.
        let a = item([0.0, 0.0, 10.0, 10.0], "x", "HELLO THERE", Tipo::Balao);
        let b = item([0.0, 0.0, 10.0, 10.0], "x", "WHO ARE YOU", Tipo::Balao);
        let c = item([0.0, 0.0, 10.0, 10.0], "x", "troUBlEsoME", Tipo::Balao);
        assert!(pagina_em_maiusculas(&[a, b, c]));
        let d = item([0.0, 0.0, 10.0, 10.0], "x", "Hello there", Tipo::Balao);
        assert!(!pagina_em_maiusculas(&[d]));
        // Fala curta: só vale com tudo em maiúsculas.
        assert!(em_maiusculas(false, false, "YUP!"));
        assert!(!em_maiusculas(false, false, "Yup!"));
        // Com a página toda em maiúsculas, vale ter letras suficientes ou estar toda em caixa alta.
        assert!(em_maiusculas(true, false, "Hello there"));
        assert!(!em_maiusculas(true, false, "Yup!"));
        assert!(em_maiusculas(true, false, "YUP!"));
        // Fala juntada ignora a página.
        assert!(!em_maiusculas(true, true, "Hello there"));
    }

    #[test]
    fn laco_apaga_tudo_antes_de_escrever() {
        let itens = vec![
            item([0.0, 0.0, 20.0, 20.0], "pequeno", "SMALL", Tipo::Balao),
            item([30.0, 0.0, 100.0, 60.0], "grande", "BIG", Tipo::Balao),
            item([0.0, 70.0, 10.0, 80.0], "", "VAZIO", Tipo::Balao),
        ];
        let passos = RefCell::new(Vec::<String>::new());
        let r = desenhar_com(
            tela(120, 100),
            &itens,
            &Opcoes {
                guardar_apagada: true,
                ..Opcoes::default()
            },
            &mut |_, i, todos| {
                passos.borrow_mut().push(format!("apagar {}", i.texto));
                assert_eq!(todos.len(), 3);
                assert!(todos.contains(i));
                let mut d = Diagnostico {
                    metodo: Some(Metodo::Balao),
                    ..Diagnostico::default()
                };
                d.residue = 0.5;
                (lugar(i.caixa, true), d)
            },
            &mut |_, rotulo, l| {
                passos.borrow_mut().push(format!("escrever {rotulo}"));
                Escrita {
                    tamanho: f64::from(l.x2),
                    linhas: 1,
                    fora: 0.25,
                }
            },
        );
        // Maior caixa primeiro, tudo apagado antes de escrever; a fala vazia fica de fora.
        assert_eq!(
            *passos.borrow(),
            [
                "apagar grande",
                "apagar pequeno",
                "escrever GRANDE",
                "escrever PEQUENO"
            ]
        );
        assert_eq!(r.desenhadas, [1, 0]);
        assert_eq!(r.diagnosticos[0].caixa, [30.0, 0.0, 100.0, 60.0]);
        assert_eq!(r.diagnosticos[0].origem, "BIG");
        assert_eq!(r.diagnosticos[0].size, 100.0);
        assert_eq!(r.diagnosticos[0].overflow, 0.25);
        assert_eq!(r.diagnosticos[0].residue, 0.5);
        assert!(r.apagada.is_some());
    }

    #[test]
    fn laco_sem_letras_nao_escreve() {
        let itens = vec![item([0.0, 0.0, 20.0, 20.0], "oi", "HI", Tipo::Balao)];
        let r = desenhar_com(
            tela(40, 40),
            &itens,
            &Opcoes {
                letras: false,
                ..Opcoes::default()
            },
            &mut |_, i, _| (lugar(i.caixa, false), Diagnostico::default()),
            &mut |_, _, _| panic!("não escreve"),
        );
        assert_eq!(r.diagnosticos.len(), 1);
        assert!(r.apagada.is_none());
    }

    #[test]
    fn laco_pula_pedaco_de_balao_ja_desenhado_e_miudezas() {
        let mut sem_linhas = item([200.0, 0.0, 240.0, 20.0], "sem", "NO LINES", Tipo::Balao);
        sem_linhas.linhas.clear();
        let itens = vec![
            item([0.0, 0.0, 100.0, 100.0], "olá", "HELLO THERE", Tipo::Balao),
            // Dentro do balão grande (centro dentro, área < 25%) e palavra do original dele.
            item([40.0, 40.0, 50.0, 50.0], "olá", "HELLO", Tipo::Texto),
            // Dentro do balão grande, mas palavra própria: é desenhada.
            item([40.0, 60.0, 50.0, 70.0], "xis", "OTHER", Tipo::Balao),
            // Texto livre miúdo (linha < 2,6% da largura 400): assinatura.
            item([300.0, 0.0, 320.0, 4.0], "ass", "SIGN", Tipo::Texto),
            // Propaganda.
            item(
                [300.0, 50.0, 380.0, 80.0],
                "x",
                "www.example-scans.com",
                Tipo::Balao,
            ),
            sem_linhas,
        ];
        let vistos = RefCell::new(Vec::<String>::new());
        let r = desenhar_com(
            tela(400, 120),
            &itens,
            &Opcoes::default(),
            &mut |_, i, _| {
                vistos.borrow_mut().push(i.texto.clone());
                // O miolo achado põe o balão grande em `feitas`.
                (lugar(i.caixa, true), Diagnostico::default())
            },
            &mut |_, _, _| Escrita::default(),
        );
        assert_eq!(*vistos.borrow(), ["olá", "xis"]);
        assert_eq!(r.desenhadas, [0, 2]);
    }

    #[test]
    fn so_conta_como_desenhada_a_fala_com_miolo() {
        // Sem miolo (`livre` vazio), o pedaço dentro do balão grande NÃO é pulado.
        let itens = vec![
            item([0.0, 0.0, 100.0, 100.0], "olá", "HELLO THERE", Tipo::Balao),
            item([40.0, 40.0, 50.0, 50.0], "olá", "HELLO", Tipo::Balao),
        ];
        let n = RefCell::new(0);
        desenhar_com(
            tela(400, 120),
            &itens,
            &Opcoes::default(),
            &mut |_, i, _| {
                *n.borrow_mut() += 1;
                (lugar(i.caixa, false), Diagnostico::default())
            },
            &mut |_, _, _| Escrita::default(),
        );
        assert_eq!(*n.borrow(), 2);
    }

    #[test]
    fn rotulo_em_maiusculas() {
        let itens = vec![item(
            [0.0, 0.0, 50.0, 50.0],
            "olá, mundo!",
            "HELLO WORLD!",
            Tipo::Balao,
        )];
        let rotulos = RefCell::new(Vec::<String>::new());
        desenhar_com(
            tela(100, 100),
            &itens,
            &Opcoes::default(),
            &mut |_, i, _| (lugar(i.caixa, false), Diagnostico::default()),
            &mut |_, r, _| {
                rotulos.borrow_mut().push(r.into());
                Escrita::default()
            },
        );
        assert_eq!(*rotulos.borrow(), ["OLÁ, MUNDO!"]);
    }

    #[test]
    fn base36_do_javascript() {
        assert_eq!(base36(0), "0");
        assert_eq!(base36(35), "z");
        assert_eq!(base36(36), "10");
        assert_eq!(base36(1_764_800_000_000), "miqkcr28");
    }

    #[test]
    fn jpeg_decodifica_de_volta() {
        let t = tela(32, 16);
        let bytes = jpeg(&t).unwrap();
        assert_eq!(&bytes[..2], [0xFF, 0xD8]);
        let img = image::load_from_memory(&bytes).unwrap();
        assert_eq!((img.width(), img.height()), (32, 16));
    }

    #[test]
    fn pagina_longa_demais_sai_png() {
        let bytes = jpeg(&tela(1, 70_000)).unwrap();
        assert!(bytes.starts_with(b"\x89PNG"));
        let img = image::load_from_memory(&bytes).unwrap();
        assert_eq!((img.width(), img.height()), (1, 70_000));
    }

    /// Obra com três capítulos e páginas em cada estado da fila.
    fn semear_fila(c: &Connection) {
        c.execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO works (id,user_id,source,source_id,title,metadata_json,created_at,updated_at,target_language)
               VALUES (1,1,'s','1','Obra','{}','t','t','pt-br');
             INSERT INTO work_chapters (id,work_id,chapter_key,source_id,title,language,position,page_count,state,created_at,updated_at) VALUES
               (1,1,'a','a','A','en',1,3,'rendering','t','t'),
               (2,1,'b','b','B','en',2,1,'translating','t','t'),
               (3,1,'c','c','C','pt-BR',3,1,'ready','t','t'),
               (4,1,'d','d','D','en',4,1,'ready','t','t');
             INSERT INTO section_images (id,section_id,order_index,original_name,mime,size_bytes,original_path,translated_path,created_at,updated_at) VALUES
               (1,1,0,'a','image/png',1,'/x/original/1.png',NULL,'t','t'),
               (2,1,1,'a','image/png',1,'/x/original/2.png','/x/translated/2.jpg','t','t'),
               (3,1,2,'a','image/png',1,'/x/original/3.png','/x/translated/3.jpg','t','t'),
               (4,1,0,'b','image/png',1,'/x/original/4.png',NULL,'t','t'),
               (5,1,0,'c','image/png',1,'/x/original/5.png',NULL,'t','t'),
               (6,1,0,'d','image/png',1,'/x/original/6.png',NULL,'t','t');
             INSERT INTO work_pages (chapter_id,page_index,source_file,image_id,state,ocr_json,render_stale,upgrade_pending) VALUES
               (1,0,'1',1,'ready','[{\"lines\":[]}]',0,0),
               (1,1,'2',2,'review','[{\"lines\":[]}]',1,0),
               (1,2,'3',3,'ready','[{\"lines\":[]}]',1,1),
               (2,0,'4',4,'ready','[{\"lines\":[]}]',0,0),
               (3,0,'5',5,'ready','[{\"lines\":[]}]',0,0),
               (4,0,'6',6,'ready','[{\"lines\":[]}]',1,0);
             INSERT INTO section_image_ocr_items (section_image_id,det_id,x1,y1,x2,y2,ocr_text,translated_text,created_at) VALUES
               (1,0,0,0,1,1,'a','oi','t'),(2,0,0,0,1,1,'a','oi','t'),(3,0,0,0,1,1,'a','oi','t'),
               (4,0,0,0,1,1,'a','oi','t'),(5,0,0,0,1,1,'a','oi','t'),(6,0,0,0,1,1,'a','  ','t');",
        )
        .unwrap();
    }

    #[test]
    fn fila_do_atual() {
        let c = banco();
        semear_fila(&c);
        // 1: nunca desenhada. 2: desatualizada. 3: upgrade pendente. 4: capítulo traduzindo.
        // 5: já está em português. 6: tradução em branco.
        assert_eq!(next_pages_to_render(&c, &[], 10).unwrap(), [1, 2]);
        assert_eq!(next_pages_to_render(&c, &[1], 10).unwrap(), [2]);
        assert_eq!(next_pages_to_render(&c, &[], 1).unwrap(), [1]);
        // Só as sem imagem final: a 1 (a 4 conta, mas o capítulo ainda traduz, e a 5 é em português).
        assert_eq!(pending_render_pages(&c, 1, &[]).unwrap(), 1);
        assert_eq!(pending_render_pages(&c, 1, &[1]).unwrap(), 0);
        assert_eq!(pending_render_pages(&c, 2, &[]).unwrap(), 1);
        assert_eq!(pending_render_pages(&c, 3, &[]).unwrap(), 0);
        assert_eq!(chapters_done_rendering(&c, &[]).unwrap(), Vec::<i64>::new());
        assert_eq!(chapters_done_rendering(&c, &[1]).unwrap(), [1]);
        // Obra pausada não ocupa as vagas da fila (D-023).
        c.execute("UPDATE works SET paused=1", []).unwrap();
        assert_eq!(next_pages_to_render(&c, &[], 1).unwrap(), Vec::<i64>::new());
        // Página 6 está desatualizada e sem fala traduzida: deixa de ficar na fila.
        clear_empty_renders(&c).unwrap();
        let velhas: Vec<i64> = ids(
            &c,
            "SELECT image_id FROM work_pages WHERE render_stale=1 ORDER BY id",
            vec![],
        )
        .unwrap();
        assert_eq!(velhas, [2, 3]);
    }

    #[test]
    fn render_work_page_grava_nome_banco_e_limpa() {
        let c = banco();
        c.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        let raiz = std::env::temp_dir().join(format!("koma-pagina-{}", agora_ms()));
        let original = raiz.join("secao").join("original");
        fs::create_dir_all(&original).unwrap();
        let arquivo = original.join("0001.png");
        fs::write(&arquivo, b"png").unwrap();
        let traduzida = raiz.join("secao").join("translated");
        fs::create_dir_all(&traduzida).unwrap();
        fs::write(traduzida.join("0004-velha.jpg"), b"x").unwrap();
        fs::write(traduzida.join("0005-outra.jpg"), b"x").unwrap();
        c.execute(
            "INSERT INTO section_images (id,section_id,order_index,original_name,mime,size_bytes,original_path,created_at,updated_at) VALUES (7,1,3,'a','image/png',1,?,'t','t')",
            [arquivo.to_string_lossy()],
        )
        .unwrap();
        c.execute_batch(
            "INSERT INTO works (id,user_id,source,source_id,title,metadata_json,created_at,updated_at) VALUES (1,1,'s','1','Obra','{}','t','t');
             INSERT INTO work_chapters (id,work_id,chapter_key,source_id,title,language,position,page_count,created_at,updated_at) VALUES (1,1,'a','a','A','en',1,1,'t','t');
             INSERT INTO work_pages (chapter_id,page_index,source_file,image_id,state,ocr_json,render_stale,height) VALUES (1,0,'1',7,'ready','[]',1,10);
             INSERT INTO section_image_ocr_items (section_image_id,det_id,x1,y1,x2,y2,ocr_text,translated_text,created_at) VALUES (7,0,0,0,1,1,'a','oi','t');",
        )
        .unwrap();
        // Desenho que não mexe em nada: a página fica em dia.
        render_com(&c, 7, &|bytes, itens| {
            assert_eq!(bytes, b"png");
            assert_eq!(itens.len(), 1);
            Ok(b"jpg".to_vec())
        })
        .unwrap();
        let alvo: String = c
            .query_row(
                "SELECT translated_path FROM section_images WHERE id=7",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let nome = Path::new(&alvo)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(
            nome.starts_with("0004-") && nome.ends_with(".jpg"),
            "{nome}"
        );
        assert_eq!(Path::new(&alvo).parent().unwrap(), traduzida);
        assert_eq!(fs::read(&alvo).unwrap(), b"jpg");
        // A versão anterior da mesma página sai; a de outra página fica; nada de `.partial`.
        assert!(!traduzida.join("0004-velha.jpg").exists());
        assert!(traduzida.join("0005-outra.jpg").exists());
        assert_eq!(fs::read_dir(&traduzida).unwrap().count(), 2);
        let velha: i64 = c
            .query_row(
                "SELECT render_stale FROM work_pages WHERE image_id=7",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(velha, 0);
        // A tradução muda durante o desenho: a página continua marcada.
        c.execute("UPDATE work_pages SET render_stale=1", [])
            .unwrap();
        render_com(&c, 7, &|_, _| {
            c.execute(
                "UPDATE section_image_ocr_items SET translated_text='tchau'",
                [],
            )
            .unwrap();
            Ok(b"jpg".to_vec())
        })
        .unwrap();
        let velha: i64 = c
            .query_row(
                "SELECT render_stale FROM work_pages WHERE image_id=7",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(velha, 1);
        // Página longa demais para JPEG (D-023): sai `.png` e a versão `.jpg` anterior some.
        render_com(&c, 7, &|_, _| Ok(b"\x89PNGx".to_vec())).unwrap();
        let alvo: String = c
            .query_row(
                "SELECT translated_path FROM section_images WHERE id=7",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(alvo.ends_with(".png"), "{alvo}");
        let nomes: Vec<_> = fs::read_dir(&traduzida)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("0004-"))
            .collect();
        assert_eq!(nomes.len(), 1, "{nomes:?}");
        // Imagem que não existe no banco: volta sem fazer nada.
        render_com(&c, 99, &|_, _| panic!("não desenha")).unwrap();
        fs::remove_dir_all(&raiz).unwrap();
    }

    /// A fila contra a versão anterior do KOMA, num banco de teste em que algumas páginas ficaram sem imagem
    /// final, desatualizadas, com upgrade pendente ou sem tradução, e alguns capítulos em
    /// `rendering` ou `translating` (`fila-atual.json`, tirado por um teste do vitest na cópia da
    /// referência sobre `db-fila.sqlite`).
    #[test]
    #[ignore = "precisa dos despejos da versão anterior do KOMA em ~/.cache/koma-rust/f6/p"]
    fn fila_bate_com_o_atual() {
        use serde_json::Value;
        let pasta = format!("{}/.cache/koma-rust/f6/p", std::env::var("HOME").unwrap());
        let ler = |nome: &str| -> Value {
            serde_json::from_str(&fs::read_to_string(format!("{pasta}/{nome}")).unwrap()).unwrap()
        };
        let lista = |v: &Value| -> Vec<i64> {
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_i64().unwrap())
                .collect()
        };
        let atual = ler("fila-atual.json");
        let c = Connection::open_with_flags(
            format!("{pasta}/db-fila.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let primeiras = lista(&atual["first"]);
        assert_eq!(next_pages_to_render(&c, &[], 1000).unwrap(), primeiras);
        assert_eq!(
            next_pages_to_render(&c, &[], 7).unwrap(),
            lista(&atual["limited"])
        );
        assert_eq!(
            next_pages_to_render(&c, &primeiras[..5], 20).unwrap(),
            lista(&atual["excluded"])
        );
        for (campo, excluidas) in [
            ("pending", &primeiras[..0]),
            ("pendingExcluded", &primeiras[..40]),
        ] {
            for (cap, n) in atual[campo].as_object().unwrap() {
                assert_eq!(
                    pending_render_pages(&c, cap.parse().unwrap(), excluidas).unwrap(),
                    n.as_i64().unwrap(),
                    "{campo} {cap}"
                );
            }
        }
        assert_eq!(
            chapters_done_rendering(&c, &[]).unwrap(),
            lista(&atual["done"])
        );
        assert_eq!(
            chapters_done_rendering(&c, &primeiras).unwrap(),
            lista(&atual["doneExcluded"])
        );
        // `clearEmptyRenders` numa cópia: as mesmas páginas ficam em dia.
        let copia = std::env::temp_dir().join(format!("koma-limpar-{}.sqlite", agora_ms()));
        fs::copy(format!("{pasta}/db-fila.sqlite"), &copia).unwrap();
        let w = Connection::open(&copia).unwrap();
        clear_empty_renders(&w).unwrap();
        let mut st = w
            .prepare("SELECT image_id, render_stale FROM work_pages ORDER BY id")
            .unwrap();
        let linhas: Vec<(Option<i64>, i64)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let esperado = ler("limpar-atual.json");
        let esperado = esperado.as_array().unwrap();
        assert_eq!(linhas.len(), esperado.len());
        let mudadas = linhas
            .iter()
            .zip(esperado)
            .filter(|((id, velha), e)| {
                assert_eq!(e["image_id"].as_i64(), *id);
                assert_eq!(e["render_stale"].as_i64(), Some(*velha));
                true
            })
            .count();
        eprintln!(
            "fila: {} páginas na fila, {} capítulos prontos, {mudadas} linhas de limpeza iguais",
            primeiras.len(),
            lista(&atual["done"]).len()
        );
        drop(st);
        drop(w);
        fs::remove_file(copia).unwrap();
    }
}
