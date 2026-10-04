//! Sequencer, voice allocation and rendering tests. Synthetic containers isolate individual
//! behaviors; source-backed cases require explicit game paths.
use lycoris_audio::{
    bank::{SeBank, SeBankSet},
    mixer::Mixer,
    sequencer::{DropReason, PlaySe, SeParams, Synth, VoiceEvent},
};
use std::io;

// --- a minimal SEQW container ----------------------------------------------

/// One zone of one instrument record.
#[derive(Clone, Copy)]
struct Zone {
    flags: u8,
    note: (u8, u8),
    velocity: (u8, u8),
    volume: (u8, u8),
    coarse: i8,
    fine: i8,
    sample: u32,
}

impl Zone {
    fn full(sample: u32) -> Self {
        Self {
            flags: 0,
            note: (0, 127),
            velocity: (0, 127),
            volume: (0x40, 0x40),
            coarse: 0,
            fine: 0,
            sample,
        }
    }
    fn bytes(self) -> Vec<u8> {
        let mut zone = vec![0u8; 0x14];
        // A negative next link ends the chain, and the leading word must be
        // nonzero or the walk stops before this zone.
        zone[0x00..0x02].copy_from_slice(&(-1i16).to_le_bytes());
        zone[0x02..0x04].copy_from_slice(&0i16.to_le_bytes());
        zone[0x04] = self.flags;
        zone[0x08] = self.note.0;
        zone[0x09] = self.note.1;
        zone[0x0a] = self.velocity.0;
        zone[0x0b] = self.velocity.1;
        zone[0x0c] = self.volume.0;
        zone[0x0d] = self.volume.1;
        zone[0x0e] = self.coarse as u8;
        zone[0x0f] = self.fine as u8;
        zone[0x10..0x14].copy_from_slice(&self.sample.to_le_bytes());
        zone
    }
}

struct Instrument {
    program: u16,
    zone: Zone,
}

struct Sequence {
    kind: u16,
    priority: u8,
    tempo: u8,
    gate_mode: u8,
    tracks: Vec<Vec<u8>>,
}

fn record_bytes(index: usize, sequence: &Sequence) -> Vec<u8> {
    let count = sequence.tracks.len();
    let mut header = vec![0u8; 0x0c + count * 4];
    header[0x04..0x06].copy_from_slice(&(index as u16).to_le_bytes());
    header[0x06..0x08].copy_from_slice(&sequence.kind.to_le_bytes());
    header[0x08] = sequence.priority;
    header[0x09] = count as u8;
    header[0x0a] = sequence.tempo;
    header[0x0b] = sequence.gate_mode;
    let mut body = Vec::new();
    for (track, bytes) in sequence.tracks.iter().enumerate() {
        let relative = (header.len() - 0x0c + body.len()) as u32;
        let at = 0x0c + track * 4;
        header[at..at + 4].copy_from_slice(&relative.to_le_bytes());
        body.extend_from_slice(bytes);
    }
    header.extend_from_slice(&body);
    // Records are word aligned and their size includes the header.
    while !header.len().is_multiple_of(4) {
        header.push(0);
    }
    let size = header.len() as u32;
    header[0x00..0x04].copy_from_slice(&size.to_le_bytes());
    header
}

fn build(sequences: &[Sequence], instruments: &[Instrument], adpcm: &[u8]) -> Vec<u8> {
    // Sequence area: header, the indexed bank sentinel, the offset table, the
    // records themselves.
    let table_bytes = 4 + sequences.len() * 4;
    let mut table = Vec::new();
    let mut records = Vec::new();
    for (index, sequence) in sequences.iter().enumerate() {
        table.push((table_bytes + records.len()) as u32);
        records.extend_from_slice(&record_bytes(index, sequence));
    }
    let mut data = vec![0u8; 0x20];
    data[0..4].copy_from_slice(b"SEQW");
    data.extend_from_slice(&u32::MAX.to_le_bytes());
    for entry in &table {
        data.extend_from_slice(&entry.to_le_bytes());
    }
    data.extend_from_slice(&records);
    while !data.len().is_multiple_of(16) {
        data.push(0);
    }
    let wav_offset = data.len();

    // `WAV ` block: header, one record per instrument, then the ADPCM area.
    let record_bytes = 0x20;
    let header_size = 0x20 + instruments.len() * record_bytes;
    let mut wav = vec![0u8; header_size];
    wav[0..4].copy_from_slice(b"WAV ");
    wav[0x08..0x0c].copy_from_slice(&(header_size as u32).to_le_bytes());
    wav[0x0c..0x10].copy_from_slice(&((instruments.len() * record_bytes) as u32).to_le_bytes());
    wav[0x14..0x18].copy_from_slice(&(adpcm.len() as u32).to_le_bytes());
    let counts = (instruments.len() as u32) | ((instruments.len() as u32) << 16);
    wav[0x18..0x1c].copy_from_slice(&counts.to_le_bytes());
    for (index, instrument) in instruments.iter().enumerate() {
        let at = 0x20 + index * record_bytes;
        wav[at..at + 2].copy_from_slice(&(record_bytes as u16).to_le_bytes());
        wav[at + 2..at + 4].copy_from_slice(&instrument.program.to_le_bytes());
        let zone = instrument.zone.bytes();
        wav[at + 4..at + 4 + zone.len()].copy_from_slice(&zone);
    }
    wav[0x04..0x08].copy_from_slice(&((header_size + adpcm.len()) as u32).to_le_bytes());
    data.extend_from_slice(&wav);
    data.extend_from_slice(adpcm);
    data[0x04..0x08].copy_from_slice(&(wav_offset as u32).to_le_bytes());
    data[0x14..0x18].copy_from_slice(&(adpcm.len() as u32).to_le_bytes());
    data
}

/// Three blocks with a non-repeating end, so a voice is finite and audible.
fn one_shot() -> Vec<u8> {
    let mut blocks = Vec::new();
    for index in 0..3 {
        let mut block = [0x77u8; 16];
        block[0] = 0x0c;
        block[1] = if index == 2 { 0x01 } else { 0x00 };
        blocks.extend_from_slice(&block);
    }
    blocks
}

/// `<status> <vlq delay> [<vlq gate>] <data...>`; every delay here is one byte.
fn note(number: u8, delay: u8, gate: u8, velocity: u8) -> Vec<u8> {
    vec![number, delay, gate, velocity]
}
fn note_gate_is_delay(number: u8, delay: u8, velocity: u8) -> Vec<u8> {
    vec![number, delay, velocity]
}
fn control(controller: u8, value: u8, delay: u8) -> Vec<u8> {
    vec![0xb0, delay, controller, value]
}
fn program(program: u16, delay: u8) -> Vec<u8> {
    vec![
        0xc0,
        delay,
        (program & 0x7f) as u8,
        ((program >> 7) & 0x7f) as u8,
    ]
}
fn end_of_track() -> Vec<u8> {
    control(0x7f, 0, 0)
}

