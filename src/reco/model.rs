//! Structure interne commune à toutes les sources de recommandations : chaque format reçu
//! (gregoarr natif, JSPF, JSPF de ListenBrainz, XSPF, M3U, CSV) est converti vers ces types,
//! puis enrichi par Larsen (résolution Plex : `meta`, `srv`, `miss`) avant d'aller à l'interface.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/* ───────────── Désérialisation tolérante (null, nombres en texte…) ───────────── */

pub(crate) fn de_str<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(val_str(&Value::deserialize(d)?))
}
pub(crate) fn de_u64<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    Ok(val_u64(&Value::deserialize(d)?))
}
pub(crate) fn de_bool<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(matches!(Value::deserialize(d)?, Value::Bool(true)))
}
pub(crate) fn de_strs<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(val_strs(&Value::deserialize(d)?))
}

/// Texte d'une valeur JSON quelconque ("" pour null, objets, tableaux).
pub(crate) fn val_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}
/// Entier positif (nombre, décimal arrondi ou texte) ; 0 sinon.
pub(crate) fn val_u64(v: &Value) -> u64 {
    match v {
        Value::Number(n) => n.as_u64().or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f.round() as u64)).unwrap_or(0),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|f| *f >= 0.0).map(|f| f.round() as u64).unwrap_or(0),
        _ => 0,
    }
}
/// Liste de textes (un texte seul compte pour une liste d'un élément).
pub(crate) fn val_strs(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().map(val_str).filter(|s| !s.is_empty()).collect(),
        Value::String(s) if !s.trim().is_empty() => vec![s.trim().to_string()],
        _ => Vec::new(),
    }
}

/// Emplacement Plex d'un titre : machineIdentifier du serveur + ratingKey.
#[derive(Clone, Default, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct PlexRef {
    #[serde(deserialize_with = "de_str")]
    pub server: String,
    #[serde(deserialize_with = "de_str")]
    pub server_name: String,
    #[serde(deserialize_with = "de_str")]
    pub rating_key: String,
    /// Serveur de l'utilisateur (sinon : serveur d'un ami).
    #[serde(deserialize_with = "de_bool")]
    pub owned: bool,
}

#[derive(Clone, Default, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RecoTrack {
    /// Position dans la playlist (des trous sont possibles : gregoarr).
    pub position: u64,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Secondes.
    pub duration: u64,
    /// Pochette proposée par la source (repli quand le titre n'est pas retrouvé).
    pub cover: String,
    /// Titre d'origine de la recommandation (« Artiste – Titre »).
    pub because: String,
    pub kept: bool,
    /// MBID MusicBrainz de l'enregistrement, s'il est connu.
    pub mbid: String,
    /// Emplacement Plex indiqué par la source.
    pub source: Option<PlexRef>,
    /// La source sait « garder » ce titre.
    pub keepable: bool,
    /// Adresse de « Garder » (jamais envoyée à l'interface : Larsen la retrouve par position).
    #[serde(skip)]
    pub keep_url: String,
    /* Ajouté par Larsen */
    /// Métadonnées Plex du titre retrouvé (Metadata[0] de /library/metadata/{ratingKey}).
    pub meta: Option<Value>,
    /// machineIdentifier du serveur où il a été retrouvé.
    pub srv: String,
    /// Raison de l'échec de la résolution directe (l'interface tente alors une recherche).
    pub miss: String,
}

#[derive(Clone, Default, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RecoPlaylist {
    /// Identifiant unique côté Larsen : « {source}:{id} ».
    pub uid: String,
    /// Identifiant de la playlist chez la source.
    pub id: String,
    pub source_id: String,
    pub source_name: String,
    /// gregoarr, listenbrainz, url, import.
    pub source_kind: String,
    pub title: String,
    /// Description en texte brut.
    pub annotation: String,
    /// Date ISO 8601 : rien n'est affiché avant (filtré par l'interface).
    pub available_at: String,
    pub seeds: Vec<String>,
    pub image: String,
    /// Au moins un titre peut être « gardé ».
    pub can_keep: bool,
    /// Rythme d'une playlist gregoarr : « daily », « weekly » ; vide ailleurs.
    pub period: String,
    /// Famille de playlist (ListenBrainz : weekly-jams, weekly-exploration…), pour le dédoublonnage.
    #[serde(skip)]
    pub family: String,
    pub tracks: Vec<RecoTrack>,
}

impl RecoPlaylist {
    /// Fixe la source et l'uid, trie par position, calcule `can_keep`.
    pub(crate) fn finish(mut self, source_id: &str, source_name: &str, kind: &str) -> Self {
        if self.id.is_empty() {
            self.id = short_hash(&format!("{}|{}", self.title, self.tracks.len()));
        }
        self.uid = format!("{source_id}:{}", self.id);
        self.source_id = source_id.into();
        self.source_name = source_name.into();
        self.source_kind = kind.into();
        self.tracks.sort_by_key(|t| t.position);
        for t in &mut self.tracks {
            t.keepable = !t.keep_url.is_empty();
        }
        self.can_keep = self.tracks.iter().any(|t| t.keepable);
        self
    }
}

/// Petit condensat stable (FNV-1a 64 bits) pour fabriquer des identifiants.
pub(crate) fn short_hash(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// MBID (UUID) présent dans un identifiant du type https://musicbrainz.org/recording/<mbid>.
pub(crate) fn mbid_in(s: &str) -> Option<String> {
    let i = s.find("/recording/")? + "/recording/".len();
    let id: String = s[i..].chars().take(36).collect();
    let ok = id.len() == 36 && id.chars().enumerate().all(|(k, c)| if [8, 13, 18, 23].contains(&k) { c == '-' } else { c.is_ascii_hexdigit() });
    ok.then(|| id.to_ascii_lowercase())
}

/// Identifiants reçus d'une source, placés dans un chemin Plex : on n'accepte que des formes sûres.
pub(crate) fn safe_machine_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}
pub(crate) fn safe_rating_key(s: &str) -> bool {
    !s.is_empty() && s.len() <= 20 && s.chars().all(|c| c.is_ascii_digit())
}

/// Texte brut (balises HTML retirées, entités courantes décodées, espaces réduits).
pub(crate) fn plain_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    super::formats::unescape_xml(&out).split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mbid() {
        assert_eq!(mbid_in("https://musicbrainz.org/recording/8f3471b5-7e6a-48da-86a9-c1c07a0f47ae").as_deref(), Some("8f3471b5-7e6a-48da-86a9-c1c07a0f47ae"));
        assert!(mbid_in("https://musicbrainz.org/recording/xyz").is_none());
        assert!(mbid_in("https://musicbrainz.org/artist/8f3471b5-7e6a-48da-86a9-c1c07a0f47ae").is_none());
    }
    #[test]
    fn texte_brut() {
        assert_eq!(plain_text("<p>Hello&amp; <a href='x'>bye</a></p>"), "Hello& bye");
    }
    #[test]
    fn identifiants_surs() {
        assert!(safe_machine_id("a1b2c3-d4"));
        assert!(!safe_machine_id("../x"));
        assert!(!safe_machine_id(""));
        assert!(safe_rating_key("48213"));
        assert!(!safe_rating_key("48213/children"));
        assert!(!safe_rating_key("1?x=1"));
    }
}
