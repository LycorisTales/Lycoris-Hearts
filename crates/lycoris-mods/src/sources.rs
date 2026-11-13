//! Sources the loader compiles: an event script, a message text or
//! `items.toml` stands in a mod for the disc bytes it compiles to.
//!
//! A `[[replace]]` or `[[add]]` file's form follows its name ([`kind_of`]);
//! every other file is a binary piece, as before.
//!
//! | File | Compiled by | Onto |
//! |---|---|---|
//! | `*.evds` | [`compile_script`] | nothing: the script is whole (`186@E/S~0/0`) |
//! | `*.txt` | [`compile_messages`] | the disc's own RMF1 container (`186@E/S~0/1`, `204@N`, `206@1/10`) |
//! | `items.toml`, `*.items.toml` | [`parse_items`], [`apply_item_records`], [`apply_item_names`] | the decoded item table (disc file 23) and name table (disc file 24) |
//!
//! These are pure functions over bytes the caller has read (the SLZ tables
//! decoded first); [`export_items`] is the way back, for `lycoris mod diff`.
//! A text may start with a byte-order mark and use Windows line ends.
//!
//! # `items.toml`
//!
//! ```toml
//! [[item]]
//! number = 312
//! name = "Arbitrator (Sealed)"
//! kind = 1 # weapon
//! model = 3186
//! picture = 491
//! equippable = true
//! element = "none"
//! class = 1
//! attack = 1
//! reach = "normal"
//! raw = "00000000 00000000 00000000 00000000 00000000 0d000000 00000000"
//! ```
//!
//! - One `[[item]]` per item, `number` its item number. Each is the item's
//!   whole 28-byte record: `raw` (28 hex bytes; spaces and `_` are ignored)
//!   gives the starting bytes, zeros without it, and every named key then
//!   sets its own bits. A field left out is therefore 0 unless `raw` has it.
//!   [`export_items`] writes every field and puts in `raw` only the bits no
//!   field names ([`item_parameters::uncovered`]), so an exported record
//!   parses back to the same 28 bytes.
//! - The fields are [`item_parameters::RECORD_FIELDS`]: numbers, `true` /
//!   `false` for flags, element and reach names ([`item_parameters::ELEMENTS`],
//!   [`item_parameters::REACHES`]) or their numbers, and evasion as a table
//!   of ailment percentages (`evasion = { poison = 100, blind = 50 }`). The
//!   last word's fields follow `kind` ([`WordLayout`]); naming a field of
//!   another kind is an error, as is any unknown key.
//! - `name` is the item's name in table 24, in the release's glyph encoding
//!   ([`item_names`]); without it the item keeps its name. `name_tail` (hex)
//!   holds bytes a record keeps after its name's end.
use lycoris_core::GameBuild;
use lycoris_formats::{
    evd_writer, event_text,
    item_names::{self, NameText},
    item_parameters::{
        self, AILMENTS, ELEMENTS, EVASION_PERCENTS, FieldStyle, REACHES, RECORD_BYTES,
        RECORD_FIELDS, RecordField, WordLayout,
    },
    message_text::GlyphCodec,
    rmf,
};
use std::{borrow::Cow, collections::BTreeMap, fmt::Write as _, io};
use toml_edit::{Item, Key, TableLike};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// What a source file compiles as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// `*.evds`: a whole event script in the `script.evds` line form.
    Script,
    /// `*.txt`: a message container's messages in the `messages.txt` form.
    Messages,
    /// `items.toml` or `*.items.toml`: item records and names.
    Items,
}

/// The source kind a file's name gives (its last path part, any case), or
/// `None` for a binary piece.
pub fn kind_of(file_name: &str) -> Option<SourceKind> {
    let name = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .to_ascii_lowercase();
    if name.ends_with(".evds") {
        Some(SourceKind::Script)
    } else if name == "items.toml" || name.ends_with(".items.toml") {
        Some(SourceKind::Items)
    } else if name.ends_with(".txt") {
        Some(SourceKind::Messages)
    } else {
        None
    }
}

/// `text` as the text forms read it: no byte-order mark, `\n` line ends.
fn normalized(text: &str) -> Cow<'_, str> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