fn track(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

fn banks_with(data: Vec<u8>) -> io::Result<SeBankSet> {
    let mut banks = SeBankSet::new();
    banks.insert(SeBank::load(0, "fixture", data)?);
    Ok(banks)
}

fn request(id: u32) -> PlaySe {
    PlaySe {
        bank: 0,
        id,
        packed: 0,
        positional: false,
        spatial: None,
        params: SeParams {
            p5: 0,
            p6: 0x7f,
            p7: 0x40,
            p8: 0,
        },
    }
}

/// Run `ticks` frames and collect every event with the tick it happened on.
fn run(synth: &mut Synth, banks: &SeBankSet, ticks: u64) -> Vec<(u64, VoiceEvent)> {
    let mut log = Vec::new();
    for tick in 0..ticks {
        synth.begin_frame();
        for event in synth.frame(banks) {
            log.push((tick, *event));
        }
    }
    log
}

fn key_on_ticks(log: &[(u64, VoiceEvent)]) -> Vec<u64> {
    log.iter()
        .filter(|(_, event)| matches!(event, VoiceEvent::KeyOn { .. }))
        .map(|(tick, _)| *tick)
        .collect()
}

fn key_off_ticks(log: &[(u64, VoiceEvent)]) -> Vec<u64> {
    log.iter()
        .filter(|(_, event)| matches!(event, VoiceEvent::KeyOff { .. }))
        .map(|(tick, _)| *tick)
        .collect()
}

// --- fixtures ---------------------------------------------------------------

#[test]
fn delays_place_events_and_an_explicit_gate_times_the_note_off() -> io::Result<()> {
    let sequences = vec![Sequence {
        kind: 0,
        priority: 0x20,
        tempo: 75,
        gate_mode: 0,
        tracks: vec![track(&[
            program(0x100, 0),
            note(60, 4, 3, 127),
            note(62, 0, 2, 127),
            end_of_track(),
        ])],
    }];
    let instruments = vec![Instrument {
        program: 0x100,
        zone: Zone::full(0),
    }];
    let banks = banks_with(build(&sequences, &instruments, &one_shot()))?;
    let mut synth = Synth::new();
    synth.play_se(&banks, &request(0))?;
    let log = run(&mut synth, &banks, 16);
    // The program change has delay 0, so the first note runs on the same tick;
    // its delay of 4 puts the second note on tick 4.
    assert_eq!(key_on_ticks(&log), vec![0, 4]);
    // Gate 3 and gate 2 measured from their own note-on.
    assert_eq!(key_off_ticks(&log), vec![3, 6]);
    Ok(())
}

#[test]
fn gate_mode_one_makes_a_notes_gate_its_own_delay() -> io::Result<()> {
    let sequences = vec![Sequence {
        kind: 0,
        priority: 0x20,
        tempo: 75,
        gate_mode: 1,
        tracks: vec![track(&[
            program(0x100, 0),
            note_gate_is_delay(60, 5, 127),
            end_of_track(),
        ])],
    }];
    let instruments = vec![Instrument {
        program: 0x100,
        zone: Zone::full(0),
    }];
    let banks = banks_with(build(&sequences, &instruments, &one_shot()))?;
    let mut synth = Synth::new();
    synth.play_se(&banks, &request(0))?;
    let log = run(&mut synth, &banks, 16);
    assert_eq!(key_on_ticks(&log), vec![0]);
    assert_eq!(key_off_ticks(&log), vec![5]);
    Ok(())
}

#[test]
fn a_zero_velocity_note_is_a_note_off_and_zero_gate_selects_the_alternate_zones() -> io::Result<()>
{
    let sequences = vec![
        // Velocity 0 keys the held note off rather than starting another.
        Sequence {
            kind: 0,
            priority: 0x20,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![track(&[
                program(0x100, 0),
                note(60, 3, 40, 127),
                note(60, 0, 1, 0),
                end_of_track(),
            ])],
        },
        // Gate zero becomes status 0x91, which only bit-7 zones answer.
        Sequence {
            kind: 0,
            priority: 0x20,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![track(&[
                program(0x100, 0),
                note(60, 0, 0, 127),
                end_of_track(),
            ])],
        },
        Sequence {
            kind: 0,
            priority: 0x20,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![track(&[
                program(0x200, 0),
                note(60, 0, 0, 127),
                end_of_track(),
            ])],
        },
    ];
    let instruments = vec![
        Instrument {
            program: 0x100,
            zone: Zone::full(0),
        },
        Instrument {
            program: 0x200,
            zone: Zone {
                flags: 0x80,
                ..Zone::full(0)
            },
        },
    ];
    let data = build(&sequences, &instruments, &one_shot());
    let banks = banks_with(data)?;

    let mut synth = Synth::new();
    synth.play_se(&banks, &request(0))?;
    let log = run(&mut synth, &banks, 12);
    assert_eq!(key_on_ticks(&log), vec![0]);
    // The note off arrives on tick 3, well before its own gate of 40.
    assert_eq!(key_off_ticks(&log), vec![3]);

    // Program 0x100's only zone has flag bit 7 clear, so status 0x91 finds none.
    let mut synth = Synth::new();
    synth.play_se(&banks, &request(1))?;
    let log = run(&mut synth, &banks, 4);
    assert!(key_on_ticks(&log).is_empty());
    assert!(log.iter().any(|(_, event)| matches!(
        event,
        VoiceEvent::Dropped {
            reason: DropReason::NoZone,
            ..
        }
    )));

    // Program 0x200's zone does, so the same note sounds there.
    let mut synth = Synth::new();
    synth.play_se(&banks, &request(2))?;
    let log = run(&mut synth, &banks, 4);
    assert_eq!(key_on_ticks(&log), vec![0]);
    Ok(())
}

#[test]
fn zone_selection_honours_note_and_velocity_ranges() -> io::Result<()> {
    let sequences = vec![
        Sequence {
            kind: 0,
            priority: 0x20,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![track(&[
                program(0x100, 0),
                note(40, 0, 4, 100),
                end_of_track(),
            ])],
        },
        Sequence {
            kind: 0,
            priority: 0x20,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![track(&[
                program(0x100, 0),
                note(70, 0, 4, 100),
                end_of_track(),
            ])],
        },
        Sequence {
            kind: 0,
            priority: 0x20,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![track(&[
                program(0x100, 0),
                note(40, 0, 4, 10),
                end_of_track(),
            ])],
        },
    ];
    let instruments = vec![Instrument {
        program: 0x100,
        zone: Zone {
            note: (30, 50),
            velocity: (64, 127),
            ..Zone::full(0)
        },
    }];
    let banks = banks_with(build(&sequences, &instruments, &one_shot()))?;
    for (id, expected) in [(0u32, 1usize), (1, 0), (2, 0)] {
        let mut synth = Synth::new();
        synth.play_se(&banks, &request(id))?;
        let log = run(&mut synth, &banks, 4);
        assert_eq!(key_on_ticks(&log).len(), expected, "sequence {id}");
    }
    Ok(())
}

#[test]
fn program_change_resets_the_adsr_keep_and_override_masks() -> io::Result<()> {
    // Controller 0x18 overrides ADSR1 bits 8..14 with 0x40, then a program
    // select resets the pair, so the second note plays the zone's own register.
    let sequences = vec![Sequence {
        kind: 0,
        priority: 0x20,
        tempo: 75,
        gate_mode: 0,
        tracks: vec![track(&[
            program(0x100, 0),
            control(0x18, 0x40, 0),
            note(60, 2, 1, 127),
            program(0x100, 0),
            note(60, 0, 1, 127),
            end_of_track(),
        ])],
    }];
    let instruments = vec![Instrument {
        program: 0x100,
        zone: Zone::full(0),
    }];
    let banks = banks_with(build(&sequences, &instruments, &one_shot()))?;
    let mut synth = Synth::new();
    synth.play_se(&banks, &request(0))?;
    let log = run(&mut synth, &banks, 8);
    let registers: Vec<(u16, u16)> = log
        .iter()
        .filter_map(|(_, event)| match event {
            VoiceEvent::KeyOn { key, .. } => Some((key.adsr1, key.adsr2)),
            _ => None,
        })
        .collect();
    assert_eq!(registers.len(), 2);
    // `(zone.adsr1 & keep) | override` with keep clearing bits 8..14 and the
    // override holding 0x40 << 8.
    assert_eq!(registers[0], ((0x053f & 0x80ff) | 0x4000, 0x5fc3));
    assert_eq!(registers[1], (0x053f, 0x5fc3));
    Ok(())
}

#[test]
fn loop_commands_repeat_a_body_and_zero_repeats_for_ever() -> io::Result<()> {
    // `0x7D n` plays the body n times; `0x7D 0` never leaves it, and the
    // note-off table's gate refresh means the held note keys on only once.
    let body = |count: u8| {
        track(&[
            program(0x100, 0),
            control(0x7c, 0, 0),
            note(60, 2, 1, 127),
            control(0x7d, count, 0),
            end_of_track(),
        ])
    };
    let sequences = vec![
        Sequence {
            kind: 0,
            priority: 0x20,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![body(3)],
        },
        Sequence {
            kind: 0,
            priority: 0x20,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![body(0)],
        },
        // A held note: the gate outlives the loop, so the entry is only
        // refreshed and the voice never keys off.
        Sequence {
            kind: 0,
            priority: 0x20,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![track(&[
                program(0x100, 0),
                control(0x7c, 0, 0),
                note(60, 2, 6, 127),
                control(0x7d, 0, 0),
                end_of_track(),
            ])],
        },
    ];
    let instruments = vec![Instrument {
        program: 0x100,
        zone: Zone::full(0),
    }];
    let banks = banks_with(build(&sequences, &instruments, &one_shot()))?;

    let mut synth = Synth::new();
    synth.play_se(&banks, &request(0))?;
    let log = run(&mut synth, &banks, 40);
    assert_eq!(key_on_ticks(&log), vec![0, 2, 4]);

    let mut synth = Synth::new();
    synth.play_se(&banks, &request(1))?;
    let log = run(&mut synth, &banks, 21);
    assert_eq!(key_on_ticks(&log), (0..21).step_by(2).collect::<Vec<_>>());

    let mut synth = Synth::new();
    synth.play_se(&banks, &request(2))?;
    let log = run(&mut synth, &banks, 60);
    assert_eq!(key_on_ticks(&log), vec![0]);
    assert!(key_off_ticks(&log).is_empty(), "a held note keyed off");
    Ok(())
}

#[test]
fn voice_stealing_takes_the_worst_priority_and_refuses_a_worse_newcomer() -> io::Result<()> {
    // One track that keys on 48 distinct notes at tick zero, filling the ring.
    let mut filler = vec![program(0x100, 0)];
    for index in 0..48u8 {
        filler.push(note(30 + index, 0, 60, 127));
    }
    filler.push(end_of_track());
    let single = track(&[program(0x100, 0), note(60, 0, 60, 127), end_of_track()]);
    let sequences = vec![
        Sequence {
            kind: 0,
            priority: 0x20,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![track(&filler)],
        },
        // A numerically smaller priority is the more important sound.
        Sequence {
            kind: 0,
            priority: 0x01,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![single.clone()],
        },
        Sequence {
            kind: 0,
            priority: 0x30,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![single],
        },
    ];
    let instruments = vec![Instrument {
        program: 0x100,
        zone: Zone::full(0),
    }];
    let banks = banks_with(build(&sequences, &instruments, &one_shot()))?;

    let mut synth = Synth::new();
    synth.play_se(&banks, &request(0))?;
    synth.begin_frame();
    let voices: Vec<usize> = synth
        .frame(&banks)
        .iter()
        .filter_map(|event| match event {
            VoiceEvent::KeyOn { voice, .. } => Some(*voice),
            _ => None,
        })
        .collect();
    // The free ring starts as 0, 1, ... 47, which is the order it hands out.
    assert_eq!(voices, (0..48).collect::<Vec<_>>());
    assert_eq!(synth.busy_voices(), 48);

    // A better priority steals the last voice holding the worst one — the scan
    // keeps updating on `>=`, so ties resolve to the highest index — and takes
    // that slot straight back off the ring.
    synth.play_se(&banks, &request(1))?;
    synth.begin_frame();
    let events: Vec<VoiceEvent> = synth.frame(&banks).to_vec();
    let stolen: Vec<usize> = events
        .iter()
        .filter_map(|event| match event {
            VoiceEvent::Stolen { voice } => Some(*voice),
            _ => None,
        })
        .collect();
    let taken: Vec<usize> = events
        .iter()
        .filter_map(|event| match event {
            VoiceEvent::KeyOn { voice, .. } => Some(*voice),
            _ => None,
        })
        .collect();
    assert_eq!(stolen, vec![47]);
    assert_eq!(taken, vec![47]);

    // A worse priority steals nothing and the note is dropped, reported.
    synth.play_se(&banks, &request(2))?;
    synth.begin_frame();
    let events: Vec<VoiceEvent> = synth.frame(&banks).to_vec();
    assert!(events.iter().any(|event| matches!(
        event,
        VoiceEvent::Dropped {
            reason: DropReason::NoVoice,
            ..
        }
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, VoiceEvent::KeyOn { .. }))
    );
    Ok(())
}

#[test]
fn a_program_no_loaded_bank_declares_is_reported_not_guessed() -> io::Result<()> {
    let sequences = vec![Sequence {
        kind: 0,
        priority: 0x20,
        tempo: 75,
        gate_mode: 0,
        tracks: vec![track(&[
            program(0x3ff, 0),
            note(60, 0, 4, 127),
            end_of_track(),
        ])],
    }];
    let instruments = vec![Instrument {
        program: 0x100,
        zone: Zone::full(0),
    }];
    let banks = banks_with(build(&sequences, &instruments, &one_shot()))?;
    let mut synth = Synth::new();
    synth.play_se(&banks, &request(0))?;
    let log = run(&mut synth, &banks, 4);
    assert!(log.iter().any(|(_, event)| matches!(
        event,
        VoiceEvent::Dropped {
            reason: DropReason::ProgramNotResident,
            ..
        }
    )));
    Ok(())
}

#[test]
fn a_rendered_note_is_audible_finite_and_does_not_clip() -> io::Result<()> {
    let sequences = vec![Sequence {
        kind: 0,
        priority: 0x20,
        tempo: 75,
        gate_mode: 0,
        tracks: vec![track(&[
            program(0x100, 0),
            note(60, 8, 2, 127),
            end_of_track(),
        ])],
    }];
    let instruments = vec![Instrument {
        program: 0x100,
        zone: Zone::full(0),
    }];
    let banks = banks_with(build(&sequences, &instruments, &one_shot()))?;
    let mut synth = Synth::new();
    let mut mixer = Mixer::new(48, 800);
    synth.play_se(&banks, &request(0))?;
    let mut block = vec![0i16; 1600];
    let mut peak = 0i32;
    let mut clipped = 0usize;
    let mut energy = 0u64;
    for _ in 0..30 {
        synth.begin_frame();
        let events = synth.frame(&banks).to_vec();
        mixer.apply(&events);
        let stats = mixer.render(&banks, &mut synth, &mut block);
        peak = peak.max(stats.peak);
        clipped += stats.clipped;
        energy += stats.energy;
    }
    assert!(peak > 0, "the fixture note rendered silence");
    assert_eq!(clipped, 0, "the fixture note clipped");
    assert!(energy > 0);
    // The body ends after three blocks, so nothing is still sounding.
    assert_eq!(mixer.sounding(), 0);
    Ok(())
}

// --- real assets ------------------------------------------------------------

fn game_path() -> Option<std::path::PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH")
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .or_else(|| std::env::var_os("LYCORIS_USA_FOLDER"))
        .map(std::path::PathBuf::from)
}

