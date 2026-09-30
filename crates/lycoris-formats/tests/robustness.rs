use lycoris_core::DiskIndex;
use lycoris_formats::{
    chain::{self, Segment},
    source::AssetSource,
};
use std::{
    cell::{Cell, RefCell},
    fmt::Write as _,
    io,
    panic::{self, AssertUnwindSafe, PanicHookInfo},
    sync::{Once, OnceLock},
    time::{Duration, Instant},
};

// ------------------------------------------------------------------ engine --

/// Fixtures at or below this size get exhaustive truncation, bit-flip and
/// byte-substitution sweeps; larger ones get a seeded sample.
const FULL_SWEEP_BYTES: usize = 4096;
/// Seeded sample size for fixtures above [`FULL_SWEEP_BYTES`].
const DEFAULT_SAMPLES: usize = 4096;
/// Seeded multi-byte corruptions per case.
const RANDOM_CASES: usize = 256;
/// A single parse call may not exceed this.
const CALL_BUDGET: Duration = Duration::from_secs(2);

/// xorshift64. Small, deterministic and seeded per case from the case name.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed | 1)
    }
    fn next_u64(&mut self) -> u64 {
        let mut state = self.0;
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        self.0 = state;
        state
    }
    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next_u64() % bound as u64) as usize
        }
    }
    fn byte(&mut self) -> u8 {
        (self.next_u64() >> 33) as u8
    }
}

/// FNV-1a over the case name: a stable per-case seed that survives reordering.
fn seed_of(name: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in name.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

type Hook = Box<dyn Fn(&PanicHookInfo<'_>) + Sync + Send + 'static>;
static PREVIOUS_HOOK: OnceLock<Hook> = OnceLock::new();

thread_local! {
    /// True while a swept call is in flight on this thread.
    static CAPTURING: Cell<bool> = const { Cell::new(false) };
    /// The formatted panic of the most recent swept call.
    static MESSAGE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Silence panics raised inside a swept call so one panicking mutation does not
/// bury the rest of the sweep, while keeping the message for the finding.
fn install_hook() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = PREVIOUS_HOOK.set(panic::take_hook());
        panic::set_hook(Box::new(|info| {
            if CAPTURING.with(Cell::get) {
                MESSAGE.with(|slot| *slot.borrow_mut() = Some(info.to_string()));
            } else if let Some(previous) = PREVIOUS_HOOK.get() {
                previous(info);
            }
        }));
    });
}

thread_local! {
    /// Slowest individual reader call of the run in flight, when the target is
    /// a composite probe that reports its calls through [`timed`].
    static SLOWEST: Cell<Option<(Duration, &'static str)>> = const { Cell::new(None) };
}

/// Time one reader call inside a composite probe, so the wall-clock check
/// bounds a single parse rather than a whole battery of them.
fn timed<T>(name: &'static str, call: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let value = call();
    let elapsed = start.elapsed();
    if SLOWEST
        .with(Cell::get)
        .is_none_or(|(previous, _)| elapsed > previous)
    {
        SLOWEST.with(|slot| slot.set(Some((elapsed, name))));
    }
    value
}

struct Outcome {
    accepted: bool,
    panicked: Option<String>,
    elapsed: Duration,
    /// The slowest single call, for composite probes; `None` when the target
    /// is one entry point and [`Outcome::elapsed`] already measures it.
    slowest: Option<(Duration, &'static str)>,
}

fn describe(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "panic with a non-string payload".to_owned()
    }
}

fn run_once(run: &dyn Fn(&[u8]) -> bool, bytes: &[u8]) -> Outcome {
    install_hook();
    MESSAGE.with(|slot| *slot.borrow_mut() = None);
    SLOWEST.with(|slot| slot.set(None));
    CAPTURING.with(|flag| flag.set(true));
    let start = Instant::now();
    let result = panic::catch_unwind(AssertUnwindSafe(|| run(bytes)));
    let elapsed = start.elapsed();
    CAPTURING.with(|flag| flag.set(false));
    let slowest = SLOWEST.with(Cell::get);
    match result {
        Ok(accepted) => Outcome {
            accepted,
            panicked: None,
            elapsed,
            slowest,
        },
        Err(payload) => {
            let recorded = MESSAGE.with(|slot| slot.borrow_mut().take());
            Outcome {
                accepted: false,
                panicked: Some(recorded.unwrap_or_else(|| describe(payload.as_ref()))),
                elapsed,
                slowest,
            }
        }
    }
}

/// A reader entry point plus the valid fixture that drives it.
/// One reader entry point, wrapped so it reports only whether it accepted the
/// bytes; every other outcome is measured by the harness around it.
type Driver = Box<dyn Fn(&[u8]) -> bool>;

struct Case {
    name: &'static str,
    seed: u64,
    samples: usize,
    random: usize,
    fixture: Vec<u8>,
    run: Driver,
}

impl Case {
    fn new(name: &'static str, fixture: Vec<u8>, run: impl Fn(&[u8]) -> bool + 'static) -> Self {
        Self {
            name,
            seed: seed_of(name),
            samples: DEFAULT_SAMPLES,
            random: RANDOM_CASES,
            fixture,
            run: Box::new(run),
        }
    }
    /// Lower the seeded sample size for readers whose every call is expensive.
    fn samples(mut self, samples: usize) -> Self {
        self.samples = samples;
        self
    }
    /// Lower the multi-byte corruption count for the same reason.
    fn random(mut self, random: usize) -> Self {
        self.random = random;
        self
    }
}

#[derive(Debug)]
struct Finding {
    case: &'static str,
    kind: &'static str,
    mutation: String,
    seed: u64,
    detail: String,
    head: String,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{} [{}] {} (seed {:#018x}) first bytes {} :: {}",
            self.case, self.kind, self.mutation, self.seed, self.head, self.detail
        )
    }
}

fn head(bytes: &[u8]) -> String {
    let shown = bytes.len().min(32);
    let mut text = String::new();
    for byte in bytes.iter().take(shown) {
        let _ = write!(text, "{byte:02x}");
    }
    if bytes.len() > shown {
        let _ = write!(text, "..[{} bytes]", bytes.len());
    }
    if text.is_empty() {
        text.push_str("(empty)");
    }
    text
}

#[derive(Default)]
struct Counts {
    truncate: usize,
    bitflip: usize,
    bytesub: usize,
    random: usize,
}

impl Counts {
    fn total(&self) -> usize {
        self.truncate + self.bitflip + self.bytesub + self.random
    }
}

/// Run one mutated input and record a finding if it panicked or ran too long.
fn check(
    case: &Case,
    bytes: &[u8],
    mutation: impl FnOnce() -> String,
    findings: &mut Vec<Finding>,
) {
    let outcome = run_once(case.run.as_ref(), bytes);
    record_outcome(case, bytes, outcome, mutation, findings);
}

fn record_outcome(
    case: &Case,
    bytes: &[u8],
    outcome: Outcome,
    mutation: impl FnOnce() -> String,
    findings: &mut Vec<Finding>,
) {
    let (kind, detail) = if let Some(detail) = outcome.panicked {
        ("panic", detail)
    } else {
        let (elapsed, what) = outcome
            .slowest
            .map_or((outcome.elapsed, "the parse"), |(elapsed, name)| {
                (elapsed, name)
            });
        if elapsed <= CALL_BUDGET {
            return;
        }
        (
            "over-time",
            format!("{what} took {elapsed:?}, budget {CALL_BUDGET:?}"),
        )
    };
    let finding = Finding {
        case: case.name,
        kind,
        mutation: mutation(),
        seed: case.seed,
        detail,
        head: head(bytes),
    };
    println!("FINDING {finding}");
    findings.push(finding);
}

fn sweep(case: &Case, findings: &mut Vec<Finding>) -> Counts {
    let full = case.fixture.as_slice();
    let mut counts = Counts::default();
    let mut rng = Rng::new(case.seed);

    // The sweep is only meaningful over a fixture the reader accepts.
    let pristine = run_once(case.run.as_ref(), full);
    if pristine.panicked.is_some() || !pristine.accepted {
        let finding = Finding {
            case: case.name,
            kind: "fixture",
            mutation: "pristine".to_owned(),
            seed: case.seed,
            detail: pristine
                .panicked
                .unwrap_or_else(|| "the valid fixture was rejected".to_owned()),
            head: head(full),
        };
        println!("FINDING {finding}");
        findings.push(finding);
        return counts;
    }
    // Duplicate full-length inputs are skipped below, so retain their deadline
    // check on the already-measured pristine call instead of parsing it again.
    record_outcome(case, full, pristine, || "pristine".to_owned(), findings);
    let exhaustive = full.len() <= FULL_SWEEP_BYTES;

    // Truncation.
    let lengths: Vec<usize> = if exhaustive {
        (0..=full.len()).collect()
    } else {
        let mut list: Vec<usize> = (0..=64).collect();
        list.extend((0..case.samples).map(|_| rng.below(full.len() + 1)));
        let mut seen = std::collections::HashSet::new();
        list.retain(|&length| seen.insert(length));
        list
    };
    for length in lengths {
        // The pristine fixture was already driven above. `truncate to len` is
        // the same input, so running it again adds no malformed-input coverage.
        if length == full.len() {
            continue;
        }
        let Some(slice) = full.get(..length) else {
            continue;
        };
        counts.truncate += 1;
        check(case, slice, || format!("truncate to {length}"), findings);
    }

    // Exact full-length mutations are represented by their final changed
    // bytes. Keep the common one-byte case allocation-free; random mutations
    // need a small vector only after all of their edits have been generated.
    // This removes overlap between sampled positions, mutation kinds, and
    // random edit sequences without dropping any distinct parser input.
    let mut seen_single_byte = std::collections::HashSet::new();
    let mut seen_multi_byte = std::collections::BTreeSet::new();

    // Single-bit flips.
    let bits = full.len().saturating_mul(8);
    let positions: Vec<usize> = if exhaustive {
        (0..bits).collect()
    } else {
        let mut list: Vec<usize> = (0..case.samples).map(|_| rng.below(bits)).collect();
        let mut seen = std::collections::HashSet::new();
        list.retain(|&position| seen.insert(position));
        list
    };
    let mut buffer = full.to_vec();
    for position in positions {
        let (offset, bit) = (position / 8, position % 8);
        let Some(slot) = buffer.get_mut(offset) else {
            continue;
        };
        *slot ^= 1 << bit;
        let changed = *slot;
        if !seen_single_byte.insert((offset, changed)) {
            *slot ^= 1 << bit;
            continue;
        }
        counts.bitflip += 1;
        check(
            case,
            &buffer,
            || format!("bitflip offset {offset} bit {bit}"),
            findings,
        );
        if let Some(slot) = buffer.get_mut(offset) {
            *slot ^= 1 << bit;
        }
    }

    // Byte substitutions.
    let offsets: Vec<usize> = if exhaustive {
        (0..full.len()).collect()
    } else {
        let mut list: Vec<usize> = (0..case.samples).map(|_| rng.below(full.len())).collect();
        let mut seen = std::collections::HashSet::new();
        list.retain(|&offset| seen.insert(offset));
        list
    };
    for offset in offsets {
        let Some(original) = full.get(offset).copied() else {
            continue;
        };
        for value in [0x00_u8, 0xff, 0x7f, 0x80] {
            if value == original || !seen_single_byte.insert((offset, value)) {
                continue;
            }
            if let Some(slot) = buffer.get_mut(offset) {
                *slot = value;
            }
            counts.bytesub += 1;
            check(
                case,
                &buffer,
                || format!("byte {value:#04x} at offset {offset}"),
                findings,
            );
        }
        if let Some(slot) = buffer.get_mut(offset) {
            *slot = original;
        }
    }

    // Seeded multi-byte corruptions.
    for index in 0..case.random {
        buffer.copy_from_slice(full);
        let edits = 1 + rng.below(8);
        let mut sites = Vec::new();
        let mut final_edits = std::collections::BTreeMap::new();
        for _ in 0..edits {
            let at = rng.below(full.len());
            let value = rng.byte();
            if let Some(slot) = buffer.get_mut(at) {
                *slot = value;
                final_edits.insert(at, value);
            }
            sites.push((at, value));
        }
        let changed: Vec<(usize, u8)> = final_edits
            .into_iter()
            .filter(|&(at, value)| full.get(at).is_some_and(|&original| original != value))
            .collect();
        let unique = match changed.as_slice() {
            [] => false,
            &[one] => seen_single_byte.insert(one),
            _ => seen_multi_byte.insert(changed),
        };
        if !unique {
            continue;
        }
        counts.random += 1;
        check(
            case,
            &buffer,
            || {
                let sites = sites
                    .iter()
                    .map(|(at, value)| format!("{at}={value:#04x}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("random case {index} [{sites}]")
            },
            findings,
        );
    }
    counts
}

/// Run every case and fail with the full list of findings.
fn sweep_all(group: &str, cases: Vec<Case>) -> io::Result<()> {
    let mut findings = Vec::new();
    let mut total = 0usize;
    for case in &cases {
        let counts = sweep(case, &mut findings);
        total += counts.total();
        println!(
            "{group}/{}: {} B fixture, {} truncate + {} bitflip + {} bytesub + {} random = {} mutations",
            case.name,
            case.fixture.len(),
            counts.truncate,
            counts.bitflip,
            counts.bytesub,
            counts.random,
            counts.total()
        );
    }
    println!("{group}: {} cases, {total} mutations", cases.len());
    if findings.is_empty() {
        return Ok(());
    }
    let mut report = format!("{} robustness finding(s) in {group}:\n", findings.len());
    for finding in &findings {
        let _ = writeln!(report, "  {finding}");
    }
    Err(io::Error::other(report))
}

// ---------------------------------------------------------------- fixtures --

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    if let Some(slot) = bytes.get_mut(at..at.saturating_add(value.len())) {
        slot.copy_from_slice(value);
    }
}
fn put16(bytes: &mut [u8], at: usize, value: u16) {
    put(bytes, at, &value.to_le_bytes());
}
fn put32(bytes: &mut [u8], at: usize, value: u32) {
    put(bytes, at, &value.to_le_bytes());
}

/// One 16-byte-header chain block.
fn block(tag: &[u8; 4], payload: &[u8], previous: u32, next: u32) -> Vec<u8> {
    let mut out = tag.to_vec();
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&previous.to_le_bytes());
    out.extend_from_slice(&next.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// A borrowed segment over `data[offset..]`, the shape the chain walker hands
/// to the per-format readers.
fn segment_at<'a>(magic: &[u8; 4], data: &'a [u8], offset: usize) -> Option<Segment<'a>> {
    Some(Segment {
        magic: *magic,
        offset,
        previous_size: 0,
        next_delta: 0,
        data: data.get(offset..)?,
    })
}

/// An in-memory [`AssetSource`] holding one numbered disk file.
struct Bytes {
    index: DiskIndex,
    data: Vec<u8>,
}

impl AssetSource for Bytes {
    fn indices(&self) -> Vec<DiskIndex> {
        vec![self.index]
    }
    fn size(&self, _: DiskIndex) -> io::Result<u64> {
        Ok(self.data.len() as u64)
    }
    fn read_range(&self, _: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let end = start.saturating_add(usize::try_from(length).map_err(io::Error::other)?);
        self.data
            .get(start..end)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "range outside fixture"))
    }
}