/// An event script in the `script.evds` text form (`lycoris mod
/// event-export`) as the EVD bytes `186@E/S~0/0` holds:
/// [`evd_writer::assemble_program`], then the layout works out every jump
/// and marker. Errors give the line.
pub fn compile_script(text: &str) -> io::Result<Vec<u8>> {
    evd_writer::assemble_program(&normalized(text))?.encode()
}

/// A `messages.txt` text applied onto `original`, the disc's own RMF1
/// container ([`event_text::import_messages`]): only packets whose text
/// changed are rebuilt and blocks past the last add packets, so retail
/// records the text does not change (`{signal}`, font, face) stay as they
/// are. Any RMF1 container works: an event script's (`186@E/S~0/1`), a
/// message file of disc 204 and the item texts of disc 206. The file-local
/// glyph block travels with the container; its glyphs are `{glyph:XXXX}`
/// tags in the text and need nothing else.
///
/// `codec` is the release's glyph codec, `GlyphCodec::load(source, build)`
/// on the base disc (the English table for USA, the disc font's Shift-JIS
/// tables for Japan); `build` picks the offset-table layout.
pub fn compile_messages(
    original: &[u8],
    text: &str,
    codec: &GlyphCodec,
    build: GameBuild,
) -> io::Result<Vec<u8>> {
    if !original.starts_with(&rmf::MAGIC) {
        return Err(invalid(
            "the target is not an RMF1 message container; a `.txt` source replaces one",
        ));
    }
    event_text::import_messages(original, &normalized(text), codec, build)
}

// ------------------------------------------------------------------ items --

/// One `[[item]]` of `items.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemSource {
    /// The item number.
    pub number: u32,
    /// The item's whole record in the item table (disc file 23).
    pub record: [u8; RECORD_BYTES],
    /// The item's name for the name table (disc file 24); `None` keeps the
    /// disc's.
    pub name: Option<NameText>,
    /// The line of its `number` key, for messages.
    pub line: Option<usize>,
}

impl ItemSource {
    fn context(&self) -> String {
        match self.line {
            Some(line) => format!("line {line}: item {}", self.number),
            None => format!("item {}", self.number),
        }
    }
}

/// Every item of an `items.toml`, in file order (no number twice).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemSources {
    pub items: Vec<ItemSource>,
}

impl ItemSources {
    /// The item numbers, in file order.
    pub fn numbers(&self) -> impl Iterator<Item = u32> + '_ {
        self.items.iter().map(|item| item.number)
    }
    /// The item numbered `number`.
    pub fn get(&self, number: u32) -> Option<&ItemSource> {
        self.items.iter().find(|item| item.number == number)
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    /// Whether any item gives a name (so the name table changes).
    pub fn has_names(&self) -> bool {
        self.items.iter().any(|item| item.name.is_some())
    }
}

/// The keys an `[[item]]` takes besides its fields.
const ITEM_KEYS: [&str; 4] = ["number", "name", "name_tail", "raw"];

fn fields() -> &'static [RecordField] {
    &RECORD_FIELDS
}

fn field_named(name: &str) -> Option<&'static RecordField> {
    fields().iter().find(|field| field.field.name == name)
}

/// The 1-based line of byte `at` in `text`.
fn line_of(text: &str, at: usize) -> usize {
    text.as_bytes()
        .iter()
        .take(at)
        .filter(|&&byte| byte == b'\n')
        .count()
        + 1
}

fn at_line(line: Option<usize>) -> String {
    line.map(|line| format!("line {line}: "))
        .unwrap_or_default()
}

/// A value for a message: the number, string or flag it is, or its type.
fn describe(value: &Item) -> String {
    if let Some(number) = value.as_integer() {
        number.to_string()
    } else if let Some(text) = value.as_str() {
        format!("\"{text}\"")
    } else if let Some(flag) = value.as_bool() {
        flag.to_string()
    } else {
        value.type_name().to_owned()
    }
}

fn whole(value: &Item, limit: u32) -> Result<u32, String> {
    let number = value
        .as_integer()
        .ok_or_else(|| format!("must be a whole number, not {}", value.type_name()))?;
    u32::try_from(number)
        .ok()
        .filter(|number| *number <= limit)
        .ok_or_else(|| format!("is {number}; it takes 0 to {limit}"))
}