fn skip(reason: &str) {
    println!("skipped: {reason}");
}

/// Keep-SE record 0 renders a short, audible body without clipping.
#[test]
fn keep_se_record_zero_renders_a_nonzero_non_clipping_body() -> io::Result<()> {
    let Some(path) = game_path() else {
        skip("the USA release folder is not present");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let disk = lycoris_core::DiskIndex(lycoris_formats::seqw::KEEP_SE_DISK);
    let size = source.size(disk)?;
    let bytes = source.read_range(disk, 0, size)?;
    source.validate_revision(&revision)?;
    assert_eq!(bytes.len(), 450_560, "the keep-SE bank changed size");

    let bank = SeBank::load(0, "keep", bytes)?;
    assert_eq!(bank.programs().len(), 98);
    let mut banks = SeBankSet::new();
    banks.insert(bank);

    let mut synth = Synth::new();
    let mut mixer = Mixer::new(48, 800);
    let slot = synth.play_se(
        &banks,
        &PlaySe {
            bank: 0,
            id: 0,
            packed: 0,
            positional: false,
            spatial: None,
            params: SeParams {
                p5: 0,

                p6: 0x70,
                p7: 0x40,
                p8: 0,
            },
        },
    )?;
    let info = slot
        .and_then(|slot| synth.sequence_info(slot))
        .ok_or_else(|| io::Error::other("keep-SE record 0 did not start"))?;
    assert_eq!(info.tempo, 75);
    assert_eq!(info.tracks, 2);
    assert_eq!(info.increment, 0x1_0000, "tempo 75 is one tick per frame");

    let mut block = vec![0i16; 1600];
    let mut peak = 0i32;
    let mut clipped = 0usize;
    let mut key_ons = Vec::new();
    for _ in 0..120 {
        synth.begin_frame();
        let events = synth.frame(&banks).to_vec();
        for event in &events {
            if let VoiceEvent::KeyOn {
                note,
                program,
                key,
                zone_offset,
                ..
            } = event
            {
                key_ons.push((*note, *program, key.pitch, *zone_offset));
            }
            assert!(
                !matches!(event, VoiceEvent::Dropped { .. }),
                "keep-SE record 0 dropped a note: {event:?}"
            );
        }
        mixer.apply(&events);
        let stats = mixer.render(&banks, &mut synth, &mut block);
        peak = peak.max(stats.peak);
        clipped += stats.clipped;
    }
    assert!(peak > 0, "keep-SE record 0 rendered silence");
    assert_eq!(clipped, 0, "keep-SE record 0 clipped");
    assert_eq!(key_ons.len(), 3, "expected three notes, got {key_ons:?}");
    // Every note resolves to a zone inside the resident bank and plays at a
    // rate the pitch table can express.
    for (_, _, pitch, offset) in &key_ons {
        assert!(*pitch > 0 && *pitch <= 0x3fff, "pitch {pitch} out of range");
        assert!(*offset > 0x6880, "zone {offset:#x} is not in the WAV block");
    }
    assert_eq!(mixer.sounding(), 0, "record 0 never finished");
    Ok(())
}

/// Map 6's ambience id 259 is the `danro01h` fireplace: one looping note on
/// program `0x0C96`, which is the record the live-mixer audit keeps audible
/// across six seconds.
#[test]
fn map_six_id_259_resolves_program_0c96_and_keeps_looping() -> io::Result<()> {
    let Some(path) = game_path() else {
        skip("the USA release folder is not present");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let bytes = match lycoris_formats::seqw::map_bank(source.as_ref(), 6, 64 * 1024 * 1024)? {
        lycoris_formats::seqw::MapSlot::Bank(bytes) => bytes,
        other => {
            skip(&format!("map 6 has no SEQW slot: {other:?}"));
            return Ok(());
        }
    };
    source.validate_revision(&revision)?;

    let mut banks = SeBankSet::new();
    banks.insert(SeBank::load(8, "map:6", bytes)?);
    let mut synth = Synth::new();
    let mut mixer = Mixer::new(48, 800);
    synth.play_se(
        &banks,
        &PlaySe {
            bank: 8,
            id: 259,
            packed: 0,
            positional: false,
            spatial: None,
            params: SeParams {
                p5: 0,
                p6: 0x7f,
                p7: 0x40,
                p8: 0,
            },
        },
    )?;

    let mut block = vec![0i16; 1600];
    let mut programs = Vec::new();
    let mut peak = 0i32;
    let mut clipped = 0usize;
    // Six seconds, which is the window the live-mixer audit samples.
    for _ in 0..360 {
        synth.begin_frame();
        let events = synth.frame(&banks).to_vec();
        for event in &events {
            if let VoiceEvent::KeyOn { program, .. } = event {
                programs.push(*program);
            }
        }
        mixer.apply(&events);
        let stats = mixer.render(&banks, &mut synth, &mut block);
        peak = peak.max(stats.peak);
        clipped += stats.clipped;
    }
    assert_eq!(programs, vec![0x0c96]);
    assert!(peak > 0, "the fireplace rendered silence");
    assert_eq!(clipped, 0);
    assert_eq!(
        mixer.sounding(),
        1,
        "the fireplace stopped inside six seconds"
    );
    Ok(())
}

fn request_of_class(id: u32, class: u32) -> PlaySe {
    PlaySe {
        packed: 0x8000_0000 | (class << 28),
        ..request(id)
    }
}

/// Two records, each holding a note far longer than any test window.
fn held_note_bank() -> io::Result<SeBankSet> {
    let sequences = vec![
        Sequence {
            kind: 0,
            priority: 0x20,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![track(&[
                program(0x100, 0),
                note(60, 200, 200, 100),
                end_of_track(),
            ])],
        },
        Sequence {
            kind: 1,
            priority: 0x20,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![track(&[
                program(0x100, 0),
                note(62, 200, 200, 100),
                end_of_track(),
            ])],
        },
    ];
    let instruments = vec![Instrument {
        program: 0x100,
        zone: Zone::full(0),
    }];
    banks_with(build(&sequences, &instruments, &one_shot()))
}

/// `Csd_ sub_04AC` `0x0004AC`-`0x0005B8`, hand-computed.
///
/// A ramp from 127 to 0 over four frames walks `127 + (-127 * n) / 4` with a
/// MIPS `div`, which truncates toward zero: -31, -63, -95, then the target
/// exactly. A zero duration arrives on the first frame.
#[test]
fn the_level_ramp_is_the_modules_own_division() -> io::Result<()> {
    use lycoris_audio::sequencer::{LevelRamp, RampState};
    let mut ramp = LevelRamp::settled(0x7f);
    assert_eq!(ramp.step(), RampState::Idle);
    assert_eq!(ramp.current(), 0x7f);
    ramp.to(0, 4);
    let mut walked = Vec::new();
    let mut states = Vec::new();
    for _ in 0..4 {
        states.push(ramp.step());
        walked.push(ramp.current());
    }
    assert_eq!(walked, vec![96, 64, 32, 0]);
    assert_eq!(
        states,
        vec![
            RampState::Running,
            RampState::Running,
            RampState::Running,
            RampState::Finished
        ]
    );
    // Once it has landed the record is inactive and sends nothing more.
    assert_eq!(ramp.step(), RampState::Idle);

    // A zero duration skips the interpolation and lands at once.
    let mut instant = LevelRamp::settled(0x7f);
    instant.to(0, 0);
    assert_eq!(instant.step(), RampState::Finished);
    assert_eq!(instant.current(), 0);

    // A retrigger latches a new start from wherever the ramp had reached
    // (`0x0004C4`-`0x0004E0`): 127 + (-127 * 1)/10 = 115, then a two-frame
    // fade from 115 walks 115 + (-115 * 1)/2 = 58.
    let mut restart = LevelRamp::settled(0x7f);
    restart.to(0, 10);
    restart.step();
    assert_eq!(restart.current(), 115);
    restart.to(0, 2);
    restart.step();
    assert_eq!(restart.current(), 58);
    Ok(())
}

/// The key match, not a stop-all: a class-4 stop takes the class-4 sound and
/// leaves the class-1 one sounding.
#[test]
fn stop_se_matches_the_key_the_play_installed() -> io::Result<()> {
    let banks = held_note_bank()?;
    let mut synth = Synth::new();
    let four = synth
        .play_se(&banks, &request_of_class(0, 4))?
        .ok_or_else(|| io::Error::other("class-4 sound did not start"))?;
    let one = synth
        .play_se(&banks, &request_of_class(1, 1))?
        .ok_or_else(|| io::Error::other("class-1 sound did not start"))?;
    synth.begin_frame();
    synth.frame(&banks);
    assert_eq!(synth.playing(), 2);

    assert_eq!(
        synth.sequence_info(four).map(|info| info.key),
        Some(0xc000_0000)
    );
    assert_eq!(
        synth.sequence_info(one).map(|info| info.key),
        Some(0x9000_0000)
    );

    synth.begin_frame();
    assert_eq!(synth.stop_se(0x4000_0000, 0x7000_0000, 0), 1);
    synth.frame(&banks);
    assert!(synth.sequence_info(four).is_none());
    assert!(synth.sequence_info(one).is_some());
    assert_eq!(synth.playing(), 1);

    synth.begin_frame();
    assert_eq!(synth.stop_type_se(1, 0), 1);
    synth.frame(&banks);
    assert_eq!(synth.playing(), 0);
    Ok(())
}

#[test]
fn the_low_byte_mask_narrows_a_stop_to_one_sound() -> io::Result<()> {
    let banks = held_note_bank()?;
    let mut synth = Synth::new();
    let first = synth
        .play_se(
            &banks,
            &PlaySe {
                packed: 0xc000_0011,
                ..request(0)
            },
        )?
        .ok_or_else(|| io::Error::other("first sound did not start"))?;
    let second = synth
        .play_se(
            &banks,
            &PlaySe {
                packed: 0xc000_0022,
                ..request(1)
            },
        )?
        .ok_or_else(|| io::Error::other("second sound did not start"))?;
    synth.begin_frame();
    synth.frame(&banks);
    synth.begin_frame();
    assert_eq!(synth.stop_se(0x4000_0022, 0x7000_00ff, 0), 1);
    synth.frame(&banks);
    assert!(synth.sequence_info(first).is_some());
    assert!(synth.sequence_info(second).is_none());

    synth.begin_frame();
    assert_eq!(synth.fadeout_all_se(0), 1);
    synth.frame(&banks);
    assert_eq!(synth.playing(), 0);
    Ok(())
}

#[test]
fn stop_bank_type_se_compares_the_bank_argument() -> io::Result<()> {
    let sequences = vec![Sequence {
        kind: 0,
        priority: 0x20,
        tempo: 75,
        gate_mode: 0,
        tracks: vec![track(&[
            program(0x100, 0),
            note(60, 200, 200, 100),
            end_of_track(),
        ])],
    }];
    let instruments = vec![Instrument {
        program: 0x100,
        zone: Zone::full(0),
    }];
    let bytes = build(&sequences, &instruments, &one_shot());
    let mut banks = SeBankSet::new();
    banks.insert(SeBank::load(0, "keep", bytes.clone())?);
    banks.insert(SeBank::load(9, "event", bytes)?);
    let mut synth = Synth::new();
    let keep = synth
        .play_se(&banks, &request(0))?
        .ok_or_else(|| io::Error::other("keep sound did not start"))?;
    let event = synth
        .play_se(
            &banks,
            &PlaySe {
                bank: 9,
                ..request(0)
            },
        )?
        .ok_or_else(|| io::Error::other("event sound did not start"))?;
    synth.begin_frame();
    synth.frame(&banks);
    synth.begin_frame();
    assert_eq!(synth.stop_bank_type_se(9, 0), 1);
    synth.frame(&banks);
    assert!(synth.sequence_info(keep).is_some());
    assert!(synth.sequence_info(event).is_none());
    Ok(())
}

/// A zero fade sets `[slot+0x00]`'s bit 31 (`Csd_ 0x004FB4`) and the slot is
/// torn down by the **next** frame's walk (`0x0000FC`-`0x000120`), not inside
/// the call.
#[test]
fn a_zero_fade_stop_is_torn_down_by_the_next_frame() -> io::Result<()> {
    let banks = held_note_bank()?;
    let mut synth = Synth::new();
    let slot = synth
        .play_se(&banks, &request_of_class(0, 4))?
        .ok_or_else(|| io::Error::other("the sound did not start"))?;
    synth.begin_frame();
    synth.frame(&banks);
    assert_eq!(synth.busy_voices(), 1);

    synth.begin_frame();
    assert_eq!(synth.stop_se(0x4000_0000, 0x7000_0000, 0), 1);
    // Still holding the slot: the IOP has not walked it yet.
    assert_eq!(synth.playing(), 1);
    assert_eq!(
        synth.sequence_info(slot).map(|info| info.stopping),
        Some(true)
    );
    let events: Vec<VoiceEvent> = synth.frame(&banks).to_vec();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, VoiceEvent::SequenceEnd { .. }))
    );
    assert_eq!(synth.playing(), 0);
    assert_eq!(synth.busy_voices(), 0);
    Ok(())
}