/// A source whose only build evidence is the disk-file-27 namespace overlay.
struct Overlay(Vec<u8>);

impl AssetSource for Overlay {
    fn indices(&self) -> Vec<DiskIndex> {
        vec![lycoris_formats::build::BUILD_ID_FILE]
    }
    fn size(&self, _: DiskIndex) -> io::Result<u64> {
        Ok(self.0.len() as u64)
    }
    fn read_range(&self, _: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let end = start.saturating_add(usize::try_from(length).map_err(io::Error::other)?);
        self.0
            .get(start..end)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "range outside fixture"))
    }
}

fn fixture_camera() -> Vec<u8> {
    [
        0x8000_0000_u32,
        37,
        2f32.to_bits(),
        (-3f32).to_bits(),
        0x7fc0_0123,
        9,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect()
}

fn fixture_chain() -> Vec<u8> {
    let mut bytes = block(b"NDNC", b"abc", 0, 32);
    bytes.resize(32, 0xcd);
    bytes.extend(block(b"NEW!", b"d", 19, 17));
    bytes.extend(block(b"FPS\0", b"ef", 17, 0));
    bytes.extend_from_slice(b"padding");
    bytes
}

fn fixture_dnal_grid() -> Vec<u8> {
    let mut bytes = Vec::new();
    for word in [50_i32, 60, 3, 2, -100, -200, 300, 400] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    for sample in [0_i16, 1, 2, 3, 4, lycoris_formats::dnal::NO_SAMPLE] {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes.extend(std::iter::repeat_n(0xab_u8, 10));
    bytes
}

fn fixture_dnal_segment() -> Vec<u8> {
    block(b"DNAL", &fixture_dnal_grid(), 0, 0)
}

/// EVD script: five `0xF0` entries and a five-word marker table.
fn fixture_evd_script() -> Vec<u8> {
    fn entry(kind: u32, value: u32) -> u32 {
        (kind << 28) | (value << 8) | 0xf0
    }
    let commands = [
        entry(2, 0),
        entry(0, 5),
        entry(2, 150),
        entry(2, 1000),
        entry(7, 0),
    ];
    let markers = [3_u32, 4, 5, 6, 7];
    let mut words = vec![0x0144_5645_u32, 0, (3 + commands.len()) as u32];
    words.extend_from_slice(&commands);
    words.push(markers.len() as u32);
    words.extend_from_slice(&markers);
    words.into_iter().flat_map(u32::to_le_bytes).collect()
}

/// Two back-to-back Kods records, each wrapping a stored SLZ block that holds a
/// Kods member whose payload is an EVD script.
fn fixture_evd_container() -> Vec<u8> {
    fn kods(entries: &[u32]) -> Vec<u8> {
        let mut bytes = b"Kods".to_vec();
        bytes.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        bytes.extend(entries.iter().flat_map(|entry| entry.to_le_bytes()));
        bytes
    }
    fn stored_slz(payload: &[u8]) -> Vec<u8> {
        let mut bytes = b"SLZ\x00".to_vec();
        for value in [payload.len() as u32, payload.len() as u32, 0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(payload);
        bytes
    }
    let mut inner = kods(&[0]);
    inner.extend_from_slice(&fixture_evd_script());
    let mut record = kods(&[0]);
    record.extend(stored_slz(&inner));
    let mut file = record.clone();
    file.extend_from_slice(&record);
    file
}

/// One HFAS animation package: a `FAS\0` body of one track with one
/// float-linear channel, followed by the `HFAS` header and its offset table.
fn fixture_fas() -> Vec<u8> {
    let keys: Vec<u8> = [0.0_f32, 1.0, 30.0, 4.0]
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    let mut channel = vec![0_u8; 0x10];
    put16(&mut channel, 4, 10); // FloatLinear
    put16(&mut channel, 6, 2); // two keys
    put16(&mut channel, 0x0e, 0x4321);
    channel.extend_from_slice(&keys);
    let size = channel.len() as u32;
    put32(&mut channel, 8, size);

    let mut track = vec![0_u8; 0x20];
    put(&mut track, 0, b"Bip01");
    put32(&mut track, 0x10, 0x11);
    put16(&mut track, 0x14, 1);
    put16(&mut track, 0x16, 0x9a9b);
    put32(&mut track, 0x18, 0xdead_beef);
    put32(&mut track, 0x1c, 0x0bad_f00d);
    track.extend_from_slice(&channel);

    let mut header = vec![0_u8; 0x20];
    put32(&mut header, 0, 1);
    put32(&mut header, 4, 7);
    put32(&mut header, 8, lycoris_formats::fas::HFAS_VERSION);
    put32(&mut header, 12, 30f32.to_bits());
    put(&mut header, 0x10, &[1, 2]);
    put(
        &mut header,
        0x12,
        &[8, 7, 6, 5, 4, 3, 2, 1, 9, 10, 11, 12, 13, 14],
    );
    header.extend_from_slice(&16_u32.to_le_bytes());

    let mut out = block(b"FAS\0", &track, 0, (track.len() + 16) as u32);
    out.extend(block(b"HFAS", &header, (track.len() + 16) as u32, 0));
    out
}

fn fixture_fis() -> Vec<u8> {
    let mut data = vec![0_u8; 0x150];
    put(&mut data, 0, b"FIS\0");
    put16(&mut data, 0x10, 0x1004);
    put(&mut data, 0x14, b"test");
    put32(&mut data, 0x1c, 0x30);
    put(&mut data, 0x40, &[2, 0, 2, 0]);
    put32(&mut data, 0x44, 16);
    put32(&mut data, 0x48, 0x50);
    if let Some(slot) = data.get_mut(0xe0..0xf0) {
        slot.fill(128);
    }
    data
}

/// A two-record `FPS\0` package with the packet links the record reader checks.
fn fixture_fps() -> Vec<u8> {
    let mut data = vec![0_u8; 256];
    put(&mut data, 0, b"FPS\0");
    put32(&mut data, 4, 240);
    put32(&mut data, 0x44, 2);
    put16(&mut data, 0x74, 64);
    put16(&mut data, 0xb4, 64);
    put16(&mut data, 0x88, 132);
    data
}

/// A one-record `FPS\0` package whose strip packet and VIF commands make it a
/// complete inventory subject.
fn fixture_inventory() -> Vec<u8> {
    let mut data = vec![0_u8; 256];
    put(&mut data, 0, b"FPS\0");
    put32(&mut data, 4, 240);
    put32(&mut data, 0x44, 1);
    put16(&mut data, 0x74, 64);
    put16(&mut data, 0x88, 68);
    put16(&mut data, 0x90, 112);
    put(&mut data, 176, &[0, 0, 3, 0x68]);
    put(&mut data, 220, &[0, 0, 1, 0x62]);
    put(&mut data, 224, &[3]);
    data
}

/// A single-record package with a strip packet, driving `model::prepare`.
fn fixture_model() -> Vec<u8> {
    let mut data = vec![0_u8; 0x400];
    put(&mut data, 0, b"FPS\0");
    put32(&mut data, 4, 0x3f0);
    put32(&mut data, 0x44, 2);
    for offset in [0x70_usize, 0x1f0] {
        put16(&mut data, offset + 4, 0x180);
        put16(&mut data, offset + 0x18, 0x144);
        let packet = offset + 0x140;
        put32(&mut data, packet, 0x6903_0000);
        for (index, value) in [0_i16, 0, 0, 16, 0, 0, 0, 16, 0].into_iter().enumerate() {
            put16(&mut data, packet + 4 + index * 2, value as u16);
        }
    }
    put16(&mut data, 0x84, 1);
    put32(&mut data, 0x138, 7);
    data
}

/// One ISO9660 root-directory sector holding a single file record.
fn fixture_iso_directory() -> Vec<u8> {
    fn record(name: &[u8], lba: u32, length: u32) -> Vec<u8> {
        let size = (33 + name.len() + 1) & !1;
        let mut bytes = vec![0_u8; size];
        if let Some(slot) = bytes.first_mut() {
            *slot = size as u8;
        }
        put(&mut bytes, 2, &lba.to_le_bytes());
        put(&mut bytes, 6, &lba.to_be_bytes());
        put(&mut bytes, 10, &length.to_le_bytes());
        put(&mut bytes, 14, &length.to_be_bytes());
        put(&mut bytes, 32, &[name.len() as u8]);
        put(&mut bytes, 33, name);
        bytes
    }
    let mut sector = vec![0_u8; 2048];
    let boot = record(b"SLUS_212.62;1", 22, 64);
    put(&mut sector, 0, &boot);
    let second = record(b"SYSTEM.CNF;1", 23, 128);
    put(&mut sector, boot.len(), &second);
    sector
}

fn fixture_item_parameters() -> Vec<u8> {
    let mut bytes = vec![0xa5_u8; 56];
    put16(&mut bytes, 28, 3012);
    put16(&mut bytes, 34, 700);
    put32(&mut bytes, 36, 0x8765_4321);
    put(&mut bytes, 48, &[0x1f]);
    put(&mut bytes, 50, &[8]);
    bytes
}

/// A Kods table with 16-bit entries, sparse aliases and a payload, preceded by
/// three bytes so the reader's `base` argument is exercised too.
fn fixture_kods() -> Vec<u8> {
    let mut bytes = vec![0_u8; 3];
    bytes.extend_from_slice(b"Kods");
    bytes.extend_from_slice(&0x2011_0004_u32.to_le_bytes());
    for entry in [0_u32, 0xffff, 0, 2, 7, 8, 9, 10] {
        bytes.extend_from_slice(&(entry as u16).to_le_bytes());
    }
    bytes.extend_from_slice(b"abcdef");
    bytes
}

/// An `FPS\0` payload carrying only a palette-morph table of three records.
fn fixture_palette_morph() -> Vec<u8> {
    let mut data = vec![0_u8; 0x600];
    put(&mut data, 0, b"FPS\0");
    put32(&mut data, 4, 0x5f0);
    put32(&mut data, 0x5c, 0x100);
    put32(&mut data, 0x110, 3);
    for (at, slot, base, morph, parameter) in [
        (0x104_usize, 5_i16, 4_i16, 2_i16, 0.0_f32),
        (0x124, 5, 2, 1, 0.5),
        (0x144, 9, 1, 0, 0.25),
    ] {
        let start = 0x10 + at;
        put32(&mut data, start + 0x08, 0xa5a5_a5a5);
        put32(&mut data, start + 0x0c, parameter.to_bits());
        put16(&mut data, start + 0x10, slot as u16);
        put16(&mut data, start + 0x12, base as u16);
        put16(&mut data, start + 0x14, morph as u16);
        put16(&mut data, start + 0x16, 7);
        put32(&mut data, start + 0x18, 0x40);
        put32(&mut data, start + 0x1c, 0x20);
    }
    data
}

/// An `IDOM` physique header: one bone, one inverse-bind matrix, 16 spare bytes.
fn fixture_physique_header() -> Vec<u8> {
    let mut data = vec![0_u8; 16 + 68 + 16];
    put32(&mut data, 16, 1);
    put32(&mut data, 20, 1);
    put32(&mut data, 24, 68);
    put(&mut data, 28, &[1]);
    put32(&mut data, 32, 42);
    put32(&mut data, 36, 0x8000_0000);
    data
}

/// One physique influence block: two vertex runs over three bone references.
fn fixture_physique_blocks() -> Vec<u8> {
    let mut data = vec![0_u8; 48];
    put16(&mut data, 0, 48);
    put16(&mut data, 2, 2);
    put16(&mut data, 4, 3);
    put16(&mut data, 6, 0x4100);
    put32(&mut data, 8, 20);
    put32(&mut data, 12, 32);
    put(&mut data, 16, &[1, 0]);
    put(&mut data, 20, &[16, 1, 20]);
    for (index, weight) in [0.25_f32, 0.75, 1.0].into_iter().enumerate() {
        put32(&mut data, 32 + index * 4, weight.to_bits());
    }
    data
}

fn fixture_rlf() -> Vec<u8> {
    let mut data = vec![0_u8; 144];
    put(&mut data, 0, b"RLF2");
    put(&mut data, 4, &[1]);
    put16(&mut data, 6, 4);
    put32(&mut data, 8, 80);
    put16(&mut data, 16, 0x8070);
    put(&mut data, 18, &[9, 0xab]);
    put16(&mut data, 20, 1);
    for lane in 0..4 {
        put16(&mut data, 64 + lane * 2, lane as u16);
    }
    data
}

/// An RMF1 file exercising the missing, duplicate, unsorted and gap cases of
/// the packet-offset table at once.
fn fixture_rmf() -> Vec<u8> {
    fn header(unknowns: [u32; 4], offsets: &[u32]) -> Vec<u8> {
        let mut out = Vec::from(b"RMF1");
        out.extend_from_slice(&unknowns[0].to_le_bytes());
        out.extend_from_slice(&unknowns[1].to_le_bytes());
        out.extend_from_slice(&unknowns[2].to_le_bytes());
        out.extend_from_slice(&(offsets.len() as u32).to_le_bytes());
        out.extend_from_slice(&unknowns[3].to_le_bytes());
        for offset in offsets {
            out.extend_from_slice(&offset.to_le_bytes());
        }
        out
    }
    fn packet(word_00: u32, table: &[u32], stream: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&word_00.to_le_bytes());
        out.extend_from_slice(&(table.len() as u32).to_le_bytes());
        for entry in table {
            out.extend_from_slice(&entry.to_le_bytes());
        }
        out.extend_from_slice(stream);
        out
    }
    let mut data = header(
        [0, 0, 0, 0],
        &[56, lycoris_formats::rmf::MISSING_PACKET, 44, 56],
    );
    data.extend_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
    data.extend_from_slice(&packet(7, &[], &[0x00, 0x00, 0x00, 0x00]));
    data.extend_from_slice(&packet(9, &[], &[0x00, 0x00, 0x00, 0x00]));
    data
}

/// A three-node RTA tree with names, two volumes and trailing bytes.
fn fixture_rta() -> Vec<u8> {
    fn node(child: u32, flags: [u8; 4], name: i16, volume: i16) -> [u8; 0x20] {
        let mut bytes = [0_u8; 0x20];
        put(&mut bytes, 0, &child.to_le_bytes());
        put(&mut bytes, 4, &0xdead_beef_u32.to_le_bytes());
        put(&mut bytes, 8, &flags);
        put(&mut bytes, 12, &name.to_le_bytes());
        put(&mut bytes, 14, &volume.to_le_bytes());
        put(&mut bytes, 0x1c, &3029.8_f32.to_le_bytes());
        bytes
    }
    fn name(weight: f32, text: &[u8]) -> [u8; 20] {
        let mut bytes = [0_u8; 20];
        put(&mut bytes, 0, &weight.to_le_bytes());
        put(&mut bytes, 4, text);
        bytes
    }
    fn volume(tag: u8) -> [u8; 0x20] {
        let mut bytes = [0_u8; 0x20];
        put(&mut bytes, 0, &5f32.to_le_bytes());
        put(&mut bytes, 0xc, &[tag]);
        put(&mut bytes, 0x1c, &1f32.to_le_bytes());
        bytes
    }
    let nodes = [
        node(0x50, [0x80, 0x40, 0x00, 0x77], 0, -1),
        node(0, [0x80, 0x01, 0x00, 0], 1, 0),
        node(0, [0x00, 0x00, 0x20, 0], 2, 1),
    ];
    let names = [
        name(0.0, b"Root"),
        name(0.68, b"ADummy01"),
        name(2.85, b"EVA_chair03"),
    ];
    let volumes = [volume(0x20), volume(0x31)];
    let name_offset = 0x30 + nodes.len() * 0x20;
    let volume_offset = name_offset + names.len() * 20;
    let mut bytes = vec![0_u8; 0x30];
    put(&mut bytes, 0, &[2, 1]);
    put16(&mut bytes, 2, nodes.len() as u16);
    put32(&mut bytes, 4, volumes.len() as u32);
    put32(&mut bytes, 8, name_offset as u32);
    put32(&mut bytes, 12, volume_offset as u32);
    put32(&mut bytes, 0x10, (-1f32).to_bits());
    put32(&mut bytes, 0x20, 2f32.to_bits());
    for node in &nodes {
        bytes.extend_from_slice(node);
    }
    for name in &names {
        bytes.extend_from_slice(name);
    }
    for volume in &volumes {
        bytes.extend_from_slice(volume);
    }
    bytes.extend_from_slice(&[0xcd; 8]);
    bytes
}

/// The RTA tree wrapped in an `FSS\0`-then-`RTA\0` chain, for the chain and the
/// size-word-free collision walk.
fn fixture_rta_chain() -> Vec<u8> {
    let payload = fixture_rta();
    let mut package = Vec::new();
    for (magic, delta) in [(b"FSS\0", (16 + payload.len()) as u32), (b"RTA\0", 0_u32)] {
        package.extend(block(magic, &payload, 0, delta));
    }
    package
}

/// 256 frequencies that fill the 16,383-entry quantile lookup exactly.
fn fixture_sac_model() -> Vec<u8> {
    let mut bytes = vec![0xff_u8, 0x7f];
    bytes.resize(2 + 255, 0);
    bytes
}

fn fixture_sac_stream() -> Vec<u8> {
    let mut bytes = vec![0_u8; 32];
    put32(&mut bytes, 0, 32);
    put16(&mut bytes, 12, 1);
    bytes.extend_from_slice(&fixture_sac_model());
    bytes
}

fn fixture_sac_frame() -> Vec<u8> {
    let mut bytes = vec![0x4e, 0xd6, 5, 0x80];
    bytes.extend_from_slice(b"123456789");
    bytes
}

/// The static SAC VU references, rebuilt from the shapes the readers check:
/// `STCYCL`, an `UNPACK` command, the payload, then the flush tail.
fn vu_reference(uploads: &[(u32, usize, usize)], tail: &[u32]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for &(destination, count, components) in uploads {
        let command = if components == 4 {
            0x6c00_0000_u32
        } else {
            0x6400_0000
        } | ((count as u32) << 16)
            | destination;
        bytes.extend_from_slice(&0x0100_0404_u32.to_le_bytes());
        bytes.extend_from_slice(&command.to_le_bytes());
        for vector in 0..count {
            for lane in 0..components {
                bytes.extend_from_slice(&((vector * 4 + lane) as u32).to_le_bytes());
            }
        }
    }
    for word in tail {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes
}

fn fixture_sac_idct() -> Vec<u8> {
    let uploads: Vec<(u32, usize, usize)> = (0..4)
        .map(|block| (0x300 + block as u32 * 64, 64, 4))
        .collect();
    vu_reference(&uploads, &[0x1400_0000, 0, 0, 0])
}

fn fixture_sac_pass1() -> Vec<u8> {
    vu_reference(
        &[
            (0x1f0, 16, 4),
            (0x200, 128, 2),
            (0x280, 128, 2),
            (0x300, 128, 2),
            (0x380, 128, 2),
        ],
        &[0x1400_0000, 0x1100_0000],
    )
}

fn fixture_sac_pass3() -> Vec<u8> {
    vu_reference(
        &[(0x100, 64, 4), (0x140, 64, 4), (0x180, 8, 4)],
        &[0x1400_0000, 0x1100_0000],
    )
}

/// An independent bit-at-a-time recurrence for the title-save integrity word.
fn seal_title_save(bytes: &mut [u8]) {
    let mut crc = u32::MAX;
    let covered: Vec<u8> = bytes
        .get(..0x2b274)
        .unwrap_or_default()
        .iter()
        .chain(bytes.get(0x2b278..0x2b298).unwrap_or_default())
        .copied()
        .collect();
    for byte in covered {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04c1_1db7
            } else {
                crc << 1
            };
        }
    }
    put32(bytes, 0x2b274, !crc);
}

fn fixture_title_save() -> Vec<u8> {
    let mut bytes = vec![0_u8; lycoris_formats::save::TITLE_SAVE_SIZE];
    put32(&mut bytes, 0x40, 0x5253_7364);
    put32(&mut bytes, 0x44, 5);
    seal_title_save(&mut bytes);
    bytes
}

/// The same save with the three indexed-key ranges applied, which is the shape
/// the memory card holds and `TitleSave::decode` reverses.
fn fixture_encoded_title_save() -> Vec<u8> {
    let mut decoded: Vec<u8> = (0..lycoris_formats::save::TITLE_SAVE_SIZE)
        .map(|index| (index ^ (index >> 8)) as u8)
        .collect();
    put32(&mut decoded, 0x40, 0x5253_7364);
    put32(&mut decoded, 0x44, 5);
    seal_title_save(&mut decoded);
    let mut encoded = decoded.clone();
    for (start, end) in [(0_usize, 0x70_usize), (0x80, 0x8f0), (0x8f4, 0x2b270)] {
        let seed = u32::from_le_bytes([
            decoded.get(end).copied().unwrap_or_default(),
            decoded.get(end + 1).copied().unwrap_or_default(),
            decoded.get(end + 2).copied().unwrap_or_default(),
            decoded.get(end + 3).copied().unwrap_or_default(),
        ]);
        for offset in (start..end).step_by(4) {
            let key = seed
                .wrapping_add(((offset - start) as u32 / 4).wrapping_mul(0x04c1_1db7))
                .to_le_bytes();
            for (lane, byte) in key.iter().enumerate() {
                if let Some(slot) = encoded.get_mut(offset + lane) {
                    *slot ^= byte;
                }
            }
        }
    }
    encoded
}

fn fixture_schedule_list() -> Vec<u8> {
    let mut bytes = b"EVD\x01".to_vec();
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    bytes.extend_from_slice(&[0xf0, 0, 0, 0x90, 0xf0, 0x50, 0x46, 0x98, 0xff, 0, 0, 0]);
    bytes
}

/// A kind-7 action entry: a Kods of two members, each an uncompressed payload.
fn fixture_schedule_act() -> Vec<u8> {
    let first = fixture_schedule_list();
    let second = fixture_rmf();
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&8_u32.to_le_bytes());
    let base = 8 + 8 * 4;
    let offsets = [
        0_u32,
        0,
        first.len() as u32,
        first.len() as u32,
        first.len() as u32,
        first.len() as u32,
        first.len() as u32,
        first.len() as u32,
    ];
    for offset in offsets {
        bytes.extend_from_slice(&offset.to_le_bytes());
    }
    debug_assert_eq!(bytes.len(), base);
    bytes.extend_from_slice(&first);
    bytes.extend_from_slice(&second);
    bytes
}

