//! ADPCM regression vectors computed from the published psx-spx formula: signed residual,
//! prediction, then saturation. Paired blocks verify history rotation and filter coefficients.
//! Optional source-backed cases verify sample extents and loop metadata without embedding game
//! bytes.
use lycoris_audio::{
    adpcm::{self, BLOCK_BYTES, BLOCK_SAMPLES, Mode, Span, State, Stream},
    bank::{self, Bank, SOUND_KINDS, SoundIndex},
};
use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
use std::{io, path::PathBuf};

fn block(control: u8, flags: u8, payload: u8) -> [u8; BLOCK_BYTES] {
    let mut bytes = [payload; BLOCK_BYTES];
    bytes[0] = control;
    bytes[1] = flags;
    bytes
}

fn decode_chain(blocks: &[[u8; BLOCK_BYTES]], mode: Mode) -> io::Result<Vec<i16>> {
    let data: Vec<u8> = blocks.concat();
    let mut stream = Stream::new(&data, mode)?;
    let mut samples = vec![0i16; adpcm::sample_capacity(data.len())];
    let written = stream.decode_into(&mut samples, blocks.len())?;
    samples.truncate(written);
    Ok(samples)
}

/// Every filter, two blocks, all nibbles `+1` at shift 12 so the residual is
/// exactly `1` and each sample is `1 + ((h1*pos + h2*neg + 32) >> 6)`.
#[test]
fn each_filter_matches_two_hand_computed_blocks() -> io::Result<()> {
    // filter 0 has no predictor, so every sample is the bare residual.
    let flat = [1i16; BLOCK_SAMPLES];
    // filter 1: 1, then 1+(92>>6)=2, 1+(152>>6)=3, 1+(212>>6)=4, 1+(272>>6)=5,
    // 1+(332>>6)=6, 1+(392>>6)=7, 1+(452>>6)=8, 1+(512>>6)=9, then the fixed
    // point 1+((60*9+32)>>6) = 1+8 = 9 for ever.
    let filter1_a = [
        1, 2, 3, 4, 5, 6, 7, 8, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9,
    ];
    let filter1_b = [9i16; BLOCK_SAMPLES];
    // filter 2 (115,-52): 1, 1+(147>>6)=3, 1+((345-52+32)>>6)=1+5=6,
    // 1+((690-156+32)>>6)=1+8=9, 1+((1035-312+32)>>6)=1+11=12, then +3 a sample
    // until the negative term catches up.
    let filter2_a = [
        1, 3, 6, 9, 12, 15, 18, 21, 24, 27, 30, 33, 36, 39, 42, 45, 48, 51, 54, 57, 60, 63, 65, 67,
        69, 71, 73, 74,
    ];
    let filter2_b = [
        75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 85, 85, 85, 85, 85, 85, 85, 85, 85, 85, 85, 85,
        85, 85, 85, 85, 85,
    ];
    // filter 3 (98,-55): 1, 1+(130>>6)=3, 1+((294-55+32)>>6)=1+4=5,
    // 1+((490-165+32)>>6)=1+5=6, then it oscillates instead of ramping.
    let filter3_a = [
        1, 3, 5, 6, 6, 5, 4, 3, 2, 1, 1, 2, 3, 4, 5, 5, 4, 3, 2, 1, 1, 2, 3, 4, 5, 5, 4, 3,
    ];
    let filter3_b = [
        2, 1, 1, 2, 3, 4, 5, 5, 4, 3, 2, 1, 1, 2, 3, 4, 5, 5, 4, 3, 2, 1, 1, 2, 3, 4, 5, 5,
    ];
    // filter 4 (122,-60): 1, 1+(154>>6)=3, 1+((366-60+32)>>6)=1+5=6,
    // 1+((732-180+32)>>6)=1+9=10, settling on 1+((122*48-60*48+32)>>6)=48.
    let filter4_a = [
        1, 3, 6, 10, 14, 18, 22, 26, 30, 34, 38, 42, 45, 47, 48, 48, 48, 48, 48, 48, 48, 48, 48,
        48, 48, 48, 48, 48,
    ];
    let filter4_b = [48i16; BLOCK_SAMPLES];
    let expected: [(&[i16], &[i16]); 5] = [
        (&flat, &flat),
        (&filter1_a, &filter1_b),
        (&filter2_a, &filter2_b),
        (&filter3_a, &filter3_b),
        (&filter4_a, &filter4_b),
    ];
    for (filter, (first, second)) in expected.iter().enumerate() {
        let control = ((filter as u8) << 4) | 12;
        let chain = [block(control, 0, 0x11), block(control, 0, 0x11)];
        for mode in [Mode::Strict, Mode::Hardware, Mode::LegacyReference] {
            let samples = decode_chain(&chain, mode)?;
            assert_eq!(&samples[..BLOCK_SAMPLES], *first, "filter {filter} block 0");
            assert_eq!(
                &samples[BLOCK_SAMPLES..],
                *second,
                "filter {filter} block 1"
            );
        }
    }
    Ok(())
}

