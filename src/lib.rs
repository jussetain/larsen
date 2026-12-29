//! Larsen : cœur de l'application (bibliothèque). Le binaire de bureau (src/main.rs) appelle
//! [`run`] ; sur iOS, c'est le projet Xcode généré par `tauri ios init` qui l'appelle via le
//! point d'entrée mobile (`tauri::mobile_entry_point`).
//!
//! Propre au bureau (`#[cfg(desktop)]`) : zone de notification, SMTC, mini-lecteur
//! (desktop.rs), mises à jour intégrées (update.rs), instance unique, lancement au démarrage
//! et raccourcis globaux (system.rs), vidéo (video.rs). Sur mobile, mobile.rs et update_mobile.rs fournissent
//! les mêmes commandes (erreur claire, ou relais vers le lecteur natif), et native_audio.rs
//! construit côté Rust les URL de flux (jeton compris) passées au plugin native-audio.

#[cfg(desktop)]
mod desktop;
#[cfg(mobile)]
#[path = "mobile.rs"]
mod desktop;
mod acquire;
mod disk;
#[cfg(desktop)]
mod offline;
mod index;
mod jam;
mod greg;
mod listens;
mod live;
mod lyrics;
mod multi;
mod native_audio;
mod plex;
mod reco;
mod stream;
mod link;
mod open;
mod subsonic;
#[allow(dead_code)] // repris tel quel de core/ : tout n'est pas encore appelé ici
#[allow(dead_code)] // règles communes : certaines sont encore appliquées par la page
mod secrets;
mod sendlog;
#[cfg(test)]
mod fakeplex;
mod system;
#[allow(dead_code)]
// Règles communes avec l'app iOS (recherche, vu à 90 %, choix de la copie, hors ligne…) : source
// unique dans la crate larsen-index, sans copie ici.
use larsen_index::{matching, rules};
#[cfg(desktop)]
mod update;
#[cfg(mobile)]
#[path = "update_mobile.rs"]
mod update;
#[cfg(desktop)]
mod pvideo;
#[cfg(desktop)]
mod video;
#[cfg(desktop)]
mod vlib;

use plex::{Config, ServerInfo};
use serde::Serialize;
use serde_json::Value;
use std::{path::PathBuf, sync::atomic::{AtomicBool, Ordering}, sync::{Arc, Mutex}, time::Duration};
use tauri::{Manager, State};
use tauri_plugin_opener::OpenerExt;

struct App {
    cfg: Mutex<Config>,
    path: PathBuf,
    http: reqwest::Client,
    /// Serveurs des amis (bibliothèque commune) : voir multi.rs.
    reg: multi::Registry,
    /// Trousseau du système : jetons Plex (voir secrets.rs).
    secrets: Arc<dyn secrets::Store>,
    /// Le trousseau a refusé : les jetons restent dans config.json, comme avant.
    plain: AtomicBool,
}

impl App {
    fn snapshot(&self) -> Config {
        self.cfg.lock().unwrap().clone()
    }
    /// Contenu de config.json : sans jeton, sauf si le trousseau a refusé (`plain`).
    fn disk(c: &Config, plain: bool) -> Result<Vec<u8>, String> {
        let mut v = serde_json::to_value(c).map_err(|e| e.to_string())?;
        if plain {
            v["user_token"] = serde_json::json!(c.user_token);
            if let (Some(s), Some(o)) = (&c.server, v.get_mut("server").and_then(Value::as_object_mut)) {
                o.insert("token".into(), serde_json::json!(s.token));
            }
        }
        serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())
    }
    fn update(&self, f: impl FnOnce(&mut Config)) -> Result<(), String> {
        let data = {
            let mut c = self.cfg.lock().unwrap();
            let before = (c.user_token.clone(), c.server.as_ref().map(|s| s.token.clone()));
            f(&mut c);
            let after = (c.user_token.clone(), c.server.as_ref().map(|s| s.token.clone()));
            if !self.plain.load(Ordering::Relaxed) {
                let store = self.secrets.as_ref();
                let ok = secrets::sync(store, secrets::PLEX_USER, before.0.as_deref(), after.0.as_deref()).is_ok()
                    && secrets::sync(store, secrets::PLEX_SERVER, before.1.as_deref(), after.1.as_deref()).is_ok();
                if !ok {
                    self.plain.store(true, Ordering::Relaxed);
                }
            }
            Self::disk(&c, self.plain.load(Ordering::Relaxed))?
        };
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&self.path, data).map_err(|e| e.to_string())
    }
}

