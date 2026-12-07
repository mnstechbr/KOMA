//! Desempenho: perfis e limites, placa de vídeo, temperaturas, ritmo de uso e tempos por etapa.
//! Contrato: `spec-reading.md` §16–§18 e `spec-settings.md` §6 (fase 5, parte M).

pub mod etapas;
pub mod perfis;
pub mod placas;
pub mod ritmo;
pub mod temperatura;

/// `Math.round` do JavaScript: a metade sobe, também nos negativos (-2.5 vira -2).
pub fn arredondar_js(x: f64) -> f64 {
    let f = x.floor();
    if x - f >= 0.5 { f + 1.0 } else { f }
}

/// Plataforma no formato de `process.platform`.
pub fn plataforma() -> &'static str {
    if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "outra"
    }
}

#[cfg(test)]
mod tests {
    use super::arredondar_js;

    #[test]
    fn arredonda_como_o_javascript() {
        for (x, r) in [
            (2.5, 3.0),
            (-2.5, -2.0),
            (0.49, 0.0),
            (1.0, 1.0),
            (-0.6, -1.0),
        ] {
            assert_eq!(arredondar_js(x), r, "{x}");
        }
    }
}
