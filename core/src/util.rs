//! Petits outils de lecture JSON tolérants (Plex et Subsonic renvoient parfois des nombres
//! sous forme de chaînes, et l'inverse).

use serde_json::Value;

/// Chaîne (ou nombre converti), vide si absent.
pub fn s(v: &Value, k: &str) -> String {
    match &v[k] {
        Value::String(x) => x.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// Chaîne non vide, sinon None.
pub fn opt(v: &Value, k: &str) -> Option<String> {
    Some(s(v, k)).filter(|x| !x.is_empty())
}

/// Entier (ou chaîne numérique), 0 si absent.
pub fn n(v: &Value, k: &str) -> i64 {
    match &v[k] {
        Value::Number(x) => x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)).unwrap_or(0),
        Value::String(x) => x.trim().parse::<f64>().map(|f| f as i64).unwrap_or(0),
        Value::Bool(b) => *b as i64,
        _ => 0,
    }
}

/// Nombre flottant (ou chaîne numérique), 0 si absent.
pub fn f(v: &Value, k: &str) -> f64 {
    match &v[k] {
        Value::Number(x) => x.as_f64().unwrap_or(0.0),
        Value::String(x) => x.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Nombre flottant présent (ou chaîne numérique), sinon None.
pub fn fopt(v: &Value, k: &str) -> Option<f64> {
    match &v[k] {
        Value::Number(x) => x.as_f64(),
        Value::String(x) => x.trim().parse().ok(),
        _ => None,
    }
}

/// Entier strictement positif, sinon None.
pub fn pos(v: &Value, k: &str) -> Option<u32> {
    Some(u32_of(v, k)).filter(|x| *x > 0)
}

pub fn u32_of(v: &Value, k: &str) -> u32 {
    n(v, k).clamp(0, u32::MAX as i64) as u32
}

pub fn truthy(v: &Value, k: &str) -> bool {
    match &v[k] {
        Value::Bool(b) => *b,
        Value::Number(x) => x.as_i64().unwrap_or(0) != 0,
        Value::String(x) => matches!(x.as_str(), "1" | "true"),
        _ => false,
    }
}

/// Tableau (vide si absent ou d'un autre type).
pub fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// Encodage d'un composant d'URL (RFC 3986, caractères non réservés conservés).
pub fn enc(x: &str) -> String {
    let mut out = String::with_capacity(x.len());
    for b in x.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Texte normalisé pour comparer (multi.js `norm`) : sans accents, minuscules, espaces réduits.
pub fn norm(x: &str) -> String {
    let mut out = String::with_capacity(x.len());
    for c in x.chars().flat_map(char::to_lowercase) {
        out.push(match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'ď' => 'd',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' => 'i',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => 'o',
            'ř' => 'r',
            'ś' | 'š' | 'ş' => 's',
            'ť' | 'ţ' => 't',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            '\u{300}'..='\u{36f}' => continue,
            c if c.is_whitespace() => ' ',
            c => c,
        });
    }
    out.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Mélange de Fisher-Yates (xorshift amorcé par un UUID aléatoire : pas de dépendance `rand`).
pub fn shuffle<T>(v: &mut [T]) {
    let mut x = (uuid::Uuid::new_v4().as_u128() as u64) | 1;
    for i in (1..v.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lenient() {
        let v = json!({ "a": "12", "b": 3.7, "c": "x", "d": true, "e": [1, 2] });
        assert_eq!(n(&v, "a"), 12);
        assert_eq!(n(&v, "b"), 3);
        assert_eq!(n(&v, "zz"), 0);
        assert_eq!(s(&v, "b"), "3.7");
        assert_eq!(opt(&v, "zz"), None);
        assert!(truthy(&v, "d"));
        assert_eq!(arr(&v, "e").len(), 2);
        assert_eq!(arr(&v, "c").len(), 0);
        assert_eq!(enc("/library/metadata/12/thumb?x=1"), "%2Flibrary%2Fmetadata%2F12%2Fthumb%3Fx%3D1");
        assert_eq!(fopt(&json!({ "g": "-7.5" }), "g"), Some(-7.5));
        assert_eq!(fopt(&v, "zz"), None);
    }

    #[test]
    fn normalize_and_shuffle() {
        assert_eq!(norm("  Beyoncé   Knowles "), "beyonce knowles");
        assert_eq!(norm("Ça\tÉTÉ"), "ca ete");
        assert_eq!(norm("Cafe\u{301}"), "cafe");
        let mut v: Vec<u32> = (0..50).collect();
        shuffle(&mut v);
        let mut back = v.clone();
        back.sort();
        assert_eq!(back, (0..50).collect::<Vec<_>>());
    }
}
