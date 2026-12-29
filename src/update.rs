//! Mises à jour intégrées (tauri-plugin-updater) : la release GitHub publie `latest.json`
//! et des paquets signés ; l'appli vérifie la signature avec la clé publique de tauri.conf.json
//! avant d'installer quoi que ce soit.
//!
//! Sous Linux, seule l'AppImage peut se remplacer elle-même ; pour le .deb, l'interface
//! renvoie vers la page de téléchargement (`can_install = false`).

use serde::Serialize;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_updater::{Update, UpdaterExt};

#[derive(Default)]
pub struct Pending(Mutex<Option<Update>>);

#[derive(Serialize)]
pub struct Info {
    version: String,
    current: String,
    notes: String,
    date: String,
    can_install: bool,
}

fn can_self_install() -> bool {
    if cfg!(target_os = "linux") {
        std::env::var_os("APPIMAGE").is_some()
    } else {
        true
    }
}

/// Cherche une nouvelle version. `null` si l'appli est à jour.
#[tauri::command]
pub async fn update_check(app: AppHandle, pending: State<'_, Pending>) -> Result<Option<Info>, String> {
    let up = app.updater().map_err(|e| e.to_string())?;
    let found = up.check().await.map_err(|e| format!("Vérification impossible : {e}"))?;
    let info = found.as_ref().map(|u| Info {
        version: u.version.clone(),
        current: u.current_version.clone(),
        notes: u.body.clone().unwrap_or_default(),
        date: u.date.map(|d| d.to_string()).unwrap_or_default(),
        can_install: can_self_install(),
    });
    *pending.0.lock().unwrap() = found;
    Ok(info)
}

/// Télécharge, vérifie la signature, installe puis relance l'appli.
/// Progression émise sur l'événement `onde://update` : { done, total }.
#[tauri::command]
pub async fn update_install(app: AppHandle, pending: State<'_, Pending>) -> Result<(), String> {
    if !can_self_install() {
        return Err("Mise à jour automatique indisponible pour cette installation".into());
    }
    let upd = pending.0.lock().unwrap().take().ok_or("Aucune mise à jour en attente : relance la vérification")?;
    let h = app.clone();
    let mut done: u64 = 0;
    upd.download_and_install(
        move |chunk, total| {
            done += chunk as u64;
            let _ = h.emit("onde://update", serde_json::json!({ "done": done, "total": total }));
        },
        || {},
    )
    .await
    .map_err(|e| format!("Installation impossible : {e}"))?;
    crate::video::shutdown(&app); // mpv (vidéo) ne survit pas au redémarrage
    app.restart();
}
