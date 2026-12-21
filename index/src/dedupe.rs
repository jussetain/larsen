//! Règle commune de dédoublonnage de la musique (artistes, albums, titres), la même que celle
//! du bureau (ui/dedupe.js, `cluster`). Utilisée par l'index local et par le cœur iOS.
//!
//! 1. Identifiants : même GUID Plex (plex://…) ou même MBID, c'est la même œuvre (transitif).
//! 2. Texte : on réunit ensuite les groupes de même clé texte, sauf refus :
//!    - les deux groupes ont des GUID Plex, mais aucun en commun ;
//!    - les deux groupes ont des MBID, mais aucun en commun ;
//!    - titres : durées de référence à plus de 2 s, ou connue d'un seul côté.
//!    Un GUID d'un côté et un MBID de l'autre ne se contredisent pas.
//! 3. Un serveur une seule fois par œuvre : les autres copies d'un même serveur deviennent
//!    chacune une entrée à part (FLAC et MP3 du même album restent atteignables).
//!
//! Le résultat ne dépend pas de l'ordre des éléments.

use std::collections::{BTreeMap, HashMap};
use unicode_normalization::UnicodeNormalization;

/// Écart de durée toléré entre deux copies d'un titre.
pub const DURATION_TOLERANCE_MS: i64 = 2000;

/// Texte normalisé : NFD, sans aucun diacritique (U+0300 à U+036F), minuscules, espaces
/// réduits à un seul, rien au début ni à la fin.
pub fn norm(s: &str) -> String {
    let bare: String = s.nfd().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).flat_map(char::to_lowercase).collect();
    bare.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// GUID Plex retenu : seulement « plex://… » (un local://… ou un ancien agent ne compte pas).
pub fn plex_guid(g: &str) -> Option<String> {
    g.starts_with("plex://").then(|| g.to_string())
}

/// Clé texte d'un artiste.
pub fn artist_key(name: &str) -> String {
    norm(name)
}

/// Clé texte d'un album.
pub fn album_key(artist: &str, title: &str) -> String {
    format!("{}|{}", norm(artist), norm(title))
}

/// Clé texte d'un titre : artiste du titre (sinon de l'album), album, titre.
pub fn track_key(track_artist: &str, album_artist: &str, album: &str, title: &str) -> String {
    let artist = if track_artist.trim().is_empty() { album_artist } else { track_artist };
    format!("{}|{}|{}", norm(artist), norm(album), norm(title))
}

/// Un élément à regrouper.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    /// Serveur : identifiant de machine Plex ou de source Subsonic.
    pub server: String,
    /// Identifiant sur ce serveur (ratingKey, id Subsonic).
    pub id: String,
    /// GUID Plex (déjà filtré par `plex_guid`).
    pub guid: Option<String>,
    pub mbid: Option<String>,
    /// Clé texte (`artist_key`, `album_key` ou `track_key`).
    pub tkey: String,
    /// Durée en ms, 0 si inconnue. Prise en compte seulement si `track`.
    pub duration_ms: i64,
    /// Titre (la durée compte) plutôt qu'artiste ou album.
    pub track: bool,
}

struct Dsu(Vec<usize>);
impl Dsu {
    fn new(n: usize) -> Self {
        Dsu((0..n).collect())
    }
    fn find(&mut self, x: usize) -> usize {
        let mut r = x;
        while self.0[r] != r {
            r = self.0[r];
        }
        let mut y = x;
        while self.0[y] != r {
            let next = self.0[y];
            self.0[y] = r;
            y = next;
        }
        r
    }
    /// Rattache `b` à `a` ; la racine garde le plus petit indice (premier élément du tri).
    fn union(&mut self, a: usize, b: usize) -> usize {
        let (ra, rb) = (self.find(a), self.find(b));
        let (keep, gone) = if ra <= rb { (ra, rb) } else { (rb, ra) };
        self.0[gone] = keep;
        keep
    }
}

/// Résumé d'un groupe en cours de construction (indices dans l'ordre trié).
#[derive(Clone)]
struct Summary {
    guids: Vec<String>,
    mbids: Vec<String>,
    /// Durée du premier élément (dans l'ordre trié) qui en a une : (position, durée).
    duration: Option<(usize, i64)>,
    track: bool,
}

