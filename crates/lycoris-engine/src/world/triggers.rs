use super::{
    World, WorldHost,
    loading::{LOADING_BIT_BACKGROUND, LOADING_BITS_RESERVED, loading_bit},
};
use crate::wait::TriggerRecord;

/// USA2F3448/2AB8E0: live animation attachment plus raw file read bits.
/// Both script waits and battle lifecycle loading must accept ready status4.
pub(super) fn animations_loading(world: &World) -> bool {
    super::loading::animations_loading(world)
}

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
        0x08 => Some(host.world.vibration.holds_trigger8()),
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
            if let Some(owner) = &host.world.audio.native_bgm {
                match owner.trigger_holds(record.flags) {
                    Ok(holds) => return Some(holds),
                    Err(error) => {
                        let reason = format!("native BGM wait13 dependency: {error}");
                        host.world.refuse_accuracy("SC17", &reason);
                        return None;
                    }
                }
            }
            if let Some(view) = host.world.audio.title_sound_observation {
                return Some(view.trigger_holds(record.flags));
            }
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
    // USA2F3DFC/2F3E34/2F3E6C: background+14EC IsWorking(kind,
    // maskFF,NULL,false). Unlike animation flag1, these manager checks
    // ignore the resolved payload object, child flag and rate index.
    for (bit, kind) in [(0x0002u16, 1u8), (0x0004, 3), (0x0008, 5)] {
        if record.flags & bit != 0 && world.map.auto_rate.kind_is_working(kind) {
            return Some(true);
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

        if bit == 4 {
            owned_bits |= 1 << bit;
            if animations_loading(world) {
                residual |= 1 << bit;
            }
            continue;
        }

        let busy = match bit {
            0 => Some(super::loading::vibration_loading(world)),
            1 => Some(super::loading::dialogue_loading(world)),
            2 => Some(super::loading::textures_loading(world)),
            6 => super::loading::sound_loading(world),
            9 => Some(super::loading::pafs_loading(world)),
            10 => super::loading::schedule_list_loading(world),
            _ => None,
        };
        if let Some(busy) = busy {
            owned_bits |= 1 << bit;
            if busy {
                residual |= 1 << bit;
            }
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
    if flags & 1 != 0 && system.is_movement_waiting() {
        return Some(true); // Native OR returns before vibration qualification.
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
        // USA 2F3D38..68: the application request is tested before the
        // background manager's low-six-bit transition mode.
        0 => Some(
            world.application.flags_174 & 1 != 0
                || world.background_mode_low6().is_some_and(|mode| mode != 0),
        ),
        // USA 2F3D70..8C: these bits are the pending time-change mode.
        // A retained transition record is not this request byte.
        1 => Some(world.application.flags_174 & 0x0c != 0),

        _ => Some(false),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/triggers/vibration_loading_tests.rs"]
mod vibration_loading_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/triggers/model_loading_tests.rs"]
mod model_loading_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/triggers/schedule_list_loading_tests.rs"]
mod schedule_list_loading_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/triggers/background_rate_tests.rs"]
mod background_rate_tests;
