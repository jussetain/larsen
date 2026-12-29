//! Sources de recommandations ajoutées à la main (« Pour vous » à l'Accueil). Même format et mêmes
//! règles que l'app de bureau (docs/recommandations.md) :
//! - `listenbrainz` : playlists « created for » de la personne (Weekly Jams…), jeton facultatif,
//!   une requête par seconde au plus ;
//! - `url` : adresse qui renvoie du JSPF (ou le format natif de gregoarr), en-tête
//!   d'authentification facultatif ; « Garder » vers la même origine seulement.
//!
//! Le jeton ou la valeur d'en-tête est dans le trousseau. Les Découvertes de gregoarr sont à part
//! (daily.rs).

use crate::daily::{hint, Hint};
use crate::greg::Side;
use crate::imports::{ext, jspf_items, val_str, val_strs, val_u64, LARSEN_NS};
use crate::model::{DailyTrack, RecoList, RecoResult, RecoSource};
use crate::{daily, on_rt, CoreError, Inner, LarsenCore, Res};
use futures::stream::{self, StreamExt};
use reqwest::Url;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const LB_API: &str = "https://api.listenbrainz.org";
/// Playlists ListenBrainz retenues (la plus récente de chaque famille).
const LB_MAX: usize = 4;
/// ListenBrainz demande au plus une requête par seconde et un client identifiable.
const LB_GAP: Duration = Duration::from_millis(1100);
const USER_AGENT: &str = concat!("Larsen/", env!("CARGO_PKG_VERSION"), " ( https://github.com/jussetain/larsen )");
const LB_NS: &str = "https://musicbrainz.org/doc/jspf#playlist";
/// Source interne : le second gregoarr de `reco_service`.
const SERVICE: &str = "service";
const TIMEOUT: Duration = Duration::from_secs(20);
const PARALLEL: usize = 8;

#[derive(Default)]
pub struct State {
    /// Playlists ListenBrainz déjà lues (elles ne changent pas) : mbid → réponse.
    lb: Mutex<HashMap<String, Value>>,
    /// Adresse de « Garder » : (playlist, position) → (source, adresse).
    keep: Mutex<HashMap<(String, u32), (String, String)>>,
}

fn key(id: &str) -> String {
    format!("reco.{id}")
}

/// Playlist lue chez une source, titres pas encore cherchés.
struct Raw {
    list: RecoList,
    hints: Vec<Hint>,
    keep: Vec<Option<String>>,
}

/// Adresse de « Garder » : même origine que la source seulement (on y envoie son en-tête).
fn keep_target(base: &str, raw: &str) -> Option<String> {
    if raw.trim().is_empty() {
        return None;
    }
    let b = Url::parse(base).ok()?;
    let u = b.join(raw.trim()).ok()?;
    (u.scheme() == b.scheme() && u.host_str() == b.host_str() && u.port_or_known_default() == b.port_or_known_default()).then(|| u.to_string())
}

/// Texte brut d'une description en HTML.
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => {
                tag = false;
                out.push(' ');
            }
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    crate::imports::unescape_xml(&out).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn https(s: String) -> Option<String> {
    s.starts_with("https://").then_some(s)
}

/// Identifiant d'une playlist : dernier segment d'une adresse …/playlist/<id>, sinon tel quel.
fn playlist_id(p: &Value) -> String {
    let id = val_strs(&p["identifier"]).into_iter().next().unwrap_or_default();
    match id.trim_end_matches('/').rsplit_once("/playlist/") {
        Some((_, tail)) if !tail.is_empty() => tail.to_string(),
        _ => id,
    }
}

