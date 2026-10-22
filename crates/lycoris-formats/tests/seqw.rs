//! SEQW container reader coverage: synthetic layouts and malformed inputs.
use lycoris_formats::seqw::{CommandKind, Sequencer, Seqw};
use std::io;

fn put(bytes: &mut [u8], offset: usize, value: &[u8]) -> io::Result<()> {
    bytes
        .get_mut(offset..offset + value.len())
        .ok_or_else(|| io::Error::other("fixture write outside the buffer"))?
        .copy_from_slice(value);
    Ok(())
}
fn put32(bytes: &mut [u8], offset: usize, value: u32) -> io::Result<()> {
    put(bytes, offset, &value.to_le_bytes())
}
fn put16(bytes: &mut [u8], offset: usize, value: u16) -> io::Result<()> {
    put(bytes, offset, &value.to_le_bytes())
}

/// A complete two-sequence, two-instrument container with an indexed bank, an
/// explicit articulation, a default articulation, a gap before the `WAV ` block,
/// ADPCM padding and trailing bytes. Layout constants are spelled out so a
/// reader can check them against the format tables.
fn container() -> io::Result<Vec<u8>> {
    let mut data = vec![0u8; 0x148];
    put(&mut data, 0x00, b"SEQW")?;
    put32(&mut data, 0x04, 0x80)?; // WAV offset
    put32(&mut data, 0x08, 0x2c)?; // legacy table_end
    put32(&mut data, 0x0c, 0x2c)?; // legacy sequence_start
    put32(&mut data, 0x10, 0x1111_1111)?;
    put32(&mut data, 0x14, 64)?; // wave_data_size
    put32(&mut data, 0x18, 7)?; // sequence_id
    put32(&mut data, 0x1c, 0x2222_2222)?;

    // Indexed sequence bank: sentinel, then two offsets relative to the bank.
    put32(&mut data, 0x20, 0xffff_ffff)?;
    put32(&mut data, 0x24, 0x0c)?;
    put32(&mut data, 0x28, 0x34)?;

    // Record 0 at 0x2c: one track, tempo 75, an explicit gate per note.
    put32(&mut data, 0x2c, 0x28)?;
    put16(&mut data, 0x30, 0x0101)?; // field_04
    put16(&mut data, 0x32, 0x008c)?; // field_06, the keep-SE "type"
    put(&mut data, 0x34, &[0x20, 1, 75, 0])?; // priority, tracks, tempo, gate mode
    put32(&mut data, 0x38, 4)?; // track 0, relative to 0x38
    put(&mut data, 0x3c, &[0xc0, 0x00, 0x01, 0x00])?; // program 1
    put(&mut data, 0x40, &[0xb0, 0x00, 0x7c, 0x00])?; // loop start
    put(&mut data, 0x44, &[0x3c, 0x0a, 0x0c, 0x7f])?; // note 60, delay 10, gate 12
    put(&mut data, 0x48, &[0xb0, 0x00, 0x7d, 0x00])?; // loop end
    put(&mut data, 0x4c, &[0xb0, 0x00, 0x7e, 0x00])?; // counter
    put(&mut data, 0x50, &[0xb0, 0x00, 0x7f, 0x00])?; // end of track

    // Record 1 at 0x54: tempo 80 and the gate-is-delta mode.
    put32(&mut data, 0x54, 0x1c)?;
    put16(&mut data, 0x58, 0x0102)?;
    put16(&mut data, 0x5a, 0x0030)?;
    put(&mut data, 0x5c, &[0x01, 1, 80, 1])?;
    put32(&mut data, 0x60, 4)?;
    put(&mut data, 0x64, &[0xc0, 0x00, 0x02, 0x00])?;
    put(&mut data, 0x68, &[0x40, 0x05, 0x64])?; // note 64, delay 5, velocity 100
    put(&mut data, 0x6b, &[0xb0, 0x00, 0x7f, 0x00])?;
    put(&mut data, 0x70, &[0xaa; 0x10])?; // gap the sequence area must keep

    // WAV block at 0x80: ADPCM at 0xf0, records 0xa0..0xf0, area 64 bytes.
    put(&mut data, 0x80, b"WAV ")?;
    put32(&mut data, 0x84, 0xc0)?; // block size -> block end 0x140
    put32(&mut data, 0x88, 0x70)?; // header size
    put32(&mut data, 0x8c, 0x50)?; // record table size
    put32(&mut data, 0x90, 64)?; // data_size_1
    put32(&mut data, 0x94, 64)?; // data_size_2
    put32(&mut data, 0x98, 0x0002_0002)?;
    put32(&mut data, 0x9c, 0x3333_3333)?;

    // Instrument 0: one zone, an articulation inside the record.
    put16(&mut data, 0xa0, 0x34)?;
    put16(&mut data, 0xa2, 0x0001)?;
    put16(&mut data, 0xa4, 0x14)?; // next link -> the terminator word
    put16(&mut data, 0xa6, (-4i16) as u16)?; // articulation link
    put(&mut data, 0xa8, &[0x04, 0x01, 0x02, 0x03])?; // flags, unknown 05..07
    put(&mut data, 0xac, &[0, 127, 0, 127])?; // note and velocity ranges
    put(&mut data, 0xb0, &[127, 127, 0xf4, 5])?; // volumes, coarse -12, fine 5
    put32(&mut data, 0xb4, 0)?; // sample
    put32(&mut data, 0xb8, 0)?; // zone chain terminator
    put16(&mut data, 0xbc, 0x053e)?; // ADSR1
    put16(&mut data, 0xbe, 0x5683)?; // ADSR2
    put32(&mut data, 0xc0, 0x0000_407f)?; // level | pan << 8
    put(&mut data, 0xc4, &[4])?; // portamento time
    put16(&mut data, 0xc8, (-2i16) as u16)?; // level modulation link
    put16(&mut data, 0xcc, 3)?; // pan modulation link

    // Instrument 1: one zone, the module default articulation.
    put16(&mut data, 0xd4, 0x1c)?;
    put16(&mut data, 0xd6, 0x0002)?;
    put16(&mut data, 0xd8, 0x14)?;
    put16(&mut data, 0xda, 0)?;
    put(&mut data, 0xdc, &[0x80, 0, 0, 0])?; // the alternate zone set
    put(&mut data, 0xe0, &[60, 72, 1, 100])?;
    put(&mut data, 0xe4, &[100, 50, 1, 0xff])?; // coarse 1, fine -1
    put32(&mut data, 0xe8, 32)?;
    put32(&mut data, 0xec, 0)?;

    put(&mut data, 0xf0, &[0x11; 64])?; // ADPCM area
    put(&mut data, 0x130, &[0x55; 0x10])?; // wave padding
    put(&mut data, 0x140, &[0x99; 8])?; // trailing
    Ok(data)
}

