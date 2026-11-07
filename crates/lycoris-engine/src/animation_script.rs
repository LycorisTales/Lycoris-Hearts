use crate::{
    actors::ActorId,
    interpreter::{Interpreter, ScriptSlot},
    script::{Cursor, StepEnd},
    world::{EventAssets, World, WorldHost},
};
use lycoris_formats::evd::{ENTRY_OFFSET, Script};
use std::io;

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AnimationScript {
    slot: Option<ScriptSlot>,
    switches: u64,
    reset: u64,
    previous: f32,
    next_frame: i32,

    cleanup_slot: Option<usize>,
}

impl AnimationScript {
    /// The retained private EVD block currently owned by this animation.
    #[must_use]
    pub fn current_slot(&self) -> Option<&ScriptSlot> {
        self.slot.as_ref()
    }

    /// Native private-script frame gate, independent of the model counter.
    #[must_use]
    pub fn next_frame(&self) -> i32 {
        self.next_frame
    }

    pub(crate) fn requires_stop_interpreter(&self) -> bool {
        self.cleanup_slot.is_some()
            || self.slot.as_ref().is_some_and(|slot| {
                slot.defaults.status & 0x40 != 0 || slot.cursor.0.is_some_and(|cursor| cursor != 0)
            })
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.slot
            .as_ref()
            .and_then(|slot| slot.payload.as_ref())
            .map_or(0, |bytes| bytes.len())
    }
}

/// USA28C1F0 stops the outgoing private SCR_DATA before ChangeAnimation_sub
/// publishes the incoming controller. Unlike StopAnimation, this preserves
/// the motion owner and queued requests; cleanup commands own any changes.
pub(crate) fn stop_private(
    world: &mut World,
    assets: &mut dyn EventAssets,
    interpreter: &mut Interpreter,
    id: ActorId,
) -> io::Result<()> {
    let Some(actor) = world.actors.get_mut(id) else {
        return Ok(());
    };
    let recursive = actor.animation.script.cleanup_slot;
    if let Some(index) = recursive {
        interpreter.stop_script_slot(&mut WorldHost { world, assets }, index)?;
    } else {
        let mut state = std::mem::take(&mut world.actors.get_mut(id).unwrap().animation.script);
        let result = if let Some(slot) = state.slot.as_mut() {
            world
                .actors
                .get_mut(id)
                .unwrap()
                .animation
                .script
                .cleanup_slot = Some(interpreter.slots().len());
            interpreter.stop_external(&mut WorldHost { world, assets }, slot)
        } else {
            Ok(())
        };
        if result.is_ok() {
            state.next_frame = i32::MAX;
        }
        if let Some(actor) = world.actors.get_mut(id) {
            actor.animation.script = state;
        }
        result?;
    }
    Ok(())
}

pub(crate) fn stop_current(
    world: &mut World,
    assets: &mut dyn EventAssets,
    interpreter: &mut Interpreter,
    id: ActorId,
) -> io::Result<bool> {
    let Some(actor) = world.actors.get_mut(id) else {
        return Ok(false);
    };
    if !actor.anim.data_attached() || actor.animation.clone_source.is_some() {
        return Ok(false);
    }
    if actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE != 0 {
        return Ok(world.animation.stop_animation(&mut world.actors, id));
    }
    actor.anim.clear_stop_ring();
    crate::animation_driver::AnimationDriver::stop_clone_controllers(&mut world.actors, id, false);
    stop_private(world, assets, interpreter, id)?;
    // Cleanup may destroy the actor; never address a replacement generation.
    if let Some(actor) = world.actors.get_mut(id) {
        if let Some(block) = actor.anim.running()
            && let Some(table) = actor
                .animation
                .precreated_sources
                .get_mut(usize::from(block.slot))
                .and_then(Option::as_mut)
        {
            table.stop_main(block.index as usize)?;
        }
        actor.anim.finish_stop();
        actor.animation.clear_controller_lifetime(false);
        actor.animation.script.next_frame = i32::MAX;
        actor.animation.field_immediate = None;
        actor.animation.field_deferred = None;
        actor.animation.field_lasting = None;
        actor.animation.direct_motion_count = 0;
        actor.animation.motion_status = 0;
    }
    Ok(true)
}

