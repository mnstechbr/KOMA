//! Peça A: apaga o texto original de uma fala e diz onde a tradução vai (spec-render §4,
//! §5.1; D-018).
//!
//! O que muda em relação à versão anterior do KOMA (o dono reclamou de uma área borrada em volta do texto,
//! pior sobre arte):
//! - com o detector, só entram letras: a probabilidade do detector perto das linhas desta
//!   fala, mais o que encosta nelas e tem a cor da letra ou do contorno dela. Sumiu a regra
//!   "luminância longe do anel em toda a caixa da linha", que comia traço da arte;
//! - a borda do buraco é suave (peso 255 dentro, some em 2 px) e a reconstrução recebe contexto;
//! - sem o detector, a difusão com desfoque de raio 6 virou um preenchimento suave só nas letras;
//! - fundo liso continua pintado com a cor exata, e o miolo do balão continua inundado.

// Os laços de pixel percorrem vários mapas do mesmo tamanho ao mesmo tempo; índice é o claro.
#![allow(clippy::needless_range_loop)]

use super::fundo::{
    Dominante, Regiao, arredonda, cor_texto, dilatar, dominante, lum, mapa_caixas, pesos_suaves,
    pintar, preencher, prende, retas,
};
use super::miolo::{Miolo, interior_balao, interior_textura, livre_do_balao, livre_por_linha};
use super::{Caixa, Diagnostico, Item, Lugar, Metodo, Modelos, Tela, Tipo};

/// A chance de texto do modelo da página vira "letra" acima disto (0,5, onde o modelo foi
/// calibrado; nas páginas do bench dá máscaras mais parecidas com as do detector antigo que 0,3).
const LIMIAR_LETRA: u8 = 127;
/// Contanto que encoste numa letra, o detector fraco (acima disto) também conta: é a borda.
const LIMIAR_BORDA: u8 = 40;

/// Os mapas de uma região, todos do tamanho dela.
struct Ctx<'a> {
    esq: i32,
    topo: i32,
    larg: usize,
    alt: usize,
    pag_l: i32,
    pag_a: i32,
    linhas: &'a [Caixa],
    lh: f64,
    folga: f64,
    em_apagar: Vec<bool>,
    em_folga: Vec<bool>,
    em_linha: Vec<bool>,
}

impl Ctx<'_> {
    fn i(&self, x: usize, y: usize) -> usize {
        y * self.larg + x
    }
}

fn contar(m: &[bool]) -> usize {
    m.iter().filter(|&&v| v).count()
}

type Quad = (i32, i32, i32, i32);

/// Apaga a fala `item` na tela e devolve o lugar da tradução e o diagnóstico (método,
/// sobra, repintura, borda, mancha). `todos` são todas as falas da página (para o balão
/// vizinho). O item já vem limpo e com linhas: os pulos do §4.2 são da peça P.
pub fn apagar(
    tela: &mut Tela,
    item: &Item,
    todos: &[Item],
    modelos: Option<&mut dyn Modelos>,
) -> (Lugar, Diagnostico) {
    let (w, h) = (tela.largura as i32, tela.altura as i32);
    let mut diag = Diagnostico {
        caixa: item.caixa,
        origem: item.origem.clone(),
        ..Default::default()
    };
    let linhas = &item.linhas;
    if linhas.is_empty() || w < 1 || h < 1 {
        return (lugar_sem_linhas(item), diag);
    }
    let (wf, hf) = (f64::from(w), f64::from(h));
    let balao = item.tipo == Tipo::Balao;

    // Geometria (§4.3).
    let tx1 = linhas.iter().map(|l| l[0]).fold(f64::INFINITY, f64::min);
    let ty1 = linhas.iter().map(|l| l[1]).fold(f64::INFINITY, f64::min);
    let tx2 = linhas
        .iter()
        .map(|l| l[2])
        .fold(f64::NEG_INFINITY, f64::max);
    let ty2 = linhas
        .iter()
        .map(|l| l[3])
        .fold(f64::NEG_INFINITY, f64::max);
    let mut alturas: Vec<f64> = linhas.iter().map(|l| l[3] - l[1]).collect();
    alturas.sort_by(f64::total_cmp);
    let lh = alturas[alturas.len() / 2];
    let pad = 4f64.max(arredonda(lh * 0.45));
    let ex1 = prende((tx1 - pad).floor(), 0.0, wf - 1.0) as i32;
    let ey1 = prende((ty1 - pad).floor(), 0.0, hf - 1.0) as i32;
    let ex2 = prende((tx2 + pad).ceil(), f64::from(ex1) + 1.0, wf) as i32;
    let ey2 = prende((ty2 + pad).ceil(), f64::from(ey1) + 1.0, hf) as i32;
    let erase: Quad = (ex1, ey1, ex2, ey2);
    let [bx1, by1, bx2, by2] = item.caixa;
    let (ox1, oy1, ox2, oy2) = if balao {
        (
            f64::from(ex1).min(bx1),
            f64::from(ey1).min(by1),
            f64::from(ex2).max(bx2),
            f64::from(ey2).max(by2),
        )
    } else {
        (
            f64::from(ex1),
            f64::from(ey1),
            f64::from(ex2),
            f64::from(ey2),
        )
    };
    let folga = 3f64.max(arredonda(lh * 0.15));
    let vao = (ox2 - ox1).max(oy2 - oy1);
    let margens = [
        24.0,
        arredonda(60f64.max(vao * 0.25)),
        arredonda(120f64.max(vao * 0.5)),
    ];

    // Fundo e miolo, tentando margens maiores (§4.4).
    let mut reg = Regiao::ler(tela, 0, 0, 1, 1);
    let mut c = Ctx {
        esq: 0,
        topo: 0,
        larg: 1,
        alt: 1,
        pag_l: w,
        pag_a: h,
        linhas,
        lh,
        folga,
        em_apagar: vec![],
        em_folga: vec![],
        em_linha: vec![],
    };
    let mut fundo = Dominante {
        rgb: [255.0; 3],
        parte: 0.0,
    };
    let mut interior: Option<Miolo> = None;
    let mut fraco = false;
    let mut espinhoso = false;
    for &m in &margens {
        let esq = prende(ox1.floor() - m, 0.0, wf - 1.0) as i32;
        let topo = prende(oy1.floor() - m, 0.0, hf - 1.0) as i32;
        let dir = prende(ox2.ceil() + m, f64::from(esq) + 1.0, wf) as i32;
        let base = prende(oy2.ceil() + m, f64::from(topo) + 1.0, hf) as i32;
        let (larg, alt) = ((dir - esq) as usize, (base - topo) as usize);
        reg = Regiao::ler(tela, esq, topo, larg, alt);
        c = Ctx {
            esq,
            topo,
            larg,
            alt,
            pag_l: w,
            pag_a: h,
            linhas,
            lh,
            folga,
            em_apagar: mapa_retangulo(erase, esq, topo, larg, alt),
            em_folga: mapa_caixas(linhas, folga, esq, topo, larg, alt),
            em_linha: mapa_caixas(linhas, 0.0, esq, topo, larg, alt),
        };
        fundo = dominante(&reg, |x, y| {
            c.em_apagar[c.i(x, y)] && !c.em_linha[c.i(x, y)]
        });
        espinhoso = false;
        // Balão branco de espinhos densos: a folga pega mais espinho que miolo.
        if lum(fundo.rgb[0], fundo.rgb[1], fundo.rgb[2]) < 80.0 {
            let claro = [
                dominante(&reg, |x, y| c.em_folga[c.i(x, y)] && !c.em_linha[c.i(x, y)]),
                dominante(&reg, |x, y| c.em_linha[c.i(x, y)]),
            ]
            .into_iter()
            .find(|d| d.parte > 0.5 && lum(d.rgb[0], d.rgb[1], d.rgb[2]) > 200.0);
            let (mut escuros, mut total) = (0usize, 0usize);
            for y in (0..alt).step_by(2) {
                for x in (0..larg).step_by(2) {
                    if !c.em_linha[c.i(x, y)] {
                        continue;
                    }
                    total += 1;
                    let p = reg.rgb(c.i(x, y));
                    let (mx, mn) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
                    if lum(p[0], p[1], p[2]) < 70.0 && mx - mn < 40.0 {
                        escuros += 1;
                    }
                }
            }
            if let Some(claro) = claro
                && escuros as f64 > total as f64 * 0.08
            {
                fundo = claro;
                espinhoso = true;
            }
        }
        let claro = lum(fundo.rgb[0], fundo.rgb[1], fundo.rgb[2]) > 200.0;
        fraco = fundo.parte <= 0.5 && balao && claro && fundo.parte > 0.25;
        interior = if fundo.parte > 0.5 || fraco {
            interior_balao(&reg, fundo.rgb, &c.em_folga, None)
        } else {
            None
        };
        if fraco && let Some(m) = &interior {
            let (mut total, mut fora) = (0usize, 0usize);
            for y in (0..alt).step_by(2) {
                for x in (0..larg).step_by(2) {
                    if c.em_linha[c.i(x, y)] {
                        total += 1;
                        if m.fora[c.i(x, y)] {
                            fora += 1;
                        }
                    }
                }
            }
            if fora as f64 > total as f64 * 0.1 {
                interior = None;
            }
        }
        if interior.is_some() || !balao || fundo.parte <= 0.5 {
            break;
        }
    }
    let (esq, topo, larg, alt) = (c.esq, c.topo, c.larg, c.alt);

    // Balão encostado em outro: o miolo atravessa para o vizinho; refaz limitado a este balão.
    let outros: Vec<Caixa> = todos
        .iter()
        .filter(|o| !(o.caixa == item.caixa && o.linhas == item.linhas))
        .flat_map(|o| o.linhas.iter().copied())
        .collect();
    let cruza = |m: &Miolo, l: i32, t: i32| {
        outros.iter().any(|k| {
            let x = arredonda((k[0] + k[2]) / 2.0 - f64::from(l)) as i64;
            let y = arredonda((k[1] + k[3]) / 2.0 - f64::from(t)) as i64;
            x >= 0
                && y >= 0
                && x < m.larg as i64
                && y < m.alt as i64
                && !m.fora[y as usize * m.larg + x as usize]
        })
    };
    if balao
        && let Some(m) = &interior
        && cruza(m, esq, topo)
    {
        let (lf, af) = (larg as f64, alt as f64);
        let clip = [
            prende((bx1.min(tx1) - f64::from(esq)).floor(), 0.0, lf - 1.0) as i32,
            prende((by1.min(ty1) - f64::from(topo)).floor(), 0.0, af - 1.0) as i32,
            prende((bx2.max(tx2) - f64::from(esq)).ceil(), 1.0, lf) as i32,
            prende((by2.max(ty2) - f64::from(topo)).ceil(), 1.0, af) as i32,
        ];
        interior = interior_balao(&reg, fundo.rgb, &c.em_folga, Some(clip));
    }
    // Miolo que não cobre as linhas lidas não serve: o texto sairia pequeno num canto.
    let cobre = |m: &Miolo, l: i32, t: i32| {
        let folga = lh * 0.6;
        !(f64::from(l + m.x1) > tx1 + folga
            || f64::from(l + m.x2) < tx2 - folga
            || f64::from(t + m.y1) > ty1 + folga
            || f64::from(t + m.y2) < ty2 - folga)
    };
    if interior.as_ref().is_some_and(|m| !cobre(m, esq, topo)) {
        interior = None;
    }

    let antes = reg.dados.clone();
    let plano = fundo.parte > 0.5;
    // Linhas do balão estendidas até a borda dele: palavra que o detector de linhas perdeu
    // na mesma altura também é apagada.
    let alcance_x = lh * 1.5;
    let mut em_area = vec![false; larg * alt];
    let mut em_faixa = vec![false; larg * alt];
    for y in 0..alt {
        let py = f64::from(y as i32 + topo);
        let na_faixa = balao
            && linhas
                .iter()
                .any(|l| py >= l[1] - folga && py <= l[3] + folga);
        for x in 0..larg {
            let px = f64::from(x as i32 + esq);
            let faixa = na_faixa && px > bx1.min(tx1) - alcance_x && px < bx2.max(tx2) + alcance_x;
            em_faixa[y * larg + x] = faixa;
            em_area[y * larg + x] = c.em_apagar[y * larg + x] || faixa;
        }
    }
    let mut textura = !plano && interior.is_none();
    // As letras tocadas por este item, para o diagnóstico "mancha".
    let mut letras_finais = vec![false; larg * alt];
    let mut mascara = vec![false; larg * alt];

    if let Some(m) = &interior {
        letras_finais = dilatar(&m.buracos, larg, alt, 2, Some(&livre(&m.fora)));
        // Miolo liso: tudo vira a cor do balão (letras e o cinza do antisserrilhado). Miolo com
        // degradê ou granulado: só as letras saem, para o resto da cor continuar.
        let (mut miolo_n, mut perto_n) = (0usize, 0usize);
        for i in 0..larg * alt {
            if !m.fora[i] && !m.buracos[i] {
                miolo_n += 1;
                if reg.dist(i, &fundo.rgb) <= 30.0 {
                    perto_n += 1;
                }
            }
        }
        if perto_n as f64 >= miolo_n as f64 * 0.9 {
            let cor = fundo.rgb.map(|v| v as f32);
            for i in 0..larg * alt {
                if !m.fora[i] {
                    reg.dados[i * 3..i * 3 + 3].copy_from_slice(&cor);
                }
            }
        } else {
            preencher(&mut reg, &pesos_suaves(&letras_finais, larg, alt));
        }
        // Letra que encostou na borda escapou do miolo: se sobra tinta nas linhas, é texto
        // sobre desenho (ou fundo com textura) e o miolo liso não valeu.
        let fora_ref = dominante(&reg, |x, y| c.em_folga[c.i(x, y)] && m.fora[c.i(x, y)]);
        let (mut total, mut sobra) = (0usize, 0usize);
        for i in 0..larg * alt {
            if !c.em_folga[i] || (espinhoso && m.fora[i]) {
                continue;
            }
            total += 1;
            if reg.dist(i, &fundo.rgb) > 60.0
                && (!fraco || !m.fora[i] || reg.dist(i, &fora_ref.rgb) > 60.0)
            {
                sobra += 1;
            }
        }
        if sobra as f64 > total as f64 * 0.04 {
            textura = true;
            // Em vez de achatar o miolo inteiro, só as letras saem (a textura do balão fica).
            reg.dados.copy_from_slice(&antes);
            letras_finais = vec![false; larg * alt];
            if fraco {
                interior = None;
            }
        }
    } else if plano {
        let (m, tem_textura) = letras_do_fundo_liso(&c, &reg, &fundo, &em_area, &em_faixa);
        mascara = m;
        textura = tem_textura;
    }

    // Texto sobre desenho, degradê ou textura: com o detector, só as letras (§4.8).
    let mut apagado = false;
    if !(interior.is_some() && !textura)
        && let Some(mo) = modelos
    {
        let prob: Option<Vec<u8>> = mo
            .mascara(topo as u32, (topo + alt as i32) as u32)
            .map(|p| {
                let lp = tela.largura as usize;
                let mut v = Vec::with_capacity(larg * alt);
                for y in 0..alt {
                    let o = (y + topo as usize) * lp + esq as usize;
                    v.extend_from_slice(&p[o..o + larg]);
                }
                v
            });
        if let Some(prob) = prob
            && let Some(letras) = letras_do_detector(&c, &reg, &prob)
        {
            let pesos = pesos_suaves(&letras, larg, alt);
            apagado = apagar_letras(tela, &mut reg, &c, &pesos, mo, plano && !textura);
            if apagado {
                letras_finais = letras;
                // Página pequena: a marca do detector fica fina e deixa o fantasma da letra.
                // Se sobrou letra, marca mais largo (com a máscara do fundo liso) e apaga de novo.
                let mut prova = diag.clone();
                let met = if plano { Metodo::Textura } else { Metodo::Arte };
                let sem = interior.is_none();
                medir(
                    &c,
                    &antes,
                    &reg,
                    &fundo,
                    sem,
                    met,
                    &letras_finais,
                    &mut prova,
                );
                // Só em letra miúda: em letra grande a marca larga vira buraco grande e borrão.
                if prova.residue > 0.1 && c.lh <= 24.0 {
                    let uniao: Vec<bool> = (0..larg * alt)
                        .map(|i| letras_finais[i] || mascara[i])
                        .collect();
                    let largas = dilatar(&uniao, larg, alt, 2, Some(&c.em_apagar));
                    let pesos = pesos_suaves(&largas, larg, alt);
                    let (copia, reg_antes) = (tela.rgb.clone(), reg.clone());
                    let mut depois = prova.clone();
                    let refez = apagar_letras(tela, &mut reg, &c, &pesos, mo, plano && !textura);
                    if refez {
                        medir(&c, &antes, &reg, &fundo, sem, met, &largas, &mut depois);
                    }
                    // Marca larga mexe mais em volta: só compensa se a sobra caiu pela metade.
                    if refez && depois.residue <= prova.residue * 0.5 {
                        letras_finais = largas;
                    } else {
                        tela.rgb = copia;
                        reg = reg_antes;
                    }
                }
            }
        }
    }
    if apagado || (interior.is_some() && !textura) {
        // Miolo limpo, ou letras já apagadas pelo detector.
    } else if !textura {
        // Fundo liso: só as letras, na cor do fundo quando o redor é da mesma cor.
        let pesos = pesos_suaves(&mascara, larg, alt);
        if mesma_cor_em_volta(&c, &reg, &fundo, erase) {
            pintar(&mut reg, &pesos, fundo.rgb);
        } else {
            preencher(&mut reg, &pesos);
        }
        letras_finais = mascara;
    } else {
        letras_finais = texto_sobre_arte(&c, &mut reg, &fundo, plano, &mascara, &em_area);
    }
    reg.gravar(tela);

    // Medidas (§4.10 e o fim do §4).
    let metodo = if interior.is_some() && !textura {
        Metodo::Balao
    } else if plano && !textura {
        Metodo::Liso
    } else if plano {
        Metodo::Textura
    } else {
        Metodo::Arte
    };
    diag.metodo = Some(metodo);
    medir(
        &c,
        &antes,
        &reg,
        &fundo,
        interior.is_none(),
        metodo,
        &letras_finais,
        &mut diag,
    );

    // Onde a tradução vai (§5.1).
    let mut lugar_miolo = if item.juntado {
        None
    } else {
        interior.as_ref().map(|m| (esq, topo, m.clone()))
    };
    if lugar_miolo.is_none() && balao && !item.juntado {
        let o = (ox1, oy1, ox2, oy2);
        let t = (tx1, ty1, tx2, ty2);
        lugar_miolo = segunda_busca(tela, &c, erase, o, vao, t, &cruza, &cobre);
    }
    if balao && !item.juntado {
        lugar_miolo = livre_do_balao(tela, item, todos, lugar_miolo);
    }
    let antes_reg = Regiao {
        dados: antes,
        ..reg.clone()
    };
    let tinta = cor_texto(
        &antes_reg,
        |x, y| c.em_linha[c.i(x, y)],
        |x, y| c.em_apagar[c.i(x, y)] && !c.em_folga[c.i(x, y)],
    )
    .map(|t| t.map(|v| prende(arredonda(v), 0.0, 255.0) as u8));
    // Cor média do fundo depois de apagar: amostra a cada 3 pixels da área apagada.
    let (mut soma, mut n) = ([0f64; 3], 0f64);
    for y in (0..alt).step_by(3) {
        for x in (0..larg).step_by(3) {
            if c.em_apagar[c.i(x, y)] {
                let p = reg.rgb(c.i(x, y));
                for k in 0..3 {
                    soma[k] += p[k];
                }
                n += 1.0;
            }
        }
    }
    let n = n.max(1.0);
    let original = [tx1, ty1, tx2, ty2];
    let mut lugar = Lugar {
        x1: 0,
        y1: 0,
        x2: 0,
        y2: 0,
        livre: None,
        original,
        altura_linha: lado_menor_mediano(linhas),
        fundo: soma.map(|v| prende(arredonda(v / n), 0.0, 255.0) as u8),
        tinta,
        liso: plano && !textura,
        juntado: item.juntado,
    };
    match lugar_miolo {
        Some((l, t, m)) => {
            let (x1, y1, x2, y2, livre) = livre_por_linha(&m, l, t);
            (lugar.x1, lugar.y1, lugar.x2, lugar.y2) = (x1, y1, x2, y2);
            lugar.livre = Some(livre);
        }
        None => {
            let r = retangulo_sem_miolo(tela, item, todos, balao, pad, lh, original);
            let [x1, y1, x2, y2] = if item.juntado {
                r
            } else {
                dentro_da_pagina(r, tela.largura as i32, tela.altura as i32, lh)
            };
            (lugar.x1, lugar.y1, lugar.x2, lugar.y2) = (x1, y1, x2, y2);
        }
    }
    (lugar, diag)
}