/// A nonzero fade walks the sequence volume to zero one frame at a time,
/// rewriting every live voice's `VOLL`/`VOLR` on the way, and only then stops
/// the sound.
#[test]
fn a_fade_ramps_the_sequence_volume_and_stops_when_it_lands() -> io::Result<()> {
    let banks = held_note_bank()?;
    let mut synth = Synth::new();
    let slot = synth
        .play_se(&banks, &request_of_class(0, 4))?
        .ok_or_else(|| io::Error::other("the sound did not start"))?;
    synth.begin_frame();
    synth.frame(&banks);
    assert_eq!(synth.busy_voices(), 1);
    assert_eq!(synth.sequence_info(slot).map(|info| info.volume), Some(127));

    synth.begin_frame();
    assert_eq!(synth.stop_se(0x4000_0000, 0x7000_0000, 4), 1);
    let mut volumes = Vec::new();
    let mut levels = Vec::new();
    let mut ended = None;
    for frame in 0..6u64 {
        if frame > 0 {
            synth.begin_frame();
        }
        let events: Vec<VoiceEvent> = synth.frame(&banks).to_vec();
        for event in &events {
            match event {
                VoiceEvent::Relevel { voll, volr, .. } => levels.push((*voll, *volr)),
                VoiceEvent::SequenceEnd { .. } if ended.is_none() => ended = Some(frame),
                _ => {}
            }
        }
        if let Some(info) = synth.sequence_info(slot) {
            volumes.push(info.volume);
        }
    }
    // `Csd_ sub_04AC`'s own quotients, then the target exactly.
    assert_eq!(volumes, vec![96, 64, 32, 0]);
    // Four rewrites, monotonically quieter, ending in silence.
    assert_eq!(levels.len(), 4);
    assert!(
        levels.windows(2).all(|pair| pair[1].0 <= pair[0].0),
        "the fade did not fall: {levels:?}"
    );
    assert_eq!(levels.last().copied(), Some((0, 0)));
    // The slot is flagged on the frame the ramp lands and torn down on the
    // next walk, so the sound ends one frame later.
    assert_eq!(ended, Some(4));
    assert_eq!(synth.playing(), 0);
    Ok(())
}

