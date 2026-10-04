use super::*;
use crate::{
    bgm_control::{BgmController, BgmSourceCommand, QualifiedBgmInit},
    bgm_source::{BgmBoundary, BgmBoundaryKind},
    native_sound::{NativeSoundCommand, NativeSoundProfile, NativeSoundReceipt, RoomParameters},
    world::{PlaybackPolicy, audio::AudioRequestKind},
};

fn owner() -> BgmController {
    let mut owner = BgmController::new(QualifiedBgmInit::usa_small_ring(false)).unwrap();
    owner
        .install_sound(NativeSoundProfile {
            libsd_sha256: [0; 32],
            driver_sha256: [[0; 32]; 3],
            room_table_sha256: [0; 32],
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
fn native_map_member_absence_and_pending_replacement_preserve_bank_eight() {
    let mut world = world();
    world
        .attach_map_sound_bank(&mut Assets(Some(member(1))), 121, false)
        .unwrap();
    assert_eq!(
        world.audio.map_bank_serial, 0,
        "already attached tree has no constructor side effect"
    );
    world
        .attach_map_sound_bank(&mut Assets(Some(MapSoundBank::Absent)), 121, true)
        .unwrap();
    assert_eq!(world.audio.map_bank_serial, 0);
    world
        .attach_map_sound_bank(&mut Assets(Some(member(1))), 121, true)
        .unwrap();
    let first = world.audio.pending_map_bank.unwrap();
    assert!(super::super::loading::sound_loading(&world).unwrap());
    world
        .attach_map_sound_bank(&mut Assets(Some(member(2))), 754, true)
        .unwrap();
    assert_eq!(
        world.audio.pending_map_bank,
        Some(first),
        "D8 refuses a second source"
    );
    assert_eq!(world.audio.map_bank_serial, 1);
    let mut restored = world.clone();
    assert_eq!(world.audio, restored.audio);
    let step = sound(&mut world, 1);
    let source = NativeBankLoad {
        request: first.request.serial,
        slot: 8,
        kind: 5,
        alias: 121,
        content_sha256: first.content_digest,
    };
    assert!(step.commands.iter().any(|row| row.command
        == BgmSourceCommand::Sound(NativeSoundCommand::LoadBank {
            request: source.request,
            slot: 8,
            kind: 5,
            alias: 121,
            content_sha256: source.content_sha256,
        })));
    assert_eq!(step.snapshot.manager.task, 4);
    assert!(world.audio.prepared_map_bank.is_none());
    sound(&mut restored, 1);
    let receipt = NativeSoundReceipt::LoadBank {
        request: source.request,
        slot: 8,
        kind: 5,
        alias: 121,
        content_sha256: source.content_sha256,
    };
    for branch in [&mut world, &mut restored] {
        let owner = branch.audio.native_bgm.as_mut().unwrap();
        owner.snapshot().validate().unwrap();
        // This unit isolates the retained native callback; the source corpus
        // regression exercises the real service's credit and body selection.
        owner
            .observe(&[crate::bgm_control::BgmReceipt {
                serial: 1,
                token: Default::default(),
                command_serial: Some(1),
                boundary: BgmBoundary {
                    ee_tick: 2,
                    iop_frame: 2,
                    service_serial: 2,
                    kind: BgmBoundaryKind::Service,
                },
                kind: crate::bgm_control::BgmReceiptKind::Sound(receipt.clone()),
            }])
            .unwrap();
        sound(branch, 2);
        branch.complete_map_sound_bank_load().unwrap();
        assert_eq!(branch.audio.prepared_map_bank, Some(first));
        assert!(branch.audio.pending_map_bank.is_none());
        assert!(!super::super::loading::sound_loading(branch).unwrap());
    }
    assert_eq!(world.audio, restored.audio);
    world
        .attach_map_sound_bank(&mut Assets(Some(MapSoundBank::Absent)), 754, true)
        .unwrap();
    assert_eq!(world.audio.prepared_map_bank, Some(first));
    world
        .attach_map_sound_bank(&mut Assets(Some(member(2))), 754, true)
        .unwrap();
    assert_eq!(world.audio.pending_map_bank.unwrap().request.serial, 2);
    let newer = world.audio.pending_map_bank.unwrap();
    assert!(
        !world.audio.complete_map_sound_bank(NativeBankLoad {
            request: first.request.serial,
            slot: 8,
            kind: 5,
            alias: newer.request.alias,
            content_sha256: newer.content_digest,
        }),
        "an older incarnation cannot clear an otherwise identical pending source"
    );
    assert_eq!(world.audio.pending_map_bank, Some(newer));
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
fn absent_or_invalid_preparation_cannot_clear_a_native_map_bank_wait() {
    let mut world = world();
    assert!(
        world
            .attach_map_sound_bank(&mut Assets(None), 121, true)
            .is_err()
    );
    let invalid = MapSoundBank::Bank {
        content_digest: [1; 32],
        bytes: 0,
        sequence_count: 5,
    };
    assert!(
        world
            .attach_map_sound_bank(&mut Assets(Some(invalid)), 121, true)
            .is_err()
    );
    assert_eq!(world.audio.map_bank_serial, 0);
    world
        .attach_map_sound_bank(&mut Assets(Some(member(1))), 121, true)
        .unwrap();
    let mut play = AudioRequestKind::SePlay {
        bank: 8,
        id: 0,
        packed: 1,
        positional: false,
        spatial: None,
        params: Default::default(),
    };
    assert!(
        !world.native_sound_play_request(&mut play),
        "D8 zeroed native count+98"
    );
    let first = world.audio.pending_map_bank.unwrap();
    assert!(!world.audio.complete_map_sound_bank(NativeBankLoad {
        request: first.request.serial,
        slot: 8,
        kind: 5,
        alias: 754,
        content_sha256: first.content_digest
    }));
    assert!(world.audio.sound_bank_loading());
    assert!(world.audio.complete_map_sound_bank(NativeBankLoad {
        request: first.request.serial,
        slot: 8,
        kind: 5,
        alias: 121,
        content_sha256: first.content_digest
    }));
    assert!(world.native_sound_play_request(&mut play));
    if let AudioRequestKind::SePlay { id, .. } = &mut play {
        *id = 5;
    }
    assert!(!world.native_sound_play_request(&mut play));
}
