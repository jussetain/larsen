//! Liens « Lire dans Larsen » posés par gregoarr :
//!
//!   larsen://play?server=<origine>&type=<type>&id=<identifiant>[&t=<ms>][&sid=<instance>]
//!   larsen://open?…   (mêmes paramètres : affiche la fiche, ne lance rien)
//!
//! - `server` : origine stricte de gregoarr (schéma http ou https, hôte, port) : ni chemin, ni
//!   identifiants, ni paramètres. Comparée, normalisée, à l'origine de chaque source.
//! - `type` : movie, episode, show, album, track. `id` : identifiant de l'API lecteur (vidéo,
//!   un entier) ou identifiant Subsonic (musique).
//! - `t` : position de départ en millisecondes, facultative.
//! - `sid` : identifiant d'instance, facultatif. Comparé en premier à celui que chaque source a
//!   annoncé (`/api/player/v1/server`, retenu par src/video.rs) : il reconnaît le serveur même
//!   joint par une autre adresse. Absent ou inconnu : repli sur l'origine.
//!
//! Un lien vient de n'importe quelle page web : rien n'y est cru sur parole. Il ne porte aucun
//! secret, un paramètre inconnu est ignoré, un type ou un identifiant inattendu fait rejeter le
//! lien entier. Ici, aucune requête n'est envoyée au serveur nommé : une origine inconnue est
//! seulement rendue à la page, qui demande « Connecter ce serveur ? » (ui/open.js).

use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime, State};

use crate::{subsonic, App};

const MAIN: &str = "main";
const EVENT: &str = "onde://open";
const INVALID: &str = "Lien Larsen invalide";
/// Position de départ la plus grande acceptée (48 h) : la lecture la borne ensuite à la durée.
const T_MAX: u64 = 48 * 3600 * 1000;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Request {
    /// "play" | "open"
    pub action: String,
    /// Origine normalisée (`https://gregoarr.exemple.fr`).
    pub server: String,
    /// Hôte (et port) à montrer à la personne.
    pub host: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub id: String,
    pub t: Option<u64>,
    pub sid: Option<String>,
    /// `http://` hors réseau local : la connexion passerait en clair.
    pub insecure: bool,
}

#[derive(Clone, Serialize)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

/// Ce que la page reçoit : la demande et la source qui y répond, ou l'erreur à afficher.
#[derive(Clone, Serialize, Default)]
pub struct Opened {
    pub request: Option<Request>,
    pub source: Option<Source>,
    pub error: Option<String>,
}

/// Lien reçu, en attente d'être lu par la page.
#[derive(Default)]
pub struct Pending(Mutex<Option<String>>);

/// Origine normalisée d'une adresse http(s) : schéma et hôte en minuscules, port par défaut retiré.
pub fn origin(url: &str) -> Option<String> {
    let u = reqwest::Url::parse(url.trim()).ok()?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() {
        return None;
    }
    Some(u.origin().ascii_serialization())
}

/// `server` du lien : une origine et rien d'autre.
fn strict_origin(raw: &str) -> Option<(String, String)> {
    if raw.len() > 300 || raw.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') {
        return None;
    }
    let u = reqwest::Url::parse(raw).ok()?;
    let plain = !u.cannot_be_a_base() && u.username().is_empty() && u.password().is_none() && matches!(u.path(), "" | "/") && u.query().is_none() && u.fragment().is_none();
    if !plain {
        return None;
    }
    let o = origin(raw)?;
    let host = o.split_once("://").map(|(_, h)| h.to_string())?;
    Some((o, host))
}

fn valid_id(kind: &str, id: &str) -> bool {
    match kind {
        // API lecteur : entier strictement positif.
        "movie" | "episode" | "show" => id.len() <= 18 && !id.starts_with('0') && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()),
        // Subsonic : identifiant opaque, mais sans rien d'exotique.
        _ => (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':')),
    }
}

