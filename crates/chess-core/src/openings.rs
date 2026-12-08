//! Embedded opening reference lookup (ECO + name by normalized position FEN)
//! and opening family normalization shared across Games, Explorer, and Insights.

use std::{collections::HashMap, sync::OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpeningRef {
    pub eco: &'static str,
    pub name: &'static str,
}

fn table() -> &'static HashMap<&'static str, OpeningRef> {
    static TABLE: OnceLock<HashMap<&'static str, OpeningRef>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut map = HashMap::new();
        for line in include_str!("openings.tsv").lines() {
            let mut parts = line.splitn(3, '\t');
            if let (Some(fen), Some(eco), Some(name)) = (parts.next(), parts.next(), parts.next())
                && !fen.is_empty()
                && !name.is_empty()
            {
                map.insert(fen, OpeningRef { eco, name });
            }
        }
        map
    })
}

/// Looks up a curated opening name/ECO from a full or 4-field FEN string.
pub fn lookup(fen: &str) -> Option<OpeningRef> {
    let mut fields = fen.split_whitespace();
    let short = format!(
        "{} {} {} {}",
        fields.next()?,
        fields.next()?,
        fields.next()?,
        fields.next()?
    );
    table().get(short.as_str()).copied()
}

fn eco_table() -> &'static HashMap<&'static str, &'static str> {
    static ECO_TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    ECO_TABLE.get_or_init(|| {
        let mut map: HashMap<&'static str, &'static str> = HashMap::new();
        for line in include_str!("openings.tsv").lines() {
            let mut parts = line.splitn(3, '\t');
            if let (Some(_), Some(eco), Some(name)) = (parts.next(), parts.next(), parts.next())
                && !eco.is_empty()
                && !name.is_empty()
            {
                map.entry(eco)
                    .and_modify(|cur| {
                        if name.len() < cur.len() || (name.len() == cur.len() && name < *cur) {
                            *cur = name;
                        }
                    })
                    .or_insert(name);
            }
        }
        map
    })
}

/// Returns a canonical opening name for a 3-character ECO code (e.g. `"C50"` -> `"Italian Game"`).
pub fn name_for_eco(eco: &str) -> Option<&'static str> {
    let clean = eco.trim();
    if clean.is_empty() {
        return None;
    }
    let upper = clean.to_ascii_uppercase();
    eco_table().get(upper.as_str()).copied()
}

/// Returns a normalized comparison key for an opening label (ASCII-folded for
/// common chess diacritics, lowercase, punctuation collapsed, `defence`/`defense` unified).
pub fn normalize_key(name: &str) -> String {
    let mut raw = String::with_capacity(name.len());
    for ch in name.chars() {
        let folded = match ch {
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'Á' | 'À' | 'Â' | 'Ä' => 'a',
            'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'Ó' | 'Ò' | 'Ô' | 'Ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => 'u',
            'ñ' | 'Ñ' => 'n',
            'č' | 'ć' | 'ç' | 'Č' | 'Ć' | 'Ç' => 'c',
            'š' | 'Š' => 's',
            'ž' | 'Ž' => 'z',
            '\'' | '’' => continue,
            '-' | '–' | '—' => ' ',
            other => other,
        };
        for lower in folded.to_lowercase() {
            raw.push(lower);
        }
    }
    raw.split_whitespace()
        .map(|word| if word == "defence" { "defense" } else { word })
        .collect::<Vec<_>>()
        .join(" ")
}

const ALIASES: &[(&str, &str)] = &[
    ("ruy lopez", "Ruy Lopez"),
    ("ruy lopez opening", "Ruy Lopez"),
    ("spanish", "Ruy Lopez"),
    ("spanish opening", "Ruy Lopez"),
    ("spanish game", "Ruy Lopez"),
    ("caro kann", "Caro-Kann Defence"),
    ("caro kann defense", "Caro-Kann Defence"),
    ("italian game", "Italian Game"),
    ("giuoco piano", "Italian Game"),
    ("giuoco piano game", "Italian Game"),
    ("giucco piano", "Italian Game"),
    ("giuoco pianissimo", "Italian Game"),
    ("two knights defense", "Italian Game"),
    ("petrov defense", "Petrov Defence"),
    ("petrovs defense", "Petrov Defence"),
    ("russian defense", "Petrov Defence"),
    ("philidor defense", "Philidor Defence"),
    ("philidors defense", "Philidor Defence"),
    ("pirc defense", "Pirc Defence"),
    ("pirc robatsch defense", "Pirc Defence"),
    ("reti opening", "Reti Opening"),
    ("reti", "Reti Opening"),
    ("catalan opening", "Catalan Opening"),
    ("catalan system", "Catalan Opening"),
    ("benko gambit", "Benko Gambit"),
    ("volga gambit", "Benko Gambit"),
    ("nimzo indian defense", "Nimzo-Indian Defence"),
    ("bogo indian defense", "Bogo-Indian Defence"),
    ("kings indian defense", "King's Indian Defence"),
    ("queens indian defense", "Queen's Indian Defence"),
    ("queens gambit", "Queen's Gambit"),
    ("kings gambit", "King's Gambit"),
    ("kings pawn opening", "King's Pawn Opening"),
    ("queens pawn opening", "Queen's Pawn Opening"),
    ("alekhines defense", "Alekhine's Defence"),
    ("centre game", "Centre Game"),
    ("center game", "Centre Game"),
    ("centre gambit", "Centre Game"),
];

