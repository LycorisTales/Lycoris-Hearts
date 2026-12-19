use super::{SOURCE, lookup, parse, screen_text};
use crate::settings_screens::ScreenText;
use std::collections::{BTreeSet, HashMap};

#[test]
fn japanese_covers_all_custom_keys_and_preserves_packets_and_variables() {
    let english = parse(SOURCE).unwrap();
    let japanese = parse(super::JAPANESE).unwrap();
    let variables = |text: &str| {
        let mut names: Vec<_> = text
            .split('{')
            .skip(1)
            .map(|part| part.split_once('}').unwrap().0.to_owned())
            .collect();
        names.sort();
        names
    };
    for (key, original) in &english {
        if original.starts_with('@') {
            assert!(
                !japanese.contains_key(key),
                "{key} should use the disc packet"
            );
        } else {
            let translated = japanese.get(key).unwrap_or_else(|| panic!("missing {key}"));
            assert_eq!(original.is_empty(), translated.is_empty(), "{key}");
        }
    }
    for (key, translated) in &japanese {
        let original = key.strip_prefix("labels.").unwrap_or_else(|| &english[key]);
        assert_eq!(variables(original), variables(translated), "{key}");
    }
    super::with_japanese(true, || {
        assert_eq!(super::text("touch_controls.opacity"), "ボタンの濃さ");
        assert_eq!(super::text("upscaled_textures.rebuild"), "再生成");
        assert_eq!(super::text("controller.saved"), "保存したコントローラー");
        assert!(super::text("data_feed.off_help").contains("進行データ"));
        assert_eq!(
            super::screen("voice_mode.voice_text"),
            ScreenText::Packet(26)
        );
        assert_eq!(super::text("voice_mode.title"), "ボイスモード");
        super::with_japanese(false, || assert_eq!(super::text("menu.back"), "Back"));
        assert_eq!(super::text("menu.back"), "戻る");
    });
    assert_eq!(super::text("menu.back"), "Back");
}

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
        include_str!("../../../src/game_settings_host.rs"),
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