/// The terminator block the encoder writes after every voice chain, and the two
/// saturation boundaries.
#[test]
fn saturates_at_the_int16_boundaries_and_decodes_the_terminator() -> io::Result<()> {
    // `00 07 77 ...`: filter 0, shift 0, nibble 7 -> 7*4096 = 28672 throughout.
    let terminator = block(0x00, 0x07, 0x77);
    // Continuing into filter 4 asks for 28672 + ((122-60)*28672+32 >> 6),
    // i.e. 56448, which the reference clamps to 32767.
    let loud = block(0x40, 0x00, 0x77);
    let samples = decode_chain(&[terminator, loud], Mode::Hardware)?;
    assert_eq!(&samples[..BLOCK_SAMPLES], [28672i16; BLOCK_SAMPLES]);
    assert_eq!(&samples[BLOCK_SAMPLES..], [32767i16; BLOCK_SAMPLES]);

    // Nibble 8 is -8, so -8*4096 = -32768 exactly: the lower bound is reachable
    // without saturating, and the filtered continuation stays pinned to it.
    let quiet = block(0x00, 0x00, 0x88);
    let deep = block(0x40, 0x00, 0x88);
    let samples = decode_chain(&[quiet, deep], Mode::Hardware)?;
    assert_eq!(&samples[..BLOCK_SAMPLES], [-32768i16; BLOCK_SAMPLES]);
    assert_eq!(&samples[BLOCK_SAMPLES..], [-32768i16; BLOCK_SAMPLES]);
    Ok(())
}

/// The only place the three modes disagree.
#[test]
fn reserved_shift_and_undefined_filter_separate_the_modes() -> io::Result<()> {
    for control in [0x0d, 0x0e, 0x0f] {
        let reserved = [block(control, 0, 0x77)];
        // psx-spx: a reserved stored shift decodes as shift 9, so 28672 >> 9.
        assert_eq!(
            decode_chain(&reserved, Mode::Hardware)?,
            vec![56i16; BLOCK_SAMPLES]
        );
        // Both legacy implementations zero the residual instead.
        assert_eq!(
            decode_chain(&reserved, Mode::LegacyReference)?,
            vec![0i16; BLOCK_SAMPLES]
        );
        assert!(decode_chain(&reserved, Mode::Strict).is_err());
    }
    // An undefined filter takes zero coefficients in both permissive modes.
    let undefined = [block(0x5c, 0, 0x11)];
    assert_eq!(
        decode_chain(&undefined, Mode::Hardware)?,
        vec![1i16; BLOCK_SAMPLES]
    );
    assert_eq!(
        decode_chain(&undefined, Mode::LegacyReference)?,
        vec![1i16; BLOCK_SAMPLES]
    );
    assert!(decode_chain(&undefined, Mode::Strict).is_err());
    Ok(())
}

