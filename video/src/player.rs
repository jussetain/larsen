//! Lecteur vidéo : commandes, évènements, et ses deux implémentations.
//!
//! - [`MpvIpc`] : mpv dans sa propre fenêtre, piloté par l'IPC JSON (mpv/).
//! - [`FakePlayer`] : pour les tests, sans mpv.
//!
//! Trois règles tiennent au jeton que porte l'URL de flux :
//! 1. l'URL part par l'IPC (`loadfile`), jamais en argument de ligne de commande ;
//! 2. `force-media-title` est fixé au titre AVANT le chargement : ni la fenêtre ni l'OSC
//!    n'affichent l'URL ;
//! 3. aucune URL dans les erreurs rendues : tout message passe par [`MpvIpc::scrub`].

use crate::api::mask_tokens;
use crate::mpv::ipc::Ipc;
use crate::mpv::process::{self, Options, Surface};
use crate::mpv::transport::{self, BoxStream};
use futures::future::BoxFuture;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::process::Child;
use tokio::sync::mpsc;

/// Sous-titres externes à ajouter au fichier (URL absolue).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SubSpec {
    pub url: String,
    pub title: String,
    pub lang: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Charge une vidéo : `title` s'affiche à la place de l'URL, `start_ms` est la position de départ.
    Load { url: String, title: String, start_ms: u64, subs: Vec<SubSpec> },
    Pause(bool),
    Toggle,
    SeekTo(u64),
    /// Déplacement relatif, en millisecondes (négatif : en arrière).
    SeekBy(i64),
    /// Piste audio par son identifiant mpv ; `None` : aucune.
    Audio(Option<i64>),
    /// Piste de sous-titres ; `None` : « Aucun ».
    Subtitle(Option<i64>),
    /// Volume, 0 à 100.
    Volume(f64),
    Mute(bool),
    Chapter(i64),
    Fullscreen(bool),
    /// Message affiché sur l'image pendant `ms` millisecondes.
    Osd { text: String, ms: u64 },
    Stop,
}

/// État de la lecture, tel que la page le reçoit.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerState {
    pub position_ms: u64,
    pub duration_ms: u64,
    pub paused: bool,
    pub buffering: bool,
    pub volume: f64,
    pub muted: bool,
    pub fullscreen: bool,
    /// Piste audio et sous-titres choisis (identifiants mpv) ; `None` : aucun.
    pub aid: Option<i64>,
    pub sid: Option<i64>,
    pub chapter: Option<i64>,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self { position_ms: 0, duration_ms: 0, paused: false, buffering: false, volume: 100.0, muted: false, fullscreen: false, aid: None, sid: None, chapter: None }
    }
}

