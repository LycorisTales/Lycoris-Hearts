//! Command forms whose native effect is confirmed but whose production consumer
//! does not apply it. This is deliberately a form predicate, not a substitute
//! for guards that need slot, world, asset, or wait state.

use crate::commands::DecodedCommand;

/// Return the audit finding and affected form before an unsupported command
/// can be counted as applied. `None` means only that this stateless catalogue
/// has no finding; it is not a claim of native completeness.
pub fn command_gap(command: &DecodedCommand) -> Option<(&'static str, &'static str)> {
    let arg = command.argument;
    let word0 = command.operands.first().copied().unwrap_or(0);
    match command.opcode {
        0x0a if matches!(arg & 0x3f, 1 | 3 | 4 | 5) => {
            Some(("FL02", "noncombat game-mode transition"))
        }
        // Command0E owns its descriptor; nonzero callbacks are checked at dispatch.
        0x18 if word0 & 0xffff != 0 && (arg & 3 != 2 || word0 & 0xffff < 305) => {
            Some(("FL07", "script party/current-character mutation"))
        }
        // Background animation (45/46/4B) owns inline and default names;
        // the default-name visibility form is not forwarded.
        0x47 if (arg >> 6) & 3 == 2 => Some(("CB04", "default-name background visibility")),
        // Flag 1 is a native no-store form. Only 2/4/8 have confirmed writes.
        0x4c if word0 & 0x0e != 0 => Some(("CB10c", "background/application field store")),
        // Named plays (inline or default object) run per renderer object on
        // the map display owner; the unnamed path owns only the colour rate.
        0x4d => {
            let [b0, b1, b2, _] = word0.to_le_bytes();
            let selected = b0 & 0x42 != 0 || b1 & 0x48 != 0 || b2 & 0x02 != 0;
            let named = matches!((arg >> 1) & 3, 1 | 2);
            let word1 = command.operands.get(1).copied().unwrap_or(0);
            let stop = (word1 as i32) < 0;
            if !selected {
                None
            } else if arg & 0x10 != 0 {
                Some(("CB05", "event-value background rate"))
            } else if named && stop {
                Some(("CB05", "named background auto-rate stop"))
            } else if named && b1 & 0x40 != 0 {
                Some(("CB05", "named background palette-morph rate"))
            } else if !named && (b0 & 0x40 != 0 || b1 & 0x48 != 0 || b2 & 0x02 != 0) {
                Some(("CB05", "background non-color auto-rate element"))
            } else {
                None
            }
        }
        0x67 if arg >> 4 == 2 => Some(("CB06", "battle-in fade")),
        0x68 if arg & 2 != 0
            && !crate::world::global_visual::command_persistence_is_noop(command) =>
        {
            Some(("CB10d", "CPersistence render owner"))
        }
        0x68 if arg & 1 != 0 => Some((
            "CB10d",
            "native AA video admission and retained display history",
        )),
        0x6a if arg >> 4 <= 4 && command.operands.len() >= 4 => {
            let parameter = (word0 >> 16) as u16;
            let last = command.operands[3];
            if parameter & 0x1000 != 0
                || parameter & 0x2000 != 0
                || parameter & 0xc000 != 0x4000
                || last >> 16 != 0
            {
                Some((
                    "CB08",
                    "script-sprite Hermite/reverse/completion/repeat move",
                ))
            } else {
                None
            }
        }
        // Character/default-name sources are not bound to spatial state. The
        // special character file-SE banks -2/-3 use a native nonspatial path.
        0x75 if arg >> 6 == 1 && !matches!(((word0 >> 16) & 0x1f) as i32, 29 | 30) => {
            Some(("MA02", "resident character positional SE"))
        }
        0x75 if arg >> 6 == 2 && (arg >> 1) & 3 == 2 => {
            Some(("MA02", "default-name background positional SE"))
        }
        0x79 if !matches!(arg & 7, 0 | 4 | 5) => {
            Some(("MA02", "unowned positional-audio listener"))
        }
        0x7a => Some(("MA03", "SE push/pop stack")),
        0x80..=0x83 => Some(("MA01", "pad vibration sequence/motor")),
        _ => None,
    }
}

