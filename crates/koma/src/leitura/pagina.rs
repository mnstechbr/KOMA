//! A leitura de uma página inteira (spec-reading §7–§13), montada com as peças da onda 1: balões do
//! modelo de página, linhas do DBNet, leitura das linhas, recorte inteiro, janelas de tiras altas, recuperação
//! e cores. Também as entradas da fila (§14.1) e a gravação no banco (§14.2–14.3).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rusqlite::{Connection, params};

use super::baloes::{self, Caixa, expandir, limitar, unir_partidas};
use super::cores;
use super::ctc::{ctc_decodificar, largura_reconhecedor, normalizar, pontuar_texto};
use super::filtros::{
    Ambiente, Lida, Lidas, Retangulo, ambiente, arredondar_linha, coreana, e_fala, latina,
    ler_linhas, letras_numeros, max_js, max_lista, mediana, min_js, min_lista, overlap_ratio,
    parte_livre_aceita, recorte_linha, round_js, texto_mantido, unir_linhas, variante_estilizada,
};
use super::linhas::{CaixaTexto, agrupar, componentes, mapa_de_fileiras};
use super::mapa::{BALAO, LADO, Mapa};
use super::ordem::{agrupar_janelas, da_direita, ordenar_deteccoes, remover_repetidas};
use super::pixels::{
    self, Imagem, LIMITE_PADRAO, LIMITE_PAGINA, Origem, amostra_cor, cinza, decodificar_rgb,
    recortar, recortar_pagina, recuperacao,
};
use super::promo::propaganda;
use super::recursos::{altura_linha, largura_max_linha};
use super::saida::{Deteccao, legivel, ocr_json};
use super::segmentar::{Faixa, segmentar_linhas};
use super::sessoes::{Sessao, Sessoes};
use super::tensores::{
    Entrada, entrada_dbnet, entrada_reconhecedor, medida, tamanho_dbnet, texto_numero,
};
use super::{ErroLeitura, Pixels, Res};
use crate::banco::{agora_ms, iso};
use crate::desempenho::etapas::{ETAPAS, Etapa};
use crate::desempenho::ritmo::{VAGAS_OCR, ritmo};
use crate::traducao::json_js::{tamanho, trim};

fn erro(m: impl Into<String>) -> ErroLeitura {
    ErroLeitura(m.into())
}

/// A validação do `extract` do sharp: inteiro maior ou igual a zero (`-0` passa).
// shortcut: acima de u32::MAX o sharp aceitaria e o libvips daria outro erro; páginas nunca chegam
// perto disso, revisar se um dia vierem imagens desse tamanho.
fn inteiro(nome: &str, x: f64) -> Res<u32> {
    if x.is_finite() && x.fract() == 0.0 && x >= 0.0 && x <= f64::from(u32::MAX) {
        return Ok(x as u32);
    }
    Err(erro(format!(
        "Expected integer for {nome} but received {} of type number",
        texto_numero(x)
    )))
}

/// `extract({ left, top, width, height })`: confere os quatro na ordem do sharp.
fn extrair_ret([l, t, w, h]: [f64; 4]) -> Res<[u32; 4]> {
    Ok([
        inteiro("left", l)?,
        inteiro("top", t)?,
        inteiro("width", w)?,
        inteiro("height", h)?,
    ])
}

fn dims(forma: &[i64]) -> Vec<usize> {
    forma
        .iter()
        .map(|&d| usize::try_from(d).unwrap_or(0))
        .collect()
}

/// `prepareRecognitionInput`: a largura sai do tamanho da linha.
fn entrada_linha(img: &Imagem) -> Res<Entrada> {
    let (w, h) = img.tamanho()?;
    let largura = largura_reconhecedor(Some(w), Some(h), altura_linha(), largura_max_linha());
    entrada_reconhecedor(img.origem(), largura)
}

/// O recorte de uma faixa de `segmentTextLines`.
fn recortar_faixa(img: &Imagem, f: &Faixa) -> Res<Imagem> {
    recortar(
        img.origem(),
        f.x1,
        f.y1,
        f.x2.saturating_sub(f.x1).max(1),
        f.y2.saturating_sub(f.y1).max(1),
    )
}

/// Faixas da caixa alta `i` que nenhuma outra caixa do grupo cobre: as cobertas já foram lidas
/// por elas e repetiriam o texto.
fn faixas_livres<'a>(linhas: &[CaixaTexto], i: usize, faixas: &'a [Faixa]) -> Vec<&'a Faixa> {
    let topo = linhas[i].y1.floor();
    faixas
        .iter()
        .filter(|f| {
            let meio = topo + f64::from(f.y1 + f.y2) / 2.0;
            !(linhas.iter().enumerate()).any(|(j, l)| j != i && l.y1 <= meio && meio <= l.y2)
        })
        .collect()
}

/// Área da linha dentro do recorte (`within`).
fn dentro(l: &CaixaTexto, c: &Caixa) -> f64 {
    max_js(0.0, min_js(l.x2, c.x2) - max_js(l.x1, c.x1))
        * max_js(0.0, min_js(l.y2, c.y2) - max_js(l.y1, c.y1))
}

fn area(l: &CaixaTexto) -> f64 {
    max_js(1.0, (l.x2 - l.x1) * (l.y2 - l.y1))
}

/// A linha é do recorte quando mais da metade dela está dentro (`holds`).
fn segura(c: &Caixa, l: &CaixaTexto) -> bool {
    dentro(l, c) / area(l) > 0.5
}

