//! A marca d'água do site lida em pedaços nas páginas ("IKEM", "laNGA.I"): reconhecida pela
//! repetição, não vai ao tradutor nem é desenhada.

use std::collections::HashSet;

use crate::desenho::itens::similaridade;
use crate::leitura::saida::Deteccao;

/// `alike`: parecidos, ou com 4 letras seguidas em comum ("IKEM" e "IKEMANGA").
fn parecidos(a: &str, b: &str) -> bool {
    if similaridade(a, b) >= 0.5 {
        return true;
    }
    let x: Vec<u16> = a.to_uppercase().encode_utf16().collect();
    let y: Vec<u16> = b.to_uppercase().encode_utf16().collect();
    x.windows(4).any(|w| y.windows(4).any(|v| v == w))
}

/// `repeatedMarks` (watermark.ts): para cada página, a altura e as detecções; devolve os pares
/// (página, detecção) que são marca.
pub fn marcas_repetidas(paginas: &[(f64, Vec<&Deteccao>)]) -> HashSet<(usize, usize)> {
    struct Candidata {
        pagina: usize,
        indice: usize,
        texto: String,
        borda: u8,
        centro: f64,
    }
    let mut candidatas = Vec::new();
    for (pagina, (altura, deteccoes)) in paginas.iter().enumerate() {
        let margem = 60f64.max(altura * 0.04);
        for (indice, d) in deteccoes.iter().enumerate() {
            let texto: String = d.ocr_text.chars().filter(|c| c.is_alphanumeric()).collect();
            if texto.is_empty() || texto.encode_utf16().count() > 16 {
                continue;
            }
            let borda = if d.caixa[1] < margem {
                1
            } else if *altura != 0.0 && d.caixa[3] > altura - margem {
                2
            } else {
                continue;
            };
            candidatas.push(Candidata {
                pagina,
                indice,
                texto,
                borda,
                centro: (d.caixa[0] + d.caixa[2]) / 2.0,
            });
        }
    }
    let mut marcas = HashSet::new();
    for c in &candidatas {
        // Parecido com o de pelo menos duas outras páginas, na mesma borda e quase na mesma coluna.
        let outras: HashSet<usize> = candidatas
            .iter()
            .filter(|o| {
                o.pagina != c.pagina
                    && o.borda == c.borda
                    && (o.centro - c.centro).abs() <= 100.0
                    && parecidos(&o.texto, &c.texto)
            })
            .map(|o| o.pagina)
            .collect();
        if outras.len() >= 2 {
            marcas.insert((c.pagina, c.indice));
        }
    }
    marcas
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::fila::teste::det;

    #[test]
    fn marca_repetida_em_tres_paginas() {
        let topo = [
            det("IKEM", [100.0, 10.0, 200.0, 40.0]),
            det("l.IKEMANGA", [120.0, 12.0, 230.0, 40.0]),
            det("IKEMANGA", [110.0, 20.0, 220.0, 50.0]),
        ];
        let fala = det("Olá", [100.0, 500.0, 300.0, 600.0]);
        let longe = det("IKEMANGA", [900.0, 10.0, 1000.0, 40.0]);
        let paginas = vec![
            (1000.0, vec![&topo[0], &fala]),
            (1000.0, vec![&topo[1]]),
            (1000.0, vec![&topo[2], &longe]),
        ];
        let m = marcas_repetidas(&paginas);
        // A fala do meio da página e o pedaço longe da coluna ficam.
        assert_eq!(m, HashSet::from([(0, 0), (1, 0), (2, 0)]));
        // Duas páginas não bastam; embaixo da página conta como outra borda.
        let baixo = det("IKEM", [100.0, 980.0, 200.0, 995.0]);
        let duas = vec![
            (1000.0, vec![&topo[0]]),
            (1000.0, vec![&baixo]),
            (1000.0, vec![&topo[2]]),
        ];
        assert!(marcas_repetidas(&duas).is_empty());
    }

    #[test]
    fn parecidos_como_o_alike() {
        assert!(parecidos("IKEM", "IKEMANGA"));
        assert!(parecidos("ink", "INK"));
        assert!(!parecidos("ABC", "XYZW"));
    }
}