impl Summary {
    fn has_id(&self) -> bool {
        !self.guids.is_empty() || !self.mbids.is_empty()
    }
    fn absorb(&mut self, o: &Summary) {
        for g in &o.guids {
            if !self.guids.contains(g) {
                self.guids.push(g.clone());
            }
        }
        for m in &o.mbids {
            if !self.mbids.contains(m) {
                self.mbids.push(m.clone());
            }
        }
        self.duration = match (self.duration, o.duration) {
            (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
            (a, b) => a.or(b),
        };
        self.track |= o.track;
    }
    /// Fusion par le texte permise (contrôle sur les groupes entiers).
    fn compatible(&self, o: &Summary) -> bool {
        let disjoint = |a: &[String], b: &[String]| !a.is_empty() && !b.is_empty() && !a.iter().any(|x| b.contains(x));
        if disjoint(&self.guids, &o.guids) || disjoint(&self.mbids, &o.mbids) {
            return false;
        }
        if self.track || o.track {
            return match (self.duration, o.duration) {
                (Some((_, a)), Some((_, b))) => (a - b).abs() <= DURATION_TOLERANCE_MS,
                (None, None) => true,
                _ => false,
            };
        }
        true
    }
    fn gap(&self, o: &Summary) -> i64 {
        match (self.duration, o.duration) {
            (Some((_, a)), Some((_, b))) => (a - b).abs(),
            _ => 0,
        }
    }
}

/// Regroupe les éléments : rend, pour chaque élément (dans l'ordre reçu), le numéro de son
/// entrée : l'indice, dans `items`, de son premier élément (plus petit serveur + identifiant).
/// Les entrées ne dépendent pas de l'ordre des éléments.
pub fn cluster(items: &[Item]) -> Vec<usize> {
    // 1. Tri par serveur + identifiant ; un élément reçu deux fois ne compte qu'une fois.
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| (&items[a].server, &items[a].id).cmp(&(&items[b].server, &items[b].id)).then(a.cmp(&b)));
    let mut alias: HashMap<usize, usize> = HashMap::new(); // doublon → position gardée
    let mut uniq: Vec<usize> = Vec::with_capacity(order.len()); // position → indice d'origine
    for &i in &order {
        match uniq.last() {
            Some(&p) if items[p].server == items[i].server && items[p].id == items[i].id => {
                alias.insert(i, uniq.len() - 1);
            }
            _ => uniq.push(i),
        }
    }
    let n = uniq.len();
    let it = |p: usize| &items[uniq[p]];

    // 2. Union par identifiants.
    let mut dsu = Dsu::new(n);
    let mut seen_guid: HashMap<&str, usize> = HashMap::new();
    let mut seen_mb: HashMap<&str, usize> = HashMap::new();
    for p in 0..n {
        if let Some(g) = it(p).guid.as_deref().filter(|g| !g.is_empty()) {
            match seen_guid.get(g) {
                Some(&q) => {
                    dsu.union(q, p);
                }
                None => {
                    seen_guid.insert(g, p);
                }
            }
        }
        if let Some(m) = it(p).mbid.as_deref().filter(|m| !m.is_empty()) {
            match seen_mb.get(m) {
                Some(&q) => {
                    dsu.union(q, p);
                }
                None => {
                    seen_mb.insert(m, p);
                }
            }
        }
    }
    let mut sums: HashMap<usize, Summary> = HashMap::new();
    for p in 0..n {
        let r = dsu.find(p);
        let x = it(p);
        let own = Summary {
            guids: x.guid.iter().filter(|g| !g.is_empty()).cloned().collect(),
            mbids: x.mbid.iter().filter(|m| !m.is_empty()).cloned().collect(),
            duration: (x.track && x.duration_ms > 0).then_some((p, x.duration_ms)),
            track: x.track,
        };
        match sums.get_mut(&r) {
            Some(s) => s.absorb(&own),
            None => {
                sums.insert(r, own);
            }
        }
    }

