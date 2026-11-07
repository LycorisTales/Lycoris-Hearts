use crate::reader::Reader;
use std::io;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid EVD offset or payload")
}

fn marker_outside(index: usize, word: u32, offset: usize, payload: usize) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "EVD marker {index} word {word:#010x} addresses byte {offset:#x}, \
             outside the {payload}-byte payload"
        ),
    )
}

pub const ENTRY_OFFSET: usize = 12;

#[derive(Debug)]
pub struct Script<'a> {
    data: &'a [u8],
    pub flags: u32,
    markers: &'a [u8],
}

#[derive(Debug)]
pub struct Instruction<'a> {
    pub offset: usize,
    pub header: u32,
    pub operands: &'a [u8],
}

impl Instruction<'_> {
    pub fn opcode(&self) -> u8 {
        self.header as u8
    }
    pub fn argument(&self) -> u8 {
        (self.header >> 16) as u8
    }
    pub fn keep_going(&self) -> bool {
        self.header & 0x8000_0000 != 0
    }
    pub fn next_offset(&self) -> usize {
        self.offset + 4 + self.operands.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MarkerEntry {
    pub index: usize,

    pub offset: usize,
    /// The command word at that address; the walk classifies this, not the entry.
    pub command: u32,
}

impl MarkerEntry {
    pub fn kind(&self) -> u32 {
        (self.command >> 28) & 7
    }

    pub fn percent_hundredths(&self) -> u32 {
        (self.command >> 8) & 0xf_ffff
    }

    pub fn percent(&self) -> f32 {
        self.percent_hundredths() as f32 / 100.0
    }

    pub fn resume_offset(&self) -> usize {
        self.offset + 4
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MarkerWalkEnd {
    NotWalked,

    TableExhausted,

    Exceeded(MarkerEntry),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MarkerWalk {
    /// The cursor the engine leaves in the slot: the chosen marker's
    /// `resume_offset`, or `ENTRY_OFFSET` when nothing matched.
    pub entry: usize,
    /// The last kind-2 entry at or below the float, if any.
    pub matched: Option<MarkerEntry>,
    /// Table entries whose command word was read before the walk stopped.
    pub examined: usize,
    pub end: MarkerWalkEnd,
}

impl MarkerWalk {
    /// True when the walk ran but left the cursor at the payload start. The
    /// engine reports nothing here; callers that care must say so themselves.
    pub fn walked_without_match(&self) -> bool {
        self.matched.is_none() && self.end != MarkerWalkEnd::NotWalked
    }
}

/// A script parsed from a slice whose bounds are a **tool's**, not the
/// engine's: see [`Script::parse_slice`].
#[derive(Debug)]
pub struct ScriptSlice<'a> {
    /// The script over the trimmed payload. Its commands and marker addresses
    /// are the ones the engine would read from the same bytes.
    pub script: Script<'a>,
    /// Bytes dropped from the end of the slice so the payload is a whole
    /// number of words. Never more than three, and reported rather than
    /// silently absorbed: the slice's length came from a `Kods` slot table, and
    /// a caller comparing extents needs to know the payload it got is shorter
    /// than the one it asked for.
    pub trimmed_bytes: usize,
    /// Every marker-table entry as it stands in the file, in table order,
    /// including the ones that address nothing inside the trimmed payload.
    pub markers: MarkerSurvey,
}

impl<'a> ScriptSlice<'a> {
    /// The trimmed payload the script was parsed over.
    pub fn payload(&self) -> &'a [u8] {
        self.script.payload()
    }

    /// Marker-table entries whose word addresses a byte outside the trimmed
    /// payload — the diagnostic this entry point reports instead of refusing
    /// the whole script. The extent they are measured against is this tool's
    /// slice bound, not an engine one.
    pub fn outside_payload(&self) -> impl Iterator<Item = &SurveyEntry> {
        self.markers
            .entries
            .iter()
            .filter(|entry| !entry.in_payload())
    }

    pub fn resolved_markers(&self) -> impl Iterator<Item = MarkerEntry> + '_ {
        self.markers.entries.iter().filter_map(|entry| {
            Some(MarkerEntry {
                index: entry.index,
                offset: entry.offset,
                command: entry.command?,
            })
        })
    }
}

impl<'a> Script<'a> {
    pub fn parse(data: &'a [u8], max_bytes: usize, max_markers: usize) -> io::Result<Self> {
        if data.len() > max_bytes || !data.len().is_multiple_of(4) {
            return Err(invalid());
        }
        let reader = Reader::new(data);
        if reader.bytes(0, 4).map_err(|_| invalid())? != b"EVD\x01" {
            return Err(invalid());
        }
        let flags = reader.u32(4).map_err(|_| invalid())?;
        let markers = marker_table(data, max_markers)?.1;
        let script = Self {
            data,
            flags,
            markers,
        };
        // Validate addresses, not command semantics or instruction boundaries.
        for index in 0..script.marker_count() {
            script.marker(index)?;
        }
        Ok(script)
    }

    pub fn parse_slice(
        data: &'a [u8],
        max_bytes: usize,
        max_markers: usize,
    ) -> io::Result<ScriptSlice<'a>> {
        if data.len() > max_bytes {
            return Err(invalid());
        }
        let words = data.len() & !3;
        let trimmed_bytes = data.len() - words;
        let data = data.get(..words).ok_or_else(invalid)?;
        let reader = Reader::new(data);
        if reader.bytes(0, 4).map_err(|_| invalid())? != b"EVD\x01" {
            return Err(invalid());
        }
        let flags = reader.u32(4).map_err(|_| invalid())?;
        let (table_word_offset, markers) = marker_table(data, max_markers)?;
        Ok(ScriptSlice {
            script: Self {
                data,
                flags,
                markers,
            },
            trimmed_bytes,
            markers: survey(data, table_word_offset, markers)?,
        })
    }

    /// The bytes this script was parsed over.
    pub fn payload(&self) -> &'a [u8] {
        self.data
    }

    pub fn marker_count(&self) -> usize {
        self.markers.len() / 4
    }

    /// GetMarkerAddress2E57D0 compares an unsigned index and uses file-relative
    /// word offsets. Marker values need not be unique or point to opcodeF0.
    pub fn marker(&self, index: usize) -> io::Result<Option<usize>> {
        Ok(self.marker_entry(index)?.map(|entry| entry.offset))
    }

    pub fn marker_entry(&self, index: usize) -> io::Result<Option<MarkerEntry>> {
        if index >= self.marker_count() {
            return Ok(None);
        }
        let word = Reader::new(self.markers)
            .u32(index * 4)
            .map_err(|_| invalid())?;
        let offset = (word as usize)
            .checked_mul(4)
            .ok_or_else(|| marker_outside(index, word, usize::MAX, self.data.len()))?;
        let command = Reader::new(self.data)
            .u32(offset)
            .map_err(|_| marker_outside(index, word, offset, self.data.len()))?;
        Ok(Some(MarkerEntry {
            index,
            offset,
            command,
        }))
    }

    pub fn entry_walk(&self, schedule_percent: f32) -> io::Result<MarkerWalk> {
        if schedule_percent == 0.0 {
            return Ok(MarkerWalk {
                entry: ENTRY_OFFSET,
                matched: None,
                examined: 0,
                end: MarkerWalkEnd::NotWalked,
            });
        }
        let mut matched: Option<MarkerEntry> = None;
        let mut examined = 0usize;
        let mut index = 0usize;
        let end = loop {
            let Some(entry) = self.marker_entry(index)? else {
                break MarkerWalkEnd::TableExhausted;
            };
            examined += 1;
            if entry.kind() == 2 {
                if entry.percent() <= schedule_percent {
                    matched = Some(entry);
                } else {
                    break MarkerWalkEnd::Exceeded(entry);
                }
            }
            index += 1;
        };
        Ok(MarkerWalk {
            entry: matched.map_or(ENTRY_OFFSET, |entry| entry.resume_offset()),
            matched,
            examined,
            end,
        })
    }

    /// StepProcess2E33A0 consumes the header first. Opcodes >=F0 do not use
    /// the encoded operand count for ordinary advancement.
    /// USA StepProcess 2C59D0..2C5A08 decodes whatever word SCR+0C names in
    /// the loaded script, so a jump below `ENTRY_OFFSET` reads the "EVD\x01",
    /// flags and marker-table words as commands; only the buffer bounds it.
    pub fn instruction(&self, offset: usize) -> io::Result<Instruction<'a>> {
        if !offset.is_multiple_of(4) {
            return Err(invalid());
        }
        let reader = Reader::new(self.data);
        let header = reader.u32(offset).map_err(|_| invalid())?;
        let count = if header as u8 >= 0xf0 {
            0
        } else {
            ((header >> 8) & 255) as usize
        };
        let start = offset.checked_add(4).ok_or_else(invalid)?;
        let operands = reader.bytes(start, count * 4).map_err(|_| invalid())?;
        Ok(Instruction {
            offset,
            header,
            operands,
        })
    }
}

