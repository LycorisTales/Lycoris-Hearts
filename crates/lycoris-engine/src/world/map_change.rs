use super::{PendingScriptStart, World};
use crate::fade::ColorFade;
use lycoris_core::Severity;
use std::io;

pub const STATE_ARMS: [u32; 11] = [
    0x0028_7848,
    0x0028_7078,
    0x0028_7138,
    0x0028_7178,
    0x0028_72B8,
    0x0028_7560,
    0x0028_75B0,
    0x0028_7668,
    0x0028_76C0,
    0x0028_7758,
    0x0028_77F8,
];

pub const MAP_SCRIPT_MODE: u8 = 3;
pub const MAP_SCRIPT_NUMBER: u32 = 0;
/// The mode-3 script a fade-out map change stops when it starts the fade.
const FADE_OUT_STOPPED_SCRIPT: u32 = 298;

pub const ENTRY_SETTING_MAP_ARGUMENT: u16 = 2;

pub const FIELD_ENTRY_SETTING_MAP_ARGUMENT: u16 = 3;

pub const FIELD_MODE_ENTRY_CHANGE_FLAGS: u16 = 0x7f;
pub const FIELD_MODE_ENTRY_SETTING_MAP_ARGUMENT: u16 = FIELD_MODE_ENTRY_CHANGE_FLAGS >> 4;

pub const INIT_TRIGGER_RESUME_SETTING_MAP_ARGUMENT: u16 =
    FIELD_MODE_ENTRY_SETTING_MAP_ARGUMENT & !2;

pub const STAND_PLACEMENT_FLAG: u32 = 220;

/// The map-init script flags are cleared one at a time, in this order. Every
/// flag receives the argument's low bit; later argument bits are never
/// selected.
pub const MAP_INIT_SCRIPT_FLAGS: [u32; 8] = [266, 267, 268, 269, 270, 275, 921, 4696];

pub const CHANGE_FADE_FRAMES: f32 = 60.0;
pub const CHANGE_FADE_END: u32 = 0x8000_0000;
pub const CHANGE_FADE_FLAGS: u32 = 17;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ChangeMapResult {
    Started,

    AlreadyInFlight,

    SlotOutOfRange,

    NoStagedMap,
}

impl ChangeMapResult {
    pub fn engine_result(self) -> i32 {
        match self {
            Self::Started => 0,
            _ => -1,
        }
    }
}

/// Publish only real flag write edges, never derive the flag each frame from
/// transition presence: authored initializers may clear it before state 10.
fn publish_flag(
    world: &mut World,
    interpreter: Option<&mut crate::interpreter::Interpreter>,
    flag: u32,
    value: bool,
) {
    if let Some(seed) = world.session_seed.as_mut() {
        seed.state.set_config_event_flag(flag, value);
    }
    if let Some(interpreter) = interpreter {
        interpreter.flags.set(flag, value);
    } else {
        world.field_transition_flags.push((flag, value));
    }
}

pub(crate) fn clear_map_init_script_flags(
    world: &mut World,
    mut interpreter: Option<&mut crate::interpreter::Interpreter>,
    argument: u32,
) {
    let value = argument & 1 != 0;
    for flag in MAP_INIT_SCRIPT_FLAGS {
        publish_flag(world, interpreter.as_deref_mut(), flag, value);
    }
}

pub(crate) fn resume_field_initializer(world: &mut World, map: u32) {
    let saved_model_fast = world.model_resources.fast();
    world.model_resources.set_fast(true);
    publish_flag(world, None, 99, true);
    world.map.transition = Some(super::MapTransition {
        from_slot: 0,
        to_slot: 0,
        map,
        started_tick: world.tick,
        fade_frames: CHANGE_FADE_FRAMES as u32,
        state: 8,
        flags: FIELD_MODE_ENTRY_CHANGE_FLAGS,
        script_file_wait_remaining: 0,
        saved_model_fast,
    });
}