#[test]
fn camp_stack_mutes_only_existing_eligible_se_and_restores_live_sequences() -> io::Result<()> {
    let banks = held_note_bank()?;
    let mut synth = Synth::new();
    let field = synth.play_se(&banks, &request_of_class(0, 4))?.unwrap();
    let excluded = synth.play_se(&banks, &request_of_class(1, 5))?.unwrap();
    synth.begin_frame();
    synth.frame(&banks);
    let initial = synth.track(0).unwrap().p6;
    assert_eq!(synth.stack_se(true, 12), 1);
    assert_eq!(
        synth.stack_se(true, 12),
        0,
        "repeated Push cannot replace the saved volume"
    );
    for tick in 1..=12 {
        synth.begin_frame();
        synth.frame(&banks);
        let expected = (i32::from(initial) - (i32::from(initial) * tick) / 12) as u8;
        assert_eq!(synth.track(0).unwrap().p6, expected);
        assert_eq!(
            synth.track(1).unwrap().p6,
            initial,
            "class5 remains audible"
        );
    }
    assert!(
        synth.sequence_info(field).is_some(),
        "mute must not stop the sequence"
    );
    assert!(synth.sequence_info(excluded).is_some());
    let menu = synth.play_se(&banks, &request_of_class(0, 0))?.unwrap();
    synth.begin_frame();
    synth.frame(&banks);
    assert_eq!(
        synth.track(2).unwrap().p6,
        initial,
        "new menu SE is audible"
    );
    assert_eq!(synth.stack_se(false, 12), 1);
    assert_eq!(synth.stack_se(false, 12), 0);
    for _ in 0..12 {
        synth.begin_frame();
        synth.frame(&banks);
    }
    assert_eq!(synth.track(0).unwrap().p6, initial);
    assert!(synth.sequence_info(menu).is_some());
    assert_eq!(synth.playing(), 3);
    Ok(())
}