/// Piste vue par le lecteur (ses identifiants servent à `Audio` et `Subtitle`).
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct PlayerTrack {
    pub id: i64,
    /// "video" | "audio" | "subtitle"
    pub kind: String,
    pub title: String,
    pub lang: String,
    pub codec: String,
    pub channels: i64,
    pub selected: bool,
    pub default: bool,
    pub forced: bool,
    pub external: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PlayerChapter {
    pub title: String,
    pub start_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    State(PlayerState),
    Tracks(Vec<PlayerTrack>),
    Chapters(Vec<PlayerChapter>),
    /// Le fichier est ouvert, la lecture commence.
    Loaded,
    /// Fin du fichier : `reason` = "eof" | "stop" | "quit" | "error" | "redirect" ;
    /// `error` : le message de mpv (sans URL) quand la raison est "error".
    Ended { reason: String, error: Option<String> },
    /// Erreur hors fin de fichier (message sans URL).
    Error(String),
    /// Le lecteur est fermé (fenêtre fermée, processus terminé) : dernier évènement.
    Closed,
}

/// Un lecteur vidéo. Les évènements arrivent par le récepteur rendu à sa création.
pub trait VideoPlayer: Send + Sync {
    fn send(&self, cmd: Command) -> BoxFuture<'_, Result<(), String>>;
    fn state(&self) -> PlayerState;
    fn is_closed(&self) -> bool;
}

/// Commande de la page (`{"cmd":"seek-by","value":-10000}`) → [`Command`]. Sans `value`,
/// `pause`, `mute` et `fullscreen` basculent d'après l'état courant.
pub fn command_from_json(v: &Value, st: &PlayerState) -> Result<Command, String> {
    let name = v["cmd"].as_str().ok_or("Commande vidéo invalide.")?;
    let val = &v["value"];
    let num = || val.as_f64().filter(|n| n.is_finite()).ok_or_else(|| format!("Commande vidéo « {name} » : valeur attendue."));
    let track = || match val {
        Value::Null => Ok(None),
        Value::Number(n) => n.as_i64().map(Some).ok_or_else(|| format!("Commande vidéo « {name} » : piste invalide.")),
        _ => Err(format!("Commande vidéo « {name} » : piste invalide.")),
    };
    Ok(match name {
        "pause" => Command::Pause(val.as_bool().unwrap_or(!st.paused)),
        "play" => Command::Pause(false),
        "toggle" => Command::Toggle,
        "seek-to" => Command::SeekTo(num()?.max(0.0) as u64),
        "seek-by" => Command::SeekBy(num()? as i64),
        "audio" => Command::Audio(track()?),
        "subtitle" => Command::Subtitle(track()?),
        "volume" => Command::Volume(num()?.clamp(0.0, 100.0)),
        "mute" => Command::Mute(val.as_bool().unwrap_or(!st.muted)),
        "chapter" => Command::Chapter(num()?.max(0.0) as i64),
        "fullscreen" => Command::Fullscreen(val.as_bool().unwrap_or(!st.fullscreen)),
        "stop" => Command::Stop,
        other => return Err(format!("Commande vidéo inconnue : {other}")),
    })
}

/* ───────────────────────── mpv ───────────────────────── */

/// Propriétés observées (`observe_property`) : chaque changement arrive en évènement.
pub const OBSERVED: &[&str] = &["pause", "duration", "track-list", "aid", "sid", "volume", "mute", "chapter", "chapter-list", "fullscreen", "paused-for-cache"];
/// `time-pos` change à chaque image : il est lu une fois par seconde plutôt qu'observé.
const TICK: Duration = Duration::from_secs(1);

struct Shared {
    state: Mutex<PlayerState>,
    /// URL en cours : retirée de tout message d'erreur.
    url: Mutex<String>,
    /// Sous-titres externes à ajouter une fois le fichier ouvert.
    subs: Mutex<Vec<SubSpec>>,
    /// Un fichier est ouvert (entre `file-loaded` et `end-file`).
    loaded: AtomicBool,
    closed: AtomicBool,
    /// `quit` a été envoyé : mpv se ferme, il ne doit plus recevoir de lecture.
    quitting: AtomicBool,
}

impl Shared {
    fn scrub(&self, msg: &str) -> String {
        let url = self.url.lock().unwrap().clone();
        let m = if url.is_empty() { msg.to_string() } else { msg.replace(&url, "…") };
        mask_tokens(&m)
    }
}

/// mpv piloté par son IPC JSON.
pub struct MpvIpc {
    ipc: Arc<Ipc>,
    shared: Arc<Shared>,
    child: Mutex<Option<Child>>,
    /// Socket à effacer à la fermeture (hors Windows).
    socket: Option<PathBuf>,
    surface: Surface,
}

fn ms(secs: &Value) -> Option<u64> {
    secs.as_f64().filter(|s| s.is_finite() && *s >= 0.0).map(|s| (s * 1000.0).round() as u64)
}

/// Piste choisie : mpv donne un nombre, ou `false` / "no" quand il n'y en a pas.
fn track_id(v: &Value) -> Option<i64> {
    v.as_i64()
}

fn tracks_from(v: &Value) -> Vec<PlayerTrack> {
    let s = |x: &Value| x.as_str().unwrap_or("").to_string();
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|t| PlayerTrack {
                    id: t["id"].as_i64().unwrap_or(0),
                    kind: match t["type"].as_str().unwrap_or("") {
                        "sub" => "subtitle".into(),
                        other => other.to_string(),
                    },
                    title: s(&t["title"]),
                    lang: s(&t["lang"]),
                    codec: s(&t["codec"]),
                    channels: t["demux-channel-count"].as_i64().unwrap_or(0),
                    selected: t["selected"].as_bool().unwrap_or(false),
                    default: t["default"].as_bool().unwrap_or(false),
                    forced: t["forced"].as_bool().unwrap_or(false),
                    external: t["external"].as_bool().unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn chapters_from(v: &Value) -> Vec<PlayerChapter> {
    v.as_array()
        .map(|a| a.iter().map(|c| PlayerChapter { title: c["title"].as_str().unwrap_or("").to_string(), start_ms: ms(&c["time"]).unwrap_or(0) }).collect())
        .unwrap_or_default()
}

impl MpvIpc {
    /// Lance mpv (`exe`) et s'y connecte : le tube (ou le socket) est attendu ≈ 5 s.
    pub async fn launch(exe: &Path, mut opts: Options) -> Result<(Self, mpsc::UnboundedReceiver<Event>), String> {
        if opts.ipc_path.is_empty() {
            opts.ipc_path = transport::ipc_path(&opts.config_dir, std::process::id(), transport::nonce());
        }
        let socket = (!cfg!(windows)).then(|| PathBuf::from(&opts.ipc_path));
        if let Some(p) = &socket {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            // Sockets d'une instance tuée sans pouvoir les effacer.
            transport::sweep(&opts.config_dir, std::process::id());
            let _ = std::fs::remove_file(p);
        }
        let (mut child, output) = process::spawn(exe, &opts).map_err(|e| format!("Lancement de mpv impossible : {e}"))?;
        // Connexion à l'IPC, retentée ≈ 5 s. Si mpv sort entre-temps (option inconnue d'une
        // vieille version…), l'échec est immédiat et dit ce que mpv a écrit.
        let deadline = tokio::time::Instant::now() + transport::CONNECT_WAIT;
        let stream = loop {
            if let Some(s) = transport::try_connect(&opts.ipc_path).await {
                break Ok(s);
            }
            if let Some(why) = process::exited(&mut child, &output).await {
                break Err(why);
            }
            if tokio::time::Instant::now() >= deadline {
                break Err(transport::NO_IPC.to_string());
            }
            tokio::time::sleep(transport::retry_every()).await;
        };
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                let _ = child.start_kill();
                if let Some(p) = &socket {
                    let _ = std::fs::remove_file(p);
                }
                return Err(e);
            }
        };
        // Lancé : plus aucune ligne de mpv n'est gardée.
        output.discard();
        Self::attach(stream, Some(child), socket, opts.surface).await
    }

    /// Prend en main une connexion IPC déjà ouverte (tests : faux serveur mpv).
    pub async fn attach(stream: BoxStream, child: Option<Child>, socket: Option<PathBuf>, surface: Surface) -> Result<(Self, mpsc::UnboundedReceiver<Event>), String> {
        let (ipc, events) = Ipc::start(stream);
        let ipc = Arc::new(ipc);
        let shared = Arc::new(Shared {
            state: Mutex::new(PlayerState::default()),
            url: Mutex::new(String::new()),
            subs: Mutex::new(Vec::new()),
            loaded: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            quitting: AtomicBool::new(false),
        });
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(pump(ipc.clone(), shared.clone(), events, tx.clone()));
        tokio::spawn(ticker(ipc.clone(), shared.clone(), tx));
        let me = Self { ipc, shared, child: Mutex::new(child), socket, surface };
        for (i, name) in OBSERVED.iter().enumerate() {
            if let Err(e) = me.ipc.command(vec![json!("observe_property"), json!(i + 1), json!(name)]).await {
                me.kill();
                return Err(format!("mpv : {}", me.scrub(&e)));
            }
        }
        Ok((me, rx))
    }

    /// Retire l'URL en cours et tout jeton d'un message.
    pub fn scrub(&self, msg: &str) -> String {
        self.shared.scrub(msg)
    }

    /// Version de mpv (propriété `mpv-version` : « mpv v0.40.0 » ou « mpv 0.40.0 »).
    pub async fn version(&self) -> Option<String> {
        let v = self.ipc.command(vec![json!("get_property"), json!("mpv-version")]).await.ok()?;
        process::parse_version(v.as_str()?)
    }

    /// Ferme mpv tout de suite (sortie de l'application) et efface le socket. Sans attente.
    ///
    /// `quit` part d'abord par l'IPC : si l'exécutable lancé n'est qu'un relais (scoop, mpv.com),
    /// tuer le processus ne tuerait que lui, pas le mpv qu'il a lancé. À la sortie de
    /// l'application, laisser ≈ 150 ms après cet appel pour que la ligne parte.
    pub fn kill(&self) {
        self.shared.quitting.store(true, Ordering::SeqCst);
        self.ipc.post(vec![json!("quit")]);
        self.shared.closed.store(true, Ordering::SeqCst);
        if let Some(mut c) = self.child.lock().unwrap().take() {
            let _ = c.start_kill();
        }
        if let Some(p) = &self.socket {
            let _ = std::fs::remove_file(p);
        }
    }

    /// Apparence des sous-titres : chaque propriété est posée à part, un refus (propriété absente
    /// d'un mpv ancien) n'empêche pas les autres.
    pub async fn sub_style(&self, s: &SubStyle) {
        for (prop, value) in s.props() {
            let _ = self.set(prop, value).await;
        }
    }
    /// Zone de la fenêtre où l'image est dessinée : marges gauche, haut, droite, bas, en fraction
    /// de la fenêtre (0 : toute la fenêtre). Sert à l'incrustation quand mpv dessine dans la
    /// fenêtre de l'application.
    pub async fn margins(&self, m: [f64; 4]) -> Result<(), String> {
        for (side, v) in ["left", "top", "right", "bottom"].iter().zip(m) {
            let v = if v.is_finite() { v.clamp(0.0, 0.95) } else { 0.0 };
            self.set(&format!("video-margin-ratio-{side}"), json!(v)).await?;
        }
        Ok(())
    }
    async fn set(&self, prop: &str, value: Value) -> Result<(), String> {
        self.ipc.command(vec![json!("set_property"), json!(prop), value]).await.map(|_| ()).map_err(|e| self.scrub(&e))
    }
    async fn run(&self, args: Vec<Value>) -> Result<(), String> {
        self.ipc.command(args).await.map(|_| ()).map_err(|e| self.scrub(&e))
    }

    async fn apply(&self, cmd: Command) -> Result<(), String> {
        match cmd {
            Command::Load { url, title, start_ms, subs } => {
                *self.shared.url.lock().unwrap() = url.clone();
                *self.shared.subs.lock().unwrap() = subs;
                self.shared.loaded.store(false, Ordering::SeqCst);
                {
                    // L'état ne garde pas la position ni la durée du fichier précédent.
                    let mut st = self.shared.state.lock().unwrap();
                    st.position_ms = start_ms;
                    st.duration_ms = 0;
                    st.buffering = false;
                }
                // Le titre AVANT le chargement : la fenêtre et l'OSC ne montrent jamais l'URL.
                self.set("force-media-title", json!(if title.trim().is_empty() { "Vidéo" } else { title.as_str() })).await?;
                // Position de départ : option `start`, remise à « none » pour le fichier suivant.
                let start = if start_ms > 0 { format!("{:.3}", start_ms as f64 / 1000.0) } else { "none".to_string() };
                self.set("start", json!(start)).await?;
                self.set("pause", json!(false)).await?;
                self.run(vec![json!("loadfile"), json!(url), json!("replace")]).await
            }
            Command::Pause(on) => self.set("pause", json!(on)).await,
            Command::Toggle => self.run(vec![json!("cycle"), json!("pause")]).await,
            Command::SeekTo(to) => self.run(vec![json!("seek"), json!(to as f64 / 1000.0), json!("absolute")]).await,
            Command::SeekBy(by) => self.run(vec![json!("seek"), json!(by as f64 / 1000.0), json!("relative")]).await,
            Command::Audio(id) => self.set("aid", id.map_or(json!("no"), |i| json!(i))).await,
            Command::Subtitle(id) => self.set("sid", id.map_or(json!("no"), |i| json!(i))).await,
            Command::Volume(v) => self.set("volume", json!(v.clamp(0.0, 100.0))).await,
            Command::Mute(on) => self.set("mute", json!(on)).await,
            Command::Chapter(i) => self.set("chapter", json!(i)).await,
            Command::Fullscreen(on) => self.set("fullscreen", json!(on)).await,
            Command::Osd { text, ms } => self.run(vec![json!("show-text"), json!(text), json!(ms)]).await,
            Command::Stop => match self.surface {
                // Fenêtre séparée : arrêter ferme mpv et sa fenêtre (pas de fenêtre noire au repos).
                // Dès maintenant, ce lecteur compte comme fermé : une nouvelle lecture en lance un autre.
                Surface::Window | Surface::Hidden => match { self.shared.quitting.store(true, Ordering::SeqCst); self.run(vec![json!("quit")]).await } {
                    // mpv peut fermer la connexion avant d'avoir répondu : c'est un arrêt réussi.
                    Err(_) if self.ipc.is_closed() => Ok(()),
                    other => other,
                },
            },
        }
    }
}

impl VideoPlayer for MpvIpc {
    fn send(&self, cmd: Command) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(self.apply(cmd))
    }
    fn state(&self) -> PlayerState {
        self.shared.state.lock().unwrap().clone()
    }
    fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst) || self.shared.quitting.load(Ordering::SeqCst) || self.ipc.is_closed()
    }
}

