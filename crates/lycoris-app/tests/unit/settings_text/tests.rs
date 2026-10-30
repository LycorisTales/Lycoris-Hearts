use super::{SOURCE, parse};
use std::collections::BTreeSet;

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
