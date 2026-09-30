use lycoris_formats::{
    build,
    paf::{self, Limits, Paf, PafArchive},
    source::{DEFAULT_READ_LIMIT, open_source},
};
use serde_json::{Value, json};
use std::{error::Error, fs::OpenOptions, io::Write, path::Path};

/// The decode budget one archive is allowed. The largest shipped archive is
/// under 300 KiB; this is the refusal point, not a target.
const BUDGET: usize = 8 * 1024 * 1024;

fn open(game_path: &Path) -> Result<(Value, Vec<PafArchive>), Box<dyn Error>> {
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let identity = build::identify(source.as_ref())?;
    let archives = paf::read_archives(source.as_ref(), BUDGET)?;
    source.validate_revision(&revision)?;
    Ok((serde_json::to_value(&identity)?, archives))
}

fn write_json(output: &Path, document: &Value) -> Result<(), Box<dyn Error>> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)
        .map_err(|error| format!("refusing to write {}: {error}", output.display()))?;
    file.write_all(serde_json::to_string_pretty(document)?.as_bytes())?;
    file.write_all(b"\n")?;
    Ok(())
}

/// One member, as far as the reader got with it.
fn member_json(index: usize, offset: usize, paf: &Paf) -> Value {
    json!({
        "index": index,
        "offset": offset,
        "attribute": paf.attribute,
        "unknown_06": paf.unknown,
        "duration": paf.duration,
        "primitives": paf.primitive_count,
        "blocks": paf.blocks.len(),
        "records": paf.blocks.iter().map(|b| b.records.len()).sum::<usize>(),
        "bytes": paf.end - paf.offset,
        "last_block_words": paf.last_block_words,
        "last_block_agrees": paf.last_block_agrees(),
        "back_links_agree": paf.back_links_agree(),
        "timestamps_ascend": paf.timestamps_ascend(),
        "primitive_indices_in_range": paf.primitive_indices_in_range(),
        "command_slots": slot_histogram(paf),
    })
}

/// How often each command slot appears, so an undecoded slot is visible in the
/// corpus rather than assumed absent.
fn slot_histogram(paf: &Paf) -> Vec<u64> {
    let mut counts = vec![0u64; paf::MASK_SLOTS];
    for block in &paf.blocks {
        for record in &block.records {
            for command in &record.commands {
                if let Some(entry) = counts.get_mut(command.slot) {
                    *entry += 1;
                }
            }
        }
    }
    counts
}

// ------------------------------------------------------------- paf-inspect --

pub fn inspect(game_path: &Path, index: usize, output: &Path) -> Result<(), Box<dyn Error>> {
    let (identity, archives) = open(game_path)?;
    let archive = archives
        .iter()
        .find(|a| a.id as usize == index)
        .ok_or_else(|| format!("no PAF archive with id {index} on this source"))?;
    let kods = archive.kods()?;
    let limits = Limits::default();
    let mut members = Vec::new();
    for slot in 0..kods.count {
        let Some(offset) = kods.internal_address(slot)? else {
            continue;
        };
        match Paf::parse(&archive.bytes, offset, &limits) {
            Ok(paf) => {
                let mut value = member_json(slot, offset, &paf);
                if let Value::Object(map) = &mut value {
                    map.insert("blocks_detail".into(), serde_json::to_value(&paf.blocks)?);
                }
                members.push(value);
            }
            Err(error) => members.push(json!({
                "index": slot,
                "offset": offset,
                "error": error.to_string(),
            })),
        }
    }
    let document = json!({
        "format": "PAF1 primitive animation (disc file 203)",
        "identity": identity,
        "archive": {
            "id": archive.id,
            "disc_file": paf::PAF_DISC_FILE,
            "span": [archive.span.start, archive.span.end],
            "decoded_bytes": archive.bytes.len(),
            "kods_slots": kods.count,
        },
        "members": members,
        "notes": [
            "A PAF slot is a resident Kods archive and the index is a Kods member: get paf address hands [fileobj+0x14] to get kods address.",
            "load primitive loads PAF id 2 into slot 3, so the talk cursor's mode is the member index (cursor animation) and the balloon is members 3 and 4 (create balloon).",
            "Command operands are preserved verbatim; nothing here allocates a \
             primitive, resolves a texture page or draws.",
        ],
    });
    write_json(output, &document)?;
    println!(
        "{}",
        json!({
            "output": output.display().to_string(),
            "archive": archive.id,
            "members": kods.count,
        })
    );
    Ok(())
}