/// O texto novo não pode sair da página nem encostar na beirada (fica cortado na leitura):
/// o retângulo é cortado a uma margem da borda.
fn dentro_da_pagina([x1, y1, x2, y2]: [i32; 4], w: i32, h: i32, lh: f64) -> [i32; 4] {
    let m = (4f64.max(lh * 0.3) as i32).min(w / 4).min(h / 4);
    let (nx1, ny1) = (x1.max(m), y1.max(m));
    let (nx2, ny2) = (x2.min(w - m), y2.min(h - m));
    if nx2 - nx1 < 8 || ny2 - ny1 < 8 {
        return [x1, y1, x2, y2];
    }
    [nx1, ny1, nx2, ny2]
}

fn mapa_retangulo(q: Quad, esq: i32, topo: i32, larg: usize, alt: usize) -> Vec<bool> {
    let mut m = vec![false; larg * alt];
    for y in 0..alt {
        let py = y as i32 + topo;
        if py < q.1 || py >= q.3 {
            continue;
        }
        for x in 0..larg {
            let px = x as i32 + esq;
            m[y * larg + x] = px >= q.0 && px < q.2;
        }
    }
    m
}

/// Mediana do lado menor de cada linha: numa coluna vertical (CJK) a altura da linha é a coluna
/// inteira, e o tamanho da letra é a largura dela. É o teto de tamanho que a peça L usa.
fn lado_menor_mediano(linhas: &[Caixa]) -> f64 {
    let mut v: Vec<f64> = linhas
        .iter()
        .map(|l| (l[2] - l[0]).min(l[3] - l[1]))
        .collect();
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// `!fora`, como o `permitido` da dilatação.
fn livre(fora: &[bool]) -> Vec<bool> {
    fora.iter().map(|&f| !f).collect()
}

/// Sem as linhas não há o que apagar: o lugar é a caixa da fala.
fn lugar_sem_linhas(item: &Item) -> Lugar {
    let [x1, y1, x2, y2] = item.caixa;
    Lugar {
        x1: x1.floor() as i32,
        y1: y1.floor() as i32,
        x2: x2.ceil() as i32,
        y2: y2.ceil() as i32,
        livre: None,
        original: item.caixa,
        altura_linha: (y2 - y1).max(1.0),
        fundo: [255; 3],
        tinta: None,
        liso: true,
        juntado: item.juntado,
    }
}

/// Sem miolo achado: se a caixa do balão cobre as linhas, um retângulo tirado dela, encolhido
/// para os cantos de um oval ficarem de fora (o texto não pode cair no contorno) e simétrico
/// ao texto original; senão, o retângulo das linhas com folga.
fn retangulo_sem_miolo(
    tela: &Tela,
    item: &Item,
    todos: &[Item],
    balao: bool,
    pad: f64,
    lh: f64,
    o: Caixa,
) -> [i32; 4] {
    let [bx1, by1, bx2, by2] = item.caixa;
    let (cx, cy) = ((o[0] + o[2]) / 2.0, (o[1] + o[3]) / 2.0);
    let cobre =
        balao && bx1 <= o[0] + pad && bx2 >= o[2] - pad && by1 <= o[1] + pad && by2 >= o[3] - pad;
    let (mut mx, mut my) = ((o[2] - o[0]) / 2.0, (o[3] - o[1]) / 2.0);
    if cobre {
        mx = mx.max((cx - bx1).min(bx2 - cx) * 0.82);
        my = my.max((cy - by1).min(by2 - cy) * 0.82);
        // Caixa justa no texto (quadro de narração, balão que o detector não viu inteiro): o
        // espaço calmo em volta também vale; num balão de verdade o contorno para o crescimento.
        return crescer_retangulo(tela, item, todos, (cx, cy), (mx, my));
    }
    // A folga inicial não passa por nenhuma checagem: numa linha só (onomatopeia) a altura da
    // linha é a caixa inteira, e metade dela jogava o retângulo por cima da borda do quadro.
    // Fica presa a um quarto do lado; o resto do espaço vem do crescimento, que checa bordas.
    mx += 6f64.max(lh * 0.5).min(6f64.max(mx * 0.25));
    my += 4f64.max(lh * 0.3).min(4f64.max(my * 0.25));
    crescer_retangulo(tela, item, todos, (cx, cy), (mx, my))
}

/// Texto solto: a tradução costuma ser mais longa que o original, então o retângulo das linhas
/// cresce em volta do centro original (os dois lados juntos, para o centro não mudar) por onde
/// o fundo é calmo, até 1,6 vez a área inicial. Para antes de outra fala e de uma borda de
/// quadro (uma linha reta escura ou clara, ou uma mudança forte de cor).
fn crescer_retangulo(
    tela: &Tela,
    item: &Item,
    todos: &[Item],
    (cx, cy): (f64, f64),
    (mut mx, mut my): (f64, f64),
) -> [i32; 4] {
    let (w, h) = (f64::from(tela.largura), f64::from(tela.altura));
    // Caixa minúscula ("SORRY," num balão grande): 1,6× não cabe nem a tradução no tamanho
    // mínimo legível; o teto é pelo menos a área dela nesse tamanho (mesmo piso das letras).
    let piso = (w / 80.0).round().clamp(12.0, 20.0);
    let precisa = 2.0 * item.texto.chars().count() as f64 * (0.6 * piso) * (1.3 * piso);
    let teto = (1.6 * (4.0 * mx * my)).max(precisa);
    let outras: Vec<Caixa> = todos
        .iter()
        .filter(|o| !(o.caixa == item.caixa && o.linhas == item.linhas))
        .map(|o| o.caixa)
        .collect();
    let bate = |x1: f64, y1: f64, x2: f64, y2: f64| {
        outras
            .iter()
            .any(|b| x1 < b[2] + 2.0 && x2 > b[0] - 2.0 && y1 < b[3] + 2.0 && y2 > b[1] - 2.0)
    };
    let passo = 4.0;
    let margem = 4f64.max(my.min(mx) * 0.3);
    let cabe = |x1: f64, y1: f64, x2: f64, y2: f64| {
        item.juntado || (x1 >= margem && y1 >= margem && x2 <= w - margem && y2 <= h - margem)
    };
    let ref_media = media_lum(tela, cx - mx, cy - my, cx + mx, cy + my);
    let mut parou = [false, false]; // [horizontal, vertical]
    while !(parou[0] && parou[1]) {
        for eixo in 0..2 {
            if parou[eixo] {
                continue;
            }
            let (nx, ny) = if eixo == 0 {
                (mx + passo, my)
            } else {
                (mx, my + passo)
            };
            if 4.0 * nx * ny > teto {
                parou[eixo] = true;
                continue;
            }
            // Duas faixas novas (esquerda e direita, ou em cima e embaixo).
            let faixas = if eixo == 0 {
                [
                    (cx - nx, cy - ny, cx - mx, cy + ny),
                    (cx + mx, cy - ny, cx + nx, cy + ny),
                ]
            } else {
                [
                    (cx - nx, cy - ny, cx + nx, cy - my),
                    (cx - nx, cy + my, cx + nx, cy + ny),
                ]
            };
            // A faixa olhada vai `margem` além da nova: o texto não encosta na borda do quadro.
            let ok = faixas.iter().enumerate().all(|(k, &(x1, y1, x2, y2))| {
                let m = if k == 0 { -margem } else { margem };
                let (vx1, vy1, vx2, vy2) = match (eixo, k) {
                    (0, 0) => (x1 + m, y1, x2, y2),
                    (0, _) => (x1, y1, x2 + m, y2),
                    (_, 0) => (x1, y1 + m, x2, y2),
                    _ => (x1, y1, x2, y2 + m),
                };
                cabe(x1, y1, x2, y2)
                    && !bate(x1, y1, x2, y2)
                    && faixa_calma(tela, vx1, vy1, vx2, vy2, ref_media)
            });
            if ok {
                (mx, my) = (nx, ny);
            } else {
                parou[eixo] = true;
            }
        }
    }
    [
        (cx - mx).floor() as i32,
        (cy - my).floor() as i32,
        (cx + mx).ceil() as i32,
        (cy + my).ceil() as i32,
    ]
}

/// Brilho médio de um retângulo da página (para comparar com as faixas novas).
fn media_lum(tela: &Tela, x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    let (tw, th) = (tela.largura as i32, tela.altura as i32);
    let (x0, y0) = (
        (x1.floor() as i32).clamp(0, tw - 1),
        (y1.floor() as i32).clamp(0, th - 1),
    );
    let (xe, ye) = (
        (x2.ceil() as i32).clamp(x0 + 1, tw),
        (y2.ceil() as i32).clamp(y0 + 1, th),
    );
    let (mut soma, mut n) = (0f64, 0f64);
    for y in (y0..ye).step_by(2) {
        for x in (x0..xe).step_by(2) {
            let o = ((y * tw + x) * 3) as usize;
            soma += lum(
                f64::from(tela.rgb[o]),
                f64::from(tela.rgb[o + 1]),
                f64::from(tela.rgb[o + 2]),
            );
            n += 1.0;
        }
    }
    soma / n
}

/// A faixa é calma (pouca variação de brilho), sem uma linha reta escura ou clara cruzando
/// (borda de quadro) e sem fundo saindo do que o texto já tem em volta.
fn faixa_calma(tela: &Tela, x1: f64, y1: f64, x2: f64, y2: f64, ref_media: f64) -> bool {
    let (tw, th) = (tela.largura as i32, tela.altura as i32);
    let (x0, y0) = (
        (x1.floor() as i32).clamp(0, tw),
        (y1.floor() as i32).clamp(0, th),
    );
    let (xe, ye) = (
        (x2.ceil() as i32).clamp(0, tw),
        (y2.ceil() as i32).clamp(0, th),
    );
    if xe <= x0 || ye <= y0 {
        return true;
    }
    let lum_em = |x: i32, y: i32| {
        let o = ((y * tw + x) * 3) as usize;
        lum(
            f64::from(tela.rgb[o]),
            f64::from(tela.rgb[o + 1]),
            f64::from(tela.rgb[o + 2]),
        )
    };
    let (mut soma, mut soma2, mut n) = (0f64, 0f64, 0f64);
    for y in y0..ye {
        for x in x0..xe {
            let v = lum_em(x, y);
            soma += v;
            soma2 += v * v;
            n += 1.0;
        }
    }
    let media = soma / n;
    let desvio = (soma2 / n - media * media).max(0.0).sqrt();
    if desvio > 28.0 || (media - ref_media).abs() > 50.0 {
        return false;
    }
    // Linha reta escura ou clara ao longo do lado comprido da faixa: borda de quadro.
    let horizontal = xe - x0 >= ye - y0;
    let (voltas, tam) = if horizontal {
        (ye - y0, xe - x0)
    } else {
        (xe - x0, ye - y0)
    };
    for k in 0..voltas {
        let (mut escuros, mut claros) = (0, 0);
        for j in 0..tam {
            let v = if horizontal {
                lum_em(x0 + j, y0 + k)
            } else {
                lum_em(x0 + k, y0 + j)
            };
            if v < 60.0 {
                escuros += 1;
            } else if v > 245.0 && media < 235.0 {
                claros += 1;
            }
        }
        if tam >= 12
            && (f64::from(escuros) >= f64::from(tam) * 0.85
                || f64::from(claros) >= f64::from(tam) * 0.85)
        {
            return false;
        }
    }
    true
}

/// O anel de 3 px em volta da área apagada tem a cor do fundo (fundo liso até fora dela).
fn mesma_cor_em_volta(c: &Ctx, reg: &Regiao, fundo: &Dominante, q: Quad) -> bool {
    let dentro = |x: i32, y: i32| {
        x + c.esq >= q.0 && x + c.esq < q.2 && y + c.topo >= q.1 && y + c.topo < q.3
    };
    let anel = dominante(reg, |x, y| {
        let (x, y) = (x as i32, y as i32);
        !dentro(x, y)
            && (dentro(x - 3, y) || dentro(x + 3, y) || dentro(x, y - 3) || dentro(x, y + 3))
    });
    let rgb = anel.rgb.map(|v| f64::from(v as f32));
    anel.parte >= 0.9
        && (rgb[0] - fundo.rgb[0]).abs()
            + (rgb[1] - fundo.rgb[1]).abs()
            + (rgb[2] - fundo.rgb[2]).abs()
            <= 30.0
}

/// Componentes de 4 vizinhos de um mapa, começando em ordem de varredura.
fn componentes(mapa: &[bool], larg: usize, alt: usize) -> Vec<Vec<usize>> {
    let mut visto = vec![false; larg * alt];
    let mut saida = Vec::new();
    let mut pilha = Vec::new();
    for ini in 0..larg * alt {
        if !mapa[ini] || visto[ini] {
            continue;
        }
        let mut comp = Vec::new();
        pilha.push(ini);
        visto[ini] = true;
        while let Some(i) = pilha.pop() {
            comp.push(i);
            let (x, y) = (i % larg, i / larg);
            let mut vai = |j: usize| {
                if mapa[j] && !visto[j] {
                    visto[j] = true;
                    pilha.push(j);
                }
            };
            if x > 0 {
                vai(i - 1);
            }
            if x + 1 < larg {
                vai(i + 1);
            }
            if y > 0 {
                vai(i - larg);
            }
            if y + 1 < alt {
                vai(i + larg);
            }
        }
        saida.push(comp);
    }
    saida
}

/// Cresce a máscara `passos` pixels (8 vizinhos), só para onde `aceita` deixa: o que encosta
/// nas letras e tem a cor delas (borda antisserrilhada) ou a do contorno.
fn crescer(
    mascara: &mut [bool],
    larg: usize,
    alt: usize,
    passos: usize,
    aceita: impl Fn(usize) -> bool,
) {
    for _ in 0..passos {
        let mut novos = Vec::new();
        for y in 0..alt {
            for x in 0..larg {
                let i = y * larg + x;
                if mascara[i] || !aceita(i) {
                    continue;
                }
                let encosta = (y.saturating_sub(1)..=(y + 1).min(alt - 1)).any(|yy| {
                    (x.saturating_sub(1)..=(x + 1).min(larg - 1)).any(|xx| mascara[yy * larg + xx])
                });
                if encosta {
                    novos.push(i);
                }
            }
        }
        if novos.is_empty() {
            break;
        }
        for i in novos {
            mascara[i] = true;
        }
    }
}

/// Fundo liso, sem miolo: as letras são componentes de tinta que ficam quase todos dentro das
/// linhas (§4.7). Devolve a máscara e se o fundo, afinal, tem textura.
fn letras_do_fundo_liso(
    c: &Ctx,
    reg: &Regiao,
    fundo: &Dominante,
    em_area: &[bool],
    em_faixa: &[bool],
) -> (Vec<bool>, bool) {
    let (l, a) = (c.larg, c.alt);
    let lh = c.lh;
    let tinta: Vec<bool> = (0..l * a)
        .map(|i| em_area[i] && reg.dist(i, &fundo.rgb) > 45.0)
        .collect();
    let mut mascara = vec![false; l * a];
    let mut recusado = vec![false; l * a];
    let mut migalhas: Vec<Vec<usize>> = Vec::new();
    // Fora da área do texto mas dentro da página: conta como borda da letra (§4.7).
    let fora = |xx: i64, yy: i64| {
        let (px, py) = (xx + i64::from(c.esq), yy + i64::from(c.topo));
        px >= 0
            && py >= 0
            && px < i64::from(c.pag_l)
            && py < i64::from(c.pag_a)
            && !(xx >= 0
                && yy >= 0
                && xx < l as i64
                && yy < a as i64
                && em_area[yy as usize * l + xx as usize])
    };
    for comp in componentes(&tinta, l, a) {
        let (mut dentro, mut borda, mut so_faixa) = (0usize, false, true);
        let (mut min_y, mut max_y, mut min_x, mut max_x) = (a, 0usize, l, 0usize);
        for &i in &comp {
            let (x, y) = (i % l, i / l);
            if c.em_folga[i] {
                dentro += 1;
            }
            if !em_faixa[i] {
                so_faixa = false;
            }
            min_y = min_y.min(y);
            max_y = max_y.max(y);
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            let (xi, yi) = (x as i64, y as i64);
            if fora(xi - 1, yi) || fora(xi + 1, yi) || fora(xi, yi - 1) || fora(xi, yi + 1) {
                borda = true;
            }
        }
        let parte = dentro as f64 / comp.len() as f64;
        let maior = (max_x - min_x + 1).max(max_y - min_y + 1) as f64;
        let fino = comp.len() as f64 / maior <= 3f64.max(lh * 0.18);
        let letra = parte >= 0.6 && (!borda || (parte >= 0.85 && !fino));
        let alto = (max_y - min_y + 1) as f64;
        let ao_lado = c.linhas.iter().any(|k| {
            f64::from(min_y as i32 + c.topo) <= k[3]
                && f64::from(max_y as i32 + c.topo) >= k[1]
                && (f64::from(min_x as i32 + c.esq) - k[2])
                    .abs()
                    .min((k[0] - f64::from(max_x as i32 + c.esq)).abs())
                    <= lh
        });
        let perdida = so_faixa
            && !borda
            && alto >= lh * 0.4
            && alto <= lh * 1.4
            && comp.len() as f64 >= alto * 2.0
            && ao_lado;
        if !letra && !perdida {
            if borda && fino {
                for &i in &comp {
                    recusado[i] = true;
                }
            }
        } else if (comp.len() as f64) < lh * lh * 0.03 {
            migalhas.push(comp);
        } else {
            for &i in &comp {
                mascara[i] = true;
            }
        }
    }
    // Pedacinho colado num traço recusado é o contorno do balão partido, não pontuação.
    let perto_borda = dilatar(&recusado, l, a, 4f64.max(arredonda(lh * 0.12)) as i32, None);
    for comp in &migalhas {
        if !comp.iter().any(|&i| perto_borda[i]) {
            for &i in comp {
                mascara[i] = true;
            }
        }
    }
    let mascara = dilatar(
        &mascara,
        l,
        a,
        2f64.max(arredonda(lh * 0.06)) as i32,
        Some(em_area),
    );
    let (mut total, mut sobra) = (0usize, 0usize);
    for i in 0..l * a {
        if !c.em_folga[i] {
            continue;
        }
        total += 1;
        if !mascara[i] && !perto_borda[i] && reg.dist(i, &fundo.rgb) > 60.0 {
            sobra += 1;
        }
    }
    (mascara, sobra as f64 > total as f64 * 0.06)
}

/// As letras desta fala a partir da probabilidade do detector (D-018): o que o detector marca
/// perto das linhas dela, a borda fraca que encosta, e o que encosta com a cor da letra ou do
/// contorno. Nada de "destoa do anel" em toda a caixa da linha: isso comia traço da arte.
fn letras_do_detector(c: &Ctx, reg: &Regiao, prob: &[u8]) -> Option<Vec<bool>> {
    let (l, a) = (c.larg, c.alt);
    let alcance = c.folga.max(arredonda(c.lh * 0.25));
    let perto = mapa_caixas(c.linhas, alcance, c.esq, c.topo, l, a);
    let mut area_linhas = 0usize;
    for y in (0..a).step_by(2) {
        for x in (0..l).step_by(2) {
            if c.em_linha[c.i(x, y)] {
                area_linhas += 4;
            }
        }
    }
    let mut letras: Vec<bool> = (0..l * a)
        .map(|i| perto[i] && prob[i] > LIMIAR_LETRA)
        .collect();
    if (contar(&letras) as f64) < area_linhas as f64 * 0.03 {
        return None;
    }
    // Borda: o que o detector marca fraco, mas encosta numa letra (só junto da linha: a chance
    // fraca escorre pelo contorno do balão).
    let junto = mapa_caixas(c.linhas, c.folga, c.esq, c.topo, l, a);
    crescer_prob(&mut letras, l, a, prob, &junto);
    // A cor da letra, no miolo dela (sem a franja).
    let miolo: Vec<bool> = (0..l * a)
        .map(|i| {
            let (x, y) = (i % l, i / l);
            letras[i]
                && x > 0
                && y > 0
                && x + 1 < l
                && y + 1 < a
                && letras[i - 1]
                && letras[i + 1]
                && letras[i - l]
                && letras[i + l]
        })
        .collect();
    let base = if contar(&miolo) > 8 { &miolo } else { &letras };
    // Contorno: logo fora da máscara há uma cor que não é a do fundo mais longe.
    let perto1 = dilatar(&letras, l, a, 2, None);
    let anel1: Vec<bool> = (0..l * a).map(|i| perto1[i] && !letras[i]).collect();
    let longe = dilatar(&letras, l, a, 8, None);
    let medio = dilatar(&letras, l, a, 5, None);
    let anel2: Vec<bool> = (0..l * a).map(|i| longe[i] && !medio[i]).collect();
    let d1 = dominante(reg, |x, y| anel1[y * l + x]);
    let d2 = dominante(reg, |x, y| anel2[y * l + x]);
    // A máscara do detector pega o vão entre as letras: a cor mais comum dentro dela pode ser o
    // fundo. A cor da letra é a mais comum entre o que não é o fundo em volta.
    let tinta_base: Vec<bool> = (0..l * a)
        .map(|i| base[i] && reg.dist(i, &d2.rgb) >= 60.0)
        .collect();
    let base: Vec<bool> = if d2.parte > 0.0 && contar(&tinta_base) * 20 > contar(base) {
        tinta_base
    } else {
        base.to_vec()
    };
    let cor_letra = dominante(reg, |x, y| base[y * l + x]).rgb;
    let da_letra = cores_comuns(reg, &base, 0.01);
    let dif = (d1.rgb[0] - d2.rgb[0]).abs()
        + (d1.rgb[1] - d2.rgb[1]).abs()
        + (d1.rgb[2] - d2.rgb[2]).abs();
    let mut contorno = d1.parte >= 0.45 && dif >= 70.0 && d2.parte > 0.0;
    // Contorno largo (onomatopeia de borda branca grossa): o anel de 6–8 px ainda cai nele e a
    // regra de cima não o vê. Mede a espessura; só vale se ele acaba antes de ~0,35 da letra.
    let largo = if contorno || d1.parte < 0.8 || l1(&d1.rgb, &cor_letra) < 100.0 {
        None
    } else {
        espessura_contorno(
            reg,
            &letras,
            d1.rgb,
            3usize.max(arredonda(c.lh * 0.35) as usize),
        )
    };
    contorno |= largo.is_some();
    let (ref_cor, tol, passos) = match largo {
        Some(e) => (d1.rgb, 75.0, e + 1),
        None if contorno => (d1.rgb, 75.0, 2usize.max(arredonda(c.lh * 0.14) as usize)),
        None => (cor_letra, 60.0, 2),
    };
    let antes_cor = letras.clone();
    crescer(&mut letras, l, a, passos, |i| {
        perto[i] && reg.dist(i, &ref_cor) <= tol
    });
    // Crescer por cor não pode inundar: contorno da mesma cor do fundo, ou letra preta encostada
    // numa borda de quadro, comeriam a arte. Se a máscara mais que dobrou, volta ao detector.
    // Vale também para o contorno largo: letra preta num quadro branco sobre arte "tem contorno"
    // até a borda do quadro, e a máscara engoliria o quadro inteiro.
    if contar(&letras) > 2 * contar(&antes_cor) {
        letras = antes_cor.clone();
    }
    // Letra em degradê, brilho ou cor (o detector marca só pedaços): segue a tinta de vizinho
    // em vizinho enquanto ela muda devagar e continua longe do fundo; os furos que sobram
    // dentro da letra entram também. Sem isso o modelo vê os pedaços e redesenha a letra.
    // Letra que o detector não viu (só a cor dela, dentro da linha lida) também semeia.
    let passos = 2usize.max(arredonda(c.lh * 0.2) as usize);
    // O anel pode cair em pedaços da letra que o detector não marcou: cor que também é da
    // letra não conta como fundo.
    // A máscara do detector também pega fundo entre as letras: cor que é mais comum longe das
    // linhas que dentro da máscara é fundo, mesmo aparecendo nela. (O anel em volta da máscara
    // não serve de régua: quando o detector erra a letra, o anel cai em cima dela.)
    let fora: Vec<bool> = (0..l * a).map(|i| !c.em_linha[i] && !longe[i]).collect();
    let parte_perto = |m: &[bool], f: &[f64; 3]| {
        let (mut n, mut k) = (0usize, 0usize);
        for i in (0..l * a).filter(|&i| m[i]) {
            n += 1;
            if reg.dist(i, f) < 60.0 {
                k += 1;
            }
        }
        k as f64 / n.max(1) as f64
    };
    // Também as cores comuns longe das linhas (traços da arte, linhas de velocidade): por elas a
    // tinta subia em faixas retas acima das letras.
    let mut fundos: Vec<[f64; 3]> = cores_comuns(reg, &anel2, 0.1)
        .into_iter()
        .chain(cores_comuns(reg, &fora, 0.05))
        .filter(|f| {
            l1(f, &d2.rgb) >= 60.0
                && (da_letra.iter().all(|t| l1(f, t) >= 60.0)
                    || parte_perto(&fora, f) > parte_perto(&base, f))
        })
        .collect();
    if d2.parte > 0.0 {
        fundos.push(d2.rgb);
    }
    let longe_do_fundo = |i: usize, min: f64| fundos.iter().all(|f| reg.dist(i, f) >= min);
    let mut semente = letras.clone();
    let lum_fundo = lum(d2.rgb[0], d2.rgb[1], d2.rgb[2]);
    // Também a tinta que destoa muito do fundo em volta (o topo escuro de uma letra em degradê,
    // a pontuação que o detector perdeu), longe de toda cor de fundo. Só traço grosso: uma
    // abertura de 2 px tira o contorno fino do balão que cruza a caixa da linha.
    let destoa: Vec<bool> = (0..l * a)
        .map(|i| c.em_linha[i] && (reg.lum(i) - lum_fundo).abs() > 100.0 && longe_do_fundo(i, 90.0))
        .collect();
    let fora_destoa: Vec<bool> = destoa.iter().map(|&d| !d).collect();
    let miolo_destoa: Vec<bool> = dilatar(&fora_destoa, l, a, 2, None)
        .iter()
        .map(|&f| !f)
        .collect();
    let destoa = dilatar(&miolo_destoa, l, a, 2, Some(&destoa));
    let extra: Vec<bool> = (0..l * a)
        .map(|i| {
            !letras[i]
                && (destoa[i]
                    || (c.em_linha[i]
                        && reg.dist(i, &cor_letra) <= 50.0
                        && longe_do_fundo(i, 90.0)))
        })
        .collect();
    somar_encostados(&mut semente, &extra, &letras, l, a);
    // A tinta não sai da linha lida mais a folga: andando por traços claros da arte (linhas de
    // velocidade) ela chegava ao contorno do balão e o apagava.
    let mut tinta = crescer_tinta(&semente, reg, &junto, &fundos, passos);
    tirar_travessas(&mut tinta, &letras, &junto, l, a);
    // O contorno da letra tem espessura de uma fração da linha: tinta que se afasta mais que
    // isso do detector (e não é semente) seguiu uma faixa da arte da mesma cor (calha branca
    // entre quadros, borda preta) até onde os passos deixaram.
    let alcance_tinta = 6usize.max(arredonda(c.lh * 0.25) as usize);
    let perto_det = dilatar(&letras, l, a, alcance_tinta as i32, None);
    for i in 0..l * a {
        if tinta[i] && !perto_det[i] && !semente[i] {
            tinta[i] = false;
        }
    }
    // Pedaço que o detector não marcou e fica quase todo fora da linha lida é arte (o contorno
    // do balão na folga da caixa), não letra.
    for comp in componentes(&tinta, l, a) {
        let na_linha = comp.iter().filter(|&&i| c.em_linha[i]).count();
        if na_linha * 2 < comp.len() && !comp.iter().any(|&i| letras[i]) {
            for i in comp {
                tinta[i] = false;
            }
        }
    }
    let n_antes = contar(&letras);
    if contar(&tinta) as f64 <= n_antes as f64 * 1.8 {
        letras = tinta;
    }
    tapar_furos(&mut letras, l, a, (c.lh * 0.3).powi(2) as usize);
    // Halo, brilho e antisserrilhado de qualquer cor: o que encosta e não é fundo.
    // Em fundo escuro o brilho da letra (dourado, neon) é fraco e largo: vermelho-escuro a
    // 25–70 do preto e até ~lh·0,14 de distância. Fica de fora, e o modelo pinta o buraco com ele.
    let escuro = lum_fundo < 60.0;
    let mut halo = letras.clone();
    let alcance = if escuro { 0.14 } else { 0.08 };
    let passos_halo = 2usize.max(arredonda(c.lh * alcance) as usize);
    let (limiar, teto) = if escuro { (25.0, 2.5) } else { (45.0, 1.5) };
    crescer(&mut halo, l, a, passos_halo, |i| {
        junto[i] && longe_do_fundo(i, limiar)
    });
    if contar(&halo) as f64 <= contar(&letras) as f64 * teto {
        letras = halo;
    } else {
        // Arte com textura em volta: o halo largo se espalha por ela. Os 2 px colados ainda
        // levam o resto do contorno escuro, que o modelo transformava em pintinhas.
        let mut perto_halo = letras.clone();
        crescer(&mut perto_halo, l, a, 2, |i| {
            junto[i] && longe_do_fundo(i, limiar)
        });
        if contar(&perto_halo) as f64 <= contar(&letras) as f64 * teto {
            letras = perto_halo;
        }
    }
    // Contorno branco em volta de letra escura sobre fundo claro (lilás, degradê): a ~40 do
    // fundo pela soma dos canais, passa por fundo acima. Mas é bem mais claro que o fundo ali
    // perto, e se fica de fora o modelo pinta o buraco com ele (mancha esbranquiçada).
    if lum(ref_cor[0], ref_cor[1], ref_cor[2]) < lum_fundo {
        let fora: Vec<bool> = dilatar(&letras, l, a, passos_halo as i32 + 2, None)
            .iter()
            .map(|&d| !d)
            .collect();
        let raio_local = 6usize.max(arredonda(c.lh * 0.3) as usize);
        let local = lum_local(reg, &fora, raio_local);
        let mut claro = letras.clone();
        crescer(&mut claro, l, a, passos_halo, |i| {
            junto[i] && local[i].is_some_and(|m| reg.lum(i) > m + 15.0)
        });
        if contar(&claro) as f64 <= contar(&letras) as f64 * 1.8 {
            letras = claro;
        }
    }
    // Contorno preto sobre arte clara: a borda de 1–2 px dele, mais escura que toda cor de
    // fundo, às vezes escapa da máscara e vira pintinhas escuras no que o modelo pinta.
    let lum_min = fundos
        .iter()
        .map(|f| lum(f[0], f[1], f[2]))
        .fold(255.0, f64::min);
    if lum(ref_cor[0], ref_cor[1], ref_cor[2]) < 80.0 && lum_min > 100.0 {
        let mut escura = letras.clone();
        crescer(&mut escura, l, a, 2, |i| {
            junto[i] && reg.lum(i) < lum_min - 15.0
        });
        if contar(&escura) as f64 <= contar(&letras) as f64 * 1.3 {
            letras = escura;
        }
    }
    // Franja antisserrilhada: pixel que é uma mistura da cor mais de fora (contorno ou letra)
    // com o fundo em volta. Só entra o que está na linha entre as duas cores e encosta na máscara.
    let longe = dilatar(&letras, l, a, 6, None);
    let medio = dilatar(&letras, l, a, 3, None);
    let anel: Vec<bool> = (0..l * a).map(|i| longe[i] && !medio[i]).collect();
    let redor = dominante(reg, |x, y| anel[y * l + x]);
    let v = [
        ref_cor[0] - redor.rgb[0],
        ref_cor[1] - redor.rgb[1],
        ref_cor[2] - redor.rgb[2],
    ];
    let vv = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if redor.parte >= 0.4 && vv > 900.0 {
        let fundo = redor.rgb;
        crescer(&mut letras, l, a, 2, |i| {
            if !perto[i] {
                return false;
            }
            let p = reg.rgb(i);
            let d = [p[0] - fundo[0], p[1] - fundo[1], p[2] - fundo[2]];
            let t = (d[0] * v[0] + d[1] * v[1] + d[2] * v[2]) / vv;
            if !(0.12..=1.25).contains(&t) {
                return false;
            }
            let r = [d[0] - v[0] * t, d[1] - v[1] * t, d[2] - v[2] * t];
            (r[0] * r[0] + r[1] * r[1] + r[2] * r[2]).sqrt() <= 30.0
        });
    }
    // A beirada de um contorno largo deixa arcos claros: um pixel a mais.
    Some(if contorno {
        dilatar(&letras, l, a, 1, None)
    } else {
        letras
    })
}

/// Soma em `semente` só os pedaços de `extra` que encostam (até 2 px) no que o detector
/// marcou: a pontuação perdida e o topo da letra encostam; o cabelo preto da arte dentro da
/// caixa (letra preta também) fica à parte.
fn somar_encostados(semente: &mut [bool], extra: &[bool], letras: &[bool], l: usize, a: usize) {
    let encosta = dilatar(letras, l, a, 2, None);
    for comp in componentes(extra, l, a) {
        if comp.iter().any(|&i| encosta[i]) {
            for i in comp {
                semente[i] = true;
            }
        }
    }
}

/// Tinta que atravessa a caixa da linha (com a folga) de um lado ao outro, numa linha ou numa
/// coluna, é borda de quadro ou vão entre quadros, não letra: a letra cabe na caixa. Sai tudo
/// menos o que o detector marcou.
fn tirar_travessas(tinta: &mut [bool], letras: &[bool], junto: &[bool], l: usize, a: usize) {
    let mut tirar = vec![false; l * a];
    let mut varrer = |n: usize, m: usize, idx: &dyn Fn(usize, usize) -> usize| {
        for u in 0..n {
            let mut v = 0;
            while v < m {
                if !junto[idx(u, v)] {
                    v += 1;
                    continue;
                }
                let ini = v;
                while v < m && junto[idx(u, v)] {
                    v += 1;
                }
                if (ini..v).all(|w| tinta[idx(u, w)]) {
                    for w in ini..v {
                        tirar[idx(u, w)] = true;
                    }
                }
            }
        }
    };
    varrer(a, l, &|y, x| y * l + x);
    varrer(l, a, &|x, y| y * l + x);
    for i in 0..l * a {
        if tirar[i] && !letras[i] {
            tinta[i] = false;
        }
    }
}

/// Cresce por continuidade de cor: entra o pixel que encosta na máscara, tem quase a cor do
/// vizinho já marcado (L1 ≤ 40, acompanha um degradê) e fica longe de toda cor de `fundos`
/// (L1 ≥ 90).
fn crescer_tinta(
    letras: &[bool],
    reg: &Regiao,
    perto: &[bool],
    fundos: &[[f64; 3]],
    passos: usize,
) -> Vec<bool> {
    let (l, a) = (reg.larg, reg.alt);
    let mut m = letras.to_vec();
    let mut borda: Vec<usize> = (0..l * a).filter(|&i| m[i]).collect();
    for _ in 0..passos {
        let mut novos = Vec::new();
        for &i in &borda {
            let (x, y) = (i % l, i / l);
            let cor = reg.rgb(i);
            for yy in y.saturating_sub(1)..=(y + 1).min(a - 1) {
                for xx in x.saturating_sub(1)..=(x + 1).min(l - 1) {
                    let j = yy * l + xx;
                    if !m[j]
                        && perto[j]
                        && reg.dist(j, &cor) <= 40.0
                        && fundos.iter().all(|f| reg.dist(j, f) >= 90.0)
                    {
                        m[j] = true;
                        novos.push(j);
                    }
                }
            }
        }
        if novos.is_empty() {
            break;
        }
        borda = novos;
    }
    m
}

/// Espessura do contorno de cor `cor` em volta da máscara: anéis de 1 px para fora até a parte
/// do anel com essa cor cair a menos de 70% da do primeiro anel (um lado do contorno pode
/// encostar num fundo da mesma cor). `None` se não cai até `maximo` (é o fundo, não contorno).
fn espessura_contorno(
    reg: &Regiao,
    letras: &[bool],
    cor: [f64; 3],
    maximo: usize,
) -> Option<usize> {
    let (l, a) = (reg.larg, reg.alt);
    let mut dentro = letras.to_vec();
    let mut primeira = 0.0;
    for k in 1..=maximo + 1 {
        let fora = dilatar(&dentro, l, a, 1, None);
        let (mut n, mut iguais) = (0usize, 0usize);
        for i in (0..l * a).filter(|&i| fora[i] && !dentro[i]) {
            n += 1;
            if reg.dist(i, &cor) <= 75.0 {
                iguais += 1;
            }
        }
        if n == 0 {
            return None;
        }
        let parte = iguais as f64 / n as f64;
        if k == 1 {
            primeira = parte;
        }
        if parte < primeira * 0.7 {
            return (k > 2).then_some(k - 1);
        }
        dentro = fora;
    }
    None
}

fn l1(p: &[f64; 3], q: &[f64; 3]) -> f64 {
    (p[0] - q[0]).abs() + (p[1] - q[1]).abs() + (p[2] - q[2]).abs()
}

/// As cores que ocupam ao menos `parte_min` de `mapa` (caixas de 32 tons por canal, média de
/// cada caixa): um fundo de duas cores (branco e verde-claro) dá as duas.
fn cores_comuns(reg: &Regiao, mapa: &[bool], parte_min: f64) -> Vec<[f64; 3]> {
    let mut caixas = vec![(0u32, [0f64; 3]); 512];
    let mut total = 0u32;
    for i in (0..mapa.len()).filter(|&i| mapa[i]) {
        let c = reg.rgb(i);
        let k = c
            .iter()
            .fold(0usize, |k, &v| k * 8 + (v.clamp(0.0, 255.0) as usize >> 5));
        caixas[k].0 += 1;
        for (s, v) in caixas[k].1.iter_mut().zip(c) {
            *s += v;
        }
        total += 1;
    }
    caixas
        .into_iter()
        .filter(|(n, _)| *n > 0 && f64::from(*n) >= f64::from(total) * parte_min)
        .map(|(n, s)| s.map(|v| v / f64::from(n)))
        .collect()
}

/// Furo pequeno e fechado na máscara (até `maximo` pixels, sem tocar a borda da região) entra.
fn tapar_furos(m: &mut [bool], l: usize, a: usize, maximo: usize) {
    let fora: Vec<bool> = m.iter().map(|&v| !v).collect();
    for comp in componentes(&fora, l, a) {
        let borda = comp.iter().any(|&i| {
            let (x, y) = (i % l, i / l);
            x == 0 || y == 0 || x + 1 == l || y + 1 == a
        });
        if !borda && comp.len() <= maximo {
            for i in comp {
                m[i] = true;
            }
        }
    }
}

/// Histerese: pixels com probabilidade fraca (`LIMIAR_BORDA`) ligados a uma letra entram.
fn crescer_prob(letras: &mut [bool], l: usize, a: usize, prob: &[u8], perto: &[bool]) {
    let mut pilha: Vec<usize> = (0..l * a).filter(|&i| letras[i]).collect();
    while let Some(i) = pilha.pop() {
        let (x, y) = (i % l, i / l);
        for yy in y.saturating_sub(1)..=(y + 1).min(a - 1) {
            for xx in x.saturating_sub(1)..=(x + 1).min(l - 1) {
                let j = yy * l + xx;
                if !letras[j] && perto[j] && prob[j] > LIMIAR_BORDA {
                    letras[j] = true;
                    pilha.push(j);
                }
            }
        }
    }
}

/// Apaga as letras: redor liso, preenche suave (fundo chapado fica exato, degradê continua);
/// senão, reconstrói com o modelo numa área com contexto, em resolução real. `true` quando
/// as letras saíram.
fn apagar_letras(
    tela: &mut Tela,
    reg: &mut Regiao,
    c: &Ctx,
    pesos: &[u8],
    mo: &mut dyn Modelos,
    conferir: bool,
) -> bool {
    let (l, a) = (c.larg, c.alt);
    let marcado: Vec<bool> = pesos.iter().map(|&p| p == 255).collect();
    let longe = dilatar(&marcado, l, a, 6, None);
    let perto = dilatar(&marcado, l, a, 2, None);
    let anel: Vec<bool> = (0..l * a).map(|i| longe[i] && !perto[i]).collect();
    let redor = dominante(reg, |x, y| anel[y * l + x]);
    if redor.parte >= 0.8 {
        // Redor chapado de verdade (balão branco, tom liso): o ruído de JPEG e o cinza do
        // antisserrilhado perto das letras também viram a cor exata, senão fica fantasma.
        // O ruído de JPEG passa de 3 com folga; 24 ainda separa um degradê de verdade.
        // Brilho em volta da letra (sombra suave, contorno claro) vai até ~lh·0,15: o raio da
        // limpeza acompanha. Um anel logo além desse brilho mede o tom do balão de verdade;
        // o anel colado na letra cai dentro do brilho e daria a cor dele, deixando um borrão.
        let raio = 6.max((c.lh * 0.15).round() as i32);
        let liso_em = |anel: &[bool], cor: &[f64; 3]| {
            let n_anel = contar(anel);
            let n_perto = (0..l * a)
                .filter(|&i| anel[i] && reg.dist(i, cor) <= 24.0)
                .count();
            n_anel > 0 && n_perto as f64 >= n_anel as f64 * 0.9
        };
        let alem = dilatar(&marcado, l, a, raio + 4, None);
        let dentro = dilatar(&marcado, l, a, raio, None);
        let anel_alem: Vec<bool> = (0..l * a).map(|i| alem[i] && !dentro[i]).collect();
        let redor_alem = dominante(reg, |x, y| anel_alem[y * l + x]);
        let fundo = if liso_em(&anel_alem, &redor_alem.rgb) {
            Some(cor_exata(reg, &anel_alem, redor_alem.rgb))
        } else if liso_em(&anel, &redor.rgb) {
            Some(cor_exata(reg, &anel, redor.rgb))
        } else {
            None
        };
        let salvo = reg.dados.clone();
        preencher(reg, pesos);
        if let Some(fundo) = fundo {
            limpar_liso(reg, &salvo, &marcado, fundo, raio);
        }
        if conferir {
            let (mut total, mut sobra) = (0usize, 0usize);
            for i in 0..l * a {
                if c.em_linha[i] {
                    total += 1;
                    if reg.dist(i, &redor.rgb) > 90.0 {
                        sobra += 1;
                    }
                }
            }
            // Ainda sobra tinta nas linhas: letra colorida que o detector não marcou.
            if sobra as f64 > total as f64 * 0.04 {
                reg.dados.copy_from_slice(&salvo);
                return false;
            }
        }
        return true;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (l, a, 0usize, 0usize);
    for i in 0..l * a {
        if pesos[i] > 0 {
            let (x, y) = (i % l, i / l);
            (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
        }
    }
    if x0 > x1 {
        return false;
    }
    let ext = (x1 - x0 + 1).max(y1 - y0 + 1) as i32;
    let contexto = 64.max(ext / 2);
    let px0 = (c.esq + x0 as i32 - contexto).max(0);
    let py0 = (c.topo + y0 as i32 - contexto).max(0);
    let px1 = (c.esq + x1 as i32 + 1 + contexto).min(c.pag_l);
    let py1 = (c.topo + y1 as i32 + 1 + contexto).min(c.pag_a);
    let (cw, ch) = ((px1 - px0) as usize, (py1 - py0) as usize);
    let mut recorte = Regiao::ler(tela, px0, py0, cw, ch);
    let mut buracos = vec![0u8; cw * ch];
    for y in y0..=y1 {
        for x in x0..=x1 {
            let p = pesos[y * l + x];
            if p > 0 {
                let (rx, ry) = (c.esq + x as i32 - px0, c.topo + y as i32 - py0);
                buracos[ry as usize * cw + rx as usize] = p;
            }
        }
    }
    apertar_bloco(&recorte, &mut buracos);
    // O modelo recebe a máscara justa: 255 nas letras e só a borda suave de 1–2 px em peso
    // intermediário (crescer a máscara piora o resultado). A saída dele entra como está: puxar o
    // brilho para o do redor trazia o contorno escuro e a arte de volta como mancha cinza.
    let base = recorte.dados.clone();
    if mo.reconstruir(&mut recorte.dados, cw, ch, &buracos) {
        if quase_cinza(&base) {
            tirar_cor(&mut recorte.dados, &buracos);
        }
        retas(&base, &mut recorte.dados, cw, ch, &buracos);
        recorte.gravar(tela);
        *reg = Regiao::ler(tela, reg.esq, reg.topo, reg.larg, reg.alt);
    } else {
        // Modelo falhou: o preenchimento suave ainda é melhor que deixar a letra.
        preencher(reg, pesos);
    }
    true
}

/// Buraco em bloco (a caixa do texto inteira, como num balão espinhoso): o que dentro dele já é
/// o fundo volta a ser contexto e só a tinta (com 3 px de folga) fica para o modelo. Sem isso
/// ele inventa o miolo do balão a partir da borda e sai um borrão cinza. Só quando uma cor
/// domina o buraco (fundo liso entre as letras); em arte o buraco fica como está.
fn apertar_bloco(recorte: &Regiao, buracos: &mut [u8]) {
    let (l, a) = (recorte.larg, recorte.alt);
    let fundo = dominante(recorte, |x, y| buracos[y * l + x] > 0);
    if fundo.parte < 0.5 {
        return;
    }
    let tinta: Vec<bool> = (0..l * a)
        .map(|i| buracos[i] > 0 && recorte.dist(i, &fundo.rgb) > 40.0)
        .collect();
    let perto = dilatar(&tinta, l, a, 3, None);
    for (b, p) in buracos.iter_mut().zip(perto) {
        if !p {
            *b = 0;
        }
    }
}

/// Brilho médio do fundo em volta de cada pixel: média dos pixels de `fora` numa janela de
/// `raio` px (somas acumuladas, O(n)). Nenhum pixel de fora na janela dá `None`.
fn lum_local(reg: &Regiao, fora: &[bool], raio: usize) -> Vec<Option<f64>> {
    let (l, a) = (reg.larg, reg.alt);
    let (mut soma, mut n) = (vec![0f64; (l + 1) * (a + 1)], vec![0u32; (l + 1) * (a + 1)]);
    for y in 0..a {
        for x in 0..l {
            let i = y * l + x;
            let (v, c) = if fora[i] { (reg.lum(i), 1) } else { (0.0, 0) };
            let k = (y + 1) * (l + 1) + x + 1;
            soma[k] = v + soma[k - 1] + soma[k - l - 1] - soma[k - l - 2];
            n[k] = c + n[k - 1] + n[k - l - 1] - n[k - l - 2];
        }
    }
    let mut saida = vec![None; l * a];
    for y in 0..a {
        let (y0, y1) = (y.saturating_sub(raio), (y + raio + 1).min(a));
        for x in 0..l {
            let (x0, x1) = (x.saturating_sub(raio), (x + raio + 1).min(l));
            let q = |t: &[f64]| {
                t[y1 * (l + 1) + x1] - t[y0 * (l + 1) + x1] - t[y1 * (l + 1) + x0]
                    + t[y0 * (l + 1) + x0]
            };
            let c = n[y1 * (l + 1) + x1] + n[y0 * (l + 1) + x0]
                - n[y0 * (l + 1) + x1]
                - n[y1 * (l + 1) + x0];
            if c > 0 {
                saida[y * l + x] = Some(q(&soma) / f64::from(c));
            }
        }
    }
    saida
}

/// A cor exata mais comum do anel perto da dominante. A dominante é a média de um bin grosso:
/// o brilho azulado da letra entra na média e o balão branco sairia 249,252,255, um bloco
/// visível no branco puro em volta.
fn cor_exata(reg: &Regiao, anel: &[bool], perto_de: [f64; 3]) -> [f64; 3] {
    let mut conta: std::collections::HashMap<[u8; 3], u32> = std::collections::HashMap::new();
    for (i, _) in anel.iter().enumerate().filter(|(_, d)| **d) {
        if reg.dist(i, &perto_de) <= 24.0 {
            let p = reg.rgb(i).map(|v| v.round().clamp(0.0, 255.0) as u8);
            *conta.entry(p).or_default() += 1;
        }
    }
    // Empate: a menor cor, para o resultado não depender da ordem do mapa.
    conta
        .into_iter()
        .max_by_key(|&(c, n)| (n, std::cmp::Reverse(c)))
        .map_or(perto_de, |(c, _)| c.map(f64::from))
}

/// Redor chapado (balão branco, tom liso): o que destoa do fundo e fica todo a até `raio` px das
/// letras (a letra, o cinza do antisserrilhado, o ruído de JPEG em volta) vira a cor exata;
/// senão o preenchimento puxa o cinza da franja e fica o fantasma da letra. Um traço que
/// continua além disso (contorno do balão, arte) não é da letra e fica como estava.
fn limpar_liso(reg: &mut Regiao, salvo: &[f32], marcado: &[bool], fundo: [f64; 3], raio: i32) {
    let (l, a) = (reg.larg, reg.alt);
    let raio = dilatar(marcado, l, a, raio, None);
    let cor = fundo.map(|v| v as f32);
    let longe = |i: usize| {
        salvo[i * 3..i * 3 + 3]
            .iter()
            .zip(&cor)
            .map(|(p, q)| (p - q).abs())
            .sum::<f32>()
            > 24.0
    };
    let destoa: Vec<bool> = (0..l * a).map(longe).collect();
    let mut virar = vec![false; l * a];
    for i in 0..l * a {
        virar[i] = raio[i] && !destoa[i];
    }
    for comp in componentes(&destoa, l, a) {
        if comp.iter().all(|&i| raio[i]) {
            for i in comp {
                virar[i] = true;
            }
        }
    }
    for i in 0..l * a {
        if virar[i] {
            reg.dados[i * 3..i * 3 + 3].copy_from_slice(&cor);
        }
    }
}

/// Página em preto e branco (quase todo pixel com os três canais iguais).
fn quase_cinza(rgb: &[f32]) -> bool {
    let coloridos = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|p| p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]) > 12.0)
        .count();
    coloridos * 50 <= rgb.len() / 3
}

