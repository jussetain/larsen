//! Lecteur audio natif pour iOS (AVQueuePlayer), utilisé à la place de l'élément
//! <audio> de la WKWebView : celui-ci ne passe pas par les protocoles personnalisés
//! (le relais `plexstream://` est donc inutilisable pour l'audio) et s'arrête écran
//! verrouillé.
//!
//! Partage du travail :
//! - Rust (application) : construit l'URL de flux complète, identifiants compris, et
//!   appelle `open` / `enqueue` / `nowPlaying` via [`NativeAudio::run`]. Ces commandes
//!   ne sont pas autorisées depuis la page (voir permissions/default.toml) : le jeton
//!   Plex ou le mot de passe Subsonic ne passe jamais par le JavaScript.
//! - Page (ui/native-audio.js) : `pause`, `resume`, `seek`, `volume`, `skip`, `stop`,
//!   et les événements `time`, `state`, `ready`, `advance`, `ended`, `seeked`, `error`,
//!   `remote` (écran verrouillé / centre de contrôle).
//! - Swift (ios/Sources) : AVAudioSession `.playback`, AVQueuePlayer (titre suivant
//!   préchargé, enchaînement sans blanc), MPNowPlayingInfoCenter, MPRemoteCommandCenter,
//!   interruptions et débranchement des écouteurs.

use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Runtime,
};

#[cfg(target_os = "ios")]
tauri::ios_plugin_binding!(init_plugin_native_audio);

/// Accès au lecteur natif depuis le Rust de l'application.
pub struct NativeAudio<R: Runtime> {
    #[cfg(target_os = "ios")]
    handle: tauri::plugin::PluginHandle<R>,
    #[cfg(not(target_os = "ios"))]
    _r: std::marker::PhantomData<fn() -> R>,
}

impl<R: Runtime> NativeAudio<R> {
    /// Exécute une commande du plugin Swift (bloquant : à appeler hors du fil principal).
    pub fn run(&self, command: &str, payload: serde_json::Value) -> Result<serde_json::Value, String> {
        #[cfg(target_os = "ios")]
        {
            self.handle.run_mobile_plugin(command, payload).map_err(|e| e.to_string())
        }
        #[cfg(not(target_os = "ios"))]
        {
            let _ = (command, payload);
            Err("Lecteur natif disponible seulement sur iOS.".into())
        }
    }
}

pub trait NativeAudioExt<R: Runtime> {
    fn native_audio(&self) -> &NativeAudio<R>;
}

impl<R: Runtime, T: Manager<R>> NativeAudioExt<R> for T {
    fn native_audio(&self) -> &NativeAudio<R> {
        self.state::<NativeAudio<R>>().inner()
    }
}

/// Drapeau posé avant tout script de la page : l'interface sait qu'elle tourne sur iOS
/// (ui/native-audio.js remplace alors le moteur Web Audio, la mise en page s'adapte).
const INIT_SCRIPT: &str = "window.LARSEN_MOBILE = true; window.LARSEN_PLATFORM = 'ios';";

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("native-audio")
        .js_init_script(INIT_SCRIPT.to_string())
        .setup(|app, _api| {
            #[cfg(target_os = "ios")]
            let state = NativeAudio { handle: _api.register_ios_plugin(init_plugin_native_audio)? };
            #[cfg(not(target_os = "ios"))]
            let state = NativeAudio::<R> { _r: std::marker::PhantomData };
            app.manage(state);
            Ok(())
        })
        .build()
}
