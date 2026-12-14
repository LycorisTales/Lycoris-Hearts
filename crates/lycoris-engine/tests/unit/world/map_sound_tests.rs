use super::*;
use crate::{
    bgm_control::{BgmController, BgmSourceCommand, QualifiedBgmInit},
    bgm_source::{BgmBoundary, BgmBoundaryKind},
    native_sound::{NativeSoundCommand, NativeSoundProfile, NativeSoundReceipt, RoomParameters},
    world::PlaybackPolicy,
};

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
fn world() -> World {
    let mut world = World::new_session(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.audio.native_bgm = Some(owner());
    world
}
fn member(byte: u8) -> MapSoundBank {
    MapSoundBank::Bank {
        content_digest: [byte; 32],
        bytes: 400,
        sequence_count: 5,
    }
}
struct Assets(Option<MapSoundBank>);
impl EventAssets for Assets {
    fn prepared_map_sound_bank(&mut self, _: u32) -> io::Result<Option<MapSoundBank>> {
        Ok(self.0)
    }
}
fn sound(world: &mut World, tick: u64) -> crate::bgm_control::BgmControlStep {
    world.stage_map_sound_bank_load().unwrap();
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

#[test]
fn map_count_and_dc_publish_before_a_same_run_room_wait() {
    let mut world = world();
    world
        .attach_map_sound_bank(&mut Assets(Some(member(1))), 121, true)
        .unwrap();
    let first = world.audio.pending_map_bank.unwrap();
    let queued = sound(&mut world, 1);
    let serial = queued
        .commands
        .iter()
        .find_map(|row| {
            matches!(
                row.command,
                BgmSourceCommand::Sound(NativeSoundCommand::LoadBank { .. })
            )
            .then_some(row.serial)
        })
        .unwrap();
    let owner = world.audio.native_bgm.as_mut().unwrap();
    owner
        .request_room(
            0,
            crate::bgm_control::BgmOrigin {
                session: 1,
                tick: 1,
                order: 0,
                serial: 1,
            },
        )
        .unwrap();
    owner
        .observe(&[crate::bgm_control::BgmReceipt {
            serial: 1,
            token: Default::default(),
            command_serial: Some(serial),
            boundary: BgmBoundary {
                ee_tick: 2,
                iop_frame: 2,
                service_serial: 2,
                kind: BgmBoundaryKind::Service,
            },
            kind: crate::bgm_control::BgmReceiptKind::Sound(NativeSoundReceipt::LoadBank {
                request: first.request.serial,
                slot: 8,
                kind: 5,
                alias: 121,
                content_sha256: first.content_digest,
            }),
        }])
        .unwrap();
    let mut restored = world.clone();
    for branch in [&mut world, &mut restored] {
        let completed = sound(branch, 2);
        assert_eq!(completed.snapshot.manager.task, 9);
        branch.complete_map_sound_bank_load().unwrap();
        assert_eq!(branch.audio.prepared_map_bank, Some(first));
        assert!(branch.audio.pending_map_bank.is_none());
        assert!(
            !branch.audio.sound_bank_loading(),
            "D8 clears before E0's wait"
        );
        assert!(
            super::super::loading::sound_loading(branch).unwrap(),
            "room remains loading"
        );
        branch
            .audio
            .native_bgm
            .as_ref()
            .unwrap()
            .snapshot()
            .validate()
            .unwrap();
    }
    assert_eq!(world.audio, restored.audio);
}

#[test]
fn detaching_disables_new_sequences_but_keeps_the_queued_sound_source() {
    let mut world = world();
    world
        .attach_map_sound_bank(&mut Assets(Some(member(1))), 7, true)
        .unwrap();
    let bank = world.audio.pending_map_bank.take().unwrap();
    world.audio.prepared_map_bank = Some(bank);
    world.stop_map_sound_bank().unwrap();
    let detached = world.audio.prepared_map_bank.unwrap();
    assert_eq!(detached.sequence_count, Some(0));
    assert_eq!(detached.request, bank.request);
    assert_eq!(detached.content_digest, bank.content_digest);
}
