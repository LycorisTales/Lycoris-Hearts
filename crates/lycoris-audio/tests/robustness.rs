use lycoris_audio::{
    adpcm::{self, BLOCK_BYTES, BLOCK_SAMPLES, Mode, State, Stream},
    bank::Bank,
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

const FULL_SWEEP_BYTES: usize = 4096;
const DEFAULT_SAMPLES: usize = 4096;
const RANDOM_CASES: usize = 256;
const CALL_BUDGET: Duration = Duration::from_secs(2);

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
    static CAPTURING: Cell<bool> = const { Cell::new(false) };
    static MESSAGE: RefCell<Option<String>> = const { RefCell::new(None) };
}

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

struct Outcome {
    accepted: bool,
    panicked: Option<String>,
    elapsed: Duration,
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
    CAPTURING.with(|flag| flag.set(true));
    let start = Instant::now();
    let result = panic::catch_unwind(AssertUnwindSafe(|| run(bytes)));
    let elapsed = start.elapsed();
    CAPTURING.with(|flag| flag.set(false));
    match result {
        Ok(accepted) => Outcome {
            accepted,
            panicked: None,
            elapsed,
        },
        Err(payload) => {
            let recorded = MESSAGE.with(|slot| slot.borrow_mut().take());
            Outcome {
                accepted: false,
                panicked: Some(recorded.unwrap_or_else(|| describe(payload.as_ref()))),
                elapsed,
            }
        }
    }
}

/// One reader entry point, wrapped so it reports only whether it accepted the
/// bytes; every other outcome is measured by the harness around it.
type Driver = Box<dyn Fn(&[u8]) -> bool>;

struct Case {
    name: &'static str,
    seed: u64,
    samples: usize,
    fixture: Vec<u8>,
    run: Driver,
}

