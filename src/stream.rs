//! Proxy audio `plexstream://` : la page lit les flux Plex via ce protocole
//! (http://plexstream.localhost/… sous Windows) au lieu de l'URL du serveur.
//!
//! - le token Plex reste côté Rust (jamais dans les URL de la page) ;
//! - les réponses portent `Access-Control-Allow-Origin`, ce qui permet de
//!   brancher l'élément <audio> sur la Web Audio API (MediaElementSource) ;
//! - les requêtes HTTP Range sont relayées au serveur par morceaux bornés
//!   (CHUNK) : rien n'est mis en mémoire en entier pour la lecture directe,
//!   le moteur média de WebView2 redemande la suite au fur et à mesure.
//!
//! Routes (préfixées de « /{machineId} » pour un autre serveur que le serveur
//! maison — bibliothèque commune, voir multi.rs ; le jeton utilisé est alors
//! celui de ce serveur) :
//!   /part?key=/library/parts/…        fichier original (lecture directe)
//!   /transcode?rk=<ratingKey>&br=320   MP3 (64–320 kbit/s) via le transcodeur universel
//!     (le flux transcodé n'a pas de taille connue d'avance : il est récupéré
//!      en entier une fois, gardé dans un petit cache, puis servi par plages).

use crate::plex::{ServerInfo, PRODUCT};
use futures::future::{BoxFuture, FutureExt, Shared};
use reqwest::{header, Client, StatusCode};
use std::borrow::Cow;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::http::{Request, Response};

/// Taille maximale d'une réponse à une requête Range.
const CHUNK: u64 = 2 * 1024 * 1024;
/// Nombre de flux transcodés gardés en mémoire.
const TRANSCODE_CACHE: usize = 3;

type Body = Cow<'static, [u8]>;
type Transcode = Shared<BoxFuture<'static, Result<Arc<Vec<u8>>, String>>>;

fn cache() -> &'static Mutex<Vec<(String, Transcode)>> {
    static C: OnceLock<Mutex<Vec<(String, Transcode)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(Vec::new()))
}

/* Images déjà servies (pochettes, affiches) : WebView2 ne garde pas les réponses d'un protocole
   maison, donc sans cette mémoire chaque retour sur une page redemandait toutes ses images au
   serveur. Bornée en taille ; la plus anciennement servie sort la première. Une heure au plus. */
const IMG_CAP: usize = 32 * 1024 * 1024;
const IMG_MAX: usize = 1024 * 1024;
const IMG_TTL: Duration = Duration::from_secs(3600);

#[derive(Default)]
struct ImgCache {
    map: std::collections::HashMap<String, (Arc<Vec<u8>>, String, std::time::Instant, u64)>,
    bytes: usize,
    tick: u64,
}
impl ImgCache {
    fn get(&mut self, k: &str) -> Option<(Arc<Vec<u8>>, String)> {
        self.tick += 1;
        let tick = self.tick;
        if self.map.get(k).is_some_and(|e| e.2.elapsed() > IMG_TTL) {
            self.bytes -= self.map.remove(k).map_or(0, |e| e.0.len());
        }
        self.map.get_mut(k).map(|e| {
            e.3 = tick;
            (e.0.clone(), e.1.clone())
        })
    }
    fn put(&mut self, k: String, bytes: &[u8], ct: &str, cap: usize) {
        if bytes.is_empty() || bytes.len() > IMG_MAX.min(cap) {
            return;
        }
        self.tick += 1;
        if let Some(old) = self.map.insert(k, (Arc::new(bytes.to_vec()), ct.to_string(), std::time::Instant::now(), self.tick)) {
            self.bytes -= old.0.len();
        }
        self.bytes += bytes.len();
        while self.bytes > cap {
            let Some(oldest) = self.map.iter().min_by_key(|(_, e)| e.3).map(|(k, _)| k.clone()) else { break };
            self.bytes -= self.map.remove(&oldest).map_or(0, |e| e.0.len());
        }
    }
}
fn images() -> &'static Mutex<ImgCache> {
    static C: OnceLock<Mutex<ImgCache>> = OnceLock::new();
    C.get_or_init(Default::default)
}
fn image(bytes: &[u8], ct: &str, head: bool) -> Response<Body> {
    base(StatusCode::OK)
        .header("Content-Type", ct)
        .header("Cache-Control", "max-age=86400")
        .header("Content-Length", bytes.len().to_string())
        .body(Cow::Owned(if head { Vec::new() } else { bytes.to_vec() }))
        .unwrap()
}

