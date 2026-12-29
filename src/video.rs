//! Vidéo (films, séries, animés) — bureau seulement.
//!
//! Le serveur est un gregoarr déjà ajouté comme source Subsonic : son API lecteur
//! (`/api/player/v1/…`, crate `larsen-video`) accepte le même secret (mot de passe
//! d'application), envoyé en « Bearer ». Pour ne jamais envoyer ce secret à un autre serveur,
//! seules les sources actives dont le ping Subsonic a annoncé le type « gregoarr » sont
//! sondées (`subsonic::access`).
//!
//! La page n'a ni le secret ni les URL de flux : elle appelle `video_get` (liste blanche,
//! lecture seule) ; les URL d'images, rendues absolues ici, portent leur propre jeton et sont
//! chargées directement par la webview.
//!
//! Lecture : mpv dans sa propre fenêtre, piloté par son IPC JSON (`larsen_video::player`).
//! `video_play` appelle /playback, garde l'URL de flux de ce côté et la passe à mpv par l'IPC ;
//! la page pilote avec `video_ctl` et suit l'évènement `onde://video` :
//! `{ type: "state" | "tracks" | "chapters" | "loaded" | "error" | "ended" | "closed", … }`.
//! mpv est tué à la sortie de Larsen ([`shutdown`]) : aucun processus orphelin.

use crate::{subsonic, vlib, App};
use larsen_video::api::{self, ApiError, Client, Item, Playback};
use larsen_video::mpv::install;
use larsen_video::mpv::process::{self, Options, Surface};
use larsen_video::player::{command_from_json, Command, Event, MpvIpc, PlayerChapter, PlayerState, PlayerTrack, SubSpec, SubStyle, VideoPlayer};
use larsen_video::session::{Action, Session};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::mpsc::UnboundedReceiver;

mod mix;

/// Type de serveur annoncé par le ping Subsonic de gregoarr.
const SERVER_TYPE: &str = "gregoarr";
/// Durée de validité d'une détection (les changements de sources la refont).
const DETECT_TTL: Duration = Duration::from_secs(300);
const MAIN: &str = "main";
const EVENT: &str = "onde://video";
const MPV_MISSING: &str = "mpv introuvable";
/// Avancement de l'installation de mpv : `{ phase, done, total }`.
const INSTALL_EVENT: &str = "onde://video-install";
/// L'archive officielle installable est celle de Windows 64 bits (x86).
const INSTALLABLE: bool = cfg!(all(windows, target_arch = "x86_64"));
const NO_SESSION: &str = "Aucune lecture vidéo en cours.";
const IMPOSSIBLE: &str = "Lecture impossible sur cet appareil";
/// Attente à la sortie de Larsen, après l'envoi de `quit` à mpv.
const QUIT_WAIT: Duration = Duration::from_millis(150);

/// Source gregoarr sondée : sert-elle la vidéo à ce compte ?
#[derive(Clone, Serialize)]
pub struct Detected {
    /// Identifiant de la source Subsonic (« ss-… »).
    pub source: String,
    pub name: String,
    /// L'API lecteur répond et le compte a la permission vidéo.
    pub available: bool,
    /// 403 : compte sans permission vidéo.
    pub forbidden: bool,
    pub error: String,
    pub version: String,
    pub username: String,
    /// Ce que le serveur sait faire (`features` de /server) : « credits », « related », « state »…
    pub features: Vec<String>,
    /// Adresse en `http://` hors réseau privé : le mot de passe d'application circule en clair.
    pub unencrypted: bool,
    /// Le dernier essai a échoué sur le réseau (serveur injoignable).
    #[serde(skip)]
    network: bool,
}

/// Lecture en cours : la séance, ce que la page en sait, et le dernier état du lecteur.
struct Live {
    session: Session,
    /// Source dont vient le titre (pour redemander /playback).
    source: String,
    title: String,
    /// Ce que `video_play` a rendu à la page (sans URL de flux).
    info: Value,
    state: PlayerState,
    tracks: Vec<PlayerTrack>,
    chapters: Vec<PlayerChapter>,
    /// Titre lu depuis un serveur Plex : de quoi lui signaler la position.
    plex: Option<mix::PlexLive>,
    /// Titre lu depuis gregoarr : de quoi lui envoyer la position.
    greg: Option<mix::GregLive>,
    /// Fichier hors ligne : (type, référence, durée), pour envoyer l'état au retour du réseau.
    local: Option<(String, String, i64)>,
    /// Pistes (audio, sous-titres) choisies avant de lancer, pas encore appliquées.
    picks: (Option<mix::TrackPick>, Option<mix::TrackPick>),
}

pub struct Video {
    /// Dossier de configuration de l'application (dossier de mpv, socket de l'IPC).
    dir: PathBuf,
    /// Dossier de données local de l'application : le mpv installé par Larsen y vit (`install`).
    local: PathBuf,
    /// Installation de mpv en cours : son drapeau d'annulation.
    install: Mutex<Option<Arc<AtomicBool>>>,
    /// Client HTTP de la vidéo : sans redirections (le client partagé de l'application les suit).
    http: reqwest::Client,
    servers: Mutex<Vec<Detected>>,
    checked: Mutex<Option<Instant>>,
    /// Un seul lancement de lecture à la fois.
    gate: futures::lock::Mutex<()>,
    player: Mutex<Option<Arc<MpvIpc>>>,
    live: Mutex<Option<Live>>,
    /// Version de mpv déjà lue : (chemin, version).
    mpv_version: Mutex<Option<(PathBuf, String)>>,
    /// Serveurs Plex qui servent de la vidéo, et le catalogue commun (voir `mix`).
    plex: Mutex<mix::PlexCache>,
    catalog: futures::lock::Mutex<Option<mix::Catalog>>,
}

impl Video {
    pub fn new(dir: PathBuf, local: PathBuf) -> Self {
        // Restes d'une installation de mpv interrompue par un arrêt brutal.
        install::clean(&local);
        Self {
            dir,
            local,
            install: Default::default(),
            http: api::http(),
            servers: Default::default(),
            checked: Default::default(),
            gate: Default::default(),
            player: Default::default(),
            live: Default::default(),
            mpv_version: Default::default(),
            plex: Default::default(),
            catalog: Default::default(),
        }
    }

    /// mpv à lancer : chemin des Réglages, puis celui installé par Larsen, puis celui du système.
    fn mpv_exe(&self, app: &App) -> Option<PathBuf> {
        process::find(&app.snapshot().video.mpv_path, Some(&install::dir(&self.local)))
    }

