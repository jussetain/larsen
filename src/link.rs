//! « Se connecter avec gregoarr » : connexion par code, sans mot de passe saisi dans Larsen.
//!
//!   1. `GET  {base}/rest/ping` sans identifiants : le serveur doit s'annoncer « gregoarr ».
//!   2. `POST {base}/api/device/start` → code secret de l'attente (`deviceCode`), code à montrer
//!      (`userCode`) et chemin de la page d'autorisation, ouverte dans le navigateur du système.
//!   3. `POST {base}/api/device/poll` à l'intervalle demandé, jusqu'à l'autorisation : le serveur
//!      rend alors, une seule fois, la clé de cet appareil.
//!
//! La clé part aussitôt dans le trousseau du système (subsonic::link_save) et sert ensuite de
//! clé d'API Subsonic et de jeton de la vidéo. Ni elle ni `deviceCode` ne sont rendus à la page,
//! écrits dans un fichier ou journalisés : la page ne reçoit que le code à afficher.

use crate::{subsonic, App};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::State;
use tauri_plugin_opener::OpenerExt;

const TIMEOUT: Duration = Duration::from_secs(10);
const SERVER_TYPE: &str = "gregoarr";
const TOO_OLD: &str = "Ce gregoarr ne propose pas encore la connexion par code (il faut la version 0.56 ou plus récente). Ajoute la source par « Subsonic / OpenSubsonic ».";
const UNEXPECTED: &str = "Réponse inattendue de gregoarr.";

/// Connexion en attente d'autorisation (une seule à la fois).
struct Link {
    base: String,
    device_code: String,
    open_url: String,
    /// Source à reconnecter ; `None` : nouvelle source.
    source: Option<String>,
    interval: u64,
    deadline: Instant,
}
static LINK: Mutex<Option<Link>> = Mutex::new(None);

fn clear(device_code: &str) {
    let mut g = LINK.lock().unwrap();
    if g.as_ref().is_some_and(|l| l.device_code == device_code) {
        *g = None;
    }
}

/* ───────────────────────── Lecture des réponses ───────────────────────── */

