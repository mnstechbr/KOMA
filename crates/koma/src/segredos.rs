//! Chaves guardadas no banco, cifradas como em `lib/security/secrets.ts`: AES-256-GCM com a chave
//! da instância (`<dados>/instance.key`, 32 bytes em base64) e o texto `v1:iv:tag:dados`.

use std::fs;
use std::path::Path;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;

pub struct Cofre {
    chave: [u8; 32],
}

fn aleatorio<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("gerador aleatório do sistema");
    b
}

/// Grava a chave inteira num arquivo à parte e só então a põe no lugar (sem sobrescrever), para
/// ninguém ler o arquivo pela metade.
fn publicar(dados: &Path, arquivo: &Path, chave: &[u8; 32]) -> std::io::Result<()> {
    fs::create_dir_all(dados)?;
    let tmp = dados.join(format!(
        "instance.key.{}-{}",
        std::process::id(),
        B64.encode(aleatorio::<6>()).replace(['/', '+'], "_")
    ));
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let gravado = o
        .open(&tmp)
        .and_then(|mut f| std::io::Write::write_all(&mut f, B64.encode(chave).as_bytes()))
        .and_then(|()| fs::hard_link(&tmp, arquivo));
    let _ = fs::remove_file(&tmp);
    gravado
}

/// Como `Buffer.from(texto, 'base64')` do Node: ignora o preenchimento e aceita `-` e `_`.
fn decodificar(texto: &str) -> Option<[u8; 32]> {
    use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
    const LEVE: GeneralPurpose = GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    let limpo: String = texto
        .trim()
        .trim_end_matches('=')
        .chars()
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            c => c,
        })
        .collect();
    <[u8; 32]>::try_from(LEVE.decode(limpo).ok()?.as_slice()).ok()
}

impl Cofre {
    /// Lê a chave; se não houver, cria outra e grava (0600), como a versão anterior do KOMA. Nunca troca uma
    /// chave legível: com a ponte rodando ao mesmo tempo, isso perderia todas as chaves salvas.
    pub fn abrir(dados: &Path) -> Result<Cofre, String> {
        let arquivo = dados.join("instance.key");
        for tentativa in 0..5 {
            match fs::read_to_string(&arquivo) {
                Ok(texto) => {
                    if let Some(chave) = decodificar(&texto) {
                        return Ok(Cofre { chave });
                    }
                    if tentativa < 2 {
                        // Pode ser a ponte no meio da gravação: espera e lê de novo.
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        continue;
                    }
                    // Danificada: as chaves antigas já não abrem. Guarda a cópia e cria outra,
                    // como a versão anterior do KOMA (que só sobrescreve).
                    let _ = fs::rename(&arquivo, dados.join("instance.key.danificada"));
                }
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("não foi possível ler a chave da instância: {e}"));
                }
                Err(_) => {}
            }
            let chave = aleatorio::<32>();
            match publicar(dados, &arquivo, &chave) {
                Ok(()) => return Ok(Cofre { chave }),
                // Outro processo criou primeiro: vale a dele.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                // Se não conseguir gravar, a chave vale só nesta execução, como na versão anterior do KOMA.
                Err(_) => return Ok(Cofre { chave }),
            }
        }
        Err("a chave da instância mudou enquanto era lida".into())
    }

    pub fn cifrar(&self, texto: &str) -> String {
        let iv = aleatorio::<12>();
        let mut saida = Aes256Gcm::new(&self.chave.into())
            .encrypt(&Nonce::from(iv), texto.as_bytes())
            .expect("cifrar");
        // O aes-gcm põe a etiqueta no fim; o formato guarda ela separada.
        let tag = saida.split_off(saida.len() - 16);
        format!(
            "v1:{}:{}:{}",
            B64.encode(iv),
            B64.encode(tag),
            B64.encode(saida)
        )
    }

    pub fn decifrar(&self, texto: &str) -> Option<String> {
        let partes: Vec<&str> = texto.split(':').collect();
        let [versao, iv, tag, dados] = partes.as_slice() else {
            return None;
        };
        if *versao != "v1" {
            return None;
        }
        let iv = <[u8; 12]>::try_from(B64.decode(iv).ok()?.as_slice()).ok()?;
        let mut corpo = B64.decode(dados).ok()?;
        corpo.extend(B64.decode(tag).ok()?);
        let claro = Aes256Gcm::new(&self.chave.into())
            .decrypt(&Nonce::from(iv), corpo.as_slice())
            .ok()?;
        String::from_utf8(claro).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pasta(nome: &str) -> std::path::PathBuf {
        let d =
            std::env::temp_dir().join(format!("koma-cofre-{nome}-{}", crate::banco::agora_ms()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn ida_e_volta_e_chave_persistente() {
        let d = pasta("ida");
        let a = Cofre::abrir(&d).unwrap();
        let cifrado = a.cifrar("sk-teste-ç");
        assert!(cifrado.starts_with("v1:"));
        assert_eq!(
            Cofre::abrir(&d).unwrap().decifrar(&cifrado).as_deref(),
            Some("sk-teste-ç")
        );
        assert_eq!(a.decifrar("v2:a:b:c"), None);
        assert_eq!(a.decifrar(&cifrado.replace("v1:", "v1:AAAA")), None);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn chave_danificada_fica_guardada_e_sem_preenchimento_vale() {
        let d = pasta("danificada");
        fs::write(d.join("instance.key"), "isto não é base64").unwrap();
        let a = Cofre::abrir(&d).unwrap();
        assert_eq!(
            fs::read_to_string(d.join("instance.key.danificada")).unwrap(),
            "isto não é base64"
        );
        assert_eq!(Cofre::abrir(&d).unwrap().chave, a.chave);
        let sem = B64.encode(a.chave).trim_end_matches('=').to_string();
        fs::write(d.join("instance.key"), format!("{sem}\n")).unwrap();
        assert_eq!(Cofre::abrir(&d).unwrap().chave, a.chave);
        fs::remove_dir_all(d).unwrap();
    }

    /// Texto cifrado pelo Node (`encryptSecret`) com a chave abaixo.
    #[test]
    fn le_o_que_o_node_cifrou() {
        let d = pasta("node");
        fs::write(
            d.join("instance.key"),
            "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
        )
        .unwrap();
        let c = Cofre::abrir(&d).unwrap();
        assert_eq!(
            c.decifrar(include_str!("../testes/node-cifrado.txt").trim())
                .as_deref(),
            Some("chave de teste do KOMA")
        );
        fs::remove_dir_all(d).unwrap();
    }
}
