use lycoris_core::DiskIndex;
use lycoris_core::{DiagnosticEvent, EventId, GameBuild, ScriptId};
use lycoris_engine::{
    commands::{
        DecodedCommand,
        request::EngineRequest,
        table::{self, CommandRoute},
    },
    flags::EventFlags,
    interpreter::{Interpreter, ScriptHost, TraceEntry},
    rng::EngineRandom,
};
use lycoris_formats::{kods::Kods, slz, source::AssetSource};
use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

const DECODE_LIMIT: usize = 16 * 1024 * 1024;
/// Datacenter index slot holding the disk-186 external table (`lw a0, 0x8(v1)`).
const LOW_TABLE_SLOT: usize = 0;
/// Datacenter index slot holding the disk-187 external table (`lw a0, 0x2c(v1)`).
const HIGH_TABLE_SLOT: usize = 9;

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// The datacenter's two event-file tables, loaded once.
pub struct EventFiles {
    index: Vec<u8>,
    low: Vec<u8>,
    high: Vec<u8>,
    low_bytes: u64,
    high_bytes: u64,
}

impl EventFiles {
    pub fn load(source: &dyn AssetSource) -> io::Result<Self> {
        let size = source.size(DiskIndex(5))?;
        if size > DECODE_LIMIT as u64 {
            return Err(invalid(
                "datacenter index exceeds the read limit".to_owned(),
            ));
        }
        let index = source.read_range(DiskIndex(5), 0, size)?;
        Kods::parse(&index, 0)?;
        let low_bytes = source.size(DiskIndex(186)).unwrap_or(0);
        let high_bytes = source.size(DiskIndex(187)).unwrap_or(0);
        Ok(Self {
            index,
            low: Vec::new(),
            high: Vec::new(),
            low_bytes,
            high_bytes,
        })
    }

    fn table_base(&self, slot: usize) -> io::Result<usize> {
        Kods::parse(&self.index, 0)?
            .internal_address(slot)?
            .ok_or_else(|| invalid(format!("datacenter index slot {slot} is empty")))
    }

    /// Number of addressable event files in a table. The last entry is the
    /// terminator `external_span` needs, so it is not a file.
    pub fn file_count(&self, high: bool) -> io::Result<usize> {
        let base = self.table_base(if high {
            HIGH_TABLE_SLOT
        } else {
            LOW_TABLE_SLOT
        })?;
        Ok(Kods::parse(&self.index, base)?.count.saturating_sub(1))
    }

    fn disk(&self, high: bool) -> DiskIndex {
        DiskIndex(if high { 187 } else { 186 })
    }

    fn record(
        &mut self,
        source: &dyn AssetSource,
        high: bool,
        file: u32,
    ) -> io::Result<Option<&[u8]>> {
        let base = self.table_base(if high {
            HIGH_TABLE_SLOT
        } else {
            LOW_TABLE_SLOT
        })?;
        let region = if high {
            self.high_bytes
        } else {
            self.low_bytes
        };
        let span = Kods::parse(&self.index, base)?.external_span(file as usize, region)?;
        let Some(span) = span else { return Ok(None) };
        if span.end <= span.start {
            return Ok(None);
        }
        let bytes = source.read_range(self.disk(high), span.start, span.end - span.start)?;
        if high {
            self.high = bytes;
            Ok(Some(&self.high))
        } else {
            self.low = bytes;
            Ok(Some(&self.low))
        }
    }

    /// The scripts an event file holds, as `Kods` member numbers. Member 0 is
    /// absent in every shipped record, so script numbering starts at 1.
    pub fn scripts(
        &mut self,
        source: &dyn AssetSource,
        high: bool,
        file: u32,
    ) -> io::Result<Vec<usize>> {
        let Some(record) = self.record(source, high, file)? else {
            return Ok(Vec::new());
        };
        let kods = Kods::parse(record, 0)?;
        let mut out = Vec::new();
        for slot in 0..kods.count {
            if kods.internal_address(slot)?.is_some() {
                out.push(slot);
            }
        }
        Ok(out)
    }

    /// The `EVD\x01` payload for one `(file, script)` pair.
    pub fn script_payload(
        &mut self,
        source: &dyn AssetSource,
        high: bool,
        file: u32,
        script: u32,
    ) -> io::Result<Option<Arc<[u8]>>> {
        let Some(record) = self.record(source, high, file)? else {
            return Ok(None);
        };
        let kods = Kods::parse(record, 0)?;
        let Some(offset) = (script as usize)
            .lt(&kods.count)
            .then(|| kods.internal_address(script as usize))
            .transpose()?
            .flatten()
        else {
            return Ok(None);
        };
        let block = record
            .get(offset..)
            .ok_or_else(|| invalid("script member outside the record".to_owned()))?;
        let header = slz::Header::parse(block)?;
        let end = 16usize
            .checked_add(header.compressed_size as usize)
            .ok_or_else(|| invalid("SLZ extent overflow".to_owned()))?;
        let payload = block
            .get(16..end)
            .ok_or_else(|| invalid("truncated SLZ member".to_owned()))?;
        let mut scratch = Vec::new();
        let payload = if header.encrypted {
            scratch
                .try_reserve_exact(payload.len())
                .map_err(io::Error::other)?;
            scratch.extend_from_slice(payload);
            slz::decrypt(&mut scratch);
            scratch.as_slice()
        } else {
            payload
        };
        let inner =
            slz::decode_payload(payload, header.mode, header.raw_size as usize, DECODE_LIMIT)?;
        let inner_kods = Kods::parse(&inner, 0)?;
        // Member 0 is the EVD; sizing to the next *distinct* live offset is the
        // aliased-slot rule the container census already settled on.
        let slices = inner_kods.internal_slices()?;
        let Some(entry) = slices.iter().find(|slice| slice.slot == 0) else {
            return Ok(None);
        };
        let bytes = inner
            .get(entry.offset..entry.offset + entry.bytes)
            .ok_or_else(|| invalid("EVD member outside the decoded record".to_owned()))?;
        if bytes.get(..4) != Some(b"EVD\x01") {
            return Ok(None);
        }
        Ok(Some(Arc::from(bytes)))
    }

