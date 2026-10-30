use crate::{
    interpreter::{Interpreter, SlotQuery, search_script_slot},
    world::{EventAssets, World, WorldHost},
};
use std::io;

pub(crate) fn update_percent_bounds(
    world: &mut World,
    assets: &mut dyn EventAssets,
    number: u16,
    percent: u32,
) -> io::Result<()> {
    let p = world.persons.get(number).unwrap();
    let (list, mode, script, has_action) = (
        p.list,
        p.flags[0] >> 4,
        p.action_script,
        p.flags[2] & 2 != 0,
    );
    let mut bounds = [0, 10000];
    if has_action {
        if let Some(bytes) = world.action_script_for_selection(
            assets,
            number,
            0,
            list,
            if mode == 4 { 0 } else { 2 },
            Some(script as u32),
        )? {
            let parsed = lycoris_formats::evd::Script::parse_slice(&bytes, bytes.len(), 65536)?;
            for entry in parsed.resolved_markers() {
                if (entry.command >> 28) & 7 != 2 {
                    continue;
                }
                let value = (entry.command >> 8) & 0xfffff;
                if percent < value {
                    bounds[1] = value as u16;
                    break;
                } else {
                    bounds[0] = value as u16;
                }
            }
        }
    }
    world.persons.get_mut(number).unwrap().percent_bounds = bounds;
    Ok(())
}

fn speed(world: &mut World, number: u16, value: f32) {
    if let Some(id) = world.actors.find(number as u32, 0) {
        if let Some(actor) = world.actors.get_mut(id) {
            actor.anim.set_speed_multiplier(value);
        }
    }
}

/// USA CCharacterPerson::TraverseScheduleList 38A370 (step1_01), the
/// forward pass of Command_12 2CCBD0: a person with a schedule (+258) and an
/// end time (+33C != -1) at or before clock0 (`cfg+08`) mod a day gets
/// +340 = -1.
pub(crate) fn traverse(world: &mut World, number: u16) {
    let now = (world.map.world_clock.counters[0] as u32) % crate::world::clock::DAY_TICKS as u32;
    if let Some(p) = world.persons.get_mut(number) {
        if p.schedule.is_some() && p.end_time != u32::MAX && now >= p.end_time {
            p.last_clock = u32::MAX;
        }
    }
}

fn restart(
    world: &mut World,
    assets: &mut dyn EventAssets,
    interpreter: &mut Interpreter,
    number: u16,
    mode: u8,
    now: u32,
) -> io::Result<()> {
    let actor = world.actors.find(number as u32, 0).is_some();
    let p = world.persons.get_mut(number).unwrap();
    if p.schedule.is_none() {
        return Ok(());
    }
    if actor {
        p.phase = 0;
    }
    let slot = p.schedule.as_mut().unwrap();
    if mode == 0 {
        p.end_time = 0;
        slot.cursor = crate::script::Cursor(Some(lycoris_formats::evd::ENTRY_OFFSET));
    }
    slot.triggers.fill(None);
    p.flags[3] |= 1;
    let mut steps = 0;
    while world.persons.get(number).unwrap().end_time <= now {
        crate::person::next_step(world, assets, interpreter, number)?;
        steps += 1;
        if steps > 65535 {
            return Err(io::Error::other(
                "native schedule traversal failed to reach current time",
            ));
        }
    }
    world.persons.get_mut(number).unwrap().flags[3] &= !1;
    world.run_person_map_membership(assets, interpreter, number, if mode == 1 { 1 } else { 3 })?;
    world.restart_person_actor(assets, interpreter, number)?;
    world.persons.get_mut(number).unwrap().current_time = now;
    Ok(())
}