    /// Le lecteur utilisable : ni fermé, ni en train de se fermer (`quit` envoyé).
    fn current(&self) -> Option<Arc<MpvIpc>> {
        self.player.lock().unwrap().clone().filter(|p| !p.is_closed())
    }

    /// Ferme mpv tout de suite (sortie de l'application) : `quit` par l'IPC, puis le processus
    /// est tué. `true` s'il y avait un lecteur.
    fn kill(&self) -> bool {
        *self.live.lock().unwrap() = None;
        match self.player.lock().unwrap().take() {
            Some(p) => {
                p.kill();
                true
            }
            None => false,
        }
    }

    /// Le lecteur `player` est fermé : s'il est encore le lecteur courant, il est retiré avec sa
    /// séance, sous le même verrou que la comparaison (un lecteur lancé entre-temps n'est pas touché).
    fn release(&self, player: &Arc<MpvIpc>) -> bool {
        let mut cur = self.player.lock().unwrap();
        if !cur.as_ref().is_some_and(|p| Arc::ptr_eq(p, player)) {
            return false;
        }
        *cur = None;
        *self.live.lock().unwrap() = None;
        true
    }
}

/// À appeler sur tous les chemins de sortie de Larsen (fin de la boucle d'évènements, « Quitter »
/// de la zone de notification, redémarrage après mise à jour) : mpv ne survit pas à Larsen.
pub fn shutdown(app: &AppHandle) {
    if let Some(v) = app.try_state::<Video>() {
        if v.kill() {
            // Le temps que `quit` parte par l'IPC (un relais tué ne ferme pas le mpv qu'il a lancé).
            std::thread::sleep(QUIT_WAIT);
        }
    }
}

fn emit(handle: &AppHandle, payload: Value) {
    let _ = handle.emit_to(MAIN, EVENT, payload);
}

/* ───────────────────────── Serveurs ───────────────────────── */

/// Sonde `/server` sur chaque source gregoarr active.
async fn detect(app: &App, v: &Video) -> Vec<Detected> {
    let urls = app.snapshot().sources;
    let jobs = subsonic::of_type(app, SERVER_TYPE).into_iter().map(|(id, name)| {
        let unencrypted = urls.iter().find(|s| s.id == id).is_some_and(|s| api::unencrypted(&s.url));
        let known_sid = urls.iter().find(|s| s.id == id).map(|s| s.sid.clone());
        async move {
            let mut d = Detected { source: id.clone(), name, available: false, forbidden: false, error: String::new(), version: String::new(), username: String::new(), features: Vec::new(), unencrypted, network: false };
            let res = match client_of(app, v, &id).await {
                Ok(c) => c.server().await.map_err(|e| (matches!(e, ApiError::Forbidden), matches!(e, ApiError::Network(_)), matches!(e, ApiError::Unauthorized), e.to_string())),
                Err(e) => Err((false, false, false, e)),
            };
            // 401 : la clé de l'appareil a été retirée dans gregoarr. Elle quitte le trousseau,
            // et la source propose « Se reconnecter » (Réglages › Sources).
            if matches!(res, Err((_, _, true, _))) {
                subsonic::revoke(app, &id).await;
            }
            let res = res.map_err(|(f, n, _, e)| (f, n, e));
            match res {
                Ok(s) => {
                    d.available = true;
                    // Identifiant d'instance : retenu (ou effacé s'il n'est plus annoncé) pour les liens.
                    let sid = crate::open::valid_sid(&s.sid).then(|| s.sid.clone()).unwrap_or_default();
                    if known_sid.as_ref().is_some_and(|k| *k != sid) {
                        let _ = app.update(|c| {
                            if let Some(x) = c.sources.iter_mut().find(|x| x.id == id) {
                                x.sid = sid;
                            }
                        });
                    }
                    d.version = s.version;
                    d.username = s.user.username;
                    d.features = s.features;
                }
                Err((forbidden, network, e)) => {
                    d.forbidden = forbidden;
                    d.network = network;
                    d.error = e;
                }
            }
            d
        }
    });
    futures::future::join_all(jobs).await
}

async fn client_of(app: &App, v: &Video, source: &str) -> Result<Client, String> {
    let (url, secret) = subsonic::access(app, source, SERVER_TYPE).await?;
    Client::new(v.http.clone(), &url, &secret).map_err(String::from)
}

/// Serveur vidéo actif : celui des Réglages s'il répond, sinon le premier qui répond.
fn active(app: &App, servers: &[Detected]) -> Option<String> {
    let cfg = app.snapshot().video;
    if cfg.off {
        return None;
    }
    let ok = |d: &&Detected| d.available;
    servers.iter().filter(ok).find(|d| d.source == cfg.source).or_else(|| servers.iter().find(ok)).map(|d| d.source.clone())
}

async fn servers(app: &App, v: &Video, refresh: bool) -> Vec<Detected> {
    // Une source ajoutée, retirée ou désactivée depuis la dernière détection la périme.
    let known = subsonic::of_type(app, SERVER_TYPE);
    let fresh = {
        let cached = v.servers.lock().unwrap();
        !refresh
            && v.checked.lock().unwrap().is_some_and(|t| t.elapsed() < DETECT_TTL)
            && cached.len() == known.len()
            && cached.iter().all(|d| known.iter().any(|(id, _)| *id == d.source))
    };
    if !fresh {
        let mut found = detect(app, v).await;
        let mut cached = v.servers.lock().unwrap();
        // Serveur injoignable cette fois-ci : s'il servait la vidéo, elle ne disparaît pas de
        // l'application (ses vues diront qu'il est injoignable).
        for d in found.iter_mut().filter(|d| d.network) {
            if let Some(old) = cached.iter().find(|o| o.source == d.source && o.available) {
                d.available = true;
                d.version = old.version.clone();
                d.username = old.username.clone();
                d.features = old.features.clone();
            }
        }
        *cached = found;
        drop(cached);
        *v.checked.lock().unwrap() = Some(Instant::now());
    }
    v.servers.lock().unwrap().clone()
}

async fn active_client(app: &App, v: &Video) -> Result<(String, Client), String> {
    let list = servers(app, v, false).await;
    let source = active(app, &list).ok_or("Aucun serveur vidéo.")?;
    let c = client_of(app, v, &source).await?;
    Ok((source, c))
}

/* ───────────────────────── Vidéo dans la fenêtre de Larsen (Windows) ───────────────────────── */