/// O modelo às vezes inventa um tom roxo ou amarelo no buraco; numa página cinza isso aparece
/// como mancha colorida. Leva o que ele pintou para o cinza de mesmo brilho.
fn tirar_cor(rgb: &mut [f32], buracos: &[u8]) {
    for (p, &b) in rgb.as_chunks_mut::<3>().0.iter_mut().zip(buracos) {
        if b > 0 {
            let y = 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2];
            p.fill(y);
        }
    }
}

/// Sem o detector (§4.9, textura): a cor da letra e as partes que ficam quase todas dentro das
/// linhas; só o que for letra (mais o contorno que encosta) é preenchido, nunca o retângulo
/// quando dá para separar as letras.
fn texto_sobre_arte(
    c: &Ctx,
    reg: &mut Regiao,
    fundo: &Dominante,
    plano: bool,
    mascara: &[bool],
    em_area: &[bool],
) -> Vec<bool> {
    let _ = em_area;
    let (l, a) = (c.larg, c.alt);
    let lh = c.lh;
    let alcance = 3f64.max(arredonda(lh * 0.14)) as usize;
    let cor = cor_texto(
        reg,
        |x, y| c.em_folga[y * l + x],
        |x, y| c.em_apagar[y * l + x] && !c.em_folga[y * l + x],
    );
    let eh_tinta = |i: usize| match &cor {
        Some(k) => reg.dist(i, k) <= 90.0,
        None => plano && reg.dist(i, &fundo.rgb) > 45.0,
    };
    let mesma: Vec<bool> = (0..l * a).map(|i| c.em_apagar[i] && eh_tinta(i)).collect();
    let mut letras = vec![false; l * a];
    for comp in componentes(&mesma, l, a) {
        let dentro = comp.iter().filter(|&&i| c.em_folga[i]).count();
        let min_y = comp.iter().map(|&i| i / l).min().unwrap_or(0);
        let max_y = comp.iter().map(|&i| i / l).max().unwrap_or(0);
        let parte = dentro as f64 / comp.len() as f64;
        if parte >= 0.7 && ((max_y - min_y) as f64 <= lh * 1.6 || parte >= 0.9) {
            for &i in &comp {
                letras[i] = true;
            }
        }
    }
    // Fundo liso listrado: letra é o que tem brilho bem diferente do fundo dentro das linhas.
    if plano {
        let chao = lum(fundo.rgb[0], fundo.rgb[1], fundo.rgb[2]);
        for i in 0..l * a {
            if mascara[i] || (c.em_folga[i] && (reg.lum(i) - chao).abs() > 100.0) {
                letras[i] = true;
            }
        }
    }
    let (mut total, mut acertos) = (0usize, 0usize);
    for i in 0..l * a {
        if c.em_folga[i] {
            total += 1;
            if letras[i] {
                acertos += 1;
            }
        }
    }
    let parte = acertos as f64 / total.max(1) as f64;
    if (0.02..=0.75).contains(&parte) {
        // Contorno e brilho: o que encosta na letra e contrasta com ela, até `alcance` px.
        let tinta = cor.unwrap_or(if lum(fundo.rgb[0], fundo.rgb[1], fundo.rgb[2]) < 128.0 {
            [255.0; 3]
        } else {
            [0.0; 3]
        });
        let clara = lum(tinta[0], tinta[1], tinta[2]) >= 128.0;
        let rgb = fundo.rgb;
        let r: &Regiao = reg;
        crescer(&mut letras, l, a, alcance, |i| {
            let v = r.lum(i);
            (plano && r.dist(i, &rgb) > 60.0) || (if clara { v < 70.0 } else { v > 185.0 })
        });
        let mascara_final = dilatar(&letras, l, a, 1, None);
        let pesos = pesos_suaves(&mascara_final, l, a);
        if plano {
            pintar(reg, &pesos, fundo.rgb);
        } else {
            preencher(reg, &pesos);
        }
        return mascara_final;
    }
    // Sem uma cor de letra clara: cada linha pelo fundo em volta dela (uma fala pode começar
    // no branco e terminar num balão escuro).
    let mut feitas = vec![false; l * a];
    for k in c.linhas {
        let (pad, ext) = (c.folga, c.folga * 2.0);
        let dentro = |x: usize, y: usize, p: f64| {
            let (px, py) = (f64::from(x as i32 + c.esq), f64::from(y as i32 + c.topo));
            px >= k[0] - p && px <= k[2] + p && py >= k[1] - p && py <= k[3] + p
        };
        let mut valores: Vec<f64> = Vec::new();
        for y in (0..a).step_by(2) {
            for x in (0..l).step_by(2) {
                if dentro(x, y, ext) && !dentro(x, y, pad) {
                    valores.push(reg.lum(y * l + x));
                }
            }
        }
        valores.sort_by(f64::total_cmp);
        let chao = if valores.is_empty() {
            255.0
        } else {
            valores[valores.len() / 2]
        };
        let retangulo: Vec<bool> = (0..l * a).map(|i| dentro(i % l, i / l, pad)).collect();
        let mut so_linha = vec![false; l * a];
        let (mut n, mut hits) = (0usize, 0usize);
        for i in 0..l * a {
            if retangulo[i] {
                n += 1;
                if (reg.lum(i) - chao).abs() > 100.0 {
                    so_linha[i] = true;
                    hits += 1;
                }
            }
        }
        let parte = hits as f64 / n.max(1) as f64;
        let alvo = if (0.02..=0.95).contains(&parte) {
            dilatar(&so_linha, l, a, 2, Some(&retangulo))
        } else {
            retangulo
        };
        preencher(reg, &pesos_suaves(&alvo, l, a));
        for i in 0..l * a {
            feitas[i] |= alvo[i];
        }
    }
    feitas
}