/// A name of `names` (any case) by its position, or a number up to `limit`.
fn named(value: &Item, names: &[&str], limit: u32, what: &str) -> Result<u32, String> {
    if let Some(text) = value.as_str() {
        return names
            .iter()
            .position(|name| name.eq_ignore_ascii_case(text.trim()))
            .and_then(|index| u32::try_from(index).ok())
            .ok_or_else(|| {
                format!(
                    "`{text}` is not {what}; write {} or a number up to {limit}",
                    names.join(", ")
                )
            });
    }
    whole(value, limit)
}

/// `{ <ailment> = <percent>, … }` as the two-bit evasion values, or the
/// stored bits as one number.
fn evasion(value: &Item, limit: u32) -> Result<u32, String> {
    if value.as_integer().is_some() {
        return whole(value, limit);
    }
    let table = value.as_table_like().ok_or_else(|| {
        format!(
            "must be a table such as {{ poison = 100, blind = 50 }}, not {}",
            value.type_name()
        )
    })?;
    let mut bits = 0u32;
    for (ailment, percent) in table.iter() {
        let index = AILMENTS
            .iter()
            .position(|name| *name == ailment)
            .ok_or_else(|| {
                format!(
                    "names `{ailment}`, which is not an ailment; the ailments are {}",
                    AILMENTS.join(", ")
                )
            })?;
        let level = percent
            .as_integer()
            .and_then(|percent| u32::try_from(percent).ok())
            .and_then(|percent| EVASION_PERCENTS.iter().position(|&known| known == percent))
            .and_then(|level| u32::try_from(level).ok())
            .ok_or_else(|| {
                format!(
                    "gives {ailment} {}; evasion is 0, 25, 50 or 100",
                    describe(percent)
                )
            })?;
        bits |= level << (2 * index);
    }
    Ok(bits)
}

/// The stored value `value` gives `field`.
fn field_value(field: &RecordField, value: &Item) -> Result<u32, String> {
    let limit = field.field.limit();
    match field.style {
        FieldStyle::Number | FieldStyle::Hex | FieldStyle::Word => whole(value, limit),
        FieldStyle::Flag => match value.as_bool() {
            Some(flag) => Ok(u32::from(flag)),
            None => whole(value, 1)
                .map_err(|_| format!("must be true or false, not {}", describe(value))),
        },
        FieldStyle::Element => named(value, &ELEMENTS, limit, "an element"),
        FieldStyle::Reach => named(value, &REACHES, limit, "a reach"),
        FieldStyle::Evasion => evasion(value, limit),
    }
}

/// Hex bytes written as a string; white space and `_` are ignored.
fn hex_bytes(value: &Item) -> Result<Vec<u8>, String> {
    let text = value
        .as_str()
        .ok_or_else(|| format!("must be a string of hex bytes, not {}", value.type_name()))?;
    let digits: Vec<u8> = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace() && *byte != b'_')
        .collect();
    if !digits.len().is_multiple_of(2) {
        return Err("has an odd number of hex digits".to_owned());
    }
    digits
        .chunks(2)
        .map(|pair| {
            Some(pair)
                .filter(|pair| pair.iter().all(u8::is_ascii_hexdigit))
                .and_then(|pair| std::str::from_utf8(pair).ok())
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .ok_or_else(|| format!("`{text}` is not hex bytes"))
        })
        .collect()
}

fn all_keys() -> String {
    ITEM_KEYS
        .iter()
        .copied()
        .chain(fields().iter().map(|field| field.field.name))
        .collect::<Vec<_>>()
        .join(", ")
}