pub(crate) fn run_person(
    world: &mut World,
    assets: &mut dyn EventAssets,
    interpreter: &mut Interpreter,
    number: u16,
) -> io::Result<()> {
    let mut now =
        (world.map.world_clock.counters[0] as u32) % crate::world::clock::DAY_TICKS as u32;
    let p = world.persons.get(number).unwrap();
    if p.schedule.is_none() {
        return Ok(());
    }
    let last = p.last_clock;
    let mut delta = now.wrapping_sub(last);
    if last == 0 || last == u32::MAX {
        restart(
            world,
            assets,
            interpreter,
            number,
            u8::from(last == u32::MAX),
            now,
        )?;
        if last == u32::MAX {
            delta = 0;
        }
    } else {
        let followed = if p.follow != 0 {
            world.persons.get(p.follow).map(|p| p.current_time)
        } else {
            None
        };
        let p = world.persons.get_mut(number).unwrap();
        if let Some(time) = followed {
            p.current_time = time;
        } else if p.flags[1] & 32 == 0 {
            p.current_time = p.current_time.wrapping_add(delta);
        }
    }
    now = now.max(1);
    world.persons.get_mut(number).unwrap().last_clock = now;
    let p = world.persons.get(number).unwrap();
    let mut advance = false;
    if p.phase >= 16 {
        let query = SlotQuery {
            character: number,
            variant: 0,
            mode: Some(p.flags[0] >> 4),
            script: if p.action_script < 0 {
                None
            } else {
                Some(p.action_script as u32)
            },
        };
        if search_script_slot(interpreter.slots(), query, -1).is_none() {
            let p = world.persons.get_mut(number).unwrap();
            if p.end_time != u32::MAX {
                if now >= p.end_time || p.flags[1] & 1 == 0 {
                    p.flags[3] = (p.flags[3] & !6) | 6;
                    advance = true;
                }
                p.current_time = p.end_time;
            }
            p.flags[0] &= !12;
            speed(world, number, 1.0);
        } else {
            let p = world.persons.get_mut(number).unwrap();
            if (p.flags[3] >> 1) & 3 == 3 {
                p.flags[3] &= !6;
            }
            let movement = world
                .actors
                .find(number as u32, 0)
                .and_then(|id| world.actors.get(id))
                .map(|a| (a.movement.index(), a.movement.progress_percentage()));
            if let Some((index, progress)) = movement {
                let p = world.persons.get_mut(number).unwrap();
                if p.reaction as i16 != index && index >= 0 {
                    if p.flags[0] >> 4 == 4 {
                        if p.follow == 0 {
                            let value = ((progress * 100.0) as i64).max(100);
                            let lo = p.percent_bounds[0] as i64;
                            let hi = p.percent_bounds[1] as i64;
                            let percent = lo + value * (hi - lo) / 10000;
                            p.current_time = p.start_time.wrapping_add(
                                (percent * p.end_time.wrapping_sub(p.start_time) as i64 / 10000)
                                    as u32,
                            );
                        }
                        p.flags[1] &= !6;
                    }
                }
                let changed = p.reaction as i16 != index && index >= 0;
                p.reaction = index as i8;
                if changed {
                    world.end_person_through(number);
                }
            }
            let p = world.persons.get_mut(number).unwrap();
            let lag = now.wrapping_sub(p.current_time) as i32;
            let mut catchup = true;
            if now >= p.end_time {
                if p.flags[1] & 8 != 0 {
                    let slots: Vec<_> = interpreter
                        .slots()
                        .iter()
                        .take(crate::interpreter::SLOT_COUNT)
                        .filter(|s| {
                            s.live() && s.defaults.character == number && s.defaults.variant == 0
                        })
                        .map(|s| s.index)
                        .collect();
                    for slot in slots {
                        interpreter.stop_script_slot(&mut WorldHost { world, assets }, slot)?;
                    }
                    let p = world.persons.get_mut(number).unwrap();
                    p.current_time = p.end_time;
                    advance = true;
                    catchup = false;
                } else if p.flags[1] & 1 != 0 {
                    world.note(lycoris_core::Severity::Warning,"session.person.schedule_deadline",format!("Native schedule error 20002: person {number} still has an action at its strict time boundary"),None);
                }
            } else if lag.unsigned_abs() <= 3600 {
                let p = world.persons.get_mut(number).unwrap();
                p.flags[1] &= !6;
                p.flags[0] &= !12;
                speed(world, number, 1.0);
                catchup = false;
            }
            if catchup {
                let p = world.persons.get_mut(number).unwrap();
                let factor;
                if p.flags[1] & 8 != 0 {
                    p.flags[0] &= !12;
                    factor = 1.0;
                } else {
                    let mut through = true;
                    if lag >= 54000 {
                        factor = 1.5;
                        p.flags[1] = (p.flags[1] & !6) | 2;
                    } else if lag >= 0 {
                        factor = 1.0 + 0.5 * lag as f32 / 54000.0;
                        if p.flags[1] & 6 == 0 {
                            if p.flags[1] & 1 == 0 {
                                through = false;
                            }
                        } else if lag <= 27000 {
                            p.flags[1] &= !6;
                        }
                    } else {
                        factor = if lag < -54000 {
                            0.8
                        } else {
                            1.0 + 0.2 * lag as f32 / 54000.0
                        };
                        through = false;
                    }
                    if through {
                        p.flags[0] = (p.flags[0] & !12) | 12;
                    } else {
                        p.flags[0] &= !12;
                        p.flags[1] &= !6;
                    }
                }
                speed(world, number, factor);
            }
        }
    } else if p.phase == 0 && p.end_time != u32::MAX {
        let p = world.persons.get_mut(number).unwrap();
        if (p.flags[3] >> 1) & 3 == 1 {
            p.flags[3] = (p.flags[3] & !6) | 4 | 8;
            advance = true;
        } else if p.current_time >= p.end_time {
            advance = p.flags[1] & 1 == 0 || now >= p.end_time;
            p.current_time = p.end_time;
        } else {
            let lag = now.wrapping_sub(p.current_time) as i32;
            if now >= p.end_time {
                if p.flags[1] & 9 != 0 {
                    p.current_time = p.end_time;
                    advance = true;
                } else {
                    p.flags[1] = (p.flags[1] & !6) | 2;
                }
            } else if lag > 54000 {
                p.flags[1] = (p.flags[1] & !6) | 2;
            } else if lag < -54000 {
                p.flags[1] = (p.flags[1] & !6) | 4;
            } else if lag.unsigned_abs() <= 3600 {
                p.flags[1] &= !6;
            }
            let adjustment = (p.flags[1] >> 1) & 3;
            if adjustment != 0 && p.flags[1] & 32 == 0 && delta != 0 {
                let half = delta >> 1;
                p.current_time = if adjustment == 2 {
                    p.current_time.wrapping_sub(half)
                } else {
                    p.current_time.wrapping_add(half)
                };
            }
            if (p.flags[3] >> 1) & 3 == 3 {
                p.flags[3] = (p.flags[3] & !6) | 4;
                if p.percent() < 100 {
                    p.current_time = p
                        .start_time
                        .wrapping_add(p.end_time.wrapping_sub(p.start_time) / 100);
                }
            }
        }
    }
    if advance {
        crate::person::next_step(world, assets, interpreter, number)?;
    }
    world.sync_person_record(number);
    Ok(())
}

