//! Correspondance de la recherche : les serveurs renvoient aussi des mots voisins (Plex : « Pen »
//! ou « beinG » pour « Ben »). On ne garde que ce qui répond vraiment à chaque mot saisi, et on
//! classe les meilleures correspondances en premier.

use crate::norm;
use serde_json::Value;

/// Champ d'une réponse de serveur (chaîne ou nombre), vide si absent.
fn field(v: &Value, k: &str) -> String {
    match &v[k] {
        Value::String(x) => x.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// Mots de liaison : facultatifs s'il reste au moins un autre mot (« the beatles » → « Beatles »).
const LINKS: &[&str] = &["the", "a", "an", "of", "and", "le", "la", "les", "l", "un", "une", "de", "du", "des", "d", "et", "feat", "ft"];

/// Un mot saisi ou affiché (sans espace) : ses parties et sa forme collée (« AC/DC » → ac, dc, acdc).
struct Word {
    parts: Vec<String>,
    joined: String,
}

fn words(x: &str) -> Vec<Word> {
    let mut flat = String::with_capacity(x.len());
    for c in norm(x).chars() {
        match c {
            'œ' => flat.push_str("oe"),
            'æ' => flat.push_str("ae"),
            'ß' => flat.push_str("ss"),
            'ł' => flat.push('l'),
            c => flat.push(c),
        }
    }
    flat.split(' ')
        .map(|w| {
            let parts: Vec<String> = w.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()).map(String::from).collect();
            Word { joined: parts.concat(), parts }
        })
        .filter(|w| !w.joined.is_empty())
        .collect()
}

/// Distance d'édition, une inversion de deux lettres voisines comptant pour une seule faute.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut rows: Vec<Vec<usize>> = vec![(0..=b.len()).collect()];
    for i in 1..=a.len() {
        let mut row = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let swap = (a[i - 1] != b[j - 1]) as usize;
            row[j] = (rows[i - 1][j] + 1).min(row[j - 1] + 1).min(rows[i - 1][j - 1] + swap);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                row[j] = row[j].min(rows[i - 2][j - 2] + 1);
            }
        }
        rows.push(row);
    }
    rows[a.len()][b.len()]
}

const PREFIX: u32 = 1;
const TYPO: u32 = 100;

/// Coût d'un mot saisi face à un mot affiché : exact 0, début de mot 1, faute de frappe 100 par
/// faute (une dès 5 lettres, deux dès 8). None : sans rapport.
fn cost(q: &str, t: &str) -> Option<u32> {
    if q == t {
        return Some(0);
    }
    // Écritures sans espaces entre les mots (japonais, chinois…) : n'importe où dans le texte.
    if t.starts_with(q) || (q.chars().any(|c| c as u32 >= 0x2E80) && t.contains(q)) {
        return Some(PREFIX);
    }
    let (a, b): (Vec<char>, Vec<char>) = (q.chars().collect(), t.chars().collect());
    // Un nombre ne se corrige pas : « 2001 » n'est pas « 2011 ».
    if q.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let allowed = match a.len() {
        0..=4 => return None,
        5..=7 => 1,
        _ => 2,
    };
    if a.len().abs_diff(b.len()) > allowed {
        return None;
    }
    let d = distance(&a, &b);
    (d <= allowed).then_some(TYPO * d as u32)
}

pub struct Query {
    words: Vec<Word>,
    joined: String,
}

impl Query {
    pub fn new(q: &str) -> Self {
        let words = words(q);
        Self { joined: words.iter().map(|w| w.joined.as_str()).collect(), words }
    }

    /// Pertinence d'un élément (0 = la meilleure), d'après ses champs, le nom ou le titre en
    /// premier. None si un des mots saisis n'y est pas.
    pub fn score(&self, fields: &[&str]) -> Option<u32> {
        // Que de la ponctuation (« !!! ») : rien à comparer mot à mot, on laisse le serveur juger.
        if self.words.is_empty() {
            return Some(0);
        }
        let fields: Vec<Vec<Word>> = fields.iter().map(|f| words(f)).collect();
        let text = |f: &Vec<Word>| f.iter().map(|w| w.joined.as_str()).collect::<String>();
        // Champ entier (« acdc » pour « AC DC ») : le titre d'abord, puis l'artiste ou l'album.
        if let Some(i) = fields.iter().position(|f| text(f) == self.joined) {
            return Some(i.min(1) as u32);
        }
        let mut targets: Vec<&str> = Vec::new();
        for w in fields.iter().flatten() {
            targets.push(&w.joined);
            targets.extend(w.parts.iter().map(String::as_str));
        }
        let best = |q: &str| targets.iter().filter_map(|t| cost(q, t)).min();
        let (mut sum, mut found) = (0, false);
        for w in &self.words {
            let whole = best(&w.joined);
            let split = w.parts.iter().map(|p| best(p)).sum::<Option<u32>>();
            match whole.into_iter().chain(split).min() {
                Some(c) => {
                    sum += c;
                    found |= !LINKS.contains(&w.joined.as_str());
                }
                None if LINKS.contains(&w.joined.as_str()) => sum += PREFIX,
                None => return None,
            }
        }
        // Rien que des mots de liaison (« the d ») : ils doivent tous être là.
        if !found && self.words.iter().any(|w| best(&w.joined).is_none()) {
            return None;
        }
        // À qualité égale, un titre qui commence par la recherche passe devant.
        let starts = fields.first().is_some_and(|f| text(f).starts_with(&self.joined));
        Some(2 + sum * 2 + !starts as u32)
    }

