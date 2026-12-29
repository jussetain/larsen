//! Larsen — cœur partagé de l'app iOS native (SwiftUI), sans aucune dépendance Tauri.
//!
//! Exposé à Swift par UniFFI (proc-macros) : un objet [`LarsenCore`] dont les méthodes
//! asynchrones deviennent des `async throws` Swift. Il porte :
//! - les modèles typés (model.rs) ;
//! - le client Plex (plex.rs) : PIN plex.tv, serveurs (les siens et ceux partagés), sections,
//!   accueil, albums, artistes, playlists, recherche, notes à la demi-étoile, timeline / scrobble ;
//! - le client OpenSubsonic (subsonic.rs) : mêmes vues, étoiles entières, favoris ;
//! - les URL de flux et de pochettes (le jeton reste côté Rust : Swift reçoit l'URL du flux
//!   pour AVPlayer, et les pochettes sous forme d'octets) ;
//! - les paroles (serveur, puis LRCLIB en option) et les écoutes gregoarr (option) ;
//! - la bibliothèque commune (multi.rs), l'édition des playlists (playlists.rs), la découverte
//!   (discover.rs : radios, similaires, genres, décennies), les vues filtrées et les infos
//!   techniques (browse.rs), et Last.fm (lastfm.rs, avec la clé d'API de l'utilisateur).
//!
//! Toutes les opérations réseau tournent sur un runtime tokio propre au cœur.

uniffi::setup_scaffolding!();

mod browse;
mod daily;
mod discover;
pub mod error;
mod greg;
mod gvideo;
mod imports;
mod index;
mod jam;
mod lastfm;
mod link;
mod listens;
mod lyrics;
pub mod model;
mod multi;
mod offline;
mod open;
mod opus;
mod pending;
mod playlists;
mod reco;
mod remote;
mod rules;
mod plex;
mod store;
mod subsonic;
mod util;
mod video;
mod video_info;

pub use error::CoreError;
pub use offline::offline_space;
pub use rules::*;
pub use model::*;
pub use store::SecretStore;

use reqwest::{Client, Method};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use store::{key_plex_server, key_subsonic, Config, Secrets, KEY_LISTENS, KEY_PLEX_ACCOUNT};

type Res<T> = Result<T, CoreError>;

fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("larsen-core")
            .enable_all()
            .build()
            .expect("runtime tokio")
    })
}

/// Exécute une tâche sur le runtime du cœur (reqwest a besoin de tokio) ; le futur renvoyé à
/// Swift est un simple JoinHandle, indépendant de tout exécuteur.
async fn on_rt<T: Send + 'static>(f: impl Future<Output = Res<T>> + Send + 'static) -> Res<T> {
    runtime().spawn(f).await.map_err(|e| CoreError::msg(format!("Tâche interrompue : {e}")))?
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Bibliothèque visée par un identifiant.
#[derive(Debug, PartialEq)]
enum Lib {
    Plex { source: String, section: String },
    Subsonic { source: String },
}

fn parse_library(id: &str) -> Res<Lib> {
    if let Some(rest) = id.strip_prefix("plex:") {
        if let Some((m, k)) = rest.split_once('/') {
            if !m.is_empty() && !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Ok(Lib::Plex { source: plex::source_id(m), section: k.to_string() });
            }
        }
    } else if id.starts_with("ss-") && !id.contains('/') {
        return Ok(Lib::Subsonic { source: id.to_string() });
    }
    Err(CoreError::msg("Bibliothèque inconnue."))
}

/// Bibliothèques vidéo d'un serveur Plex à partir de ses sections.
fn video_libraries_of(secs: &[(String, String, VideoKind)], src: &str, server: &str, owned: bool) -> Vec<VideoLibrary> {
    secs.iter()
        .map(|(k, t, kind)| VideoLibrary { id: format!("{src}/{k}"), source_id: src.to_string(), kind: *kind, title: t.clone(), server_name: server.to_string(), owned })
        .collect()
}

fn is_plex(source_id: &str) -> bool {
    source_id.starts_with("plex:")
}

/// Identifiant d'élément sûr à mettre dans un chemin d'URL.
fn check_id(id: &str) -> Res<&str> {
    if id.is_empty() || id.len() > 256 || id.chars().any(|c| c.is_control() || c == '/' || c == '?' || c == '#') {
        return Err(CoreError::msg("Identifiant invalide."));
    }
    Ok(id)
}

struct Inner {
    http: Client,
    dir: PathBuf,
    secrets: Secrets,
    cfg: Mutex<Config>,
    /// config.json présent mais illisible au démarrage (voir `unlock_cfg`).
    cfg_locked: AtomicBool,
    /// Serveurs Subsonic qui refusent le jeton salé (mot de passe hexadécimal à la place).
    legacy: Mutex<HashSet<String>>,
    /// Sel stable de la session (URL de pochettes Subsonic identiques d'un appel à l'autre).
    salt: String,
    /// Écoutes en attente : pour l'ancien « Service musical », et pour la source gregoarr.
    listen_queue: Mutex<Vec<Listen>>,
    source_queue: Mutex<Vec<Listen>>,
    flushing: AtomicBool,
    /// Groupes de doublons connus (uid → toutes les copies), voir multi.rs.
    alts: Mutex<HashMap<String, Arc<Vec<Track>>>>,
    /// Nombre de titres par bibliothèque (mix au prorata), avec l'heure de la mesure.
    sizes: Mutex<HashMap<String, (u64, Instant)>>,
    /// Temps de réponse par source, en ms (choix d'une copie à égalité de serveur).
    latency: Mutex<HashMap<String, u32>>,
    /// Index local de la bibliothèque commune (index.rs).
    index: index::IndexState,
    /// Volumes mesurés, appris titre par titre (rules.rs).
    levels: rules::Levels,
    /// Recommandations ajoutées à la main (reco.rs).
    reco: reco::State,
    /// Dernières recommandations de gregoarr (greg.rs).
    reco_cache: tokio::sync::Mutex<Option<greg::Recos>>,
    /// Connexions Plex vérifiées récemment (serveur → heure) : le flux confié au lecteur part
    /// sur une adresse qui répond (l'adresse locale enregistrée en Wi-Fi est morte en 4G).
    live: Mutex<HashMap<String, Instant>>,
    /// Dernier essai de remplacement d'une adresse publique ou d'un relais, par serveur.
    upgraded: Mutex<HashMap<String, Instant>>,
    /// Liaison « Se connecter avec gregoarr » en cours (link.rs).
    link: Mutex<Option<link::Pending>>,
    /// En données mobiles (annoncé par l'app).
    cellular: AtomicBool,
    /// Éléments gardés hors ligne (offline.rs), conversion en cours et son avancement.
    offline: Mutex<Vec<OfflineEntry>>,
    offline_turn: AtomicU64,
    offline_progress: Mutex<HashMap<String, OfflineProgress>>,
    /// Positions et écoutes à envoyer au retour du réseau (pending.rs).
    pending: Mutex<Vec<pending::Pending>>,
    pending_flushing: AtomicBool,
    /// Session de lecture gregoarr de chaque vidéo (uid), pour compter une lecture une seule fois.
    gregoarr_sessions: Mutex<HashMap<String, String>>,
}

/// Cœur de Larsen, un seul par application.
#[derive(uniffi::Object)]
pub struct LarsenCore {
    inner: Arc<Inner>,
}