impl Drop for MpvIpc {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Applique un changement de propriété à l'état ; `true` s'il a changé.
fn apply_property(st: &mut PlayerState, name: &str, data: &Value) -> bool {
    let before = st.clone();
    match name {
        "pause" => st.paused = data.as_bool().unwrap_or(st.paused),
        "duration" => st.duration_ms = ms(data).unwrap_or(0),
        "volume" => st.volume = data.as_f64().unwrap_or(st.volume),
        "mute" => st.muted = data.as_bool().unwrap_or(st.muted),
        "fullscreen" => st.fullscreen = data.as_bool().unwrap_or(st.fullscreen),
        "paused-for-cache" => st.buffering = data.as_bool().unwrap_or(false),
        "chapter" => st.chapter = data.as_i64().filter(|c| *c >= 0),
        "aid" => st.aid = track_id(data),
        "sid" => st.sid = track_id(data),
        "time-pos" => st.position_ms = ms(data).unwrap_or(st.position_ms),
        _ => {}
    }
    *st != before
}

async fn read_position(ipc: &Ipc, shared: &Shared, tx: &mpsc::UnboundedSender<Event>) {
    if let Ok(v) = ipc.command(vec![json!("get_property"), json!("time-pos")]).await {
        let snapshot = {
            let mut st = shared.state.lock().unwrap();
            apply_property(&mut st, "time-pos", &v).then(|| st.clone())
        };
        if let Some(s) = snapshot {
            let _ = tx.send(Event::State(s));
        }
    }
}

/// Traduit les évènements de mpv ; se termine (évènement `Closed`) quand la connexion tombe.
async fn pump(ipc: Arc<Ipc>, shared: Arc<Shared>, mut events: mpsc::UnboundedReceiver<(String, Value)>, tx: mpsc::UnboundedSender<Event>) {
    while let Some((name, body)) = events.recv().await {
        match name.as_str() {
            "property-change" => {
                let (prop, data) = (body["name"].as_str().unwrap_or(""), &body["data"]);
                match prop {
                    "track-list" => {
                        let _ = tx.send(Event::Tracks(tracks_from(data)));
                    }
                    "chapter-list" => {
                        let _ = tx.send(Event::Chapters(chapters_from(data)));
                    }
                    _ => {
                        let snapshot = {
                            let mut st = shared.state.lock().unwrap();
                            apply_property(&mut st, prop, data).then(|| st.clone())
                        };
                        if let Some(s) = snapshot {
                            let _ = tx.send(Event::State(s));
                        }
                    }
                }
            }
            "file-loaded" => {
                shared.loaded.store(true, Ordering::SeqCst);
                let _ = tx.send(Event::Loaded);
                // Sous-titres externes : ajoutés sans être choisis (« auto »), hors de cette boucle
                // et en commande asynchrone (mpv va les chercher sur le réseau : les autres
                // commandes ne l'attendent pas).
                let subs = std::mem::take(&mut *shared.subs.lock().unwrap());
                if !subs.is_empty() {
                    let (ipc, shared, tx) = (ipc.clone(), shared.clone(), tx.clone());
                    tokio::spawn(async move {
                        for s in subs {
                            let cmd = vec![json!("sub-add"), json!(s.url), json!("auto"), json!(s.title), json!(s.lang)];
                            if let Err(e) = ipc.command_async(cmd).await {
                                if ipc.is_closed() {
                                    break;
                                }
                                let label = if s.title.is_empty() { s.lang.clone() } else { s.title.clone() };
                                let _ = tx.send(Event::Error(format!("Sous-titres « {label} » non chargés : {}", shared.scrub(&e).replace(&s.url, "…"))));
                            }
                        }
                    });
                }
            }
            // Fin d'un déplacement : la position a sauté, on la relit tout de suite.
            "playback-restart" => read_position(&ipc, &shared, &tx).await,
            "end-file" => {
                shared.loaded.store(false, Ordering::SeqCst);
                let reason = body["reason"].as_str().unwrap_or("unknown").to_string();
                let error = (reason == "error").then(|| shared.scrub(body["file_error"].as_str().unwrap_or("erreur de lecture")));
                let _ = tx.send(Event::Ended { reason, error });
            }
            "shutdown" => break,
            _ => {}
        }
    }
    shared.closed.store(true, Ordering::SeqCst);
    let _ = tx.send(Event::Closed);
}

/// Lit `time-pos` une fois par seconde tant qu'un fichier est ouvert.
async fn ticker(ipc: Arc<Ipc>, shared: Arc<Shared>, tx: mpsc::UnboundedSender<Event>) {
    let mut every = tokio::time::interval(TICK);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        if shared.closed.load(Ordering::SeqCst) || ipc.is_closed() || tx.is_closed() {
            break;
        }
        if shared.loaded.load(Ordering::SeqCst) {
            read_position(&ipc, &shared, &tx).await;
        }
    }
}

