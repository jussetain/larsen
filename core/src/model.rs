//! Modèles typés partagés avec Swift (enregistrements UniFFI).
//!
//! Identifiants :
//! - source : « plex:<machineId> » pour un serveur Plex (le sien ou celui d'un ami),
//!   « ss-xxxxxxxxxx » pour une source Subsonic / OpenSubsonic ;
//! - bibliothèque : « plex:<machineId>/<clé de section> », ou l'identifiant de la source Subsonic ;
//! - élément (titre, album, artiste, playlist) : `ratingKey` Plex ou identifiant Subsonic,
//!   toujours accompagné de son `source_id`.
//!
//! Les pochettes sont des clés opaques (« source|chemin ») : l'URL complète, jeton compris,
//! n'est construite que côté Rust (voir `LarsenCore::artwork`).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
pub enum SourceKind {
    Plex,
    Subsonic,
}

/// Une source configurée (le compte Plex, ou une source Subsonic).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SourceInfo {
    /// « plex » pour le compte Plex, sinon l'identifiant de la source Subsonic.
    pub id: String,
    pub kind: SourceKind,
    pub name: String,
    /// Détail affiché : serveurs Plex joints, ou adresse et utilisateur Subsonic.
    pub detail: String,
    /// Accès révoqué par le serveur (clé d'appareil gregoarr) : adresse à reprendre pour
    /// « Se reconnecter ».
    pub relink_url: Option<String>,
}

/// Liaison « Se connecter avec gregoarr » en cours : de quoi guider l'utilisateur.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct GregoarrLink {
    /// Code à afficher en grand (« KQ7M-4TXP »).
    pub user_code: String,
    /// Page à ouvrir, code compris.
    pub verification_url: String,
    /// Page où saisir le code à la main (« origine/link »).
    pub manual_url: String,
    /// Durée de validité du code, en secondes.
    pub expires_in: u32,
    /// Délai entre deux vérifications, en secondes.
    pub interval: u32,
}

/// Résultat d'une vérification de liaison.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum GregoarrLinkState {
    /// Pas encore validé : revérifier après `interval` secondes.
    Pending { interval: u32 },
    Denied,
    Expired,
    /// Source Subsonic créée (ou reconnectée) avec la clé de l'appareil.
    Linked { source: SourceInfo },
}

