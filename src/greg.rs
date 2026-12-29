//! gregoarr « une seule connexion » (contrat v0.65) : la clé d'appareil d'une source gregoarr ouvre
//! tout ce que le compte peut faire. `GET {adresse}/api/me/features` dit quoi ; ce module garde la
//! réponse utile (avec son ETag) et en tire le service unique dont se servent les écoutes, les
//! découvertes et les demandes (listens.rs, reco/, acquire/).
//!
//! - Chaque fonction se coupe séparément sur la source (`SubCfg::off`), sans autre adresse ni clé.
//! - Un gregoarr plus ancien ne connaît pas cette route : rien ne change, la source donne la
//!   bibliothèque et la vidéo, et l'ancien réglage « Service musical » continue de servir.
//! - Au premier passage, les choix de l'ancien réglage qui visait le même serveur sont repris
//!   (une fonction coupée le reste) ; tant que la source est là, l'ancien réglage ne sert plus,
//!   donc les écoutes ne partent qu'une fois.
//! - La clé ne quitte jamais Rust ; le fichier gardé ne contient ni clé, ni nom de compte.

use crate::listens::{Cfg, Listens, Service};
use crate::subsonic::{self, SubCfg};
use crate::App;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};

/// Fonctions qu'on peut couper une à une, dans l'ordre affiché.
pub const SWITCHES: [&str; 7] = ["library", "video", "plays", "daily", "weekly", "acquire", "requests"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Feat {
    pub available: bool,
    /// `permission`, `owner_only`, `disabled`, `device_key_required`… (vide si disponible).
    pub reason: String,
}

/// Ce que le serveur annonce, ramené aux interrupteurs de l'app.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Feats {
    /// Identifiant stable du serveur (`server.sid`) : deux adresses, un seul serveur.
    pub sid: String,
    pub server: String,
    pub version: String,
    /// Rôle du compte (`admin`…), pour l'affichage.
    pub role: String,
    pub map: BTreeMap<String, Feat>,
    /// « Garder » un titre des découvertes.
    pub keep: bool,
}

impl Feats {
    pub fn has(&self, k: &str) -> bool {
        self.map.get(k).is_some_and(|f| f.available)
    }
}