/// `Csd_ 0x000C40`: a fifth `0x7C` is ignored, and a `0x7D` with no open frame
/// does nothing. Both would otherwise corrupt the four-deep stack.
#[test]
fn a_fifth_loop_start_is_ignored_and_a_stray_loop_end_does_nothing() -> io::Result<()> {
    let sequences = vec![Sequence {
        kind: 0,
        priority: 0x20,
        tempo: 75,
        gate_mode: 0,
        tracks: vec![track(&[
            control(0x7d, 2, 0),
            program(0x100, 0),
            control(0x7c, 0, 0),
            control(0x7c, 0, 0),
            control(0x7c, 0, 0),
            control(0x7c, 0, 0),
            control(0x7c, 0, 0),
            note(60, 1, 1, 100),
            control(0x7d, 2, 0),
            control(0x7d, 2, 0),
            control(0x7d, 2, 0),
            control(0x7d, 2, 0),
            control(0x7d, 2, 0),
            end_of_track(),
        ])],
    }];
    let instruments = vec![Instrument {
        program: 0x100,
        zone: Zone::full(0),
    }];
    let banks = banks_with(build(&sequences, &instruments, &one_shot()))?;
    let mut synth = Synth::new();
    synth.play_se(&banks, &request(0))?;
    let log = run(&mut synth, &banks, 64);
    // Four frames were opened and the fifth ignored, so four `0x7D`s find one
    // and the fifth is a no-op: the note plays 2^4 = 16 times.
    assert_eq!(key_on_ticks(&log).len(), 16);
    Ok(())
}

/// Controller `0x7A` (`Csd_ 0x000BDC`) rescales the tick increment in place,
/// which is the only retime a sequence can ask for.
#[test]
fn the_retime_controller_changes_the_tick_rate_mid_sequence() -> io::Result<()> {
    let sequences = vec![Sequence {
        kind: 0,
        priority: 0x20,
        tempo: 75,
        gate_mode: 0,
        tracks: vec![track(&[
            program(0x100, 1),
            control(0x7a, 32, 0),
            note(60, 200, 200, 100),
            end_of_track(),
        ])],
    }];
    let instruments = vec![Instrument {
        program: 0x100,
        zone: Zone::full(0),
    }];
    let banks = banks_with(build(&sequences, &instruments, &one_shot()))?;
    let mut synth = Synth::new();
    let slot = synth
        .play_se(&banks, &request(0))?
        .ok_or_else(|| io::Error::other("the sound did not start"))?;
    let info = synth
        .sequence_info(slot)
        .ok_or_else(|| io::Error::other("no sequence info"))?;
    assert_eq!(info.retime, 64);
    assert_eq!(info.increment, 0x1_0000);
    for _ in 0..3 {
        synth.begin_frame();
        synth.frame(&banks);
    }
    let info = synth
        .sequence_info(slot)
        .ok_or_else(|| io::Error::other("no sequence info"))?;
    assert_eq!(info.retime, 32);
    assert_eq!(info.increment, 0x8000);
    Ok(())
}

