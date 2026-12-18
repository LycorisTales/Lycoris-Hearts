use lycoris_formats::source::open_source;
use lycoris_movie::{
    AudioPacket, DemuxEvent, MOVIE_CIPHER_KEY, MovieDecryptor, MovieSelection, PacketTiming,
    PssDemuxer, resolve_movie,
};
use std::{env, error::Error, path::PathBuf};

const READ_BYTES: u64 = 64 * 1024;
const SECTOR_BYTES: u64 = 0x800;

fn check_timing(timing: PacketTiming, movie_id: u16) {
    for timestamp in [timing.pts, timing.dts].into_iter().flatten() {
        assert!(
            timestamp.0 < 1 << 33,
            "movie {movie_id}: timestamp exceeds its 33-bit representation"
        );
    }
    assert!(
        timing.dts.is_none() || timing.pts.is_some(),
        "movie {movie_id}: DTS without PTS"
    );
}

#[test]
fn scans_every_available_movie_in_bounded_chunks() -> Result<(), Box<dyn Error>> {
    let Some(path) = env::var_os("LYCORIS_GAME_PATH").map(PathBuf::from) else {
        eprintln!("LYCORIS_GAME_PATH is unset; source movie corpus scan skipped");
        return Ok(());
    };
    let source = open_source(&path, READ_BYTES)?;
    let available = source.indices();
    let mut scanned = 0;

    for movie_id in 1..=10 {
        let MovieSelection::File(movie) = resolve_movie(movie_id)? else {
            return Err(format!("movie {movie_id} resolved without a file").into());
        };
        if !available.contains(&movie.disk_index) {
            continue;
        }
        let source_bytes = source.size(movie.disk_index)?;
        if source_bytes == 0 {
            continue;
        }
        let mut decryptor = MovieDecryptor::new(MOVIE_CIPHER_KEY, 0)?;
        let mut demuxer = PssDemuxer::default();
        let mut decrypted = Vec::with_capacity(usize::try_from(READ_BYTES)?);
        let mut source_offset = 0;
        let mut video_packets = 0_u64;
        let mut video_bytes = 0_u64;
        let mut pcm_packets = 0_u64;
        let mut sac_packets = 0_u64;
        let mut audio_bytes = 0_u64;
        let mut pts_packets = 0_u64;
        let mut dts_packets = 0_u64;
        let mut last_packet_offset = None;
        let mut end_offset = None;

        while source_offset < source_bytes {
            let requested = READ_BYTES.min(source_bytes - source_offset);
            let encrypted = source.read_range(movie.disk_index, source_offset, requested)?;
            assert_eq!(
                u64::try_from(encrypted.len())?,
                requested,
                "movie {movie_id}: incomplete source read"
            );
            decrypted.clear();
            decryptor.push(&encrypted, &mut decrypted)?;
            source_offset += requested;
            for event in demuxer.push(&decrypted)? {
                let (file_offset, timing) = match event {
                    DemuxEvent::SequenceHeader(sequence) => {
                        assert!(
                            sequence.width > 0 && sequence.height > 0,
                            "movie {movie_id}: empty sequence dimensions"
                        );
                        assert!(
                            (1..=4).contains(&sequence.aspect_ratio_code),
                            "movie {movie_id}: reserved aspect-ratio code"
                        );
                        assert!(
                            sequence.frame_rate.numerator > 0
                                && sequence.frame_rate.denominator > 0,
                            "movie {movie_id}: invalid frame rate"
                        );
                        continue;
                    }
                    DemuxEvent::Video(packet) => {
                        video_packets += 1;
                        video_bytes += u64::try_from(packet.data.len())?;
                        (packet.file_offset, packet.timing)
                    }
                    DemuxEvent::Audio(packet) => {
                        match &packet {
                            AudioPacket::Pcm { .. } => pcm_packets += 1,
                            AudioPacket::Sac { .. } => sac_packets += 1,
                        }
                        audio_bytes += u64::try_from(packet.data().len())?;
                        (packet.file_offset(), packet.timing())
                    }
                    DemuxEvent::ProgramEnd { file_offset } => {
                        assert!(
                            end_offset.replace(file_offset).is_none(),
                            "movie {movie_id}: repeated program end"
                        );
                        continue;
                    }
                };
                assert!(
                    file_offset < source_bytes
                        && last_packet_offset.is_none_or(|previous| file_offset > previous),
                    "movie {movie_id}: unordered or out-of-range media packet"
                );
                last_packet_offset = Some(file_offset);
                check_timing(timing, movie_id);
                pts_packets += u64::from(timing.pts.is_some());
                dts_packets += u64::from(timing.dts.is_some());
            }
        }
        decryptor.finish()?;
        demuxer.finish()?;
        assert_eq!(
            decryptor.next_qword_offset(),
            source_bytes,
            "movie {movie_id}: source was not completely decrypted"
        );
        let sequence = demuxer
            .sequence_header()
            .ok_or_else(|| format!("movie {movie_id}: missing MPEG-2 sequence header"))?;
        assert!(
            video_packets > 0 && video_bytes > 0,
            "movie {movie_id}: no video payload"
        );
        assert!(
            pcm_packets + sac_packets > 0 && audio_bytes > 0,
            "movie {movie_id}: no audio payload"
        );
        assert!(pts_packets > 0, "movie {movie_id}: no timestamps");
        let end_offset =
            end_offset.ok_or_else(|| format!("movie {movie_id}: missing program end"))?;
        assert!(
            end_offset % SECTOR_BYTES == 0
                && end_offset
                    .checked_add(SECTOR_BYTES)
                    .is_some_and(|end| end <= source_bytes),
            "movie {movie_id}: incomplete or unaligned program-end sector"
        );
        assert!(
            last_packet_offset.is_some_and(|offset| offset < end_offset),
            "movie {movie_id}: media packet does not precede program end"
        );
        scanned += 1;
        println!(
            "movie {movie_id} (disk {}): bytes={source_bytes} video={video_packets}/{video_bytes} \
             audio=PCM:{pcm_packets},SAC:{sac_packets}/{audio_bytes} {}x{} fps={}/{} \
             pts={pts_packets} dts={dts_packets} end={end_offset:#x}",
            movie.disk_index.0,
            sequence.width,
            sequence.height,
            sequence.frame_rate.numerator,
            sequence.frame_rate.denominator,
        );
    }
    assert!(scanned > 0, "configured source contains no nonempty movies");
    println!("Scanned {scanned} available source movies");
    Ok(())
}
