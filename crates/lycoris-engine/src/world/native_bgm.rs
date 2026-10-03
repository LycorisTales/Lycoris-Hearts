//! Native BGM requests retain their original caller order. Source work and
//! callbacks are serviced by PlaybackSession outside the interpreter phases.
use super::{World, audio::AudioRequestKind};
use crate::bgm_control::{BgmInfo, BgmOrigin, BgmRequest};

impl World {
    pub(super) fn publish_native_bgm_request(&mut self, kind: &AudioRequestKind, order: usize) {
        if self.audio.native_bgm.is_none() {
            return;
        }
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
            AudioRequestKind::SeStack { .. } => None,
            _ => return,
        };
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
        let owner = self.audio.native_bgm.as_mut().unwrap();
        let result = if let Some(request) = request {
            owner.request(request, origin)
        } else if let AudioRequestKind::SeStack { pushed, fade } = *kind {
            owner.stack(pushed, fade, origin)
        } else {
            unreachable!()
        };
        if let Err(error) = result {
            self.refuse_accuracy("SC17", &format!("native BGM command dependency: {error}"));
        }
    }

    pub(crate) fn mirror_native_bgm_control(&mut self) {
        let Some(owner) = &self.audio.native_bgm else {
            return;
        };
        let snapshot = owner.snapshot();
        self.audio.bgm_playing_bank = (snapshot.active_bank >= 0).then_some(snapshot.active_bank);
        for (index, (mirror, bank)) in self.audio.bgm.iter_mut().zip(snapshot.banks).enumerate() {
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
