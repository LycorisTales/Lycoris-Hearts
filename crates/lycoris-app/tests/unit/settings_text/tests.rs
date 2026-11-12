use super::{SOURCE, has_key, lookup, parse, screen_text};
use crate::settings_screens::ScreenText;
use std::collections::{BTreeSet, HashMap};

/// String literals outside comments, char literals and lifetimes.
fn literals(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = source.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '/' if chars.peek() == Some(&'/') => {
                for next in chars.by_ref() {
                    if next == '\n' {
                        break;
                    }
                }
            }
            '\'' => {
                // 'x' and '\x' are chars; anything else is a lifetime.
                let mut probe = chars.clone();
                let first = probe.next();
                let close = if first == Some('\\') {
                    probe.next();
                    probe.next()
                } else {
                    probe.next()
                };
                if close == Some('\'') {
                    chars = probe;
                }
            }
            '"' => {
                let mut text = String::new();
                while let Some(next) = chars.next() {
                    match next {
                        '\\' => {
                            chars.next();
                        }
                        '"' => break,
                        other => text.push(other),
                    }
                }
                out.push(text);
            }
            _ => {}
        }
    }
    out
}

#[test]
fn every_settings_text_key_is_in_the_file_and_used() {
    let table = parse(SOURCE).expect("settings_text.toml parses");
    let sections: BTreeSet<&str> = table
        .keys()
        .filter_map(|key| key.split_once('.').map(|(section, _)| section))
        .collect();
    let mut used = BTreeSet::new();
    for source in [
        include_str!("../../../src/settings_screens.rs"),
        include_str!("../../../src/native_settings.rs"),
        include_str!("../../../src/settings_draw.rs"),
    ] {
        for literal in literals(source) {
            if !literal.contains(' ')
                && literal
                    .split_once('.')
                    .is_some_and(|(section, _)| sections.contains(section))
            {
                used.insert(literal);
            }
        }
    }
    let missing: Vec<_> = used
        .iter()
        .filter(|key| !table.contains_key(*key))
        .collect();
    assert!(
        missing.is_empty(),
        "keys missing from settings_text.toml: {missing:?}"
    );
    // A row's description is `<row>_help`, built from the row's key.
    let unused: Vec<_> = table
        .keys()
        .filter(|key| {
            !used.contains(*key)
                && !key
                    .strip_suffix("_help")
                    .is_some_and(|row| used.contains(row))
        })
        .collect();
    assert!(
        unused.is_empty(),
        "unused settings_text.toml keys: {unused:?}"
    );
    for (key, text) in &table {
        if let Some(packet) = text.strip_prefix('@') {
            assert!(
                packet.parse::<u16>().is_ok_and(|packet| packet <= 33),
                "{key} names message data 9 packet {packet}, which has 0..=33"
            );
        }
    }
}

fn map(entries: &[(&str, &str)]) -> HashMap<String, String> {
    entries
        .iter()
        .map(|(key, text)| ((*key).to_owned(), (*text).to_owned()))
        .collect()
}

#[test]
fn a_mod_override_wins_its_keys_and_the_table_answers_the_rest() {
    let base = map(&[("audio.volume", "Volume"), ("audio.title", "@3")]);
    let overrides = map(&[("audio.title", "Sound"), ("audio.volume_help", "@5")]);
    assert_eq!(lookup(&base, None, "audio.volume"), Some("Volume"));
    assert_eq!(lookup(&base, None, "audio.title"), Some("@3"));
    assert_eq!(lookup(&base, None, "audio.volume_help"), None);
    assert_eq!(
        lookup(&base, Some(&overrides), "audio.volume"),
        Some("Volume")
    );
    assert_eq!(
        lookup(&base, Some(&overrides), "audio.title"),
        Some("Sound")
    );
    assert_eq!(
        lookup(&base, Some(&overrides), "audio.volume_help"),
        Some("@5")
    );
    assert_eq!(lookup(&base, Some(&overrides), "audio.missing"), None);
    // An override's "@N" still names a packet; a missing key reads as before.
    assert_eq!(
        screen_text(
            "audio.volume_help",
            lookup(&base, Some(&overrides), "audio.volume_help")
        ),
        ScreenText::Packet(5)
    );
    assert_eq!(
        screen_text(
            "audio.title",
            lookup(&base, Some(&overrides), "audio.title")
        ),
        ScreenText::Plain("Sound".to_owned())
    );
    assert_eq!(
        screen_text("audio.missing_help", None),
        ScreenText::Plain(String::new())
    );
    assert_eq!(
        screen_text("audio.missing", None),
        ScreenText::Plain("audio.missing".to_owned())
    );
}

#[test]
fn has_key_answers_for_the_compiled_in_table() {
    let table = parse(SOURCE).expect("settings_text.toml parses");
    let key = table.keys().next().expect("settings_text.toml has keys");
    assert!(has_key(key));
    assert!(!has_key("no_such_section.no_such_key"));
}