/// A complete SEQW container: an indexed sequence bank of two records, a `WAV `
/// block with two instruments, an ADPCM area, padding and trailing bytes.
fn fixture_seqw() -> Vec<u8> {
    let mut data = vec![0_u8; 0x148];
    put(&mut data, 0x00, b"SEQW");
    put32(&mut data, 0x04, 0x80);
    put32(&mut data, 0x08, 0x2c);
    put32(&mut data, 0x0c, 0x2c);
    put32(&mut data, 0x10, 0x1111_1111);
    put32(&mut data, 0x14, 64);
    put32(&mut data, 0x18, 7);
    put32(&mut data, 0x1c, 0x2222_2222);
    put32(&mut data, 0x20, 0xffff_ffff);
    put32(&mut data, 0x24, 0x0c);
    put32(&mut data, 0x28, 0x34);
    put32(&mut data, 0x2c, 0x28);
    put16(&mut data, 0x30, 0x0101);
    put16(&mut data, 0x32, 0x008c);
    put(&mut data, 0x34, &[0x20, 1, 75, 0]);
    put32(&mut data, 0x38, 4);
    put(&mut data, 0x3c, &[0xc0, 0x00, 0x01, 0x00]);
    put(&mut data, 0x40, &[0xb0, 0x00, 0x7c, 0x00]);
    put(&mut data, 0x44, &[0x3c, 0x0a, 0x0c, 0x7f]);
    put(&mut data, 0x48, &[0xb0, 0x00, 0x7d, 0x00]);
    put(&mut data, 0x4c, &[0xb0, 0x00, 0x7e, 0x00]);
    put(&mut data, 0x50, &[0xb0, 0x00, 0x7f, 0x00]);
    put32(&mut data, 0x54, 0x1c);
    put16(&mut data, 0x58, 0x0102);
    put16(&mut data, 0x5a, 0x0030);
    put(&mut data, 0x5c, &[0x01, 1, 80, 1]);
    put32(&mut data, 0x60, 4);
    put(&mut data, 0x64, &[0xc0, 0x00, 0x02, 0x00]);
    put(&mut data, 0x68, &[0x40, 0x05, 0x64]);
    put(&mut data, 0x6b, &[0xb0, 0x00, 0x7f, 0x00]);
    put(&mut data, 0x70, &[0xaa; 0x10]);
    put(&mut data, 0x80, b"WAV ");
    put32(&mut data, 0x84, 0xc0);
    put32(&mut data, 0x88, 0x70);
    put32(&mut data, 0x8c, 0x50);
    put32(&mut data, 0x90, 64);
    put32(&mut data, 0x94, 64);
    put32(&mut data, 0x98, 0x0002_0002);
    put32(&mut data, 0x9c, 0x3333_3333);
    put16(&mut data, 0xa0, 0x34);
    put16(&mut data, 0xa2, 0x0001);
    put16(&mut data, 0xa4, 0x14);
    put16(&mut data, 0xa6, (-4_i16) as u16);
    put(&mut data, 0xa8, &[0x04, 0x01, 0x02, 0x03]);
    put(&mut data, 0xac, &[0, 127, 0, 127]);
    put(&mut data, 0xb0, &[127, 127, 0xf4, 5]);
    put32(&mut data, 0xb4, 0);
    put32(&mut data, 0xb8, 0);
    put16(&mut data, 0xbc, 0x053e);
    put16(&mut data, 0xbe, 0x5683);
    put32(&mut data, 0xc0, 0x0000_407f);
    put(&mut data, 0xc4, &[4]);
    put16(&mut data, 0xc8, (-2_i16) as u16);
    put16(&mut data, 0xcc, 3);
    put16(&mut data, 0xd4, 0x1c);
    put16(&mut data, 0xd6, 0x0002);
    put16(&mut data, 0xd8, 0x14);
    put16(&mut data, 0xda, 0);
    put(&mut data, 0xdc, &[0x80, 0, 0, 0]);
    put(&mut data, 0xe0, &[60, 72, 1, 100]);
    put(&mut data, 0xe4, &[100, 50, 1, 0xff]);
    put32(&mut data, 0xe8, 32);
    put32(&mut data, 0xec, 0);
    put(&mut data, 0xf0, &[0x11; 64]);
    put(&mut data, 0x130, &[0x55; 0x10]);
    put(&mut data, 0x140, &[0x99; 8]);
    data
}

