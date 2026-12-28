//! Secrets au trousseau du système (Gestionnaire d'identifiants de Windows, Secret Service sous
//! Linux, Trousseau d'Apple) : jetons Plex, secret et session Last.fm. Aucun ne reste dans un
//! fichier de configuration, sauf si le trousseau refuse : l'accès de l'utilisateur passe avant.
//!
//! Module sans dépendance à Tauri : la règle de migration (`adopt`) se teste avec `Mem`.
//!
//! Migration d'un secret trouvé dans un ancien fichier : écrire au trousseau, relire, comparer,
//! et seulement alors l'effacer du fichier. En cas d'échec, le secret reste dans le fichier et
//! l'appelant prévient l'utilisateur.

use std::collections::HashMap;
use std::sync::Mutex;

pub const PLEX_USER: &str = "plex:user";
pub const PLEX_SERVER: &str = "plex:server";
pub const LASTFM_SECRET: &str = "lastfm:secret";
pub const LASTFM_SESSION: &str = "lastfm:session";

/// Message montré quand le trousseau refuse d'enregistrer.
pub const WARNING: &str = "Le trousseau du système a refusé d'enregistrer vos identifiants : ils restent dans le fichier de configuration de Larsen, comme avant.";

pub trait Store: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
    fn del(&self, key: &str) -> Result<(), String>;
}

/// Trousseau du système. `service` est l'identifiant de l'application : une version d'essai,
/// qui a un autre identifiant, ne voit donc jamais les secrets de l'application installée.
pub struct Keyring {
    service: String,
}

impl Keyring {
    pub fn new(service: &str) -> Self {
        Self { service: service.to_string() }
    }
}

#[cfg(not(target_os = "android"))]
impl Store for Keyring {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        match keyring::Entry::new(&self.service, key).and_then(|e| e.get_password()) {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        keyring::Entry::new(&self.service, key).and_then(|e| e.set_password(value)).map_err(|e| e.to_string())
    }
    fn del(&self, key: &str) -> Result<(), String> {
        match keyring::Entry::new(&self.service, key).and_then(|e| e.delete_credential()) {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[cfg(target_os = "android")]
impl Store for Keyring {
    fn get(&self, _: &str) -> Result<Option<String>, String> {
        Err("Pas de trousseau sur ce système.".into())
    }
    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        Err("Pas de trousseau sur ce système.".into())
    }
    fn del(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

/// Trousseau en mémoire, pour les tests. `fail` : refuse d'écrire ; `corrupt` : relit autre chose.
#[derive(Default)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct Mem {
    pub map: Mutex<HashMap<String, String>>,
    pub fail: bool,
    pub corrupt: bool,
}

impl Store for Mem {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.map.lock().unwrap().get(key).map(|v| if self.corrupt { format!("{v}?") } else { v.clone() }))
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        if self.fail {
            return Err("refus".into());
        }
        self.map.lock().unwrap().insert(key.into(), value.into());
        Ok(())
    }
    fn del(&self, key: &str) -> Result<(), String> {
        self.map.lock().unwrap().remove(key);
        Ok(())
    }
}

/// Écrit, relit et compare : `Ok` seulement si le trousseau rend bien la valeur.
pub fn put_checked(store: &dyn Store, key: &str, value: &str) -> Result<(), String> {
    store.set(key, value)?;
    match store.get(key)? {
        Some(v) if v == value => Ok(()),
        _ => Err("Le trousseau n'a pas rendu la valeur enregistrée.".into()),
    }
}

/// Ce qu'il est advenu d'un secret au démarrage.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Adopted {
    /// Rien dans le fichier ni au trousseau.
    Absent,
    /// Lu au trousseau (cas normal).
    Loaded,
    /// Trouvé dans le fichier, écrit au trousseau et vérifié : à effacer du fichier.
    Migrated,
    /// Trouvé dans le fichier, mais le trousseau a refusé : il reste dans le fichier.
    KeptInFile,
}

/// Démarrage : `slot` est la valeur lue dans le fichier (ancienne version) ou `None`.
/// Au retour, `slot` porte le secret à utiliser en mémoire.
pub fn adopt(store: &dyn Store, key: &str, slot: &mut Option<String>) -> Adopted {
    match slot.as_deref().filter(|v| !v.is_empty()) {
        Some(v) => match put_checked(store, key, v) {
            Ok(()) => Adopted::Migrated,
            Err(_) => Adopted::KeptInFile,
        },
        None => {
            *slot = store.get(key).ok().flatten().filter(|v| !v.is_empty());
            if slot.is_some() { Adopted::Loaded } else { Adopted::Absent }
        }
    }
}