fn jspf(v: &Value, src: &RecoSource) -> Raw {
    let p = v.get("playlist").filter(|p| p.is_object()).unwrap_or(v);
    let lx = ext(p, LARSEN_NS);
    let one;
    let items: &[Value] = match &p["track"] {
        Value::Array(a) => a,
        t @ Value::Object(_) => {
            one = [t.clone()];
            &one
        }
        _ => &[],
    };
    let mut raw = Raw { list: RecoList { title: val_str(&p["title"]), annotation: plain(&val_str(&p["annotation"])), image: https(val_str(&p["image"])), available_at: val_str(&lx["availableAt"]), seeds: val_strs(&lx["seeds"]), ..Default::default() }, hints: vec![], keep: vec![] };
    let mut rows: Vec<(DailyTrack, Hint, Option<String>)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let title = val_str(&t["title"]);
            if title.is_empty() {
                return None;
            }
            let x = ext(t, LARSEN_NS);
            let pos = val_u64(&x["position"]);
            let plex = &x["plex"];
            let track = DailyTrack {
                position: if pos > 0 { pos.min(u32::MAX as u64) as u32 } else { i as u32 + 1 },
                title,
                artist: val_str(&t["creator"]),
                album: val_str(&t["album"]),
                duration: ((val_u64(&t["duration"]) + 500) / 1000) as u32,
                cover: https(val_str(&t["image"])),
                because: val_str(&x["because"]),
                kept: x["kept"].as_bool().unwrap_or(false),
                server_name: val_str(&plex["serverName"]),
                owned: plex["owned"].as_bool().unwrap_or(false),
                track: None,
            };
            Some((track, hint(&val_str(&plex["server"]), &val_str(&plex["ratingKey"])), keep_target(&src.url, &val_str(&x["keepUrl"]))))
        })
        .collect();
    rows.sort_by_key(|r| r.0.position);
    let mut seen = HashSet::new();
    for (t, h, k) in rows.into_iter().filter(|r| seen.insert(r.0.position)) {
        raw.list.tracks.push(t);
        raw.hints.push(h);
        raw.keep.push(k);
    }
    raw.finish(&playlist_id(p), src)
}

/// Format natif de gregoarr, servi par une adresse libre : sans « Garder ».
fn native(v: &Value, src: &RecoSource) -> Option<Raw> {
    let (p, places) = daily::parse(v)?;
    let hints = places.into_iter().map(|x| x.0).collect();
    let keep = vec![None; p.tracks.len()];
    Some(Raw { list: RecoList { title: p.title, available_at: p.available_at, seeds: p.seeds, tracks: p.tracks, ..Default::default() }, hints, keep }.finish(&p.id.to_string(), src))
}

impl Raw {
    fn finish(mut self, id: &str, src: &RecoSource) -> Raw {
        let id = if id.is_empty() { format!("{}|{}", self.list.title, self.list.tracks.len()) } else { id.to_string() };
        self.list.uid = format!("{}:{id}", src.id);
        self.list.source_name = src.name.clone();
        if self.list.title.is_empty() {
            self.list.title = src.name.clone();
        }
        self.list.can_keep = self.keep.iter().any(Option::is_some);
        self
    }
}

fn read(v: &Value, src: &RecoSource) -> Result<Vec<Raw>, String> {
    if v["tracks"].is_array() && v.get("playlist").is_none() {
        return Ok(native(v, src).into_iter().collect());
    }
    Ok(jspf_items(v)?.into_iter().map(|p| jspf(p, src)).collect())
}

/// Playlists « created for » à lire : la plus récente de chaque famille.
fn lb_pick(listing: &Value) -> Vec<String> {
    let mut seen = HashSet::new();
    jspf_items(listing)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| {
            let p = v.get("playlist").unwrap_or(v);
            let id = playlist_id(p);
            let family = val_str(&ext(p, LB_NS)["additional_metadata"]["algorithm_metadata"]["source_patch"]);
            let family = if family.is_empty() { val_str(&p["title"]) } else { family };
            let ok = id.len() == 36 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
            (ok && seen.insert(family)).then_some(id)
        })
        .take(LB_MAX)
        .collect()
}

/// Vérifie et complète une source saisie.
fn validate(mut s: RecoSource) -> Result<RecoSource, String> {
    s.name = s.name.trim().chars().take(60).collect();
    s.has_secret = false;
    if s.kind == "listenbrainz" {
        s.user = s.user.trim().trim_start_matches('@').to_string();
        if s.user.is_empty() || s.user.len() > 64 || s.user.contains('/') {
            return Err("Saisissez votre nom d'utilisateur ListenBrainz.".into());
        }
        (s.url, s.header) = Default::default();
        if s.name.is_empty() {
            s.name = "ListenBrainz".into();
        }
    } else if s.kind == "url" {
        let u = Url::parse(s.url.trim()).ok().filter(|u| matches!(u.scheme(), "http" | "https")).ok_or("Adresse invalide (http:// ou https://).")?;
        s.header = s.header.trim().to_string();
        if !s.header.is_empty() && reqwest::header::HeaderName::from_bytes(s.header.as_bytes()).is_err() {
            return Err("Nom d'en-tête invalide.".into());
        }
        if s.name.is_empty() {
            s.name = u.host_str().unwrap_or("Recommandations").to_string();
        }
        (s.url, s.user) = (u.to_string(), String::new());
    } else {
        return Err("Type de source inconnu.".into());
    }
    Ok(s)
}