/// Charge shared payloads once within a checkpoint; other checkpoints each
/// conservatively own their references under the existing history budget.
pub(crate) fn retained_assets_bytes(manager: &crate::person::PersonManager) -> usize {
    let mut seen = std::collections::BTreeSet::new();
    let mut total = 0usize;
    let mut account = |bytes: &std::sync::Arc<[u8]>| {
        if seen.insert(bytes.as_ptr() as usize) {
            total = total.saturating_add(bytes.len());
        }
    };
    if let Some(assets) = &manager.assets {
        for bytes in assets.selection.values().chain(assets.lists.values()) {
            account(bytes);
        }
    }
    for p in &manager.people {
        if let Some(bytes) = p.schedule.as_ref().and_then(|slot| slot.payload.as_ref()) {
            account(bytes);
        }
    }
    if let Some(assets) = &manager.assets {
        total = total.saturating_add(std::mem::size_of::<crate::person::ScheduleAssets>());
        total = total.saturating_add(
            (assets.selection.len() + assets.lists.len())
                * (std::mem::size_of::<std::sync::Arc<[u8]>>() + std::mem::size_of::<u32>()),
        );
    }
    total
}

pub(crate) fn release_private_schedule(
    world: &mut World,
    assets: &mut dyn EventAssets,
    interpreter: &mut Interpreter,
    number: u16,
) -> io::Result<()> {
    let p = world.persons.get_mut(number).unwrap();
    let executing = p.schedule_executing;
    if let Some(mut slot) = p.schedule.take() {
        p.schedule_executing = true;
        let result = interpreter.stop_external(&mut WorldHost { world, assets }, &mut slot);
        world.persons.get_mut(number).unwrap().schedule_executing = executing;
        result?;
    } else if executing {
        let index = interpreter
            .slots()
            .iter()
            .enumerate()
            .skip(crate::interpreter::SLOT_COUNT)
            .find(|(_, s)| s.mode() == 15 && s.defaults.character == number)
            .map(|(i, _)| i);
        if let Some(index) = index {
            interpreter.stop_script_slot(&mut WorldHost { world, assets }, index)?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/person_progress/tests.rs"]
mod tests;
