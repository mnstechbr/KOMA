//! Peça M: os modelos do desenho (a página e a borracha), liberados com a fila parada
//! (spec-render §3.4, §7).
//!
//! Os dois modelos moram numa `Ociosa` e saem da memória quando nenhuma página está desenhando
//! por `KOMA_ML_IDLE_MS` (10 minutos), a menos que a fila ainda tenha trabalho. CPU por padrão e
//! a placa de vídeo quando configurado (com a volta para a CPU se a placa falhar).

use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use koma_motor::Qual;

use super::reconstruir::{self, LADO as LADO_BORRACHA};
use super::{ErroDesenho, Modelos, Res, Tela};
use crate::leitura::mapa::{LADO as LADO_PAGINA, Mapa, TEXTO};
use crate::leitura::sessoes::{Config, Dispositivo, Ociosa, Sessao, Uso};
use crate::leitura::tensores::Entrada;
use crate::leitura::{ErroLeitura, Pixels, recursos};

fn erro(e: impl std::fmt::Display) -> ErroDesenho {
    ErroDesenho(e.to_string())
}

/// O modelo da página (para a máscara de letras) e a borracha, carregados juntos.
pub struct Par {
    pagina: Sessao,
    borracha: Sessao,
}

impl Par {
    fn criar(config: Config) -> Res<Par> {
        let abrir = |q| Sessao::nova(q, config.dispositivo).map_err(|e| erro(e.0));
        Ok(Par {
            pagina: abrir(Qual::Pagina)?,
            borracha: abrir(Qual::Borracha)?,
        })
    }

    /// A saída inteira do modelo da página para um bloco `[1,3,1024,1024]`.
    fn detectar(&self, tensor: Vec<f32>) -> Result<Vec<f32>, String> {
        let lado = LADO_PAGINA as i64;
        let e = Entrada {
            forma: [1, 3, lado, lado],
            dados: tensor,
        };
        self.pagina.rodar(e).map(|s| s.dados).map_err(|e| e.0)
    }

    /// A borracha (0–255, CHW) para `imagem` (RGB 0..1) e `mascara` (0/1) de 512×512.
    fn borracha(&self, imagem: &[f32], mascara: &[f32]) -> Res<Vec<f32>> {
        let lado = LADO_BORRACHA as i64;
        let mut dados = Vec::with_capacity(imagem.len() + mascara.len());
        dados.extend_from_slice(imagem);
        dados.extend_from_slice(mascara);
        let e = Entrada {
            forma: [1, 4, lado, lado],
            dados,
        };
        let s = self.borracha.rodar(e).map_err(|e| erro(e.0))?;
        Ok(s.dados.into_iter().map(|v| v * 255.0).collect())
    }
}

type Manter = Arc<dyn Fn() -> bool + Send + Sync>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Configs {
    pedida: Config,
    valendo: Config,
}

/// O desenho com modelos do processo: configuração e sessões compartilhadas por todas as páginas.
pub struct Desenho {
    config: Mutex<Configs>,
    sessoes: Ociosa<Par>,
}

impl Desenho {
    fn novo() -> Desenho {
        let c = Config::default();
        Desenho {
            config: Mutex::new(Configs {
                pedida: c,
                valendo: c,
            }),
            sessoes: Ociosa::new("desenho", Duration::from_millis(recursos::ocioso_ms())),
        }
    }

    fn configs(&self) -> std::sync::MutexGuard<'_, Configs> {
        self.config.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `configureDraw`: derruba as sessões quando a configuração pedida mudou. Devolve se mudou.
    pub fn configurar(&self, nova: Config) -> bool {
        let mudou = {
            let mut c = self.configs();
            let mudou = c.pedida != nova;
            if mudou {
                *c = Configs {
                    pedida: nova,
                    valendo: nova,
                };
            }
            mudou
        };
        if mudou {
            self.sessoes.soltar();
        }
        mudou
    }