/// One `[[item]]` table (the `index`th, from 0) of `text`.
fn parse_item(table: &dyn TableLike, index: usize, text: &str) -> io::Result<ItemSource> {
    let line_of_key = |key: &str| {
        table
            .key(key)
            .and_then(Key::span)
            .or_else(|| table.get(key).and_then(Item::span))
            .map(|span| line_of(text, span.start))
    };
    let number = table.get("number").ok_or_else(|| {
        invalid(format!(
            "[[item]] {} (counting from 1) has no `number`, the item number",
            index + 1
        ))
    })?;
    let line = line_of_key("number");
    let number = whole(number, u32::MAX)
        .map_err(|message| invalid(format!("{}`number` {message}", at_line(line))))?;
    let fail = |key: &str, message: String| {
        invalid(format!(
            "{}item {number}: `{key}` {message}",
            at_line(line_of_key(key))
        ))
    };

    let mut record = [0u8; RECORD_BYTES];
    if let Some(raw) = table.get("raw") {
        let bytes = hex_bytes(raw).map_err(|message| fail("raw", message))?;
        record = bytes.try_into().map_err(|bytes: Vec<u8>| {
            fail(
                "raw",
                format!("holds {} bytes; a record is {RECORD_BYTES}", bytes.len()),
            )
        })?;
    }
    // The kind first: it picks the fields the last word has.
    if let (Some(value), Some(kind)) = (table.get("kind"), field_named("kind")) {
        let stored = field_value(kind, value).map_err(|message| fail("kind", message))?;
        kind.field
            .write(&mut record, stored)
            .map_err(|error| fail("kind", error.to_string()))?;
    }
    let kind = item_parameters::record_kind(&record);
    let layout = WordLayout::of_kind(kind);
    for (key, value) in table.iter() {
        if key == "kind" || ITEM_KEYS.contains(&key) {
            continue;
        }
        let Some(field) = field_named(key) else {
            return Err(fail(
                key,
                format!("is not an item key; the keys are {}", all_keys()),
            ));
        };
        if !field.applies_to(layout) {
            let owners: Vec<&str> = field.layouts.iter().map(|owner| owner.describe()).collect();
            return Err(fail(
                key,
                format!(
                    "is a field of {}; this item is kind {kind}, so its last word holds the \
                     fields of {}",
                    owners.join(" and "),
                    layout.describe()
                ),
            ));
        }
        let stored = field_value(field, value).map_err(|message| fail(key, message))?;
        field
            .field
            .write(&mut record, stored)
            .map_err(|error| fail(key, error.to_string()))?;
    }

    let name = match (table.get("name"), table.get("name_tail")) {
        (None, None) => None,
        (None, Some(_)) => return Err(fail("name_tail", "needs a `name`".to_owned())),
        (Some(name), tail) => {
            let name = name
                .as_str()
                .ok_or_else(|| {
                    fail(
                        "name",
                        format!("must be a string, not {}", name.type_name()),
                    )
                })?
                .to_owned();
            let tail = match tail {
                None => Vec::new(),
                Some(tail) => hex_bytes(tail).map_err(|message| fail("name_tail", message))?,
            };
            Some(NameText { name, tail })
        }
    };
    Ok(ItemSource {
        number,
        record,
        name,
        line,
    })
}

/// Read `items.toml` text. Errors give the line and name the item and key at
/// fault: invalid TOML, a top-level key other than `item`, an item without
/// `number` or listed twice, an unknown key, a field of another kind, a value
/// a field cannot hold, and `raw` that is not 28 hex bytes. Names are
/// checked against the release's encoding by [`apply_item_names`].
pub fn parse_items(text: &str) -> io::Result<ItemSources> {
    let text = normalized(text);
    let text: &str = &text;
    let document = toml_edit::Document::parse(text).map_err(|error| {
        let at = error
            .span()
            .map(|span| format!(" at line {}", line_of(text, span.start)))
            .unwrap_or_default();
        invalid(format!(
            "not valid TOML{at}: {}",
            error.message().trim_end()
        ))
    })?;
    let root = document.as_table();
    for (key, _) in root.iter() {
        if key != "item" {
            let line = root
                .key(key)
                .and_then(Key::span)
                .map(|span| line_of(text, span.start));
            return Err(invalid(format!(
                "{}`{key}` is not an items.toml key; each item is an [[item]] table",
                at_line(line)
            )));
        }
    }
    let tables: Vec<&dyn TableLike> = match root.get("item") {
        None => Vec::new(),
        Some(entry) => {
            if let Some(array) = entry.as_array_of_tables() {
                array.iter().map(|table| table as &dyn TableLike).collect()
            } else if let Some(array) = entry.as_array() {
                array
                    .iter()
                    .map(|value| {
                        value
                            .as_inline_table()
                            .map(|table| table as &dyn TableLike)
                            .ok_or_else(|| {
                                invalid(format!(
                                    "`item` lists a {}; each item is a table",
                                    value.type_name()
                                ))
                            })
                    })
                    .collect::<io::Result<_>>()?
            } else {
                return Err(invalid(format!(
                    "`item` must be [[item]] tables, not {}",
                    entry.type_name()
                )));
            }
        }
    };
    let mut items = Vec::with_capacity(tables.len());
    let mut seen: BTreeMap<u32, Option<usize>> = BTreeMap::new();
    for (index, table) in tables.into_iter().enumerate() {
        let item = parse_item(table, index, text)?;
        if let Some(first) = seen.insert(item.number, item.line) {
            return Err(invalid(format!(
                "{} is listed twice{}",
                item.context(),
                first
                    .map(|line| format!(" (first at line {line})"))
                    .unwrap_or_default()
            )));
        }
        items.push(item);
    }
    Ok(ItemSources { items })
}

