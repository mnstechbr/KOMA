//! QR code do endereço do celular (`lib/qr.ts`): modo byte, correção M, versões 1 a 10. A escolha
//! da máscara segue a da versão anterior do KOMA, para o desenho sair igual.

/// Por versão: palavras de correção por bloco, blocos curtos, dados por bloco curto, blocos longos.
const ECC_M: [[usize; 4]; 11] = [
    [0, 0, 0, 0],
    [10, 1, 16, 0],
    [16, 1, 28, 0],
    [26, 1, 44, 0],
    [18, 2, 32, 0],
    [24, 2, 43, 0],
    [16, 4, 27, 0],
    [18, 4, 31, 0],
    [22, 2, 38, 2],
    [22, 3, 36, 2],
    [26, 4, 43, 1],
];
const ALINHAMENTO: [&[usize]; 11] = [
    &[],
    &[],
    &[6, 18],
    &[6, 22],
    &[6, 26],
    &[6, 30],
    &[6, 34],
    &[6, 22, 38],
    &[6, 24, 42],
    &[6, 26, 46],
    &[6, 28, 50],
];

/// `multiply`.
fn multiplicar(x: u32, y: u32) -> u32 {
    let mut z = 0u32;
    for i in (0..8).rev() {
        z = (z << 1) ^ ((z >> 7) * 0x11d);
        z ^= ((y >> i) & 1) * x;
    }
    z & 0xff
}

/// `reedSolomon`: palavras de correção de um bloco.
fn reed_solomon(dados: &[u32], grau: usize) -> Vec<u32> {
    let mut gerador = vec![0u32; grau];
    gerador[grau - 1] = 1;
    let mut raiz = 1;
    for _ in 0..grau {
        for j in 0..grau {
            gerador[j] = multiplicar(gerador[j], raiz);
            if j + 1 < grau {
                gerador[j] ^= gerador[j + 1];
            }
        }
        raiz = multiplicar(raiz, 0x02);
    }
    let mut r = vec![0u32; grau];
    for &b in dados {
        let fator = b ^ r.remove(0);
        r.push(0);
        for (i, g) in gerador.iter().enumerate() {
            r[i] ^= multiplicar(*g, fator);
        }
    }
    r
}

fn capacidade(versao: usize) -> usize {
    let [_, curtos, dados, longos] = ECC_M[versao];
    curtos * dados + longos * (dados + 1)
}

