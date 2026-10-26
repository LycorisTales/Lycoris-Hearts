//! `rmf-decode` and `rmf-corpus-check`.
//!
//! Decoding is done by `lycoris_formats::rmf`; this module only resolves inputs,
//! chooses the build-qualified header layout, and aggregates. The glyph table is
//! always passed explicitly, and the English one is legacy-derived: every report
//! carries its provenance so no consumer mistakes it for engine evidence.
use lycoris_assets::map_archive::PreparedMapArchive;
use lycoris_core::GameBuild;
use lycoris_formats::{
    kods::Kods,
    rmf::{self, GlyphTable, Limits, Options, PacketEnd, Rmf, TableBase, Token},
    slz,
    source::{DEFAULT_READ_LIMIT, open_source},
    vfs::Vfs,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    error::Error,
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
};

/// Container traversal budgets. Anything that needs more is a finding.
const DECODE_LIMIT: usize = 64 * 1024 * 1024;
const SLZ_BLOCK_LIMIT: usize = 256;
const CONTAINER_DEPTH: usize = 6;
/// Failure rows kept verbatim; the count is always exact.
const FAILURE_ROWS: usize = 400;
/// Distinct histogram keys retained; the totals are always exact.
const HISTOGRAM_ROWS: usize = 64;
/// Map ids whose slot-6 packet 0 the audit names as the map-name fixture.
const MAP_NAME_FIXTURES: [u32; 4] = [312, 424, 754, 506];

fn table_base(build: GameBuild) -> TableBase {
    match build {
        GameBuild::Japan => TableBase::Japanese,
        _ => TableBase::English,
    }
}

fn glyph_table(build: GameBuild) -> Result<GlyphTable, Box<dyn Error>> {
    // The Japanese release uses a different, release-specific table. Decoding
    // structure with an empty table reports the words untranslated instead of
    // guessing at characters outside the reviewed mapping.
    match build {
        GameBuild::Japan => Ok(GlyphTable::empty()),
        _ => Ok(rmf::english_glyph_table()?),
    }
}

fn glyph_provenance(table: &GlyphTable) -> Value {
    json!({
        "entries": table.len(),
        "build_coverage": table.build_coverage(),
        "source_sha256": table.source_sha256(),
        "provenance": table.provenance(),
    })
}

// -------------------------------------------------------------- rmf-decode --

pub struct DecodeArgs<'a> {
    pub input: &'a str,
    pub output: &'a Path,
    pub game_path: Option<&'a PathBuf>,
    pub find_magic: bool,
    pub japanese_layout: bool,
    /// End the last packet at the payload end instead of the file-local glyph block.
    pub payload_end: bool,
    /// Decode structure only, claiming no character identity for any word.
    pub no_glyph_table: bool,
    pub inspect_text: bool,
}

pub fn decode(args: DecodeArgs<'_>) -> Result<(), Box<dyn Error>> {
    let (bytes, build) = match args.game_path {
        Some(game_path) => {
            let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
            let revision = source.revision()?;
            let build = lycoris_formats::build::identify(source.as_ref())?.build;
            let data = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize)
                .read(&args.input.parse()?)?;
            source.validate_revision(&revision)?;
            (data, build)
        }
        None => (std::fs::read(args.input)?, GameBuild::Unknown),
    };
    let bytes = if args.find_magic {
        let at = rmf::find_magic(&bytes).ok_or("RMF1 magic not found in the input")?;
        bytes.get(at..).unwrap_or_default().to_vec()
    } else {
        bytes
    };

    let options = Options {
        table_base: if args.japanese_layout {
            TableBase::Japanese
        } else {
            table_base(build)
        },
        packet_end: if args.payload_end {
            PacketEnd::PayloadEnd
        } else {
            PacketEnd::LocalGlyphBlock
        },
    };
    // The offset-table base and the character table are independent choices:
    // 57 USA map files use the 0x14 base and still carry English-table ids.
    let glyphs = if args.no_glyph_table {
        GlyphTable::empty()
    } else {
        glyph_table(build)?
    };
    let rmf = Rmf::parse(&bytes, options, Limits::default(), &glyphs)?;

    let mut document = serde_json::to_value(&rmf)?;
    let object = document
        .as_object_mut()
        .ok_or("decoded RMF did not serialise as an object")?;
    object.insert("build".into(), serde_json::to_value(build)?);
    object.insert("glyph_table".into(), glyph_provenance(&glyphs));
    object.insert(
        "byte_exact_reconstruction".into(),
        json!(rmf.reconstruct().map(|out| out == bytes).unwrap_or(false)),
    );
    if args.inspect_text {
        // Heuristic inspection output, kept under its own key so it can never be
        // mistaken for the decoded command stream.
        let runs: Vec<Value> = rmf
            .packets
            .iter()
            .map(|packet| {
                json!({
                    "packet": packet.index,
                    "text_runs": rmf::inspect_text_runs(packet.raw, &glyphs, 3),
                })
            })
            .collect();
        object.insert(
            "inspection".into(),
            json!({
                "note": "heuristic glyph-run scan of both byte alignments; not message semantics",
                "packets": runs,
            }),
        );
    }

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(args.output)
        .map_err(|error| format!("refusing to write {}: {error}", args.output.display()))?;
    file.write_all(serde_json::to_string_pretty(&document)?.as_bytes())?;
    file.write_all(b"\n")?;
    println!(
        "{}",
        json!({
            "output": args.output.display().to_string(),
            "packets": rmf.header.packet_count,
            "bytes": bytes.len(),
        })
    );
    Ok(())
}

