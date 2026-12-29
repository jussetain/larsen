//! Magasin de fichiers sur disque : préchargement des prochains titres et hors ligne.
//!
//! Module sans Tauri ni réseau. Un fichier porte pour nom l'empreinte de (serveur, clé, variante) :
//! ni jeton, ni titre, ni nom de serveur dans les noms de fichiers. Un index JSON (`index.json`)
//! garde à côté ce qu'il faut pour l'afficher (titre, taille, dates) ; il ne contient aucun secret.
//!
//! Deux usages, deux magasins :
//! - préchargement (`evict` vrai) : plafonné, les fichiers les moins récemment lus partent d'abord ;
//! - hors ligne (`evict` faux) : rien n'est effacé tout seul ; au plafond, l'ajout est refusé.

use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::io::Write;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// Nom du fichier (empreinte).
    pub name: String,
    pub server: String,
    pub key: String,
    /// « raw » (fichier d'origine) ou débit du transcodage (« 320 »).
    pub variant: String,
    /// « track », « movie » ou « episode ».
    pub kind: String,
    pub title: String,
    /// Artiste, série… (deuxième ligne affichée).
    pub sub: String,
    /// Album, playlist ou saison demandés ensemble (pour les regrouper et les supprimer d'un coup).
    pub group: String,
    pub ctype: String,
    pub size: u64,
    /// Secondes Unix.
    pub added: u64,
    pub used: u64,
    /// Ce qu'il faut à la page pour relire l'élément sans réseau (aucun secret).
    pub meta: serde_json::Value,
}

/// Nombre maximal de fichiers annexes par élément.
pub const SIDE_MAX: usize = 16;

