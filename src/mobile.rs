//! Mobile (iOS) : remplace desktop.rs (zone de notification, SMTC, mini-lecteur).
//!
//! Mêmes commandes que sur le bureau, pour que la page n'ait rien à distinguer :
//! - `desktop_now_playing` alimente l'écran verrouillé / le centre de contrôle
//!   (MPNowPlayingInfoCenter, via le plugin native-audio) ; la position et l'état de
//!   lecture y sont tenus à jour par le lecteur natif lui-même, d'où un
//!   `desktop_playback` sans effet ;
//! - les commandes de l'écran verrouillé arrivent à la page par le plugin, qui les
//!   renvoie sur l'événement `onde://media` habituel (ui/native-audio.js) ;
//! - ce qui n'a pas de sens sur iOS (fermer dans la zone de notification, quitter,
//!   mini-lecteur) renvoie une erreur claire ou ne fait rien.

use tauri::{App, AppHandle};

pub fn setup(_app: &mut App) -> tauri::Result<()> {
    Ok(())
}

#[tauri::command]
pub async fn desktop_now_playing(
    title: String,
    artist: String,
    album: String,
    cover: Option<String>,
    duration_ms: Option<u64>,
    app: AppHandle,
) -> Result<(), String> {
    crate::native_audio::mobile::now_playing(app, title, artist, album, cover, duration_ms).await
}

#[tauri::command]
pub fn desktop_playback(playing: bool, stopped: Option<bool>, position_ms: Option<u64>) {
    let _ = (playing, stopped, position_ms);
}

/// Pas de zone de notification sur iOS : réglage ignoré (appelé au démarrage par la page).
#[tauri::command]
pub fn desktop_set_close_to_tray(on: bool) {
    let _ = on;
}

#[tauri::command]
pub fn desktop_quit() -> Result<(), String> {
    Err("Sur iOS, on quitte une application depuis le sélecteur d'applications.".into())
}

/// L'icône d'une app iOS ne se change pas d'ici (voir l'app native).
#[tauri::command]
pub fn desktop_set_icon(big: Vec<u8>, small: Vec<u8>) {
    let _ = (big, small);
}

#[tauri::command]
pub fn desktop_mini(on: bool) -> Result<(), String> {
    let _ = on;
    Err("Le mini-lecteur n'existe pas sur iOS.".into())
}