fn base(status: StatusCode) -> tauri::http::response::Builder {
    Response::builder()
        .status(status.as_u16())
        .header("Access-Control-Allow-Origin", "*")
        .header("Access-Control-Allow-Headers", "Range")
        .header("Access-Control-Expose-Headers", "Content-Range, Content-Length, Accept-Ranges")
        .header("Cache-Control", "no-store")
}

fn fail(status: StatusCode, msg: impl Into<String>) -> Response<Body> {
    base(status)
        .header("Content-Type", "text/plain; charset=utf-8")
        .body(Cow::Owned(msg.into().into_bytes()))
        .unwrap()
}

/// `bytes=a-b` / `bytes=a-` / `bytes=-n` → (début, fin incluse optionnelle | suffixe)
enum Range {
    From(u64, Option<u64>),
    Suffix(u64),
}

fn parse_range(h: Option<&str>) -> Option<Range> {
    let spec = h?.trim().strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (a, b) = first.split_once('-')?;
    if a.is_empty() {
        return b.trim().parse().ok().map(Range::Suffix);
    }
    let start = a.trim().parse().ok()?;
    let end = if b.trim().is_empty() { None } else { b.trim().parse().ok() };
    Some(Range::From(start, end))
}

pub(crate) fn upstream(http: &Client, cid: &str, s: &ServerInfo, url: &str) -> reqwest::RequestBuilder {
    http.get(url)
        .header("X-Plex-Token", &s.token)
        .header("X-Plex-Client-Identifier", cid)
        .header("X-Plex-Product", PRODUCT)
        .header("X-Plex-Platform", "Chrome")
        .header("X-Plex-Device", "Windows")
}

/// Serveur demandé injoignable (bibliothèque commune : serveur d'un ami hors ligne).
pub fn unavailable(msg: String) -> Response<Body> {
    fail(StatusCode::SERVICE_UNAVAILABLE, msg)
}