/// mpv dessine dans la fenêtre principale (`--wid`) ; sa fenêtre enfant est rangée sous la WebView2.
mod embed {
    use tauri::{AppHandle, Manager};

    #[cfg(windows)]
    pub fn host(handle: &AppHandle) -> Option<isize> {
        handle.get_webview_window(super::MAIN).and_then(|w| w.hwnd().ok()).map(|h| h.0 as isize)
    }
    #[cfg(not(windows))]
    pub fn host(_: &AppHandle) -> Option<isize> {
        None
    }

    #[cfg(windows)]
    pub fn lower(parent: isize) {
        use std::ffi::c_void;
        #[link(name = "user32")]
        extern "system" {
            fn EnumChildWindows(parent: *mut c_void, cb: unsafe extern "system" fn(*mut c_void, isize) -> i32, l: isize) -> i32;
            fn GetClassNameW(h: *mut c_void, buf: *mut u16, n: i32) -> i32;
            fn SetWindowPos(h: *mut c_void, after: *mut c_void, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
        }
        unsafe extern "system" fn each(h: *mut c_void, _: isize) -> i32 {
            let mut b = [0u16; 64];
            let n = GetClassNameW(h, b.as_mut_ptr(), 64).max(0) as usize;
            if String::from_utf16_lossy(&b[..n]) == "mpv" {
                // HWND_BOTTOM, sans changer taille, position ni activation.
                SetWindowPos(h, 1 as *mut c_void, 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010);
            }
            1
        }
        unsafe {
            EnumChildWindows(parent as *mut c_void, each, 0);
        }
    }
    #[cfg(not(windows))]
    pub fn lower(_: isize) {}
}


/* ───────────────────────── mpv ───────────────────────── */

/// État de mpv pour les Réglages : trouvé ou non, chemin, version. Le seul programme exécuté
/// ici est un fichier nommé `mpv` ou `mpv.exe` (`process::find` ne rend rien d'autre), avec `--version`.
async fn mpv_info(app: &App, v: &Video) -> Value {
    let custom = app.snapshot().video.mpv_path;
    let own = install::installed(&v.local);
    // Ce que Larsen peut installer lui-même, et ce qu'il a déjà installé.
    let with_install = |mut o: Value, path: Option<&PathBuf>| {
        o["installable"] = json!(INSTALLABLE);
        o["installing"] = json!(v.install.lock().unwrap().is_some());
        o["own"] = json!(own.as_ref().is_some_and(|i| Some(&i.exe) == path));
        o["ownVersion"] = json!(own.as_ref().map(|i| i.version.as_str()).unwrap_or(""));
        o["pkg"] = json!({ "version": install::OFFICIAL.version, "size": install::OFFICIAL.size, "source": install::SOURCE, "license": install::LICENSE });
        o
    };
    let Some(path) = v.mpv_exe(app) else {
        return with_install(json!({ "found": false, "path": "", "version": "", "custom": !custom.trim().is_empty() }), None);
    };
    let cached = v.mpv_version.lock().unwrap().as_ref().filter(|(p, _)| *p == path).map(|(_, ver)| ver.clone());
    let version = match cached {
        Some(ver) => ver,
        None => {
            // Une réponse vide est gardée aussi (mpv n'est pas relancé à chaque appel) ; la version
            // lue par l'IPC au premier lancement la remplace.
            let ver = process::version(&path).await.unwrap_or_default();
            *v.mpv_version.lock().unwrap() = Some((path.clone(), ver.clone()));
            ver
        }
    };
    // `custom` : le chemin des Réglages est celui utilisé (sinon il ne désigne rien, ou est vide).
    let from_settings = process::custom_path(&custom).is_ok_and(|p| !p.is_empty());
    with_install(json!({ "found": true, "path": path.to_string_lossy(), "version": version, "custom": from_settings }), Some(&path))
}

/// Installe (ou met à jour) mpv dans le dossier de données de Larsen : téléchargement de
/// l'archive officielle, contrôle de son empreinte, extraction. Rend le nouvel état.
/// L'avancement part sur `onde://video-install`.
#[tauri::command]
pub async fn video_mpv_install(handle: AppHandle, app: State<'_, App>, v: State<'_, Video>) -> Result<Value, String> {
    if !INSTALLABLE {
        return Err("L’installation automatique n’existe que pour Windows 64 bits.".into());
    }
    // Une mise à jour remplace l'exécutable : pas pendant une lecture.
    if install::installed(&v.local).is_some() && v.current().is_some() {
        return Err(install::Error::Busy.into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut cur = v.install.lock().unwrap();
        if cur.is_some() {
            return Err("Installation déjà en cours.".into());
        }
        *cur = Some(cancel.clone());
    }
    // Un évènement par changement d'étape, à la fin de chacune, et au plus dix par seconde.
    let (t0, last) = (Instant::now(), Mutex::new((String::new(), 0u128)));
    let progress: install::Progress = Arc::new(move |phase, done, total| {
        let now = t0.elapsed().as_millis();
        let mut l = last.lock().unwrap();
        if l.0 == phase.name() && done < total && now < l.1 + 100 {
            return;
        }
        *l = (phase.name().to_string(), now);
        let _ = handle.emit(INSTALL_EVENT, json!({ "phase": phase.name(), "done": done, "total": total }));
    });
    let res = install::install(&install::client(), &install::OFFICIAL, &v.local, &cancel, progress).await;
    *v.install.lock().unwrap() = None;
    *v.mpv_version.lock().unwrap() = None;
    res?;
    Ok(status(&app, &v, false).await)
}

/// Annule l'installation en cours ; `video_mpv_install` rend alors « Installation annulée. ».
#[tauri::command]
pub fn video_mpv_cancel(v: State<'_, Video>) {
    if let Some(c) = v.install.lock().unwrap().as_ref() {
        c.store(true, Ordering::SeqCst);
    }
}

/// Désinstalle le mpv installé par Larsen (refusé pendant une lecture). Rend le nouvel état.
#[tauri::command]
pub async fn video_mpv_remove(app: State<'_, App>, v: State<'_, Video>) -> Result<Value, String> {
    if v.install.lock().unwrap().is_some() {
        return Err("Installation en cours.".into());
    }
    if v.current().is_some() {
        return Err(install::Error::Busy.into());
    }
    install::uninstall(&v.local)?;
    *v.mpv_version.lock().unwrap() = None;
    Ok(status(&app, &v, false).await)
}

fn sub_style(c: &crate::plex::SubCfg) -> SubStyle {
    SubStyle::new(c.scale, c.pos, &c.font, &c.color, c.boxed, c.force)
}

/// Le lecteur en cours, ou un mpv lancé pour l'occasion (avec la tâche qui suit ses évènements).
async fn ensure_player(handle: &AppHandle, app: &App, v: &Video, exe: PathBuf) -> Result<Arc<MpvIpc>, String> {
    if let Some(p) = v.current() {
        return Ok(p);
    }
    let cfg = app.snapshot().video;
    let opts = Options { config_dir: v.dir.clone(), ipc_path: String::new(), surface: Surface::Window, passthrough: cfg.passthrough, alang: cfg.alang, slang: cfg.slang, wid: embed::host(handle) };
    let host = opts.wid;
    let (p, rx) = MpvIpc::launch(&exe, opts).await?;
    // La fenêtre de mpv passe sous la page web (transparente à l'endroit de l'image).
    if let Some(h) = host {
        tauri::async_runtime::spawn(async move {
            for ms in [0u64, 300, 1000, 3000] {
                tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
                embed::lower(h);
            }
        });
    }
    if let Some(ver) = p.version().await {
        *v.mpv_version.lock().unwrap() = Some((exe, ver));
    }
    p.sub_style(&sub_style(&app.snapshot().video.sub)).await;
    let p = Arc::new(p);
    *v.player.lock().unwrap() = Some(p.clone());
    tauri::async_runtime::spawn(pump(handle.clone(), p.clone(), rx));
    Ok(p)
}

fn subs_of(pb: &Playback) -> Vec<SubSpec> {
    pb.external_subtitles.iter().filter(|s| !s.url.is_empty()).map(|s| SubSpec { url: s.url.clone(), title: s.label(), lang: s.language.clone() }).collect()
}

/// Suit les évènements d'un lecteur jusqu'à sa fermeture : les relaie à la page et applique
/// la séance (rechargement unique après une erreur de flux, fin de lecture).
async fn pump(handle: AppHandle, player: Arc<MpvIpc>, mut rx: UnboundedReceiver<Event>) {
    // Un autre lecteur a pris la place (celui-ci se fermait) : ses évènements ne comptent plus.
    let mine = |v: &Video| v.player.lock().unwrap().as_ref().is_some_and(|p| Arc::ptr_eq(p, &player));
    while let Some(ev) = rx.recv().await {
        let v = handle.state::<Video>();
        if !mine(&v) {
            break;
        }
        let mut picked: Vec<Command> = Vec::new();
        let action = {
            let mut live = v.live.lock().unwrap();
            match live.as_mut() {
                Some(l) => {
                    match &ev {
                        Event::State(s) => {
                            l.state = s.clone();
                            if let Some((machine, path)) = l.plex.as_mut().and_then(|p| p.tick(s)) {
                                mix::report(&handle, machine, path);
                            }
                            if let Some(g) = l.greg.as_mut() {
                                if g.tick(s) {
                                    mix::greg_report(&handle, g.clone(), s.position_ms, false, if s.paused { "paused" } else { "playing" });
                                }
                            }
                        }
                        Event::Tracks(t) => {
                            l.tracks = t.clone();
                            picked = mix::apply_picks(&mut l.picks, t);
                        }
                        Event::Chapters(c) => l.chapters = c.clone(),
                        _ => {}
                    }
                    l.session.on_event(&ev)
                }
                None => Action::None,
            }
        };
        match &ev {
            Event::State(s) => emit(&handle, json!({ "type": "state", "state": s })),
            Event::Tracks(t) => emit(&handle, json!({ "type": "tracks", "tracks": t })),
            Event::Chapters(c) => emit(&handle, json!({ "type": "chapters", "chapters": c })),
            Event::Loaded => emit(&handle, json!({ "type": "loaded" })),
            Event::Error(m) => emit(&handle, json!({ "type": "error", "message": m })),
            Event::Ended { .. } | Event::Closed => {}
        }
        for c in picked {
            let _ = player.send(c).await;
        }
        match action {
            Action::None => {}
            // Flux refusé (fichier remplacé : 410) : un seul nouvel appel à /playback.
            Action::Reload { position_ms } => {
                if let Err(e) = reload(&handle, &player, position_ms).await {
                    finish(&handle, &player, "error", Some(e)).await;
                }
            }
            Action::Finish { reason, error } => finish(&handle, &player, &reason, error).await,
        }
        if ev == Event::Closed {
            break;
        }
    }
    if handle.state::<Video>().release(&player) {
        emit(&handle, json!({ "type": "closed" }));
    }
    player.kill();
}

/// Fin de séance : la page est prévenue, puis mpv est fermé (sa fenêtre ne reste pas ouverte au repos).
async fn finish(handle: &AppHandle, player: &MpvIpc, reason: &str, error: Option<String>) {
    let old = handle.state::<Video>().live.lock().unwrap().take();
    plex_end(handle, old, reason == "eof");
    if reason != "closed" {
        emit(handle, json!({ "type": "ended", "reason": reason, "error": error.map(|e| player.scrub(&e)) }));
        let _ = player.send(Command::Stop).await;
    }
}

/// Lecture qui s'arrête : sa dernière position part vers le serveur, ou « vu » à 90 % de la durée.
fn plex_end(handle: &AppHandle, live: Option<Live>, eof: bool) {
    if let Some(l) = live {
        let at = l.session.position_ms();
        if let Some(p) = l.plex {
            let seen = eof || crate::rules::playback_done(at, p.duration_ms.max(0) as u64);
            mix::end(handle, p, at, seen, l.session.kind == "episode");
        } else if let Some(g) = l.greg {
            let seen = eof || crate::rules::playback_done(at, g.duration_ms.max(0) as u64);
            if seen || at > 0 {
                mix::greg_report(handle, g, at, seen, "stopped");
            }
        } else if let Some((kind, r, duration)) = l.local {
            let seen = eof || crate::rules::playback_done(at, duration.max(0) as u64);
            if seen || at > 0 {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                push_state(handle, json!({ "kind": kind, "ref": r, "positionMs": at, "seen": seen, "at": crate::rules::iso_utc(now) }));
            }
        }
    }
}

/// Redemande /playback pour le titre en cours et recharge à `position_ms`.
async fn reload(handle: &AppHandle, player: &MpvIpc, position_ms: u64) -> Result<(), String> {
    let app = handle.state::<App>();
    let v = handle.state::<Video>();
    let (kind, id, source, title, plex) = {
        let live = v.live.lock().unwrap();
        let l = live.as_ref().ok_or(NO_SESSION)?;
        (l.session.kind.clone(), l.session.id, l.source.clone(), l.title.clone(), l.plex.clone())
    };
    if let Some(p) = plex {
        // Même qualité qu'au lancement : un rechargement ne repasse pas au fichier d'origine.
        let mut pre = mix::prepare(&app, &p.machine, p.rk, &kind).await?;
        mix::apply_quality(&app, &p.machine, &mut pre).await;
        return player.send(Command::Load { url: pre.url, title, start_ms: position_ms, subs: pre.subs }).await;
    }
    let c = client_of(&app, &v, &source).await?;
    let pb = c.playback(&kind, id).await.map_err(String::from)?;
    let url = pb.stream.as_ref().filter(|_| pb.method == "direct").map(|s| s.url.clone()).ok_or(IMPOSSIBLE)?;
    player.send(Command::Load { url, title, start_ms: position_ms, subs: subs_of(&pb) }).await
}

/* ───────────────────────── Commandes ───────────────────────── */

async fn status(app: &App, v: &Video, refresh: bool) -> Value {
    let list = servers(app, v, refresh).await;
    let cfg = app.snapshot().video;
    if refresh {
        mix::forget(v).await;
    }
    let plex = mix::plex_sources(app, v, refresh).await;
    let mixed = !cfg.off && mix::mixed(&plex);
    // mpv n'est cherché (et interrogé) que si un serveur vidéo existe.
    let mpv = if mixed || list.iter().any(|d| d.available) { mpv_info(app, v).await } else { Value::Null };
    json!({
        "servers": list,
        "plex": mix::status(app, &plex),
        // Vrai quand un serveur Plex sert de la vidéo : les titres portent alors une référence
        // complète (`ref`) et viennent de toutes les sources, rapprochées.
        "mixed": mixed,
        "active": active(app, &list),
        "off": cfg.off,
        "settings": cfg,
        "mpv": mpv,
        "windows": cfg!(windows),
    })
}

/// Serveurs détectés, serveur actif, réglages, état de mpv. `refresh` : sonder à nouveau.
#[tauri::command]
pub async fn video_status(refresh: Option<bool>, app: State<'_, App>, v: State<'_, Video>) -> Result<Value, String> {
    Ok(status(&app, &v, refresh.unwrap_or(false)).await)
}

/// Lecture de la bibliothèque vidéo : `server`, `movies`, `movies/{id}`, `shows`, `shows/{id}`,
/// `episodes/{id}`, `search` ; paramètres `sort`, `limit`, `offset`, `kind`, `q`.
/// Rend la réponse du serveur, URL d'images (poster, backdrop, still) rendues absolues.
#[tauri::command]
pub async fn video_get(endpoint: String, params: Option<Vec<(String, String)>>, app: State<'_, App>, v: State<'_, Video>) -> Result<Value, String> {
    let params = params.unwrap_or_default();
    if let Some((k, _)) = params.iter().find(|(k, _)| !api::allowed_param(k)) {
        return Err(format!("Paramètre non pris en charge : {k}"));
    }
    // Vidéo Plex présente : la réponse vient du catalogue commun (références validées là-bas).
    let plex = mix::plex_sources(&app, &v, false).await;
    if !app.snapshot().video.off && mix::mixed(&plex) {
        return mix::get(&app, &v, &plex, &endpoint, &params).await;
    }
    if !api::allowed_get(&endpoint) {
        return Err(format!("Appel vidéo non pris en charge : {endpoint}"));
    }
    let (_, c) = active_client(&app, &v).await?;
    c.get_value(&endpoint, &params).await.map_err(String::from)
}

/// Marque un titre vu ou pas vu sur son serveur (Plex ; gregoarr quand il saura le faire).
#[tauri::command]
pub async fn video_watched(kind: String, r: String, watched: bool, app: State<'_, App>, v: State<'_, Video>) -> Result<(), String> {
    mix::set_watched(&app, &v, &kind, &r, watched).await
}

/// Saison entière vue ou non vue. Rend `true` si le serveur l'a fait en un appel ; `false` : la
/// page marque chaque épisode (série Plex).
#[tauri::command]
pub async fn video_season_watched(r: String, season: i64, watched: bool, app: State<'_, App>, v: State<'_, Video>) -> Result<bool, String> {
    mix::set_season_watched(&app, &v, &r, season, watched).await
}

/// Rapport du dédoublonnage : chiffres avant et après, et les rapprochements douteux.
/// Lecture seule ; `refresh` recharge les bibliothèques.
#[tauri::command]
pub async fn video_dedup_report(refresh: Option<bool>, app: State<'_, App>, v: State<'_, Video>) -> Result<Value, String> {
    if refresh.unwrap_or(false) {
        mix::expire(&v).await;
    }
    let plex = mix::plex_sources(&app, &v, false).await;
    Ok(mix::dedup_report(&app, &v, &plex).await)
}

/// Identifiant donné par la page : un nombre (serveur gregoarr actif) ou une référence complète.
fn ref_of(id: &Value) -> Option<vlib::Ref> {
    match id {
        Value::String(s) => vlib::Ref::parse(s),
        Value::Number(n) => vlib::Ref::parse(&n.as_i64()?.to_string()),
        _ => None,
    }
}

/// Lien `larsen://open` vers un film, une série ou un épisode du serveur vidéo actif, à copier.
#[tauri::command]
pub async fn video_link(kind: String, id: Value, app: State<'_, App>, v: State<'_, Video>) -> Result<String, String> {
    let list = servers(&app, &v, false).await;
    let (source, id) = match ref_of(&id) {
        Some(vlib::Ref::Greg { source, id }) if source.is_empty() => (active(&app, &list).ok_or("Aucun serveur vidéo.")?, id),
        Some(vlib::Ref::Greg { source, id }) => (source, id),
        Some(vlib::Ref::Plex { .. }) => return Err("Pas de lien pour un titre de Plex.".into()),
        None => return Err("Lien impossible pour cet élément.".into()),
    };
    let cfg = app.snapshot().sources.into_iter().find(|s| s.id == source).ok_or("Source introuvable.")?;
    crate::open::build("open", &cfg.url, &kind, &id.to_string(), &cfg.sid).ok_or_else(|| "Lien impossible pour cet élément.".to_string())
}

/// Position de départ bornée à la durée du média : une position au-delà (lien « Lire dans
/// Larsen », reprise périmée) repart du début au lieu de finir la lecture aussitôt.
fn bound_start(start_ms: u64, duration_ms: i64) -> u64 {
    if duration_ms > 0 && start_ms >= duration_ms as u64 {
        0
    } else {
        start_ms
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayArgs {
    /// "movie" | "episode"
    #[serde(rename = "type")]
    kind: String,
    /// Nombre (serveur gregoarr actif) ou référence complète (`g~…`, `p~…`).
    id: Value,
    /// Position de départ ; absente : celle que le serveur propose (`resume`). Un nombre à
    /// virgule est accepté (la page calcule des positions) : il est arrondi.
    start_ms: Option<f64>,
    /// Pistes choisies sur la fiche avant de lancer.
    audio: Option<mix::TrackPick>,
    sub: Option<mix::TrackPick>,
}

/// Lance la lecture d'un film ou d'un épisode dans mpv. La page ne reçoit que `media`,
/// `resume`, `next`, `method`, `reasons` (et le titre affiché) : jamais l'URL de flux.
#[tauri::command]
pub async fn video_play(args: PlayArgs, handle: AppHandle, app: State<'_, App>, v: State<'_, Video>) -> Result<Value, String> {
    let _gate = v.gate.lock().await;
    let first = args.id.as_str().map(str::to_string).or_else(|| args.id.as_i64().map(|n| n.to_string()));
    // Téléchargé pour le hors ligne : le fichier local, sans appel au réseau.
    // Un film téléchargé depuis une copie sert pour toutes (règle des doublons).
    let media = handle.state::<crate::offline::Media>();
    let mut local = first.as_deref().and_then(|r| media.video(r));
    if local.is_none() && args.kind == "movie" {
        local = mix::other_copies(&v, first.as_deref().unwrap_or("")).await.iter().find_map(|r| media.video(r));
    }
    if let Some((path, e)) = local {
        return play_local(&args, &handle, &app, &v, path, e).await;
    }
    let err = match play_one(&args, &handle, &app, &v).await {
        Ok(info) => return Ok(info),
        Err(e) => e,
    };
    // Règle commune : en cas d'échec, bascule sur une autre copie du même film (dans l'ordre de
    // préférence). Sans mpv, aucune copie ne se lirait : l'erreur est rendue telle quelle.
    if err != MPV_MISSING {
        let r = first.as_deref().unwrap_or("");
        // Film : ses autres copies. Épisode : le même épisode (saison, numéro) dans les autres copies de la série.
        let others = if args.kind == "movie" { mix::other_copies(&v, r).await } else { mix::episode_copies(&app, &v, r).await };
        for other in others {
            let again = PlayArgs { kind: args.kind.clone(), id: json!(other), start_ms: args.start_ms, audio: None, sub: None };
            if let Ok(mut info) = play_one(&again, &handle, &app, &v).await {
                info["fallback"] = json!(true);
                return Ok(info);
            }
        }
    }
    Err(err)
}

/// Lecture d'un film ou d'un épisode téléchargé : le fichier local, avec ce qui a été gardé de sa fiche.
async fn play_local(args: &PlayArgs, handle: &AppHandle, app: &App, v: &Video, path: PathBuf, e: crate::disk::Entry) -> Result<Value, String> {
    let exe = v.mpv_exe(app).ok_or(MPV_MISSING)?;
    let mut info = if e.meta.is_object() { e.meta.clone() } else { json!({}) };
    info["offline"] = json!(true);
    info["next"] = Value::Null;
    info["title"] = json!(e.title);
    let duration = info["media"]["durationMs"].as_i64().unwrap_or(0);
    let asked = args.start_ms.filter(|s| s.is_finite()).map(|s| s.max(0.0).round() as u64);
    let start_ms = bound_start(asked.unwrap_or(0), duration);
    let player = ensure_player(handle, app, v, exe).await?;
    let old = v.live.lock().unwrap().replace(Live {
        session: Session::new(&args.kind, 0, start_ms),
        source: String::new(),
        title: e.title.clone(),
        info: info.clone(),
        state: player.state(),
        tracks: Vec::new(),
        chapters: Vec::new(),
        plex: None,
        greg: None,
        local: Some((args.kind.clone(), e.key.clone(), duration)),
        picks: (args.audio.clone(), args.sub.clone()),
    });
    plex_end(handle, old, false);
    // Sous-titres en fichiers séparés, téléchargés avec la vidéo.
    let subs = local_subs(&e, |i| handle.state::<crate::offline::Media>().offline.side(&e.name, i));
    start(v, &player, Command::Load { url: path.to_string_lossy().into_owned(), title: e.title, start_ms, subs }).await?;
    Ok(info)
}

/// Sous-titres annexes d'une vidéo téléchargée (`meta.subs` : rang, titre, langue), ceux dont le fichier est là.
fn local_subs(e: &crate::disk::Entry, side: impl Fn(usize) -> PathBuf) -> Vec<SubSpec> {
    let Some(list) = e.meta["subs"].as_array() else { return Vec::new() };
    list.iter()
        .filter_map(|s| {
            let i = s["i"].as_u64()? as usize;
            let path = side(i);
            (i < crate::disk::SIDE_MAX && path.is_file()).then(|| SubSpec { url: path.to_string_lossy().into_owned(), title: s["title"].as_str().unwrap_or("").to_string(), lang: s["lang"].as_str().unwrap_or("").to_string() })
        })
        .collect()
}

/// Ce qu'il faut pour télécharger un film ou un épisode : l'adresse du fichier d'origine (jamais
/// gardée) et sa fiche de lecture (gardée, sans adresse).
pub(crate) async fn offline_source(handle: &AppHandle, kind: &str, r: &str) -> Result<(String, Value, Vec<SubSpec>), String> {
    let (app, v) = (handle.state::<App>(), handle.state::<Video>());
    if !matches!(kind, "movie" | "episode") {
        return Err("Titre vidéo invalide.".into());
    }
    match vlib::Ref::parse(r).ok_or("Titre vidéo invalide.")? {
        vlib::Ref::Plex { machine, rk } => {
            let pre = mix::prepare(&app, &machine, rk, kind).await?;
            Ok((pre.url, pre.info, pre.subs))
        }
        vlib::Ref::Greg { source, id } => {
            let (_, c) = match source.as_str() {
                "" => active_client(&app, &v).await?,
                s => (s.to_string(), client_of(&app, &v, s).await?),
            };
            let item_path = format!("{}/{}", if kind == "movie" { "movies" } else { "episodes" }, id);
            let (pb, item) = futures::join!(c.playback(kind, id), c.get_value(&item_path, &[]));
            let pb = pb.map_err(String::from)?;
            let url = pb.stream.as_ref().filter(|_| pb.method == "direct").map(|s| s.url.clone()).ok_or(IMPOSSIBLE)?;
            let item = item.unwrap_or(Value::Null);
            let subs = subs_of(&pb);
            Ok((url, json!({ "type": kind, "id": id, "ref": r, "item": item, "method": "direct", "reasons": [], "media": pb.media, "resume": { "positionMs": 0 } }), subs))
        }
    }
}

/// État d'une lecture hors ligne : envoyé tout de suite si le serveur répond, sinon gardé dans un
/// journal sur disque et renvoyé au retour du réseau.
fn push_state(handle: &AppHandle, item: Value) {
    let handle = handle.clone();
    tauri::async_runtime::spawn(async move {
        let media = handle.state::<crate::offline::Media>();
        media.journal_push(item);
        flush_journal(&handle).await;
    });
}

async fn flush_journal(handle: &AppHandle) {
    let (app, v, media) = (handle.state::<App>(), handle.state::<Video>(), handle.state::<crate::offline::Media>());
    for it in media.journal_take() {
        let (kind, r) = (it["kind"].as_str().unwrap_or(""), it["ref"].as_str().unwrap_or(""));
        let sent = mix::send_state(&app, &v, kind, r, it["positionMs"].as_u64().unwrap_or(0), it["seen"].as_bool() == Some(true), it["at"].as_str().unwrap_or("")).await;
        if sent.is_err() {
            // Toujours hors ligne : remis au journal pour la prochaine fois.
            media.journal_push(it);
        }
    }
}

/// Au lancement, puis toutes les dix minutes : renvoie les états gardés hors ligne.
pub fn spawn_journal_flush(handle: &AppHandle) {
    let handle = handle.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        loop {
            if handle.state::<crate::offline::Media>().journal_len() > 0 {
                flush_journal(&handle).await;
            }
            tokio::time::sleep(Duration::from_secs(600)).await;
        }
    });
}

async fn play_one(args: &PlayArgs, handle: &AppHandle, app: &App, v: &Video) -> Result<Value, String> {
    let args = PlayArgs { kind: args.kind.clone(), id: args.id.clone(), start_ms: args.start_ms, audio: args.audio.clone(), sub: args.sub.clone() };
    let (handle, app, v) = (handle.clone(), app, v);
    let target = ref_of(&args.id).filter(|_| matches!(args.kind.as_str(), "movie" | "episode")).ok_or("Titre vidéo invalide.")?;
    let asked = args.start_ms.filter(|s| s.is_finite()).map(|s| s.max(0.0).round() as u64);
    let (wanted_source, id) = match target {
        vlib::Ref::Plex { machine, rk } => return play_plex(&handle, &app, &v, &args.kind, &machine, rk, asked, (args.audio, args.sub)).await,
        vlib::Ref::Greg { source, id } => (source, id),
    };
    let (source, c) = match wanted_source.as_str() {
        "" => active_client(&app, &v).await?,
        s => (s.to_string(), client_of(&app, &v, s).await?),
    };
    let exe = v.mpv_exe(&app).ok_or(MPV_MISSING)?;
    let item_path = format!("{}/{}", if args.kind == "movie" { "movies" } else { "episodes" }, id);
    let (pb, item) = futures::join!(c.playback(&args.kind, id), c.get_value(&item_path, &[]));
    let pb = pb.map_err(String::from)?;
    let url = match pb.stream.as_ref().filter(|_| pb.method == "direct") {
        Some(s) => s.url.clone(),
        None if pb.reasons.is_empty() => return Err(IMPOSSIBLE.into()),
        None => return Err(format!("{IMPOSSIBLE} ({})", pb.reasons.join(", "))),
    };
    let mut item = item.unwrap_or(Value::Null);
    let mut next = serde_json::to_value(&pb.next).unwrap_or(Value::Null);
    // Source nommée : les titres rendus gardent leur référence complète.
    if !wanted_source.is_empty() {
        mix::decorate(&mut item, &source, "");
        mix::decorate(&mut next, &source, "");
    }
    let title = serde_json::from_value::<Item>(item.clone()).map(|i| i.display_title()).ok().filter(|t| !t.is_empty()).unwrap_or_else(|| "Vidéo".into());
    let start_ms = bound_start(asked.unwrap_or(pb.resume.position_ms.max(0) as u64), pb.media.duration_ms);
    let info = json!({
        "type": args.kind, "id": id, "ref": item["ref"], "title": title, "item": item,
        "method": pb.method, "reasons": pb.reasons, "media": pb.media, "resume": pb.resume, "next": next,
    });

    let player = ensure_player(&handle, &app, &v, exe).await?;
    let mut greg = mix::GregLive::new(&source, if args.kind == "movie" { "movies" } else { "episodes" }, id, pb.media.duration_ms as i64);
    greg.session = if pb.session_id.is_empty() { uuid::Uuid::new_v4().to_string() } else { pb.session_id.clone() };
    if args.kind == "episode" {
        greg.episode = Some((info["item"]["show"]["id"].as_i64().unwrap_or(0), info["item"]["season"].as_i64().unwrap_or(-1), info["item"]["episode"].as_i64().unwrap_or(-1))).filter(|(s, se, n)| *s > 0 && *se >= 0 && *n >= 0);
    }
    let old = v.live.lock().unwrap().replace(Live {
        session: Session::new(&args.kind, id, start_ms),
        source,
        title: title.clone(),
        info: info.clone(),
        state: player.state(),
        tracks: Vec::new(),
        chapters: Vec::new(),
        plex: None,
        greg: Some(greg),
        local: None,
        picks: (args.audio, args.sub),
    });
    plex_end(&handle, old, false);
    start(&v, &player, Command::Load { url, title, start_ms, subs: subs_of(&pb) }).await?;
    Ok(info)
}

/// Lecture d'un film ou d'un épisode d'un serveur Plex : le fichier d'origine, lu par mpv.
#[allow(clippy::too_many_arguments)]
async fn play_plex(handle: &AppHandle, app: &App, v: &Video, kind: &str, machine: &str, rk: i64, asked: Option<u64>, picks: (Option<mix::TrackPick>, Option<mix::TrackPick>)) -> Result<Value, String> {
    let exe = v.mpv_exe(&app).ok_or(MPV_MISSING)?;
    let mut pre = mix::prepare(app, machine, rk, kind).await?;
    mix::apply_quality(app, machine, &mut pre).await;
    let start_ms = bound_start(asked.unwrap_or(pre.resume_ms.max(0) as u64), pre.duration_ms);
    let player = ensure_player(handle, app, v, exe).await?;
    // Une lecture Plex en cours laisse sa position avant d'être remplacée.
    let old = v.live.lock().unwrap().replace(Live {
        session: Session::new(kind, rk, start_ms),
        source: String::new(),
        title: pre.title.clone(),
        info: pre.info.clone(),
        state: player.state(),
        tracks: Vec::new(),
        chapters: Vec::new(),
        plex: Some(pre.live),
        greg: None,
        local: None,
        picks,
    });
    plex_end(handle, old, false);
    start(v, &player, Command::Load { url: pre.url, title: pre.title, start_ms, subs: pre.subs }).await?;
    Ok(pre.info)
}

/// Charge le titre dans mpv ; en cas de refus, la séance est retirée.
async fn start(v: &Video, player: &Arc<MpvIpc>, load: Command) -> Result<(), String> {
    if let Err(e) = player.send(load).await {
        *v.live.lock().unwrap() = None;
        // mpv n'a pas pris la vidéo. S'il lisait encore la précédente, elle n'a plus de séance
        // (ni suivi, ni barre) : le lecteur est fermé plutôt que laissé sans suivi. La page
        // reçoit « closed » quand il l'est.
        if player.send(Command::Stop).await.is_err() {
            player.kill();
        }
        return Err(format!("mpv : {}", player.scrub(&e)));
    }
    Ok(())
}

/// Commande du lecteur : `{ cmd: "toggle" | "pause" | "seek-to" | "seek-by" | "audio" | "subtitle"
/// | "volume" | "mute" | "chapter" | "fullscreen" | "stop", value? }` (positions en millisecondes).
#[tauri::command]
pub async fn video_ctl(cmd: Value, handle: AppHandle, v: State<'_, Video>) -> Result<(), String> {
    let player = v.current().ok_or(NO_SESSION)?;
    let c = command_from_json(&cmd, &player.state())?;
    if c == Command::Stop {
        let old = v.live.lock().unwrap().take();
        plex_end(&handle, old, false);
    }
    player.send(c).await.map_err(|e| player.scrub(&e))
}

/// Zone de la fenêtre où mpv dessine l'image (Windows, vidéo dans la fenêtre de Larsen) : marges
/// gauche, haut, droite, bas en fraction de la fenêtre. Tout à zéro : l'écran de lecture.
#[tauri::command]
pub async fn video_frame(margins: [f64; 4], v: State<'_, Video>) -> Result<(), String> {
    let player = v.current().ok_or(NO_SESSION)?;
    player.margins(margins).await
}

/// Lecture en cours (pour une page rechargée) : `null` s'il n'y en a pas.
#[tauri::command]
pub fn video_state(v: State<Video>) -> Value {
    if v.current().is_none() {
        return Value::Null;
    }
    match v.live.lock().unwrap().as_ref() {
        Some(l) => json!({ "info": l.info, "state": l.state, "tracks": l.tracks, "chapters": l.chapters }),
        None => Value::Null,
    }
}

/// Réglages de la vidéo : `{ source?, off?, mpv_path?, passthrough?, alang?, slang? }`. Rend le
/// nouvel état (comme `video_status`). Passthrough et langues valent au prochain lancement de mpv.
/// `mpv_path` : vide, ou un fichier existant nommé `mpv` ou `mpv.exe` — sinon erreur, rien n'est
/// enregistré (ce chemin est exécuté : la page ne peut pas y mettre un autre programme).
#[tauri::command]
pub async fn video_set(patch: Value, app: State<'_, App>, v: State<'_, Video>) -> Result<Value, String> {
    let text = |k: &str| patch[k].as_str().map(|s| s.trim().to_string());
    let mpv_path = match text("mpv_path") {
        Some(p) => Some(process::custom_path(&p)?),
        None => None,
    };
    app.update(|c| {
        let cfg = &mut c.video;
        if let Some(s) = text("source") {
            cfg.source = s;
        }
        if let Some(b) = patch["off"].as_bool() {
            cfg.off = b;
        }
        if let Some(b) = patch["plex"].as_bool() {
            cfg.plex_off = !b;
        }
        if let Some(b) = patch["friends"].as_bool() {
            cfg.friends = b;
        }
        if let Some(p) = mpv_path {
            cfg.mpv_path = p;
        }
        if let Some(b) = patch["passthrough"].as_bool() {
            cfg.passthrough = b;
        }
        // Qualité vidéo : vide = originale, sinon un des plafonds proposés (kbit/s).
        for (k, slot) in [("quality_local", &mut cfg.quality_local), ("quality_remote", &mut cfg.quality_remote)] {
            if let Some(q) = patch[k].as_str() {
                *slot = if crate::rules::VIDEO_CAPS.iter().any(|(c, _)| c.to_string() == q) { q.to_string() } else { String::new() };
            }
        }
        if let Some(s) = text("alang") {
            cfg.alang = s;
        }
        if let Some(s) = text("slang") {
            cfg.slang = s;
        }
        // Apparence des sous-titres : `{ scale?, pos?, font?, color?, boxed?, force? }`.
        let sub = &patch["sub"];
        if sub.is_object() {
            let c = &mut cfg.sub;
            if let Some(x) = sub["scale"].as_f64() {
                c.scale = x.clamp(0.5, 2.5);
            }
            if let Some(x) = sub["pos"].as_i64() {
                c.pos = x.clamp(50, 100);
            }
            if let Some(x) = sub["font"].as_str() {
                c.font = x.trim().chars().take(40).collect();
            }
            if let Some(x) = sub["color"].as_str() {
                c.color = x.trim().chars().take(7).collect();
            }
            if let Some(b) = sub["boxed"].as_bool() {
                c.boxed = b;
            }
            if let Some(b) = sub["force"].as_bool() {
                c.force = b;
            }
        }
    })?;
    if ["off", "plex", "friends", "source"].iter().any(|k| !patch[*k].is_null()) {
        mix::forget(&v).await;
    }
    // Lecture en cours : le nouveau style s'applique tout de suite.
    if patch["sub"].is_object() {
        if let Some(p) = v.current() {
            p.sub_style(&sub_style(&app.snapshot().video.sub)).await;
        }
    }
    Ok(status(&app, &v, false).await)
}