pub(crate) fn change_map(world: &mut World, slot: usize, flags: u16) -> ChangeMapResult {
    if world.map.transition.is_some() {
        clear_map_init_script_flags(world, None, 0);
        return ChangeMapResult::AlreadyInFlight;
    }
    if slot >= 4 {
        clear_map_init_script_flags(world, None, 0);
        return ChangeMapResult::SlotOutOfRange;
    }
    let staged = world
        .map
        .slots
        .slots()
        .get(slot)
        .and_then(|entry| entry.resource);
    let Some(resource) = staged else {
        clear_map_init_script_flags(world, None, 0);
        return ChangeMapResult::NoStagedMap;
    };

    let state = if flags & 4 != 0 { 1 } else { 3 };
    let transition = super::MapTransition {
        from_slot: 0,
        to_slot: slot,
        map: resource.map,
        started_tick: world.tick,

        fade_frames: CHANGE_FADE_FRAMES as u32,
        state,
        flags,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    };
    publish_flag(world, None, 99, true);
    world.map.transition = Some(transition);
    let tick = world.tick;
    world.emit(super::SessionEvent::MapTransitionStarted { tick, transition });
    ChangeMapResult::Started
}

pub(crate) fn setting_map(
    world: &mut World,
    assets: &mut dyn crate::world::EventAssets,
    argument: u16,
) -> io::Result<i32> {
    setting_map_with_init_suppressed(world, assets, argument, false)
}

pub(crate) fn setting_map_with_init_suppressed(
    world: &mut World,
    assets: &mut dyn crate::world::EventAssets,
    argument: u16,
    suppress_init: bool,
) -> io::Result<i32> {
    setting_map_with_random(world, assets, argument, suppress_init, None)
}

/// Main attachment creates slot 0's tree (its object registration and flare
/// draws) before it hands slot 4 to the SAF controller setup. A SAF that
/// creates no controllers makes it return -1, and map setting and map change
/// delete the slot, tree and flares with it. True when that happened here; the
/// caller then deletes the slot.
fn main_attach_refused(
    world: &mut World,
    assets: &mut dyn crate::world::EventAssets,
    new_tree: bool,
    random: Option<&mut crate::rng::EngineRandom>,
) -> io::Result<bool> {
    let Some(resource) = world.map.slots.slots()[0].resource else {
        return Ok(false);
    };
    if assets.map_animation_attaches(resource.map)? {
        return Ok(false);
    }
    world.reconcile_object_registration_maps();
    world
        .object_registration
        .register_map_tree(resource, new_tree)?;
    if new_tree && let Some(random) = random {
        world.map_tree_created(assets, resource, random)?;
    }
    world.map.object_display = Default::default();
    world.note_once(
        "session.map.attach_refused",
        format!(
            "map {}: its background animation (slot 4) is not an HFAS version 9 SAF, so no controllers are created, the map data fails to attach and the map is deleted",
            resource.map
        ),
        None,
    );
    Ok(true)
}