/// Bibliothèque musicale parcourable (section Plex, y compris partagée, ou source Subsonic).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct Library {
    pub id: String,
    pub source_id: String,
    pub kind: SourceKind,
    pub title: String,
    /// Serveur Plex (« Serveur de Marie ») ou nom de la source Subsonic.
    pub server_name: String,
    /// Serveur à soi (Plex) ; toujours vrai pour Subsonic.
    pub owned: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct Track {
    /// Identifiant unique toutes sources confondues (« source|id »).
    pub uid: String,
    pub source_id: String,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_id: Option<String>,
    pub artist_id: Option<String>,
    pub duration_ms: u64,
    pub track_number: u32,
    pub disc_number: u32,
    pub artwork: Option<String>,
    /// Note en demi-étoiles, 0–10 (Plex : 0–10 natif ; Subsonic : étoiles entières, donc paire).
    pub rating: u8,
    /// Plex : note de 5 étoiles ; Subsonic : favori (star).
    pub liked: bool,
    /// Plex : clé du fichier (/library/parts/…) pour la lecture directe.
    pub part_key: Option<String>,
    /// Codec du fichier (« flac », « mp3 », « aac »…), vide si inconnu.
    pub codec: String,
    pub bitrate: u32,
    /// GUID Plex (« plex://track/… »), identique d'un serveur à l'autre (dédoublonnage).
    #[serde(default)]
    #[uniffi(default)]
    pub guid: Option<String>,
    /// Identifiant MusicBrainz (Plex : Guid « mbid:// » ; OpenSubsonic : musicBrainzId).
    #[serde(default)]
    #[uniffi(default)]
    pub mbid: Option<String>,
    /// ReplayGain du titre et de l'album, en dB (Plex : analyse de volume ; OpenSubsonic : replayGain).
    #[serde(default)]
    #[uniffi(default)]
    pub gain_db: Option<f32>,
    #[serde(default)]
    #[uniffi(default)]
    pub album_gain_db: Option<f32>,
    /// Pics du titre et de l'album (linéaires, 1 = pleine échelle) : jamais d'amplification au-delà.
    #[serde(default)]
    #[uniffi(default)]
    pub peak: Option<f32>,
    #[serde(default)]
    #[uniffi(default)]
    pub album_peak: Option<f32>,
    /// Position dans une playlist : playlistItemID Plex, index (base 0) Subsonic.
    #[serde(default)]
    #[uniffi(default)]
    pub playlist_item_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct Album {
    pub uid: String,
    pub source_id: String,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub artist_id: Option<String>,
    pub year: u32,
    pub track_count: u32,
    pub artwork: Option<String>,
    pub rating: u8,
    pub liked: bool,
    /// « album », « ep », « single », « compilation », « live », « appearance » ; vide si inconnu.
    #[serde(default)]
    #[uniffi(default)]
    pub kind: String,
    /// GUID Plex et identifiant MusicBrainz (dédoublonnage), comme pour les titres.
    #[serde(default)]
    #[uniffi(default)]
    pub guid: Option<String>,
    #[serde(default)]
    #[uniffi(default)]
    pub mbid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct Artist {
    pub uid: String,
    pub source_id: String,
    pub id: String,
    pub name: String,
    pub artwork: Option<String>,
    pub album_count: u32,
    pub liked: bool,
    /// GUID Plex et identifiant MusicBrainz (dédoublonnage), comme pour les titres.
    #[serde(default)]
    #[uniffi(default)]
    pub guid: Option<String>,
    #[serde(default)]
    #[uniffi(default)]
    pub mbid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct Playlist {
    pub uid: String,
    pub source_id: String,
    pub id: String,
    pub title: String,
    /// Description (Plex « summary », Subsonic « comment »).
    pub summary: String,
    pub track_count: u32,
    pub duration_ms: u64,
    /// Image personnalisée de la playlist, sinon la mosaïque générée par le serveur.
    pub artwork: Option<String>,
    pub smart: bool,
}

/// Rangée de l'accueil (« Ajouts récents », « Écoutés récemment »…).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Shelf {
    pub id: String,
    pub title: String,
    pub albums: Vec<Album>,
}

#[derive(Debug, Clone, PartialEq, Default, uniffi::Record)]
pub struct SearchResults {
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    pub tracks: Vec<Track>,
}

/// Tris des albums (ceux de la vue Albums du bureau, library.js).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum AlbumSort {
    Title,
    Artist,
    RecentlyAdded,
    Year,
    RecentlyPlayed,
    MostPlayed,
    Rating,
    Random,
}

/// Tris de la vue Titres.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum TrackSort {
    Title,
    Artist,
    Album,
    RecentlyAdded,
    RecentlyPlayed,
    MostPlayed,
    /// Popularité (Plex : ratingCount, fourni par Last.fm).
    Popularity,
    Rating,
    Random,
}

/// Filtres de la vue Albums (genre / décennie : `id` d'un [`Tag`]).
#[derive(Debug, Clone, PartialEq, Default, uniffi::Record)]
pub struct AlbumFilter {
    #[uniffi(default)]
    pub genre: Option<String>,
    #[uniffi(default)]
    pub decade: Option<String>,
    #[uniffi(default)]
    pub unplayed: bool,
    #[uniffi(default)]
    pub rated: bool,
}

/// Valeur de filtre (genre, décennie) : `id` à repasser au cœur, `title` à afficher.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Tag {
    pub id: String,
    pub title: String,
}

