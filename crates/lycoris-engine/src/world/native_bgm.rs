//! BGM requests retain their original caller order. Source work and
//! callbacks are serviced by PlaybackSession outside the interpreter phases.
use super::{World, audio::AudioRequestKind};
use crate::bgm_control::{BgmInfo, BgmOrigin, BgmRequest};

impl World {
    /// The config writer changes the saved two-bit choice and sends the output
    /// mode through the same sound-command ledger as SE requests. The credited
    /// Csm wake refreshes keyed voices; this call advances no audio.
    pub(crate) fn set_sound_output(&mut self, mode: u8) -> std::io::Result<()> {
        let mode = mode & 3;
        let order = u32::try_from(self.audio_requests.len())
            .map_err(|_| std::io::Error::other("native output origin order overflow"))?;
        let serial = self
            .tick
            .checked_mul(1u64 << 32)
            .and_then(|tick| tick.checked_add(u64::from(order) + 1))
            .ok_or_else(|| std::io::Error::other("native output origin serial overflow"))?;
        if let Some(controller) = self.audio.native_bgm.as_mut()
            && controller.has_native_sound()
        {
            controller
                .set_sound_output(
                    mode,
                    BgmOrigin {
                        session: 1,
                        tick: self.tick,
                        order,
                        serial,
                    },
                )
                .map_err(|error| std::io::Error::other(error.to_string()))?;
        }
        if let Some(seed) = self.session_seed.as_mut() {
            seed.state.config.set_sound_output(mode);
        }
        Ok(())
    }

    /// Event SE and battle voice loads share the seven physical rows.
    /// Stops happen before source replacement; the original bank load record
    /// still owns the external immutable preparation completion.
    pub(super) fn native_sound_bank_request(
        &mut self,
        kind: &AudioRequestKind,
    ) -> std::io::Result<bool> {
        let AudioRequestKind::LoadBank { slot, alias } = *kind else {
            return Ok(true);
        };
        if !self
            .audio
            .native_bgm
            .as_ref()
            .is_some_and(|owner| owner.has_native_sound())
        {
            return Ok(true);
        }
        let index = match slot {
            1..=7 => (slot - 1) as usize,
            9 => 0,
            _ => return Ok(true),
        };
        if self.audio.battle_bank_aliases[index] == Some(alias) {
            return Ok(false);
        }
        let pending = self.audio.pending_battle_banks[index].is_some()
            || index == 0 && self.audio.pending_event_bank.is_some();
        if pending || slot == 9 && self.audio.pending_sound_banks().next().is_some() {
            return Ok(false);
        }
        let order = u32::try_from(self.audio_requests.len())
            .map_err(|_| std::io::Error::other("native bank origin order overflow"))?;
        let serial = self
            .tick
            .checked_mul(1u64 << 32)
            .and_then(|tick| tick.checked_add(u64::from(order) + 1))
            .ok_or_else(|| std::io::Error::other("native bank origin serial overflow"))?;
        let origin = BgmOrigin {
            session: 1,
            tick: self.tick,
            order,
            serial,
        };
        let first = if slot == 9 { 1 } else { slot };
        let last = if slot == 9 { 7 } else { slot };
        for bank in first..=last {
            self.audio
                .native_bgm
                .as_mut()
                .ok_or_else(|| {
                    std::io::Error::other("native bank request lost its qualified sound manager")
                })?
                .stop_se_bank(bank, 0, origin)
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            let row = (bank - 1) as usize;
            self.audio.battle_bank_aliases[row] = None;
            self.audio.prepared_battle_banks[row] = None;
            self.audio.pending_battle_banks[row] = None;
        }
        if index == 0 {
            self.audio.event_bank_alias = None;
            self.audio.prepared_event_bank = None;
            self.audio.pending_event_bank = None;
        }
        if slot == 9 {
            self.audio.battle_bank_aliases[0] = Some(alias);
        }
        Ok(true)
    }

    pub(super) fn native_sound_play_request(&self, kind: &mut AudioRequestKind) -> bool {
        if !self
            .audio
            .native_bgm
            .as_ref()
            .is_some_and(|owner| owner.has_native_sound())
        {
            return true;
        }
        let AudioRequestKind::SePlay { bank, id, .. } = kind else {
            return true;
        };
        // Event selector 9 is redirected to the shared first physical bank.
        if *bank == 9 {
            *bank = 1;
        }
        if *bank == -1 {
            *id = id.wrapping_add(self.audio.voice_base.unwrap_or(0));
        }
        // The id is compared with the EE count before the sound manager
        // receives any request. KEEP0's constructor count is 286.
        match *bank {
            0 if *id >= 286 => return false,
            1..=7 => {
                let Some(count) = self.audio.prepared_battle_banks[(*bank - 1) as usize]
                    .and_then(|source| source.sequence_count)
                else {
                    return false;
                };
                if *id >= count {
                    return false;
                }
            }
            8 => {
                // Attaching the main data zeroes the sound's bank-8 word before stopping bank 8.
                // Old physical bytes are not a usable count during D8 load.
                let count = if self.audio.pending_map_bank.is_some() {
                    None
                } else {
                    self.audio
                        .prepared_map_bank
                        .and_then(|source| source.sequence_count)
                };
                if count.is_none_or(|count| *id >= count) {
                    return false;
                }
            }
            _ => {}
        }
        matches!(*bank, -3..=8)
    }