    pub fn message_payload(
        &mut self,
        source: &dyn AssetSource,
        high: bool,
        file: u32,
        script: u32,
    ) -> io::Result<Option<Arc<[u8]>>> {
        let Some(record) = self.record(source, high, file)? else {
            return Ok(None);
        };
        let kods = Kods::parse(record, 0)?;
        let Some(offset) = (script as usize)
            .lt(&kods.count)
            .then(|| kods.internal_address(script as usize))
            .transpose()?
            .flatten()
        else {
            return Ok(None);
        };
        let block = record
            .get(offset..)
            .ok_or_else(|| invalid("script member outside the record".to_owned()))?;
        let header = slz::Header::parse(block)?;
        let end = 16usize
            .checked_add(header.compressed_size as usize)
            .ok_or_else(|| invalid("SLZ extent overflow".to_owned()))?;
        let payload = block
            .get(16..end)
            .ok_or_else(|| invalid("truncated SLZ member".to_owned()))?;
        let mut scratch = Vec::new();
        let payload = if header.encrypted {
            scratch
                .try_reserve_exact(payload.len())
                .map_err(io::Error::other)?;
            scratch.extend_from_slice(payload);
            slz::decrypt(&mut scratch);
            scratch.as_slice()
        } else {
            payload
        };
        let inner =
            slz::decode_payload(payload, header.mode, header.raw_size as usize, DECODE_LIMIT)?;
        let inner_kods = Kods::parse(&inner, 0)?;
        let slices = inner_kods.internal_slices()?;
        let Some(entry) = slices.iter().find(|slice| slice.slot == 1) else {
            return Ok(None);
        };
        let bytes = inner
            .get(entry.offset..entry.offset + entry.bytes)
            .ok_or_else(|| invalid("message member outside the decoded record".to_owned()))?;
        if bytes.get(..4) != Some(b"RMF1") {
            return Ok(None);
        }
        Ok(Some(Arc::from(bytes)))
    }
}

// ------------------------------------------------- the balloon/bust-up census

/// One selection record found in a shipped packet.
#[derive(Debug, Clone)]
pub struct SelectionRecord {
    pub event: u32,
    pub script: u32,
    pub packet: usize,
    pub offset: usize,
    pub dispatch: u8,
    /// `cmd+0x02`, the timeout word; 0 is the `0xFFFF` sentinel.
    pub timeout: u16,

    pub raw: u8,

    pub options: Vec<(usize, usize)>,

    pub halfwords: u32,
    /// Bytes of packet stream left past the last option terminator.
    pub tail_bytes: usize,
}

pub fn scan_bustup_commands(rmf_evd: &[u8]) -> io::Result<(u64, u64)> {
    use lycoris_formats::evd;
    let script = match evd::Script::parse(rmf_evd, DECODE_LIMIT, 4096) {
        Ok(script) => script,
        Err(_) => return Ok((0, 0)),
    };
    let mut bustups = 0u64;
    let mut visited = 0u64;
    let end = script.payload().len();
    let mut offset = evd::ENTRY_OFFSET;
    while offset + 4 <= end {
        let Ok(instruction) = script.instruction(offset) else {
            break;
        };
        visited += 1;
        if instruction.opcode() == 0x8b {
            bustups += 1;
        }
        let next = instruction.next_offset();
        if next <= offset {
            break;
        }
        offset = next;
    }
    Ok((bustups, visited))
}

pub fn scan_selection_records(
    event: u32,
    script: u32,
    rmf: &[u8],
    out: &mut Vec<SelectionRecord>,
    bustups: &mut std::collections::BTreeMap<u8, u64>,
) -> io::Result<()> {
    use lycoris_engine::message::{balloon, tokens::dispatch_index};
    let glyphs = lycoris_formats::rmf::GlyphTable::empty();
    let parsed = lycoris_formats::rmf::Rmf::parse(
        rmf,
        lycoris_formats::rmf::Options::default(),
        lycoris_formats::rmf::Limits::default(),
        &glyphs,
    )?;
    for (index, entry) in parsed.packets.iter().enumerate() {
        if entry.offset.is_none() {
            continue;
        }
        let raw = entry.raw;
        if raw.len() < 8 {
            continue;
        }
        let speakers = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
        let Some(stream_offset) = 8usize.checked_add(speakers.saturating_mul(4)) else {
            continue;
        };
        if stream_offset >= raw.len() {
            continue;
        }
        let mut pos = stream_offset;
        while pos + 1 < raw.len() {
            let low = raw[pos];
            if low >= 0x10 {
                pos += 2;
                continue;
            }
            let second = raw[pos + 1];
            let size = 2 + usize::from((second >> 4) & 0x0F) * 2;
            let dispatch = dispatch_index(low, second);
            if dispatch == 0x11 {
                *bustups
                    .entry(raw.get(pos + 4).copied().unwrap_or(0))
                    .or_default() += 1;
                out.push(SelectionRecord {
                    event,
                    script,
                    packet: index,
                    offset: pos,
                    dispatch,
                    timeout: 0,
                    raw: raw.get(pos + 4).copied().unwrap_or(0),
                    options: Vec::new(),
                    halfwords: 0,
                    tail_bytes: 0,
                });
            }
            if dispatch == 0x22 || dispatch == 0x24 {
                let timeout = raw
                    .get(pos + 2..pos + 4)
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .unwrap_or(0);
                let flags = raw.get(pos + 4).copied().unwrap_or(0);
                let after = pos + size;
                let (options, end) = if dispatch == 0x24 {
                    balloon::read_options(raw, after, usize::from(flags & balloon::COUNT_MASK))
                } else {
                    (Vec::new(), after)
                };
                out.push(SelectionRecord {
                    event,
                    script,
                    packet: index,
                    offset: pos,
                    dispatch,
                    timeout,
                    raw: flags,
                    options: options.iter().map(|r| (r.start, r.end)).collect(),
                    halfwords: u32::try_from(end.saturating_sub(after) / 2).unwrap_or(u32::MAX),
                    tail_bytes: raw.len().saturating_sub(end),
                });
            }
            pos += size;
        }
    }
    Ok(())
}

/// A host that owns nothing: every world subsystem answers "not mine", so the
/// interpreter records a contextual diagnostic instead of guessing.
struct TraceHost {
    requests: Vec<(String, u8, usize, usize, Vec<u32>)>,
    diagnostics: Vec<DiagnosticEvent>,
    load_script_file: Vec<i32>,
    diagnostic_limit: usize,
    request_limit: usize,
    dropped_diagnostics: u64,
    dropped_requests: u64,

    windows: std::collections::BTreeMap<(u32, i32), (u64, u32, u32)>,
    /// Up to sixteen `(event, script)` pairs per window id, so a report can
    /// name the events a window kind is reachable from.
    window_events: std::collections::BTreeMap<u32, std::collections::BTreeSet<(u32, u32)>>,
    /// The event/script the sweep is stepping, for the census above.
    window_event: (u32, u32),

    effect_characters: EffectCharacterCensus,
}

/// `(character, opcode)` -> `(executions, up to sixteen `(event, script)`
/// pairs)`. See [`TraceHost::effect_characters`].
type EffectCharacterCensus =
    std::collections::BTreeMap<(u32, u8), (u64, std::collections::BTreeSet<(u32, u32)>)>;

impl TraceHost {
    fn new(diagnostic_limit: usize, request_limit: usize) -> Self {
        Self {
            requests: Vec::new(),
            diagnostics: Vec::new(),
            load_script_file: Vec::new(),
            diagnostic_limit,
            request_limit,
            dropped_diagnostics: 0,
            dropped_requests: 0,
            windows: Default::default(),
            window_events: Default::default(),
            window_event: (0, 0),
            effect_characters: Default::default(),
        }
    }
}