pub(crate) fn finish_current(
    world: &mut World,
    assets: &mut dyn EventAssets,
    interpreter: &mut Interpreter,
    id: ActorId,
) -> io::Result<()> {
    let Some(actor) = world.actors.get(id) else {
        return Ok(());
    };
    if actor.anim.flags() & crate::complement::running_flags::FINISHED == 0 {
        return Ok(());
    }

    stop_current(world, assets, interpreter, id)?;
    Ok(())
}

fn frame(word: u32) -> Option<i32> {
    match (word >> 28) & 7 {
        3 => Some(((word << 4) as i32) >> 12),
        7 => Some(i32::MAX),
        _ => None,
    }
}

fn seek(slot: &mut ScriptSlot, counter: f32) -> io::Result<(i32, bool)> {
    let Some(payload) = &slot.payload else {
        return Ok((i32::MAX, false));
    };
    let parsed = Script::parse_slice(payload, payload.len(), 65535)?;
    let script = parsed.script;
    slot.cursor = Cursor(None);
    let mut index = 0;
    while let Some(offset) = script.marker(index)? {
        if let Some(next) = frame(script.instruction(offset)?.header) {
            if next as f32 == counter {
                slot.cursor = Cursor(Some(offset));
                return Ok((next, true));
            }
            if next as f32 > counter {
                slot.cursor = Cursor(Some(if index == 0 {
                    ENTRY_OFFSET
                } else {
                    script.marker(index - 1)?.unwrap()
                }));
                return Ok((next, index != 0));
            }
            index += 2;
        } else {
            index += 1;
        }
    }
    Ok((i32::MAX, false))
}

fn next_frame(slot: &ScriptSlot) -> io::Result<i32> {
    let (Some(payload), Some(offset)) = (&slot.payload, slot.cursor.0) else {
        return Ok(i32::MAX);
    };
    let parsed = Script::parse_slice(payload, payload.len(), 65535)?;
    let word = parsed.script.instruction(offset)?.header;
    Ok(if word & 255 == 0xf0 {
        frame(word).unwrap_or(i32::MAX)
    } else {
        i32::MAX
    })
}

pub(crate) fn run(
    world: &mut World,
    assets: &mut dyn EventAssets,
    interpreter: &mut Interpreter,
    id: ActorId,
    sync: f32,
) -> io::Result<()> {
    run_internal(world, assets, interpreter, id, sync, None, None).map(|_| ())
}

pub(crate) fn needs_seek(world: &World, id: ActorId) -> bool {
    world.actors.get(id).is_some_and(|actor| {
        actor.animation.script.switches != actor.animation.switches
            || actor.animation.script.reset != actor.animation.script_reset
    })
}

pub(crate) fn seek_current(
    world: &mut World,
    assets: &mut dyn EventAssets,
    interpreter: &mut Interpreter,
    id: ActorId,
    sync: f32,
) -> io::Result<()> {
    let Some(frame) = world.actors.get(id).map(|actor| actor.anim.counter()) else {
        return Ok(());
    };
    run_internal(world, assets, interpreter, id, sync, Some(frame), None).map(|_| ())
}

/// Main's f22/f23 bounds are independent of the live callback-visible counter.
pub(crate) fn run_markers(
    world: &mut World,
    assets: &mut dyn EventAssets,
    interpreter: &mut Interpreter,
    id: ActorId,
    sync: f32,
    previous: f32,
    endpoint: f32,
) -> io::Result<bool> {
    run_internal(
        world,
        assets,
        interpreter,
        id,
        sync,
        None,
        Some((previous, endpoint)),
    )
}

fn run_internal(
    world: &mut World,
    assets: &mut dyn EventAssets,
    interpreter: &mut Interpreter,
    id: ActorId,
    sync: f32,
    seek_frame: Option<f32>,
    marker_bounds: Option<(f32, f32)>,
) -> io::Result<bool> {
    let Some(actor) = world.actors.get_mut(id) else {
        return Ok(false);
    };
    let mut state = std::mem::take(&mut actor.animation.script);
    let result = run_owned(
        world,
        assets,
        interpreter,
        id,
        sync,
        seek_frame,
        marker_bounds,
        &mut state,
    );
    // Every exit retains the private SCR_DATA, including provider/parser errors
    // and budget stops. Already executed effects/cursor changes stay inspectable.
    // ActorId checks the generation if a callback destroyed/replaced the actor.
    if let Some(actor) = world.actors.get_mut(id) {
        actor.animation.script = state;
    }
    result
}

