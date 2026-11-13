//! Command forms whose effect in the game is confirmed but whose production consumer
//! does not apply it. This is deliberately a form predicate, not a substitute
//! for guards that need slot, world, asset, or wait state.

use crate::commands::DecodedCommand;

/// Return the gap code and affected form before an unsupported command can be
/// counted as applied. `None` means only that this stateless catalogue has no
/// entry; it is not a claim of completeness.
pub fn command_gap(command: &DecodedCommand) -> Option<(&'static str, &'static str)> {
    let arg = command.argument;
    let word0 = command.operands.first().copied().unwrap_or(0);
    match command.opcode {
        // Mode 1 is the field mode change outside battle and the authored
        // battle return inside it; both have World owners.
        0x0a if matches!(arg & 0x3f, 3 | 4 | 5) => Some(("FL02", "noncombat game-mode transition")),
        // Command 0x0E owns its descriptor; nonzero callbacks are checked at dispatch.
        // Command 0x18 has no stateless entry: adding and releasing party
        // members, the current store and the active bits are owned by
        // World::party_command. Command 0x3A's fixed-object captures run in
        // world/fix_object.rs, driven by the character update.
        // Named plays (inline or default object) run per renderer object on
        // the map display owner; the unnamed path owns only the colour rate.
        0x4d => {
            let [b0, b1, b2, _] = word0.to_le_bytes();
            let selected = b0 & 0x42 != 0 || b1 & 0x48 != 0 || b2 & 0x02 != 0;
            let word1 = command.operands.get(1).copied().unwrap_or(0);
            // The stop arm (named or not) stops by kind on every object.
            let stop = arg & 0x10 == 0 && (word1 as i32) < 0;
            if !selected || stop {
                None
            } else if b1 & 0x40 != 0 {
                Some(("CB05", "background palette-morph rate"))
            } else {
                None
            }
        }
        0x67 if arg >> 4 == 2 => Some(("CB06", "battle-in fade")),
        // Row r's y goes to the persistence object's row table. Rows 9..12
        // reach its last fields (world/global_visual/persistence.rs); rows 13
        // and 14 land past the 0x130-byte object. The AA store precedes it.
        0x68 if arg & 2 != 0
            && command
                .operands
                .get(if arg & 1 != 0 { 2 } else { 0 })
                .is_some_and(|control| control >> 28 > 13) =>
        {
            Some(("CB10d", "persistence rows past the object"))
        }
        // Character/default-name sources are not bound to spatial state. The
        // special character file-SE banks -2/-3 use a nonspatial path.
        0x75 if arg >> 6 == 1 && !matches!(((word0 >> 16) & 0x1f) as i32, 29 | 30) => {
            Some(("MA02", "resident character positional SE"))
        }
        0x75 if arg >> 6 == 2 && (arg >> 1) & 3 == 2 => {
            Some(("MA02", "default-name background positional SE"))
        }
        // 0x79's character, map-object and camera listeners are captured
        // like the sound owner's own listener.
        0x7a => Some(("MA03", "SE push/pop stack")),
        _ => None,
    }
}

pub fn command_gap_in_world(
    command: &DecodedCommand,
    world: &crate::world::World,
    defaults: (u16, u16),
) -> Option<(&'static str, &'static str)> {
    if command.opcode == 0x67 {
        let _ = command.operands.first()?;
        if command.argument >> 4 == 2 && world.global_visual.native_dimensions().is_some() {
            // The command forwards flags/duration to the battle-in owner.
            // Display dimensions are admitted by main-loop source
            // proof; an unqualified provider keeps the catalogue gap.
            return None;
        }
        // Preset F reads fade slot 0's endpoint through
        // ScriptHost::fade_end_color, so no current-colour form is refused.
    }
    if command.opcode == 0x41 && !world.persons.initialized {
        return None;
    }
    // These catalogue rows describe candidate effects. Their admission
    // depends on state this boundary cannot prove; defer until that owner can
    // distinguish a successful write from an early return.
    if command.opcode == 0x1f {
        return None;
    }
    if command.opcode == 0x0a {
        let mode = command.argument & 0x3f;
        if matches!(mode, 1 | 3..=5) {
            // Camp and the mode-1 reset have concrete stateful owners. Mode 1
            // runs the field mode change from the field or the battle.
            // Those consumers qualify the application/background and take
            // their own rejection paths; a catalogue warning cannot preempt them.
            return None;
        }
        if world.map.transition.is_some() {
            return None;
        }
    }
    if command.opcode == 0x4c {
        return None; // The 4C owner checks raw-pointer admission and selected actual consumers.
    }
    if command.opcode == 0x57 {
        return None; // Camera owner validates decoded manager selections.
    }
    if command.opcode == 0x7a {
        return None; // Stack owner validates its reached source and state.
    }
    let actor_form = match command.opcode {
        0x24 => command_gap(command),
        0x2a => None, // Ordered Move/Connect/Fall owners check their actual dependencies.
        // Command 0x2A/4,/7 and 0xA0/1,/4,/5 have ordered consumers. Their
        // actual Move/Collision/parent/flag/query dependencies are checked
        // there, including private animation script callers. A stateless
        // actor-present guard must not preempt their early returns.
        _ => return command_gap(command),
    }?;
    let (number, variant) = if command.opcode == 0xa0 || command.argument & 1 == 0 {
        (u32::from(defaults.0), u32::from(defaults.1))
    } else {
        let selector = *command.operands.first()?;
        (selector & 0xffff, (selector >> 16) & 0xff)
    };
    // With no script caller values, local, party, external and variant-byte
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

/// Forms proved to return through no-op paths in the game. This is for coverage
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
        // 0x0a mode 0 is not a no-op: the mode change clears flag 0.
        0x0d => command.argument & 7 >= 4,
        // Command 0x18 returns on a resolved zero: 9963..9969 and >=9972
        // resolve to 0. A literal 305..9899 is refused by the party release,
        // the party add and the current store; only the active-bit loop
        // writes. Zero inherits the default.
        0x18 => command.operands.first().is_some_and(|word| {
            let number = word & 0xffff;
            matches!(number, 9963..=9969)
                || number >= 9972
                || ((305..9900).contains(&number) && command.argument & 3 != 3)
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
