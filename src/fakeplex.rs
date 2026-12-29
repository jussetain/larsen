//! Tests : faux serveur Plex local. Il note chaque chemin demandé et répond ce que `route` rend
//! (JSON), 404 sinon. Aucun vrai serveur n'est jamais contacté par les tests.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

pub struct Fake {
    pub uri: String,
    pub hits: Arc<Mutex<Vec<String>>>,
}

impl Fake {
    pub fn start(route: fn(&str) -> Option<String>) -> Fake {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let uri = format!("http://{}", l.local_addr().unwrap());
        let hits = Arc::new(Mutex::new(Vec::new()));
        let seen = hits.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let mut buf = Vec::new();
                let mut b = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut b) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&b[..n]),
                    }
                }
                let req = String::from_utf8_lossy(&buf).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                // Le jeton doit voyager en en-tête, jamais dans l'adresse.
                assert!(!path.contains("X-Plex-Token"), "jeton dans l'adresse : {path}");
                seen.lock().unwrap().push(path.clone());
                let body = route(&path);
                let head = if body.is_none() { "HTTP/1.1 404 Not Found" } else { "HTTP/1.1 200 OK" };
                let body = body.unwrap_or_default();
                let _ = write!(s, "{head}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        Fake { uri, hits }
    }

    /// Chemins demandés qui contiennent `part`.
    pub fn asked(&self, part: &str) -> Vec<String> {
        self.hits.lock().unwrap().iter().filter(|p| p.contains(part)).cloned().collect()
    }
}

/// Application de test : serveur maison `home-1` à cette adresse, jetons factices, trousseau en mémoire.
pub fn app_with(uri: &str) -> crate::App {
    let cfg = crate::plex::Config {
        client_id: "test".into(),
        server: Some(crate::plex::ServerInfo { name: "Maison".into(), machine_id: "home-1".into(), uri: uri.into(), token: "jeton-factice".into(), kind: "local".into() }),
        ..Default::default()
    };
    crate::App { cfg: std::sync::Mutex::new(cfg), path: std::env::temp_dir().join("larsen-fakeplex-test.json"), http: reqwest::Client::new(), reg: Default::default(), secrets: Arc::new(crate::secrets::Mem::default()), plain: Default::default() }
}
