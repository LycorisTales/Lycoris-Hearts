use super::{EventAssets, World, stand_routes};
use crate::{
    actors::{ActorId, ActorStore, CreateOutcome},
    commands::{
        DecodedCommand,
        actor_semantics::{
            self, ActorRef, ActorView, BackgroundView, Call, DecodedArgs, Effect, FieldValue,
            FieldWrite, ModellingSelector, NodeName, PositionRequest, Target, WorldMutation,
            WorldView,
        },
        request::RequestOrigin,
    },
    complement::SwitchRequest,
    head_look::{HeadLookCommand, HeadLookRequest, LookTarget},
    movement::{self, MovePauseOutcome, MoveStartSource},
    placement::{self, Attachment, PositionSource, Vector3},
};
use lycoris_core::Severity;
use std::io;

const BACKGROUND_NO_SCENE: u16 = 0x2000;

impl World {
    fn refresh_actor_view(&mut self) {
        self.actor_view.clear();
        for actor in self.actors.iter() {
            let mut flags_0a = 0u8;
            flags_0a |= u8::from(actor.render.no_render);
            flags_0a |= u8::from(actor.render.differential_motion) << 1;
            flags_0a |= u8::from(actor.render.hierarchy_transform) << 2;
            flags_0a |= u8::from(actor.floor.landscape_follow) << 3;
            flags_0a |= u8::from(actor.attachment.is_some()) << 4;
            flags_0a |= u8::from(actor.render.clip_out) << 5;
            self.actor_view.push(ActorView {
                index: actor.id.index,
                number: actor.number,
                packed: actor.packed,
                flags_0a,
                handler: actor.data_attached,
                parent: actor.attachment.is_some(),
                parent_node: matches!(actor.attachment, Some(Attachment::CharacterBone { .. })),
                anim: true,
                move_class: actor.fall.is_some(),
                rotate_class: true,
                option_class: actor.option_present,
                collision_class: actor.collision_present,
                display_record: actor.clip_out_list.is_some(),

                auto_rate_record: true,
                animation_speed_record: true,
                collision_override: actor.collision_override,
            });
        }
    }

    /// Decode through the same live actor view and caller abstractions for
    /// ordinary execution and synchronous interpreter-owned cleanup.
    pub(super) fn decode_actor_mutation(
        &mut self,
        command: &DecodedCommand,
        script_context: Option<(
            &crate::defaults::ScriptDefaults,
            &crate::event_values::ScriptValues,
        )>,
    ) -> Result<WorldMutation, actor_semantics::Unimplemented> {
        self.decode_actor_mutation_with_duration(command, script_context, None)
    }

    fn decode_actor_mutation_with_duration(
        &mut self,
        command: &DecodedCommand,
        script_context: Option<(
            &crate::defaults::ScriptDefaults,
            &crate::event_values::ScriptValues,
        )>,
        indirect_duration: Option<i32>,
    ) -> Result<WorldMutation, actor_semantics::Unimplemented> {
        self.refresh_actor_view();
        let defaults = self.slot_defaults;
        // `gpBackGround+0x06` / `+0x0C`: a session with no attached map data is
        // exactly the `0x2000` "no scene" state every background arm bails on.
        let background = match self.map.data_map() {
            Some(_) => BackgroundView {
                kind: 0,
                scene: true,
            },
            None => BackgroundView {
                kind: BACKGROUND_NO_SCENE,
                scene: false,
            },
        };

        let armour = self
            .session_seed
            .as_ref()
            .map_or(Some(self.policy.default_armour_modeling_type), |_| None);
        // Retain every common-character case already owned by the seeded
        // world, including party ordering 9907..9911.
        let mut abstraction = Vec::new();
        if self.session_seed.is_some() {
            for code in 9901..=9911 {
                abstraction.push(actor_semantics::AbstractionEntry {
                    code,
                    number: self.resolve_inventory_character(code).unwrap_or(code),
                    variant: 0,
                });
            }
        }
        let equipment_defaults =
            script_context.map_or(defaults, |(caller, _)| (caller.character, caller.variant));
        for code in 9950..=9952 {
            if let Ok((number, variant)) = self.equipment_reference(code, equipment_defaults) {
                abstraction.push(actor_semantics::AbstractionEntry {
                    code,
                    number: u32::from(number),
                    variant: u32::from(variant),
                });
            }
            // A failed lookup leaves no owned row. WorldView::resolve now
            // returns an error if and only if a decoded operand uses it.
        }
        for code in 9970..=9971 {
            if let Some((number, variant)) = self.person_attachment_reference(code, defaults.0) {
                abstraction.push(actor_semantics::AbstractionEntry {
                    code,
                    number: u32::from(number),
                    variant: u32::from(variant),
                });
            }
        }
        {
            let args = DecodedArgs {
                opcode: command.opcode,
                argument: command.argument,
                operand_count: command.operand_count,
                operands: &command.operands,
                default_character: defaults.0,
                default_variant: defaults.1,

                object_name: script_context.and_then(|(defaults, _)| {
                    (defaults.status & 0x80 != 0).then_some(defaults.object_name)
                }),
            };
            let view = WorldView {
                actors: &self.actor_view,
                background,
                // Use the originating SCR_DATA for every operand, including
                // secondary targets. Command20's return17 may have just been
                // copied into local1000; 9953 must select that exact actor
                // for attach, placement, animation, and its later wait.
                abstraction: &abstraction,
                script_characters: script_context,

                current_character: self.policy.current_character,
                armour_type: armour,
                persons: self.persons.initialized.then_some(&self.persons),
                battle: self.application.task_readiness(4) == 4,
            };
            if command.opcode == 0x32 && indirect_duration.is_some() {
                actor_semantics::command_32_with_duration(&args, &view, indirect_duration)
            } else {
                actor_semantics::execute(&args, &view)
            }
        }
    }

    pub(super) fn actor_semantics_command_with_values(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        command: &DecodedCommand,
        mut script_values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        let mut outcome = self.decode_actor_mutation(
            command,
            script_values
                .as_ref()
                .map(|values| values.character_context()),
        );
        if command.opcode == 0x32
            && command.argument & 0x10 != 0
            && outcome
                .as_ref()
                .is_ok_and(|mutation| mutation.target.is_some())
        {
            let Some(values) = script_values.as_deref_mut() else {
                let mut fault = crate::accuracy::UnsupportedBehavior::new(
                    "AM20",
                    "indirect AutoRate duration requires the originating script values",
                    self.tick,
                );
                fault.opcode = Some(command.opcode);
                fault.offset = Some(command.offset);
                fault.slot = Some(origin.slot);
                fault.script = Some(origin.script);
                return Err(fault.into_error());
            };
            let cursor = usize::from(command.argument & 1 != 0);
            let duration = values.get((command.word(cursor + 1)? & 0xffff) as i32)? as i32;
            outcome = self.decode_actor_mutation_with_duration(
                command,
                Some(values.character_context()),
                Some(duration),
            );
        }
        let mutation = match outcome {
            Ok(mutation) => mutation,
            Err(unimplemented) => {
                if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                    let mut fault = crate::accuracy::UnsupportedBehavior::new(
                        "IN01",
                        unimplemented.to_string(),
                        self.tick,
                    );
                    fault.opcode = Some(command.opcode);
                    fault.offset = Some(command.offset);
                    return Err(fault.into_error());
                }
                let row = crate::commands::table::info(command.opcode);
                self.note_once_dynamic(
                    format!(
                        "session.actor.handler_unimplemented:{:#04x}",
                        command.opcode
                    ),
                    "session.actor.handler_unimplemented",
                    format!(
                        "{unimplemented} — {} carries no transcribed arm, so the command is \
                         recorded and not applied",
                        row.name
                    ),
                    Some(command.opcode),
                );
                self.diagnosed();
                return Ok(());
            }
        };
        self.validate_actor_mutation(assets, origin, command, &mutation, script_values.as_deref())?;
        match self.apply_mutation(assets, origin, command.opcode, mutation, script_values) {
            Err(error) => {
                if let Some(fault) = error
                    .get_ref()
                    .and_then(|value| value.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
                {
                    let mut fault = fault.clone();
                    fault.opcode.get_or_insert(command.opcode);
                    fault.offset.get_or_insert(command.offset);
                    fault.slot.get_or_insert(origin.slot);
                    fault.script.get_or_insert(origin.script);
                    Err(fault.into_error())
                } else {
                    Err(error)
                }
            }
            ok => ok,
        }
    }