/* ───────────────────────── Faux lecteur (tests) ───────────────────────── */

/// Lecteur sans mpv : note les commandes reçues, tient un état plausible et laisse le test
/// émettre les évènements qu'il veut.
pub struct FakePlayer {
    pub commands: Mutex<Vec<Command>>,
    state: Mutex<PlayerState>,
    closed: AtomicBool,
    tx: mpsc::UnboundedSender<Event>,
    /// Erreur à rendre à la prochaine commande.
    pub fail_next: Mutex<Option<String>>,
}

impl FakePlayer {
    pub fn new() -> (Self, mpsc::UnboundedReceiver<Event>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self { commands: Mutex::new(Vec::new()), state: Mutex::new(PlayerState::default()), closed: AtomicBool::new(false), tx, fail_next: Mutex::new(None) }, rx)
    }
    /// Émet un évènement comme le ferait le lecteur.
    pub fn emit(&self, ev: Event) {
        if let Event::State(s) = &ev {
            *self.state.lock().unwrap() = s.clone();
        }
        if ev == Event::Closed {
            self.closed.store(true, Ordering::SeqCst);
        }
        let _ = self.tx.send(ev);
    }
    pub fn sent(&self) -> Vec<Command> {
        self.commands.lock().unwrap().clone()
    }
}

impl VideoPlayer for FakePlayer {
    fn send(&self, cmd: Command) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            if self.closed.load(Ordering::SeqCst) {
                return Err(crate::mpv::ipc::CLOSED.to_string());
            }
            if let Some(e) = self.fail_next.lock().unwrap().take() {
                return Err(e);
            }
            self.commands.lock().unwrap().push(cmd.clone());
            let changed = {
                let mut st = self.state.lock().unwrap();
                let before = st.clone();
                match &cmd {
                    Command::Load { start_ms, .. } => {
                        st.position_ms = *start_ms;
                        st.paused = false;
                    }
                    Command::Pause(on) => st.paused = *on,
                    Command::Toggle => st.paused = !st.paused,
                    Command::SeekTo(to) => st.position_ms = *to,
                    Command::SeekBy(by) => st.position_ms = (st.position_ms as i64 + by).max(0) as u64,
                    Command::Audio(id) => st.aid = *id,
                    Command::Subtitle(id) => st.sid = *id,
                    Command::Volume(v) => st.volume = *v,
                    Command::Mute(on) => st.muted = *on,
                    Command::Chapter(i) => st.chapter = Some(*i),
                    Command::Fullscreen(on) => st.fullscreen = *on,
                    Command::Osd { .. } | Command::Stop => {}
                }
                (*st != before).then(|| st.clone())
            };
            if let Some(s) = changed {
                let _ = self.tx.send(Event::State(s));
            }
            match cmd {
                Command::Load { .. } => {
                    let _ = self.tx.send(Event::Loaded);
                }
                Command::Stop => {
                    self.closed.store(true, Ordering::SeqCst);
                    let _ = self.tx.send(Event::Closed);
                }
                _ => {}
            }
            Ok(())
        })
    }
    fn state(&self) -> PlayerState {
        self.state.lock().unwrap().clone()
    }
    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

