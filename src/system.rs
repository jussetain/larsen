//! Réglages « système » et intégrations, pilotés par la page Réglages (ui/settings.js) :
//!
//! - lancement à l'ouverture de session Windows (tauri-plugin-autostart, clé Run du registre)
//!   et démarrage réduit dans la zone de notification dans ce cas ;
//! - raccourcis clavier globaux, actifs même quand la fenêtre n'a pas le focus
//!   (tauri-plugin-global-shortcut) → événement `onde://hotkey` ("toggle", "next", "prev",
//!   "volup", "voldown", "show") ;
//! - notification Windows au changement de titre (tauri-plugin-notification) ;
//! - Discord Rich Presence (client IPC `discord-rich-presence`, dans un fil dédié) ;
//! - scrobbling Last.fm avec la clé d'API et le secret saisis par l'utilisateur
//!   (aucun identifiant n'est livré avec l'application).
//!
//! Les réglages sont gardés dans `system.json` (dossier de configuration de l'app),
//! à part de `config.json` (session Plex).

// Mobile : raccourcis, Discord et lancement au démarrage sont absents (voir plus bas).
#![cfg_attr(mobile, allow(dead_code, unused_imports))]

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{
    mpsc::{self, RecvTimeoutError},
    Arc, Mutex,
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
#[cfg(desktop)]
use tauri::Emitter;
use tauri::{App, AppHandle, Manager, Runtime, State};
// Bureau seulement : lancement à l'ouverture de session et raccourcis globaux n'existent pas
// sur iOS (réglages ignorés ou refusés avec un message clair), pas plus que Discord.
#[cfg(desktop)]
use tauri_plugin_autostart::ManagerExt as _;
#[cfg(desktop)]
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutEvent, ShortcutState};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;

/// ⚠ À REMPLACER : identifiant de VOTRE application Discord.
/// Créez-la sur https://discord.com/developers/applications (New Application), copiez
/// « Application ID » ici, et téléversez une image nommée `onde` dans
/// Rich Presence › Art Assets. L'identifiant peut aussi être saisi dans
/// Réglages › Intégrations sans recompiler.
pub const DISCORD_APP_ID: &str = "000000000000000000";

/// Argument passé par l'entrée « Run » du registre : permet de savoir qu'on a été lancé
/// à l'ouverture de session (et donc de démarrer réduit si demandé).
pub const AUTOSTART_ARG: &str = "--autostart";