pub async fn serve(
    http: Client,
    cid: String,
    server: Option<ServerInfo>,
    req: Request<Vec<u8>>,
) -> Response<Body> {
    if req.method() == "OPTIONS" {
        return base(StatusCode::NO_CONTENT).body(Cow::Borrowed(&[][..])).unwrap();
    }
    let Some(server) = server else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "Aucun serveur sélectionné.");
    };
    let url = match reqwest::Url::parse(&req.uri().to_string()) {
        Ok(u) => u,
        Err(e) => return fail(StatusCode::BAD_REQUEST, e.to_string()),
    };
    let param = |k: &str| url.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    let range = parse_range(req.headers().get("range").and_then(|v| v.to_str().ok()));
    let head = req.method() == "HEAD";

    match url.path().rsplit('/').next().unwrap_or("") {
        "part" => {
            let Some(key) = param("key").filter(|k| k.starts_with("/library/parts/") && !k.contains("..")) else {
                return fail(StatusCode::BAD_REQUEST, "Clé de fichier invalide.");
            };
            direct(&http, &cid, &server, &key, range, head).await
        }
        "transcode" => {
            let Some(rk) = param("rk").filter(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit())) else {
                return fail(StatusCode::BAD_REQUEST, "ratingKey invalide.");
            };
            // Débit MP3 demandé (réglage « qualité du flux ») : 320 par défaut.
            let br = param("br").and_then(|b| b.parse::<u32>().ok()).unwrap_or(320).clamp(64, 320);
            match transcoded(http, cid, server, rk, br).await {
                Ok(buf) => from_buffer(&buf, range, "audio/mpeg", head),
                Err(e) => fail(StatusCode::BAD_GATEWAY, e),
            }
        }
        // Image (pochette, affiche, photo) réduite par le serveur : le jeton part en en-tête,
        // jamais dans une adresse que la page voit.
        "img" => {
            let Some(src) = param("url").filter(|u| image_src_ok(u)) else {
                return fail(StatusCode::BAD_REQUEST, "Image invalide.");
            };
            let dim = |k: &str, d: u32| param(k).and_then(|v| v.parse::<u32>().ok()).unwrap_or(d).clamp(16, 2400);
            let (w, h) = (dim("w", 300), dim("h", 300));
            let ck = format!("{}|{w}x{h}|{src}", server.machine_id);
            if let Some((b, ct)) = images().lock().unwrap().get(&ck) {
                return image(&b, &ct, head);
            }
            let Ok(u) = reqwest::Url::parse_with_params(
                &format!("{}/photo/:/transcode", server.uri),
                [("width", w.to_string().as_str()), ("height", h.to_string().as_str()), ("minSize", "1"), ("upscale", "1"), ("url", src.as_str())],
            ) else {
                return fail(StatusCode::BAD_REQUEST, "Image invalide.");
            };
            let r = http
                .get(u)
                .header("X-Plex-Token", &server.token)
                .header("X-Plex-Client-Identifier", &cid)
                .header("X-Plex-Product", PRODUCT)
                .timeout(Duration::from_secs(30))
                .send()
                .await;
            match r {
                Ok(r) if r.status().is_success() => {
                    let ct = r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).filter(|c| c.starts_with("image/")).unwrap_or("image/jpeg").to_string();
                    match r.bytes().await {
                        Ok(b) => {
                            images().lock().unwrap().put(ck, &b, &ct, IMG_CAP);
                            image(&b, &ct, head)
                        }
                        Err(e) => fail(StatusCode::BAD_GATEWAY, e.without_url().to_string()),
                    }
                }
                Ok(r) => fail(StatusCode::NOT_FOUND, format!("Le serveur a répondu {}", r.status())),
                Err(e) => fail(StatusCode::BAD_GATEWAY, e.without_url().to_string()),
            }
        }
        _ => fail(StatusCode::NOT_FOUND, "Route inconnue."),
    }
}

/// Source d'image acceptée : un chemin du serveur, ou une adresse http(s) (photos des personnes).
pub(crate) fn image_src_ok(u: &str) -> bool {
    (u.starts_with('/') && !u.starts_with("//") && !u.contains("..")) || u.starts_with("https://") || u.starts_with("http://")
}

/// Adresse, pour la page, d'une image servie par `plexstream` (route « img »), sans jeton.
pub(crate) fn image_url(machine_id: &str, path: &str, w: u32, h: u32) -> String {
    if !image_src_ok(path) || machine_id.is_empty() {
        return String::new();
    }
    let base = if cfg!(any(windows, target_os = "android")) { "http://plexstream.localhost" } else { "plexstream://localhost" };
    reqwest::Url::parse_with_params(&format!("{base}/{machine_id}/img"), [("url", path), ("w", w.to_string().as_str()), ("h", h.to_string().as_str())])
        .map(String::from)
        .unwrap_or_default()
}

/// Lecture directe : relaie une plage bornée du fichier original.
async fn direct(
    http: &Client,
    cid: &str,
    s: &ServerInfo,
    key: &str,
    range: Option<Range>,
    head: bool,
) -> Response<Body> {
    relay(upstream(http, cid, s, &format!("{}{}", s.uri, key)), key, range, head, None, "Plex").await
}