/// Apparence des sous-titres, valeurs déjà bornées (`SubStyle::new`).
#[derive(Debug, Clone, PartialEq)]
pub struct SubStyle {
    scale: f64,
    pos: i64,
    font: String,
    color: String,
    boxed: bool,
    force: bool,
}
impl SubStyle {
    /// Borne tout ce qui vient des réglages : taille 0,5 à 2,5 ; position 50 à 100 ; police faite
    /// de lettres, chiffres, espaces et tirets (40 au plus) ; couleur « #RRGGBB », sinon blanc.
    pub fn new(scale: f64, pos: i64, font: &str, color: &str, boxed: bool, force: bool) -> Self {
        let font: String = font.trim().chars().filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-').take(40).collect();
        let hex = color.strip_prefix('#').filter(|h| h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()));
        Self {
            scale: if scale.is_finite() { scale.clamp(0.5, 2.5) } else { 1.0 },
            pos: pos.clamp(50, 100),
            font: font.trim().to_string(),
            color: hex.map(|h| format!("#{}", h.to_ascii_uppercase())).unwrap_or_else(|| "#FFFFFF".into()),
            boxed,
            force,
        }
    }
    /// Propriétés mpv. La taille et la position valent pour tous les sous-titres, images comprises
    /// (PGS, VobSub) ; police, couleur et fond seulement pour le texte, et pour les sous-titres
    /// stylés (ASS) seulement si `force`.
    pub fn props(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("sub-scale", json!(self.scale)),
            ("sub-pos", json!(self.pos)),
            ("sub-font", json!(if self.font.is_empty() { "sans-serif" } else { self.font.as_str() })),
            ("sub-color", json!(self.color)),
            ("sub-border-style", json!(if self.boxed { "background-box" } else { "outline-and-shadow" })),
            ("sub-back-color", json!(if self.boxed { "#B3000000" } else { "#00000000" })),
            ("sub-ass-override", json!(if self.force { "force" } else { "scale" })),
        ]
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sub_style_is_bounded() {
        use super::SubStyle;
        let s = SubStyle::new(9.0, -4, " Segoe UI\" --x=1 ", "#ffe14d", true, true);
        let p: std::collections::HashMap<_, _> = s.props().into_iter().collect();
        assert_eq!(p["sub-scale"], 2.5);
        assert_eq!(p["sub-pos"], 50);
        assert_eq!(p["sub-font"], "Segoe UI --x1");
        assert_eq!(p["sub-color"], "#FFE14D");
        assert_eq!(p["sub-border-style"], "background-box");
        assert_eq!(p["sub-ass-override"], "force");
        let d = SubStyle::new(f64::NAN, 100, "", "rouge", false, false);
        let p: std::collections::HashMap<_, _> = d.props().into_iter().collect();
        assert_eq!(p["sub-scale"], 1.0);
        assert_eq!(p["sub-font"], "sans-serif");
        assert_eq!(p["sub-color"], "#FFFFFF");
        assert_eq!(p["sub-back-color"], "#00000000");
        assert_eq!(p["sub-ass-override"], "scale");
    }

    use super::*;

    #[test]
    fn page_commands() {
        let st = PlayerState { paused: true, muted: false, fullscreen: true, ..Default::default() };
        let c = |v: Value| command_from_json(&v, &st);
        assert_eq!(c(json!({ "cmd": "toggle" })), Ok(Command::Toggle));
        assert_eq!(c(json!({ "cmd": "pause" })), Ok(Command::Pause(false)));
        assert_eq!(c(json!({ "cmd": "pause", "value": true })), Ok(Command::Pause(true)));
        assert_eq!(c(json!({ "cmd": "seek-to", "value": 90500 })), Ok(Command::SeekTo(90500)));
        assert_eq!(c(json!({ "cmd": "seek-by", "value": -10000 })), Ok(Command::SeekBy(-10000)));
        assert_eq!(c(json!({ "cmd": "audio", "value": 2 })), Ok(Command::Audio(Some(2))));
        assert_eq!(c(json!({ "cmd": "subtitle", "value": null })), Ok(Command::Subtitle(None)));
        assert_eq!(c(json!({ "cmd": "subtitle" })), Ok(Command::Subtitle(None)));
        assert_eq!(c(json!({ "cmd": "volume", "value": 250 })), Ok(Command::Volume(100.0)));
        assert_eq!(c(json!({ "cmd": "mute" })), Ok(Command::Mute(true)));
        assert_eq!(c(json!({ "cmd": "fullscreen" })), Ok(Command::Fullscreen(false)));
        assert_eq!(c(json!({ "cmd": "chapter", "value": 3 })), Ok(Command::Chapter(3)));
        assert_eq!(c(json!({ "cmd": "stop" })), Ok(Command::Stop));
        assert!(c(json!({ "cmd": "seek-to" })).is_err());
        assert!(c(json!({ "cmd": "audio", "value": "x" })).is_err());
        assert!(c(json!({ "cmd": "loadfile", "value": "http://x" })).is_err());
        assert!(c(json!({})).is_err());
    }

    #[test]
    fn mpv_values() {
        let mut st = PlayerState::default();
        assert!(apply_property(&mut st, "pause", &json!(true)));
        assert!(!apply_property(&mut st, "pause", &json!(true)));
        assert!(apply_property(&mut st, "duration", &json!(3071.25)));
        assert_eq!(st.duration_ms, 3_071_250);
        assert!(apply_property(&mut st, "sid", &json!(2)));
        assert!(apply_property(&mut st, "sid", &json!(false)));
        assert_eq!(st.sid, None);
        apply_property(&mut st, "aid", &json!("no"));
        assert_eq!(st.aid, None);
        apply_property(&mut st, "chapter", &json!(-1));
        assert_eq!(st.chapter, None);
        apply_property(&mut st, "paused-for-cache", &json!(true));
        assert!(st.buffering);
        // Propriété indisponible (null) : la durée retombe à 0, la position est gardée.
        st.position_ms = 5000;
        apply_property(&mut st, "duration", &Value::Null);
        apply_property(&mut st, "time-pos", &Value::Null);
        assert_eq!((st.duration_ms, st.position_ms), (0, 5000));

        let t = tracks_from(&json!([
            { "id": 1, "type": "video", "codec": "hevc", "selected": true },
            { "id": 1, "type": "audio", "lang": "fre", "title": "VFF", "codec": "eac3", "demux-channel-count": 6, "selected": true, "default": true },
            { "id": 2, "type": "sub", "lang": "eng", "codec": "hdmv_pgs_subtitle", "forced": true, "external": false }
        ]));
        assert_eq!((t.len(), t[1].kind.as_str(), t[1].channels, t[1].selected), (3, "audio", 6, true));
        assert_eq!((t[2].kind.as_str(), t[2].id, t[2].forced), ("subtitle", 2, true));
        let c = chapters_from(&json!([{ "title": "Générique", "time": 0.0 }, { "time": 92.5 }]));
        assert_eq!(c, vec![PlayerChapter { title: "Générique".into(), start_ms: 0 }, PlayerChapter { title: String::new(), start_ms: 92500 }]);
    }

    #[tokio::test]
    async fn fake_player() {
        let (p, mut rx) = FakePlayer::new();
        let player: &dyn VideoPlayer = &p;
        player.send(Command::Load { url: "https://hote/x".into(), title: "Dune".into(), start_ms: 42_000, subs: vec![] }).await.unwrap();
        assert_eq!(rx.recv().await, Some(Event::State(PlayerState { position_ms: 42_000, ..Default::default() })));
        assert_eq!(rx.recv().await, Some(Event::Loaded));
        player.send(Command::SeekBy(-10_000)).await.unwrap();
        player.send(Command::Pause(true)).await.unwrap();
        player.send(Command::Subtitle(None)).await.unwrap();
        assert_eq!(player.state().position_ms, 32_000);
        assert!(player.state().paused);
        *p.fail_next.lock().unwrap() = Some("refusé".into());
        assert_eq!(player.send(Command::Mute(true)).await, Err("refusé".into()));
        assert!(!player.state().muted);
        p.emit(Event::Ended { reason: "eof".into(), error: None });
        player.send(Command::Stop).await.unwrap();
        assert!(player.is_closed());
        assert!(player.send(Command::Toggle).await.is_err());
        assert_eq!(p.sent().len(), 5);
        let mut last = None;
        while let Ok(e) = rx.try_recv() {
            last = Some(e);
        }
        assert_eq!(last, Some(Event::Closed));
    }
}

/// Faux serveur mpv sur un socket Unix : le vrai client ([`MpvIpc`], transport compris) lui parle.
#[cfg(all(test, unix))]
mod mpv_tests {
    use super::*;
    use std::collections::HashSet;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;
    use tokio::sync::oneshot;

    const URL: &str = "https://hote/gregoarr/api/player/v1/stream/JETON-SECRET/Dark%20-%20S01E01.mkv";

    struct FakeMpv {
        path: String,
        /// Commandes reçues, dans l'ordre (objets JSON entiers).
        seen: Arc<Mutex<Vec<Value>>>,
        /// Lignes à envoyer au client (évènements).
        out: mpsc::UnboundedSender<String>,
        /// Valeur rendue pour `time-pos`.
        time_pos: Arc<Mutex<Value>>,
        /// Commandes laissées sans réponse.
        mute: Arc<Mutex<HashSet<&'static str>>>,
        /// Coupe la connexion sans prévenir (processus tué).
        cut: Option<oneshot::Sender<()>>,
        dir: PathBuf,
    }