#[uniffi::export]
impl LarsenCore {
    /// `data_dir` : dossier de données de l'app (Application Support) ; `secrets` : Keychain.
    #[uniffi::constructor]
    pub fn new(data_dir: String, secrets: Arc<dyn SecretStore>) -> Arc<Self> {
        let dir = PathBuf::from(data_dir);
        let (mut cfg, locked) = match store::read_config(&dir.join("config.json")) {
            store::Read::Found(c) => (*c, false),
            store::Read::Missing => (Config::default(), false),
            store::Read::Locked => (Config::default(), true),
        };
        let fresh = cfg.client_id.is_empty();
        if fresh {
            cfg.client_id = uuid::Uuid::new_v4().to_string();
        }
        let queue: Vec<Listen> = store::read_json(&dir.join("listens-queue.json")).unwrap_or_default();
        let source_queue: Vec<Listen> = store::read_json(&dir.join("listens-queue-source.json")).unwrap_or_default();
        let offline = store::read_json(&dir.join("offline.json")).unwrap_or_default();
        let waiting = store::read_json(&dir.join("pending.json")).unwrap_or_default();
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(8))
            .user_agent(concat!("Larsen/", env!("CARGO_PKG_VERSION"), " (iOS)"))
            .build()
            .unwrap_or_default();
        let inner = Arc::new(Inner {
            http,
            dir,
            secrets: Secrets::new(secrets),
            cfg: Mutex::new(cfg),
            cfg_locked: AtomicBool::new(locked),
            legacy: Mutex::new(HashSet::new()),
            salt: subsonic::new_salt(),
            listen_queue: Mutex::new(queue),
            source_queue: Mutex::new(source_queue),
            flushing: AtomicBool::new(false),
            alts: Mutex::new(HashMap::new()),
            sizes: Mutex::new(HashMap::new()),
            latency: Mutex::new(HashMap::new()),
            live: Mutex::new(HashMap::new()),
            upgraded: Mutex::new(HashMap::new()),
            link: Mutex::new(None),
            index: Default::default(),
            levels: Default::default(),
            reco: Default::default(),
            reco_cache: Default::default(),
            cellular: AtomicBool::new(false),
            offline: Mutex::new(offline),
            offline_turn: AtomicU64::new(0),
            offline_progress: Mutex::new(HashMap::new()),
            pending: Mutex::new(waiting),
            pending_flushing: AtomicBool::new(false),
            gregoarr_sessions: Mutex::default(),
        });
        if fresh {
            inner.save();
        }
        Arc::new(Self { inner })
    }

    /// Version du cœur (celle de l'application).
    pub fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    /* ───────── Sources et bibliothèques ───────── */

    pub fn sources(&self) -> Vec<SourceInfo> {
        let c = self.inner.cfg();
        let mut out = Vec::new();
        if c.plex_signed_in {
            let names: Vec<&str> = c.plex_servers.iter().filter(|s| s.kind != "manual").map(|s| s.name.as_str()).collect();
            out.push(SourceInfo {
                id: "plex".into(),
                kind: SourceKind::Plex,
                name: "Plex".into(),
                detail: if names.is_empty() { "Aucun serveur joint".into() } else { names.join(", ") },
                relink_url: None,
            });
        }
        // Serveurs Plex ajoutés à la main (adresse + jeton), sans compte plex.tv.
        for s in c.plex_servers.iter().filter(|s| s.kind == "manual") {
            out.push(SourceInfo { id: plex::source_id(&s.machine_id), kind: SourceKind::Plex, name: s.name.clone(), detail: s.uri.clone(), relink_url: None });
        }
        for s in &c.subsonic {
            let revoked = s.auth == subsonic::REVOKED;
            out.push(SourceInfo {
                id: s.id.clone(),
                kind: SourceKind::Subsonic,
                name: s.name.clone(),
                detail: if revoked { "Accès révoqué : reconnectez-vous".into() } else { format!("{} · {}", s.url, s.username) },
                relink_url: revoked.then(|| s.url.clone()),
            });
        }
        out
    }

    pub fn has_sources(&self) -> bool {
        let c = self.inner.cfg();
        c.plex_signed_in || !c.subsonic.is_empty() || c.plex_servers.iter().any(|s| s.kind == "manual")
    }

    /// Bibliothèques connues (sans réseau) : sections Plex puis sources Subsonic.
    pub fn libraries(&self) -> Vec<Library> {
        self.inner.libraries()
    }

    /// Redécouvre les serveurs Plex (adresses, nouveaux partages) et leurs sections.
    pub async fn refresh_libraries(&self) -> Res<Vec<Library>> {
        let i = self.inner.clone();
        on_rt(async move {
            // Plex injoignable n'empêche pas de relire gregoarr.
            let signed_in = i.cfg().plex_signed_in;
            let plex = async { if signed_in { i.discover_plex().await.map(|_| ()) } else { Ok(()) } };
            let greg = async {
                i.refresh_features().await;
                i.refresh_gregoarr_video().await;
            };
            let (plex, ()) = futures::future::join(plex, greg).await;
            plex?;
            Ok(i.libraries())
        })
        .await
    }

    /* ───────── Plex : connexion ───────── */

    /// Nouveau PIN plex.tv. `strong` : connexion par la page plex.tv (ASWebAuthenticationSession) ;
    /// sinon code à 4 caractères à saisir sur plex.tv/link.
    pub async fn plex_start_login(&self, strong: bool) -> Res<PlexPin> {
        let i = self.inner.clone();
        on_rt(async move {
            let cid = i.cfg().client_id;
            let (id, code) = plex::create_pin(&i.http, &cid, strong).await?;
            Ok(PlexPin { id, auth_url: plex::auth_url(&cid, &code), code })
        })
        .await
    }

    /// Vérifie le PIN : vrai quand le compte est connecté (serveurs et bibliothèques découverts).
    pub async fn plex_check_login(&self, pin_id: u64) -> Res<bool> {
        let i = self.inner.clone();
        on_rt(async move {
            let cid = i.cfg().client_id;
            let Some(tok) = plex::check_pin(&i.http, &cid, pin_id).await? else { return Ok(false) };
            i.secrets.set(KEY_PLEX_ACCOUNT, &tok)?;
            i.update(|c| c.plex_signed_in = true);
            i.discover_plex().await?;
            Ok(true)
        })
        .await
    }

    /// Déconnecte le compte Plex (jetons effacés du trousseau). Les serveurs ajoutés à la main restent.
    pub fn plex_sign_out(&self) {
        let c = self.inner.cfg();
        let manual: HashSet<String> = c.plex_servers.iter().filter(|s| s.kind == "manual").map(|s| plex::source_id(&s.machine_id)).collect();
        for s in c.plex_servers.iter().filter(|s| s.kind != "manual") {
            self.inner.secrets.delete(&key_plex_server(&s.machine_id));
        }
        self.inner.secrets.delete(KEY_PLEX_ACCOUNT);
        self.inner.update(|c| {
            c.plex_signed_in = false;
            c.plex_servers.retain(|s| s.kind == "manual");
            c.plex_libraries.retain(|l| manual.contains(&l.source_id));
            c.plex_video_libraries.retain(|l| manual.contains(&l.source_id));
        });
    }

    /// Serveur Plex par son adresse et un jeton X-Plex-Token (sans compte plex.tv) ; le jeton
    /// va dans le trousseau. Renvoie les bibliothèques musicales du serveur.
    pub async fn plex_add_manual(&self, url: String, token: String) -> Res<Vec<Library>> {
        let i = self.inner.clone();
        on_rt(async move {
            let uri = plex::normalize_url(&url)?;
            let token = token.trim().to_string();
            if token.is_empty() {
                return Err(CoreError::msg("Indiquez le jeton X-Plex-Token."));
            }
            let cid = i.cfg().client_id;
            let srv = plex::identify(&i.http, &cid, &uri, &token).await?;
            let conn = plex::Conn { machine_id: srv.machine_id.clone(), uri: srv.uri.clone(), token: token.clone() };
            let sections = plex::send(&i.http, &cid, &conn, Method::GET, "/library/sections").await?;
            let secs = plex::parse_sections(&sections);
            let src = plex::source_id(&srv.machine_id);
            let vlibs = video_libraries_of(&plex::parse_video_sections(&sections), &src, &srv.name, true);
            let libs: Vec<Library> = secs
                .iter()
                .map(|(k, t)| Library { id: format!("{src}/{k}"), source_id: src.clone(), kind: SourceKind::Plex, title: t.clone(), server_name: srv.name.clone(), owned: true })
                .collect();
            i.secrets.set(&key_plex_server(&srv.machine_id), &token)?;
            let (saved, out) = (libs.clone(), libs.clone());
            i.update(move |c| {
                c.plex_servers.retain(|s| s.machine_id != srv.machine_id);
                c.plex_servers.push(srv);
                c.plex_libraries.retain(|l| l.source_id != src);
                c.plex_libraries.extend(saved);
                c.plex_video_libraries.retain(|l| l.source_id != src);
                c.plex_video_libraries.extend(vlibs);
            });
            Ok(out)
        })
        .await
    }

    /* ───────── Subsonic ───────── */

    /// Ajoute une source Subsonic après un test (ping). Le mot de passe va dans le trousseau.
    /// `api_key` (OpenSubsonic) : authentification par clé d'API à la place du mot de passe
    /// (nom d'utilisateur et mot de passe alors facultatifs).
    #[uniffi::method(default(api_key = None))]
    pub async fn subsonic_add(&self, url: String, username: String, password: String, name: String, api_key: Option<String>) -> Res<SourceInfo> {
        let i = self.inner.clone();
        on_rt(async move {
            let base = subsonic::normalize_url(&url)?;
            let user = username.trim().to_string();
            let key = api_key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
            if key.is_none() && user.is_empty() {
                return Err(CoreError::msg("Indiquez le nom d'utilisateur."));
            }
            if key.is_none() && password.is_empty() {
                return Err(CoreError::msg("Indiquez le mot de passe."));
            }
            let apikey = key.is_some();
            let secret = key.unwrap_or(password);
            i.save_subsonic(base, user, secret, name, apikey, false).await
        })
        .await
    }

    /* ───────── Se connecter avec gregoarr (link.rs) ───────── */

    /// Commence la liaison : vérifie que l'adresse est un gregoarr, puis demande un code.
    /// `device` : nom de l'appareil, affiché dans gregoarr › Appareils connectés.
    pub async fn gregoarr_link_start(&self, url: String, device: String) -> Res<GregoarrLink> {
        let i = self.inner.clone();
        on_rt(async move {
            let base = subsonic::normalize_url(&url)?;
            *i.link.lock().unwrap() = None;
            let ping_url = format!("{base}/rest/ping?f=json&v=1.16.1&c={}", subsonic::CLIENT);
            let ping: Value = match i.http.get(&ping_url).timeout(Duration::from_secs(15)).send().await {
                Ok(r) => r.json().await.unwrap_or(Value::Null),
                Err(e) => return Err(CoreError::msg(format!("Serveur injoignable : {e}"))),
            };
            if !link::is_gregoarr(&ping) {
                return Err(CoreError::msg("Ce serveur ne s'annonce pas comme gregoarr (vérifiez l'adresse, préfixe compris)."));
            }
            let device: String = device.trim().chars().take(60).collect();
            let device = if device.is_empty() { "iPhone".to_string() } else { device };
            let body = json!({ "client": subsonic::CLIENT, "device": device, "platform": "ios" });
            let (status, v) = i.link_post(&base, "/api/device/start", body).await?;
            if status != 200 {
                return Err(CoreError::msg(link::error_message(status, &v)));
            }
            let device_code = util::s(&v, "deviceCode");
            let user_code = util::s(&v, "userCode");
            if !link::device_code_ok(&device_code) || !link::user_code_ok(&user_code) {
                return Err(CoreError::msg("Réponse du service inattendue (code de connexion)."));
            }
            let verification_url = link::verification_url(&base, &util::s(&v, "verificationPath"))?;
            let expires_in = (util::n(&v, "expiresIn").clamp(30, 3600)) as u32;
            let interval = (util::n(&v, "interval").clamp(1, 30)) as u32;
            *i.link.lock().unwrap() = Some(link::Pending {
                base: base.clone(),
                device_code,
                interval: Duration::from_secs(interval as u64),
                deadline: Instant::now() + Duration::from_secs(expires_in as u64),
            });
            Ok(GregoarrLink { user_code, verification_url, manual_url: format!("{}/link", link::origin(&base)?), expires_in, interval })
        })
        .await
    }

    /// Vérifie la liaison en cours. Validée : la source Subsonic est créée avec la clé de
    /// l'appareil (ou la source révoquée de même adresse reprend vie).
    pub async fn gregoarr_link_poll(&self) -> Res<GregoarrLinkState> {
        let i = self.inner.clone();
        on_rt(async move {
            let (base, code, interval, deadline) = {
                let g = i.link.lock().unwrap();
                let p = g.as_ref().ok_or("Aucune connexion en cours.")?;
                (p.base.clone(), p.device_code.clone(), p.interval, p.deadline)
            };
            if Instant::now() >= deadline {
                *i.link.lock().unwrap() = None;
                return Ok(GregoarrLinkState::Expired);
            }
            let (status, v) = i.link_post(&base, "/api/device/poll", json!({ "deviceCode": code })).await?;
            let pending = |d: Duration| GregoarrLinkState::Pending { interval: d.as_secs() as u32 };
            match link::parse_poll(status, &v) {
                link::Poll::Pending => Ok(pending(interval)),
                link::Poll::SlowDown => {
                    let slower = interval + Duration::from_secs(2);
                    if let Some(p) = i.link.lock().unwrap().as_mut() {
                        p.interval = slower;
                    }
                    Ok(pending(slower))
                }
                link::Poll::Denied => {
                    *i.link.lock().unwrap() = None;
                    Ok(GregoarrLinkState::Denied)
                }
                link::Poll::Expired => {
                    *i.link.lock().unwrap() = None;
                    Ok(GregoarrLinkState::Expired)
                }
                link::Poll::Error(m) => Err(CoreError::msg(m)),
                link::Poll::Granted { username, key } => {
                    // Clé rendue une seule fois : la liaison est terminée quoi qu'il arrive.
                    *i.link.lock().unwrap() = None;
                    let source = i.save_subsonic(base, username, key, String::new(), true, true).await?;
                    // Tout ce que le serveur apporte arrive avec la connexion.
                    i.refresh_features().await;
                    Ok(GregoarrLinkState::Linked { source })
                }
            }
        })
        .await
    }

    /// Abandonne la liaison en cours.
    pub fn gregoarr_link_cancel(&self) {
        *self.inner.link.lock().unwrap() = None;
    }

    /// Retire une source Subsonic (« plex » : déconnecte le compte Plex).
    pub fn remove_source(&self, id: String) {
        if id == "plex" {
            return self.plex_sign_out();
        }
        // Serveur Plex ajouté à la main.
        if let Some(m) = plex::machine_of(&id) {
            let m = m.to_string();
            self.inner.secrets.delete(&key_plex_server(&m));
            return self.inner.update(|c| {
                c.plex_servers.retain(|s| !(s.machine_id == m && s.kind == "manual"));
                if !c.plex_servers.iter().any(|s| s.machine_id == m) {
                    c.plex_libraries.retain(|l| l.source_id != id);
                    c.plex_video_libraries.retain(|l| l.source_id != id);
                }
            });
        }
        self.inner.forget_gregoarr(&id);
        self.inner.secrets.delete(&key_subsonic(&id));
        self.inner.update(|c| c.subsonic.retain(|s| s.id != id));
    }

    /* ───────── Navigation ───────── */

    /// Rangées de l'accueil d'une bibliothèque.
    pub async fn home(&self, library_id: String) -> Res<Vec<Shelf>> {
        let i = self.inner.clone();
        on_rt(async move { i.home(&library_id).await }).await
    }

    pub async fn albums(&self, library_id: String, sort: AlbumSort, offset: u32, limit: u32) -> Res<Vec<Album>> {
        let i = self.inner.clone();
        on_rt(async move { i.albums(&library_id, sort, &AlbumFilter::default(), offset, limit.clamp(1, 500)).await }).await
    }

    pub async fn artists(&self, library_id: String, offset: u32, limit: u32) -> Res<Vec<Artist>> {
        let i = self.inner.clone();
        on_rt(async move { i.artists(&library_id, offset, limit.clamp(1, 1000)).await }).await
    }

    pub async fn artist_albums(&self, source_id: String, artist_id: String) -> Res<Vec<Album>> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&artist_id)?;
            if is_plex(&source_id) {
                let v = i.plex_get(&source_id, &format!("/library/metadata/{id}/children?excludeAllLeaves=1")).await?;
                Ok(plex::artist_albums(&v, &source_id, id))
            } else {
                let r = i.ss_call(&source_id, "getArtist", &[("id", id.to_string())]).await?;
                Ok(util::arr(&r["artist"], "album").iter().map(|a| subsonic::album(a, &source_id)).collect())
            }
        })
        .await
    }

    /// Titres les plus écoutés d'un artiste (Plex : « popularité » ; Subsonic : getTopSongs).
    pub async fn artist_top_tracks(&self, source_id: String, artist_id: String, artist_name: String) -> Res<Vec<Track>> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&artist_id)?;
            if is_plex(&source_id) {
                let lib = i.section_of_artist(&source_id, id).await?;
                let path = format!("/library/sections/{lib}/all?type=10&artist.id={id}&sort=ratingCount:desc&includeGuids=1&{}", plex::page(0, 10));
                Ok(plex::tracks_of(&i.plex_get(&source_id, &path).await?, &source_id))
            } else {
                let r = i.ss_call(&source_id, "getTopSongs", &[("artist", artist_name), ("count", "10".into())]).await?;
                Ok(subsonic::songs(util::arr(&r["topSongs"], "song"), &source_id))
            }
        })
        .await
    }

    pub async fn album_tracks(&self, source_id: String, album_id: String) -> Res<Vec<Track>> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&album_id)?;
            if is_plex(&source_id) {
                let v = i.plex_get(&source_id, &format!("/library/metadata/{id}/children?includeGuids=1")).await?;
                Ok(plex::tracks_of(&v, &source_id))
            } else {
                let r = i.ss_call(&source_id, "getAlbum", &[("id", id.to_string())]).await?;
                Ok(subsonic::songs(util::arr(&r["album"], "song"), &source_id))
            }
        })
        .await
    }

    /// Playlists audio (Plex : celles du serveur de la bibliothèque).
    pub async fn playlists(&self, library_id: String) -> Res<Vec<Playlist>> {
        let i = self.inner.clone();
        on_rt(async move {
            match parse_library(&library_id)? {
                Lib::Plex { source, .. } => Ok(plex::playlists_of(&i.plex_get(&source, "/playlists?playlistType=audio").await?, &source)),
                Lib::Subsonic { source } => {
                    let r = i.ss_call(&source, "getPlaylists", &[]).await?;
                    Ok(util::arr(&r["playlists"], "playlist").iter().map(|p| subsonic::playlist(p, &source)).collect())
                }
            }
        })
        .await
    }

    pub async fn playlist_tracks(&self, source_id: String, playlist_id: String) -> Res<Vec<Track>> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&playlist_id)?;
            if is_plex(&source_id) {
                Ok(plex::tracks_of(&i.plex_get(&source_id, &format!("/playlists/{id}/items?includeGuids=1")).await?, &source_id))
            } else {
                let r = i.ss_call(&source_id, "getPlaylist", &[("id", id.to_string())]).await?;
                Ok(subsonic::playlist_entries(&r, &source_id))
            }
        })
        .await
    }

    pub async fn search(&self, library_id: String, query: String) -> Res<SearchResults> {
        let i = self.inner.clone();
        on_rt(async move {
            let q = query.trim().to_string();
            if q.is_empty() {
                return Ok(SearchResults::default());
            }
            i.search(&library_id, &q, Some(&larsen_index::matching::Query::new(&q))).await
        })
        .await
    }

    /// Titres au hasard de la bibliothèque (lecture aléatoire).
    pub async fn random_tracks(&self, library_id: String, count: u32) -> Res<Vec<Track>> {
        let i = self.inner.clone();
        on_rt(async move {
            i.random(&library_id, count.clamp(1, 500)).await
        })
        .await
    }

    /// Titres aimés (Plex : 5 étoiles ; Subsonic : favoris).
    pub async fn liked_tracks(&self, library_id: String) -> Res<Vec<Track>> {
        let i = self.inner.clone();
        on_rt(async move {
            match parse_library(&library_id)? {
                Lib::Plex { source, section } => {
                    // Toutes les pages : la liste doit contenir tous les cœurs pleins, et eux seuls.
                    let mut out: Vec<Track> = Vec::new();
                    for page in 0..20 {
                        let path = format!("/library/sections/{section}/all?type=10&userRating%3E%3E=9&sort=lastViewedAt:desc&includeGuids=1&{}", plex::page(page * 500, 500));
                        let tracks = plex::tracks_of(&i.plex_get(&source, &path).await?, &source);
                        let last = tracks.len() < 500;
                        out.extend(tracks.into_iter().filter(|t| t.liked));
                        if last {
                            break;
                        }
                    }
                    Ok(out)
                }
                Lib::Subsonic { source } => {
                    let r = i.ss_call(&source, "getStarred2", &[]).await?;
                    Ok(subsonic::songs(util::arr(&r["starred2"], "song"), &source))
                }
            }
        })
        .await
    }

    /* ───────── Notes et « J'aime » ───────── */

    /// Note en demi-étoiles (0 efface). Plex : 0–10 via /:/rate ; Subsonic : arrondie à
    /// l'étoile (setRating 1–5). Renvoie la note enregistrée.
    pub async fn set_rating(&self, source_id: String, item_id: String, halves: u8) -> Res<u8> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&item_id)?;
            let h = halves.min(10);
            if is_plex(&source_id) {
                i.plex_send(&source_id, Method::PUT, &plex::rate_path(id, h)).await?;
                Ok(h)
            } else {
                let stars = (h as f32 / 2.0).round() as u8;
                i.ss_call(&source_id, "setRating", &[("id", id.to_string()), ("rating", stars.to_string())]).await?;
                Ok(stars * 2)
            }
        })
        .await
    }

    /// « J'aime ». Plex : 5 étoiles (on) ou note effacée (off) ; Subsonic : star / unstar.
    pub async fn set_liked(&self, source_id: String, item_id: String, kind: ItemKind, liked: bool) -> Res<()> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&item_id)?;
            if is_plex(&source_id) {
                i.plex_send(&source_id, Method::PUT, &plex::rate_path(id, if liked { 10 } else { 0 })).await?;
            } else {
                let key = match kind {
                    ItemKind::Track => "id",
                    ItemKind::Album => "albumId",
                    ItemKind::Artist => "artistId",
                };
                i.ss_call(&source_id, if liked { "star" } else { "unstar" }, &[(key, id.to_string())]).await?;
            }
            Ok(())
        })
        .await
    }

    /// Note et « J'aime » actuels d'un titre (un titre venu d'une liste ne les porte pas toujours).
    pub async fn track_rating(&self, source_id: String, track_id: String) -> Res<RatingState> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&track_id)?;
            let t = if is_plex(&source_id) {
                let v = i.plex_get(&source_id, &format!("/library/metadata/{id}")).await?;
                plex::items(&v).first().map(|m| plex::track(m, &source_id))
            } else {
                let r = i.ss_call(&source_id, "getSong", &[("id", id.to_string())]).await?;
                Some(subsonic::track(&r["song"], &source_id))
            };
            let t = t.ok_or("Titre introuvable.")?;
            Ok(RatingState { rating: t.rating, liked: t.liked })
        })
        .await
    }

    /* ───────── Lecture ───────── */

    /// URL de flux (identifiants compris) et en-têtes HTTP pour AVURLAsset.
    pub async fn stream(&self, track: Track) -> Res<StreamInfo> {
        let i = self.inner.clone();
        on_rt(async move {
            let br = i.bitrate();
            if let Some(m) = plex::machine_of(&track.source_id) {
                let c = i.plex_live(m).await?;
                let session = uuid::Uuid::new_v4().to_string();
                Ok(plex::stream(&c, &i.cfg().client_id, &track, br, &session)?)
            } else {
                Ok(subsonic::stream(&i.ss_conn(&track.source_id)?, &track, br)?)
            }
        })
        .await
    }

    /// Fichier à précharger pour lire sans réseau : URL, en-têtes, et `transcoded` si le serveur
    /// le convertit (MP3). Fichier d'origine si possible : l'Opus (Ogg) arrive tel quel et l'app le
    /// recopie sans perte dans un CAF (`ogg_opus_to_caf`). Plex : jamais du HLS.
    pub async fn download_source(&self, track: Track) -> Res<StreamInfo> {
        let i = self.inner.clone();
        on_rt(async move {
            let br = i.bitrate();
            if let Some(m) = plex::machine_of(&track.source_id) {
                let c = i.plex_live(m).await?;
                let cid = i.cfg().client_id;
                let session = uuid::Uuid::new_v4().to_string();
                let d = plex::download(&c, &cid, &track, br, &session)?;
                // Conversion : Plex veut la décision de la même session juste avant (une session
                // par fichier, jamais réutilisée).
                if let Some(path) = plex::decision_path(&d.url) {
                    plex::send(&i.http, &cid, &c, Method::GET, &path).await?;
                }
                Ok(d)
            } else {
                Ok(subsonic::download(&i.ss_conn(&track.source_id)?, &track, br)?)
            }
        })
        .await
    }

    /// Le préchargement de ce titre demanderait-il une conversion Plex ? (Alors on ne précharge
    /// pas le titre en cours : deux conversions du même titre se gênent.)
    pub fn download_converts(&self, track: Track) -> bool {
        plex::machine_of(&track.source_id).is_some() && plex::download_converts(&track, self.inner.bitrate())
    }

    /// Ferme une conversion Plex que le lecteur abandonne (titre passé, remplacé, rechargé).
    /// Sans effet pour un flux direct ou Subsonic ; les erreurs sont ignorées.
    pub async fn stream_stop(&self, source_id: String, session: String) {
        let i = self.inner.clone();
        let _ = on_rt(async move {
            let Some(m) = plex::machine_of(&source_id) else { return Ok(()) };
            let Some(path) = plex::stop_path(&session) else { return Ok(()) };
            let c = i.plex_conn(m)?;
            let cid = i.cfg().client_id;
            let _ = tokio::time::timeout(Duration::from_secs(4), plex::send(&i.http, &cid, &c, Method::GET, &path)).await;
            Ok(())
        })
        .await;
    }

    /// Réseau changé (Wi-Fi ↔ données mobiles) ou lecture en échec : les adresses Plex seront
    /// revérifiées avant le prochain flux.
    pub fn network_changed(&self) {
        self.inner.live.lock().unwrap().clear();
        // Nouveau réseau : une meilleure adresse peut être joignable tout de suite.
        self.inner.upgraded.lock().unwrap().clear();
    }

    /// Pochette (octets JPEG/PNG) d'une clé `artwork`, carrée, `size` pixels de côté.
    pub async fn artwork(&self, key: String, size: u32) -> Res<Vec<u8>> {
        let i = self.inner.clone();
        on_rt(async move {
            let (src, path) = key.split_once('|').ok_or("Pochette invalide.")?;
            let url = if let Some(m) = plex::machine_of(src) {
                // Photos des acteurs : adresse publique, chargée et réduite par le serveur Plex.
                if !path.starts_with('/') && !path.starts_with("https://") {
                    return Err(CoreError::msg("Pochette invalide."));
                }
                plex::photo_url(&i.plex_live(m).await?, path, size)
            } else if path.starts_with('/') {
                i.gregoarr_image(src, path)?
            } else {
                subsonic::cover_url(&i.ss_conn(src)?, check_id(path)?, size)?
            };
            // Au plus 6 pochettes téléchargées à la fois : en défilant vite une grille, les
            // suivantes attendent au lieu de saturer le serveur et la connexion.
            static ART_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(6);
            let _slot = ART_SLOTS.acquire().await.map_err(|_| CoreError::msg("Pochette indisponible."))?;
            let r = i.http.get(url).timeout(Duration::from_secs(20)).send().await.map_err(|e| CoreError::msg(format!("Pochette injoignable : {}", e.without_url())))?;
            if !r.status().is_success() {
                return Err(CoreError::msg(format!("Pochette : le serveur a répondu {}", r.status())));
            }
            let ct = r.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            if ct.contains("json") || ct.contains("xml") || ct.contains("html") {
                return Err(CoreError::msg("Pochette introuvable."));
            }
            Ok(r.bytes().await.map_err(|e| CoreError::msg(e.to_string()))?.to_vec())
        })
        .await
    }

    /// « En cours de lecture » : Plex /:/timeline ; Subsonic scrobble submission=false (lecture).
    pub async fn report_playback(&self, track: Track, state: PlaybackState, position_ms: u64) -> Res<()> {
        let i = self.inner.clone();
        on_rt(async move {
            if is_plex(&track.source_id) {
                i.plex_get(&track.source_id, &plex::timeline_path(&track, state, position_ms)).await?;
            } else if state == PlaybackState::Playing {
                i.ss_call(&track.source_id, "scrobble", &[("id", track.id.clone()), ("submission", "false".into())]).await?;
            }
            Ok(())
        })
        .await
    }

    /// Écoute terminée : compteur de lecture du serveur (Plex /:/scrobble, Subsonic scrobble) ;
    /// serveur injoignable : envoyée plus tard.
    pub async fn scrobble(&self, track: Track) -> Res<()> {
        let i = self.inner.clone();
        on_rt(async move {
            let r = if is_plex(&track.source_id) {
                i.plex_get(&track.source_id, &plex::scrobble_path(&track.id)).await
            } else {
                let at = (now() * 1000).to_string();
                i.ss_call(&track.source_id, "scrobble", &[("id", track.id.clone()), ("submission", "true".into()), ("time", at)]).await
            };
            if r.is_err() {
                i.keep_track_for_later(pending::What::Scrobble, &track, now());
            }
            Ok(())
        })
        .await
    }

    /// Paroles : celles du serveur, puis LRCLIB (si l'option est active) quand le serveur
    /// n'a rien de synchronisé. None : aucune parole trouvée.
    pub async fn lyrics(&self, track: Track) -> Res<Option<Lyrics>> {
        let i = self.inner.clone();
        on_rt(async move {
            let server = i.server_lyrics(&track).await.unwrap_or(None);
            if server.as_ref().is_some_and(|l| l.synced) || !i.cfg().lrclib {
                return Ok(server);
            }
            let found = lyrics::lrclib(&i.http, &track.artist, &track.title, &track.album, track.duration_ms / 1000).await.unwrap_or(None);
            Ok(match (server, found) {
                (_, Some(l)) if l.synced => Some(l),
                (Some(s), _) => Some(s),
                (None, f) => f,
            })
        })
        .await
    }

    /// Forme sonore d'un titre (`bars` hauteurs de 0,1 à 1) pour la barre de progression.
    /// Plex seulement, si le serveur a fait l'analyse sonore ; sinon vide (barre régulière).
    pub async fn waveform(&self, track: Track, bars: u32) -> Res<Vec<f32>> {
        let i = self.inner.clone();
        on_rt(async move {
            if plex::machine_of(&track.source_id).is_none() {
                return Ok(Vec::new());
            }
            let id = check_id(&track.id)?;
            let meta = i.plex_get(&track.source_id, &format!("/library/metadata/{id}")).await?;
            let Some(stream) = plex::audio_stream_id(&meta) else { return Ok(Vec::new()) };
            let bars = bars.clamp(10, 400);
            let lv = i.plex_get(&track.source_id, &format!("/library/streams/{stream}/levels?subsample={}", bars * 2)).await;
            Ok(lv.map(|v| plex::wave_shape(&v, bars as usize)).unwrap_or_default())
        })
        .await
    }

    /* ───────── File d'attente ───────── */

    /// Enregistre la file (hors du fil principal : elle peut compter des milliers de titres).
    pub async fn save_queue(&self, queue: SavedQueue) {
        let path = self.inner.dir.join("queue.json");
        let _ = on_rt(async move {
            store::write_json(&path, &queue);
            Ok(())
        })
        .await;
    }

    /// Relit la file enregistrée (hors du fil principal).
    pub async fn load_queue(&self) -> Option<SavedQueue> {
        let path = self.inner.dir.join("queue.json");
        on_rt(async move { Ok(store::read_json::<SavedQueue>(&path).filter(|q| !q.tracks.is_empty())) })
            .await
            .ok()
            .flatten()
    }

    /* ───────── Réglages ───────── */

    pub fn preferences(&self) -> Preferences {
        let c = self.inner.cfg();
        Preferences { lrclib: c.lrclib, max_bitrate: c.max_bitrate, max_bitrate_cellular: c.max_bitrate_cellular }
    }

    pub fn set_lrclib(&self, enabled: bool) {
        self.inner.update(|c| c.lrclib = enabled);
    }

    /// Taille des sous-titres incrustés, en % (0 : celle du serveur).
    pub fn subtitle_size(&self) -> u32 {
        self.inner.cfg().subtitle_size
    }

    pub fn set_subtitle_size(&self, percent: u32) {
        self.inner.update(|c| c.subtitle_size = if percent == 0 { 0 } else { percent.clamp(50, 200) });
    }

    /// Débit maximal (kbit/s) : 0 (original), 320, 256, 192 ou 128.
    pub fn set_max_bitrate(&self, kbps: u32) {
        let v = if kbps == 0 { 0 } else { kbps.clamp(64, 320) };
        self.inner.update(|c| c.max_bitrate = v);
    }

    /// Même réglage pour les données mobiles ; vide : comme en Wi-Fi.
    pub fn set_max_bitrate_cellular(&self, kbps: Option<u32>) {
        let v = kbps.map(|k| if k == 0 { 0 } else { k.clamp(64, 320) });
        self.inner.update(|c| c.max_bitrate_cellular = v);
    }

    /// L'appareil est-il en données mobiles ? (Choisit le débit des prochains flux.)
    pub fn set_cellular(&self, on: bool) {
        self.inner.cellular.store(on, Ordering::Relaxed);
    }

    /// Débit maximal qui s'applique au réseau en cours.
    pub fn active_bitrate(&self) -> u32 {
        self.inner.bitrate()
    }

    /* ───────── Écoutes (gregoarr) ───────── */

    pub fn listens_status(&self) -> ListensStatus {
        let c = self.inner.cfg();
        let hidden = c.source().is_some() && c.legacy() != greg::Legacy::Other;
        let l = c.listens;
        ListensStatus {
            enabled: l.enabled,
            daily: l.daily,
            acquire: l.acquire,
            hidden,
            has_key: self.inner.secrets.get(KEY_LISTENS).is_some(),
            pending: self.inner.listen_queue.lock().unwrap().len() as u32,
            kind: l.kind,
            url: l.url,
            last_ok: l.last_ok,
            last_error: l.last_error,
            sent_total: l.sent_total,
        }
    }

    /// Logiciels de service musical proposés (« gregoarr »…).
    pub fn service_kinds(&self) -> Vec<String> {
        listens::KINDS.iter().map(|k| k.to_string()).collect()
    }

    /// Service musical : logiciel, adresse, options ; `api_key` : nouvelle clé (vide : supprimée,
    /// absente : inchangée). `enabled` : envoyer les écoutes.
    #[allow(clippy::too_many_arguments)]
    pub async fn listens_configure(&self, kind: String, enabled: bool, daily: bool, acquire: bool, url: String, api_key: Option<String>) -> Res<()> {
        if !listens::KINDS.contains(&kind.as_str()) {
            return Err(CoreError::msg("Logiciel de service inconnu."));
        }
        let i = self.inner.clone();
        on_rt(async move {
            let url = listens::norm_url(&url);
            // Adresse ou clé changée : on ne sait plus quel serveur c'est.
            if api_key.is_some() || url != i.cfg().listens.url {
                i.update(|c| c.listens.sid = None);
            }
            if let Some(k) = api_key {
                let k = k.trim().to_string();
                if k.is_empty() {
                    i.secrets.delete(KEY_LISTENS);
                } else {
                    i.secrets.set(KEY_LISTENS, &k)?;
                }
            }
            i.update(|c| {
                c.listens.kind = kind;
                c.listens.enabled = enabled;
                c.listens.daily = daily;
                c.listens.acquire = acquire;
                c.listens.url = url;
                if !enabled {
                    c.listens.last_error.clear();
                }
            });
            i.refresh_features().await;
            i.flush_listens().await;
            Ok(())
        })
        .await
    }

    /// Vérifie l'adresse et la clé par un envoi vide (aucune écoute ajoutée).
    pub async fn listens_test(&self, url: String, api_key: Option<String>) -> Res<()> {
        let i = self.inner.clone();
        on_rt(async move {
            let key = match api_key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
                Some(k) => k,
                None => i.secrets.get(KEY_LISTENS).ok_or("Saisissez la clé d'API.")?,
            };
            listens::post(&i.http, &greg::Service { url, key, ..Default::default() }, &[]).await?;
            Ok(())
        })
        .await
    }

    /// Ajoute une écoute à la file (si l'option est active) et tente l'envoi.
    /// `source_id` : source d'où vient le titre.
    pub async fn listen_add(&self, listen: Listen, source_id: String) -> Res<()> {
        let i = self.inner.clone();
        on_rt(async move {
            if !listens::worth(&listen) {
                return Ok(());
            }
            i.queue_listen(listen, &source_id);
            i.flush_listens().await;
            Ok(())
        })
        .await
    }

    /// Renvoie les écoutes et les positions restées en file (retour au premier plan, du réseau).
    pub async fn listens_flush(&self) {
        let i = self.inner.clone();
        let _ = on_rt(async move {
            i.flush_listens().await;
            i.flush_pending().await;
            Ok(())
        })
        .await;
    }
}