fn refused(who: &str, status: u16) -> String {
    match status {
        401 | 403 => format!("{who} refuse l'accès : vérifiez le jeton ou l'en-tête."),
        404 => format!("{who} : introuvable à cette adresse."),
        429 => format!("{who} : trop de requêtes, réessayez plus tard."),
        s => format!("{who} a répondu {s}."),
    }
}

#[uniffi::export]
impl LarsenCore {
    pub fn reco_sources(&self) -> Vec<RecoSource> {
        let i = &self.inner;
        i.cfg().reco.into_iter().map(|s| RecoSource { has_secret: i.secrets.get(&key(&s.id)).is_some(), ..s }).collect()
    }

    /// Ajoute (id vide) ou modifie une source, après l'avoir lue une fois. `secret` : absent, il ne
    /// change pas ; vide, il est effacé. Rend le nombre de playlists trouvées.
    pub async fn reco_save(&self, source: RecoSource, secret: Option<String>) -> Res<u32> {
        let i = self.inner.clone();
        on_rt(async move {
            let mut s = validate(source)?;
            let secret = secret.map(|x| x.trim().to_string());
            let used = secret.clone().or_else(|| i.secrets.get(&key(&s.id))).filter(|x| !x.is_empty());
            let found = i.reco_fetch(&s, used, LB_API).await?.len() as u32;
            if s.id.is_empty() {
                s.id = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
            }
            match secret.as_deref() {
                Some("") => i.secrets.delete(&key(&s.id)),
                Some(v) => i.secrets.set(&key(&s.id), v)?,
                None => {}
            }
            i.update(|c| match c.reco.iter_mut().find(|o| o.id == s.id) {
                Some(o) => *o = s,
                None => c.reco.push(s),
            });
            Ok(found)
        })
        .await
    }

    pub fn reco_enable(&self, id: String, enabled: bool) {
        self.inner.update(|c| c.reco.iter_mut().filter(|s| s.id == id).for_each(|s| s.enabled = enabled));
    }

    pub fn reco_remove(&self, id: String) {
        self.inner.secrets.delete(&key(&id));
        self.inner.update(|c| c.reco.retain(|s| s.id != id));
    }

    /// Playlists des sources actives, titres cherchés dans les bibliothèques. Une source en panne
    /// n'empêche pas les autres.
    pub async fn reco_playlists(&self) -> RecoResult {
        let i = self.inner.clone();
        on_rt(async move { Ok(i.reco_all(LB_API).await) }).await.unwrap_or_default()
    }

    /// Garde (ou non) un titre, chez une source qui le permet.
    pub async fn reco_keep(&self, uid: String, position: u32, kept: bool) -> Res<()> {
        let i = self.inner.clone();
        on_rt(async move {
            let (id, url) = i.reco.keep.lock().unwrap().get(&(uid, position)).cloned().ok_or("Cette source ne permet pas de garder ce titre.")?;
            if id == SERVICE {
                let s = i.service(Side::Legacy)?.ok_or("Ce service est coupé.")?;
                return Ok(daily::put_kept(&s, i.http.put(url), kept).await?);
            }
            let s = i.cfg().reco.into_iter().find(|s| s.id == id && s.enabled).ok_or("Cette source est coupée.")?;
            let mut r = i.http.put(url).json(&json!({ "kept": kept })).timeout(TIMEOUT);
            if let Some(v) = i.secrets.get(&key(&id)).filter(|_| !s.header.is_empty()) {
                r = r.header(&s.header, v);
            }
            let r = r.send().await.map_err(|e| format!("{} injoignable : {}", s.name, e.without_url()))?;
            if r.status().is_success() { Ok(()) } else { Err(CoreError::msg(refused(&s.name, r.status().as_u16()))) }
        })
        .await
    }
}