/// Lit une réponse de `/api/me/features`. None : ce n'en est pas une. Clés inconnues ignorées.
pub fn parse(v: &Value) -> Option<Feats> {
    let f = &v["features"];
    f.as_object()?;
    let feat = |k: &str| Feat { available: f[k]["available"].as_bool().unwrap_or(false), reason: f[k]["reason"].as_str().unwrap_or("").to_string() };
    let reco = feat("music.recommendations");
    // Une playlist arrêtée dans les réglages du serveur : `options.daily` ou `options.weekly` à false.
    let option = |k: &str| match (reco.available, f["music.recommendations"]["options"][k].as_bool()) {
        (true, Some(false)) => Feat { available: false, reason: "disabled".into() },
        _ => reco.clone(),
    };
    let map = [
        ("library", feat("music.library")),
        ("video", feat("video")),
        ("plays", feat("music.plays")),
        ("daily", option("daily")),
        ("weekly", option("weekly")),
        ("acquire", feat("music.requests")),
        ("requests", feat("requests")),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let s = |x: &Value| x.as_str().unwrap_or("").to_string();
    Some(Feats { sid: s(&v["server"]["sid"]), server: s(&v["server"]["name"]), version: s(&v["server"]["version"]), role: s(&v["account"]["role"]), map, keep: feat("music.keep").available })
}

/// Une fonction sert-elle ? Annoncée par le serveur et pas coupée ici.
pub fn on(s: &SubCfg, f: &Feats, k: &str) -> bool {
    f.has(k) && !s.off.iter().any(|o| o == k)
}

/// Service unique d'une source gregoarr (porte la clé : jamais sérialisé).
pub fn service(s: &SubCfg, f: &Feats, key: String) -> Service {
    Service {
        kind: "gregoarr".into(),
        url: s.url.trim_end_matches('/').to_string(),
        key,
        bearer: true,
        plays: on(s, f, "plays"),
        daily: on(s, f, "daily"),
        weekly: on(s, f, "weekly"),
        acquire: on(s, f, "acquire"),
        keep: f.keep,
        source: s.id.clone(),
    }
}

fn origin(u: &str) -> Option<(String, u16)> {
    let u = u.trim();
    let u = if u.contains("://") { u.to_string() } else { format!("http://{u}") };
    let p = reqwest::Url::parse(&u).ok()?;
    Some((p.host_str()?.to_ascii_lowercase(), p.port_or_known_default()?))
}

/// Deux adresses visent-elles le même serveur ? (hôte et port ; `http` ou `https` indifférent)
pub fn same_server(a: &str, b: &str) -> bool {
    match (origin(a), origin(b)) {
        (Some((ha, pa)), Some((hb, pb))) => ha == hb && (pa == pb || [pa, pb].iter().all(|p| *p == 80 || *p == 443)),
        _ => false,
    }
}

/// L'ancien réglage « Service musical » vise-t-il le même serveur que la source gregoarr liée ?
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Peer {
    /// Même serveur : la source le remplace.
    Same,
    /// Autre serveur : il reste actif et visible.
    Other,
    /// On ne sait pas encore (serveur injoignable) : rien ne lui part, ses écoutes attendent.
    Unknown,
}

/// Ce qu'on sait du serveur de l'ancien réglage : `sid:<identifiant>`, ou « autre » quand il ne
/// connaît pas `/api/me/features` ou refuse la clé (ce n'est donc pas le gregoarr de la source).
pub const PEER_OTHER: &str = "autre";

/// Même hôte et même port : même serveur. Sinon l'adresse ne suffit pas (adresse locale d'un côté,
/// domaine public de l'autre) : on compare les identifiants de serveur.
pub fn peer(source_url: &str, source_sid: &str, legacy_url: &str, known: &str) -> Peer {
    if same_server(legacy_url, source_url) {
        return Peer::Same;
    }
    match known.strip_prefix("sid:") {
        _ if known == PEER_OTHER => Peer::Other,
        Some(sid) if !sid.is_empty() && !source_sid.is_empty() => if sid == source_sid { Peer::Same } else { Peer::Other },
        _ => Peer::Unknown,
    }
}

/// Interroge le serveur de l'ancien réglage (clé d'API). None : injoignable ou réponse illisible.
pub async fn probe(http: &reqwest::Client, base: &str, key: &str) -> Option<String> {
    let r = http.get(format!("{}/api/me/features", base.trim_end_matches('/'))).header("X-Api-Key", key).header("Accept", "application/json").timeout(Duration::from_secs(8)).send().await.ok()?;
    match r.status().as_u16() {
        200 => {
            let v: Value = r.json().await.ok()?;
            let sid = v["server"]["sid"].as_str().unwrap_or("");
            (!sid.is_empty()).then(|| format!("sid:{sid}"))
        }
        401 | 403 | 404 | 405 => Some(PEER_OTHER.into()),
        _ => None,
    }
}

/// Fonctions à couper d'office sur une source, d'après l'ancien réglage « Service musical » quand
/// il était branché sur le même serveur : ce qui y était coupé le reste. Sinon, tout est actif.
pub fn adopted_off(legacy: &Cfg, plugged: bool, source_url: &str) -> Vec<String> {
    if !plugged || !same_server(&legacy.url, source_url) {
        return Vec::new();
    }
    let mut off = Vec::new();
    if !legacy.enabled {
        off.push("plays".to_string());
    }
    if !legacy.daily {
        off.extend(["daily".to_string(), "weekly".to_string()]);
    }
    if !legacy.acquire {
        off.push("acquire".to_string());
    }
    off
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Cached {
    etag: String,
    feats: Feats,
}

pub struct Greg {
    dir: PathBuf,
    cache: Mutex<HashMap<String, Cached>>,
    /// Sources déjà interrogées depuis le lancement.
    seen: Mutex<HashSet<String>>,
}

impl Greg {
    pub fn new(dir: PathBuf) -> Self {
        let cache = std::fs::read(dir.join("greg-features.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { dir, cache: Mutex::new(cache), seen: Default::default() }
    }
    fn save(&self) {
        let data = serde_json::to_vec_pretty(&*self.cache.lock().unwrap()).unwrap_or_default();
        let _ = std::fs::create_dir_all(&self.dir);
        let _ = std::fs::write(self.dir.join("greg-features.json"), data);
    }
    pub fn feats(&self, id: &str) -> Option<Feats> {
        self.cache.lock().unwrap().get(id).map(|c| c.feats.clone())
    }
    /// Source retirée : plus rien n'en reste.
    pub fn forget(&self, id: &str) {
        self.seen.lock().unwrap().remove(id);
        if self.cache.lock().unwrap().remove(id).is_some() {
            self.save();
        }
    }
}

pub enum Fetched {
    Fresh(Feats, String),
    /// 304 : rien n'a changé depuis l'ETag gardé.
    Same,
    /// Serveur plus ancien (route absente, ou clé d'appareil refusée sur `/api`).
    Unsupported,
}

pub async fn fetch(http: &reqwest::Client, base: &str, key: &str, etag: &str) -> Result<Fetched, String> {
    let mut rb = http.get(format!("{}/api/me/features", base.trim_end_matches('/'))).bearer_auth(key).header("Accept", "application/json").timeout(Duration::from_secs(8));
    if !etag.is_empty() {
        rb = rb.header("If-None-Match", etag);
    }
    let r = rb.send().await.map_err(|e| format!("gregoarr injoignable : {}", e.without_url()))?;
    match r.status().as_u16() {
        304 => Ok(Fetched::Same),
        200 => {
            let etag = r.headers().get("etag").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            let v: Value = r.json().await.map_err(|_| "Réponse de gregoarr illisible".to_string())?;
            Ok(parse(&v).map(|f| Fetched::Fresh(f, etag)).unwrap_or(Fetched::Unsupported))
        }
        // Jamais de révocation décidée ici : un serveur plus ancien répond aussi 401 ou 403 à une clé d'appareil.
        401 | 403 | 404 | 405 => Ok(Fetched::Unsupported),
        s => Err(format!("gregoarr a répondu {s}")),
    }
}

fn linkable(s: &SubCfg) -> bool {
    s.enabled && s.gregoarr && s.auth == "apikey"
}

/// Relit les fonctions des sources gregoarr (une fois par lancement, ou à la demande). Rend true
/// si quelque chose a changé.
pub async fn refresh(app: &App, greg: &Greg, gl: &Listens, force: bool) -> bool {
    let mut changed = false;
    for s in app.snapshot().sources.into_iter().filter(linkable) {
        if !force && greg.seen.lock().unwrap().contains(&s.id) {
            continue;
        }
        let Ok(key) = subsonic::secret_get(&s.id).await else { continue };
        // Réponse gardée par la 0.8.0, sans identifiant de serveur : on la redemande en entier.
        let etag = greg.cache.lock().unwrap().get(&s.id).filter(|c| !c.feats.sid.is_empty()).map(|c| c.etag.clone()).unwrap_or_default();
        match fetch(&app.http, &s.url, &key, &etag).await {
            Ok(Fetched::Fresh(feats, etag)) => {
                let was = greg.cache.lock().unwrap().insert(s.id.clone(), Cached { etag, feats: feats.clone() });
                changed |= was.map(|c| c.feats) != Some(feats);
                greg.save();
                if !s.adopted {
                    let off = adopted_off(&gl.cfg(), gl.plugged().await, &s.url);
                    let id = s.id.clone();
                    let _ = app.update(move |c| {
                        if let Some(x) = c.sources.iter_mut().find(|x| x.id == id) {
                            x.adopted = true;
                            for k in off {
                                if !x.off.contains(&k) {
                                    x.off.push(k);
                                }
                            }
                        }
                    });
                }
            }
            Ok(Fetched::Same) => {}
            Ok(Fetched::Unsupported) => {
                if greg.cache.lock().unwrap().remove(&s.id).is_some() {
                    changed = true;
                    greg.save();
                }
            }
            // Injoignable : ce qu'on savait reste valable.
            Err(_) => continue,
        }
        greg.seen.lock().unwrap().insert(s.id);
    }
    changed
}

/// Première source gregoarr active dont le serveur annonce ses fonctions.
fn first(app: &App, greg: &Greg) -> Option<(SubCfg, Feats)> {
    app.snapshot().sources.into_iter().filter(linkable).find_map(|s| greg.feats(&s.id).map(|f| (s, f)))
}

/// Service unique, s'il y en a un (sans appel au réseau).
pub(crate) async fn linked(app: &App, greg: &Greg) -> Option<Service> {
    let (s, f) = first(app, greg)?;
    let key = subsonic::secret_get(&s.id).await.ok()?;
    Some(service(&s, &f, key))
}

/// La source sert-elle à cette fonction ? Vrai pour une source qui n'annonce rien (serveur ancien,
/// ou autre logiciel) : seul un choix explicite coupe.
pub(crate) fn allows(s: &SubCfg, k: &str) -> bool {
    !s.off.iter().any(|o| o == k)
}

#[derive(Serialize)]
pub struct Switch {
    key: String,
    available: bool,
    on: bool,
    reason: String,
}

#[derive(Serialize)]
pub struct Linked {
    id: String,
    name: String,
    server: String,
    version: String,
    role: String,
    keep: bool,
    switches: Vec<Switch>,
}

/// Sources gregoarr « une seule connexion » et leurs interrupteurs, pour Réglages › Sources.
#[tauri::command]
pub async fn greg_features(refresh_now: Option<bool>, handle: AppHandle, app: State<'_, App>, greg: State<'_, Greg>, gl: State<'_, Listens>) -> Result<Vec<Linked>, String> {
    if refresh(&app, &greg, &gl, refresh_now.unwrap_or(false)).await {
        let _ = handle.emit("onde://greg", ());
    }
    Ok(app
        .snapshot()
        .sources
        .into_iter()
        .filter(linkable)
        .filter_map(|s| {
            let f = greg.feats(&s.id)?;
            let switches = SWITCHES.iter().map(|k| { let x = f.map.get(*k).cloned().unwrap_or_default(); Switch { key: k.to_string(), available: x.available, on: on(&s, &f, k), reason: x.reason } }).collect();
            Some(Linked { id: s.id, name: s.name, server: f.server, version: f.version, role: f.role, keep: f.keep, switches })
        })
        .collect())
}

/// Coupe ou rallume une fonction d'une source gregoarr.
#[tauri::command]
pub async fn greg_switch(id: String, key: String, on: bool, handle: AppHandle, app: State<'_, App>, gl: State<'_, Listens>) -> Result<(), String> {
    if !SWITCHES.contains(&key.as_str()) {
        return Err("Fonction inconnue.".into());
    }
    app.update(|c| {
        if let Some(s) = c.sources.iter_mut().find(|s| s.id == id) {
            s.off.retain(|k| *k != key);
            if !on {
                s.off.push(key.clone());
            }
        }
    })?;
    let _ = handle.emit("onde://greg", ());
    // Écoutes rallumées : celles restées en file partent tout de suite.
    gl.flush().await;
    Ok(())
}

/// Recherche dans l'interface web de gregoarr, titre prérempli (même adresse que sur iPhone).
pub fn search_page(base: &str, query: &str, kind: &str) -> Option<String> {
    let mut u = reqwest::Url::parse(&format!("{}/search", crate::listens::norm_url(base).trim_end_matches('/'))).ok().filter(|u| matches!(u.scheme(), "http" | "https"))?;
    let q = query.trim();
    if !q.is_empty() {
        u.query_pairs_mut().append_pair("q", q);
    }
    u.query_pairs_mut().append_pair("type", if kind == "movie" { "movie" } else { "tv" });
    Some(u.to_string())
}

/// Page du gregoarr lié où demander un film ou une série : la source connectée par clé d'appareil,
/// sinon l'ancien service musical. `open` : l'ouvre dans le navigateur. Rend false s'il n'y en a pas.
/// L'adresse vient des réglages, jamais de la page.
#[tauri::command]
pub async fn greg_request(query: String, kind: String, open: bool, handle: AppHandle, app: State<'_, App>, gl: State<'_, Listens>) -> Result<bool, String> {
    let base = app.snapshot().sources.into_iter().find(|s| s.gregoarr && s.auth == "apikey").map(|s| s.url).or_else(|| {
        let c = gl.cfg();
        (matches!(c.kind.as_str(), "" | "gregoarr") && !c.url.trim().is_empty()).then_some(c.url)
    });
    let Some(page) = base.and_then(|b| search_page(&b, &query, &kind)) else { return Ok(false) };
    if open {
        use tauri_plugin_opener::OpenerExt;
        handle.opener().open_url(page, None::<&str>).map_err(|e| e.to_string())?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ancien_reglage_meme_serveur_ou_autre() {
        let p = |leg: &str, known: &str| peer("https://musique.example", "s-1", leg, known);
        assert_eq!(p("http://musique.example/", ""), Peer::Same);
        // Adresse locale et domaine public du même gregoarr : l'identifiant tranche.
        assert_eq!(p("http://192.0.2.10:9797", "sid:s-1"), Peer::Same);
        assert_eq!(p("http://192.0.2.10:9797", "sid:s-2"), Peer::Other);
        assert_eq!(p("http://192.0.2.10:9797", PEER_OTHER), Peer::Other);
        // Pas encore joint, ou identifiant manquant d'un côté : on ne sait pas.
        assert_eq!(p("http://192.0.2.10:9797", ""), Peer::Unknown);
        assert_eq!(p("http://192.0.2.10:9797", "sid:"), Peer::Unknown);
        assert_eq!(peer("https://musique.example", "", "http://192.0.2.10:9797", "sid:s-1"), Peer::Unknown);
    }

    #[test]
    fn page_de_demande() {
        assert_eq!(search_page("https://g.example/", " Dune ", "movie").as_deref(), Some("https://g.example/search?q=Dune&type=movie"));
        assert_eq!(search_page("g.example:8080", "", "show").as_deref(), Some("http://g.example:8080/search?type=tv"));
        assert_eq!(search_page("https://g.example", "a&b c", "show").as_deref(), Some("https://g.example/search?q=a%26b+c&type=tv"));
        assert_eq!(search_page("file:///c:/x", "x", "movie"), None);
        assert_eq!(search_page("", "x", "movie"), None);
    }

    fn body() -> Value {
        json!({ "api": 1, "auth": "device", "server": { "sid": "s1", "name": "Salon", "version": "0.65.0" },
            "account": { "id": 1, "username": "factice", "role": "admin", "permissions": ["music", "video"] },
            "features": {
                "music.library": { "available": true, "routes": { "subsonic": "GET /rest" } },
                "music.recommendations": { "available": true, "options": { "daily": true, "weekly": false }, "routes": {} },
                "music.keep": { "available": true },
                "music.requests": { "available": false, "reason": "permission", "permission": "music" },
                "music.plays": { "available": true },
                "video": { "available": true },
                "requests": { "available": true },
                "fonction.future": { "available": true }
            } })
    }
    fn src(off: &[&str]) -> SubCfg {
        SubCfg { id: "ss-1".into(), url: "https://g.example/".into(), auth: "apikey".into(), gregoarr: true, off: off.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn lit_les_fonctions_annoncees() {
        let f = parse(&body()).unwrap();
        assert_eq!((f.server.as_str(), f.version.as_str(), f.role.as_str()), ("Salon", "0.65.0", "admin"));
        assert!(f.has("library") && f.has("video") && f.has("plays") && f.has("daily") && f.has("requests") && f.keep);
        // Playlist arrêtée dans les réglages du serveur, permission manquante : indisponibles, avec la raison.
        assert_eq!(f.map["weekly"], Feat { available: false, reason: "disabled".into() });
        assert_eq!(f.map["acquire"], Feat { available: false, reason: "permission".into() });
        // Un serveur plus ancien, ou une autre réponse : rien.
        assert!(parse(&json!({ "error": "not found" })).is_none());
        assert!(parse(&json!({ "features": [] })).is_none());
    }

    #[test]
    fn compte_non_admin() {
        let mut b = body();
        for k in ["music.recommendations", "music.keep", "music.plays"] {
            b["features"][k] = json!({ "available": false, "reason": "owner_only" });
        }
        let f = parse(&b).unwrap();
        let s = service(&src(&[]), &f, "cle-factice".into());
        assert!(!s.plays && !s.daily && !s.weekly && !s.keep && s.bearer);
        assert_eq!(f.map["daily"].reason, "owner_only");
    }

    #[test]
    fn service_unique_et_interrupteurs() {
        let f = parse(&body()).unwrap();
        let s = service(&src(&[]), &f, "cle-factice".into());
        assert_eq!((s.url.as_str(), s.key.as_str(), s.source.as_str()), ("https://g.example", "cle-factice", "ss-1"));
        assert!(s.bearer && s.plays && s.daily && !s.weekly && !s.acquire && s.keep);
        // Chaque fonction se coupe seule.
        let s = service(&src(&["plays"]), &f, "k".into());
        assert!(!s.plays && s.daily);
        let s = service(&src(&["daily"]), &f, "k".into());
        assert!(s.plays && !s.daily);
        assert!(allows(&src(&[]), "video") && !allows(&src(&["video"]), "video"));
    }

    #[test]
    fn meme_serveur() {
        assert!(same_server("https://g.example", "https://G.example/"));
        assert!(same_server("g.example:9797", "http://g.example:9797/api/music/plays"));
        assert!(same_server("http://g.example", "https://g.example"));
        assert!(!same_server("https://g.example", "https://autre.example"));
        assert!(!same_server("http://g.example:9797", "http://g.example:9798"));
        assert!(!same_server("", "https://g.example"));
    }

    #[test]
    fn reprend_les_choix_de_l_ancien_reglage() {
        let legacy = |enabled, daily, acquire| Cfg { url: "https://g.example".into(), enabled, daily, acquire, ..Default::default() };
        // Tout était actif : rien n'est coupé.
        assert!(adopted_off(&legacy(true, true, true), true, "https://g.example").is_empty());
        // Ce qui était coupé le reste.
        assert_eq!(adopted_off(&legacy(false, true, true), true, "https://g.example"), ["plays"]);
        assert_eq!(adopted_off(&legacy(true, false, false), true, "https://g.example"), ["daily", "weekly", "acquire"]);
        // Ancien réglage non branché, ou sur un autre serveur : la source active tout.
        assert!(adopted_off(&legacy(false, false, false), false, "https://g.example").is_empty());
        assert!(adopted_off(&legacy(false, false, false), true, "https://autre.example").is_empty());
    }

    #[test]
    fn le_fichier_garde_ni_cle_ni_compte() {
        let dir = std::env::temp_dir().join(format!("larsen-greg-{}", uuid::Uuid::new_v4()));
        let g = Greg::new(dir.clone());
        g.cache.lock().unwrap().insert("ss-1".into(), Cached { etag: "e1".into(), feats: parse(&body()).unwrap() });
        g.save();
        let txt = std::fs::read_to_string(dir.join("greg-features.json")).unwrap();
        assert!(!txt.contains("factice") && txt.contains("e1"));
        // Relu au lancement suivant, oublié quand la source est retirée.
        let g = Greg::new(dir.clone());
        assert!(g.feats("ss-1").unwrap().has("video"));
        g.forget("ss-1");
        assert!(Greg::new(dir.clone()).feats("ss-1").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
