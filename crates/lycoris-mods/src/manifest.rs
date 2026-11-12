//! `mod.toml`: the manifest at the root of every mod package.
//!
//! Required keys fail the parse with an error that names the key (and the
//! `[[replace]]` it sits in); unknown keys are kept as warnings so a manifest
//! written for a newer port still loads what this one understands.
use std::fmt;
use toml_edit::{Item, TableLike};

/// The newest manifest `format` this port reads.
pub const FORMAT: u32 = 1;
/// The manifest's file name inside a package.
pub const MANIFEST_NAME: &str = "mod.toml";
/// Longest accepted `id`.
pub const MAX_ID_LEN: usize = 64;

/// The voice language a sound clip is for (`language`), and the voice
/// language of a disc (English or Japanese; never `Both`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    English,
    Japanese,
    Both,
}

impl Language {
    /// Whether a clip tagged `self` applies on a disc that speaks `disc`.
    pub fn covers(self, disc: Language) -> bool {
        self == Language::Both || self == disc
    }
}

/// One `[[replace]]` table.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Replace {
    /// As written: an exact address (`1207#0.1/1`) or, later, a friendly name.
    pub target: String,
    /// Normalised path inside the mod, relative to the manifest's folder.
    pub file: String,
    pub keep_pack_variants: bool,
    pub language: Option<Language>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ModManifest {
    pub format: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub requires: Vec<String>,
    pub replaces: Vec<Replace>,
    /// Keys this port does not know, and other things worth telling the author.
    pub warnings: Vec<String>,
}

/// A manifest the port refuses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestError {
    /// The key at fault, when there is one.
    pub key: Option<String>,
    /// 0-based index of the `[[replace]]` at fault (shown 1-based).
    pub replace: Option<usize>,
    pub message: String,
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(index) = self.replace {
            write!(f, "[[replace]] #{}: ", index + 1)?;
        }
        if let Some(key) = &self.key {
            write!(f, "`{key}`: ")?;
        }
        f.write_str(&self.message)
    }
}

impl std::error::Error for ManifestError {}

fn error(key: Option<&str>, replace: Option<usize>, message: impl Into<String>) -> ManifestError {
    ManifestError {
        key: key.map(str::to_owned),
        replace,
        message: message.into(),
    }
}

/// Whether `id` is a valid mod id: 1 to 64 characters from `a-z 0-9 - _ .`,
/// not `.` or `..`.
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id != "."
        && id != ".."
        && id.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
}

/// Normalise a path inside a mod: forward slashes, relative, no `..`.
///
/// Empty and `.` components are dropped (`a//./b` is `a/b`). Refused: an empty
/// result, a leading `/`, a `..` component, a backslash, a `:` (drive letters,
/// alternate streams) and control characters. Names stay case-sensitive.
pub fn normalise_path(path: &str) -> Result<String, String> {
    if path.contains('\\') {
        return Err(format!(
            "`{path}` uses a backslash; write paths with forward slashes"
        ));
    }
    if path.starts_with('/') {
        return Err(format!(
            "`{path}` is absolute; paths are relative to the mod's folder"
        ));
    }
    if path.contains(':') {
        return Err(format!(
            "`{path}` contains `:`; paths are relative to the mod's folder"
        ));
    }
    if path.chars().any(char::is_control) {
        return Err(format!(
            "`{}` contains a control character",
            path.escape_debug()
        ));
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(format!("`{path}` leaves the mod's folder (`..`)")),
            _ => parts.push(part),
        }
    }
    if parts.is_empty() {
        return Err(format!("`{path}` names no file"));
    }
    Ok(parts.join("/"))
}

fn string(item: &Item, key: &str, replace: Option<usize>) -> Result<String, ManifestError> {
    item.as_str().map(str::to_owned).ok_or_else(|| {
        error(
            Some(key),
            replace,
            format!("must be a string, not {}", item.type_name()),
        )
    })
}

fn required_string(
    table: &dyn TableLike,
    key: &str,
    replace: Option<usize>,
) -> Result<String, ManifestError> {
    let item = table
        .get(key)
        .ok_or_else(|| error(Some(key), replace, "is required"))?;
    let value = string(item, key, replace)?;
    if value.trim().is_empty() {
        return Err(error(Some(key), replace, "must not be empty"));
    }
    Ok(value)
}

fn optional_string(table: &dyn TableLike, key: &str) -> Result<Option<String>, ManifestError> {
    table
        .get(key)
        .map(|item| string(item, key, None))
        .transpose()
}

