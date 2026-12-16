//! Générateur des liaisons Swift (CI seulement) :
//! `cargo run -p larsen-core --features bindgen --bin uniffi-bindgen -- <bibliothèque> <dossier> --swift-sources --headers --modulemap …`
fn main() {
    uniffi::uniffi_bindgen_swift()
}