/// The envelope's release is what a note-off starts and what a stop skips:
/// `Csm_ 0x001C84` keys a voice off and the SPU2 runs `5FC3`'s release, while a
/// sequence stop takes the voice back at once and the mixer drops it.
#[test]
fn a_note_off_releases_the_envelope_and_a_stop_takes_the_voice_at_once() -> io::Result<()> {
    use lycoris_audio::voice::{Envelope, Phase};
    let mut envelope = Envelope::key_on(0x053f, 0x5fc3);
    for _ in 0..64 {
        envelope.tick();
    }
    assert_ne!(envelope.phase(), Phase::Release);
    assert!(envelope.level() > 0);
    envelope.key_off();
    assert_eq!(envelope.phase(), Phase::Release);
    // `5FC3` releases in fifteen output samples from wherever the envelope
    // stood, so the tail is audible and finite rather than an instant cut.
    let mut calls = 0;
    loop {
        calls += 1;
        if !envelope.tick() {
            break;
        }
        assert!(calls < 4096, "the release never finished");
    }
    assert_eq!(calls, 15);
    assert_eq!(envelope.level(), 0);

    // A stolen voice is not a release: `Mixer::apply` drops the slot outright.
    let banks = held_note_bank()?;
    let mut synth = Synth::new();
    synth.play_se(&banks, &request_of_class(0, 4))?;
    // A short block: the fixture body is three ADPCM blocks, so a whole 800
    // frames would outlast it and the contrast would be with silence.
    let mut mixer = Mixer::new(lycoris_audio::sequencer::VOICE_COUNT, 32);
    let mut block = vec![0i16; 64];
    synth.begin_frame();
    let events = synth.frame(&banks).to_vec();
    mixer.apply(&events);
    mixer.render(&banks, &mut synth, &mut block);
    assert_eq!(mixer.sounding(), 1);
    synth.begin_frame();
    synth.stop_se(0x4000_0000, 0x7000_0000, 0);
    let events = synth.frame(&banks).to_vec();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, VoiceEvent::Stolen { .. }))
    );
    mixer.apply(&events);
    assert_eq!(mixer.sounding(), 0);
    Ok(())
}

/// Csm 000754/001084: four slide steps and the fifth target write; Csd
/// 000154: a gate of eight expires eight ticks after its note-on.
#[test]
fn native_portamento_frames_and_gate_expiry() -> io::Result<()> {
    for (start, note_number, expected) in [
        (60, 72, [5144, 6001, 6858, 7715, 8572]),
        (72, 60, [7714, 6857, 6000, 5143, 4286]),
    ] {
        let sequences = [Sequence {
            kind: 0,
            priority: 0x20,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![track(&[
                program(0x100, 0),
                note(start, 1, 1, 127),
                control(0x05, 4, 0),
                control(0x41, 1, 0),
                note(note_number, 0, 8, 127),
                end_of_track(),
            ])],
        }];
        let banks = banks_with(build(
            &sequences,
            &[Instrument {
                program: 0x100,
                zone: Zone::full(0),
            }],
            &one_shot(),
        ))?;
        let mut synth = Synth::new();
        synth.play_se(&banks, &request(0))?;
        let log = run(&mut synth, &banks, 12);
        let voice = log
            .iter()
            .find_map(|(_, event)| match event {
                VoiceEvent::KeyOn { voice, note, .. } if *note == note_number => Some(*voice),
                _ => None,
            })
            .expect("slide note must start");
        let pitches: Vec<_> = log
            .iter()
            .filter_map(|(tick, event)| match event {
                VoiceEvent::Retune {
                    voice: current,
                    pitch,
                } if *current == voice => Some((*tick, *pitch)),
                _ => None,
            })
            .collect();
        assert_eq!(
            pitches,
            expected
                .into_iter()
                .enumerate()
                .map(|(step, pitch)| (step as u64 + 1, pitch))
                .collect::<Vec<_>>()
        );
        assert_eq!(key_off_ticks(&log), vec![1, 9]);
        assert!(
            !synth
                .diagnostics()
                .iter()
                .any(|entry| entry.code == "se.portamento.unsupported")
        );
    }
    Ok(())
}

#[test]
fn repeated_same_type_sequences_obey_native_quota_without_exhausting_slots() -> io::Result<()> {
    // A held track exposes leaked sequence ownership independently of ADPCM.
    // Type0x30 allows three; equal priorities retire the first matching slot.
    let sequences: Vec<_> = [14, 15, 1]
        .into_iter()
        .map(|priority| Sequence {
            kind: 0x30,
            priority,
            tempo: 75,
            gate_mode: 1,
            tracks: vec![vec![0xb0, 1, 0x7c, 0, 0xb0, 1, 0x7d, 0]],
        })
        .collect();
    let banks = banks_with(build(&sequences, &[], &[]))?;
    let mut synth = Synth::new();
    for _ in 0..200 {
        synth.begin_frame();
        assert!(synth.play_se(&banks, &request(0))?.is_some());
        synth.frame(&banks);
        assert!(synth.playing_of_kind(0x30) <= 3);
    }
    assert_eq!(synth.playing_of_kind(0x30), 3);
    assert!(
        synth.play_se(&banks, &request(1))?.is_none(),
        "worse priority must be refused at the type quota"
    );
    assert!(
        synth.play_se(&banks, &request(2))?.is_some(),
        "better priority must replace an existing sequence"
    );
    synth.frame(&banks);
    assert_eq!(synth.playing_of_kind(0x30), 3);
    Ok(())
}

#[test]
fn spatial_gain_updates_live_voice_without_restarting_sequence() -> io::Result<()> {
    use lycoris_engine::world::audio::SpatialVolume;
    let banks = banks_with(build(
        &[Sequence {
            kind: 0,
            priority: 32,
            tempo: 75,
            gate_mode: 0,
            tracks: vec![track(&[
                program(0, 0),
                note(60, 100, 100, 127),
                end_of_track(),
            ])],
        }],
        &[Instrument {
            program: 0,
            zone: Zone::full(0),
        }],
        &one_shot(),
    ))?;
    let mut synth = Synth::new();
    let mut play = request(0);
    play.positional = true;
    play.spatial = Some(SpatialVolume {
        token: 7,
        left: 12000,
        right: 6000,
        reverb: 0,
    });
    synth.play_se(&banks, &play)?;
    let first = run(&mut synth, &banks, 1);
    let (left, right) = first
        .iter()
        .find_map(|(_, e)| match e {
            VoiceEvent::KeyOn { key, .. } => Some((key.voll, key.volr)),
            _ => None,
        })
        .unwrap();
    assert!(left > 0 && (i32::from(left) - 2 * i32::from(right)).abs() <= 1);
    synth.begin_frame();
    synth.update_spatial(SpatialVolume {
        token: 7,
        left: 120,
        right: 60,
        reverb: 0,
    });
    let events = synth.frame(&banks);
    assert!(!events.iter().any(|e| matches!(e, VoiceEvent::KeyOn { .. })));
    let (quiet_left, quiet_right) = events
        .iter()
        .find_map(|e| match e {
            VoiceEvent::Relevel { voll, volr, .. } => Some((*voll, *volr)),
            _ => None,
        })
        .unwrap();
    assert!(quiet_left < left / 90 && quiet_right < right / 90);
    Ok(())
}

