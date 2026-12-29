//! Édition des playlists (repris de ui/playlists.js et ui/subsonic.js du bureau).
//!
//! Plex :
//!   POST   /playlists?type=audio&title=…&smart=0&uri=server://{machine}/com.plexapp.plugins.library/library/metadata/{ids}
//!   PUT    /playlists/{id}/items?uri=…                          (ajout)
//!   DELETE /playlists/{id}/items/{playlistItemID}               (retrait)
//!   PUT    /playlists/{id}/items/{playlistItemID}/move[?after=…]
//!   PUT    /playlists/{id}?title=…                              (renommer)
//!   DELETE /playlists/{id}                                      (supprimer)
//! Subsonic : createPlaylist, updatePlaylist (songIdToAdd, songIndexToRemove, name),
//! deletePlaylist ; réordonner = createPlaylist avec playlistId (remplace la liste des titres).
//!
//! Un titre d'une autre source est remplacé par sa copie connue sur la source de la playlist
//! (doublons de la bibliothèque commune), sinon ignoré.

use crate::model::*;
use crate::util::{self, enc};
use crate::{check_id, is_plex, on_rt, parse_library, plex, subsonic, CoreError, Inner, LarsenCore, Lib, Res};
use reqwest::Method;

/// Titres envoyés par requête Plex (l'URI tient dans l'URL).
const CHUNK: usize = 100;

fn check_title(title: &str) -> Res<String> {
    let t = title.trim();
    if t.is_empty() {
        return Err(CoreError::msg("Indiquez un nom de playlist."));
    }
    Ok(t.chars().take(200).collect())
}

fn editable(p: &Playlist) -> Res<&str> {
    if p.smart {
        return Err(CoreError::msg("Une playlist intelligente ne se modifie pas titre par titre."));
    }
    check_id(&p.id)
}

fn item_id(t: &Track) -> Res<&str> {
    let id = t.playlist_item_id.as_deref().ok_or("Position du titre dans la playlist inconnue : rechargez la playlist.")?;
    check_id(id)
}

#[uniffi::export]
impl LarsenCore {
    /// Nouvelle playlist dans la bibliothèque (Plex : sur son serveur), avec des titres.
    pub async fn create_playlist(&self, library_id: String, title: String, tracks: Vec<Track>) -> Res<Playlist> {
        let i = self.inner.clone();
        on_rt(async move {
            let title = check_title(&title)?;
            match parse_library(&library_id)? {
                Lib::Plex { source, .. } => {
                    let machine = plex::machine_of(&source).ok_or("Source Plex invalide.")?.to_string();
                    let ids = i.ids_on(&source, &tracks);
                    let mut chunks = ids.chunks(CHUNK);
                    let first = chunks.next().ok_or("Ajoutez au moins un titre de ce serveur à la playlist.")?;
                    let path = format!("/playlists?type=audio&title={}&smart=0&uri={}", enc(&title), enc(&plex::items_uri(&machine, first)));
                    let v = i.plex_send(&source, Method::POST, &path).await?;
                    let mut p = match plex::items(&v).first() {
                        Some(m) => plex::playlist(m, &source),
                        None => plex::playlists_of(&i.plex_get(&source, "/playlists?playlistType=audio").await?, &source)
                            .into_iter()
                            .find(|p| p.title == title)
                            .ok_or("Playlist créée mais introuvable : actualisez la liste.")?,
                    };
                    for c in chunks {
                        i.plex_send(&source, Method::PUT, &format!("/playlists/{}/items?uri={}", check_id(&p.id)?, enc(&plex::items_uri(&machine, c)))).await?;
                    }
                    p.track_count = p.track_count.max(ids.len() as u32);
                    Ok(p)
                }
                Lib::Subsonic { source } => {
                    let mut params = vec![("name", title.clone())];
                    params.extend(i.ids_on(&source, &tracks).into_iter().map(|id| ("songId", id)));
                    let r = i.ss_call(&source, "createPlaylist", &params).await?;
                    if r["playlist"].is_object() {
                        return Ok(subsonic::playlist(&r["playlist"], &source));
                    }
                    // Subsonic < 1.14 : pas de playlist dans la réponse.
                    let all = i.ss_call(&source, "getPlaylists", &[]).await?;
                    util::arr(&all["playlists"], "playlist")
                        .iter()
                        .map(|p| subsonic::playlist(p, &source))
                        .filter(|p| p.title == title)
                        .last()
                        .ok_or_else(|| CoreError::msg("Playlist créée mais introuvable : actualisez la liste."))
                }
            }
        })
        .await
    }

