//! `mod.toml`: the manifest at the root of every mod package.
//!
//! Required keys fail the parse with an error that names the key (and the
//! `[[replace]]` it sits in); unknown keys are kept as warnings so a manifest
//! written for a newer version still loads what this one understands.
//!
//! Keys for a release, features, items and new members:
//!
//! ```toml
//! release = "usa"            # the whole mod is for one disc
//! features = ["global-friend-exp"]
//! items = "items.toml"       # whole item records and names
//!
//! [global-friend-exp]        # a feature's settings: whole numbers
//! percent = 50
//!
//! [[add]]                    # a new member past an indexed file's table
//! target = "186@900"
//! file = "pieces/event-900.bin"
//!
//! [[add]]                    # a battle set: alias bits 6-11 name the model
//! target = "1317#3.1"
//! file = "pieces/yuri-battle-set.bin"
//! alias = 0x40
//! ```
use std::{collections::BTreeMap, fmt};
use toml_edit::{Item, TableLike};

/// The newest manifest `format` this version reads.
pub const FORMAT: u32 = 1;
/// The manifest's file name inside a package.
pub const MANIFEST_NAME: &str = "mod.toml";
/// Longest accepted `id`.
pub const MAX_ID_LEN: usize = 64;

/// Port features a mod can switch on (`features = [...]`): behaviour built
/// into Lycoris Tales that stays off unless an active mod asks for it.
pub const FEATURES: [(&str, &str); 3] = [
    (
        "camp-save",
        "the camp's Load asks Save or Load, so the game can be saved from the camp",
    ),
    (
        "global-friend-exp",
        "after a battle, recruited friends who did not fight get a share of the EXP",
    ),
    (
        "kh2-combo",
        "Jack's ground combo follows the KH2 data in this mod",
    ),
];

/// Features whose table is data the feature reads itself: any key, whole
/// numbers only.
pub const DATA_FEATURES: [&str; 1] = ["kh2-combo"];

/// One setting a feature takes, written in a table named after the feature
/// (`[global-friend-exp]` with `percent = 50`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeatureSetting {
    pub feature: &'static str,
    pub key: &'static str,
    /// What the number means.
    pub meaning: &'static str,
    /// The accepted range; a number outside it is a warning and not used.
    pub min: i64,
    pub max: i64,
}

/// Every feature setting this version reads. A mod that sets none leaves the
/// feature's own default (Global Friend EXP: 50 percent).
pub const FEATURE_SETTINGS: [FeatureSetting; 1] = [FeatureSetting {
    feature: "global-friend-exp",
    key: "percent",
    meaning: "the share of the battle's EXP each recruited friend who did not fight gets",
    min: 0,
    max: 1000,
}];

/// The voice language a sound clip is for (`language`), and the voice
/// language of a disc (English or Japanese; never `Both`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    English,
    Japanese,
    Both,
}

/// The release a piece is for (`release`): one zip can carry a piece for each
/// disc, e.g. a texture with English or Japanese words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Release {
    Usa,
    Japan,
}

impl Release {
    /// The release a disc's build is, if it is one of these.
    pub fn of(build: lycoris_core::GameBuild) -> Option<Self> {
        match build {
            lycoris_core::GameBuild::Usa => Some(Self::Usa),
            lycoris_core::GameBuild::Japan => Some(Self::Japan),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Usa => "USA",
            Self::Japan => "Japanese",
        }
    }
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
    /// `release = "usa"` or `"japan"`: the piece only applies on that disc.
    pub release: Option<Release>,
}

/// One `[[patch]]` table: a small edit inside a member, applied to whatever
/// the member holds at that point (earlier mods' changes included).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Patch {
    /// As written: `item:<number>`, or an address holding a message container.
    pub target: String,
    pub edit: PatchEdit,
}

/// What a `[[patch]]` changes.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PatchEdit {
    /// `field = "model"`, `value = 31`: a named field.
    Field { field: String, value: u32 },
    /// `at = 12` and one of `u8`, `u16`, `u32` holding the value: raw bytes.
    Raw { at: u32, width: u8, value: u32 },
}