    // 3. Union par le texte, clé par clé dans l'ordre alphabétique.
    let mut by_key: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for p in 0..n {
        by_key.entry(it(p).tkey.as_str()).or_default().push(p);
    }
    for (_, ps) in by_key {
        let mut roots: Vec<usize> = ps.iter().map(|&p| dsu.find(p)).collect();
        roots.sort_unstable();
        roots.dedup();
        if roots.len() < 2 {
            continue;
        }
        // Groupes avec identifiant d'abord, puis par premier élément (la racine).
        roots.sort_by_key(|r| (!sums[r].has_id(), *r));
        let mut kept: Vec<usize> = Vec::new();
        for r in roots {
            let me = sums[&r].clone();
            let mut best: Option<(i64, usize)> = None;
            for (k, &s) in kept.iter().enumerate() {
                let other = &sums[&s];
                if other.compatible(&me) {
                    let gap = if me.track || other.track { other.gap(&me) } else { 0 };
                    if best.map_or(true, |(g, _)| gap < g) {
                        best = Some((gap, k));
                    }
                }
            }
            match best {
                Some((_, k)) => {
                    let target = kept[k];
                    let root = dsu.union(target, r);
                    let gone = if root == target { r } else { target };
                    let mut merged = sums.remove(&root).expect("groupe");
                    let other = sums.remove(&gone).expect("groupe");
                    merged.absorb(&other);
                    sums.insert(root, merged);
                    kept[k] = root;
                }
                None => kept.push(r),
            }
        }
    }

