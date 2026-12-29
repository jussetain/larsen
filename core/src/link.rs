//! « Se connecter avec gregoarr » : liaison d'appareil, comme le code plex.tv/link.
//!
//! 1. `GET {base}/rest/ping` sans identifiants : le serveur doit s'annoncer `"type": "gregoarr"`
//!    (une erreur 10 « paramètre manquant » est normale).
//! 2. `POST {base}/api/device/start` → code à afficher (`userCode`) et page à ouvrir
//!    (`verificationPath`, absolu depuis l'origine du serveur) ; `deviceCode` reste dans le cœur.
//! 3. `POST {base}/api/device/poll` toutes les `interval` s : pending, denied, ou granted avec
//!    `username` et `key` (rendue une seule fois). 410 : code expiré ; 429 : ralentir de 2 s.
//!
//! La clé (24 caractères `[a-z2-7]`) sert ensuite d'`apiKey` OpenSubsonic, rangée dans le trousseau.

use serde_json::Value;
use std::time::{Duration, Instant};

use crate::util;

/// Liaison en cours (une seule à la fois). Le code d'appareil ne sort jamais du cœur.
pub struct Pending {
    pub base: String,
    pub device_code: String,
    pub interval: Duration,
    pub deadline: Instant,
}

/// Ce que renvoie une attente.
#[derive(Debug, PartialEq)]
pub enum Poll {
    Pending,
    SlowDown,
    Denied,
    Expired,
    Granted { username: String, key: String },
    Error(String),
}

/// Origine de l'adresse (schéma, hôte, port), sans chemin : `verificationPath` s'y ajoute.
pub fn origin(base: &str) -> Result<String, String> {
    let u = reqwest::Url::parse(base).map_err(|e| format!("Adresse invalide : {e}"))?;
    let host = u.host_str().ok_or("Adresse invalide.")?;
    let host = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    Ok(match u.port() {
        Some(p) => format!("{}://{host}:{p}", u.scheme()),
        None => format!("{}://{host}", u.scheme()),
    })
}

/// Page de validation : origine + chemin annoncé (qui commence par « / » et reste sur ce serveur).
pub fn verification_url(base: &str, path: &str) -> Result<String, String> {
    if !path.starts_with('/') || path.starts_with("//") || path.contains(['\\', ' ']) {
        return Err("Réponse du service inattendue (page de validation).".into());
    }
    Ok(format!("{}{path}", origin(base)?))
}

/// Code à afficher : « KQ7M-4TXP » (4-4, alphabet sans voyelles ni caractères ambigus).
pub fn user_code_ok(code: &str) -> bool {
    const ALPHABET: &str = "BCDFGHJKLMNPQRSTVWXZ23456789";
    let b = code.as_bytes();
    b.len() == 9 && b[4] == b'-' && code.chars().enumerate().all(|(i, c)| i == 4 || ALPHABET.contains(c))
}

/// Code d'appareil : 43 caractères base64url.
pub fn device_code_ok(code: &str) -> bool {
    code.len() == 43 && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Clé d'appareil : 24 caractères `[a-z2-7]`.
pub fn key_ok(key: &str) -> bool {
    key.len() == 24 && key.chars().all(|c| c.is_ascii_lowercase() || ('2'..='7').contains(&c))
}

/// Le ping (même en erreur 10) vient-il d'un serveur gregoarr ?
pub fn is_gregoarr(ping: &Value) -> bool {
    ping["subsonic-response"]["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("gregoarr"))
}

/// Message d'erreur du service (`{"error": "…", "code": "…"}`), sinon un message générique.
pub fn error_message(status: u16, body: &Value) -> String {
    match util::opt(body, "error") {
        Some(m) => m,
        None => format!("Le service a répondu {status}."),
    }
}

/// Réponse de `POST /api/device/poll`.
pub fn parse_poll(status: u16, body: &Value) -> Poll {
    match status {
        200 => match util::s(body, "status").as_str() {
            "pending" => Poll::Pending,
            "denied" => Poll::Denied,
            "granted" => {
                let key = util::s(body, "key");
                if key_ok(&key) {
                    Poll::Granted { username: util::s(body, "username"), key }
                } else {
                    Poll::Error("Clé reçue invalide : recommencez la connexion.".into())
                }
            }
            _ => Poll::Error("Réponse du service inattendue.".into()),
        },
        410 => Poll::Expired,
        429 => Poll::SlowDown,
        s => Poll::Error(error_message(s, body)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn urls() {
        assert_eq!(origin("https://music.example.com/gregoarr").unwrap(), "https://music.example.com");
        assert_eq!(origin("http://192.168.1.10:8080/g").unwrap(), "http://192.168.1.10:8080");
        assert_eq!(
            verification_url("https://music.example.com/gregoarr", "/gregoarr/link?code=KQ7M-4TXP").unwrap(),
            "https://music.example.com/gregoarr/link?code=KQ7M-4TXP",
            "chemin absolu depuis l'origine, préfixe compris"
        );
        assert!(verification_url("https://a.example", "//ailleurs.example/link").is_err(), "pas d'autre serveur");
        assert!(verification_url("https://a.example", "https://ailleurs.example/link").is_err());
    }

    #[test]
    fn codes() {
        assert!(user_code_ok("KQ7M-4TXP"));
        assert!(!user_code_ok("KQ7M4TXP"));
        assert!(!user_code_ok("KQ7A-4TXP"), "voyelle hors alphabet");
        assert!(!user_code_ok("KQ7M-4TX1"), "1 hors alphabet");
        assert!(device_code_ok(&"a".repeat(43)));
        assert!(device_code_ok("abcDEF0123456789_-abcDEF0123456789_-abcDEFG"));
        assert!(!device_code_ok(&"a".repeat(42)));
        assert!(!device_code_ok(&format!("{}=", "a".repeat(42))));
        assert!(key_ok("abcdefghijklmnopqrstuv23"));
        assert!(!key_ok("abcdefghijklmnopqrstuv21"), "1 hors base32");
        assert!(!key_ok("ABCDEFGHIJKLMNOPQRSTUV23"));
    }

    #[test]
    fn ping() {
        assert!(is_gregoarr(&json!({"subsonic-response": {"status": "failed", "type": "gregoarr", "error": {"code": 10}}})));
        assert!(!is_gregoarr(&json!({"subsonic-response": {"status": "failed", "type": "navidrome"}})));
        assert!(!is_gregoarr(&json!({"error": "x"})));
    }

    #[test]
    fn poll() {
        assert_eq!(parse_poll(200, &json!({"status": "pending"})), Poll::Pending);
        assert_eq!(parse_poll(200, &json!({"status": "denied"})), Poll::Denied);
        assert_eq!(
            parse_poll(200, &json!({"status": "granted", "username": "alice", "key": "abcdefghijklmnopqrstuv23"})),
            Poll::Granted { username: "alice".into(), key: "abcdefghijklmnopqrstuv23".into() }
        );
        assert!(matches!(parse_poll(200, &json!({"status": "granted", "key": "court"})), Poll::Error(_)));
        assert_eq!(parse_poll(410, &json!({"error": "Code expiré", "code": "expired"})), Poll::Expired);
        assert_eq!(parse_poll(429, &json!({"error": "Trop vite", "code": "slow_down"})), Poll::SlowDown);
        assert_eq!(parse_poll(400, &json!({"error": "Requête invalide", "code": "bad_request"})), Poll::Error("Requête invalide".into()));
        assert_eq!(parse_poll(502, &Value::Null), Poll::Error("Le service a répondu 502.".into()));
    }
}