impl Inner {
    fn bitrate(&self) -> u32 {
        let c = self.cfg();
        c.max_bitrate_cellular.filter(|_| self.cellular.load(Ordering::Relaxed)).unwrap_or(c.max_bitrate)
    }

    /// Réglages illisibles au démarrage : on les relit dès que possible.
    fn unlock_cfg(&self) {
        if self.cfg_locked.load(Ordering::Relaxed) {
            if let store::Read::Found(c) = store::read_config(&self.dir.join("config.json")) {
                *self.cfg.lock().unwrap() = *c;
                self.cfg_locked.store(false, Ordering::Relaxed);
            }
        }
    }

    fn cfg(&self) -> Config {
        self.unlock_cfg();
        self.cfg.lock().unwrap().clone()
    }

    fn save(&self) {
        let c = self.cfg();
        // Toujours illisibles : ne pas les remplacer par des réglages vides.
        if self.cfg_locked.load(Ordering::Relaxed) {
            return;
        }
        store::write_json(&self.dir.join("config.json"), &c);
    }

    fn update(&self, f: impl FnOnce(&mut Config)) {
        self.unlock_cfg();
        {
            let mut c = self.cfg.lock().unwrap();
            f(&mut c);
        }
        self.save();
    }

    fn libraries(&self) -> Vec<Library> {
        let c = self.cfg();
        let mut out = c.plex_libraries.clone();
        out.extend(c.subsonic.iter().filter(|s| c.allows(s, "library")).map(|s| Library {
            id: s.id.clone(),
            source_id: s.id.clone(),
            kind: SourceKind::Subsonic,
            title: s.name.clone(),
            server_name: s.name.clone(),
            owned: true,
        }));
        out
    }