/// Flag positions are reported; nothing here decides where playback goes.
#[test]
fn scan_reports_loop_flag_positions_on_both_sides_of_the_end() -> io::Result<()> {
    let chain: Vec<[u8; BLOCK_BYTES]> = vec![
        block(0x0c, 0x00, 0x11), // 0 ordinary
        block(0x0c, 0x04, 0x11), // 1 first loop start
        block(0x0c, 0x00, 0x11), // 2 ordinary
        block(0x0c, 0x04, 0x11), // 3 last loop start before the end
        block(0x0c, 0x03, 0x11), // 4 end, repeating
        block(0x00, 0x07, 0x77), // 5 stored terminator, never reached
        block(0x00, 0x00, 0x00), // 6 padding
    ];
    let data: Vec<u8> = chain.concat();
    let span = Span::scan(&data);
    assert_eq!(span.whole_blocks, 7);
    assert_eq!(span.trailing_bytes, 0);
    assert_eq!(span.end_block, Some(4));
    assert!(span.end_repeats);
    assert_eq!(span.audible_blocks, 5);
    assert_eq!(span.audible_samples(), 5 * BLOCK_SAMPLES);
    assert_eq!(span.audible_bytes(), 5 * BLOCK_BYTES);
    assert_eq!(span.stored_tail_blocks, 2);
    assert_eq!(span.first_loop_start, Some(1));
    assert_eq!(span.last_loop_start, Some(3));
    assert_eq!(span.loop_start_count, 2);
    assert_eq!(span.tail_loop_start_count, 1);
    assert_eq!(span.reserved_shift_blocks, 0);
    assert_eq!(span.undefined_filter_blocks, 0);

    // A one-shot end clears nothing: the markers before it are still reported,
    // and the caller decides that a non-repeating end ignores them.
    let one_shot: Vec<u8> = [
        block(0x0c, 0x04, 0x11),
        block(0x0c, 0x01, 0x11),
        block(0x00, 0x07, 0x77),
    ]
    .concat();
    let span = Span::scan(&one_shot);
    assert_eq!(span.end_block, Some(1));
    assert!(!span.end_repeats);
    assert_eq!(span.first_loop_start, Some(0));
    assert_eq!(span.stored_tail_blocks, 1);

    // No end block at all: every whole block is audible and nothing is a tail.
    let endless: Vec<u8> = [block(0x0c, 0x00, 0x11), block(0x0c, 0x00, 0x11)].concat();
    let span = Span::scan(&endless);
    assert_eq!(span.end_block, None);
    assert_eq!(span.audible_blocks, 2);
    assert_eq!(span.stored_tail_blocks, 0);
    assert!(!span.end_repeats);

    // Reserved headers are counted where they occur, not silently accepted.
    let odd: Vec<u8> = [block(0x5d, 0x80, 0x11), block(0x0c, 0x01, 0x11)].concat();
    let span = Span::scan(&odd);
    assert_eq!(span.reserved_shift_blocks, 1);
    assert_eq!(span.undefined_filter_blocks, 1);
    assert_eq!(span.undefined_flag_blocks, 1);
    Ok(())
}

#[test]
fn truncated_input_is_reported_and_never_half_decoded() -> io::Result<()> {
    let mut data: Vec<u8> = [block(0x1c, 0x00, 0x11), block(0x1c, 0x01, 0x11)].concat();
    data.extend_from_slice(b"partial block!");
    let span = Span::scan(&data);
    assert_eq!((span.whole_blocks, span.trailing_bytes), (2, 14));

    // Permissive modes ignore the partial block, as both legacy decoders do.
    let mut stream = Stream::new(&data, Mode::Hardware)?;
    assert_eq!((stream.blocks(), stream.trailing_bytes()), (2, 14));
    let mut output = [0i16; BLOCK_SAMPLES];
    assert!(stream.decode_next(&mut output)?.is_some());
    assert!(stream.decode_next(&mut output)?.is_some());
    assert!(stream.decode_next(&mut output)?.is_none());
    assert_eq!(stream.position(), 2);

    // Strict refuses the chain outright rather than dropping audio silently.
    assert!(Stream::new(&data, Mode::Strict).is_err());

    // Fewer than sixteen bytes is simply no blocks at all.
    let short = Span::scan(&data[..9]);
    assert_eq!((short.whole_blocks, short.trailing_bytes), (0, 9));
    assert_eq!(short.audible_blocks, 0);
    let mut stream = Stream::new(&data[..9], Mode::Hardware)?;
    assert!(stream.decode_next(&mut output)?.is_none());
    assert_eq!(stream.decode_into(&mut [], 4)?, 0);
    Ok(())
}

