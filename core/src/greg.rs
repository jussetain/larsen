//! gregoarr « une seule connexion » (contrat v0.65), mêmes règles que l'ordinateur (src/greg.rs) :
//! la clé d'appareil d'une source gregoarr ouvre tout ce que le compte peut faire.
//! `GET {adresse}/api/me/features` dit quoi ; la réponse utile est gardée (avec son ETag) dans
//! config.json, sans clé ni nom de compte, et donne le service unique dont se servent les écoutes,
//! les découvertes et les demandes (listens.rs, daily.rs, remote.rs).
//!
//! - Chaque fonction se coupe séparément sur la source (`SubCfg::off`), sans autre adresse ni clé.
//! - Un gregoarr plus ancien ne connaît pas cette route : rien ne change, et l'ancien réglage
//!   « Service musical » continue de servir.
//! - L'ancien réglage qui visait le même serveur s'efface devant la source : ses choix sont repris
//!   une fois (une fonction coupée le reste) et les écoutes ne partent qu'une fois.
//! - S'il vise un autre serveur, il reste visible et actif, à côté de la source. Une adresse locale
//!   et un domaine peuvent mener au même serveur : à adresses différentes, c'est son identifiant
//!   (`server.sid`) qui tranche. Tant qu'on ne sait pas, rien ne part vers l'ancien réglage.

use crate::listens::Cfg;
use crate::model::Listen;
use crate::store::{key_subsonic, Config, KEY_LISTENS};
use crate::subsonic::{SubCfg, REVOKED};
use crate::{on_rt, Inner, LarsenCore, Res};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// Fonctions qu'on peut couper une à une, dans l'ordre affiché.
pub const SWITCHES: [&str; 6] = ["library", "video", "plays", "daily", "weekly", "acquire"];
/// Deux lectures des recommandations si proches n'en font qu'une (jour et semaine, chargés ensemble).
const RECO_FRESH: Duration = Duration::from_secs(20);

/// Ce que le serveur annonce, ramené aux interrupteurs de l'app.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Feats {
    /// Source (« ss-… ») à laquelle cette réponse correspond.
    pub source: String,
    /// Identifiant du serveur.
    pub sid: String,
    pub etag: String,
    /// Fonctions disponibles pour ce compte.
    pub has: BTreeSet<String>,
    /// « Garder » un titre des découvertes.
    pub keep: bool,
}

/// Lit une réponse de `/api/me/features`. None : ce n'en est pas une. Clés inconnues ignorées.
pub fn parse(v: &Value, source: &str, etag: &str) -> Option<Feats> {
    let f = v["features"].as_object()?;
    let on = |k: &str| f.get(k).is_some_and(|x| x["available"].as_bool() == Some(true));
    // Playlist arrêtée dans les réglages du serveur : son option est à false.
    let option = |k: &str| on("music.recommendations") && f["music.recommendations"]["options"][k].as_bool() != Some(false);
    let has = [
        ("library", on("music.library")),
        ("video", on("video")),
        ("plays", on("music.plays")),
        ("daily", option("daily")),
        ("weekly", option("weekly")),
        ("acquire", on("music.requests")),
    ];
    Some(Feats {
        source: source.into(),
        sid: sid_of(v),
        etag: etag.into(),
        has: has.into_iter().filter(|x| x.1).map(|x| x.0.to_string()).collect(),
        keep: on("music.keep"),
    })
}

fn sid_of(v: &Value) -> String {
    v["server"]["sid"].as_str().filter(|s| crate::open::valid_sid(s)).unwrap_or_default().to_string()
}

/// Écoutes envoyées à la source gregoarr (celles de l'ancien réglage sont dans `listens::Cfg`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sent {
    pub last_ok: u64,
    pub last_error: String,
    pub total: u64,
}

/// L'ancien réglage, vu d'une source gregoarr.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Legacy {
    /// Aucune adresse.
    Unset,
    Same,
    Other,
    /// Adresse différente, serveur pas encore joint : peut-être le même.
    Unknown,
}

/// D'où vient un service : la source gregoarr, ou l'ancien réglage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Source,
    Legacy,
}

/// Service branché, prêt à l'emploi (porte la clé : jamais écrit ni affiché).
#[derive(Clone, Default)]
pub struct Service {
    pub url: String,
    pub key: String,
    /// Clé d'appareil (`Authorization: Bearer`) ; sinon clé d'API de l'ancien réglage (`X-Api-Key`).
    pub bearer: bool,
    /// Source gregoarr dont il découle ; vide : ancien réglage « Service musical ».
    pub source: String,
}

impl Service {
    pub fn auth(&self, r: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if self.bearer { r.bearer_auth(&self.key) } else { r.header("X-Api-Key", &self.key) }
    }
    /// Message quand le service refuse la clé.
    pub fn refused(&self) -> &'static str {
        if self.bearer { "gregoarr refuse l'accès : reconnectez la source dans Réglages › Sources." } else { "Clé d'API du service musical refusée : saisissez-la de nouveau dans les Réglages." }
    }
}

fn origin(u: &str) -> Option<(String, u16)> {
    let p = reqwest::Url::parse(&crate::listens::norm_url(u)).ok()?;
    Some((p.host_str()?.to_ascii_lowercase(), p.port_or_known_default()?))
}

