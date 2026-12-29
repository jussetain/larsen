//! Modèles neutres envoyés à l'interface : ni Plex ni gregoarr. Chaque fournisseur convertit ses
//! réponses vers ces types (voir gregoarr.rs). Les identifiants sont ceux du catalogue du
//! fournisseur (`id` d'un album ou d'un titre) ou de sa file de demandes (`id` d'une demande, d'une
//! piste demandée) : l'interface les renvoie tels quels, sans les interpréter.

use serde::Serialize;

/// État de la fonctionnalité, pour l'interface (aucun secret, pas d'adresse).
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// Interrupteur « Recherche et téléchargements » du Service musical.
    pub enabled: bool,
    /// Un Service musical est branché (adresse et clé) avec un fournisseur.
    pub configured: bool,
    /// Les deux : la recherche et les demandes sont possibles.
    pub available: bool,
    /// Identifiant du fournisseur (« gregoarr »), vide s'il n'y en a pas.
    pub provider: String,
    /// Nom affiché du fournisseur.
    pub provider_name: String,
}

/// Résultats d'une recherche dans le catalogue du fournisseur.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SearchResults {
    pub albums: Vec<Album>,
    pub tracks: Vec<Track>,
}

/// Album, single ou EP du catalogue.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Album {
    pub id: String,
    pub title: String,
    pub artist: String,
    /// album, single, ep (minuscules).
    pub kind: String,
    /// Année (0 si inconnue).
    pub year: u32,
    /// Adresse publique de la pochette (vide si aucune).
    pub cover: String,
    /// Demande déjà ouverte chez le fournisseur pour cet album, s'il y en a une.
    pub request_id: Option<String>,
}

/// Titre du catalogue.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    /// Album du catalogue qui contient ce titre (nécessaire pour le demander).
    pub album_id: String,
    /// Durée en secondes (0 si inconnue).
    pub duration: u64,
    pub cover: String,
    /// Déjà téléchargé ou demandé chez le fournisseur.
    pub requested: bool,
}

/// Aperçu d'un album avant la demande : ses titres et, pour ceux déjà connus du fournisseur, leur état.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AlbumPreview {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub kind: String,
    pub year: u32,
    pub cover: String,
    pub request_id: Option<String>,
    pub tracks: Vec<PreviewTrack>,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PreviewTrack {
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub position: u32,
    pub duration: u64,
    /// État chez le fournisseur (voir [`RequestTrack::state`]), vide si le titre n'a jamais été demandé.
    pub state: String,
}

/// Une demande (un album, entier ou en partie) et sa progression.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub id: String,
    /// Album du catalogue.
    pub album_id: String,
    pub title: String,
    pub artist: String,
    pub kind: String,
    pub year: u32,
    pub cover: String,
    /// Titres de l'album, demandés ou non.
    pub total: u32,
    /// Titres demandés.
    pub wanted: u32,
    pub done: u32,
    pub failed: u32,
    /// Titres en attente ou en cours de téléchargement.
    pub pending: u32,
    /// active (pending > 0), failed (plus rien en cours, au moins un échec), ready (tout est importé),
    /// idle (rien de demandé).
    pub status: String,
    /// Dernier changement (texte ISO 8601 tel que donné par le fournisseur).
    pub last_change: String,
    /// Titres (vide dans une liste résumée).
    pub tracks: Vec<RequestTrack>,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RequestTrack {
    /// Identifiant de la piste dans la demande (pour l'annuler).
    pub id: String,
    /// Titre du catalogue.
    pub track_id: String,
    pub position: u32,
    pub title: String,
    pub artists: Vec<String>,
    pub duration: u64,
    /// skipped (non demandé), wanted (en attente), downloading, done (importé), failed.
    pub state: String,
    pub error: String,
    pub attempts: u32,
    /// Emplacement sur un serveur Plex, si le fournisseur le connaît.
    pub location: Option<Location>,
}

/// Emplacement d'un titre importé sur un serveur Plex.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Location {
    pub server: String,
    pub server_name: String,
    pub rating_key: String,
}

/// Piste de la file du fournisseur (en attente, en cours ou en échec).
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QueueItem {
    pub request_id: String,
    pub id: String,
    pub track_id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub state: String,
    pub error: String,
    pub album_title: String,
    pub artist: String,
    pub cover: String,
}

/// État d'une demande d'après ses compteurs.
pub fn status_of(wanted: u32, done: u32, failed: u32, pending: u32) -> &'static str {
    if pending > 0 {
        "active"
    } else if failed > 0 {
        "failed"
    } else if wanted > 0 && done >= wanted {
        "ready"
    } else {
        "idle"
    }
}

#[cfg(test)]
mod tests {
    use super::status_of;
    #[test]
    fn etats() {
        assert_eq!(status_of(10, 3, 0, 7), "active");
        assert_eq!(status_of(10, 3, 1, 6), "active");
        assert_eq!(status_of(10, 9, 1, 0), "failed");
        assert_eq!(status_of(10, 10, 0, 0), "ready");
        assert_eq!(status_of(0, 0, 0, 0), "idle");
    }
}