    impl FakeMpv {
        /// Écoute après `delay` (mpv met un moment à créer son socket).
        fn start(delay: Duration) -> Self {
            let dir = std::env::temp_dir().join(format!("larsen-video-mpv-{:x}", transport::nonce()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = transport::ipc_path(&dir, std::process::id(), transport::nonce());
            let seen = Arc::new(Mutex::new(Vec::new()));
            let time_pos = Arc::new(Mutex::new(Value::Null));
            let mute: Arc<Mutex<HashSet<&'static str>>> = Default::default();
            let (out, mut out_rx) = mpsc::unbounded_channel::<String>();
            let (cut, mut cut_rx) = oneshot::channel();
            let (p, s, tp, mu, replies) = (path.clone(), seen.clone(), time_pos.clone(), mute.clone(), out.clone());
            tokio::spawn(async move {
                tokio::time::sleep(delay).await;
                let listener = UnixListener::bind(&p).unwrap();
                let (stream, _) = listener.accept().await.unwrap();
                let (rd, mut wr) = stream.into_split();
                let mut lines = BufReader::new(rd).lines();
                loop {
                    tokio::select! {
                        _ = &mut cut_rx => break,
                        Some(line) = out_rx.recv() => { if wr.write_all(format!("{line}\n").as_bytes()).await.is_err() { break; } }
                        got = lines.next_line() => {
                            let Ok(Some(line)) = got else { break };
                            let v: Value = serde_json::from_str(&line).unwrap();
                            let name = v["command"][0].as_str().unwrap_or("").to_string();
                            let id = v["request_id"].clone();
                            let data = match (name.as_str(), v["command"][1].as_str()) {
                                ("get_property", Some("time-pos")) => tp.lock().unwrap().clone(),
                                ("get_property", Some("mpv-version")) => json!("mpv v0.40.0"),
                                _ => Value::Null,
                            };
                            s.lock().unwrap().push(v);
                            if mu.lock().unwrap().contains(name.as_str()) { continue; }
                            let reply = if name == "get_property" && data.is_null() {
                                json!({ "request_id": id, "error": "property unavailable" })
                            } else {
                                json!({ "request_id": id, "error": "success", "data": data })
                            };
                            let _ = replies.send(reply.to_string());
                            if name == "quit" { tokio::time::sleep(Duration::from_millis(20)).await; break; }
                        }
                    }
                }
            });
            Self { path, seen, out, time_pos, mute, cut: Some(cut), dir }
        }
        fn event(&self, v: Value) {
            self.out.send(v.to_string()).unwrap();
        }
        fn commands(&self) -> Vec<Value> {
            self.seen.lock().unwrap().iter().map(|v| v["command"].clone()).collect()
        }
    }
    impl Drop for FakeMpv {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    async fn connect(f: &FakeMpv) -> (MpvIpc, mpsc::UnboundedReceiver<Event>) {
        let stream = transport::connect(&f.path, transport::CONNECT_WAIT).await.unwrap();
        MpvIpc::attach(stream, None, None, Surface::Window).await.unwrap()
    }
    async fn next(rx: &mut mpsc::UnboundedReceiver<Event>) -> Event {
        tokio::time::timeout(Duration::from_secs(3), rx.recv()).await.expect("évènement attendu").expect("canal fermé")
    }
    /// Attend que le faux mpv ait reçu une commande qui satisfait `ok`.
    async fn until(f: &FakeMpv, ok: impl Fn(&[Value]) -> bool) {
        for _ in 0..300 {
            if ok(&f.commands()) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("commande attendue, reçues : {:?}", f.commands());
    }

    #[tokio::test]
    async fn connects_late_and_observes_properties() {
        // Le socket n'existe qu'après 300 ms : la connexion est retentée.
        let f = FakeMpv::start(Duration::from_millis(300));
        let (p, _rx) = connect(&f).await;
        let seen = f.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), OBSERVED.len());
        for (i, v) in seen.iter().enumerate() {
            assert_eq!(v["command"], json!(["observe_property", i + 1, OBSERVED[i]]));
            // request_id : croissants à partir de 1, jamais réutilisés.
            assert_eq!(v["request_id"], json!(i + 1));
        }
        for name in ["pause", "duration", "track-list", "aid", "sid", "volume", "mute", "chapter", "chapter-list", "fullscreen", "paused-for-cache"] {
            assert!(OBSERVED.contains(&name));
        }
        assert!(!OBSERVED.contains(&"time-pos"));
        assert_eq!(p.version().await, Some("0.40.0".into()));
        assert!(!p.is_closed());
    }

    #[tokio::test]
    async fn replies_are_matched_by_request_id() {
        // Deux commandes en vol, réponses dans l'ordre inverse : chacune reçoit la sienne.
        let dir = std::env::temp_dir().join(format!("larsen-video-ids-{:x}", transport::nonce()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = transport::ipc_path(&dir, 1, transport::nonce());
        let listener = UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (rd, mut wr) = stream.into_split();
            let mut lines = BufReader::new(rd).lines();
            let a: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            let b: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            for v in [&b, &a] {
                let reply = json!({ "request_id": v["request_id"], "error": "success", "data": v["command"][1] });
                // Un évènement et une ligne illisible glissés entre les réponses ne gênent pas.
                wr.write_all(format!("{{\"event\":\"idle\"}}\nbruit\n{reply}\n").as_bytes()).await.unwrap();
            }
            (a["request_id"].as_u64().unwrap(), b["request_id"].as_u64().unwrap())
        });
        let (ipc, _ev) = Ipc::start(transport::connect(&path, Duration::from_secs(2)).await.unwrap());
        let (ra, rb) = tokio::join!(ipc.command(vec![json!("get_property"), json!("un")]), ipc.command(vec![json!("get_property"), json!("deux")]));
        assert_eq!((ra, rb), (Ok(json!("un")), Ok(json!("deux"))));
        let (ia, ib) = server.await.unwrap();
        assert_ne!(ia, ib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn observed_events_become_state() {
        let f = FakeMpv::start(Duration::ZERO);
        let (p, mut rx) = connect(&f).await;
        f.event(json!({ "event": "property-change", "id": 1, "name": "pause", "data": true }));
        assert_eq!(next(&mut rx).await, Event::State(PlayerState { paused: true, ..Default::default() }));
        f.event(json!({ "event": "property-change", "id": 2, "name": "duration", "data": 3071.0 }));
        f.event(json!({ "event": "property-change", "id": 6, "name": "volume", "data": 65.0 }));
        f.event(json!({ "event": "property-change", "id": 7, "name": "mute", "data": true }));
        f.event(json!({ "event": "property-change", "id": 10, "name": "fullscreen", "data": true }));
        f.event(json!({ "event": "property-change", "id": 11, "name": "paused-for-cache", "data": true }));
        f.event(json!({ "event": "property-change", "id": 4, "name": "aid", "data": 1 }));
        f.event(json!({ "event": "property-change", "id": 5, "name": "sid", "data": false }));
        f.event(json!({ "event": "property-change", "id": 8, "name": "chapter", "data": 2 }));
        let mut last = PlayerState::default();
        for _ in 0..7 {
            match next(&mut rx).await {
                Event::State(s) => last = s,
                other => panic!("{other:?}"),
            }
        }
        let want = PlayerState { position_ms: 0, duration_ms: 3_071_000, paused: true, buffering: true, volume: 65.0, muted: true, fullscreen: true, aid: Some(1), sid: None, chapter: Some(2) };
        assert_eq!(last, want);
        assert_eq!(p.state(), want);
        f.event(json!({ "event": "property-change", "id": 3, "name": "track-list", "data": [{ "id": 1, "type": "audio", "lang": "de", "selected": true }, { "id": 1, "type": "sub", "lang": "fr" }] }));
        match next(&mut rx).await {
            Event::Tracks(t) => assert_eq!((t.len(), t[0].kind.as_str(), t[1].kind.as_str(), t[1].lang.as_str()), (2, "audio", "subtitle", "fr")),
            other => panic!("{other:?}"),
        }
        f.event(json!({ "event": "property-change", "id": 9, "name": "chapter-list", "data": [{ "title": "Un", "time": 0 }, { "title": "Deux", "time": 600.5 }] }));
        assert_eq!(next(&mut rx).await, Event::Chapters(vec![PlayerChapter { title: "Un".into(), start_ms: 0 }, PlayerChapter { title: "Deux".into(), start_ms: 600_500 }]));
    }

    #[tokio::test]
    async fn load_sets_title_before_url_then_adds_subtitles_and_polls_position() {
        let f = FakeMpv::start(Duration::ZERO);
        let (p, mut rx) = connect(&f).await;
        let subs = vec![
            SubSpec { url: "https://hote/gregoarr/api/player/v1/subtitles/JETON-SUB/sub.fr.srt".into(), title: "Français".into(), lang: "fr".into() },
            SubSpec { url: "https://hote/gregoarr/api/player/v1/subtitles/JETON-SUB/sub.en.forced.ass".into(), title: "Anglais (forcés)".into(), lang: "en".into() },
        ];
        p.send(Command::Load { url: URL.into(), title: "Dark · S01E01 · Secrets".into(), start_ms: 42_100, subs }).await.unwrap();
        let cmds: Vec<Value> = f.commands().into_iter().skip(OBSERVED.len()).collect();
        assert_eq!(cmds[0], json!(["set_property", "force-media-title", "Dark · S01E01 · Secrets"]));
        assert_eq!(cmds[1], json!(["set_property", "start", "42.100"]));
        assert_eq!(cmds[2], json!(["set_property", "pause", false]));
        // L'URL part par l'IPC, après le titre.
        assert_eq!(cmds[3], json!(["loadfile", URL, "replace"]));
        // Fichier ouvert : sous-titres externes ajoutés avec leur URL absolue, sans être choisis.
        *f.time_pos.lock().unwrap() = json!(43.5);
        f.event(json!({ "event": "file-loaded" }));
        assert_eq!(next(&mut rx).await, Event::Loaded);
        until(&f, |c| c.iter().filter(|x| x[0] == "sub-add").count() == 2).await;
        let adds: Vec<Value> = f.commands().into_iter().filter(|x| x[0] == "sub-add").collect();
        assert_eq!(adds[0], json!(["sub-add", "https://hote/gregoarr/api/player/v1/subtitles/JETON-SUB/sub.fr.srt", "auto", "Français", "fr"]));
        assert_eq!(adds[1][4], "en");
        // Commandes asynchrones pour mpv : elles ne retiennent pas les suivantes.
        assert!(f.seen.lock().unwrap().iter().filter(|v| v["command"][0] == "sub-add").all(|v| v["async"] == json!(true)));
        assert!(f.seen.lock().unwrap().iter().filter(|v| v["command"][0] != "sub-add").all(|v| v.get("async").is_none()));
        // time-pos : lu une fois par seconde, jamais observé.
        loop {
            if let Event::State(s) = next(&mut rx).await {
                assert_eq!(s.position_ms, 43_500);
                break;
            }
        }
        // Sans position de départ, l'option est remise à « none ».
        p.send(Command::Load { url: URL.into(), title: " ".into(), start_ms: 0, subs: vec![] }).await.unwrap();
        let cmds = f.commands();
        assert!(cmds.contains(&json!(["set_property", "start", "none"])));
        assert!(cmds.contains(&json!(["set_property", "force-media-title", "Vidéo"])));
        // Les autres commandes.
        p.send(Command::SeekTo(90_500)).await.unwrap();
        p.send(Command::SeekBy(-10_000)).await.unwrap();
        p.send(Command::Audio(Some(2))).await.unwrap();
        p.send(Command::Subtitle(None)).await.unwrap();
        p.send(Command::Volume(140.0)).await.unwrap();
        p.send(Command::Mute(true)).await.unwrap();
        p.send(Command::Chapter(3)).await.unwrap();
        p.send(Command::Fullscreen(true)).await.unwrap();
        p.send(Command::Pause(true)).await.unwrap();
        p.send(Command::Toggle).await.unwrap();
        let cmds = f.commands();
        for want in [
            json!(["seek", 90.5, "absolute"]), json!(["seek", -10.0, "relative"]), json!(["set_property", "aid", 2]), json!(["set_property", "sid", "no"]),
            json!(["set_property", "volume", 100.0]), json!(["set_property", "mute", true]), json!(["set_property", "chapter", 3]),
            json!(["set_property", "fullscreen", true]), json!(["set_property", "pause", true]), json!(["cycle", "pause"]),
        ] {
            assert!(cmds.contains(&want), "commande manquante : {want}");
        }
    }

    #[tokio::test]
    async fn end_file_reasons_and_scrubbed_errors() {
        let f = FakeMpv::start(Duration::ZERO);
        let (p, mut rx) = connect(&f).await;
        p.send(Command::Load { url: URL.into(), title: "Dark".into(), start_ms: 0, subs: vec![] }).await.unwrap();
        f.event(json!({ "event": "file-loaded" }));
        assert_eq!(next(&mut rx).await, Event::Loaded);
        f.event(json!({ "event": "end-file", "reason": "eof", "playlist_entry_id": 1 }));
        assert_eq!(next(&mut rx).await, Event::Ended { reason: "eof".into(), error: None });
        // Erreur de chargement : le message ne garde ni l'URL ni le jeton.
        f.event(json!({ "event": "end-file", "reason": "error", "file_error": format!("loading failed: {URL}") }));
        match next(&mut rx).await {
            Event::Ended { reason, error } => {
                let e = error.unwrap();
                assert_eq!(reason, "error");
                assert!(!e.contains("JETON") && !e.contains("https://") && e.contains("loading failed"), "{e}");
            }
            other => panic!("{other:?}"),
        }
        // Une autre URL à jeton citée par mpv est masquée aussi.
        assert_eq!(p.scrub("open https://hote/gregoarr/api/player/v1/subtitles/AUTRE/sub.fr.srt: 410"), "open https://hote/gregoarr/api/player/v1/subtitles/…/sub.fr.srt: 410");
        // « Arrêter » : mpv quitte, la connexion se ferme, le dernier évènement est Closed.
        p.send(Command::Stop).await.unwrap();
        assert!(f.commands().contains(&json!(["quit"])));
        assert_eq!(next(&mut rx).await, Event::Closed);
        assert!(p.is_closed());
        assert!(p.send(Command::Toggle).await.is_err());
    }

    #[tokio::test]
    async fn abrupt_close_fails_pending_commands() {
        let mut f = FakeMpv::start(Duration::ZERO);
        let (p, mut rx) = connect(&f).await;
        // Une commande reste sans réponse, puis le processus est tué.
        f.mute.lock().unwrap().insert("seek");
        let p = Arc::new(p);
        let p2 = p.clone();
        let waiting = tokio::spawn(async move { p2.send(Command::SeekTo(1000)).await });
        until(&f, |c| c.iter().any(|x| x[0] == "seek")).await;
        f.cut.take().unwrap().send(()).unwrap();
        let res = tokio::time::timeout(Duration::from_secs(2), waiting).await.expect("la commande doit échouer sans attendre le délai").unwrap();
        assert_eq!(res, Err(crate::mpv::ipc::CLOSED.to_string()));
        assert_eq!(next(&mut rx).await, Event::Closed);
        assert!(p.is_closed());
        assert_eq!(p.send(Command::Pause(true)).await, Err(crate::mpv::ipc::CLOSED.to_string()));
        // Shutdown annoncé par mpv (fenêtre fermée) : Closed aussi.
        let f = FakeMpv::start(Duration::ZERO);
        let (_p, mut rx) = connect(&f).await;
        f.event(json!({ "event": "shutdown" }));
        assert_eq!(next(&mut rx).await, Event::Closed);
    }

    #[tokio::test]
    async fn stopping_player_counts_as_closed_and_kill_sends_quit() {
        // « Arrêter » : dès l'envoi de `quit`, le lecteur compte comme fermé (une nouvelle
        // lecture ne doit pas partir vers un mpv qui se ferme), avant même la réponse.
        let f = FakeMpv::start(Duration::ZERO);
        let (p, _rx) = connect(&f).await;
        f.mute.lock().unwrap().insert("quit");
        let p = Arc::new(p);
        let p2 = p.clone();
        let stopping = tokio::spawn(async move { p2.send(Command::Stop).await });
        until(&f, |c| c.contains(&json!(["quit"]))).await;
        assert!(p.is_closed());
        stopping.abort();
        // Sortie de l'application : `quit` part par l'IPC avant que le processus soit tué.
        let f = FakeMpv::start(Duration::ZERO);
        let (p, _rx) = connect(&f).await;
        assert!(!p.is_closed());
        p.kill();
        assert!(p.is_closed());
        until(&f, |c| c.contains(&json!(["quit"]))).await;
        // Message sur l'image.
        let f = FakeMpv::start(Duration::ZERO);
        let (p, _rx) = connect(&f).await;
        p.send(Command::Osd { text: "Épisode suivant dans 10 s".into(), ms: 10_000 }).await.unwrap();
        assert!(f.commands().contains(&json!(["show-text", "Épisode suivant dans 10 s", 10_000])));
    }

    fn script(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let exe = dir.join("mpv");
        std::fs::write(&exe, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        exe
    }

    #[tokio::test]
    async fn launch_failure_is_immediate_and_says_why() {
        let dir = std::env::temp_dir().join(format!("larsen-video-launch-{:x}", transport::nonce()));
        let opts = || Options { config_dir: dir.join("cfg"), ..Default::default() };
        // mpv sort tout de suite (option inconnue) : pas d'attente de 5 s, et sa dernière ligne.
        let exe = script(&dir, "echo 'Error parsing option input-media-keys (option not found)'\necho 'Setting commandline option --input-media-keys=no failed.'\nexit 1");
        let t0 = std::time::Instant::now();
        let err = MpvIpc::launch(&exe, opts()).await.err().unwrap();
        assert_eq!(err, "mpv s'est arrêté au lancement : Setting commandline option --input-media-keys=no failed.");
        assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
        // Sortie d'erreur, et un jeton éventuel masqué.
        let exe = script(&dir, "echo 'bad https://h/api/player/v1/stream/JETON/x.mkv' >&2\nexit 2");
        let err = MpvIpc::launch(&exe, opts()).await.err().unwrap();
        assert_eq!(err, "mpv s'est arrêté au lancement : bad https://h/api/player/v1/stream/…/x.mkv");
        // Rien d'écrit : le code de sortie.
        let exe = script(&dir, "exit 3");
        let err = MpvIpc::launch(&exe, opts()).await.err().unwrap();
        assert_eq!(err, "mpv s'est arrêté au lancement (code 3)");
        // Exécutable absent.
        let err = MpvIpc::launch(&dir.join("absent"), opts()).await.err().unwrap();
        assert!(err.starts_with("Lancement de mpv impossible"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Essai contre un vrai mpv, sans écran ni son : seulement si `LARSEN_TEST_MPV` donne son
    /// chemin (`LARSEN_TEST_MPV=/usr/bin/mpv cargo test -p larsen-video real_mpv`).
    #[tokio::test]
    async fn real_mpv() {
        let Ok(exe) = std::env::var("LARSEN_TEST_MPV") else { return };
        let dir = std::env::temp_dir().join(format!("larsen-video-real-{:x}", transport::nonce()));
        std::fs::create_dir_all(dir.join("mpv")).unwrap();
        // Le dossier de configuration de Larsen est lu : ce mpv.conf met le volume à 37.
        std::fs::write(dir.join("mpv").join("mpv.conf"), "volume=37\n").unwrap();
        // 4 s de silence en WAV (8 kHz, mono, 8 bits).
        let n: u32 = 8000 * 4;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + n).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&8u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&n.to_le_bytes());
        wav.extend(std::iter::repeat(128u8).take(n as usize));
        let file = dir.join("silence.wav");
        std::fs::write(&file, wav).unwrap();

        let (p, mut rx) = MpvIpc::launch(Path::new(&exe), Options { config_dir: dir.clone(), surface: Surface::Hidden, ..Default::default() }).await.expect("lancement de mpv");
        assert!(p.version().await.is_some());
        p.send(Command::Load { url: file.to_string_lossy().into_owned(), title: "Silence".into(), start_ms: 2_000, subs: vec![] }).await.unwrap();
        let (mut loaded, mut duration, mut position, mut eof, mut volume) = (false, 0, 0, false, 0.0);
        let end = tokio::time::Instant::now() + Duration::from_secs(15);
        while !eof {
            let ev = tokio::time::timeout_at(end, rx.recv()).await.expect("fin de fichier attendue").expect("canal fermé");
            match ev {
                Event::Loaded => loaded = true,
                Event::State(s) => {
                    duration = duration.max(s.duration_ms);
                    volume = s.volume;
                    if loaded {
                        position = position.max(s.position_ms);
                    }
                }
                Event::Ended { reason, .. } => eof = reason == "eof",
                Event::Closed => panic!("mpv fermé avant la fin"),
                _ => {}
            }
        }
        assert!(loaded);
        assert_eq!(volume, 37.0);
        assert!((3_900..=4_100).contains(&duration), "durée {duration}");
        // Départ à 2 s : la position lue ne repart pas de 0.
        assert!((2_000..=4_100).contains(&position), "position {position}");
        // Au repos après la fin (`--idle=yes`) : le lecteur reste utilisable, puis s'arrête.
        assert!(!p.is_closed());
        p.send(Command::Osd { text: "Suite".into(), ms: 1000 }).await.unwrap();
        p.send(Command::Stop).await.unwrap();
        assert!(p.is_closed());
        loop {
            if tokio::time::timeout_at(end, rx.recv()).await.expect("fermeture attendue") == Some(Event::Closed) {
                break;
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
