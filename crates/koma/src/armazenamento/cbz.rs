//! O `.cbz` do KOMA (`lib/server/cbz.ts`): ZIP sem compressão, sem ZIP64, e o SHA-1 que confere
//! as cópias.

use std::io::Read;

/// Soma do que um arquivo de capítulo pode abrir: barra arquivo-bomba.
const MAIOR_ABERTO: usize = 1 << 30;

/// Um arquivo dentro do ZIP (`ZipInput`).
pub struct Entrada {
    pub nome: String,
    pub dados: Vec<u8>,
}

fn crc(dados: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(dados);
    c.sum()
}

/// Data e hora no formato do DOS.
// shortcut: usa o horário UTC (a versão anterior do KOMA usa o local); só muda a data que o leitor mostra.
fn data_dos(ms: i64) -> (u16, u16) {
    let iso = crate::banco::iso(ms);
    let n = |a: usize, b: usize| iso[a..b].parse::<u16>().unwrap_or(0);
    let hora = (n(11, 13) << 11) | (n(14, 16) << 5) | (n(17, 19) / 2);
    let dia = (n(0, 4).saturating_sub(1980) << 9) | (n(5, 7) << 5) | n(8, 10);
    (hora, dia)
}

/// `buildZip(entries)`.
pub fn montar(entradas: &[Entrada]) -> Vec<u8> {
    let (hora, dia) = data_dos(crate::banco::agora_ms());
    let mut saida = Vec::new();
    let mut central = Vec::new();
    let u16le = |v: &mut Vec<u8>, n: u16| v.extend_from_slice(&n.to_le_bytes());
    let u32le = |v: &mut Vec<u8>, n: u32| v.extend_from_slice(&n.to_le_bytes());
    for e in entradas {
        let nome = e.nome.as_bytes();
        let (c, t, inicio) = (crc(&e.dados), e.dados.len() as u32, saida.len() as u32);
        u32le(&mut saida, 0x0403_4b50);
        for n in [20, 0x0800, 0, hora, dia] {
            u16le(&mut saida, n);
        }
        for n in [c, t, t] {
            u32le(&mut saida, n);
        }
        u16le(&mut saida, nome.len() as u16);
        u16le(&mut saida, 0);
        saida.extend_from_slice(nome);
        saida.extend_from_slice(&e.dados);
        u32le(&mut central, 0x0201_4b50);
        for n in [20, 20, 0x0800, 0, hora, dia] {
            u16le(&mut central, n);
        }
        for n in [c, t, t] {
            u32le(&mut central, n);
        }
        u16le(&mut central, nome.len() as u16);
        central.extend_from_slice(&[0; 12]);
        u32le(&mut central, inicio);
        central.extend_from_slice(nome);
    }
    let (inicio, tamanho) = (saida.len() as u32, central.len() as u32);
    saida.extend_from_slice(&central);
    u32le(&mut saida, 0x0605_4b50);
    u32le(&mut saida, 0);
    u16le(&mut saida, entradas.len() as u16);
    u16le(&mut saida, entradas.len() as u16);
    u32le(&mut saida, tamanho);
    u32le(&mut saida, inicio);
    u16le(&mut saida, 0);
    saida
}

/// `readZip(buffer)`: os do `montar` e outros sem compressão ou com deflate.
pub fn ler(b: &[u8]) -> Result<Vec<Entrada>, String> {
    let invalido = || "Arquivo de capítulo inválido.".to_string();
    let u16_em = |i: usize| {
        b.get(i..i + 2)
            .map(|s| u16::from_le_bytes([s[0], s[1]]) as usize)
            .ok_or_else(invalido)
    };
    let u32_em = |i: usize| {
        b.get(i..i + 4)
            .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
            .ok_or_else(invalido)
    };
    let fim = (b.len().saturating_sub(65_557)..=b.len().saturating_sub(22))
        .rev()
        .find(|&i| b.len() >= 22 && u32_em(i) == Ok(0x0605_4b50))
        .ok_or_else(invalido)?;
    let total = u16_em(fim + 10)?;
    let mut em = u32_em(fim + 16)?;
    let mut saida = Vec::new();
    let mut soma = 0usize;
    for _ in 0..total {
        if u32_em(em)? != 0x0201_4b50 {
            return Err(invalido());
        }
        let (metodo, esperado, tamanho, aberto) = (
            u16_em(em + 10)?,
            u32_em(em + 16)?,
            u32_em(em + 20)?,
            u32_em(em + 24)?,
        );
        let (nome_t, extra, comentario, local) = (
            u16_em(em + 28)?,
            u16_em(em + 30)?,
            u16_em(em + 32)?,
            u32_em(em + 42)?,
        );
        let nome = String::from_utf8_lossy(b.get(em + 46..em + 46 + nome_t).ok_or_else(invalido)?)
            .into_owned();
        let inicio = local + 30 + u16_em(local + 26)? + u16_em(local + 28)?;
        let bruto = b
            .get(inicio..(inicio + tamanho).min(b.len()))
            .ok_or_else(invalido)?;
        let dados = match metodo {
            0 => bruto.to_vec(),
            8 => {
                // O tamanho declarado limita o que se descompacta: um arquivo-bomba para aqui.
                let mut d = Vec::new();
                flate2::read::DeflateDecoder::new(bruto)
                    .take(aberto as u64 + 1)
                    .read_to_end(&mut d)
                    .map_err(|_| invalido())?;
                if d.len() != aberto {
                    return Err(invalido());
                }
                d
            }
            _ => return Err("Compressão não suportada no arquivo do capítulo.".into()),
        };
        soma += dados.len();
        if soma > MAIOR_ABERTO {
            return Err("Arquivo de capítulo grande demais.".into());
        }
        if crc(&dados) as usize != esperado {
            return Err("Arquivo de capítulo corrompido.".into());
        }
        if !nome.ends_with('/') {
            saida.push(Entrada { nome, dados });
        }
        em += 46 + nome_t + extra + comentario;
    }
    Ok(saida)
}