/// Map setting with the shared Random its tree build draws flares from. A
/// caller without one leaves the flares to the Modifiers phase of the same
/// frame.
pub(crate) fn setting_map_with_random(
    world: &mut World,
    assets: &mut dyn crate::world::EventAssets,
    argument: u16,
    suppress_init: bool,
    random: Option<&mut crate::rng::EngineRandom>,
) -> io::Result<i32> {
    // Map setting refuses pending raw data before any scene
    // query/publication. Command 0x42 skips its wait on this -4 result.
    let new_tree = world.map.slots.slots()[0].status & 0x40 == 0;
    let mut random = random;
    if !world.map.slots.attach_main(0)
        || main_attach_refused(world, assets, new_tree, random.as_deref_mut())?
    {
        world.delete_background_data(0)?;
        world.map.displayed = None;
        world.map.animation.detach();
        world.map.environment.detach_primary();
        world.map.object_animation.clear();
        world.emit(super::SessionEvent::MapReleased {
            tick: world.tick,
            slot: 0,
        });
        return Ok(-4);
    }

    // Main attachment creates the SSF object tree; a kept status 0x2000
    // also recreates its tree. Raw-load status 4 has not registered objects
    // yet. Publish this registration before attachment callbacks can register
    // characters or frame filters.
    if new_tree {
        world.map.object_visibility.clear_writes();
    }
    world.reconcile_object_registration_maps();
    if let Some(resource) = world.map.slots.slots()[0].resource {
        world
            .object_registration
            .register_map_tree(resource, new_tree)?;
        // The tree build's flare draws.
        if new_tree && let Some(random) = random {
            world.map_tree_created(assets, resource, random)?;
        }
        world
            .object_registration
            .capture_map_renderer_constructor_flags(
                resource,
                new_tree,
                world.global_visual.renderer_constructor_flags(),
            )?;
        world.attach_map_sound_bank(assets, resource.map, new_tree)?;
    }
    world.attach_background_global_primary(assets, true)?;
    if let Some(resource) = world.map.slots.slots()[0].resource {
        let source = assets.prepared_background_environment(resource.map)?;
        world.map.environment.attach(resource, source, new_tree);
    }
    let map = world
        .map
        .slots
        .slots()
        .first()
        .and_then(|entry| entry.resource)
        .map(|resource| resource.map);
    if let Some(resource) = world.map.slots.slots()[0].resource {
        world.bind_field_landscape_resource(assets, resource)?;
    }

    if let Some(map) = map {
        if let Some(colour) = assets.map_environment_colour(map)? {
            let colour = colour & 0x00ff_ffff;
            world.map.environment_colour = Some(colour);
            world.camera_system.system.set_environment_colour(colour);
        }
    }
    world.note_once(
        "session.map.setting_map_partial",
        "setting map attaches the map's scene, rail cameras, environment colour, auto-rate animations, stand positions and check map in out before it starts the map script; this session applies its prepared landscape, environment colour, placement and camera owners along with the map/script start; remaining unowned effects retain their explicit diagnostics"
            .to_owned(),
        Some(0x42),
    );

    world.camera_system.native_rail_init();
    // Every attach restores transparency and colour rate indices 0..2 to 1.0
    // at once (unnamed transparency and colour-rate animations, flags 0xE,
    // duration 0), so an event's fade of the background never outlives the
    // map it ran on.
    let display_current = world
        .map
        .object_display
        .pack
        .as_ref()
        .is_some_and(|pack| Some(pack.map) == map);
    for index in 0..3 {
        if display_current {
            for rates in &mut world.map.object_display.rates {
                rates.play_transparency(0, index, 0.0, None, 1.0);
            }
        }
        world
            .map
            .auto_rate
            .play_colour_rate(0xe, index, 0.0, None, [1.0; 3]);
    }
    world.map.animation.setting_map();

    let placement_override = world
        .session_seed
        .as_ref()
        .is_some_and(|seed| seed.state.flags.get(STAND_PLACEMENT_FLAG));
    let place = argument & 1 != 0 && !placement_override;
    if place {
        world.pending_rail_arm = true;
    }

    world.map.background_pose = super::BackgroundPoseState::default();
    world.reset_background_pose_to_primary();
    world.map.visibility.clear();
    world.map.landscape_visibility.clear();
    world.map.object_visibility.clear_writes();
    if let Some(map) = map {
        let changed = world.map.displayed != Some(map);
        world.map.displayed = Some(map);
        if changed {
            let tick = world.tick;
            world.emit(super::SessionEvent::MapTransitionFinished { tick, map });
        }
    }

    if place {
        world.setting_map_placement(assets, 0x42)?;
        let character = world.policy.current_character;
        if world.persons.initialized
            && world.actors.find(u32::from(character), 0).is_some()
            && let Some(person) = world.persons.get_mut(character)
        {
            // Placement also publishes the personal map used by subsequent
            // schedule and time transitions, then checks ordinary membership.
            let map = world.map.slots.slots()[0].map;
            if map == 9999 {
                person.flags[2] |= 16;
            } else {
                person.flags[2] &= !16;
                person.map = map;
            }
            world.sync_person_record(character);
            world.persons.map_requests.push((character, 3));
        }
        if world.field_active {
            world.reset_native_field_placement(assets)?;
        }
    }

    // While config flag 220 is set the field startup-event test is
    // bypassed. Command 0x16 retains the return event in that same field
    // throughout the battle.
    if !placement_override
        && world
            .session_seed
            .as_ref()
            .and_then(|seed| seed.state.config.startup_script())
            .is_some()
    {
        return Ok(-2);
    }
    if argument & 2 == 0 {
        clear_map_init_script_flags(world, None, 0);
        return Ok(-2);
    }
    if suppress_init {
        return Ok(-2);
    }
    if !world.policy.change_map_runs_map_script {
        world.note_once(
            "session.map.map_script_disabled",
            "policy change_map_runs_map_script is off, so setting map's mode-3 script 0 start is skipped and opcode 0x42's type-7 wait is not installed"
                .to_owned(),
            Some(0x42),
        );
        return Ok(-2);
    }
    world.pending_script_starts.push(PendingScriptStart {
        mode: MAP_SCRIPT_MODE,
        script: MAP_SCRIPT_NUMBER,
        character: 0,
        variant: 0,
    });

    Ok(0)
}