impl PatchEdit {
    /// What two patches on one target must share to clash: the same field or
    /// bytes.
    pub fn part(&self) -> String {
        match self {
            Self::Field { field, .. } => format!("field {field}"),
            Self::Raw { at, width, .. } => format!("bytes {at}+{width}"),
        }
    }
}

/// One `[[add]]` table: something new.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Add {
    /// As written: `sound:<kind>/<alias>`, `<disc>#<kind>.<entry>`,
    /// `<disc>@<member>`, or a new slot below a member (`186@500/20`).
    pub target: String,
    pub addition: Addition,
}

/// What an `[[add]]` adds.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Addition {
    /// `file`: a new sound clip under the target's alias
    /// (`sound:<kind>/<alias>`, with `language` and an optional `speaker`),
    /// or a new entity entry under the target's number
    /// (`<disc>#<kind>.<number>`).
    File {
        file: String,
        language: Option<Language>,
        speaker: Option<String>,
        /// For a new model (`<disc>#0.<number>`): the model whose animations,
        /// attributes and collision it copies (default 1).
        animations: Option<u32>,
        /// For a new model: also copy that model's battle sets (`battle =
        /// true`; characters other than Jack).
        battle: bool,
        /// `alias`: the new entry's alias, for a battle set (kinds 3 and 4:
        /// bits 6-11 name the model, `0x40` is model 1) or a member of an
        /// indexed file whose table has an alias table.
        alias: Option<u32>,
    },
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
    /// Port features the mod switches on ([`FEATURES`]).
    pub features: Vec<String>,
    pub replaces: Vec<Replace>,
    pub patches: Vec<Patch>,
    pub adds: Vec<Add>,
    /// `release = "usa"` or `"japan"`: the whole mod is for that disc and is
    /// not used on another.
    pub release: Option<Release>,
    /// Feature settings: a table per feature (`[global-friend-exp]` with
    /// `percent = 50`), feature -> key -> number ([`FEATURE_SETTINGS`]).
    pub settings: BTreeMap<String, BTreeMap<String, i64>>,
    /// `items = "items.toml"`: changed and new items, one whole record each,
    /// compiled into the item tables (disc files 23 and 24) at load.
    pub items: Option<String>,
    /// `save_safe = true`: a save made with the mod loads fine without it, so
    /// save slots do not record it. Saved states still do.
    pub save_safe: bool,
    /// Keys this version does not know, and other things worth telling the author.
    pub warnings: Vec<String>,
}

/// A manifest that is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestError {
    /// The key at fault, when there is one.
    pub key: Option<String>,
    /// 0-based index of the table at fault (shown 1-based).
    pub replace: Option<usize>,
    /// Which list that table is in: `replace`, `patch` or `add`.
    pub table: &'static str,
    pub message: String,
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(index) = self.replace {
            write!(f, "[[{}]] #{}: ", self.table, index + 1)?;
        }
        if let Some(key) = &self.key {
            write!(f, "`{key}`: ")?;
        }
        f.write_str(&self.message)
    }
}

impl std::error::Error for ManifestError {}

fn error(key: Option<&str>, replace: Option<usize>, message: impl Into<String>) -> ManifestError {
    error_in("replace", key, replace, message)
}

fn error_in(
    table: &'static str,
    key: Option<&str>,
    index: Option<usize>,
    message: impl Into<String>,
) -> ManifestError {
    ManifestError {
        key: key.map(str::to_owned),
        replace: index,
        table,
        message: message.into(),
    }
}