const HEAD_WORDS: &[&str] = &[
    "defence", "defense", "opening", "game", "gambit", "attack", "system",
];

fn trim_to_base(clean: &str) -> &str {
    let mut end = clean.len();
    for sep in ["·", ":", " – ", " — ", ","] {
        if let Some(pos) = clean.find(sep) {
            end = end.min(pos);
        }
    }
    let slice = clean[..end].trim();
    // Stop before inline move numbers like "1.e4" or "...4"
    let bytes = slice.as_bytes();
    for (idx, _) in slice.char_indices() {
        if idx > 0 && bytes[idx - 1] == b' ' {
            let rest = &slice[idx..];
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            if digits > 0 && rest.as_bytes().get(digits) == Some(&b'.') {
                return slice[..idx].trim();
            }
        }
        if slice[idx..].starts_with("..") {
            let after = slice[idx..].trim_start_matches('.');
            if after.bytes().next().is_some_and(|b| b.is_ascii_digit()) {
                return slice[..idx].trim();
            }
        }
    }
    slice
}

/// Groups an opening variation string into its major opening family while
/// keeping unknown names intact.
pub fn family(name: &str) -> String {
    let clean = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return "Unclassified opening".into();
    }
    let lowered = normalize_key(&clean);
    if lowered == "ruy lopez" || lowered.starts_with("ruy lopez ") {
        return "Ruy Lopez".into();
    }
    if lowered == "unclassified" || lowered == "unclassified opening" {
        return "Unclassified opening".into();
    }
    let base = trim_to_base(&clean);
    let words: Vec<&str> = base.split_whitespace().collect();
    let root = if let Some(pos) = words.iter().position(|w| {
        let lower = w.to_ascii_lowercase();
        HEAD_WORDS.contains(&lower.as_str())
    }) {
        words[..=pos].join(" ")
    } else {
        base.to_string()
    };
    let root_key = normalize_key(&root);
    if root_key == "sicilian"
        || root_key == "sicilian defense"
        || root_key.ends_with(" sicilian")
        || root_key.ends_with(" sicilian defense")
    {
        return "Sicilian Defence".into();
    }
    if let Some((_, canonical)) = ALIASES.iter().find(|(k, _)| *k == root_key) {
        return (*canonical).into();
    }
    root.split_whitespace()
        .map(|w| {
            if w.eq_ignore_ascii_case("defense") {
                "Defence"
            } else {
                w
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_matches_full_and_short_fens() {
        let full = "r1bqk1nr/pppp1ppp/2n5/1Bb1p3/4P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 4 4";
        let found = lookup(full).expect("Ruy Lopez Classical should be present");
        assert_eq!(found.eco, "C64");
        assert!(found.name.contains("Ruy Lopez"));
        assert!(lookup("invalid fen").is_none());
    }

    #[test]
    fn family_normalizes_aliases_variations_and_diacritics() {
        assert_eq!(family("Ruy Lopez: Berlin Defense 4.O-O"), "Ruy Lopez");
        assert_eq!(family("Spanish Opening: Morphy Defense"), "Ruy Lopez");
        assert_eq!(family("Sicilian Defense · Najdorf"), "Sicilian Defence");
        assert_eq!(family("Giuoco Pianissimo: Main Line"), "Italian Game");
        assert_eq!(family("Réti Opening: King's Indian Attack"), "Reti Opening");
        assert_eq!(family("Caro-Kann Defense: Advance"), "Caro-Kann Defence");
        assert_eq!(family("French Defense: Winawer"), "French Defence");
        assert_eq!(family("   "), "Unclassified opening");
    }

    #[test]
    fn name_for_eco_resolves_canonical_names() {
        assert_eq!(name_for_eco("C50"), Some("Giucco Piano"));
        assert!(name_for_eco("b12").is_some_and(|n| n.contains("Caro-Kann")));
        assert!(name_for_eco("C41").is_some_and(|n| n.contains("Philidor")));
        assert!(name_for_eco("").is_none());
        assert!(name_for_eco("ZZZ").is_none());
    }
}