#[test]
fn parses_both_headers_instruments_zones_and_articulations() -> io::Result<()> {
    let data = container()?;
    let bank = Seqw::parse(&data)?;

    let header = bank.header();
    assert_eq!(header.wav_offset, 0x80);
    assert_eq!(header.table_end, 0x2c);
    assert_eq!(header.sequence_start, 0x2c);
    assert_eq!(header.unknown_10, 0x1111_1111);
    assert_eq!(header.wave_data_size, 64);
    assert_eq!(header.sequence_id, 7);
    assert_eq!(header.unknown_1c, 0x2222_2222);

    let wav = bank.wav();
    assert_eq!(wav.offset, 0x80);
    assert_eq!(wav.block_size, 0xc0);
    assert_eq!(wav.header_size, 0x70);
    assert_eq!(wav.record_table_size, 0x50);
    assert_eq!(wav.data_size_1, 64);
    assert_eq!(wav.data_size_2, 64);
    assert_eq!(wav.entry_counts, 0x0002_0002);
    assert_eq!((wav.entry_count_low(), wav.entry_count_high()), (2, 2));
    assert_eq!(wav.unknown_1c, 0x3333_3333);
    assert_eq!(bank.adpcm_offset(), 0xf0);
    assert_eq!(bank.record_table_end(), Some(0xf0));
    assert_eq!(bank.adpcm_area().len(), 64);

    assert_eq!(bank.declared_instruments(), 2);
    let records = bank.instruments();
    assert_eq!(records.len(), 2);
    assert_eq!(
        (
            records[0].record_offset,
            records[0].record_bytes,
            records[0].program,
            records[0].adpcm_relative,
            records[0].offset,
            records[0].bytes
        ),
        (0xa0, 0x34, 1, 0, 0xf0, 32)
    );
    assert_eq!(
        (
            records[1].record_offset,
            records[1].offset,
            records[1].bytes
        ),
        (0xd4, 0x110, 32)
    );
    assert_eq!(bank.body(0)?, &[0x11u8; 32]);
    assert!(bank.body(2).is_err());
    assert_eq!(bank.program(2).map(|record| record.index), Some(1));
    assert!(bank.program(9).is_none());

    let zones = bank.zones(0)?;
    assert_eq!(zones.len(), 1);
    let zone = zones[0];
    assert_eq!(zone.offset, 0xa4);
    assert_eq!((zone.next_link, zone.articulation_link), (0x14, -4));
    assert_eq!(zone.flags, 0x04);
    assert!(!zone.alternate());
    assert!(!zone.zone_portamento());
    assert_eq!(zone.velocity_curve(), 0);
    assert_eq!(zone.unknown_05, [1, 2, 3]);
    assert_eq!((zone.note_low, zone.note_high), (0, 127));
    assert_eq!((zone.velocity_low, zone.velocity_high), (0, 127));
    assert_eq!((zone.volume_left, zone.volume_right), (127, 127));
    assert_eq!((zone.coarse, zone.fine), (-12, 5));
    assert_eq!((zone.sample, zone.sample_offset), (0, Some(0xf0)));
    assert!(zone.contains(60, 64, false));
    assert!(!zone.contains(60, 64, true));

    let articulation = zone.articulation;
    assert_eq!(articulation.offset, Some(0xbc));
    assert_eq!((articulation.adsr1, articulation.adsr2), (0x053e, 0x5683));
    assert_eq!((articulation.level, articulation.pan), (0x7f, 0x40));
    assert_eq!(articulation.unknown_level_high, 0);
    assert_eq!(articulation.portamento_time, Some(4));
    assert_eq!(articulation.level_modulation_link, Some(-2));
    assert_eq!(articulation.pan_modulation_link, Some(3));
    // The register split, not a replacement for the raw pair.
    assert_eq!(articulation.adsr.decay_shift, 3);
    assert_eq!(articulation.adsr.sustain_level, 0x7800);
    assert_eq!(articulation.adsr.release_shift, 3);

    // The second zone takes the module default and answers status 0x91.
    let zones = bank.zones(1)?;
    assert_eq!(zones.len(), 1);
    assert!(zones[0].alternate());
    assert_eq!((zones[0].coarse, zones[0].fine), (1, -1));
    assert_eq!(zones[0].sample_offset, Some(0x110));
    assert_eq!(zones[0].articulation.offset, None);
    assert_eq!(
        (
            zones[0].articulation.adsr1,
            zones[0].articulation.adsr2,
            zones[0].articulation.level,
            zones[0].articulation.pan
        ),
        (0x053f, 0x5fc3, 0x7f, 0x40)
    );
    Ok(())
}