/// Infos techniques d'un titre (fenêtre « Informations »). Tout est facultatif.
#[derive(Debug, Clone, PartialEq, Default, uniffi::Record)]
pub struct TrackDetails {
    pub codec: Option<String>,
    pub container: Option<String>,
    /// kbit/s
    pub bitrate: Option<u32>,
    /// Hz
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    pub channels: Option<u32>,
    pub channel_layout: Option<String>,
    pub size_bytes: Option<u64>,
    pub gain_db: Option<f32>,
    pub album_gain_db: Option<f32>,
    pub peak: Option<f32>,
    pub loudness_lufs: Option<f32>,
    pub play_count: Option<u32>,
    /// Format des paroles du serveur (« LRC », « TXT »…).
    pub lyrics: Option<String>,
}

/// Autorisation Last.fm en cours : ouvrir `url`, puis appeler `lastfm_finish(token)`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LastfmAuth {
    pub token: String,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum ItemKind {
    Track,
    Album,
    Artist,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum PlaybackState {
    Playing,
    Paused,
    Stopped,
}

/// Note et « J'aime » à jour d'un élément.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct RatingState {
    pub rating: u8,
    pub liked: bool,
}

/// Flux prêt pour AVPlayer : URL complète (identifiants compris) et en-têtes HTTP.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StreamInfo {
    pub url: String,
    pub headers: HashMap<String, String>,
    /// Vrai si le serveur transcode (HLS Plex, MP3 Subsonic).
    pub transcoded: bool,
    /// Conversion Plex : identifiant de session, à fermer (`stream_stop`) quand le lecteur
    /// abandonne ce flux.
    pub session: Option<String>,
    /// Vidéo HEVC que le serveur n'envoie pas dans un format lisible ici : demandée en H.264.
    pub h264_instead: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LyricLine {
    /// Début de la ligne en secondes (paroles synchronisées), sinon absent.
    pub time: Option<f64>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Lyrics {
    pub synced: bool,
    pub lines: Vec<LyricLine>,
    /// « Plex », « Subsonic » ou « LRCLIB ».
    pub provider: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PlexPin {
    pub id: u64,
    pub code: String,
    /// Page plex.tv d'autorisation (ASWebAuthenticationSession), qui renvoie vers larsen://plex-auth.
    pub auth_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, uniffi::Enum)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

/// Dernière file d'attente, reprise au lancement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct SavedQueue {
    pub tracks: Vec<Track>,
    pub index: u32,
    pub position: f64,
    pub shuffle: bool,
    pub repeat_mode: RepeatMode,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Preferences {
    /// Paroles de secours LRCLIB (désactivé par défaut).
    pub lrclib: bool,
    /// Débit maximal en kbit/s ; 0 = fichier original.
    pub max_bitrate: u32,
    /// Débit maximal en données mobiles (vide : comme en Wi-Fi).
    pub max_bitrate_cellular: Option<u32>,
}

/// Playlist lue dans un fichier (JSPF, XSPF, M3U, CSV).
#[derive(Debug, Clone, PartialEq, Default, uniffi::Record)]
pub struct ImportedPlaylist {
    pub title: String,
    pub tracks: Vec<ImportedTrack>,
}

#[derive(Debug, Clone, PartialEq, Default, uniffi::Record)]
pub struct ImportedTrack {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Secondes (0 : inconnue).
    pub duration: u64,
    /// Identifiant MusicBrainz de l'enregistrement.
    pub mbid: String,
    /// Emplacement Plex annoncé (machineIdentifier et ratingKey), sinon vides.
    pub server: String,
    pub rating_key: String,
}

/// Radio d'une étiquette de la bibliothèque.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RadioKind {
    Genre,
    Mood,
}

/// Titre d'une écoute à plusieurs, tel qu'il circule entre participants : rien qui permette
/// d'accéder à un serveur (ni jeton, ni adresse).
#[derive(Debug, Clone, PartialEq, Default, uniffi::Record)]
pub struct JamTrack {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub guid: String,
    pub mbid: String,
    pub srv: String,
    pub rk: String,
    pub kind: String,
}

/// Une écoute, au format de l'API gregoarr.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct Listen {
    /// Début de l'écoute, ISO 8601.
    pub at: String,
    pub artist: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    /// Durée du morceau en secondes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<u32>,
    /// Secondes réellement écoutées.
    pub listened: u32,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ListensStatus {
    /// Logiciel du service (« gregoarr »).
    pub kind: String,
    /// Envoyer les écoutes.
    pub enabled: bool,
    /// Découvertes du jour.
    pub daily: bool,
    /// Découvertes de la semaine.
    pub weekly: bool,
    /// Le service découle d'une source gregoarr : l'ancien réglage ne sert plus et se masque.
    pub linked: bool,
    /// Le serveur ne propose aucune découverte à ce compte : rien à expliquer ni à régler.
    pub reco_unavailable: bool,
    /// « Garder » un titre des découvertes est possible.
    pub can_keep: bool,
    /// Recherche hors bibliothèque et téléchargements.
    pub acquire: bool,
    pub url: String,
    pub has_key: bool,
    pub pending: u32,
    pub last_ok: u64,
    pub last_error: String,
    pub sent_total: u64,
}

/// « Découvertes du jour » : playlist quotidienne préparée par un service compatible gregoarr.
/// Ses titres peuvent venir de plusieurs serveurs (les siens et ceux partagés avec le compte).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DailyPlaylist {
    pub id: i64,
    pub title: String,
    /// Mise à disposition, ISO 8601.
    pub available_at: String,
    /// Morceaux de départ (« Artiste – Titre »).
    pub seeds: Vec<String>,
    pub tracks: Vec<DailyTrack>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DailyTrack {
    /// Position dans la playlist du service (peut avoir des trous).
    pub position: u32,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Secondes.
    pub duration: u32,
    /// Pochette publique (URL), si le service en a une.
    pub cover: Option<String>,
    /// Morceau de départ qui a amené ce titre.
    pub because: String,
    pub kept: bool,
    /// Serveur qui a le titre (vide si inconnu).
    pub server_name: String,
    /// Titre sur un serveur de l'utilisateur (téléchargé pour la playlist).
    pub owned: bool,
    /// Titre jouable trouvé dans les sources de Larsen ; absent s'il n'est nulle part.
    pub track: Option<Track>,
}

/// Source de recommandations ajoutée à la main (reco.rs).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, uniffi::Record)]
#[serde(default)]
pub struct RecoSource {
    /// Vide : nouvelle source.
    pub id: String,
    /// « listenbrainz » ou « url ».
    pub kind: String,
    pub name: String,
    pub enabled: bool,
    /// Adresse du JSPF (url).
    pub url: String,
    /// Nom d'utilisateur (listenbrainz).
    pub user: String,
    /// Nom de l'en-tête d'authentification (url), facultatif.
    pub header: String,
    /// Jeton ou valeur d'en-tête au trousseau.
    #[serde(skip)]
    pub has_secret: bool,
}

/// Playlist d'une source ajoutée à la main.
#[derive(Debug, Clone, PartialEq, Default, uniffi::Record)]
pub struct RecoList {
    pub uid: String,
    pub source_name: String,
    pub title: String,
    pub annotation: String,
    pub image: Option<String>,
    pub available_at: String,
    pub seeds: Vec<String>,
    pub can_keep: bool,
    pub tracks: Vec<DailyTrack>,
}

#[derive(Debug, Clone, PartialEq, Default, uniffi::Record)]
pub struct RecoResult {
    pub lists: Vec<RecoList>,
    /// Source en échec → message.
    pub errors: std::collections::HashMap<String, String>,
}

pub(crate) fn uid(source: &str, id: &str) -> String {
    format!("{source}|{id}")
}

/// Résultats d'un fournisseur de musique (gregoarr) pour une recherche : ce qui n'est pas encore
/// dans la bibliothèque et peut être téléchargé.
#[derive(Debug, Clone, PartialEq, Default, uniffi::Record)]
pub struct RemoteResults {
    pub albums: Vec<RemoteAlbum>,
    pub songs: Vec<RemoteSong>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RemoteAlbum {
    pub provider: String,
    /// Identifiant chez le fournisseur (YouTube Music : « MPREb_… »).
    pub browse_id: String,
    pub title: String,
    pub artist: String,
    /// « Album », « Single » ou « EP ».
    pub kind: String,
    pub year: u32,
    /// Pochette publique (https).
    pub cover: Option<String>,
    /// Déjà demandé ou téléchargé chez le fournisseur.
    pub requested: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RemoteSong {
    pub provider: String,
    /// Identifiant chez le fournisseur (YouTube Music : videoId).
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Album à demander pour avoir ce titre.
    pub album_browse_id: String,
    /// Secondes.
    pub duration: u32,
    pub cover: Option<String>,
    pub requested: bool,
}

/// Demande de téléchargement (un album, entier ou en partie) et son avancement.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RemoteRequest {
    pub provider: String,
    pub id: i64,
    /// Album demandé chez le fournisseur (« MPREb_… »).
    pub browse_id: String,
    pub title: String,
    pub artist: String,
    pub cover: Option<String>,
    /// Titres demandés, importés, en échec, en attente ou en cours.
    pub wanted: u32,
    pub done: u32,
    pub failed: u32,
    pub pending: u32,
    pub tracks: Vec<RemoteTrack>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RemoteTrack {
    pub id: i64,
    pub video_id: String,
    pub position: u32,
    pub title: String,
    pub artist: String,
    pub duration: u32,
    /// « wanted », « downloading », « done » (importé) ou « failed ».
    pub state: String,
    pub error: Option<String>,
    /// Emplacement sur Plex annoncé par le fournisseur une fois le fichier lu par Plex
    /// (machineIdentifier et ratingKey) ; absent avant, ou si le fournisseur ne le donne pas.
    pub server: Option<String>,
    pub rating_key: Option<String>,
}

/// Méthode de lecture vidéo qu'un serveur gregoarr peut servir à l'iPhone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum VideoMethod {
    /// Flux HLS (vidéo copiée, audio AAC ou E-AC-3, sous-titres WebVTT) : lisible par AVPlayer.
    Hls,
}

/// Source gregoarr capable de servir de la vidéo à cet iPhone (video.rs).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct VideoSource {
    pub source_id: String,
    pub name: String,
    /// Identifiant d'instance (`sid` de GET /api/player/v1/server), pour les liens larsen://.
    pub sid: Option<String>,
    pub method: VideoMethod,
}

/* ───────── Vidéo Plex (video.rs) ───────── */

/// Nature d'un élément vidéo.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, uniffi::Enum)]
pub enum VideoKind {
    #[default]
    Movie,
    Show,
    Season,
    Episode,
}

/// Bibliothèque Plex de films ou de séries (le sien ou celui d'un ami).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct VideoLibrary {
    /// « plex:<machine>/<section> », comme les bibliothèques musicales.
    pub id: String,
    pub source_id: String,
    /// Movie ou Show.
    pub kind: VideoKind,
    pub title: String,
    pub server_name: String,
    pub owned: bool,
}

