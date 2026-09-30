use super::{
    World, WorldHost,
    loading::{LOADING_BIT_BACKGROUND, LOADING_BITS_RESERVED, loading_bit},
};
use crate::{
    camera_runtime::{CameraMode, MoveKind},
    wait::TriggerRecord,
};

pub(super) fn check_trigger(host: &mut WorldHost<'_>, record: &mut TriggerRecord) -> Option<bool> {
    match record.kind {
        0x02 => {
            record.flags = loading_mask(host.world, record);
            Some(record.flags != 0)
        }
        0x03 => Some(fade(host.world, record.flags)),
        0x04 => Some(host.world.talk.blocking(record.flags)),
        0x05 => camera(host.world, record.flags),
        0x06 => host.character_state_trigger(*record),
        0x09 => map_change(host.world, record.flags),
        0x08 => {
            unowned(
                host.world,
                "session.trigger.vibration_unowned",
                "trigger type 8 holds while vib player+0x37 is non-zero; it needs the pad vibration player's sequence state, written by play vib sequence, play vibration, stop vib sequence and pause vib sequence. The vibration family is decoded only in this session",
            );
            None
        }
        0x0a => background_animation(host.world, *record),
        0x0b => Some(
            host.world
                .movie
                .state()
                .trigger_holds(record.flags, record.payload),
        ),
        0x0c => {
            let group = record.payload as u8;
            let slot = (record.payload >> 8) as u8;
            let animation = (record.payload >> 16) as u8;
            Some(host.world.script_sprites.is_moving(group, slot, animation))
        }
        0x0d => {
            unowned(
                host.world,
                "session.trigger.sound_state_unowned",
                "trigger type 13 needs audio runtime+0x68 and +0x50, written by audio runtime run and reset sound system; this session publishes audio requests but runs no sound task",
            );
            None
        }
        _ => None,
    }
}

/// One `note_once` naming the state a type needs and who writes it. The
/// interpreter's own `script.trigger.unresolved` still reports every check.
fn unowned(world: &mut World, code: &'static str, message: &str) {
    world.note_once(code, message.to_owned(), Some(0x03));
}

pub(super) const DEFAULT_OBJECT_NAME: &[u8] = b"Root";

fn background_animation(world: &mut World, record: TriggerRecord) -> Option<bool> {
    if world.map.displayed.is_none() {
        return Some(false);
    }
    let mut unowned_bit = false;
    if record.flags & 0x0001 != 0 {
        match is_animation(world, record.payload, record.flags) {
            Some(true) => return Some(true),
            Some(false) => {}
            None => {
                unowned(
                    world,
                    "session.trigger.background_animation_unowned",
                    "trigger type 10 flag 0x0001 asks is animation about the record's own node; this session has no decoded map object animation controller, so the play table it walks does not exist",
                );
                unowned_bit = true;
            }
        }
    }
    for (bit, kind) in [(0x0002u16, 1u32), (0x0004, 3), (0x0008, 5)] {
        if record.flags & bit != 0 {
            unowned(
                world,
                "session.trigger.background_rate_unowned",
                "trigger type 10 flags 0x0002 / 0x0004 / 0x0008 (,) ask is working about kinds 1, 3 and 5 of the manager at background state+0x14EC, written by opcode 0x4d, which this session decodes only",
            );
            let _ = kind;
            unowned_bit = true;
        }
    }
    if record.flags & 0x0010 != 0 {
        unowned(
            world,
            "session.trigger.background_object_rate_unowned",
            "trigger type 10 flag 0x0010 holds while the float at [[record+0x04]+0x3E4]+0xAAC is non-zero; neither field is modelled",
        );
        unowned_bit = true;
    }
    if unowned_bit { None } else { Some(false) }
}

fn is_animation(world: &World, node: u32, flags: u16) -> Option<bool> {
    let pack = world.map.object_animation.pack.as_ref()?;

    if node == 0 {
        return Some(false);
    }
    let index = (node - 1) as usize;

    if index >= pack.objects.len() {
        return Some(false);
    }

    let with_children = flags & 0x8000 != 0;
    let mut nodes = vec![index];
    let mut cursor = 0;
    while cursor < nodes.len() {
        let node = nodes[cursor];
        cursor += 1;
        if world
            .map
            .object_animation
            .entries
            .iter()
            .flatten()
            .any(|entry| entry.node == node)
        {
            return Some(true);
        }
        if with_children {
            nodes.extend(&pack.objects[node].children);
        }
    }
    Some(false)
}