    /// Les meilleurs d'abord ; à égalité, l'ordre reçu. Sans score : à la fin.
    pub fn sort<T>(&self, mut list: Vec<T>, score: impl Fn(&T) -> Option<u32>) -> Vec<T> {
        list.sort_by_cached_key(|x| score(x).unwrap_or(u32::MAX));
        list
    }
}

/// Éléments d'une réponse de serveur, avec leurs champs de comparaison lus dans le JSON (`keys`).
/// Sans recherche tapée (`q` absent), tout est gardé dans l'ordre reçu.
pub fn pick<T>(q: Option<&Query>, list: &[&Value], keys: &[&str], make: impl Fn(&Value) -> T) -> Vec<T> {
    let mut out: Vec<(u32, T)> = Vec::new();
    for m in list {
        let fields: Vec<String> = keys.iter().map(|k| field(m, k)).collect();
        let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
        if let Some(score) = q.map_or(Some(0), |q| q.score(&fields)) {
            out.push((score, make(m)));
        }
    }
    out.sort_by_key(|x| x.0);
    out.into_iter().map(|x| x.1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(q: &str, fields: &[&str]) -> bool {
        Query::new(q).score(fields).is_some()
    }

    #[test]
    fn unrelated() {
        for f in [
            ["beinG dry blows my hiGh.", "Phony Ppl"],
            ["Épisode 28 : Les Globzoule", "Pen of Chaos"],
            ["Song That Might Play When", "Toby Fox"],
            ["Épisode 24 : Le Plan de Zan", "Pen of Chaos"],
        ] {
            assert!(!hit("Ben plg", &f), "{f:?}");
        }
        assert!(!hit("Ben plg", &["Diamonds on the Inside", "Ben Harper"]), "un seul mot sur deux");
        assert!(!hit("punk", &["Pink Moon", "Nick Drake"]), "mot court : pas de faute admise");
        assert!(!hit("2001", &["2011"]));
        assert!(!hit("the zzz", &["The Wall", "Pink Floyd"]));
        assert!(!hit("the de", &["The Wall", "Pink Floyd"]));
    }

    #[test]
    fn related() {
        assert!(hit("Ben plg", &["Dans nos yeux", "Ben PLG"]));
        assert!(hit("ben", &["Benny and the Jets"]), "début de mot");
        assert!(hit("beyonce", &["Halo", "Beyoncé"]));
        assert!(hit("ÉTÉ 67", &["ete 67"]));
        assert!(hit("punk daft", &["Daft Punk"]), "désordre");
        assert!(hit("stromae papaoutai", &["Papaoutai", "Stromae", "Racine carrée"]), "artiste et titre");
        assert!(hit("stromea", &["Papaoutai", "Stromae"]), "lettres inversées");
        assert!(hit("metalica", &["Metallica"]));
        assert!(hit("the beatles", &["Help!", "Beatles"]));
        assert!(hit("acdc", &["Thunderstruck", "AC/DC"]));
        assert!(hit("ac dc", &["Thunderstruck", "AC/DC"]));
        assert!(hit("ac/dc", &["Thunderstruck", "AC DC"]));
        assert!(hit("jay z", &["99 Problems", "JAY-Z"]));
        assert!(hit("dont stop", &["Don't Stop Me Now", "Queen"]));
        assert!(hit("don’t stop", &["Don't Stop Me Now", "Queen"]), "apostrophe courbe");
        assert!(hit("queen's gambit", &["Le Jeu de la dame", "The Queen’s Gambit"]));
        assert!(hit("amour", &["L’amour toujours"]));
        assert!(hit("coeur", &["Cœur de pirate"]));
        assert!(hit("ヒカル", &["First Love", "宇多田ヒカル"]));
        assert!(hit("!!!", &["Louden Up Now", "!!!"]));
        assert!(hit("the", &["The Wall"]));
    }

    #[test]
    fn best_first() {
        let l = vec![["Hellos", "X"], ["Say Hello", "X"], ["Hallo", "X"], ["Autre", "Hello"], ["Hello", "X"], ["Hello You", "X"]];
        let q = Query::new("hello");
        let v = q.sort(l, |x| q.score(x));
        assert_eq!(v.iter().map(|x| x[0]).collect::<Vec<_>>(), ["Hello", "Autre", "Hello You", "Say Hello", "Hellos", "Hallo"]);
    }
}