/// The tables of a `[[name]]` list, written as tables or inline.
fn list_tables<'a>(
    item: &'a Item,
    name: &'static str,
) -> Result<Vec<&'a dyn TableLike>, ManifestError> {
    if let Some(array) = item.as_array_of_tables() {
        return Ok(array.iter().map(|table| table as &dyn TableLike).collect());
    }
    if let Some(array) = item.as_array() {
        return array
            .iter()
            .enumerate()
            .map(|(index, value)| {
                value
                    .as_inline_table()
                    .map(|table| table as &dyn TableLike)
                    .ok_or_else(|| {
                        error_in(
                            name,
                            Some(name),
                            Some(index),
                            format!("must be a table, not {}", value.type_name()),
                        )
                    })
            })
            .collect();
    }
    Err(error_in(
        name,
        Some(name),
        None,
        format!(
            "must be written as [[{name}]] tables, not {}",
            item.type_name()
        ),
    ))
}

/// A whole number from 0 to `u32::MAX`.
fn number(
    table: &dyn TableLike,
    key: &str,
    list: &'static str,
    index: usize,
) -> Result<Option<u32>, ManifestError> {
    let Some(item) = table.get(key) else {
        return Ok(None);
    };
    let value = item.as_integer().ok_or_else(|| {
        error_in(
            list,
            Some(key),
            Some(index),
            format!("must be a whole number, not {}", item.type_name()),
        )
    })?;
    u32::try_from(value).map(Some).map_err(|_| {
        error_in(
            list,
            Some(key),
            Some(index),
            format!("{value} is outside 0 to {}", u32::MAX),
        )
    })
}

fn text_value(
    table: &dyn TableLike,
    key: &str,
    list: &'static str,
    index: usize,
) -> Result<Option<String>, ManifestError> {
    table
        .get(key)
        .map(|item| {
            item.as_str().map(str::to_owned).ok_or_else(|| {
                error_in(
                    list,
                    Some(key),
                    Some(index),
                    format!("must be a string, not {}", item.type_name()),
                )
            })
        })
        .transpose()
}

fn parse_patch(
    table: &dyn TableLike,
    index: usize,
    warnings: &mut Vec<String>,
) -> Result<Patch, ManifestError> {
    const LIST: &str = "patch";
    for (key, _) in table.iter() {
        if !matches!(
            key,
            "target"
                | "field"
                | "value"
                | "at"
                | "u8"
                | "u16"
                | "u32"
                | "message"
                | "text"
                | "insert"
                | "file"
        ) {
            warnings.push(format!(
                "[[patch]] #{}: unknown key `{key}` ignored",
                index + 1
            ));
        }
    }
    let target = text_value(table, "target", LIST, index)?
        .map(|target| target.trim().to_owned())
        .filter(|target| !target.is_empty())
        .ok_or_else(|| error_in(LIST, Some("target"), Some(index), "is required"))?;
    let edit = if let Some(field) = text_value(table, "field", LIST, index)? {
        let value = number(table, "value", LIST, index)?.ok_or_else(|| {
            error_in(LIST, Some("value"), Some(index), "is required with `field`")
        })?;
        PatchEdit::Field { field, value }
    } else if let Some(at) = number(table, "at", LIST, index)? {
        let widths: Vec<(u8, u32)> = [("u8", 1u8), ("u16", 2), ("u32", 4)]
            .into_iter()
            .filter_map(|(key, width)| {
                number(table, key, LIST, index)
                    .transpose()
                    .map(|value| value.map(|value| (width, value)))
            })
            .collect::<Result<_, _>>()?;
        let [(width, value)] = widths[..] else {
            return Err(error_in(
                LIST,
                Some("at"),
                Some(index),
                "needs exactly one of `u8`, `u16` or `u32` with the value",
            ));
        };
        PatchEdit::Raw { at, width, value }
    } else if table.contains_key("message") || table.contains_key("insert") {
        return Err(error_in(
            LIST,
            None,
            Some(index),
            "message and script edits are not part of mod.toml: edit the event in an editor and replace it whole ([[replace]] target = \"186@<event>/<script>\")",
        ));
    } else {
        return Err(error_in(
            LIST,
            None,
            Some(index),
            "needs `field` and `value`, or `at` and one of `u8`, `u16`, `u32`",
        ));
    };
    Ok(Patch { target, edit })
}

