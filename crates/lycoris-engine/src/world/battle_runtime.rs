//! World ownership of the battle task and its live scene transition.
//!
//! Source preparation is performed before Run; actor plugins execute in the
//! existing character manager and the battle main step executes after the
//! scene's after-step.
use super::*;
use crate::combat::{
    ai::ComThinkShared,
    assets::BattleSourceTables,
    character::BattleCharacter,
    effects::EffectManager,
    parameters::BattleParameters,
    rewards::Acquisition,
    runtime::{BattlePhase, BattleRuntime},
};
use std::{collections::BTreeMap, sync::Arc};

#[serde_with::serde_as]
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleWorld {
    pub runtime: Option<BattleRuntime>,
    pub observed_phase: Option<BattlePhase>,
    pub pad: crate::pad::Ps2PadState,
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub tables: Option<Arc<BattleSourceTables>>,
    #[serde_as(as = "BTreeMap<_, crate::snapshot::Shared>")]
    pub algorithms: BTreeMap<(u16, u16), Arc<lycoris_formats::bcb::BcbFile>>,
    pub algorithm_digests: BTreeMap<(u16, u16), [u8; 32]>,
    /// Battle pool order, independent of actor draw priority.
    pub characters: Vec<BattleCharacter>,
    pub parameters: BTreeMap<ActorId, BattleParameters>,
    pub ailments: BTreeMap<ActorId, crate::combat::ailments::AilmentControl>,
    /// Monotonic allocation identity; callback stores belong to the
    /// original controller, never a same-class replacement on that actor.
    pub ailment_incarnation: u64,
    pub ailment_visuals: super::battle_ailment_visuals::AilmentVisualTasks,
    pub myopia: super::battle_myopia::BattleMyopia,
    pub plugins: BTreeMap<ActorId, super::battle_actors::BattlePlugins>,
    pub ai_shared: ComThinkShared,
    pub effects: EffectManager,
    pub acquisition: Acquisition,
    pub progression: super::battle_effects::BattleProgression,
    pub presentation: crate::combat::presentation::BattlePresentation,
    pub conversation: crate::combat::conversation::ConversationManager,
    pub visual_effects: super::battle_visual_effects::BattleVisualEffects,
    pub formations: crate::combat::formation::FormationController,
    pub managers_present: bool,
    pub scene_mode: u32,
    pub scene_environment: Option<game_mode::CampEnvironment>,
    pub scene_environment_colour: Option<u32>,
    pub scene_time_flag: u8,
    #[serde_as(as = "Option<[_; crate::actors::ACTOR_SLOTS]>")]
    pub character_halts: Option<[u8; crate::actors::ACTOR_SLOTS]>,
    pub result_word: u16,
    pub elapsed: f32,
    pub finish_held: bool,
    pub escaped: bool,
    pub failed: Option<String>,
    pub background_flags: u16,
    pub background_camera_bytes: BTreeMap<u16, u8>,
    pub field_return: Option<(u16, crate::combat::setup::BattleEvent)>,
    pub field_boot: Option<super::battle_field_return::BattleFieldReturn>,
    pub volty_script_slot: Option<usize>,
    pub deleted_by_team: [u32; 16],
    pub sources: BattleSources,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleSources {
    pub character_orders: Vec<crate::combat::runtime::CharacterLoadOrder>,
    pub textures: BTreeMap<u32, (u32, u32, u16, bool)>,
    pub pafs: BTreeMap<u32, i32>,
    pub talks: BTreeMap<u32, u32>,
    pub voices: BTreeMap<u8, crate::combat::runtime::BattleId>,
    pub technique_requested: bool,
    pub face_icons_requested: bool,
    pub face_icons_digest: Option<[u8; 32]>,
    pub other_data: std::collections::BTreeSet<u32>,
    pub ready: bool,
    pub ready_textures: std::collections::BTreeSet<u32>,
    pub ready_pafs: std::collections::BTreeSet<u32>,
    pub loaded_parameter_kinds: std::collections::BTreeSet<u32>,
    pub released_data_files: std::collections::BTreeSet<u16>,
    /// Characters whose algorithm lists a boundary has read, including those with none.
    pub algorithm_characters: std::collections::BTreeSet<u16>,
}

impl BattleWorld {
    pub fn active(&self) -> bool {
        self.runtime
            .as_ref()
            .is_some_and(|runtime| runtime.phase() != BattlePhase::Finished)
    }

    pub fn character(&self, actor: ActorId) -> Option<&BattleCharacter> {
        self.characters
            .iter()
            .find(|character| character.actor == actor)
    }

    pub fn character_mut(&mut self, actor: ActorId) -> Option<&mut BattleCharacter> {
        self.characters
            .iter_mut()
            .find(|character| character.actor == actor)
    }

    pub fn identity(&self, id: crate::combat::runtime::BattleId) -> Option<ActorId> {
        self.characters
            .iter()
            .find(|character| {
                character.order.character == id.number && character.order.instance == id.instance
            })
            .map(|character| character.actor)
    }

    pub fn retained_bytes(&self) -> usize {
        self.runtime
            .as_ref()
            .map_or(0, BattleRuntime::retained_bytes)
            + self
                .tables
                .as_ref()
                .map_or(0, |tables| tables.retained_bytes())
            + self.characters.capacity() * std::mem::size_of::<BattleCharacter>()
            + self
                .parameters
                .values()
                .map(BattleParameters::retained_bytes)
                .sum::<usize>()
            + self.ailments.len()
                * std::mem::size_of::<(ActorId, crate::combat::ailments::AilmentControl)>()
            + self.ailment_visuals.retained_bytes()
            + self.myopia.retained_bytes()
            + self
                .plugins
                .values()
                .map(super::battle_actors::BattlePlugins::retained_bytes)
                .sum::<usize>()
            + self.ai_shared.retained_bytes()
            + self.effects.retained_bytes()
            + self.acquisition.retained_bytes()
            + self.progression.retained_bytes()
            + self.presentation.retained_bytes()
            + self.conversation.retained_bytes()
            + self.visual_effects.retained_bytes()
            + self.formations.retained_bytes()
            + self
                .algorithms
                .values()
                .map(|source| source.bytes().len())
                .sum::<usize>()
            + self.sources.character_orders.capacity()
                * std::mem::size_of::<crate::combat::runtime::CharacterLoadOrder>()
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.runtime.is_some()));
        if let Some(runtime) = &self.runtime {
            runtime.fold_digest(&mut *fold);
        }
        fold(u32::from(self.tables.is_some()));
        if let Some(tables) = &self.tables {
            tables.fold_digest(&mut *fold);
        }
        for value in [
            u32::from(self.managers_present),
            self.scene_mode,
            u32::from(self.result_word),
            self.elapsed.to_bits(),
        ] {
            fold(value);
        }
        fold(self.observed_phase.map_or(u32::MAX, |phase| phase as u32));
        for value in [
            u32::from(self.pad.connected),
            u32::from(self.pad.held),
            u32::from(self.pad.pressed),
            u32::from(self.pad.released),
        ] {
            fold(value);
        }
        for value in self.pad.sticks.into_iter().chain(self.pad.pressure) {
            fold(u32::from(value));
        }
        fold(u32::from(self.finish_held));
        fold(u32::from(self.escaped));
        fold(self.volty_script_slot.map_or(u32::MAX, |slot| slot as u32));
        fold(u32::from(self.background_flags));
        fold(self.background_camera_bytes.len() as u32);
        for (offset, value) in &self.background_camera_bytes {
            fold(u32::from(*offset));
            fold(u32::from(*value));
        }
        fold(u32::from(self.failed.is_some()));
        if let Some(reason) = &self.failed {
            fold(reason.len() as u32);
            for byte in reason.bytes() {
                fold(u32::from(byte));
            }
        }
        fold(u32::from(self.field_return.is_some()));
        fold(u32::from(self.field_boot.is_some()));
        if let Some(boot) = self.field_boot {
            boot.fold_digest(fold);
        }
        if let Some((map, event)) = self.field_return {
            for value in [
                u32::from(map),
                u32::from(event.file),
                u32::from(event.script),
                u32::from(event.enabled),
            ] {
                fold(value);
            }
        }
        fold(u32::from(self.scene_environment.is_some()));
        if let Some(environment) = &self.scene_environment {
            for count in environment.clock.counters {
                fold(count as u32);
            }
            fold(u32::from(environment.clock.selected));
            for running in environment.clock.running {
                fold(u32::from(running));
            }
            for value in [
                u32::from(environment.clock.enabled),
                u32::from(environment.map_halt),
                u32::from(environment.camera_halted),
                u32::from(environment.scripts_halted),
            ] {
                fold(value);
            }
            for halt in environment.actor_halts {
                fold(u32::from(halt));
            }
        }
        fold(u32::from(self.scene_environment_colour.is_some()));
        if let Some(colour) = self.scene_environment_colour {
            fold(colour);
        }
        fold(u32::from(self.scene_time_flag));
        fold(self.algorithms.len() as u32);
        for ((character, list), source) in &self.algorithms {
            fold(u32::from(*character));
            fold(u32::from(*list));
            fold(source.bytes().len() as u32);
            if let Some(digest) = self.algorithm_digests.get(&(*character, *list)) {
                for word in digest.as_chunks::<4>().0 {
                    fold(u32::from_le_bytes(*word));
                }
            }
        }
        for value in self.deleted_by_team {
            fold(value);
        }
        fold(self.characters.len() as u32);
        for character in &self.characters {
            character.fold_digest(fold);
        }
        fold(self.parameters.len() as u32);
        for (actor, parameters) in &self.parameters {
            fold(u32::from(actor.index));
            fold(actor.generation);
            parameters.fold_digest(&mut *fold);
        }
        fold(self.plugins.len() as u32);
        fold(self.ailment_incarnation as u32);
        fold((self.ailment_incarnation >> 32) as u32);
        fold(self.ailments.len() as u32);
        for (actor, control) in &self.ailments {
            fold(u32::from(actor.index));
            fold(actor.generation);
            control.fold_digest(fold);
        }
        for (actor, plugin) in &self.plugins {
            fold(u32::from(actor.index));
            fold(actor.generation);
            plugin.fold_digest(fold);
        }
        self.ai_shared.fold_digest(&mut *fold);
        self.effects.fold_digest(fold);
        self.acquisition.fold_digest(fold);
        self.progression.fold_digest(fold);
        self.presentation.fold_digest(fold);
        self.conversation.fold_digest(fold);
        self.visual_effects.fold_digest(fold);
        self.ailment_visuals.fold_digest(fold);
        self.myopia.fold_digest(fold);
        self.formations.fold_digest(fold);
        fold(u32::from(self.character_halts.is_some()));
        if let Some(halts) = self.character_halts {
            for halt in halts {
                fold(u32::from(halt));
            }
        }
        fold(self.sources.character_orders.len() as u32);
        for order in &self.sources.character_orders {
            for value in [order.character, order.model, order.animation, order.action] {
                fold(u32::from(value));
            }
        }
        fold(u32::from(self.sources.ready));
        fold(u32::from(self.sources.technique_requested));
        fold(u32::from(self.sources.face_icons_requested));
        fold(u32::from(self.sources.face_icons_digest.is_some()));
        if let Some(digest) = self.sources.face_icons_digest {
            for bytes in digest.as_chunks::<4>().0 {
                fold(u32::from_le_bytes(*bytes));
            }
        }
        fold(self.sources.textures.len() as u32);
        for (slot, &(bank, number, mask, mode)) in &self.sources.textures {
            for value in [*slot, bank, number, u32::from(mask), u32::from(mode)] {
                fold(value);
            }
        }
        fold(self.sources.pafs.len() as u32);
        for (slot, member) in &self.sources.pafs {
            fold(*slot);
            fold(*member as u32);
        }
        fold(self.sources.talks.len() as u32);
        for (slot, kind) in &self.sources.talks {
            fold(*slot);
            fold(*kind);
        }
        fold(self.sources.voices.len() as u32);
        for (slot, id) in &self.sources.voices {
            fold(u32::from(*slot));
            fold(id.number);
            fold(id.instance);
        }
        for set in [
            &self.sources.other_data,
            &self.sources.ready_textures,
            &self.sources.ready_pafs,
            &self.sources.loaded_parameter_kinds,
        ] {
            fold(set.len() as u32);
            for value in set {
                fold(*value);
            }
        }
        fold(self.sources.released_data_files.len() as u32);
        for value in &self.sources.released_data_files {
            fold(u32::from(*value));
        }
        if !self.sources.algorithm_characters.is_empty() {
            fold(self.sources.algorithm_characters.len() as u32);
            for character in &self.sources.algorithm_characters {
                fold(u32::from(*character));
            }
        }
    }
}