#[test]
fn usa_lfo_decoded_controllers_change_live_pcm_and_clone_replay_exactly() -> io::Result<()> {
    let sequence = |depth| Sequence {
        kind: 0,
        priority: 32,
        tempo: 75,
        gate_mode: 0,
        tracks: vec![track(&[
            program(0, 0),
            control(0x01, depth, 0),
            control(0x02, 2, 0),
            control(0x03, 64, 0),
            control(0x04, 4, 0),
            note(60, 100, 100, 127),
            end_of_track(),
        ])],
    };
    let mut body = one_shot();
    for (index, block) in body.as_chunks_mut::<16>().0.iter_mut().enumerate() {
        block.fill([0x77, 0x25, 0xb3][index]);
        block[0] = 0;
        block[1] = if index == 0 {
            4
        } else if index == 2 {
            3
        } else {
            0
        };
    }
    let banks = banks_with(build(
        &[sequence(0), sequence(127)],
        &[Instrument {
            program: 0,
            zone: Zone::full(0),
        }],
        &body,
    ))?;
    let mut ordinary = Synth::new();
    let mut modulated = Synth::new();
    ordinary.play_se(&banks, &request(0))?;
    modulated.play_se(&banks, &request(1))?;
    let mut ordinary_mixer = Mixer::new(48, 800);
    let mut modulated_mixer = Mixer::new(48, 800);
    let block = |synth: &mut Synth, mixer: &mut Mixer| {
        synth.begin_frame();
        let events = synth.frame(&banks).to_vec();
        mixer.apply(&events);
        let mut samples = vec![0; 1600];
        mixer.render(&banks, synth, &mut samples);
        assert_eq!(synth.accuracy_gap(), None);
        (events, samples)
    };
    // The first two key-on/frame walks consume delay. PCM remains identical
    // even though the source commands and retained future state differ.
    for _ in 0..2 {
        assert_eq!(
            block(&mut ordinary, &mut ordinary_mixer).1,
            block(&mut modulated, &mut modulated_mixer).1
        );
    }
    let baseline = block(&mut ordinary, &mut ordinary_mixer);
    let onset = block(&mut modulated, &mut modulated_mixer);
    assert_ne!(onset.1, baseline.1);
    assert!(
        onset
            .0
            .iter()
            .any(|event| matches!(event, VoiceEvent::Retune { .. }))
    );
    assert!(onset.1.iter().any(|sample| *sample != 0));
    let checkpoint = (modulated.clone(), modulated_mixer.clone());
    let first: Vec<_> = (0..10)
        .map(|_| block(&mut modulated, &mut modulated_mixer))
        .collect();
    (modulated, modulated_mixer) = checkpoint;
    let replay: Vec<_> = (0..10)
        .map(|_| block(&mut modulated, &mut modulated_mixer))
        .collect();
    assert_eq!(
        replay, first,
        "LFO counters, register writes and resampler state survive the held cut"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA assets via LYCORIS_USA_ISO or LYCORIS_GAME_PATH"]
fn original_usa_keep_combat_lfo_random_and_gate_records_render_and_replay() -> io::Result<()> {
    use lycoris_formats::seqw::CommandKind;
    let path =
        game_path().ok_or_else(|| io::Error::other("original USA asset path is required"))?;
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let disk = lycoris_core::DiskIndex(lycoris_formats::seqw::KEEP_SE_DISK);
    let bytes = source.read_range(disk, 0, source.size(disk)?)?;
    source.validate_revision(&revision)?;
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(&bytes),
        "6c3f69094524ed95beeed06f78af7abc174f47df5897d5975d61dc3d08ca68d3"
    );
    let bank = SeBank::load(0, "original USA KEEP combat controllers", bytes)?;
    // Native combat SC75 directly calls27/135/137/138/139 and Jack motion11
    // calls199. The source records are untouched, including their loops,
    // zone selection, latent LFO depth0, gate timings and ADPCM bodies.
    let witnesses: &[(usize, usize, u8, u8, usize)] = &[
        (27, 0, 0x17, 10, 0x100c),
        (27, 1, 0x0d, 127, 0x1044),
        (135, 3, 0x17, 20, 0x3f98),
        (135, 3, 0x0d, 127, 0x3f9c),
        (137, 0, 0x0d, 64, 0x4060),
        (137, 1, 0x7b, 50, 0x4098),
        (138, 2, 0x0d, 64, 0x4158),
        (138, 3, 0x7b, 50, 0x4188),
        (139, 2, 0x0d, 64, 0x4240),
        (139, 3, 0x7b, 50, 0x4264),
        (199, 4, 0x02, 127, 0x55c4),
        (199, 4, 0x03, 6, 0x55c8),
        (199, 4, 0x04, 60, 0x55cc),
    ];
    let container = bank.container()?;
    for &(id, index, controller, value, offset) in witnesses {
        let record = container.sequence_record(id)?;
        let track = container.track(&record, index)?;
        assert!(
            track.commands.iter().any(|command| {
                command.offset == offset
                    && matches!(command.kind,
                CommandKind::Control { controller: found, value: found_value, .. }
                if found == controller && found_value == value)
            }),
            "original KEEP{id} track{index} controller{controller:02x} witness changed"
        );
    }
    let mut banks = SeBankSet::new();
    banks.insert(bank);
    for id in [27, 135, 137, 138, 139, 196, 197, 199, 200] {
        let mut synth = Synth::new();
        let mut mixer = Mixer::new(48, 800);
        synth
            .play_se(&banks, &request(id))?
            .ok_or_else(|| io::Error::other(format!("original KEEP{id} did not start")))?;
        let mut keyed = 0usize;
        let mut audible = false;
        let render = |synth: &mut Synth, mixer: &mut Mixer| {
            synth.begin_frame();
            let events = synth.frame(&banks).to_vec();
            assert_eq!(synth.accuracy_gap(), None, "original KEEP{id}");
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, VoiceEvent::Dropped { .. })),
                "original KEEP{id} dropped a source voice: {events:?}"
            );
            mixer.apply(&events);
            let mut pcm = vec![0i16; 1600];
            mixer.render(&banks, synth, &mut pcm);
            (events, pcm)
        };
        for _ in 0..37 {
            let (events, pcm) = render(&mut synth, &mut mixer);
            keyed += events
                .iter()
                .filter(|event| matches!(event, VoiceEvent::KeyOn { .. }))
                .count();
            audible |= pcm.iter().any(|sample| *sample != 0);
        }
        let checkpoint = (synth.clone(), mixer.clone());
        let first: Vec<_> = (0..64).map(|_| render(&mut synth, &mut mixer)).collect();
        (synth, mixer) = checkpoint;
        let replay: Vec<_> = (0..64).map(|_| render(&mut synth, &mut mixer)).collect();
        assert_eq!(
            replay, first,
            "original KEEP{id} shared RNG/counters/PCM checkpoint replay"
        );
        for (events, pcm) in first {
            keyed += events
                .iter()
                .filter(|event| matches!(event, VoiceEvent::KeyOn { .. }))
                .count();
            audible |= pcm.iter().any(|sample| *sample != 0);
        }
        assert!(
            keyed > 0 && audible,
            "original KEEP{id} source playback was silent"
        );
    }
    Ok(())
}