fn parse_add(
    table: &dyn TableLike,
    index: usize,
    warnings: &mut Vec<String>,
) -> Result<Add, ManifestError> {
    const LIST: &str = "add";
    for (key, _) in table.iter() {
        if !matches!(
            key,
            "target" | "text" | "file" | "language" | "speaker" | "animations" | "battle" | "alias"
        ) {
            warnings.push(format!(
                "[[add]] #{}: unknown key `{key}` ignored",
                index + 1
            ));
        }
    }
    let target = text_value(table, "target", LIST, index)?
        .map(|target| target.trim().to_owned())
        .filter(|target| !target.is_empty())
        .ok_or_else(|| error_in(LIST, Some("target"), Some(index), "is required"))?;
    if let Some(file) = text_value(table, "file", LIST, index)? {
        let file = normalise_path(&file)
            .map_err(|message| error_in(LIST, Some("file"), Some(index), message))?;
        let language = match text_value(table, "language", LIST, index)?.as_deref() {
            None => None,
            Some("english") => Some(Language::English),
            Some("japanese") => Some(Language::Japanese),
            Some("both") => Some(Language::Both),
            Some(other) => {
                return Err(error_in(
                    LIST,
                    Some("language"),
                    Some(index),
                    format!("`{other}` is not english, japanese or both"),
                ));
            }
        };
        let speaker = text_value(table, "speaker", LIST, index)?;
        let animations = number(table, "animations", LIST, index)?;
        let alias = number(table, "alias", LIST, index)?;
        let battle = match table.get("battle") {
            None => false,
            Some(item) => item.as_bool().ok_or_else(|| {
                error_in(
                    LIST,
                    Some("battle"),
                    Some(index),
                    format!("must be true or false, not {}", item.type_name()),
                )
            })?,
        };
        return Ok(Add {
            target,
            addition: Addition::File {
                file,
                language,
                speaker,
                animations,
                battle,
                alias,
            },
        });
    }
    if table.contains_key("text") {
        return Err(error_in(
            LIST,
            None,
            Some(index),
            "message and script edits are not part of mod.toml: edit the event in an editor and replace it whole ([[replace]] target = \"186@<event>/<script>\")",
        ));
    }
    Err(error_in(
        LIST,
        Some("file"),
        Some(index),
        "is required: an [[add]] adds a sound clip (target = \"sound:<kind>/<alias>\", file, language), an entity entry (target = \"<disc>#<kind>.<number>\", file), an indexed member (target = \"<disc>@<member>\", file) or a slot below a member (target = \"186@<event>/<script>\", file)",
    ))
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

/// `usa` or `japan`.
fn release_value(item: &Item, replace: Option<usize>) -> Result<Release, ManifestError> {
    match string(item, "release", replace)?.as_str() {
        "usa" => Ok(Release::Usa),
        "japan" => Ok(Release::Japan),
        other => Err(error(
            Some("release"),
            replace,
            format!("`{other}` is not usa or japan"),
        )),
    }
}

/// The settings table of one feature: known keys with whole numbers in range;
/// anything else is a warning and not used.
fn parse_settings(feature: &str, item: &Item, warnings: &mut Vec<String>) -> BTreeMap<String, i64> {
    let mut values = BTreeMap::new();
    let Some(table) = item.as_table_like() else {
        warnings.push(format!(
            "`{feature}` must be a table of settings ([{feature}]), not {}; ignored",
            item.type_name()
        ));
        return values;
    };
    if DATA_FEATURES.contains(&feature) {
        for (key, value) in table.iter() {
            match value.as_integer() {
                Some(number) => {
                    values.insert(key.to_owned(), number);
                }
                None => warnings.push(format!(
                    "[{feature}]: `{key}` must be a whole number, not {}; ignored",
                    value.type_name()
                )),
            }
        }
        return values;
    }
    for (key, value) in table.iter() {
        let Some(setting) = FEATURE_SETTINGS
            .iter()
            .find(|setting| setting.feature == feature && setting.key == key)
        else {
            let known: Vec<&str> = FEATURE_SETTINGS
                .iter()
                .filter(|setting| setting.feature == feature)
                .map(|setting| setting.key)
                .collect();
            warnings.push(if known.is_empty() {
                format!("[{feature}]: `{key}` is not a setting (the feature takes none); ignored")
            } else {
                format!(
                    "[{feature}]: unknown setting `{key}` ignored (settings: {})",
                    known.join(", ")
                )
            });
            continue;
        };
        let Some(number) = value.as_integer() else {
            warnings.push(format!(
                "[{feature}]: `{key}` must be a whole number, not {}; ignored",
                value.type_name()
            ));
            continue;
        };
        if !(setting.min..=setting.max).contains(&number) {
            warnings.push(format!(
                "[{feature}]: `{key}` = {number} is outside {} to {}; ignored",
                setting.min, setting.max
            ));
            continue;
        }
        values.insert(key.to_owned(), number);
    }
    values
}

fn parse_replace(
    table: &dyn TableLike,
    index: usize,
    warnings: &mut Vec<String>,
) -> Result<Replace, ManifestError> {
    let at = Some(index);
    for (key, _) in table.iter() {
        if !matches!(
            key,
            "target" | "file" | "keep_pack_variants" | "language" | "release"
        ) {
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
    let release = table
        .get("release")
        .map(|item| release_value(item, at))
        .transpose()?;
    Ok(Replace {
        target,
        file,
        keep_pack_variants,
        language,
        release,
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

    let mut features = Vec::new();
    if let Some(item) = table.get("features") {
        let array = item.as_array().ok_or_else(|| {
            error(
                Some("features"),
                None,
                format!("must be a list of feature names, not {}", item.type_name()),
            )
        })?;
        for value in array {
            let feature = value.as_str().ok_or_else(|| {
                error(
                    Some("features"),
                    None,
                    format!("must list strings, not {}", value.type_name()),
                )
            })?;
            if FEATURES.iter().any(|(name, _)| *name == feature) {
                if !features.iter().any(|known| known == feature) {
                    features.push(feature.to_owned());
                }
            } else {
                warnings.push(format!(
                    "`features` lists `{feature}`, which this version of Lycoris Tales does not have; ignored"
                ));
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

    let mut patches = Vec::new();
    if let Some(item) = table.get("patch") {
        for (index, entry) in list_tables(item, "patch")?.into_iter().enumerate() {
            patches.push(parse_patch(entry, index, &mut warnings)?);
        }
    }
    let mut adds = Vec::new();
    if let Some(item) = table.get("add") {
        for (index, entry) in list_tables(item, "add")?.into_iter().enumerate() {
            adds.push(parse_add(entry, index, &mut warnings)?);
        }
    }

    let release = table
        .get("release")
        .map(|item| release_value(item, None))
        .transpose()?;
    let items = match table.get("items") {
        None => None,
        Some(item) => {
            let path = string(item, "items", None)?;
            Some(normalise_path(&path).map_err(|message| error(Some("items"), None, message))?)
        }
    };

    let save_safe = match table.get("save_safe") {
        None => false,
        Some(item) => item.as_bool().ok_or_else(|| {
            error(
                Some("save_safe"),
                None,
                format!("must be true or false, not {}", item.type_name()),
            )
        })?,
    };

    let mut settings = BTreeMap::new();
    for (key, item) in table.iter() {
        match key {
            "format" | "id" | "name" | "version" | "author" | "description" | "requires"
            | "features" | "replace" | "patch" | "add" | "release" | "items" | "save_safe" => {}
            _ if FEATURES.iter().any(|(name, _)| *name == key) => {
                let values = parse_settings(key, item, &mut warnings);
                if !values.is_empty() {
                    settings.insert(key.to_owned(), values);
                }
            }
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
        features,
        replaces,
        patches,
        adds,
        release,
        settings,
        items,
        save_safe,
        warnings,
    })
}