/// Linha logo acima ou abaixo de outra do balão, do mesmo tamanho e alinhada (§7.2).
fn perto(o: &CaixaTexto, l: &CaixaTexto) -> bool {
    let altura = min_js(o.y2 - o.y1, l.y2 - l.y1);
    let vao = max_js(o.y1, l.y1) - min_js(o.y2, l.y2);
    let sobreposto = min_js(o.x2, l.x2) - max_js(o.x1, l.x1);
    vao <= altura * 0.5
        && sobreposto >= min_js(o.x2 - o.x1, l.x2 - l.x1) * 0.5
        && max_js(o.y2 - o.y1, l.y2 - l.y1) <= altura * 1.6
}

fn envolver(caixas: &[CaixaTexto]) -> Retangulo {
    [
        min_lista(caixas.iter().map(|c| c.x1)),
        min_lista(caixas.iter().map(|c| c.y1)),
        max_lista(caixas.iter().map(|c| c.x2)),
        max_lista(caixas.iter().map(|c| c.y2)),
    ]
}

fn arredondado(r: Retangulo) -> Retangulo {
    r.map(round_js)
}

fn nova(det_id: usize, cls: &str, conf: f64, caixa: Retangulo, texto: String) -> Deteccao {
    Deteccao {
        det_id,
        cls_name: cls.to_string(),
        conf,
        caixa,
        ocr_text: texto,
        ocr_error: String::new(),
        linhas: None,
        background: None,
        foreground: None,
        extras: Default::default(),
    }
}

/// Lê páginas com as sessões abertas, na língua do capítulo.
pub struct Leitor<'a> {
    sessoes: &'a Sessoes,
    lingua: &'a str,
    amb: &'static Ambiente,
}

impl<'a> Leitor<'a> {
    pub fn novo(sessoes: &'a Sessoes, lingua: &'a str) -> Self {
        Leitor {
            sessoes,
            lingua,
            amb: ambiente(),
        }
    }

    fn ler_com(&self, sessao: &Sessao, dic: &[String], e: Entrada) -> Res<(String, f64)> {
        let s = sessao.rodar(e)?;
        Ok(ctc_decodificar(&s.dados, &dims(&s.forma), dic))
    }

    /// `recognizeLineScored` (§9.3): coreano, latino primeiro, ou o principal com a troca pelo
    /// latino quando ele pontua mais.
    fn reconhecer(&self, img: &Imagem) -> Res<(String, f64)> {
        let s = self.sessoes;
        if coreana(self.lingua) {
            let Some(coreano) = &s.coreano else {
                return Err(erro("Modelo de OCR coreano não instalado."));
            };
            return self.ler_com(coreano, &s.dic.coreano, entrada_linha(img)?);
        }
        let e = entrada_linha(img)?;
        let mut latina_lida = None;
        if let Some(latino) = &s.latino
            && latina(self.lingua)
        {
            let r = self.ler_com(latino, &s.dic.latino, e.clone())?;
            if !trim(&r.0).is_empty() {
                return Ok(r);
            }
            // A mesma entrada no mesmo modelo dá a mesma leitura: guarda para não rodar de novo.
            latina_lida = Some(r);
        }
        let Some(latino) = &s.latino else {
            return self.ler_com(&s.rec, &s.dic.rec, e);
        };
        let principal = self.ler_com(&s.rec, &s.dic.rec, e.clone())?;
        if pontuar_texto(&principal.0) >= 10 {
            return Ok(principal);
        }
        let outra = match latina_lida {
            Some(r) => r,
            None => self.ler_com(latino, &s.dic.latino, e)?,
        };
        Ok(if pontuar_texto(&outra.0) > pontuar_texto(&principal.0) {
            outra
        } else {
            principal
        })
    }

    /// `readStylizedLine` (§8.1): duas variantes, cada uma em até 4 sublinhas.
    fn estilizada(&self, recorte: &Imagem) -> Res<String> {
        let variantes = [
            pixels::estilizada_a(recorte.origem())?,
            pixels::estilizada_b(recorte.origem())?,
        ];
        let mut melhor = String::new();
        for v in &variantes {
            let faixas = segmentar_linhas(&cinza(v.origem())?);
            let mut partes = Vec::new();
            for f in faixas.iter().take(4) {
                partes.push(self.reconhecer(&recortar_faixa(v, f)?)?);
            }
            if let Some(t) = variante_estilizada(&partes, &melhor) {
                melhor = t;
            }
        }
        Ok(melhor)
    }

    /// `readLines` sobre os pixels da página: recorta cada linha e lê (§8).
    fn ler_grupo(
        &self,
        origem: Origem<'_>,
        largura: f64,
        altura: f64,
        linhas: &[CaixaTexto],
    ) -> Lidas {
        let recortar_linha = |i: usize| -> Res<Imagem> {
            let [l, t, w, h] = extrair_ret(recorte_linha(&linhas[i], largura, altura))?;
            recortar_pagina(origem, l, t, w, h)
        };
        // Melhoria sobre a versão anterior do KOMA: quando o detector junta duas linhas numa caixa só, o
        // reconhecedor de linha não lê nada; a caixa alta é partida em faixas e cada uma é lida.
        // Só em escrita latina: chinês e japonês vêm em colunas, e partir em faixas piora.
        let tipica = mediana(linhas.iter().map(|l| l.y2 - l.y1).collect()).unwrap_or(0.0);
        let ler = |i: usize, img: &Imagem| -> Res<(String, f64)> {
            let alta = latina(self.lingua)
                && linhas.len() >= 3
                && linhas[i].y2 - linhas[i].y1 > tipica * 1.7;
            let faixas = if alta {
                segmentar_linhas(&cinza(img.origem())?)
            } else {
                Vec::new()
            };
            if faixas.len() >= 2 {
                let (mut partes, mut menor) = (Vec::new(), f64::INFINITY);
                for f in faixas_livres(linhas, i, &faixas).into_iter().take(4) {
                    let (t, s) = self.reconhecer(&recortar_faixa(img, f)?)?;
                    if !trim(&t).is_empty() {
                        partes.push(trim(&t).to_string());
                        menor = menor.min(s);
                    }
                }
                if !partes.is_empty() {
                    return Ok((partes.join("\n"), menor));
                }
            }
            self.reconhecer(img)
        };
        // O recorte da última linha lida serve à segunda leitura, que vem logo depois.
        let ultimo: RefCell<Option<(usize, Imagem)>> = RefCell::new(None);
        ler_linhas(
            linhas,
            self.lingua,
            self.amb,
            |i| {
                let img = recortar_linha(i)?;
                let r = ler(i, &img);
                *ultimo.borrow_mut() = Some((i, img));
                r
            },
            |i| match ultimo.borrow_mut().take() {
                Some((j, img)) if j == i => self.estilizada(&img),
                _ => self.estilizada(&recortar_linha(i)?),
            },
        )
    }