const MAIN: &str = "main";
const LASTFM_API: &str = "https://ws.audioscrobbler.com/2.0/";

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LastFm {
    pub enabled: bool,
    pub api_key: String,
    /// Secret partagé et clé de session : au trousseau (secrets.rs), jamais écrits ici.
    #[serde(skip_serializing)]
    pub secret: String,
    #[serde(skip_serializing)]
    pub session: String,
    pub user: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SysConfig {
    pub start_minimized: bool,
    pub hotkeys_on: bool,
    /// action → raccourci au format accélérateur ("Ctrl+Alt+Space") ; vide = aucun
    pub hotkeys: BTreeMap<String, String>,
    pub notify: bool,
    pub discord: bool,
    /// vide = DISCORD_APP_ID
    pub discord_app_id: String,
    pub lastfm: LastFm,
}

pub const HOTKEY_ACTIONS: [&str; 6] = ["toggle", "next", "prev", "volup", "voldown", "show"];

impl Default for SysConfig {
    fn default() -> Self {
        let hk = [
            ("toggle", "Ctrl+Alt+Space"),
            ("next", "Ctrl+Alt+ArrowRight"),
            ("prev", "Ctrl+Alt+ArrowLeft"),
            ("volup", "Ctrl+Alt+ArrowUp"),
            ("voldown", "Ctrl+Alt+ArrowDown"),
            ("show", ""),
        ];
        SysConfig {
            start_minimized: false,
            hotkeys_on: false,
            hotkeys: hk.iter().map(|(a, k)| (a.to_string(), k.to_string())).collect(),
            notify: false,
            discord: false,
            discord_app_id: String::new(),
            lastfm: LastFm::default(),
        }
    }
}

pub struct Sys {
    cfg: Mutex<SysConfig>,
    path: PathBuf,
    #[cfg(desktop)]
    hotkeys: Mutex<Vec<(Shortcut, String)>>,
    hotkey_errors: Mutex<BTreeMap<String, String>>,
    discord: Mutex<mpsc::Sender<Rpc>>,
    discord_status: Arc<Mutex<String>>,
    lastfm_token: Mutex<Option<String>>,
    lastfm_status: Mutex<String>,
    /// Trousseau du système et dernier (secret, session) qui y a été porté.
    secrets: Arc<dyn crate::secrets::Store>,
    stored: Mutex<(String, String)>,
    /// Le trousseau a refusé : secret et session restent dans system.json, comme avant.
    plain: std::sync::atomic::AtomicBool,
}

impl Sys {
    fn snapshot(&self) -> SysConfig {
        self.cfg.lock().unwrap().clone()
    }
    fn save(&self) -> Result<(), String> {
        use crate::secrets::{sync, LASTFM_SECRET, LASTFM_SESSION};
        use std::sync::atomic::Ordering;
        let data = {
            let c = self.cfg.lock().unwrap();
            let mut old = self.stored.lock().unwrap();
            if !self.plain.load(Ordering::Relaxed) {
                let st = self.secrets.as_ref();
                let ok = sync(st, LASTFM_SECRET, Some(&old.0), Some(&c.lastfm.secret)).is_ok() && sync(st, LASTFM_SESSION, Some(&old.1), Some(&c.lastfm.session)).is_ok();
                if ok {
                    *old = (c.lastfm.secret.clone(), c.lastfm.session.clone());
                } else {
                    self.plain.store(true, Ordering::Relaxed);
                }
            }
            let mut v = serde_json::to_value(&*c).map_err(|e| e.to_string())?;
            if self.plain.load(Ordering::Relaxed) {
                v["lastfm"]["secret"] = json!(c.lastfm.secret);
                v["lastfm"]["session"] = json!(c.lastfm.session);
            }
            serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?
        };
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&self.path, data).map_err(|e| e.to_string())
    }
    fn discord_app_id(c: &SysConfig) -> String {
        let id = c.discord_app_id.trim();
        if id.is_empty() { DISCORD_APP_ID.to_string() } else { id.to_string() }
    }
    fn push_discord(&self) {
        let c = self.snapshot();
        let _ = self.discord.lock().unwrap().send(Rpc::Config { on: c.discord, app_id: Self::discord_app_id(&c) });
    }
}

/// Plugins à enregistrer sur le Builder (avant `setup`). Mobile : notifications seulement.
#[cfg(mobile)]
pub fn plugins<R: Runtime>(b: tauri::Builder<R>) -> tauri::Builder<R> {
    b.plugin(tauri_plugin_notification::init())
}

