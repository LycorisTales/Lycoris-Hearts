//! File sounds (banks -1, -2, -3) keep their native row through the disc read
//! and play when it ends, whichever producer asked for them.
use super::*;
use crate::{
    bgm_control::{BgmControlStep, BgmController, BgmSourceCommand, QualifiedBgmInit},
    bgm_source::{BgmBoundary, BgmBoundaryKind},
    message::talk::VoiceSink,
    native_sound::{NativeSoundCommand, NativeSoundProfile, RoomParameters},
    world::{
        EventAssets, PlaybackPolicy,
        audio::{SeParams, VoiceChannel, VoiceLength},
    },
};
use std::io;

fn owner() -> BgmController {
    let mut owner = BgmController::new(QualifiedBgmInit::usa_small_ring(false)).unwrap();
    owner
        .install_sound(NativeSoundProfile {
            rooms: [RoomParameters {
                mode: 5,
                depth: 0x1fff,
                delay: 0,
                feedback: 0,
                distance_curve: [1, 126, 5000, -31072],
            }; 8],
        })
        .unwrap();
    owner
}
fn world(policy: PlaybackPolicy) -> World {
    let mut world = World::new_session(lycoris_core::GameBuild::Usa, policy);
    world.audio.native_bgm = Some(owner());
    world
}
fn sound(world: &mut World, tick: u64) -> BgmControlStep {
    world
        .audio
        .native_bgm
        .as_mut()
        .unwrap()
        .run_sound(
            1.0,
            BgmBoundary {
                ee_tick: tick,
                iop_frame: tick,
                service_serial: tick,
                kind: BgmBoundaryKind::Sound,
            },
        )
        .unwrap()
}
fn plays(step: &BgmControlStep) -> Vec<(i32, u32)> {
    step.commands
        .iter()
        .filter_map(|row| match &row.command {
            BgmSourceCommand::Sound(NativeSoundCommand::Play { request, .. }) => {
                Some((request.bank, request.id))
            }
            _ => None,
        })
        .collect()
}
fn held_rows(world: &World) -> usize {
    world
        .audio
        .native_bgm
        .as_ref()
        .unwrap()
        .snapshot()
        .sound
        .unwrap()
        .rows
        .iter()
        .flatten()
        .count()
}
fn se(bank: i32, id: u32, packed: u32) -> AudioRequestKind {
    AudioRequestKind::SePlay {
        bank,
        id,
        packed,
        positional: false,
        in_world: true,
        spatial: None,
        params: SeParams {
            p5: 0,
            p6: 0x70,
            p7: 0x40,
            p8: 0,
        },
    }
}

struct NoAssets;
impl EventAssets for NoAssets {}

struct OneSecondVoice;
impl EventAssets for OneSecondVoice {
    fn voice_length(&mut self, _alias: u32) -> io::Result<Option<VoiceLength>> {
        Ok(Some(VoiceLength {
            samples: 48_000,
            sample_rate: 48_000,
        }))
    }

    fn voice_length_secondary(&mut self, alias: u32) -> io::Result<Option<VoiceLength>> {
        self.voice_length(alias)
    }
}