impl Inner {
    async fn reco_get(&self, r: reqwest::RequestBuilder, who: &str) -> Result<Option<Value>, String> {
        let r = r.timeout(TIMEOUT).send().await.map_err(|e| format!("{who} injoignable : {}", e.without_url()))?;
        let status = r.status();
        if !status.is_success() {
            return Err(refused(who, status.as_u16()));
        }
        let b = r.bytes().await.map_err(|e| format!("{who} : réponse coupée : {}", e.without_url()))?;
        if b.iter().all(u8::is_ascii_whitespace) {
            return Ok(None);
        }
        serde_json::from_slice(&b).map(Some).map_err(|_| format!("{who} : réponse illisible (JSPF attendu)."))
    }

    async fn reco_fetch(&self, s: &RecoSource, secret: Option<String>, lb: &str) -> Result<Vec<Raw>, String> {
        let mut out = if s.kind == "listenbrainz" {
            self.reco_lb(s, secret, lb).await?
        } else {
            let mut r = self.http.get(&s.url).header("Accept", "application/json, application/jspf+json");
            if let Some(v) = secret.filter(|_| !s.header.is_empty()) {
                r = r.header(&s.header, v);
            }
            match self.reco_get(r, &s.name).await? {
                Some(v) => read(&v, s).map_err(|e| format!("{} : {e}", s.name))?,
                None => Vec::new(),
            }
        };
        let now = crate::now() as i64;
        out.retain(|r| !r.list.tracks.is_empty() && (r.list.available_at.is_empty() || larsen_index::iso_secs(&r.list.available_at) <= now));
        Ok(out)
    }

    async fn reco_lb(&self, s: &RecoSource, token: Option<String>, lb: &str) -> Result<Vec<Raw>, String> {
        let ask = |path: &[&str], query: Option<&str>| {
            let mut u = Url::parse(lb).map_err(|e| e.to_string())?;
            u.path_segments_mut().map_err(|_| "Adresse invalide.")?.pop_if_empty().extend(path);
            u.set_query(query);
            let r = self.http.get(u).header("User-Agent", USER_AGENT).header("Accept", "application/json");
            Ok::<_, String>(match &token {
                Some(t) => r.header("Authorization", format!("Token {t}")),
                None => r,
            })
        };
        let listing = self.reco_get(ask(&["1", "user", &s.user, "playlists", "createdfor"], Some("count=25"))?, "ListenBrainz").await?.unwrap_or(Value::Null);
        let (mut out, mut failed) = (Vec::new(), None);
        for id in lb_pick(&listing) {
            let kept = self.reco.lb.lock().unwrap().get(&id).cloned();
            let v = match kept {
                Some(v) => v,
                None => {
                    tokio::time::sleep(LB_GAP).await;
                    match self.reco_get(ask(&["1", "playlist", &id], None)?, "ListenBrainz").await {
                        Ok(Some(v)) => {
                            self.reco.lb.lock().unwrap().insert(id, v.clone());
                            v
                        }
                        Ok(None) => continue,
                        // Trop de requêtes ou panne : le reste viendra au prochain chargement.
                        Err(e) => {
                            failed = Some(e);
                            break;
                        }
                    }
                }
            };
            out.extend(read(&v, s)?);
        }
        match failed {
            Some(e) if out.is_empty() => Err(e),
            _ => Ok(out),
        }
    }

    /// Découvertes de l'ancien « Service musical », quand la source gregoarr (un autre serveur) a
    /// déjà les siennes à l'Accueil.
    async fn reco_service(&self, src: &RecoSource) -> Result<Vec<Raw>, String> {
        let Some(s) = self.service(Side::Legacy).map_err(|e| e.to_string())? else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for k in self.extra_discoveries() {
            let weekly = k == "weekly";
            let Some(mut v) = daily::read(&self.http, &s, weekly).await? else { continue };
            if weekly && crate::util::opt(&v, "title").is_none() {
                v["title"] = "Découvertes de la semaine".into();
            }
            let base = format!("{}/api/music/playlists/{}/tracks", s.url, v["id"]);
            out.extend(native(&v, src).filter(|r| !r.list.tracks.is_empty()).map(|mut r| {
                r.keep = r.list.tracks.iter().map(|t| Some(format!("{base}/{}", t.position))).collect();
                r.list.can_keep = true;
                r
            }));
        }
        Ok(out)
    }