/// Deux adresses visent-elles le même serveur ? (hôte et port ; `http` ou `https` indifférent)
pub fn same_server(a: &str, b: &str) -> bool {
    match (origin(a), origin(b)) {
        (Some((ha, pa)), Some((hb, pb))) => ha == hb && (pa == pb || [pa, pb].iter().all(|p| *p == 80 || *p == 443)),
        _ => false,
    }
}

/// Fonctions coupées dans l'ancien réglage.
fn cuts(l: &Cfg) -> impl Iterator<Item = &'static str> {
    [("plays", l.enabled), ("daily", l.daily), ("weekly", l.daily), ("acquire", l.acquire)].into_iter().filter(|x| !x.1).map(|x| x.0)
}

impl Config {
    fn feats(&self, id: &str) -> Option<&Feats> {
        self.gregoarr_features.iter().find(|f| f.source == id)
    }

    /// Première source gregoarr liée dont le serveur annonce ses fonctions.
    pub(crate) fn linked(&self) -> Option<(&SubCfg, &Feats)> {
        self.subsonic.iter().filter(|s| s.auth == "apikey").find_map(|s| Some((s, self.feats(&s.id)?)))
    }

    /// Source qui rend le service : la source liée, ou celle dont l'accès est retiré tant qu'on ne
    /// s'est pas reconnecté (rien ne reprend derrière elle).
    pub(crate) fn source(&self) -> Option<(&SubCfg, &Feats)> {
        self.linked().or_else(|| self.subsonic.iter().filter(|s| s.auth == REVOKED).find_map(|s| Some((s, self.feats(&s.id)?))))
    }

    fn legacy_from(&self, s: &SubCfg) -> Legacy {
        let l = &self.listens;
        if l.url.is_empty() {
            return Legacy::Unset;
        }
        let sid = self.feats(&s.id).map(|f| f.sid.as_str()).unwrap_or_default();
        match &l.sid {
            _ if same_server(&l.url, &s.url) => Legacy::Same,
            None => Legacy::Unknown,
            Some(x) if !x.is_empty() && x == sid => Legacy::Same,
            Some(_) => Legacy::Other,
        }
    }

    pub(crate) fn legacy(&self) -> Legacy {
        match self.source() {
            Some((s, _)) => self.legacy_from(s),
            None if self.listens.url.is_empty() => Legacy::Unset,
            None => Legacy::Other,
        }
    }

    /// La fonction `k` sert-elle sur cette source ? Serveur ancien ou autre logiciel : oui, seul un
    /// choix explicite coupe. Sinon, il faut aussi que le serveur la propose à ce compte.
    pub(crate) fn allows(&self, s: &SubCfg, k: &str) -> bool {
        // Peut-être le même serveur que l'ancien réglage : ce qui y est coupé le reste en attendant.
        let waiting = !s.adopted && self.legacy_from(s) == Legacy::Unknown && cuts(&self.listens).any(|c| c == k);
        !waiting && !s.off.iter().any(|o| o == k) && self.feats(&s.id).is_none_or(|f| f.has.contains(k))
    }

    /// La source rend-elle ce service ?
    pub(crate) fn from_source(&self, k: &str) -> bool {
        self.source().is_some_and(|(s, _)| self.allows(s, k))
    }

    /// L'ancien réglage rend-il ce service, à son compte ?
    pub(crate) fn from_legacy(&self, k: &str) -> bool {
        self.legacy() == Legacy::Other && !cuts(&self.listens).any(|c| c == k)
    }

    /// Qui rend ce service quand il n'en faut qu'un : la source d'abord.
    pub(crate) fn side(&self, k: &str) -> Option<Side> {
        if self.from_source(k) { Some(Side::Source) } else { self.from_legacy(k).then_some(Side::Legacy) }
    }
}

enum Fetched {
    Fresh(Feats),
    /// Rien n'a changé (304).
    Same,
    /// Route absente : serveur plus ancien.
    Absent,
    /// Clé refusée sur cette route : serveur plus ancien, ou accès retiré.
    Refused,
}