    /// Ajoute des titres à la fin de la playlist.
    pub async fn add_to_playlist(&self, playlist: Playlist, tracks: Vec<Track>) -> Res<()> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = editable(&playlist)?;
            let src = &playlist.source_id;
            let ids = i.ids_on(src, &tracks);
            if ids.is_empty() {
                return Err(CoreError::msg("Aucun de ces titres n'est sur le serveur de la playlist."));
            }
            if is_plex(src) {
                let machine = plex::machine_of(src).ok_or("Source Plex invalide.")?;
                for c in ids.chunks(CHUNK) {
                    i.plex_send(src, Method::PUT, &format!("/playlists/{id}/items?uri={}", enc(&plex::items_uri(machine, c)))).await?;
                }
            } else {
                let mut p = vec![("playlistId", id.to_string())];
                p.extend(ids.into_iter().map(|x| ("songIdToAdd", x)));
                i.ss_call(src, "updatePlaylist", &p).await?;
            }
            Ok(())
        })
        .await
    }

    /// Retire un titre (repéré par son `playlist_item_id`, tel que renvoyé par `playlist_tracks`).
    pub async fn remove_from_playlist(&self, playlist: Playlist, track: Track) -> Res<()> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = editable(&playlist)?;
            let item = item_id(&track)?;
            if is_plex(&playlist.source_id) {
                i.plex_send(&playlist.source_id, Method::DELETE, &format!("/playlists/{id}/items/{item}")).await?;
            } else {
                i.ss_call(&playlist.source_id, "updatePlaylist", &[("playlistId", id.to_string()), ("songIndexToRemove", item.to_string())]).await?;
            }
            Ok(())
        })
        .await
    }

    /// Déplace un titre juste après `after` (None : en tête). Plex : /move ; Subsonic : la liste
    /// est relue puis réécrite dans le nouvel ordre. Recharger la playlist ensuite (positions).
    pub async fn move_playlist_item(&self, playlist: Playlist, track: Track, after: Option<Track>) -> Res<()> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = editable(&playlist)?;
            let item = item_id(&track)?;
            let after_item = after.as_ref().map(item_id).transpose()?;
            let src = &playlist.source_id;
            if is_plex(src) {
                let q = after_item.map(|a| format!("?after={a}")).unwrap_or_default();
                i.plex_send(src, Method::PUT, &format!("/playlists/{id}/items/{item}/move{q}")).await?;
                return Ok(());
            }
            let r = i.ss_call(src, "getPlaylist", &[("id", id.to_string())]).await?;
            let ids: Vec<String> = util::arr(&r["playlist"], "entry").iter().map(|e| util::s(e, "id")).collect();
            let from: usize = item.parse().map_err(|_| "Position invalide.")?;
            let to = after_item.map(|a| a.parse::<usize>().map_err(|_| "Position invalide.")).transpose()?;
            let stale = ids.get(from) != Some(&track.id) || after.as_ref().zip(to).is_some_and(|(a, k)| ids.get(k) != Some(&a.id));
            if stale {
                return Err(CoreError::msg("La playlist a changé entre-temps : rechargez-la."));
            }
            let order = subsonic::reorder(&ids, from, to).ok_or("Déplacement impossible.")?;
            let mut p = vec![("playlistId", id.to_string())];
            p.extend(order.into_iter().map(|x| ("songId", x)));
            i.ss_call(src, "createPlaylist", &p).await?;
            Ok(())
        })
        .await
    }

    pub async fn rename_playlist(&self, playlist: Playlist, title: String) -> Res<()> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&playlist.id)?;
            let title = check_title(&title)?;
            if is_plex(&playlist.source_id) {
                i.plex_send(&playlist.source_id, Method::PUT, &format!("/playlists/{id}?title={}", enc(&title))).await?;
            } else {
                i.ss_call(&playlist.source_id, "updatePlaylist", &[("playlistId", id.to_string()), ("name", title)]).await?;
            }
            Ok(())
        })
        .await
    }

    pub async fn delete_playlist(&self, playlist: Playlist) -> Res<()> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&playlist.id)?;
            if is_plex(&playlist.source_id) {
                i.plex_send(&playlist.source_id, Method::DELETE, &format!("/playlists/{id}")).await?;
            } else {
                i.ss_call(&playlist.source_id, "deletePlaylist", &[("id", id.to_string())]).await?;
            }
            Ok(())
        })
        .await
    }
}

impl Inner {
    /// Identifiants des titres sur une source (copies connues pour les autres), sans doublon.
    fn ids_on(&self, source: &str, tracks: &[Track]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for t in tracks {
            if let Some(c) = self.copy_on(t, source) {
                let ok = check_id(&c.id).is_ok() && (!is_plex(source) || c.id.chars().all(|x| x.is_ascii_digit()));
                if ok && !out.contains(&c.id) {
                    out.push(c.id);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use crate::subsonic::reorder;

    #[test]
    fn subsonic_reorder() {
        let ids: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        let r = |from, after| reorder(&ids, from, after).map(|v| v.concat());
        assert_eq!(r(3, None).as_deref(), Some("dabc"), "en tête");
        assert_eq!(r(0, Some(2)).as_deref(), Some("bcad"), "vers le bas");
        assert_eq!(r(3, Some(0)).as_deref(), Some("adbc"), "vers le haut");
        assert_eq!(r(1, Some(1)), None);
        assert_eq!(r(9, None), None);
        assert_eq!(crate::plex::items_uri("m1", &["1".into(), "2".into()]), "server://m1/com.plexapp.plugins.library/library/metadata/1,2");
    }
}