    pub(super) fn validate_actor_mutation(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        command: &DecodedCommand,
        mutation: &WorldMutation,
        script_values: Option<&crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        // Resolve native early returns before any earlier effect commits.
        if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
            // Command33/34 test the resolved Option pointer before their
            // operands. Command2D's Option arm (control bit 0x200) tests it
            // after its frames-0 index3 write (USA2D16C0..2D16E0) and before
            // the timed index3 write (2D1F30..2D1F60). Unanswered RCAD facts
            // cannot prove either native null branch, including for actors
            // hidden or halted before the later Option stage. A retained
            // nonnull row, known absence, and the Rotate arm need no such
            // source admission.
            let checks_option = matches!(command.opcode, 0x33 | 0x34)
                || (command.opcode == 0x2d
                    && command
                        .operands
                        .get(usize::from(command.argument & 1))
                        .is_some_and(|control| control & 0x200 != 0));
            if checks_option
                && mutation
                    .target
                    .and_then(|actor| self.resolve_ref(actor, None))
                    .and_then(|id| self.actors.get(id))
                    .is_some_and(|actor| !actor.option_present && !actor.option_qualified)
            {
                let mut fault = crate::accuracy::UnsupportedBehavior::new(
                    "AM02",
                    "resolved native Option presence requires RCAD SettingCharacter facts",
                    self.tick,
                );
                fault.opcode = Some(command.opcode);
                fault.offset = Some(command.offset);
                fault.slot = Some(origin.slot);
                fault.script = Some(origin.script);
                return Err(fault.into_error());
            }
            let mut gap: Option<(&str, &str)> = None;
            if gap.is_none() {
                for effect in &mutation.effects {
                    let Effect::Call(call) = effect else { continue };
                    gap = match call {
                        Call::MovePointBuffer { actor, request, .. }
                            if self.resolve_ref(*actor, None).is_some()
                                && request.points.iter().any(|point| {
                                    point.stand_code
                                        && self.route_stand_unowned(
                                            u32::from(point.x as u16),
                                            script_values.as_deref(),
                                        )
                                }) =>
                        {
                            Some(("AM03", "unowned stand-route abstraction source"))
                        }
                        Call::Animation { actor, copies, .. }
                            if (copies.object_name || copies.event_floats || copies.slot_quads)
                                && script_values.is_none()
                                && self.resolve_ref(*actor, None).is_some() =>
                        {
                            Some((
                                "AM06",
                                "direct animation context requires caller script state",
                            ))
                        }
                        Call::SetPersistenceAll { actor, .. }
                            if self
                                .resolve_ref(*actor, None)
                                .and_then(|id| self.actors.get(id))
                                .is_some_and(|actor| actor.data_attached) =>
                        {
                            Some(("AM17", "attached actor node persistence (all)"))
                        }
                        Call::SetPersistenceWithChild { actor, name, .. } => {
                            let model = self
                                .resolve_ref(*actor, None)
                                .and_then(|id| self.actors.get(id))
                                .and_then(|actor| actor.data_attached.then_some(actor))
                                .and_then(|actor| {
                                    actor.file.map(|file| (file.disk, actor.modelling_selector))
                                });
                            if let Some((disk, selector)) = model {
                                if let Some(tree) = assets.actor_node_tree(disk, selector)? {
                                    let (names, _, _, _) = tree.as_ref();
                                    let needle = node_bytes(name);
                                    let named = needle
                                        .iter()
                                        .position(|byte| *byte == 0)
                                        .unwrap_or(needle.len());
                                    let exists = if named == 0 {
                                        !names.is_empty()
                                    } else {
                                        names
                                            .iter()
                                            .any(|candidate| candidate[..named] == needle[..named])
                                    };
                                    exists.then_some((
                                        "AM17",
                                        "resolved actor node persistence subtree",
                                    ))
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        }
                        Call::SetCharacterAttribute { actor, index, .. }
                            if *index != 2
                                && *index != 3
                                && self.resolve_ref(*actor, None).is_some() =>
                        {
                            Some(("AM17", "unowned character attribute setter"))
                        }
                        _ => None,
                    };
                    if gap.is_some() {
                        break;
                    }
                }
            }
            if let Some((finding, form)) = gap {
                let mut fault = crate::accuracy::UnsupportedBehavior::new(finding, form, self.tick);
                fault.opcode = Some(command.opcode);
                fault.offset = Some(command.offset);
                fault.slot = Some(origin.slot);
                fault.script = Some(origin.script);
                return Err(fault.into_error());
            }
        }
        // The interpreter's stream view (`flow::stream_words`) can hold more
        // words than the header declares; compare with the declared count.
        if mutation.words_consumed != usize::from(command.operand_count) {
            self.note_once_dynamic(
                format!("session.actor.operand_count:{:#04x}", command.opcode),
                "session.actor.operand_count",
                format!(
                    "opcode {:#04x} argument {:#04x}: the transcription consumes {} operand words and the header carries {}. `step process` advances by the header's own count, so the mutation is applied and the difference is recorded.",
                    command.opcode,
                    command.argument,
                    mutation.words_consumed,
                    command.operand_count
                ),
                Some(command.opcode),
            );
        }
        Ok(())
    }

    pub(super) fn apply_actor_mutation_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        command: &DecodedCommand,
        mutation: WorldMutation,
        interpreter: &mut crate::interpreter::Interpreter,
    ) -> io::Result<()> {
        interpreter.with_script_value_access(origin.slot, |values| {
            self.validate_actor_mutation(assets, origin, command, &mutation, values.as_deref())
        })?;
        self.apply_mutation_with_scripts(assets, origin, command.opcode, mutation, interpreter)
            .map_err(|error| {
                if let Some(fault) = error
                    .get_ref()
                    .and_then(|value| value.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
                {
                    let mut fault = fault.clone();
                    fault.opcode.get_or_insert(command.opcode);
                    fault.offset.get_or_insert(command.offset);
                    fault.slot.get_or_insert(origin.slot);
                    fault.script.get_or_insert(origin.script);
                    fault.into_error()
                } else {
                    error
                }
            })
    }

    pub fn hero_loading(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        if !self.policy.hero_loaded_at_entry {
            return Ok(());
        }
        let number = u32::from(self.policy.current_character);
        if number == 0 {
            return Ok(());
        }

        let seeded = self.session_seed.as_ref().and_then(|seed| {
            seed.state
                .people
                .get(number)
                .map(|person| person.armor_model())
        });
        let selector = match seeded {
            Some(value) => value,
            None => {
                let value = self.policy.default_armour_modeling_type;
                self.note(
                    Severity::Info,
                    "session.actor.hero_armour_unseeded",
                    format!(
                        "hero loading reads the hero's modelling selector from character data+0x77, which lives in [gpCharaManager+0x54]'s 880-byte records; this session holds no person manager, so PlaybackPolicy::default_armour_modeling_type = {value} stands in. A --profile session reads the record instead"
                    ),
                    Some(0x20),
                );
                value
            }
        };
        let state = {
            let live = self.actors.iter().find(|actor| actor.number == number);
            actor_semantics::HeroState {
                live: live.map(|actor| ActorRef {
                    index: actor.id.index,
                    number: actor.number,
                    variant: actor.packed & 0xFF,
                }),
                handler: live.is_some_and(|actor| actor.data_attached),

                // Radi+0x175 bit 0, Command20's reload request (USA2D4320).
                reload_model: self.application.flags_175 & 1 != 0,
                slot_zero_kind: live
                    .and_then(|actor| actor.animation_slot(0))
                    .map(|set| set >> crate::animation_driver::ANIM_KIND_SHIFT),
            }
        };
        // step1_01 3830B0..3830D4: every pass-0 HeroLoading clears bit 0.
        self.application.flags_175 &= !1;
        let mutation = actor_semantics::hero_loading(state, number, selector);
        let origin = RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 0,
            script: 0,
        };
        if assets.character_file_source_owned() {
            let mut created = None;
            for effect in mutation.effects {
                match effect {
                    Effect::Call(call) => {
                        if matches!(call, Call::AttachData { .. })
                            && self.actors.iter().any(|actor| {
                                actor.number == number
                                    && actor
                                        .shared_model_load
                                        .is_some_and(|mask| mask & 0x3ff != 0)
                            })
                        {
                            return Ok(());
                        }
                        self.apply_call(assets, origin, 0x20, call, &mut created, None)?;
                    }
                    Effect::Write(write) => {
                        self.apply_write(write, created, None);
                    }
                    _ => {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "unowned HeroLoading mutation effect",
                        ));
                    }
                }
            }
        } else {
            self.apply_mutation(assets, origin, 0x20, mutation, None)?;
        }
        let package = self
            .actors
            .iter()
            .find(|actor| actor.number == number)
            .map(|actor| {
                (
                    actor.file.map(|file| file.disk.0),
                    actor.modelling_selector,
                    actor.animation_slot(0),
                )
            });
        self.note(
            Severity::Info,
            "session.entry.hero_loaded",
            format!(
                "hero loading is reproduced before tick 1 for character {number}, the current character [cfg+0x830]: created, modelling selector {selector} loaded, animation slot 0 = kind 1 | selector ( / load modeling data's second parameter 1), attached and character+0x0A bits 1 and 2 set. Resulting (disk, selector, slot 0): {package:?}. On the console step0 did this at boot and step3 states 2 and 3 redo it at every map change, so no event script ever creates the hero"
            ),
            Some(0x20),
        );
        Ok(())
    }

    /// Shared Command2B owner. Interpreter-aware callers run native private
    /// cleanup at each main-stop edge; direct probes retain their explicit path.
    pub(super) fn precreate_animation_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        slot: u8,
        mode: u8,
    ) -> io::Result<bool> {
        // Native slot>=8 returns -1 (2A5440), then mode equality
        // returns before data/stop work (2A5474).
        if slot >= 8 {
            return Ok(false);
        }
        let entry = self.actors.get(id).expect("resolved actor");
        let table_owned = entry.animation.precreated_sources[usize::from(slot)].is_some();
        let current_mode = entry.animation.precreated_sources[usize::from(slot)]
            .as_ref()
            .map_or(0, |table| u32::from(table.mode()));
        if u32::from(mode) == current_mode {
            return Ok(true);
        }
        // 28E3E0..28E3F0 takes the slot's Kods pointer before either stop.
        let table_source = entry.animation.precreated_sources[usize::from(slot)]
            .as_ref()
            .map(|table| table.source().clone());
        let cached_sub = table_owned
            && entry
                .animation
                .sub
                .running()
                .is_some_and(|block| block.slot == slot);
        if table_owned && (mode == 0 || mode >= 3) {
            let main = entry.anim.running().is_some_and(|block| block.slot == slot);
            if main {
                if let Some(interpreter) = interpreter.as_deref_mut() {
                    crate::animation_script::stop_current(self, assets, interpreter, id)?;
                } else {
                    if self.actors.get(id).is_some_and(|actor| {
                        actor.anim.data_attached()
                            && actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE
                                == 0
                            && actor.animation.script.requires_stop_interpreter()
                    }) {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "animation precreation requires the private-script interpreter",
                        ));
                    }
                    self.animation.stop_animation(&mut self.actors, id);
                }
                if self.actors.get(id).is_none() {
                    return Ok(false);
                }
            }

            // 28E420..28E444 re-reads the sub after Main's stop, so a sub the
            // stop callback started is stopped too. StopSubAnimation
            // (28DB90..28DC2C) DeleteThis-es +0x304 unconditionally, and in
            // mode 1/2 GetSafController (28C9B0..28C9CC, 28CA00..28CA1C) gave
            // it this slot's own table row: the row is freed while the table
            // still names it (PrecreatedRowState::Deleted).
            let sub = self
                .actors
                .get(id)
                .unwrap()
                .animation
                .sub
                .running()
                .filter(|block| block.slot == slot);
            let mut freed_row = None;
            if let Some(block) = sub {
                self.animation.stop_sub_animation(&mut self.actors, id);
                if self.actors.get(id).and_then(|entry| {
                    entry
                        .animation
                        .precreated_row_state(slot, block.index as usize)
                }) == Some(crate::animation_precreate::PrecreatedRowState::Deleted)
                {
                    freed_row = Some(block.index);
                }
            }
            if mode == 0 {
                // 28E480..28E4AC DeleteThis-es every nonnull row through its
                // vtable +0x10. ~CSafController leaves CDeleteElement's vtable
                // in the row just freed (22BF5C); nothing allocates before the
                // loop, and the memory manager's free (12BDD0) rewrites only
                // block headers. That slot is the zero word heading CElement's
                // vtable (14E7F0): a jump to address 0 at 28E49C.
                // A row freed by an earlier stop may since have been reused;
                // that memory is unknowable, so the table is dropped below.
                if let Some(index) = freed_row {
                    return Err(crate::accuracy::UnsupportedBehavior::new(
                        "AM05",
                        format!(
                            "mode0 precreation deletes cached slot {slot} row {index}, which StopSubAnimation just freed: DeleteThis calls CDeleteElement's vtable +0x10, a jump to address 0 (28E49C)"
                        ),
                        self.tick,
                    )
                    .into_error());
                }
                if self.actors.get(id).is_some_and(|entry| {
                    entry.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE != 0
                        && entry.anim.running().is_some_and(|block| block.slot == slot)
                }) {
                    return Err(crate::accuracy::UnsupportedBehavior::new("AM05",
                        format!("callback-active Main row in cached slot {slot} would be deleted by mode0"),
                        self.tick).into_error());
                }
                self.actors
                    .get_mut(id)
                    .unwrap()
                    .animation
                    .precreated_sources[usize::from(slot)] = None;
            }
            // Mode 3 and above return after the stops (28E4D8..28E4DC): the
            // table keeps its mode and any row freed above, which later
            // readers meet as a Deleted row (RowAcquisition::Dangling).
            return Ok(true);
        }
        // PrecreateAnimationCtrl 28E3CC..28E3D8 returns -1 before any stop when
        // the slot holds no data, and Command_2b ignores it (2D2494). A set
        // whose file is still loading has none until AttachData (28EA58).
        if self.actors.get(id).is_none_or(|entry| {
            entry.animation_slot(slot).is_none()
                || (!table_owned && entry.animation.loaded_sources[usize::from(slot)].is_none())
        }) {
            return Ok(false);
        }
        // Mode 1 <-> 2 and 0 -> 2 stop matching playback before creating or
        // deleting controller components (USA28E540..28E6F8). The whole
        // selected model and row table are staged by construct_precreated_mode2.
        if mode == 2 || (mode == 1 && table_owned) {
            let main = self
                .actors
                .get(id)
                .is_some_and(|entry| entry.anim.running().is_some_and(|block| block.slot == slot));
            if main {
                if let Some(interpreter) = interpreter.as_deref_mut() {
                    crate::animation_script::stop_current(self, assets, interpreter, id)?;
                } else {
                    if self.actors.get(id).is_some_and(|actor| {
                        actor.anim.data_attached()
                            && actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE
                                == 0
                            && actor.animation.script.requires_stop_interpreter()
                    }) {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "animation precreation requires the private-script interpreter",
                        ));
                    }
                    self.animation.stop_animation(&mut self.actors, id);
                }
                if self.actors.get(id).is_none() {
                    return Ok(false);
                }
            }
            let sub = self.actors.get(id).and_then(|entry| {
                entry
                    .animation
                    .sub
                    .running()
                    .filter(|block| block.slot == slot)
            });
            // StopSubAnimation frees a cached sub's own table row (28DB90),
            // which the table still names; the mode change below meets it
            // as a deleted row.
            if let Some(block) = sub {
                self.animation.stop_sub_animation(&mut self.actors, id);
                if let Some(table) = self.actors.get_mut(id).and_then(|entry| {
                    entry.animation.precreated_sources[usize::from(slot)].as_mut()
                }) {
                    table.delete_cached_sub(block.index as usize)?;
                }
            }
            if mode == 1 {
                if let Some(table) = self.actors.get_mut(id).and_then(|entry| {
                    entry.animation.precreated_sources[usize::from(slot)].as_mut()
                }) {
                    table.downgrade_to_mode1()?;
                    if let Some(entry) = self.actors.get_mut(id)
                        && entry.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE != 0
                        && entry.anim.running().is_some_and(|block| block.slot == slot)
                    {
                        crate::animation_driver::AnimationDriver::clear_cached_main_bindings(
                            &mut entry.animation,
                        )?;
                    }
                    return Ok(true);
                }
            } else {
                return self.construct_precreated_mode2(assets, id, slot);
            }
        }

        if !table_owned
            && (mode == 1 || mode >= 3)
            && let Some(source) = self
                .actors
                .get(id)
                .and_then(|actor| actor.animation.loaded_sources[usize::from(slot)].clone())
        {
            let entry = self.actors.get(id).unwrap();
            let main = entry.anim.running().is_some_and(|block| block.slot == slot);
            if main {
                if let Some(interpreter) = interpreter.as_deref_mut() {
                    crate::animation_script::stop_current(self, assets, interpreter, id)?;
                } else {
                    if self.actors.get(id).is_some_and(|actor| {
                        actor.anim.data_attached()
                            && actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE
                                == 0
                            && actor.animation.script.requires_stop_interpreter()
                    }) {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "animation precreation requires the private-script interpreter",
                        ));
                    }
                    self.animation.stop_animation(&mut self.actors, id);
                }
                if self.actors.get(id).is_none() {
                    return Ok(false);
                }
            }
            let entry = self.actors.get(id).unwrap();
            let sub = entry
                .animation
                .sub
                .running()
                .is_some_and(|block| block.slot == slot);
            if sub {
                self.animation.stop_sub_animation(&mut self.actors, id);
            }
            // Native mode validation precedes the handler check;
            // absent handler still stops playback before refusing.
            if mode >= 3 {
                return Ok(true);
            }
            if !self.actors.get(id).unwrap().anim.data_attached() {
                return Ok(false);
            }
            // Native re-reads the current table mode after the stop callback.
            if self.actors.get(id).unwrap().animation.precreated_sources[usize::from(slot)]
                .is_none()
            {
                let table = crate::animation_precreate::PrecreatedSourceTable::new(source)?;
                self.actors
                    .get_mut(id)
                    .unwrap()
                    .animation
                    .precreated_sources[usize::from(slot)] = Some(table);
            }
            return Ok(true);
        }

        // Only a mode 2 -> 1 whose stop callback dropped the table gets here.
        if mode == 1
            && let Some(source) = table_source
            && let Some(rebuilt) = self.precreate_dropped_table(id, slot, source)?
        {
            return Ok(rebuilt);
        }

        // What is left: the callback replaced or detached the slot's data,
        // and 28E448..28E450 goes on reading the pointer taken before it.
        if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
            let mut fault = crate::accuracy::UnsupportedBehavior::new(
                "AM05",
                format!(
                    "Command2B slot {slot} precreation mode {mode}: a stop callback replaced the slot's data, which retail keeps reading through its earlier pointer"
                ),
                self.tick,
            );
            fault.opcode = Some(0x2b);
            return Err(fault.into_error());
        }
        let loaded = self
            .actors
            .get(id)
            .is_some_and(|actor| actor.animation.loaded_sources[usize::from(slot)].is_some());
        self.note_once(
            "session.actor.precreate_animation_unowned",
            format!(
                "Command2B slot {slot} mode {mode} (table {table_owned}, cached sub {cached_sub}, \
                 loaded source {loaded}): a stop callback replaced the slot's data, which retail \
                 keeps reading through its earlier pointer; Preview leaves this transition \
                 unapplied"
            ),
            Some(0x2b),
        );
        Ok(false)
    }

    /// PrecreateAnimationCtrl 28E4F8 reads slot+0x0C again after both stops.
    /// A stop callback that ran a mode 0 on this slot (28E4C8..28E4D4) left
    /// it 0, so 28E500..28E5F0 allocates a fresh row table and one controller
    /// per row from the Kods pointer taken at 28E3E0..28E3F0. Command_2b's
    /// mode 1 carries no 0x80 bit (2D2490), so the rows stay bare
    /// (28E630..28E634) and 28E710 stores mode 1. `source` is that earlier
    /// pointer; None when the slot no longer holds the same data.
    fn precreate_dropped_table(
        &mut self,
        id: ActorId,
        slot: u8,
        source: std::sync::Arc<[u8]>,
    ) -> io::Result<Option<bool>> {
        let Some(entry) = self.actors.get_mut(id) else {
            return Ok(None);
        };
        if entry.animation.precreated_sources[usize::from(slot)].is_some()
            || !entry.animation.loaded_sources[usize::from(slot)]
                .as_ref()
                .is_some_and(|loaded| std::sync::Arc::ptr_eq(loaded, &source))
        {
            return Ok(None);
        }
        // 28E4E4..28E4F0: no handler returns -1 before the table.
        if !entry.anim.data_attached() {
            return Ok(Some(false));
        }
        let table = crate::animation_precreate::PrecreatedSourceTable::new(source)?;
        entry.animation.precreated_sources[usize::from(slot)] = Some(table);
        Ok(Some(true))
    }

    /// Command_a0's battle arms for a caller with no session interpreter. A
    /// session script takes the same arms through
    /// `battle_motion_script_command_with_interpreter`.
    fn apply_battle_motion(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        request: actor_semantics::BattleMotion,
        battle_flag: Option<bool>,
    ) -> io::Result<bool> {
        use actor_semantics::BattleMotion;
        // Every arm first tests GetConfigEventFlag(0xDC) == 1 (2DA0E0..2DA0F8,
        // 2DA480..2DA498, 2DA500..2DA518); a caller with no flag store has
        // none set. SieveByChrCls 3B6D48..3B6DA4 then finds no battle
        // character for an actor outside the battle, and the arm ends.
        if battle_flag != Some(true) || self.battle.character(id).is_none() {
            return Ok(false);
        }
        // The base Action's virtuals are empty; Standard 0x301 owns the state.
        let standard = self
            .battle
            .plugins
            .get(&id)
            .is_some_and(|plugin| plugin.ids[2] == 0x301);
        match request {
            BattleMotion::AttackParameter { value: 0xFF } => {
                // 2DA250..2DA274 clears the collision attribute's top ten
                // bits. 2DA278..2DA310 then calls SetDamageInvincibleDisable
                // 39E9E0 on every other battle character: SieveByBtlChr
                // 3B9300..3B9310 runs with the invert byte 2DA2A0..2DA2B4 set.
                if let Some(field) = self
                    .actors
                    .get_mut(id)
                    .filter(|field| field.collision_present)
                {
                    field.floor.attribute &= !0xffc0_0000;
                }
                let recipients = self
                    .battle
                    .characters
                    .iter()
                    .map(|character| character.actor)
                    .filter(|recipient| *recipient != id)
                    .collect::<Vec<_>>();
                for recipient in recipients {
                    self.battle_damage_invincibility_disable(recipient, id)?;
                }
            }
            BattleMotion::AttackParameter { value } => {
                // 2DA164..2DA1E4: SetAttackParamID, then the record's reach
                // (+0x0C). Record +0x23 bit 2 adds GetWeaponSizeExtent and
                // floors the sum at zero.
                self.battle_set_attack_parameter(id, value)?;
                let attack = self.battle_current_attack(id)?;
                let mut radius = attack.reach;
                if attack.damage.flags & 4 != 0 {
                    radius += self
                        .battle
                        .parameters
                        .get(&id)
                        .map_or(0.0, |parameters| parameters.weapon_reach);
                    if radius < 0.0 {
                        radius = 0.0;
                    }
                }
                // 2DA1E8..2DA1FC: SetCollisionSize(reach, record +0x10).
                self.battle_set_collision_size(assets, id, radius, attack.attack_angle)?;
                // 2DA200..2DA22C: the top ten bits become record +0x21 >> 2.
                if let Some(field) = self
                    .actors
                    .get_mut(id)
                    .filter(|field| field.collision_present)
                {
                    field.floor.attribute = (field.floor.attribute & !0xffc0_0000)
                        | ((u32::from(attack.collision_attribute) >> 2) << 22);
                }
                // 2DA230..2DA240: SetComboAccept 39EB60 sets Action+0x6E.
                if standard && let Some(character) = self.battle.character_mut(id) {
                    character.action.combo_accept = true;
                }
            }
            BattleMotion::StatusInvincible { set } => {
                // SetStsInvincible 39EA00..39EA18 writes bit 0 of Action+0x2C0.
                if standard && let Some(character) = self.battle.character_mut(id) {
                    character.action.status_invincibility =
                        (character.action.status_invincibility & !1) | u8::from(set);
                }
            }
            BattleMotion::MagicCountdownStart => {
                // MagicChargeCountDownStart 39ED50..39ED60: Action+0x2D2 at 3
                // becomes 4.
                if standard
                    && let Some(character) = self.battle.character_mut(id)
                    && character.action.charge_state == 3
                {
                    character.action.charge_state = 4;
                }
            }
        }
        Ok(true)
    }

    /// Apply one ordered [`WorldMutation`], stopping at the first
    /// [`Effect::Fail`].
    pub(super) fn apply_mutation(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        opcode: u8,
        mutation: WorldMutation,
        mut script_values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        let mut created: Option<ActorId> = None;
        let mut executed = false;
        let mut call_failed = false;
        for request in mutation.requests() {
            if let crate::commands::actor_requests::ActorRequest::LifeController(request) = request
                && let Some(id) = self.resolve_ref(request.actor, None)
            {
                self.equipment_fades
                    .life
                    .ensure(id)?
                    .replace_script(request);
                executed = true;
            }
            // Command_3a 2CE610's CFixObject (world/fix_object.rs).
            if let crate::commands::actor_requests::ActorRequest::Capture(setup) = request
                && let Some(id) = self.resolve_ref(setup.actor, None)
                && self.fix_object_command(assets, id, setup)?
            {
                executed = true;
            }
        }

        for effect in mutation.effects {
            match effect {
                Effect::Write(write) => {
                    if self.apply_write(write, created, script_values.as_deref_mut()) {
                        executed = true;
                    }
                }
                Effect::Call(call) => {
                    // SC20 returns immediately after a refused data-centre
                    // load; already admitted owners remain retained.
                    let stop_on_refusal = opcode == 0x20
                        && matches!(
                            &call,
                            Call::DataCentre {
                                priority: actor_semantics::DataCentrePriority::Load(_)
                                    | actor_semantics::DataCentrePriority::LoadLowest,
                                ..
                            }
                        );
                    if self.apply_call(
                        assets,
                        origin,
                        opcode,
                        call,
                        &mut created,
                        script_values.as_deref_mut(),
                    )? {
                        executed = true;
                        call_failed = false;
                    } else if stop_on_refusal {
                        break;
                    } else {
                        call_failed = true;
                    }
                }
                Effect::ReturnOnFailure => {
                    if call_failed {
                        break;
                    }
                }
                Effect::Unimplemented(value) => {
                    // Command35's and Command_3a's typed requests above now
                    // own these callees.
                    if matches!(value.opcode, 0x35 | 0x3a) {
                        continue;
                    }
                    self.note_once_dynamic(
                        format!(
                            "session.actor.arm_unimplemented:{}:{}",
                            value.opcode, value.mode
                        ),
                        "session.actor.arm_unimplemented",
                        format!(
                            "{value}; the arms before it ran and the arms after it did not \
                             (actor-commands.md §4: apply in order)"
                        ),
                        Some(value.opcode),
                    );
                }
                Effect::Fail(fail) => {
                    self.note_once_dynamic(
                        format!("session.actor.engine_error:{opcode}:{}:{}", fail.line, fail.code),
                        "session.actor.engine_error",
                        format!(
                            "opcode {opcode:#04x} raised error {:#x} at handler step {} and returned -1",
                            fail.code, fail.line
                        ),
                        Some(opcode),
                    );
                    self.diagnosed();
                    return Ok(());
                }
            }
        }
        if executed {
            self.executed();
        } else {
            self.diagnosed();
        }
        Ok(())
    }

    pub(super) fn apply_mutation_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        opcode: u8,
        mutation: WorldMutation,
        interpreter: &mut crate::interpreter::Interpreter,
    ) -> io::Result<()> {
        let mut created: Option<ActorId> = None;
        let mut executed = false;
        let mut call_failed = false;
        for request in mutation.requests() {
            if let crate::commands::actor_requests::ActorRequest::LifeController(request) = request
                && let Some(id) = self.resolve_ref(request.actor, None)
            {
                self.equipment_fades
                    .life
                    .ensure(id)?
                    .replace_script(request);
                executed = true;
            }
            // Command_3a 2CE610's CFixObject (world/fix_object.rs).
            if let crate::commands::actor_requests::ActorRequest::Capture(setup) = request
                && let Some(id) = self.resolve_ref(setup.actor, None)
                && self.fix_object_command(assets, id, setup)?
            {
                executed = true;
            }
        }

        for effect in mutation.effects {
            match effect {
                Effect::Write(write) => {
                    if interpreter.with_script_value_access(origin.slot, |values| {
                        self.apply_write(write, created, values)
                    }) {
                        executed = true;
                    }
                }
                Effect::Call(call) => {
                    let stop_on_refusal = opcode == 0x20
                        && matches!(
                            &call,
                            Call::DataCentre {
                                priority: actor_semantics::DataCentrePriority::Load(_)
                                    | actor_semantics::DataCentrePriority::LoadLowest,
                                ..
                            }
                        );
                    let defaults = self.slot_defaults;
                    let family = self.current_family;
                    let result = if Self::call_needs_script_owner(&call) {
                        self.apply_call_with_scripts(
                            assets,
                            origin,
                            opcode,
                            call,
                            &mut created,
                            None,
                            Some(&mut *interpreter),
                        )
                    } else {
                        interpreter.with_script_value_access(origin.slot, |values| {
                            self.apply_call(assets, origin, opcode, call, &mut created, values)
                        })
                    };
                    self.slot_defaults = defaults;
                    self.current_family = family;
                    if result? {
                        executed = true;
                        call_failed = false;
                    } else if stop_on_refusal {
                        break;
                    } else {
                        call_failed = true;
                    }
                }
                Effect::ReturnOnFailure => {
                    if call_failed {
                        break;
                    }
                }
                Effect::Unimplemented(value) => {
                    // Command35's and Command_3a's typed requests above now
                    // own these callees.
                    if matches!(value.opcode, 0x35 | 0x3a) {
                        continue;
                    }
                    self.note_once_dynamic(
                        format!(
                            "session.actor.arm_unimplemented:{}:{}",
                            value.opcode, value.mode
                        ),
                        "session.actor.arm_unimplemented",
                        format!(
                            "{value}; the arms before it ran and the arms after it did not \
                             (actor-commands.md §4: apply in order)"
                        ),
                        Some(value.opcode),
                    );
                }
                Effect::Fail(fail) => {
                    self.note_once_dynamic(
                        format!("session.actor.engine_error:{opcode}:{}:{}", fail.line, fail.code),
                        "session.actor.engine_error",
                        format!(
                            "opcode {opcode:#04x} raised error {:#x} at handler step {} and returned -1",
                            fail.code, fail.line
                        ),
                        Some(opcode),
                    );
                    self.diagnosed();
                    return Ok(());
                }
            }
        }
        if executed {
            self.executed();
        } else {
            self.diagnosed();
        }
        Ok(())
    }

    pub(super) fn should_own_script_mutation(mutation: &WorldMutation) -> bool {
        mutation.effects.iter().any(|effect| {
            matches!(effect,
            Effect::Call(call) if Self::call_needs_script_owner(call))
        })
    }

    fn call_needs_script_owner(call: &Call) -> bool {
        matches!(
            call,
            Call::LoadModelingData { .. }
                | Call::LoadAnimationData { .. }
                | Call::LoadActionData { .. }
                | Call::DetachData { .. }
                | Call::AttachData { .. }
                | Call::DeleteCharacter { .. }
                | Call::StopAnimation { .. }
                | Call::PrecreateAnimation { .. }
        )
    }

    fn resolve_ref(&self, target: ActorRef, created: Option<ActorId>) -> Option<ActorId> {
        if let Some(id) = created
            && self
                .actors
                .get(id)
                .is_some_and(|actor| actor.number == target.number)
        {
            return Some(id);
        }
        self.actors.find(target.number, target.variant)
    }

    /// One `FieldWrite`. Returns whether it landed on state this session owns.
    fn apply_write(
        &mut self,
        write: FieldWrite,
        created: Option<ActorId>,
        script_values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> bool {
        match write.target {
            Target::Character(target) => {
                let Some(id) = self.resolve_ref(target, created) else {
                    return false;
                };
                let FieldValue::Bit { bit, set } = write.value else {
                    return false;
                };
                if write.offset != 0x0A {
                    return false;
                }
                let Some(actor) = self.actors.get_mut(id) else {
                    return false;
                };
                match bit {
                    0 => actor.render.no_render = set,
                    1 => actor.render.differential_motion = set,
                    2 => actor.render.hierarchy_transform = set,
                    3 => actor.floor.landscape_follow = set,
                    _ => return false,
                }
                true
            }
            Target::DisplayRecord(target) => {
                let Some(id) = self.resolve_ref(target, created) else {
                    return false;
                };
                let FieldValue::Bit { bit: 0, set } = write.value else {
                    return false;
                };
                // Command_22 2D3F38..2D3F60: only an existing record of the
                // display sub-manager is armed.
                if let Some(list) = self
                    .actors
                    .get_mut(id)
                    .and_then(|actor| actor.clip_out_list.as_mut())
                {
                    list.armed = set;
                    return true;
                }
                false
            }
            Target::AnimSpeedDiffer(target) => {
                let Some(id) = self.resolve_ref(target, created) else {
                    return false;
                };
                let Some(actor) = self.actors.get_mut(id) else {
                    return false;
                };
                let (0x20, FieldValue::F32(rate)) = (write.offset, write.value) else {
                    return false;
                };
                actor.animation_speed_from_differ.set_rate(rate);
                true
            }
            Target::Collision(target) => {
                let Some(id) = self.resolve_ref(target, created) else {
                    return false;
                };
                let Some(actor) = self.actors.get_mut(id) else {
                    return false;
                };
                match (write.offset, write.value) {
                    (0x04, _) => {
                        actor.floor.attribute = actor.collision_stash;
                        true
                    }
                    (0x08, _) => {
                        actor.collision_stash = actor.floor.attribute;
                        true
                    }
                    (0x68, FieldValue::Bit { bit: 2, set }) => {
                        actor.collision_override = set;
                        true
                    }
                    _ => false,
                }
            }
            Target::ScriptSlot => {
                let Some(values) = script_values else {
                    self.note_once_dynamic(
                        "session.actor.write_unowned:ScriptSlot".to_owned(),
                        "session.actor.write_unowned",
                        format!(
                            "a write to script slot offset {:#x} had no originating \
                             interpreter slot",
                            write.offset
                        ),
                        None,
                    );
                    return false;
                };
                values.write_slot_field(write.offset, write.value)
            }
            Target::EventLeaveManager => {
                let (0x3FA, FieldValue::U8(value)) = (write.offset, write.value) else {
                    return false;
                };

                self.event_leave.set_fade_mode(value != 0);
                true
            }

            Target::UserConfig => {
                // USA2D4320: Command20's hero reload request, Radi+0x175 bit 0,
                // which CGame::HeroLoading consumes (step1_01 382FE4).
                if let (0x175, FieldValue::Bit { bit: 0, set }) = (write.offset, write.value) {
                    self.application.flags_175 = (self.application.flags_175 & !1) | u8::from(set);
                    return true;
                }
                self.note_once_dynamic(
                    format!("session.actor.write_unowned:{:?}", write.target),
                    "session.actor.write_unowned",
                    format!(
                        "a write to {:?}+{:#x} lands outside the world this session owns; it is \
                         recorded and not applied",
                        write.target, write.offset
                    ),
                    None,
                );
                false
            }
            Target::Option(target) => {
                let Some(id) = self.resolve_ref(target, created) else {
                    return false;
                };
                let (0x2C5, FieldValue::U8(number)) = (write.offset, write.value) else {
                    return false;
                };

                if let Some(actor) = self.actors.get_mut(id) {
                    actor.face.face_number = Some(number);
                }
                self.faces.route_face(id, number);
                true
            }

            Target::Anim(target) if write.offset == 0x324 => {
                let Some(id) = self.resolve_ref(target, created) else {
                    return false;
                };
                let FieldValue::F32(speed) = write.value else {
                    return false;
                };
                let Some(actor) = self.actors.get_mut(id) else {
                    return false;
                };
                actor.animation.sub.set_play_speed(speed)
            }
            Target::Anim(_) | Target::Rotate(_) => {
                self.note_once_dynamic(
                    format!(
                        "session.actor.write_unmodelled:{:?}:{}",
                        write.target, write.offset
                    ),
                    "session.actor.write_unmodelled",
                    format!(
                        "a write to {:?}+{:#x} names a field this session does \
                         not model separately from its ported object",
                        write.target, write.offset
                    ),
                    None,
                );
                false
            }
        }
    }
}