// -------------------------------------------------------- rmf-corpus-check --

#[derive(Default)]
struct Report {
    files: usize,
    files_by_origin: BTreeMap<String, usize>,
    packets: usize,
    present_packets: usize,
    missing_packets: usize,
    aliased_packets: usize,
    packets_without_body: usize,
    packets_with_incomplete_table: usize,
    speaker_table_entries: usize,
    tokens: usize,
    glyph_tokens: usize,
    record_tokens: usize,
    word_tokens: usize,
    trailing_byte_tokens: usize,
    truncated_records: usize,
    glyphs_shadowing_records: usize,
    /// Words with no character identity in the supplied table. For the Japanese
    /// release this is every text word: reported, never guessed at.
    untranslated_words: usize,
    untranslated_word_ids: BTreeMap<u16, usize>,
    /// `(word >> 14) & 3` for every word token. Source 2 is the file's own
    /// trailing glyph block and source 3 font-file member 0; neither has a
    /// character identity anywhere on the disc, so both are reported, not read.
    untranslated_by_glyph_source: BTreeMap<u8, usize>,
    glyphs_by_source: BTreeMap<u8, usize>,
    callbacks: BTreeMap<String, usize>,
    text_records: BTreeMap<String, usize>,
    /// Records whose `(opcode, subcode)` pair has no text-record name.
    unnamed_records: BTreeMap<String, usize>,
    /// Dispatch slots the legacy table marks `Err`.
    error_dispatch: BTreeMap<String, usize>,
    header_version_words: BTreeMap<u32, usize>,
    files_with_local_glyph_block: usize,
    gap_count: usize,
    gap_bytes: usize,
    trailing_bytes: usize,
    header_diagnostics: usize,
    reconstruction_mismatches: usize,
    map_names: BTreeMap<String, String>,
    files_by_table_base: BTreeMap<String, usize>,
    /// Files whose offset table only validates at the other documented base.
    alternate_table_base: usize,
    alternate_addresses: Vec<String>,
    /// Map attachment slots that are not compressed blocks at all; ordinary.
    non_block_slots: usize,
    failure_count: usize,
    failures: Vec<Value>,
}

fn bump(map: &mut BTreeMap<String, usize>, key: String) {
    if map.len() < HISTOGRAM_ROWS || map.contains_key(&key) {
        *map.entry(key).or_insert(0) += 1;
    } else {
        *map.entry("(other)".into()).or_insert(0) += 1;
    }
}

impl Report {
    fn fail(&mut self, origin: &str, address: &str, error: String) {
        self.failure_count += 1;
        if self.failures.len() < FAILURE_ROWS {
            self.failures
                .push(json!({"origin": origin, "address": address, "error": error}));
        }
    }

