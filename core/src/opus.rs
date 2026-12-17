//! Opus sans perte pour l'iPhone : AVPlayer ne lit pas l'Ogg Opus (`.opus`, `.ogg`), mais il lit
//! l'Opus rangé dans un fichier CAF d'Apple. On recopie les paquets Opus tels quels d'un conteneur
//! à l'autre, sans les décoder ni les réencoder : c'est exactement le même son.
//!
//! Ogg (RFC 3533, RFC 7845) : pages « OggS » ; paquets découpés en segments de 255 octets au plus.
//! Le 1er paquet est l'en-tête OpusHead (canaux, pré-saut), le 2e les étiquettes, puis l'audio.
//! CAF : chunks `desc` (format), `pakt` (taille et durée de chaque paquet, pré-saut, fin) et `data`.

use crate::error::{CoreError, Result};

/// Fréquence d'Opus : toujours 48 kHz au décodage, quelle que soit celle de la source.
const RATE: u32 = 48_000;

/// Convertit le fichier Ogg Opus `src` en CAF Opus écrit à `dst`.
#[uniffi::export]
pub fn ogg_opus_to_caf(src: String, dst: String) -> Result<()> {
    let data = std::fs::read(&src).map_err(|e| CoreError::msg(format!("Fichier Opus illisible : {e}")))?;
    let caf = remux(&data).map_err(CoreError::msg)?;
    let tmp = format!("{dst}.part");
    std::fs::write(&tmp, caf).map_err(|e| CoreError::msg(format!("Écriture impossible : {e}")))?;
    std::fs::rename(&tmp, &dst).map_err(|e| CoreError::msg(format!("Écriture impossible : {e}")))
}

/// Vrai si ces octets commencent comme un fichier Ogg.
pub fn is_ogg(data: &[u8]) -> bool {
    data.starts_with(b"OggS")
}

struct Ogg {
    packets: Vec<Vec<u8>>,
    /// Position (en échantillons à 48 kHz, pré-saut compris) de la dernière page du flux.
    last_granule: i64,
}

/// Paquets du premier flux logique (on ignore les flux chaînés ou multiplexés).
fn demux(data: &[u8]) -> Result<Ogg, String> {
    let mut packets = Vec::new();
    let mut partial: Vec<u8> = Vec::new();
    let mut serial = None;
    let mut last_granule = -1;
    let mut i = 0;
    while i + 27 <= data.len() {
        if &data[i..i + 4] != b"OggS" {
            return Err("Fichier Ogg abîmé.".into());
        }
        let flags = data[i + 5];
        let granule = i64::from_le_bytes(data[i + 6..i + 14].try_into().unwrap());
        let sn = u32::from_le_bytes(data[i + 14..i + 18].try_into().unwrap());
        let nseg = data[i + 26] as usize;
        let lacing = data.get(i + 27..i + 27 + nseg).ok_or("Fichier Ogg tronqué.")?;
        let body_len: usize = lacing.iter().map(|&x| x as usize).sum();
        let start = i + 27 + nseg;
        let body = data.get(start..start + body_len).ok_or("Fichier Ogg tronqué.")?;
        i = start + body_len;
        match serial {
            None => serial = Some(sn),
            Some(s) if s != sn => continue,
            _ => {}
        }
        // Page de suite sans début de paquet connu : on ignore le morceau orphelin.
        if flags & 1 == 0 {
            partial.clear();
        }
        let mut o = 0;
        for &l in lacing {
            partial.extend_from_slice(&body[o..o + l as usize]);
            o += l as usize;
            if l < 255 {
                packets.push(std::mem::take(&mut partial));
            }
        }
        if granule >= 0 {
            last_granule = granule;
        }
        if flags & 4 != 0 {
            break;
        }
    }
    Ok(Ogg { packets, last_granule })
}

/// Nombre d'échantillons (48 kHz) d'un paquet Opus, d'après son octet TOC (RFC 6716 §3.1).
fn samples(p: &[u8]) -> Option<u32> {
    let toc = *p.first()?;
    let config = toc >> 3;
    let size = match config {
        0..=11 => [480, 960, 1920, 2880][(config % 4) as usize],
        12..=15 => [480, 960][(config % 2) as usize],
        _ => [120, 240, 480, 960][(config % 4) as usize],
    };
    let frames = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => (*p.get(1)? & 0x3f) as u32,
    };
    Some(size * frames)
}

