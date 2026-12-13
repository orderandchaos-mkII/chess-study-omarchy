//! Embedded opening reference lookup (ECO + name by normalized position FEN)
//! and opening family normalization shared across Games, Explorer, and Insights.

use std::{collections::HashMap, sync::OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpeningRef {
    pub eco: &'static str,
    pub name: &'static str,
}

/// Curated opening family / major variation with inclusive ECO range for quick filtering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpeningFamily {
    pub name: &'static str,
    pub eco_from: &'static str,
    pub eco_to: &'static str,
    pub aliases: &'static str,
}

pub const OPENING_FAMILIES: &[OpeningFamily] = &[
    OpeningFamily {
        name: "Sicilian Defence",
        eco_from: "B20",
        eco_to: "B99",
        aliases: "sicilian",
    },
    OpeningFamily {
        name: "Sicilian · Najdorf",
        eco_from: "B90",
        eco_to: "B99",
        aliases: "sicilian najdorf",
    },
    OpeningFamily {
        name: "Sicilian · Dragon",
        eco_from: "B70",
        eco_to: "B79",
        aliases: "sicilian dragon",
    },
    OpeningFamily {
        name: "Sicilian · Scheveningen",
        eco_from: "B80",
        eco_to: "B89",
        aliases: "sicilian scheveningen",
    },
    OpeningFamily {
        name: "Sicilian · Classical",
        eco_from: "B56",
        eco_to: "B69",
        aliases: "sicilian classical richter rauzer",
    },
    OpeningFamily {
        name: "Sicilian · Sveshnikov",
        eco_from: "B33",
        eco_to: "B33",
        aliases: "sicilian sveshnikov lasker pelikan",
    },
    OpeningFamily {
        name: "Sicilian · Kan / Taimanov",
        eco_from: "B40",
        eco_to: "B49",
        aliases: "sicilian kan taimanov paulsen",
    },
    OpeningFamily {
        name: "Sicilian · Alapin / Closed",
        eco_from: "B22",
        eco_to: "B26",
        aliases: "sicilian alapin closed",
    },
    OpeningFamily {
        name: "French Defence",
        eco_from: "C00",
        eco_to: "C19",
        aliases: "french winawer classical tarrasch advance",
    },
    OpeningFamily {
        name: "Caro-Kann Defence",
        eco_from: "B10",
        eco_to: "B19",
        aliases: "caro kann carokann",
    },
    OpeningFamily {
        name: "Ruy Lopez (Spanish)",
        eco_from: "C60",
        eco_to: "C99",
        aliases: "ruy lopez spanish berlin morphy marshall",
    },
    OpeningFamily {
        name: "Italian Game",
        eco_from: "C50",
        eco_to: "C59",
        aliases: "italian giuoco piano two knights evans",
    },
    OpeningFamily {
        name: "Scotch Game",
        eco_from: "C44",
        eco_to: "C45",
        aliases: "scotch",
    },
    OpeningFamily {
        name: "Petrov Defence",
        eco_from: "C42",
        eco_to: "C43",
        aliases: "petrov petroff russian",
    },
    OpeningFamily {
        name: "Philidor Defence",
        eco_from: "C41",
        eco_to: "C41",
        aliases: "philidor",
    },
    OpeningFamily {
        name: "Vienna Game",
        eco_from: "C25",
        eco_to: "C29",
        aliases: "vienna",
    },
    OpeningFamily {
        name: "King's Gambit",
        eco_from: "C30",
        eco_to: "C39",
        aliases: "kings gambit",
    },
    OpeningFamily {
        name: "Scandinavian Defence",
        eco_from: "B01",
        eco_to: "B01",
        aliases: "scandinavian center counter",
    },
    OpeningFamily {
        name: "Alekhine's Defence",
        eco_from: "B02",
        eco_to: "B05",
        aliases: "alekhine",
    },
    OpeningFamily {
        name: "Pirc / Modern Defence",
        eco_from: "B06",
        eco_to: "B09",
        aliases: "pirc modern robatsch",
    },
    OpeningFamily {
        name: "Queen's Gambit Declined",
        eco_from: "D30",
        eco_to: "D69",
        aliases: "queens gambit declined qgd tarrasch ragozin",
    },
    OpeningFamily {
        name: "Queen's Gambit Accepted",
        eco_from: "D20",
        eco_to: "D29",
        aliases: "queens gambit accepted qga",
    },
    OpeningFamily {
        name: "Slav / Semi-Slav",
        eco_from: "D10",
        eco_to: "D19",
        aliases: "slav semi slav meran",
    },
    OpeningFamily {
        name: "Queen's Pawn / London",
        eco_from: "D00",
        eco_to: "D05",
        aliases: "london colle trompowsky queens pawn",
    },
    OpeningFamily {
        name: "Catalan Opening",
        eco_from: "E01",
        eco_to: "E09",
        aliases: "catalan",
    },
    OpeningFamily {
        name: "Nimzo-Indian Defence",
        eco_from: "E20",
        eco_to: "E59",
        aliases: "nimzo indian nimzoindian",
    },
    OpeningFamily {
        name: "Queen's Indian Defence",
        eco_from: "E12",
        eco_to: "E19",
        aliases: "queens indian qid",
    },
    OpeningFamily {
        name: "Bogo-Indian Defence",
        eco_from: "E11",
        eco_to: "E11",
        aliases: "bogo indian",
    },
    OpeningFamily {
        name: "King's Indian Defence",
        eco_from: "E60",
        eco_to: "E99",
        aliases: "kings indian kid mar del plata samisch",
    },
    OpeningFamily {
        name: "Grünfeld Defence",
        eco_from: "D70",
        eco_to: "D99",
        aliases: "grunfeld gruenfeld",
    },
    OpeningFamily {
        name: "Benoni / Benko",
        eco_from: "A56",
        eco_to: "A79",
        aliases: "benoni benko volga",
    },
    OpeningFamily {
        name: "Dutch Defence",
        eco_from: "A80",
        eco_to: "A99",
        aliases: "dutch leningrad stonewall",
    },
    OpeningFamily {
        name: "English Opening",
        eco_from: "A10",
        eco_to: "A39",
        aliases: "english symmetrical reversed sicilian",
    },
    OpeningFamily {
        name: "Reti / Flank Opening",
        eco_from: "A04",
        eco_to: "A09",
        aliases: "reti flank kings indian attack",
    },
];