    /* ───────── Plex ───────── */

    /// Serveurs du compte : connexion à chacun (en parallèle) puis sections musicales.
    /// Un serveur injoignable garde ses bibliothèques connues (il reviendra).
    async fn discover_plex(&self) -> Res<()> {
        let cid = self.cfg().client_id;
        let tok = self.secrets.get(KEY_PLEX_ACCOUNT).ok_or("Session Plex absente : reconnectez-vous.")?;
        let res = plex::resources(&self.http, &cid, &tok).await?;
        let http = &self.http;
        let jobs = res.iter().map(|r| {
            let cid = cid.as_str();
            async move {
                let (srv, token) = plex::connect(http, cid, r).await?;
                let conn = plex::Conn { machine_id: srv.machine_id.clone(), uri: srv.uri.clone(), token: token.clone() };
                let sections = plex::send(http, cid, &conn, Method::GET, "/library/sections").await.ok();
                let secs = sections.as_ref().map(|v| (plex::parse_sections(v), plex::parse_video_sections(v)));
                Some((srv, token, secs))
            }
        });
        let found: Vec<_> = futures::future::join_all(jobs).await.into_iter().flatten().collect();
        let old = self.cfg();
        let mut servers: Vec<plex::Server> = Vec::new();
        let mut libs: Vec<Library> = Vec::new();
        let mut vlibs: Vec<VideoLibrary> = Vec::new();
        let old_video = |src: &str| old.plex_video_libraries.iter().filter(|l| l.source_id == src).cloned().collect::<Vec<_>>();
        for r in &res {
            let src = plex::source_id(&r.client_identifier);
            match found.iter().find(|(s, _, _)| s.machine_id == r.client_identifier) {
                Some((srv, token, secs)) => {
                    self.secrets.set(&key_plex_server(&srv.machine_id), token)?;
                    servers.push(srv.clone());
                    match secs {
                        Some((secs, video)) => {
                            vlibs.extend(video_libraries_of(video, &src, &srv.name, srv.owned));
                            libs.extend(secs.iter().map(|(k, t)| Library {
                            id: format!("{src}/{k}"),
                            source_id: src.clone(),
                            kind: SourceKind::Plex,
                            title: t.clone(),
                            server_name: srv.name.clone(),
                            owned: srv.owned,
                        }));
                        }
                        None => {
                            libs.extend(old.plex_libraries.iter().filter(|l| l.source_id == src).cloned());
                            vlibs.extend(old_video(&src));
                        }
                    }
                }
                None => {
                    // Hors ligne : on garde ce qu'on savait de lui.
                    if let Some(s) = old.plex_servers.iter().find(|s| s.machine_id == r.client_identifier) {
                        servers.push(s.clone());
                        libs.extend(old.plex_libraries.iter().filter(|l| l.source_id == src).cloned());
                        vlibs.extend(old_video(&src));
                    }
                }
            }
        }
        // Serveurs ajoutés à la main (absents du compte plex.tv) : gardés tels quels.
        let kept: Vec<plex::Server> = old.plex_servers.iter().filter(|s| s.kind == "manual" && !servers.iter().any(|n| n.machine_id == s.machine_id)).cloned().collect();
        for s in kept {
            libs.extend(old.plex_libraries.iter().filter(|l| l.source_id == plex::source_id(&s.machine_id)).cloned());
            vlibs.extend(old_video(&plex::source_id(&s.machine_id)));
            servers.push(s);
        }
        // Serveurs disparus du compte (partage retiré) : jetons effacés.
        for s in &old.plex_servers {
            if !servers.iter().any(|n| n.machine_id == s.machine_id) {
                self.secrets.delete(&key_plex_server(&s.machine_id));
            }
        }
        self.update(|c| {
            c.plex_servers = servers;
            c.plex_libraries = libs;
            c.plex_video_libraries = vlibs;
        });
        Ok(())
    }