/// Entier à longueur variable du chunk `pakt` : 7 bits par octet, poids forts d'abord.
fn varint(out: &mut Vec<u8>, mut v: u64) {
    let mut tmp = [0u8; 10];
    let mut n = 0;
    loop {
        tmp[n] = (v & 0x7f) as u8;
        v >>= 7;
        n += 1;
        if v == 0 {
            break;
        }
    }
    for k in (0..n).rev() {
        out.push(tmp[k] | if k > 0 { 0x80 } else { 0 });
    }
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(kind);
    out.extend_from_slice(&(body.len() as i64).to_be_bytes());
    out.extend_from_slice(body);
}

/// Ogg Opus → CAF Opus, en mémoire.
pub fn remux(data: &[u8]) -> Result<Vec<u8>, String> {
    if !is_ogg(data) {
        return Err("Ce fichier n'est pas un Ogg Opus.".into());
    }
    let ogg = demux(data)?;
    let mut it = ogg.packets.into_iter();
    let head = it.next().ok_or("Fichier Opus vide.")?;
    if head.len() < 19 || &head[..8] != b"OpusHead" {
        return Err("Ce fichier Ogg ne contient pas d'Opus.".into());
    }
    let channels = head[9] as u32;
    let pre_skip = u16::from_le_bytes([head[10], head[11]]) as u32;
    // Famille 0 (mono ou stéréo) seulement ; au-delà, l'ordre des canaux demande une table.
    if head[18] != 0 || !(1..=2).contains(&channels) {
        return Err("Opus multicanal non pris en charge.".into());
    }
    let audio: Vec<Vec<u8>> = it.skip(1).filter(|p| !p.is_empty()).collect();
    if audio.is_empty() {
        return Err("Fichier Opus sans audio.".into());
    }
    let sizes: Vec<u32> = audio.iter().map(|p| samples(p).ok_or_else(|| "Paquet Opus invalide.".to_string())).collect::<Result<_, _>>()?;
    let total: u64 = sizes.iter().map(|&s| s as u64).sum();
    // Durée constante (cas courant, 20 ms) : déclarée une fois ; sinon donnée paquet par paquet.
    let fixed = if sizes.iter().all(|&s| s == sizes[0]) { sizes[0] } else { 0 };
    // Échantillons utiles : position finale moins le pré-saut ; le reste, en fin, est du remplissage.
    let valid = if ogg.last_granule > pre_skip as i64 {
        (ogg.last_granule as u64 - pre_skip as u64).min(total.saturating_sub(pre_skip as u64))
    } else {
        total.saturating_sub(pre_skip as u64)
    };
    let remainder = total - pre_skip as u64 - valid;

    let mut out = Vec::with_capacity(data.len() + audio.len() * 3 + 256);
    out.extend_from_slice(b"caff");
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());

    let mut desc = Vec::with_capacity(32);
    desc.extend_from_slice(&(RATE as f64).to_be_bytes());
    desc.extend_from_slice(b"opus");
    desc.extend_from_slice(&0u32.to_be_bytes()); // drapeaux
    desc.extend_from_slice(&0u32.to_be_bytes()); // octets par paquet : variable
    desc.extend_from_slice(&fixed.to_be_bytes()); // échantillons par paquet (0 : variable)
    desc.extend_from_slice(&channels.to_be_bytes());
    desc.extend_from_slice(&0u32.to_be_bytes()); // bits par canal : sans objet
    chunk(&mut out, b"desc", &desc);

    let mut pakt = Vec::with_capacity(24 + audio.len() * 3);
    pakt.extend_from_slice(&(audio.len() as i64).to_be_bytes());
    pakt.extend_from_slice(&(valid as i64).to_be_bytes());
    pakt.extend_from_slice(&(pre_skip as i32).to_be_bytes());
    pakt.extend_from_slice(&(remainder as i32).to_be_bytes());
    for (p, &s) in audio.iter().zip(&sizes) {
        varint(&mut pakt, p.len() as u64);
        if fixed == 0 {
            varint(&mut pakt, s as u64);
        }
    }
    chunk(&mut out, b"pakt", &pakt);

    let bytes: usize = audio.iter().map(Vec::len).sum();
    out.extend_from_slice(b"data");
    out.extend_from_slice(&((bytes + 4) as i64).to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // compteur d'éditions
    for p in &audio {
        out.extend_from_slice(p);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Page Ogg minimale (somme de contrôle laissée à zéro : on ne la vérifie pas).
    fn page(packets: &[&[u8]], granule: i64, flags: u8) -> Vec<u8> {
        let mut lacing = Vec::new();
        let mut body = Vec::new();
        for p in packets {
            let mut n = p.len();
            while n >= 255 {
                lacing.push(255);
                n -= 255;
            }
            lacing.push(n as u8);
            body.extend_from_slice(p);
        }
        let mut v = b"OggS".to_vec();
        v.extend_from_slice(&[0, flags]);
        v.extend_from_slice(&granule.to_le_bytes());
        v.extend_from_slice(&7u32.to_le_bytes());
        v.extend_from_slice(&[0; 8]);
        v.push(lacing.len() as u8);
        v.extend(lacing);
        v.extend(body);
        v
    }

    fn head(channels: u8, pre_skip: u16) -> Vec<u8> {
        let mut h = b"OpusHead".to_vec();
        h.extend_from_slice(&[1, channels]);
        h.extend_from_slice(&pre_skip.to_le_bytes());
        h.extend_from_slice(&48000u32.to_le_bytes());
        h.extend_from_slice(&[0, 0, 0]);
        h
    }

    #[test]
    fn toc() {
        assert_eq!(samples(&[0xfc]), Some(960)); // CELT 20 ms, 1 trame
        assert_eq!(samples(&[0x09]), Some(1920)); // SILK 20 ms, 2 trames
        assert_eq!(samples(&[0x83, 3]), Some(360)); // CELT 2,5 ms × 3
        let mut v = Vec::new();
        varint(&mut v, 300);
        assert_eq!(v, [0x82, 0x2c]);
    }

    #[test]
    fn remux_ogg() {
        let big = vec![0xfc; 600]; // paquet sur plusieurs segments (255 + 255 + 90)
        let small = [0xfc, 1, 2];
        let mut f = page(&[&head(2, 312)], 0, 2);
        f.extend(page(&[b"OpusTags\0\0\0\0\0\0\0\0"], 0, 0));
        f.extend(page(&[&big, &small], 312 + 1500, 4));
        let caf = remux(&f).unwrap();
        assert_eq!(&caf[..8], b"caff\0\x01\0\0");
        // desc : 48 kHz, opus, 960 échantillons par paquet, 2 canaux.
        assert_eq!(&caf[8..12], b"desc");
        assert_eq!(&caf[20..28], &48000f64.to_be_bytes());
        assert_eq!(&caf[28..32], b"opus");
        assert_eq!(&caf[40..44], &960u32.to_be_bytes());
        assert_eq!(&caf[44..48], &2u32.to_be_bytes());
        // pakt : 2 paquets, 1500 utiles, 312 de pré-saut, 108 de remplissage ; tailles 600 et 3.
        assert_eq!(&caf[52..56], b"pakt");
        let p = &caf[64..];
        assert_eq!(&p[..8], &2i64.to_be_bytes());
        assert_eq!(&p[8..16], &1500i64.to_be_bytes());
        assert_eq!(&p[16..20], &312i32.to_be_bytes());
        assert_eq!(&p[20..24], &108i32.to_be_bytes());
        assert_eq!(&p[24..27], &[0x84, 0x58, 3]);
        // data : compteur d'éditions puis les paquets tels quels.
        let d = &p[27..];
        assert_eq!(&d[..4], b"data");
        assert_eq!(&d[4..12], &(4 + 603i64).to_be_bytes());
        assert_eq!(&d[16..616], &big[..]);
        assert_eq!(&d[616..], &small);
    }

    /// Conversion d'un vrai fichier : OPUS_IN=entree.opus OPUS_OUT=sortie.caf cargo test -- --ignored
    #[test]
    #[ignore]
    fn fichier() {
        let (i, o) = (std::env::var("OPUS_IN").unwrap(), std::env::var("OPUS_OUT").unwrap());
        ogg_opus_to_caf(i, o).unwrap();
    }

    #[test]
    fn refuse() {
        assert!(remux(b"ID3 pas du tout").is_err());
        let f = page(&[&head(6, 0)], 0, 6);
        assert!(remux(&f).is_err());
    }
}