/// Le ping anonyme annonce-t-il un gregoarr ? (L'erreur 10, « paramètre manquant », est normale.)
fn is_gregoarr(bytes: &[u8]) -> bool {
    serde_json::from_slice::<Value>(bytes).ok().is_some_and(|v| v["subsonic-response"]["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case(SERVER_TYPE)))
}

/// Erreur du serveur : `{"error": "<message en français>", "code": "<code>"}`.
fn server_error(bytes: &[u8]) -> (String, String) {
    let v: Value = serde_json::from_slice(bytes).unwrap_or(Value::Null);
    (v["code"].as_str().unwrap_or("").to_string(), v["error"].as_str().unwrap_or("").chars().take(300).collect())
}

/// Adresse de la page d'autorisation : origine du serveur + chemin absolu rendu par le serveur.
/// Tout ce qui pourrait mener ailleurs que sur ce serveur est refusé.
fn verification_url(base: &str, path: &str) -> Result<String, String> {
    let b = reqwest::Url::parse(base).map_err(|e| format!("Adresse invalide : {e}"))?;
    let bad = !path.starts_with('/') || path.starts_with("//") || path.len() > 300 || path.chars().any(|c| c == '\\' || c.is_whitespace() || c.is_control());
    if bad {
        return Err(UNEXPECTED.into());
    }
    let u = reqwest::Url::parse(&format!("{}{path}", b.origin().ascii_serialization())).map_err(|_| UNEXPECTED.to_string())?;
    if u.origin() != b.origin() {
        return Err(UNEXPECTED.into());
    }
    Ok(u.to_string())
}

/// La même page sans le code, pour la saisie à la main (« Ou ouvre …/link et saisis ce code »).
fn link_page(open_url: &str) -> String {
    open_url.split(['?', '#']).next().unwrap_or(open_url).to_string()
}

/// Code à montrer : deux groupes de quatre lettres ou chiffres (« KQ7M-4TXP »).
fn valid_user_code(c: &str) -> bool {
    let b = c.as_bytes();
    b.len() == 9 && b.iter().enumerate().all(|(i, ch)| if i == 4 { *ch == b'-' } else { ch.is_ascii_uppercase() || ch.is_ascii_digit() })
}

#[derive(Debug)]
struct Start {
    device_code: String,
    user_code: String,
    open_url: String,
    expires_in: u64,
    interval: u64,
}

fn parse_start(base: &str, status: u16, bytes: &[u8]) -> Result<Start, String> {
    if status == 404 || status == 405 {
        return Err(TOO_OLD.into());
    }
    if status != 200 {
        let (code, msg) = server_error(bytes);
        return Err(match (code.as_str(), msg.is_empty()) {
            ("too_many", true) => "Trop de demandes de connexion : réessayez dans quelques minutes.".into(),
            (_, false) => msg,
            _ => format!("gregoarr a refusé la demande de connexion (HTTP {status})."),
        });
    }
    let v: Value = serde_json::from_slice(bytes).map_err(|_| UNEXPECTED.to_string())?;
    let device_code = v["deviceCode"].as_str().unwrap_or("").to_string();
    let user_code = v["userCode"].as_str().unwrap_or("").to_string();
    if device_code.is_empty() || device_code.len() > 256 || !valid_user_code(&user_code) {
        return Err(UNEXPECTED.into());
    }
    Ok(Start {
        device_code,
        user_code,
        open_url: verification_url(base, v["verificationPath"].as_str().unwrap_or(""))?,
        expires_in: v["expiresIn"].as_u64().unwrap_or(600).clamp(30, 1800),
        interval: v["interval"].as_u64().unwrap_or(2).clamp(1, 30),
    })
}

#[derive(Debug, PartialEq)]
enum Poll {
    Pending,
    Denied,
    Expired,
    SlowDown,
    Granted(String),
    Error(String),
}

fn parse_poll(status: u16, bytes: &[u8]) -> Poll {
    if status != 200 {
        let (code, msg) = server_error(bytes);
        return match (status, code.as_str()) {
            (410, _) | (_, "expired") => Poll::Expired,
            (429, _) | (_, "slow_down") => Poll::SlowDown,
            _ if !msg.is_empty() => Poll::Error(msg),
            _ => Poll::Error(format!("gregoarr a interrompu la connexion (HTTP {status}).")),
        };
    }
    let v: Value = serde_json::from_slice(bytes).unwrap_or(Value::Null);
    match v["status"].as_str() {
        Some("pending") => Poll::Pending,
        Some("denied") => Poll::Denied,
        Some("granted") => match v["key"].as_str() {
            // Clé d'appareil : 24 caractères [a-z2-7] ; on accepte toute clé alphanumérique raisonnable.
            Some(k) if !k.is_empty() && k.len() <= 128 && k.bytes().all(|b| b.is_ascii_alphanumeric()) => Poll::Granted(k.to_string()),
            _ => Poll::Error(UNEXPECTED.into()),
        },
        _ => Poll::Error(UNEXPECTED.into()),
    }
}

/// Nom de l'ordinateur, montré dans gregoarr › Compte › Appareils connectés (1 à 60 caractères).
fn device_name() -> String {
    let raw = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).ok().or_else(|| std::fs::read_to_string("/etc/hostname").ok()).unwrap_or_default();
    clean_name(&raw)
}
fn clean_name(raw: &str) -> String {
    let n: String = raw.trim().chars().filter(|c| !c.is_control()).take(60).collect();
    if n.is_empty() { "Ordinateur".into() } else { n }
}
fn platform() -> Option<&'static str> {
    Some(match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "macos",
        "linux" => "linux",
        "ios" => "ios",
        "android" => "android",
        _ => return None,
    })
}

/* ───────────────────────── Commandes ───────────────────────── */

#[derive(Serialize)]
pub struct LinkView {
    user_code: String,
    link_url: String,
    expires_in: u64,
    interval: u64,
}

#[derive(Serialize)]
pub struct PollView {
    /// « pending » | « denied » | « expired » | « granted »
    status: &'static str,
    /// Secondes avant le prochain appel.
    interval: u64,
    source: Option<subsonic::SourceView>,
}