/// The decoded item table (disc file 23) with every item's record replaced.
/// An item past the table's last record is refused: the table does not
/// grow. Bytes after the last whole record are kept.
pub fn apply_item_records(table23: &[u8], items: &ItemSources) -> io::Result<Vec<u8>> {
    let mut table = table23.to_vec();
    let count = table.len() / RECORD_BYTES;
    for item in &items.items {
        let start = usize::try_from(item.number)
            .ok()
            .filter(|&number| number < count)
            .map(|number| number * RECORD_BYTES)
            .ok_or_else(|| {
                invalid(format!(
                    "{}: the item table has {count} items (0 to {}); a source cannot add \
                     records past its end",
                    item.context(),
                    count.saturating_sub(1)
                ))
            })?;
        table[start..start + RECORD_BYTES].copy_from_slice(&item.record);
    }
    Ok(table)
}

/// The decoded item name table (disc file 24) with the names the items give
/// written in the release's encoding ([`item_names::encode_name`]); items
/// without `name` keep theirs. Fails, naming the item, on a character the
/// codec has no glyph for or a name longer than the release's records hold
/// (21 glyphs on USA, 16 on the Japanese disc).
///
/// `codec` is the release's glyph codec, as for [`compile_messages`].
pub fn apply_item_names(
    table24: &[u8],
    items: &ItemSources,
    codec: &GlyphCodec,
    build: GameBuild,
) -> io::Result<Vec<u8>> {
    let mut table = table24.to_vec();
    for item in &items.items {
        let Some(name) = &item.name else {
            continue;
        };
        item_names::write_name(&mut table, item.number, name, codec, build)
            .map_err(|error| invalid(format!("{}: `name`: {error}", item.context())))?;
    }
    Ok(table)
}

const ITEMS_HEADER: &str = "\
# Items: one [[item]] per item, its whole record (disc file 23) with every
# field named, and its name (disc file 24). `number` is the item number.
# A field left out is 0, or the bits `raw` gives; `raw` holds the record
# bits no named field covers, as 28 hex bytes. Without `name` the item keeps
# its name.
# The last word's fields follow the kind: weapons (1) element, capacity,
# class, attack, reach, attach; armour (2) evasion, defence_element, defence;
# accessories (3) evasion; records (5) music; tactics books (6) tactic; every
# other kind value.
# Elements: none, earth, water, fire, wind. Reach: short, normal, long.
# Evasion: { <ailment> = 25, 50 or 100, ... } for paralyze, confuse, freeze,
# blaze, petrify, poison, bind, blind, curse and death.
";

/// `text` as a TOML basic string.
fn toml_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            control if control.is_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(control));
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A name of `names` by number, quoted, or the number past them.
fn named_value(names: &[&str], value: u32) -> String {
    usize::try_from(value)
        .ok()
        .and_then(|index| names.get(index))
        .map_or_else(|| value.to_string(), |name| format!("\"{name}\""))
}

