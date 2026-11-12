//! Settings wording, kept in `settings_text.toml` so it can be edited in one
//! place. The file is compiled in: a `[section]` per window, then
//! `key = "text"`; the code names a key as `section.key`. `"@N"` names
//! message data 9 packet N, the game's own wording.
//!
//! Mods may give their own wording for listed keys (`builtin/ui/settings-text`):
//! it is installed with [`set_overrides`] at game load and cleared at unload,
//! and a key it gives wins over the compiled-in text.
use crate::settings_screens::ScreenText;
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock, PoisonError, RwLock},
};

const SOURCE: &str = include_str!("settings_text.toml");

/// The wording the active mods give, keyed `section.key`.
static OVERRIDES: RwLock<Option<Arc<HashMap<String, String>>>> = RwLock::new(None);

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

/// Install the wording the active mods give, keyed `section.key` with values
/// written as in `settings_text.toml` (`"@N"` still names packet N), or
/// `None` to show only the compiled-in wording.
pub(crate) fn set_overrides(overrides: Option<HashMap<String, String>>) {
    *OVERRIDES.write().unwrap_or_else(PoisonError::into_inner) = overrides.map(Arc::new);
}

/// Whether `settings_text.toml` has `key` (`section.key`). Installed
/// overrides are not consulted.
pub(crate) fn has_key(key: &str) -> bool {
    table().contains_key(key)
}

fn overrides() -> Option<Arc<HashMap<String, String>>> {
    OVERRIDES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// `key`'s text: the override's when it gives the key, else the compiled-in
/// table's.
fn lookup<'a>(
    base: &'a HashMap<String, String>,
    overrides: Option<&'a HashMap<String, String>>,
    key: &str,
) -> Option<&'a str> {
    overrides
        .and_then(|overrides| overrides.get(key))
        .or_else(|| base.get(key))
        .map(String::as_str)
}

/// The text for `key` as a window draws it. A deleted `_help` line shows no
/// description; any other missing key shows the key itself.
pub(crate) fn screen(key: &str) -> ScreenText {
    let overrides = overrides();
    screen_text(key, lookup(table(), overrides.as_deref(), key))
}

/// `text` (the value found for `key`, if any) as a window draws it.
fn screen_text(key: &str, text: Option<&str>) -> ScreenText {
    let Some(text) = text else {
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