pub fn command_gap_in_world(
    command: &DecodedCommand,
    world: &crate::world::World,
    defaults: (u16, u16),
) -> Option<(&'static str, &'static str)> {
    if command.opcode == 0x67 {
        let first = command.operands.first().copied()?;
        if command.argument >> 4 == 2
            && world.build == lycoris_core::GameBuild::Usa
            && world.global_visual.native_dimensions().is_some()
        {
            // USA2D7FB0 forwards flags/duration to the concrete BattleIn
            // owner. Native display dimensions are admitted by main-loop
            // source proof; an unqualified provider keeps the catalogue gap.
            return None;
        }
        if command.argument >> 4 == 0
            && first & 0x0004_0000 == 0
            && first >> 28 == 15
            && world
                .fade
                .get(0)
                .is_some_and(|fade| fade.target_color() & 0x00ff_ffff != 0)
        {
            return Some(("CB01", "current-color fade preset after nonblack endpoint"));
        }
    }
    if command.opcode == 0x41 && !world.persons.initialized {
        return None;
    }
    // These catalogue rows describe candidate effects. Their native admission
    // depends on state this boundary cannot prove; defer until that owner can
    // distinguish a successful write from an early return.
    if matches!(command.opcode, 0x1f | 0x18) {
        return None;
    }
    if command.opcode == 0x0a {
        let mode = command.argument & 0x3f;
        if matches!(mode, 3..=5) || (mode == 1 && world.battle.active()) {
            // Camp and Reset1 have concrete stateful owners. Battle's
            // authored Mode1 request owns its FieldProc return as well.
            // Those consumers qualify the application/background and take
            // native rejection paths; a catalogue warning cannot preempt them.
            return None;
        }
        if world.map.transition.is_some() {
            return None;
        }
    }
    if command.opcode == 0x4c {
        return None; // The 4C owner checks raw-pointer admission and selected actual consumers.
    }
    if command.opcode == 0x68
        && command.argument & 1 == 0
        && (command.argument & 2 == 0
            || crate::world::global_visual::command_persistence_is_noop(command)
            || (world.build == lycoris_core::GameBuild::Usa
                && world
                    .global_visual
                    .persistence_command_is_qualified(command)))
    {
        return None; // No AA write; CPP selectors require their separate owner.
    }
    if command.opcode == 0x68
        && command.argument & 1 != 0
        && (command.argument & 2 == 0
            || crate::world::global_visual::command_persistence_is_noop(command)
            || world
                .global_visual
                .persistence_command_is_qualified(command))
        && world.build == lycoris_core::GameBuild::Usa
        && world.global_visual.source_qualified_aa()
        && command.operands.len() >= 2
        && world.global_visual.config.is_some_and(|config| {
            crate::world::global_visual::CopyPlan::compile(config, command.operands[0], 1, 0)
                .is_ok()
        })
    {
        // The source-qualified compiler is consumed either by progressive
        // host AA or the explicitly opted-in native S/H reference owner.
        // Coefficient/configuration domains and CPP controls remain validated.
        return None;
    }
    if command.opcode == 0x6a {
        return None; // Script-sprite owner validates slot, mode and quantization.
    }
    if command.opcode == 0x57 {
        return None; // Camera owner validates decoded manager selections.
    }
    if matches!(command.opcode, 0x7a | 0x80..=0x83) {
        return None; // Stack/sequence owners validate their reached source and state.
    }
    let actor_form = match command.opcode {
        0x24 => command_gap(command),
        0x2a => None, // Ordered Move/Connect/Fall owners check their actual dependencies.
        // Command2A/4,/7 and A0/1,/4,/5 have ordered consumers. Their
        // actual Move/Collision/parent/flag/query dependencies are checked
        // there, including private animation SCR_DATA callers. A stateless
        // actor-present guard must not preempt their native early returns.
        _ => return command_gap(command),
    }?;
    let (number, variant) = if command.opcode == 0xa0 || command.argument & 1 == 0 {
        (u32::from(defaults.0), u32::from(defaults.1))
    } else {
        let selector = *command.operands.first()?;
        (selector & 0xffff, (selector >> 16) & 0xff)
    };
    // With no SCR_DATA caller values, local, party, external and variant-byte
    // abstractions cannot be resolved here. Number zero may inherit a caller
    // default different from World::slot_defaults.
    let (number, variant) = match number {
        1..=9899 if variant < 200 => (number, variant),
        9900 if variant < 200 => (u32::from(world.policy.current_character), variant),
        _ => return None,
    };
    let actor = world.actors.get(world.actors.find(number, variant)?)?;
    if command.opcode == 0x2a {
        let mode = (command.argument >> 4) & 0x0f;
        if matches!(mode, 2 | 3 | 5 | 6) && actor.movement.state() != 0 {
            return None;
        }
        if mode == 8 {
            let cursor = usize::from(command.argument & 1 != 0);
            if f32::from_bits(*command.operands.get(cursor)?) == 0.0 {
                return None;
            }
        }
    }
    Some(actor_form)
}

/// Forms proved to return through native no-op paths. This is for coverage
/// reporting; it does not certify any other command as implemented.
pub fn known_native_noop(command: &DecodedCommand) -> bool {
    use crate::commands::table::CommandRoute;
    if matches!(
        command.info().route,
        CommandRoute::NativeNoOp | CommandRoute::NativeDefaultNoOp
    ) {
        return true;
    }
    match command.opcode {
        0x0a => command.argument & 0x3f == 0,
        0x0d => command.argument & 7 >= 4,
        0x18 => command.operands.first().is_some_and(|word| {
            word & 0xffff == 0 || (command.argument & 3 == 2 && word & 0xffff >= 305)
        }),
        0x1e => command.argument & 1 != 0 && command.argument >> 4 >= 8,
        0x4c => command
            .operands
            .first()
            .is_some_and(|word| word & 0x0e == 0),
        0x68 => {
            command.argument & 1 == 0
                && (command.argument & 2 == 0
                    || crate::world::global_visual::command_persistence_is_noop(command))
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "../tests/unit/accuracy_guards/tests.rs"]
mod tests;