#[test]
fn decodes_the_indexed_bank_records_and_track_commands() -> io::Result<()> {
    let data = container()?;
    let bank = Seqw::parse(&data)?;
    let sequence_bank = bank.sequence_bank()?;
    assert!(sequence_bank.indexed);
    assert_eq!(sequence_bank.base, 0x20);
    assert_eq!(sequence_bank.id_count, 2);

    let record = bank.sequence_record(0)?;
    assert_eq!((record.offset, record.size, record.end), (0x2c, 0x28, 0x54));
    assert_eq!(record.field_04, 0x0101);
    assert_eq!(record.field_06, 0x008c);
    assert_eq!(record.field_08, 0x20);
    assert_eq!(
        (record.track_count, record.tempo, record.gate_mode),
        (1, 75, 0)
    );
    assert!(!record.gate_is_delta());
    assert_eq!(record.track_offsets, vec![0x3c]);

    let track = bank.track(&record, 0)?;
    assert!(track.ended);
    assert!(!track.truncated);
    assert_eq!(
        (track.offset, track.decoded_end, track.span_end),
        (0x3c, 0x54, 0x54)
    );
    assert_eq!(track.commands.len(), 6);
    let kinds: Vec<CommandKind> = track.commands.iter().map(|c| c.kind).collect();
    assert_eq!(
        kinds[0],
        CommandKind::ProgramChange {
            data1: 1,
            data2: 0,
            program: 1
        }
    );
    assert_eq!(
        kinds[1],
        CommandKind::Control {
            controller: 0x7c,
            value: 0,
            sequencer: Some(Sequencer::LoopStart)
        }
    );
    assert_eq!(
        kinds[2],
        CommandKind::GatedNote {
            note: 60,
            gate: 12,
            velocity: 127
        }
    );
    assert_eq!(
        track.commands[2].delay, 10,
        "the delay is the wait after the event"
    );
    assert_eq!(track.commands[2].offset, 0x44);
    assert_eq!(track.commands[2].size, 4);
    assert_eq!(bank.bytes(0x44, 4)?, &[0x3c, 0x0a, 0x0c, 0x7f]);
    assert_eq!(
        kinds[5],
        CommandKind::Control {
            controller: 0x7f,
            value: 0,
            sequencer: Some(Sequencer::EndOfTrack)
        }
    );
    // The legacy inspector's only sequence heuristic, kept but not decoded with.
    assert_eq!(bank.status_scan(0x3c..0x54).len(), 5);

    // Record 1 takes its gate from the delay, so the note is three bytes.
    let record = bank.sequence_record(1)?;
    assert_eq!((record.tempo, record.gate_mode), (80, 1));
    assert!(record.gate_is_delta());
    let track = bank.track(&record, 0)?;
    assert!(track.ended);
    assert_eq!(track.commands.len(), 3);
    assert_eq!(
        track.commands[1].kind,
        CommandKind::GatedNote {
            note: 64,
            gate: 5,
            velocity: 100
        }
    );
    assert_eq!((track.commands[1].delay, track.commands[1].size), (5, 3));
    assert!(bank.sequence_record(2).is_err());
    assert!(bank.track(&record, 1).is_err());
    Ok(())
}