impl Case {
    fn new(name: &'static str, fixture: Vec<u8>, run: impl Fn(&[u8]) -> bool + 'static) -> Self {
        Self {
            name,
            seed: seed_of(name),
            samples: DEFAULT_SAMPLES,
            fixture,
            run: Box::new(run),
        }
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

fn check(case: &Case, bytes: &[u8], mutation: String, findings: &mut Vec<Finding>) {
    let outcome = run_once(case.run.as_ref(), bytes);
    if let Some(detail) = outcome.panicked {
        let finding = Finding {
            case: case.name,
            kind: "panic",
            mutation,
            seed: case.seed,
            detail,
            head: head(bytes),
        };
        println!("FINDING {finding}");
        findings.push(finding);
        return;
    }
    if outcome.elapsed > CALL_BUDGET {
        let finding = Finding {
            case: case.name,
            kind: "over-time",
            mutation,
            seed: case.seed,
            detail: format!(
                "one call took {:?}, budget {CALL_BUDGET:?}",
                outcome.elapsed
            ),
            head: head(bytes),
        };
        println!("FINDING {finding}");
        findings.push(finding);
    }
}

fn sweep(case: &Case, findings: &mut Vec<Finding>) -> Counts {
    let full = case.fixture.as_slice();
    let mut counts = Counts::default();
    let mut rng = Rng::new(case.seed);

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
    let exhaustive = full.len() <= FULL_SWEEP_BYTES;

    let lengths: Vec<usize> = if exhaustive {
        (0..=full.len()).collect()
    } else {
        let mut list: Vec<usize> = (0..=64).collect();
        list.extend((0..case.samples).map(|_| rng.below(full.len() + 1)));
        list
    };
    for length in lengths {
        let Some(slice) = full.get(..length) else {
            continue;
        };
        counts.truncate += 1;
        check(case, slice, format!("truncate to {length}"), findings);
    }

    let bits = full.len().saturating_mul(8);
    let positions: Vec<usize> = if exhaustive {
        (0..bits).collect()
    } else {
        (0..case.samples).map(|_| rng.below(bits)).collect()
    };
    let mut buffer = full.to_vec();
    for position in positions {
        let (offset, bit) = (position / 8, position % 8);
        let Some(slot) = buffer.get_mut(offset) else {
            continue;
        };
        *slot ^= 1 << bit;
        counts.bitflip += 1;
        check(
            case,
            &buffer,
            format!("bitflip offset {offset} bit {bit}"),
            findings,
        );
        if let Some(slot) = buffer.get_mut(offset) {
            *slot ^= 1 << bit;
        }
    }

    let offsets: Vec<usize> = if exhaustive {
        (0..full.len()).collect()
    } else {
        (0..case.samples).map(|_| rng.below(full.len())).collect()
    };
    for offset in offsets {
        let Some(original) = full.get(offset).copied() else {
            continue;
        };
        for value in [0x00_u8, 0xff, 0x7f, 0x80] {
            if let Some(slot) = buffer.get_mut(offset) {
                *slot = value;
            }
            counts.bytesub += 1;
            check(
                case,
                &buffer,
                format!("byte {value:#04x} at offset {offset}"),
                findings,
            );
        }
        if let Some(slot) = buffer.get_mut(offset) {
            *slot = original;
        }
    }

    for index in 0..RANDOM_CASES {
        buffer.copy_from_slice(full);
        let edits = 1 + rng.below(8);
        let mut sites = Vec::new();
        for _ in 0..edits {
            let at = rng.below(full.len());
            let value = rng.byte();
            if let Some(slot) = buffer.get_mut(at) {
                *slot = value;
            }
            sites.push(format!("{at}={value:#04x}"));
        }
        counts.random += 1;
        check(
            case,
            &buffer,
            format!("random case {index} [{}]", sites.join(" ")),
            findings,
        );
    }
    counts
}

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

/// Thirty-two whole ADPCM blocks covering every defined filter, every defined
/// shift and the reserved shifts, with the loop, repeat and terminator flags,
/// and residual patterns from all-zero to all-`8` (the exact `-32768` bound).
/// The strict mode refuses the reserved-shift blocks and the hardware and
/// compatibility modes accept them, so the sweep starts from a body all three modes
/// have an answer for.
fn fixture_adpcm() -> Vec<u8> {
    let mut data = Vec::new();
    for index in 0..32_u8 {
        let filter = index % 5;
        let shift = index % 16;
        let mut block = [0_u8; BLOCK_BYTES];
        block[0] = (filter << 4) | shift;
        block[1] = match index % 4 {
            0 => 0x00,
            1 => 0x06, // loop start + repeat
            2 => 0x02, // repeat
            _ => 0x01, // end of chain
        };
        let payload = match index % 4 {
            0 => 0x11,
            1 => 0x88,
            2 => 0x77,
            _ => 0x00,
        };
        for byte in block.iter_mut().skip(2) {
            *byte = payload;
        }
        data.extend_from_slice(&block);
    }
    data
}

/// A complete SEQW container: an indexed sequence bank of two records, a `WAV `
/// block with two instruments, a 64-byte ADPCM area, padding and trailing
/// bytes. Copied from the SEQW format fixtures so those tests stay untouched.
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

// ------------------------------------------------------------------- cases --

fn audio_cases() -> Vec<Case> {
    vec![
        // The streaming path, in every arithmetic mode. `decode_into` is asked
        // for more blocks than the buffer holds so the capacity check is on the
        // swept path too.
        Case::new("adpcm::Stream::decode_into", fixture_adpcm(), |bytes| {
            let mut accepted = false;
            for mode in [Mode::Strict, Mode::Hardware, Mode::LegacyReference] {
                let Ok(mut stream) = Stream::new(bytes, mode) else {
                    continue;
                };
                let _ = stream.blocks();
                let _ = stream.trailing_bytes();
                let mut samples = vec![0_i16; adpcm::sample_capacity(bytes.len())];
                let blocks = stream.blocks();
                accepted |= stream.decode_into(&mut samples, blocks).is_ok();
                // A short buffer must be refused, not written past.
                let mut short = [0_i16; 1];
                let _ = stream.decode_into(&mut short, 1);
            }
            accepted
        }),
        // Block-at-a-time, which is what the mixer callback runs.
        Case::new("adpcm::decode_block", fixture_adpcm(), |bytes| {
            let mut accepted = false;
            for mode in [Mode::Strict, Mode::Hardware, Mode::LegacyReference] {
                let mut state = State::new(mode);
                let mut output = [0_i16; BLOCK_SAMPLES];
                for block in bytes.as_chunks::<BLOCK_BYTES>().0 {
                    if let Ok(header) = adpcm::decode_block(block, &mut state, &mut output) {
                        let _ = header.reserved_shift();
                        let _ = header.undefined_filter();
                        let _ = header.flags;
                        accepted = true;
                    }
                }
            }
            accepted
        }),
        // The formats-owned SEQW walk as the audio crate consumes it: every
        // stored body grouped into whole ADPCM blocks, then decoded.
        Case::new("bank::Bank::parse", fixture_seqw(), |bytes| {
            let Ok(bank) = Bank::parse(bytes) else {
                return false;
            };
            let _ = bank.wav_offset();
            let _ = bank.adpcm_offset();
            let _ = bank.declared_entries();
            let _ = bank.adpcm_area();
            for index in 0..bank.samples().len().min(16) {
                let _ = bank.body(index);
            }
            let bodies: Vec<(usize, &[u8])> = bank.playable_bodies().collect();
            for (_, body) in bodies {
                let Ok(mut stream) = Stream::new(body, Mode::Hardware) else {
                    continue;
                };
                let mut samples = vec![0_i16; adpcm::sample_capacity(body.len())];
                let blocks = stream.blocks();
                let _ = stream.decode_into(&mut samples, blocks);
            }
            true
        }),
    ]
}

// ------------------------------------------------------------------- tests --

#[test]
fn audio_readers_survive_mutation() -> io::Result<()> {
    sweep_all("audio", audio_cases())
}

// -------------------------------------------------------------- regressions --

// Regression cases for malformed audio inputs.