impl ScriptHost for TraceHost {
    fn accuracy_policy(&self) -> lycoris_engine::accuracy::AccuracyPolicy {
        // This harness records authored visits for inspection, including
        // commands whose native consumer is missing.
        lycoris_engine::accuracy::AccuracyPolicy::Preview
    }

    fn script_address(
        &mut self,
        _mode: u8,
        _script: u32,
        _character: u16,
        _variant: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(None)
    }

    fn load_script_file(&mut self, id: i32) -> io::Result<()> {
        self.load_script_file.push(id);
        Ok(())
    }

    fn request(&mut self, request: EngineRequest) -> io::Result<()> {
        if let Some(command) = request.command()
            && command.opcode == 0x1b
            && let Ok(dispatch) = lycoris_engine::message::WindowDispatch::decode(command, (0, 0))
        {
            let entry = self
                .windows
                .entry((dispatch.window, dispatch.message))
                .or_insert((0, self.window_event.0, self.window_event.1));
            entry.0 = entry.0.saturating_add(1);
            let seen = self.window_events.entry(dispatch.window).or_default();
            if seen.len() < 16 {
                seen.insert(self.window_event);
            }
        }

        if let Some(command) = request.command()
            && matches!(command.opcode, 0x20 | 0x22)
            && command.argument & 1 != 0
            && let Some(word) = command.operands.first()
        {
            let number = word & 0xFFFF;
            if (4001..=4299).contains(&number) {
                let entry = self
                    .effect_characters
                    .entry((number, command.opcode))
                    .or_default();
                entry.0 = entry.0.saturating_add(1);
                if entry.1.len() < 16 {
                    entry.1.insert(self.window_event);
                }
            }
        }
        if self.requests.len() >= self.request_limit {
            self.dropped_requests = self.dropped_requests.saturating_add(1);
            return Ok(());
        }
        let family = request.family().as_str().to_owned();
        let (opcode, slot, offset, operands) = match request.command() {
            Some(command) => (
                command.opcode,
                0usize,
                command.offset,
                command.operands.clone(),
            ),
            None => (0, 0, 0, Vec::new()),
        };
        self.requests.push((family, opcode, slot, offset, operands));
        Ok(())
    }

    fn diagnostic(&mut self, event: DiagnosticEvent) {
        if self.diagnostics.len() >= self.diagnostic_limit {
            self.dropped_diagnostics = self.dropped_diagnostics.saturating_add(1);
            return;
        }
        self.diagnostics.push(event);
    }
}

fn trace_qualification(entry: &TraceEntry) -> serde_json::Value {
    let command = DecodedCommand {
        offset: entry.offset,
        header: u32::from(entry.opcode)
            | (u32::from(entry.operand_count) << 8)
            | (u32::from(entry.argument) << 16)
            | (u32::from(entry.keep_going) << 31),
        opcode: entry.opcode,
        argument: entry.argument,
        operand_count: entry.operand_count,
        keep_going: entry.keep_going,
        operands: entry.operands.clone(),
    };
    if lycoris_engine::accuracy_guards::known_native_noop(&command) {
        serde_json::json!({ "kind": "known_native_noop" })
    } else if let Some((finding, form)) = lycoris_engine::accuracy_guards::command_gap(&command) {
        serde_json::json!({
            "kind": "requires_consumer_qualification",
            "activation_proven": false,
            "finding": finding,
            "form": form,
        })
    } else {
        serde_json::json!({ "kind": "unclassified" })
    }
}

fn entry_json(entry: &TraceEntry) -> serde_json::Value {
    serde_json::json!({
        "tick": entry.tick,
        "slot": entry.slot,
        "mode": entry.mode,
        "script": entry.script,
        "offset": entry.offset,
        "opcode": entry.opcode,
        "name": entry.name,
        "family": entry.family,
        "argument": entry.argument,
        "operand_count": entry.operand_count,
        "keep_going": entry.keep_going,
        "operands": entry.operands,
        "route": route_name(entry.status),
        "form_qualification": trace_qualification(entry),
        // This host has no World. A route, a guarded form, or an interpreter
        // return value cannot say whether a native consumer applied an effect.
        "consumer_outcome": "unobserved",
        "result": entry.result,
    })
}

fn route_name(route: CommandRoute) -> &'static str {
    match route {
        CommandRoute::ExplicitInterpreter => "explicit_interpreter",
        CommandRoute::GenericWorldOwner => "generic_world_owner",
        CommandRoute::GenericUnowned => "generic_unowned",
        CommandRoute::NativeNoOp => "native_noop",
        CommandRoute::NativeDefaultNoOp => "native_default_noop",
    }
}

fn diagnostic_json(event: &DiagnosticEvent) -> serde_json::Value {
    serde_json::json!({
        "severity": format!("{:?}", event.severity),
        "code": event.code,
        "message": event.message,
        "build": format!("{:?}", event.build),
        "event": event.event.map(|id| id.0),
        "script": event.script.map(|id| id.0),
        "opcode": event.opcode,
        "tick": event.tick.map(|tick| tick.0),
    })
}

fn parse_event(spec: &str) -> Result<(u32, u32), String> {
    let (file, script) = spec
        .split_once('/')
        .ok_or_else(|| format!("expected FILE/SCRIPT, got {spec:?}"))?;
    Ok((
        file.parse::<u32>().map_err(|e| e.to_string())?,
        script.parse::<u32>().map_err(|e| e.to_string())?,
    ))
}

/// The build every diagnostic is stamped with. Identification failure is not
/// fatal here — the interpreter still reports opcodes — but it is reported as
/// `Unknown` rather than assumed.
fn build_of(source: &dyn AssetSource) -> GameBuild {
    lycoris_formats::build::identify(source)
        .map(|identity| identity.build)
        .unwrap_or(GameBuild::Unknown)
}

fn make_interpreter(
    build: GameBuild,
    file: u32,
    script: u32,
    seed: u32,
    debug_block: bool,
) -> Interpreter {
    let mut flags = EventFlags::from_words([0; 256]);
    if debug_block {
        flags.set(lycoris_engine::debug_block::DEBUG_BLOCK_FLAG, true);
    }
    let mut interpreter = Interpreter::new(flags, EngineRandom::from_seed(seed));
    interpreter.context.build = build;
    interpreter.context.event = u16::try_from(file).ok().map(EventId);
    interpreter.context.script = u16::try_from(script).ok().map(ScriptId);
    interpreter
}