/// The word offset at `+0x08` and the borrowed entry words behind it.
fn marker_table(data: &[u8], max_markers: usize) -> io::Result<(u32, &[u8])> {
    let reader = Reader::new(data);
    let table = reader.u32(8).map_err(|_| invalid())?;
    if table == 0 {
        return Ok((0, &data[0..0]));
    }
    let offset = (table as usize).checked_mul(4).ok_or_else(invalid)?;
    let count = usize::from(reader.u16(offset).map_err(|_| invalid())?);
    if count > max_markers {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("EVD marker count {count} exceeds the {max_markers} entry limit"),
        ));
    }
    let start = offset.checked_add(4).ok_or_else(invalid)?;
    let words = reader
        .bytes(start, count.checked_mul(4).ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    Ok((table, words))
}

/// One marker-table entry as it stands in the file, whether or not it addresses
/// the payload. Censuses need every row; `Script::parse` still refuses a script
/// that carries an out-of-payload entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SurveyEntry {
    pub index: usize,
    /// The raw table word: a file-relative word offset.
    pub word: u32,
    /// `word * 4`, saturated; compare with `payload_bytes` for containment.
    pub offset: usize,
    /// The command word, absent when the entry lies outside the payload.
    pub command: Option<u32>,
}

impl SurveyEntry {
    pub fn in_payload(&self) -> bool {
        self.command.is_some()
    }
    /// `(word >> 28) & 7` of the addressed command, when it is readable.
    pub fn kind(&self) -> Option<u32> {
        self.command.map(|word| (word >> 28) & 7)
    }
}