fn slz_block(mode: u8, raw: u32, payload: &[u8], delta: u32) -> Vec<u8> {
    let mut bytes = b"SLZ".to_vec();
    bytes.push(mode);
    bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&raw.to_le_bytes());
    bytes.extend_from_slice(&delta.to_le_bytes());
    bytes.extend_from_slice(payload);
    bytes
}

fn fixture_slz_chain() -> Vec<u8> {
    [
        slz_block(0, 1, b"a", 17),
        slz_block(0, 2, b"bc", 18),
        slz_block(0, 3, b"def", 0),
    ]
    .concat()
}

/// An `FSS\0` scene package with one command block and one named node.
fn fixture_ssf() -> Vec<u8> {
    let mut payload = Vec::new();
    for word in [99_u32, 2, 1, 1, 3] {
        payload.extend_from_slice(&word.to_le_bytes());
    }
    let mut node = [0_u8; 160];
    put16(&mut node, 0, 160);
    put16(&mut node, 2, 144);
    put(&mut node, 4, &(-1_i32).to_le_bytes());
    put(&mut node, 15, &[10]);
    put(&mut node, 144, b"dust");
    payload.extend_from_slice(&node);
    payload.extend_from_slice(&1_u32.to_le_bytes());
    block(b"FSS\0", &payload, 0, 0)
}