/// `qrMatrix`: `m[y][x]` verdadeiro é módulo escuro. `None` quando o texto não cabe.
pub fn matriz(texto: &str) -> Option<Vec<Vec<bool>>> {
    let bytes = texto.as_bytes();
    let tam_bits = |v: usize| if v < 10 { 8 } else { 16 };
    let versao = (1..=10).find(|&v| 4 + tam_bits(v) + bytes.len() * 8 <= capacidade(v) * 8)?;
    let mut bits: Vec<u8> = Vec::new();
    let empurrar = |bits: &mut Vec<u8>, valor: u32, n: usize| {
        for i in (0..n).rev() {
            bits.push(((valor >> i) & 1) as u8);
        }
    };
    empurrar(&mut bits, 0b0100, 4);
    empurrar(&mut bits, bytes.len() as u32, tam_bits(versao));
    for &b in bytes {
        empurrar(&mut bits, b.into(), 8);
    }
    let total = capacidade(versao) * 8;
    let falta = total - bits.len();
    empurrar(&mut bits, 0, 4.min(falta));
    while !bits.len().is_multiple_of(8) {
        bits.push(0);
    }
    let mut pad = 0xec;
    while bits.len() < total {
        empurrar(&mut bits, pad, 8);
        pad ^= 0xec ^ 0x11;
    }
    let dados: Vec<u32> = bits
        .chunks(8)
        .map(|c| c.iter().fold(0, |v, &b| (v << 1) | u32::from(b)))
        .collect();
    let [ecc, curtos, dados_curto, longos] = ECC_M[versao];
    let mut blocos = Vec::new();
    let mut inicio = 0;
    for i in 0..curtos + longos {
        let n = dados_curto + usize::from(i >= curtos);
        let parte = dados[inicio..inicio + n].to_vec();
        inicio += n;
        let correcao = reed_solomon(&parte, ecc);
        blocos.push((parte, correcao));
    }
    let mut palavras = Vec::new();
    for i in 0..=dados_curto {
        palavras.extend(blocos.iter().filter_map(|(d, _)| d.get(i)));
    }
    for i in 0..ecc {
        palavras.extend(blocos.iter().map(|(_, e)| e[i]));
    }

    let lado = versao * 4 + 17;
    let mut q = Quadro {
        m: vec![vec![false; lado]; lado],
        fixo: vec![vec![false; lado]; lado],
        lado,
    };
    for i in 0..lado {
        q.pintar(6, i, i % 2 == 0);
        q.pintar(i, 6, i % 2 == 0);
    }
    for (cx, cy) in [(3, 3), (lado as i64 - 4, 3), (3, lado as i64 - 4)] {
        for dy in -4i64..=4 {
            for dx in -4i64..=4 {
                let (x, y) = (cx + dx, cy + dy);
                let d = dx.abs().max(dy.abs());
                if (0..lado as i64).contains(&x) && (0..lado as i64).contains(&y) {
                    q.pintar(x as usize, y as usize, d != 2 && d != 4);
                }
            }
        }
    }
    let pos = ALINHAMENTO[versao];
    let ultimo = pos.len().saturating_sub(1);
    for i in 0..pos.len() {
        for j in 0..pos.len() {
            if (i == 0 && j == 0) || (i == 0 && j == ultimo) || (i == ultimo && j == 0) {
                continue;
            }
            for dy in -2i64..=2 {
                for dx in -2i64..=2 {
                    let (x, y) = (pos[i] as i64 + dx, pos[j] as i64 + dy);
                    q.pintar(x as usize, y as usize, dx.abs().max(dy.abs()) != 1);
                }
            }
        }
    }
    q.formato(0);
    if versao >= 7 {
        let mut resto = versao as u32;
        for _ in 0..12 {
            resto = (resto << 1) ^ ((resto >> 11) * 0x1f25);
        }
        let info = ((versao as u32) << 12) | resto;
        for i in 0..18 {
            let escuro = (info >> i) & 1 == 1;
            let (a, b) = (lado - 11 + i % 3, i / 3);
            q.pintar(a, b, escuro);
            q.pintar(b, a, escuro);
        }
    }
    // Dados em zigue-zague, de baixo para cima, pulando a coluna de temporização.
    let mut indice = 0;
    let mut direita = lado as i64 - 1;
    while direita >= 1 {
        if direita == 6 {
            direita = 5;
        }
        for vertical in 0..lado {
            for j in 0..2 {
                let x = (direita - j) as usize;
                let subindo = ((direita + 1) & 2) == 0;
                let y = if subindo {
                    lado - 1 - vertical
                } else {
                    vertical
                };
                if !q.fixo[y][x] && indice < palavras.len() * 8 {
                    q.m[y][x] = (palavras[indice >> 3] >> (7 - (indice & 7))) & 1 == 1;
                    indice += 1;
                }
            }
        }
        direita -= 2;
    }
    let (mut melhor, mut menor) = (0, u64::MAX);
    for mascara in 0..8 {
        q.mascarar(mascara);
        q.formato(mascara);
        let nota = q.penalidade();
        if nota < menor {
            (menor, melhor) = (nota, mascara);
        }
        q.mascarar(mascara);
    }
    q.mascarar(melhor);
    q.formato(melhor);
    Some(q.m)
}

struct Quadro {
    m: Vec<Vec<bool>>,
    fixo: Vec<Vec<bool>>,
    lado: usize,
}

impl Quadro {
    fn pintar(&mut self, x: usize, y: usize, escuro: bool) {
        self.m[y][x] = escuro;
        self.fixo[y][x] = true;
    }

    /// `drawFormat` (correção M = 00).
    fn formato(&mut self, mascara: usize) {
        let valor = mascara as u32;
        let mut resto = valor;
        for _ in 0..10 {
            resto = (resto << 1) ^ ((resto >> 9) * 0x537);
        }
        let f = ((valor << 10) | resto) ^ 0x5412;
        let bit = |i: usize| (f >> i) & 1 == 1;
        let l = self.lado;
        for i in 0..=5 {
            self.pintar(8, i, bit(i));
        }
        self.pintar(8, 7, bit(6));
        self.pintar(8, 8, bit(7));
        self.pintar(7, 8, bit(8));
        for i in 9..15 {
            self.pintar(14 - i, 8, bit(i));
        }
        for i in 0..8 {
            self.pintar(l - 1 - i, 8, bit(i));
        }
        for i in 8..15 {
            self.pintar(8, l - 15 + i, bit(i));
        }
        self.pintar(8, l - 8, true);
    }

