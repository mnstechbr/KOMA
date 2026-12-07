//! Os limites do perfil de desempenho aplicados à fila (`applyPerformance`, worker-shared.ts):
//! quantas tarefas por fase, vagas de OCR, ritmo e as sessões dos modelos.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use rusqlite::Connection;

use crate::desempenho::perfis::{
    self, GPU, Limites, Perfil, limites_para, maquina, resolver_perfil,
};
use crate::desempenho::ritmo::{Ajustes, VAGAS_OCR, ritmo};
use crate::leitura::sessoes::{Config, Dispositivo};

static DOWNLOADS: AtomicUsize = AtomicUsize::new(4);
static TRADUCAO: AtomicUsize = AtomicUsize::new(4);
static DESENHO: AtomicUsize = AtomicUsize::new(4);
static RELEITURA: AtomicUsize = AtomicUsize::new(4);

/// `DOWNLOAD_TASKS`.
pub fn downloads() -> usize {
    DOWNLOADS.load(Ordering::Relaxed)
}
/// `TRANSLATION_TASKS`.
pub fn traducao() -> usize {
    TRADUCAO.load(Ordering::Relaxed)
}
/// `RENDER_TASKS`.
pub fn desenho() -> usize {
    DESENHO.load(Ordering::Relaxed)
}
/// `UPGRADE_TASKS`.
pub fn releitura() -> usize {
    RELEITURA.load(Ordering::Relaxed)
}

fn guardar(l: &Limites) {
    DOWNLOADS.store(l.downloads as usize, Ordering::Relaxed);
    TRADUCAO.store(l.translation as usize, Ordering::Relaxed);
    DESENHO.store(l.render as usize, Ordering::Relaxed);
    RELEITURA.store(l.upgrade as usize, Ordering::Relaxed);
}

/// `applyPerformance(database)`.
// Sem `sharp.concurrency`: não há sharp aqui.
pub fn aplicar(c: &Connection) -> rusqlite::Result<()> {
    let m = maquina();
    let perfil = resolver_perfil(perfis::modo(c)?, GPU.disponivel(), &m);
    let l = limites_para(perfil, m.nucleos);
    let uso = perfis::limite_de_uso(c)?;
    ritmo().configurar(Ajustes {
        uso: Some(uso.uso),
        guarda: Some(uso.guarda),
        gpu: Some(l.ocr_device == "webgpu"),
        vagas_ocr: Some(l.ocr_slots),
        vagas_render: Some(l.render),
        leitor: None,
    });
    guardar(&l);
    VAGAS_OCR.definir(l.ocr_slots);
    super::leitura().configurar(Config {
        dispositivo: if l.ocr_device == "webgpu" {
            Dispositivo::WebGpu
        } else {
            Dispositivo::Cpu
        },
        threads: l.ocr_threads as usize,
    });
    // No Máximo o desenho (a borracha, a parte mais pesada) também vai para a placa, no lugar
    // do antigo complemento CUDA; Leve e Equilibrado ficam só na CPU, como a tela descreve.
    // Se a placa falhar, as sessões caem sozinhas para a CPU.
    let desenho_na_placa = perfil == Perfil::Maximo;
    crate::desenho::sessoes::desenho().configurar(Config {
        dispositivo: if desenho_na_placa {
            Dispositivo::WebGpu
        } else {
            Dispositivo::Cpu
        },
        threads: l.draw_threads as usize,
    });
    static APLICADO: Mutex<String> = Mutex::new(String::new());
    let chave = format!("{}:{}:{}:{}", perfil.nome(), uso.uso, uso.guarda, l.json());
    let mut aplicado = APLICADO.lock().unwrap_or_else(|e| e.into_inner());
    if *aplicado != chave {
        let mut info = l.json();
        info["profile"] = perfil.nome().into();
        info["usage"] = uso.uso.into();
        info["guard"] = uso.guarda.into();
        eprintln!("[KOMA] Perfil de desempenho {info}");
        *aplicado = chave;
    }
    Ok(())
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::desempenho::perfis::Perfil;

    #[test]
    fn limites_por_perfil() {
        for (perfil, esperado) in [
            (Perfil::Leve, (2, 2, 1, 1)),
            (Perfil::Equilibrado, (4, 4, 4, 4)),
            (Perfil::Maximo, (6, 6, 4, 4)),
        ] {
            guardar(&limites_para(perfil, 8));
            assert_eq!(
                (downloads(), traducao(), desenho(), releitura()),
                esperado,
                "{perfil:?}"
            );
        }
        // O padrão do banco novo é o automático: sem placa, o equilibrado em 8 núcleos.
        let c = crate::banco::teste::banco();
        aplicar(&c).unwrap();
        assert!(downloads() >= 2 && traducao() >= 2);
    }
}