/// Un film, une série, une saison ou un épisode sur un serveur (une copie).
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct VideoItem {
    pub uid: String,
    pub source_id: String,
    /// ratingKey Plex.
    pub id: String,
    pub kind: VideoKind,
    pub title: String,
    /// Titre d'origine quand le serveur affiche un titre traduit (« The Queen's Gambit » pour
    /// « Le Jeu de la dame ») ; vide sinon. Sert à la recherche.
    pub original_title: String,
    pub year: u32,
    pub summary: String,
    /// Affiche (« source|chemin », comme les pochettes).
    pub poster: Option<String>,
    /// Image de fond.
    pub backdrop: Option<String>,
    pub duration_ms: u64,
    /// Position de reprise sur ce serveur (0 : pas commencé).
    pub view_offset_ms: u64,
    pub watched: bool,
    /// Dernière lecture sur ce serveur (secondes depuis 1970, 0 : jamais).
    pub last_viewed_at: i64,
    pub added_at: i64,
    pub tmdb: Option<String>,
    pub imdb: Option<String>,
    pub tvdb: Option<String>,
    /// Épisode ou saison : la série.
    pub show_id: Option<String>,
    pub show_title: String,
    /// Épisode : numéro de saison ; saison : son numéro.
    pub season: u32,
    /// Épisode : numéro dans la saison.
    pub episode: u32,
    /// Série ou saison : épisodes en tout et vus.
    pub leaf_count: u32,
    pub viewed_leaf_count: u32,
    pub genres: Vec<String>,
    pub owned: bool,
}