/// A shadow-parameter node record, driven directly rather than through a tree.
fn fixture_ssf_node() -> Vec<u8> {
    let mut data = vec![0_u8; 0xc0];
    put(&mut data, 15, &[1]);
    put(&mut data, 0x1c, &[0x80]);
    put(&mut data, 4, &(-1_i32).to_le_bytes());
    put(&mut data, 0x91, &[2, 3, 2, 255, 19, 51, 43]);
    put32(&mut data, 0x98, 0x8000_0000);
    put32(&mut data, 0xa0, (-1f32).to_bits());
    put32(&mut data, 0xb8, 100f32.to_bits());
    put32(&mut data, 0xbc, 0x7fc0_0042);
    data
}

/// A package whose `FPS\0` segment at `0x100` names one shared FIS image.
fn fixture_texture() -> Vec<u8> {
    let mut bytes = vec![0_u8; 512];
    put32(&mut bytes, 0x118, 0x70);
    put32(&mut bytes, 0x150, 1);
    put16(&mut bytes, 0x184, 4);
    put16(&mut bytes, 0x186, 7);
    put32(&mut bytes, 0x1a8, (-320_i32) as u32);
    bytes
}

fn fixture_texture_order() -> Vec<u8> {
    let mut bytes = vec![0_u8; 128];
    put(&mut bytes, 32, b"FISA");
    put16(&mut bytes, 48, 2);
    put16(&mut bytes, 50, 1);
    put32(&mut bytes, 52, 6);
    put32(&mut bytes, 56, 80);
    put32(&mut bytes, 60, 2);
    put32(&mut bytes, 64, 96);
    put32(&mut bytes, 68, (-3_i32) as u32);
    bytes
}

