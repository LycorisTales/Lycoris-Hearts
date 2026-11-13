//! Existing field-script references adapted to the native battle command owner.
use super::*;
use crate::combat::{script::*, setup::BattleOrder};

#[path = "battle_script_aux.rs"]
mod auxiliary;

struct ScriptBattleOwner<'a> {
    world: &'a mut World,
    assets: &'a mut dyn EventAssets,
    defaults: crate::defaults::ScriptDefaults,
    locals: crate::event_values::ScriptValues,
    random: Option<&'a mut crate::rng::EngineRandom>,
    interpreter: Option<&'a mut crate::interpreter::Interpreter>,
}

impl World {
    pub(super) fn battle_script_command(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &DecodedCommand,
        values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<bool> {
        if command.opcode != 0xd0 {
            return Ok(false);
        }
        let (defaults, locals) = if let Some(values) = values.as_ref() {
            let (defaults, locals) = values.character_context();
            (defaults.clone(), locals.clone())
        } else {
            (
                crate::defaults::ScriptDefaults {
                    status: 0,
                    character: self.slot_defaults.0,
                    variant: self.slot_defaults.1,
                    object_name: [0; 16],
                },
                crate::event_values::ScriptValues {
                    local: [0; 10],
                    mode: 0,
                },
            )
        };
        let random = values.map(|values| values.shared_random());
        let pair = self.slot_defaults;
        execute_d0(
            command,
            pair,
            &mut ScriptBattleOwner {
                world: self,
                assets,
                defaults,
                locals,
                random,
                interpreter: None,
            },
        )?;
        self.executed();
        Ok(true)
    }

    /// D0 can synchronously detach global scripts while replacing a plugin or
    /// deleting a character. Execute before borrowing the calling script data.
    pub(super) fn battle_script_command_with_interpreter(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &DecodedCommand,
        origin: RequestOrigin,
        interpreter: &mut crate::interpreter::Interpreter,
    ) -> io::Result<()> {
        let (defaults, locals) = interpreter
            .slot(origin.slot)
            .map(|slot| (slot.defaults.clone(), slot.values.clone()))
            .ok_or_else(|| io::Error::other("battle D0 caller has no live script slot"))?;
        let pair = (defaults.character, defaults.variant);
        let mut owner = ScriptBattleOwner {
            world: self,
            assets,
            defaults,
            locals,
            random: None,
            interpreter: Some(interpreter),
        };
        if command.opcode == 0xd0 {
            execute_d0(command, pair, &mut owner)?;
        } else {
            owner.execute_auxiliary(command, origin.slot)?;
        }
        self.executed();
        Ok(())
    }
}

impl D0Owner for ScriptBattleOwner<'_> {
    type FieldCharacter = ActorId;
    type BattleCharacter = ActorId;

