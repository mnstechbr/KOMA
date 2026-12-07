//! O mapa de um canal do modelo `Pagina` (balão, texto ou linhas) para uma página inteira.
//!
//! A página é lida numa largura parecida com a do treino (900 quando passa de 1100, 700 quando
//! fica abaixo de 600), em blocos fixos de 1024×1024 completados de branco e sobrepostos em 128
//! pontos; cada bloco entrega só a parte até o meio de cada sobreposição. A chance volta ao
//! tamanho da página com interpolação bilinear, em 0–255. Os blocos são lidos só quando uma
//! faixa de linhas os pede, e ficam guardados.

use super::Pixels;
use super::pixels::{LIMITE_PAGINA, Origem, redimensionar_linha};

/// Lado do bloco que entra no modelo.
pub const LADO: usize = 1024;
/// Sobreposição entre blocos vizinhos.
pub const SOBRA: usize = 128;

/// Canais da saída do modelo `Pagina`.
pub const BALAO: usize = 0;
pub const TEXTO: usize = 1;

/// A largura em que a página é lida.
pub fn largura_lida(largura: u32) -> u32 {
    if largura > 1100 {
        900
    } else if largura < 600 {
        700
    } else {
        largura
    }
}

/// Roda o modelo num bloco `[1,3,1024,1024]` e devolve a saída inteira `[1,3,1024,1024]`.
pub type Rodar<'a> = dyn FnMut(Vec<f32>) -> Result<Vec<f32>, String> + 'a;

pub struct Mapa {
    largura: usize,
    altura: usize,
    canal: usize,
    /// Tamanho em que a página é lida.
    lw: usize,
    lh: usize,
    /// A página já na largura lida (RGB), feita no primeiro pedido.
    lida: Option<Pixels>,
    linhas: Vec<(usize, usize, usize)>,
    colunas: Vec<(usize, usize, usize)>,
    /// Que fileira de blocos já rodou.
    rodadas: Vec<bool>,
    /// Chance 0–255 no tamanho lido.
    pequeno: Vec<u8>,
    /// Chance 0–255 no tamanho da página, valendo nas linhas de `prontas`.
    pagina: Vec<u8>,
    prontas: Vec<bool>,
    falha: Option<String>,
}

impl Mapa {
    pub fn novo(largura: u32, altura: u32, canal: usize) -> Mapa {
        let (largura_f, altura_f) = (f64::from(largura.max(1)), f64::from(altura.max(1)));
        // Ampliar uma página estreita e muito alta (50×1.000.000) pediria gigas de memória: a
        // escala para em LIMITE_PAGINA pontos, o mesmo teto da imagem baixada.
        let teto = (LIMITE_PAGINA as f64 / (largura_f * altura_f)).sqrt();
        let escala = (f64::from(largura_lida(largura)) / largura_f).min(teto.max(1.0));
        let lw = ((largura_f * escala).round() as usize).max(1);
        let lh = ((altura_f * escala).round() as usize).max(1);
        let linhas = koma_motor::faixas(lh, LADO, SOBRA);
        Mapa {
            largura: largura as usize,
            altura: altura as usize,
            canal,
            lw,
            lh,
            lida: None,
            rodadas: vec![false; linhas.len()],
            linhas,
            colunas: koma_motor::faixas(lw, LADO, SOBRA),
            pequeno: vec![0; lw * lh],
            pagina: vec![0; largura as usize * altura as usize],
            prontas: vec![false; altura as usize],
            falha: None,
        }
    }

    /// Ponto do tamanho lido onde cai o centro do ponto `i` da página, num eixo.
    fn origem(i: usize, pagina: usize, lida: usize) -> f64 {
        ((i as f64 + 0.5) * lida as f64 / pagina as f64 - 0.5).clamp(0.0, (lida - 1) as f64)
    }

    /// O mapa da página inteira (`largura × altura`), exato nas linhas `topo..base`. Um erro do
    /// modelo fica: as próximas chamadas devolvem o mesmo erro sem rodar de novo.
    pub fn faixa(
        &mut self,
        pagina: &Pixels,
        topo: u32,
        base: u32,
        rodar: &mut Rodar<'_>,
    ) -> Result<&[u8], String> {
        if let Some(e) = &self.falha {
            return Err(e.clone());
        }
        let (topo, base) = (topo as usize, (base as usize).min(self.altura));
        if topo >= base {
            return Ok(&self.pagina);
        }
        if let Err(e) = self.rodar_faixa(pagina, topo, base, rodar) {
            self.falha = Some(e.clone());
            return Err(e);
        }
        self.ampliar(topo, base);
        Ok(&self.pagina)
    }

    fn rodar_faixa(
        &mut self,
        pagina: &Pixels,
        topo: usize,
        base: usize,
        rodar: &mut Rodar<'_>,
    ) -> Result<(), String> {
        let de = Self::origem(topo, self.altura, self.lh).floor() as usize;
        let ate = (Self::origem(base - 1, self.altura, self.lh).floor() as usize + 2).min(self.lh);
        for i in 0..self.linhas.len() {
            let (_, a, b) = self.linhas[i];
            if self.rodadas[i] || b <= de || a >= ate {
                continue;
            }
            if self.lida.is_none() {
                let p = redimensionar_linha(Origem::Pixels(pagina), self.lw as u32, self.lh as u32)
                    .map_err(|e| e.0)?;
                self.lida = Some(p);
            }
            self.rodar_fileira(i, rodar)?;
            self.rodadas[i] = true;
        }
        Ok(())
    }