    /// `extractTextFromCrop` (§10.1): o balão inteiro, em faixas e depois de uma vez.
    fn texto_do_recorte(&self, entrada: Origem<'_>, c: &Caixa) -> Res<String> {
        let [l, t, w, h] = extrair_ret([
            max_js(0.0, c.x1.floor()),
            max_js(0.0, c.y1.floor()),
            max_js(1.0, (c.x2 - c.x1).floor()),
            max_js(1.0, (c.y2 - c.y1).floor()),
        ])?;
        let recorte = recortar_pagina(entrada, l, t, w, h)?;
        let faixas = segmentar_linhas(&cinza(recorte.origem())?);
        let mut lidas = Vec::new();
        for f in faixas.iter().take(8) {
            let (texto, score) = self.reconhecer(&recortar_faixa(&recorte, f)?)?;
            if e_fala(&texto, score, self.lingua, self.amb) {
                lidas.push(trim(&texto).to_string());
            }
        }
        let texto = normalizar(&lidas.join("\n"));
        if !texto.is_empty() {
            return Ok(texto);
        }
        let (texto, score) = self.reconhecer(&recorte)?;
        Ok(if e_fala(&texto, score, self.lingua, self.amb) {
            trim(&texto).to_string()
        } else {
            String::new()
        })
    }