#[test]
fn resuming_from_saved_history_reproduces_a_continuous_decode() -> io::Result<()> {
    let chain = [
        block(0x2c, 0x00, 0x35),
        block(0x2c, 0x00, 0x9a),
        block(0x2c, 0x00, 0x35),
    ];
    let whole = decode_chain(&chain, Mode::Hardware)?;
    let data: Vec<u8> = chain.concat();
    let mut first = Stream::new(&data, Mode::Hardware)?;
    let mut output = [0i16; BLOCK_SAMPLES];
    first.decode_next(&mut output)?;
    let saved = first.state();
    let (history1, history2) = saved.history();
    assert_eq!(i32::from(history1), i32::from(whole[BLOCK_SAMPLES - 1]));
    assert_eq!(i32::from(history2), i32::from(whole[BLOCK_SAMPLES - 2]));
    let mut resumed = Stream::resumed(
        &data,
        State::resumed(Mode::Hardware, history1, history2),
        first.position(),
    )?;
    let mut tail = vec![0i16; 2 * BLOCK_SAMPLES];
    assert_eq!(resumed.decode_into(&mut tail, 2)?, 2 * BLOCK_SAMPLES);
    assert_eq!(tail, whole[BLOCK_SAMPLES..]);
    Ok(())
}

/// The differential fixture. Reads only; writes nothing anywhere.
fn usa_release() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH")
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .or_else(|| std::env::var_os("LYCORIS_USA_FOLDER"))
        .map(PathBuf::from)
}

#[test]
fn real_voice_body_matches_the_documented_block_geometry() -> io::Result<()> {
    let Some(game) = usa_release() else {
        println!("skipped: set LYCORIS_GAME_PATH, LYCORIS_USA_ISO or LYCORIS_USA_FOLDER");
        return Ok(());
    };
    let source = open_source(&game, DEFAULT_READ_LIMIT)?;
    let index = SoundIndex::load(source.as_ref(), 8 * 1024 * 1024)?;

    // Alias counts per kind, from the audio-family audit's six-kind fixture.
    let expected_counts = [254usize, 1305, 3504, 4214, 50, 246];
    for (kind, expected) in SOUND_KINDS.iter().zip(expected_counts) {
        let table = index.table(kind)?;
        assert_eq!(table.len(), expected, "kind {} alias count", kind.kind);
    }

    // Kind 3 alias 10101001: the dialogue line the legacy notes measured.
    let voice = &SOUND_KINDS[3];
    let table = index.table(voice)?;
    let disk_bytes = source.size(table.disk())?;
    let slot = table.slot_of(10101001)?;
    let range = table
        .span(slot, disk_bytes)?
        .ok_or_else(|| io::Error::other("alias 10101001 is an empty slot"))?;
    let container = source.read_range(table.disk(), range.start, range.end - range.start)?;
    let bank = Bank::parse(&container)?;
    // Every kind-3 entry is a one-sample SEQW.
    assert_eq!(bank.declared_entries(), 1);
    assert_eq!(bank.samples().len(), 1);
    let body = bank.body(0)?;
    assert_eq!(body.len(), 53312, "stored ADPCM bytes");

    let span = Span::scan(body);
    assert_eq!(span.whole_blocks, 3332);
    assert_eq!(span.trailing_bytes, 0);
    assert_eq!(span.audible_blocks, 3329, "audible blocks");
    assert_eq!(span.audible_samples(), 93212, "blocks x 28");
    assert_eq!(span.end_block, Some(3328));
    assert!(!span.end_repeats, "a dialogue line is a one-shot");
    assert_eq!(span.stored_tail_blocks, 3);
    assert_eq!(span.reserved_shift_blocks, 0);
    assert_eq!(span.undefined_filter_blocks, 0);

    // Decoding the audible span: no sample reaches either saturation bound, so
    // the documented peak of 15482 is nowhere near clipping.
    let audible = body
        .get(..span.audible_bytes())
        .ok_or_else(|| io::Error::other("audible span outside the body"))?;
    let mut samples = vec![0i16; adpcm::sample_capacity(audible.len())];
    let mut stream = Stream::new(audible, Mode::Strict)?;
    let written = stream.decode_into(&mut samples, span.audible_blocks)?;
    assert_eq!(written, 93212);
    assert_eq!(
        samples
            .iter()
            .filter(|s| **s == 32767 || **s == -32768)
            .count(),
        0,
        "no saturated samples in a dialogue line"
    );
    let peak = samples
        .iter()
        .map(|s| i32::from(*s).abs())
        .max()
        .unwrap_or(0);
    assert_eq!(peak, 15482, "documented peak of alias 10101001");

    // The stored tail is the standard terminator: 28 samples of +28672, which
    // is why a decoder that runs to adpcm_size ends every line on a blip.
    let tail = body
        .get(span.audible_bytes()..span.audible_bytes() + BLOCK_BYTES)
        .ok_or_else(|| io::Error::other("no stored terminator block"))?;
    let mut terminator = Stream::new(tail, Mode::Strict)?;
    let mut decoded = [0i16; BLOCK_SAMPLES];
    let position = terminator
        .decode_next(&mut decoded)?
        .ok_or_else(|| io::Error::other("terminator block did not decode"))?;
    assert_eq!(position.header.flags.0, 0x07);
    assert_eq!(decoded, [28672i16; BLOCK_SAMPLES]);

    // The permissive and legacy modes agree byte for byte on real data: this
    // body has no reserved header for them to disagree about.
    let legacy = {
        let mut buffer = vec![0i16; adpcm::sample_capacity(audible.len())];
        let mut stream = Stream::new(audible, Mode::LegacyReference)?;
        let count = stream.decode_into(&mut buffer, span.audible_blocks)?;
        buffer.truncate(count);
        buffer
    };
    assert_eq!(legacy, samples);
    Ok(())
}