#[test]
fn malformed_containers_are_refused_bounded() -> io::Result<()> {
    let data = container()?;
    // Truncation at every stage of the header walk.
    for length in [0, 3, 4, 0x10, 0x1f, 0x21, 0x82] {
        assert!(
            Seqw::parse(&data[..length.min(data.len())]).is_err(),
            "accepted a container truncated to {length}"
        );
    }
    let mut broken = data.clone();
    put(&mut broken, 0, b"XEQW")?;
    assert!(Seqw::parse(&broken).is_err(), "accepted a bad magic");

    let mut broken = data.clone();
    put32(&mut broken, 0x80, 0)?; // no WAV magic where the header points
    assert!(Seqw::parse(&broken).is_err());

    let mut broken = data.clone();
    put32(&mut broken, 0x04, 0x4000)?; // WAV offset past the file
    assert!(Seqw::parse(&broken).is_err());

    // An ADPCM area longer than the container is refused, not truncated.
    let mut broken = data.clone();
    put32(&mut broken, 0x94, 4096)?;
    assert!(Seqw::parse(&broken).is_err());

    // Offsets that overflow the address space are refused before any read.
    let mut broken = data.clone();
    put32(&mut broken, 0x88, u32::MAX)?;
    assert!(Seqw::parse(&broken).is_err());
    let mut broken = data.clone();
    put32(&mut broken, 0x04, u32::MAX)?;
    assert!(Seqw::parse(&broken).is_err());

    // A record shorter than the minimum stops the walk instead of failing; the
    // records already read stay valid and the shortfall is visible.
    let mut short = data.clone();
    put16(&mut short, 0xd4, 4)?;
    let bank = Seqw::parse(&short)?;
    assert_eq!(bank.instruments().len(), 1);
    assert_eq!(bank.declared_instruments(), 2);
    // A record whose size runs past the ADPCM offset does the same.
    let mut over = data.clone();
    put16(&mut over, 0xd4, 0x200)?;
    assert_eq!(Seqw::parse(&over)?.instruments().len(), 1);
    Ok(())
}
