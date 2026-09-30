//! Opt-in, bounded receipts for keep-SE requests and actual output blocks.
//! This observes the service; it does not inject, suppress or reschedule audio.
use super::{AudioRequestKind, TickAudioRequest};
use crate::{se_schedule::AudioRequest, sequencer::VoiceEvent, timeline::BlockReport};
use std::{
    fs::File,
    io::Write,
    sync::atomic::{AtomicU64, Ordering},
};

pub(super) struct SeOutputProbe {
    file: Option<File>,
    worker: u64,
    rows: u32,
    remaining: u32,
    ids: Option<Vec<u32>>,
}

impl SeOutputProbe {
    pub(super) fn from_env(generation: u64) -> Self {
        static NEXT_WORKER: AtomicU64 = AtomicU64::new(0);
        let worker = NEXT_WORKER.fetch_add(1, Ordering::Relaxed);
        let file = std::env::var_os("LYCORIS_SE_OUTPUT_PROBE")
            .filter(|p| !p.is_empty())
            .and_then(|path| {
                match std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                {
                    Ok(file) => Some(file),
                    Err(error) => {
                        eprintln!(
                            "SE_OUTPUT_PROBE unavailable path={} error={error}",
                            path.to_string_lossy()
                        );
                        None
                    }
                }
            });
        let ids = std::env::var("LYCORIS_SE_OUTPUT_IDS").ok().map(|value| {
            value
                .split(',')
                .filter_map(|id| id.trim().parse().ok())
                .collect()
        });
        let mut probe = Self {
            file,
            worker,
            rows: 0,
            remaining: 0,
            ids,
        };
        if probe.file.is_some() {
            probe.write(format!("start generation={generation}"));
        }
        probe
    }

    fn write(&mut self, line: String) {
        if self.rows >= 4096 {
            return;
        }
        if let Some(file) = &mut self.file {
            let line = format!("worker={} {line}\n", self.worker);
            if let Err(error) = file.write_all(line.as_bytes()) {
                eprintln!("SE_OUTPUT_PROBE write failed: {error}");
                self.file = None;
                return;
            }
            self.rows += 1;
            if self.rows == 4096 {
                let _ = writeln!(
                    file,
                    "worker={} limit=4096 reached; further probe rows omitted",
                    self.worker
                );
            }
        }
    }

    pub(super) fn request(&mut self, stage: &str, request: &TickAudioRequest, render_tick: u64) {
        if self.file.is_none() || self.rows >= 4096 {
            return;
        }
        if let AudioRequestKind::Se(AudioRequest::PlaySe(play)) = &request.kind
            && play.bank == 0
            && self
                .ids
                .as_ref()
                .is_none_or(|ids| ids.contains(&u32::from(play.id)))
        {
            self.write(format!("{stage} tick={} render_tick={render_tick} order={} bank={} id={} packed={:#x} positional={} p5={} p6={} p7={} p8={}",
                request.tick, request.order, play.bank, play.id, play.packed, play.positional,
                play.params.p5, play.params.p6, play.params.p7, play.params.p8));
            if stage == "submit" {
                self.remaining = 64;
            }
        }
    }

    pub(super) fn output(
        &mut self,
        report: &BlockReport,
        events: &[VoiceEvent],
        accepted: bool,
        consumed: u64,
    ) {
        if self.file.is_none() || self.rows >= 4096 || self.remaining == 0 {
            return;
        }
        self.remaining -= 1;
        let key_on = events
            .iter()
            .filter(|e| matches!(e, VoiceEvent::KeyOn { .. }))
            .count();
        let dropped = events
            .iter()
            .filter(|e| matches!(e, VoiceEvent::Dropped { .. }))
            .count();
        self.write(format!("output tick={} sample={} frames={} accepted={accepted} consumed={consumed} se_sounding={} se_peak={} se_energy={} mix_peak={} key_on={key_on} dropped={dropped}",
            report.tick, report.start_sample, report.frames, report.se.sounding, report.se.peak, report.se.energy, report.mix.peak));
    }
}
