//! Links que abrem no navegador do sistema: a mesma lista da versão anterior do KOMA (`desktop/external-links.cjs`).

use tauri::Url;

pub fn permitido(url: &Url) -> bool {
    if url.fragment().is_some() || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let base = format!("{}{}", url.origin().ascii_serialization(), url.path());
    if base == "https://github.com/mnstechbr/KOMA/issues/new" {
        return true;
    }
    if base == "https://anilist.co/api/v2/oauth/authorize" {
        let q: std::collections::HashMap<_, _> = url.query_pairs().collect();
        let id = q
            .get("client_id")
            .is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()));
        return id && q.get("response_type").is_some_and(|v| v == "token");
    }
    url.query().is_none()
        && [
            "https://www.linkedin.com/in/jean-vitor-16a19642a/",
            "https://github.com/mnstechbr",
        ]
        .contains(&url.as_str())
}

pub fn abrir(url: &Url) {
    #[cfg(target_os = "linux")]
    soltar(std::process::Command::new("xdg-open").arg(url.as_str()));
    #[cfg(windows)]
    soltar(std::process::Command::new("explorer").arg(url.as_str()));
}

/// Roda o programa e espera o fim numa linha à parte, para não deixar processo zumbi.
pub fn soltar(c: &mut std::process::Command) {
    if let Ok(mut filho) = c.spawn() {
        std::thread::spawn(move || filho.wait());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(s: &str) -> bool {
        permitido(&s.parse().unwrap())
    }

    #[test]
    fn lista_igual_a_do_koma_atual() {
        assert!(ok("https://github.com/mnstechbr"));
        assert!(ok("https://github.com/mnstechbr/KOMA/issues/new?title=x"));
        assert!(ok(
            "https://anilist.co/api/v2/oauth/authorize?client_id=123&response_type=token"
        ));
        assert!(!ok(
            "https://anilist.co/api/v2/oauth/authorize?client_id=abc&response_type=token"
        ));
        assert!(!ok("https://github.com/mnstechbr?x=1"));
        assert!(!ok("https://github.com/mnstechbr#x"));
        assert!(!ok("https://user@github.com/mnstechbr"));
        assert!(!ok("https://example.com/"));
    }
}