/// Relaie une plage bornée (CHUNK) d'une requête GET amont, Plex ou Subsonic.
/// `keep` : clé de cache où garder le fichier entier si le serveur ignore Range.
async fn relay(rb: reqwest::RequestBuilder, key: &str, range: Option<Range>, head: bool, keep: Option<String>, who: &str) -> Response<Body> {
    let want = match range {
        None => "bytes=0-".to_string(),
        Some(Range::From(a, b)) => {
            let cap = a + CHUNK - 1;
            format!("bytes={a}-{}", b.map_or(cap, |b| b.min(cap)))
        }
        Some(Range::Suffix(n)) => format!("bytes=-{}", n.min(CHUNK)),
    };
    let r = match rb
        .header(header::RANGE, &want)
        .timeout(Duration::from_secs(30))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return fail(StatusCode::BAD_GATEWAY, format!("Serveur injoignable : {e}")),
    };
    let st = r.status();
    let ctype = r
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .filter(|t| !t.is_empty() && *t != "application/octet-stream")
        .map(str::to_string)
        .unwrap_or_else(|| guess_type(key).to_string());

    if st == StatusCode::PARTIAL_CONTENT {
        let crange = r.headers().get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).map(str::to_string);
        let body = match r.bytes().await {
            Ok(b) => b.to_vec(),
            Err(e) => return fail(StatusCode::BAD_GATEWAY, e.to_string()),
        };
        let mut b = base(StatusCode::PARTIAL_CONTENT)
            .header("Content-Type", ctype)
            .header("Accept-Ranges", "bytes")
            .header("Content-Length", body.len().to_string());
        if let Some(cr) = crange {
            b = b.header("Content-Range", cr);
        }
        return b.body(Cow::Owned(if head { Vec::new() } else { body })).unwrap();
    }
    if st == StatusCode::RANGE_NOT_SATISFIABLE {
        let mut b = base(st);
        if let Some(cr) = r.headers().get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok()) {
            b = b.header("Content-Range", cr.to_string());
        }
        return b.body(Cow::Borrowed(&[][..])).unwrap();
    }
    if st.is_success() && (ctype.contains("json") || ctype.contains("xml")) {
        // Subsonic répond en JSON/XML (HTTP 200) quand le flux est refusé ou introuvable.
        let msg = r.bytes().await.ok().and_then(|b| crate::subsonic::parse_response(&b).err()).map(|f| f.msg).unwrap_or_else(|| "Flux refusé par le serveur.".into());
        return fail(StatusCode::BAD_GATEWAY, msg);
    }
    if st.is_success() {
        // Le serveur a ignoré Range : on découpe nous-mêmes (cas rare chez Plex ; certains
        // serveurs Subsonic) et on garde le fichier pour les plages suivantes.
        return match r.bytes().await {
            Ok(all) => {
                let resp = from_buffer(&all, parse_range(Some(&want)), &ctype, head);
                if let Some(k) = keep {
                    let buf: Transcode = futures::future::ready(Ok(Arc::new(all.to_vec()))).boxed().shared();
                    remember(k, buf);
                }
                resp
            }
            Err(e) => fail(StatusCode::BAD_GATEWAY, e.to_string()),
        };
    }
    fail(StatusCode::from_u16(st.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY), format!("{who} a répondu {st}"))
}

fn remember(key: String, f: Transcode) {
    let mut c = cache().lock().unwrap();
    c.retain(|(k, _)| *k != key);
    c.push((key, f));
    if c.len() > TRANSCODE_CACHE {
        drop(c.remove(0));
    }
}
fn cached(key: &str) -> Option<Transcode> {
    cache().lock().unwrap().iter().find(|(k, _)| k == key).map(|(_, f)| f.clone())
}

/* ───────────────────────── Sources Subsonic ─────────────────────────
   Routes « /ss/{sourceId}/… » (le préfixe est retiré par main.rs) :
     part?key=<id du titre>          fichier original (stream&format=raw), plages relayées
     transcode?rk=<id>&br=320        MP3 au débit plafonné (stream&maxBitRate=…&format=mp3),
                                     récupéré en entier une fois puis servi par plages
     cover?id=<coverArt>&size=300    pochette (getCoverArt)
   Les identifiants Subsonic sont ajoutés ici, jamais dans l'URL de la page. */