/// Interrupteur d'une source gregoarr : seules les fonctions proposées à ce compte y sont.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct GregoarrSwitch {
    /// « library », « video », « plays », « daily », « weekly » ou « acquire ».
    pub key: String,
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PlaysStatus {
    pub pending: u32,
    pub sent_total: u64,
    pub last_error: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Discoveries {
    /// Un gregoarr est branché (source, ou ancien réglage).
    pub plugged: bool,
    /// Le serveur n'en propose aucune à ce compte : rien à expliquer ni à régler.
    pub unavailable: bool,
    pub daily: bool,
    pub weekly: bool,
    /// « Garder » un titre est possible.
    pub keep_daily: bool,
    pub keep_weekly: bool,
    /// Un second serveur a les siennes : elles sont dans « Pour vous » (reco.rs).
    pub more: bool,
}

#[uniffi::export]
impl LarsenCore {
    /// Interrupteurs d'une source gregoarr, dans l'ordre à afficher ; vide si ce n'en est pas une,
    /// ou si son serveur est trop ancien pour les annoncer.
    pub fn gregoarr_switches(&self, source_id: String) -> Vec<GregoarrSwitch> {
        let c = self.inner.cfg();
        let Some((s, f)) = c.subsonic.iter().find(|s| s.id == source_id && s.auth == "apikey").and_then(|s| Some((s, c.feats(&s.id)?))) else {
            return Vec::new();
        };
        SWITCHES.iter().filter(|k| f.has.contains(**k)).map(|k| GregoarrSwitch { key: k.to_string(), on: c.allows(s, k) }).collect()
    }

    /// Coupe ou rallume une fonction d'une source gregoarr (sans réseau).
    pub fn gregoarr_switch(&self, source_id: String, key: String, on: bool) {
        if !SWITCHES.contains(&key.as_str()) {
            return;
        }
        self.inner.update(|c| {
            // Choix de l'ancien réglage encore en attente : ils deviennent ceux de la source.
            let keep: Vec<String> = c.subsonic.iter().find(|s| s.id == source_id && !s.adopted && c.legacy_from(s) == Legacy::Unknown).map(|_| cuts(&c.listens).map(String::from).collect()).unwrap_or_default();
            if let Some(s) = c.subsonic.iter_mut().find(|s| s.id == source_id) {
                s.adopted = true;
                s.off.extend(keep);
                s.off.retain(|k| *k != key);
                if !on {
                    s.off.push(key);
                }
            }
        });
    }

    /// Écoutes envoyées à la source gregoarr ; `None` : elle n'en reçoit pas.
    pub fn gregoarr_plays(&self) -> Option<PlaysStatus> {
        let c = self.inner.cfg();
        c.from_source("plays").then(|| PlaysStatus { pending: self.inner.source_queue.lock().unwrap().len() as u32, sent_total: c.gregoarr_sent.total, last_error: c.gregoarr_sent.last_error })
    }

    /// Ce que l'app peut montrer des découvertes du jour et de la semaine.
    pub fn discoveries(&self) -> Discoveries {
        let c = self.inner.cfg();
        let keep = |k: &str| c.side(k) != Some(Side::Source) || c.source().is_some_and(|(_, f)| f.keep);
        Discoveries {
            plugged: c.source().is_some() || !c.listens.url.is_empty(),
            unavailable: c.legacy() != Legacy::Other && c.source().is_some_and(|(_, f)| !f.has.contains("daily") && !f.has.contains("weekly")),
            daily: c.side("daily").is_some(),
            weekly: c.side("weekly").is_some(),
            keep_daily: keep("daily"),
            keep_weekly: keep("weekly"),
            more: !self.inner.extra_discoveries().is_empty(),
        }
    }

    /// Relit ce que proposent les sources gregoarr (au lancement, après une liaison). Vrai si
    /// quelque chose a changé.
    pub async fn gregoarr_refresh(&self) -> Res<bool> {
        let i = self.inner.clone();
        on_rt(async move { Ok(i.refresh_features().await) }).await
    }
}

impl Inner {
    /// Demande son identifiant au serveur de l'ancien réglage, quand son adresse n'est pas celle de
    /// la source. Une réponse sans identifiant (serveur plus ancien, clé refusée) vaut « un autre » :
    /// celui de la source, lui, répond. Redemandé tant qu'on n'a pas d'identifiant.
    async fn probe_legacy(&self) {
        let c = self.cfg();
        let l = &c.listens;
        if !c.source().is_some_and(|(s, _)| c.legacy_from(s) != Legacy::Same) || l.url.is_empty() || l.sid.as_ref().is_some_and(|s| !s.is_empty()) {
            return;
        }
        let Some(key) = self.secrets.get(KEY_LISTENS) else { return };
        let r = self.http.get(format!("{}/api/me/features", crate::listens::norm_url(&l.url))).header("X-Api-Key", key).timeout(Duration::from_secs(8)).send().await;
        let Ok(r) = r else { return };
        let sid = match r.status().as_u16() {
            200 => match r.json::<Value>().await {
                Ok(v) => sid_of(&v),
                // Page d'un portail Wi-Fi, réponse coupée : on ne sait toujours pas.
                Err(_) => return,
            },
            401 | 403 | 404 | 405 => String::new(),
            _ => return,
        };
        self.update(|c| {
            if c.listens.url == l.url {
                c.listens.sid = Some(sid);
            }
        });
    }

    /// Même serveur que l'ancien réglage : ses écoutes en attente passent à la source, sauf celles
    /// qu'elle a déjà reçues pendant qu'on ne savait pas.
    fn settle_queue(&self) {
        let c = self.cfg();
        if c.legacy() == Legacy::Other && c.listens.held > 0 {
            self.update(|c| c.listens.held = 0);
        }
        if c.source().is_none() || c.legacy() != Legacy::Same {
            return;
        }
        let mut old = std::mem::take(&mut *self.listen_queue.lock().unwrap());
        old.truncate(old.len().saturating_sub(c.listens.held as usize));
        if c.listens.held > 0 {
            self.update(|c| c.listens.held = 0);
        }
        if c.from_source("plays") {
            let mut q = self.source_queue.lock().unwrap();
            old.append(&mut q);
            *q = old;
        }
        self.save_listen_queues();
    }

    /// Range une écoute dans la file de chaque serveur qui doit la recevoir.
    pub(crate) fn queue_listen(&self, l: Listen, source_id: &str) {
        let c = self.cfg();
        // Titre lu depuis la source elle-même : le serveur l'a déjà compté (scrobble Subsonic).
        let counted = c.source().is_some_and(|(s, _)| s.id == source_id);
        if c.from_source("plays") && !counted {
            crate::listens::push(&mut self.source_queue.lock().unwrap(), l.clone());
        }
        let waiting = c.legacy() == Legacy::Unknown && c.listens.enabled;
        if c.from_legacy("plays") || waiting {
            crate::listens::push(&mut self.listen_queue.lock().unwrap(), l);
            if waiting {
                self.update(|c| c.listens.held += 1);
            } else if c.listens.held > 0 {
                self.update(|c| c.listens.held = 0);
            }
        }
        self.save_listen_queues();
    }

    async fn fetch_features(&self, s: &SubCfg, key: &str, etag: &str) -> Result<Fetched, ()> {
        let mut r = self.http.get(format!("{}/api/me/features", s.url.trim_end_matches('/'))).bearer_auth(key).timeout(Duration::from_secs(8));
        if !etag.is_empty() {
            r = r.header("If-None-Match", etag);
        }
        let r = r.send().await.map_err(|_| ())?;
        match r.status().as_u16() {
            304 => Ok(Fetched::Same),
            200 => {
                let etag = r.headers().get("etag").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                let v: Value = match r.json().await {
                    Ok(v) => v,
                    // Coupure en cours de lecture, on réessaiera ; page HTML d'un autre logiciel, non.
                    Err(e) if e.is_decode() => return Ok(Fetched::Absent),
                    Err(_) => return Err(()),
                };
                Ok(parse(&v, &s.id, &etag).map_or(Fetched::Absent, Fetched::Fresh))
            }
            404 | 405 => Ok(Fetched::Absent),
            401 | 403 => Ok(Fetched::Refused),
            _ => Err(()),
        }
    }

    pub(crate) async fn refresh_features(&self) -> bool {
        let before = self.cfg().gregoarr_features;
        for s in self.cfg().subsonic.into_iter().filter(|s| s.auth == "apikey") {
            let Some(key) = self.secrets.get(&key_subsonic(&s.id)) else { continue };
            let etag = self.cfg().feats(&s.id).map(|f| f.etag.clone()).unwrap_or_default();
            match self.fetch_features(&s, &key, &etag).await {
                Ok(Fetched::Fresh(f)) => {
                    self.update(|c| {
                        // Source retirée pendant la lecture : rien à garder.
                        if !c.subsonic.iter().any(|x| x.id == s.id) {
                            return;
                        }
                        c.gregoarr_features.retain(|o| o.source != s.id);
                        c.gregoarr_features.push(f);
                    });
                }
                Ok(Fetched::Absent) if self.cfg().feats(&s.id).is_some() => self.update(|c| c.gregoarr_features.retain(|o| o.source != s.id)),
                // Rien de neuf ; injoignable ou accès refusé : ce qu'on savait reste valable (jamais
                // de révocation décidée ici, un serveur plus ancien refuse aussi la clé d'appareil).
                _ => {}
            }
        }
        self.probe_legacy().await;
        let plugged = self.secrets.get(KEY_LISTENS).is_some();
        let c = self.cfg();
        for s in c.subsonic.iter().filter(|s| !s.adopted && c.feats(&s.id).is_some()) {
            let rel = c.legacy_from(s);
            if rel == Legacy::Unknown {
                continue;
            }
            let off: Vec<String> = if rel == Legacy::Same && plugged { cuts(&c.listens).map(String::from).collect() } else { Vec::new() };
            self.update(|c| {
                if let Some(x) = c.subsonic.iter_mut().find(|x| x.id == s.id && !x.adopted) {
                    x.adopted = true;
                    x.off.extend(off);
                }
            });
        }
        self.settle_queue();
        let has = |l: &[Feats]| l.iter().map(|f| (f.source.clone(), f.has.clone(), f.keep)).collect::<BTreeSet<_>>();
        has(&before) != has(&self.cfg().gregoarr_features)
    }

    /// Service prêt à l'emploi, quels que soient les interrupteurs. `Ok(None)` : aucun ; erreur : sa
    /// clé n'est pas lisible dans le trousseau, ou l'accès a été retiré.
    pub(crate) fn service(&self, side: Side) -> Res<Option<Service>> {
        let c = self.cfg();
        if side == Side::Legacy {
            if c.legacy() != Legacy::Other {
                return Ok(None);
            }
            let key = self.secrets.get(KEY_LISTENS).ok_or("Clé d'API du service musical absente : saisissez-la de nouveau dans les Réglages.")?;
            return Ok(Some(Service { url: crate::listens::norm_url(&c.listens.url), key, bearer: false, source: String::new() }));
        }
        let Some((s, _)) = c.source() else { return Ok(None) };
        if s.auth == REVOKED {
            return Err("gregoarr a retiré l'accès : reconnectez la source dans Réglages › Sources.".into());
        }
        let key = self.secrets.get(&key_subsonic(&s.id)).ok_or("Clé gregoarr introuvable : reconnectez la source.")?;
        Ok(Some(Service { url: s.url.trim_end_matches('/').into(), key, bearer: true, source: s.id.clone() }))
    }

    /// Service qui rend la fonction `k` ; `None` : aucun, ou coupée.
    pub(crate) fn service_for(&self, k: &str) -> Res<Option<Service>> {
        match self.cfg().side(k) {
            Some(side) => self.service(side),
            None => Ok(None),
        }
    }

    /// Découvertes de l'ancien réglage quand la source gregoarr occupe déjà la place des siennes.
    pub(crate) fn extra_discoveries(&self) -> Vec<&'static str> {
        let c = self.cfg();
        ["daily", "weekly"].into_iter().filter(|k| c.from_source(k) && c.from_legacy(k)).collect()
    }

    /// Source retirée : tout ce qu'elle apportait part avec elle, l'ancien réglage du même serveur
    /// compris (il était masqué : le voir revenir surprendrait).
    pub(crate) fn forget_gregoarr(&self, id: &str) {
        let c = self.cfg();
        let Some(s) = c.subsonic.iter().find(|s| s.id == id) else { return };
        if c.source().is_some_and(|(x, _)| x.id == id) {
            self.source_queue.lock().unwrap().clear();
            let mut q = self.listen_queue.lock().unwrap();
            match c.legacy() {
                Legacy::Same => q.clear(),
                // Déjà reçues par la source, qui est peut-être le même serveur : pas deux fois.
                _ => {
                    let n = q.len().saturating_sub(c.listens.held as usize);
                    q.truncate(n);
                }
            }
            drop(q);
            self.save_listen_queues();
            self.update(|c| {
                c.gregoarr_sent = Sent::default();
                c.listens.held = 0;
            });
        }
        if c.feats(id).is_some() && c.legacy_from(s) == Legacy::Same {
            self.secrets.delete(KEY_LISTENS);
            self.update(|c| c.listens = Cfg::default());
        }
        self.update(|c| {
            c.gregoarr_features.retain(|f| f.source != id);
            c.gregoarr_video.retain(|g| g.source != id);
        });
    }

    /// `/api/music/recommendations` : les deux playlists en une requête, partagée par les deux
    /// lectures de l'app ; inchangée (304), elle n'est pas renvoyée par le serveur.
    pub(crate) async fn recommendations(&self, s: &Service) -> Result<Value, String> {
        let mut last = self.reco_cache.lock().await;
        let known = last.as_ref().filter(|l| l.source == s.source);
        if let Some(l) = known.filter(|l| l.at.elapsed() < RECO_FRESH) {
            return Ok(l.body.clone());
        }
        let mut r = s.auth(self.http.get(format!("{}/api/music/recommendations", s.url))).timeout(Duration::from_secs(20));
        if let Some(l) = known.filter(|l| !l.etag.is_empty()) {
            r = r.header("If-None-Match", &l.etag);
        }
        let r = r.send().await.map_err(|e| format!("Service injoignable : {}", e.without_url()))?;
        match r.status().as_u16() {
            304 => {
                let l = last.as_mut().ok_or("Réponse inattendue de gregoarr.")?;
                l.at = Instant::now();
                Ok(l.body.clone())
            }
            200 => {
                let etag = r.headers().get("etag").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                let body: Value = r.json().await.map_err(|e| format!("Réponse illisible : {}", e.without_url()))?;
                *last = Some(Recos { source: s.source.clone(), etag, body: body.clone(), at: Instant::now() });
                Ok(body)
            }
            401 | 403 => Err(s.refused().into()),
            c => Err(format!("Le service a répondu {c}.")),
        }
    }
}