fn run_owned(
    world: &mut World,
    assets: &mut dyn EventAssets,
    interpreter: &mut Interpreter,
    id: ActorId,
    sync: f32,
    seek_frame: Option<f32>,
    marker_bounds: Option<(f32, f32)>,
    state: &mut AnimationScript,
) -> io::Result<bool> {
    let Some(actor) = world.actors.get_mut(id) else {
        return Ok(false);
    };
    if !crate::animation_driver::AnimationDriver::main_admitted(actor, sync) {
        return Ok(false);
    }
    let Some(address) = actor.animation.clip else {
        return Ok(false);
    };
    let counter = actor.anim.counter();
    let switches = actor.animation.switches;
    let reset = actor.animation.script_reset;
    let changed = state.switches != switches;
    let rewound = state.reset != reset;
    let mut execute = false;
    if changed {
        let payload = if actor
            .anim
            .running()
            .is_some_and(|request| request.behaviour & 0x20 != 0)
        {
            None // USA 0x28C470..47C: no animation script.
        } else {
            actor
                .animation
                .controller_source(address)
                .script(assets, address)?
        };
        state.slot = payload.map(|payload| {
            let mut slot = ScriptSlot::empty(crate::interpreter::SLOT_COUNT);
            slot.defaults.status = 14;
            slot.defaults.character = actor.number as u16;
            slot.defaults.variant = (actor.packed & 255) as u16;
            slot.script_number = address.index;
            slot.payload = Some(payload);
            if let Some(request) = actor.anim.running() {
                request.context.apply_to_private_slot(&mut slot);
            }
            slot
        });
        state.switches = switches;
    }
    let seeking = changed || rewound || seek_frame.is_some();
    let mut dispatched = false;
    if let Some(slot) = state.slot.as_mut() {
        if seeking {
            let start = if let Some(frame) = seek_frame {
                frame
            } else if rewound && !changed {
                actor
                    .anim
                    .running()
                    .map_or(counter, |request| request.start_frame)
            } else {
                counter
            };
            (state.next_frame, execute) = seek(slot, start)?;
            state.previous = start;
        }
        let (previous, endpoint) = marker_bounds.unwrap_or((state.previous, counter));
        let mut steps = 0;
        while execute || (previous < state.next_frame as f32 && state.next_frame as f32 <= endpoint)
        {
            let previous_cursor = slot.cursor;
            if let Some(actor) = world.actors.get_mut(id) {
                actor.anim.begin_script_step();
            }
            let result = interpreter.step_animation(&mut WorldHost { world, assets }, slot);
            if let Some(actor) = world.actors.get_mut(id) {
                actor.anim.end_script_step();
            }
            let report = result?;
            dispatched = true;
            if report.end == StepEnd::BudgetExhausted {
                return Err(io::Error::other(
                    "animation script command budget exhausted",
                ));
            }
            state.next_frame = next_frame(slot)?;
            execute = false;
            steps += 1;

            let callback_changed_control = world.actors.get(id).is_none_or(|actor| {
                actor.anim.flags()
                    & (crate::complement::running_flags::FRAME_SET
                        | crate::complement::running_flags::RING_CLEARED)
                    != 0
            });
            if seeking
                || callback_changed_control
                || slot.cursor == previous_cursor
                || slot.defaults.status & 0x20 != 0
            {
                break;
            }
            if steps >= 65535 {
                return Err(io::Error::other("animation marker loop"));
            }
        }
    }
    state.previous = marker_bounds.map_or(counter, |(_, endpoint)| endpoint);
    state.reset = reset;
    Ok(dispatched)
}

#[cfg(test)]
#[path = "../tests/unit/animation_script/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/animation_script/frame_control_tests.rs"]
mod frame_control_tests;

#[cfg(test)]
#[path = "../tests/unit/animation_script/switch_cleanup_tests.rs"]
mod switch_cleanup_tests;
