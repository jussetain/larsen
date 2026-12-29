//! Liens « Lire dans Larsen » posés par gregoarr, même grammaire que l'ordinateur (src/open.rs) :
//!
//!   larsen://play?server=<origine>&type=<type>&id=<identifiant>[&t=<ms>][&sid=<instance>]
//!   larsen://open?…   (mêmes paramètres : montre la fiche, ne lance rien)
//!
//! Un lien vient de n'importe quelle page web : tout écart le fait rejeter en entier. Aucune
//! requête ne part vers le serveur nommé s'il ne correspond pas à une source déjà ajoutée.

use crate::model::{LinkRequest, LinkTarget};
use crate::video::ranked_group;
use crate::{on_rt, subsonic, CoreError, LarsenCore, Res};

const INVALID: &str = "Lien Larsen invalide";
/// Position de départ la plus grande acceptée (48 h).
const T_MAX: u64 = 48 * 3600 * 1000;

/// Origine normalisée d'une adresse http(s) : schéma et hôte en minuscules, port par défaut retiré.
pub fn origin(url: &str) -> Option<String> {
    let u = reqwest::Url::parse(url.trim()).ok()?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() {
        return None;
    }
    Some(u.origin().ascii_serialization())
}

/// `server` du lien : une origine et rien d'autre.
fn strict_origin(raw: &str) -> Option<(String, String)> {
    if raw.len() > 300 || raw.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') {
        return None;
    }
    let u = reqwest::Url::parse(raw).ok()?;
    let plain = !u.cannot_be_a_base() && u.username().is_empty() && u.password().is_none() && matches!(u.path(), "" | "/") && u.query().is_none() && u.fragment().is_none();
    if !plain {
        return None;
    }
    let o = origin(raw)?;
    let host = o.split_once("://").map(|(_, h)| h.to_string())?;
    Some((o, host))
}

fn valid_id(kind: &str, id: &str) -> bool {
    match kind {
        // API lecteur : entier strictement positif.
        "movie" | "episode" | "show" => id.len() <= 18 && !id.starts_with('0') && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()),
        // Subsonic : identifiant opaque, mais sans rien d'exotique.
        _ => (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':')),
    }
}