// -------------------------------------------------------- paf-corpus-check --

pub fn corpus_check(game_path: &Path, report: Option<&Path>) -> Result<(), Box<dyn Error>> {
    let (identity, archives) = open(game_path)?;
    let limits = Limits::default();
    let mut archive_reports = Vec::new();
    let mut totals = Totals::default();
    for archive in &archives {
        let kods = archive.kods()?;
        let mut members = Vec::new();
        let mut failures = Vec::new();
        let mut live = 0usize;
        for slot in 0..kods.count {
            let Some(offset) = kods.internal_address(slot)? else {
                continue;
            };
            live += 1;
            match Paf::parse(&archive.bytes, offset, &limits) {
                Ok(paf) => {
                    totals.absorb(&paf);
                    members.push(member_json(slot, offset, &paf));
                }
                Err(error) => {
                    totals.failed += 1;
                    failures.push(
                        json!({ "index": slot, "offset": offset, "error": error.to_string() }),
                    );
                }
            }
        }
        totals.archives += 1;
        totals.live_members += live;
        archive_reports.push(json!({
            "id": archive.id,
            "span": [archive.span.start, archive.span.end],
            "decoded_bytes": archive.bytes.len(),
            "kods_slots": kods.count,
            "live_members": live,
            "members": members,
            "failures": failures,
        }));
    }
    let document = json!({
        "format": "PAF1 corpus (disc file 203 via the data centre index)",
        "identity": identity,
        "totals": totals.to_json(),
        "archives": archive_reports,
        "notes": [
            "Every live Kods member of every archive the index reaches is parsed; a \
             member that is not PAF1 is a failure, not a skip.",
            "last_block_agrees checks header +0x0C against the forward walk's final block: change frame uses it as the reverse entry point.",
            "primitive_indices_in_range is a report, not a refusal: Run writes an out-of-range record to a stack scratch primitive and still consumes its operands.",
        ],
    });
    match report {
        Some(path) => {
            write_json(path, &document)?;
            println!(
                "{}",
                json!({ "report": path.display().to_string(), "totals": totals.to_json() })
            );
        }
        None => println!("{}", serde_json::to_string_pretty(&document)?),
    }
    if totals.failed != 0 {
        return Err(format!("{} PAF members failed to parse", totals.failed).into());
    }
    Ok(())
}

#[derive(Default)]
struct Totals {
    archives: usize,
    live_members: usize,
    parsed: usize,
    failed: usize,
    blocks: usize,
    records: usize,
    commands: usize,
    slot_counts: Vec<u64>,
    last_block_disagreements: usize,
    back_link_disagreements: usize,
    timestamp_disagreements: usize,
    out_of_range_primitives: usize,
}
impl Totals {
    fn absorb(&mut self, paf: &Paf) {
        if self.slot_counts.is_empty() {
            self.slot_counts = vec![0; paf::MASK_SLOTS];
        }
        self.parsed += 1;
        self.blocks += paf.blocks.len();
        for block in &paf.blocks {
            self.records += block.records.len();
            for record in &block.records {
                self.commands += record.commands.len();
                for command in &record.commands {
                    if let Some(entry) = self.slot_counts.get_mut(command.slot) {
                        *entry += 1;
                    }
                }
            }
        }
        if !paf.last_block_agrees() {
            self.last_block_disagreements += 1;
        }
        if !paf.back_links_agree() {
            self.back_link_disagreements += 1;
        }
        if !paf.timestamps_ascend() {
            self.timestamp_disagreements += 1;
        }
        if !paf.primitive_indices_in_range() {
            self.out_of_range_primitives += 1;
        }
    }
    fn to_json(&self) -> Value {
        json!({
            "archives": self.archives,
            "live_members": self.live_members,
            "parsed": self.parsed,
            "failed": self.failed,
            "blocks": self.blocks,
            "records": self.records,
            "commands": self.commands,
            "command_slots": self.slot_counts,
            "last_block_disagreements": self.last_block_disagreements,
            "back_link_disagreements": self.back_link_disagreements,
            "timestamp_disagreements": self.timestamp_disagreements,
            "members_with_out_of_range_primitives": self.out_of_range_primitives,
        })
    }
}