pub async fn serve_subsonic(http: Client, conn: Result<crate::subsonic::Conn, String>, route: &str, req: Request<Vec<u8>>) -> Response<Body> {
    if req.method() == "OPTIONS" {
        return base(StatusCode::NO_CONTENT).body(Cow::Borrowed(&[][..])).unwrap();
    }
    let c = match conn {
        Ok(c) => c,
        Err(e) => return fail(StatusCode::SERVICE_UNAVAILABLE, e),
    };
    let url = match reqwest::Url::parse(&req.uri().to_string()) {
        Ok(u) => u,
        Err(e) => return fail(StatusCode::BAD_REQUEST, e.to_string()),
    };
    let param = |k: &str| url.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    let range = parse_range(req.headers().get("range").and_then(|v| v.to_str().ok()));
    let head = req.method() == "HEAD";
    let id_ok = |s: &String| crate::subsonic::valid_id(s);
    match route {
        "part" => {
            let Some(id) = param("key").filter(id_ok) else { return fail(StatusCode::BAD_REQUEST, "Identifiant de titre invalide.") };
            let key = format!("{}|{id}|raw", c.id);
            if let Some(f) = cached(&key) {
                if let Ok(buf) = f.await {
                    return from_buffer(&buf, range, guess_type(""), head);
                }
            }
            let u = match crate::subsonic::stream_url(&c, &id, None) {
                Ok(u) => u,
                Err(e) => return fail(StatusCode::BAD_REQUEST, e),
            };
            relay(http.get(u), "", range, head, Some(key), "Le serveur Subsonic").await
        }
        "transcode" => {
            let Some(id) = param("rk").filter(id_ok) else { return fail(StatusCode::BAD_REQUEST, "Identifiant de titre invalide.") };
            let br = param("br").and_then(|b| b.parse::<u32>().ok()).unwrap_or(320).clamp(64, 320);
            let key = format!("{}|{id}|{br}", c.id);
            let fut = match cached(&key) {
                Some(f) => f,
                None => {
                    let f: Transcode = fetch_subsonic(http, c, id, br).boxed().shared();
                    remember(key.clone(), f.clone());
                    f
                }
            };
            match fut.await {
                Ok(buf) => from_buffer(&buf, range, "audio/mpeg", head),
                Err(e) => {
                    cache().lock().unwrap().retain(|(k, _)| *k != key);
                    fail(StatusCode::BAD_GATEWAY, e)
                }
            }
        }
        "cover" => {
            let Some(id) = param("id").filter(id_ok) else { return fail(StatusCode::BAD_REQUEST, "Identifiant de pochette invalide.") };
            let size = param("size").and_then(|s| s.parse::<u32>().ok()).map(|s| s.clamp(32, 2000));
            let ck = format!("ss:{}|{}|{id}", c.id, size.unwrap_or(0));
            if let Some((b, ct)) = images().lock().unwrap().get(&ck) {
                return image(&b, &ct, head);
            }
            match crate::subsonic::cover_bytes(&http, &c, &id, size).await {
                Ok((bytes, ct)) => {
                    images().lock().unwrap().put(ck, &bytes, &ct, IMG_CAP);
                    image(&bytes, &ct, head)
                }
                Err(e) => fail(StatusCode::NOT_FOUND, e),
            }
        }
        _ => fail(StatusCode::NOT_FOUND, "Route inconnue."),
    }
}