#[derive(Serialize)]
struct Session {
    client_id: String,
    has_account: bool,
    server: Option<ServerInfo>,
    /// Compte Plex désactivé dans Réglages › Sources.
    plex_off: bool,
    /// Sources Subsonic actives (id, nom) : l'app démarre sans Plex s'il y en a.
    subsonic: Vec<(String, String)>,
    default_source: String,
    /// Le trousseau a refusé d'enregistrer les jetons : message à montrer.
    secrets_warning: Option<&'static str>,
}

/// Pertinence de résultats de recherche (règle commune, matching.rs) : pour chaque élément, ses
/// champs (titre d'abord). Rend son score (0 = le meilleur) ou rien s'il ne répond pas à la saisie.
/// Avec le score : vrai si l'élément ne répond qu'à une faute de frappe près.
#[tauri::command]
fn match_scores(q: String, items: Vec<Vec<String>>) -> Vec<Option<(u32, bool)>> {
    let q = matching::Query::new(&q);
    items.iter().map(|f| q.score(&f.iter().map(String::as_str).collect::<Vec<_>>()).map(|s| (s, matching::approx(s)))).collect()
}

#[tauri::command]
fn get_session(app: State<App>) -> Session {
    let c = app.snapshot();
    Session {
        client_id: c.client_id,
        has_account: c.user_token.is_some(),
        server: c.server,
        plex_off: c.plex_off,
        subsonic: c.sources.iter().filter(|s| s.enabled).map(|s| (s.id.clone(), s.name.clone())).collect(),
        default_source: c.default_source,
        secrets_warning: app.plain.load(Ordering::Relaxed).then_some(secrets::WARNING),
    }
}

#[tauri::command]
async fn login_start(handle: tauri::AppHandle, app: State<'_, App>) -> Result<plex::Pin, String> {
    let cid = app.snapshot().client_id;
    let pin = plex::create_pin(&app.http, &cid).await?;
    handle
        .opener()
        .open_url(plex::auth_url(&cid, &pin.code), None::<&str>)
        .map_err(|e| e.to_string())?;
    Ok(pin)
}

#[tauri::command]
async fn login_poll(id: u64, app: State<'_, App>) -> Result<bool, String> {
    let cid = app.snapshot().client_id;
    match plex::check_pin(&app.http, &cid, id).await? {
        Some(tok) => {
            app.update(|c| c.user_token = Some(tok))?;
            Ok(true)
        }
        None => Ok(false),
    }
}

#[tauri::command]
async fn list_servers(app: State<'_, App>) -> Result<Vec<plex::ServerChoice>, String> {
    let c = app.snapshot();
    let tok = c.user_token.ok_or("Non connecté à Plex.")?;
    plex::list_servers(&app.http, &c.client_id, &tok).await
}

#[tauri::command]
async fn select_server(machine_id: String, app: State<'_, App>) -> Result<ServerInfo, String> {
    let c = app.snapshot();
    let tok = c.user_token.ok_or("Non connecté à Plex.")?;
    let info = plex::connect_server(&app.http, &c.client_id, &tok, &machine_id).await?;
    let saved = info.clone();
    app.update(move |c| c.server = Some(saved))?;
    Ok(info)
}

#[tauri::command]
async fn connect_manual(uri: String, token: String, app: State<'_, App>) -> Result<ServerInfo, String> {
    let cid = app.snapshot().client_id;
    let uri = uri.trim().trim_end_matches('/').to_string();
    let info = plex::identify(&app.http, &cid, &uri, token.trim()).await?;
    let saved = info.clone();
    app.update(move |c| c.server = Some(saved))?;
    Ok(info)
}

#[tauri::command]
fn logout(app: State<App>) -> Result<(), String> {
    app.update(|c| {
        c.user_token = None;
        c.server = None;
        c.plex_off = false;
    })
}

/// Paroles de secours LRCLIB (option « Compléter les paroles avec LRCLIB », désactivée par défaut).
#[tauri::command]
async fn lrclib_lookup(artist: String, title: String, album: String, duration: u64, app: State<'_, App>) -> Result<Value, String> {
    lyrics::lookup(&app.http, &artist, &title, &album, duration).await
}