fn parse_replace(
    table: &dyn TableLike,
    index: usize,
    warnings: &mut Vec<String>,
) -> Result<Replace, ManifestError> {
    let at = Some(index);
    for (key, _) in table.iter() {
        if !matches!(key, "target" | "file" | "keep_pack_variants" | "language") {
            warnings.push(format!(
                "[[replace]] #{}: unknown key `{key}` ignored",
                index + 1
            ));
        }
    }
    let target = required_string(table, "target", at)?.trim().to_owned();
    let file = required_string(table, "file", at)?;
    let file = normalise_path(&file).map_err(|message| error(Some("file"), at, message))?;
    let keep_pack_variants = match table.get("keep_pack_variants") {
        None => false,
        Some(item) => item.as_bool().ok_or_else(|| {
            error(
                Some("keep_pack_variants"),
                at,
                format!("must be true or false, not {}", item.type_name()),
            )
        })?,
    };
    let language = match table.get("language") {
        None => None,
        Some(item) => Some(match string(item, "language", at)?.as_str() {
            "english" => Language::English,
            "japanese" => Language::Japanese,
            "both" => Language::Both,
            other => {
                return Err(error(
                    Some("language"),
                    at,
                    format!("`{other}` is not english, japanese or both"),
                ));
            }
        }),
    };
    Ok(Replace {
        target,
        file,
        keep_pack_variants,
        language,
    })
}

/// Parse `mod.toml` text. A leading byte-order mark is ignored.
pub fn parse(text: &str) -> Result<ModManifest, ManifestError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let document = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| error(None, None, format!("not valid TOML: {}", e.message())))?;
    let table = document.as_table();
    let mut warnings = Vec::new();

    let format = match table.get("format") {
        None => FORMAT,
        Some(item) => {
            let value = item.as_integer().ok_or_else(|| {
                error(
                    Some("format"),
                    None,
                    format!("must be a whole number, not {}", item.type_name()),
                )
            })?;
            if value > i64::from(FORMAT) {
                return Err(error(
                    Some("format"),
                    None,
                    format!(
                        "format {value} is newer than this version of Lycoris Tales reads (up to {FORMAT}); update the port"
                    ),
                ));
            }
            if value < 1 {
                return Err(error(
                    Some("format"),
                    None,
                    format!("format {value} does not exist; use 1"),
                ));
            }
            FORMAT
        }
    };

    let id = required_string(table, "id", None)?;
    if !is_valid_id(&id) {
        return Err(error(
            Some("id"),
            None,
            format!(
                "`{id}` is not a valid id: use 1 to {MAX_ID_LEN} characters from a-z, 0-9, `-`, `_` and `.`"
            ),
        ));
    }
    let name = required_string(table, "name", None)?;
    let version = required_string(table, "version", None)?;
    let author = optional_string(table, "author")?;
    let description = optional_string(table, "description")?;

    let mut requires = Vec::new();
    if let Some(item) = table.get("requires") {
        let array = item.as_array().ok_or_else(|| {
            error(
                Some("requires"),
                None,
                format!("must be a list of mod ids, not {}", item.type_name()),
            )
        })?;
        for value in array {
            let required = value.as_str().ok_or_else(|| {
                error(
                    Some("requires"),
                    None,
                    format!("must list strings, not {}", value.type_name()),
                )
            })?;
            if !is_valid_id(required) {
                return Err(error(
                    Some("requires"),
                    None,
                    format!("`{required}` is not a valid mod id"),
                ));
            }
            if required == id {
                warnings.push(format!("`requires` lists the mod itself (`{id}`); ignored"));
            } else if requires.iter().any(|r| r == required) {
                warnings.push(format!("`requires` lists `{required}` twice"));
            } else {
                requires.push(required.to_owned());
            }
        }
    }

    let mut replaces = Vec::new();
    if let Some(item) = table.get("replace") {
        if let Some(array) = item.as_array_of_tables() {
            for (index, entry) in array.iter().enumerate() {
                replaces.push(parse_replace(entry, index, &mut warnings)?);
            }
        } else if let Some(array) = item.as_array() {
            // `replace = [{ target = …, file = … }, …]`, the inline spelling.
            for (index, value) in array.iter().enumerate() {
                let entry = value.as_inline_table().ok_or_else(|| {
                    error(
                        Some("replace"),
                        Some(index),
                        format!("must be a table, not {}", value.type_name()),
                    )
                })?;
                replaces.push(parse_replace(entry, index, &mut warnings)?);
            }
        } else {
            return Err(error(
                Some("replace"),
                None,
                format!(
                    "must be written as [[replace]] tables, not {}",
                    item.type_name()
                ),
            ));
        }
    }

    for (key, _) in table.iter() {
        match key {
            "format" | "id" | "name" | "version" | "author" | "description" | "requires"
            | "replace" => {}
            "add" | "patch" => warnings.push(format!("[[{key}]] is not supported yet; ignored")),
            _ => warnings.push(format!("unknown key `{key}` ignored")),
        }
    }

    Ok(ModManifest {
        format,
        id,
        name,
        version,
        author,
        description,
        requires,
        replaces,
        warnings,
    })
}