pub struct Store {
    dir: PathBuf,
    cap: Mutex<u64>,
    evict: bool,
    index: Mutex<Vec<Entry>>,
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Nom de fichier d'un élément : empreinte, sans rien de lisible.
pub fn name(server: &str, key: &str, variant: &str) -> String {
    crate::rules::file_key(server, key, variant)
}

impl Store {
    /// Ouvre (ou crée) un magasin. Les entrées dont le fichier a disparu sont oubliées.
    pub fn open(dir: &Path, cap: u64, evict: bool) -> Self {
        let _ = std::fs::create_dir_all(dir);
        let mut index: Vec<Entry> = std::fs::read(dir.join("index.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        index.retain(|e| is_name(&e.name) && std::fs::metadata(dir.join(&e.name)).map(|m| m.len() == e.size).unwrap_or(false));
        Self { dir: dir.to_path_buf(), cap: Mutex::new(cap), evict, index: Mutex::new(index) }
    }

    pub fn set_cap(&self, cap: u64) {
        *self.cap.lock().unwrap() = cap;
    }

    pub fn cap(&self) -> u64 {
        *self.cap.lock().unwrap()
    }

    fn save(&self, index: &[Entry]) {
        if let Ok(data) = serde_json::to_vec(index) {
            let tmp = self.dir.join("index.json.tmp");
            if std::fs::write(&tmp, data).is_ok() {
                let _ = std::fs::rename(&tmp, self.dir.join("index.json"));
            }
        }
    }

    /// Fichier complet d'un élément, s'il est là. Note la lecture (pour l'ordre d'éviction).
    pub fn find(&self, name: &str) -> Option<(PathBuf, Entry)> {
        let mut index = self.index.lock().unwrap();
        let e = index.iter_mut().find(|e| e.name == name)?;
        e.used = now();
        Some((self.dir.join(&e.name), e.clone()))
    }

    pub fn has(&self, name: &str) -> bool {
        self.index.lock().unwrap().iter().any(|e| e.name == name)
    }

    pub fn list(&self) -> Vec<Entry> {
        self.index.lock().unwrap().clone()
    }

    pub fn usage(&self) -> u64 {
        self.index.lock().unwrap().iter().map(|e| e.size).sum()
    }

    /// Place libre avant le plafond (hors ligne : un ajout plus gros est refusé).
    pub fn room(&self) -> u64 {
        self.cap().saturating_sub(self.usage())
    }

    /// Fichier temporaire où écrire un téléchargement en cours (à valider par `commit`).
    pub fn temp(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.part"))
    }

    /// Fichier annexe d'un élément (sous-titres d'une vidéo) : rangé à côté, supprimé avec lui.
    pub fn side(&self, name: &str, i: usize) -> PathBuf {
        self.dir.join(format!("{name}.s{i}"))
    }
    fn drop_files(&self, name: &str) {
        let _ = std::fs::remove_file(self.dir.join(name));
        for i in 0..SIDE_MAX {
            let _ = std::fs::remove_file(self.side(name, i));
        }
    }

    /// Valide un téléchargement terminé : le fichier temporaire prend sa place, l'index est écrit.
    pub fn commit(&self, mut e: Entry) -> Result<Entry, String> {
        if !is_name(&e.name) {
            return Err("Nom de fichier invalide.".into());
        }
        let (tmp, dst) = (self.temp(&e.name), self.dir.join(&e.name));
        e.size = std::fs::metadata(&tmp).map_err(|x| x.to_string())?.len();
        if e.size == 0 {
            let _ = std::fs::remove_file(&tmp);
            return Err("Fichier vide.".into());
        }
        if !self.evict && e.size > self.room() {
            let _ = std::fs::remove_file(&tmp);
            return Err("Espace hors ligne plein : augmentez le plafond ou supprimez des éléments.".into());
        }
        std::fs::rename(&tmp, &dst).map_err(|x| x.to_string())?;
        e.added = now();
        e.used = e.added;
        let mut index = self.index.lock().unwrap();
        index.retain(|x| x.name != e.name);
        index.push(e.clone());
        if self.evict {
            let cap = self.cap();
            // Les moins récemment lus d'abord, jamais celui qu'on vient d'écrire.
            while index.iter().map(|x| x.size).sum::<u64>() > cap && index.len() > 1 {
                let Some(i) = index.iter().enumerate().filter(|(_, x)| x.name != e.name).min_by_key(|(_, x)| x.used).map(|(i, _)| i) else { break };
                self.drop_files(&index[i].name);
                index.remove(i);
            }
        }
        self.save(&index);
        Ok(e)
    }

    /// Écrit un élément d'un coup (tests).
    #[cfg(test)]
    pub fn put(&self, e: Entry, bytes: &[u8]) -> Result<Entry, String> {
        let mut f = std::fs::File::create(self.temp(&e.name)).map_err(|x| x.to_string())?;
        f.write_all(bytes).map_err(|x| x.to_string())?;
        drop(f);
        self.commit(e)
    }

    /// Supprime les éléments retenus par `which`. Rend le nombre supprimé.
    pub fn remove(&self, which: impl Fn(&Entry) -> bool) -> usize {
        let mut index = self.index.lock().unwrap();
        let before = index.len();
        for e in index.iter().filter(|e| which(e)) {
            self.drop_files(&e.name);
        }
        index.retain(|e| !which(e));
        self.save(&index);
        before - index.len()
    }
}

fn is_name(n: &str) -> bool {
    n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Lit `len` octets au plus à partir de `start`. Rend les octets et la taille totale du fichier.
pub fn read_range(path: &Path, start: u64, len: u64) -> std::io::Result<(Vec<u8>, u64)> {
    let mut f = std::fs::File::open(path)?;
    let total = f.metadata()?.len();
    if start >= total {
        return Ok((Vec::new(), total));
    }
    f.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; len.min(total - start) as usize];
    f.read_exact(&mut buf)?;
    Ok((buf, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("larsen-disk-{tag}-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }
    #[test]
    fn les_fichiers_annexes_partent_avec_leur_element() {
        let d = dir("annexes");
        let s = Store::open(&d, 1 << 20, false);
        let e = s.put(entry("film"), b"video").unwrap();
        std::fs::write(s.side(&e.name, 0), b"1\n00:00:01,000 --> 00:00:02,000\nBonjour\n").unwrap();
        std::fs::write(s.side(&e.name, 3), b"x").unwrap();
        assert!(s.side(&e.name, 0).is_file());
        assert_eq!(s.remove(|x| x.name == e.name), 1);
        assert!(!s.side(&e.name, 0).exists() && !s.side(&e.name, 3).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    fn entry(key: &str) -> Entry {
        Entry { name: name("srv", key, "raw"), server: "srv".into(), key: key.into(), variant: "raw".into(), kind: "track".into(), title: key.into(), ..Default::default() }
    }

    #[test]
    fn noms_sans_rien_de_lisible() {
        let n = name("serveur-maison", "/library/parts/12/file.flac?X-Plex-Token=jeton-factice", "raw");
        assert!(is_name(&n) && !n.contains("jeton") && !n.contains("serveur"));
        assert_ne!(n, name("serveur-maison", "/library/parts/12/file.flac", "320"));
        assert_eq!(name("a", "b", "raw"), name("a", "b", "raw"));
    }

    #[test]
    fn ecrit_relit_et_survit_a_la_reouverture() {
        let d = dir("rw");
        let s = Store::open(&d, 1000, true);
        let e = s.put(entry("un"), b"0123456789").unwrap();
        assert_eq!((e.size, s.usage(), s.has(&e.name)), (10, 10, true));
        let (p, _) = s.find(&e.name).unwrap();
        assert_eq!(read_range(&p, 2, 3).unwrap(), (b"234".to_vec(), 10));
        assert_eq!(read_range(&p, 8, 50).unwrap().0, b"89".to_vec());
        assert!(read_range(&p, 10, 5).unwrap().0.is_empty());
        // Réouverture : l'index est relu ; un fichier disparu est oublié.
        drop(s);
        let s = Store::open(&d, 1000, true);
        assert!(s.has(&e.name));
        std::fs::remove_file(d.join(&e.name)).unwrap();
        assert!(!Store::open(&d, 1000, true).has(&e.name));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn prechargement_evince_le_moins_recemment_lu() {
        let d = dir("lru");
        let s = Store::open(&d, 25, true);
        let a = s.put(entry("a"), &[1; 10]).unwrap();
        let b = s.put(entry("b"), &[2; 10]).unwrap();
        // « a » est relu : c'est « b » qui partira. `used` est en secondes : on force l'écart.
        s.index.lock().unwrap().iter_mut().for_each(|e| e.used = if e.name == a.name { 200 } else { 100 });
        let c = s.put(entry("c"), &[3; 10]).unwrap();
        assert!(s.has(&a.name) && !s.has(&b.name) && s.has(&c.name));
        assert!(!d.join(&b.name).exists() && s.usage() == 20);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn hors_ligne_refuse_au_plafond_et_supprime_sur_demande() {
        let d = dir("pin");
        let s = Store::open(&d, 15, false);
        let a = s.put(Entry { group: "album-1".into(), ..entry("a") }, &[1; 10]).unwrap();
        assert!(s.put(entry("b"), &[2; 10]).is_err(), "plafond atteint : refusé, rien d'effacé");
        assert!(s.has(&a.name) && !s.temp(&name("srv", "b", "raw")).exists());
        s.set_cap(30);
        s.put(entry("b"), &[2; 10]).unwrap();
        assert_eq!(s.remove(|e| e.group == "album-1"), 1);
        assert_eq!((s.usage(), s.list().len()), (10, 1));
        assert!(s.put(entry("vide"), &[]).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