/// Après un changement en mémoire (`before` → `after`) : reporte au trousseau.
/// `Err` : le trousseau a refusé, l'appelant doit garder le secret dans le fichier.
pub fn sync(store: &dyn Store, key: &str, before: Option<&str>, after: Option<&str>) -> Result<(), String> {
    let (before, after) = (before.filter(|v| !v.is_empty()), after.filter(|v| !v.is_empty()));
    if before == after {
        return Ok(());
    }
    match after {
        Some(v) => put_checked(store, key, v),
        None => store.del(key),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_ecrit_verifie_puis_signale_l_effacement() {
        let m = Mem::default();
        let mut slot = Some("jeton-factice".to_string());
        assert_eq!(adopt(&m, PLEX_USER, &mut slot), Adopted::Migrated);
        assert_eq!(slot.as_deref(), Some("jeton-factice"));
        assert_eq!(m.get(PLEX_USER).unwrap().as_deref(), Some("jeton-factice"));
    }

    #[test]
    fn trousseau_qui_refuse_garde_le_secret_dans_le_fichier() {
        let m = Mem { fail: true, ..Default::default() };
        let mut slot = Some("jeton-factice".to_string());
        assert_eq!(adopt(&m, PLEX_USER, &mut slot), Adopted::KeptInFile);
        assert_eq!(slot.as_deref(), Some("jeton-factice"), "l'accès est gardé");
    }

    #[test]
    fn relecture_differente_vaut_echec() {
        let m = Mem { corrupt: true, ..Default::default() };
        let mut slot = Some("jeton-factice".to_string());
        assert_eq!(adopt(&m, PLEX_USER, &mut slot), Adopted::KeptInFile);
    }

    #[test]
    fn demarrage_normal_lit_le_trousseau() {
        let m = Mem::default();
        m.set(PLEX_SERVER, "jeton-serveur-factice").unwrap();
        let mut slot = None;
        assert_eq!(adopt(&m, PLEX_SERVER, &mut slot), Adopted::Loaded);
        assert_eq!(slot.as_deref(), Some("jeton-serveur-factice"));
        let mut vide = Some(String::new());
        assert_eq!(adopt(&m, LASTFM_SECRET, &mut vide), Adopted::Absent);
        assert_eq!(vide, None);
    }

    #[test]
    fn rien_de_secret_dans_ce_qui_part_au_fichier_ou_a_la_page() {
        let s = crate::plex::ServerInfo { name: "Maison".into(), machine_id: "abc".into(), uri: "https://exemple.test".into(), token: "jeton-factice".into(), kind: "local".into() };
        let c = crate::plex::Config { user_token: Some("jeton-compte-factice".into()), server: Some(s), ..Default::default() };
        let out = serde_json::to_string(&c).unwrap();
        assert!(!out.contains("factice"), "{out}");
        let lf = crate::system::LastFm { secret: "secret-factice".into(), session: "session-factice".into(), ..Default::default() };
        assert!(!serde_json::to_string(&lf).unwrap().contains("factice"));
        // Un ancien fichier qui porte encore les jetons se lit toujours (pour la migration).
        let old: crate::plex::Config = serde_json::from_str(r#"{"user_token":"jeton-compte-factice","server":{"token":"jeton-factice"}}"#).unwrap();
        assert_eq!((old.user_token.as_deref(), old.server.map(|s| s.token)), (Some("jeton-compte-factice"), Some("jeton-factice".to_string())));
    }

    #[test]
    fn sync_ecrit_efface_ou_ne_fait_rien() {
        let m = Mem::default();
        sync(&m, PLEX_USER, None, Some("a")).unwrap();
        assert_eq!(m.get(PLEX_USER).unwrap().as_deref(), Some("a"));
        sync(&m, PLEX_USER, Some("a"), Some("a")).unwrap();
        sync(&m, PLEX_USER, Some("a"), None).unwrap();
        assert_eq!(m.get(PLEX_USER).unwrap(), None);
        let ko = Mem { fail: true, ..Default::default() };
        assert!(sync(&ko, PLEX_USER, None, Some("a")).is_err());
    }
}