impl World {
    /// Releasing the endless data removes only bare priority references.
    /// Always-resident rows are excluded separately for each file kind.
    pub(crate) fn battle_release_endless_data(&mut self) -> io::Result<()> {
        let source = self
            .battle
            .tables
            .as_ref()
            .ok_or_else(|| io::Error::other("endless release has no resident source table"))?;
        let preserved = &source.permanent_character_orders;
        let models = self
            .model_resources
            .models()
            .iter()
            .filter(|node| {
                node.references == 0x8000_0000
                    && !preserved
                        .iter()
                        .any(|row| row[0] == node.key.character && row[1] == node.key.selector)
            })
            .map(|node| node.key)
            .collect::<Vec<_>>();
        let animations = self
            .model_resources
            .animations()
            .iter()
            .filter(|node| {
                node.references == 0x8000_0000
                    && !preserved
                        .iter()
                        .any(|row| row[0] == node.key.character && row[2] == node.key.selector)
            })
            .map(|node| node.key)
            .collect::<Vec<_>>();
        let actions = self
            .character_files
            .nodes()
            .iter()
            .filter(|(key, node)| {
                key.kind == crate::character_files::ACTION_KIND
                    && node.references == 0x8000_0000
                    && !preserved
                        .iter()
                        .any(|row| row[0] == key.character && row[3] == key.list)
            })
            .map(|(key, node)| (*key, node.incarnation))
            .collect::<Vec<_>>();
        for key in models {
            self.model_resources.release_model(key, 0x8000_0000);
        }
        for key in animations {
            self.model_resources.release_animation(key, 0x8000_0000);
        }
        for (key, incarnation) in actions {
            self.character_files
                .release_amount(key, incarnation, 0x8000_0000);
        }
        Ok(())
    }