    /// `drawStatus`: o dispositivo em uso de fato (a placa pode ter caído para a CPU).
    pub fn dispositivo(&self) -> &'static str {
        match self.configs().valendo.dispositivo {
            Dispositivo::WebGpu => "webgpu",
            Dispositivo::Cpu => "cpu",
        }
    }

    /// `keepMlWhile`: a fila diz se ainda há capítulo em preparo ou desenho.
    pub fn manter_enquanto(&self, manter: Option<Manter>) {
        self.sessoes.manter_enquanto(manter);
    }

    pub fn carregada(&self) -> bool {
        self.sessoes.carregada()
    }

    /// As sessões para um pedido, criando-as se preciso. Se a placa de vídeo falhar, as
    /// cargas seguintes já vão para a CPU.
    fn sessoes(&self) -> Res<Uso<Par>> {
        self.sessoes
            .usar(|| {
                let antes = *self.configs();
                let mut valendo = antes.valendo;
                let r = Par::criar(valendo).or_else(|e| {
                    if valendo.dispositivo != Dispositivo::WebGpu {
                        return Err(e);
                    }
                    eprintln!("[KOMA] Placa de vídeo indisponível para o desenho; usando a CPU");
                    valendo.dispositivo = Dispositivo::Cpu;
                    Par::criar(valendo)
                });
                let mut c = self.configs();
                if *c == antes {
                    c.valendo = valendo;
                }
                r.map_err(|e| ErroLeitura(e.0))
            })
            .map_err(|e| ErroDesenho(e.0))
    }
}

/// O desenho com modelos do processo.
pub fn desenho() -> &'static Desenho {
    static D: OnceLock<Desenho> = OnceLock::new();
    D.get_or_init(Desenho::novo)
}

/// Os modelos desta página: a máscara de letras (guardada por bloco) e a borracha. Os modelos
/// só são pedidos ao usar, e ficam segurados até a página terminar (com um pedido em andamento
/// eles não são soltos).
struct ModelosPagina<'a> {
    tela: &'a Tela,
    /// A página como `Pixels`, feita no primeiro pedido da máscara.
    pixels: Option<Pixels>,
    mascara: Mapa,
    uso: Option<Uso<Par>>,
}

impl ModelosPagina<'_> {
    fn pronto(&mut self) -> bool {
        if self.uso.is_none() {
            match desenho().sessoes() {
                Ok(u) => self.uso = Some(u),
                Err(e) => {
                    eprintln!("[KOMA] Modelos do desenho indisponíveis: {e}");
                    return false;
                }
            }
        }
        true
    }
}

impl Modelos for ModelosPagina<'_> {
    fn mascara(&mut self, topo: u32, base: u32) -> Option<&[u8]> {
        if !self.pronto() {
            return None;
        }
        let uso = self.uso.as_ref()?;
        let tela = self.tela;
        let pixels = self.pixels.get_or_insert_with(|| Pixels {
            dados: tela.rgb.clone(),
            largura: tela.largura,
            altura: tela.altura,
            canais: 3,
        });
        match self
            .mascara
            .faixa(pixels, topo, base, &mut |t| uso.detectar(t))
        {
            Ok(m) => Some(m),
            Err(e) => {
                eprintln!("[KOMA] Máscara de letras falhou: {e}");
                None
            }
        }
    }

    fn reconstruir(
        &mut self,
        rgb: &mut [f32],
        largura: usize,
        altura: usize,
        buracos: &[u8],
    ) -> bool {
        if !self.pronto() {
            return false;
        }
        let Some(uso) = self.uso.as_ref() else {
            return false;
        };
        reconstruir::reconstruir(
            rgb,
            largura,
            altura,
            buracos,
            reconstruir::PADRAO,
            &mut |imagem, mascara| match uso.borracha(imagem, mascara) {
                Ok(s) => Some(s),
                Err(e) => {
                    eprintln!("[KOMA] Borracha falhou: {e}");
                    None
                }
            },
        )
    }
}

/// Os modelos para desenhar esta página. Os modelos vão dentro do programa: sempre há.
pub fn modelos_da_pagina(tela: &Tela) -> Option<Box<dyn Modelos + '_>> {
    Some(Box::new(ModelosPagina {
        tela,
        pixels: None,
        mascara: Mapa::novo(tela.largura, tela.altura, TEXTO),
        uso: None,
    }))
}