fn loading_mask(world: &mut World, record: &mut TriggerRecord) -> u16 {
    let flags = record.flags;
    let tick = world.tick();
    let held_runs = record.loading.prior_hold_runs(tick);

    let check_only = record.argument >> 6 == 2;
    let configured_wait_runs = world.policy.loading_wait_runs;
    let wait_runs = if check_only { 0 } else { configured_wait_runs };
    let mut residual = 0u16;
    let mut owned_bits = 0u16;
    let mut policy_settled = 0u16;
    for bit in 0..16u32 {
        if flags & (1 << bit) == 0 {
            continue;
        }

        if bit == 1 && world.talk_resources.is_loading(-1) {
            owned_bits |= 1 << bit;
            residual |= 1 << bit;
            continue;
        }
        if bit == 15
            && let Some(provider_idle) = world.storage_queue_idle
        {
            let pending = world.packing_files.pending().next().is_some()
                || world.character_files.pending().next().is_some()
                || world
                    .model_resources
                    .models()
                    .iter()
                    .any(|node| node.file.status == 2)
                || world
                    .model_resources
                    .animations()
                    .iter()
                    .any(|node| node.file.status == 2)
                || world.talk_resources.pending().next().is_some()
                || world
                    .map
                    .slots
                    .slots()
                    .iter()
                    .any(|slot| slot.status & 3 != 0)
                || world
                    .application
                    .records
                    .iter()
                    .zip(&world.application.artifacts)
                    .any(|(row, artifact)| row.status != 0 && artifact.is_none())
                || world.application.talk_paf_slot3_loading() == Some(true)
                || world.script_files.pending()
                || world.tick() < world.event_file_ready_tick;
            owned_bits |= 1 << bit;
            if !provider_idle || pending {
                residual |= 1 << bit;
            }
            continue;
        }
        if bit == 3 {
            let unknown = world.model_reads_idle.is_none()
                || world
                    .actors
                    .iter()
                    .any(|actor| actor.model_load == crate::actors::ModelLoadState::Unowned);
            if !unknown {
                owned_bits |= 1 << bit;
                if world.model_reads_idle == Some(false)
                    || world
                        .model_resources
                        .models()
                        .iter()
                        .any(|node| node.file.status & 0xf != 0)
                    || world
                        .actors
                        .iter()
                        .any(|actor| actor.model_load != crate::actors::ModelLoadState::Idle)
                {
                    residual |= 1 << bit;
                }
                continue;
            }
            if world.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                world.refuse_accuracy(
                    "SC17",
                    "model-loading bit 0x0008 has no completed source read or DataCenter queue owner",
                );
                residual |= 1 << bit;
                continue;
            }
        }
        if bit == 7 {
            owned_bits |= 1 << bit;
            if world.action_files_loading() {
                residual |= 1 << bit;
            }
            continue;
        }
        if bit == LOADING_BIT_BACKGROUND {
            owned_bits |= 1 << bit;
            if background_is_loading(world) {
                residual |= 1 << bit;
            }
            continue;
        }
        if world.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
            if LOADING_BITS_RESERVED.contains(&bit) {
                owned_bits |= 1 << bit;
                residual |= 1 << bit;
                continue;
            }
            if bit == 8 {
                owned_bits |= 1 << bit;
                if world.script_files.pending() || world.tick() < world.event_file_ready_tick {
                    residual |= 1 << bit;
                }
                continue;
            }
            world.refuse_accuracy(
                "SC17",
                format!("unowned loading manager bit {:#06x}", 1u16 << bit),
            );
            residual |= 1 << bit;
            continue;
        }
        let name = loading_bit(bit);
        let forever = world.policy.unowned_loading_bits_hold;
        // `loading_wait_runs` is the drive: hold while fewer Runs have passed
        // than the session stated. It cannot release a bit the "hold forever"
        // choice retains.
        let hold = forever || held_runs < wait_runs;
        if hold {
            residual |= 1 << bit;
        } else {
            policy_settled |= 1 << bit;
        }
        let reason = if LOADING_BITS_RESERVED.contains(&bit) {
            "the reserved loading bit never clears; a non-holding choice explicitly overrides that known hold for replay continuation"
        } else {
            "the session has no answer for the manager field, and visual loading readiness does not establish it"
        };
        world.note_once_dynamic(
            format!("session.trigger.loading_bit:{bit}"),
            "session.trigger.loading_bit_unowned",
            format!(
                "trigger type 2's mask carries bit {:#06x}, which checks {name}. \
                 PlaybackPolicy::unowned_loading_bits_hold is {forever} and \
                 PlaybackPolicy::loading_wait_runs is {configured_wait_runs} (check-now bypasses the artificial duration), so the bit is {}; {reason}. \
                 The source runtime waits for a disc read whose duration is not authored in the script",
                1u16 << bit,
                if hold { "held" } else { "treated as clear" },
            ),
            Some(0x03),
        );
    }
    if check_only {
        world.loading.checks = world.loading.checks.saturating_add(1);
    } else {
        world.loading.record_wait(
            &mut record.loading,
            tick,
            flags,
            residual,
            owned_bits,
            policy_settled,
        );
    }
    residual
}