    /// `file_read_runs` is the disc read a file sound waits for before it
    /// plays; 0 for a voice whose read the talk's channel already held.
    pub(super) fn publish_native_bgm_request(
        &mut self,
        kind: &AudioRequestKind,
        order: usize,
        file_read_runs: u64,
    ) {
        if self.audio.native_bgm.is_none() {
            return;
        }
        // The sound run reads past its 134-row table for an
        // on-memory music above 134; what that file is, is stated once.
        if let AudioRequestKind::BgmSet { music, flags, .. } = *kind
            && flags & 1 != 0
            && let Some(note) = crate::bgm_control::on_memory_file(music).playtest_note(music)
        {
            self.note_once_dynamic(
                format!("session.bgm.on_memory_past_table:{music}"),
                "session.bgm.on_memory_past_table",
                note,
                None,
            );
        }
        let Some(order) = u32::try_from(order).ok().filter(|order| *order < u32::MAX) else {
            self.refuse_accuracy("SC17", "native BGM request caller order exceeds its bound");
            return;
        };
        let Some(serial) = self
            .tick
            .checked_mul(1u64 << 32)
            .and_then(|tick| tick.checked_add(u64::from(order) + 1))
        else {
            self.refuse_accuracy("SC17", "native BGM producer identity exceeds its bound");
            return;
        };
        let origin = BgmOrigin {
            // Logical lineage, independent of the transport epoch changed by
            // seeking. Reset/source/slot incarnations live in the controller.
            session: 1,
            tick: self.tick,
            order,
            serial,
        };
        let result =
            self.audio
                .native_bgm
                .as_mut()
                .unwrap()
                .request_audio(kind, origin, file_read_runs);
        if let Err(error) = result {
            self.refuse_accuracy("SC17", &format!("native BGM command dependency: {error}"));
        }
    }

    pub(crate) fn mirror_native_bgm_control(&mut self) {
        self.audio.mirror_native_bgm_control();
    }
}

impl super::audio::AudioState {
    pub(crate) fn mirror_native_bgm_control(&mut self) {
        let Some(owner) = &self.native_bgm else {
            return;
        };
        let snapshot = owner.snapshot();
        self.bgm_playing_bank = (snapshot.active_bank >= 0).then_some(snapshot.active_bank);
        for (index, (mirror, bank)) in self.bgm.iter_mut().zip(snapshot.banks).enumerate() {
            mirror.staged_music = (bank.music != 0).then_some(bank.music);
            mirror.staged_volume = bank.volume;
            mirror.committed = snapshot.active_bank == index as i32;
            mirror.volume = bank.volume;
            mirror.volume_time = f32::from_bits(snapshot.ramp.duration) as i32;
            mirror.fade = bank.field_08;
            mirror.paused = bank.paused;
        }
    }
}

impl crate::bgm_control::BgmController {
    /// Common request mapping for World and the retained title sound owner.
    /// A file sound (bank below 0, a voice included) is read for
    /// `file_read_runs` before it plays.
    pub fn request_audio(
        &mut self,
        kind: &AudioRequestKind,
        origin: BgmOrigin,
        file_read_runs: u64,
    ) -> Result<(), crate::bgm_control::BgmUnsupported> {
        let request = match *kind {
            AudioRequestKind::BgmSet {
                bank,
                music,
                volume,
                field_08,
                field_0c,
                flags,
            } => Some(BgmRequest::Set(BgmInfo {
                bank,
                music,
                volume,
                field_08,
                field_0c,
                flags,
            })),
            AudioRequestKind::BgmPlay { bank } => Some(BgmRequest::Play { bank }),
            AudioRequestKind::BgmStop { bank, fade } => Some(BgmRequest::Stop { bank, fade }),
            AudioRequestKind::BgmPause { bank, fade } => Some(BgmRequest::Pause { bank, fade }),
            AudioRequestKind::BgmVolume { bank, volume, time } => {
                Some(BgmRequest::Volume { bank, volume, time })
            }
            AudioRequestKind::SeStack { .. }
            | AudioRequestKind::Room { .. }
            | AudioRequestKind::SePlay { .. }
            | AudioRequestKind::SeStop { .. }
            | AudioRequestKind::SeSpatial(_)
            | AudioRequestKind::Voice { .. } => None,
            _ => return Ok(()),
        };
        if let Some(request) = request {
            self.request(request, origin)
        } else {
            if !self.has_native_sound() && !matches!(kind, AudioRequestKind::SeStack { .. }) {
                return Ok(());
            }
            match *kind {
                AudioRequestKind::SeStack { pushed, fade } => self.stack(pushed, fade, origin),
                AudioRequestKind::Room { room } => self.request_room(room, origin),
                AudioRequestKind::SePlay {
                    bank,
                    id,
                    packed,
                    positional,
                    spatial,
                    params,
                    in_world,
                } => self.request_se(
                    crate::native_sound::NativeSePlay {
                        bank,
                        id,
                        packed,
                        positional,
                        spatial,
                        params,
                        in_world,
                        reverb: spatial.map_or(0, |value| value.reverb),
                    },
                    origin,
                    file_read_runs,
                ),
                AudioRequestKind::SeStop { key, mask, fade } => {
                    self.stop_se(key, mask, fade, origin)
                }
                AudioRequestKind::SeSpatial(volume) => self.spatial_se(volume, origin),
                AudioRequestKind::Voice {
                    alias,
                    key,
                    params,
                    spatial,
                    ..
                } => self.request_se(
                    crate::native_sound::NativeSePlay {
                        bank: -1,
                        id: alias,
                        packed: key,
                        positional: spatial.is_some(),
                        in_world: false,
                        spatial,
                        params,
                        reverb: 0,
                    },
                    origin,
                    file_read_runs,
                ),
                _ => unreachable!(),
            }
        }
        .map(|_| ())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/file_sound_read_tests.rs"]
mod file_sound_read_tests;