/// Runs the talk's voice channel against the world's own audio state, as
/// the message phase does.
fn with_channel<R>(
    world: &mut World,
    assets: &mut dyn EventAssets,
    action: impl FnOnce(&mut VoiceChannel<'_>) -> R,
) -> R {
    let mut channel = VoiceChannel {
        tick: world.tick(),
        generation: world.audio_generation,
        voice_timing: world.policy.voice_timing,
        dual_voice_wait: world.policy.dual_voice_wait,
        voice_slot_release: world.policy.voice_slot_release_runs,
        voice_load: world.policy.voice_load_runs,
        state: &mut world.audio,
        assets,
        requests: &mut world.audio_requests,
        notes: &mut world.audio_notes,
        speaker_pans: &[],
    };
    action(&mut channel)
}

/// Steps the page voice and the sound Run for each tick, returning every
/// Play with the tick it was sent on.
fn run_voice(world: &mut World, ticks: std::ops::RangeInclusive<u64>) -> Vec<(u64, (i32, u32))> {
    let mut sent = Vec::new();
    for tick in ticks {
        world.set_tick(tick);
        world.advance_page_voice();
        sent.extend(
            plays(&sound(world, tick))
                .into_iter()
                .map(|play| (tick, play)),
        );
    }
    sent
}

#[test]
fn file_sounds_from_every_producer_play_when_their_read_ends() {
    let mut world = world(PlaybackPolicy::default());
    world.set_tick(100);
    world.audio.voice_base = Some(5000);
    // A script's bank -1 sound, mapped onto the voice base.
    let mut script = se(-1, 23, 0x1000_0000);
    assert!(world.native_sound_play_request(&mut script));
    world.push_audio_request(script);
    // A battle cue's character sound.
    world.push_audio_request(se(-2, 270_011, 0x8000_0000));
    // A bank sound plays at once.
    world.push_audio_request(se(0, 1, 0x1000_0000));
    // A talk channel other than the voice.
    with_channel(&mut world, &mut NoAssets, |channel| {
        channel.play_sound(-3, 12)
    });
    assert!(world.audio.native_sound_error.is_none());
    assert_eq!(plays(&sound(&mut world, 100)), [(0, 1)]);
    for tick in 101..112 {
        world.set_tick(tick);
        assert!(plays(&sound(&mut world, tick)).is_empty(), "tick {tick}");
    }
    world.set_tick(112);
    assert_eq!(
        plays(&sound(&mut world, 112)),
        [(-1, 5023), (-2, 270_011), (-3, 12)]
    );
}

#[test]
fn a_page_voice_is_read_once_with_a_native_owner() {
    let mut world = world(PlaybackPolicy::default());
    world.set_tick(100);
    world.audio.voice_base_word = Some(1);
    assert!(with_channel(&mut world, &mut OneSecondVoice, |channel| {
        channel.play_voice(3, None)
    }));
    assert!(world.audio.native_sound_error.is_none());
    assert!(plays(&sound(&mut world, 100)).is_empty());
    // The talk's channel holds the voice for its read; its row takes none.
    assert_eq!(run_voice(&mut world, 101..=124), [(112, (-1, 1003))]);
}

#[test]
fn a_voice_the_talk_does_not_hold_takes_the_read_in_its_row() {
    // Voice timing off, and a clip whose length is unknown, both publish the
    // voice at once.
    let mut one_second = OneSecondVoice;
    let mut unknown = NoAssets;
    let cases: [(bool, &mut dyn EventAssets); 2] = [(false, &mut one_second), (true, &mut unknown)];
    for (voice_timing, assets) in cases {
        let mut world = world(PlaybackPolicy {
            voice_timing,
            ..PlaybackPolicy::default()
        });
        world.set_tick(100);
        world.audio.voice_base_word = Some(1);
        // Nothing holds the page for this voice.
        assert!(!with_channel(&mut world, assets, |channel| {
            channel.play_voice(3, None)
        }));
        assert!(world.audio.native_sound_error.is_none());
        assert_eq!(held_rows(&world), 1);
        assert!(plays(&sound(&mut world, 100)).is_empty());
        assert_eq!(
            run_voice(&mut world, 101..=124),
            [(112, (-1, 1003))],
            "voice timing {voice_timing}"
        );
    }
}

#[test]
fn both_voice_lanes_and_the_lip_clock_follow_the_play_reply() {
    for handle in [Some(19), None, Some(0)] {
        let mut world = world(PlaybackPolicy {
            voice_load_runs: 2,
            dual_voice_wait: true,
            ..PlaybackPolicy::default()
        });
        world.set_tick(100);
        world.audio.voice_base_word = Some(1);
        assert!(with_channel(&mut world, &mut OneSecondVoice, |channel| {
            channel.play_voice(3, None)
        }));
        assert_eq!(run_voice(&mut world, 101..=105), [(102, (-1, 1003))]);
        assert_eq!(world.audio.page_voice_ready(), None);
        assert_eq!(world.audio.voice.body_position(), 0);
        assert_eq!(world.audio.voice_secondary.body_position(), 0);
        assert_eq!(world.audio.voice.lip_position(), 0.0);

        let owner = world.audio.native_bgm.as_mut().unwrap();
        let mut state = owner.snapshot();
        let driver = state.sound.as_mut().unwrap();
        let admin = driver.rows.iter().flatten().next().unwrap().admin;
        driver
            .observe(&crate::native_sound::NativeSoundReceipt::Play { admin, handle })
            .unwrap();
        owner.restore(&state).unwrap();
        assert!(world.audio.advance_voice().is_none());
        if handle == Some(19) {
            assert_eq!(world.audio.voice.body_position(), 1);
            assert_eq!(world.audio.voice_secondary.body_position(), 1);
            assert_eq!(world.audio.voice.lip_position(), 1.0);
        } else {
            assert!(!world.audio.voice.playing());
            assert!(!world.audio.voice_secondary.playing());
        }
    }
}

#[test]
fn a_script_stop_during_a_file_read_drops_the_sound() {
    let mut world = world(PlaybackPolicy::default());
    world.set_tick(100);
    world.push_audio_request(se(-3, 12, 0x3000_0000));
    for tick in 100..=130 {
        world.set_tick(tick);
        if tick == 105 {
            world.push_audio_request(AudioRequestKind::SeStop {
                key: 0x3000_0000,
                mask: 0x7000_0000,
                fade: 6,
            });
        }
        assert!(plays(&sound(&mut world, tick)).is_empty(), "tick {tick}");
        assert_eq!(held_rows(&world), usize::from(tick < 112), "tick {tick}");
    }
}