fn background_is_loading(world: &mut World) -> bool {
    let mut unresolvable = Vec::new();
    let mut loading = false;
    for (index, slot) in world.map.slots.slots().iter().enumerate() {
        if slot.status & 3 == 0 {
            continue;
        }
        loading = true;
        if slot.resource.is_none_or(|resource| resource.disk.is_none()) {
            unresolvable.push((index, slot.map));
        }
    }
    for (index, map) in unresolvable {
        world.note_once_dynamic(
            format!("session.trigger.map_bytes_unresolvable:{index}"),
            "session.trigger.map_bytes_unresolvable",
            format!(
                "trigger type 2 bit 0x0020 holds on background slot {index} (map {map}), whose disk index did not resolve through get map file number, so map_load_completes_immediately cannot report it ready: the policy's readiness model is that the map's package is addressable, and this one is not"
            ),
            Some(0x03),
        );
    }
    loading
}

fn fade(world: &mut World, flags: u16) -> bool {
    let dissolve_mask = world
        .dissolve
        .as_ref()
        .map_or(0, crate::fade::DissolveFade::working);
    let mask = (0..3usize).fold(dissolve_mask, |mask, slot| {
        mask | world
            .fade
            .get(slot)
            .map_or(0, crate::fade::ColorFade::working)
    });
    if flags & 1 == 0 {
        return mask & 3 == 1;
    }
    mask & 4 != 0
}

fn camera(world: &mut World, flags: u16) -> Option<bool> {
    let system = &world.camera_system.system;
    if flags & 1 != 0 {
        if system.mode() == CameraMode::Animation {
            return Some(true);
        }
        // `lw v0, 0x18(v1)` under `slti v0, a3, 8`: all eight slots, not the
        // two `+0x02` tracks.
        let armed = (0..8u32)
            .filter_map(MoveKind::from_index)
            .any(|kind| system.slot(kind).is_some());
        if armed {
            return Some(true);
        }
        if system.mode() == CameraMode::Rail {
            world.refuse_accuracy("SC12", "camera wait reads unowned rail busy flag");
            world.note_once(
                "session.trigger.camera_rail_unowned",
                "trigger type 5 flag 0x0001 also holds while the mode byte is 3 and camera system+0x10D bit 4 is set; no step0_00 instruction addresses that byte as +0x10D, and the rail cam itself (start rail cam) is unresolved in this session, so the rail half of this wait is reported rather than held"
                    .to_owned(),
                Some(0x03),
            );
        }
    }
    if flags & 6 != 0 {
        world.refuse_accuracy(
            "SC12",
            format!(
                "camera wait reads unowned vibration lists {:#06x}",
                flags & 6
            ),
        );
        world.note_once(
            "session.trigger.camera_vibration_empty",
            "trigger type 5 flags 0x0002 / 0x0004 hold while the position vibration manager list at camera system+0x280 (camera) or +0x2A0 (target) is non-empty; opcode 0x57's seven vibration floats have no transcribed field order, so this session pushes no vector and both lists are empty for the whole run"
                .to_owned(),
            Some(0x03),
        );
    }
    if world.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
        && world.accuracy_fault.is_some()
    {
        None
    } else {
        Some(false)
    }
}

fn map_change(world: &mut World, flags: u16) -> Option<bool> {
    match flags {
        0 => {
            world.note_once(
                "session.trigger.game_mode_bit_assumed_clear",
                "trigger type 9 flags 0 first holds on application+0x174 bit 0; no step0_00 instruction writes that bit — the byte's writers there are attach modeling (bit 4), change game mode (bits 2-3), opcode 0x68 (bit 1) and opcode 0xc5 (bits 2-3) — and its only writers are in step1_01 (,), the field/battle overlay a playback session never enters, so it is read as its power-on zero and the map change decides this wait"
                    .to_owned(),
                Some(0x03),
            );

            Some(world.map.transition.is_some())
        }
        1 => Some(world.map.time_transition.is_some()),

        _ => Some(false),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/triggers/model_loading_tests.rs"]
mod model_loading_tests;