    fn plex_conn(&self, machine: &str) -> Res<plex::Conn> {
        let srv = {
            let c = self.cfg.lock().unwrap();
            c.plex_servers.iter().find(|s| s.machine_id == machine).cloned()
        }
        .ok_or("Serveur Plex inconnu : actualisez les bibliothèques.")?;
        let token = self.secrets.get(&key_plex_server(machine)).ok_or("Jeton du serveur introuvable : reconnectez-vous à Plex.")?;
        Ok(plex::Conn { machine_id: srv.machine_id, uri: srv.uri, token })
    }

    /// Connexion dont l'adresse répond, vérifiée au plus toutes les 30 s ; sinon nouvelle
    /// découverte (distante ou relais quand l'adresse locale ne répond plus). Pour les URL confiées
    /// à AVPlayer, qui ne repasse pas par `plex_send` et ses reconnexions.
    async fn plex_live(&self, machine: &str) -> Res<plex::Conn> {
        let c = self.plex_conn(machine)?;
        let fresh = self.live.lock().unwrap().get(machine).is_some_and(|t| t.elapsed() < Duration::from_secs(30));
        if fresh {
            return Ok(c);
        }
        // Adresse publique ou relais (choisis faute de mieux à un moment) : on retente la
        // découverte, qui préfère l'adresse locale, au plus toutes les 2 minutes.
        let kind = self.cfg().plex_servers.iter().find(|s| s.machine_id == machine).map(|s| s.kind.clone()).unwrap_or_default();
        let last = self.upgraded.lock().unwrap().get(machine).map(|t| t.elapsed());
        if plex::upgrade_due(&kind, last) {
            self.upgraded.lock().unwrap().insert(machine.to_string(), Instant::now());
            if let Ok(better) = self.reconnect(machine).await {
                self.live.lock().unwrap().insert(machine.to_string(), Instant::now());
                return Ok(better);
            }
        }
        let c = if plex::probe(&self.http, &self.cfg().client_id, &c.uri, &c.token).await { c } else { self.reconnect(machine).await? };
        self.live.lock().unwrap().insert(machine.to_string(), Instant::now());
        Ok(c)
    }