fn fixture_attachment() -> Vec<u8> {
    let mut bytes = vec![0_u8; 256];
    put(&mut bytes, 48, b"TEST");
    put32(&mut bytes, 60, 32);
    put(&mut bytes, 80, b"FISA");
    put16(&mut bytes, 96, 1);
    put32(&mut bytes, 100, 2);
    put32(&mut bytes, 104, 160);
    put32(&mut bytes, 108, 2);
    bytes
}

fn fixture_tgil() -> Vec<u8> {
    let mut bytes = vec![0_u8; 0x50];
    put(&mut bytes, 0, &[2, 3, 4, 5]);
    put32(&mut bytes, 4, 123);
    for (offset, bits) in [
        (8_usize, 0x8000_0000_u32),
        (0x14, 0x7fc0_1234),
        (0x24, 0x3f00_0000),
        (0x3c, 50f32.to_bits()),
        (0x34, 0x8000_0001),
    ] {
        put32(&mut bytes, offset, bits);
    }
    put(&mut bytes, 0x38, &[1, 255, 2, 3]);
    put(&mut bytes, 0x40, &[7, 8, 9, 10]);
    put(&mut bytes, 0x4f, &[11]);
    bytes
}

fn fixture_vif_unpack() -> Vec<u8> {
    let mut bytes = vec![0, 0x40, 3, 0x72];
    bytes.extend_from_slice(&[80, 150, 255]);
    bytes
}