/// Une œuvre, toutes copies réunies : `item` est la copie à lire par défaut (serveur maison,
/// sinon la meilleure connexion), `copies` toutes les copies (elle comprise).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct VideoEntry {
    pub item: VideoItem,
    pub copies: Vec<VideoItem>,
    /// Position la plus récente parmi les copies (celle de la dernière lecture).
    pub resume_ms: u64,
    /// Vue sur au moins une copie.
    pub watched: bool,
}

/// Réponse immédiate de la recherche : l'index de l'iPhone.
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct LocalResults {
    pub music: SearchResults,
    pub episodes: Vec<VideoEntry>,
}

/// Piste audio ou sous-titre proposée par « Version ».
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct VideoTrackOption {
    /// Identifiant de flux Plex (streamID).
    pub id: i64,
    pub label: String,
    pub language: String,
    /// Choix actuel sur ce serveur.
    pub selected: bool,
    pub forced: bool,
}

/// Une version lisible d'une œuvre : une copie et l'un de ses fichiers (Plex peut en avoir
/// plusieurs par élément : 4K, 1080p…).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct VideoVersion {
    pub copy: VideoItem,
    pub server_name: String,
    /// Rang du fichier dans l'élément (mediaIndex).
    pub media_index: u32,
    /// Fichier Plex (part id), pour enregistrer l'audio et les sous-titres choisis.
    pub part_id: i64,
    /// « 4K · HEVC · 5.1 », par exemple.
    pub label: String,
    pub width: u32,
    pub height: u32,
    pub audio: Vec<VideoTrackOption>,
    pub subtitles: Vec<VideoTrackOption>,
    /// Intro et générique repérés par le serveur.
    pub markers: Vec<VideoMarker>,
    /// Chapitres du fichier.
    #[serde(default)]
    pub chapters: Vec<VideoChapter>,
    /// Fichier lisible tel quel par AVPlayer (conteneur et codecs).
    pub native: bool,
    /// Fichier d'origine (/library/parts/…) ; vide si inconnu.
    pub part_key: String,
    /// Taille du fichier, en octets, et débit, en kbit/s (0 : inconnus).
    pub size: u64,
    pub bitrate: u32,
    /// Image en HEVC : son flux est vérifié avant la lecture (voir `hevc_stream`).
    #[serde(default)]
    pub hevc: bool,
}