    /// L'adresse du serveur a changé (ou il était hors ligne) : nouvelle découverte de ses connexions.
    async fn reconnect(&self, machine: &str) -> Res<plex::Conn> {
        let cid = self.cfg().client_id;
        let tok = self.secrets.get(KEY_PLEX_ACCOUNT).ok_or("Session Plex absente.")?;
        let res = plex::resources(&self.http, &cid, &tok).await?;
        let r = res.iter().find(|r| r.client_identifier == machine).ok_or("Serveur introuvable sur ce compte Plex.")?;
        let (srv, token) = plex::connect(&self.http, &cid, r).await.ok_or("Aucune connexion au serveur Plex ne répond.")?;
        self.secrets.set(&key_plex_server(machine), &token)?;
        let saved = srv.clone();
        self.update(|c| match c.plex_servers.iter_mut().find(|s| s.machine_id == machine) {
            Some(s) => *s = saved,
            None => c.plex_servers.push(saved),
        });
        Ok(plex::Conn { machine_id: srv.machine_id, uri: srv.uri, token })
    }

    async fn plex_send(&self, source_id: &str, method: Method, path: &str) -> Res<Value> {
        let m = plex::machine_of(source_id).ok_or("Source Plex invalide.")?;
        let cid = self.cfg().client_id;
        let c = self.plex_conn(m)?;
        let t = Instant::now();
        match plex::send(&self.http, &cid, &c, method.clone(), path).await {
            Ok(v) => {
                self.note_latency(source_id, t);
                Ok(v)
            }
            Err(f) if f.net => {
                let c = self.reconnect(m).await.map_err(|_| CoreError::msg(f.msg.clone()))?;
                Ok(plex::send(&self.http, &cid, &c, method, path).await?)
            }
            Err(f) => Err(f.into()),
        }
    }

    async fn plex_get(&self, source_id: &str, path: &str) -> Res<Value> {
        self.plex_send(source_id, Method::GET, path).await
    }

    /// Section d'un artiste (librarySectionID de ses métadonnées).
    async fn section_of_artist(&self, source_id: &str, id: &str) -> Res<String> {
        let v = self.plex_get(source_id, &format!("/library/metadata/{id}")).await?;
        let sec = util::s(&v["MediaContainer"], "librarySectionID");
        let sec = if sec.is_empty() { plex::items(&v).first().map(|m| util::s(m, "librarySectionID")).unwrap_or_default() } else { sec };
        if sec.is_empty() {
            return Err(CoreError::msg("Bibliothèque de l'artiste introuvable."));
        }
        Ok(sec)
    }

    /* ───────── Subsonic ───────── */

    fn ss_conn(&self, id: &str) -> Res<subsonic::Conn> {
        let s = {
            let c = self.cfg.lock().unwrap();
            c.subsonic.iter().find(|s| s.id == id).cloned()
        }
        .ok_or("Source Subsonic inconnue.")?;
        if s.auth == subsonic::REVOKED {
            return Err(CoreError::msg("Accès révoqué par le serveur : reconnectez la source (Réglages › Sources)."));
        }
        let secret = self.secrets.get(&key_subsonic(id)).ok_or("Mot de passe introuvable dans le trousseau : ajoutez la source à nouveau.")?;
        let legacy = self.legacy.lock().unwrap().contains(&s.url);
        Ok(subsonic::Conn { id: s.id, base: s.url, user: s.username, secret, legacy, salt: self.salt.clone(), apikey: s.auth == "apikey" })
    }

    async fn ss_call(&self, id: &str, endpoint: &str, extra: &[(&str, String)]) -> Res<Value> {
        let c = self.ss_conn(id)?;
        let t = Instant::now();
        let r = self.ss_call_with(c, endpoint, extra).await;
        if r.is_ok() {
            self.note_latency(id, t);
        }
        r
    }

    /// Appel avec repli « mot de passe hexadécimal » si le serveur refuse le jeton (erreur 41).
    async fn ss_call_with(&self, c: subsonic::Conn, endpoint: &str, extra: &[(&str, String)]) -> Res<Value> {
        match subsonic::call(&self.http, &c, endpoint, extra).await {
            Err(f) if f.code == 41 && !c.legacy && !c.apikey => {
                self.legacy.lock().unwrap().insert(c.base.clone());
                let c = subsonic::Conn { legacy: true, ..c };
                Ok(subsonic::call(&self.http, &c, endpoint, extra).await?)
            }
            // Clé d'API révoquée (gregoarr › Appareils connectés) : on l'efface du trousseau et
            // la source propose « Se reconnecter ».
            Err(f) if f.code == 44 && c.apikey => {
                self.revoke_subsonic(&c.id);
                Err(CoreError::msg("Accès révoqué par le serveur : reconnectez la source (Réglages › Sources)."))
            }
            r => Ok(r?),
        }
    }