/// Démarre une connexion : vérifie le serveur, demande un code et ouvre la page d'autorisation.
/// `id` : source existante à reconnecter (son adresse est reprise, `url` est ignorée).
#[tauri::command]
pub async fn gregoarr_link_start(url: Option<String>, id: Option<String>, handle: tauri::AppHandle, app: State<'_, App>) -> Result<LinkView, String> {
    let base = match &id {
        Some(id) => subsonic::source_url(&app, id).ok_or("Source inconnue.")?,
        None => subsonic::normalize_url(url.as_deref().unwrap_or(""))?,
    };
    let mut ping = reqwest::Url::parse(&format!("{base}/rest/ping")).map_err(|e| format!("Adresse invalide : {e}"))?;
    ping.query_pairs_mut().append_pair("f", "json").append_pair("v", subsonic::API_VERSION).append_pair("c", subsonic::CLIENT);
    let r = app.http.get(ping).timeout(TIMEOUT).send().await.map_err(|e| format!("Serveur injoignable : {}", e.without_url()))?;
    if !is_gregoarr(&r.bytes().await.unwrap_or_default()) {
        return Err("Cette adresse ne répond pas comme un serveur gregoarr. Vérifie-la, ou ajoute la source par « Subsonic / OpenSubsonic ».".into());
    }
    let mut body = json!({ "client": subsonic::CLIENT, "device": device_name() });
    if let Some(p) = platform() {
        body["platform"] = p.into();
    }
    let r = app.http.post(format!("{base}/api/device/start")).timeout(TIMEOUT).json(&body).send().await.map_err(|e| format!("Serveur injoignable : {}", e.without_url()))?;
    let status = r.status().as_u16();
    let s = parse_start(&base, status, &r.bytes().await.unwrap_or_default())?;
    let view = LinkView { user_code: s.user_code, link_url: link_page(&s.open_url), expires_in: s.expires_in, interval: s.interval };
    // Si le navigateur ne s'ouvre pas, la page montre quand même l'adresse et le code.
    let _ = handle.opener().open_url(s.open_url.clone(), None::<&str>);
    *LINK.lock().unwrap() =
        Some(Link { base, device_code: s.device_code, open_url: s.open_url, source: id, interval: s.interval, deadline: Instant::now() + Duration::from_secs(s.expires_in) });
    Ok(view)
}

/// Rouvre la page d'autorisation de la connexion en cours.
#[tauri::command]
pub fn gregoarr_link_open(handle: tauri::AppHandle) -> Result<(), String> {
    let url = LINK.lock().unwrap().as_ref().map(|l| l.open_url.clone()).ok_or("Aucune connexion en cours.")?;
    handle.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}

/// Abandonne la connexion en cours (le code expire de lui-même côté serveur).
#[tauri::command]
pub fn gregoarr_link_cancel() {
    *LINK.lock().unwrap() = None;
}