/// A marker table read without rejecting the script, for corpus reports and for
/// naming what `Script::parse` refused.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MarkerSurvey {
    pub payload_bytes: usize,
    /// The word offset stored at `+0x08`; zero means no table at all.
    pub table_word_offset: u32,
    pub entries: Vec<SurveyEntry>,
}

/// Read marker entries leniently while enforcing header, table-offset and entry-count bounds.
/// Missing bytes remain errors.
pub fn survey_markers(data: &[u8], max_markers: usize) -> io::Result<MarkerSurvey> {
    if Reader::new(data).bytes(0, 4).map_err(|_| invalid())? != b"EVD\x01" {
        return Err(invalid());
    }
    let (table_word_offset, words) = marker_table(data, max_markers)?;
    survey(data, table_word_offset, words)
}

/// Resolve an already bounded table's entry words against `data`. Shared by
/// [`survey_markers`] and [`Script::parse_slice`] so the two cannot disagree
/// about what "outside the payload" means.
fn survey(data: &[u8], table_word_offset: u32, words: &[u8]) -> io::Result<MarkerSurvey> {
    let reader = Reader::new(words);
    let payload = Reader::new(data);
    let mut entries = Vec::new();
    entries
        .try_reserve_exact(words.len() / 4)
        .map_err(io::Error::other)?;
    for index in 0..words.len() / 4 {
        let word = reader.u32(index * 4).map_err(|_| invalid())?;
        let offset = (word as usize).saturating_mul(4);
        entries.push(SurveyEntry {
            index,
            word,
            offset,
            command: payload.u32(offset).ok(),
        });
    }
    Ok(MarkerSurvey {
        payload_bytes: data.len(),
        table_word_offset,
        entries,
    })
}

/// Bounds for the container walk. Every one of these is a tool policy, not an
/// engine constant: the engine reaches a script through a known table, never by
/// searching containers.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct ScanLimits {
    pub depth: usize,
    pub decoded_bytes: usize,
    pub blocks: usize,
    pub records: usize,
}

impl Default for ScanLimits {
    fn default() -> Self {
        Self {
            depth: 8,
            decoded_bytes: 64 * 1024 * 1024,
            blocks: 4096,
            records: 100_000,
        }
    }
}

/// A container the walk could not descend into, with the reason. A census must
/// report these rather than record "no scripts here".
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SkippedContainer {
    pub path: String,
    pub reason: String,
}

