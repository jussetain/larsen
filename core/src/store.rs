//! Persistance : réglages (config.json, sans aucun secret), file d'attente reprise au lancement
//! (queue.json), écoutes en attente (listens-queue.json) — tous dans le dossier de données de
//! l'app — et secrets (jetons Plex, mots de passe Subsonic, clé d'API gregoarr) dans le
//! stockage sécurisé fourni par l'app (Keychain iOS), via le rappel [`SecretStore`].

use crate::model::{Library, VideoLibrary};
use crate::{listens, plex, subsonic};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Stockage sécurisé des secrets, implémenté côté Swift (Keychain, `kSecClassGenericPassword`).
///
/// Pourquoi un rappel plutôt que la crate `keyring` : l'app choisit elle-même la classe de
/// protection (accessible après le premier déverrouillage, pour la lecture en arrière-plan
/// écran verrouillé), le cœur reste testable sous Windows / Linux avec un stockage en mémoire,
/// et aucune dépendance propre à une plateforme n'entre dans le cœur.
#[uniffi::export(foreign)]
pub trait SecretStore: Send + Sync {
    /// Valeur enregistrée sous `key`, ou None.
    fn get(&self, key: String) -> Option<String>;
    /// Enregistre (ou remplace) la valeur ; faux si le stockage a échoué.
    fn set(&self, key: String, value: String) -> bool;
    /// Supprime la valeur (sans erreur si elle n'existe pas).
    fn delete(&self, key: String);
}

pub const KEY_PLEX_ACCOUNT: &str = "plex.account";
pub const KEY_LISTENS: &str = "listens.gregoarr";
pub fn key_plex_server(machine: &str) -> String {
    format!("plex.server.{machine}")
}
pub fn key_subsonic(id: &str) -> String {
    format!("subsonic.{id}")
}

/// Accès aux secrets avec un cache mémoire (un seul aller-retour au Keychain par secret).
pub struct Secrets {
    store: Arc<dyn SecretStore>,
    cache: Mutex<HashMap<String, Option<String>>>,
}

impl Secrets {
    pub fn new(store: Arc<dyn SecretStore>) -> Self {
        Self { store, cache: Mutex::new(HashMap::new()) }
    }
    pub fn get(&self, key: &str) -> Option<String> {
        if let Some(v) = self.cache.lock().unwrap().get(key) {
            return v.clone();
        }
        // Une absence n'est pas retenue : le trousseau est illisible tant que l'iPhone n'a pas été
        // déverrouillé une fois (app relancée en arrière-plan), et la clé manquerait ensuite.
        let v = self.store.get(key.to_string()).filter(|v| !v.is_empty())?;
        self.cache.lock().unwrap().insert(key.to_string(), Some(v.clone()));
        Some(v)
    }
    pub fn set(&self, key: &str, value: &str) -> Result<(), String> {
        if !self.store.set(key.to_string(), value.to_string()) {
            return Err("Impossible d'enregistrer le secret dans le trousseau.".into());
        }
        self.cache.lock().unwrap().insert(key.to_string(), Some(value.to_string()));
        Ok(())
    }
    pub fn delete(&self, key: &str) {
        self.store.delete(key.to_string());
        self.cache.lock().unwrap().insert(key.to_string(), None);
    }
}

/// Réglages persistés (config.json). Aucun secret ici.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Identifiant client Plex (X-Plex-Client-Identifier), tiré au premier lancement.
    pub client_id: String,
    /// Compte plex.tv connecté (jeton dans le trousseau).
    pub plex_signed_in: bool,
    /// Serveurs Plex joints (le sien et ceux des amis).
    pub plex_servers: Vec<plex::Server>,
    /// Bibliothèques musicales Plex de ces serveurs.
    pub plex_libraries: Vec<Library>,
    /// Bibliothèques de films et de séries Plex de ces serveurs.
    pub plex_video_libraries: Vec<VideoLibrary>,
    pub subsonic: Vec<subsonic::SubCfg>,
    /// Ce que servent les sources gregoarr liées (vidéo, identifiant d'instance).
    pub gregoarr_video: Vec<crate::gvideo::Server>,
    /// Ce que le serveur de chaque source gregoarr propose à ce compte (greg.rs).
    pub gregoarr_features: Vec<crate::greg::Feats>,
    pub gregoarr_sent: crate::greg::Sent,
    /// Langues préférées des vidéos.
    pub video_languages: crate::model::VideoLanguages,
    /// Paroles de secours LRCLIB (désactivé par défaut).
    pub lrclib: bool,
    /// Débit maximal (kbit/s), 0 = original.
    pub max_bitrate: u32,
    /// Même réglage en données mobiles ; vide : comme en Wi-Fi.
    pub max_bitrate_cellular: Option<u32>,
    pub listens: listens::Cfg,
    /// Sources de recommandations ajoutées à la main (leur secret : dans le trousseau).
    pub reco: Vec<crate::model::RecoSource>,
    /// Taille des sous-titres incrustés par Plex, en % (0 : celle du serveur).
    pub subtitle_size: u32,
    /// Nom d'utilisateur Last.fm connecté (clé, secret et session : dans le trousseau).
    pub lastfm_user: String,
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