fn fixture_vif_registers() -> Vec<u8> {
    [
        0x3000_0000_u32,
        1,
        2,
        3,
        128,
        0xa000_0000,
        0x5555_5555,
        0x5000_0001,
        0x3100_0000,
        9,
        9,
        9,
        0,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect()
}

/// A datacenter index: a Kods of group pointers wrapping a stored SLZ block.
fn fixture_datacenter() -> Vec<u8> {
    fn kods(values: &[u32]) -> Vec<u8> {
        let mut out = b"Kods".to_vec();
        out.extend_from_slice(&(values.len() as u32).to_le_bytes());
        for value in values {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }
    let mut pointers = [u32::MAX; 20];
    pointers[10] = 0;
    pointers[11] = 48;
    let mut group = kods(&pointers);
    group.extend(kods(&[0, 4, 4, 4, 4, 4, 4, 4, 4, 4]));
    group.extend(kods(&[0, 0, 4]));
    let mut index = kods(&[u32::MAX, u32::MAX, 0]);
    index.extend_from_slice(b"SLZ\0");
    index.extend_from_slice(&(group.len() as u32).to_le_bytes());
    index.extend_from_slice(&(group.len() as u32).to_le_bytes());
    index.extend_from_slice(&0_u32.to_le_bytes());
    index.extend(group);
    index
}

// ------------------------------------------------------------------- cases --

/// Chain walking, containers, compression and the source-driven indexes.
fn container_cases() -> Vec<Case> {
    use lycoris_formats::{datacenter::DataCenter, kods::Kods, package::Inventory, slz};
    vec![
        Case::new("chain::segments", fixture_chain(), |bytes| {
            chain::segments(bytes, 8).is_ok()
        }),
        Case::new("kods::Kods::parse", fixture_kods(), |bytes| {
            let Ok(table) = Kods::parse(bytes, 3) else {
                return false;
            };
            for index in 0..table.count.min(64) {
                let _ = table.internal_address(index);
                let _ = table.raw(index, true);
                let _ = table.external_span(index, 6144);
            }
            let _ = table.internal_slices();
            true
        }),
        Case::new("slz::decode_chain", fixture_slz_chain(), |bytes| {
            slz::decode_chain(bytes, 64, 8).is_ok()
        }),
        Case::new("slz::Header::parse", fixture_slz_chain(), |bytes| {
            slz::Header::parse(bytes).is_ok()
        }),
        Case::new(
            "slz::decode_payload",
            b"the quick brown fox jumps over".to_vec(),
            |bytes| {
                let mut accepted = false;
                for mode in 0..4 {
                    accepted |= slz::decode_payload(bytes, mode, bytes.len(), bytes.len()).is_ok();
                }
                accepted
            },
        ),
        Case::new("package::Inventory::read", fixture_inventory(), |bytes| {
            Inventory::read(bytes, 10).is_ok()
        }),
        Case::new(
            "iso::parse_root_directory",
            fixture_iso_directory(),
            |bytes| lycoris_formats::iso::parse_root_directory(bytes, 54 * 2048).is_ok(),
        ),
        Case::new(
            "datacenter::DataCenter::load",
            fixture_datacenter(),
            |bytes| {
                let source = Bytes {
                    index: DiskIndex(5),
                    data: bytes.to_vec(),
                };
                let Ok(mut center) = DataCenter::load(&source, 4096) else {
                    return false;
                };
                for entity in [0_u32, 1, 2] {
                    let _ = center.regions(entity, 4);
                }
                true
            },
        ),
        Case::new(
            "build::identify",
            b"pad BASLUS-21262-* pad".to_vec(),
            |bytes| lycoris_formats::build::identify(&Overlay(bytes.to_vec())).is_ok(),
        ),
    ]
}

/// Mesh, texture and scene-graph readers.
fn geometry_cases() -> Vec<Case> {
    use lycoris_formats::{
        dnal, fis, fps, model, palette_morph, physique, rlf, rta, ssf, texture, texture_order, vif,
    };
    vec![
        Case::new("camera::parse", fixture_camera(), |bytes| {
            lycoris_formats::camera::parse(bytes).is_ok()
        }),
        Case::new("tgil::parse", fixture_tgil(), |bytes| {
            lycoris_formats::tgil::parse(bytes).is_ok()
        }),
        Case::new("dnal::parse", fixture_dnal_grid(), |bytes| {
            let Ok(grid) = dnal::parse(bytes, 64) else {
                return false;
            };
            let _ = grid.sample_count();
            for x in 0..4_usize {
                for z in 0..4_usize {
                    let _ = grid.sample(x, z);
                }
            }
            true
        }),
        Case::new("dnal::from_segment", fixture_dnal_segment(), |bytes| {
            let Ok(list) = chain::segments(bytes, 4) else {
                return false;
            };
            let Some(first) = list.first() else {
                return false;
            };
            dnal::from_segment(first, 64).is_ok()
        }),
        Case::new("rlf::parse", fixture_rlf(), |bytes| {
            rlf::parse(bytes, 1, 1).is_ok()
        }),
        Case::new("rta::parse", fixture_rta(), |bytes| {
            let Ok(tree) = rta::parse(bytes, 64, 64) else {
                return false;
            };
            for index in 0..tree.nodes.len().min(64) {
                let _ = tree.children(index);
                let _ = tree.name_of(index);
            }
            true
        }),
        Case::new("rta::from_chain", fixture_rta_chain(), |bytes| {
            let Ok(list) = chain::segments(bytes, 8) else {
                return false;
            };
            rta::from_chain(&list, 64, 64).is_ok()
        }),
        Case::new("rta::from_collision_chain", fixture_rta_chain(), |bytes| {
            rta::from_collision_chain(bytes, 8, 64, 64).is_ok()
        }),
        Case::new("fps::records", fixture_fps(), |bytes| {
            let Ok(list) = chain::segments(bytes, 4) else {
                return false;
            };
            let Some(first) = list.first() else {
                return false;
            };
            let Ok(records) = fps::records(first, 4) else {
                return false;
            };
            let Ok(draws) = fps::draw_records(first, 4) else {
                return true;
            };
            let _ = fps::draw_bindings(first.data, &records, &draws);
            for record in &records {
                let _ = record.geometry(bytes, 16.0, 64, 64);
            }
            true
        }),
        Case::new("model::prepare", fixture_model(), |bytes| {
            let Ok(list) = chain::segments(bytes, 4) else {
                return false;
            };
            let Some(first) = list.first() else {
                return false;
            };
            let limits = model::Limits {
                records: 4,
                vertices: 256,
                triangles: 256,
            };
            let Ok(prepared) = model::prepare(first, 16.0, vif::Registers::default(), limits)
            else {
                return false;
            };
            let _ = prepared.decode_textures(
                bytes,
                &[],
                model::TextureLimits {
                    image_bytes: 64,
                    total_pixels: 64,
                    vram_bytes: 64,
                },
            );
            true
        }),
        Case::new("fis::parse", fixture_fis(), |bytes| {
            let Ok(image) = fis::parse(bytes, 0, 16) else {
                return false;
            };
            let _ = image.dimensions();
            let _ = image.validate_pixel_size();
            let _ = image.linear_rgba(4);
            true
        }),
        Case::new("texture::entries", fixture_texture(), |bytes| {
            let Some(segment) = segment_at(b"FPS\0", bytes, 0x100) else {
                return false;
            };
            let Ok(list) = texture::entries(bytes, &segment, 4) else {
                return false;
            };
            for entry in &list {
                let _ = entry.decode_rgba(bytes, 0, 64, 1, 0);
            }
            let _ = texture::by_id(&list, 7);
            true
        }),
        Case::new(
            "texture_order::parse_at",
            fixture_texture_order(),
            |bytes| texture_order::parse_at(bytes, 32, 16, 2).is_ok(),
        ),
        Case::new(
            "texture_order::find_attachment",
            fixture_attachment(),
            |bytes| texture_order::find_attachment(bytes, 0, None, false, 2, 1).is_ok(),
        ),
        // Driven through the chain walker so the walker's own invariants are
        // exercised too; RB-001 (short hand-built segments) has its own test.
        Case::new("palette_morph::records", fixture_palette_morph(), |bytes| {
            let Ok(list) = chain::segments(bytes, 4) else {
                return false;
            };
            let Some(segment) = list.first() else {
                return false;
            };
            let Ok(records) = palette_morph::records(segment, 16) else {
                return false;
            };
            let _ = palette_morph::package_overrides(
                bytes,
                segment,
                palette_morph::Limits {
                    records: 16,
                    entries: 64,
                    textures: 64,
                    image_bytes: 4096,
                },
            );
            !records.is_empty()
        }),
        Case::new(
            "physique::parse_header",
            fixture_physique_header(),
            |bytes| {
                let Some(segment) = segment_at(b"IDOM", bytes, 0) else {
                    return false;
                };
                let Ok(header) = physique::parse_header(&segment, 1, 1) else {
                    return false;
                };
                for index in 0..4 {
                    let _ = header.inverse_bind_rows(index);
                }
                true
            },
        ),
        Case::new(
            "physique::influence_blocks",
            fixture_physique_blocks(),
            |bytes| {
                let header = physique::Header {
                    block_count: 1,
                    bone_nodes: vec![0, 1],
                    inverse_bind: vec![],
                    double_buffered: false,
                    blocks: bytes,
                };
                let Ok(blocks) = header.influence_blocks(2, 3) else {
                    return false;
                };
                for block in &blocks {
                    let _ = block.bone_slots(2);
                    for index in 0..4 {
                        let _ = block.weight(index);
                        let _ = block.effective_weight(0, index);
                    }
                }
                true
            },
        ),
        Case::new("ssf::parse", fixture_ssf(), |bytes| {
            let Ok(list) = chain::segments(bytes, 4) else {
                return false;
            };
            let Some(first) = list.first() else {
                return false;
            };
            let Ok(tree) = ssf::parse(first, 4, 16) else {
                return false;
            };
            let _ = tree.hierarchy();
            for node in &tree.nodes {
                let _ = node.parent();
                let _ = node.local_transform();
                let _ = node.pivot_transform();
                let _ = node.referenced_segment(&list);
                let _ = node.suppresses_spf_attach();
                let _ = node.volume_shadow_parameters();
            }
            true
        }),
        Case::new(
            "ssf::Node::shadow_parameters",
            fixture_ssf_node(),
            |bytes| {
                let node = ssf::Node {
                    offset: 0,
                    data: bytes,
                    name: None,
                };
                let _ = node.shadow_flags();
                let _ = node.authored_render_flags();
                let _ = node.light_mask();
                node.volume_shadow_parameters().is_ok()
            },
        ),
        Case::new("vif::unpack", fixture_vif_unpack(), |bytes| {
            let Ok(Some(packet)) = vif::unpack(bytes, 0) else {
                return false;
            };
            let registers = vif::Registers {
                mask: Some(0x4040_4040),
                row: Some([0, 0, 0, 128]),
                ..Default::default()
            };
            let _ = packet.colours(Some(&registers));
            let _ = packet.colours(None);
            let _ = packet.geometry_values(16.0);
            for vector in 0..4 {
                for component in 0..4 {
                    let _ = packet.integer(vector, component);
                }
            }
            true
        }),
        Case::new("vif::registers_before", fixture_vif_registers(), |bytes| {
            vif::registers_before(bytes, 0, 48, 10).is_ok()
        }),
        Case::new(
            "topology::triangles",
            [4_u32, 1, 3]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect(),
            |bytes| {
                let indices: Vec<u32> = bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .copied()
                    .map(u32::from_le_bytes)
                    .collect();
                lycoris_formats::topology::triangles(&indices, 8, 64).is_ok()
            },
        ),
    ]
}

/// Script, text, schedule and item-table readers.
fn script_cases() -> Vec<Case> {
    use lycoris_formats::{evd, item_parameters::ItemParameters, rmf, schedule};
    vec![
        Case::new("evd::Script::parse", fixture_evd_script(), |bytes| {
            let Ok(script) = evd::Script::parse(bytes, 1024, 8) else {
                return false;
            };
            for index in 0..script.marker_count().min(64) + 1 {
                if let Ok(Some(offset)) = script.marker(index) {
                    let _ = script.instruction(offset);
                }
            }
            let _ = script.entry_walk(1.5);
            let _ = script.entry_walk(0.0);
            let _ = script.entry_walk(-1.0);
            true
        }),
        Case::new("evd::survey_markers", fixture_evd_script(), |bytes| {
            evd::survey_markers(bytes, 8).is_ok()
        }),
        Case::new("evd::scan_containers", fixture_evd_container(), |bytes| {
            let limits = evd::ScanLimits {
                depth: 4,
                decoded_bytes: 1 << 20,
                blocks: 64,
                records: 256,
            };
            let mut seen = 0usize;
            let _ = evd::scan_containers(bytes, &limits, &mut |_, _| seen += 1);
            seen > 0
        }),
        Case::new("rmf::Rmf::parse", fixture_rmf(), |bytes| {
            let glyphs = rmf::GlyphTable::empty();
            let Ok(parsed) = rmf::Rmf::parse(
                bytes,
                rmf::Options::default(),
                rmf::Limits {
                    max_payload_bytes: 1 << 20,
                    max_packets: 256,
                    max_table_entries: 256,
                    max_tokens: 4096,
                    max_sentence_depth: 4,
                },
                &glyphs,
            ) else {
                return false;
            };
            let _ = parsed.reconstruct();
            true
        }),
        Case::new("rmf::decode_tokens", fixture_rmf(), |bytes| {
            let glyphs = rmf::GlyphTable::empty();
            let limits = rmf::Limits {
                max_payload_bytes: 1 << 20,
                max_packets: 256,
                max_table_entries: 256,
                max_tokens: 4096,
                max_sentence_depth: 4,
            };
            let mut budget = limits.max_tokens;
            rmf::decode_tokens(bytes, 0, &glyphs, &limits, 0, &mut budget).is_ok()
        }),
        Case::new("schedule::markers", fixture_schedule_list(), |bytes| {
            schedule::markers(bytes, 64).is_ok()
        }),
        Case::new("schedule::act_data", fixture_schedule_act(), |bytes| {
            schedule::act_data(bytes, 1 << 20).is_ok()
        }),
        Case::new(
            "item_parameters::ItemParameters::parse",
            fixture_item_parameters(),
            |bytes| {
                let Ok(table) = ItemParameters::parse(bytes, 2) else {
                    return false;
                };
                for index in 0..4 {
                    let _ = table.record(index);
                }
                true
            },
        ),
        Case::new("fas::parse", fixture_fas(), |bytes| {
            matches!(
                lycoris_formats::fas::parse(bytes, 64, lycoris_formats::fas::Limits::default()),
                Ok(Some(_))
            )
        }),
    ]
}

/// SAC container, probability model, frames and static VU references.
fn sac_cases() -> Vec<Case> {
    use lycoris_formats::sac::{self, EncodedStream, Frame, ProbabilityModel};
    vec![
        Case::new(
            "sac::ProbabilityModel::parse",
            fixture_sac_model(),
            |bytes| {
                let Ok((model, _)) = ProbabilityModel::parse(bytes) else {
                    return false;
                };
                for quantile in [0_u32, 1, 16382, 16383, u32::MAX] {
                    let _ = model.symbol(quantile);
                }
                true
            },
        ),
        Case::new("sac::Frame::parse", fixture_sac_frame(), |bytes| {
            Frame::parse(bytes).is_ok()
        }),
        Case::new("sac::EncodedStream::parse", fixture_sac_stream(), |bytes| {
            let Ok(mut stream) = EncodedStream::parse(bytes) else {
                return false;
            };
            let _ = stream.joint_stereo();
            let _ = stream.loop_entry();
            let _ = stream.final_frame_samples();
            // Bounded: a reader that never advances must not spin for ever.
            for _ in 0..1024 {
                match stream.next_frame() {
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => break,
                }
            }
            let _ = stream.rewind_to_loop();
            true
        }),
        Case::new("sac::idct::Tables", fixture_sac_idct(), |bytes| {
            sac::idct::Tables::from_static_reference(bytes).is_ok()
        }),
        Case::new("sac::pass1::Tables", fixture_sac_pass1(), |bytes| {
            sac::pass1::Tables::from_static_reference(bytes).is_ok()
        }),
        Case::new("sac::pass3::Tables", fixture_sac_pass3(), |bytes| {
            sac::pass3::Tables::from_static_reference(bytes).is_ok()
        }),
    ]
}

/// The SEQW container walk, driven end to end.
fn seqw_cases() -> Vec<Case> {
    use lycoris_formats::seqw::Seqw;
    vec![Case::new("seqw::Seqw::parse", fixture_seqw(), |bytes| {
        let Ok(bank) = Seqw::parse(bytes) else {
            return false;
        };
        let _ = bank.sections();
        let _ = bank.adpcm_area();
        let _ = bank.record_table_end();
        for index in 0..bank.instruments().len().min(16) {
            let _ = bank.body(index);
            let _ = bank.zones(index);
        }
        for program in 0..8_u16 {
            let _ = bank.program(program);
        }
        if let Ok(sequence_bank) = bank.sequence_bank() {
            for id in 0..sequence_bank.id_count.min(8) {
                if let Ok(record) = bank.sequence_record(id) {
                    for track in 0..4 {
                        let _ = bank.track(&record, track);
                    }
                }
            }
        }
        true
    })]
}

fn save_cases() -> Vec<Case> {
    use lycoris_formats::save::{DecodedTitleSave, TitleSave};
    vec![
        Case::new(
            "save::DecodedTitleSave::parse",
            fixture_title_save(),
            |bytes| DecodedTitleSave::parse(bytes).is_ok(),
        )
        .samples(1024),
        Case::new(
            "save::TitleSave::decode",
            fixture_encoded_title_save(),
            |bytes| TitleSave::decode(bytes).is_ok(),
        )
        .samples(1024),
    ]
}

// ------------------------------------------------------------------- tests --

#[test]
fn container_readers_survive_mutation() -> io::Result<()> {
    sweep_all("containers", container_cases())
}

#[test]
fn geometry_readers_survive_mutation() -> io::Result<()> {
    sweep_all("geometry", geometry_cases())
}

#[test]
fn script_readers_survive_mutation() -> io::Result<()> {
    sweep_all("scripts", script_cases())
}

#[test]
fn sac_readers_survive_mutation() -> io::Result<()> {
    sweep_all("sac", sac_cases())
}

#[test]
fn seqw_reader_survives_mutation() -> io::Result<()> {
    sweep_all("seqw", seqw_cases())
}

#[test]
fn save_readers_survive_mutation() -> io::Result<()> {
    sweep_all("save", save_cases())
}

// --------------------------------------------------------------- game data --

/// Representative VFS members. Disk indexes 518, 630, 712 and 960 contain map archives.
const GAME_MEMBERS: &[&str] = &[
    "1209#0.1/1~0",
    "518/3~0",
    "630/3~0",
    "712/3~0",
    "960/3~0",
    "960/8~0",
    "184",
    "185",
    "3",
];

/// Bytes of each member the game sweep holds. Members are well under this; it
/// exists so an unexpected VFS result cannot pull an arbitrary amount into the
/// sweep. A larger member is cut to its first window, which is still shipped
/// bytes, and truncation is one of the mutations anyway.
const GAME_WINDOW: usize = 8 * 1024 * 1024;

const GAME_INVENTORY_PREFIX: usize = 64 * 1024;
/// Seeded sample size and multi-byte corruption count per game member.
const GAME_SAMPLES: usize = 2048;
const GAME_RANDOM: usize = 512;

/// Every reader this sweep tries against a real member, ignoring the ones that
/// reject it. A member is game bytes, so no fixture assertion applies: the
/// requirement is only that nothing panics or hangs.
fn probe_member(bytes: &[u8]) -> bool {
    use lycoris_formats::{evd, fps, kods::Kods, package::Inventory, rmf, seqw::Seqw, slz};
    // Every limit here is the smallest that still admits the pristine member,
    // so the probe stays inside the runtime budget on a mutated one.
    let census = bytes
        .get(..bytes.len().min(GAME_INVENTORY_PREFIX))
        .unwrap_or(bytes);
    let _ = timed("package::Inventory::read", || Inventory::read(census, 4096));
    let _ = timed("kods::Kods::parse", || Kods::parse(bytes, 0));
    let _ = timed("slz::decode_chain", || {
        slz::decode_chain(bytes, 4 << 20, 16)
    });
    let _ = timed("seqw::Seqw::parse", || Seqw::parse(bytes));
    let _ = timed("evd::survey_markers", || evd::survey_markers(bytes, 1024));
    let glyphs = rmf::GlyphTable::empty();
    let limits = rmf::Limits {
        max_payload_bytes: 4 << 20,
        max_packets: 1024,
        max_table_entries: 1024,
        max_tokens: 4096,
        max_sentence_depth: 4,
    };
    let _ = timed("rmf::Rmf::parse", || {
        rmf::Rmf::parse(bytes, rmf::Options::default(), limits, &glyphs)
    });
    let Ok(list) = timed("chain::segments", || chain::segments(bytes, 65536)) else {
        return true;
    };
    for segment in list.iter().take(64) {
        match &segment.magic {
            b"FPS\0" => {
                let _ = timed("fps::records", || fps::records(segment, 64));
                let _ = timed("fps::draw_records", || fps::draw_records(segment, 64));
                let _ = timed("palette_morph::records", || {
                    lycoris_formats::palette_morph::records(segment, 64)
                });
                let _ = timed("texture::entries", || {
                    lycoris_formats::texture::entries(bytes, segment, 64)
                });
            }
            b"FSS\0" => {
                let _ = timed("ssf::parse", || {
                    lycoris_formats::ssf::parse(segment, 512, 512)
                });
            }
            b"DNAL" => {
                let _ = timed("dnal::from_segment", || {
                    lycoris_formats::dnal::from_segment(segment, 1 << 20)
                });
            }
            b"IDOM" => {
                let _ = timed("physique::parse_header", || {
                    lycoris_formats::physique::parse_header(segment, 512, 512)
                });
            }
            b"RTA\0" => {
                let _ = timed("rta::parse", || {
                    lycoris_formats::rta::parse(segment.payload(), 4096, 4096)
                });
            }
            _ => {}
        }
    }
    true
}

/// Optional real-asset sweep. Skips with a printed reason when
/// `LYCORIS_GAME_PATH` is unset; a skip is not a pass, and no game bytes are
/// copied into the repository. Seeded samples only, to stay inside roughly two
/// minutes.
#[test]
fn shipped_members_survive_sampled_mutation() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::Vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let mut findings = Vec::new();
    let mut total = 0usize;
    let mut swept = 0usize;
    for locator in GAME_MEMBERS {
        let address = match locator.parse() {
            Ok(address) => address,
            Err(error) => {
                println!("skipped {locator}: {error}");
                continue;
            }
        };
        let mut bytes = match vfs.read(&address) {
            Ok(bytes) => bytes,
            Err(error) => {
                println!("skipped {locator}: {error}");
                continue;
            }
        };
        let whole = bytes.len();
        bytes.truncate(GAME_WINDOW);
        // The locator is leaked so a finding can name it; there are nine.
        let name: &'static str = Box::leak(locator.to_string().into_boxed_str());
        let case = Case::new(name, bytes, probe_member)
            .samples(GAME_SAMPLES)
            .random(GAME_RANDOM);
        let counts = sweep(&case, &mut findings);
        total += counts.total();
        swept += 1;
        println!(
            "game/{name}: {} of {whole} B swept, {} mutations",
            case.fixture.len(),
            counts.total()
        );
    }
    source.validate_revision(&revision)?;
    println!("game data: {swept} members, {total} mutations");
    if findings.is_empty() {
        return Ok(());
    }
    let mut report = format!("{} robustness finding(s) in game data:\n", findings.len());
    for finding in &findings {
        let _ = writeln!(report, "  {finding}");
    }
    Err(io::Error::other(report))
}

// -------------------------------------------------------------- regressions --

// Regression cases for bounded readers. A panic is a defect; rejected malformed inputs must return errors.

#[test]
fn rb001_short_segment_payload_is_bounded() -> io::Result<()> {
    use lycoris_formats::palette_morph;
    let full = fixture_palette_morph();
    let mut findings = Vec::new();
    for length in 0..=16.min(full.len()) {
        let Some(data) = full.get(..length) else {
            continue;
        };
        let Some(segment) = segment_at(b"FPS\0", data, 0) else {
            continue;
        };
        let outcome = run_once(
            &|_: &[u8]| palette_morph::records(&segment, 16).is_ok(),
            data,
        );
        if let Some(detail) = outcome.panicked {
            findings.push(format!("{length} bytes: {detail}"));
        }
    }
    if findings.is_empty() {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "RB-001 still open: {}",
        findings.join("; ")
    )))
}
