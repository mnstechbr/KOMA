//! Os modelos do próprio KOMA (página e borracha), escritos à mão em burn.
//!
//! Mesma rede do treino (`ferramentas/treino`): U-Net de 5 níveis, conv 3×3 com a
//! normalização já dobrada nos pesos, max pool 2×2 e ampliação "nearest". Os pesos vêm
//! do `.safetensors` que o treino exporta (nomes `enc.N.a.w`, `meio.N.w`, `cabeca.b`...).

use std::path::Path;

use burn::module::{ModuleMapper, Param};
use burn::nn::PaddingConfig2d;
use burn::nn::conv::{Conv2d, Conv2dConfig};
use burn::nn::interpolate::{Interpolate2d, Interpolate2dConfig, InterpolateMode};
use burn::nn::pool::{MaxPool2d, MaxPool2dConfig};
use burn::prelude::*;
use burn::tensor::FloatDType;
use burn::tensor::activation::{relu, sigmoid};
use burn_store::{ModuleSnapshot, SafetensorsStore};

fn conv(ci: usize, co: usize, k: usize, d: usize, dispositivo: &Device) -> Conv2d {
    let p = d * (k / 2);
    Conv2dConfig::new([ci, co], [k, k])
        .with_padding(PaddingConfig2d::Explicit(p, p, p, p))
        .with_dilation([d, d])
        .init(dispositivo)
}

#[derive(Module, Debug)]
struct Bloco {
    a: Conv2d,
    b: Conv2d,
}

impl Bloco {
    fn new(ci: usize, co: usize, dispositivo: &Device) -> Self {
        Self {
            a: conv(ci, co, 3, 1, dispositivo),
            b: conv(co, co, 3, 1, dispositivo),
        }
    }

    fn forward(&self, x: Tensor<4>) -> Tensor<4> {
        relu(self.b.forward(relu(self.a.forward(x))))
    }
}

#[derive(Module, Debug)]
struct UNet {
    enc: Vec<Bloco>,
    meio: Vec<Conv2d>,
    dec: Vec<Bloco>,
    cabeca: Conv2d,
    reduz: MaxPool2d,
    amplia: Interpolate2d,
}

impl UNet {
    fn new(entra: usize, sai: usize, c: &[usize], dilatacoes: &[usize], d: &Device) -> Self {
        let mut enc = vec![Bloco::new(entra, c[0], d)];
        enc.extend((1..c.len()).map(|i| Bloco::new(c[i - 1], c[i], d)));
        let ultimo = c[c.len() - 1];
        Self {
            enc,
            meio: dilatacoes
                .iter()
                .map(|&k| conv(ultimo, ultimo, 3, k, d))
                .collect(),
            dec: (0..c.len() - 1)
                .map(|i| Bloco::new(c[i + 1] + c[i], c[i], d))
                .collect(),
            cabeca: conv(c[0], sai, 1, 1, d),
            reduz: MaxPool2dConfig::new([2, 2]).init(),
            amplia: Interpolate2dConfig::new()
                .with_scale_factor(Some([2.0, 2.0]))
                .with_mode(InterpolateMode::Nearest)
                .init(),
        }
    }

    /// Entrada e saída em f32; por dentro, no tipo dos pesos (f16 na placa, ver [`UNet::meia`]).
    fn forward(&self, x: Tensor<4>) -> Tensor<4> {
        let tipo = FloatDType::from(self.cabeca.weight.val().dtype());
        let mut x = x.cast(tipo);
        let mut pulos = Vec::with_capacity(self.enc.len());
        for (i, e) in self.enc.iter().enumerate() {
            x = e.forward(if i == 0 { x } else { self.reduz.forward(x) });
            pulos.push(x.clone());
        }
        for b in &self.meio {
            x = x.clone() + relu(b.forward(x));
        }
        for i in (0..self.dec.len()).rev() {
            x = self.amplia.forward(x);
            x = self.dec[i].forward(Tensor::cat(vec![x, pulos[i].clone()], 1));
        }
        self.cabeca.forward(x).cast(FloatDType::F32)
    }

    /// Pesos em f16: na placa, as convoluções passam a usar os núcleos de matriz e a página
    /// roda 4,5× mais rápido (264 → 58 ms por 1024², RTX 3070), com o mesmo texto lido. Na
    /// CPU o f16 é mais lento, por isso só na placa.
    fn meia(self) -> Self {
        struct ParaF16;
        impl ModuleMapper for ParaF16 {
            fn map_float<const D: usize>(&mut self, p: Param<Tensor<D>>) -> Param<Tensor<D>> {
                p.map(|t| t.cast(FloatDType::F16))
            }
        }
        self.map(&mut ParaF16)
    }

