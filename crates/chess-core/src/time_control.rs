//! Search categories, retaining the evidence instead of treating missing clocks as classical.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Classification {
    pub category: &'static str,
    pub source: &'static str,
}

pub const CATEGORIES: &[&str] = &["classical", "rapid", "blitz", "bullet", "unknown"];

/// A source tournament category is evidence independent of the event's name.
/// CBH's `normal` means its standard category, not an inferred clock duration.
pub fn classify_with_tournament(
    control: Option<&str>,
    event: &str,
    tournament: Option<&str>,
) -> Classification {
    let fallback = classify(control, event);
    if control.is_some_and(|value| !matches!(value.trim(), "" | "?")) {
        return fallback;
    }
    let category = match tournament {
        Some("normal") => {
            if fallback.category != "unknown" {
                return fallback;
            } else {
                "classical"
            }
        }
        // CBH groups bullet with blitz; preserve an explicit bullet event label.
        Some("blitz") => {
            if fallback.category == "bullet" {
                return fallback;
            } else {
                "blitz"
            }
        }
        Some("rapid") => "rapid",
        Some("corr") => "unknown",
        _ => return fallback,
    };
    Classification {
        category,
        source: "tournament",
    }
}

pub fn classify(control: Option<&str>, event: &str) -> Classification {
    if let Some(seconds) = control.and_then(estimated_seconds) {
        // FIDE rapid/blitz boundaries, plus an app-specific bullet subdivision.
        let category = if seconds < 180 {
            "bullet"
        } else if seconds <= 600 {
            "blitz"
        } else if seconds < 3600 {
            "rapid"
        } else {
            "classical"
        };
        return Classification {
            category,
            source: "time_control",
        };
    }
    // Unsupported or unlimited explicit controls must not silently become timed games.
    if control.is_some_and(|value| !matches!(value.trim(), "" | "?")) {
        return Classification {
            category: "unknown",
            source: "unknown",
        };
    }
    let lower = event.to_lowercase();
    let mut labels = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter_map(|word| {
            CATEGORIES[..4]
                .iter()
                .copied()
                .find(|category| *category == word)
        });
    if let Some(category) = labels.next()
        && labels.all(|other| other == category)
    {
        return Classification {
            category,
            source: "event",
        };
    }
    Classification {
        category: "unknown",
        source: "unknown",
    }
}

// PGN seconds, seconds+increment, moves/seconds and colon-separated periods.
// Estimate the time available for 60 moves; the last move-limited period repeats.
fn estimated_seconds(control: &str) -> Option<u64> {
    let number = |value: &str| -> Option<u64> {
        if value.is_empty() || !value.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        value.parse().ok()
    };
    let mut periods = Vec::new();
    for period in control.trim().split(':') {
        let (clock, increment) = match period.split_once('+') {
            Some((clock, increment)) => (clock, number(increment)?),
            None => (period, 0),
        };
        let (moves, seconds) = match clock.split_once('/') {
            Some((moves, seconds)) => {
                let moves = number(moves)?;
                if moves == 0 {
                    return None;
                }
                (Some(moves), number(seconds)?)
            }
            None => (None, number(clock)?),
        };
        if seconds == 0 && increment == 0 {
            return None;
        }
        periods.push((moves, seconds, increment));
    }
    if periods
        .iter()
        .take(periods.len().saturating_sub(1))
        .any(|p| p.0.is_none())
    {
        return None;
    }
    let mut remaining = 60u64;
    let mut total = 0u64;
    for (i, (moves, seconds, increment)) in periods.iter().enumerate() {
        if remaining == 0 {
            break;
        }
        let played = if i + 1 == periods.len() {
            remaining
        } else {
            (*moves)?.min(remaining)
        };
        let allocations = match moves {
            Some(moves) => played.div_ceil(*moves),
            None => 1,
        };
        total = total
            .checked_add(seconds.checked_mul(allocations)?)?
            .checked_add(increment.checked_mul(played)?)?;
        remaining -= played;
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_tournament_categories_recover_missing_clocks_without_guessing_unknowns() {
        for (event, tournament, category, source) in [
            ("Candidates", Some("normal"), "classical", "tournament"),
            ("Titled Tuesday", Some("blitz"), "blitz", "tournament"),
            ("World Cup playoff", Some("rapid"), "rapid", "tournament"),
            (
                "Cup rapid playoff blitz",
                Some("blitz"),
                "blitz",
                "tournament",
            ),
            ("Bullet cup", Some("blitz"), "bullet", "event"),
            ("Rapid cup", Some("normal"), "rapid", "event"),
            ("Mail championship", Some("corr"), "unknown", "tournament"),
            ("Candidates", None, "unknown", "unknown"),
        ] {
            assert_eq!(
                classify_with_tournament(None, event, tournament),
                Classification { category, source }
            );
        }
        assert_eq!(
            classify_with_tournament(Some("300"), "Cup", Some("normal")).category,
            "blitz"
        );
        assert_eq!(
            classify_with_tournament(Some("-"), "Cup", Some("normal")).category,
            "unknown"
        );
    }

    #[test]
    fn exact_clocks_increments_and_boundaries() {
        for (control, category) in [
            ("60", "bullet"),
            ("120", "bullet"),
            ("120+1", "blitz"),
            ("180", "blitz"),
            ("300+5", "blitz"),
            ("600", "blitz"),
            ("600+1", "rapid"),
            ("601", "rapid"),
            ("3599", "rapid"),
            ("3600", "classical"),
            ("1800+30", "classical"),
            ("0+1", "bullet"),
            ("40/7200:3600", "classical"),
            ("40/1200:600", "rapid"),
            ("20/180", "blitz"),
            ("40/900+5:300+5", "rapid"),
        ] {
            assert_eq!(
                classify(Some(control), "Blitz cup"),
                Classification {
                    category,
                    source: "time_control"
                },
                "{control}"
            );
        }
    }

    #[test]
    fn missing_ambiguous_or_unsupported_controls_are_not_assumed_classical() {
        for control in [
            "-",
            "*180",
            "garbage",
            "0",
            "0/300",
            "300+",
            "300+2+3",
            "300:300",
            "300+5d",
            "18446744073709551615+1",
        ] {
            assert_eq!(
                classify(Some(control), "Classical cup").category,
                "unknown",
                "{control}"
            );
        }
        for event in [
            "World Championship",
            "Rapid & Blitz",
            "Bulletproof tournament",
            "",
        ] {
            assert_eq!(classify(None, event).category, "unknown");
        }
        for (event, category) in [
            ("Wch Rapid (Women)", "rapid"),
            ("EU-ch BLITZ", "blitz"),
            ("Chess.com Bullet op1", "bullet"),
            ("Classical cup", "classical"),
        ] {
            assert_eq!(
                classify(Some("?"), event),
                Classification {
                    category,
                    source: "event"
                }
            );
        }
    }
}
