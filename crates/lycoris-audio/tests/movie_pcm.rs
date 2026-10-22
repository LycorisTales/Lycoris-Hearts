//! Movie PCM layout and streaming regressions.

use lycoris_audio::movie_pcm::{
    Finish, MOVIE_PCM_BLOCK_BYTES, MOVIE_PCM_BLOCK_FRAMES, MOVIE_PCM_SAMPLE_RATE,
    MOVIE_PCM_TRANSFER_BYTES, MOVIE_PCM_TRANSFER_FRAMES, MoviePcmDecoder, PcmError, decode_block,
};

fn put_sample(block: &mut [u8; MOVIE_PCM_BLOCK_BYTES], channel: usize, frame: usize, value: i16) {
    let offset = channel * 0x800 + frame * 2;
    block[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

/// Original USA `Csd_ 0x3358` uses base and base+0x800 for two 0x400-sample
/// planes (`0x3398`, `0x33D0`, `0x3408..0x342C`). This checks signed LE
/// conversion plus both ends of the exact block.
#[test]
fn decodes_two_planes_at_the_engine_offsets() {
    let mut block = [0_u8; MOVIE_PCM_BLOCK_BYTES];
    let left = [0, 1, -1, 32_767, -32_768, 0x1234, -0x1234, 42];
    let right = [7, -7, 30_000, -30_000, 0x2345, -0x2345, 1, -1];
    for (frame, (&l, &r)) in left.iter().zip(&right).enumerate() {
        put_sample(&mut block, 0, frame, l);
        put_sample(&mut block, 1, frame, r);
    }
    put_sample(&mut block, 0, MOVIE_PCM_BLOCK_FRAMES - 1, 1_111);
    put_sample(&mut block, 1, MOVIE_PCM_BLOCK_FRAMES - 1, -2_222);

    let mut output = [[99_i16; 2]; MOVIE_PCM_BLOCK_FRAMES];
    decode_block(&block, &mut output);

    for (frame, (&l, &r)) in left.iter().zip(&right).enumerate() {
        assert_eq!(output[frame], [l, r]);
    }
    assert_eq!(output[left.len()], [0, 0]);
    assert_eq!(output[MOVIE_PCM_BLOCK_FRAMES - 1], [1_111, -2_222]);
    assert_eq!(MOVIE_PCM_SAMPLE_RATE, 48_000);
}

fn fill_transfer(source: &mut [u8; MOVIE_PCM_TRANSFER_BYTES]) {
    let (first, second) = source.split_at_mut(MOVIE_PCM_BLOCK_BYTES);
    for frame in 0..MOVIE_PCM_BLOCK_FRAMES {
        let i = frame as i16;
        first[frame * 2..frame * 2 + 2].copy_from_slice(&i.to_le_bytes());
        first[0x800 + frame * 2..0x800 + frame * 2 + 2].copy_from_slice(&(-i).to_le_bytes());
        let second_left = 1_000_i16 + i;
        let second_right = -1_000_i16 - i;
        second[frame * 2..frame * 2 + 2].copy_from_slice(&second_left.to_le_bytes());
        second[0x800 + frame * 2..0x800 + frame * 2 + 2]
            .copy_from_slice(&second_right.to_le_bytes());
    }
}

#[test]
fn arbitrary_packet_splits_produce_one_complete_transfer() {
    let mut source = [0_u8; MOVIE_PCM_TRANSFER_BYTES];
    fill_transfer(&mut source);
    let mut decoder = MoviePcmDecoder::new();
    let mut output = [[0_i16; 2]; MOVIE_PCM_TRANSFER_FRAMES];
    let mut position = 0;
    let mut produced = 0;
    for amount in [4_073, 4_059, 60] {
        let end = position + amount;
        let report = decoder.push(&source[position..end], &mut output);
        assert_eq!(report.consumed_bytes, amount);
        produced += report.produced_frames;
        position = end;
    }
    assert_eq!(position, MOVIE_PCM_TRANSFER_BYTES);
    assert_eq!(produced, MOVIE_PCM_TRANSFER_FRAMES);
    assert_eq!(decoder.buffered_bytes(), 0);
    assert_eq!(decoder.finish(), Ok(Finish::Complete));

    for (frame, sample) in output[..MOVIE_PCM_BLOCK_FRAMES].iter().enumerate() {
        let i = frame as i16;
        assert_eq!(*sample, [i, -i]);
    }
    for (frame, sample) in output[MOVIE_PCM_BLOCK_FRAMES..].iter().enumerate() {
        let i = frame as i16;
        assert_eq!(*sample, [1_000 + i, -1_000 - i]);
    }
}

#[test]
fn finish_distinguishes_console_held_block_from_truncation() {
    let mut output = [[0_i16; 2]; MOVIE_PCM_TRANSFER_FRAMES];

    let mut held = MoviePcmDecoder::new();
    assert_eq!(
        held.push(&[0_u8; MOVIE_PCM_BLOCK_BYTES], &mut output),
        lycoris_audio::movie_pcm::PushReport {
            consumed_bytes: MOVIE_PCM_BLOCK_BYTES,
            produced_frames: 0,
        }
    );
    assert_eq!(
        held.finish(),
        Ok(Finish::HeldLayoutBlock {
            bytes: MOVIE_PCM_BLOCK_BYTES,
            frames: MOVIE_PCM_BLOCK_FRAMES,
        })
    );

    let mut short = MoviePcmDecoder::new();
    short.push(&[0_u8; MOVIE_PCM_BLOCK_BYTES - 1], &mut output);
    assert_eq!(
        short.finish(),
        Err(PcmError::PartialLayoutBlock {
            bytes: MOVIE_PCM_BLOCK_BYTES - 1,
        })
    );

    let mut long = MoviePcmDecoder::new();
    long.push(&[0_u8; MOVIE_PCM_BLOCK_BYTES + 1], &mut output);
    assert_eq!(
        long.finish(),
        Err(PcmError::PartialLayoutBlock {
            bytes: MOVIE_PCM_BLOCK_BYTES + 1,
        })
    );
}