/// `writeZipFile(file, entries)`: grava um `.partial` e troca de nome.
pub fn gravar(arquivo: &std::path::Path, entradas: &[Entrada]) -> std::io::Result<()> {
    let parcial = super::disco::com_sufixo(arquivo, ".partial");
    std::fs::write(&parcial, montar(entradas))?;
    std::fs::rename(&parcial, arquivo)
}

/// SHA-1 (o `crypto.createHash('sha1')` da versão anterior do KOMA), para as assinaturas e a conferência
/// das cópias, que ficam gravadas no banco.
#[derive(Clone)]
pub struct Sha1 {
    h: [u32; 5],
    resto: Vec<u8>,
    total: u64,
}

impl Default for Sha1 {
    fn default() -> Self {
        Sha1 {
            h: [
                0x6745_2301,
                0xEFCD_AB89,
                0x98BA_DCFE,
                0x1032_5476,
                0xC3D2_E1F0,
            ],
            resto: Vec::new(),
            total: 0,
        }
    }
}

impl Sha1 {
    fn bloco(&mut self, m: &[u8]) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([m[4 * i], m[4 * i + 1], m[4 * i + 2], m[4 * i + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = self.h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..20 => ((b & c) | (!b & d), 0x5A82_7999),
                20..40 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..60 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*wi);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, t);
        }
        for (h, v) in self.h.iter_mut().zip([a, b, c, d, e]) {
            *h = h.wrapping_add(v);
        }
    }

    pub fn atualizar(&mut self, dados: &[u8]) {
        self.total += dados.len() as u64;
        self.resto.extend_from_slice(dados);
        let cheios = self.resto.len() / 64 * 64;
        let resto = std::mem::take(&mut self.resto);
        for m in resto[..cheios].chunks(64) {
            self.bloco(m);
        }
        self.resto = resto[cheios..].to_vec();
    }

    /// O resumo em hexadecimal minúsculo.
    pub fn hex(mut self) -> String {
        let bits = self.total.wrapping_mul(8);
        let mut fim = vec![0x80];
        fim.resize((119 - self.resto.len() % 64) % 64 + 1, 0);
        fim.extend_from_slice(&bits.to_be_bytes());
        let total = self.total;
        self.atualizar(&fim);
        self.total = total;
        self.h.iter().map(|v| format!("{v:08x}")).collect()
    }
}

pub fn sha1_hex(dados: &[u8]) -> String {
    let mut s = Sha1::default();
    s.atualizar(dados);
    s.hex()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_dos_vetores_conhecidos() {
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        let longo = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_eq!(sha1_hex(longo), "84983e441c3bd26ebaae4aa1f95129e5e54670f1");
        let mut s = Sha1::default();
        for _ in 0..1000 {
            s.atualizar(&[b'a'; 1000]);
        }
        assert_eq!(s.hex(), "34aa973cd4c4daa4f61eeb2bdbad27316534016f");
    }

    #[test]
    fn zip_vai_e_volta() {
        let entradas = vec![
            Entrada {
                nome: "0001.jpg".into(),
                dados: vec![1, 2, 3],
            },
            Entrada {
                nome: "pasta/ç.txt".into(),
                dados: b"ola".to_vec(),
            },
            Entrada {
                nome: "vazio".into(),
                dados: Vec::new(),
            },
        ];
        let zip = montar(&entradas);
        assert_eq!(&zip[..4], b"PK\x03\x04");
        let lido = ler(&zip).unwrap();
        assert_eq!(
            lido.iter()
                .map(|e| (&e.nome[..], &e.dados[..]))
                .collect::<Vec<_>>(),
            entradas
                .iter()
                .map(|e| (&e.nome[..], &e.dados[..]))
                .collect::<Vec<_>>()
        );
        assert!(ler(&montar(&[])).unwrap().is_empty());
        let mut estragado = zip.clone();
        estragado[30 + 8] ^= 1;
        assert_eq!(
            ler(&estragado).err().unwrap(),
            "Arquivo de capítulo corrompido."
        );
        assert!(ler(b"nada").is_err());
        assert!(ler(&zip[..zip.len() - 30]).is_err());
    }

    #[test]
    fn le_zip_com_deflate() {
        use std::io::Write;
        let mut d = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        d.write_all(&[7u8; 500]).unwrap();
        let comprimido = d.finish().unwrap();
        let mut zip = montar(&[Entrada {
            nome: "a".into(),
            dados: comprimido.clone(),
        }]);
        // Marca o método 8 e o CRC do conteúdo descomprimido nos dois cabeçalhos.
        let c = crc(&[7u8; 500]).to_le_bytes();
        zip[8] = 8;
        zip[14..18].copy_from_slice(&c);
        let central = 30 + 1 + comprimido.len();
        zip[central + 10] = 8;
        zip[central + 16..central + 20].copy_from_slice(&c);
        zip[central + 24..central + 28].copy_from_slice(&500u32.to_le_bytes());
        assert_eq!(ler(&zip).unwrap()[0].dados, vec![7u8; 500]);
        // Abre mais do que declara: é recusado sem descompactar o resto.
        zip[central + 24..central + 28].copy_from_slice(&100u32.to_le_bytes());
        assert!(ler(&zip).is_err());
    }
}