impl World {
    pub(super) fn stand_pose(
        &mut self,
        assets: &mut dyn EventAssets,
        stand: u32,
        opcode: u8,
        script_values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<Option<crate::trigger_entry::StandPose>> {
        // 1011/1013 copy the caller's own SCR_DATA vectors and never touch
        // gpBackGround; they can succeed with no displayed map.
        if matches!(stand, 1011 | 1013) {
            let Some(values) = script_values else {
                self.note_once_dynamic(
                    format!("session.placement.stand_slot_without_slot:{stand}"),
                    "session.placement.stand_slot_without_slot",
                    format!("stand-position abstraction {stand} reads calling script state vectors, but this request has no calling script slot"),
                    Some(opcode),
                );
                return Ok(None);
            };
            let (float_slot, angle_slot) = values.stand_vectors();
            let (position, rotation) = if stand == 1011 {
                (float_slot, angle_slot)
            } else {
                (angle_slot, float_slot)
            };
            return Ok(Some(crate::trigger_entry::StandPose {
                authored: [position[0], position[1], position[2]],
                rotation: [rotation[0], rotation[1], rotation[2]],
                empty: false,
            }));
        }

        if stand == 1012 && self.route_battle_flag(script_values.as_deref()) == Some(false) {
            return Ok(None);
        }
        let Some(map) = self.map.data_map() else {
            self.note_once(
                "session.placement.stand_no_map",
                "get abstraction stand pos number reads background state's own stand table (get stand position, USA) and no map data is attached, so the call answers -1"
                    .to_owned(),
                Some(opcode),
            );
            return Ok(None);
        };
        let stand = match stand {
            1000..=1009 => match script_values {
                Some(values) => values.get(stand as i32)?,
                None => {
                    self.note_once_dynamic(
                        format!("session.placement.stand_local_without_slot:{stand}"),
                        "session.placement.stand_local_without_slot",
                        format!(
                            "stand-position abstraction {stand} reads the calling script state local at +0x34, but this request has no calling script slot"
                        ),
                        Some(opcode),
                    );
                    return Ok(None);
                }
            },

            1010 => {
                let (raw_character, variant) = self.slot_defaults;
                let character = match raw_character {
                    1..=9899 => u32::from(raw_character),
                    9900 => u32::from(self.policy.current_character),
                    other => match self.resolve_inventory_character(u32::from(other)) {
                        Ok(character) => character,
                        Err(_) => return Ok(None),
                    },
                };
                let Some(actor) = self
                    .actors
                    .find(character, u32::from(variant))
                    .and_then(|id| self.actors.get(id))
                else {
                    return Ok(None);
                };
                let exit = (actor.floor.land_normal >> 16) & 0xff;
                let first = assets.map_stand_position(map, exit + 250)?;
                return match first {
                    Some(pose) if !pose.empty => Ok(Some(pose)),
                    _ => Ok(assets
                        .map_stand_position(map, exit)?
                        .filter(|pose| !pose.empty)),
                };
            }
            0..=999 => stand,
            _ => {
                // 1012 reads a config-gated battle character owner. Anything
                // above 1013 is SetError(1279). Keep those
                // unowned rows explicit rather than substituting a map stand.
                self.note_once_dynamic(
                    format!("session.placement.stand_abstraction:{stand}"),
                    "session.placement.stand_abstraction",
                    format!(
                        "stand-position abstraction {stand} reaches an unowned get abstraction stand pos number row"
                    ),
                    Some(opcode),
                );
                return Ok(None);
            }
        };
        let Some(pose) = assets.map_stand_position(map, stand)? else {
            self.note_once_dynamic(
                format!("session.placement.stand_absent:{map}:{stand}"),
                "session.placement.stand_absent",
                format!(
                    "map {map} answered no stand record {stand}; get stand position reads the slot-5 RLF2 table at RLF2+0x0C and this session's provider did not"
                ),
                Some(opcode),
            );
            return Ok(None);
        };
        if pose.empty {
            return Ok(None);
        }
        Ok(Some(pose))
    }

    pub(super) fn position_character_matrix(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        name: NodeName,
        ancestors: &mut Vec<ActorId>,
    ) -> io::Result<Option<crate::dynamics::Matrix>> {
        self.position_character_matrix_with_pivot(assets, actor, name, ancestors, true)
    }

    fn position_character_matrix_with_pivot(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        name: NodeName,
        ancestors: &mut Vec<ActorId>,
        include_pivot: bool,
    ) -> io::Result<Option<crate::dynamics::Matrix>> {
        if ancestors.contains(&actor) || ancestors.len() >= crate::actors::ACTOR_SLOTS {
            return Ok(None);
        }
        // An unparented handler's +0x90 includes its body slope (29F3A8), so
        // a rider or node read on a tilted mount tilts with it.
        let Some((world, attachment)) = self
            .actors
            .get(actor)
            .filter(|entry| entry.data_attached)
            .map(|entry| (entry.world_matrix(), entry.attachment))
        else {
            return Ok(None);
        };
        ancestors.push(actor);
        let root = match attachment {
            Some(Attachment::CharacterBone {
                parent,
                bone,
                transform,
            }) if !transform.keep_world || transform.resolved => {
                let parent_name = if bone.iter().all(|byte| *byte == 0) {
                    NodeName::None
                } else {
                    NodeName::Inline(bone)
                };
                // AttachParent28AAE4 stores the target object in root+208.
                // MakeMatrix1CEB4C inherits that object's base+D0; its own
                // render pivot+90 must not enter the child's hierarchy.
                self.position_character_matrix_with_pivot(
                    assets,
                    parent,
                    parent_name,
                    ancestors,
                    false,
                )?
                .map(|parent| crate::dynamics::multiply(&parent, &transform.local.matrix()))
            }
            Some(Attachment::BackgroundRoot { name, transform })
                if !transform.keep_world || transform.resolved =>
            {
                if let Some(map) = self.map.data_map() {
                    assets
                        .background_node_matrix(
                            map,
                            &name,
                            self.map.animation.evaluated_frame(),
                            self.map.background_phase()?,
                            &self.map.object_animation.frames,
                            &mut self.map.background_pose,
                        )?
                        .map(|parent| crate::dynamics::multiply(&parent, &transform.local.matrix()))
                } else {
                    None
                }
            }
            _ => Some(world),
        };
        ancestors.pop();
        let Some(root) = root else {
            return Ok(None);
        };
        let root = self
            .actors
            .get(actor)
            .unwrap()
            .animation
            .applied
            .scale_runtime_root(root);
        // MakeMatrixEx 2A8BD0 remakes a dirty or unmade handler, so the
        // later plain MakeMatrix readers of one no manager runs find this.
        if let Some(entry) = self.actors.get_mut(actor)
            && !entry.display_manager_runs()
        {
            entry.handler_made = Some(root);
        }
        let name = match name {
            NodeName::None => return Ok(Some(root)),
            NodeName::Inline(name) | NodeName::Default(name) => name,
        };
        let Some(index) = self.attach_graph(assets, actor)? else {
            return Ok(None);
        };
        let Some(node) = self.attach_graphs[index]
            .names
            .iter()
            .position(|candidate| *candidate == name && candidate[0] != 0)
        else {
            return Ok(None);
        };
        // A preceding setter in this script can invalidate a node after a
        // prior reader posed the graph during the same Run.
        self.attach_graphs[index].posed_this_run = false;
        self.pose_attach_graph(index, root)?;
        Ok(self.attach_graphs[index].skeleton.as_mut().map(|tree| {
            if include_pivot {
                tree.render_world(node)
            } else {
                tree.world(node)
            }
        }))
    }

    /// CCharacter+5C once a reader makes it, model-less or not: MakeMatrixEx
    /// 2A8BD0 (`ex`, GetPosisionCode30_38 2CE380) remakes dirty ancestors
    /// too, while its own MakeMatrix 1CEAF0 (Command_36 2CFA78) remakes only
    /// the dirty handler, under its parent object as that was last made.
    /// Both leave the handler made at its current PRS.
    pub(super) fn handler_matrix(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        ex: bool,
        ancestors: &mut Vec<ActorId>,
    ) -> io::Result<Option<crate::dynamics::Matrix>> {
        if ancestors.contains(&actor) || ancestors.len() >= crate::actors::ACTOR_SLOTS {
            return Ok(None);
        }
        let Some(entry) = self.actors.get(actor) else {
            return Ok(None);
        };
        if entry.data_attached && (ex || entry.display_manager_runs()) {
            return self.position_character_matrix(assets, actor, NodeName::None, ancestors);
        }
        let local = crate::placement::Placement {
            position: entry.local_position(),
            posture: entry.local_posture(),
        };
        let world = entry.world_matrix();
        let root = match entry.attachment {
            Some(Attachment::CharacterBone {
                parent,
                bone,
                transform,
            }) if !transform.keep_world || transform.resolved => {
                let node = if !ex {
                    match self.attachment_parent_matrix(assets, parent, &bone)? {
                        super::AttachNode::Resolved(node) => Some(node),
                        super::AttachNode::NameAbsent | super::AttachNode::NotSearchable => None,
                    }
                } else if bone.iter().all(|byte| *byte == 0) {
                    ancestors.push(actor);
                    let node = self.handler_matrix(assets, parent, true, ancestors)?;
                    ancestors.pop();
                    node
                } else {
                    ancestors.push(actor);
                    let node = self.position_character_matrix(
                        assets,
                        parent,
                        NodeName::Inline(bone),
                        ancestors,
                    )?;
                    ancestors.pop();
                    node
                };
                node.map(|node| crate::dynamics::multiply(&node, &local.matrix()))
            }
            // A background parent's objects are made with the map every Run.
            _ => Some(world),
        };
        let Some(root) = root else {
            return Ok(None);
        };
        let Some(entry) = self.actors.get_mut(actor) else {
            return Ok(None);
        };
        let root = entry.animation.applied.scale_runtime_root(root);
        entry.handler_made = Some(root);
        Ok(Some(root))
    }

    /// The handler's vtable+60 matrix update that CCharacter::AttachParent
    /// USA28A994 and DetachParent 28A7A4 run before reading `+0x90`: a local
    /// written earlier in the same Run reaches the world they keep.
    fn refresh_bone_attached_world(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        if !matches!(
            self.actors.get(id).and_then(|entry| entry.attachment),
            Some(Attachment::CharacterBone { transform, .. }) if !transform.keep_world || transform.resolved
        ) {
            return Ok(());
        }
        let Some(matrix) = self.position_character_matrix_with_pivot(
            assets,
            id,
            NodeName::None,
            &mut Vec::new(),
            false,
        )?
        else {
            return Ok(());
        };
        if let Some(entry) = self.actors.get_mut(id) {
            entry.placement = crate::placement::Placement::from_matrix(&matrix);
        }
        Ok(())
    }

    fn query_node_transform(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        name: NodeName,
        query: actor_semantics::NodeQuery,
    ) -> io::Result<Option<[f32; 3]>> {
        use actor_semantics::NodeQuery;
        // Command_36 2CF9E8..2CFA20: no name reads CCharacter+5C, which a
        // model-less character has too; a name needs the model's SearchName.
        let Some(entry) = self
            .actors
            .get(actor)
            .filter(|entry| entry.data_attached || matches!(name, NodeName::None))
        else {
            return Ok(None);
        };
        if matches!(name, NodeName::None) {
            match query {
                NodeQuery::LocalPosition(_) => return Ok(Some(entry.local_position().as_array())),
                NodeQuery::LocalEuler(_) => {
                    let posture = entry.local_posture();
                    return Ok(Some(crate::node_billboard::matrix_to_euler(
                        &crate::dynamics::root_matrix(
                            [posture.pitch, posture.yaw, posture.roll],
                            [0.0; 3],
                        ),
                    )));
                }
                _ => {}
            }
        }
        // 2CFA78 / 2CFAF0: the object's own MakeMatrix, not MakeMatrixEx. The
        // handler remakes its dirty PRS; a node of a character no manager
        // runs keeps the chain as it was last made.
        let running = entry.display_manager_runs();
        let matrix = if matches!(name, NodeName::None) {
            self.handler_matrix(assets, actor, false, &mut Vec::new())?
        } else if running {
            self.position_character_matrix(assets, actor, name, &mut Vec::new())?
        } else {
            match self.attach_node_matrix_with_pivot(
                assets,
                actor,
                &node_bytes(&name),
                true,
                true,
            )? {
                super::AttachNode::Resolved(node) => Some(node),
                super::AttachNode::NameAbsent | super::AttachNode::NotSearchable => None,
            }
        };
        let Some(matrix) = matrix else {
            return Ok(None);
        };
        match query {
            NodeQuery::WorldPosition(_) => Ok(Some([matrix[0][3], matrix[1][3], matrix[2][3]])),
            NodeQuery::WorldEuler(_) => Ok(Some(crate::node_billboard::camera_euler(&matrix))),
            NodeQuery::LocalPosition(_) | NodeQuery::LocalEuler(_) => {
                // The world read above resolves the named node and refreshes its
                // animation channels, including earlier setters in this script.
                let name = node_bytes(&name);
                let Some(graph) = self.attach_graphs.iter().find(|graph| graph.actor == actor)
                else {
                    return Ok(None);
                };
                let Some(node) = graph.names.iter().position(|candidate| *candidate == name) else {
                    return Ok(None);
                };
                let Some(tree) = graph.skeleton.as_ref() else {
                    return Ok(None);
                };
                Ok(Some(if matches!(query, NodeQuery::LocalPosition(_)) {
                    tree.node_position(node)
                } else {
                    crate::node_billboard::matrix_to_euler(&crate::dynamics::quaternion_rows(
                        tree.node_rotation(node),
                        [0.0; 3],
                    ))
                }))
            }
            _ => Ok(None),
        }
    }

    pub(super) fn resolve_position(
        &mut self,
        assets: &mut dyn EventAssets,
        request: &PositionRequest,
        opcode: u8,
        script_values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<Vector3> {
        let mut source_matrix = None;
        let base = match (request.source, request.inline, request.stand) {
            (PositionSource::Inline, Some(vector), _) => vector,
            (PositionSource::CharacterNode, _, _) => {
                // USA2CE148 zeroes the point first; a code 0/1 character that
                // is not live returns -1 at 2CE1C8 with neither the offset nor
                // the ground snap applied. Command30/38 ignore the result and
                // place, move or emit at the origin.
                let Some(actor) = request
                    .character
                    .and_then(|(number, variant)| self.actors.find(number, variant))
                else {
                    return Ok(Vector3::new(0.0, 0.0, 0.0));
                };
                // 2CE218..2CE248: no name takes CCharacter+5C, model or not;
                // MakeMatrixEx 2CE380 then remakes it.
                source_matrix = if matches!(request.name, NodeName::None) {
                    self.handler_matrix(assets, actor, true, &mut Vec::new())?
                } else {
                    self.position_character_matrix(assets, actor, request.name, &mut Vec::new())?
                };
                // A null root/node leaves the native zero-initialized point
                // standing; unlike a missing character, this succeeds.
                source_matrix.map_or(Vector3::new(0.0, 0.0, 0.0), |matrix| {
                    Vector3::new(matrix[0][3], matrix[1][3], matrix[2][3])
                })
            }
            (PositionSource::Stand, _, Some(stand)) => {
                match self.stand_pose(assets, stand, opcode, script_values)? {
                    Some(pose) => {
                        source_matrix = Some(crate::dynamics::root_matrix(pose.rotation, [0.0; 3]));
                        Vector3::new(pose.authored[0], pose.authored[1], pose.authored[2])
                    }

                    None => Vector3::new(0.0, 0.0, 0.0),
                }
            }
            // GetPosisionCode30_38 2CE280..2CE2F8: SearchName on the
            // displayed map handler, "Root" for a NULL name. No background
            // or no such node leaves the zero point standing, as for a
            // character's missing node.
            (PositionSource::BackgroundNode, _, _) => {
                let mut name = node_bytes(&request.name);
                if name[0] == 0 {
                    name = [0; 16];
                    name[..4].copy_from_slice(b"Root");
                }
                if let Some(map) = self.map.data_map() {
                    source_matrix = assets.background_node_matrix(
                        map,
                        &name,
                        self.map.animation.evaluated_frame(),
                        self.map.background_phase()?,
                        &self.map.object_animation.frames,
                        &mut self.map.background_pose,
                    )?;
                }
                source_matrix.map_or(Vector3::new(0.0, 0.0, 0.0), |matrix| {
                    Vector3::new(matrix[0][3], matrix[1][3], matrix[2][3])
                })
            }
            // USA2CE180: codes 5-7 keep the zero point and still take the
            // raw offset and the ground snap below.
            _ => Vector3::new(0.0, 0.0, 0.0),
        };
        let mut position = base;
        if let Some(offset) = request.offset {
            let offset = if request.offset_mode == 2 {
                source_matrix.map_or(offset, |matrix| {
                    let local = offset.as_array();
                    let world: [f32; 3] = std::array::from_fn(|axis| {
                        matrix[axis][0] * local[0]
                            + matrix[axis][1] * local[1]
                            + matrix[axis][2] * local[2]
                    });
                    Vector3::new(world[0], world[1], world[2])
                })
            } else {
                offset
            };
            position = position.plus(offset);
        }
        if request.ground_snap {
            let map = self.map.data_map();
            let hit = assets.ground_height(map, position.as_array())?;
            match hit {
                Some(hit) if hit.accepted => {
                    position = Vector3::new(position.x, hit.height, position.z);
                }
                _ => {
                    self.note_once(
                        "session.placement.ground_unresolved",
                        "get posision code30 38's ground-snap parameter replaces out.y with [background state]->get height and no landscape answered under this point, so the source's own Y stands"
                            .to_owned(),
                        Some(opcode),
                    );
                }
            }
        }
        Ok(position)
    }

    /// One `Call`. Returns whether it changed state this session owns.
    #[allow(clippy::too_many_lines)]
    pub(super) fn apply_call(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        opcode: u8,
        call: Call,
        created: &mut Option<ActorId>,
        script_values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<bool> {
        self.apply_call_with_scripts(assets, origin, opcode, call, created, script_values, None)
    }

    pub(super) fn apply_call_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        opcode: u8,
        call: Call,
        created: &mut Option<ActorId>,
        mut script_values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<bool> {
        match call {
            Call::ChrEffect { actor, actions } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                self.apply_character_effects(assets, id, &actions)
            }
            Call::AutoRate { actor, actions } => {
                self.apply_auto_rate(assets, actor, &actions, *created)
            }
            Call::MoveConnect { request } => {
                let Some(id) = self.resolve_ref(request.actor, *created) else {
                    return Ok(false);
                };
                self.apply_movement_connect(assets, id, &request)
            }
            Call::FallControl { actor, request } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let battle_flag = self.route_battle_flag(script_values.as_deref());
                self.apply_fall_control_with_battle_flag(assets, id, request, battle_flag)
            }
            Call::BattleMotion { actor, request } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let battle_flag = self.route_battle_flag(script_values.as_deref());
                self.apply_battle_motion(assets, id, request, battle_flag)
            }
            Call::CreateCharacter {
                number,
                variant,
                mask,
                ..
            } => {
                let file = placement::character_file(number, self.build);
                if file.is_none() {
                    self.note_once_dynamic(
                        format!("session.actor.no_character_file:{number}"),
                        "session.actor.no_character_file",
                        format!(
                            "entity file lookup accepts no band for entity {number}; the five groups are 1-304, 1001-1176, 2001-2250, 3001-3186 and 4001-4299. The actor is created without modelling data."
                        ),
                        Some(0x20),
                    );
                }
                let packed = self.actors.empty_variant(number, variant, mask)?;
                let outcome = self.actors.create(number, packed, file, origin.tick)?;
                let id = match outcome {
                    CreateOutcome::Created(id) => {
                        self.equipment_character_created(id)?;
                        self.stats.actors_created = self.stats.actors_created.saturating_add(1);
                        let tick = origin.tick;
                        let disk = file.map(|file| file.disk);
                        self.emit(super::SessionEvent::PackageNeeded {
                            tick,
                            actor: id,
                            entity: number,
                            disk,
                        });
                        id
                    }
                    CreateOutcome::Existing(id) => id,
                    CreateOutcome::InvalidNumber => {
                        self.note(
                            Severity::Warning,
                            "session.actor.invalid_number",
                            format!(
                                "create character refuses character number {number} (zero, or 9900 and above — an abstraction code that was never resolved); native error 0x01AB"
                            ),
                            Some(0x20),
                        );
                        return Ok(false);
                    }
                    CreateOutcome::Full => {
                        self.note(
                            Severity::Error,
                            "session.actor.slots_full",
                            format!(
                                "all {} character slots are live; create character returns null (native error 0x01B7)",
                                crate::actors::ACTOR_SLOTS
                            ),
                            Some(0x20),
                        );
                        return Ok(false);
                    }
                };
                *created = Some(id);
                self.install_package_facts(assets, id)?;
                Ok(true)
            }
            Call::SetEventValue { id, value, .. } => {
                let value = match (id, *created) {
                    (17, Some(actor)) => self
                        .actors
                        .get(actor)
                        .map_or(value as u32, |actor| (actor.packed << 16) | actor.number),
                    _ => value as u32,
                };
                if let Some(values) = script_values {
                    values.set(id as i32, value);
                } else if id == 17 {
                    self.pending_event_value_17 = Some(value);
                } else if self.pending_event_values.len() < crate::actors::ACTOR_SLOTS {
                    self.pending_event_values.push((id as i32, value));
                }
                Ok(true)
            }
            Call::GetEventValue { id } => {
                let Some(values) = script_values else {
                    self.note_once_dynamic(
                        format!("session.actor.event_value_read:{id}"),
                        "session.actor.event_value_read",
                        format!(
                            "the handler read event value {id}, but no \
                             originating interpreter slot was supplied"
                        ),
                        Some(opcode),
                    );
                    return Ok(false);
                };
                let _ = values.get(id as i32)?;
                Ok(true)
            }
            Call::AttributeSetup { request } => {
                let Some(id) = self.resolve_ref(request.actor, *created) else {
                    return Ok(false);
                };
                self.apply_actor_attribute_setup(assets, id, &request)
            }
            Call::LoadModelingData {
                actor,
                modelling,
                second,
                attach,
                ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let selector = match modelling {
                    ModellingSelector::Literal(value) => Some(value),
                    ModellingSelector::FromPersonalData(value) => {
                        let personal = self
                            .session_seed
                            .as_ref()
                            .and_then(|seed| {
                                self.actors.get(id).and_then(|actor| {
                                    seed.state
                                        .people
                                        .get(actor.number)
                                        .map(|person| person.armor_model())
                                })
                            })
                            .or(value);
                        let Some(value) = personal else {
                            self.note_once(
                                "session.actor.modelling_sentinel",
                                "opcode 0x20 modelling selector 0xFF looks the value up from character data+0x77, which is save state; no person record resolved, so the engine leaves the sentinel"
                                    .to_owned(),
                                Some(0x20),
                            );
                            return Ok(false);
                        };
                        Some(value)
                    }
                };
                let selector = selector.unwrap_or(0);
                if assets.character_file_source_owned()
                    || self
                        .actors
                        .get(id)
                        .is_some_and(|actor| actor.shared_model_load.is_some())
                {
                    return Ok(self.load_shared_actor_model_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        selector,
                        second,
                        attach,
                    )? >= 0);
                }
                let previous = self
                    .actors
                    .get(id)
                    .and_then(|entry| entry.modelling_selector)
                    .unwrap_or(0);

                if selector == previous {
                    return Ok(true);
                }
                let animation_kind = match second {
                    0 => None,
                    1 => Some(0x0400),
                    2 => Some(0x0c00),
                    3 => Some(0x1400),
                    _ if selector == 0 => None,
                    _ => {
                        self.note_once_dynamic(
                            format!("session.actor.modelling_animation_kind:{second}"),
                            "session.actor.modelling_animation_kind",
                            format!(
                                "load modeling data second parameter {second} reaches the untranscribed selector arm at debug; no modelling or animation-slot change is applied"
                            ),
                            Some(opcode),
                        );
                        return Ok(false);
                    }
                };
                if previous != 0 {
                    if self.actors.get(id).is_some_and(|entry| {
                        entry.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE != 0
                            && entry.anim.running().is_some()
                    }) {
                        return Err(crate::accuracy::UnsupportedBehavior::new(
                            "AM05",
                            "callback-active Command20 would detach the live Main controller model",
                            self.tick,
                        )
                        .into_error());
                    }
                    self.detach_local_animation_slots_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        1 << 7,
                    )?;
                    self.detach_actor_model_with_scripts(assets, interpreter.as_deref_mut(), id)?;
                    self.equipment_character_detached_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        0x201,
                    )?;
                }
                let replace_slot0 = selector != 0
                    && animation_kind.is_some_and(|kind| {
                        self.actors.get(id).is_some_and(|entry| {
                            entry.animation_slot(0) != Some(kind | u32::from(selector))
                        })
                    });
                if replace_slot0 {
                    self.detach_local_animation_slots_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        1,
                    )?;
                }
                if let Some(entry) = self.actors.get_mut(id) {
                    // CCharacter+5C keeps its +6C bits across the model change.
                    entry.retain_root_draw_flags();
                    entry.invalidate_model_facts();

                    entry.reset_model_face();

                    if previous != 0 {
                        entry.animation_sets[7] = None;
                        entry.data_attached = false;
                        // CharacterDettachData 291B60 frees the clip-out record.
                        entry.clip_out_list = None;
                    }
                    entry.modelling_selector = Some(selector);
                    entry.model_load = if selector == 0 || entry.file.is_none() {
                        crate::actors::ModelLoadState::Idle
                    } else {
                        crate::actors::ModelLoadState::Requested
                    };
                    self.faces.detach_model(id);
                    if selector == 0 {
                        return Ok(true);
                    }
                    if let Some(kind) = animation_kind {
                        let set = kind | u32::from(selector);
                        if entry.animation_slot(0) != Some(set) {
                            entry.set_animation_slot(0, set);
                            entry.animation.loaded_sources[0] = match entry.file {
                                Some(file) => assets.animation_set_source(file.disk, set)?,
                                None => None,
                            };
                            // A kind 1/3 set's attach makes slot 0's CMotionAtrb
                            // (AttachAnimationData 281758 -> MakeMotionAtrb 2BB960).
                            if let Some(bytes) = entry.animation.loaded_sources[0]
                                .as_ref()
                                .filter(|_| matches!((set >> 10) & 0xff, 1 | 3))
                            {
                                entry.animation.motion_attributes[0] =
                                    Some(super::fall_control::motion_attribute_bit(bytes)?);
                            }
                        }
                    }

                    entry.data_attached = attach;
                    if attach {
                        entry.attach_move_collision_classes()?;
                        entry.arm_attach_dynamics_blend();
                    }
                }
                // Package metadata is available after the load even though
                // the render tree is not attached yet.
                self.install_package_facts(assets, id)?;
                if attach {
                    self.object_registration.register_actor(id)?;
                    self.event_leave_character_attach(id);
                    if let Some(actor) = self.actors.get_mut(id) {
                        actor.setting_option_class();
                    }
                }
                Ok(true)
            }
            Call::LoadActionData { actor, action, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let entry = self.actors.get(id).unwrap();
                if entry.clone_of.is_some() {
                    return Ok(false);
                }
                if entry.action.unwrap_or(0) == action {
                    return Ok(true);
                }
                if entry.action.unwrap_or(0) != 0 {
                    self.stop_character_for_detach_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                    )?;
                    self.detach_actor_action(id);
                    self.equipment_character_detached_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        2,
                    )?;
                }
                self.load_actor_action(assets, id, action)
            }
            Call::LoadAnimationData {
                actor, slot, set, ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let Some(entry) = self.actors.get(id) else {
                    return Ok(false);
                };
                // LoadAnimationData298688..98 refuses its animation clone owner.
                if entry.animation.clone_source.is_some() {
                    return Ok(false);
                }
                let previous = entry.animation_slot(slot).unwrap_or(0);
                let next = u32::from(set);
                //2986BC..C8: unchanged selector returns before detach or loading.
                if previous == next {
                    return Ok(true);
                }
                if entry.shared_model_load.is_some() {
                    return self.load_shared_actor_animation_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        slot,
                        set,
                    );
                }
                //2986D0..EC: detach the old set before admission of its replacement.
                if previous != 0 {
                    self.detach_local_animation_slots_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        1u32 << slot,
                    )?;
                }
                if let Some(entry) = self.actors.get_mut(id) {
                    if next == 0 {
                        if let Some(value) = entry.animation_sets.get_mut(usize::from(slot)) {
                            *value = None;
                        }
                    } else {
                        entry.set_animation_slot(slot, next);
                        if let Some(source) =
                            entry.animation.loaded_sources.get_mut(usize::from(slot))
                        {
                            *source = match entry.file {
                                Some(file) => assets.animation_set_source(file.disk, next)?,
                                None => None,
                            };
                        }
                    }
                }
                Ok(true)
            }
            Call::DataCentre {
                kind,
                character,
                id,
                priority,
                ..
            } if matches!(
                kind,
                actor_semantics::DataCentreKind::Action
                    | actor_semantics::DataCentreKind::Algorithm
            ) =>
            {
                let key = crate::character_files::CharacterFileKey {
                    character: character as u16,
                    list: id as u16,
                    kind: if kind == actor_semantics::DataCentreKind::Action {
                        7
                    } else {
                        8
                    },
                };
                match priority {
                    actor_semantics::DataCentrePriority::Release(amount) => {
                        self.character_files.release_selection(key, amount);
                        Ok(true)
                    }
                    _ => {
                        if !assets.character_file_source_owned() {
                            return Err(crate::accuracy::UnsupportedBehavior::new(
                                "SC20",
                                "character-file data-centre source admission has no owner",
                                self.tick,
                            )
                            .into_error());
                        }
                        let count = match priority {
                            actor_semantics::DataCentrePriority::Load(count) => count as u32,
                            actor_semantics::DataCentrePriority::LoadLowest => 0x8000_0000,
                            _ => unreachable!(),
                        };
                        Ok(self
                            .admit_character_file(assets, key, count)?
                            .incarnation()
                            .is_some())
                    }
                }
            }
            Call::DataCentre {
                kind,
                character,
                id,
                second,
                priority,
            } => {
                use crate::model_resources::{Key, SourceLocator};
                let key = Key {
                    character: character as u16,
                    selector: id as u16,
                };
                let modeling = kind == actor_semantics::DataCentreKind::Modeling;
                // Action/algorithm calls are handled above. SC20 mode2 owns
                // counted model/animation resources without creating actors.
                match priority {
                    actor_semantics::DataCentrePriority::Release(amount) => {
                        if modeling {
                            self.model_resources.release_model(key, amount);
                            // USA2D4520..4534 separately releases linked slot7.
                            self.model_resources.release_animation(
                                Key {
                                    selector: key.selector | 0x1800,
                                    ..key
                                },
                                amount,
                            );
                        } else {
                            self.model_resources.release_animation(key, amount);
                        }
                        Ok(true)
                    }
                    _ => {
                        if !assets.character_file_source_owned() {
                            return Err(crate::accuracy::UnsupportedBehavior::new(
                                "SC20",
                                "model/animation data-centre source admission has no owner",
                                self.tick,
                            )
                            .into_error());
                        }
                        let count = match priority {
                            actor_semantics::DataCentrePriority::Load(count) => count as u32,
                            actor_semantics::DataCentrePriority::LoadLowest => 0x8000_0000,
                            _ => unreachable!(),
                        };
                        let mut locator = SourceLocator {
                            assets,
                            packing: &self.packing_files,
                        };
                        // Mode2 passes the second byte as DataCenter flags,
                        // not the manager's ordinal animation-kind selector.
                        let result = if modeling {
                            self.model_resources
                                .load_model(key, second, count, &mut locator)?
                        } else {
                            self.model_resources.load_animation(
                                key,
                                count,
                                false,
                                None,
                                &mut locator,
                            )?
                        };
                        Ok(result >= 0)
                    }
                }
            }
            Call::DeleteCharacter { actor, flags } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };

                if self.delete_actor_with_scripts(assets, interpreter.as_deref_mut(), id, flags)? {
                    self.stats.actors_removed = self.stats.actors_removed.saturating_add(1);
                }
                Ok(true)
            }
            Call::DetachData { actor, mode, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };

                let mode = if mode & 1 != 0 { mode | 0x200 } else { mode };

                if mode & 2 != 0
                    && self
                        .actors
                        .get(id)
                        .is_some_and(|entry| entry.clone_of.is_none())
                {
                    self.stop_character_for_detach_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                    )?;
                }
                let detached_slots = (mode >> 2) & 0xff;
                self.detach_animation_data_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                    u32::from(detached_slots),
                    mode & 1 != 0,
                )?;

                if mode & 1 != 0
                    && self
                        .actors
                        .get(id)
                        .is_some_and(|entry| entry.clone_of.is_none())
                {
                    self.detach_shared_actor_model_resource(id);
                }
                let model_detached = mode & 1 != 0
                    && self.detach_actor_model_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                    )?;
                // USA2815D4 invokes loadcheck's action-release callback after
                // model teardown, before the ordinary submanager callbacks.
                if mode & 2 != 0 {
                    self.detach_actor_action(id);
                }
                if let Some(entry) = self.actors.get_mut(id) {
                    // Manager297934 clears only its caller's modelling byte on success.
                    if model_detached {
                        entry.modelling_selector = None;
                        entry.model_load = crate::actors::ModelLoadState::Idle;
                    }
                }
                self.equipment_character_detached_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                    u32::from(mode),
                )?;
                Ok(true)
            }
            Call::AttachData {
                actor, no_render, ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                self.attach_actor_model_handler_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                    no_render,
                )
            }
            Call::SetNoRenderFlag { actor, value, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                if let Some(entry) = self.actors.get_mut(id) {
                    entry.render.no_render = value;
                    entry.render.no_render_with_child = false;
                }
                Ok(true)
            }
            Call::SetNoRenderFlagWithChild { actor, value, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };

                self.actors.set_no_render_with_children(id, value);
                Ok(true)
            }
            Call::InhibitionCharacter { actor, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                if let Some(entry) = self.actors.get_mut(id) {
                    entry.render.inhibited = true;
                    // USA290110: a scripted placement invalidates the old
                    // floor height and arms three ground-effect Runs of rest.
                    super::ground_effect_audio::inhibition_character(entry);
                }
                Ok(true)
            }
            Call::SetCharaCollisionAttribute {
                actor, mask, value, ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };

                if let Some(entry) = self.actors.get_mut(id) {
                    entry.floor.attribute = (entry.floor.attribute & !mask) | (value & mask);

                    if entry.collision_override {
                        entry.collision_stash = (entry.collision_stash & !mask) | (value & mask);
                    }
                }
                Ok(true)
            }
            Call::SetCharacterAttribute {
                actor,
                index,
                value,
                ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                match index {
                    2 => {
                        if let Some(entry) = self.actors.get_mut(id) {
                            entry.floor.landscape_follow = value != 0;
                        }
                        Ok(true)
                    }

                    3 => {
                        if let Some(entry) = self.actors.get_mut(id) {
                            if value != 0 {
                                entry.head_look.flags |= crate::head_look::flags::IK_ENABLED;
                            } else {
                                entry.head_look.flags &= !crate::head_look::flags::IK_ENABLED;
                            }
                        }
                        Ok(true)
                    }
                    other => {
                        self.note_once_dynamic(
                            format!("session.actor.character_attribute:{other}"),
                            "session.actor.character_attribute",
                            format!(
                                "set character attribute index {other} names a character field this session does not model; indices 2 (the floor-follow master) and 3 (the head-look IK gate) are the two it owns"
                            ),
                            Some(opcode),
                        );
                        Ok(false)
                    }
                }
            }
            Call::SetCollisionAttribute {
                actor, attribute, ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                if let Some(entry) = self.actors.get_mut(id) {
                    entry.floor.attribute = attribute;
                }
                Ok(true)
            }
            Call::Animation {
                actor,
                request,
                copies,
                ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                match request {
                    SwitchRequest::Direct(mut block) => {
                        if (copies.object_name || copies.event_floats || copies.slot_quads)
                            && script_values.is_none()
                        {
                            return Err(crate::accuracy::UnsupportedBehavior::new(
                                "AM06",
                                "direct animation context requires caller script state",
                                self.tick(),
                            )
                            .into_error());
                        }
                        block.context = script_values
                            .as_deref()
                            .map(|values| values.animdat_context(copies))
                            .unwrap_or_default();
                        let World {
                            actors, animation, ..
                        } = self;
                        // Command_23 2D3D3C..2D3D50 clears the lasting request
                        // and ignores SwitchMotionDirect's answer: a request
                        // SetAnimation refuses (IsAnimOn among others) still
                        // returns 0, and the script goes on.
                        if animation.park_direct(actors, id, block) {
                            self.stats.animation_switches =
                                self.stats.animation_switches.saturating_add(1);
                        }
                        Ok(true)
                    }
                    SwitchRequest::Ez(request) => {
                        // The whole mutation is billed once below; the arm's own
                        // counters would double-count this request.
                        self.ez_animation_unbilled(assets, id, request)?;
                        Ok(true)
                    }
                    SwitchRequest::Stop | SwitchRequest::PlaySpeed(_) => {
                        self.animation.stop_animation(&mut self.actors, id);
                        Ok(true)
                    }
                }
            }
            Call::ClearEzMotion { actor, .. } => {
                if let Some(id) = self.resolve_ref(actor, *created)
                    && let Some(entry) = self.actors.get_mut(id)
                {
                    entry.animation.field_lasting = None;
                }

                Ok(true)
            }
            Call::SubAnimation {
                actor, ref request, ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let data = crate::complement::SubAnimationData {
                    index: request.index,
                    slot: request.slot,
                    behaviour: u32::from(request.behaviour),
                    repeats: request.repeats,
                    start_frame: request.start_frame,
                    end_frame: request.end_frame,
                    play_speed: request.play_speed,
                    blend: request.blend,
                };
                let World {
                    actors, animation, ..
                } = self;
                animation.set_sub_animation(actors, assets, id, data)
            }
            Call::StopAnimation { actor, sub, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                if sub {
                    let World {
                        actors, animation, ..
                    } = self;
                    return Ok(animation.stop_sub_animation(actors, id));
                }
                if let Some(interpreter) = interpreter.as_deref_mut() {
                    crate::animation_script::stop_current(self, assets, interpreter, id)?;
                } else {
                    if self.actors.get(id).is_some_and(|actor| {
                        actor.anim.data_attached()
                            && actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE
                                == 0
                            && actor.animation.script.requires_stop_interpreter()
                    }) {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "StopAnimation requires the private-script interpreter",
                        ));
                    }
                    self.animation.stop_animation(&mut self.actors, id);
                }
                Ok(true)
            }
            Call::AnimationFrame { actor, frame, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                self.actors.get_mut(id).unwrap().anim.request_frame(frame);
                Ok(true)
            }
            Call::AnimationDiffer {
                actor,
                position,
                rotation,
                ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                Ok(self
                    .actors
                    .get_mut(id)
                    .unwrap()
                    .anim
                    .set_differ_modes(position, rotation))
            }
            Call::PlaySpeed { actor, speed, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                Ok(self.animation.set_play_speed(&mut self.actors, id, speed))
            }
            Call::PrecreateAnimation {
                actor,
                count: slot,
                mode,
                ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                self.precreate_animation_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                    slot,
                    mode,
                )
            }
            Call::AttachParent {
                child,
                parent,
                name,
                flags,
                ..
            } => {
                let Some(id) = self.resolve_ref(child, *created) else {
                    return Ok(false);
                };
                let Some(parent) = self.resolve_ref(parent, *created) else {
                    return Ok(false);
                };
                let bone = node_bytes(&name);
                if flags & 1 != 0 {
                    self.refresh_bone_attached_world(assets, id)?;
                }
                if let Some(entry) = self.actors.get(id) {
                    let local =
                        placement::attach_local(entry.attachment, entry.placement, flags & 1 != 0);
                    let attachment = Some(Attachment::CharacterBone {
                        parent,
                        bone,
                        transform: crate::placement::AttachedTransform {
                            local,
                            world: entry.placement,
                            resolved: false,
                            keep_world: flags & 1 != 0,
                        },
                    });
                    self.actors.set_attachment_native(id, attachment)?;
                }
                // USA28A988..28AADC rebases the kept world through the
                // target's +0x90 inside AttachParent, then 28AAE8 updates the
                // handler matrix: a local written later in this Run is
                // relative to the node, not rebased over by the fold.
                if flags & 1 != 0 {
                    self.fold_attached_placement(assets, id)?;
                }
                self.event_leave_parent_changed(id, true);
                Ok(true)
            }
            Call::AttachBackgroundParent {
                child, name, flags, ..
            } => {
                let Some(id) = self.resolve_ref(child, *created) else {
                    return Ok(false);
                };
                if let Some(entry) = self.actors.get_mut(id) {
                    if entry.attachment.is_none() {
                        entry.attachment = Some(Attachment::BackgroundRoot {
                            name: node_bytes(&name),
                            transform: crate::placement::AttachedTransform {
                                local: entry.placement,
                                world: entry.placement,
                                resolved: false,
                                keep_world: flags & 1 != 0,
                            },
                        });
                    }
                }
                self.fold_attached_placement(assets, id)?;
                if let Some(entry) = self.actors.get_mut(id)
                    && matches!(entry.attachment, Some(Attachment::BackgroundRoot { transform, .. }) if !transform.resolved)
                {
                    entry.attachment = None;
                    entry.attachment_serial = 0;
                }

                self.event_leave_parent_changed(id, false);
                Ok(true)
            }
            Call::DetachBackgroundParent { actor, flags, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                if flags & 1 != 0 {
                    self.fold_attached_placement(assets, id)?;
                }
                if let Some(entry) = self.actors.get_mut(id)
                    && let Some(Attachment::BackgroundRoot { transform, .. }) = entry.attachment
                {
                    entry.placement = if flags & 1 != 0 {
                        transform.world
                    } else {
                        transform.local
                    };
                    entry.attachment = None;
                    entry.attachment_serial = 0;
                }
                Ok(true)
            }
            Call::DetachParent { actor, flags } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                // CCharacter::DetachParent USA28A6F0: flags 6 together return
                // at once. Bit 0 copies the handler's world matrix into its
                // own position and rotation; without it (and without bit 1)
                // only the parent link is cleared, so the hand-relative local
                // transform becomes the world transform.
                if flags & 6 == 6 {
                    return Ok(true);
                }
                if flags & 3 == 1 {
                    self.refresh_bone_attached_world(assets, id)?;
                }
                if flags & 3 == 0
                    && let Some(entry) = self.actors.get_mut(id)
                {
                    let position = entry.local_position();
                    let posture = entry.local_posture();
                    entry.placement.position = position;
                    entry.placement.posture = posture;
                }
                // The handler's rotation is what detach wrote; an idle
                // rotate class must not restore the attached local yaw.
                if flags & 2 == 0
                    && let Some(entry) = self.actors.get_mut(id)
                {
                    let posture = entry.placement.posture;
                    entry.rotate.set_chara_posture(posture);
                }
                self.actors.set_attachment_native(id, None)?;
                self.event_leave_parent_changed(id, false);
                Ok(true)
            }
            Call::ParentCollisionOverride { actor, attached } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let Some(entry) = self.actors.get_mut(id) else {
                    return Ok(false);
                };
                if !entry.collision_present {
                    return Ok(true);
                }
                let parent = entry.attachment.is_some();
                if attached && parent && !entry.collision_override {
                    // USA2D3734..2D3760: +8 = +4, then SetCollisionAttribute
                    // (mask 0xDF, value 0) clears those bits of +4 (2A2030;
                    // +8 is untouched while bit 2 is still clear), then +0x68
                    // bit 2 is set.
                    entry.collision_stash = entry.floor.attribute;
                    entry.floor.attribute &= !0xDF;
                    entry.collision_override = true;
                } else if !attached && !parent && entry.collision_override {
                    // USA2D3430..2D3450: +4 = +8, +0x68 bit 2 cleared.
                    entry.floor.attribute = entry.collision_stash;
                    entry.collision_override = false;
                }
                Ok(true)
            }
            Call::MovePointBuffer { actor, request, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };

                let mut positions = Vec::with_capacity(request.points.len());
                for point in &request.points {
                    let resolved = stand_routes::resolve_route_point(point, |code| {
                        let unowned = self.route_stand_unowned(code, script_values.as_deref());
                        let pose =
                            self.stand_pose(assets, code, 0x28, script_values.as_deref_mut())?;
                        Ok(if unowned {
                            stand_routes::StandLookup::Unowned
                        } else if let Some(pose) = pose {
                            stand_routes::StandLookup::Pose(pose)
                        } else {
                            stand_routes::StandLookup::NativeMissing
                        })
                    })?;
                    positions.push(resolved.position());
                }
                let Some(entry) = self.actors.get_mut(id) else {
                    return Ok(false);
                };
                entry
                    .movement
                    .alloc_buffer(request.points.len(), request.flags)?;
                // AllocBuffer invokes Clear299CD0: the embedded connection
                // survives, but Character+0C bit10 is explicitly cleared.
                entry.fall_character_bits &= !(1 << 10);
                for (index, (point, position)) in request.points.iter().zip(positions).enumerate() {
                    entry.movement.set_point_data(
                        index,
                        Some(position),
                        point.radius,
                        point.motion,
                        f32::from(point.speed) / movement::SPEED_SCALE,
                        point.point_type,
                    )?;
                }
                Ok(true)
            }
            Call::MovePause { actor, mode, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let input = self.move_tick_input(id);
                let outcome = match self.actors.get_mut(id) {
                    Some(entry) => entry.movement.move_pause(mode, &input),
                    None => return Ok(false),
                };
                self.drain_move_pause(assets, id, outcome)?;
                Ok(true)
            }
            Call::MoveControl { actor, request, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let Some(source) = request.source else {
                    self.note_once_dynamic(
                        format!("session.movement.mode_unowned:{}", request.mode),
                        "session.movement.mode_unowned",
                        format!(
                            "opcode 0x2a mode {} needs character move's vibration, throw or connect state (actor-commands.md open item 3); movement.rs owns mode 0 only",
                            request.mode
                        ),
                        Some(0x2a),
                    );
                    return Ok(false);
                };
                let (percent, flags) = match source {
                    MoveStartSource::Literal { percent, flags } => (percent, flags),
                    MoveStartSource::EventValue { id: value } => {
                        let percent = script_values
                            .as_deref_mut()
                            .ok_or_else(|| {
                                io::Error::other("movement percentage requires script value owner")
                            })?
                            .get(value as i32)? as i32 as f32;
                        let position = self
                            .actors
                            .get(id)
                            .map(|a| a.placement.position)
                            .unwrap_or_default();
                        (
                            percent,
                            if position.x == 0.0 && position.y == 0.0 && position.z == 0.0 {
                                0x100
                            } else {
                                0x200
                            },
                        )
                    }
                    MoveStartSource::SchedulePercent => {
                        // Command2A debug2F0ED8..2F1078 only consults persons
                        // for mode4; normalize inside its active marker range.
                        let actor = self.actors.get(id).unwrap();
                        let number = actor.number as u16;
                        let position = actor.placement.position;
                        if origin.mode == 4 {
                            if let Some(person) = self.persons.get_mut(number) {
                                let lo = person.percent_bounds[0] as u32;
                                let width = (person.percent_bounds[1] as u32).wrapping_sub(lo);
                                let scaled = person.percent().wrapping_sub(lo).wrapping_mul(10000);
                                let value = scaled.checked_div(width).unwrap_or(u32::MAX);
                                let mut percent = value as f32 / 100.0;
                                let mut flags = if position.x == 0.0
                                    && position.y == 0.0
                                    && position.z == 0.0
                                {
                                    0x100
                                } else {
                                    0x200
                                };
                                if (person.flags[3] >> 1) & 3 == 2 {
                                    person.flags[3] &= !6;
                                    flags |= 1;
                                    if percent < 1.0 {
                                        percent = 1.0;
                                    }
                                }
                                (percent, flags)
                            } else {
                                (0.0, 0)
                            }
                        } else {
                            (0.0, 0)
                        }
                    }
                };
                let input = self.move_tick_input(id);

                let running_motion_word = self
                    .actors
                    .get(id)
                    .and_then(|entry| entry.anim.running())
                    .map_or(0, |block| {
                        (u32::from(block.slot) << 24) | (block.index & 0x00ff_ffff)
                    });
                let outcome = match self.actors.get_mut(id) {
                    Some(entry) => entry.movement.move_start_with_running_word(
                        flags,
                        percent,
                        &input,
                        running_motion_word,
                    ),
                    None => return Ok(false),
                };
                for diagnostic in outcome.diagnostics.iter() {
                    self.note_movement(diagnostic, 0x2a);
                }
                if let Some(teleport) = outcome.teleport
                    && let Some(entry) = self.actors.get_mut(id)
                {
                    entry.set_local_position(Vector3::new(
                        teleport.position[0],
                        teleport.position[1],
                        teleport.position[2],
                    ));
                    let posture = crate::placement::Posture {
                        pitch: teleport.posture[0],
                        yaw: teleport.posture[1],
                        roll: teleport.posture[2],
                    };
                    entry.set_local_posture(posture);

                    entry.rotate.set_chara_posture(posture);
                }
                if outcome.stop_running_animation {
                    // Native virtual stop2B29FC precedes the lasting motion request.
                    self.animation.stop_animation(&mut self.actors, id);
                }
                if let Some(motion) = outcome.motion {
                    self.request_ez_motion(assets, id, motion)?;
                }
                Ok(outcome.result == 0)
            }
            Call::SetCharaPosition { actor, request, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                // USA2D134C: SetCharaPosition takes the point whatever
                // GetPosisionCode30_38 returned.
                let position =
                    self.resolve_position(assets, &request, opcode, script_values.as_deref_mut())?;
                if let Some(entry) = self.actors.get_mut(id) {
                    entry.set_chara_position(position);
                }
                Ok(true)
            }
            Call::MovePosition {
                actor,
                request,
                duration,
                speed_is_distance_rate,
                ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                // USA2D14D0: MovePosition also ignores the resolver's result.
                let target =
                    self.resolve_position(assets, &request, opcode, script_values.as_deref_mut())?;
                let from = self
                    .actors
                    .get(id)
                    .map_or([0.0; 3], |entry| entry.placement.position.as_array());
                let to = target.as_array();
                let (frames, speed) =
                    move_position_timing(from, to, duration, speed_is_distance_rate);
                let result = match self.actors.get_mut(id) {
                    Some(entry) => entry.movement.move_position(from, to, frames, speed),
                    None => return Ok(false),
                };
                Ok(result == 0)
            }
            // Command_2c: CSsfHandler2::SetPersistenceAll (311D50) on the
            // character's handler, or CCharacter::SetPersistenceWithChild
            // (28ABB0), which also walks every child class. The name operand
            // is passed through but SetPersistenceAll searches with NULL.
            Call::SetPersistenceAll { actor, value } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                self.set_actor_persistence(assets, id, value, false)?;
                Ok(true)
            }
            Call::SetPersistenceWithChild { actor, value, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                self.set_actor_persistence(assets, id, value, true)?;
                Ok(true)
            }
            Call::Rotate { actor, request, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let capture = match &request.target {
                    actor_semantics::RotateTarget::Vector(point) => {
                        Some(movement::RotateCapture::Vector(point.as_array()))
                    }
                    actor_semantics::RotateTarget::Character {
                        character,
                        name,
                        offset,
                    } => Some(movement::RotateCapture::Node {
                        target: movement::connect::CaptureTarget::Character {
                            number: character.0 as u16,
                            variant: character.1 as u16,
                        },
                        name: movement::connect::native_name(node_bytes(name)),
                        offset: offset.map_or([0.0; 3], |value| value.as_array()),
                        flags: request.flags as u8,
                    }),
                    actor_semantics::RotateTarget::MapObject { name, offset } => {
                        Some(movement::RotateCapture::Node {
                            target: movement::connect::CaptureTarget::Map,
                            name: movement::connect::native_name(node_bytes(name)),
                            offset: offset.map_or([0.0; 3], |value| value.as_array()),
                            flags: request.flags as u8,
                        })
                    }
                    actor_semantics::RotateTarget::Posture(lanes) => Some(
                        movement::RotateCapture::Posture(crate::placement::Posture {
                            pitch: lanes[0],
                            yaw: lanes[1],
                            roll: lanes[2],
                        }),
                    ),
                    actor_semantics::RotateTarget::SelfCharacter { .. } => {
                        let posture = self
                            .actors
                            .get(id)
                            .map_or_default(|entry| entry.placement.posture);
                        Some(movement::RotateCapture::Posture(posture))
                    }
                    actor_semantics::RotateTarget::Halt => {
                        // Command_2d operation 6 (table 372BB0 entry 6,
                        // 2D1C58..2D1C64): rotate+0x08 = 3, +0x0C = 0. The
                        // body then faces where the left stick points
                        // (BodyRotateProcess 29EE30).
                        if let Some(entry) = self.actors.get_mut(id) {
                            if !entry.rotate.active {
                                entry.rotate.set_chara_posture(entry.local_posture());
                            }
                            entry.rotate.set_stick_turn();
                            entry.rotate_target = None;
                            // 2D1D34..2D1E70: post-process 0 copies +0x20 to
                            // +0x30 and stores +0x40 = 1.0.
                            if request.postprocess == 0 {
                                entry.rotate.snap();
                                entry.set_local_posture(entry.rotate.current);
                            }
                        }
                        return Ok(true);
                    }
                    // The trailing RotateSpeedLimit call still applies.
                    actor_semantics::RotateTarget::None => return Ok(true),

                    actor_semantics::RotateTarget::StandVector {
                        stand,
                        offset,
                        rotate_offset,
                    } => match self.stand_pose(
                        assets,
                        *stand,
                        opcode,
                        script_values.as_deref_mut(),
                    )? {
                        Some(pose) => {
                            let mut point = pose.authored;
                            if let Some(offset) = offset {
                                let offset = if *rotate_offset {
                                    let matrix =
                                        crate::dynamics::root_matrix(pose.rotation, [0.0; 3]);
                                    crate::dynamics::transform_direction(&matrix, offset.as_array())
                                } else {
                                    offset.as_array()
                                };
                                for (lane, value) in point.iter_mut().enumerate() {
                                    *value += offset.get(lane).copied().unwrap_or_default();
                                }
                            }
                            Some(movement::RotateCapture::Vector(point))
                        }
                        None => return Ok(false),
                    },
                    actor_semantics::RotateTarget::StandPosture { stand } => {
                        match self.stand_pose(
                            assets,
                            *stand,
                            opcode,
                            script_values.as_deref_mut(),
                        )? {
                            Some(pose) => {
                                let mut lanes = pose.rotation;
                                for (lane, value) in lanes.iter_mut().enumerate() {
                                    if request.flags & (1 << lane) == 0 {
                                        *value = 0.0;
                                    }
                                }
                                Some(movement::RotateCapture::Posture(
                                    crate::placement::Posture {
                                        pitch: lanes[0],
                                        yaw: lanes[1],
                                        roll: lanes[2],
                                    },
                                ))
                            }
                            None => return Ok(false),
                        }
                    }
                    actor_semantics::RotateTarget::CharacterDiffer { character } => {
                        Some(movement::RotateCapture::Differ {
                            character: character.0,
                            variant: character.1,
                            lanes: request.flags as u8 & 7,
                        })
                    }
                };
                let Some(capture) = capture else {
                    self.note_once_dynamic(
                        format!(
                            "session.actor.rotate_target_unresolved:{:?}",
                            request.target
                        ),
                        "session.actor.rotate_target_unresolved",
                        format!(
                            "opcode 0x2d operation {} reaches {:?} in the table; this target needs a map stand/object source the session has not published, so character rotate retains its previous posture",
                            request.operation, request.target
                        ),
                        Some(0x2d),
                    );
                    return Ok(false);
                };
                if let Some(entry) = self.actors.get_mut(id) {
                    let current = entry.local_posture();
                    entry.rotate.arm(
                        capture,
                        request.duration,
                        request.flags as u8 & 7,
                        crate::placement::Posture {
                            pitch: request.euler[0],
                            yaw: request.euler[1],
                            roll: request.euler[2],
                        },
                        current,
                    );

                    if let Some(movement::RotateCapture::Posture(posture)) =
                        entry.rotate.capture.as_ref()
                    {
                        entry.rotate.set_resolved_target(*posture);
                    }
                    entry.rotate_target = Some(entry.rotate.target);
                }

                self.refresh_rotation_capture(assets, id)?;
                if let Some(target) = self.resolve_rotate_target(id)
                    && let Some(entry) = self.actors.get_mut(id)
                {
                    entry.rotate.set_resolved_target(target);
                    entry.rotate_target = Some(entry.rotate.target);
                }
                // Every SetTarget setter immediately calls BodyRotateProcess.
                // Capture2919FC..291A08 consumes gfSyncCount on this sample,
                // including the one-frame snap form; indefinite capture has
                // its native no-decrement bit and therefore no timer here.
                let sync = self.game_speed * self.policy.frame_scale;
                if let Some(entry) = self.actors.get_mut(id)
                    && let Some(remaining) = entry.rotate.duration.as_mut()
                {
                    *remaining -= sync;
                }
                if request.postprocess == 0
                    && let Some(entry) = self.actors.get_mut(id)
                {
                    entry.rotate.snap();
                    entry.set_local_posture(entry.rotate.current);
                }
                Ok(true)
            }
            Call::RotateSpeedLimit {
                actor,
                speed,
                frames,
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                self.apply_rotate_speed_limit(id, Some((speed, frames)));
                Ok(true)
            }
            Call::MoveVibration { actor, params, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                match self.actors.get_mut(id) {
                    Some(entry) => Ok(entry.movement.vibration_position(params)),
                    None => Ok(false),
                }
            }
            Call::MoveStraight { actor, params, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                match self.actors.get_mut(id) {
                    Some(entry) => Ok(entry.movement.straight_move(params)),
                    None => Ok(false),
                }
            }
            Call::CatchCameraPosition { actor, lanes, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let Some(entry) = self.actors.get_mut(id) else {
                    return Ok(false);
                };
                entry
                    .movement
                    .catch_camera_position(movement::catch_camera_params(lanes));
                Ok(true)
            }
            Call::MoveThrow { actor, lanes, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let Some(entry) = self.actors.get_mut(id) else {
                    return Ok(false);
                };

                let posture = entry.local_posture();
                // Command_2a USA2D2918..2D29BC: CQuaternion::GetLookAtVector
                // 1E9720 of the model object's posture.
                let look = movement::quaternion_look_at_vector(crate::dynamics::root_quaternion([
                    posture.pitch,
                    posture.yaw,
                    posture.roll,
                ]));
                let heading = movement::throw_heading(look);
                let params =
                    movement::throw_set_param(0, heading, lanes[0], lanes[1], lanes[2], lanes[3]);
                Ok(entry.movement.throw_position(params))
            }
            Call::MoveThrowToPoint {
                actor,
                flags,
                speed,
                rise,
                point,
                ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let Some(entry) = self.actors.get_mut(id) else {
                    return Ok(false);
                };
                let target = movement::throw_target(point, entry.local_position().as_array());
                let params =
                    movement::throw_set_param_to_point(0, target, flags & 1 != 0, speed, rise, 0.5);
                Ok(entry.movement.throw_position_to_point(params))
            }
            Call::RotatePostProcess { actor, request, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                if let actor_semantics::RotatePostProcess::MovePosture {
                    frames, controller, ..
                } = request
                    && let Some(entry) = self.actors.get_mut(id)
                {
                    match controller {
                        movement::PostureController::Linear => entry.rotate.timed_linear(frames),
                        movement::PostureController::Hermite => entry.rotate.timed_hermite(frames),
                        _ => return Ok(false),
                    }
                    return Ok(true);
                }
                Ok(matches!(
                    request,
                    actor_semantics::RotatePostProcess::Product
                        | actor_semantics::RotatePostProcess::None
                ))
            }
            Call::SetNodePosture { .. } => Ok(true),
            Call::HeadLook { actor, command, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                self.apply_head_look(id, &command);
                Ok(true)
            }
            Call::CaptureInitialize {
                target,
                reset_rotation,
            } => {
                // The zero-frame reset emits no following rotation request.
                if reset_rotation
                    && let Target::Rotate(actor) = target
                    && let Some(id) = self.resolve_ref(actor, *created)
                    && let Some(entry) = self.actors.get_mut(id)
                {
                    entry.rotate.reset();
                    entry.rotate_target = None;
                }
                Ok(true)
            }
            Call::SetEyeBallNumber { actor, number, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                if let Some(entry) = self.actors.get_mut(id) {
                    entry.face.eyeball = Some(number);
                    let _ = entry.head_look.eye.set_eye_ball_no(number);
                }
                Ok(true)
            }
            Call::SetEyeMoveType { actor, kind, .. } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                if let Some(entry) = self.actors.get_mut(id) {
                    entry.face.eye_move_type = Some(kind);
                    entry.head_look.eye.set_eye_move_type(kind);
                }
                Ok(true)
            }
            Call::SetEyeMoveManual {
                actor,
                direction,
                speed,
                ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                if let Some(entry) = self.actors.get_mut(id) {
                    entry.face.eye_manual = Some([direction[0], direction[1], speed]);
                    entry.head_look.eye.set_eye_move_manual(direction, speed);
                }
                Ok(true)
            }

            Call::BlinkControl {
                actor,
                mode,
                duration,
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                if let Some(entry) = self.actors.get_mut(id) {
                    entry.face.blink = Some(mode);
                }
                // USA2D053C: the script blink speed reaches BlinkControll.
                self.faces.route_blink(id, mode, duration);
                // CExpressionControl::BlinkControll stores gdwFastRandomSeed
                // (0x37EDE0) in place (USA2AF31C, 2AF3E8, 2AF514); publish the word to the particle
                // mirror now so no later consumer of this Run starts from the
                // word before this draw.
                self.particles
                    .random_mut()
                    .set_fast_state(self.faces.fast_random_state());
                Ok(true)
            }
            Call::MouthControl {
                actor,
                kind,
                first,
                second,
                ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                if let Some(entry) = self.actors.get_mut(id) {
                    entry.face.mouth = Some((kind, first, second));
                }
                self.faces.route_mouth(id, kind, first, second);
                Ok(true)
            }
            Call::QueryNode {
                actor,
                name,
                query:
                    query @ (actor_semantics::NodeQuery::WorldPosition(_)
                    | actor_semantics::NodeQuery::LocalPosition(_)
                    | actor_semantics::NodeQuery::WorldEuler(_)
                    | actor_semantics::NodeQuery::LocalEuler(_)),
                combine,
                value_id,
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let Some(vector) = self.query_node_transform(assets, id, name, query)? else {
                    return Ok(false);
                };
                let Some(values) = script_values else {
                    return Ok(false);
                };
                use actor_semantics::NodeQuery;
                let (axis, angular) = match query {
                    NodeQuery::WorldPosition(axis) | NodeQuery::LocalPosition(axis) => {
                        (axis, false)
                    }
                    NodeQuery::WorldEuler(axis) | NodeQuery::LocalEuler(axis) => (axis, true),
                    _ => unreachable!(),
                };
                let w = if angular {
                    values.stand_vectors().1[3]
                } else {
                    1.0
                };
                values.write_slot_field(
                    if angular { 0x70 } else { 0x60 },
                    FieldValue::Vec4([vector[0], vector[1], vector[2], w]),
                );
                let scalar = vector[usize::from(axis)];
                let result = if angular {
                    (180.0 * scalar) / std::f32::consts::PI
                } else {
                    scalar
                } as i32;
                let previous = if combine == actor_semantics::QueryCombine::Replace {
                    0
                } else {
                    values.get(i32::from(value_id))? as i32
                };
                values.set(
                    i32::from(value_id),
                    combine_node_query(combine, previous, result) as u32,
                );
                Ok(true)
            }
            Call::QueryNode {
                actor,
                name,
                query: actor_semantics::NodeQuery::AnimationSignal,
                combine,
                value_id,
                ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let name = node_bytes(&name);
                let Some(graph) = self.attach_graph(assets, id)? else {
                    return Ok(false);
                };
                // Command36 resolves the named FSS object before querying its
                // bound controller. A missing object leaves the destination alone.
                let end = name.iter().position(|b| *b == 0).unwrap_or(name.len());
                let resolved = if end == 0 {
                    self.attach_graphs[graph].names.first().copied()
                } else {
                    self.attach_graphs[graph]
                        .names
                        .iter()
                        .find(|candidate| {
                            let n = candidate
                                .iter()
                                .position(|b| *b == 0)
                                .unwrap_or(candidate.len());
                            candidate[..n] == name[..end]
                        })
                        .copied()
                };
                let Some(name) = resolved else {
                    return Ok(false);
                };
                let entry = self.actors.get(id).expect("resolved actor");
                let signal = if let Some(clip) = entry.animation.clip {
                    // Clone controllers retain the source interface, while
                    // named destination resolution above remains clone-local.
                    let source = entry
                        .animation
                        .clone_source
                        .and_then(|source| self.actors.get(source))
                        .unwrap_or(entry);
                    source
                        .animation
                        .controller_source(clip)
                        .signal(assets, clip, &name, entry.anim.counter())?
                        .map_or(0.0, |value| value + 0.01)
                } else {
                    0.0
                };
                // USA 0x28D8D0..E8 adds 0.01 before Command36's truncation;
                // debug 0x2EE078..130 then combines and writes to this SCR_DATA.
                let mut result = signal as i32;
                let Some(values) = script_values else {
                    return Ok(false);
                };
                if combine != actor_semantics::QueryCombine::Replace {
                    let previous = values.get(i32::from(value_id))? as i32;
                    result = combine_node_query(combine, previous, result);
                }
                values.set(i32::from(value_id), result as u32);
                Ok(true)
            }
            Call::QueryNode {
                actor,
                name,
                query,
                combine,
                value_id,
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                // USA2CF9E8..2CFA2C: a NULL name queries CCharacter+5C, which
                // CCharacter::Create (28BCEC) always allocates. A named node
                // SearchName misses returns -1 before any write.
                let mut node = None;
                if !matches!(name, actor_semantics::NodeName::None) {
                    let name = node_bytes(&name);
                    let Some(graph) = self.attach_graph(assets, id)? else {
                        return Ok(false);
                    };
                    let end = name.iter().position(|b| *b == 0).unwrap_or(name.len());
                    let found = self.attach_graphs[graph]
                        .names
                        .iter()
                        .position(|candidate| {
                            let n = candidate
                                .iter()
                                .position(|b| *b == 0)
                                .unwrap_or(candidate.len());
                            candidate[..n] == name[..end]
                        });
                    let Some(found) = found else {
                        return Ok(false);
                    };
                    node = Some(found);
                }
                // Selectors 13 and 15+ keep the result at 0 (2CFA38). Selector
                // 0 reads the object's +6C & 0x41 (2CFA58..2CFA74), CCharacter+5C
                // for a NULL name (world/draw_flags.rs).
                let result = if matches!(query, actor_semantics::NodeQuery::DrawFlags) {
                    i32::from(self.object_draw_flags(assets, id, node)? & 0x41 != 0)
                } else {
                    0
                };
                let Some(values) = script_values else {
                    return Ok(false);
                };
                let previous = if combine == actor_semantics::QueryCombine::Replace {
                    0
                } else {
                    values.get(i32::from(value_id))? as i32
                };
                values.set(
                    i32::from(value_id),
                    combine_node_query(combine, previous, result) as u32,
                );
                Ok(true)
            }
            Call::Particle {
                actor,
                name,
                id,
                position,
                ..
            } => {
                let Some(target) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                let name = match name {
                    actor_semantics::NodeName::Inline(bytes)
                    | actor_semantics::NodeName::Default(bytes) => Some(bytes),
                    actor_semantics::NodeName::None => None,
                };

                // USA2CEE78: Command38 emits at the resolved point, the
                // origin when the source character is not live.
                let point = Some(self.resolve_position(
                    assets,
                    &position,
                    opcode,
                    script_values.as_deref_mut(),
                )?);
                self.particle_control(
                    assets,
                    target,
                    name,
                    id,
                    point,
                    script_values.map(|values| values.shared_random()),
                )
            }
            Call::EventLeaveEnterAll { .. } => {
                let mut manager = std::mem::take(&mut self.event_leave);
                manager.enter_all(&mut self.actors);
                self.event_leave = manager;
                Ok(true)
            }
            Call::EventLeaveCharacter {
                character, release, ..
            } => {
                let mut manager = std::mem::take(&mut self.event_leave);
                manager.script_list_write(&mut self.actors, character.0, character.1, release);
                self.event_leave = manager;
                Ok(true)
            }
            Call::CharacterFlag {
                actor, bit, set, ..
            } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };

                if bit == 2 {
                    if let Some(entry) = self.actors.get_mut(id) {
                        entry.kick_contact = set;
                    }
                    Ok(true)
                } else if bit == 3 {
                    if let Some(entry) = self.actors.get_mut(id) {
                        entry.event_leave_hold = set;
                    }
                    Ok(true)
                } else if bit == 4 {
                    if let Some(entry) = self.actors.get_mut(id) {
                        entry.reaction_disabled = set;
                    }
                    Ok(true)
                } else {
                    self.note_once_dynamic(
                        format!("session.actor.character_flag:{bit}"),
                        "session.actor.character_flag",
                        format!("Command A0 wrote character+0x0C bit {bit}; only event-leave bit 3 has a runtime consumer"),
                        Some(0xa0),
                    );
                    Ok(false)
                }
            }
            Call::StrongMotionBlend { actor, value } => {
                let Some(id) = self.resolve_ref(actor, *created) else {
                    return Ok(false);
                };
                // `dynamics.md`'s `Tick::command_serial`: the wrapper writes a
                // **timer**, not an interpolation amount, and a change re-arms
                // every manager's strong-blend timer. An actor whose package
                // resolved no NDNC records the request and says so.
                let Some(entry) = self.actors.get_mut(id) else {
                    return Ok(false);
                };
                entry.dynamics_blend_serial = entry.dynamics_blend_serial.wrapping_add(1);
                entry.dynamics_blend_frames = value;
                let armed = entry.dynamics.is_some();
                if !armed {
                    self.note_once(
                        "session.dynamics.strong_blend_no_rig",
                        format!(
                            "The strong motion blend command arms the dynamics blend timer; this actor's package resolved no dynamics manager, so the request is recorded and no timer exists to re-arm"
                        ),
                        Some(0x3b),
                    );
                }
                Ok(armed)
            }
            Call::AttachLifeFlag {
                character, group, ..
            } => Ok(self.attach_life_flag_record(character.0, character.1, group)),
            Call::CharaPutQuery {
                query,
                group,
                value_id,
                ..
            } => {
                // USA2DD0F4..2DD0FC: without CharaPut submanager 2 (battle)
                // E1 returns before writing its destination.
                if !self.chara_put_manager.registered() {
                    return Ok(true);
                }
                let Some(values) = script_values.as_deref_mut() else {
                    return Ok(false);
                };
                let groups = assets
                    .chara_put_groups()?
                    .map(|bytes| super::chara_put_groups::parse(&bytes))
                    .transpose()?
                    .unwrap_or_default();
                let record = groups.iter().find(|record| record.number == group);
                let result = record.map_or(0, |record| match query {
                    actor_semantics::CharaPutQuery::Total => record.flags.len() as u32,
                    actor_semantics::CharaPutQuery::Live => {
                        super::chara_put_groups::live(record, values.flags()) as u32
                    }
                    actor_semantics::CharaPutQuery::DefaultLive => u32::from(record.default_live),
                    actor_semantics::CharaPutQuery::Zero => 0,
                });
                values.set(i32::from(value_id), result);
                Ok(true)
            }
            Call::SetGroupLiveFlagNumber {
                group, value_id, ..
            } => {
                // USA2DD054..2DD05C: without submanager 2 E2 changes no flag
                // and reads no value.
                if !self.chara_put_manager.registered() {
                    return Ok(true);
                }
                let Some(values) = script_values.as_deref_mut() else {
                    return Ok(false);
                };
                let wanted = values.get(i32::from(value_id))? as i32;
                let Some(bytes) = assets.chara_put_groups()? else {
                    return Ok(false);
                };
                let groups = super::chara_put_groups::parse(&bytes)?;
                let Some(record) = groups.iter().find(|record| record.number == group) else {
                    return Ok(true);
                };
                let mut flags = values.flags().clone();
                super::chara_put_groups::set(record, wanted, &mut flags, |n| {
                    values.random_bounded(n)
                });
                for id in &record.flags {
                    values.set_flag(u32::from(*id), flags.get(u32::from(*id)));
                }
                Ok(true)
            }
        }
    }
}