    fn absorb_tokens(&mut self, tokens: &[Token<'_>]) {
        for token in tokens {
            self.tokens += 1;
            match token {
                Token::Glyph(glyph) => {
                    self.glyph_tokens += 1;
                    *self.glyphs_by_source.entry(glyph.glyph_source).or_insert(0) += 1;
                    if glyph.shadows_record {
                        self.glyphs_shadowing_records += 1;
                    }
                }
                Token::Word(word) => {
                    self.word_tokens += 1;
                    self.untranslated_words += 1;
                    *self
                        .untranslated_by_glyph_source
                        .entry(word.glyph_source)
                        .or_insert(0) += 1;
                    if self.untranslated_word_ids.len() < HISTOGRAM_ROWS * 8 {
                        *self.untranslated_word_ids.entry(word.word).or_insert(0) += 1;
                    }
                }
                Token::TrailingByte(_) => self.trailing_byte_tokens += 1,
                Token::Record(record) => {
                    self.record_tokens += 1;
                    if record.truncated {
                        self.truncated_records += 1;
                    }
                    if let Some(name) = record.callback_name {
                        bump(&mut self.callbacks, name.to_owned());
                        if name == "Err" {
                            let key = format!("{:#04x}", record.dispatch_index.unwrap_or(0));
                            bump(&mut self.error_dispatch, key);
                        }
                    }
                    match record.text_name {
                        Some(name) => bump(&mut self.text_records, name.to_owned()),
                        None => bump(
                            &mut self.unnamed_records,
                            format!("{:02x}:{:02x}", record.opcode, record.subcode),
                        ),
                    }
                    if let Some(rmf::FieldValue::Tokens(nested)) =
                        record.callback_fields.get("payload_tokens")
                    {
                        self.absorb_tokens(nested.as_slice());
                    }
                }
            }
        }
    }

    fn absorb(&mut self, origin: &str, rmf: &Rmf<'_>, bytes: &[u8]) {
        self.files += 1;
        *self.files_by_origin.entry(origin.to_owned()).or_insert(0) += 1;
        *self
            .header_version_words
            .entry(rmf.header.unknown_04)
            .or_insert(0) += 1;
        if rmf.header.unknown_08 != 0 {
            self.files_with_local_glyph_block += 1;
        }
        self.header_diagnostics += rmf.diagnostics.len() + rmf.reads_past_payload.len();
        self.gap_count += rmf.gaps.len();
        self.gap_bytes += rmf.gaps.iter().map(|gap| gap.size).sum::<usize>();
        self.trailing_bytes += rmf.trailing.len();
        if !matches!(rmf.reconstruct(), Ok(out) if out == bytes) {
            self.reconstruction_mismatches += 1;
        }
        for packet in &rmf.packets {
            self.packets += 1;
            if packet.offset.is_none() {
                self.missing_packets += 1;
                continue;
            }
            self.present_packets += 1;
            if packet.alias_of.is_some() {
                self.aliased_packets += 1;
            }
            let Some(body) = &packet.body else {
                self.packets_without_body += 1;
                continue;
            };
            if !body.table_complete {
                self.packets_with_incomplete_table += 1;
            }
            self.speaker_table_entries += body.table.len();
            if let Some(tokens) = &body.tokens {
                self.absorb_tokens(tokens);
            }
        }
    }

    /// Built field by field: one `json!` literal this wide exhausts the
    /// macro's own recursion budget.
    fn json(&self, build: &Value, glyphs: &GlyphTable) -> Result<Value, serde_json::Error> {
        let mut out = serde_json::Map::new();
        out.insert(
            "evidence_class".into(),
            Value::from("rmf_container_structure_validation"),
        );
        out.insert("note".into(), Value::from("a packet ends at the next strictly greater offset; the last one ends at the file-local glyph block declared by header words 08/0c when there is one, else at the payload end"));
        out.insert("packet_end_rule".into(), Value::from("local_glyph_block"));
        out.insert("build".into(), serde_json::to_value(build)?);
        out.insert("glyph_table".into(), glyph_provenance(glyphs));
        out.insert("files".into(), self.files.into());
        out.insert(
            "files_by_origin".into(),
            serde_json::to_value(&self.files_by_origin)?,
        );
        out.insert(
            "files_by_table_base".into(),
            serde_json::to_value(&self.files_by_table_base)?,
        );
        out.insert(
            "files_only_valid_at_alternate_table_base".into(),
            self.alternate_table_base.into(),
        );
        out.insert(
            "alternate_table_base_addresses".into(),
            serde_json::to_value(&self.alternate_addresses)?,
        );
        out.insert(
            "files_with_local_glyph_block".into(),
            self.files_with_local_glyph_block.into(),
        );
        out.insert(
            "header_version_words".into(),
            serde_json::to_value(&self.header_version_words)?,
        );
        out.insert("header_diagnostics".into(), self.header_diagnostics.into());
        out.insert("packets".into(), self.packets.into());
        out.insert("present_packets".into(), self.present_packets.into());
        out.insert("missing_packets".into(), self.missing_packets.into());
        out.insert("aliased_packets".into(), self.aliased_packets.into());
        out.insert(
            "packets_without_body".into(),
            self.packets_without_body.into(),
        );
        out.insert(
            "packets_with_incomplete_table".into(),
            self.packets_with_incomplete_table.into(),
        );
        out.insert(
            "speaker_table_entries".into(),
            self.speaker_table_entries.into(),
        );
        out.insert("tokens".into(), self.tokens.into());
        out.insert("glyph_tokens".into(), self.glyph_tokens.into());
        out.insert(
            "glyph_tokens_by_source".into(),
            serde_json::to_value(&self.glyphs_by_source)?,
        );
        out.insert("record_tokens".into(), self.record_tokens.into());
        out.insert("word_tokens".into(), self.word_tokens.into());
        out.insert(
            "trailing_byte_tokens".into(),
            self.trailing_byte_tokens.into(),
        );
        out.insert("truncated_records".into(), self.truncated_records.into());
        out.insert(
            "glyphs_shadowing_records".into(),
            self.glyphs_shadowing_records.into(),
        );
        out.insert("untranslated_words".into(), self.untranslated_words.into());
        out.insert(
            "untranslated_by_glyph_source".into(),
            serde_json::to_value(&self.untranslated_by_glyph_source)?,
        );
        out.insert(
            "untranslated_word_ids".into(),
            serde_json::to_value(&self.untranslated_word_ids)?,
        );
        out.insert("callbacks".into(), serde_json::to_value(&self.callbacks)?);
        out.insert(
            "text_records".into(),
            serde_json::to_value(&self.text_records)?,
        );
        out.insert(
            "unnamed_records".into(),
            serde_json::to_value(&self.unnamed_records)?,
        );
        out.insert(
            "error_dispatch".into(),
            serde_json::to_value(&self.error_dispatch)?,
        );
        out.insert("gap_count".into(), self.gap_count.into());
        out.insert("gap_bytes".into(), self.gap_bytes.into());
        out.insert("trailing_bytes".into(), self.trailing_bytes.into());
        out.insert(
            "reconstruction_mismatches".into(),
            self.reconstruction_mismatches.into(),
        );
        out.insert(
            "map_slots_that_are_not_compressed_blocks".into(),
            self.non_block_slots.into(),
        );
        out.insert(
            "map_name_packets".into(),
            serde_json::to_value(&self.map_names)?,
        );
        out.insert("failure_count".into(), self.failure_count.into());
        out.insert(
            "failure_detail".into(),
            serde_json::to_value(&self.failures)?,
        );
        Ok(Value::Object(out))
    }
}

struct Scan<'a> {
    options: Options,
    limits: Limits,
    glyphs: &'a GlyphTable,
}