#[tauri::command]
async fn plex_get(path: String, app: State<'_, App>) -> Result<Value, String> {
    let c = app.snapshot();
    let s = c.server.ok_or("Aucun serveur sélectionné.")?;
    plex::get_json(&app.http, &c.client_id, &s, &path).await
}

/// Comme plex_get, mais avec méthode HTTP au choix (PUT, POST, DELETE).
#[tauri::command]
async fn plex_send(method: String, path: String, app: State<'_, App>) -> Result<Value, String> {
    let c = app.snapshot();
    let s = c.server.ok_or("Aucun serveur sélectionné.")?;
    let m = match method.to_ascii_uppercase().as_str() {
        "PUT" => reqwest::Method::PUT,
        "POST" => reqwest::Method::POST,
        "DELETE" => reqwest::Method::DELETE,
        "GET" => reqwest::Method::GET,
        other => return Err(format!("Méthode non prise en charge : {other}")),
    };
    plex::send_json(&app.http, &c.client_id, &s, m, &path).await
}

#[tauri::command]
async fn palette(url: String, app: State<'_, App>) -> Result<Vec<String>, String> {
    // Pochette d'une source Subsonic : URL du proxy (…/ss/{id}/cover?id=…), lue directement côté Rust.
    if let Ok(u) = reqwest::Url::parse(&url) {
        let host = u.host_str().unwrap_or("");
        let parts: Vec<&str> = u.path().trim_start_matches('/').split('/').collect();
        let local = host.starts_with("plexstream") || u.scheme() == "plexstream";
        if let (true, Some(i)) = (local, parts.iter().position(|p| *p == "ss")) {
            let (Some(id), Some(&"cover")) = (parts.get(i + 1), parts.get(i + 2)) else { return Err("URL de pochette invalide.".into()) };
            let cover = u.query_pairs().find(|(k, _)| k == "id").map(|(_, v)| v.into_owned()).unwrap_or_default();
            let c = subsonic::conn(&app, id).await?;
            let (bytes, _) = subsonic::cover_bytes(&app.http, &c, &cover, Some(64)).await?;
            return plex::palette_of(&bytes);
        }
    }
    plex::palette(&app.http, &url).await
}

