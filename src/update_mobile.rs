//! Mobile (iOS) : pas de mises à jour intégrées, elles passent par l'App Store / TestFlight.
//! Mêmes commandes que update.rs, qui renvoient une erreur claire.

use serde::Serialize;

#[derive(Default)]
pub struct Pending;

#[derive(Serialize)]
pub struct Info {}

const MSG: &str = "Sur iOS, les mises à jour de Larsen arrivent par TestFlight / l'App Store.";

#[tauri::command]
pub async fn update_check() -> Result<Option<Info>, String> {
    Err(MSG.into())
}

#[tauri::command]
pub async fn update_install() -> Result<(), String> {
    Err(MSG.into())
}