pub(crate) fn process_with_scripts(
    world: &mut World,
    assets: &mut dyn crate::world::EventAssets,
    mut interpreter: Option<&mut crate::interpreter::Interpreter>,
) -> io::Result<()> {
    loop {
        let Some(transition) = world.map.transition else {
            return Ok(());
        };
        let state = transition.state;
        let arm = STATE_ARMS.get(usize::from(state)).copied().unwrap_or(0);
        match state {
            0 => return Ok(()),
            1 => {
                let working = fade_working(world);
                if working == 0 {
                    let effect = ColorFade::new(
                        0,
                        CHANGE_FADE_END,
                        CHANGE_FADE_FRAMES,
                        CHANGE_FADE_FLAGS,
                        0,
                    )?;
                    world.fade.replace(0, effect)?;

                    for kind in super::audio::map_change_stop_type_se() {
                        world.push_audio_request(kind);
                    }
                    world.note_once(
                        "session.map.change_stop_se",
                        format!(
                            "change map process state 1 (arm {arm:#010x}) calls stop type se(4, 45) and (3, 45) and stops a running mode-3 script 298; this session publishes the two stops as SeStop requests and the fade is applied"
                        ),
                        Some(0x44),
                    );
                    // Then the first running mode-3 script 298, of any
                    // character, is stopped through its cleanup block.
                    if let Some(interpreter) = interpreter.as_deref_mut() {
                        let query = crate::interpreter::SlotQuery {
                            character: 0,
                            variant: 0,
                            mode: Some(MAP_SCRIPT_MODE),
                            script: Some(FADE_OUT_STOPPED_SCRIPT),
                        };
                        if let Some(index) =
                            crate::interpreter::search_script_slot(interpreter.slots(), query, -1)
                        {
                            interpreter
                                .stop_script_slot(&mut super::WorldHost { world, assets }, index)?;
                        }
                    }
                }
                advance(world);
            }
            2 => {
                if fade_working(world) == 1 {
                    return Ok(());
                }
                advance(world);

                continue;
            }
            3 => {
                if let Some(sound) = world
                    .audio
                    .native_bgm
                    .as_mut()
                    .filter(|owner| owner.has_native_sound())
                {
                    sound.set_sound_play_gate(1);
                } else {
                    world.note_once("session.map.sound_gate_unowned",
                        format!("change map state 3 (arm {arm:#010x}) requires the sound play gate; the sound owner is unavailable"), Some(0x44));
                }
                if transition.flags & 2 != 0 {
                    let victims: Vec<_> = world
                        .actors
                        .iter()
                        .filter(|actor| {
                            (actor.number >= 1000 || actor.packed != 0)
                                && !matches!(
                                    actor.attachment,
                                    Some(crate::placement::Attachment::CharacterBone { .. })
                                )
                        })
                        .take(4)
                        .map(|actor| actor.id)
                        .collect();
                    // A run that spends its whole budget of four ends there,
                    // even when it deleted the last one: the next run finds
                    // nothing left and moves on.
                    let spent = victims.len() == 4;
                    for id in victims {
                        if world.remove_actor_with_scripts(
                            assets,
                            interpreter.as_deref_mut(),
                            id,
                        )? {
                            world.stats.actors_removed =
                                world.stats.actors_removed.saturating_add(1);
                        }
                    }
                    let more = world.actors.iter().any(|actor| {
                        (actor.number >= 1000 || actor.packed != 0)
                            && !matches!(
                                actor.attachment,
                                Some(crate::placement::Attachment::CharacterBone { .. })
                            )
                    });
                    if spent || more {
                        return Ok(());
                    }
                }
                advance(world);
            }
            4 => {
                let slot = transition.to_slot;

                let loading = world
                    .map
                    .slots
                    .slots()
                    .get(slot)
                    .is_some_and(|entry| entry.status & 3 != 0);
                if loading {
                    return Ok(());
                }
                // Config flag 562 holds the persons from here until state 9
                // clears it.
                publish_flag(world, interpreter.as_deref_mut(), 562, true);
                // Save the previous bit before enabling fast.
                let previous = world.model_resources.fast();
                if let Some(transition) = world.map.transition.as_mut() {
                    transition.saved_model_fast = previous;
                }
                world.model_resources.set_fast(true);

                for kind in super::audio::map_swap_stop_type_se() {
                    world.push_audio_request(kind);
                }
                if slot != 0 {
                    if world.swap_background_data(slot, transition.flags & 1 != 0)? {
                        let tick = world.tick;
                        world.emit(super::SessionEvent::MapReleased { tick, slot });
                    }
                }

                world.map.animation.detach();
                world.map.environment.detach_primary();
                world.map.object_animation.clear();
                advance(world);
            }
            5 => {
                if let Some(interpreter) = interpreter.as_deref_mut() {
                    world.all_person_map_membership(assets, interpreter, 2, false)?;
                } else if world.persons.initialized
                    && world.persons.people.iter().any(|p| {
                        p.number != 0
                            && p.number < 305
                            && (p.schedule.is_some() || p.schedule_executing)
                            && p.flags[3] & 1 == 0
                            && (p.map == 0 || p.map != world.map.slots.slots()[0].map)
                            && world.actors.find(u32::from(p.number), 0).is_some()
                    })
                {
                    // Public World-only callers cannot execute authored slot cleanup.
                    // Production sessions supply the interpreter at this boundary.
                    return Err(crate::accuracy::UnsupportedBehavior::new(
                        "FL04",
                        "person departure requires the script owner",
                        world.tick(),
                    )
                    .into_error());
                }
                advance(world);
            }
            6 => {
                if world
                    .field_transition
                    .is_some_and(|field| field.attach_data_held)
                    || world
                        .map
                        .time_transition
                        .is_some_and(|time| time.step == 4 && matches!(time.sub_state, 8 | 9))
                {
                    return Ok(());
                }
                // Slot 0 is deleted only on attachment failure.
                let new_tree = world.map.slots.slots()[0].status & 0x40 == 0;
                if !world.map.slots.attach_main(0)
                    || main_attach_refused(
                        world,
                        assets,
                        new_tree,
                        interpreter
                            .as_deref_mut()
                            .map(|scripts| &mut scripts.random),
                    )?
                {
                    world.delete_background_data(0)?;
                } else if let Some(resource) = world.map.slots.slots()[0].resource {
                    if new_tree {
                        world.map.object_visibility.clear_writes();
                    }
                    world.reconcile_object_registration_maps();
                    world
                        .object_registration
                        .register_map_tree(resource, new_tree)?;
                    // The tree build draws the tree's flares here, with the
                    // shared Random.
                    if new_tree && let Some(scripts) = interpreter.as_deref_mut() {
                        world.map_tree_created(assets, resource, &mut scripts.random)?;
                    }
                    world
                        .object_registration
                        .capture_map_renderer_constructor_flags(
                            resource,
                            new_tree,
                            world.global_visual.renderer_constructor_flags(),
                        )?;
                    world.attach_map_sound_bank(assets, resource.map, new_tree)?;
                    world.attach_background_global_primary(assets, false)?;
                    let source = assets.prepared_background_environment(resource.map)?;
                    world.map.environment.attach(resource, source, new_tree);
                    world.bind_field_landscape_resource(assets, resource)?;
                }
                world.note_once(
                    "session.map.attach_data_unowned",
                    format!(
                        "change map process state 6 (arm {arm:#010x}) calls attach data main and delete data for the slot it swapped; this session owns the slot record and no scene, so the attach is recorded and only the record moves"
                    ),
                    Some(0x44),
                );

                let file = world.map.slots.slots()[0].map;
                world.request_packing_file(assets, 1, file)?;
                if let Some(fault) = &world.accuracy_fault {
                    return Err(fault.clone().into_error());
                }
                advance(world);
            }
            7 => {
                if world.packing_files.load_status(1) & 3 != 0 {
                    return Ok(());
                }
                if let Some(sound) = world.audio.native_bgm.as_mut() {
                    sound.set_sound_play_gate(0);
                }
                let argument = transition.flags >> 4;
                let started = setting_map_with_random(
                    world,
                    assets,
                    argument,
                    false,
                    interpreter
                        .as_deref_mut()
                        .map(|scripts| &mut scripts.random),
                )?;
                let _ = started;
                advance(world);
            }
            8 => {
                if world.map_script_running {
                    return Ok(());
                }
                // Restore the saved bit, not always false.
                world.model_resources.set_fast(transition.saved_model_fast);
                // This follows initializer completion and precedes the state
                // increment. Battle-only map initializers may leave flag 270
                // set; the next normal map uses it to skip FadeIn.
                clear_map_init_script_flags(world, interpreter.as_deref_mut(), 0);
                advance(world);

                let wait_runs = world.policy.loading_wait_runs;
                if let Some(transition) = world.map.transition.as_mut() {
                    transition.script_file_wait_remaining = wait_runs;
                }
            }
            9 => {
                let remaining = world
                    .map
                    .transition
                    .map_or(0, |transition| transition.script_file_wait_remaining);
                world.note_once(
                    "session.map.script_file_queue_unowned",
                    format!(
                        "change map process state 9 waits on the load status of the script runtime's selected file row. This prepared session has no asynchronous script-file row, so PlaybackPolicy::loading_wait_runs supplied {remaining} remaining Run(s); zero is the synchronous-host answer"
                    ),
                    Some(0x44),
                );
                if remaining != 0 {
                    if let Some(transition) = world.map.transition.as_mut() {
                        transition.script_file_wait_remaining = remaining - 1;
                    }
                    return Ok(());
                }
                publish_flag(world, interpreter.as_deref_mut(), 562, false);
                advance(world);
            }
            10 => {
                publish_flag(world, interpreter.as_deref_mut(), 99, false);
                world.map.transition = None;
                return Ok(());
            }
            other => {
                world.note(
                    Severity::Error,
                    "session.map.change_state_invalid",
                    format!(
                        "change map process reached state {other}, outside the eleven-entry table `sltiu at, v1, 0x0B` bounds at debug; the change is abandoned rather than held for ever"
                    ),
                    Some(0x44),
                );
                world.map.transition = None;
                return Ok(());
            }
        }
        return Ok(());
    }
}

fn fade_working(world: &World) -> u8 {
    world.fade.get(0).map_or(0, ColorFade::working) & 3
}

/// The state byte's increment, `(byte & ~0x3F) | ((byte + 1) & 0x3F)` — the
/// same three instructions at every arm's tail.
fn advance(world: &mut World) {
    if let Some(transition) = world.map.transition.as_mut() {
        transition.state = (transition.state + 1) & 0x3f;
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/map_change/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/world/map_change/helpers.rs"]
mod test_helpers;

#[cfg(test)]
pub(crate) use test_helpers::process;
