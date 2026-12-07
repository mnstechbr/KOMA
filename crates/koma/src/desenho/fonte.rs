//! Peça L: a Noto Sans Bold embutida, com as medidas reais de cada letra (D-017).
//!
//! Letra que a fonte não tem: nunca vira o quadradinho "tofu". `Fonte::mapear` troca por um
//! parente que a fonte tem (letras de largura cheia, pontuação chinesa, hífens exóticos) e,
//! sem parente, a letra some (largura zero), tanto na medida quanto no desenho.
//! Espaços de qualquer tipo viram um espaço; caracteres de controle e de largura zero somem.

use ab_glyph::{Font, FontRef, GlyphId, OutlineCurve};
use std::sync::OnceLock;

static BYTES: &[u8] = include_bytes!("../../assets/fontes/NotoSans-Bold.ttf");

/// A fonte da tradução, carregada uma vez.
pub struct Fonte {
    fonte: FontRef<'static>,
    /// Unidades da fonte por em (1000 na Noto Sans).
    em: f32,
}

/// Extensão vertical da tinta de uma letra, em frações do tamanho (y para cima).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tinta {
    pub baixo: f32,
    pub topo: f32,
}

/// A fonte embutida no programa.
pub fn fonte() -> &'static Fonte {
    static F: OnceLock<Fonte> = OnceLock::new();
    F.get_or_init(|| {
        let fonte = FontRef::try_from_slice(BYTES).expect("Noto Sans Bold embutida é válida");
        let em = fonte.units_per_em().unwrap_or(1000.0);
        Fonte { fonte, em }
    })
}

/// Parentes de letras que a Noto Sans não traz.
fn parente(c: char) -> Option<char> {
    Some(match c {
        // Letras de largura cheia (U+FF01..U+FF5E) são o ASCII deslocado.
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0)?,
        '\u{3000}' => ' ',
        '。' => '.',
        '、' => ',',
        '「' | '『' => '“',
        '」' | '』' => '”',
        '〜' => '~',
        '・' => '·',
        '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2212}' => '-',
        _ => return None,
    })
}

impl Fonte {
    pub(super) fn id(&self, c: char) -> GlyphId {
        self.fonte.glyph_id(c)
    }

    /// A letra que de fato é medida e desenhada no lugar de `c`; `None` quando some.
    pub fn mapear(&self, c: char) -> Option<char> {
        if c.is_whitespace() {
            return Some(' ');
        }
        if c.is_control()
            || matches!(
                c,
                '\u{200B}'..='\u{200F}' | '\u{2060}' | '\u{FEFF}' | '\u{00AD}'
            )
        {
            return None;
        }
        if self.id(c).0 != 0 {
            return Some(c);
        }
        parente(c).filter(|p| *p == ' ' || self.id(*p).0 != 0)
    }

    /// O texto como será desenhado: letras mapeadas, espaços juntados e aparados.
    pub fn limpar(&self, texto: &str) -> String {
        let mut saida = String::with_capacity(texto.len());
        for c in texto.chars().filter_map(|c| self.mapear(c)) {
            if c == ' ' && (saida.is_empty() || saida.ends_with(' ')) {
                continue;
            }
            saida.push(c);
        }
        saida.truncate(saida.trim_end().len());
        saida
    }

    /// Avanço de uma letra já mapeada, em frações do tamanho.
    pub(super) fn avanco(&self, c: char) -> f32 {
        self.fonte.h_advance_unscaled(self.id(c)) / self.em
    }

    /// Ajuste de kerning entre duas letras, em frações do tamanho. A Noto Sans traz o kerning
    /// só na tabela GPOS, que a `ab_glyph` não lê: aqui costuma dar 0 e a medida fica um
    /// pouco larga, o lado seguro.
    pub(super) fn kerning(&self, a: char, b: char) -> f32 {
        self.fonte.kern_unscaled(self.id(a), self.id(b)) / self.em
    }

    /// Onde a tinta da letra começa e termina na vertical (espaço: zero).
    pub fn tinta(&self, c: char) -> Tinta {
        match self.fonte.outline(self.id(c)) {
            Some(o) => Tinta {
                // Na `ab_glyph` o `min.y` da caixa é o topo da tinta e o `max.y`, o fundo.
                baixo: o.bounds.max.y / self.em,
                topo: o.bounds.min.y / self.em,
            },
            None => Tinta {
                baixo: 0.0,
                topo: 0.0,
            },
        }
    }

    /// Largura do texto numa linha, em pixels, no tamanho dado (avanços e kerning reais).
    pub fn largura(&self, texto: &str, tamanho: f64) -> f64 {
        let mut total = 0.0f32;
        let mut anterior: Option<char> = None;
        for c in texto.chars().filter_map(|c| self.mapear(c)) {
            total += self.avanco(c);
            if let Some(a) = anterior {
                total += self.kerning(a, c);
            }
            anterior = Some(c);
        }
        f64::from(total) * tamanho
    }

    /// Curvas do contorno da letra em unidades da fonte, y para cima (como na fonte).
    pub(super) fn contorno(&self, c: char) -> Vec<OutlineCurve> {
        self.fonte
            .outline(self.id(c))
            .map(|o| o.curves)
            .unwrap_or_default()
    }

    pub(super) fn em(&self) -> f32 {
        self.em
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn mede_com_a_fonte_de_verdade() {
        let f = fonte();
        // Cada letra tem largura própria: "i" é bem mais estreito que "M".
        assert!(f.largura("i", 100.0) < f.largura("M", 100.0) / 2.0);
        // A largura cresce com o tamanho, de forma linear.
        let a = f.largura("OLÁ, MUNDO", 20.0);
        assert!((f.largura("OLÁ, MUNDO", 40.0) - 2.0 * a).abs() < 1e-3);
        // O espaço tem largura.
        assert!(f.largura("A B", 50.0) > f.largura("AB", 50.0));
        assert_eq!(f.largura("", 50.0), 0.0);
    }

    #[test]
    fn letra_sem_glifo_nao_vira_tofu() {
        let f = fonte();
        assert_eq!(f.limpar("ＡＢ！"), "AB!");
        assert_eq!(f.limpar("oi\u{1F600}\u{3042}  tudo\n bem "), "oi tudo bem");
        assert_eq!(f.largura("\u{1F600}", 40.0), 0.0);
        assert_eq!(f.limpar("NÃO — SIM… ?!"), "NÃO — SIM… ?!");
        // Tudo que sobra de um texto limpo tem glifo.
        for c in f.limpar("ÇÃÕÉÍ “aspas” ‘x’ ©").chars() {
            assert!(c == ' ' || f.id(c).0 != 0, "{c:?}");
        }
    }

    #[test]
    fn extensao_da_tinta() {
        let f = fonte();
        let t = f.tinta('H');
        assert!((t.topo - 0.714).abs() < 0.02 && t.baixo.abs() < 0.01);
        assert!(f.tinta('Ã').topo > t.topo + 0.1);
        assert!(f.tinta('Ç').baixo < -0.1);
        assert_eq!(
            f.tinta(' '),
            Tinta {
                baixo: 0.0,
                topo: 0.0
            }
        );
    }
}