/// Plugins à enregistrer sur le Builder (avant `setup`).
#[cfg(desktop)]
pub fn plugins<R: Runtime>(b: tauri::Builder<R>) -> tauri::Builder<R> {
    b.plugin(tauri_plugin_autostart::init(
        tauri_plugin_autostart::MacosLauncher::LaunchAgent,
        Some(vec![AUTOSTART_ARG]),
    ))
    .plugin(tauri_plugin_notification::init())
    .plugin(
        tauri_plugin_global_shortcut::Builder::new()
            .with_handler(|app, shortcut, ev: ShortcutEvent| {
                if ev.state() != ShortcutState::Pressed {
                    return;
                }
                let Some(sys) = app.try_state::<Sys>() else { return };
                let action = sys
                    .hotkeys
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(s, _)| s.id() == shortcut.id())
                    .map(|(_, a)| a.clone());
                if let Some(a) = action {
                    if a == "show" {
                        if let Some(w) = app.get_webview_window(MAIN) {
                            let _ = w.unminimize();
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    let _ = app.emit_to(MAIN, "onde://hotkey", a);
                }
            })
            .build(),
    )
}

/// À appeler dans `setup`, avant `desktop::setup`. La fenêtre principale est créée
/// masquée (tauri.conf.json) : on l'affiche ici, sauf démarrage réduit.
pub fn setup(app: &mut App) -> tauri::Result<()> {
    let path = app.path().app_config_dir()?.join("system.json");
    let mut cfg: SysConfig = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    // Secret et session Last.fm : au trousseau (même règle de migration que les jetons Plex).
    let store: Arc<dyn crate::secrets::Store> = Arc::new(crate::secrets::Keyring::new(&app.config().identifier));
    let adopted = {
        use crate::secrets::{adopt, LASTFM_SECRET, LASTFM_SESSION};
        let (mut a, mut b) = (Some(std::mem::take(&mut cfg.lastfm.secret)), Some(std::mem::take(&mut cfg.lastfm.session)));
        let r = [adopt(store.as_ref(), LASTFM_SECRET, &mut a), adopt(store.as_ref(), LASTFM_SESSION, &mut b)];
        cfg.lastfm.secret = a.unwrap_or_default();
        cfg.lastfm.session = b.unwrap_or_default();
        r
    };
    let plain = adopted.contains(&crate::secrets::Adopted::KeptInFile);
    let migrated = adopted.contains(&crate::secrets::Adopted::Migrated);
    let stored = if plain { Default::default() } else { (cfg.lastfm.secret.clone(), cfg.lastfm.session.clone()) };

    let autostarted = std::env::args().any(|a| a == AUTOSTART_ARG);
    if let Some(w) = app.get_webview_window(MAIN) {
        if !(autostarted && cfg.start_minimized) {
            let _ = w.show();
        }
    }

    let (tx, rx) = mpsc::channel();
    let status = Arc::new(Mutex::new("off".to_string()));
    let st = status.clone();
    std::thread::Builder::new()
        .name("discord-rpc".into())
        .spawn(move || discord_thread(rx, st))
        .ok();

    let sys = Sys {
        cfg: Mutex::new(cfg),
        path,
        #[cfg(desktop)]
        hotkeys: Mutex::new(Vec::new()),
        hotkey_errors: Mutex::new(BTreeMap::new()),
        discord: Mutex::new(tx),
        discord_status: status,
        lastfm_token: Mutex::new(None),
        lastfm_status: Mutex::new(String::new()),
        secrets: store,
        stored: Mutex::new(stored),
        plain: std::sync::atomic::AtomicBool::new(plain),
    };
    if migrated {
        let _ = sys.save();
    }
    sys.push_discord();
    app.manage(sys);
    #[cfg(desktop)]
    {
        let handle = app.handle().clone();
        apply_hotkeys(&handle, &handle.state::<Sys>());
    }
    Ok(())
}

#[cfg(mobile)]
fn apply_hotkeys(_app: &AppHandle, _sys: &Sys) {}

#[cfg(desktop)]
fn apply_hotkeys(app: &AppHandle, sys: &Sys) {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    let c = sys.snapshot();
    let mut map = Vec::new();
    let mut errs = BTreeMap::new();
    if c.hotkeys_on {
        for (action, accel) in &c.hotkeys {
            let accel = accel.trim();
            if accel.is_empty() || !HOTKEY_ACTIONS.contains(&action.as_str()) {
                continue;
            }
            match accel.parse::<Shortcut>() {
                Ok(sc) => {
                    if map.iter().any(|(s, _): &(Shortcut, String)| s.id() == sc.id()) {
                        errs.insert(action.clone(), "Déjà utilisé par une autre action.".to_string());
                    } else if let Err(e) = gs.register(sc) {
                        errs.insert(action.clone(), format!("Indisponible (déjà pris par une autre application ?) : {e}"));
                    } else {
                        map.push((sc, action.clone()));
                    }
                }
                Err(_) => {
                    errs.insert(action.clone(), "Combinaison invalide.".to_string());
                }
            }
        }
    }
    *sys.hotkeys.lock().unwrap() = map;
    *sys.hotkey_errors.lock().unwrap() = errs;
}

/* ───────────────────────── Commandes ───────────────────────── */

#[derive(Serialize)]
pub struct SysView {
    start_minimized: bool,
    autostart: bool,
    hotkeys_on: bool,
    hotkeys: BTreeMap<String, String>,
    hotkey_errors: BTreeMap<String, String>,
    notify: bool,
    discord: bool,
    discord_app_id: String,
    discord_placeholder: bool,
    discord_status: String,
    lastfm: Value,
    version: String,
    tauri: String,
    webview: String,
    config_dir: String,
}

fn view(app: &AppHandle, sys: &Sys) -> SysView {
    let c = sys.snapshot();
    SysView {
        start_minimized: c.start_minimized,
        #[cfg(desktop)]
        autostart: app.autolaunch().is_enabled().unwrap_or(false),
        #[cfg(mobile)]
        autostart: false,
        hotkeys_on: c.hotkeys_on,
        hotkeys: c.hotkeys.clone(),
        hotkey_errors: sys.hotkey_errors.lock().unwrap().clone(),
        notify: c.notify,
        discord: c.discord,
        discord_app_id: c.discord_app_id.clone(),
        discord_placeholder: !valid_app_id(&Sys::discord_app_id(&c)),
        discord_status: sys.discord_status.lock().unwrap().clone(),
        lastfm: json!({
            "enabled": c.lastfm.enabled,
            "api_key": c.lastfm.api_key,
            "has_secret": !c.lastfm.secret.is_empty(),
            "user": c.lastfm.user,
            "connected": !c.lastfm.session.is_empty(),
            "pending": sys.lastfm_token.lock().unwrap().is_some(),
            "status": sys.lastfm_status.lock().unwrap().clone(),
            "plain": sys.plain.load(std::sync::atomic::Ordering::Relaxed),
        }),
        version: app.package_info().version.to_string(),
        tauri: tauri::VERSION.to_string(),
        webview: tauri::webview_version().unwrap_or_default(),
        config_dir: sys.path.parent().map(|p| p.display().to_string()).unwrap_or_default(),
    }
}

#[tauri::command]
pub fn sys_get(app: AppHandle, sys: State<Sys>) -> SysView {
    view(&app, &sys)
}

/// Applique un sous-ensemble de réglages : { start_minimized, autostart, hotkeys_on,
/// hotkeys: { action: accel }, notify, discord, discord_app_id, lastfm_enabled }.
#[tauri::command]
pub fn sys_set(patch: Value, app: AppHandle, sys: State<Sys>) -> Result<SysView, String> {
    let p = patch.as_object().ok_or("Réglages invalides.")?;
    #[cfg(mobile)]
    if p.get("autostart").and_then(Value::as_bool) == Some(true) {
        return Err("Le lancement à l'ouverture de session n'existe pas sur iOS.".into());
    }
    #[cfg(desktop)]
    if let Some(on) = p.get("autostart").and_then(Value::as_bool) {
        let al = app.autolaunch();
        let r = if on { al.enable() } else { al.disable() };
        r.map_err(|e| format!("Lancement au démarrage : {e}"))?;
    }
    {
        let mut c = sys.cfg.lock().unwrap();
        if let Some(v) = p.get("start_minimized").and_then(Value::as_bool) {
            c.start_minimized = v;
        }
        if let Some(v) = p.get("hotkeys_on").and_then(Value::as_bool) {
            c.hotkeys_on = v;
        }
        if let Some(h) = p.get("hotkeys").and_then(Value::as_object) {
            for (k, v) in h {
                if HOTKEY_ACTIONS.contains(&k.as_str()) {
                    c.hotkeys.insert(k.clone(), v.as_str().unwrap_or("").trim().to_string());
                }
            }
        }
        if let Some(v) = p.get("notify").and_then(Value::as_bool) {
            c.notify = v;
        }
        if let Some(v) = p.get("discord").and_then(Value::as_bool) {
            c.discord = v;
        }
        if let Some(v) = p.get("discord_app_id").and_then(Value::as_str) {
            let v = v.trim();
            if !v.is_empty() && !valid_app_id(v) {
                return Err("L'identifiant d'application Discord est un nombre de 17 à 20 chiffres.".into());
            }
            c.discord_app_id = v.to_string();
        }
        if let Some(v) = p.get("lastfm_enabled").and_then(Value::as_bool) {
            c.lastfm.enabled = v;
        }
    }
    if p.contains_key("hotkeys_on") || p.contains_key("hotkeys") {
        apply_hotkeys(&app, &sys);
    }
    if p.contains_key("discord") || p.contains_key("discord_app_id") {
        sys.push_discord();
    }
    sys.save()?;
    Ok(view(&app, &sys))
}

/// Notification Windows « titre suivant » (si activée dans les réglages).
#[tauri::command]
pub fn sys_notify(title: String, body: String, app: AppHandle, sys: State<Sys>) -> Result<(), String> {
    if !sys.snapshot().notify {
        return Ok(());
    }
    app.notification().builder().title(title).body(body).show().map_err(|e| e.to_string())
}

/// Présence Discord : titre en cours (ou rien si `playing` est faux / pas de titre).
#[tauri::command]
pub fn sys_presence(
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    duration_ms: Option<u64>,
    position_ms: Option<u64>,
    playing: bool,
    sys: State<Sys>,
) {
    let p = match (playing, title) {
        (true, Some(title)) if !title.is_empty() => {
            let now = now_ms();
            let start = now - position_ms.unwrap_or(0) as i64;
            Some(Presence {
                title,
                artist: artist.unwrap_or_default(),
                album: album.unwrap_or_default(),
                start,
                end: duration_ms.filter(|d| *d > 0).map(|d| start + d as i64),
            })
        }
        _ => None,
    };
    let _ = sys.discord.lock().unwrap().send(Rpc::Track(p));
}

#[tauri::command]
pub fn sys_clear_cache(app: AppHandle) {
    crate::stream::clear_cache();
    #[cfg(desktop)]
    crate::offline::clear_preload(&app.state::<crate::offline::Media>());
    let _ = &app;
}

#[tauri::command]
pub fn sys_open_url(url: String, app: AppHandle) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("Adresse refusée.".into());
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}