/* ───────── Hors ligne (offline.rs) ───────── */

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum OfflineGroupKind {
    Album,
    Playlist,
    Season,
    Show,
}

/// Ce que la personne a demandé de garder en une fois.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct OfflineGroup {
    /// uid de l'album, de la playlist, de la saison ou de la série.
    pub id: String,
    pub kind: OfflineGroupKind,
    pub title: String,
}

/// Un titre ou une vidéo gardé sur l'iPhone. Un champ ajouté plus tard doit avoir une valeur par
/// défaut (`serde(default)`) : la liste déjà enregistrée doit rester lisible.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct OfflineEntry {
    /// Nom du dossier de l'élément.
    pub key: String,
    pub track: Option<Track>,
    pub video: Option<VideoEntry>,
    /// Vidéo : version et pistes téléchargées.
    pub version: Option<VideoVersion>,
    pub audio: Option<i64>,
    pub subtitle: Option<i64>,
    pub groups: Vec<OfflineGroup>,
    /// Demandé seul, pas seulement dans un groupe.
    pub solo: bool,
    /// Fichier à lire, une fois complet ; vide tant qu'il attend.
    pub file: String,
    pub bytes: u64,
    /// Dernier échec ; vide sinon.
    pub error: String,
    /// Conversion demandée à la file de téléchargement du serveur Plex.
    #[serde(default)]
    pub queue: Option<OfflineQueue>,
    /// Le serveur a échoué ou refusé : conversion suivie par l'app.
    #[serde(default)]
    pub by_app: bool,
    /// Gardée en H.264, faute de HEVC lisible (voir `StreamInfo::h264_instead`).
    #[serde(default)]
    pub h264_instead: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct OfflineQueue {
    pub queue: i64,
    pub item: i64,
}