fn move_position_timing(
    from: [f32; 3],
    to: [f32; 3],
    authored: u16,
    speed_is_distance_rate: bool,
) -> (f32, f32) {
    // CRadiScript::Command_30 2D13E4..2D1474: `sub.s` current - target, the
    // VU0 length (`vaddq.x` 0 + Q), `div.s` by cvt.s.w(authored).
    let authored = f32::from(authored);
    let frames = if speed_is_distance_rate {
        use crate::fall_control::ee;
        let delta = [
            ee::sub(from[0], to[0]),
            ee::sub(from[1], to[1]),
            ee::sub(from[2], to[2]),
        ];
        ee::div(crate::vu0::add(0.0, movement::length3(delta)), authored)
    } else {
        authored
    };
    (frames, 1.0)
}

fn combine_node_query(combine: actor_semantics::QueryCombine, previous: i32, result: i32) -> i32 {
    use actor_semantics::QueryCombine;
    match combine {
        QueryCombine::Replace => result,
        QueryCombine::Add => previous.wrapping_add(result),
        QueryCombine::ReverseSubtract => previous.wrapping_sub(result),
        QueryCombine::Multiply => previous.wrapping_mul(result),
        QueryCombine::Divide if result != 0 => previous.wrapping_div(result),
        QueryCombine::Modulo if result != 0 => previous.wrapping_rem(result),
        QueryCombine::And => previous & result,
        QueryCombine::Or => previous | result,
        QueryCombine::Divide | QueryCombine::Modulo => result,
    }
}

