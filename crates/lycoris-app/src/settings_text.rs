//! Settings wording, kept in `settings_text.toml` so it can be edited in one
//! place. The file is compiled in: a `[section]` per window, then
//! `key = "text"`; the code names a key as `section.key`. `"@N"` names
//! message data 9 packet N, the game's own wording.
use crate::settings_screens::ScreenText;
use std::{collections::HashMap, sync::OnceLock};

const SOURCE: &str = include_str!("settings_text.toml");

fn table() -> &'static HashMap<String, String> {
    static TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();
    TABLE.get_or_init(|| {
        parse(SOURCE).unwrap_or_else(|error| {
            eprintln!("settings_text.toml: {error}");
            HashMap::new()
        })
    })
}

fn parse(source: &str) -> Result<HashMap<String, String>, String> {
    let document: toml_edit::DocumentMut = source.parse().map_err(|error| format!("{error}"))?;
    let mut table = HashMap::new();
    for (section, item) in document.iter() {
        let entries = item
            .as_table()
            .ok_or_else(|| format!("`{section}` is not a [section]"))?;
        for (key, value) in entries.iter() {
            let text = value
                .as_str()
                .ok_or_else(|| format!("`{section}.{key}` is not text in quotes"))?;
            table.insert(format!("{section}.{key}"), text.to_owned());
        }
    }
    Ok(table)
}

/// The text for `key` as a window draws it. A deleted `_help` line shows no
/// description; any other missing key shows the key itself.
pub(crate) fn screen(key: &str) -> ScreenText {
    let Some(text) = table().get(key) else {
        return ScreenText::Plain(if key.ends_with("_help") {
            String::new()
        } else {
            key.to_owned()
        });
    };
    match text
        .strip_prefix('@')
        .and_then(|packet| packet.parse().ok())
    {
        Some(packet) => ScreenText::Packet(packet),
        None => ScreenText::Plain(text.to_owned()),
    }
}

/// The text for `key` in the USA wording, for text drawn by the host.
pub(crate) fn text(key: &str) -> String {
    screen(key).english().to_owned()
}

/// `key`'s text with each `{name}` replaced.
pub(crate) fn fill(key: &str, values: &[(&str, &str)]) -> String {
    let mut text = text(key);
    for (name, value) in values {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

#[cfg(test)]
#[path = "../tests/unit/settings_text/tests.rs"]
mod tests;