/// As medidas do §4 (resíduo, repintura, borda) e a mancha desta fase.
#[allow(clippy::too_many_arguments)]
fn medir(
    c: &Ctx,
    antes: &[f32],
    reg: &Regiao,
    fundo: &Dominante,
    sem_miolo: bool,
    metodo: Metodo,
    letras: &[bool],
    diag: &mut Diagnostico,
) {
    let (l, a) = (c.larg, c.alt);
    let dif = |i: usize| -> f64 {
        (0..3)
            .map(|k| f64::from((antes[i * 3 + k] - reg.dados[i * 3 + k]).abs()))
            .sum()
    };
    let lum_antes = |i: usize| {
        lum(
            f64::from(antes[i * 3]),
            f64::from(antes[i * 3 + 1]),
            f64::from(antes[i * 3 + 2]),
        )
    };
    let lum_fundo = lum(fundo.rgb[0], fundo.rgb[1], fundo.rgb[2]);
    let (mut area, mut mudou) = (0usize, 0usize);
    for i in 0..l * a {
        if c.em_apagar[i] {
            area += 1;
            if dif(i) > 30.0 {
                mudou += 1;
            }
        }
    }
    // Letra original: pixel da linha com brilho bem diferente do que há em volta da linha.
    let (mut tinta, mut ficou) = (0usize, 0usize);
    for k in c.linhas {
        let v = |p: f64, o: f64| (p - o).max(0.0);
        let (lx1, ly1, lx2, ly2) = (
            k[0] - f64::from(c.esq),
            k[1] - f64::from(c.topo),
            k[2] - f64::from(c.esq),
            k[3] - f64::from(c.topo),
        );
        let ext = c.folga * 2.0;
        let ini_y = v(ly1 - ext, 0.0).ceil() as usize;
        let ini_x = v(lx1 - ext, 0.0).ceil() as usize;
        let fim_y = ((ly2 + ext).ceil().max(0.0) as usize).min(a);
        let fim_x = ((lx2 + ext).ceil().max(0.0) as usize).min(l);
        let mut anel: Vec<f64> = Vec::new();
        let mut y = ini_y;
        while y < fim_y {
            let mut x = ini_x;
            while x < fim_x {
                let (px, py) = (x as f64 + f64::from(c.esq), y as f64 + f64::from(c.topo));
                if !(px >= k[0] && px <= k[2] && py >= k[1] && py <= k[3]) {
                    anel.push(lum_antes(y * l + x));
                }
                x += 2;
            }
            y += 2;
        }
        anel.sort_by(f64::total_cmp);
        let chao = if !sem_miolo {
            lum_fundo
        } else if anel.is_empty() {
            255.0
        } else {
            anel[anel.len() / 2]
        };
        let (y0, y1) = (
            v(ly1, 0.0).ceil() as usize,
            (ly2.ceil().max(0.0) as usize).min(a),
        );
        let (x0, x1) = (
            v(lx1, 0.0).ceil() as usize,
            (lx2.ceil().max(0.0) as usize).min(l),
        );
        for y in y0..y1 {
            for x in x0..x1 {
                let i = y * l + x;
                if (lum_antes(i) - chao).abs() <= 100.0 {
                    continue;
                }
                tinta += 1;
                if dif(i) < 30.0 {
                    ficou += 1;
                }
            }
        }
    }
    diag.residue = if tinta > 0 {
        ficou as f64 / tinta as f64
    } else {
        0.0
    };
    diag.repainted = if matches!(metodo, Metodo::Arte | Metodo::Textura) {
        mudou as f64 / area.max(1) as f64
    } else {
        0.0
    };
    // Contorno apagado: tinta fora das linhas de texto que o apagamento mudou.
    let mut apagou_fora = 0usize;
    if sem_miolo {
        for i in 0..l * a {
            if !c.em_folga[i] && dif(i) > 60.0 && (lum_antes(i) - lum_fundo).abs() > 100.0 {
                apagou_fora += 1;
            }
        }
    }
    diag.border = apagou_fora as f64 / (c.lh * c.lh).max(1.0);
    // Mancha: pixels mexidos (L1 > 24) a mais de 2 px da máscara final, por pixel de máscara.
    let perto = dilatar(letras, l, a, 2, None);
    let manchados = (0..l * a).filter(|&i| !perto[i] && dif(i) > 24.0).count();
    diag.mancha = manchados as f64 / contar(letras).max(1) as f64;
}

