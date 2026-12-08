//! A disc Play or Pop waits for its first input read before the producer
//! runs; an on-memory play does not. The fixture is the format tests' one-frame
//! looping SAC on zero tables, one 1024-frame return per wake.

use super::*;
use crate::{bgm_control::BgmOrigin, bgm_service::BgmCreditKind};
use lycoris_formats::sac::{decoder, idct, pass1, pass3};

const H: u64 = NATIVE_SAC_DISC_READ_WAKES as u64;

fn admission() -> BgmPreparedAdmission {
    let mut bytes = vec![0; 32];
    bytes[0..4].copy_from_slice(&32u32.to_le_bytes());
    // Loop sequence 7, the only and final frame, 1024 samples.
    bytes[8..10].copy_from_slice(&7u16.to_le_bytes());
    bytes[12..14].copy_from_slice(&7u16.to_le_bytes());
    bytes[14..16].copy_from_slice(&1023u16.to_le_bytes());
    let mut model = vec![0; 257];
    model[0] = 0xff;
    model[1] = 0x7f;
    bytes.extend_from_slice(&model);
    bytes.extend_from_slice(&[0xd9, 0x09, 4, 0, 7, 0, 0, 0, 0, 0, 0, 0]);
    let tables = work::QualifiedTables {
        tables: Arc::new(decoder::Tables {
            pass1: pass1::Tables {
                transform: [[0; 4]; 16],
                lookup: [[0; 2]; 512],
            },
            idct: idct::Tables {
                vectors: [[0; 4]; 256],
            },
            pass3: pass3::Tables {
                window: [[0; 4]; 128],
                synthesis: [[0; 4]; 8],
            },
        }),
    };
    let work = Arc::new(work::PreparedSource::prepare(bytes.into(), &tables).unwrap());
    let descriptor = BgmSourceDescriptor {
        music: 6,
        build: GameBuild::Usa,
        catalog: BgmCatalogEntryIdentity {
            build: GameBuild::Usa,
            table_address: 0x146740,
            table_bytes: 134 * 4,
            ordinal: 5,
            kind: 0,
            disk: 47,
            start_offset: 0,
        },
        disk: 47,
        offset: 0,
        bytes: u64::from(work.identity.bytes),
        identity: work.identity.clone(),
        source_revision: None,
    };
    let admission = BgmPreparedAdmission {
        descriptor: Arc::new(descriptor),
        work,
    };
    admission.validate().unwrap();
    admission
}

fn token(slot: u64) -> BgmToken {
    BgmToken {
        reset_id: 1,
        source_incarnation: 1,
        slot_incarnation: slot,
        request_serial: slot,
    }
}

fn play(token: BgmToken, resume: bool, on_memory: bool) -> BgmSourceCommand {
    BgmSourceCommand::Play {
        token,
        music: 6,
        start_offset: 0,
        resume,
        ramp: if resume { 60 } else { 0 },
        on_memory,
    }
}

struct Driver {
    work: BgmWorkState,
    prepared: Vec<BgmPreparedAdmission>,
    command_serial: u64,
    ee_tick: u64,
}

impl Driver {
    fn new() -> Self {
        Self {
            work: BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false)).unwrap(),
            prepared: vec![admission()],
            command_serial: 0,
            ee_tick: 0,
        }
    }

    /// One IOP wake: a BeforeRun credit names the next Run, a held one
    /// stays on the current Run.
    fn wake(&mut self, kind: BgmCreditKind, commands: Vec<BgmSourceCommand>) -> BgmSourceStep {
        if kind == BgmCreditKind::BeforeRun {
            self.ee_tick += 1;
        }
        let credit = BgmClockCredit {
            serial: self.work.last_credit_serial + 1,
            ee_tick: self.ee_tick,
            iop_frame: self.work.controls.iop_frame + 1,
            kind,
            dma_frames: 800,
        };
        let commands = commands
            .into_iter()
            .map(|command| {
                self.command_serial += 1;
                StampedBgmSourceCommand {
                    serial: self.command_serial,
                    origin: BgmOrigin {
                        session: 1,
                        tick: self.ee_tick,
                        order: 0,
                        serial: self.command_serial,
                    },
                    boundary: BgmBoundary::default().with_ee_tick(self.ee_tick),
                    command,
                }
            })
            .collect::<Vec<_>>();
        let step = self
            .work
            .execute(&self.prepared, &credit, &commands, BgmWorkBudget::default())
            .unwrap();
        self.work = step.next.clone();
        step
    }

    /// A fresh Play of music 6 on the next Run.
    fn start(&mut self, on_memory: bool) -> BgmSourceStep {
        let command = play(token(1), false, on_memory);
        self.wake(BgmCreditKind::BeforeRun, vec![command])
    }

    fn run(&mut self, count: u64) -> Vec<BgmSourceStep> {
        (0..count)
            .map(|_| self.wake(BgmCreditKind::BeforeRun, Vec::new()))
            .collect()
    }
}

fn did(step: &BgmSourceStep, kind: work::WorkReceiptKind) -> bool {
    step.work_receipts
        .iter()
        .any(|receipt| receipt.kind == kind)
}

fn has_receipt(step: &BgmSourceStep, kind: BgmReceiptKind) -> bool {
    step.receipts.iter().any(|receipt| receipt.kind == kind)
}

fn prepared(step: &BgmSourceStep) -> bool {
    did(step, work::WorkReceiptKind::Prepared)
}

fn filled(step: &BgmSourceStep) -> bool {
    did(step, work::WorkReceiptKind::InputFilled)
}

