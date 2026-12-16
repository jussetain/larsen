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
    }
}