/// Sem miolo da primeira vez: procura o contorno na página já apagada, numa área maior; só
/// serve para posicionar o texto (§5.1).
#[allow(clippy::too_many_arguments)]
fn segunda_busca(
    tela: &Tela,
    c: &Ctx,
    erase: Quad,
    o: (f64, f64, f64, f64),
    vao: f64,
    t: (f64, f64, f64, f64),
    cruza: &dyn Fn(&Miolo, i32, i32) -> bool,
    cobre: &dyn Fn(&Miolo, i32, i32) -> bool,
) -> Option<(i32, i32, Miolo)> {
    let (wf, hf) = (f64::from(c.pag_l), f64::from(c.pag_a));
    let margem = arredonda(120f64.max(vao * 0.5));
    let pl = prende(o.0.floor() - margem, 0.0, wf - 1.0) as i32;
    let pt = prende(o.1.floor() - margem, 0.0, hf - 1.0) as i32;
    let dir = prende(o.2.ceil() + margem, f64::from(pl) + 1.0, wf) as i32;
    let base = prende(o.3.ceil() + margem, f64::from(pt) + 1.0, hf) as i32;
    let (larg, alt) = ((dir - pl) as usize, (base - pt) as usize);
    let larga = Regiao::ler(tela, pl, pt, larg, alt);
    let sementes = mapa_caixas(c.linhas, 0.0, pl, pt, larg, alt);
    let em_volta = mapa_retangulo(erase, pl, pt, larg, alt);
    let chao = dominante(&larga, |x, y| em_volta[y * larg + x]);
    let achado = if chao.parte > 0.5 {
        interior_balao(&larga, chao.rgb, &sementes, None)
    } else {
        interior_textura(&larga, &em_volta, &sementes, c.lh)
    }?;
    // O texto original fica no meio do balão; contorno achado fora disso é outra coisa.
    let centrado = (f64::from(pl) + f64::from(achado.x1 + achado.x2) / 2.0 - (t.0 + t.2) / 2.0)
        .abs()
        <= f64::from(achado.x2 - achado.x1) * 0.25
        && (f64::from(pt) + f64::from(achado.y1 + achado.y2) / 2.0 - (t.1 + t.3) / 2.0).abs()
            <= f64::from(achado.y2 - achado.y1) * 0.25;
    if centrado && cobre(&achado, pl, pt) && !cruza(&achado, pl, pt) {
        Some((pl, pt, achado))
    } else {
        None
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn pagina(l: u32, a: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Tela {
        let mut rgb = Vec::with_capacity((l * a * 3) as usize);
        for y in 0..a {
            for x in 0..l {
                rgb.extend(f(x, y));
            }
        }
        Tela {
            largura: l,
            altura: a,
            rgb,
        }
    }

    fn item(caixa: Caixa, linhas: Vec<Caixa>, tipo: Tipo) -> Item {
        Item {
            caixa,
            texto: "TESTE".into(),
            origem: "TEST".into(),
            tipo,
            linhas,
            juntado: false,
        }
    }

    /// Detector de mentira: a probabilidade que o teste dá e um "LaMa" que pinta de verde.
    struct Falso {
        prob: Vec<u8>,
        chamadas: Vec<(usize, usize, u8)>,
    }

    impl Modelos for Falso {
        fn mascara(&mut self, _topo: u32, _base: u32) -> Option<&[u8]> {
            Some(&self.prob)
        }
        fn reconstruir(&mut self, rgb: &mut [f32], l: usize, a: usize, buracos: &[u8]) -> bool {
            self.chamadas
                .push((l, a, buracos.iter().copied().max().unwrap_or(0)));
            for (i, &b) in buracos.iter().enumerate() {
                if b > 0 {
                    let w = f32::from(b) / 255.0;
                    for (k, alvo) in [10.0f32, 200.0, 10.0].into_iter().enumerate() {
                        rgb[i * 3 + k] += (alvo - rgb[i * 3 + k]) * w;
                    }
                }
            }
            true
        }
    }

    fn em_letra(x: u32, y: u32) -> bool {
        // Duas barras de 3 px, como traços de letra.
        ((70..73).contains(&x) || (90..93).contains(&x)) && (100..120).contains(&y)
    }

    fn pagina_de_arte() -> Tela {
        // Textura de alta frequência (o redor nunca é "liso") com uma letra branca.
        pagina(200, 200, |x, y| {
            if em_letra(x, y) {
                [255, 255, 255]
            } else {
                let v = if (x / 2 + y / 2) % 2 == 0 { 90 } else { 150 };
                [v, 70 + (x % 40) as u8, v / 2]
            }
        })
    }

    fn perto_de_letra(x: u32, y: u32, r: i32) -> bool {
        (x as i32 - r..=x as i32 + r).any(|xx| {
            (y as i32 - r..=y as i32 + r)
                .any(|yy| xx >= 0 && yy >= 0 && em_letra(xx as u32, yy as u32))
        })
    }

    fn item_de_arte() -> Item {
        item(
            [55.0, 90.0, 110.0, 130.0],
            vec![[65.0, 98.0, 98.0, 122.0]],
            Tipo::Texto,
        )
    }

    #[test]
    fn balao_liso_fica_na_cor_exata_e_da_miolo_livre() {
        let original = pagina(300, 200, |x, y| {
            let (dx, dy) = (
                (f64::from(x) - 150.0) / 110.0,
                (f64::from(y) - 100.0) / 70.0,
            );
            let d = dx * dx + dy * dy;
            let barra =
                (100..200).contains(&x) && ((92..100).contains(&y) || (108..116).contains(&y));
            if barra {
                [10, 10, 10]
            } else if d < 0.9 {
                [250, 250, 250]
            } else if d < 1.0 {
                [0, 0, 0]
            } else {
                [120, 140, 160]
            }
        });
        let mut tela = original.clone();
        let it = item(
            [40.0, 30.0, 260.0, 170.0],
            vec![[100.0, 92.0, 200.0, 100.0], [100.0, 108.0, 200.0, 116.0]],
            Tipo::Balao,
        );
        let (lugar, diag) = apagar(&mut tela, &it, std::slice::from_ref(&it), None);
        assert_eq!(diag.metodo, Some(Metodo::Balao));
        for y in 85..125 {
            for x in 95..205 {
                let i = ((y * 300 + x) * 3) as usize;
                assert_eq!(&tela.rgb[i..i + 3], &[250, 250, 250], "({x},{y})");
            }
        }
        // O contorno e o fundo de fora ficam como estavam.
        for (x, y) in [(150, 30), (40, 100), (260, 100), (5, 5), (150, 195)] {
            let i = ((y * 300 + x) * 3) as usize;
            assert_eq!(&tela.rgb[i..i + 3], &original.rgb[i..i + 3], "({x},{y})");
        }
        assert!(lugar.liso && lugar.livre.is_some());
        assert_eq!(lugar.fundo, [250, 250, 250]);
        let livre = lugar.livre.unwrap();
        assert_eq!(livre.len() as i32, lugar.y2 - lugar.y1);
        let meio = livre[livre.len() / 2];
        assert!(
            meio.1 - meio.0 > 180,
            "o miolo do oval é largo no meio: {meio:?}"
        );
        assert!(
            livre[2].1 - livre[2].0 < meio.1 - meio.0 - 60,
            "e estreito em cima"
        );
        assert!(lugar.tinta.is_some_and(|t| t[0] < 60));
        assert!(diag.residue < 0.01 && diag.repainted == 0.0);
    }

    #[test]
    fn com_detector_so_as_letras_mudam_e_o_modelo_recebe_contexto() {
        let original = pagina_de_arte();
        let mut tela = original.clone();
        let prob: Vec<u8> = (0..200 * 200)
            .map(|i| if em_letra(i % 200, i / 200) { 255 } else { 0 })
            .collect();
        let mut falso = Falso {
            prob,
            chamadas: vec![],
        };
        let it = item_de_arte();
        let (lugar, diag) = apagar(&mut tela, &it, std::slice::from_ref(&it), Some(&mut falso));
        assert_eq!(falso.chamadas.len(), 1, "textura: o modelo reconstrói");
        let (l, a, maximo) = falso.chamadas[0];
        assert!(
            l >= 100 && a >= 100,
            "recorte com contexto, não só as letras: {l}x{a}"
        );
        assert_eq!(maximo, 255);
        let mut mexidos_longe = 0;
        let mut letras_trocadas = 0;
        for y in 0..200 {
            for x in 0..200 {
                let i = ((y * 200 + x) * 3) as usize;
                let igual = tela.rgb[i..i + 3] == original.rgb[i..i + 3];
                if em_letra(x, y) && !igual {
                    letras_trocadas += 1;
                }
                if !perto_de_letra(x, y, 4) && !igual {
                    mexidos_longe += 1;
                }
            }
        }
        assert_eq!(mexidos_longe, 0, "nada muda longe das letras");
        assert_eq!(letras_trocadas, 3 * 20 * 2, "todas as letras saíram");
        assert!(diag.mancha < 0.05, "mancha {}", diag.mancha);
        assert_eq!(diag.metodo, Some(Metodo::Arte));
        assert!(lugar.livre.is_none() && !lugar.liso);
        assert!(lugar.x1 <= 65 && lugar.x2 >= 98 && lugar.y1 <= 98 && lugar.y2 >= 122);
    }

    #[test]
    fn sem_detector_so_as_letras_e_preenche_suave() {
        // Degradê com letra branca: sem modelo, o buraco continua o degradê.
        let original = pagina(200, 200, |x, y| {
            if em_letra(x, y) {
                [255, 255, 255]
            } else {
                [(60 + x) as u8, (40 + y / 2) as u8, 90]
            }
        });
        let mut tela = original.clone();
        let it = item_de_arte();
        let (_, diag) = apagar(&mut tela, &it, std::slice::from_ref(&it), None);
        let mut longe = 0;
        for y in 0..200 {
            for x in 0..200 {
                let i = ((y * 200 + x) * 3) as usize;
                if !perto_de_letra(x, y, 4) && tela.rgb[i..i + 3] != original.rgb[i..i + 3] {
                    longe += 1;
                }
            }
        }
        assert_eq!(longe, 0, "nada muda longe das letras");
        let i = ((110 * 200 + 71) * 3) as usize;
        let esperado = 60 + 71;
        assert!(
            (i32::from(tela.rgb[i]) - esperado).abs() < 12,
            "buraco segue o degradê: {} vs {esperado}",
            tela.rgb[i]
        );
        assert!(diag.mancha < 0.1, "mancha {}", diag.mancha);
    }

    #[test]
    fn altura_da_linha_e_o_lado_menor_mediano() {
        // Coluna vertical (CJK): a altura da caixa é a coluna inteira; o tamanho da letra é a largura.
        let mut tela = pagina_de_arte();
        let it = item(
            [55.0, 40.0, 110.0, 160.0],
            vec![[60.0, 50.0, 80.0, 150.0], [85.0, 50.0, 105.0, 150.0]],
            Tipo::Texto,
        );
        let (lugar, _) = apagar(&mut tela, &it, std::slice::from_ref(&it), None);
        assert_eq!(lugar.altura_linha, 20.0);
    }

    #[test]
    fn livre_tem_uma_entrada_por_linha() {
        let mut tela = pagina(300, 200, |x, y| {
            let (dx, dy) = (
                (f64::from(x) - 150.0) / 110.0,
                (f64::from(y) - 100.0) / 70.0,
            );
            let d = dx * dx + dy * dy;
            if d < 0.9 {
                [250, 250, 250]
            } else if d < 1.0 {
                [0, 0, 0]
            } else {
                [120, 140, 160]
            }
        });
        let it = item(
            [40.0, 30.0, 260.0, 170.0],
            vec![[100.0, 92.0, 200.0, 116.0]],
            Tipo::Balao,
        );
        let (lugar, _) = apagar(&mut tela, &it, std::slice::from_ref(&it), None);
        assert_eq!(lugar.livre.unwrap().len() as i32, lugar.y2 - lugar.y1);
    }

    #[test]
    fn texto_solto_cresce_em_fundo_calmo_e_para_na_borda_e_na_vizinha() {
        // Fundo cinza liso, uma linha preta (borda de quadro) em x = 290 e outra fala à esquerda.
        let mut tela = pagina(400, 300, |x, _| {
            if (290..293).contains(&x) {
                [10, 10, 10]
            } else {
                [140, 140, 140]
            }
        });
        let it = item(
            [150.0, 120.0, 250.0, 140.0],
            vec![[150.0, 120.0, 250.0, 140.0]],
            Tipo::Texto,
        );
        let vizinha = item(
            [40.0, 100.0, 118.0, 160.0],
            vec![[45.0, 110.0, 110.0, 150.0]],
            Tipo::Texto,
        );
        let todos = [it.clone(), vizinha];
        let (lugar, _) = apagar(&mut tela, &it, &todos, None);
        assert!(lugar.livre.is_none());
        let (larg, alt) = (lugar.x2 - lugar.x1, lugar.y2 - lugar.y1);
        let inicial = (100.0 + 2.0 * 10.0) * (20.0 + 2.0 * 6.0);
        assert!(
            f64::from(larg * alt) > inicial * 1.2,
            "cresceu: {larg}x{alt}"
        );
        assert!(
            f64::from(larg * alt) <= inicial * 1.75,
            "mas só até ~1,6x: {larg}x{alt}"
        );
        assert!(lugar.x2 < 290, "não cruza a borda do quadro: {}", lugar.x2);
        assert!(
            lugar.x1 > 120,
            "não passa por cima da outra fala: {}",
            lugar.x1
        );
        let (cx, cy) = (
            f64::from(lugar.x1 + lugar.x2) / 2.0,
            f64::from(lugar.y1 + lugar.y2) / 2.0,
        );
        assert!(
            (cx - 200.0).abs() <= 1.0 && (cy - 130.0).abs() <= 1.0,
            "centro original"
        );
    }

    #[test]
    fn juntado_nao_procura_miolo() {
        let mut tela = pagina_de_arte();
        let mut it = item_de_arte();
        it.juntado = true;
        let (lugar, _) = apagar(&mut tela, &it, std::slice::from_ref(&it), None);
        assert!(lugar.juntado && lugar.livre.is_none());
    }

    fn regiao(l: usize, a: usize, f: impl Fn(usize, usize) -> [u8; 3]) -> Regiao {
        let t = pagina(l as u32, a as u32, |x, y| f(x as usize, y as usize));
        Regiao::ler(&t, 0, 0, l, a)
    }

    #[test]
    fn limpar_liso_tira_fantasma_e_usa_o_tom_real_do_balao() {
        // Balão 255 com ruído 252 perto da letra e um resto cinza (fantasma) dentro do raio.
        let mut r = regiao(40, 20, |x, y| {
            if (18..20).contains(&x) && (8..12).contains(&y) {
                [150, 150, 150]
            } else if (12..28).contains(&x) {
                [254, 254, 254]
            } else {
                [255, 255, 255]
            }
        });
        let salvo = r.dados.clone();
        let mut marcado = vec![false; 40 * 20];
        for y in 8..12 {
            for x in 15..17 {
                marcado[y * 40 + x] = true;
            }
        }
        // O tom vem da cor exata mais comum do anel, não da média (que o fantasma puxaria).
        let anel: Vec<bool> = (0..40 * 20).map(|i| (12..28).contains(&(i % 40))).collect();
        let tom = cor_exata(&r, &anel, [252.0, 252.0, 252.0]);
        assert_eq!(
            tom,
            [254.0, 254.0, 254.0],
            "a cor exata do anel é o tom do balão"
        );
        limpar_liso(&mut r, &salvo, &marcado, tom, 6);
        let v = r.rgb(10 * 40 + 18);
        assert_eq!(v, [254.0, 254.0, 254.0], "o fantasma vira o tom do balão");
        assert_eq!(r.rgb(0), [255.0, 255.0, 255.0], "fora do raio não muda");
    }

    #[test]
    fn apertar_bloco_deixa_so_a_tinta_no_buraco() {
        // Balão branco 40x20 todo marcado, com uma letra preta 4x4 no meio: só a letra e a folga
        // de 3 px continuam buraco.
        let r = regiao(40, 20, |x, y| {
            if (18..22).contains(&x) && (8..12).contains(&y) {
                [0, 0, 0]
            } else {
                [255, 255, 255]
            }
        });
        let mut b = vec![255u8; 800];
        apertar_bloco(&r, &mut b);
        assert_eq!(b[10 * 40 + 20], 255);
        assert_eq!(b[10 * 40 + 16], 255);
        assert_eq!(b[10 * 40 + 5], 0);
        assert_eq!(b[2 * 40 + 20], 0);
        // Arte sem cor dominante: o buraco fica como está.
        let arte = regiao(10, 10, |x, y| {
            let v = ((x * 37 + y * 91) % 256) as u8;
            [v, v, v]
        });
        let mut b = vec![255u8; 100];
        apertar_bloco(&arte, &mut b);
        assert!(b.iter().all(|&v| v == 255));
    }

    #[test]
    fn pagina_cinza_perde_a_cor_inventada() {
        let cinza = [90.0f32, 90.0, 90.0, 200.0, 200.0, 200.0];
        assert!(quase_cinza(&cinza));
        assert!(!quase_cinza(&[200.0, 40.0, 40.0, 90.0, 90.0, 90.0]));
        let mut rgb = vec![120.0f32, 80.0, 160.0, 120.0, 80.0, 160.0];
        tirar_cor(&mut rgb, &[255, 0]);
        assert!(rgb[..3].iter().all(|&v| (v - rgb[0]).abs() < 1e-3));
        assert_eq!(&rgb[3..], &[120.0, 80.0, 160.0]);
    }

    #[test]
    fn lum_local_so_conta_o_fundo_de_fora() {
        // Fundo 100 com uma letra 250 no meio: a média em volta é a do fundo, não a da letra.
        let r = regiao(9, 9, |x, y| {
            if (3..6).contains(&x) && (3..6).contains(&y) {
                [250, 250, 250]
            } else {
                [100, 100, 100]
            }
        });
        let fora: Vec<bool> = (0..81).map(|i| r.lum(i) < 200.0).collect();
        let m = lum_local(&r, &fora, 2);
        assert!((m[4 * 9 + 4].unwrap() - 100.0).abs() < 1.0);
        assert!((m[0].unwrap() - 100.0).abs() < 1.0);
        assert_eq!(lum_local(&r, &[false; 81], 2)[0], None);
    }

    #[test]
    fn cor_exata_ignora_o_brilho_da_letra_no_anel() {
        // Anel quase todo branco puro, com um terço de brilho azulado: a média daria 251,253,255.
        let r = regiao(30, 1, |x, _| {
            if x < 10 {
                [244, 249, 255]
            } else {
                [255, 255, 255]
            }
        });
        let anel = vec![true; 30];
        assert_eq!(
            cor_exata(&r, &anel, [251.0, 253.0, 255.0]),
            [255.0, 255.0, 255.0]
        );
    }

    #[test]
    fn crescer_tinta_segue_degrade_e_para_no_fundo() {
        // Letra em degradê (100 → 160 ao longo de x) sobre fundo branco.
        let r = regiao(30, 5, |x, _| {
            if (5..25).contains(&x) {
                let v = 100 + (x as u8 - 5) * 3;
                [v, v, v / 2]
            } else {
                [250, 250, 250]
            }
        });
        let mut semente = vec![false; 30 * 5];
        semente[2 * 30 + 5] = true;
        let perto = vec![true; 30 * 5];
        let m = crescer_tinta(&semente, &r, &perto, &[[250.0, 250.0, 250.0]], 40);
        assert!(m[2 * 30 + 24], "chega na outra ponta do degradê");
        assert!(!m[2 * 30 + 26] && !m[2 * 30 + 2], "não entra no fundo");
    }

    #[test]
    fn tapar_furos_fecha_so_furo_pequeno_de_dentro() {
        let (l, a) = (20, 10);
        let mut m = vec![false; l * a];
        for y in 2..8 {
            for x in 2..18 {
                m[y * l + x] = true;
            }
        }
        m[4 * l + 5] = false; // furo de 1 px
        for y in 3..7 {
            for x in 9..16 {
                m[y * l + x] = false; // furo grande
            }
        }
        tapar_furos(&mut m, l, a, 4);
        assert!(m[4 * l + 5]);
        assert!(!m[4 * l + 10] && !m[0]);
    }

    #[test]
    fn cores_comuns_acha_as_duas_cores_do_anel() {
        let r = regiao(20, 10, |x, _| {
            if x < 10 {
                [20, 30, 40]
            } else {
                [220, 220, 200]
            }
        });
        let tudo = vec![true; 200];
        let c = cores_comuns(&r, &tudo, 0.1);
        assert_eq!(c.len(), 2);
        assert!(c.iter().any(|f| l1(f, &[20.0, 30.0, 40.0]) < 1.0));
        assert!(c.iter().any(|f| l1(f, &[220.0, 220.0, 200.0]) < 1.0));
    }

    #[test]
    fn espessura_contorno_mede_a_borda_branca_e_recusa_fundo() {
        // Letra preta 10..20, borda branca de 4 px, depois tom cinza.
        let r = regiao(40, 40, |x, y| {
            let d = (x as i32 - 15).abs().max((y as i32 - 15).abs());
            if d < 5 {
                [0, 0, 0]
            } else if d < 9 {
                [255, 255, 255]
            } else {
                [120, 120, 120]
            }
        });
        let letras: Vec<bool> = (0..1600usize)
            .map(|i| {
                let (x, y) = ((i % 40) as i32, (i / 40) as i32);
                (x - 15).abs().max((y - 15).abs()) < 5
            })
            .collect();
        assert_eq!(espessura_contorno(&r, &letras, [255.0; 3], 10), Some(4));
        // Branco até a beirada: é o fundo, não contorno.
        let r = regiao(40, 40, |x, y| {
            if (x as i32 - 15).abs().max((y as i32 - 15).abs()) < 5 {
                [0, 0, 0]
            } else {
                [255, 255, 255]
            }
        });
        assert_eq!(espessura_contorno(&r, &letras, [255.0; 3], 6), None);
        // Borda de 4 px com o lado direito encostando num fundo branco: ainda mede 4.
        let r = regiao(40, 40, |x, y| {
            let d = (x as i32 - 15).abs().max((y as i32 - 15).abs());
            if d < 5 {
                [0, 0, 0]
            } else if d < 9 || x >= 15 {
                [255, 255, 255]
            } else {
                [120, 120, 120]
            }
        });
        assert_eq!(espessura_contorno(&r, &letras, [255.0; 3], 10), Some(4));
    }

    #[test]
    fn dentro_da_pagina_corta_na_margem() {
        assert_eq!(
            dentro_da_pagina([-10, 50, 120, 230], 200, 220, 20.0),
            [6, 50, 120, 214]
        );
        // Já dentro: não muda.
        assert_eq!(
            dentro_da_pagina([20, 20, 60, 60], 200, 220, 20.0),
            [20, 20, 60, 60]
        );
    }

    #[test]
    fn semente_extra_so_vale_se_encosta_no_detector() {
        // Detector marca x 2..4; extra em x 5..7 (encosta) e x 12..14 (longe, arte).
        let (l, a) = (16, 3);
        let mut letras = vec![false; l * a];
        let mut extra = vec![false; l * a];
        for y in 0..a {
            for x in 2..4 {
                letras[y * l + x] = true;
            }
            for x in (5..7).chain(12..14) {
                extra[y * l + x] = true;
            }
        }
        let mut semente = letras.clone();
        somar_encostados(&mut semente, &extra, &letras, l, a);
        assert!(semente[l + 6], "pedaço vizinho entra");
        assert!(!semente[l + 12], "pedaço solto fica de fora");
    }

    #[test]
    fn tinta_que_atravessa_a_caixa_e_borda_nao_letra() {
        // Caixa 10x6; a linha 2 inteira é tinta (borda), a 4 só em parte (letra).
        let (l, a) = (10, 6);
        let junto = vec![true; l * a];
        let mut tinta = vec![false; l * a];
        for x in 0..l {
            tinta[2 * l + x] = true;
        }
        for x in 3..6 {
            tinta[4 * l + x] = true;
        }
        let mut letras = vec![false; l * a];
        letras[2 * l + 5] = true;
        tirar_travessas(&mut tinta, &letras, &junto, l, a);
        let linha = |y: usize| (0..l).filter(|&x| tinta[y * l + x]).count();
        assert_eq!(linha(2), 1, "fica só o que o detector marcou");
        assert_eq!(linha(4), 3);
    }

    #[test]
    fn onomatopeia_de_uma_linha_nao_passa_da_borda_do_quadro() {
        // Fundo branco com bordas de quadro pretas em x = 50 e x = 350; uma linha só de 100 px.
        let tela = pagina(400, 300, |x, _| {
            if (49..52).contains(&x) || (349..352).contains(&x) {
                [0; 3]
            } else {
                [255; 3]
            }
        });
        let o = [100.0, 100.0, 300.0, 200.0];
        let it = item(o, vec![o], Tipo::Texto);
        let r = retangulo_sem_miolo(&tela, &it, std::slice::from_ref(&it), false, 0.0, 100.0, o);
        assert!(r[0] >= 60 && r[2] <= 340, "{r:?}");
        // Sem passar muito do tamanho original.
        assert!(r[2] - r[0] <= 300 && r[3] - r[1] <= 200, "{r:?}");
    }
}

/// Evidência da fase 6 (só com `--ignored`): apaga páginas dos conjuntos do bench e grava, para
/// cada fala, `original | atual | novo` em `~/.cache/koma-rust/f6/a/`. Variáveis:
/// `KOMA_EVID_CONJ` (conjunto), `KOMA_EVID_ATUAL` (pasta com `<nome>.apagada.png` e
/// `<nome>.mascara.png` da versão anterior do KOMA), `KOMA_EVID_PAGINAS` (nomes sem extensão, separados por
/// vírgula), `KOMA_EVID_SAIDA` (pasta).
#[cfg(test)]
mod evidencia {
    use super::*;
    use crate::leitura::pixels::decodificar_rgb;
    use std::path::PathBuf;

    /// A máscara vem da versão anterior do KOMA (arquivo); a borracha é um recorte de 512 px centrado nos
    /// buracos, em resolução real, na CPU (a versão de verdade, em blocos, é da peça M).
    struct Arquivo {
        prob: Vec<u8>,
        lama: Option<koma_motor::Rede>,
    }

    fn abre_lama() -> Option<koma_motor::Rede> {
        koma_motor::Rede::nova(koma_motor::Qual::Borracha, koma_motor::cpu()).ok()
    }

    impl Modelos for Arquivo {
        fn mascara(&mut self, _t: u32, _b: u32) -> Option<&[u8]> {
            Some(&self.prob)
        }
        fn reconstruir(&mut self, rgb: &mut [f32], l: usize, a: usize, buracos: &[u8]) -> bool {
            let Some(sessao) = self.lama.as_ref() else {
                return false;
            };
            let (mut x0, mut y0, mut x1, mut y1) = (l, a, 0usize, 0usize);
            for (i, &b) in buracos.iter().enumerate() {
                if b > 0 {
                    (x0, x1, y0, y1) = (x0.min(i % l), x1.max(i % l), y0.min(i / l), y1.max(i / l));
                }
            }
            if x0 > x1 || (x1 - x0).max(y1 - y0) + 1 > 448 {
                return false;
            }
            let (cx, cy) = ((x0 + x1) as i64 / 2, (y0 + y1) as i64 / 2);
            let (wx, wy) = (cx - 256, cy - 256);
            let amostra = |x: i64, y: i64| {
                (
                    x.clamp(0, l as i64 - 1) as usize,
                    y.clamp(0, a as i64 - 1) as usize,
                )
            };
            let mut img = vec![0f32; 3 * 512 * 512];
            let mut masc = vec![0f32; 512 * 512];
            for y in 0..512i64 {
                for x in 0..512i64 {
                    let (sx, sy) = amostra(wx + x, wy + y);
                    let j = (y * 512 + x) as usize;
                    for k in 0..3 {
                        img[k * 512 * 512 + j] = rgb[(sy * l + sx) * 3 + k] / 255.0;
                    }
                    let dentro =
                        wx + x >= 0 && wx + x < l as i64 && wy + y >= 0 && wy + y < a as i64;
                    if dentro && buracos[sy * l + sx] >= 128 {
                        masc[j] = 1.0;
                    }
                }
            }
            img.extend_from_slice(&masc);
            let (_, saida) = sessao.rodar([1, 4, 512, 512], img).unwrap();
            let saida: Vec<f32> = saida.into_iter().map(|v| v * 255.0).collect();
            for y in 0..a {
                for x in 0..l {
                    let b = buracos[y * l + x];
                    let (ox, oy) = (x as i64 - wx, y as i64 - wy);
                    if b == 0 || !(0..512).contains(&ox) || !(0..512).contains(&oy) {
                        continue;
                    }
                    let w = f32::from(b) / 255.0;
                    for k in 0..3 {
                        let novo =
                            saida[k * 512 * 512 + (oy * 512 + ox) as usize].clamp(0.0, 255.0);
                        let i = (y * l + x) * 3 + k;
                        rgb[i] += (novo - rgb[i]) * w;
                    }
                }
            }
            true
        }
    }

    fn pasta(var: &str, padrao: &str) -> PathBuf {
        std::env::var(var)
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap()).join(padrao))
    }

    fn le_png(p: &std::path::Path) -> Option<image::RgbImage> {
        image::open(p).ok().map(|i| i.to_rgb8())
    }

    pub fn tela_de(img: &image::RgbImage) -> Tela {
        Tela {
            largura: img.width(),
            altura: img.height(),
            rgb: img.as_raw().clone(),
        }
    }

    /// Pixels mexidos (L1 > 24) a mais de 2 px das letras que o detector marcou perto das linhas
    /// da fala, por pixel de letra: a mesma régua para a versão anterior do KOMA e para o novo.
    fn mancha_comum(orig: &Tela, outra: &Tela, mascara: &[u8], it: &Item) -> f64 {
        let (w, h) = (orig.largura as i32, orig.altura as i32);
        let [mut x0, mut y0, mut x1, mut y1] = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
        for l in &it.linhas {
            x0 = x0.min(l[0].floor() as i32);
            y0 = y0.min(l[1].floor() as i32);
            x1 = x1.max(l[2].ceil() as i32);
            y1 = y1.max(l[3].ceil() as i32);
        }
        let lh = it.linhas.iter().map(|l| l[3] - l[1]).sum::<f64>() / it.linhas.len() as f64;
        let alcance = 3f64.max(arredonda(lh * 0.25));
        let m = (24.0 + lh) as i32;
        let (x0, y0, x1, y1) = (
            (x0 - m).max(0),
            (y0 - m).max(0),
            (x1 + m).min(w),
            (y1 + m).min(h),
        );
        let (rl, ra) = ((x1 - x0) as usize, (y1 - y0) as usize);
        let perto = mapa_caixas(&it.linhas, alcance, x0, y0, rl, ra);
        let letras: Vec<bool> = (0..rl * ra)
            .map(|i| {
                let (x, y) = (x0 as usize + i % rl, y0 as usize + i / rl);
                perto[i] && mascara[y * w as usize + x] > LIMIAR_LETRA
            })
            .collect();
        let longe = dilatar(&letras, rl, ra, 2, None);
        let mut mexidos = 0usize;
        for i in 0..rl * ra {
            let (x, y) = (x0 as usize + i % rl, y0 as usize + i / rl);
            let o = (y * w as usize + x) * 3;
            let d: i32 = (0..3)
                .map(|k| (i32::from(orig.rgb[o + k]) - i32::from(outra.rgb[o + k])).abs())
                .sum();
            if !longe[i] && d > 24 {
                mexidos += 1;
            }
        }
        mexidos as f64 / contar(&letras).max(1) as f64
    }

    fn recorte(t: &Tela, q: (u32, u32, u32, u32)) -> image::RgbImage {
        let mut img = image::RgbImage::new(q.2, q.3);
        for y in 0..q.3 {
            for x in 0..q.2 {
                let o = (((q.1 + y) * t.largura + q.0 + x) * 3) as usize;
                img.put_pixel(x, y, image::Rgb([t.rgb[o], t.rgb[o + 1], t.rgb[o + 2]]));
            }
        }
        img
    }

    #[test]
    #[ignore = "evidência: precisa do KOMA_EVID_* e das saídas da versão anterior do KOMA"]
    fn gera_evidencia() {
        let conj = std::env::var("KOMA_EVID_CONJ").unwrap();
        let atual = pasta("KOMA_EVID_ATUAL", ".cache/koma-rust/f6/ref").join(&conj);
        let saida = pasta("KOMA_EVID_SAIDA", ".cache/koma-rust/f6/a/crops");
        std::fs::create_dir_all(&saida).unwrap();
        let bench = pasta("KOMA_EVID_BENCH", ".cache/koma-rust/bench/chapters").join(&conj);
        let manifesto: serde_json::Value =
            serde_json::from_slice(&std::fs::read(bench.join("manifest.json")).unwrap()).unwrap();
        let nomes: Vec<String> = std::env::var("KOMA_EVID_PAGINAS")
            .unwrap()
            .split(',')
            .map(String::from)
            .collect();
        for pg in manifesto["pages"].as_array().unwrap() {
            let arq = pg["file"].as_str().unwrap();
            let base = arq.rsplit_once('.').unwrap().0;
            if !nomes.iter().any(|n| n == base) {
                continue;
            }
            let bytes = std::fs::read(bench.join(arq)).unwrap();
            let px = decodificar_rgb(&bytes).unwrap();
            let original = Tela {
                largura: px.largura,
                altura: px.altura,
                rgb: px.dados,
            };
            let sem = std::env::var("KOMA_EVID_SEM_MODELOS").is_ok();
            let pasta_apagada = if sem {
                atual.join("sem-modelos")
            } else {
                atual.clone()
            };
            let apagada_atual =
                tela_de(&le_png(&pasta_apagada.join(format!("{base}.apagada.png"))).unwrap());
            let mascara = le_png(&atual.join(format!("{base}.mascara.png")))
                .map(|i| i.as_raw().chunks(3).map(|p| p[0]).collect::<Vec<u8>>());
            let mut itens: Vec<Item> = pg["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| {
                    let caixa = |c: &serde_json::Value| -> Caixa {
                        let a = c.as_array().unwrap();
                        [0, 1, 2, 3].map(|i| a[i].as_f64().unwrap())
                    };
                    Item {
                        caixa: caixa(&v["box"]),
                        texto: v["text"].as_str().unwrap().into(),
                        origem: v["source"].as_str().unwrap_or("").into(),
                        tipo: if v["kind"] == "text" {
                            Tipo::Texto
                        } else {
                            Tipo::Balao
                        },
                        linhas: v["lines"]
                            .as_array()
                            .map(|a| a.iter().map(caixa).collect())
                            .unwrap_or_default(),
                        juntado: v["joined"].as_bool().unwrap_or(false),
                    }
                })
                .collect();
            let todos = itens.clone();
            itens.sort_by(|a, b| {
                let ar = |c: Caixa| (c[2] - c[0]).max(0.0) * (c[3] - c[1]).max(0.0);
                ar(b.caixa).total_cmp(&ar(a.caixa))
            });
            let mut minha = original.clone();
            let lama = if std::env::var("KOMA_EVID_SEM_LAMA").is_ok() {
                None
            } else {
                abre_lama()
            };
            let mut arq_mod = if sem {
                None
            } else {
                mascara.clone().map(|prob| Arquivo { prob, lama })
            };
            let mut feitos = Vec::new();
            for it in &itens {
                if it.linhas.is_empty()
                    || it.texto.trim().is_empty()
                    || crate::leitura::promo::propaganda(&it.origem)
                {
                    continue;
                }
                let mut alt: Vec<f64> = it.linhas.iter().map(|l| l[3] - l[1]).collect();
                alt.sort_by(f64::total_cmp);
                if it.tipo == Tipo::Texto && alt[alt.len() / 2] < f64::from(minha.largura) * 0.026 {
                    continue;
                }
                let m: Option<&mut dyn Modelos> = arq_mod.as_mut().map(|a| a as &mut dyn Modelos);
                let t0 = std::time::Instant::now();
                let (lugar, diag) = apagar(&mut minha, it, &todos, m);
                feitos.push((it.clone(), lugar, diag, t0.elapsed()));
            }
            let mp = mascara.clone().unwrap_or_default();
            for (k, (it, lugar, diag, dt)) in feitos.iter().enumerate() {
                if std::env::var("KOMA_EVID_SO_TEXTO").is_ok() && it.tipo != Tipo::Texto {
                    continue;
                }
                let ma = if mp.is_empty() {
                    f64::NAN
                } else {
                    mancha_comum(&original, &apagada_atual, &mp, it)
                };
                let mn = if mp.is_empty() {
                    f64::NAN
                } else {
                    mancha_comum(&original, &minha, &mp, it)
                };
                println!(
                    "{conj} {base} #{k} {:?} {:?} mancha atual {ma:.2} nova {mn:.2} (diag {:.2}) residue {:.2} repainted {:.2} border {:.2} livre {} {dt:?}",
                    it.tipo,
                    diag.metodo.map(Metodo::nome),
                    diag.mancha,
                    diag.residue,
                    diag.repainted,
                    diag.border,
                    lugar.livre.is_some(),
                );
                let [bx1, by1, bx2, by2] = it.caixa;
                let (w, h) = (original.largura as i32, original.altura as i32);
                let m = 24;
                let x0 = ((bx1.min(lugar.original[0]).min(f64::from(lugar.x1)) as i32) - m)
                    .clamp(0, w - 1);
                let y0 = ((by1.min(lugar.original[1]).min(f64::from(lugar.y1)) as i32) - m)
                    .clamp(0, h - 1);
                let x1 = ((bx2.max(lugar.original[2]).max(f64::from(lugar.x2)) as i32) + m)
                    .clamp(x0 + 1, w);
                let y1 = ((by2.max(lugar.original[3]).max(f64::from(lugar.y2)) as i32) + m)
                    .clamp(y0 + 1, h);
                let q = (x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32);
                let mut mexido = recorte(&original, q);
                let nova = recorte(&minha, q);
                for (p, n) in mexido.pixels_mut().zip(nova.pixels()) {
                    if p.0 != n.0 {
                        *p = image::Rgb([255, 0, 0]);
                    }
                }
                let mut com_ret = recorte(&minha, q);
                let (rx1, ry1, rx2, ry2) =
                    (lugar.x1 - x0, lugar.y1 - y0, lugar.x2 - x0, lugar.y2 - y0);
                let (lw, lh_) = (com_ret.width() as i32, com_ret.height() as i32);
                for x in rx1.max(0)..rx2.min(lw) {
                    for y in [ry1, ry2 - 1] {
                        if (0..lh_).contains(&y) {
                            com_ret.put_pixel(x as u32, y as u32, image::Rgb([0, 200, 0]));
                        }
                    }
                }
                for y in ry1.max(0)..ry2.min(lh_) {
                    for x in [rx1, rx2 - 1] {
                        if (0..lw).contains(&x) {
                            com_ret.put_pixel(x as u32, y as u32, image::Rgb([0, 200, 0]));
                        }
                    }
                }
                let tres = [
                    recorte(&original, q),
                    recorte(&apagada_atual, q),
                    recorte(&minha, q),
                    mexido,
                    com_ret,
                ];
                let escala = if q.2 < 300 { 2 } else { 1 };
                let (cw, ch) = (q.2 * escala, q.3 * escala);
                let mut folha =
                    image::RgbImage::from_pixel(cw * 5 + 16, ch, image::Rgb([255, 0, 255]));
                for (n, im) in tres.iter().enumerate() {
                    for y in 0..ch {
                        for x in 0..cw {
                            let p = im.get_pixel(x / escala, y / escala);
                            folha.put_pixel(n as u32 * (cw + 4) + x, y, *p);
                        }
                    }
                }
                folha
                    .save(saida.join(format!(
                        "{conj}{}_{base}_{k}.png",
                        if sem { "_sem" } else { "" }
                    )))
                    .unwrap();
            }
            tela_para_png(
                &minha,
                &saida.join(format!("{conj}_{base}_pagina_nova.png")),
            );
        }
    }

    fn tela_para_png(t: &Tela, p: &std::path::Path) {
        image::RgbImage::from_raw(t.largura, t.altura, t.rgb.clone())
            .unwrap()
            .save(p)
            .unwrap();
    }
}