    /// `extractTextBoxes` (§7) numa página ou janela, sobre os pixels já decodificados: a página é
    /// decodificada uma vez só.
    fn extrair(&self, raw: &Pixels) -> Res<Vec<Deteccao>> {
        let entrada = Origem::Pixels(raw);
        let amb = self.amb;
        let (lw, lh) = (f64::from(raw.largura), f64::from(raw.altura));
        let mut mapa = Mapa::novo(raw.largura, raw.altura, BALAO);
        let lado = LADO as i64;
        let mut rodar = |dados| {
            let e = Entrada {
                forma: [1, 3, lado, lado],
                dados,
            };
            self.sessoes
                .pagina
                .rodar(e)
                .map(|s| s.dados)
                .map_err(|e| e.0)
        };
        let manchas = mapa.faixa(raw, 0, raw.altura, &mut rodar).map_err(erro)?;
        let caixas = limitar(
            unir_partidas(&baloes::componentes(
                manchas,
                raw.largura as usize,
                raw.altura as usize,
                amb.detect_min_box_area,
            )),
            amb.detect_max_boxes,
        );
        let linhas = match &self.sessoes.det {
            Some(det) => {
                let (w, h) = tamanho_dbnet(raw.largura, raw.altura)?;
                let s = det.rodar(entrada_dbnet(entrada, raw.largura, raw.altura)?)?;
                componentes(&s.dados, w as usize, h as usize, lw, lh)
            }
            None => Vec::new(),
        };
        let n = linhas.len();
        let apart = Some(lw);
        let mapa = mapa_de_fileiras(&linhas, apart);
        let cortes: Vec<Caixa> = caixas
            .iter()
            .map(|c| expandir(c, lw, lh, amb.detect_margin))
            .collect();
        let livre: Vec<bool> = linhas
            .iter()
            .map(|l| !cortes.iter().any(|c| segura(c, l)))
            .collect();
        let mut usada = vec![false; n];
        let mut deteccoes: Vec<Deteccao> = Vec::new();
        let pagina = Origem::Pixels(raw);

        for (k, caixa) in caixas.iter().enumerate() {
            let corte = &cortes[k];
            let candidatas: Vec<usize> = (0..n)
                .filter(|&i| !usada[i] && segura(corte, &linhas[i]))
                .collect();
            let mut fileiras: Vec<usize> = Vec::new();
            for &i in &candidatas {
                if !fileiras.contains(&mapa.de[i]) {
                    fileiras.push(mapa.de[i]);
                }
            }
            // A fileira entra com o balão quando a maior parte dela está na caixa (§7.2).
            let mut dentro_: Vec<usize> = Vec::new();
            for f in fileiras {
                let fileira = &mapa.fileiras[f];
                let soltas: Vec<usize> = fileira
                    .iter()
                    .copied()
                    .filter(|&l| !segura(corte, &linhas[l]) && livre[l])
                    .collect();
                let minhas: Vec<usize> = fileira
                    .iter()
                    .copied()
                    .filter(|&l| segura(corte, &linhas[l]))
                    .collect();
                let parte = minhas
                    .iter()
                    .fold(0.0, |s, &l| s + dentro(&linhas[l], corte))
                    / minhas
                        .iter()
                        .chain(&soltas)
                        .fold(0.0, |s, &l| s + area(&linhas[l]));
                if parte >= 0.5 {
                    dentro_.extend(minhas);
                    dentro_.extend(soltas);
                }
            }
            dentro_.retain(|&l| !usada[l]);
            let mut cresceu = !dentro_.is_empty();
            while cresceu {
                cresceu = false;
                for l in 0..n {
                    if usada[l] || dentro_.contains(&l) || !livre[l] {
                        continue;
                    }
                    if dentro_.iter().any(|&o| perto(&linhas[o], &linhas[l])) {
                        dentro_.push(l);
                        cresceu = true;
                    }
                }
            }
            for &l in &dentro_ {
                usada[l] = true;
            }
            let sub: Vec<CaixaTexto> = dentro_.iter().map(|&l| linhas[l]).collect();
            let grupos: Vec<Vec<usize>> = if sub.len() > 1 {
                agrupar(&sub, apart).into_iter().map(|b| b.linhas).collect()
            } else {
                vec![(0..sub.len()).collect()]
            };

            // Dois balões vizinhos numa caixa só: cada grupo de linhas vira uma fala.
            if grupos.len() > 1 {
                for g in grupos {
                    let gl: Vec<CaixaTexto> = g.iter().map(|&i| sub[i]).collect();
                    let lidas = self.ler_grupo(pagina, lw, lh, &gl);
                    let texto = texto_mantido(&lidas.mantidas);
                    if texto.is_empty() {
                        continue;
                    }
                    let proprias: Vec<CaixaTexto> = (0..gl.len())
                        .filter(|i| !lidas.propaganda.contains(i))
                        .map(|i| gl[i])
                        .collect();
                    let mut d = nova(
                        deteccoes.len(),
                        "class_0",
                        caixa.conf,
                        arredondado(envolver(&proprias)),
                        texto,
                    );
                    d.linhas = Some(proprias.iter().map(arredondar_linha).collect());
                    deteccoes.push(d);
                }
                continue;
            }

            let lidas = if sub.is_empty() {
                Lidas::default()
            } else {
                self.ler_grupo(pagina, lw, lh, &sub)
            };
            let mut texto = texto_mantido(&lidas.mantidas);
            let mut proprias = sub.clone();
            if !lidas.propaganda.is_empty() {
                proprias = (0..sub.len())
                    .filter(|i| !lidas.propaganda.contains(i))
                    .map(|i| sub[i])
                    .collect();
                if proprias.is_empty() || lidas.propaganda.len() >= lidas.mantidas.len() {
                    continue;
                }
            }
            // Sem linhas próprias e com o texto da área já em outro balão: caixa repetida.
            let area_corte = [corte.x1, corte.y1, corte.x2, corte.y2];
            let tomada = sub.is_empty()
                && (!candidatas.is_empty()
                    || (0..n).any(|l| {
                        let c = &linhas[l];
                        usada[l] && overlap_ratio(&[c.x1, c.y1, c.x2, c.y2], &area_corte) > 0.3
                    }));
            if tomada {
                continue;
            }
            let mut falha = String::new();
            if texto.is_empty() {
                match self.texto_do_recorte(entrada, corte) {
                    Ok(t) => texto = t,
                    Err(e) => falha = e.0,
                }
            }
            let linhas_d = if proprias.is_empty() {
                let (w, h) = (caixa.x2 - caixa.x1, caixa.y2 - caixa.y1);
                vec![arredondar_linha(&CaixaTexto {
                    x1: caixa.x1 + w * 0.15,
                    y1: caixa.y1 + h * 0.15,
                    x2: caixa.x2 - w * 0.15,
                    y2: caixa.y2 - h * 0.15,
                    score: 0.0,
                })]
            } else {
                proprias.iter().map(arredondar_linha).collect()
            };
            let mut d = nova(
                deteccoes.len(),
                "class_0",
                caixa.conf,
                arredondado([caixa.x1, caixa.y1, caixa.x2, caixa.y2]),
                texto,
            );
            d.ocr_error = falha;
            d.linhas = Some(linhas_d);
            deteccoes.push(d);
        }

        // Texto fora dos balões (§7.3).
        let restantes: Vec<CaixaTexto> = (0..n).filter(|&l| !usada[l]).map(|l| linhas[l]).collect();
        for bloco in agrupar(&restantes, apart) {
            let gl: Vec<CaixaTexto> = bloco.linhas.iter().map(|&i| restantes[i]).collect();
            let lidas = self.ler_grupo(pagina, lw, lh, &gl);
            if propaganda(&texto_mantido(&lidas.mantidas))
                || (!lidas.propaganda.is_empty() && lidas.propaganda.len() >= lidas.mantidas.len())
            {
                continue;
            }
            let partes: Vec<Vec<usize>> = if lidas.mantidas.len() > 1 {
                let mantidas: Vec<CaixaTexto> =
                    lidas.mantidas.iter().map(|m| gl[m.linha]).collect();
                agrupar(&mantidas, apart)
                    .into_iter()
                    .map(|b| b.linhas)
                    .collect()
            } else {
                vec![(0..lidas.mantidas.len()).collect()]
            };
            for parte in partes {
                let ml: Vec<Lida> = lidas
                    .mantidas
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| parte.contains(i))
                    .map(|(_, m)| m.clone())
                    .collect();
                let texto = texto_mantido(&ml);
                let caixas_ml: Vec<CaixaTexto> = ml.iter().map(|m| gl[m.linha]).collect();
                let scores: Vec<f64> = ml.iter().map(|m| m.score).collect();
                let alturas: Vec<f64> = caixas_ml.iter().map(|c| c.y2 - c.y1).collect();
                if !parte_livre_aceita(&texto, &scores, &alturas, lw) {
                    continue;
                }
                let mut d = nova(
                    deteccoes.len(),
                    "text",
                    bloco.caixa.score,
                    arredondado(envolver(&caixas_ml)),
                    texto,
                );
                d.linhas = Some(caixas_ml.iter().map(arredondar_linha).collect());
                deteccoes.push(d);
            }
        }
        Ok(remover_repetidas(deteccoes))
    }

    /// `extractTextBoxesNode` (§11): página normal direto; tira alta em janelas sobrepostas,
    /// com os balões cortados na emenda juntados e lidos de novo na página inteira.
    pub fn ler_pagina(&self, bytes: &[u8]) -> Res<Vec<Deteccao>> {
        let (w, h) = pixels::tamanho(bytes, LIMITE_PAGINA)?;
        let (lw, lh) = (f64::from(w), f64::from(h));
        if lh <= lw * 2.5 {
            let raw = decodificar_rgb(bytes)?;
            return self.extrair(&raw);
        }
        let alto = min_js(lh, round_js(lw * 1.8));
        let sobra = round_js(lw * 0.3);
        let raw = decodificar_rgb(bytes)?;
        let mut topos: Vec<f64> = Vec::new();
        let mut topo = 0.0;
        loop {
            topos.push(topo);
            if topo + min_js(alto, lh - topo) >= lh {
                break;
            }
            topo += alto - sobra;
        }
        // `Array.from({ length: min(TILE_TASKS, n) })`: NaN ou menos de 1 não lê nada.
        let tarefas = min_js(self.amb.tile_tasks, topos.len() as f64);
        let tarefas = if tarefas.is_nan() || tarefas < 1.0 {
            0
        } else {
            tarefas as usize
        };
        if tarefas == 0 {
            return Err(erro(
                "Cannot read properties of undefined (reading 'detections')",
            ));
        }
        let linha = raw.largura as usize * raw.canais as usize;
        let janela = |i: usize| -> Res<Vec<Deteccao>> {
            let topo = topos[i];
            let corte = min_js(alto, lh - topo);
            let ini = (topo as usize * linha).min(raw.dados.len());
            let fim = ((topo + corte) as usize * linha).min(raw.dados.len());
            let px = Pixels {
                dados: raw.dados[ini..fim.max(ini)].to_vec(),
                largura: raw.largura,
                altura: corte as u32,
                canais: raw.canais,
            };
            self.extrair(&px)
        };
        let proxima = AtomicUsize::new(0);
        let resultados: Mutex<Vec<Option<Res<Vec<Deteccao>>>>> =
            Mutex::new((0..topos.len()).map(|_| None).collect());
        std::thread::scope(|s| {
            for _ in 0..tarefas {
                s.spawn(|| {
                    loop {
                        let i = proxima.fetch_add(1, Ordering::Relaxed);
                        if i >= topos.len() {
                            break;
                        }
                        let r = janela(i);
                        resultados.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
                    }
                });
            }
        });
        // peculiaridade: a versão anterior do KOMA para no primeiro erro no tempo; aqui vale o da primeira janela.
        let mut achadas: Vec<Deteccao> = Vec::new();
        let mut de_janela: Vec<usize> = Vec::new();
        let resultados = resultados.into_inner().unwrap_or_else(|e| e.into_inner());
        for (i, r) in resultados.into_iter().enumerate() {
            let topo = topos[i];
            for mut d in r.expect("toda janela é lida")? {
                d.caixa[1] += topo;
                d.caixa[3] += topo;
                if let Some(l) = &mut d.linhas {
                    for r in l {
                        r[1] += topo;
                        r[3] += topo;
                    }
                }
                achadas.push(d);
                de_janela.push(i);
            }
        }
        let pagina = Origem::Pixels(&raw);
        let mut saida: Vec<Deteccao> = Vec::new();
        for grupo in agrupar_janelas(&achadas, &de_janela) {
            if let [so] = grupo[..] {
                let mut d = achadas[so].clone();
                d.det_id = saida.len();
                saida.push(d);
                continue;
            }
            let membros: Vec<&Deteccao> = grupo.iter().map(|&i| &achadas[i]).collect();
            let todas: Vec<Retangulo> = membros
                .iter()
                .flat_map(|d| d.linhas.clone().unwrap_or_default())
                .collect();
            let unidas: Vec<CaixaTexto> = unir_linhas(&todas)
                .iter()
                .map(|r| CaixaTexto {
                    x1: r[0],
                    y1: r[1],
                    x2: r[2],
                    y2: r[3],
                    score: 1.0,
                })
                .collect();
            let caixa = [
                min_lista(membros.iter().map(|d| d.caixa[0])),
                min_lista(membros.iter().map(|d| d.caixa[1])),
                max_lista(membros.iter().map(|d| d.caixa[2])),
                max_lista(membros.iter().map(|d| d.caixa[3])),
            ];
            let lidas = if unidas.is_empty() {
                Lidas::default()
            } else {
                self.ler_grupo(pagina, lw, lh, &unidas)
            };
            let texto = texto_mantido(&lidas.mantidas);
            let linhas: Vec<Retangulo> = (0..unidas.len())
                .filter(|i| !lidas.propaganda.contains(i))
                .map(|i| [unidas[i].x1, unidas[i].y1, unidas[i].x2, unidas[i].y2])
                .collect();
            // A de texto mais longo (a primeira, se empatar), em unidades UTF-16 como no JS.
            let mut longa = membros[0];
            for d in &membros[1..] {
                if tamanho(&d.ocr_text) > tamanho(&longa.ocr_text) {
                    longa = d;
                }
            }
            let cls = if membros.iter().any(|d| d.cls_name == "class_0") {
                "class_0"
            } else {
                &longa.cls_name
            };
            let texto = if texto.is_empty() {
                longa.ocr_text.clone()
            } else {
                texto
            };
            let mut d = nova(
                saida.len(),
                cls,
                max_lista(membros.iter().map(|d| d.conf)),
                caixa,
                texto,
            );
            d.linhas = Some(linhas);
            saida.push(d);
        }
        Ok(remover_repetidas(saida))
    }

    /// `recognizeImageText` (§10.3): até 20 faixas dentro do prazo; devolve o texto e os erros.
    fn texto_da_imagem(&self, img: &Imagem, segundos: f64) -> Res<(String, String)> {
        let inicio = Instant::now();
        let prazo = Duration::from_secs_f64(max_js(1.0, segundos));
        let faixas = segmentar_linhas(&cinza(img.origem())?);
        let mut lidas = Vec::new();
        let mut erros = Vec::new();
        for f in faixas.iter().take(20) {
            if inicio.elapsed() > prazo {
                erros.push("timeout: usando resultado parcial".to_string());
                break;
            }
            let faixa = recortar_faixa(img, f)?;
            match self.reconhecer(&faixa) {
                Ok((t, _)) if !t.is_empty() => lidas.push(t),
                Ok(_) => {}
                Err(e) => erros.push(e.0),
            }
        }
        let mut texto = normalizar(&lidas.join("\n"));
        if texto.is_empty() {
            texto = self.reconhecer(img)?.0;
        }
        Ok((texto, erros.join(" | ")))
    }

    /// `recognizeImageText` de uma imagem enviada inteira (a área marcada no leitor de seção).
    /// Melhor que a ponte: se a área pega a borda do balão e as faixas não dão texto, os balões
    /// achados dentro dela são lidos como numa página.
    pub fn texto_de_bytes(&self, bytes: &[u8], segundos: f64) -> Res<(String, String)> {
        let (texto, erros) = self.texto_da_imagem(&Imagem::Png(bytes.to_vec()), segundos)?;
        if !trim(&texto).is_empty() {
            return Ok((texto, erros));
        }
        let lidos: Vec<String> = self
            .ler_pagina(bytes)?
            .into_iter()
            .map(|d| d.ocr_text)
            .filter(|t| !trim(t).is_empty())
            .collect();
        Ok((lidos.join("\n"), erros))
    }

    /// `recoverOcr` (§13): balões sem texto ou com erro são lidos de novo, ampliados e realçados.
    pub fn recuperar(&self, bytes: &[u8], deteccoes: Vec<Deteccao>) -> Res<Vec<Deteccao>> {
        let (iw, ih) = pixels::tamanho(bytes, LIMITE_PADRAO)?;
        let (iw, ih) = (f64::from(iw), f64::from(ih));
        let mut saida = Vec::with_capacity(deteccoes.len());
        for mut d in deteccoes {
            if legivel(&d) {
                saida.push(d);
                continue;
            }
            let [x1, y1, x2, y2] = d.caixa;
            let left = max_js(0.0, x1.floor());
            let top = max_js(0.0, y1.floor());
            let w = min_js(iw - left, x2.ceil() - left);
            let h = min_js(ih - top, y2.ceil() - top);
            if w < 2.0 || h < 2.0 {
                saida.push(d);
                continue;
            }
            // O erro do recorte não é pego na versão anterior do KOMA: a recuperação inteira falha.
            let [l, t, ww, hh] = extrair_ret([left, top, w, h])?;
            let largura = medida("width", min_js(1200.0, w * 2.0))?;
            let recorte = recuperacao(bytes, l, t, ww, hh, largura)?;
            if let Ok((texto, falha)) = self.texto_da_imagem(&recorte, 12.0) {
                let texto = trim(&texto);
                if !texto.is_empty() && falha.is_empty() && letras_numeros(texto) > 0 {
                    d.ocr_text = texto.to_string();
                    d.ocr_error = String::new();
                }
            }
            saida.push(d);
        }
        Ok(saida)
    }

    /// `balloonColors` de cada detecção, na ordem (§12.3).
    pub fn cores_dos_baloes(&self, bytes: &[u8], deteccoes: &mut [Deteccao]) -> Res<()> {
        if deteccoes.is_empty() {
            return Ok(());
        }
        let (iw, ih) = pixels::tamanho(bytes, LIMITE_PADRAO)?;
        for d in deteccoes {
            let (l, t, w, h) = cores::recorte(&d.caixa, f64::from(iw), f64::from(ih));
            let [l, t, w, h] = extrair_ret([l, t, w, h])?;
            let (fundo, letra) = cores::cores(&amostra_cor(bytes, l, t, w, h)?)
                .ok_or_else(|| erro("Cannot read properties of undefined (reading 'rgb')"))?;
            d.background = Some(fundo);
            d.foreground = Some(letra);
        }
        Ok(())
    }

    /// A leitura da preparação do capítulo (§14.1, primeira linha): numa vaga de OCR, lê, soma o
    /// tempo da etapa, ordena e põe as cores.
    pub fn ler_na_vaga(&self, capitulo: i64, bytes: &[u8]) -> Res<Vec<Deteccao>> {
        VAGAS_OCR.com_vaga(ritmo(), || {
            let inicio = agora_ms();
            let mut d = self.ler_pagina(bytes)?;
            ETAPAS.somar(capitulo, Etapa::Ocr, agora_ms() - inicio, 1);
            ordenar_deteccoes(&mut d, da_direita(self.lingua));
            self.cores_dos_baloes(bytes, &mut d)?;
            Ok(d)
        })
    }

    /// As páginas de um capítulo, tantas ao mesmo tempo quanto as vagas de OCR deixam.
    pub fn ler_capitulo(&self, capitulo: i64, paginas: &[Vec<u8>]) -> Vec<Res<Vec<Deteccao>>> {
        let n = paginas.len();
        let fios = (VAGAS_OCR.vagas() as usize).min(n).max(1);
        let proxima = AtomicUsize::new(0);
        let resultados: Mutex<Vec<Option<Res<Vec<Deteccao>>>>> =
            Mutex::new((0..n).map(|_| None).collect());
        std::thread::scope(|s| {
            for _ in 0..fios {
                s.spawn(|| {
                    loop {
                        let i = proxima.fetch_add(1, Ordering::Relaxed);
                        if i >= n {
                            break;
                        }
                        let r = self.ler_na_vaga(capitulo, &paginas[i]);
                        resultados.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
                    }
                });
            }
        });
        resultados
            .into_inner()
            .unwrap_or_else(|e| e.into_inner())
            .into_iter()
            .map(|r| r.expect("toda página é lida"))
            .collect()
    }
}

