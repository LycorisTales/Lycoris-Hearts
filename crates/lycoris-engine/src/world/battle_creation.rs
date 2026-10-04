//! Native battle character creation, with immediate authored script ownership.
use super::*;
use crate::{
    combat::setup::{BattleOrder, OrderFlags},
    interpreter::Interpreter,
};

impl World {
    /// USA3C4DA0 uses the fresh tactics actor's attached RTA, preserving its
    /// per-instance volume mutation. A missing hierarchy skips the native
    /// RTA/node writes; it is not filled from a made-up collision radius.
    #[expect(
        clippy::too_many_arguments,
        reason = "USA3C4DA0 retains distinct leader, owner, pose, radius and tactics arguments."
    )]
    pub(crate) fn battle_make_shockwave_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        _leader: ActorId,
        owner: ActorId,
        position: [f32; 3],
        radius: f32,
        tactic: u32,
        subtype: i32,
    ) -> io::Result<Option<ActorId>> {
        let Some(actor) = self.battle_make_tactics_effect_with_scripts(
            assets,
            interpreter,
            owner,
            tactic,
            4237,
            subtype as u32,
        )?
        else {
            return Ok(None);
        };
        if let Some(character) = self.battle.character_mut(actor) {
            character.position = position;
        }
        if let Some(field) = self.actors.get_mut(actor) {
            field.set_local_position(placement::Vector3::new(
                position[0],
                position[1],
                position[2],
            ));
            field.run_display_matrix();
        }
        if self
            .actors
            .get(actor)
            .is_some_and(|actor| actor.data_attached)
        {
            let effective = self.battle_resize_shockwave_rta(assets, actor, radius)?;
            let scale = effective / 100.0;
            let mut name = [0; 16];
            name[..7].copy_from_slice(b"MoveBox");
            self.battle_set_visual_node_transform(
                assets,
                actor,
                &name,
                None,
                None,
                Some([scale; 3]),
            )?;
        }
        Ok(Some(actor))
    }

    /// USA395D50. `tactic` selects the APT tactics set, not an APC attack type.
    /// Nonzero subtype starts its action1/member2 script synchronously.
    pub(crate) fn battle_make_tactics_effect_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        owner: ActorId,
        tactic: u32,
        number: u32,
        subtype: u32,
    ) -> io::Result<Option<ActorId>> {
        let Some(team) = self.battle.character(owner).map(|character| character.team) else {
            return Ok(None);
        };
        if !self.battle.managers_present || number == 0 {
            return Ok(None);
        }
        if subtype != 0 && interpreter.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "native tactics effect action script requires the global interpreter",
            ));
        }
        let instance = self.actors.empty_variant(number, 1, 0xff)?;
        let id = match self.actors.create(
            number,
            instance,
            placement::character_file(number, self.build),
            self.tick,
        )? {
            CreateOutcome::Created(id) => {
                self.equipment_character_created(id)?;
                self.stats.actors_created = self.stats.actors_created.saturating_add(1);
                id
            }
            CreateOutcome::Existing(id) => id,
            CreateOutcome::InvalidNumber | CreateOutcome::Full => return Ok(None),
        };
        if subtype != 0 {
            let result = self.load_actor_action(assets, id, 1);
            if !matches!(result, Ok(true)) {
                self.battle_remove_visual_actor_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                )?;
                return result.map(|_| None);
            }
        }
        let order = BattleOrder {
            character: number,
            instance,
            stand: 0,
            placement_a: -2,
            placement_b: 0,
            placement_c: 0,
            flags: OrderFlags(u32::from(team & 15)),
        };
        match self.battle_make_character(assets, interpreter.as_deref_mut(), order, Some(id)) {
            Ok(Some(_)) => {}
            result => {
                self.battle_remove_visual_actor_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                )?;
                return result.map(|_| None);
            }
        };
        let result = (|| {
            let character = self.battle.character_mut(id).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "tactics effect lost its battle character",
                )
            })?;
            character.owner = Some(owner);
            character.effect = true;
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        "tactics effect has no admitted plugins",
                    )
                })?
                .attach_pending = true;
            if self.battle_activate_plugin(assets, interpreter.as_deref_mut(), id, 0x402, 1)? < 0
                || self.battle_activate_plugin(assets, interpreter.as_deref_mut(), id, 0x602, 0)?
                    < 0
            {
                return Ok(false);
            }
            self.battle_set_tactics_attack_parameter(id, tactic)?;
            self.battle_set_attack_parameter(id, 0)?;
            if subtype != 0 {
                let actor = self.actors.get(id).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        "tactics effect actor disappeared before script admission",
                    )
                })?;
                let start = PendingScriptStart {
                    mode: 2,
                    script: subtype,
                    character: actor.number as u16,
                    variant: (actor.packed & 255) as u16,
                };
                let interpreter = interpreter.as_deref_mut().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "native tactics effect action script requires the global interpreter",
                    )
                })?;
                let outcome = self.start_field_script(assets, interpreter, start)?;
                // Native SetScriptNumber can finish its header synchronously
                // and return -1. This caller deletes on that literal result.
                if outcome.slot.is_none() {
                    return Ok(false);
                }
            }
            Ok(true)
        })();
        match result {
            Ok(true) => Ok(Some(id)),
            Ok(false) => {
                self.battle_delete_character(assets, interpreter, id, false)?;
                Ok(None)
            }
            Err(error) => {
                self.battle_delete_character(assets, interpreter, id, false)?;
                Err(error)
            }
        }
    }
}
