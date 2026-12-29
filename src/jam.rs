//! Jams (écoute à plusieurs) : côté Rust, seulement l'ouverture des liens et l'identité.
//!
//! La synchronisation elle-même vit dans la page (ui/jam.js) : WebRTC pair à pair entre
//! applis Larsen, le serveur public PeerJS ne servant qu'à se trouver.
//!
//! - Lien `larsen://jam/<code>` (schéma déclaré dans tauri.conf.json, plugin deep-link) :
//!   au premier lancement il arrive dans les arguments, appli déjà ouverte il est relayé
//!   par le plugin single-instance (fonction deep-link) au lieu d'ouvrir une 2e fenêtre.
//!   Le code est gardé (`jam_take_link`, pour une page pas encore prête) et émis sur
//!   l'événement `onde://jam` ({ code }).
//! - `jam_identity` : nom d'affichage par défaut (nom du compte Plex), sans jamais
//!   exposer le jeton à la page.
//! - Linux : WebKitGTK n'active pas WebRTC par défaut ; on l'active sur la fenêtre principale.

use serde_json::{json, Value};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, Runtime, State};

const MAIN: &str = "main";

/// Code de jam reçu par un lien, en attente d'être lu par la page.
#[derive(Default)]
pub struct Pending(Mutex<Option<String>>);

/// Code de jam contenu dans un lien (`larsen://jam/K7QM2X`, `https://…/jam/#K7QM2X`)
/// ou saisi tel quel. Renvoyé en majuscules ; None si rien de plausible.
pub fn parse_code(input: &str) -> Option<String> {
    let s = input.trim();
    let lower = s.to_ascii_lowercase();
    let rest = match lower.find("jam/") {
        Some(k) => &s[k + 4..],
        None if s.contains("://") || s.contains('/') => return None,
        None => s,
    };
    let rest = rest.trim_start_matches(|c: char| c == '#' || c == '/' || c == '?');
    let rest = rest.strip_prefix("c=").unwrap_or(rest);
    let code: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').filter(|c| *c != '-').collect();
    if (4..=12).contains(&code.len()) {
        Some(code.to_ascii_uppercase())
    } else {
        None
    }
}

pub(crate) fn show_main<R: Runtime>(app: &AppHandle<R>) {
    // Mobile : l'application est déjà au premier plan quand iOS lui transmet le lien.
    #[cfg(mobile)]
    let _ = app;
    #[cfg(desktop)]
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn deliver<R: Runtime>(app: &AppHandle<R>, url: &str) {
    // Liens « Lire dans Larsen » (larsen://play, larsen://open) : src/open.rs.
    if crate::open::deliver(app, url) {
        show_main(app);
        return;
    }
    let Some(code) = parse_code(url) else { return };
    if let Some(p) = app.try_state::<Pending>() {
        *p.0.lock().unwrap() = Some(code.clone());
    }
    let _ = app.emit_to(MAIN, "onde://jam", json!({ "code": code }));
    show_main(app);
}

/// Plugin « instance unique » : à enregistrer AVANT tous les autres plugins.
/// Avec la fonction deep-link, les arguments (le lien) sont d'abord transmis au plugin deep-link.
/// Bureau seulement : sur iOS, le système relaie lui-même le lien à l'application ouverte.
#[cfg(desktop)]
pub fn single_instance<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri_plugin_single_instance::init(|app, _argv, _cwd| show_main(app))
}

/// À appeler dans `setup`.
pub fn setup<R: Runtime>(app: &tauri::App<R>) {
    use tauri_plugin_deep_link::DeepLinkExt;
    app.manage(Pending::default());
    app.manage(crate::open::Pending::default());
    let dl = app.deep_link();
    // Windows : le schéma est enregistré par l'installateur ; on le réenregistre pour l'exécutable
    // courant (HKCU, sans droits administrateur), utile aussi en développement.
    #[cfg(windows)]
    let _ = dl.register_all();
    // Linux : le .deb déclare le schéma dans son fichier .desktop ; l'AppImage doit l'enregistrer elle-même.
    #[cfg(target_os = "linux")]
    if std::env::var_os("APPIMAGE").is_some() || cfg!(debug_assertions) {
        let _ = dl.register_all();
    }
    if let Ok(Some(urls)) = dl.get_current() {
        if let Some(u) = urls.iter().find(|u| crate::open::is_link(u.as_str())) {
            crate::open::keep(app.handle(), u.as_str());
        }
        if let Some(code) = urls.iter().find_map(|u| parse_code(u.as_str())) {
            *app.state::<Pending>().0.lock().unwrap() = Some(code);
        }
    }
    let handle = app.handle().clone();
    dl.on_open_url(move |ev| {
        for u in ev.urls() {
            deliver(&handle, u.as_str());
        }
    });
    #[cfg(target_os = "linux")]
    enable_webrtc(app);
}

/// WebKitGTK : WebRTC (RTCPeerConnection) est désactivé par défaut. Réglage « enable-webrtc »
/// (WebKitGTK ≥ 2.38) ; sans effet si la version installée n'a pas été compilée avec WebRTC —
/// la page le détecte alors et affiche un message (ui/jam.js).
#[cfg(target_os = "linux")]
fn enable_webrtc<R: Runtime>(app: &tauri::App<R>) {
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.with_webview(|wv| {
            use webkit2gtk::{SettingsExt, WebViewExt};
            if let Some(s) = wv.inner().settings() {
                s.set_enable_webrtc(true);
                s.set_enable_media_stream(true);
            }
        });
    }
}

#[tauri::command]
pub fn jam_take_link(p: State<Pending>) -> Option<String> {
    p.0.lock().unwrap().take()
}

/// Nom d'affichage par défaut : nom du compte Plex (plex.tv), sinon vide.
#[tauri::command]
pub async fn jam_identity(app: State<'_, crate::App>) -> Result<Value, String> {
    let c = app.snapshot();
    let Some(tok) = c.user_token.filter(|_| !c.plex_off) else { return Ok(json!({ "name": "" })) };
    let r = crate::plex::req(&app.http, reqwest::Method::GET, "https://plex.tv/api/v2/user", &c.client_id, Some(&tok))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Ok(json!({ "name": "" }));
    }
    let v: Value = r.json().await.map_err(|e| e.to_string())?;
    let name = ["friendlyName", "username", "title"]
        .iter()
        .filter_map(|k| v.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .find(|s| !s.is_empty() && !s.contains('@'))
        .unwrap_or("")
        .to_string();
    Ok(json!({ "name": name }))
}

#[cfg(test)]
mod tests {
    use super::parse_code;

    #[test]
    fn codes() {
        assert_eq!(parse_code("larsen://jam/K7QM2X").as_deref(), Some("K7QM2X"));
        assert_eq!(parse_code("larsen://jam/k7qm2x/").as_deref(), Some("K7QM2X"));
        assert_eq!(parse_code("https://jussetain.github.io/larsen/jam/#K7QM2X").as_deref(), Some("K7QM2X"));
        assert_eq!(parse_code("  k7q-m2x ").as_deref(), Some("K7QM2X"));
        assert_eq!(parse_code("larsen://jam/").as_deref(), None);
        assert_eq!(parse_code("larsen://other/K7QM2X").as_deref(), None);
        assert_eq!(parse_code("abc").as_deref(), None);
        assert_eq!(parse_code("larsen://jam/K7QM2X?x=<script>").as_deref(), Some("K7QM2X"));
    }
}