/// Recursive container walk: `Kods` members, `SLZ`/`SLE` blocks and any payload
/// that begins `RMF1`. Bounded in depth and in decoded bytes.
fn scan(
    report: &mut Report,
    context: &Scan<'_>,
    origin: &str,
    address: &str,
    data: &[u8],
    depth: usize,
) {
    if depth > CONTAINER_DEPTH || data.len() < 8 {
        return;
    }
    if data.get(..4) == Some(&MAGIC_RMF) {
        // The declared layout is tried first. A file whose offset table does not
        // validate there is retried at the other documented base and counted;
        // the reader itself never guesses, so the retry is visible in the report.
        let primary = Rmf::parse(data, context.options, context.limits, context.glyphs);
        if matches!(&primary, Ok(rmf) if rmf.diagnostics.is_empty()) {
            if let Ok(rmf) = primary {
                *report
                    .files_by_table_base
                    .entry(format!("{:?}", context.options.table_base))
                    .or_insert(0) += 1;
                report.absorb(origin, &rmf, data);
            }
            return;
        }
        let alternate = Options {
            table_base: match context.options.table_base {
                TableBase::English => TableBase::Japanese,
                TableBase::Japanese => TableBase::English,
            },
            ..context.options
        };
        match Rmf::parse(data, alternate, context.limits, context.glyphs) {
            Ok(rmf) if rmf.diagnostics.is_empty() => {
                *report
                    .files_by_table_base
                    .entry(format!("{:?}", alternate.table_base))
                    .or_insert(0) += 1;
                report.alternate_table_base += 1;
                if report.alternate_addresses.len() < HISTOGRAM_ROWS {
                    report.alternate_addresses.push(address.to_owned());
                }
                report.absorb(origin, &rmf, data);
            }
            _ => match primary {
                Ok(rmf) => {
                    *report
                        .files_by_table_base
                        .entry(format!("{:?}", context.options.table_base))
                        .or_insert(0) += 1;
                    report.absorb(origin, &rmf, data);
                }
                Err(error) => report.fail(origin, address, error.to_string()),
            },
        }
        return;
    }
    if data.get(..4) == Some(b"Kods") {
        let archive = match Kods::parse(data, 0) {
            Ok(archive) => archive,
            Err(error) => return report.fail(origin, address, error.to_string()),
        };
        let slices = match archive.internal_slices() {
            Ok(slices) => slices,
            Err(error) => return report.fail(origin, address, error.to_string()),
        };
        for slice in slices {
            let Some(member) = slice
                .offset
                .checked_add(slice.bytes)
                .and_then(|end| data.get(slice.offset..end))
                .filter(|member| !member.is_empty())
            else {
                continue;
            };
            let child = format!("{address}/{}", slice.slot);
            scan(report, context, origin, &child, member, depth + 1);
        }
        return;
    }
    if matches!(data.get(..3), Some(b"SLZ" | b"SLE")) {
        match slz::decode_chain(data, DECODE_LIMIT, SLZ_BLOCK_LIMIT) {
            Ok(blocks) => {
                for (index, block) in blocks.iter().enumerate() {
                    let child = format!("{address}~{index}");
                    scan(report, context, origin, &child, block, depth + 1);
                }
            }
            Err(error) => report.fail(origin, address, error.to_string()),
        }
    }
}