    fn mascarar(&mut self, mascara: usize) {
        for y in 0..self.lado {
            for x in 0..self.lado {
                let inverte = match mascara {
                    0 => (x + y) % 2 == 0,
                    1 => y % 2 == 0,
                    2 => x % 3 == 0,
                    3 => (x + y) % 3 == 0,
                    4 => (x / 3 + y / 2) % 2 == 0,
                    5 => (x * y) % 2 + (x * y) % 3 == 0,
                    6 => ((x * y) % 2 + (x * y) % 3) % 2 == 0,
                    _ => ((x + y) % 2 + (x * y) % 3) % 2 == 0,
                };
                if !self.fixo[y][x] && inverte {
                    self.m[y][x] = !self.m[y][x];
                }
            }
        }
    }

    /// `penalty`: sequências e blocos da mesma cor e proporção de escuros.
    fn penalidade(&self) -> u64 {
        let (l, m) = (self.lado, &self.m);
        let mut nota = 0u64;
        for passada in 0..2 {
            for a in 0..l {
                let mut seq = 1;
                for b in 1..l {
                    let igual = if passada == 1 {
                        m[b][a] == m[b - 1][a]
                    } else {
                        m[a][b] == m[a][b - 1]
                    };
                    if igual {
                        seq += 1;
                        if seq == 5 {
                            nota += 3;
                        } else if seq > 5 {
                            nota += 1;
                        }
                    } else {
                        seq = 1;
                    }
                }
            }
        }
        for y in 0..l - 1 {
            for x in 0..l - 1 {
                let c = m[y][x];
                if c == m[y][x + 1] && c == m[y + 1][x] && c == m[y + 1][x + 1] {
                    nota += 3;
                }
            }
        }
        let escuros = m.iter().flatten().filter(|&&e| e).count() as i64;
        let area = (l * l) as i64;
        nota + ((escuros * 20 - area * 10).unsigned_abs() / area as u64) * 10
    }
}

/// `qrSvg`: o SVG com a margem branca que os leitores exigem.
pub fn svg(texto: &str, escala: usize) -> Option<String> {
    let m = matriz(texto)?;
    let margem = 4;
    let lado = (m.len() + margem * 2) * escala;
    let mut celulas = String::new();
    for (y, linha) in m.iter().enumerate() {
        for (x, &escuro) in linha.iter().enumerate() {
            if escuro {
                let (px, py) = ((x + margem) * escala, (y + margem) * escala);
                celulas += &format!("M{px} {py}h{escala}v{escala}h-{escala}z");
            }
        }
    }
    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{lado}" height="{lado}" viewBox="0 0 {lado} {lado}" shape-rendering="crispEdges"><rect width="100%" height="100%" fill="#fff"/><path d="{celulas}" fill="#000"/></svg>"##
    ))
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    #[test]
    fn igual_ao_koma_atual() {
        // Resumos do `qrSvg(texto, 5)` da versão anterior do KOMA: versão 4, versão 10 (com a informação de versão) e 1.
        let casos = [
            (
                "http://192.168.0.10:47321/?k=96bc10e7f41b9365751284ac96cd0e36".to_string(),
                "2eea8d6eec95310fa2ea16cc4fa542cc2ed5c58fb79029da226c81e6629a3a98",
            ),
            (
                "x".repeat(200),
                "4be35f0cdd79e020451552395cb301269beb291be74caa4a944130aca4a5da07",
            ),
            (
                "KOMA".into(),
                "c2d46c3a86734c2f37e86bc9594479e72b18c188f4b4de5b38c519b94881dc15",
            ),
        ];
        for (texto, resumo) in casos {
            let svg = super::svg(&texto, 5).unwrap();
            let h: String = Sha256::digest(svg.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            assert_eq!(h, resumo, "{texto}");
        }
        assert!(super::svg(&"x".repeat(300), 5).is_none());
    }
}