/// GET sur le serveur Plex, réponse en texte brut (paroles LRC/TXT de /library/streams/{id}).
#[tauri::command]
async fn plex_get_text(path: String, machine_id: Option<String>, app: State<'_, App>) -> Result<String, String> {
    let c = app.snapshot();
    // machineId : titre d'un autre serveur (bibliothèque commune), joint avec son propre jeton.
    let s = match machine_id.filter(|m| !m.is_empty()) {
        Some(id) => multi::resolve(&app, &id).await?,
        None => c.server.ok_or("Aucun serveur sélectionné.")?,
    };
    if !path.starts_with('/') {
        return Err("Chemin invalide.".into());
    }
    let r = app
        .http
        .get(format!("{}{}", s.uri, path))
        .header("X-Plex-Token", &s.token)
        .header("X-Plex-Client-Identifier", &c.client_id)
        .header("X-Plex-Product", plex::PRODUCT)
        .send()
        .await
        .map_err(|e| format!("Connexion au serveur impossible : {e}"))?;
    let st = r.status();
    if !st.is_success() {
        return Err(format!("Plex a répondu {st}"));
    }
    let bytes = r.bytes().await.map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    // Instance unique (enregistrée en premier) : un lien larsen://jam/… cliqué pendant que Larsen
    // tourne est relayé à la fenêtre déjà ouverte au lieu d'en lancer une 2e (voir jam.rs).
    #[cfg(desktop)]
    let builder = builder.plugin(jam::single_instance()).plugin(tauri_plugin_updater::Builder::new().build());
    // iOS : lecture audio native (AVQueuePlayer, écran verrouillé), voir native_audio.rs.
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_native_audio::init());
    let builder = system::plugins(builder)
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_opener::init())
        // Flux audio proxifiés (Range + CORS, token gardé côté Rust) : voir stream.rs
        // Route « /{machineId}/part… » : flux d'un autre serveur (bibliothèque commune),
        // relayé avec le jeton de CE serveur ; « /part… » : serveur maison.
        .register_asynchronous_uri_scheme_protocol("plexstream", |ctx, request, responder| {
            let handle = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                let app = handle.state::<App>();
                let c = app.snapshot();
                let http = app.http.clone();
                let path = request.uri().path().trim_start_matches('/').to_string();
                // Fichier déjà sur disque (hors ligne, ou préchargé) : servi sans appel au réseau.
                #[cfg(desktop)]
                {
                    let query: Vec<(String, String)> = reqwest::Url::parse(&request.uri().to_string()).map(|u| u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect()).unwrap_or_default();
                    let home = c.server.as_ref().map(|s| s.machine_id.clone()).unwrap_or_default();
                    if let Some((file, e)) = handle.state::<offline::Media>().lookup(&path, &query, &home) {
                        return responder.respond(stream::from_disk(&file, &e.ctype, &e.key, &request));
                    }
                }
                // « /ss/{sourceId}/part|transcode|cover » : source Subsonic (voir stream.rs).
                if let Some(rest) = path.strip_prefix("ss/") {
                    let (id, route) = rest.split_once('/').unwrap_or((rest, ""));
                    let conn = subsonic::conn(&app, id).await;
                    let route = route.to_string();
                    return responder.respond(stream::serve_subsonic(http, conn, &route, request).await);
                }
                let server = match path.split_once('/') {
                    Some((id, _)) if !id.is_empty() => match multi::resolve(&app, id).await {
                        Ok(s) => Some(s),
                        Err(e) => return responder.respond(stream::unavailable(e)),
                    },
                    _ => c.server,
                };
                responder.respond(stream::serve(http, c.client_id, server, request).await);
            });
        })
        .setup(|app| {
            let path = app.path().app_config_dir()?.join("config.json");
            let mut cfg: Config = std::fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default();
            let fresh = cfg.client_id.is_empty();
            if fresh {
                cfg.client_id = uuid::Uuid::new_v4().to_string();
            }
            // Jetons Plex : au trousseau. Un jeton trouvé dans un ancien config.json y est porté,
            // relu, puis seulement effacé du fichier ; si le trousseau refuse, il y reste.
            let store: Arc<dyn secrets::Store> = Arc::new(secrets::Keyring::new(&app.config().identifier));
            let user = secrets::adopt(store.as_ref(), secrets::PLEX_USER, &mut cfg.user_token);
            let mut tok = cfg.server.as_ref().map(|s| s.token.clone());
            let server = if cfg.server.is_some() { secrets::adopt(store.as_ref(), secrets::PLEX_SERVER, &mut tok) } else { secrets::Adopted::Absent };
            match (cfg.server.as_mut(), tok) {
                (Some(s), Some(t)) => s.token = t,
                // Jeton introuvable : le serveur est à choisir de nouveau.
                (Some(_), None) => cfg.server = None,
                _ => {}
            }
            let plain = [user, server].contains(&secrets::Adopted::KeptInFile);
            let migrated = [user, server].contains(&secrets::Adopted::Migrated);
            let http = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(60))
                .build()?;
            let http_l = http.clone();
            let state = App { cfg: Mutex::new(cfg), path, http, reg: Default::default(), secrets: store.clone(), plain: AtomicBool::new(plain) };
            if fresh || migrated {
                let _ = state.update(|_| {});
            }
            app.manage(state);
            sendlog::init(&app.path().app_local_data_dir()?);
            app.manage(index::Index::default());
            app.manage(update::Pending::default());
            #[cfg(desktop)]
            app.manage(video::Video::new(app.path().app_config_dir()?, app.path().app_local_data_dir()?));
            #[cfg(desktop)]
            app.manage(offline::Media::new(app.path().app_cache_dir()?, app.path().app_local_data_dir()?));
            #[cfg(desktop)]
            video::spawn_journal_flush(app.handle());
            #[cfg(desktop)]
            offline::pump(app.handle());
            let listens = listens::Listens::new(app.path().app_config_dir()?, http_l.clone());
            app.manage(reco::Reco::new(app.path().app_config_dir()?, http_l.clone(), &listens));
            // Recherche hors bibliothèque (Service musical branché + interrupteur) : voir acquire/mod.rs.
            app.manage(acquire::Acquire::new(http_l));
            app.manage(greg::Greg::new(app.path().app_config_dir()?));
            listens.attach(app.handle());
            app.manage(listens);
            listens::spawn_flusher(app.handle());
            live::spawn(app.handle());
            system::setup(app)?;
            desktop::setup(app)?;
            jam::setup(app);
            Ok(())
        });
    #[cfg(desktop)]
    let builder = builder.on_window_event(desktop::on_window_event);
    builder
        .invoke_handler(tauri::generate_handler![
            get_session,
            match_scores,
            login_start,
            login_poll,
            list_servers,
            select_server,
            connect_manual,
            logout,
            plex_get,
            plex_send,
            palette,
            lrclib_lookup,
            multi::multi_get,
            multi::multi_set,
            multi::multi_servers,
            multi::multi_test,
            multi::plex_get_on,
            multi::plex_send_on,
            subsonic::sources_list,
            subsonic::sources_test,
            subsonic::sources_add,
            subsonic::sources_edit,
            subsonic::sources_remove,
            subsonic::sources_set,
            subsonic::subsonic_get,
            link::gregoarr_link_start,
            link::gregoarr_link_open,
            link::gregoarr_link_poll,
            link::gregoarr_link_cancel,
            index::index_status,
            index::index_sync,
            index::index_cancel,
            index::index_delete,
            index::index_query,
            index::index_search,
            desktop::desktop_now_playing,
            desktop::desktop_playback,
            desktop::desktop_set_close_to_tray,
            desktop::desktop_quit,
            desktop::desktop_visible,
            desktop::desktop_mini,
            desktop::desktop_set_icon,
            plex_get_text,
            #[cfg(mobile)]
            native_audio::mobile::native_audio_open,
            #[cfg(mobile)]
            native_audio::mobile::native_audio_enqueue,
            system::sys_get,
            system::sys_set,
            system::sys_notify,
            system::sys_presence,
            system::sys_clear_cache,
            system::sys_open_url,
            system::lastfm_connect,
            system::lastfm_finish,
            system::lastfm_disconnect,
            system::lastfm_track,
            listens::listens_status,
            listens::listens_configure,
            listens::listens_test,
            listens::listens_add,
            greg::greg_features,
            greg::greg_switch,
            greg::greg_request,
            reco::reco_sources,
            reco::reco_save,
            reco::reco_remove,
            reco::reco_test,
            reco::reco_get,
            reco::reco_keep,
            reco::reco_import,
            acquire::acquire_status,
            acquire::acquire_search,
            acquire::acquire_preview,
            acquire::acquire_request,
            acquire::acquire_album,
            acquire::acquire_list,
            acquire::acquire_queue,
            acquire::acquire_retry,
            acquire::acquire_cancel_tracks,
            acquire::acquire_delete,
            update::update_check,
            update::update_install,
            jam::jam_take_link,
            open::open_take,
            jam::jam_identity,
            #[cfg(desktop)]
            video::video_status,
            #[cfg(desktop)]
            video::video_frame,
            #[cfg(desktop)]
            video::video_get,
            #[cfg(desktop)]
            video::video_link,
            #[cfg(desktop)]
            video::video_play,
            #[cfg(desktop)]
            offline::media_preload,
            #[cfg(desktop)]
            offline::offline_add,
            #[cfg(desktop)]
            offline::offline_status,
            #[cfg(desktop)]
            offline::offline_remove,
            #[cfg(desktop)]
            offline::offline_set_cap,
            #[cfg(desktop)]
            offline::offline_resume,
            #[cfg(desktop)]
            video::video_ctl,
            #[cfg(desktop)]
            video::video_state,
            #[cfg(desktop)]
            video::video_set,
            #[cfg(desktop)]
            video::video_watched,
            #[cfg(desktop)]
            video::video_season_watched,
            #[cfg(desktop)]
            video::video_dedup_report,
            #[cfg(desktop)]
            video::video_mpv_install,
            #[cfg(desktop)]
            video::video_mpv_cancel,
            #[cfg(desktop)]
            video::video_mpv_remove
        ])
        .build(tauri::generate_context!())
        .expect("erreur au lancement de Larsen")
        .run(|_app, _event| {
            // Sortie de Larsen, quel qu'en soit le chemin : mpv (vidéo) ne lui survit pas.
            #[cfg(desktop)]
            if let tauri::RunEvent::Exit = _event {
                video::shutdown(_app);
            }
        });
}