const MAGIC_RMF: [u8; 4] = *b"RMF1";

pub fn corpus_check(game_path: &Path) -> Result<(), Box<dyn Error>> {
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let identity = lycoris_formats::build::identify(source.as_ref())?;
    let glyphs = glyph_table(identity.build)?;
    let context = Scan {
        options: Options {
            table_base: table_base(identity.build),

            packet_end: PacketEnd::LocalGlyphBlock,
        },
        limits: Limits::default(),
        glyphs: &glyphs,
    };
    let mut report = Report::default();

    // Event message files. Disc file 5 slot 0 is the directory of disc file
    // 186's event files and slot 9 that of 187; each entry is an event file
    // whose scripts hold the RMF1 as inner Kods member 1.
    for (index_slot, file) in [(0usize, 186u32), (9usize, 187u32)] {
        if let Err(error) =
            scan_event_file(&mut report, &context, source.as_ref(), index_slot, file)
        {
            report.fail("event", &file.to_string(), error.to_string());
        }
    }

    // Map archives, through the existing preparation machinery. Attachment slot
    // 6 is the map's own message block, whose packet 0 is the map name; every
    // slot's block 0 is still checked so the claim is not restricted by
    // assumption.
    let mut maps = 0usize;
    for map in 0..1000u32 {
        let archive = match PreparedMapArchive::load(source.as_ref(), map, DECODE_LIMIT) {
            Ok(Some(archive)) => archive,
            Ok(None) => continue,
            Err(error) => {
                report.fail("map", &map.to_string(), error.to_string());
                continue;
            }
        };
        for slot in 1..=9usize {
            let address = format!("{map}/{slot}~0");
            let block = match archive.decode_attachment(slot, DECODE_LIMIT) {
                Ok(Some(block)) => block,
                Ok(None) => continue,
                Err(error) => {
                    // A slot that is not a compressed block at all is ordinary
                    // here; only a failed decode of one that is is a finding.
                    if error.to_string().contains("missing SLZ/SLE magic") {
                        report.non_block_slots += 1;
                    } else {
                        report.fail("map", &address, error.to_string());
                    }
                    continue;
                }
            };
            let before = report.files;
            scan(
                &mut report,
                &context,
                "map",
                &address,
                &block,
                CONTAINER_DEPTH - 1,
            );
            if slot == 6 && report.files > before {
                record_map_name(&mut report, &context, map, &block);
            }
        }
        maps += 1;
        if maps.is_multiple_of(100) {
            eprintln!(
                "Scanned {maps} map archives, {} RMF payloads; Ctrl+C cancels",
                report.files
            );
        }
    }

    source.validate_revision(&revision)?;
    println!(
        "{}",
        report.json(&serde_json::to_value(&identity)?, &glyphs)?
    );
    if report.failure_count != 0 {
        return Err("RMF corpus contains decode failures; see the JSON report".into());
    }
    Ok(())
}