    fn revoke_subsonic(&self, id: &str) {
        if !self.cfg().subsonic.iter().any(|s| s.id == id) {
            return;
        }
        self.secrets.delete(&key_subsonic(id));
        self.update(|c| {
            if let Some(s) = c.subsonic.iter_mut().find(|s| s.id == id) {
                s.auth = subsonic::REVOKED.into();
            }
        });
    }

    /// Enregistre une source Subsonic après un test (ping) : secret dans le trousseau, le reste
    /// dans la config. `relink` : une source révoquée de même adresse est reprise (même
    /// identifiant, donc mêmes bibliothèques) au lieu d'en créer une seconde.
    async fn save_subsonic(&self, base: String, user: String, secret: String, name: String, apikey: bool, relink: bool) -> Res<SourceInfo> {
        let existing = relink.then(|| self.cfg().subsonic.into_iter().find(|s| s.url == base && s.auth == subsonic::REVOKED)).flatten();
        let id = existing.as_ref().map(|s| s.id.clone()).unwrap_or_else(|| format!("ss-{}", &uuid::Uuid::new_v4().simple().to_string()[..10]));
        let conn = subsonic::Conn { id: id.clone(), base: base.clone(), user: user.clone(), secret: secret.clone(), legacy: false, salt: self.salt.clone(), apikey };
        let ping = self.ss_call_with(conn, "ping", &[]).await?;
        let cfg = subsonic::SubCfg {
            id: id.clone(),
            name: match &existing {
                Some(s) => s.name.clone(),
                None => subsonic::display_name(&name, &base, &util::s(&ping, "type")),
            },
            url: base,
            username: user,
            auth: if apikey { "apikey".into() } else { String::new() },
            off: existing.as_ref().map(|s| s.off.clone()).unwrap_or_default(),
            adopted: existing.as_ref().is_some_and(|s| s.adopted),
        };
        self.secrets.set(&key_subsonic(&id), &secret)?;
        let saved = cfg.clone();
        self.update(move |c| match c.subsonic.iter_mut().find(|s| s.id == saved.id) {
            Some(s) => *s = saved,
            None => c.subsonic.push(saved),
        });
        Ok(SourceInfo { id: cfg.id, kind: SourceKind::Subsonic, detail: format!("{} · {}", cfg.url, cfg.username), name: cfg.name, relink_url: None })
    }

    /// POST JSON vers le service gregoarr (sans cookie) : statut HTTP et corps.
    async fn link_post(&self, base: &str, path: &str, body: Value) -> Res<(u16, Value)> {
        let r = self
            .http
            .post(format!("{base}{path}"))
            .json(&body)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| CoreError::msg(format!("Service injoignable : {}", e.without_url())))?;
        let status = r.status().as_u16();
        Ok((status, r.json().await.unwrap_or(Value::Null)))
    }

    /* ───────── Vues ───────── */

    async fn home(&self, library_id: &str) -> Res<Vec<Shelf>> {
        match parse_library(library_id)? {
            Lib::Plex { source, section } => {
                // (id, titre, tri, champ qui doit être non nul)
                let specs: [(&str, &str, &str, Option<&str>); 5] = [
                    ("recent-added", "Ajouts récents", "addedAt:desc", None),
                    ("recent-played", "Écoutés récemment", "lastViewedAt:desc", Some("lastViewedAt")),
                    ("most-played", "Les plus écoutés", "viewCount:desc", Some("viewCount")),
                    ("top-rated", "Les mieux notés", "userRating:desc", Some("userRating")),
                    ("random", "À découvrir", "random", None),
                ];
                let jobs = specs.iter().map(|(id, title, sort, need)| {
                    let path = format!("/library/sections/{section}/all?type=9&sort={sort}&{}", plex::page(0, 24));
                    let source = source.clone();
                    async move {
                        let v = self.plex_get(&source, &path).await?;
                        let albums = plex::items(&v)
                            .iter()
                            .filter(|m| need.is_none_or(|k| util::f(m, k) > 0.0))
                            .map(|m| plex::album(m, &source))
                            .collect::<Vec<_>>();
                        Ok::<_, CoreError>(Shelf { id: id.to_string(), title: title.to_string(), albums })
                    }
                });
                shelves(futures::future::join_all(jobs).await)
            }
            Lib::Subsonic { source } => {
                let specs = [
                    ("recent-added", "Ajouts récents", "newest"),
                    ("recent-played", "Écoutés récemment", "recent"),
                    ("most-played", "Les plus écoutés", "frequent"),
                    ("liked", "Albums aimés", "starred"),
                    ("top-rated", "Les mieux notés", "highest"),
                    ("random", "À découvrir", "random"),
                ];
                let jobs = specs.iter().map(|(id, title, ty)| {
                    let source = source.clone();
                    async move {
                        let r = self.ss_call(&source, "getAlbumList2", &[("type", ty.to_string()), ("size", "24".into())]).await?;
                        Ok::<_, CoreError>(Shelf { id: id.to_string(), title: title.to_string(), albums: subsonic::album_list(&r, &source) })
                    }
                });
                shelves(futures::future::join_all(jobs).await)
            }
        }
    }

    /// Albums triés et filtrés (voir browse.rs pour les correspondances Plex / Subsonic).
    async fn albums(&self, library_id: &str, sort: AlbumSort, filter: &AlbumFilter, offset: u32, limit: u32) -> Res<Vec<Album>> {
        match parse_library(library_id)? {
            Lib::Plex { source, section } => {
                let path = format!("/library/sections/{section}/all?type=9&sort={}{}&{}", browse::plex_album_sort(sort), browse::plex_album_filter(filter), plex::page(offset, limit));
                Ok(plex::albums_of(&self.plex_get(&source, &path).await?, &source))
            }
            Lib::Subsonic { source } => {
                let mut p = vec![("size", limit.min(500).to_string()), ("offset", offset.to_string())];
                p.extend(browse::subsonic_album_params(sort, filter));
                Ok(browse::subsonic_albums(&self.ss_call(&source, "getAlbumList2", &p).await?, &source, filter))
            }
        }
    }

    async fn artists(&self, library_id: &str, offset: u32, limit: u32) -> Res<Vec<Artist>> {
        match parse_library(library_id)? {
            Lib::Plex { source, section } => {
                let path = format!("/library/sections/{section}/all?type=8&sort=titleSort&{}", plex::page(offset, limit));
                Ok(plex::artists_of(&self.plex_get(&source, &path).await?, &source))
            }
            Lib::Subsonic { source } => {
                // getArtists renvoie tout d'un coup : pagination locale.
                let r = self.ss_call(&source, "getArtists", &[]).await?;
                Ok(subsonic::artist_index(&r)
                    .into_iter()
                    .skip(offset as usize)
                    .take(limit as usize)
                    .map(|a| subsonic::artist(a, &source))
                    .collect())
            }
        }
    }

    async fn server_lyrics(&self, t: &Track) -> Res<Option<Lyrics>> {
        let id = check_id(&t.id)?;
        if let Some(m) = plex::machine_of(&t.source_id) {
            let v = self.plex_get(&t.source_id, &format!("/library/metadata/{id}")).await?;
            let Some(key) = plex::lyric_stream_key(&v) else { return Ok(None) };
            if !key.starts_with("/library/streams/") {
                return Ok(None);
            }
            let c = self.plex_conn(m)?;
            let raw = plex::get_text(&self.http, &self.cfg().client_id, &c, &key).await?;
            return Ok(lyrics::parse_plex(&raw));
        }
        if let Ok(r) = self.ss_call(&t.source_id, "getLyricsBySongId", &[("id", id.to_string())]).await {
            if let Some(l) = lyrics::parse_subsonic_structured(&r) {
                return Ok(Some(l));
            }
        }
        let r = self.ss_call(&t.source_id, "getLyrics", &[("artist", t.artist.clone()), ("title", t.title.clone())]).await?;
        Ok(lyrics::parse_subsonic_plain(&r))
    }

    /* ───────── Écoutes ───────── */

    fn save_listen_queues(&self) {
        for (q, file) in [(&self.listen_queue, "listens-queue.json"), (&self.source_queue, "listens-queue-source.json")] {
            let q = q.lock().unwrap().clone();
            store::write_json(&self.dir.join(file), &q);
        }
    }

    /// Envoie les files par lots, chacune à son serveur ; rien si l'option est coupée ou si un
    /// envoi est en cours. Un serveur en panne ne retient pas les écoutes de l'autre.
    async fn flush_listens(&self) {
        if self.flushing.swap(true, Ordering::SeqCst) {
            return;
        }
        self.flush_side(greg::Side::Source).await;
        self.flush_side(greg::Side::Legacy).await;
        self.flushing.store(false, Ordering::SeqCst);
    }

    async fn flush_side(&self, side: greg::Side) {
        let c = self.cfg();
        let (queue, on) = match side {
            greg::Side::Source => (&self.source_queue, c.from_source("plays")),
            greg::Side::Legacy => (&self.listen_queue, c.from_legacy("plays")),
        };
        if !on || queue.lock().unwrap().is_empty() {
            return;
        }
        let failed = |e: String| {
            self.update(|c| match side {
                greg::Side::Source => c.gregoarr_sent.last_error = e,
                greg::Side::Legacy => c.listens.last_error = e,
            })
        };
        let s = match self.service(side) {
            Ok(Some(s)) => s,
            Ok(None) => return,
            Err(e) => return failed(e.to_string()),
        };
        loop {
            let batch: Vec<Listen> = queue.lock().unwrap().iter().take(listens::BATCH).cloned().collect();
            if batch.is_empty() {
                return;
            }
            match listens::post(&self.http, &s, &batch).await {
                Ok(v) => {
                    {
                        let mut q = queue.lock().unwrap();
                        let n = batch.len().min(q.len());
                        q.drain(..n);
                    }
                    self.save_listen_queues();
                    let added = v["added"].as_u64().unwrap_or(0);
                    self.update(|c| match side {
                        greg::Side::Source => c.gregoarr_sent = greg::Sent { last_ok: now(), last_error: String::new(), total: c.gregoarr_sent.total + added },
                        greg::Side::Legacy => {
                            c.listens.last_ok = now();
                            c.listens.last_error.clear();
                            c.listens.sent_total += added;
                        }
                    });
                }
                Err(e) => return failed(e),
            }
        }
    }
}

