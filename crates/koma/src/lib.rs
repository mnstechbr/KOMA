//! KOMA. Cada peça do motor entra aqui como um módulo quando a sua fase começa.

/// Nome mostrado nas telas, com o "in Rust" pequeno embaixo (D-003).
pub const NOME: &str = "KOMA";
pub const SUBTITULO: &str = "in Rust";

pub mod anilist;
pub mod armazenamento;
pub mod assinaturas;
pub mod banco;
pub mod biblioteca;
pub mod celular;
pub mod chaves;
pub mod configuracoes;
pub mod desempenho;
pub mod desenho;
pub mod fila;
pub mod fontes;
pub mod kpassword;
pub mod kv;
pub mod leitura;
pub mod revisao;
pub mod secoes;
pub mod segredos;
pub mod sessao;
pub mod traducao;

/// Fecha o processo sem passar pelos destrutores da placa de vídeo (ver `koma_motor::encerrar`);
/// só depois do desligamento do próprio app.
pub use koma_motor::encerrar;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nome_e_subtitulo() {
        assert_eq!(NOME, "KOMA");
        assert_eq!(SUBTITULO, "in Rust");
    }
}