/// Identifiant d'instance plausible (gregoarr : 32 caractères hexadécimaux).
pub fn valid_sid(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Est-ce un lien de ce module ? (`larsen://play…`, `larsen://open…`)
pub fn is_link(url: &str) -> bool {
    reqwest::Url::parse(url.trim()).is_ok_and(|u| u.scheme() == "larsen" && matches!(u.host_str(), Some("play" | "open")))
}

/// Lien → demande validée. Tout écart rejette le lien entier.
pub fn parse(url: &str) -> Result<LinkRequest, String> {
    let bad = || INVALID.to_string();
    let u = reqwest::Url::parse(url.trim()).map_err(|_| bad())?;
    let action = match u.host_str() {
        Some(a @ ("play" | "open")) if u.scheme() == "larsen" => a.to_string(),
        _ => return Err(bad()),
    };
    if !matches!(u.path(), "" | "/") || !u.username().is_empty() || u.password().is_some() {
        return Err(bad());
    }
    // Premier exemplaire de chaque paramètre ; les paramètres inconnus sont ignorés.
    let first = |k: &str| u.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    let (server, host) = first("server").as_deref().and_then(strict_origin).ok_or_else(bad)?;
    let kind = first("type").filter(|k| matches!(k.as_str(), "movie" | "episode" | "show" | "album" | "track")).ok_or_else(bad)?;
    let id = first("id").filter(|i| valid_id(&kind, i)).ok_or_else(bad)?;
    let t = match first("t") {
        None => None,
        Some(s) if !s.is_empty() && s.len() <= 12 && s.bytes().all(|b| b.is_ascii_digit()) => Some(s.parse::<u64>().map_err(|_| bad())?.min(T_MAX)),
        Some(_) => return Err(bad()),
    };
    // Un `sid` mal formé est écarté sans rejeter le lien : il n'est qu'une aide à la recherche.
    let sid = first("sid").filter(|s| valid_sid(s));
    let insecure = server.starts_with("http://") && !crate::util::is_local_url(&server);
    Ok(LinkRequest { action, server, host, kind, id, t, sid, insecure })
}

/// Source du lien : celle qui a annoncé le même identifiant d'instance, sinon celle de même
/// origine ; à égalité, une source liée par clé (gregoarr) de préférence.
fn find_source(sources: &[subsonic::SubCfg], sids: &[crate::gvideo::Server], r: &LinkRequest) -> Option<String> {
    let by_sid = r.sid.as_ref().and_then(|sid| sids.iter().find(|g| &g.sid == sid && sources.iter().any(|s| s.id == g.source))).map(|g| g.source.clone());
    by_sid.or_else(|| sources.iter().filter(|s| origin(&s.url).as_deref() == Some(r.server.as_str())).max_by_key(|s| s.auth == "apikey").map(|s| s.id.clone()))
}

#[uniffi::export]
impl LarsenCore {
    /// Lien reçu → demande validée ; None si ce n'est pas un lien « lire » ou « ouvrir ».
    pub fn parse_link(&self, url: String) -> Res<Option<LinkRequest>> {
        if !is_link(&url) {
            return Ok(None);
        }
        parse(&url).map(Some).map_err(CoreError::msg)
    }

    /// Ce que désigne un lien, cherché dans les sources ; `Unknown` si aucune ne correspond.
    pub async fn resolve_link(&self, request: LinkRequest) -> Res<LinkTarget> {
        let i = self.inner.clone();
        on_rt(async move {
            let c = i.cfg();
            let Some(src) = find_source(&c.subsonic, &c.gregoarr_video, &request) else { return Ok(LinkTarget::Unknown) };
            match request.kind.as_str() {
                "album" | "track" => {
                    let id = if request.kind == "track" {
                        let r = i.ss_call(&src, "getSong", &[("id", request.id.clone())]).await?;
                        let t = subsonic::songs(std::slice::from_ref(&r["song"]), &src).into_iter().next().ok_or("Titre introuvable.")?;
                        return Ok(LinkTarget::Track { track: t });
                    } else {
                        request.id.clone()
                    };
                    let r = i.ss_call(&src, "getAlbum", &[("id", id)]).await?;
                    Ok(LinkTarget::Album { album: subsonic::album(&r["album"], &src) })
                }
                kind => {
                    let it = i.gregoarr_item(&src, kind, &request.id).await?;
                    // La même œuvre sur Plex : l'iPhone y lit tout, et la position est suivie.
                    let mut copies = i.plex_twins(&it).await;
                    copies.push(it);
                    let ranks = i.ranks();
                    let e = ranked_group(copies, &ranks).into_iter().find(|e| e.copies.iter().any(|x| x.source_id == src)).ok_or("Vidéo introuvable.")?;
                    Ok(LinkTarget::Video { entry: e })
                }
            }
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = "larsen://play?server=https%3A%2F%2Fgregoarr.exemple.fr&type=movie&id=42";

    fn src(id: &str, url: &str, auth: &str) -> subsonic::SubCfg {
        subsonic::SubCfg { id: id.into(), name: id.into(), url: url.into(), username: "u".into(), auth: auth.into(), ..Default::default() }
    }

    #[test]
    fn parses_a_plain_link() {
        let r = parse(OK).unwrap();
        assert_eq!((r.action.as_str(), r.server.as_str(), r.host.as_str()), ("play", "https://gregoarr.exemple.fr", "gregoarr.exemple.fr"));
        assert_eq!((r.kind.as_str(), r.id.as_str(), r.t, r.insecure), ("movie", "42", None, false));
        let r = parse("larsen://open/?type=track&id=tr-9f_a.1&server=HTTPS://Gregoarr.Exemple.FR:443/&t=90000&sid=abc-1&plus=ignore").unwrap();
        assert_eq!((r.action.as_str(), r.server.as_str(), r.id.as_str(), r.t), ("open", "https://gregoarr.exemple.fr", "tr-9f_a.1", Some(90000)));
        assert_eq!(r.sid.as_deref(), Some("abc-1"));
        assert_eq!(parse("larsen://play?server=http://192.168.1.10:8080&type=album&id=al1").unwrap().server, "http://192.168.1.10:8080");
        assert!(parse("larsen-autre://play?server=https://a.exemple.fr&type=movie&id=42").is_err());
    }

    #[test]
    fn rejects_anything_unexpected() {
        let with = |q: &str| parse(&format!("larsen://play?{q}"));
        for q in [
            "type=movie&id=42",                                               // pas de serveur
            "server=https://a.exemple.fr/chemin&type=movie&id=42",            // chemin
            "server=https://moi:secret@a.exemple.fr&type=movie&id=42",        // identifiants
            "server=https://a.exemple.fr?x=1&type=movie&id=42",               // paramètres (encodés ou non)
            "server=https%3A%2F%2Fa.exemple.fr%3Fx%3D1&type=movie&id=42",
            "server=ftp://a.exemple.fr&type=movie&id=42",                     // schéma
            "server=javascript:alert(1)&type=movie&id=42",
            "server=file:///c:/x&type=movie&id=42",
            "server=https://a.exemple.fr&type=playlist&id=42",                // type hors liste
            "server=https://a.exemple.fr&type=movie&id=4x",                   // identifiants inattendus
            "server=https://a.exemple.fr&type=movie&id=-1",
            "server=https://a.exemple.fr&type=movie&id=0",
            "server=https://a.exemple.fr&type=album&id=a/../b",
            "server=https://a.exemple.fr&type=album&id=%3Cscript%3E",
            "server=https://a.exemple.fr&type=album&id=",
            "server=https://a.exemple.fr&type=movie&id=42&t=-5",              // position
            "server=https://a.exemple.fr&type=movie&id=42&t=1e9",
        ] {
            assert!(with(q).is_err(), "{q}");
        }
        assert!(parse("larsen://jam/K7QM2X").is_err());
        assert!(parse("larsen://play/x?server=https://a.exemple.fr&type=movie&id=42").is_err());
        assert!(parse("https://play?server=https://a.exemple.fr&type=movie&id=42").is_err());
        assert!(!is_link("larsen://jam/K7QM2X") && !is_link("larsen://plex-auth") && is_link(OK));
    }

    #[test]
    fn bounds_position_and_drops_bad_sid() {
        let r = parse(&format!("{OK}&t=999999999999&sid=a%20b")).unwrap();
        assert_eq!((r.t, r.sid), (Some(T_MAX), None));
    }

    #[test]
    fn flags_clear_http_outside_the_local_network() {
        let get = |s: &str| parse(&format!("larsen://play?server={s}&type=movie&id=1")).unwrap().insecure;
        assert!(get("http://gregoarr.exemple.fr"));
        assert!(!get("http://192.168.1.10:8080") && !get("http://localhost:3000") && !get("https://gregoarr.exemple.fr"));
    }

    #[test]
    fn finds_the_source() {
        let list = [src("a", "https://autre.exemple.fr", "apikey"), src("b", "https://Gregoarr.exemple.fr:443/", ""), src("c", "https://gregoarr.exemple.fr/sous-dossier", "apikey"), src("lan", "http://192.168.1.10:8080", "apikey")];
        let sids = [crate::gvideo::Server { source: "lan".into(), sid: "abc1".into(), playable: true, ..Default::default() }];
        let r = parse(OK).unwrap();
        assert_eq!(find_source(&list, &sids, &r).as_deref(), Some("c"), "même origine, liée par clé d'abord");
        assert_eq!(find_source(&list[..1], &sids, &r), None);
        let r = parse(&format!("{OK}&sid=abc1")).unwrap();
        assert_eq!(find_source(&list, &sids, &r).as_deref(), Some("lan"), "l'identifiant d'instance l'emporte");
        let r = parse(&format!("{OK}&sid=autre")).unwrap();
        assert_eq!(find_source(&list, &sids, &r).as_deref(), Some("c"));
    }
}