/// Index of the first step that carries output.
fn first_output(steps: &[BgmSourceStep]) -> usize {
    steps
        .iter()
        .position(|step| !step.output.is_empty())
        .expect("no output span")
}

fn played(step: &BgmSourceStep) -> u32 {
    step.next.controls.played_counter
}

fn next_frame(step: &BgmSourceStep) -> u64 {
    step.next.current.as_ref().unwrap().checkpoint.next_frame
}

#[test]
fn a_disc_play_produces_nothing_until_its_first_read_completes() {
    let mut driver = Driver::new();
    // steps[n - 1] is the wake at credit n; the Play is accepted at credit 1.
    let mut steps = vec![driver.start(false)];
    steps.extend(driver.run(H + 14));
    for n in 1..1 + H {
        let step = &steps[n as usize - 1];
        assert!(!filled(step) && !prepared(step), "credit {n}");
        assert!(step.output.is_empty(), "credit {n}");
    }
    let read = &steps[H as usize];
    assert!(filled(read) && prepared(read));
    let first = first_output(&steps) as u64 + 1;
    assert_eq!(first, 1 + H + 12);
    let span = &steps[first as usize - 1].output[0];
    assert_eq!((span.ring_before, span.source_frame_start), (0x800, 0));
    for n in 1..first {
        assert_eq!(played(&steps[n as usize - 1]), 0, "credit {n}");
    }
    assert_eq!(played(&steps[first as usize - 1]), 1);
}

#[test]
fn an_on_memory_play_has_no_disc_hold() {
    let mut driver = Driver::new();
    let mut steps = vec![driver.start(true)];
    steps.extend(driver.run(14));
    assert!(filled(&steps[0]) && prepared(&steps[0]));
    assert_eq!(first_output(&steps) + 1, 13);
    let span = &steps[12].output[0];
    assert_eq!((span.ring_before, span.source_frame_start), (0x800, 0));
}

#[test]
fn a_pop_rereads_before_the_pushed_producer_resumes() {
    let mut driver = Driver::new();
    driver.start(false);
    // Push from a playing wake whose producer has wrapped to its loop frame
    // (before the full ring makes it wait), so the first frame after the Pop
    // needs one input read.
    let steady = driver.run(28);
    assert!(steady.last().is_some_and(|step| !step.output.is_empty()));
    let producer = &driver.work.current.as_ref().unwrap().checkpoint.producer;
    assert!(!producer.cursor.finished && producer.input_end == producer.cursor.offset);
    let paused = driver.wake(
        BgmCreditKind::BeforeRun,
        vec![
            BgmSourceCommand::Push {
                token: token(1),
                handle: 1,
            },
            BgmSourceCommand::Stop {
                token: token(1),
                handle: 1,
                fade: 0,
            },
        ],
    );
    let saved = paused.next.retained.as_ref().unwrap().producer.next_frame;
    let mut retired = false;
    for _ in 0..4 {
        let step = driver.wake(BgmCreditKind::BeforeRun, Vec::new());
        if has_receipt(&step, BgmReceiptKind::SourceRetired) {
            retired = true;
            break;
        }
    }
    assert!(retired);
    // steps[k] is k wakes after the wake that admits the Pop.
    let pop = driver.wake(BgmCreditKind::BeforeRun, vec![play(token(2), true, false)]);
    let accepted = BgmReceiptKind::RequestAdmission { accepted: true };
    assert!(has_receipt(&pop, accepted));
    assert!(pop.next.retained.is_none());
    let mut steps = vec![pop];
    steps.extend(driver.run(H + 14));
    for (k, step) in steps.iter().enumerate().take(H as usize) {
        assert!(!filled(step) && !prepared(step), "{k} wakes after the Pop");
        assert_eq!(next_frame(step), saved, "{k} wakes after the Pop");
    }
    let read = &steps[H as usize];
    assert!(filled(read) && prepared(read));
    assert_eq!(next_frame(read), saved + 1);
    let first = first_output(&steps);
    assert_eq!(first as u64, H + 12);
    let span = &steps[first].output[0];
    assert_eq!(span.ring_before, 0x800);
    assert_eq!(span.token, token(2));
    assert_eq!(
        span.provenance[0]
            .origin
            .as_ref()
            .map(|origin| origin.serial),
        Some(saved)
    );
    assert!(steps[..first].iter().all(|step| played(step) == 0));
    assert_eq!(played(&steps[first]), 1);
}

#[test]
fn held_credits_count_toward_the_read() {
    let mut driver = Driver::new();
    let mut steps = vec![driver.start(false)];
    for _ in 0..H {
        steps.push(driver.wake(BgmCreditKind::Held, Vec::new()));
    }
    for (index, step) in steps.iter().enumerate() {
        assert_eq!(step.next.last_boundary.ee_tick, 1);
        assert_eq!(
            prepared(step),
            index as u64 == H,
            "IOP wake {}",
            step.next.controls.iop_frame
        );
    }
    assert_eq!(steps[H as usize].next.controls.iop_frame, 1 + H);
}

#[test]
fn the_read_counter_is_bounded_and_folded() {
    let mut driver = Driver::new();
    driver.start(false);
    let owner = driver.work.current.as_ref().unwrap();
    assert_eq!(owner.input_read_wakes, NATIVE_SAC_DISC_READ_WAKES - 1);
    let mut changed = driver.work.clone();
    changed.current.as_mut().unwrap().input_read_wakes = 0;
    changed.validate().unwrap();
    assert_ne!(changed.digest(), driver.work.digest());
    let mut excess = driver.work.clone();
    excess.current.as_mut().unwrap().input_read_wakes = NATIVE_SAC_DISC_READ_WAKES + 1;
    assert!(excess.validate().is_err());
}