    /// This runs at the preparation boundary, before any scene or actor phase.
    pub(crate) fn prepare_battle_sources(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        if !self.battle.active() && self.battle.field_boot.is_none() {
            return Ok(());
        }
        self.prepare_battle_field_return(assets)?;
        if self.battle.tables.is_none() {
            self.battle.tables = Some(assets.prepare_battle_tables()?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "battle parameter source is unavailable",
                )
            })?);
        }
        // A game start outside battle (GameMode 1 with no live field row)
        // has no retained runtime; it prepares only the first step's
        // always-loaded data orders.
        let runtime = self.battle.runtime.as_ref();
        // TimePassing is the authored consumer of window 0x0F (file 2).
        // Admit its selected model at the host preparation boundary before
        // the source script can create the facade in the next Message stage.
        if self.battle.presentation.countdown.is_some()
            || runtime.is_some_and(|runtime| {
                runtime
                    .setup()
                    .settings
                    .finish
                    .iter()
                    .any(|condition| condition.code == 4)
            })
        {
            assets.prepare_battle_character_models(&[(
                crate::combat::countdown::CHARACTER as u16,
                crate::combat::countdown::MODEL,
            )])?;
        }
        let mut numbers: Vec<u16> = runtime.map_or_else(Vec::new, |runtime| {
            runtime
                .setup()
                .orders()
                .iter()
                .filter_map(|order| u16::try_from(order.character).ok())
                .collect()
        });
        numbers.extend(
            self.battle
                .sources
                .character_orders
                .iter()
                .map(|order| order.character),
        );
        // A control plugin made mid-battle is still loading its algorithm.
        numbers.extend(
            self.battle
                .plugins
                .iter()
                .filter(|(_, plugin)| plugin.ids[0] == 0x102 && plugin.ai_aux.stage == 1)
                .filter_map(|(id, _)| self.battle.character(*id))
                .filter_map(|character| u16::try_from(character.order.character).ok()),
        );
        numbers.sort_unstable();
        numbers.dedup();
        if self.battle_algorithms_active() {
            if let Some(algorithms) = assets.prepare_battle_algorithms(&numbers)? {
                for (key, source) in &algorithms {
                    if !self
                        .battle
                        .algorithms
                        .get(key)
                        .is_some_and(|old| Arc::ptr_eq(old, source))
                    {
                        let mut hash = lycoris_core::digest::Digest::new();
                        hash.update(source.bytes());
                        self.battle.algorithm_digests.insert(*key, hash.finish());
                    }
                }
                self.battle.algorithms.extend(algorithms);
            }
            // Marked even when the provider has none, so no plugin waits forever.
            self.battle
                .sources
                .algorithm_characters
                .extend(numbers.iter().copied());
        }
        self.battle_prepare_character_orders(assets)?;
        if self.battle.sources.face_icons_requested
            && self.battle.sources.face_icons_digest.is_none()
        {
            self.battle.sources.face_icons_digest =
                Some(assets.prepare_battle_face_icons()?.ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        "battle face-icon archive is unavailable",
                    )
                })?);
            self.battle.sources.released_data_files.remove(&0xb8);
        }
        if !self.battle.sources.textures.is_empty() || !self.battle.sources.pafs.is_empty() {
            self.script_sprites.prepare_system_texture(assets)?;
            self.script_sprites.prepare_common_ui_texture(assets)?;
        }
        let textures = self
            .battle
            .sources
            .textures
            .iter()
            .filter(|(slot, _)| !self.battle.sources.ready_textures.contains(slot))
            .map(|(slot, request)| (*slot, *request))
            .collect::<Vec<_>>();
        for (slot, (bank, number, _mask, _mode)) in textures {
            let image = assets
                .script_texture(bank as u8, number as i16)?
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("battle texture {bank}/{number} is absent"),
                    )
                })?;
            self.script_sprites.admit_prepared_texture(
                slot as usize,
                bank as u8,
                number as i16,
                image,
            )?;
            self.battle.sources.ready_textures.insert(slot);
        }
        let pafs = self
            .battle
            .sources
            .pafs
            .iter()
            .filter(|(slot, _)| !self.battle.sources.ready_pafs.contains(slot))
            .map(|(slot, member)| (*slot, *member))
            .collect::<Vec<_>>();
        for (slot, member) in pafs {
            let archive = assets.script_paf(member as i16)?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("battle PAF {member} is absent"),
                )
            })?;
            self.script_sprites
                .admit_prepared_paf(slot as usize, archive)?;
            self.battle.sources.ready_pafs.insert(slot);
        }
        self.battle.sources.ready = self.battle.sources.character_orders.is_empty()
            && (!self.battle.sources.face_icons_requested
                || self.battle.sources.face_icons_digest.is_some())
            && self.battle.sources.textures.len() == self.battle.sources.ready_textures.len()
            && self.battle.sources.pafs.len() == self.battle.sources.ready_pafs.len();
        Ok(())
    }

    /// The boundary reads algorithm lists until teardown or the battle task's release.
    fn battle_algorithms_active(&self) -> bool {
        self.battle
            .runtime
            .as_ref()
            .is_some_and(|runtime| !runtime.teardown_complete())
            && !self
                .application
                .records
                .iter()
                .any(|row| row.number == 4 && row.status == 8)
    }

    /// A loading control plugin waits until this holds for its character. Once the
    /// boundary stops reading lists there is nothing left to wait for.
    pub(super) fn battle_algorithms_prepared(&self, character: u16) -> bool {
        let reading = self.battle.active() && self.battle_algorithms_active();
        let sources = &self.battle.sources;
        let lists = (character, 0)..=(character, u16::MAX);
        !reading
            || sources.algorithm_characters.contains(&character)
            || self.battle.algorithms.range(lists).next().is_some()
    }

    pub(crate) fn battle_release_sprite_resource(
        &mut self,
        _assets: &mut dyn EventAssets,
        opcode: u8,
        slot: u32,
    ) -> io::Result<()> {
        self.script_sprites
            .release_resource(opcode, slot as usize)?;
        if opcode == 0x60 {
            self.battle.sources.textures.remove(&slot);
            self.battle.sources.ready_textures.remove(&slot);
        } else {
            self.battle.sources.pafs.remove(&slot);
            self.battle.sources.ready_pafs.remove(&slot);
        }
        Ok(())
    }
}