pub(crate) async fn fetch_subsonic(http: Client, c: crate::subsonic::Conn, id: String, br: u32) -> Result<Arc<Vec<u8>>, String> {
    let u = crate::subsonic::stream_url(&c, &id, Some(br))?;
    let r = http.get(u).timeout(Duration::from_secs(900)).send().await.map_err(|e| format!("Transcodage impossible : {e}"))?;
    if !r.status().is_success() {
        return Err(format!("Le serveur Subsonic a répondu {}", r.status()));
    }
    let ct = r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let bytes = r.bytes().await.map_err(|e| e.to_string())?;
    if ct.contains("json") || ct.contains("xml") {
        return Err(crate::subsonic::parse_response(&bytes).err().map(|f| f.msg).unwrap_or_else(|| "Flux refusé par le serveur.".into()));
    }
    Ok(Arc::new(bytes.to_vec()))
}

/// Sert une plage (bornée à CHUNK) d'un tampon complet en mémoire.
fn from_buffer(buf: &[u8], range: Option<Range>, ctype: &str, head: bool) -> Response<Body> {
    let total = buf.len() as u64;
    if total == 0 {
        return fail(StatusCode::BAD_GATEWAY, "Flux vide.");
    }
    let (start, end) = match range.unwrap_or(Range::From(0, None)) {
        Range::From(a, b) => (a, b.unwrap_or(u64::MAX)),
        Range::Suffix(n) => (total.saturating_sub(n), u64::MAX),
    };
    if start >= total {
        return base(StatusCode::RANGE_NOT_SATISFIABLE)
            .header("Content-Range", format!("bytes */{total}"))
            .body(Cow::Borrowed(&[][..]))
            .unwrap();
    }
    let end = end.min(total - 1).min(start + CHUNK - 1);
    let body = if head { Vec::new() } else { buf[start as usize..=end as usize].to_vec() };
    base(StatusCode::PARTIAL_CONTENT)
        .header("Content-Type", ctype)
        .header("Accept-Ranges", "bytes")
        .header("Content-Range", format!("bytes {start}-{end}/{total}"))
        .header("Content-Length", (end - start + 1).to_string())
        .body(Cow::Owned(body))
        .unwrap()
}

/// Sert une plage d'un fichier du magasin sur disque (hors ligne, préchargement), sans réseau.
pub(crate) fn from_disk(path: &std::path::Path, ctype: &str, key: &str, req: &Request<Vec<u8>>) -> Response<Body> {
    if req.method() == "OPTIONS" {
        return base(StatusCode::NO_CONTENT).body(Cow::Borrowed(&[][..])).unwrap();
    }
    let head = req.method() == "HEAD";
    let total = match std::fs::metadata(path) {
        Ok(m) => m.len(),
        Err(e) => return fail(StatusCode::NOT_FOUND, e.to_string()),
    };
    let (start, end) = match parse_range(req.headers().get("range").and_then(|v| v.to_str().ok())).unwrap_or(Range::From(0, None)) {
        Range::From(a, b) => (a, b.unwrap_or(u64::MAX)),
        Range::Suffix(n) => (total.saturating_sub(n), u64::MAX),
    };
    if total == 0 || start >= total {
        return base(StatusCode::RANGE_NOT_SATISFIABLE).header("Content-Range", format!("bytes */{total}")).body(Cow::Borrowed(&[][..])).unwrap();
    }
    let end = end.min(total - 1).min(start + CHUNK - 1);
    let body = if head {
        Vec::new()
    } else {
        match crate::disk::read_range(path, start, end - start + 1) {
            Ok((b, _)) => b,
            Err(e) => return fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        }
    };
    let ctype = if ctype.is_empty() || ctype == "application/octet-stream" { guess_type(key) } else { ctype };
    base(StatusCode::PARTIAL_CONTENT)
        .header("Content-Type", ctype)
        .header("Accept-Ranges", "bytes")
        .header("Content-Range", format!("bytes {start}-{end}/{total}"))
        .header("Content-Length", (end - start + 1).to_string())
        .body(Cow::Owned(body))
        .unwrap()
}