fn seed_slot(
    interpreter: &mut Interpreter,
    payload: Arc<[u8]>,
    mode: u8,
    script: u32,
    schedule_percent: f32,
) -> io::Result<()> {
    struct Direct(Option<Arc<[u8]>>);
    impl ScriptHost for Direct {
        fn script_address(
            &mut self,
            _mode: u8,
            _script: u32,
            _character: u16,
            _variant: u16,
        ) -> io::Result<Option<Arc<[u8]>>> {
            Ok(self.0.take())
        }
        fn load_script_file(&mut self, _id: i32) -> io::Result<()> {
            Ok(())
        }
        fn request(&mut self, _request: EngineRequest) -> io::Result<()> {
            Ok(())
        }
        fn diagnostic(&mut self, _event: DiagnosticEvent) {}
    }
    let mut direct = Direct(Some(payload));
    let outcome =
        interpreter.set_script_number(&mut direct, mode, script, 0, 0, schedule_percent)?;
    if outcome.failed {
        return Err(invalid(
            "the entry script could not be installed".to_owned(),
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn trace(
    game_path: &Path,
    event: &str,
    ticks: u32,
    mode: u8,
    schedule_percent: f32,
    seed: u32,
    debug_block: bool,
    report: Option<&PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(path) = report
        && path.exists()
    {
        return Err(format!("refusing to overwrite {}", path.display()).into());
    }
    let (file, script) = parse_event(event)?;
    let source = lycoris_formats::source::open_source(
        game_path,
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let build = build_of(source.as_ref());
    let mut files = EventFiles::load(source.as_ref())?;
    let high = file & 0x8000 != 0;
    let payload = files
        .script_payload(source.as_ref(), high, file & 0x7fff, script)?
        .ok_or_else(|| format!("event {file}/{script} has no EVD payload"))?;
    let payload_bytes = payload.len();
    let payload_scan =
        lycoris_engine::debug_block::scan(&payload, DECODE_LIMIT, 4096).unwrap_or_default();
    let mut interpreter = make_interpreter(build, file, script, seed, debug_block);
    seed_slot(&mut interpreter, payload, mode, script, schedule_percent)?;
    let mut host = TraceHost::new(20_000, 200_000);
    let mut runs = Vec::new();
    let mut error = None;
    for _ in 0..ticks {
        match interpreter.run(&mut host) {
            Ok(run) => {
                runs.push(serde_json::json!({
                    "tick": run.tick,
                    "commands": run.commands,
                    "active": run.active,
                    "blocked": run.blocked,
                    "budget_exhausted": run.budget_exhausted,
                }));
                if run.active.is_empty() {
                    break;
                }
            }
            Err(failure) => {
                error = Some(failure.to_string());
                break;
            }
        }
    }
    let counts = interpreter.opcode_counts();
    let coverage = coverage_json(counts);
    let value = serde_json::json!({
        "tool": "event-trace",
        "accuracy_policy": "preview",
        "game_path": game_path.display().to_string(),
        "build": format!("{build:?}"),
        "event": file,
        "script": script,
        "mode": mode,
        "schedule_percent": schedule_percent,
        "rng_seed": seed,
        "debug_block_flag": lycoris_engine::debug_block::DEBUG_BLOCK_FLAG,
        "debug_block": if debug_block { "on" } else { "off" },
        "debug_blocks": debug_block_trace(&payload_scan, &interpreter),
        "rng_seed_provenance": "Explicit session input; the source runtime seeds its random generator from timer 0 during boot.",
        "payload_bytes": payload_bytes,
        "ticks_requested": ticks,
        "ticks_run": runs.len(),
        "runs": runs,
        "commands": interpreter.trace().iter().map(entry_json).collect::<Vec<_>>(),
        "consumer_outcome_note": "This interpreter-only trace does not observe World consumers. Route and form qualification do not establish fully applied, partially applied, refused, or native no-op outcomes.",
        "commands_dropped": interpreter.trace_dropped(),
        "requests": host
            .requests
            .iter()
            .map(|(family, opcode, slot, offset, operands)| serde_json::json!({
                "family": family, "opcode": opcode, "slot": slot,
                "offset": offset, "operands": operands}))
            .collect::<Vec<_>>(),
        "requests_dropped": host.dropped_requests,
        "load_script_file": host.load_script_file,
        "diagnostics": host.diagnostics.iter().map(diagnostic_json).collect::<Vec<_>>(),
        "diagnostics_dropped": host.dropped_diagnostics,
        "coverage": coverage,
        "error": error,
    });
    emit(&value, report)
}

fn coverage_json(counts: &[u64; 256]) -> serde_json::Value {
    let mut executions_by_route = std::collections::BTreeMap::<&'static str, u64>::new();
    let mut opcodes = serde_json::Map::new();
    for (opcode, &count) in counts.iter().enumerate() {
        if count == 0 {
            continue;
        }
        let row = table::info(opcode as u8);
        *executions_by_route
            .entry(route_name(row.route))
            .or_default() += count;
        opcodes.insert(
            format!("{opcode:#04x}"),
            serde_json::json!({
                "name": row.name,
                "family": row.family.as_str(),
                "route": route_name(row.route),
                "executions": count,
            }),
        );
    }
    serde_json::json!({
        "meaning": "Interpreter visits by opcode route; neither execution nor route establishes native effect completion.",
        "executions_by_route": executions_by_route,
        "distinct_opcodes": opcodes.len(),
        "opcodes": opcodes,
    })
}

fn emit(
    value: &serde_json::Value,
    report: Option<&PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let text = serde_json::to_string_pretty(value)?;
    match report {
        Some(path) => {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, text)?;
        }
        None => println!("{text}"),
    }
    Ok(())
}

fn flag_census_json(census: &lycoris_engine::flags::FlagWriteCensus) -> serde_json::Value {
    fn histogram<K: std::fmt::Display>(
        map: &std::collections::BTreeMap<K, u64>,
    ) -> serde_json::Map<String, serde_json::Value> {
        map.iter()
            .map(|(key, count)| (key.to_string(), serde_json::json!(count)))
            .collect()
    }
    /// A `(selector, is_store)` histogram, split into the two roles.
    fn roles(
        map: &std::collections::BTreeMap<(u32, bool), u64>,
    ) -> serde_json::Map<String, serde_json::Value> {
        let mut store = serde_json::Map::new();
        let mut read = serde_json::Map::new();
        for ((selector, is_store), count) in map {
            let into = if *is_store { &mut store } else { &mut read };
            into.insert(selector.to_string(), serde_json::json!(count));
        }
        let mut out = serde_json::Map::new();
        out.insert("destination".into(), serde_json::Value::Object(store));
        out.insert("source".into(), serde_json::Value::Object(read));
        out
    }
    let values: serde_json::Map<String, serde_json::Value> = census
        .command_10_value
        .iter()
        .map(|(value, count)| (format!("{value:#06x}"), serde_json::json!(count)))
        .collect();
    let triples: Vec<serde_json::Value> = census
        .command_14_triples
        .iter()
        .map(|((operator, destination, source), count)| {
            serde_json::json!({
                "operator": operator,
                "destination_kind": destination,
                "source_kind": source,
                "count": count,
            })
        })
        .collect();
    serde_json::json!({
        "scan": "static, from evd::ENTRY_OFFSET with no branch taken",
        "scripts_scanned": census.scripts,
        "scripts_undecodable": census.undecodable,
        "instructions": census.instructions,
        "command_10": {
            "total": census.command_10,
            "argument_bytes": histogram(&census.command_10_argument),
            "run_lengths": histogram(&census.command_10_count),
            "value_halfwords": values,
            "value_bits_at_or_above_count": census.command_10_value_above_count,
            "runs_past_flag_8191": census.command_10_out_of_range,
            "highest_index": census.command_10_max_index,
        },
        "command_14_kind_0": {
            "stores": census.command_14_flag_store,
            "reads": census.command_14_flag_read,
            "run_lengths": histogram(&census.command_14_flag_count),
            "runs_longer_than_one_word": census.command_14_flag_folded,
            "runs_past_flag_8191": census.command_14_flag_out_of_range,
        },
        "command_14_triples": triples,
        "command_14_selectors": {
            "character_code": roles(&census.command_14_character_code),
            "system_code": roles(&census.command_14_system_code),
            "item_code": roles(&census.command_14_item_code),
            "kind_5": roles(&census.command_14_kind_5),
        },
        "command_0a": {
            "total": census.command_0a,
            "sets_flag": lycoris_engine::flags::GAME_MODE_CHANGED_FLAG,
        },
    })
}

/// One script's flag-8000 gates, kept for the census.
struct ScannedBlocks {
    event: u32,
    script: u32,
    scan: lycoris_engine::debug_block::ScriptScan,
    /// Executed commands whose offset falls inside a guarded block, by opcode.
    executed: std::collections::BTreeMap<u8, u64>,
    executed_unowned_routes: std::collections::BTreeMap<u8, u64>,
}

pub fn sweep(
    game_path: &Path,
    ticks: u32,
    mode: u8,
    seed: u32,
    debug_block: bool,
    report: Option<&PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(path) = report
        && path.exists()
    {
        return Err(format!("refusing to overwrite {}", path.display()).into());
    }
    let source = lycoris_formats::source::open_source(
        game_path,
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let build = build_of(source.as_ref());
    let mut files = EventFiles::load(source.as_ref())?;
    let mut totals = [0u64; 256];

    let mut command_14 = lycoris_engine::interpreter::Command14Counts::default();

    let mut flag_census = lycoris_engine::flags::FlagWriteCensus::default();
    let mut diagnostic_codes: std::collections::BTreeMap<String, u64> = Default::default();
    let mut opcode_diagnostics: std::collections::BTreeMap<String, u64> = Default::default();
    let mut errors = Vec::new();
    let (mut scripts, mut stepped, mut ended) = (0u64, 0u64, 0u64);
    let mut samples: std::collections::BTreeMap<u8, (u32, u32)> = Default::default();

    let mut windows: std::collections::BTreeMap<(u32, i32), (u64, u32, u32)> = Default::default();
    let mut window_events: std::collections::BTreeMap<u32, std::collections::BTreeSet<(u32, u32)>> =
        Default::default();
    // The corpus-wide effect-actor census; see `TraceHost::effect_characters`.
    let mut effect_characters = EffectCharacterCensus::default();

    let mut selections: Vec<SelectionRecord> = Vec::new();
    let mut bustup_modes: std::collections::BTreeMap<u8, u64> = Default::default();
    let (mut bustup_commands, mut bustup_commands_events) =
        (0u64, std::collections::BTreeSet::new());
    let mut bustup_scanned = 0u64;
    // The flag-8000 debug-block census: a static scan of every payload, plus
    // the executed commands inside a block for the scripts that have one.
    let mut blocks: Vec<ScannedBlocks> = Vec::new();
    let mut band_reads: std::collections::BTreeMap<u32, u64> = Default::default();
    let mut band_writes: std::collections::BTreeMap<u32, u64> = Default::default();
    let mut in_block_opcodes: std::collections::BTreeMap<u8, u64> = Default::default();
    let mut out_of_block_opcodes: std::collections::BTreeMap<u8, u64> = Default::default();
    let mut band_accesses: Vec<(u32, u32, lycoris_engine::debug_block::BandAccess)> = Vec::new();
    for high in [false, true] {
        let count = files.file_count(high).unwrap_or(0);
        for file in 0..count as u32 {
            let members = match files.scripts(source.as_ref(), high, file) {
                Ok(members) => members,
                Err(error) => {
                    errors.push(serde_json::json!({
                        "table": if high { 187 } else { 186 },
                        "file": file, "stage": "record", "error": error.to_string()}));
                    continue;
                }
            };
            for member in members {
                let script = member as u32;
                let payload = match files.script_payload(source.as_ref(), high, file, script) {
                    Ok(Some(payload)) => payload,
                    Ok(None) => continue,
                    Err(error) => {
                        errors.push(serde_json::json!({
                                "table": if high { 187 } else { 186 },
                                "file": file, "script": script, "stage": "payload",
                                "error": error.to_string()}));
                        continue;
                    }
                };
                scripts += 1;
                let event_id = if high { file | 0x8000 } else { file };
                flag_census.scan(&payload, DECODE_LIMIT, 4096);
                let scan = lycoris_engine::debug_block::scan(&payload, DECODE_LIMIT, 4096)
                    .unwrap_or_default();
                for (flag, count) in &scan.band_reads {
                    *band_reads.entry(*flag).or_default() += count;
                }
                for (flag, count) in &scan.band_writes {
                    *band_writes.entry(*flag).or_default() += count;
                }
                for access in &scan.band_accesses {
                    if band_accesses.len() < 4096 {
                        band_accesses.push((event_id, script, *access));
                    }
                }
                for (opcode, count) in &scan.in_block {
                    *in_block_opcodes.entry(*opcode).or_default() += count;
                }
                for (opcode, count) in &scan.out_of_block {
                    *out_of_block_opcodes.entry(*opcode).or_default() += count;
                }
                let block_ranges: Vec<(usize, usize)> = scan
                    .gates
                    .iter()
                    .filter(|gate| gate.enters_when_set())
                    .filter_map(|gate| gate.block)
                    .collect();
                let mut interpreter = make_interpreter(build, event_id, script, seed, debug_block);
                // The sweep keeps no per-script trace: only the counters and the
                // diagnostic codes, so diagnostic memory stays bounded across
                // tens of thousands of scripts. A script that carries a debug
                // block is the exception — its trace is what says which of the
                // block's commands actually ran.
                interpreter.limits.trace_entries =
                    if block_ranges.is_empty() { 0 } else { 1 << 16 };
                if let Err(error) =
                    seed_slot(&mut interpreter, Arc::clone(&payload), mode, script, 0.0)
                {
                    errors.push(serde_json::json!({
                        "table": if high { 187 } else { 186 },
                        "file": file, "script": script, "stage": "entry",
                        "error": error.to_string()}));
                    continue;
                }
                let mut host = TraceHost::new(4096, 0);
                host.window_event = (event_id, script);
                let mut finished = false;
                for _ in 0..ticks {
                    match interpreter.run(&mut host) {
                        Ok(run) => {
                            if run.active.is_empty() {
                                finished = true;
                                break;
                            }
                        }
                        Err(failure) => {
                            errors.push(serde_json::json!({
                                "table": if high { 187 } else { 186 },
                                "file": file, "script": script, "stage": "run",
                                "error": failure.to_string()}));
                            finished = true;
                            break;
                        }
                    }
                }
                stepped += 1;
                if finished {
                    ended += 1;
                }
                if !scan.gates.is_empty() {
                    let mut executed: std::collections::BTreeMap<u8, u64> = Default::default();
                    let mut unowned_routes: std::collections::BTreeMap<u8, u64> =
                        Default::default();
                    for entry in interpreter.trace() {
                        if !block_ranges
                            .iter()
                            .any(|(start, stop)| entry.offset >= *start && entry.offset < *stop)
                        {
                            continue;
                        }
                        *executed.entry(entry.opcode).or_default() += 1;
                        if matches!(entry.status, CommandRoute::GenericUnowned) {
                            *unowned_routes.entry(entry.opcode).or_default() += 1;
                        }
                    }
                    blocks.push(ScannedBlocks {
                        event: event_id,
                        script,
                        scan,
                        executed,
                        executed_unowned_routes: unowned_routes,
                    });
                }
                for (opcode, count) in interpreter.opcode_counts().iter().enumerate() {
                    if let Some(total) = totals.get_mut(opcode) {
                        *total = total.saturating_add(*count);
                    }
                    if *count != 0 {
                        samples.entry(opcode as u8).or_insert((event_id, script));
                    }
                }
                let kinds = interpreter.command_14_counts();
                for index in 0..16 {
                    command_14.destination[index] =
                        command_14.destination[index].saturating_add(kinds.destination[index]);
                    command_14.source[index] =
                        command_14.source[index].saturating_add(kinds.source[index]);
                }
                command_14.stored = command_14.stored.saturating_add(kinds.stored);
                command_14.gapped = command_14.gapped.saturating_add(kinds.gapped);
                for ((id, message), (count, event, script)) in &host.windows {
                    let entry = windows
                        .entry((*id, *message))
                        .or_insert((0, *event, *script));
                    entry.0 = entry.0.saturating_add(*count);
                }
                for (id, seen) in &host.window_events {
                    let into = window_events.entry(*id).or_default();
                    for pair in seen {
                        if into.len() < 16 {
                            into.insert(*pair);
                        }
                    }
                }
                for (key, (count, seen)) in &host.effect_characters {
                    let into = effect_characters.entry(*key).or_default();
                    into.0 = into.0.saturating_add(*count);
                    for pair in seen {
                        if into.1.len() < 16 {
                            into.1.insert(*pair);
                        }
                    }
                }
                if let Ok((found, visited)) = scan_bustup_commands(&payload) {
                    bustup_scanned += visited;
                    if found != 0 {
                        bustup_commands += found;
                        if bustup_commands_events.len() < 32 {
                            bustup_commands_events.insert(format!("{event_id}/{script}"));
                        }
                    }
                }
                if let Ok(Some(rmf)) = files.message_payload(source.as_ref(), high, file, script)
                    && let Err(error) = scan_selection_records(
                        event_id,
                        script,
                        &rmf,
                        &mut selections,
                        &mut bustup_modes,
                    )
                {
                    errors.push(serde_json::json!({
                        "table": if high { 187 } else { 186 },
                        "file": file, "script": script, "stage": "message",
                        "error": error.to_string()}));
                }
                for event in &host.diagnostics {
                    *diagnostic_codes.entry(event.code.clone()).or_default() += 1;
                    if let Some(opcode) = event.opcode {
                        *opcode_diagnostics
                            .entry(format!("{:#04x}", opcode))
                            .or_default() += 1;
                    }
                }
            }
        }
    }
    let mut table_routes = std::collections::BTreeMap::<&'static str, usize>::new();
    let mut named_seen = 0usize;
    let mut unknown_seen = Vec::new();
    for row in table::rows() {
        *table_routes.entry(route_name(row.route)).or_default() += 1;
    }
    let mut per_opcode = serde_json::Map::new();
    for (opcode, &count) in totals.iter().enumerate() {
        if count == 0 {
            continue;
        }
        let row = table::info(opcode as u8);
        if row.route == CommandRoute::NativeDefaultNoOp {
            unknown_seen.push(opcode as u8);
        } else {
            named_seen += 1;
        }
        let sample = samples.get(&(opcode as u8)).copied();
        per_opcode.insert(
            format!("{opcode:#04x}"),
            serde_json::json!({
                "name": row.name,
                "family": row.family.as_str(),
                "route": route_name(row.route),
                "executions": count,
                "first_seen": sample.map(|(event, script)| serde_json::json!({
                    "event": event, "script": script})),
            }),
        );
    }
    let value = serde_json::json!({
        "tool": "event-sweep",
        "game_path": game_path.display().to_string(),
        "build": format!("{build:?}"),
        "mode": mode,
        "ticks_per_script": ticks,
        "rng_seed": seed,
        "policy": {
            "accuracy": "preview",
            "host": "no world subsystem is owned; every actor/camera/audio/effect command is decoded only",
            "nested_starts": "Script address resolution returns no target, so opcodes 0x01 and 0x04 report script.start.address_unresolved.",
            "stall": "a script still active after the tick budget is counted as running, not stalled; the engine has no stall concept",
        },
        "scripts_found": scripts,
        "scripts_stepped": stepped,
        "scripts_ended": ended,
        "table_rows": table::rows().len(),
        "table_routes": table_routes,
        "route_note": "Routes and execution counters do not certify native completeness; inspect form, state mutation, consumer, and completion.",
        "opcodes_executed": per_opcode.len(),
        "named_opcodes_executed": named_seen,
        "native_default_opcodes_executed": unknown_seen,
        "diagnostic_codes": diagnostic_codes,
        "diagnostics_by_opcode": opcode_diagnostics,
        "command_14": {
            "destination_kinds": command_14.destination,
            "source_kinds": command_14.source,
            "stores_executed": command_14.stored,
            "commands_with_a_gap": command_14.gapped,
        },
        "config_event_flags": flag_census_json(&flag_census),
        "debug_block": debug_block_census(
            debug_block,
            &blocks,
            &band_reads,
            &band_writes,
            &in_block_opcodes,
            &out_of_block_opcodes,
            &band_accesses,
        ),
        "window_dispatch": window_census(&windows, &window_events),
        "effect_characters": effect_characters
            .iter()
            .map(|((character, opcode), (count, seen))| {
                serde_json::json!({
                    "character": character,
                    "disk": 2126 + (character - 4000),
                    "opcode": format!("{opcode:#04x}"),
                    "executions": count,
                    "events": seen.iter().map(|(event, script)| format!("{event}/{script}"))
                        .collect::<Vec<_>>(),
                })
            })
            .collect::<Vec<_>>(),
        "selection": selection_census(&selections, &bustup_modes, bustup_commands,
            bustup_scanned, &bustup_commands_events),
        "errors": errors,
        "opcodes": per_opcode,
    });
    emit(&value, report)
}

/// `event-trace`'s per-script view of the same census: each flag-8000 gate,
/// the block it guards with every command in it, and — from the run's own
/// trace — which commands were visited and which used routes without a declared owner.
fn debug_block_trace(
    scan: &lycoris_engine::debug_block::ScriptScan,
    interpreter: &Interpreter,
) -> serde_json::Value {
    let ranges: Vec<(usize, usize)> = scan
        .gates
        .iter()
        .filter(|gate| gate.enters_when_set())
        .filter_map(|gate| gate.block)
        .collect();
    let mut executed: std::collections::BTreeMap<usize, u64> = Default::default();
    let (mut total, mut unowned_routes) = (0u64, 0u64);
    for entry in interpreter.trace() {
        if !ranges
            .iter()
            .any(|(start, stop)| entry.offset >= *start && entry.offset < *stop)
        {
            continue;
        }
        *executed.entry(entry.offset).or_default() += 1;
        total += 1;
        if matches!(entry.status, CommandRoute::GenericUnowned) {
            unowned_routes += 1;
        }
    }
    let gates: Vec<serde_json::Value> = scan
        .gates
        .iter()
        .map(|gate| {
            serde_json::json!({
                "kind": gate.kind.as_str(),
                "via": gate.via.as_str(),
                "offset": gate.offset,
                "condition_id": gate.condition_id,
                "comparator": gate.comparator.as_str(),
                "first_flag": gate.first_flag,
                "flag_count": gate.flag_count,
                "right": gate.right,
                "result_flag_clear": gate.result_flag_clear,
                "result_flag_set": gate.result_flag_set,
                "enters_when_set": gate.enters_when_set(),
                "fall_through": gate.fall_through,
                "target": gate.target,
                "block": gate.block.map(|(start, stop)| serde_json::json!([start, stop])),
                "commands": gate.commands.iter().map(|command| serde_json::json!({
                    "offset": command.offset,
                    "opcode": format!("{:#04x}", command.opcode),
                    "name": command.name(),
                    "route": route_name(command.route()),
                    "argument": command.argument,
                    "operands": command.operands,
                    "executions": executed.get(&command.offset).copied().unwrap_or(0),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    serde_json::json!({
        "gates": gates,
        "block_commands_executed": total,
        "block_commands_unowned_routes": unowned_routes,
    })
}

fn debug_block_census(
    debug_block: bool,
    blocks: &[ScannedBlocks],
    band_reads: &std::collections::BTreeMap<u32, u64>,
    band_writes: &std::collections::BTreeMap<u32, u64>,
    in_block_opcodes: &std::collections::BTreeMap<u8, u64>,
    out_of_block_opcodes: &std::collections::BTreeMap<u8, u64>,
    band_accesses: &[(u32, u32, lycoris_engine::debug_block::BandAccess)],
) -> serde_json::Value {
    use lycoris_engine::debug_block::{DEBUG_BAND_SITES, DEBUG_BLOCK_FLAG};
    let opcode_row = |opcode: u8, count: u64| {
        let row = table::info(opcode);
        serde_json::json!({
            "opcode": format!("{opcode:#04x}"),
            "name": row.name,
            "family": row.family.as_str(),
            "route": route_name(row.route),
            "count": count,
        })
    };
    let mut only_in_blocks = Vec::new();
    for (opcode, count) in in_block_opcodes {
        if !out_of_block_opcodes.contains_key(opcode) {
            only_in_blocks.push(opcode_row(*opcode, *count));
        }
    }
    let (mut gates, mut with_blocks, mut block_bytes, mut block_commands) =
        (0u64, 0u64, 0u64, 0u64);
    let (mut executed, mut unowned_routes) = (0u64, 0u64);
    let mut events = Vec::new();
    for entry in blocks {
        let mut rows = Vec::new();
        for gate in &entry.scan.gates {
            gates += 1;
            if gate.enters_when_set() {
                with_blocks += 1;
            }
            if let Some((start, stop)) = gate.block {
                block_bytes += (stop - start) as u64;
            }
            block_commands += gate.commands.len() as u64;
            rows.push(serde_json::json!({
                "kind": gate.kind.as_str(),
                "via": gate.via.as_str(),
                "offset": gate.offset,
                "condition_id": gate.condition_id,
                "invert": gate.invert,
                "comparator": gate.comparator.as_str(),
                "first_flag": gate.first_flag,
                "flag_count": gate.flag_count,
                "right": gate.right,
                "right_is_event_value": gate.right_is_event_value,
                "result_flag_clear": gate.result_flag_clear,
                "result_flag_set": gate.result_flag_set,
                "enters_when_set": gate.enters_when_set(),
                "fall_through": gate.fall_through,
                "target": gate.target,
                "block": gate.block.map(|(start, stop)| serde_json::json!([start, stop])),
                "commands": gate.commands.iter().map(|command| serde_json::json!({
                    "offset": command.offset,
                    "opcode": format!("{:#04x}", command.opcode),
                    "name": command.name(),
                    "route": route_name(command.route()),
                    "argument": command.argument,
                    "operands": command.operands,
                })).collect::<Vec<_>>(),
            }));
        }
        let script_executed: u64 = entry.executed.values().sum();
        let script_unowned_routes: u64 = entry.executed_unowned_routes.values().sum();
        executed += script_executed;
        unowned_routes += script_unowned_routes;
        events.push(serde_json::json!({
            "event": entry.event,
            "script": entry.script,
            "gates": rows,
            "executed_in_block": script_executed,
            "unowned_routes_in_block": script_unowned_routes,
            "executed_by_opcode": entry.executed.iter()
                .map(|(opcode, count)| opcode_row(*opcode, *count)).collect::<Vec<_>>(),
        }));
    }
    serde_json::json!({
        "flag": DEBUG_BLOCK_FLAG,
        "flag_state": if debug_block { "on" } else { "off" },
        "writers": DEBUG_BAND_SITES.iter().filter(|site| site.flag == DEBUG_BLOCK_FLAG)
            .map(|site| serde_json::json!({
                "flag": site.flag,
                "writes": site.writes,
            })).collect::<Vec<_>>(),
        "band_sites": DEBUG_BAND_SITES.iter().map(|site| serde_json::json!({
            "flag": site.flag,
            "writes": site.writes,
        })).collect::<Vec<_>>(),
        "band_flags_read_by_scripts": band_reads.iter()
            .map(|(flag, count)| serde_json::json!({"flag": flag, "conditions": count}))
            .collect::<Vec<_>>(),
        "band_flags_written_by_scripts": band_writes.iter()
            .map(|(flag, count)| serde_json::json!({"flag": flag, "command_10": count}))
            .collect::<Vec<_>>(),
        "scripts_with_a_gate": blocks.len(),
        "gates": gates,
        "gates_entered_when_set": with_blocks,
        "block_bytes": block_bytes,
        "block_commands_static": block_commands,
        "block_commands_executed": executed,
        "block_commands_unowned_routes": unowned_routes,
        "opcodes_in_blocks": in_block_opcodes.iter()
            .map(|(opcode, count)| opcode_row(*opcode, *count)).collect::<Vec<_>>(),
        "opcodes_only_in_blocks": only_in_blocks,
        "opcodes_outside_blocks_static": out_of_block_opcodes.iter()
            .map(|(opcode, count)| opcode_row(*opcode, *count)).collect::<Vec<_>>(),
        "band_accesses": band_accesses.iter().map(|(event, script, access)| serde_json::json!({
            "event": event,
            "script": script,
            "kind": access.kind.as_str(),
            "offset": access.offset,
            "opcode": format!("{:#04x}", access.opcode),
            "argument": access.argument,
            "first_flag": access.first_flag,
            "count": access.count,
            "word": format!("{:#010x}", access.word),
        })).collect::<Vec<_>>(),
        "events": events,
    })
}

fn window_census(
    windows: &std::collections::BTreeMap<(u32, i32), (u64, u32, u32)>,
    window_events: &std::collections::BTreeMap<u32, std::collections::BTreeSet<(u32, u32)>>,
) -> serde_json::Value {
    use lycoris_engine::message::window::{self, WindowSupport};
    let mut rows = Vec::new();
    let mut by_window: std::collections::BTreeMap<u32, u64> = Default::default();
    let (mut modelled, mut refused) = (0u64, 0u64);
    for ((id, message), (count, event, script)) in windows {
        let class = window::class(*id);
        // `run_simulated` is the class's own `Run`, not the manager's
        // lifecycle: the manager applies to every live process.
        let simulated = class
            .is_some_and(|row| row.support == WindowSupport::Modelled && row.id != window::OBI_ID);
        if simulated {
            modelled = modelled.saturating_add(*count);
        } else {
            refused = refused.saturating_add(*count);
        }
        *by_window.entry(*id).or_default() += *count;
        rows.push(serde_json::json!({
            "window": id,
            "message": message,
            "executions": count,
            "class": class.map(|row| row.name),
            "overlay": class.map(|row| row.overlay.argument()),
            "run_simulated": simulated,
            "first_seen": { "event": event, "script": script },
        }));
    }
    serde_json::json!({
        "distinct_window_ids": by_window.len(),
        "executions_simulated": modelled,
        "executions_refused": refused,
        "by_window": by_window.iter().map(|(id, count)| serde_json::json!({
            "window": id,
            "executions": count,
            "class": window::class(*id).map(|row| row.name),
            "events": window_events.get(id).map(|seen| seen.iter()
                .map(|(event, script)| format!("{event}/{script}"))
                .collect::<Vec<_>>()).unwrap_or_default(),
        })).collect::<Vec<_>>(),
        "rows": rows,
    })
}

fn selection_census(
    records: &[SelectionRecord],
    bustup_modes: &std::collections::BTreeMap<u8, u64>,
    bustup_commands: u64,
    bustup_scanned: u64,
    bustup_command_events: &std::collections::BTreeSet<String>,
) -> serde_json::Value {
    use lycoris_engine::message::balloon;
    let mut by_count: std::collections::BTreeMap<u8, u64> = Default::default();
    let mut events: std::collections::BTreeMap<u8, std::collections::BTreeSet<String>> =
        Default::default();
    let (mut cursor, mut balloons) = (0u64, 0u64);
    let (mut drawable, mut refused, mut cancellable, mut forever) = (0u64, 0u64, 0u64, 0u64);
    let mut option_walk_agrees = 0u64;
    for record in records {
        if record.dispatch == 0x11 {
            let seen = events.entry(record.dispatch).or_default();
            if seen.len() < 24 {
                seen.insert(format!("{}/{}", record.event, record.script));
            }
            continue;
        }
        let count = record.raw & balloon::COUNT_MASK;
        *by_count.entry(count).or_default() += 1;
        let seen = events.entry(record.dispatch).or_default();
        if seen.len() < 24 {
            seen.insert(format!("{}/{}", record.event, record.script));
        }
        if record.raw & balloon::CANCEL_FLAG != 0 {
            cancellable += 1;
        }
        if record.timeout == 0 || record.timeout == 0xFFFF {
            forever += 1;
        }
        if record.dispatch == 0x24 {
            balloons += 1;
            if (balloon::MIN_BALLOON_OPTIONS..=balloon::MAX_BALLOON_OPTIONS).contains(&count) {
                drawable += 1;
            } else {
                refused += 1;
            }
            if record.options.len() == usize::from(count) {
                option_walk_agrees += 1;
            }
        } else {
            cursor += 1;
        }
    }
    let samples: Vec<serde_json::Value> = records
        .iter()
        .filter(|record| record.dispatch == 0x24)
        .take(12)
        .map(|record| {
            serde_json::json!({
                "event": record.event,
                "script": record.script,
                "packet": record.packet,
                "offset": record.offset,
                "count": record.raw & balloon::COUNT_MASK,
                "cancel_allowed": record.raw & balloon::CANCEL_FLAG != 0,
                "timeout": record.timeout,
                "options": record.options,
                "halfwords": record.halfwords,
                "tail_bytes": record.tail_bytes,
            })
        })
        .collect();
    serde_json::json!({
        "records": records.iter().filter(|r| r.dispatch != 0x11).count(),
        "cursor_records": cursor,
        "balloon_records": balloons,
        "balloon_frames_drawable": drawable,
        "balloon_frames_refused": refused,
        "cancellable": cancellable,
        "waits_forever": forever,
        "option_walk_agrees_with_count": option_walk_agrees,
        "by_option_count": by_count,
        "bustup_visible_modes": bustup_modes,
        "bustup_command_8b_static": bustup_commands,
        "bustup_static_instructions_walked": bustup_scanned,
        "bustup_command_8b_events": bustup_command_events.iter().cloned().collect::<Vec<_>>(),
        "events": events.iter().map(|(dispatch, seen)| serde_json::json!({
            "dispatch": format!("{dispatch:#04x}"),
            "events": seen.iter().cloned().collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "samples": samples,
    })
}

#[cfg(test)]
#[path = "../tests/unit/event_commands/report_tests.rs"]
mod report_tests;