    fn rodar_fileira(&mut self, i: usize, rodar: &mut Rodar<'_>) -> Result<(), String> {
        let Some(lida) = &self.lida else {
            return Err("página não lida".into());
        };
        let plano = LADO * LADO;
        let (y0, de, ate) = self.linhas[i];
        for &(x0, cde, cate) in &self.colunas {
            let mut t = vec![1f32; 3 * plano];
            for y in 0..LADO.min(self.lh - y0) {
                for x in 0..LADO.min(self.lw - x0) {
                    let o = ((y0 + y) * self.lw + x0 + x) * 3;
                    for c in 0..3 {
                        t[c * plano + y * LADO + x] = f32::from(lida.dados[o + c]) / 255.0;
                    }
                }
            }
            let s = rodar(t)?;
            if s.len() < (self.canal + 1) * plano {
                return Err(format!("saída do modelo da página com {} valores", s.len()));
            }
            let canal = &s[self.canal * plano..];
            for y in de..ate {
                for x in cde..cate {
                    let v = canal[(y - y0) * LADO + x - x0];
                    self.pequeno[y * self.lw + x] = (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
        Ok(())
    }

    /// Leva as linhas `topo..base` ao tamanho da página (bilinear).
    fn ampliar(&mut self, topo: usize, base: usize) {
        let (l, lw) = (self.largura, self.lw);
        let colunas: Vec<(usize, usize, f32)> = (0..l)
            .map(|x| {
                let f = Self::origem(x, l, lw);
                let a = f.floor();
                (a as usize, (a as usize + 1).min(lw - 1), (f - a) as f32)
            })
            .collect();
        for y in topo..base {
            if self.prontas[y] {
                continue;
            }
            let f = Self::origem(y, self.altura, self.lh);
            let a = f.floor();
            let ya = a as usize * lw;
            let yb = (a as usize + 1).min(self.lh - 1) * lw;
            let ty = (f - a) as f32;
            let p = &self.pequeno;
            for (px, &(xa, xb, tx)) in self.pagina[y * l..(y + 1) * l].iter_mut().zip(&colunas) {
                let v = |i: usize| f32::from(p[i]);
                let sup = v(ya + xa) * (1.0 - tx) + v(ya + xb) * tx;
                let inf = v(yb + xa) * (1.0 - tx) + v(yb + xb) * tx;
                *px = (sup * (1.0 - ty) + inf * ty + 0.5) as u8;
            }
            self.prontas[y] = true;
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn pagina(l: u32, a: u32) -> Pixels {
        Pixels {
            dados: vec![200; l as usize * a as usize * 3],
            largura: l,
            altura: a,
            canais: 3,
        }
    }

    #[test]
    fn largura_lida_como_o_treino() {
        assert_eq!(largura_lida(1200), 900);
        assert_eq!(largura_lida(500), 700);
        assert_eq!(largura_lida(800), 800);
    }

    #[test]
    fn pagina_estreita_e_alta_nao_amplia_sem_teto() {
        let m = Mapa::novo(50, 1_000_000, BALAO);
        assert!((m.lw * m.lh) as u64 <= LIMITE_PAGINA + m.lw as u64 + m.lh as u64);
        assert!(m.lw >= 50, "nunca reduz por causa do teto");
        // Página comum: a largura lida segue a do treino.
        let m = Mapa::novo(500, 15_000, BALAO);
        assert_eq!((m.lw, m.lh), (700, 21_000));
    }

    #[test]
    fn so_roda_o_pedido_e_guarda() {
        // 800×3000: uma coluna, quatro fileiras de blocos.
        let p = pagina(800, 3000);
        let mut m = Mapa::novo(800, 3000, TEXTO);
        let n = std::cell::Cell::new(0);
        let mut rodar = |t: Vec<f32>| {
            assert_eq!(t.len(), 3 * LADO * LADO);
            // Fora da imagem o bloco é branco.
            assert_eq!(t[LADO - 1], 1.0);
            assert!((t[0] - 200.0 / 255.0).abs() < 1e-6);
            n.set(n.get() + 1);
            let mut s = vec![0f32; 3 * LADO * LADO];
            s[LADO * LADO..2 * LADO * LADO].fill(0.5);
            Ok(s)
        };
        let f = m.faixa(&p, 0, 100, &mut rodar).unwrap();
        assert_eq!(f[0], 128);
        assert_eq!(f[99 * 800 + 799], 128);
        m.faixa(&p, 0, 100, &mut rodar).unwrap();
        assert_eq!(n.get(), 1);
        m.faixa(&p, 0, 3000, &mut rodar).unwrap();
        assert_eq!(n.get(), koma_motor::faixas(3000, LADO, SOBRA).len());
    }

    #[test]
    fn amplia_e_falha_fica() {
        // 500 de largura vira 700: o mapa volta a 500×400.
        let p = pagina(500, 400);
        let mut m = Mapa::novo(500, 400, BALAO);
        let mut rodar = |_: Vec<f32>| Ok(vec![1f32; 3 * LADO * LADO]);
        let f = m.faixa(&p, 0, 400, &mut rodar).unwrap();
        assert_eq!(f.len(), 500 * 400);
        assert!(f.iter().all(|&v| v == 255));

        let mut m = Mapa::novo(500, 400, BALAO);
        let mut n = 0;
        let mut falha = |_: Vec<f32>| {
            n += 1;
            Err("sem placa".to_string())
        };
        assert!(m.faixa(&p, 0, 10, &mut falha).is_err());
        assert_eq!(m.faixa(&p, 0, 10, &mut falha).unwrap_err(), "sem placa");
        assert_eq!(n, 1);
    }
}