/// Un appel d'attente. La page rappelle après `interval` secondes tant que l'état est « pending ».
/// À l'autorisation, la clé est rangée dans le trousseau et la source créée (ou reconnectée).
#[tauri::command]
pub async fn gregoarr_link_poll(app: State<'_, App>) -> Result<PollView, String> {
    let (base, code, source, interval, deadline) = {
        let g = LINK.lock().unwrap();
        let l = g.as_ref().ok_or("Aucune connexion en cours.")?;
        (l.base.clone(), l.device_code.clone(), l.source.clone(), l.interval, l.deadline)
    };
    let out = |status, interval| Ok(PollView { status, interval, source: None });
    if Instant::now() >= deadline {
        clear(&code);
        return out("expired", interval);
    }
    // Une coupure passagère ne fait pas perdre l'attente : on réessaie au tour suivant.
    let Ok(r) = app.http.post(format!("{base}/api/device/poll")).timeout(TIMEOUT).json(&json!({ "deviceCode": code })).send().await else {
        return out("pending", interval);
    };
    let status = r.status().as_u16();
    match parse_poll(status, &r.bytes().await.unwrap_or_default()) {
        Poll::Pending => out("pending", interval),
        Poll::SlowDown => {
            let slower = (interval + 2).min(60);
            if let Some(l) = LINK.lock().unwrap().as_mut().filter(|l| l.device_code == code) {
                l.interval = slower;
            }
            out("pending", slower)
        }
        Poll::Denied => {
            clear(&code);
            out("denied", interval)
        }
        Poll::Expired => {
            clear(&code);
            out("expired", interval)
        }
        Poll::Error(e) => {
            clear(&code);
            Err(e)
        }
        Poll::Granted(key) => {
            clear(&code);
            let v = subsonic::link_save(&app, source, &base, &key).await?;
            Ok(PollView { status: "granted", interval, source: Some(v) })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_announces_gregoarr() {
        assert!(is_gregoarr(br#"{"subsonic-response":{"status":"failed","version":"1.16.1","type":"gregoarr","error":{"code":10,"message":"Parametre manquant"}}}"#));
        assert!(!is_gregoarr(br#"{"subsonic-response":{"status":"failed","type":"navidrome","error":{"code":10}}}"#));
        assert!(!is_gregoarr(b"<html>"));
    }

    #[test]
    fn start_builds_the_page_from_the_server_origin() {
        let body = br#"{"deviceCode":"dGVzdC1mYWN0aWNlLWRldmljZS1jb2RlLTAwMDAwMDAwMDAw","userCode":"KQ7M-4TXP","verificationPath":"/greg/link?code=KQ7M-4TXP","expiresIn":600,"interval":2}"#;
        let s = parse_start("https://media.example.org/greg", 200, body).unwrap();
        assert_eq!(s.open_url, "https://media.example.org/greg/link?code=KQ7M-4TXP");
        assert_eq!(link_page(&s.open_url), "https://media.example.org/greg/link");
        assert_eq!((s.user_code.as_str(), s.expires_in, s.interval), ("KQ7M-4TXP", 600, 2));
        // Port et http conservés (adresse du réseau local).
        let s = parse_start("http://192.168.1.20:8080", 200, &String::from_utf8_lossy(body).replace("/greg/link", "/link").into_bytes()).unwrap();
        assert_eq!(s.open_url, "http://192.168.1.20:8080/link?code=KQ7M-4TXP");
    }

    #[test]
    fn start_refuses_a_page_elsewhere() {
        for path in ["//evil.example/link", "https://evil.example/link", "link", "/\\evil.example", "/link code", ""] {
            assert!(verification_url("https://media.example.org", path).is_err(), "{path}");
        }
        let bad_code = br#"{"deviceCode":"abc","userCode":"<b>x</b>","verificationPath":"/link","expiresIn":600,"interval":2}"#;
        assert!(parse_start("https://media.example.org", 200, bad_code).is_err());
        let no_secret = br#"{"deviceCode":"","userCode":"KQ7M-4TXP","verificationPath":"/link"}"#;
        assert!(parse_start("https://media.example.org", 200, no_secret).is_err());
    }

    #[test]
    fn start_errors() {
        assert_eq!(parse_start("https://m.example.org", 404, b"Not found").unwrap_err(), TOO_OLD);
        assert_eq!(parse_start("https://m.example.org", 429, "{\"error\":\"Trop de demandes, réessaie plus tard\",\"code\":\"too_many\"}".as_bytes()).unwrap_err(), "Trop de demandes, réessaie plus tard");
        assert!(parse_start("https://m.example.org", 429, br#"{"code":"too_many"}"#).unwrap_err().starts_with("Trop de demandes"));
        assert!(parse_start("https://m.example.org", 500, b"").unwrap_err().contains("HTTP 500"));
    }

    #[test]
    fn poll_states() {
        assert_eq!(parse_poll(200, br#"{"status":"pending"}"#), Poll::Pending);
        assert_eq!(parse_poll(200, br#"{"status":"denied"}"#), Poll::Denied);
        assert_eq!(parse_poll(200, br#"{"status":"granted","username":"alice","key":"abcdefghijklmnopqrstuvwx"}"#), Poll::Granted("abcdefghijklmnopqrstuvwx".into()));
        assert_eq!(parse_poll(410, "{\"error\":\"Code expiré\",\"code\":\"expired\"}".as_bytes()), Poll::Expired);
        assert_eq!(parse_poll(429, br#"{"error":"Trop vite","code":"slow_down"}"#), Poll::SlowDown);
        assert_eq!(parse_poll(400, "{\"error\":\"Requête invalide\",\"code\":\"bad_request\"}".as_bytes()), Poll::Error("Requête invalide".into()));
        // Autorisation sans clé, clé farfelue, état inconnu : jamais « granted ».
        assert!(matches!(parse_poll(200, br#"{"status":"granted"}"#), Poll::Error(_)));
        assert!(matches!(parse_poll(200, br#"{"status":"granted","key":"a b&c=d"}"#), Poll::Error(_)));
        assert!(matches!(parse_poll(200, br#"{"status":"autre"}"#), Poll::Error(_)));
    }

    #[test]
    fn names_and_codes() {
        assert_eq!(clean_name("  PC-SALON\r\n"), "PC-SALON");
        assert_eq!(clean_name(""), "Ordinateur");
        assert_eq!(clean_name(&"x".repeat(200)).chars().count(), 60);
        assert!(valid_user_code("KQ7M-4TXP"));
        assert!(!valid_user_code("KQ7M4TXPX") && !valid_user_code("kq7m-4txp") && !valid_user_code("KQ7M-4TX"));
    }
}