/// Dernière réponse des recommandations (en mémoire seulement).
pub struct Recos {
    source: String,
    etag: String,
    body: Value,
    at: Instant,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{runtime, store};
    use serde_json::json;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    fn body() -> Value {
        json!({ "api": 1, "auth": "device", "server": { "sid": "s1", "name": "Salon", "version": "0.65.0" },
            "account": { "id": 1, "username": "factice", "role": "admin" },
            "features": {
                "music.library": { "available": true, "routes": { "subsonic": "/rest" } },
                "music.recommendations": { "available": true, "options": { "daily": true, "weekly": true } },
                "music.keep": { "available": true }, "music.requests": { "available": true }, "music.plays": { "available": true },
                "video": { "available": true }, "fonction.future": { "available": true, "options": 3 }
            } })
    }

    /// Faux gregoarr : `features` répond ce qu'on lui dit, le reste est noté (chemin, en-têtes, corps).
    fn serve(features: Arc<Mutex<(u16, Value)>>) -> (String, Arc<Mutex<Vec<String>>>) {
        let s = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", s.local_addr().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        std::thread::spawn(move || {
            for c in s.incoming() {
                let mut c = c.unwrap();
                let (mut raw, mut b) = (Vec::new(), [0u8; 8192]);
                loop {
                    let n = c.read(&mut b).unwrap_or(0);
                    raw.extend_from_slice(&b[..n]);
                    let t = String::from_utf8_lossy(&raw).to_string();
                    let len: usize = t.to_lowercase().split("content-length: ").nth(1).and_then(|x| x.split("\r\n").next()?.parse().ok()).unwrap_or(0);
                    if n == 0 || t.split_once("\r\n\r\n").is_some_and(|(_, x)| x.len() >= len) {
                        break;
                    }
                }
                let q = String::from_utf8_lossy(&raw).to_string();
                seen.lock().unwrap().push(q.clone());
                let (code, v) = if q.contains("/api/me/features") {
                    features.lock().unwrap().clone()
                } else if q.contains("if-none-match: \"r1\"") {
                    (304, Value::Null)
                } else if q.contains("/api/music/recommendations") {
                    (200, json!({ "daily": { "id": 5, "title": "Jour", "tracks": [{ "position": 1, "title": "Un", "artist": "A" }] },
                        "weekly": { "id": 8, "tracks": [{ "position": 0, "title": "Deux", "artist": "B", "state": "done" }] } }))
                } else {
                    (200, json!({ "added": 1 }))
                };
                let etag = if q.contains("recommendations") { "ETag: \"r1\"\r\n" } else { "" };
                let body = if v.is_null() { String::new() } else { v.to_string() };
                let _ = write!(c, "HTTP/1.1 {code} X\r\n{etag}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        (url, log)
    }

    fn core(url: &str) -> Arc<LarsenCore> {
        let dir = std::env::temp_dir().join(format!("larsen-core-test-greg-{}", uuid::Uuid::new_v4().simple()));
        let core = LarsenCore::new(dir.to_string_lossy().into(), Arc::new(store::tests::MemStore::default()));
        core.inner.secrets.set(&key_subsonic("ss-g"), "cle-appareil").unwrap();
        core.inner.update(|c| c.subsonic.push(SubCfg { id: "ss-g".into(), name: "g".into(), url: url.into(), auth: "apikey".into(), ..Default::default() }));
        core
    }

    fn listen(title: &str) -> Listen {
        Listen { at: "2026-12-16T10:00:00Z".into(), artist: "A".into(), title: title.into(), album: None, duration: Some(200), listened: 120 }
    }

    fn keys(c: &LarsenCore) -> Vec<(String, bool)> {
        c.gregoarr_switches("ss-g".into()).into_iter().map(|s| (s.key, s.on)).collect()
    }

    #[test]
    fn fonctions_annoncees() {
        let f = parse(&body(), "ss-g", "e").unwrap();
        assert!(SWITCHES.iter().all(|k| f.has.contains(*k)) && f.keep);
        let mut b = body();
        b["features"]["music.recommendations"]["options"]["weekly"] = json!(false);
        b["features"]["music.plays"] = json!({ "available": false, "reason": "owner_only" });
        let f = parse(&b, "ss-g", "e").unwrap();
        assert!(f.has.contains("daily") && !f.has.contains("weekly") && !f.has.contains("plays"));
        assert!(parse(&json!({ "error": "not found" }), "ss-g", "").is_none());
        assert!(parse(&json!({ "features": [] }), "ss-g", "").is_none());
    }

    #[test]
    fn meme_serveur() {
        assert!(same_server("https://g.example", "https://G.example/"));
        assert!(same_server("g.example:9797", "http://g.example:9797/api/music/plays"));
        assert!(same_server("http://g.example", "https://g.example"));
        assert!(!same_server("http://g.example:9797", "http://g.example:9798"));
        assert!(!same_server("", "https://g.example"));
    }

    /// Mise à jour depuis une version qui avait la source ET l'ancien réglage : tout s'active sans
    /// reconnexion, ce qui était coupé le reste, et les écoutes ne partent qu'une fois.
    #[test]
    fn mise_a_jour_sans_reconnexion() {
        let (url, log) = serve(Arc::new(Mutex::new((200, body()))));
        let c = core(&url);
        c.inner.secrets.set(KEY_LISTENS, "cle-api").unwrap();
        c.inner.update(|x| x.listens = Cfg { url: url.clone(), enabled: true, daily: true, acquire: false, ..Default::default() });
        assert!(keys(&c).is_empty() && !c.listens_status().hidden, "avant la première lecture : comme avant");
        let rt = runtime();
        assert!(rt.block_on(c.gregoarr_refresh()).unwrap());
        assert_eq!(keys(&c).into_iter().filter(|k| !k.1).map(|k| k.0).collect::<Vec<_>>(), ["acquire"]);
        let d = c.discoveries();
        assert!(c.listens_status().hidden && c.gregoarr_plays().is_some() && d.daily && d.weekly && !d.more && !c.remote_enabled());

        log.lock().unwrap().clear();
        rt.block_on(c.listen_add(listen("Ailleurs"), "plex:m".into())).unwrap();
        rt.block_on(c.listen_add(listen("De gregoarr"), "ss-g".into())).unwrap();
        let l = log.lock().unwrap().join("\n");
        assert_eq!(l.matches("POST /api/music/plays").count(), 1, "{l}");
        assert!(l.contains("authorization: Bearer cle-appareil") && !l.to_lowercase().contains("x-api-key") && !l.contains("De gregoarr"));

        // Relue plus tard, un choix fait entre-temps n'est pas défait.
        c.gregoarr_switch("ss-g".into(), "acquire".into(), true);
        c.gregoarr_switch("ss-g".into(), "plays".into(), false);
        rt.block_on(c.gregoarr_refresh()).unwrap();
        assert!(c.remote_enabled() && c.gregoarr_plays().is_none());
        log.lock().unwrap().clear();
        rt.block_on(c.listen_add(listen("Coupé"), "plex:m".into())).unwrap();
        assert!(log.lock().unwrap().is_empty());

        // Accès retiré : l'ancien réglage du même serveur ne reprend pas derrière.
        c.inner.update(|x| x.subsonic[0].auth = REVOKED.into());
        assert!(c.inner.service(Side::Source).is_err() && c.inner.service(Side::Legacy).unwrap().is_none() && c.listens_status().hidden);
        assert!(rt.block_on(c.daily_playlist()).unwrap_err().to_string().contains("reconnectez"));
        // Source retirée : tout part, ancien réglage compris.
        c.remove_source("ss-g".into());
        assert_eq!((c.listens_status().url, c.listens_status().hidden), (String::new(), false));
        assert!(c.inner.secrets.get(KEY_LISTENS).is_none() && c.inner.cfg().gregoarr_features.is_empty());
    }

    #[test]
    fn jour_et_semaine_en_une_requete() {
        let (url, log) = serve(Arc::new(Mutex::new((200, body()))));
        let c = core(&url);
        let rt = runtime();
        rt.block_on(c.gregoarr_refresh()).unwrap();
        log.lock().unwrap().clear();
        let (d, w) = rt.block_on(async { futures::future::join(c.daily_playlist(), c.weekly_playlist()).await });
        let (d, w) = (d.unwrap().unwrap(), w.unwrap().unwrap());
        assert_eq!((d.id, w.id, w.title.as_str()), (5, 8, "Découvertes de la semaine"));
        assert_eq!(log.lock().unwrap().iter().filter(|q| q.contains("/api/music/")).count(), 1);
        // Plus tard, inchangées : le serveur répond 304 et l'app garde ce qu'elle avait.
        rt.block_on(async { c.inner.reco_cache.lock().await.as_mut().unwrap().at -= RECO_FRESH });
        assert_eq!(rt.block_on(c.daily_playlist()).unwrap().unwrap().id, 5);
        assert!(log.lock().unwrap().iter().any(|q| q.contains("if-none-match")));
        c.gregoarr_switch("ss-g".into(), "weekly".into(), false);
        assert_eq!(rt.block_on(c.weekly_playlist()).unwrap(), None);
    }

    #[test]
    fn serveur_ancien_ou_injoignable() {
        let answer = Arc::new(Mutex::new((403, json!({ "error": "forbidden" }))));
        let (url, _) = serve(answer.clone());
        let c = core(&url);
        c.inner.secrets.set(KEY_LISTENS, "cle-api").unwrap();
        c.inner.update(|x| x.listens = Cfg { url: "https://autre.example".into(), enabled: true, ..Default::default() });
        let rt = runtime();
        for code in [401, 403, 404, 405, 502] {
            answer.lock().unwrap().0 = code;
            assert!(!rt.block_on(c.gregoarr_refresh()).unwrap());
            let s = c.inner.service_for("daily").unwrap().unwrap();
            assert!(!s.bearer && s.url == "https://autre.example", "{code} : l'ancien réglage sert");
            assert_eq!(c.inner.cfg().subsonic[0].auth, "apikey", "{code} : jamais de révocation");
            assert_eq!(c.libraries().len(), 1);
        }
        // Mis à jour : tout s'active, l'ancien réglage d'un autre serveur ne coupe rien.
        *answer.lock().unwrap() = (200, body());
        assert!(rt.block_on(c.gregoarr_refresh()).unwrap() && keys(&c).iter().all(|k| k.1));
        // En panne, ou clé refusée un instant : ce qu'on savait reste.
        for code in [401, 502] {
            answer.lock().unwrap().0 = code;
            assert!(!rt.block_on(c.gregoarr_refresh()).unwrap() && c.inner.service(Side::Source).unwrap().unwrap().bearer);
        }
        // Musique coupée : la bibliothèque disparaît, le reste non.
        c.gregoarr_switch("ss-g".into(), "library".into(), false);
        assert!(c.libraries().is_empty() && c.remote_enabled());
        // Rien de personnel dans ce qui est gardé.
        let txt = serde_json::to_string(&c.inner.cfg().gregoarr_features).unwrap();
        assert!(!txt.contains("factice") && !txt.contains("cle-"));
        // L'ancien réglage d'un autre serveur survit au retrait de la source.
        c.remove_source("ss-g".into());
        assert!(!c.inner.service_for("plays").unwrap().unwrap().bearer);
    }

    fn named(sid: &str) -> Arc<Mutex<(u16, Value)>> {
        let mut b = body();
        b["server"]["sid"] = json!(sid);
        Arc::new(Mutex::new((200, b)))
    }

    /// Source et ancien réglage (tout allumé sauf les téléchargements), à deux adresses.
    fn two(a: &str, b: &str) -> Arc<LarsenCore> {
        let c = core(a);
        c.inner.secrets.set(KEY_LISTENS, "cle-api").unwrap();
        c.inner.update(|x| x.listens = Cfg { url: b.into(), enabled: true, daily: true, acquire: false, ..Default::default() });
        c
    }

    fn plays(log: &Mutex<Vec<String>>, title: &str) -> usize {
        log.lock().unwrap().iter().filter(|q| q.contains("POST /api/music/plays") && q.contains(title)).count()
    }

    /// Ancien réglage sur un autre serveur : il reste visible et actif, à côté de la source.
    #[test]
    fn ancien_reglage_ailleurs() {
        for old in [(200, "s2"), (404, ""), (403, "")] {
            let (a, la) = serve(named("s1"));
            let answer = named(old.1);
            answer.lock().unwrap().0 = old.0;
            let (b, lb) = serve(answer);
            let c = two(&a, &b);
            let rt = runtime();
            rt.block_on(c.gregoarr_refresh()).unwrap();
            assert_eq!(c.inner.cfg().legacy(), Legacy::Other, "{old:?}");
            assert!(!c.listens_status().hidden && keys(&c).iter().all(|k| k.1), "les choix d'un autre serveur ne coupent rien ici");
            rt.block_on(c.listen_add(listen("Ailleurs"), "plex:m".into())).unwrap();
            rt.block_on(c.listen_add(listen("DeLaSource"), "ss-g".into())).unwrap();
            assert_eq!((plays(&la, "Ailleurs"), plays(&lb, "Ailleurs")), (1, 1));
            assert_eq!((plays(&la, "DeLaSource"), plays(&lb, "DeLaSource")), (0, 1), "compté par la source, pas par l'autre");
            // Les découvertes des deux serveurs : la source à l'Accueil, l'autre dans « Pour vous ».
            assert!(c.discoveries().more);
            let r = rt.block_on(c.reco_playlists());
            assert!(lb.lock().unwrap().iter().any(|q| q.contains("GET /api/music/daily") && q.contains("x-api-key: cle-api")), "{r:?}");
            c.gregoarr_switch("ss-g".into(), "daily".into(), false);
            assert!(c.discoveries().daily && c.inner.cfg().side("daily") == Some(Side::Legacy), "sa place est libre : l'autre la prend");
            // Demandes : un seul service, la source d'abord.
            assert_eq!(c.remote_source(), "ss-g");
            c.gregoarr_switch("ss-g".into(), "acquire".into(), false);
            assert!(!c.remote_enabled());
            c.remove_source("ss-g".into());
            assert!(c.listens_status().url == b && c.inner.secrets.get(KEY_LISTENS).is_some() && !c.listens_status().hidden);
        }
    }

    /// Adresse locale et domaine : c'est le même serveur, une seule écoute, choix repris.
    #[test]
    fn meme_serveur_a_deux_adresses() {
        let (a, la) = serve(named("s1"));
        let (b, lb) = serve(named("s1"));
        let c = two(&a, &b);
        let rt = runtime();
        rt.block_on(c.gregoarr_refresh()).unwrap();
        assert!(c.inner.cfg().legacy() == Legacy::Same && c.listens_status().hidden && !c.remote_enabled() && !c.discoveries().more);
        rt.block_on(c.listen_add(listen("Une fois"), "plex:m".into())).unwrap();
        assert_eq!((plays(&la, "Une fois"), plays(&lb, "Une fois")), (1, 0));
        c.remove_source("ss-g".into());
        assert_eq!(c.listens_status().url, "");
    }

    /// Ancien serveur injoignable à la mise à jour : rien n'y part tant qu'on ne sait pas qui il est.
    #[test]
    fn ancien_serveur_pas_encore_joint() {
        for same in [true, false] {
            let (a, la) = serve(named("s1"));
            let answer = named(if same { "s1" } else { "s2" });
            answer.lock().unwrap().0 = 502;
            let (b, lb) = serve(answer.clone());
            let c = two(&a, &b);
            crate::listens::push(&mut c.inner.listen_queue.lock().unwrap(), listen("Avant"));
            let rt = runtime();
            rt.block_on(c.gregoarr_refresh()).unwrap();
            assert_eq!(c.inner.cfg().legacy(), Legacy::Unknown);
            assert!(c.listens_status().hidden && !c.remote_enabled(), "coupé là-bas, donc coupé ici en attendant");
            rt.block_on(c.listen_add(listen("Pendant"), "plex:m".into())).unwrap();
            assert_eq!((plays(&la, "Pendant"), plays(&lb, "Pendant"), plays(&la, "Avant")), (1, 0, 0));
            answer.lock().unwrap().0 = 200;
            rt.block_on(c.gregoarr_refresh()).unwrap();
            rt.block_on(c.listens_flush());
            let n = (plays(&la, "Avant"), plays(&la, "Pendant"), plays(&lb, "Avant"), plays(&lb, "Pendant"));
            assert_eq!(n, if same { (1, 1, 0, 0) } else { (0, 1, 1, 1) });
            assert_eq!(c.remote_enabled(), !same, "même serveur : le choix coupé reste ; un autre : tout est actif");
        }
    }

    /// Source retirée avant qu'on sache : ce qu'elle a reçu ne repart pas vers l'ancien réglage.
    #[test]
    fn retiree_avant_de_savoir() {
        let (a, la) = serve(named("s1"));
        let answer = named("s1");
        answer.lock().unwrap().0 = 502;
        let (b, lb) = serve(answer.clone());
        let c = two(&a, &b);
        let rt = runtime();
        rt.block_on(c.gregoarr_refresh()).unwrap();
        rt.block_on(c.listen_add(listen("Pendant"), "plex:m".into())).unwrap();
        c.remove_source("ss-g".into());
        answer.lock().unwrap().0 = 200;
        rt.block_on(c.listens_flush());
        assert_eq!((plays(&la, "Pendant"), plays(&lb, "Pendant")), (1, 0));
        rt.block_on(c.listen_add(listen("Ensuite"), "plex:m".into())).unwrap();
        assert_eq!(plays(&lb, "Ensuite"), 1, "l'ancien réglage reprend seul");
    }
}
