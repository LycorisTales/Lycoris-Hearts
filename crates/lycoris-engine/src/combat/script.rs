//! Battle-shell script operation, USA `CRadiScript::Command_d0` 0x2dc9c0.
//!
//! D0 has header flags, not numbered subcommands. It wraps an existing field
//! character in a battle shell, or reconfigures that shell. Field creation,
//! positioning, animation, script chaining and battle-scene startup retain
//! their existing owners. In particular, D0 does not apply item effects to HP:
//! it makes a Param402 item shot whose later collision uses the damage owner.
//!
//! The public rules below come from USA instructions. Supplied PCSX2 combat
//! captures have a DEBUG executable and are observations only; DEBUG pointers
//! must be qualified separately before comparing those observations.

use super::setup::{BattleOrder, OrderFlags};
use crate::commands::DecodedCommand;
use std::io;

#[path = "script_aux.rs"]
pub mod auxiliary;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CharacterReference {
    pub character: u32,
    pub instance: u32,
}

impl CharacterReference {
    /// GetCharacterID reads only the low halfword and byte 2. Byte 3 is ignored.
    pub fn from_word(word: u32) -> Self {
        Self {
            character: word & 0xffff,
            instance: (word >> 16) & 0xff,
        }
    }

    pub fn from_defaults(defaults: (u16, u16)) -> Self {
        Self {
            character: u32::from(defaults.0),
            instance: u32::from(defaults.1),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AttackParameterChange {
    Absolute(u8),
    /// Add to the source's APC id, wrapping in a byte. Source id -1 means use
    /// this value directly. The resulting 0xff is a valid setter argument.
    Relative(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ItemShotTarget {
    /// Compare the using-item target with the shot's creator, not the shot.
    pub is_creator: bool,
    pub team: u8,
}

/// ParamForShot::SetAttackParamItemID, USA 0x3ad324..0x3ad3b4. Apply this to
/// the copied item attack set's target-filter byte. A null using-item target
/// retains the authored filter; D0's explicit target is assigned afterwards.
pub fn item_shot_target_filter(
    mut filter: u8,
    shot_team: u8,
    target: Option<ItemShotTarget>,
) -> u8 {
    let Some(target) = target else {
        return filter;
    };
    if target.is_creator && filter != 1 {
        filter = 0;
    }
    if matches!(filter, 3 | 4) {
        if shot_team & 0xf == target.team & 0xf && shot_team & 0xf != 0xf {
            4
        } else {
            3
        }
    } else {
        filter
    }
}

impl AttackParameterChange {
    pub fn resolve(self, source_id: i32) -> u8 {
        match self {
            Self::Absolute(value) => value,
            Self::Relative(value) if source_id != -1 => value.wrapping_add(source_id as u8),
            Self::Relative(value) => value,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct D0Command {
    /// Raw references; the world's existing character-abstraction resolver
    /// must resolve them at the call points in [`execute_d0`].
    pub subject: CharacterReference,
    pub creator: CharacterReference,
    pub target: Option<CharacterReference>,
    /// Control, Loader, Action, Param, Move, Collision, in native call order.
    /// Each present value is a full plugin id, e.g. byte 2 in group 4 => 0x402.
    pub plugins: [Option<u16>; 6],
    pub attack_parameter: Option<AttackParameterChange>,
    /// Payload byte 7, with 0xff mapped to native sentinel -2.
    pub attachment: i16,
    pub flags: Option<OrderFlags>,
    pub words_consumed: usize,
}

fn expect_d0(command: &DecodedCommand) -> io::Result<()> {
    if command.opcode == 0xd0 {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected battle shell command 0xd0",
        ))
    }
}

fn selector(
    command: &DecodedCommand,
    cursor: &mut usize,
    bit: u8,
    defaults: (u16, u16),
) -> io::Result<CharacterReference> {
    if command.argument & bit == 0 {
        return Ok(CharacterReference::from_defaults(defaults));
    }
    let result = CharacterReference::from_word(command.word(*cursor)?);
    *cursor += 1;
    Ok(result)
}

impl D0Command {
    pub fn decode(command: &DecodedCommand, defaults: (u16, u16)) -> io::Result<Self> {
        expect_d0(command)?;
        let mut cursor = 0;
        let subject = selector(command, &mut cursor, 1, defaults)?;
        let creator = selector(command, &mut cursor, 2, defaults)?;
        let target = if command.argument & 8 != 0 {
            let result = CharacterReference::from_word(command.word(cursor)?);
            cursor += 1;
            Some(result)
        } else {
            None
        };
        Self::payload(command, cursor, subject, creator, target)
    }

    fn payload(
        command: &DecodedCommand,
        cursor: usize,
        subject: CharacterReference,
        creator: CharacterReference,
        target: Option<CharacterReference>,
    ) -> io::Result<Self> {
        // Refuse a truncated payload before publishing shell/plugin changes.
        let mut bytes = [0u8; 8];
        bytes[..4].copy_from_slice(&command.word(cursor)?.to_le_bytes());
        bytes[4..].copy_from_slice(&command.word(cursor + 1)?.to_le_bytes());
        let flags = if command.argument & 0x10 != 0 {
            Some(OrderFlags(command.word(cursor + 2)?))
        } else {
            None
        };
        let plugins = std::array::from_fn(|group| {
            (bytes[group] != 0xff).then_some((((group + 1) as u16) << 8) | u16::from(bytes[group]))
        });
        Ok(Self {
            subject,
            creator,
            target,
            plugins,
            attack_parameter: (bytes[6] != 0xff).then_some(if command.argument & 4 != 0 {
                AttackParameterChange::Relative(bytes[6])
            } else {
                AttackParameterChange::Absolute(bytes[6])
            }),
            attachment: if bytes[7] == 0xff {
                -2
            } else {
                i16::from(bytes[7])
            },
            flags,
            words_consumed: cursor + 2 + usize::from(flags.is_some()),
        })
    }
}

/// Concrete calls/writes in the order prescribed by USA Command_d0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BattleScriptEffect<H> {
    SetCreator {
        character: H,
        creator: Option<H>,
    },
    ChangeLeader {
        character: H,
        leader: bool,
    },
    ChangeTeam {
        character: H,
        team: u8,
    },
    SetAttachment {
        character: H,
        attachment: i16,
    },
    ActivatePlugin {
        character: H,
        plugin: u16,
        mode: u32,
    },
    /// CBtlCharacter+0xae bit 1. Required even when activation is locked out.
    SetAttachPending {
        character: H,
    },
    AttachAttackParameters {
        character: H,
    },
    SetAttackParameterId {
        character: H,
        id: u8,
    },
    SetItemAttackParameter {
        character: H,
        item: u32,
        target: Option<H>,
    },
    /// Applied after the item APC is copied, so it does not replace the target
    /// used by ParamForShot::SetAttackParamItemID to adjust its target filter.
    SetTarget {
        character: H,
        target: H,
    },
    DeleteCharacter {
        character: H,
        /// Native delete's bool sets +0xae bit 7; false also deletes the field
        /// CCharacter in the battle-shell destructor (USA 0x390da0/0x38aa90).
        keep_field_character: bool,
    },
}

/// Adapter to the field, battle-character, plugin and action owners. There is
/// no default implementation that reports success for an unowned operation.
pub trait D0Owner {
    type FieldCharacter: Copy;
    type BattleCharacter: Copy;

    fn manager_present(&self) -> bool;
    fn resolve_character(
        &mut self,
        reference: CharacterReference,
    ) -> io::Result<CharacterReference>;
    fn field_character(
        &mut self,
        identity: CharacterReference,
    ) -> io::Result<Option<Self::FieldCharacter>>;
    fn battle_character(
        &mut self,
        field: Self::FieldCharacter,
    ) -> io::Result<Option<Self::BattleCharacter>>;
    fn modelling_type(&self, field: Self::FieldCharacter) -> io::Result<u8>;
    fn team(&self, character: Self::BattleCharacter) -> io::Result<u8>;
    /// Native MakeBtlCharacter(order, field). The zero order identity is
    /// overwritten from `field` by Initialize; preserve that behavior.
    fn create_character(
        &mut self,
        field: Self::FieldCharacter,
        order: BattleOrder,
    ) -> io::Result<Option<Self::BattleCharacter>>;
    fn plugin_activation_locked(&self, character: Self::BattleCharacter) -> io::Result<bool>;
    fn parameter_plugin_id(&self, character: Self::BattleCharacter) -> io::Result<u16>;
    fn attack_parameter_id(&self, character: Self::BattleCharacter) -> io::Result<i32>;
    fn using_item(&self, character: Self::BattleCharacter) -> io::Result<u32>;
    fn using_item_target(
        &self,
        character: Self::BattleCharacter,
    ) -> io::Result<Option<Self::BattleCharacter>>;
    /// Only ActivatePlugin's sign is inspected. Other native calls return
    /// values the command ignores; I/O/ownership failures still propagate.
    fn apply(&mut self, effect: BattleScriptEffect<Self::BattleCharacter>) -> io::Result<i32>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ReferenceRole {
    Subject,
    Creator,
    Target,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum D0Outcome<H> {
    NoManager,
    MissingField(ReferenceRole),
    CreationFailed,
    PluginFailed { character: H, plugin: u16 },
    Complete { character: H, created: bool },
}

impl<H> D0Outcome<H> {
    pub fn native_return(&self) -> i32 {
        match self {
            Self::NoManager | Self::Complete { .. } => 0,
            _ => -1,
        }
    }
}

fn activate<O: D0Owner>(
    owner: &mut O,
    character: O::BattleCharacter,
    plugin: u16,
    mode: u32,
) -> io::Result<bool> {
    if owner.plugin_activation_locked(character)? {
        return Ok(true);
    }
    if owner.apply(BattleScriptEffect::ActivatePlugin {
        character,
        plugin,
        mode,
    })? >= 0
    {
        return Ok(true);
    }
    owner.apply(BattleScriptEffect::DeleteCharacter {
        character,
        keep_field_character: false,
    })?;
    Ok(false)
}

/// Execute with the native manager/selector/field-miss guards. Abstraction
/// references are resolved at their own call points, including implicit
/// subject/creator defaults. A missing creator/target field fails; an existing
/// field without a battle counterpart is a valid null creator/target.
pub fn execute_d0<O: D0Owner>(
    command: &DecodedCommand,
    defaults: (u16, u16),
    owner: &mut O,
) -> io::Result<D0Outcome<O::BattleCharacter>> {
    expect_d0(command)?;
    if !owner.manager_present() {
        return Ok(D0Outcome::NoManager);
    }
    let mut cursor = 0;
    let subject = owner.resolve_character(selector(command, &mut cursor, 1, defaults)?)?;
    let Some(field) = owner.field_character(subject)? else {
        return Ok(D0Outcome::MissingField(ReferenceRole::Subject));
    };
    let creator_ref = owner.resolve_character(selector(command, &mut cursor, 2, defaults)?)?;
    let mut creator = if creator_ref.character == 0 {
        None
    } else {
        let Some(creator_field) = owner.field_character(creator_ref)? else {
            return Ok(D0Outcome::MissingField(ReferenceRole::Creator));
        };
        owner.battle_character(creator_field)?
    };
    let target_ref = if command.argument & 8 != 0 {
        let reference = CharacterReference::from_word(command.word(cursor)?);
        cursor += 1;
        Some(owner.resolve_character(reference)?)
    } else {
        None
    };
    let target = if let Some(reference) = target_ref.filter(|id| id.character != 0) {
        let Some(target_field) = owner.field_character(reference)? else {
            return Ok(D0Outcome::MissingField(ReferenceRole::Target));
        };
        owner.battle_character(target_field)?
    } else {
        None
    };
    let existing = owner.battle_character(field)?;
    let decoded = D0Command::payload(command, cursor, subject, creator_ref, target_ref)?;
    let created = existing.is_none();
    let character = if let Some(character) = existing {
        if let Some(flags) = decoded.flags {
            owner.apply(BattleScriptEffect::ChangeLeader {
                character,
                leader: flags.is_leader(),
            })?;
            owner.apply(BattleScriptEffect::ChangeTeam {
                character,
                team: flags.team(),
            })?;
        }
        owner.apply(BattleScriptEffect::SetAttachment {
            character,
            attachment: decoded.attachment,
        })?;
        // USA 0x2dccac clears the temporary creator. Existing +0xa8 stays put;
        // relative APC and item inheritance consequently use no creator here.
        creator = None;
        character
    } else {
        let mut flags = decoded.flags.unwrap_or_default();
        if let Some(creator) = creator {
            flags.0 = (flags.0 & !0xf) | u32::from(owner.team(creator)? & 0xf);
        }
        let order = BattleOrder {
            character: 0,
            instance: 0,
            stand: 0,
            placement_a: decoded.attachment,
            placement_b: 0,
            placement_c: owner.modelling_type(field)?,
            flags,
        };
        let Some(character) = owner.create_character(field, order)? else {
            return Ok(D0Outcome::CreationFailed);
        };
        owner.apply(BattleScriptEffect::SetCreator { character, creator })?;
        character
    };
    for plugin in decoded.plugins.into_iter().flatten() {
        if !activate(owner, character, plugin, 0)? {
            return Ok(D0Outcome::PluginFailed { character, plugin });
        }
        owner.apply(BattleScriptEffect::SetAttachPending { character })?;
    }
    owner.apply(BattleScriptEffect::AttachAttackParameters { character })?;
    if let Some(change) = decoded.attack_parameter {
        let source_id = match change {
            AttackParameterChange::Absolute(_) => -1,
            AttackParameterChange::Relative(_) => {
                owner.attack_parameter_id(creator.unwrap_or(character))?
            }
        };
        owner.apply(BattleScriptEffect::SetAttackParameterId {
            character,
            id: change.resolve(source_id),
        })?;
    }
    if let Some(creator) = creator
        && owner.parameter_plugin_id(character)? == 0x402
    {
        let item = owner.using_item(creator)?;
        if item != 0 {
            if !activate(owner, character, 0x402, 2)? {
                return Ok(D0Outcome::PluginFailed {
                    character,
                    plugin: 0x402,
                });
            }
            let target = owner.using_item_target(creator)?;
            owner.apply(BattleScriptEffect::SetItemAttackParameter {
                character,
                item,
                target,
            })?;
        }
    }
    if let Some(target) = target {
        owner.apply(BattleScriptEffect::SetTarget { character, target })?;
    }
    Ok(D0Outcome::Complete { character, created })
}