/// Identifiant d'instance plausible (gregoarr : 32 caractères hexadécimaux).
pub fn valid_sid(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Est-ce un lien de ce module ? (`larsen://play…`, `larsen://open…`)
pub fn is_link(url: &str) -> bool {
    reqwest::Url::parse(url.trim()).is_ok_and(|u| u.scheme() == "larsen" && matches!(u.host_str(), Some("play" | "open")))
}

/// Lien → demande validée. Tout écart rejette le lien entier.
pub fn parse(url: &str) -> Result<Request, String> {
    let bad = || INVALID.to_string();
    let u = reqwest::Url::parse(url.trim()).map_err(|_| bad())?;
    let action = match u.host_str() {
        Some(a @ ("play" | "open")) if u.scheme() == "larsen" => a.to_string(),
        _ => return Err(bad()),
    };
    if !matches!(u.path(), "" | "/") || !u.username().is_empty() || u.password().is_some() {
        return Err(bad());
    }
    // Premier exemplaire de chaque paramètre ; les paramètres inconnus sont ignorés.
    let first = |k: &str| u.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    let (server, host) = first("server").as_deref().and_then(strict_origin).ok_or_else(bad)?;
    let kind = first("type").filter(|k| matches!(k.as_str(), "movie" | "episode" | "show" | "album" | "track")).ok_or_else(bad)?;
    let id = first("id").filter(|i| valid_id(&kind, i)).ok_or_else(bad)?;
    let t = match first("t") {
        None => None,
        Some(s) if !s.is_empty() && s.len() <= 12 && s.bytes().all(|b| b.is_ascii_digit()) => Some(s.parse::<u64>().map_err(|_| bad())?.min(T_MAX)),
        Some(_) => return Err(bad()),
    };
    // Un `sid` mal formé est écarté sans rejeter le lien : il n'est qu'une aide à la recherche.
    let sid = first("sid").filter(|s| valid_sid(s));
    let insecure = server.starts_with("http://") && !subsonic::is_local(&server);
    Ok(Request { action, server, host, kind, id, t, sid, insecure })
}

/// Lien vers un élément d'une source (le sens inverse de `parse`). Rien de secret n'y entre :
/// l'origine du serveur, le type, l'identifiant et l'identifiant d'instance s'il est connu.
pub fn build(action: &str, url: &str, kind: &str, id: &str, sid: &str) -> Option<String> {
    let server = origin(url)?;
    if !matches!(action, "play" | "open") || !valid_id(kind, id) {
        return None;
    }
    let mut link = reqwest::Url::parse(&format!("larsen://{action}")).ok()?;
    {
        let mut q = link.query_pairs_mut();
        q.append_pair("server", &server).append_pair("type", kind).append_pair("id", id);
        if valid_sid(sid) {
            q.append_pair("sid", sid);
        }
    }
    let link = link.to_string();
    parse(&link).is_ok().then_some(link)
}

/// Source du lien : celle qui a annoncé le même identifiant d'instance, sinon celle de même
/// origine ; à égalité, une source active d'abord, gregoarr de préférence.
pub fn find_source(sources: &[subsonic::SubCfg], server: &str, sid: Option<&str>) -> Option<Source> {
    let best = |keep: &dyn Fn(&subsonic::SubCfg) -> bool| sources.iter().filter(|s| keep(s)).max_by_key(|s| (s.enabled, s.gregoarr));
    sid.and_then(|sid| best(&|s| !s.sid.is_empty() && s.sid == sid))
        .or_else(|| best(&|s| origin(&s.url).as_deref() == Some(server)))
        .map(|s| Source { id: s.id.clone(), name: s.name.clone(), enabled: s.enabled })
}

fn resolve(app: &App, url: &str) -> Opened {
    match parse(url) {
        Ok(r) => Opened { source: find_source(&app.snapshot().sources, &r.server, r.sid.as_deref()), request: Some(r), error: None },
        Err(e) => Opened { error: Some(e), ..Default::default() },
    }
}

/// Lien reçu au lancement : gardé pour la page. Rend vrai si le lien est de ce module.
pub fn keep<R: Runtime>(app: &AppHandle<R>, url: &str) -> bool {
    if !is_link(url) {
        return false;
    }
    *app.state::<Pending>().0.lock().unwrap() = Some(url.to_string());
    true
}

/// Lien reçu pendant que Larsen tourne : gardé, et la page est prévenue.
pub fn deliver<R: Runtime>(app: &AppHandle<R>, url: &str) -> bool {
    if !keep(app, url) {
        return false;
    }
    let _ = app.emit_to(MAIN, EVENT, ());
    true
}

/// Le lien en attente, validé, avec la source qui y répond. Une seule lecture.
#[tauri::command]
pub fn open_take(p: State<Pending>, app: State<App>) -> Option<Opened> {
    let url = p.0.lock().unwrap().take()?;
    Some(resolve(&app, &url))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = "larsen://play?server=https%3A%2F%2Fgregoarr.exemple.fr&type=movie&id=42";

    fn src(id: &str, url: &str, enabled: bool, gregoarr: bool) -> subsonic::SubCfg {
        subsonic::SubCfg { id: id.into(), name: id.into(), url: url.into(), enabled, gregoarr, ..Default::default() }
    }

    #[test]
    fn builds_a_link_that_parses_back() {
        let l = build("open", "https://Gregoarr.Exemple.FR/sous/chemin", "movie", "42", "abc-1").unwrap();
        let r = parse(&l).unwrap();
        assert_eq!((r.action.as_str(), r.server.as_str(), r.kind.as_str(), r.id.as_str()), ("open", "https://gregoarr.exemple.fr", "movie", "42"));
        assert_eq!(r.sid.as_deref(), Some("abc-1"));
        assert!(!build("play", "https://a.exemple.fr", "show", "7", "").unwrap().contains("sid="));
        assert!(build("efface", "https://a.exemple.fr", "movie", "1", "").is_none());
        assert!(build("open", "https://a.exemple.fr", "movie", "1 ou 2", "").is_none());
        assert!(build("open", "pas une adresse", "movie", "1", "").is_none());
    }

    #[test]
    fn parses_a_plain_link() {
        let r = parse(OK).unwrap();
        assert_eq!((r.action.as_str(), r.server.as_str(), r.host.as_str()), ("play", "https://gregoarr.exemple.fr", "gregoarr.exemple.fr"));
        assert_eq!((r.kind.as_str(), r.id.as_str(), r.t, r.insecure), ("movie", "42", None, false));
        let r = parse("larsen://open/?type=track&id=tr-9f_a.1&server=HTTPS://Gregoarr.Exemple.FR:443/&t=90000&sid=abc-1&plus=ignore").unwrap();
        assert_eq!((r.action.as_str(), r.server.as_str(), r.id.as_str(), r.t), ("open", "https://gregoarr.exemple.fr", "tr-9f_a.1", Some(90000)));
        assert_eq!(r.sid.as_deref(), Some("abc-1"));
        assert_eq!(parse("larsen://play?server=http://192.168.1.10:8080&type=album&id=al1").unwrap().server, "http://192.168.1.10:8080");
        assert!(parse("larsen-autre://play?server=https://a.exemple.fr&type=movie&id=42").is_err());
    }

    #[test]
    fn rejects_anything_unexpected() {
        let with = |q: &str| parse(&format!("larsen://play?{q}"));
        for q in [
            "type=movie&id=42",                                               // pas de serveur
            "server=https://a.exemple.fr/chemin&type=movie&id=42",            // chemin
            "server=https://moi:secret@a.exemple.fr&type=movie&id=42",        // identifiants
            "server=https://a.exemple.fr?x=1&type=movie&id=42",               // paramètres (encodés ou non)
            "server=https%3A%2F%2Fa.exemple.fr%3Fx%3D1&type=movie&id=42",
            "server=ftp://a.exemple.fr&type=movie&id=42",                     // schéma
            "server=javascript:alert(1)&type=movie&id=42",
            "server=file:///c:/x&type=movie&id=42",
            "server=https://a.exemple.fr&type=playlist&id=42",                // type hors liste
            "server=https://a.exemple.fr&type=movie&id=4x",                   // identifiants inattendus
            "server=https://a.exemple.fr&type=movie&id=-1",
            "server=https://a.exemple.fr&type=movie&id=0",
            "server=https://a.exemple.fr&type=album&id=a/../b",
            "server=https://a.exemple.fr&type=album&id=%3Cscript%3E",
            "server=https://a.exemple.fr&type=album&id=",
            "server=https://a.exemple.fr&type=movie&id=42&t=-5",              // position
            "server=https://a.exemple.fr&type=movie&id=42&t=1e9",
        ] {
            assert!(with(q).is_err(), "{q}");
        }
        assert!(parse("larsen://jam/K7QM2X").is_err());
        assert!(parse("larsen://play/x?server=https://a.exemple.fr&type=movie&id=42").is_err());
        assert!(parse("https://play?server=https://a.exemple.fr&type=movie&id=42").is_err());
        assert!(!is_link("larsen://jam/K7QM2X") && !is_link("larsen://plex-auth") && is_link(OK));
    }

    #[test]
    fn bounds_position_and_drops_bad_sid() {
        let r = parse(&format!("{OK}&t=999999999999&sid=a%20b")).unwrap();
        assert_eq!((r.t, r.sid), (Some(T_MAX), None));
    }

    #[test]
    fn flags_clear_http_outside_the_local_network() {
        let get = |s: &str| parse(&format!("larsen://play?server={s}&type=movie&id=1")).unwrap().insecure;
        assert!(get("http://gregoarr.exemple.fr"));
        assert!(!get("http://192.168.1.10:8080") && !get("http://localhost:3000") && !get("https://gregoarr.exemple.fr"));
    }

    #[test]
    fn finds_the_source_by_normalized_origin() {
        let list = [
            src("a", "https://autre.exemple.fr", true, true),
            src("b", "https://Gregoarr.exemple.fr:443/", false, true),
            src("c", "https://gregoarr.exemple.fr/sous-dossier", true, false),
            src("d", "http://gregoarr.exemple.fr", true, true),
        ];
        let r = parse(OK).unwrap();
        // Même origine : b (désactivée) et c (active) ; la source active l'emporte. d : autre schéma.
        assert_eq!(find_source(&list, &r.server, None).map(|s| s.id).as_deref(), Some("c"));
        assert_eq!(find_source(&list[..2], &r.server, None).map(|s| (s.id, s.enabled)), Some(("b".into(), false)));
        assert!(find_source(&list[..1], &r.server, None).is_none());
    }

    #[test]
    fn instance_id_wins_over_origin() {
        const SID: &str = "0123456789abcdef0123456789abcdef";
        let mut lan = src("lan", "http://192.168.1.10:8080", true, true);
        lan.sid = SID.into();
        let list = [src("web", "https://gregoarr.exemple.fr", true, true), lan, src("vieux", "https://ancien.exemple.fr", true, true)];
        let r = parse(&format!("{OK}&sid={SID}")).unwrap();
        // Le serveur du lien est joint ici par son adresse locale : l'identifiant le reconnaît.
        assert_eq!(find_source(&list, &r.server, r.sid.as_deref()).map(|s| s.id).as_deref(), Some("lan"));
        // Identifiant inconnu, ou source qui n'en a pas annoncé (serveur plus ancien) : l'origine.
        assert_eq!(find_source(&list, &r.server, Some("ffff")).map(|s| s.id).as_deref(), Some("web"));
        assert_eq!(find_source(&list[..1], &r.server, r.sid.as_deref()).map(|s| s.id).as_deref(), Some("web"));
        assert!(find_source(&list[2..], &r.server, r.sid.as_deref()).is_none());
    }
}