pub fn scan_containers(
    bytes: &[u8],
    limits: &ScanLimits,
    visit: &mut dyn FnMut(&str, &[u8]),
) -> Vec<SkippedContainer> {
    let mut skipped = Vec::new();
    // A record sequence is a file that itself begins with a record. Anything
    // else is left alone rather than swept for magic inside unrelated data.
    if !is_record(bytes) {
        return skipped;
    }
    let mut offset = 0usize;
    let mut record = 0usize;
    while offset + 4 <= bytes.len() {
        let Some(tail) = bytes.get(offset..) else {
            break;
        };
        if !is_record(tail) {
            offset += 4;
            continue;
        }
        let path = if offset == 0 {
            String::new()
        } else {
            format!("+{offset:#x}")
        };
        let consumed = descend(tail, &path, 0, limits, visit, &mut skipped);
        record += 1;
        if record >= limits.records {
            skipped.push(SkippedContainer {
                path,
                reason: "record sequence exceeds the walk record limit".to_owned(),
            });
            break;
        }
        offset += consumed.max(4).next_multiple_of(4);
    }
    skipped
}

fn is_record(bytes: &[u8]) -> bool {
    matches!(bytes.get(..4), Some(b"Kods" | b"EVD\x01"))
        || matches!(bytes.get(..3), Some(b"SLZ" | b"SLE"))
}

/// Returns the bytes this record consumes, so the sequence walk knows where the
/// next record can start. An EVD payload has no encoded length, so it consumes
/// everything it was given.
fn descend(
    bytes: &[u8],
    path: &str,
    depth: usize,
    limits: &ScanLimits,
    visit: &mut dyn FnMut(&str, &[u8]),
    skipped: &mut Vec<SkippedContainer>,
) -> usize {
    let mut skip = |reason: String| {
        skipped.push(SkippedContainer {
            path: path.to_owned(),
            reason,
        });
        bytes.len()
    };
    if depth > limits.depth {
        return skip("container nesting exceeds the walk depth limit".to_owned());
    }
    match bytes.get(..4) {
        Some(b"EVD\x01") => {
            visit(path, bytes);
            bytes.len()
        }
        Some(b"Kods") => {
            let kods = match crate::kods::Kods::parse(bytes, 0) {
                Ok(kods) => kods,
                Err(error) => return skip(error.to_string()),
            };
            let mut live = Vec::new();
            for index in 0..kods.count {
                match kods.internal_address(index) {
                    Ok(Some(address)) => live.push((index, address)),
                    Ok(None) => {}
                    Err(error) => return skip(error.to_string()),
                }
            }
            let mut distinct: Vec<usize> = live.iter().map(|&(_, address)| address).collect();
            distinct.sort_unstable();
            distinct.dedup();
            let mut consumed = kods.payload_offset;
            // Aliased slots are one payload, visited once and named by its
            // lowest slot, not one visit per alias.
            for &address in &distinct {
                let index = live
                    .iter()
                    .find(|&&(_, other)| other == address)
                    .map_or(0, |&(index, _)| index);
                let end = distinct
                    .iter()
                    .copied()
                    .find(|&other| other > address)
                    .unwrap_or(bytes.len());
                let Some(member) = bytes.get(address..end) else {
                    skipped.push(SkippedContainer {
                        path: format!("{path}/k{index}"),
                        reason: "Kods member extent outside the container".to_owned(),
                    });
                    continue;
                };
                let used = descend(
                    member,
                    &format!("{path}/k{index}"),
                    depth + 1,
                    limits,
                    visit,
                    skipped,
                );
                consumed = consumed.max(address.saturating_add(used));
            }
            consumed.min(bytes.len())
        }
        _ if matches!(bytes.get(..3), Some(b"SLZ" | b"SLE")) => {
            match crate::slz::decode_chain(bytes, limits.decoded_bytes, limits.blocks) {
                Ok(blocks) => {
                    for (index, block) in blocks.iter().enumerate() {
                        descend(
                            block,
                            &format!("{path}/z{index}"),
                            depth + 1,
                            limits,
                            visit,
                            skipped,
                        );
                    }
                    encoded_length(bytes, blocks.len()).unwrap_or(bytes.len())
                }
                Err(error) => skip(error.to_string()),
            }
        }
        _ => bytes.len(),
    }
}

/// Encoded length of an already validated SLZ chain of `blocks` links.
fn encoded_length(bytes: &[u8], blocks: usize) -> Option<usize> {
    let mut offset = 0usize;
    for _ in 0..blocks {
        let header = crate::slz::Header::parse(bytes.get(offset..)?).ok()?;
        let end = offset
            .checked_add(16)?
            .checked_add(header.compressed_size as usize)?;
        if header.next_delta == 0 {
            return Some(end.min(bytes.len()));
        }
        offset = offset.checked_add(header.next_delta as usize)?;
    }
    None
}