/// Réglages lus au démarrage.
pub enum Read {
    /// Pas de fichier : première installation.
    Missing,
    /// Fichier présent mais illisible pour l'instant (iPhone pas encore déverrouillé) : à relire,
    /// et surtout à ne pas remplacer par des réglages vides.
    Locked,
    Found(Box<Config>),
}

/// Lit config.json. Une seule entrée abîmée ou d'un autre format ne fait pas perdre les autres :
/// sans cela, l'adresse du service musical et les sources disparaissaient ensemble.
pub fn read_config(path: &Path) -> Read {
    let data = match std::fs::read(path) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::Missing,
        Err(_) => return Read::Locked,
    };
    if let Ok(c) = serde_json::from_slice(&data) {
        return Read::Found(Box::new(c));
    }
    // Copie de l'original, avant que la version réparée ne le remplace.
    let _ = std::fs::write(path.with_extension("bak"), &data);
    let mut good = serde_json::Map::new();
    if let Ok(serde_json::Value::Object(all)) = serde_json::from_slice(&data) {
        for (k, v) in all {
            let one = serde_json::Value::Object([(k.clone(), v.clone())].into_iter().collect());
            if serde_json::from_value::<Config>(one).is_ok() {
                good.insert(k, v);
            }
        }
    }
    Read::Found(Box::new(serde_json::from_value(good.into()).unwrap_or_default()))
}

/// Écriture atomique (fichier temporaire puis renommage) : pas de fichier à moitié écrit.
pub fn write_json<T: Serialize>(path: &Path, value: &T) {
    let Ok(data) = serde_json::to_vec(value) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp: PathBuf = path.with_extension("tmp");
    if std::fs::write(&tmp, data).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Stockage en mémoire pour les tests (le Keychain n'existe que sur iOS).
    #[derive(Default)]
    pub struct MemStore(pub Mutex<HashMap<String, String>>);
    impl SecretStore for MemStore {
        fn get(&self, key: String) -> Option<String> {
            self.0.lock().unwrap().get(&key).cloned()
        }
        fn set(&self, key: String, value: String) -> bool {
            self.0.lock().unwrap().insert(key, value);
            true
        }
        fn delete(&self, key: String) {
            self.0.lock().unwrap().remove(&key);
        }
    }

    #[test]
    fn secrets_cache() {
        let mem = Arc::new(MemStore::default());
        let s = Secrets::new(mem.clone());
        assert_eq!(s.get("a"), None);
        mem.set("b".into(), "2".into());
        assert_eq!(s.get("b").as_deref(), Some("2"));
        assert_eq!(s.get("c"), None);
        mem.set("c".into(), "3".into());
        assert_eq!(s.get("c").as_deref(), Some("3"), "trousseau redevenu lisible");
        mem.delete("b".into());
        mem.delete("c".into());
        s.set("a", "1").unwrap();
        assert_eq!(s.get("a").as_deref(), Some("1"));
        assert_eq!(mem.get("a".into()).as_deref(), Some("1"));
        s.delete("a");
        assert_eq!(s.get("a"), None);
        assert!(mem.0.lock().unwrap().is_empty());
    }

    #[test]
    fn config_abimee_ou_ancienne() {
        let dir = std::env::temp_dir().join(format!("larsen-core-test-config-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        let lire = || match read_config(&p) {
            Read::Found(c) => *c,
            _ => panic!("réglages non lus"),
        };
        assert!(matches!(read_config(&p), Read::Missing));
        // Version d'avant le « Service musical » : ni logiciel, ni options.
        std::fs::write(&p, r#"{"client_id":"cid","listens":{"enabled":true,"url":"https://musique.example"}}"#).unwrap();
        let c = lire();
        assert!(c.listens.daily && c.listens.kind == "gregoarr" && c.listens.url == "https://musique.example");
        // Une entrée d'un autre format : elle seule est perdue.
        std::fs::write(&p, r#"{"client_id":"cid","plex_servers":"?","listens":{"url":"https://musique.example"},"inconnue":1}"#).unwrap();
        let c = lire();
        assert_eq!((c.client_id.as_str(), c.listens.url.as_str(), c.plex_servers.len()), ("cid", "https://musique.example", 0));
        assert!(dir.join("config.bak").exists());
        // Fichier là, mais pas lisible.
        std::fs::remove_file(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        assert!(matches!(read_config(&p), Read::Locked));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn config_has_no_secret() {
        let c = Config { client_id: "cid".into(), plex_signed_in: true, ..Default::default() };
        let j = serde_json::to_string(&c).unwrap();
        assert!(!j.contains("token") && !j.contains("password"));
        let back: Config = serde_json::from_str(r#"{"client_id":"x","inconnu":1}"#).unwrap();
        assert_eq!(back.client_id, "x");
        assert_eq!(back.max_bitrate, 0);
    }
}