/// A field's stored value as `items.toml` writes it.
fn render(field: &RecordField, value: u32) -> String {
    match field.style {
        FieldStyle::Number => value.to_string(),
        FieldStyle::Hex if value != 0 => format!("{value:#06x}"),
        FieldStyle::Word if value > 0xffff => format!("{value:#010x}"),
        FieldStyle::Hex | FieldStyle::Word => value.to_string(),
        FieldStyle::Flag => (value != 0).to_string(),
        FieldStyle::Element => named_value(&ELEMENTS, value),
        FieldStyle::Reach => named_value(&REACHES, value),
        FieldStyle::Evasion => {
            let listed: Vec<String> = AILMENTS
                .iter()
                .enumerate()
                .filter_map(|(index, ailment)| {
                    let percent = EVASION_PERCENTS[((value >> (2 * index)) & 3) as usize];
                    (percent != 0).then(|| format!("{ailment} = {percent}"))
                })
                .collect();
            if listed.is_empty() {
                "{}".to_owned()
            } else {
                format!("{{ {} }}", listed.join(", "))
            }
        }
    }
}

/// One `[[item]]` block.
fn write_item(out: &mut String, number: u32, record: &[u8; RECORD_BYTES], name: &NameText) {
    let kind = item_parameters::record_kind(record);
    let layout = WordLayout::of_kind(kind);
    let _ = writeln!(out, "\n[[item]]\nnumber = {number}");
    let _ = writeln!(out, "name = {}", toml_string(&name.name));
    if !name.tail.is_empty() {
        let _ = writeln!(out, "name_tail = \"{}\"", hex(&name.tail));
    }
    let _ = write!(out, "kind = {kind}");
    if let Some(kind_name) = item_parameters::kind_name(kind) {
        let _ = write!(out, " # {kind_name}");
    }
    out.push('\n');
    for field in item_parameters::record_fields(layout).filter(|field| field.field.name != "kind") {
        let _ = writeln!(
            out,
            "{} = {}",
            field.field.name,
            render(field, field.field.read(record))
        );
    }
    let raw = item_parameters::uncovered(record);
    if raw.iter().any(|&byte| byte != 0) {
        let groups: Vec<String> = raw.chunks(4).map(hex).collect();
        let _ = writeln!(out, "raw = \"{}\"", groups.join(" "));
    }
}

/// The items `numbers` of the decoded tables 23 (records) and 24 (names) as
/// `items.toml` text, in the given order: the inverse of [`parse_items`]
/// with [`apply_item_records`] and [`apply_item_names`], for `lycoris mod
/// diff`. `codec` and `build` are the release's, as for
/// [`apply_item_names`].
pub fn export_items(
    table23: &[u8],
    table24: &[u8],
    numbers: &[u32],
    codec: &GlyphCodec,
    build: GameBuild,
) -> io::Result<String> {
    let mut out = String::from(ITEMS_HEADER);
    for &number in numbers {
        let record: [u8; RECORD_BYTES] = usize::try_from(number)
            .ok()
            .and_then(|number| number.checked_mul(RECORD_BYTES))
            .and_then(|start| table23.get(start..start.checked_add(RECORD_BYTES)?))
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| {
                invalid(format!(
                    "item {number} is outside the item table ({} items)",
                    table23.len() / RECORD_BYTES
                ))
            })?;
        let name = item_names::read_name(table24, number, codec, build)?;
        write_item(&mut out, number, &record, &name);
    }
    Ok(out)
}

/// The items whose record or name differs between a base disc's decoded
/// tables 23 and 24 and a changed disc's, in number order: every whole
/// record of the changed tables that is missing from the base or not the
/// same bytes. What [`export_items`] should write for `lycoris mod diff`.
pub fn changed_items(
    base23: &[u8],
    base24: &[u8],
    changed23: &[u8],
    changed24: &[u8],
    build: GameBuild,
) -> Vec<u32> {
    let stride = item_names::record_bytes(build);
    let differs = |base: &[u8], changed: &[u8], size: usize, item: usize| {
        let range = item * size..(item + 1) * size;
        match changed.get(range.clone()) {
            None => false,
            Some(bytes) => base.get(range) != Some(bytes),
        }
    };
    let count = (changed23.len() / RECORD_BYTES).max(changed24.len() / stride);
    (0..count)
        .filter(|&item| {
            differs(base23, changed23, RECORD_BYTES, item)
                || differs(base24, changed24, stride, item)
        })
        .filter_map(|item| u32::try_from(item).ok())
        .collect()
}
