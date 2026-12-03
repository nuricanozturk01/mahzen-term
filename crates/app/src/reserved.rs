//! Guard against default shortcuts that the operating system or an input method takes first.
//!
//! `reserved_keys.toml` lists those system keys. A built-in default that matches one must be listed under
//! `[[allowed]]` with a reason, so a new conflict cannot slip in silently.

use std::collections::BTreeMap;
#[cfg(test)]
use std::collections::BTreeSet;

use mahzenterm_core::command::Chord;
use serde::Deserialize;

const DATA: &str = include_str!("../reserved_keys.toml");

#[derive(Deserialize)]
struct File {
    reserved: Vec<Reserved>,
    #[cfg_attr(not(test), allow(dead_code))]
    allowed: Vec<Allowed>,
}

#[derive(Deserialize)]
struct Reserved {
    owner: String,
    keys: Vec<String>,
}

#[derive(Deserialize)]
#[cfg_attr(not(test), allow(dead_code))]
struct Allowed {
    key: String,
    reason: String,
}

/// System-reserved chords, each with the desktops that take it.
pub fn reserved() -> BTreeMap<Chord, Vec<String>> {
    let file: File = toml::from_str(DATA).expect("reserved_keys.toml is valid");
    let mut out: BTreeMap<Chord, Vec<String>> = BTreeMap::new();
    for r in file.reserved {
        for k in r.keys {
            let chord = Chord::parse(&k).expect("reserved key parses");
            out.entry(chord).or_default().push(r.owner.clone());
        }
    }
    out
}

/// The desktops or input methods that take `chord` before an application sees it (empty: nobody known).
pub fn owners_of(chord: &Chord) -> Vec<String> {
    reserved().remove(chord).unwrap_or_default()
}

/// Chords accepted despite a conflict, with their reasons.
#[cfg(test)]
pub fn allowed() -> BTreeMap<Chord, String> {
    let file: File = toml::from_str(DATA).expect("reserved_keys.toml is valid");
    file.allowed
        .into_iter()
        .map(|a| (Chord::parse(&a.key).expect("allowed key parses"), a.reason))
        .collect()
}

/// Default shortcuts (first chord of each) that collide with a system key and are not allowed.
#[cfg(test)]
pub fn unexpected_conflicts(defaults: &[(String, String)]) -> Vec<String> {
    let reserved = reserved();
    let allowed = allowed();
    let mut bad = Vec::new();
    for (id, keys) in defaults {
        let Some(first) = keys.split_whitespace().next() else {
            continue;
        };
        let Ok(chord) = Chord::parse(first) else {
            continue;
        };
        if let Some(owners) = reserved.get(&chord) {
            if !allowed.contains_key(&chord) {
                bad.push(format!("{id}: {keys} is taken by {}", owners.join(", ")));
            }
        }
    }
    bad
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::builtin_registry;
    use mahzenterm_ui_kit::Themes;

    fn defaults() -> Vec<(String, String)> {
        let r = builtin_registry(&Themes::builtin());
        r.iter()
            .flat_map(|c| {
                c.default_keys
                    .iter()
                    .map(|k| (c.id.clone(), k.clone()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn no_default_shortcut_is_silently_taken_by_the_system() {
        let bad = unexpected_conflicts(&defaults());
        assert!(
            bad.is_empty(),
            "add a reason under [[allowed]] or change the key:\n{}",
            bad.join("\n")
        );
    }

    #[test]
    fn a_new_conflicting_default_is_caught() {
        let fake = vec![
            ("x.terminal".to_owned(), "Ctrl+Alt+T".to_owned()),
            ("x.ok".to_owned(), "Ctrl+Alt+Shift+9".to_owned()),
            ("x.chord".to_owned(), "Ctrl+Alt+T Ctrl+S".to_owned()),
        ];
        let bad = unexpected_conflicts(&fake);
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert!(bad[0].contains("Cinnamon"));
    }

    #[test]
    fn a_command_whose_main_key_a_desktop_takes_has_a_free_alternative() {
        let reserved = reserved();
        let mut by_command: std::collections::BTreeMap<String, Vec<Chord>> = Default::default();
        for (id, keys) in defaults() {
            if let Some(c) = keys
                .split_whitespace()
                .next()
                .and_then(|c| Chord::parse(c).ok())
            {
                by_command.entry(id).or_default().push(c);
            }
        }
        for (id, chords) in by_command {
            if chords.iter().any(|c| reserved.contains_key(c)) {
                assert!(
                    chords.iter().any(|c| !reserved.contains_key(c)),
                    "{id}: its keys are all taken by a desktop; add a free alternative key"
                );
            }
        }
    }

    #[test]
    fn every_allowed_conflict_is_still_a_default_and_a_reserved_key() {
        let used: BTreeSet<Chord> = defaults()
            .iter()
            .filter_map(|(_, k)| {
                k.split_whitespace()
                    .next()
                    .and_then(|c| Chord::parse(c).ok())
            })
            .collect();
        let reserved = reserved();
        for (chord, reason) in allowed() {
            assert!(!reason.trim().is_empty(), "{chord} needs a reason");
            assert!(
                reserved.contains_key(&chord),
                "{chord} is allowed but not reserved: remove it"
            );
            assert!(
                used.contains(&chord),
                "{chord} is allowed but no default uses it any more: remove it"
            );
        }
    }
}