/// `repository.recognized`: guarda as detecções e manda a página para a tradução.
pub fn gravar_ocr(c: &Connection, pagina: i64, deteccoes: &[Deteccao]) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE work_pages SET ocr_json=?,state='translation' WHERE id=?",
        params![ocr_json(deteccoes), pagina],
    )?;
    Ok(())
}

/// A recuperação roda uma vez por página.
pub fn marcar_recuperacao(c: &Connection, pagina: i64) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE work_pages SET recovery_attempted=1 WHERE id=?",
        [pagina],
    )?;
    Ok(())
}

/// `replaceImageOcrItems` (§14.3): apaga as linhas da imagem e grava uma por detecção.
// O DELETE fica dentro do SAVEPOINT, junto com as inserções (na versão anterior do KOMA ele ficava fora): uma
// inserção que falha devolve os itens antigos em vez de deixar a imagem sem nenhum. O SAVEPOINT
// é o aninhamento de `db.transaction` do better-sqlite3.
pub fn substituir_itens(
    c: &Connection,
    imagem: i64,
    deteccoes: &[Deteccao],
    traducoes: &HashMap<usize, String>,
) -> rusqlite::Result<()> {
    c.execute_batch("SAVEPOINT koma_itens")?;
    let inserir = || -> rusqlite::Result<()> {
        c.execute(
            "DELETE FROM section_image_ocr_items WHERE section_image_id = ?",
            [imagem],
        )?;
        let mut st = c.prepare(
            "INSERT INTO section_image_ocr_items (section_image_id, det_id, cls_name, conf, x1, y1, \
             x2, y2, ocr_text, translated_text, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )?;
        for (i, d) in deteccoes.iter().enumerate() {
            // `Math.floor(Number(n) || 0)`.
            let [x1, y1, x2, y2] = d.caixa.map(|v| if v.is_nan() { 0.0 } else { v.floor() });
            st.execute(params![
                imagem,
                d.det_id as i64,
                d.cls_name,
                d.conf,
                x1,
                y1,
                x2,
                y2,
                d.ocr_text,
                traducoes.get(&i).map_or("", String::as_str),
                iso(agora_ms()),
            ])?;
        }
        Ok(())
    };
    match inserir() {
        Ok(()) => c.execute_batch("RELEASE koma_itens"),
        Err(e) => {
            let _ = c.execute_batch("ROLLBACK TO koma_itens; RELEASE koma_itens");
            Err(e)
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::banco::teste::banco;
    use crate::leitura::saida::Deteccao;

    #[test]
    fn inteiro_como_o_sharp() {
        assert_eq!(inteiro("left", 3.0), Ok(3));
        assert_eq!(inteiro("left", -0.0), Ok(0));
        assert_eq!(
            inteiro("left", f64::NAN).unwrap_err().0,
            "Expected integer for left but received NaN of type number"
        );
        assert_eq!(
            inteiro("top", -1.0).unwrap_err().0,
            "Expected integer for top but received -1 of type number"
        );
        assert_eq!(
            inteiro("width", 1.5).unwrap_err().0,
            "Expected integer for width but received 1.5 of type number"
        );
        assert_eq!(
            extrair_ret([0.0, f64::INFINITY, -2.0, 1.0]).unwrap_err().0,
            "Expected integer for top but received Infinity of type number"
        );
    }

    #[test]
    fn faixa_coberta_por_outra_caixa_nao_repete() {
        let c = |y1, y2| CaixaTexto {
            x1: 1431.0,
            y1,
            x2: 1834.0,
            y2,
            score: 1.0,
        };
        // A página 3 do teste: "TO BE" já tem caixa própria; a caixa alta junta as duas linhas.
        let linhas = [c(3178.0, 3263.0), c(3233.0, 3305.0), c(3243.0, 3420.0)];
        let f = |y1, y2| Faixa {
            x1: 0,
            x2: 400,
            y1,
            y2,
        };
        let faixas = [f(0, 50), f(49, 91)];
        let livres = faixas_livres(&linhas, 2, &faixas);
        assert_eq!(livres.len(), 1);
        assert_eq!(livres[0].y1, 49);
    }

    #[test]
    fn linha_perto_e_dentro() {
        let c = |x1, y1, x2, y2| CaixaTexto {
            x1,
            y1,
            x2,
            y2,
            score: 1.0,
        };
        let corte = Caixa {
            x1: 0.0,
            y1: 0.0,
            x2: 100.0,
            y2: 100.0,
            conf: 1.0,
        };
        assert!(segura(&corte, &c(10.0, 10.0, 60.0, 30.0)));
        assert!(!segura(&corte, &c(80.0, 10.0, 140.0, 30.0)));
        // Logo abaixo, mesma altura, alinhada: perto. Longe ou bem maior: não.
        assert!(perto(&c(0.0, 0.0, 100.0, 20.0), &c(10.0, 25.0, 90.0, 45.0)));
        assert!(!perto(
            &c(0.0, 0.0, 100.0, 20.0),
            &c(10.0, 40.0, 90.0, 60.0)
        ));
        assert!(!perto(
            &c(0.0, 0.0, 100.0, 20.0),
            &c(10.0, 22.0, 90.0, 60.0)
        ));
    }

    fn det(id: usize, texto: &str, caixa: Retangulo) -> Deteccao {
        nova(id, "class_0", 0.5, caixa, texto.to_string())
    }

    const AGORA: &str = "2026-01-01T00:00:00.000Z";

    fn semear(c: &Connection) {
        c.execute_batch(&format!(
            "INSERT INTO users(id,name,email,password_hash,role,created_at,updated_at) VALUES (1,'a','a@x','h',4,'{AGORA}','{AGORA}');
             INSERT INTO sections(id,user_id,name,created_at,updated_at) VALUES (10,1,'s10','{AGORA}','{AGORA}');
             INSERT INTO section_images(id,section_id,order_index,original_name,mime,size_bytes,original_path,translated_path,created_at,updated_at)
               VALUES (100,10,0,'a','image/png',1,'/x',NULL,'{AGORA}','{AGORA}');
             INSERT INTO section_image_ocr_items(section_image_id,det_id,x1,y1,x2,y2,translated_text,created_at) VALUES (100,7,1,2,3,4,'oi','{AGORA}');
             INSERT INTO works(id,user_id,source,source_id,title,metadata_json,created_at,updated_at,last_opened_at)
               VALUES (1,1,'mangadex','md:1','Obra','{{}}','{AGORA}','{AGORA}',NULL);
             INSERT INTO work_chapters(id,work_id,chapter_key,source_id,title,number,language,position,page_count,section_id,state,read_done,created_at,updated_at)
               VALUES (1,1,'k1','s1','Cap 1','1','pt-br',1.0,1,10,'ocr',0,'{AGORA}','{AGORA}');
             INSERT INTO work_pages(id,chapter_id,page_index,source_file,image_id,state,ocr_json,message)
               VALUES (1,1,0,'a',100,'ocr',NULL,'');"
        ))
        .unwrap();
    }

    /// Grava, marca e troca as linhas, e confere o que ficou no banco.
    fn conferir_gravacao(c: &Connection, pagina: i64, imagem: i64) {
        let dets = vec![
            det(0, "Oi", [1.0, 2.0, 30.5, 40.9]),
            det(1, "Tchau", [f64::NAN, 5.0, 6.0, 7.0]),
        ];
        gravar_ocr(c, pagina, &dets).unwrap();
        marcar_recuperacao(c, pagina).unwrap();
        let (json, estado, rec): (String, String, i64) = c
            .query_row(
                "SELECT ocr_json,state,recovery_attempted FROM work_pages WHERE id=?",
                [pagina],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(json, ocr_json(&dets));
        assert_eq!((estado.as_str(), rec), ("translation", 1));

        let traducoes = HashMap::from([(1, "Bye".to_string())]);
        substituir_itens(c, imagem, &dets, &traducoes).unwrap();
        let mut st = c
            .prepare(
                "SELECT det_id||'|'||cls_name||'|'||conf||'|'||x1||','||y1||','||x2||','||y2||'|'|| \
                 ocr_text||'|'||translated_text||'|'||typeof(x1)||typeof(y2) \
                 FROM section_image_ocr_items WHERE section_image_id=? ORDER BY id",
            )
            .unwrap();
        let linhas: Vec<String> = st
            .query_map([imagem], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            linhas,
            [
                "0|class_0|0.5|1,2,30,40|Oi||integerinteger",
                "1|class_0|0.5|0,5,6,7|Tchau|Bye|integerinteger"
            ]
        );
    }

    #[test]
    fn gravacao_no_banco() {
        let c = banco();
        semear(&c);
        conferir_gravacao(&c, 1, 100);
        // Dentro de uma transação de fora, o SAVEPOINT não fecha a transação.
        c.execute_batch("BEGIN").unwrap();
        substituir_itens(&c, 100, &[], &HashMap::new()).unwrap();
        assert!(!c.is_autocommit());
        c.execute_batch("ROLLBACK").unwrap();
        let contar = || -> i64 {
            c.query_row(
                "SELECT count(*) FROM section_image_ocr_items WHERE section_image_id=100",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(contar(), 2);
        // Inserção que falha: o DELETE volta junto e os itens antigos ficam.
        c.execute_batch(
            "CREATE TRIGGER falhar BEFORE INSERT ON section_image_ocr_items \
             BEGIN SELECT RAISE(ABORT, 'falhou'); END",
        )
        .unwrap();
        let novos = [det(0, "Novo", [0.0, 0.0, 1.0, 1.0])];
        assert!(substituir_itens(&c, 100, &novos, &HashMap::new()).is_err());
        assert!(c.is_autocommit());
        assert_eq!(contar(), 2);
    }

    #[test]
    #[ignore = "precisa de KOMA_BANCO_TESTE apontando para uma cópia da biblioteca de teste"]
    fn gravacao_na_copia_da_biblioteca() {
        let c =
            Connection::open(std::env::var("KOMA_BANCO_TESTE").expect("KOMA_BANCO_TESTE")).unwrap();
        c.execute_batch("BEGIN").unwrap();
        conferir_gravacao(&c, 1487, 1457);
        c.execute_batch("ROLLBACK").unwrap();
    }
}
