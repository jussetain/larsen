#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// Binaire de bureau (Windows, Linux) : tout le code est dans la bibliothèque (src/lib.rs),
// partagée avec l'application iOS.
fn main() {
    onde_lib::run()
}