/// Returns inclusive `(eco_from, eco_to)` ranges from `OPENING_FAMILIES` matching a free-text query.
pub fn eco_ranges_matching_query(query: &str) -> Vec<(&'static str, &'static str)> {
    let needle = normalize_key(query);
    if needle.len() < 2 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for fam in OPENING_FAMILIES {
        let name_key = normalize_key(fam.name);
        if name_key.contains(&needle) || fam.aliases.contains(&needle) {
            let pair = (fam.eco_from, fam.eco_to);
            if !out.contains(&pair) {
                out.push(pair);
            }
        }
    }
    out
}

/// Returns individual ECO codes from the embedded `openings.tsv` reference matching a free-text query.
pub fn ecos_matching_query(query: &str) -> Vec<&'static str> {
    let needle = normalize_key(query);
    if needle.len() < 2 {
        return Vec::new();
    }
    let mut out: Vec<&'static str> = Vec::new();
    for entry in table().values() {
        let name_key = normalize_key(entry.name);
        if name_key.contains(&needle) && !out.contains(&entry.eco) {
            out.push(entry.eco);
        }
    }
    out.sort_unstable();
    out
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

    #[test]
    fn opening_query_matches_eco_ranges_and_individual_codes() {
        let najdorf = eco_ranges_matching_query("Najdorf");
        assert!(najdorf.contains(&("B90", "B99")));
        let caro = eco_ranges_matching_query("caro-kann");
        assert!(caro.contains(&("B10", "B19")));
        let spanish = eco_ranges_matching_query("Spanish");
        assert!(spanish.contains(&("C60", "C99")));
        let evans = ecos_matching_query("Evans Gambit");
        assert!(evans.contains(&"C51"));
    }
}