/// Slot 6 packet 0 of the four maps the audit names, as decoded text. Recorded
/// for evidence only; the glyph identity is legacy-derived.
fn record_map_name(report: &mut Report, context: &Scan<'_>, map: u32, block: &[u8]) {
    if !MAP_NAME_FIXTURES.contains(&map) {
        return;
    }
    if let Ok(rmf) = Rmf::parse(block, context.options, context.limits, context.glyphs)
        && let Some(text) = packet_text(&rmf, 0)
    {
        report.map_names.insert(map.to_string(), text);
    }
}

/// Concatenated glyph text of one packet's command stream. Inspection output:
/// The engine applies page layout separately from text extraction.
pub fn packet_text(rmf: &Rmf<'_>, index: usize) -> Option<String> {
    let body = rmf.packets.get(index)?.body.as_ref()?;
    let tokens = body.tokens.as_ref()?;
    Some(tokens.iter().map(Token::text).collect())
}

/// Walk one event disc file through its disc-5 directory. Each live external
/// span is one event file; the generic container walk finds the RMF1 inside.
fn scan_event_file(
    report: &mut Report,
    context: &Scan<'_>,
    source: &dyn lycoris_formats::source::AssetSource,
    index_slot: usize,
    file: u32,
) -> Result<(), Box<dyn Error>> {
    let index_disk = lycoris_core::DiskIndex(5);
    let disk = lycoris_core::DiskIndex(file);
    let file_bytes = match source.size(disk) {
        Ok(0) => return Ok(()),
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let index = source.read_range(index_disk, 0, source.size(index_disk)?)?;
    let Some(offset) = Kods::parse(&index, 0)?.internal_address(index_slot)? else {
        return Ok(());
    };
    let tail = index
        .get(offset..)
        .ok_or("event directory offset outside disc file 5")?;
    let directory = if matches!(tail.get(..3), Some(b"SLZ" | b"SLE")) {
        slz::decode_chain(tail, DECODE_LIMIT, SLZ_BLOCK_LIMIT)?
            .into_iter()
            .next()
            .ok_or("empty event directory block")?
    } else {
        tail.to_vec()
    };
    let entries = Kods::parse(&directory, 0)?;
    let mut scanned = 0usize;
    for entry in 0..entries.count.saturating_sub(1) {
        let span = match entries.external_span(entry, file_bytes) {
            Ok(Some(span)) => span,
            Ok(None) => continue,
            Err(error) => {
                report.fail("event", &format!("{file}#{entry}"), error.to_string());
                continue;
            }
        };
        if span.end <= span.start || span.end - span.start > DEFAULT_READ_LIMIT {
            continue;
        }
        let address = format!("{file}#{entry}");
        let data = match source.read_range(disk, span.start, span.end - span.start) {
            Ok(data) => data,
            Err(error) => {
                report.fail("event", &address, error.to_string());
                continue;
            }
        };
        scan(report, context, "event", &address, &data, 0);
        scanned += 1;
        if scanned.is_multiple_of(25) {
            eprintln!(
                "Scanned {scanned} event files of {file}, {} RMF payloads; Ctrl+C cancels",
                report.files
            );
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/rmf_commands/tests.rs"]
mod tests;
