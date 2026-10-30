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
        // Mode 1 is GameModeChangeProc_Field 2C42C0 outside battle and the
        // authored battle return inside it; both have World owners.
        0x0a if matches!(arg & 0x3f, 3 | 4 | 5) => Some(("FL02", "noncombat game-mode transition")),
        // Command0E owns its descriptor; nonzero callbacks are checked at dispatch.
        // Command_18 2CBA40 has no stateless finding: AddParty/ReleaseParty,
        // the current store and the active bits are owned by World::party_command.
        // Command_3a 2CE610's CFixObject captures run in world/fix_object.rs
        // (CCharaFixObjectManager::CharacterRun 284A40).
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
        // USA2D7B98 writes row r's y to CPersistence+FC+4r. Rows 9..12
        // reach +120..+12C (world/global_visual/persistence.rs); rows 13
        // and 14 reach +130/+134, past the 0x130-byte object (new at
        // 1F561C). The AA store precedes it.
        0x68 if arg & 2 != 0
            && command
                .operands
                .get(if arg & 1 != 0 { 2 } else { 0 })
                .is_some_and(|control| control >> 28 > 13) =>
        {
            Some(("CB10d", "CPersistence rows past the object"))
        }
        // Character/default-name sources are not bound to spatial state. The
        // special character file-SE banks -2/-3 use a native nonspatial path.
        0x75 if arg >> 6 == 1 && !matches!(((word0 >> 16) & 0x1f) as i32, 29 | 30) => {
            Some(("MA02", "resident character positional SE"))
        }
        0x75 if arg >> 6 == 2 && (arg >> 1) & 3 == 2 => {
            Some(("MA02", "default-name background positional SE"))
        }
        // 0x79's character, map-object and camera listeners are captured
        // like CRadiSound+70 (USA Command79 2D8A40, CRadiSound::Run 2DDEF0).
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
            // USA2D7FB0 forwards flags/duration to the concrete BattleIn
            // owner. Native display dimensions are admitted by main-loop
            // source proof; an unqualified provider keeps the catalogue gap.
            return None;
        }
        // Preset F reads gpFade slot0's endpoint (USA2D7E28) through
        // ScriptHost::fade_end_color, so no current-colour form is refused.
    }
    if command.opcode == 0x41 && !world.persons.initialized {
        return None;
    }
    // These catalogue rows describe candidate effects. Their native admission
    // depends on state this boundary cannot prove; defer until that owner can
    // distinguish a successful write from an early return.
    if command.opcode == 0x1f {
        return None;
    }
    if command.opcode == 0x0a {
        let mode = command.argument & 0x3f;
        if matches!(mode, 1 | 3..=5) {
            // Camp and Reset1 have concrete stateful owners. Mode1 runs
            // GameModeChangeProc_Field 2C42C0 from the field or the battle.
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
    if command.opcode == 0x57 {
        return None; // Camera owner validates decoded manager selections.
    }
    if command.opcode == 0x7a {
        return None; // Stack owner validates its reached source and state.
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
        // 0x0a mode 0 is not a no-op: ChangeGameMode 2C2E88 clears flag 0.
        0x0d => command.argument & 7 >= 4,
        // Command_18 2CBA84 returns on a resolved zero: 9963..9969 and
        // >=9972 resolve to 0 (2C7A80). A literal 305..9899 is refused by
        // ReleaseParty 277274, AddParty 2773DC and the current store 2CBAE8;
        // only the active-bit loop 2CBB00 writes. Zero inherits the default.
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