/// Où en est la conversion par le serveur.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Enum)]
pub enum OfflineConversion {
    /// En attente ou en cours, de 0 à 1.
    Running { progress: f64 },
    Ready,
    /// À reprendre par `offline_prepare`, qui choisira un autre moyen.
    Failed,
}

/// Pourquoi la file de téléchargement s'arrête.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum OfflineFull {
    Cap,
    Disk,
}

/// Vidéo à télécharger : un fichier (`stream`), d'origine ou converti par le serveur ; sans lui,
/// conversion suivie par l'app (`offline_convert`).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct OfflineSource {
    pub stream: Option<StreamInfo>,
    /// Taille approchée, en octets (0 : inconnue).
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct OfflineProgress {
    pub done: u64,
    pub total: u64,
    pub bytes: u64,
}

/// Réglage du volume entre les titres (ReplayGain).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum VolumeMode {
    Off,
    /// Album s'il est lu dans l'ordre, titre sinon.
    Auto,
    Track,
    Album,
}

/// Films ou séries réunis, avec les serveurs qui n'ont pas répondu.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct VideoListing {
    pub entries: Vec<VideoEntry>,
    pub unreachable: Vec<String>,
}

/// Passage repéré par le serveur (« Passer l'intro », « Passer le générique »).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum MarkerKind {
    Intro,
    Credits,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct VideoMarker {
    pub kind: MarkerKind,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct VideoChapter {
    pub title: String,
    pub start_ms: u64,
}

/// Personne citée par la fiche (distribution, réalisation).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct VideoPerson {
    pub name: String,
    /// Rôle joué ; vide pour la réalisation.
    pub role: String,
    pub photo: Option<String>,
}

/// Note d'un site : « Rotten Tomatoes », « 78 % ».
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct VideoRating {
    pub source: String,
    pub value: String,
}

/// Fiche complète d'une œuvre : données de Plex, complétées par gregoarr quand il est lié.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct VideoDetails {
    /// L'œuvre, relue sur les serveurs (vu, position).
    pub entry: VideoEntry,
    pub tagline: String,
    /// « 12 », « Tous publics »…
    pub content_rating: String,
    pub studio: String,
    pub genres: Vec<String>,
    pub directors: Vec<VideoPerson>,
    pub cast: Vec<VideoPerson>,
    pub ratings: Vec<VideoRating>,
    pub related: Vec<VideoEntry>,
}

/// Langues préférées des vidéos. `audio` : code de langue, ou vide (choix du serveur).
/// `subtitles` : vide (choix du serveur), « off » (aucun), « forced » (forcés seulement), ou un
/// code de langue.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(default)]
pub struct VideoLanguages {
    pub audio: String,
    pub subtitles: String,
}

/// Pistes à demander au serveur ; None : ne rien changer.
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct VideoTracks {
    pub audio: Option<i64>,
    /// 0 : sans sous-titres.
    pub subtitle: Option<i64>,
}

/// Lien larsen://play ou larsen://open validé (open.rs).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LinkRequest {
    /// « play » ou « open ».
    pub action: String,
    pub server: String,
    /// Hôte (et port) à montrer.
    pub host: String,
    /// movie, episode, show, album ou track.
    pub kind: String,
    pub id: String,
    /// Position de départ, en ms.
    pub t: Option<u64>,
    pub sid: Option<String>,
    /// `http://` hors réseau local : la connexion passerait en clair.
    pub insecure: bool,
}

/// Ce que désigne un lien, dans les sources de Larsen.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum LinkTarget {
    /// Serveur pas encore ajouté.
    Unknown,
    Video { entry: VideoEntry },
    Album { album: Album },
    Track { track: Track },
}