/* ───────────────────────── Discord Rich Presence ───────────────────────── */

struct Presence {
    title: String,
    artist: String,
    album: String,
    start: i64,
    end: Option<i64>,
}

enum Rpc {
    Config { on: bool, app_id: String },
    Track(Option<Presence>),
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn valid_app_id(id: &str) -> bool {
    (17..=20).contains(&id.len()) && id.chars().all(|c| c.is_ascii_digit()) && id.chars().any(|c| c != '0')
}

/// Discord exige 2 à 128 caractères par champ.
fn field(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let mut out: String = s.chars().take(127).collect();
    if out.chars().count() < 2 {
        out.push(' ');
        out.push('\u{200b}');
    }
    Some(out)
}

/// Mobile : pas de client Discord local à qui parler.
#[cfg(mobile)]
fn discord_thread(rx: mpsc::Receiver<Rpc>, status: Arc<Mutex<String>>) {
    while let Ok(m) = rx.recv() {
        if let Rpc::Config { on, .. } = m {
            *status.lock().unwrap() = if on { "unavailable" } else { "off" }.to_string();
        }
    }
}

#[cfg(desktop)]
fn discord_thread(rx: mpsc::Receiver<Rpc>, status: Arc<Mutex<String>>) {
    use discord_rich_presence::{
        activity::{Activity, ActivityType, Assets, Timestamps},
        DiscordIpc, DiscordIpcClient,
    };
    let set = |s: &str| *status.lock().unwrap() = s.to_string();
    let mut on = false;
    let mut app_id = String::new();
    let mut client: Option<DiscordIpcClient> = None;
    let mut current: Option<Presence> = None;
    let mut dirty = false;

    let connect = |id: &str| -> Result<DiscordIpcClient, String> {
        let mut c = DiscordIpcClient::new(id);
        c.connect_ipc().map_err(|_| "unavailable".to_string())?;
        c.send(json!({ "v": 1, "client_id": id }), 0).map_err(|_| "unavailable".to_string())?;
        let (op, v) = c.recv().map_err(|_| "unavailable".to_string())?;
        if op == 2 || v["evt"] == "ERROR" {
            let _ = c.close();
            let msg = v["message"].as_str().or(v["data"]["message"].as_str()).unwrap_or("identifiant refusé");
            return Err(format!("rejected:{msg}"));
        }
        Ok(c)
    };

    loop {
        let wait = if on && client.is_none() { 20 } else { 3600 };
        match rx.recv_timeout(Duration::from_secs(wait)) {
            Ok(Rpc::Config { on: o, app_id: id }) => {
                if !o || id != app_id {
                    if let Some(mut c) = client.take() {
                        let _ = c.clear_activity();
                        let _ = c.close();
                    }
                }
                on = o;
                app_id = id;
                dirty = true;
                if !on {
                    set("off");
                }
            }
            Ok(Rpc::Track(p)) => {
                current = p;
                dirty = true;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if !on {
            continue;
        }
        if !valid_app_id(&app_id) {
            set("unconfigured");
            continue;
        }
        if client.is_none() {
            set("connecting");
            match connect(&app_id) {
                Ok(c) => {
                    client = Some(c);
                    set("connected");
                    dirty = true;
                }
                Err(e) => {
                    set(&e);
                    continue;
                }
            }
        }
        if !dirty {
            continue;
        }
        let Some(c) = client.as_mut() else { continue };
        let res = match &current {
            Some(p) => {
                let mut a = Activity::new().activity_type(ActivityType::Listening);
                if let Some(t) = field(&p.title) {
                    a = a.details(t);
                }
                if let Some(ar) = field(&p.artist) {
                    a = a.state(ar);
                }
                let mut assets = Assets::new().large_image("onde");
                if let Some(al) = field(&p.album) {
                    assets = assets.large_text(al);
                }
                a = a.assets(assets);
                let mut ts = Timestamps::new().start(p.start);
                if let Some(e) = p.end {
                    ts = ts.end(e);
                }
                a = a.timestamps(ts);
                c.set_activity(a)
            }
            None => c.clear_activity(),
        };
        // Lecture de la réponse : évite de remplir le tube, et détecte une déconnexion.
        match res.and_then(|_| c.recv()) {
            Ok((_, v)) => {
                dirty = false;
                if v["evt"] == "ERROR" {
                    set(&format!("error:{}", v["data"]["message"].as_str().unwrap_or("erreur Discord")));
                } else {
                    set("connected");
                }
            }
            Err(_) => {
                if let Some(mut c) = client.take() {
                    let _ = c.close();
                }
                set("unavailable");
            }
        }
    }
}

/* ───────────────────────── Last.fm ─────────────────────────
   API « desktop » : auth.getToken → l'utilisateur autorise dans son navigateur →
   auth.getSession. Les appels sont signés (md5 des paramètres triés + secret). */

fn lastfm_sign(params: &BTreeMap<String, String>, secret: &str) -> String {
    let mut s = String::new();
    for (k, v) in params {
        s.push_str(k);
        s.push_str(v);
    }
    s.push_str(secret);
    format!("{:x}", md5::compute(s.as_bytes()))
}

async fn lastfm_call(http: &reqwest::Client, mut params: BTreeMap<String, String>, secret: &str, post: bool) -> Result<Value, String> {
    let sig = lastfm_sign(&params, secret);
    params.insert("api_sig".into(), sig);
    params.insert("format".into(), "json".into());
    let mut u = reqwest::Url::parse(LASTFM_API).map_err(|e| e.to_string())?;
    u.query_pairs_mut().extend_pairs(params.iter());
    let r = if post {
        let body = u.query().unwrap_or_default().to_string();
        http.post(LASTFM_API)
            .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body)
    } else {
        http.get(u)
    }
    .header(reqwest::header::USER_AGENT, concat!("Larsen/", env!("CARGO_PKG_VERSION")))
    .timeout(Duration::from_secs(15))
    .send()
    .await
    .map_err(|e| format!("Last.fm injoignable : {e}"))?;
    let v: Value = r.json().await.map_err(|e| format!("Réponse Last.fm illisible : {e}"))?;
    if v.get("error").is_some() {
        return Err(v["message"].as_str().unwrap_or("erreur Last.fm").to_string());
    }
    Ok(v)
}

fn base_params(method: &str, api_key: &str) -> BTreeMap<String, String> {
    let mut p = BTreeMap::new();
    p.insert("method".to_string(), method.to_string());
    p.insert("api_key".to_string(), api_key.to_string());
    p
}

/// Étape 1 : enregistre la clé/le secret de l'utilisateur, demande un jeton et ouvre la page
/// d'autorisation Last.fm dans le navigateur.
#[tauri::command]
pub async fn lastfm_connect(
    api_key: String,
    secret: String,
    app: AppHandle,
    sys: State<'_, Sys>,
    core: State<'_, crate::App>,
) -> Result<(), String> {
    let (api_key, secret) = (api_key.trim().to_string(), secret.trim().to_string());
    if api_key.len() != 32 || secret.len() != 32 {
        return Err("La clé d'API et le secret Last.fm font 32 caractères chacun.".into());
    }
    let v = lastfm_call(&core.http, base_params("auth.getToken", &api_key), &secret, false).await?;
    let token = v["token"].as_str().ok_or("Jeton Last.fm manquant.")?.to_string();
    {
        let mut c = sys.cfg.lock().unwrap();
        c.lastfm.api_key = api_key.clone();
        c.lastfm.secret = secret;
        c.lastfm.session.clear();
        c.lastfm.user.clear();
    }
    sys.save()?;
    *sys.lastfm_token.lock().unwrap() = Some(token.clone());
    let url = format!("https://www.last.fm/api/auth/?api_key={api_key}&token={token}");
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}

/// Étape 2 (après autorisation dans le navigateur) : échange le jeton contre une session.
#[tauri::command]
pub async fn lastfm_finish(app: AppHandle, sys: State<'_, Sys>, core: State<'_, crate::App>) -> Result<SysView, String> {
    let token = sys.lastfm_token.lock().unwrap().clone().ok_or("Aucune autorisation en cours.")?;
    let c = sys.snapshot();
    let mut p = base_params("auth.getSession", &c.lastfm.api_key);
    p.insert("token".into(), token);
    let v = lastfm_call(&core.http, p, &c.lastfm.secret, false)
        .await
        .map_err(|e| format!("Autorisation non confirmée : {e}"))?;
    let key = v["session"]["key"].as_str().ok_or("Session Last.fm manquante.")?.to_string();
    let user = v["session"]["name"].as_str().unwrap_or_default().to_string();
    {
        let mut c = sys.cfg.lock().unwrap();
        c.lastfm.session = key;
        c.lastfm.user = user;
        c.lastfm.enabled = true;
    }
    *sys.lastfm_token.lock().unwrap() = None;
    *sys.lastfm_status.lock().unwrap() = String::new();
    sys.save()?;
    Ok(view(&app, &sys))
}

#[tauri::command]
pub fn lastfm_disconnect(app: AppHandle, sys: State<Sys>) -> Result<SysView, String> {
    {
        let mut c = sys.cfg.lock().unwrap();
        c.lastfm = LastFm::default();
    }
    *sys.lastfm_token.lock().unwrap() = None;
    *sys.lastfm_status.lock().unwrap() = String::new();
    sys.save()?;
    Ok(view(&app, &sys))
}

fn track_params(method: &str, c: &LastFm, artist: &str, track: &str, album: &str, duration_s: Option<u64>) -> BTreeMap<String, String> {
    let mut p = base_params(method, &c.api_key);
    p.insert("sk".into(), c.session.clone());
    p.insert("artist".into(), artist.to_string());
    p.insert("track".into(), track.to_string());
    if !album.is_empty() {
        p.insert("album".into(), album.to_string());
    }
    if let Some(d) = duration_s.filter(|d| *d > 0) {
        p.insert("duration".into(), d.to_string());
    }
    p
}

/// `scrobble` faux : « en cours d'écoute » ; vrai : écoute comptée (`timestamp` = début, secondes Unix).
#[tauri::command]
pub async fn lastfm_track(
    artist: String,
    track: String,
    album: Option<String>,
    duration_ms: Option<u64>,
    scrobble: bool,
    timestamp: Option<i64>,
    sys: State<'_, Sys>,
    core: State<'_, crate::App>,
) -> Result<(), String> {
    let c = sys.snapshot().lastfm;
    if !c.enabled || c.session.is_empty() || artist.is_empty() || track.is_empty() {
        return Ok(());
    }
    let album = album.unwrap_or_default();
    let dur = duration_ms.map(|d| d / 1000);
    let res = if scrobble {
        let mut p = track_params("track.scrobble", &c, &artist, &track, &album, dur);
        p.insert("timestamp".into(), timestamp.unwrap_or_else(|| now_ms() / 1000).to_string());
        lastfm_call(&core.http, p, &c.secret, true).await
    } else {
        lastfm_call(&core.http, track_params("track.updateNowPlaying", &c, &artist, &track, &album, dur), &c.secret, true).await
    };
    let msg = match &res {
        Ok(_) if scrobble => format!("Dernière écoute envoyée : {artist} — {track}"),
        Ok(_) => String::new(),
        Err(e) => format!("Erreur : {e}"),
    };
    if !msg.is_empty() {
        *sys.lastfm_status.lock().unwrap() = msg;
    }
    res.map(|_| ())
}