/// Rangées non vides ; erreur seulement si toutes ont échoué.
fn shelves(results: Vec<Res<Shelf>>) -> Res<Vec<Shelf>> {
    let mut first_err = None;
    let mut out = Vec::new();
    for r in results {
        match r {
            Ok(s) if !s.albums.is_empty() => out.push(s),
            Ok(_) => {}
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    match (out.is_empty(), first_err) {
        (true, Some(e)) => Err(e),
        _ => Ok(out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::tests::MemStore;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("larsen-core-test-{name}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn library_ids() {
        assert_eq!(parse_library("plex:abc/3").unwrap(), Lib::Plex { source: "plex:abc".into(), section: "3".into() });
        assert_eq!(parse_library("ss-12").unwrap(), Lib::Subsonic { source: "ss-12".into() });
        assert!(parse_library("plex:abc").is_err());
        assert!(parse_library("plex:abc/3/../x").is_err());
        assert!(parse_library("autre").is_err());
        assert!(check_id("1234").is_ok());
        assert!(check_id("../x/y").is_err());
        assert!(check_id("").is_err());
    }

    #[test]
    fn reglages_illisibles_au_demarrage() {
        let dir = temp_dir("locked");
        let p = dir.join("config.json");
        std::fs::create_dir(&p).unwrap(); // présent, mais illisible
        let core = LarsenCore::new(dir.to_string_lossy().into(), Arc::new(MemStore::default()));
        core.set_lrclib(true);
        assert!(p.is_dir(), "rien n'a été écrasé");
        std::fs::remove_dir(&p).unwrap();
        std::fs::write(&p, r#"{"client_id":"cid","listens":{"url":"https://musique.example"}}"#).unwrap();
        assert_eq!(core.listens_status().url, "https://musique.example", "relus sans relancer l'app");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn revoked_api_key() {
        let dir = temp_dir("revoked");
        let core = LarsenCore::new(dir.to_string_lossy().into(), Arc::new(MemStore::default()));
        core.inner.secrets.set(&key_subsonic("ss-g"), "abcdefghijklmnopqrstuv23").unwrap();
        core.inner.update(|c| c.subsonic.push(subsonic::SubCfg { id: "ss-g".into(), name: "gregoarr".into(), url: "https://music.example.com".into(), username: "alice".into(), auth: "apikey".into(), ..Default::default() }));
        assert_eq!(core.sources()[0].relink_url, None);
        assert!(core.inner.ss_conn("ss-g").unwrap().apikey);

        // Erreur Subsonic 44 : clé effacée du trousseau, source à reconnecter (même adresse).
        core.inner.revoke_subsonic("ss-g");
        assert_eq!(core.inner.secrets.get(&key_subsonic("ss-g")), None);
        let s = &core.sources()[0];
        assert_eq!(s.relink_url.as_deref(), Some("https://music.example.com"));
        assert!(s.detail.contains("révoqué"));
        assert!(core.inner.ss_conn("ss-g").is_err());
        core.inner.revoke_subsonic("inconnue");
        assert_eq!(core.sources().len(), 1);
    }

    #[test]
    fn persistence_without_secrets_on_disk() {
        let dir = temp_dir("persist");
        let mem = Arc::new(MemStore::default());
        let core = LarsenCore::new(dir.to_string_lossy().into(), mem.clone());
        assert!(!core.has_sources());
        let cid = core.inner.cfg().client_id;
        assert_eq!(cid.len(), 36, "identifiant client Plex tiré au premier lancement");

        // Une source Subsonic écrite comme le ferait subsonic_add (sans réseau).
        core.inner.secrets.set(&key_subsonic("ss-1"), "motdepasse-secret").unwrap();
        core.inner.update(|c| c.subsonic.push(subsonic::SubCfg { id: "ss-1".into(), name: "Salon".into(), url: "http://nas:4533".into(), username: "alice".into(), auth: String::new(), ..Default::default() }));
        core.set_lrclib(true);
        core.set_max_bitrate(1000);
        assert_eq!(core.preferences(), Preferences { lrclib: true, max_bitrate: 320, max_bitrate_cellular: None });
        core.set_cellular(true);
        assert_eq!(core.active_bitrate(), 320, "sans réglage propre, comme en Wi-Fi");
        core.set_max_bitrate_cellular(Some(128));
        assert_eq!(core.active_bitrate(), 128);
        core.set_cellular(false);
        assert_eq!(core.active_bitrate(), 320);
        assert_eq!(core.libraries().len(), 1);
        assert_eq!(core.sources()[0].kind, SourceKind::Subsonic);

        // Flux et pochette Subsonic construits côté Rust avec le secret du trousseau.
        let t = Track {
            uid: "ss-1|tr-1".into(), source_id: "ss-1".into(), id: "tr-1".into(), title: "T".into(), artist: "A".into(), album: "B".into(),
            album_id: None, artist_id: None, duration_ms: 1000, track_number: 1, disc_number: 1, artwork: None, rating: 0, liked: false,
            part_key: None, codec: "flac".into(), bitrate: 0, guid: None, mbid: None, gain_db: None, album_gain_db: None, peak: None, album_peak: None, playlist_item_id: None,
        };
        let s = runtime().block_on(core.stream(t.clone())).unwrap();
        assert!(s.url.starts_with("http://nas:4533/rest/stream.view?") && s.url.contains("maxBitRate=320"));

        let q = SavedQueue { tracks: vec![t], index: 0, position: 12.5, shuffle: true, repeat_mode: RepeatMode::All };
        runtime().block_on(core.save_queue(q.clone()));

        let disk = std::fs::read_to_string(dir.join("config.json")).unwrap();
        assert!(!disk.contains("motdepasse-secret"), "aucun secret dans config.json");

        // Relance : tout est relu.
        let again = LarsenCore::new(dir.to_string_lossy().into(), mem.clone());
        assert_eq!(again.inner.cfg().client_id, cid);
        assert_eq!(runtime().block_on(again.load_queue()), Some(q));
        assert!(again.has_sources());

        again.remove_source("ss-1".into());
        assert!(!again.has_sources());
        assert!(mem.0.lock().unwrap().is_empty(), "secret effacé du trousseau");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn listens_queue_only_when_enabled() {
        let dir = temp_dir("listens");
        let core = LarsenCore::new(dir.to_string_lossy().into(), Arc::new(MemStore::default()));
        let l = Listen { at: "2026-12-16T10:00:00Z".into(), artist: "Air".into(), title: "Venus".into(), album: None, duration: Some(240), listened: 200 };
        runtime().block_on(core.listen_add(l.clone(), "plex:m".into())).unwrap();
        assert_eq!(core.listens_status().pending, 0, "option coupée : rien n'est gardé");
        // Option active mais adresse injoignable (port fermé) : l'écoute reste en file.
        runtime().block_on(core.listens_configure("gregoarr".into(), true, true, true, "http://127.0.0.1:9".into(), Some("cle".into()))).unwrap();
        runtime().block_on(core.listen_add(l, "plex:m".into())).unwrap();
        let st = core.listens_status();
        assert!(st.enabled && st.has_key);
        assert_eq!(st.pending, 1);
        assert!(!st.last_error.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn manual_plex_server_survives_sign_out() {
        let dir = temp_dir("manual");
        let mem = Arc::new(MemStore::default());
        let core = LarsenCore::new(dir.to_string_lossy().into(), mem.clone());
        // Un serveur du compte et un serveur ajouté à la main (comme plex_add_manual, sans réseau).
        let lib = |m: &str| Library { id: format!("plex:{m}/1"), source_id: format!("plex:{m}"), kind: SourceKind::Plex, title: "Musique".into(), server_name: m.into(), owned: true };
        core.inner.secrets.set(KEY_PLEX_ACCOUNT, "compte").unwrap();
        core.inner.secrets.set(&key_plex_server("acc"), "t1").unwrap();
        core.inner.secrets.set(&key_plex_server("man"), "t2").unwrap();
        core.inner.update(|c| {
            c.plex_signed_in = true;
            c.plex_servers.push(plex::Server { machine_id: "acc".into(), name: "Maison".into(), uri: "http://a".into(), owned: true, kind: "local".into() });
            c.plex_servers.push(plex::Server { machine_id: "man".into(), name: "Salon".into(), uri: "http://b".into(), owned: true, kind: "manual".into() });
            c.plex_libraries = vec![lib("acc"), lib("man")];
        });
        assert_eq!(core.sources().len(), 2, "compte Plex + serveur manuel");
        core.plex_sign_out();
        assert!(core.has_sources());
        assert_eq!(core.libraries(), vec![lib("man")]);
        assert_eq!(core.sources()[0].id, "plex:man");
        assert_eq!(mem.0.lock().unwrap().len(), 1, "seul le jeton du serveur manuel reste");
        core.remove_source("plex:man".into());
        assert!(!core.has_sources() && core.libraries().is_empty());
        assert!(mem.0.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn shelves_errors() {
        let ok = Shelf { id: "a".into(), title: "A".into(), albums: vec![] };
        assert_eq!(shelves(vec![Ok(ok.clone()), Err(CoreError::msg("x"))]).unwrap_err(), CoreError::msg("x"));
        assert!(shelves(vec![Ok(ok)]).unwrap().is_empty());
    }
}