    fn carregar(self, arquivo: &Path) -> Result<Self, String> {
        self.carregar_de(
            SafetensorsStore::from_file(arquivo),
            &arquivo.display().to_string(),
        )
    }

    fn carregar_de(mut self, loja: SafetensorsStore, nome: &str) -> Result<Self, String> {
        let mut loja = loja
            .with_key_remapping(r"\.w$", ".weight")
            .with_key_remapping(r"\.b$", ".bias");
        let r = self
            .load_from(&mut loja)
            .map_err(|e| format!("{nome}: {e}"))?;
        if !r.missing.is_empty() || !r.unused.is_empty() || !r.errors.is_empty() {
            return Err(format!(
                "{nome}: pesos não batem com a rede (faltam {:?}, sobram {:?}, erros {:?})",
                r.missing, r.unused, r.errors
            ));
        }
        Ok(self)
    }
}

/// Os pesos que vão dentro do programa.
const PESOS_PAGINA: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/modelos/koma_pagina.safetensors"));
const PESOS_BORRACHA: &[u8] = include_bytes!(concat!(
    env!("OUT_DIR"),
    "/modelos/koma_borracha.safetensors"
));

fn embutidos(pesos: &[u8]) -> SafetensorsStore {
    SafetensorsStore::from_bytes(Some(pesos.to_vec()))
}

/// Acha, numa página, os balões, o texto e as linhas de texto.
#[derive(Debug)]
pub struct Pagina(UNet);

/// Ordem dos canais que [`Pagina::rodar`] devolve.
pub const PAGINA_SAIDAS: [&str; 3] = ["balao", "texto", "linhas"];

impl Pagina {
    /// Em f16 (para a placa).
    pub fn meia(self) -> Self {
        Self(self.0.meia())
    }

    fn rede(dispositivo: &Device) -> UNet {
        UNet::new(3, 3, &[16, 32, 64, 128, 192], &[], dispositivo)
    }

    pub fn carregar(arquivo: &Path, dispositivo: &Device) -> Result<Self, String> {
        Self::rede(dispositivo).carregar(arquivo).map(Self)
    }

    /// Com os pesos que vão dentro do programa.
    pub fn embutida(dispositivo: &Device) -> Result<Self, String> {
        Self::rede(dispositivo)
            .carregar_de(embutidos(PESOS_PAGINA), "koma_pagina")
            .map(Self)
    }

    /// `x`: RGB 0..1 `[n, 3, h, w]`, `h` e `w` múltiplos de 16. Devolve a chance (0..1)
    /// de cada ponto ser balão, texto e linha: `[n, 3, h, w]`.
    pub fn rodar(&self, x: Tensor<4>) -> Tensor<4> {
        sigmoid(self.0.forward(x))
    }
}

/// Apaga o texto e redesenha o fundo no lugar.
#[derive(Debug)]
pub struct Borracha(UNet);

impl Borracha {
    /// Em f16 (para a placa).
    pub fn meia(self) -> Self {
        Self(self.0.meia())
    }

    fn rede(dispositivo: &Device) -> UNet {
        UNet::new(4, 3, &[32, 64, 96, 160, 256], &[2, 4, 8, 16], dispositivo)
    }

    pub fn carregar(arquivo: &Path, dispositivo: &Device) -> Result<Self, String> {
        Self::rede(dispositivo).carregar(arquivo).map(Self)
    }

    /// Com os pesos que vão dentro do programa.
    pub fn embutida(dispositivo: &Device) -> Result<Self, String> {
        Self::rede(dispositivo)
            .carregar_de(embutidos(PESOS_BORRACHA), "koma_borracha")
            .map(Self)
    }

    /// `img`: RGB 0..1 `[n, 3, h, w]`; `mascara`: 1 onde apagar, `[n, 1, h, w]`; lados
    /// múltiplos de 16. Devolve a imagem toda redesenhada, RGB 0..1.
    pub fn rodar(&self, img: Tensor<4>, mascara: Tensor<4>) -> Tensor<4> {
        let x = Tensor::cat(vec![img * (mascara.clone().neg() + 1.0), mascara], 1);
        sigmoid(self.0.forward(x))
    }
}
