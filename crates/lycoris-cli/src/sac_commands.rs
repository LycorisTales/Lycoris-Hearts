//! SAC integration commands use the same prepared asset and decoder as playback.
use lycoris_audio::{
    sac_decoder::Decoder,
    sac_playback::{Playback, PlaybackOptions, PreparedSac},
};
use lycoris_formats::sac::{arithmetic::Portable, decoder};
use std::{
    fs::{File, OpenOptions},
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

fn bounded_read(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "SAC input exceeds allocation limit",
        ));
    }
    Ok(bytes)
}

/// Explicit tables take precedence over the game source and must validate.
fn prepare(input: &Path, tables: &[PathBuf], game: Option<&Path>) -> io::Result<PreparedSac> {
    let tables = match tables {
        [] => lycoris_audio::sac_tables::resolve(None, game)?.tables,
        [first, second, third] => lycoris_audio::sac_tables::resolve(
            Some(&[first.clone(), second.clone(), third.clone()]),
            game,
        )
        .and_then(|resolved| match resolved.source {
            lycoris_audio::sac_tables::TableSource::Setting => Ok(resolved.tables),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                resolved.notes.join("; "),
            )),
        })?,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "--tables takes exactly three reference files; otherwise supply --game-path",
            ));
        }
    };
    PreparedSac::new(Arc::from(bounded_read(input, 128 * 1024 * 1024)?), tables)
}

pub fn extract_tables(game: &Path, output: &Path) -> io::Result<()> {
    let payloads = lycoris_audio::sac_tables::extract_payloads(game)?;
    std::fs::create_dir_all(output)?;
    let mut created = Vec::new();
    let result = (|| -> io::Result<()> {
        for (name, payload) in ["pass1.bin", "idct.bin", "pass3.bin"]
            .into_iter()
            .zip(payloads)
        {
            let path = output.join(name);
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
            created.push(path);
            file.write_all(&payload)?;
            file.flush()?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        // Only remove files this invocation exclusively created.
        for path in &created {
            let _ = std::fs::remove_file(path);
        }
        return Err(error);
    }
    println!(
        "{}",
        serde_json::json!({ "tables": created, "source": game })
    );
    Ok(())
}

fn wav_header(bytes: u32) -> io::Result<[u8; 44]> {
    let size = bytes
        .checked_add(36)
        .ok_or_else(|| io::Error::other("SAC output exceeds RIFF size limit"))?;
    let mut header = [0; 44];
    header[0..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&size.to_le_bytes());
    header[8..16].copy_from_slice(b"WAVEfmt ");
    header[16..20].copy_from_slice(&16u32.to_le_bytes());
    header[20..22].copy_from_slice(&1u16.to_le_bytes());
    header[22..24].copy_from_slice(&2u16.to_le_bytes());
    header[24..28].copy_from_slice(&48000u32.to_le_bytes());
    header[28..32].copy_from_slice(&192000u32.to_le_bytes());
    header[32..34].copy_from_slice(&4u16.to_le_bytes());
    header[34..36].copy_from_slice(&16u16.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&bytes.to_le_bytes());
    Ok(header)
}

pub fn decode(
    input: PathBuf,
    output: PathBuf,
    tables: Vec<PathBuf>,
    game_path: Option<PathBuf>,
    gain: i16,
) -> io::Result<()> {
    let asset = prepare(&input, &tables, game_path.as_deref())?;
    let mut decoder = Decoder::new(
        asset.input(),
        asset.tables(),
        decoder::FrameParameters {
            gain,
            pass1_entry_vf1: [[0; 4]; 2],
            pass3_entry_vf2: [[0; 4]; 2],
        },
        decoder::State::default(),
        Portable::default(),
        false,
    )?;
    // Never overwrite an existing file, including a source or table path.
    let mut writer = BufWriter::new(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&output)?,
    );
    let result = (|| -> io::Result<()> {
        writer.write_all(&wav_header(0)?)?;
        let mut pcm = [[0i16; 2]; 1024];
        let mut encoded = [0u8; 4096];
        let mut bytes = 0u32;
        loop {
            let count = decoder.read_frames(&mut pcm)?;
            if count == 0 {
                break;
            }
            for (frame, target) in pcm[..count]
                .iter()
                .zip(encoded.as_chunks_mut::<4>().0.iter_mut())
            {
                target[..2].copy_from_slice(&frame[0].to_le_bytes());
                target[2..].copy_from_slice(&frame[1].to_le_bytes());
            }
            bytes = bytes
                .checked_add((count * 4) as u32)
                .filter(|n| *n <= u32::MAX - 36)
                .ok_or_else(|| io::Error::other("SAC output exceeds RIFF size limit"))?;
            writer.write_all(&encoded[..count * 4])?;
            if decoder.position() % (1024 * 1024) == 0 {
                eprintln!("Decoded {} sample frames", decoder.position());
            }
        }
        writer.seek(SeekFrom::Start(0))?;
        writer.write_all(&wav_header(bytes)?)?;
        writer.flush()?;
        Ok(())
    })();
    drop(writer);
    if let Err(error) = result {
        // This invocation exclusively created this file; discard an incomplete export.
        let _ = std::fs::remove_file(&output);
        return Err(error);
    }
    println!(
        "{}",
        serde_json::json!({"output": output, "sample_frames": decoder.position(), "sample_rate": 48000, "channels": 2, "gain": gain, "arithmetic": "portable"})
    );
    Ok(())
}

pub fn play(
    input: PathBuf,
    tables: Vec<PathBuf>,
    game_path: Option<PathBuf>,
    gain: i16,
    start_sample: u64,
    mute: bool,
    timeout_seconds: u64,
) -> io::Result<()> {
    if !(1..=86400).contains(&timeout_seconds) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "timeout must be 1..86400 seconds",
        ));
    }
    let asset = prepare(&input, &tables, game_path.as_deref())?;
    let mut playback = Playback::start(
        asset,
        PlaybackOptions {
            gain,
            looping: false,
            start_sample,
            muted: mute,
        },
    )?;
    eprintln!(
        "SAC portable profile, gain {gain}, 48000 Hz; device {}",
        playback.metadata().name
    );
    playback.wait_finished(Duration::from_secs(timeout_seconds))?;
    let stats = playback.stats();
    println!(
        "{}",
        serde_json::json!({"arithmetic": "portable", "gain": gain, "muted": mute, "produced_frames": playback.produced_frames(), "rendered_frames": stats.rendered_frames.load(Ordering::Acquire), "missing_frames": stats.missing_frames.load(Ordering::Acquire), "errors": stats.errors.load(Ordering::Acquire), "drained_generation": stats.drained_generation.load(Ordering::Acquire)})
    );
    playback.stop()
}

#[cfg(test)]
#[path = "../tests/unit/sac_commands/tests.rs"]
mod tests;