    fn manager_present(&self) -> bool {
        self.world.battle.managers_present
    }
    fn resolve_character(
        &mut self,
        reference: CharacterReference,
    ) -> io::Result<CharacterReference> {
        let (character, instance) = crate::abstraction::character(
            reference.character,
            reference.instance,
            &self.defaults,
            &self.locals,
            |number| self.world.resolve_inventory_character(number),
            |number| {
                let pair = match number {
                    9950..=9952 => self.world.equipment_reference(
                        number,
                        (self.defaults.character, self.defaults.variant),
                    )?,
                    9970..=9971 => self
                        .world
                        .person_attachment_reference(number, self.defaults.character)
                        .ok_or_else(|| {
                            io::Error::other("battle script attachment reference is unavailable")
                        })?,
                    _ => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "invalid battle external character reference",
                        ));
                    }
                };
                Ok((u32::from(pair.0), u32::from(pair.1)))
            },
        )?;
        Ok(CharacterReference {
            character,
            instance,
        })
    }
    fn field_character(&mut self, identity: CharacterReference) -> io::Result<Option<ActorId>> {
        Ok(self
            .world
            .actors
            .find(identity.character, identity.instance))
    }
    fn battle_character(&mut self, field: ActorId) -> io::Result<Option<ActorId>> {
        Ok(self
            .world
            .battle
            .character(field)
            .map(|character| character.actor))
    }
    fn modelling_type(&self, field: ActorId) -> io::Result<u8> {
        self.world
            .actors
            .get(field)
            .map(|actor| actor.modelling_selector.unwrap_or(0))
            .ok_or_else(|| io::Error::other("battle field actor no longer exists"))
    }
    fn team(&self, character: ActorId) -> io::Result<u8> {
        Ok(self.character(character)?.team)
    }
    fn create_character(
        &mut self,
        field: ActorId,
        order: BattleOrder,
    ) -> io::Result<Option<ActorId>> {
        self.world.battle_make_character(
            self.assets,
            self.interpreter.as_deref_mut(),
            order,
            Some(field),
        )
    }
    fn plugin_activation_locked(&self, character: ActorId) -> io::Result<bool> {
        Ok(self.plugin(character)?.activation_locked)
    }
    fn parameter_plugin_id(&self, character: ActorId) -> io::Result<u16> {
        Ok(self.plugin(character)?.ids[3])
    }
    fn attack_parameter_id(&self, character: ActorId) -> io::Result<i32> {
        Ok(self.plugin(character)?.attack_parameter)
    }
    fn using_item(&self, character: ActorId) -> io::Result<u32> {
        Ok(self.character(character)?.action.using_item_number())
    }
    fn using_item_target(&self, character: ActorId) -> io::Result<Option<ActorId>> {
        Ok(self.character(character)?.action.using_item_target())
    }
    fn apply(&mut self, effect: BattleScriptEffect<ActorId>) -> io::Result<i32> {
        use BattleScriptEffect as E;
        match effect {
            E::SetCreator { character, creator } => self.character_mut(character)?.owner = creator,
            E::ChangeLeader { character, leader } => {
                self.world.battle_change_leader_with_scripts(
                    self.assets,
                    self.interpreter.as_deref_mut(),
                    character,
                    leader,
                )?;
            }
            E::ChangeTeam { character, team } => self.character_mut(character)?.team = team,
            E::SetAttachment {
                character,
                attachment,
            } => self.plugin_mut(character)?.attachment = attachment,
            E::ActivatePlugin {
                character,
                plugin,
                mode,
            } => {
                return self.world.battle_activate_plugin(
                    self.assets,
                    self.interpreter.as_deref_mut(),
                    character,
                    plugin,
                    mode,
                );
            }
            E::SetAttachPending { character } => self.plugin_mut(character)?.attach_pending = true,
            E::AttachAttackParameters { character } => {
                let flags = self
                    .interpreter
                    .as_deref()
                    .map(|interpreter| &interpreter.flags);
                self.world
                    .battle_attach_attack_parameters_with_flags(character, flags)?;
            }
            E::SetAttackParameterId { character, id } => {
                self.world.battle_set_attack_parameter(character, id)?
            }
            E::SetItemAttackParameter {
                character,
                item,
                target,
            } => self
                .world
                .battle_set_item_attack_parameter(character, item, target)?,
            E::SetTarget { character, target } => {
                self.character_mut(character)?.target = Some(target)
            }
            E::DeleteCharacter {
                character,
                keep_field_character,
            } => {
                if let Some(interpreter) = self.interpreter.as_deref_mut() {
                    self.world.battle_delete_character(
                        self.assets,
                        Some(interpreter),
                        character,
                        keep_field_character,
                    )?;
                } else {
                    self.world.battle_delete_character_with_random(
                        self.assets,
                        None,
                        character,
                        keep_field_character,
                        self.random.as_deref_mut(),
                    )?;
                }
            }
        }
        Ok(0)
    }
}

impl ScriptBattleOwner<'_> {
    fn character(&self, id: ActorId) -> io::Result<&crate::combat::character::BattleCharacter> {
        self.world
            .battle
            .character(id)
            .ok_or_else(|| io::Error::other("battle script character no longer exists"))
    }
    fn character_mut(
        &mut self,
        id: ActorId,
    ) -> io::Result<&mut crate::combat::character::BattleCharacter> {
        self.world
            .battle
            .character_mut(id)
            .ok_or_else(|| io::Error::other("battle script character no longer exists"))
    }
    fn plugin(&self, id: ActorId) -> io::Result<&super::battle_actors::BattlePlugins> {
        self.world
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| io::Error::other("battle script plugins no longer exist"))
    }
    fn plugin_mut(&mut self, id: ActorId) -> io::Result<&mut super::battle_actors::BattlePlugins> {
        self.world
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| io::Error::other("battle script plugins no longer exist"))
    }
}