    async fn reco_all(self: &Arc<Self>, lb: &str) -> RecoResult {
        let mut sources: Vec<RecoSource> = self.cfg().reco.into_iter().filter(|s| s.enabled).collect();
        if !self.extra_discoveries().is_empty() {
            let url = self.cfg().listens.url;
            let name = Url::parse(&url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_else(|| "Service musical".into());
            sources.insert(0, RecoSource { id: SERVICE.into(), kind: SERVICE.into(), name, enabled: true, url, ..Default::default() });
        }
        let read = futures::future::join_all(sources.iter().map(|s| async move {
            if s.kind == SERVICE { self.reco_service(s).await } else { self.reco_fetch(s, self.secrets.get(&key(&s.id)), lb).await }
        }))
        .await;
        let libs: Arc<Vec<String>> = Arc::new(self.libraries().into_iter().map(|l| l.id).collect());
        let mut out = RecoResult::default();
        let mut keep = HashMap::new();
        for (s, r) in sources.iter().zip(read) {
            let raws = match r {
                Ok(r) => r,
                Err(e) => {
                    out.errors.insert(s.id.clone(), e);
                    continue;
                }
            };
            for raw in raws {
                let mut list = raw.list;
                for (t, k) in list.tracks.iter().zip(raw.keep) {
                    if let Some(u) = k {
                        keep.insert((list.uid.clone(), t.position), (s.id.clone(), u));
                    }
                }
                let jobs = list.tracks.clone().into_iter().zip(raw.hints).map(|(d, h)| {
                    let (i, libs) = (self.clone(), libs.clone());
                    async move { i.resolve(&d.title, &d.artist, h, &libs).await }
                });
                let found: Vec<_> = stream::iter(jobs).buffered(PARALLEL).collect().await;
                for (d, t) in list.tracks.iter_mut().zip(found) {
                    d.track = t;
                }
                out.lists.push(list);
            }
        }
        *self.reco.keep.lock().unwrap() = keep;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(kind: &str, url: &str) -> RecoSource {
        RecoSource { id: "s1".into(), kind: kind.into(), name: "Test".into(), enabled: true, url: url.into(), user: "alice".into(), ..Default::default() }
    }

    /// Faux serveur : (adresse demandée + en-têtes, en minuscules) → (état, corps).
    fn serve(f: impl Fn(&str) -> (u16, String) + Send + 'static) -> String {
        use std::io::{Read, Write};
        let s = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", s.local_addr().unwrap());
        std::thread::spawn(move || {
            for c in s.incoming() {
                let mut c = c.unwrap();
                let mut b = [0u8; 8192];
                let n = c.read(&mut b).unwrap_or(0);
                let (st, body) = f(&String::from_utf8_lossy(&b[..n]).to_lowercase());
                let _ = write!(c, "HTTP/1.1 {st} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        url
    }

    fn core() -> Arc<LarsenCore> {
        let dir = std::env::temp_dir().join(format!("larsen-core-test-reco-{}", uuid::Uuid::new_v4().simple()));
        LarsenCore::new(dir.to_string_lossy().into(), Arc::new(crate::store::tests::MemStore::default()))
    }

    #[test]
    fn meme_origine() {
        let k = |raw| keep_target("https://reco.example/a/list.json", raw);
        assert_eq!(k("/keep/1").as_deref(), Some("https://reco.example/keep/1"));
        assert_eq!(k("https://ailleurs.example/keep"), None);
        assert_eq!(k("http://reco.example/keep"), None);
        assert_eq!(k(""), None);
    }

    #[test]
    fn saisie() {
        assert!(validate(src("autre", "")).is_err());
        assert!(validate(src("url", "ftp://x")).is_err());
        assert!(validate(RecoSource { header: "pas bon".into(), ..src("url", "https://x.example") }).is_err());
        assert!(validate(RecoSource { user: "a/b".into(), ..src("listenbrainz", "") }).is_err());
        let s = validate(RecoSource { user: " @alice ".into(), name: String::new(), ..src("listenbrainz", "") }).unwrap();
        assert_eq!((s.user.as_str(), s.name.as_str()), ("alice", "ListenBrainz"));
    }

    #[test]
    fn adresse_libre() {
        let doc = r#"{"playlist":{"title":"Mix","identifier":"https://reco.example/playlist/7","annotation":"<p>A &amp; b</p>","track":[
            {"title":"Un","creator":"A","duration":61000,"extension":{"https://github.com/jussetain/larsen/jspf":{"keepUrl":"/keep/7/1","because":"X"}}},
            {"title":"Deux","creator":"B","extension":{"https://github.com/jussetain/larsen/jspf":[{"keepUrl":"https://ailleurs.example/k"}]}},{"creator":"sans titre"}]}}"#;
        let base = serve(move |q| match q {
            q if !q.contains("x-cle: k3y") => (401, String::new()),
            q if q.starts_with("put /keep/7/1") && q.contains(r#""kept":true"#) => (200, String::new()),
            q if q.starts_with("get /vide") => (204, String::new()),
            q if q.starts_with("get /plus-tard") => (200, r#"{"playlist":{"title":"Demain","track":[{"title":"T"}],"extension":{"https://github.com/jussetain/larsen/jspf":{"availableAt":"2999-01-01T00:00:00Z"}}}}"#.into()),
            q if q.starts_with("get /natif") => (200, r#"{"id":3,"title":"Jour","tracks":[{"position":1,"title":"N"}]}"#.into()),
            _ => (200, doc.into()),
        });
        let c = core();
        let rt = crate::runtime();
        let s = RecoSource { id: String::new(), header: "X-Cle".into(), ..src("url", &format!("{base}/liste")) };
        assert!(rt.block_on(c.reco_save(s.clone(), None)).is_err(), "sans l'en-tête : refusé, rien n'est ajouté");
        assert!(c.reco_sources().is_empty());
        assert_eq!(rt.block_on(c.reco_save(s, Some("k3y".into()))).unwrap(), 1);
        let saved = c.reco_sources().remove(0);
        assert!(saved.has_secret);
        let r = rt.block_on(c.reco_playlists());
        let l = &r.lists[0];
        assert_eq!((l.uid.clone(), l.title.as_str(), l.annotation.as_str(), l.can_keep), (format!("{}:7", saved.id), "Mix", "A & b", true));
        assert_eq!(l.tracks.iter().map(|t| (t.position, t.duration)).collect::<Vec<_>>(), [(1, 61), (2, 0)]);
        rt.block_on(c.reco_keep(l.uid.clone(), 1, true)).unwrap();
        assert!(rt.block_on(c.reco_keep(l.uid.clone(), 2, true)).is_err(), "autre origine : jamais appelée");
        for (path, n) in [("vide", 0), ("plus-tard", 0), ("natif", 1)] {
            assert_eq!(rt.block_on(c.reco_save(RecoSource { url: format!("{base}/{path}"), ..saved.clone() }, None)).unwrap(), n, "{path}");
        }
        assert_eq!(c.reco_sources().len(), 1, "modifiée, pas dupliquée");
        c.reco_enable(saved.id.clone(), false);
        assert_eq!(rt.block_on(c.reco_playlists()), RecoResult::default(), "source coupée : aucun appel");
        c.reco_remove(saved.id.clone());
        assert!(c.inner.secrets.get(&key(&saved.id)).is_none() && c.reco_sources().is_empty());
    }

    #[test]
    fn listenbrainz() {
        let id = |n: u32| format!("0000000{n}-0000-4000-8000-000000000000");
        let one = |n: u32, family: &str| json!({"playlist": {"title": format!("P{n}"), "identifier": format!("https://listenbrainz.org/playlist/{}", id(n)),
            "extension": {LB_NS: {"additional_metadata": {"algorithm_metadata": {"source_patch": family}}}}}});
        let list = json!({"playlists": [one(1, "weekly-jams"), one(2, "weekly-jams"), one(3, "weekly-exploration")]});
        assert_eq!(lb_pick(&list), [id(1), id(3)], "la plus récente de chaque famille");
        let base = serve(move |q| match q {
            q if !q.contains("authorization: token jeton") => (401, String::new()),
            q if q.starts_with("get /1/user/alice/playlists/createdfor?count=25") => (200, list.to_string()),
            q if q.starts_with("get /1/playlist/00000001") => (200, r#"{"playlist":{"title":"Jams","identifier":"https://listenbrainz.org/playlist/x","track":[{"title":"T","creator":"A"}]}}"#.into()),
            _ => (429, String::new()),
        });
        let c = core();
        let rt = crate::runtime();
        let get = |t: &str| rt.block_on(c.inner.reco_fetch(&src("listenbrainz", ""), Some(t.into()), &base));
        assert!(get("faux").is_err());
        let l = get("jeton").unwrap();
        assert_eq!((l.len(), l[0].list.title.as_str()), (1, "Jams"), "la suivante est refusée (429) : la première reste");
        assert_eq!(c.inner.reco.lb.lock().unwrap().len(), 1);
    }
}