/// `NodeName` as the sixteen bytes an attachment stores.
fn node_bytes(name: &actor_semantics::NodeName) -> [u8; 16] {
    match name {
        actor_semantics::NodeName::Inline(bytes) | actor_semantics::NodeName::Default(bytes) => {
            *bytes
        }
        actor_semantics::NodeName::None => [0u8; 16],
    }
}

impl World {
    pub(super) fn auto_rate_targets(
        &self,
        root: ActorId,
        with_children: bool,
        with_clones: bool,
    ) -> Vec<ActorId> {
        fn visit(
            actors: &ActorStore,
            id: ActorId,
            with_children: bool,
            with_clones: bool,
            primaries: &mut Vec<ActorId>,
            targets: &mut Vec<ActorId>,
        ) {
            if primaries.contains(&id) || primaries.len() >= crate::actors::ACTOR_SLOTS {
                return;
            }
            primaries.push(id);
            targets.push(id);
            if with_clones {
                for clone in actors.iter().filter(|actor| actor.clone_of == Some(id)) {
                    if !targets.contains(&clone.id) {
                        targets.push(clone.id);
                    }
                }
            }
            if with_children {
                let children =
                    actors
                        .iter()
                        .filter_map(|actor| match actor.attachment {
                            Some(crate::placement::Attachment::CharacterBone {
                                parent, ..
                            }) if parent == id => Some(actor.id),
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                for child in children {
                    visit(actors, child, true, with_clones, primaries, targets);
                }
            }
        }
        let mut primaries = Vec::new();
        let mut targets = Vec::new();
        visit(
            &self.actors,
            root,
            with_children,
            with_clones,
            &mut primaries,
            &mut targets,
        );
        targets
    }
    fn auto_rate_visibility_nodes(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        name: &actor_semantics::NodeName,
        flags: u32,
        finding: &'static str,
    ) -> io::Result<Option<Vec<u32>>> {
        let Some((disk, selector)) = self.actors.get(actor).and_then(|actor| {
            actor
                .data_attached
                .then(|| (actor.file.map(|file| file.disk), actor.modelling_selector))
        }) else {
            return Ok(Some(Vec::new()));
        };
        let needle = node_bytes(name);
        let length = needle.iter().position(|byte| *byte == 0).unwrap_or(16);
        let exclude = flags & 0x0400_0000 != 0;
        if length == 0 && exclude {
            return Ok(Some(Vec::new()));
        }
        let Some(disk) = disk else {
            if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                return Err(crate::accuracy::UnsupportedBehavior::new(
                    finding,
                    "character visibility handler lacks its selected model source",
                    self.tick,
                )
                .into_error());
            }
            return Ok(None);
        };
        let Some(layout) = assets.actor_auto_rate_layout(disk, selector)? else {
            if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                return Err(crate::accuracy::UnsupportedBehavior::new(
                    finding,
                    "character visibility selected model layout is unavailable",
                    self.tick,
                )
                .into_error());
            }
            self.note_once_dynamic(
                format!("session.actor.visibility_layout_unowned:{}", disk.0),
                "session.actor.visibility_layout_unowned",
                format!(
                    "opcode 0x32 visibility layout unavailable for disk {} (play visibility anim)",
                    disk.0
                ),
                Some(0x32),
            );
            return Ok(None);
        };
        let selected = layout.select_visibility(needle, flags).map_err(|gap| {
            crate::accuracy::UnsupportedBehavior::new(
                finding,
                format!(
                    "visibility node {} class {}/{} has unqualified object lifetime",
                    gap.ordinal, gap.category, gap.node_type
                ),
                self.tick,
            )
            .into_error()
        })?;
        if !selected.is_empty() {
            crate::animation_driver::AnimationDriver::prepare_colour_model(
                &mut self.actors,
                assets,
                actor,
            )?;
        }
        if selected
            .iter()
            .any(|&index| layout.nodes[index as usize].node_type == 10)
        {
            let state = self
                .actors
                .get(actor)
                .and_then(|actor| actor.animation.colours.as_ref())
                .ok_or_else(|| {
                    crate::accuracy::UnsupportedBehavior::new(
                        finding,
                        "visibility particle-engine binding is unavailable",
                        self.tick,
                    )
                    .into_error()
                })?;
            let mut bound = Vec::with_capacity(selected.len());
            for index in selected {
                if layout.nodes[index as usize].node_type != 10
                    || state
                        .renderer_node_binding(index as usize)
                        .map_err(|reason| {
                            crate::accuracy::UnsupportedBehavior::new(finding, reason, self.tick)
                                .into_error()
                        })?
                        .is_some()
                {
                    bound.push(index);
                }
            }
            return Ok(Some(bound));
        }
        Ok(Some(selected))
    }