#[test]
fn keep_se_bank_layout_matches_the_engine_record() -> io::Result<()> {
    let Some(game) = usa_release() else {
        println!("skipped: USA release unavailable for the keep-SE bank fixture");
        return Ok(());
    };
    let source = open_source(&game, DEFAULT_READ_LIMIT)?;
    let disk = lycoris_core::DiskIndex(bank::KEEP_SE_DISK);
    let size = source.size(disk)?;
    assert_eq!(size, 450_560, "keep-SE bank byte size");
    let data = source.read_range(disk, 0, size)?;
    let keep = Bank::parse(&data)?;
    assert_eq!(keep.wav_offset(), 0x6880, "WAV block offset");
    assert_eq!(keep.adpcm_offset(), 0x7580, "ADPCM payload offset");
    assert_eq!(keep.declared_entries(), 98, "sample entry count");
    assert_eq!(keep.adpcm_area().len(), 0x66980, "ADPCM byte count");

    // Every body in the resident bank decodes under the strict variant, which
    // is the evidence that no shipped header uses a reserved shift or filter.
    let mut buffer = vec![0i16; adpcm::sample_capacity(keep.adpcm_area().len())];
    let mut bodies = 0usize;
    let mut audible_blocks = 0usize;
    let mut looping = 0usize;
    for (_, body) in keep.playable_bodies() {
        let span = Span::scan(body);
        let audible = body
            .get(..span.audible_bytes())
            .ok_or_else(|| io::Error::other("audible span outside the body"))?;
        let mut stream = Stream::new(audible, Mode::Strict)?;
        let written = stream.decode_into(&mut buffer, span.audible_blocks)?;
        assert_eq!(written, span.audible_samples());
        bodies += 1;
        audible_blocks += span.audible_blocks;
        if span.end_repeats {
            looping += 1;
        }
    }
    assert_eq!(bodies, 98, "every declared record has a stored body");
    assert!(audible_blocks > 0);
    println!("keep-SE bank: {bodies} bodies, {audible_blocks} audible blocks, {looping} looping");
    Ok(())
}