/// Récupère (une seule fois, même si plusieurs plages arrivent en même temps)
/// le MP3 transcodé d'une piste.
pub(crate) async fn transcoded(http: Client, cid: String, s: ServerInfo, rk: String, br: u32) -> Result<Arc<Vec<u8>>, String> {
    let key = format!("{}|{rk}|{br}", s.machine_id);
    let fut = {
        let mut c = cache().lock().unwrap();
        if let Some((_, f)) = c.iter().find(|(k, _)| *k == key) {
            f.clone()
        } else {
            let f: Transcode = fetch_transcode(http, cid, s, rk, br).boxed().shared();
            c.push((key.clone(), f.clone()));
            if c.len() > TRANSCODE_CACHE {
                drop(c.remove(0));
            }
            f
        }
    };
    let out = fut.await;
    if out.is_err() {
        // On ne garde pas les échecs en cache : un nouvel essai refera la requête.
        cache().lock().unwrap().retain(|(k, _)| *k != key);
    }
    out
}

/// Vide le cache des flux transcodés (réglages › « Vider les caches »).
pub fn clear_cache() {
    cache().lock().unwrap().clear();
    *images().lock().unwrap() = Default::default();
}

async fn fetch_transcode(http: Client, cid: String, s: ServerInfo, rk: String, br: u32) -> Result<Arc<Vec<u8>>, String> {
    let session = uuid::Uuid::new_v4().to_string();
    let mut url = reqwest::Url::parse(&format!("{}/music/:/transcode/universal/start.mp3", s.uri)).map_err(|e| e.to_string())?;
    url.query_pairs_mut()
        .append_pair("path", &format!("/library/metadata/{rk}"))
        .append_pair("mediaIndex", "0")
        .append_pair("partIndex", "0")
        .append_pair("protocol", "http")
        .append_pair("directPlay", "0")
        .append_pair("directStream", "0")
        .append_pair("musicBitrate", &br.to_string())
        .append_pair("hasMDE", "1")
        .append_pair("session", &session)
        .append_pair("X-Plex-Session-Identifier", &session)
        .append_pair("X-Plex-Client-Identifier", &cid)
        .append_pair("X-Plex-Product", PRODUCT)
        .append_pair("X-Plex-Platform", "Chrome");
    let r = upstream(&http, &cid, &s, url.as_str())
        .timeout(Duration::from_secs(900))
        .send()
        .await
        .map_err(|e| format!("Transcodage impossible : {e}"))?;
    if !r.status().is_success() {
        return Err(format!("Le transcodeur Plex a répondu {}", r.status()));
    }
    let bytes = r.bytes().await.map_err(|e| e.to_string())?;
    Ok(Arc::new(bytes.to_vec()))
}

fn guess_type(key: &str) -> &'static str {
    let ext = key.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "flac" => "audio/flac",
        "mp3" => "audio/mpeg",
        "m4a" | "mp4" | "aac" => "audio/mp4",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "webm" => "audio/webm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod img_tests {
    use super::*;

    #[test]
    fn memoire_des_images_bornee() {
        let mut c = ImgCache::default();
        c.put("a".into(), &[1; 40], "image/jpeg", 100);
        c.put("b".into(), &[2; 40], "image/png", 100);
        assert_eq!(c.get("a").map(|(b, ct)| (b.len(), ct)), Some((40, "image/jpeg".to_string())));
        // « b » est la plus anciennement servie : elle sort quand la place manque.
        c.put("c".into(), &[3; 40], "image/jpeg", 100);
        assert!(c.get("b").is_none() && c.get("a").is_some() && c.get("c").is_some());
        assert_eq!(c.bytes, 80);
        // Remplacée : pas comptée deux fois. Vide ou trop grosse : pas gardée.
        c.put("a".into(), &[4; 10], "image/jpeg", 100);
        assert_eq!(c.bytes, 50);
        c.put("vide".into(), &[], "image/jpeg", 100);
        c.put("grosse".into(), &[0; 200], "image/jpeg", 100);
        assert!(c.get("vide").is_none() && c.get("grosse").is_none());
    }
}