    fn auto_rate_object_targets(
        &mut self,
        assets: &mut dyn EventAssets,
        targets: &[ActorId],
        name: &actor_semantics::NodeName,
        flags: u32,
        channel: crate::commands::actor_requests::AutoRateChannel,
    ) -> io::Result<Vec<(ActorId, Option<Vec<u32>>)>> {
        let mut selected = Vec::new();
        for &id in targets {
            let Some(actor) = self.actors.get(id) else {
                continue;
            };
            if !actor.data_attached || (node_bytes(name)[0] == 0 && flags & 0x0400_0000 != 0) {
                selected.push((id, Some(Vec::new())));
                continue;
            }
            let layout = if let Some(file) = actor.file {
                assets.actor_auto_rate_layout(file.disk, actor.modelling_selector)?
            } else {
                None
            };
            if let Some(layout) = layout {
                let nodes = layout.select_for(node_bytes(name), flags, channel).map_err(|gap|
                    crate::accuracy::UnsupportedBehavior::new("AM04",
                        format!("character AutoRate node {} class {}/{} lacks a qualified destination",
                            gap.ordinal, gap.category, gap.node_type), self.tick).into_error())?;
                if nodes.is_empty() {
                    selected.push((id, Some(nodes)));
                    continue;
                }
                let nodes = if matches!(
                    channel,
                    crate::commands::actor_requests::AutoRateChannel::ColorRate
                        | crate::commands::actor_requests::AutoRateChannel::Transparent
                        | crate::commands::actor_requests::AutoRateChannel::PaletteMorph
                ) {
                    crate::animation_driver::AnimationDriver::prepare_colour_model(
                        &mut self.actors,
                        assets,
                        id,
                    )?;
                    if channel == crate::commands::actor_requests::AutoRateChannel::PaletteMorph
                        && !self
                            .actors
                            .get(id)
                            .unwrap()
                            .animation
                            .texture_modifiers
                            .installed()
                    {
                        return Err(crate::accuracy::UnsupportedBehavior::new(
                            "AM04",
                            "character palette rate lacks selected-model texture ownership",
                            self.tick,
                        )
                        .into_error());
                    }
                    let state = self
                        .actors
                        .get(id)
                        .and_then(|actor| actor.animation.colours.as_ref())
                        .ok_or_else(|| {
                            crate::accuracy::UnsupportedBehavior::new(
                                "AM04",
                                "character AutoRate live renderer owner is unavailable",
                                self.tick,
                            )
                            .into_error()
                        })?;
                    let mut resolved = Vec::new();
                    for node in nodes {
                        if let Some(target) =
                            state
                                .renderer_node_binding(node as usize)
                                .map_err(|reason| {
                                    crate::accuracy::UnsupportedBehavior::new(
                                        "AM04", reason, self.tick,
                                    )
                                    .into_error()
                                })?
                        {
                            resolved.push(target as u32);
                        }
                    }
                    resolved
                } else {
                    nodes
                };
                selected.push((id, Some(nodes)));
            } else if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                return Err(crate::accuracy::UnsupportedBehavior::new(
                    "AM04",
                    format!(
                        "actor slot {} character AutoRate model layout is unavailable",
                        id.index
                    ),
                    self.tick,
                )
                .into_error());
            } else {
                selected.push((id, None));
            }
        }
        Ok(selected)
    }

    /// PlayPaletteMorphAnim on each target. A colour model publishes per-node
    /// rates through its texture modifiers; other models keep one whole rate.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn play_palette_morph_targets(
        &mut self,
        assets: &mut dyn EventAssets,
        targets: &[ActorId],
        name: &actor_semantics::NodeName,
        flags: u32,
        index: u32,
        duration: f32,
        from: Option<f32>,
        to: f32,
    ) -> io::Result<bool> {
        let selected = self.auto_rate_object_targets(
            assets,
            targets,
            name,
            flags,
            crate::commands::actor_requests::AutoRateChannel::PaletteMorph,
        )?;
        let mut applied = false;
        for (target, nodes) in selected {
            if let Some(actor) = self.actors.get_mut(target) {
                applied |= nodes.is_some();
                applied |= match nodes {
                    Some(nodes) => {
                        let mut changed = false;
                        for node in nodes {
                            let current = super::auto_rate_colour::palette_value(
                                actor, node, index, self.tick,
                            )?;
                            actor
                                .auto_rate
                                .sync_node_palette_value(node, index, current);
                            let wrote = actor.auto_rate.play_palette_morph_nodes(
                                &[node],
                                flags,
                                index,
                                duration,
                                from,
                                to,
                            );
                            if wrote && duration <= 0.0 {
                                let value = actor.auto_rate.named_rate(node).unwrap().value(index);
                                super::auto_rate_colour::publish_palette(
                                    actor, node, index, value, self.tick,
                                )?;
                            }
                            changed |= wrote;
                        }
                        changed
                    }
                    None if matches!(name, actor_semantics::NodeName::None) => actor
                        .auto_rate
                        .play_palette_morph(flags, index, duration, from, to),
                    None => false,
                };
            }
        }
        Ok(applied)
    }

    /// Reports a qualified native consumer, including its unchanged-value and
    /// empty-selection early-outs. It does not report whether a value changed.
    pub(super) fn apply_auto_rate(
        &mut self,
        assets: &mut dyn EventAssets,
        target: crate::commands::actor_semantics::ActorRef,
        actions: &[crate::commands::actor_requests::AutoRateAction],
        created: Option<ActorId>,
    ) -> io::Result<bool> {
        use crate::commands::actor_requests::{AutoRateAction, AutoRateChannel, AutoRateValue};
        let Some(id) = self.resolve_ref(target, created) else {
            return Ok(false);
        };
        let mut applied = false;
        for action in actions {
            let (with_children, with_clones) = match action {
                AutoRateAction::Play(play) => (play.with_child, play.flags & 0x0001_0000 != 0),
                AutoRateAction::Stop(stop) => (stop.with_child, true),
            };
            let targets = self.auto_rate_targets(id, with_children, with_clones);
            match action {
                AutoRateAction::Play(play) if play.channel == AutoRateChannel::PaletteMorph => {
                    let (Some(index), AutoRateValue::Scalar(to)) = (play.palette, play.to) else {
                        continue;
                    };

                    let from = match play.from {
                        Some(AutoRateValue::Scalar(value)) => Some(value),
                        _ => None,
                    };
                    applied |= self.play_palette_morph_targets(
                        assets,
                        &targets,
                        &play.name,
                        play.flags,
                        index,
                        play.duration,
                        from,
                        to,
                    )?;
                }
                AutoRateAction::Stop(stop) if stop.channel == AutoRateChannel::PaletteMorph => {
                    let index = stop.mode.filter(|mode| *mode >= 0).map(|mode| mode as u32);
                    for target in &targets {
                        if let Some(actor) = self.actors.get_mut(*target) {
                            actor.auto_rate.stop(index);
                            applied = true;
                        }
                    }
                }

                AutoRateAction::Play(play) if play.channel == AutoRateChannel::ColorRate => {
                    let AutoRateValue::Vector(to) = play.to else {
                        continue;
                    };
                    let to = to.as_array();

                    let from = match play.from {
                        Some(AutoRateValue::Vector(value)) => Some(value.as_array()),
                        _ => None,
                    };

                    let index = u32::from(play.mode.unwrap_or(0));
                    let selected = self.auto_rate_object_targets(
                        assets,
                        &targets,
                        &play.name,
                        play.flags,
                        play.channel,
                    )?;
                    for (target, nodes) in selected {
                        if let Some(actor) = self.actors.get_mut(target) {
                            applied |= nodes.is_some();
                            applied |= match nodes {
                                Some(nodes) => {
                                    let mut changed = false;
                                    for node in nodes {
                                        if index == 0 {
                                            let rgba = actor
                                                .animation
                                                .colours
                                                .as_ref()
                                                .unwrap()
                                                .colour_value_for_node(node as usize)
                                                .map_err(|reason| {
                                                    crate::accuracy::UnsupportedBehavior::new(
                                                        "AM04", reason, self.tick,
                                                    )
                                                    .into_error()
                                                })?;
                                            actor
                                                .auto_rate
                                                .sync_node_colour_value(node, index, rgba);
                                        }
                                        let wrote = actor.auto_rate.play_colour_rate_nodes(
                                            &[node],
                                            play.flags,
                                            index,
                                            play.duration,
                                            from,
                                            to,
                                        );
                                        if wrote && index == 0 && play.duration <= 0.0 {
                                            super::auto_rate_colour::publish(
                                                actor, node, true, false, self.tick,
                                            )?;
                                        }
                                        changed |= wrote;
                                    }
                                    changed
                                }
                                None if matches!(play.name, actor_semantics::NodeName::None) => {
                                    actor.auto_rate.play_colour_rate(
                                        play.flags,
                                        index,
                                        play.duration,
                                        from,
                                        to,
                                    )
                                }
                                None => false,
                            };
                        }
                    }
                }
                AutoRateAction::Stop(stop) if stop.channel == AutoRateChannel::ColorRate => {
                    let index = stop.mode.filter(|mode| *mode >= 0).map(|mode| mode as u32);
                    for target in &targets {
                        if let Some(actor) = self.actors.get_mut(*target) {
                            actor.auto_rate.stop_colour_rate(index);
                            applied = true;
                        }
                    }
                }

                AutoRateAction::Play(play) if play.channel == AutoRateChannel::Transparent => {
                    let AutoRateValue::Scalar(to) = play.to else {
                        continue;
                    };

                    let from = match play.from {
                        Some(AutoRateValue::Scalar(value)) => Some(value),
                        _ => None,
                    };

                    let index = u32::from(play.mode.unwrap_or(0));
                    let selected = self.auto_rate_object_targets(
                        assets,
                        &targets,
                        &play.name,
                        play.flags,
                        play.channel,
                    )?;
                    for (target, nodes) in selected {
                        if let Some(actor) = self.actors.get_mut(target) {
                            applied |= nodes.is_some();
                            applied |= match nodes {
                                Some(nodes) => {
                                    let mut changed = false;
                                    for node in nodes {
                                        if index == 0 {
                                            let rgba = actor
                                                .animation
                                                .colours
                                                .as_ref()
                                                .unwrap()
                                                .colour_value_for_node(node as usize)
                                                .map_err(|reason| {
                                                    crate::accuracy::UnsupportedBehavior::new(
                                                        "AM04", reason, self.tick,
                                                    )
                                                    .into_error()
                                                })?;
                                            actor
                                                .auto_rate
                                                .sync_node_colour_value(node, index, rgba);
                                        }
                                        let wrote = actor.auto_rate.play_transparency_nodes(
                                            &[node],
                                            play.flags,
                                            index,
                                            play.duration,
                                            from,
                                            to,
                                        );
                                        if wrote && index == 0 && play.duration <= 0.0 {
                                            super::auto_rate_colour::publish(
                                                actor, node, false, true, self.tick,
                                            )?;
                                        }
                                        changed |= wrote;
                                    }
                                    changed
                                }
                                None if matches!(play.name, actor_semantics::NodeName::None) => {
                                    actor.auto_rate.play_transparency(
                                        play.flags,
                                        index,
                                        play.duration,
                                        from,
                                        to,
                                    )
                                }
                                None => false,
                            };
                        }
                    }
                }
                AutoRateAction::Stop(stop) if stop.channel == AutoRateChannel::Transparent => {
                    let index = stop.mode.filter(|mode| *mode >= 0).map(|mode| mode as u32);
                    for target in &targets {
                        if let Some(actor) = self.actors.get_mut(*target) {
                            actor.auto_rate.stop_transparency(index);
                            applied = true;
                        }
                    }
                }
                AutoRateAction::Play(play) if play.channel == AutoRateChannel::Scale => {
                    let AutoRateValue::Vector(to) = play.to else {
                        continue;
                    };
                    let from = match play.from {
                        Some(AutoRateValue::Vector(value)) => Some(value.as_array()),
                        _ => None,
                    };
                    for target in &targets {
                        let Some(nodes) = self.auto_rate_visibility_nodes(
                            assets, *target, &play.name, play.flags, "AM20",
                        )?
                        else {
                            continue;
                        };
                        // USA26F3E0 returns normally with no selected node;
                        // PlayScaleAnim also accepts an unchanged endpoint.
                        applied = true;
                        if nodes.is_empty() {
                            continue;
                        }
                        super::auto_rate_scale::prepare(
                            &mut self.actors,
                            assets,
                            *target,
                            self.tick,
                            &nodes,
                        )?;
                        if let Some(actor) = self.actors.get_mut(*target) {
                            for node in nodes {
                                let live = super::auto_rate_scale::current(actor, node, self.tick)?;
                                actor.auto_rate.sync_node_scale_value(node, live);
                                if actor.auto_rate.play_scale_nodes(
                                    &[node],
                                    play.flags,
                                    play.duration,
                                    from,
                                    to.as_array(),
                                ) {
                                    if play.duration <= 0.0 {
                                        let value = actor
                                            .auto_rate
                                            .node_scales()
                                            .iter()
                                            .find(|row| row.node == node)
                                            .expect("played scale row")
                                            .value;
                                        super::auto_rate_scale::publish(
                                            actor, node, value, self.tick,
                                        )?;
                                    }
                                    applied = true;
                                }
                            }
                        }
                    }
                }
                AutoRateAction::Stop(stop) if stop.channel == AutoRateChannel::Scale => {
                    for target in &targets {
                        if let Some(actor) = self.actors.get_mut(*target) {
                            actor.auto_rate.stop_scale();
                            applied = true;
                        }
                    }
                }
                AutoRateAction::Play(play) if play.channel == AutoRateChannel::Visibility => {
                    let AutoRateValue::Scalar(to) = play.to else {
                        continue;
                    };
                    let from = match play.from {
                        Some(AutoRateValue::Scalar(value)) => Some(value),
                        _ => None,
                    };
                    for target in &targets {
                        let Some(nodes) = self.auto_rate_visibility_nodes(
                            assets, *target, &play.name, play.flags, "AM04",
                        )?
                        else {
                            continue;
                        };
                        applied = true;
                        if let Some(actor) = self.actors.get_mut(*target) {
                            for node in nodes {
                                if from.is_none_or(|value| !(value >= 0.0)) {
                                    let live = super::auto_rate_colour::visibility_value(
                                        actor, node, self.tick,
                                    )?;
                                    actor.auto_rate.sync_node_visibility(node, live);
                                }
                                if actor.auto_rate.play_visibility(
                                    play.flags,
                                    &[node],
                                    play.duration,
                                    from,
                                    to,
                                ) {
                                    // PlayVisibilityAnimOne 26EAF4 / 26EB28..26EB44:
                                    // +6C bit 0x20, and the immediate arm's +20C.
                                    if actor.bound_root_node() == Some(node as usize) {
                                        actor.root_draw_flags_6c |= 0x20;
                                    } else {
                                        actor.animation.applied.mark_visibility_animation(
                                            node as usize,
                                            play.duration <= 0.0,
                                        );
                                    }
                                    if play.duration <= 0.0 {
                                        let value = actor
                                            .auto_rate
                                            .node_visibilities()
                                            .iter()
                                            .find(|row| row.node == node)
                                            .ok_or_else(|| {
                                                io::Error::other("played visibility row vanished")
                                            })?
                                            .value;
                                        super::auto_rate_colour::publish_visibility(
                                            actor, node, value, self.tick,
                                        )?;
                                    }
                                    applied = true;
                                }
                            }
                        }
                    }
                }
                AutoRateAction::Stop(stop) if stop.channel == AutoRateChannel::Visibility => {
                    for target in &targets {
                        if let Some(actor) = self.actors.get_mut(*target) {
                            actor.auto_rate.stop_visibility();
                            applied = true;
                        }
                    }
                }
                AutoRateAction::Play(_) | AutoRateAction::Stop(_) => {}
            }
        }
        Ok(applied)
    }

    fn apply_rotate_speed_limit(&mut self, id: ActorId, limit: Option<(f32, f32)>) {
        let Some((speed, frames)) = limit else {
            return;
        };

        let default_speed = self.actors.get(id).and_then(|entry| {
            let source = match entry.clone_of {
                Some(master) => self.actors.get(master)?,
                None => entry,
            };
            source.default_rotation_speed
        });
        if let Some(entry) = self.actors.get_mut(id) {
            entry.rotate.set_speed_limit(speed, frames, default_speed);
        }
    }

    pub(super) fn apply_head_look(&mut self, id: ActorId, command: &HeadLookCommand) {
        // CCharacterOption::SetTargetCharacter with character 0 (29D2D8) and
        // SetTargetMapObject with a null name (29D190) degrade to
        // SetHeadAngle(0, 0, 1).
        let degrade = match &command.request {
            HeadLookRequest::Capture {
                target: LookTarget::Character { character, .. },
                ..
            } => *character == 0,
            HeadLookRequest::Capture {
                target: LookTarget::MapObject { name, .. },
                ..
            } => name.is_none(),
            _ => false,
        };
        if let Some(actor) = self.actors.get_mut(id) {
            if degrade {
                // Command_2d stored +0x28/+0x2C before the setter (2D1F68..2D1F94).
                if let Some(pitch) = command.pitch_offset {
                    actor.head_look.offsets[0] = pitch;
                }
                if let Some(yaw) = command.yaw_offset {
                    actor.head_look.offsets[1] = yaw;
                }
                actor.head_look.set_head_angle(0.0, 0.0, 1);
            } else {
                actor.head_look.apply(command);
            }
            actor.animation.head_look_requested = true;
        }
    }

    pub(super) fn install_package_facts(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(());
        };
        let selector = actor.modelling_selector;
        let attached = actor.data_attached;
        let initialize_eye = attached && !actor.head_look.eye.binding_initialized;
        let stale = !actor.model_facts.matches(selector);
        if !stale
            && actor.attributes.is_some()
            && actor.look_attributes.is_some()
            && (!attached || actor.head_look.eye.binding_initialized)
        {
            return self.prepare_actor_renderer_constructors(assets, id);
        }
        let Some(disk) = actor.file.map(|file| file.disk) else {
            return Ok(());
        };
        if stale && let Some(actor) = self.actors.get_mut(id) {
            actor.invalidate_model_facts();
        }

        let billboard_tree = if stale {
            assets.actor_node_tree(disk, selector)?
        } else {
            None
        };
        let facts = assets.package_facts_for(disk, selector)?;
        // The two hooks are independent: a provider may answer the head-look
        // record and not the face facts, or the other way round, so each is
        // installed on its own and each absence is reported on its own.
        let look = assets.look_facts_for(disk, selector)?;

        let model_morph_node = if initialize_eye {
            assets
                .actor_node_tree(disk, selector)?
                .as_ref()
                .and_then(|tree| {
                    tree.as_ref().0.iter().position(|name| {
                        let end = name
                            .iter()
                            .position(|byte| *byte == 0)
                            .unwrap_or(name.len());
                        &name[..end] == crate::head_look::eye::EYE_OBJECT_NAME
                    })
                })
        } else {
            None
        };
        let model_morph_object = match model_morph_node {
            Some(node) => assets
                .actor_colour_layout(disk, selector)?
                .as_ref()
                .and_then(|layout| layout.nodes.get(node))
                .and_then(|node| match node.destination {
                    crate::animation_colour::ColourDestination::Mesh(object)
                        if object == node.object =>
                    {
                        Some(object)
                    }
                    _ => None,
                }),
            None => None,
        };
        let camera_walk = assets.camera_walk_for(disk, selector)?;
        if let Some(actor) = self.actors.get_mut(id) {
            actor.model_facts = crate::actors::ModelFacts::Installed(selector);
            if stale {
                let sources = billboard_tree.as_ref().into_iter().flat_map(|tree| {
                    let (names, channels, parents, attributes) = tree.as_ref();
                    names
                        .iter()
                        .zip(channels)
                        .zip(attributes)
                        .enumerate()
                        .filter_map(|(node, ((name, channels), attributes))| {
                            Some(crate::node_billboard::BillboardSource {
                                node: u32::try_from(node).ok()?,
                                name: *name,
                                attributes: *attributes,
                                authored_rotation: channels.rotation,
                                compensation_parent: parents.get(node).copied().flatten().and_then(
                                    |parent| {
                                        let parent = usize::try_from(parent).ok()?;
                                        let _grandparent =
                                            parents.get(parent).copied().flatten()?;
                                        Some((u32::try_from(parent).ok()?, *names.get(parent)?))
                                    },
                                ),
                            })
                        })
                });
                actor
                    .billboards
                    .install(sources, actor.animation.pose.sample_serial());
            }
            if let Some(facts) = facts.filter(|facts| facts.present) {
                actor.attributes = Some(facts.attributes);
            }
            if initialize_eye {
                actor.head_look.eye.binding_initialized = true;
                actor.head_look.eye.enabled = look.is_some_and(|facts| facts.eye_enabled);
                actor.head_look.eye.model_morph_node = model_morph_node;
                actor.head_look.eye.model_morph_object = model_morph_object;
                actor.head_look.eye.bound_node = actor
                    .head_look
                    .eye
                    .enabled
                    .then_some(model_morph_node)
                    .flatten();
                actor.head_look.eye.bound = actor.head_look.eye.bound_node.is_some();
            }
            if let Some(look) = look {
                actor.look_attributes = Some(look.attributes);
                actor.default_rotation_speed = look.default_rotation_speed;
                actor.movement_angle_limit = look.movement_angle_limit;
                actor.interaction_bounds = look.interaction_bounds;

                actor.floor.landscape_follow = look.landscape_follow;
                actor.floor.attribute = look.collision_attribute;

                actor.bustup_offsets = look.bustup;
            }
            actor.camera_walk = camera_walk;
        }
        self.prepare_actor_renderer_constructors(assets, id)?;
        if look.is_none() {
            self.note_once(
                "session.actor.look_record_unresolved",
                "the asset provider answered no RCAD head-look record, so the joint count, the weights and the three clamps are absent and inverse kinematics turns nothing (head-look.md integration contract item 3)"
                    .to_owned(),
                Some(0x20),
            );
        }
        if facts.is_none_or(|facts| !facts.present) {
            self.note_once(
                "session.actor.package_unresolved",
                "the asset provider did not resolve an entity package, so no CharaAttrData facts \
                 (face morph, eye control, expression count) are published for created actors"
                    .to_owned(),
                Some(0x20),
            );
        }
        Ok(())
    }

    pub(super) fn drain_move_pause(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        outcome: MovePauseOutcome,
    ) -> io::Result<()> {
        for diagnostic in outcome.diagnostics.iter() {
            self.note_movement(diagnostic, 0x29);
        }
        if let Some(motion) = outcome.motion {
            if motion.request == 0 {
                self.animation
                    .field_move_pause(&mut self.actors, assets, id, motion.flags)?;
            } else {
                self.request_ez_motion(assets, id, motion)?;
            }
        }
        if outcome.motion_data_arrival {
            self.animation.move_end_differ_bits(&mut self.actors, id);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/semantics/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/world/semantics/precreate_owner_tests.rs"]
mod precreate_owner_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/semantics/p09_empty_rate_selection_tests.rs"]
mod p09_empty_rate_selection_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/semantics/p09_auto_rate_stop_targets.rs"]
mod p09_auto_rate_stop_targets;

#[cfg(test)]
#[path = "../../tests/unit/world/semantics/p10_rotation_tests.rs"]
mod p10_rotation_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/semantics/node_query_tests.rs"]
mod node_query_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/semantics/detach_parent_tests.rs"]
mod detach_parent_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/semantics/command_a0_battle_tests.rs"]
mod command_a0_battle_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/semantics/fast_random_blink_tests.rs"]
mod fast_random_blink_tests;