    // 4. Un serveur une seule fois par entrée : les copies suivantes d'un même serveur partent
    // chacune dans leur propre entrée.
    let mut label = vec![0usize; n];
    let mut servers: HashMap<usize, Vec<&str>> = HashMap::new();
    let mut first: HashMap<usize, usize> = HashMap::new();
    for p in 0..n {
        let r = dsu.find(p);
        let srv = it(p).server.as_str();
        let seen = servers.entry(r).or_default();
        if seen.contains(&srv) {
            label[p] = p;
            continue;
        }
        seen.push(srv);
        label[p] = *first.entry(r).or_insert(p);
    }
    let mut out = vec![0usize; items.len()];
    for (p, &i) in uniq.iter().enumerate() {
        out[i] = uniq[label[p]];
    }
    for (i, p) in alias {
        out[i] = uniq[label[p]];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it(server: &str, id: &str, guid: Option<&str>, mbid: Option<&str>, tkey: &str, dur: i64, track: bool) -> Item {
        Item { server: server.into(), id: id.into(), guid: guid.map(Into::into), mbid: mbid.map(Into::into), tkey: tkey.into(), duration_ms: dur, track }
    }
    fn album(server: &str, id: &str, guid: Option<&str>, mbid: Option<&str>) -> Item {
        it(server, id, guid, mbid, &album_key("Daft Punk", "Discovery"), 0, false)
    }

    /// Partition (ensembles d'indices d'origine), indépendante des numéros.
    fn parts(items: &[Item]) -> Vec<Vec<(String, String)>> {
        let l = cluster(items);
        let mut m: BTreeMap<usize, Vec<(String, String)>> = BTreeMap::new();
        for (i, g) in l.iter().enumerate() {
            m.entry(*g).or_default().push((items[i].server.clone(), items[i].id.clone()));
        }
        let mut v: Vec<_> = m.into_values().map(|mut g| {
            g.sort();
            g.dedup();
            g
        }).collect();
        v.sort();
        v
    }

    fn permutations(v: &[Item]) -> Vec<Vec<Item>> {
        if v.len() <= 1 {
            return vec![v.to_vec()];
        }
        let mut out = Vec::new();
        for i in 0..v.len() {
            let mut rest = v.to_vec();
            let x = rest.remove(i);
            for mut p in permutations(&rest) {
                p.insert(0, x.clone());
                out.push(p);
            }
        }
        out
    }

    #[test]
    fn normalisation() {
        assert_eq!(norm("  Beyoncé \t Knowles "), "beyonce knowles");
        assert_eq!(norm("BEYONCE"), norm("Beyoncé"));
        assert_eq!(norm("Ǻngström"), "angstrom", "NFD complet, au-delà des accents courants");
        assert_eq!(plex_guid("local://12"), None);
        assert_eq!(plex_guid("com.plexapp.agents.lastfm://x"), None);
        assert_eq!(track_key("", "Air", "Moon Safari", "Kelly"), "air|moon safari|kelly", "artiste de l'album à défaut");
        assert_eq!(track_key("Beth Hirsch", "Air", "Moon Safari", "You Make It Easy"), "beth hirsch|moon safari|you make it easy");
    }

    #[test]
    fn meme_guid_sur_trois_serveurs() {
        let v = [album("a", "1", Some("plex://album/x"), None), album("b", "7", Some("plex://album/x"), None), album("c", "3", Some("plex://album/x"), None)];
        assert_eq!(parts(&v).len(), 1);
    }

    #[test]
    fn deux_editions_et_une_copie_sans_identifiant() {
        let v = [album("a", "1", Some("plex://album/e1"), None), album("b", "2", Some("plex://album/e2"), None), album("c", "3", None, None)];
        let first = parts(&v);
        assert!(first.iter().all(|g| g.len() < 3), "{first:?}");
        for p in permutations(&v) {
            assert_eq!(parts(&p), first, "même résultat dans les 6 ordres");
        }
    }

    #[test]
    fn pont_guid_mbid() {
        let a = it("a", "1", Some("plex://track/x"), None, "k1", 200_000, true);
        let b = it("b", "2", None, Some("m"), "k2", 200_000, true);
        let c = it("c", "3", Some("plex://track/x"), Some("m"), "k3", 200_000, true);
        for p in permutations(&[a, b, c]) {
            assert_eq!(parts(&p).len(), 1);
        }
    }

    #[test]
    fn artistes_homonymes() {
        let k = artist_key("Nirvana");
        let v = [it("a", "1", None, Some("mb-us"), &k, 0, false), it("b", "2", None, Some("mb-uk"), &k, 0, false)];
        assert_eq!(parts(&v).len(), 2);
        let g = [it("a", "1", Some("plex://artist/1"), None, &k, 0, false), it("b", "2", Some("plex://artist/2"), None, &k, 0, false)];
        assert_eq!(parts(&g).len(), 2);
        // Un GUID d'un côté, un MBID de l'autre : pas de contradiction.
        let mix = [it("a", "1", Some("plex://artist/1"), None, &k, 0, false), it("b", "2", None, Some("mb"), &k, 0, false)];
        assert_eq!(parts(&mix).len(), 1);
    }

    #[test]
    fn durees() {
        let k = track_key("Air", "", "Moon Safari", "Kelly");
        let t = |s: &str, d: i64| it(s, "1", None, None, &k, d, true);
        assert_eq!(parts(&[t("a", 200_000), t("b", 201_500)]).len(), 1);
        assert_eq!(parts(&[t("a", 200_000), t("b", 312_000)]).len(), 2);
        assert_eq!(parts(&[t("a", 200_000), t("b", 0)]).len(), 2, "durée inconnue d'un seul côté");
        assert_eq!(parts(&[t("a", 0), t("b", 0)]).len(), 1, "inconnue des deux côtés");
        // Le plus proche l'emporte, quel que soit l'ordre.
        let v = [t("a", 200_000), t("b", 201_800), t("c", 203_000)];
        for p in permutations(&v) {
            assert_eq!(parts(&p), parts(&v));
        }
    }

    #[test]
    fn deux_copies_sur_un_serveur() {
        let v = [album("a", "1", None, None), album("a", "2", None, None), album("b", "9", None, None)];
        let p = parts(&v);
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(p.contains(&vec![("a".into(), "1".into()), ("b".into(), "9".into())]));
        // Reçu deux fois : un seul élément.
        assert_eq!(cluster(&[album("a", "1", None, None), album("a", "1", None, None)]), vec![0, 0]);
    }

    #[test]
    fn accents_et_casse() {
        let v = [it("a", "1", None, None, &artist_key("Beyoncé"), 0, false), it("b", "1", None, None, &artist_key("BEYONCE"), 0, false)];
        assert_eq!(parts(&v).len(), 1);
    }
}
