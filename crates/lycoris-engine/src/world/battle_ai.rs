//! Live World adapter for battle AI control and its source-backed queries.
use super::*;
use crate::{
    combat::{
        action::{ActionCatalog, ActionEffect, AttackRequest},
        ai::*,
        character::{BattleCharacter, LastHit},
        movement::MovementRequest,
    },
    fall_control::ee,
    interpreter::Interpreter,
    rng::EngineRandom,
};
use std::collections::BTreeMap;
#[path = "battle_ai_nav.rs"]
mod navigator;
use navigator::AiSefaidNavigator;

/// Control fields and the navigator, kept with the actor.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BattleAiAux {
    pub algorithm: Option<u16>,
    pub stage: u8,
    pub mode: u32,
    pub paused: bool,
    /// Temporary Rust ownership of the control's existing engine pointer. The
    /// tactics-received callback still sees that pointer during VM callbacks.
    engine_lent: bool,
    /// Engine flag 0x10 (tactics received), pending only while `engine_lent` is
    /// true.
    tactics_received_pending: bool,
    pub attack_select: Option<AiAttackSelect>,
    pub revenge: [u8; 13],
    /// Portable initialization of an unauthored parameter byte. It is allocated
    /// without clearing and no initializer writes it, yet the upper-only clamp
    /// makes guard chain zero read it. Rust cannot transport arbitrary recycled
    /// heap contents, so this single byte starts at zero, remains bounded to a
    /// u8, and participates in cloning and the state digest. The index and all
    /// thirteen authored rates remain unchanged.
    pub revenge_predecessor: u8,
    navigator: Option<AiSefaidNavigator>,
}
impl Default for BattleAiAux {
    fn default() -> Self {
        Self {
            algorithm: None,
            stage: 1,
            mode: 0,
            paused: false,
            engine_lent: false,
            tactics_received_pending: false,
            attack_select: Some(AiAttackSelect::default()),
            revenge: [20, 70, 80, 90, 95, 60, 40, 30, 20, 40, 60, 70, 80],
            revenge_predecessor: 0,
            navigator: None,
        }
    }
}
impl BattleAiAux {
    pub fn retained_bytes(&self) -> usize {
        self.attack_select.as_ref().map_or(0, |select| {
            select.entries.capacity() * std::mem::size_of::<AiAttackChoice>()
                + select.analyze_effects.capacity()
        }) + self
            .navigator
            .as_ref()
            .map_or(0, AiSefaidNavigator::retained_bytes)
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.algorithm.map_or(u32::MAX, u32::from));
        fold(u32::from(self.stage));
        fold(self.mode);
        fold(u32::from(self.paused));
        fold(u32::from(self.engine_lent));
        fold(u32::from(self.tactics_received_pending));
        for value in self.revenge {
            fold(u32::from(value));
        }
        fold(u32::from(self.revenge_predecessor));
        fold(u32::from(self.attack_select.is_some()));
        if let Some(select) = &self.attack_select {
            fold(select.entries.len() as u32);
            for one in &select.entries {
                fold(one.id as u16 as u32);
                fold(u32::from(one.category));
                fold(u32::from(one.level));
                fold(u32::from(one.cure_mask));
            }
            fold(select.analyze_effects.len() as u32);
            for value in &select.analyze_effects {
                fold(u32::from(*value));
            }
            for value in select
                .counts
                .into_iter()
                .chain([select.composition, select.can_volty])
                .chain(select.heal_hp)
                .chain(select.heal_others)
            {
                fold(u32::from(value));
            }
            for value in select.cure_self.into_iter().chain(select.cure_others) {
                fold(u32::from(value));
            }
        }
        fold(u32::from(self.navigator.is_some()));
        if let Some(navigator) = &self.navigator {
            navigator.fold_digest(fold);
        }
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
fn native_refusal(result: io::Result<()>) -> io::Result<i32> {
    match result {
        Ok(()) => Ok(0),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::PermissionDenied
            ) =>
        {
            Ok(-1)
        }
        Err(error) => Err(error),
    }
}
fn handle(character: &BattleCharacter) -> u32 {
    character.order.character as u16 as u32 | (u32::from(character.order.instance as u8) << 16)
}
fn checked_int(value: f32) -> io::Result<i32> {
    if !value.is_finite() || !(-2_147_483_648.0..2_147_483_648.0).contains(&value) {
        Err(invalid("AI host float exceeds native integer range"))
    } else {
        Ok(value as i32)
    }
}
/// Escape direction: atan2f(x, z), fmodf by 2pi with `add.s` 2pi below zero,
/// `mul.s` 180, `div.s` pi, `cvt.w.s`.
fn escape_direction_degrees(sum: [f32; 3]) -> i32 {
    let tau = f32::from_bits(0x40c9_0fdb);
    let mut angle = super::fall_ground::fmodf(super::fall_ground::atan2f(sum[0], sum[2]), tau);
    if ee::lt(angle, 0.0) {
        angle = ee::add(angle, tau);
    }
    ee::cvt_w_s(ee::div(ee::mul(180.0, angle), f32::from_bits(0x4049_0fdb)))
}
fn revenge_rate(aux: &BattleAiAux, param: AiStatusParam, chains: u32) -> io::Result<i32> {
    let index = chains.wrapping_sub(1) as i32;
    let (offset, last) = match param {
        AiStatusParam::GuardAttackRate => (0, 4),
        AiStatusParam::DamageAttackRate => (5, 3),
        AiStatusParam::DamageGuardRate => (9, 3),
        _ => return Err(invalid("non-revenge status passed to rate query")),
    };
    if index < -1 {
        return Err(invalid(
            "native revenge rate index underflows prepared parameter bytes",
        ));
    }
    if index == -1 && offset == 0 {
        return Ok(i32::from(aux.revenge_predecessor));
    }
    Ok(i32::from(aux.revenge[(offset + index.min(last)) as usize]))
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_ai.rs"]
mod tests;

impl World {
    /// Zero for a missing field collision class, otherwise its independent
    /// cached radius.
    pub(super) fn battle_move_collision_radius(&self, id: ActorId) -> io::Result<f32> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| invalid("move collision radius actor is absent"))?;
        if !actor.collision_present {
            return Ok(0.0);
        }
        let collision = &actor.animation.collision_fields;
        if !collision.installed() && actor.data_attached {
            return Err(invalid(
                "attached collision radius has no prepared collision handler facts",
            ));
        }
        Ok(collision.move_collision_radius())
    }
    pub(super) fn battle_set_move_collision_radius(
        &mut self,
        id: ActorId,
        value: f32,
    ) -> io::Result<()> {
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| invalid("move collision radius actor is absent"))?;
        if actor.collision_present {
            actor
                .animation
                .collision_fields
                .set_move_collision_radius(value);
        }
        Ok(())
    }
    /// Deleting tactics invokes the *active* controller's tactics-received
    /// hook, which only calls an existing engine; cached inactive controls and
    /// null engines receive nothing.
    pub(super) fn battle_ai_tactics_received(&mut self, id: ActorId) {
        let Some(plugin) = self
            .battle
            .plugins
            .get_mut(&id)
            .filter(|plugin| plugin.ids[0] == 0x102)
        else {
            return;
        };
        if let Some(engine) = plugin.ai.as_mut() {
            engine.tactics_received();
        } else if plugin.ai_aux.engine_lent {
            plugin.ai_aux.tactics_received_pending = true;
        }
    }
    fn battle_ai_take(&mut self, id: ActorId) -> io::Result<ComThinkEngine> {
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| invalid("battle AI plugin is absent"))?;
        let mut engine = plugin
            .ai
            .take()
            .ok_or_else(|| invalid("battle AI engine is absent"))?;
        plugin.ai_aux.engine_lent = true;
        if std::mem::take(&mut plugin.ai_aux.tactics_received_pending) {
            engine.tactics_received();
        }
        Ok(engine)
    }
    fn battle_ai_restore(&mut self, id: ActorId, mut engine: ComThinkEngine, active_only: bool) {
        let Some(plugin) = self.battle.plugins.get_mut(&id) else {
            return;
        };
        // Callbacks after the event scan retain the same bit for the
        // next Process, including when the current command faults.
        if std::mem::take(&mut plugin.ai_aux.tactics_received_pending) {
            engine.tactics_received();
        }
        plugin.ai_aux.engine_lent = false;
        if !active_only || plugin.ids[0] == 0x102 {
            plugin.ai = Some(engine);
        }
    }
    /// Attaching attack parameters rebuilds the embedded selection immediately
    /// after the APC callback and group replacement.
    pub(crate) fn battle_prepare_ai_attack_select(&mut self, id: ActorId) -> io::Result<()> {
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| invalid("attack-select character is absent"))?;
        let combo = character.action.combo;
        let hero = character.controlled_hero;
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| invalid("attack-select parameter plugin is absent"))?;
        if let Some(revenge) = self
            .battle
            .tables
            .as_ref()
            .and_then(|tables| tables.attacks.get(usize::from(plugin.attack_slot)))
            .and_then(Option::as_ref)
            .and_then(|file| file.revenge())
        {
            plugin.ai_aux.revenge = revenge.rates;
        }
        plugin.ai_aux.attack_select = Some(
            self.battle
                .tables
                .as_ref()
                .and_then(|tables| tables.attack(plugin.attack_slot, plugin.attack_keys))
                .map(|group| AiAttackSelect::from_apc(group, combo, hero))
                .transpose()?
                .unwrap_or_default(),
        );
        Ok(())
    }
    pub(super) fn battle_ai_function_halt(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        interpreter: Option<&mut Interpreter>,
        random: Option<&mut EngineRandom>,
    ) -> io::Result<()> {
        let Some(plugin) = self.battle.plugins.get_mut(&id) else {
            return Ok(());
        };
        if plugin.ai.is_none() {
            return Ok(());
        }
        let runtime = if let Some(interpreter) = interpreter {
            BattleAiRuntime::Full(interpreter)
        } else {
            BattleAiRuntime::Deletion(random.ok_or_else(|| {
                invalid("battle AI deletion callback has no shared execution RNG")
            })?)
        };
        let mut host = BattleAiHost::with_runtime(self, assets, runtime)?;
        let mut engine = host.world.battle_ai_take(id)?;
        let mut shared = std::mem::take(&mut host.world.battle.ai_shared);
        let result = engine
            .clear_control(false, &mut host, &mut shared, AiBudget::default())
            .map(|_| ())
            .map_err(|error| invalid(error.to_string()));
        host.world.battle.ai_shared = shared;
        // FunctionHalt can select an instantiated, inactive control plugin.
        host.world.battle_ai_restore(id, engine, false);
        result
    }
    pub(super) fn battle_ai_cure_target(&self, id: ActorId) -> Option<ActorId> {
        let identity = self
            .battle
            .plugins
            .get(&id)
            .filter(|plugin| plugin.ids[0] == 0x102)?
            .ai
            .as_ref()?
            .local_facts()
            .cure_target?;
        self.battle
            .characters
            .iter()
            .find(|character| handle(character) == identity)
            .map(|character| character.actor)
    }
    pub(super) fn battle_ai_attach_status(&self, id: ActorId) -> u8 {
        self.battle
            .plugins
            .get(&id)
            .filter(|plugin| plugin.ids[0] == 0x102)
            .map_or(4, |plugin| plugin.ai_aux.stage)
    }
    pub(super) fn battle_ai_attach(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        if self.battle_ai_attach_status(id) != 2 {
            return Ok(());
        }
        self.with_battle_ai(assets, id, interpreter, |engine, host, shared| {
            engine
                .initialize(host, shared, AiBudget::default())
                .map(|_| ())
                .map_err(|error| invalid(error.to_string()))
        })?;
        if let Some(plugin) = self.battle.plugins.get_mut(&id) {
            plugin.ai_aux.stage = 4;
        }
        Ok(())
    }
    pub(super) fn battle_ai_run(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        sync: f32,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        let Some(plugin) = self.battle.plugins.get(&id) else {
            return Ok(());
        };
        if plugin.ids[0] != 0x102 {
            return Ok(());
        }
        let stage = plugin.ai_aux.stage;
        if stage == 1 {
            let number = u16::try_from(
                self.battle
                    .character(id)
                    .ok_or_else(|| invalid("battle AI character was deleted"))?
                    .order
                    .character,
            )
            .map_err(|_| invalid("battle AI character exceeds native number"))?;
            // The loader is still reading this character's algorithm.
            if !self.battle_algorithms_prepared(number) {
                return Ok(());
            }
            let requested = plugin.ai_aux.algorithm.unwrap_or(0);
            // Use file 1 only when file 0 has no loader.
            // Explicit scripts (e.g. tutorial file2) never run that selector.
            let file = if requested == 0 && !self.battle.algorithms.contains_key(&(number, 0)) {
                1
            } else {
                requested
            };
            let Some(source) = self.battle.algorithms.get(&(number, file)).cloned() else {
                let plugin = self
                    .battle
                    .plugins
                    .get_mut(&id)
                    .ok_or_else(|| invalid("battle AI actor absent"))?;
                plugin.ai = None;
                plugin.ai_aux.stage = 4;
                return Ok(());
            };
            let actor = handle(
                self.battle
                    .character(id)
                    .ok_or_else(|| invalid("battle AI character was deleted"))?,
            );
            let plugin = self
                .battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| invalid("battle AI control plugin was deleted"))?;
            plugin.ai_aux.algorithm = Some(file);
            plugin.ai = Some(ComThinkEngine::new(source, actor));
            if file == 0 {
                let mut selected = None;
                self.with_battle_ai(assets, id, interpreter, |engine, host, shared| {
                    selected = engine
                        .select(host, shared, AiBudget::default())
                        .map_err(|error| invalid(error.to_string()))?
                        .selector;
                    Ok(())
                })?;
                let plugin = self
                    .battle
                    .plugins
                    .get_mut(&id)
                    .ok_or_else(|| invalid("selector deleted its own control plugin"))?;
                plugin.ai = None;
                plugin.ai_aux.navigator = None;
                if let Some(selected) = selected.filter(|selected| *selected != 0) {
                    plugin.ai_aux.algorithm = Some(u16::try_from(selected).map_err(|_| {
                        invalid("selected algorithm exceeds native positive file number")
                    })?);
                } else {
                    plugin.ai_aux.stage = 4;
                }
            } else {
                self.battle
                    .plugins
                    .get_mut(&id)
                    .ok_or_else(|| invalid("battle AI control plugin was deleted"))?
                    .ai_aux
                    .stage = 2;
            }
            return Ok(());
        }
        if stage != 4 {
            return Ok(());
        }
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| invalid("battle AI character was deleted"))?;
        let plugin = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| invalid("battle AI control plugin was deleted"))?;
        if plugin.modes[0] == 1 || plugin.ai_aux.mode == 1 || !character.live() {
            return Ok(());
        }
        if plugin.ai.is_none() || plugin.ai_aux.paused {
            // No engine or a paused one with action status 10 makes the character get up
            // and drops the answer. Get-up's own refusals (not live, not down, the motion
            // cannot interrupt) are WouldBlock here and leave the character down. Any
            // other error is an invariant of this code (actor/plugin/catalog absent) and is
            // returned like every other dispatch in this file.
            if character.action.public_status() == 10 {
                native_refusal(self.dispatch_battle_action(
                    assets,
                    id,
                    &mut interpreter.random,
                    |character, catalog, _| {
                        character
                            .action
                            .do_get_up(character.action_parameters(), catalog)
                    },
                ))?;
            }
            return Ok(());
        }
        self.with_battle_ai(assets, id, interpreter, |engine, host, shared| {
            engine
                .process(host, shared, sync, AiBudget::default())
                .map_err(|error| invalid(error.to_string()))?;
            Ok(())
        })?;
        if self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.ai.as_ref())
            .is_some_and(ComThinkEngine::halted)
        {
            if self
                .battle
                .plugins
                .get(&id)
                .ok_or_else(|| invalid("battle AI control plugin was deleted"))?
                .ai_aux
                .navigator
                .is_some()
            {
                self.battle_stop_movement(id)?;
            }
            let plugin = self
                .battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| invalid("battle AI control plugin was deleted"))?;
            plugin.ai = None;
            plugin.ai_aux.navigator = None;
        }
        Ok(())
    }
    pub(super) fn battle_ai_combo_branch(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        interpreter: &mut Interpreter,
    ) -> io::Result<bool> {
        let mut taken = false;
        if self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.ai.as_ref())
            .is_none()
        {
            return Ok(false);
        }
        self.with_battle_ai(assets, id, interpreter, |engine, host, _| {
            taken = engine
                .combo_branch(host)
                .map_err(|error| invalid(error.to_string()))?;
            Ok(())
        })?;
        Ok(taken)
    }
    /// The control-group part of a character's deletion on one other slot: the
    /// AI engine's deletion hook (may draw Random) and its navigator. Deletion
    /// never calls this for the deleted slot itself.
    pub(super) fn battle_ai_character_deleted_for(
        &mut self,
        assets: &mut dyn EventAssets,
        recipient: ActorId,
        deleted: ActorId,
        random: Option<&mut EngineRandom>,
    ) -> io::Result<()> {
        if recipient == deleted {
            return Ok(());
        }
        let has_ai = self
            .battle
            .plugins
            .get(&recipient)
            .is_some_and(|plugin| plugin.ai.is_some());
        if has_ai {
            let random = random.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "battle deletion callbacks need the shared RNG",
                )
            })?;
            let identity = handle(
                self.battle
                    .character(deleted)
                    .ok_or_else(|| invalid("AI deletion notification follows shell retirement"))?,
            );
            let mut host =
                BattleAiHost::with_runtime(self, assets, BattleAiRuntime::Deletion(random))?;
            let mut engine = host.world.battle_ai_take(recipient)?;
            let result = engine
                .character_deleted(identity, &mut host)
                .map_err(|error| invalid(error.to_string()));
            host.world.battle_ai_restore(recipient, engine, false);
            result?;
        }
        if let Some(navigator) = self
            .battle
            .plugins
            .get_mut(&recipient)
            .and_then(|plugin| plugin.ai_aux.navigator.as_mut())
        {
            navigator.character_deleted(deleted);
        }
        Ok(())
    }
    fn with_battle_ai(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        interpreter: &mut Interpreter,
        operation: impl FnOnce(
            &mut ComThinkEngine,
            &mut BattleAiHost<'_>,
            &mut ComThinkShared,
        ) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut host = BattleAiHost::new(self, assets, interpreter)?;
        let mut engine = host.world.battle_ai_take(id)?;
        let mut shared = std::mem::take(&mut host.world.battle.ai_shared);
        let result = operation(&mut engine, &mut host, &mut shared);
        host.world.battle.ai_shared = shared;
        host.world.battle_ai_restore(id, engine, true);
        result
    }
    pub(super) fn battle_nearest_landscape(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        point: [f32; 3],
    ) -> io::Result<Option<[f32; 3]>> {
        let mut prepared = super::fall_ground::PreparedFallGround::new(self, assets)?;
        let lines = prepared.battle_lines()?;
        let result = nearest_landscape_point(&lines, point)?.map(|nearest| nearest.point);
        prepared.commit(self, id)?;
        Ok(result)
    }
}

enum BattleAiRuntime<'a> {
    Full(&'a mut Interpreter),
    Deletion(&'a mut EngineRandom),
}
impl BattleAiRuntime<'_> {
    fn random(&mut self) -> &mut EngineRandom {
        match self {
            Self::Full(interpreter) => &mut interpreter.random,
            Self::Deletion(random) => random,
        }
    }
    fn full(&mut self) -> io::Result<&mut Interpreter> {
        match self {
            Self::Full(interpreter) => Ok(interpreter),
            Self::Deletion(_) => Err(invalid(
                "AI deletion callback cannot execute script commands",
            )),
        }
    }
    fn full_ref(&self) -> io::Result<&Interpreter> {
        match self {
            Self::Full(interpreter) => Ok(interpreter),
            Self::Deletion(_) => Err(invalid("AI deletion callback cannot query script globals")),
        }
    }
    fn formation(&mut self) -> super::battle_formation::BattleFormationRuntime<'_> {
        use super::battle_formation::BattleFormationRuntime as Runtime;
        match self {
            Self::Full(interpreter) => Runtime::Full(interpreter),
            Self::Deletion(random) => Runtime::Random(random),
        }
    }
}
struct BattleAiHost<'a> {
    world: &'a mut World,
    assets: &'a mut dyn EventAssets,
    runtime: BattleAiRuntime<'a>,
    local: BTreeMap<u32, AiLocalFacts>,
    metadata: BTreeMap<ActorId, (f32, u8)>,
}
impl<'a> BattleAiHost<'a> {
    fn new(
        world: &'a mut World,
        assets: &'a mut dyn EventAssets,
        interpreter: &'a mut Interpreter,
    ) -> io::Result<Self> {
        Self::with_runtime(world, assets, BattleAiRuntime::Full(interpreter))
    }
    fn with_runtime(
        world: &'a mut World,
        assets: &'a mut dyn EventAssets,
        runtime: BattleAiRuntime<'a>,
    ) -> io::Result<Self> {
        let local = world
            .battle
            .plugins
            .values()
            .filter_map(|plugin| plugin.ai.as_ref())
            .map(|engine| (engine.actor(), engine.local_facts()))
            .collect();
        let mut host = Self {
            world,
            assets,
            runtime,
            local,
            metadata: BTreeMap::new(),
        };
        host.refresh_metadata()?;
        Ok(host)
    }
    fn refresh_metadata(&mut self) -> io::Result<()> {
        for character in &self.world.battle.characters {
            let actor = self
                .world
                .actors
                .get(character.actor)
                .ok_or_else(|| invalid("AI roster references a retired field actor"))?;
            if character.order.character > u32::from(u16::MAX) {
                return Err(invalid("AI identity exceeds native character number"));
            }
            let radius = self.world.battle_move_collision_radius(character.actor)?;
            // Clearing a character zeros the modelling byte. A base battle
            // shell can already report attachment 4 before a model is selected;
            // the modelling sieve reads this byte without that gate. None is
            // the constructor/cleared selector, not missing source metadata
            // (model loading makes its own checks).
            let modeling = actor.modelling_selector.unwrap_or(0);
            self.metadata.insert(character.actor, (radius, modeling));
            if !self.world.battle.plugins.contains_key(&character.actor) {
                return Err(invalid("AI roster has no plugin group"));
            }
        }
        Ok(())
    }
    fn actor(&self, identity: u32) -> io::Result<ActorId> {
        self.world
            .battle
            .characters
            .iter()
            .find(|character| handle(character) == identity)
            .map(|character| character.actor)
            .ok_or_else(|| invalid(format!("AI handle {identity:08x} has no live battle shell")))
    }
    fn optional_actor(&self, identity: Option<u32>) -> io::Result<Option<ActorId>> {
        identity.map(|identity| self.actor(identity)).transpose()
    }
    fn character(&self, id: ActorId) -> io::Result<&BattleCharacter> {
        self.world
            .battle
            .character(id)
            .ok_or_else(|| invalid("AI battle shell was deleted"))
    }
    /// A standard parameter always holds both records; one no hit has
    /// filled yet reads as constructed. Other parameter sets have none.
    fn ad(&self, info: Option<LastHit>, standard: bool) -> Option<AiLastAdInfo> {
        match info {
            Some(info) => Some(AiLastAdInfo {
                other: self.world.battle.character(info.other).map(handle),
                owner: info
                    .owner
                    .and_then(|owner| self.world.battle.character(owner).map(handle)),
                value: info.damage as i32,
                kind: info.kind,
                time: info.time,
                extra: info.extra,
            }),
            None if standard => Some(AiLastAdInfo {
                other: None,
                owner: None,
                value: -1,
                kind: 0,
                time: -1.0,
                extra: 0,
            }),
            None => None,
        }
    }
    fn snapshot(&self, character: &BattleCharacter) -> AiCharacter {
        let plugin = &self.world.battle.plugins[&character.actor];
        let capabilities = character
            .action
            .capabilities(character.action_parameters(), &plugin.catalog);
        let manager = self
            .world
            .battle
            .formations
            .managers
            .iter()
            .find(|manager| {
                manager
                    .members
                    .iter()
                    .flatten()
                    .any(|member| member.actor == character.actor)
            });
        let local = self
            .local
            .get(&handle(character))
            .copied()
            .or_else(|| plugin.ai.as_ref().map(ComThinkEngine::local_facts));
        let tactics = self.world.battle_active_tactics(character.actor, 0);
        let eternal_tactics = self
            .world
            .battle_active_tactics(character.actor, 1)
            .map(|tactic| tactic.id);
        let once_tactics = self
            .world
            .battle_active_tactics(character.actor, 2)
            .map(|tactic| tactic.id);
        let (radius, modeling) = self.metadata[&character.actor];
        AiCharacter {
            handle: handle(character),
            slot: character.actor.index,
            team: character.team,
            leader: character.leader,
            attach_status: character.attach_status,
            live: character.live(),
            effect: character.effect,
            targetable: character.targetable(),
            sucking: character.action.grab.is_some(),
            status: character.action.public_status(),
            switched: character.action.switched,
            can_first_attack: capabilities.can_first_attack,
            can_chain_attack: capabilities.can_chain_attack,
            forbid_miracle: character.action.miracle_cooldown > 0.0,
            formation_member: character.action.formation_member,
            formation_position: manager
                .and_then(|manager| {
                    manager.members.iter().position(|member| {
                        member.is_some_and(|member| member.actor == character.actor)
                    })
                })
                .unwrap_or(0) as u8,
            active_formation: manager
                .filter(|_| character.action.formation_active)
                .map_or(0, |manager| manager.id as u16),
            hp: character.hp as i32,
            hp_max: character.hp_max as i32,
            defence: i32::from(character.damage_stats.defence),
            ailment: character.ailment,
            position: character.position,
            yaw: character.yaw,
            radius,
            target: character
                .target
                .and_then(|target| self.world.battle.character(target).map(handle)),
            cure_target: local.and_then(|local| local.cure_target),
            tactics: tactics.map(|tactic| AiTactics {
                id: tactic.id,
                target: tactic
                    .target
                    .and_then(|target| self.world.battle.character(target).map(handle)),
            }),
            eternal_tactics,
            once_tactics,
            tactics_starting: character.action.tactic.is_some(),
            decoy_time: local.and_then(|local| local.decoy_time),
            comthink_controlled: plugin.ids[0] == 0x102,
            weak_triggers: local.map_or([0; 4], |local| local.weak_triggers),
            modeling_type: modeling,
            attack_select: if plugin.ids[3] == 0x401 {
                plugin.ai_aux.attack_select.clone()
            } else {
                None
            },
            last_attack: self.ad(character.last_attack, plugin.ids[3] == 0x401),
            last_damage: self.ad(character.last_damage, plugin.ids[3] == 0x401),
            down_count: character.action.down_time,
            damage_chain: character.action.damage_chain,
            guard_chain: character.action.guard_chain,
            navigator_active: plugin
                .ai_aux
                .navigator
                .as_ref()
                .is_some_and(|navigator| navigator.active),
        }
    }
    fn action_request(
        &mut self,
        id: ActorId,
        operation: impl FnOnce(
            &mut BattleCharacter,
            &ActionCatalog,
            &mut EngineRandom,
        ) -> io::Result<Vec<ActionEffect>>,
    ) -> io::Result<i32> {
        native_refusal(self.world.dispatch_battle_action(
            self.assets,
            id,
            self.runtime.random(),
            operation,
        ))
    }
    fn status(
        &mut self,
        engine_actor: ActorId,
        id: ActorId,
        param: AiStatusParam,
        context: AiStatusContext,
    ) -> io::Result<i32> {
        let character = self.character(id)?.clone();
        let plugin = &self.world.battle.plugins[&id];
        let capabilities = character
            .action
            .capabilities(character.action_parameters(), &plugin.catalog);
        Ok(match param {
            AiStatusParam::VoltyPercent => {
                if character.action.can_volty_break()
                    && character.ailment != 2
                    && !character.action.formation_member
                {
                    crate::combat::ai::status_percent(ee::div(
                        f32::from(character.volty.value.min(100)),
                        100.0,
                    ))
                } else {
                    0
                }
            }
            AiStatusParam::Volty => i32::from(character.volty.value),
            AiStatusParam::CanTactics => {
                // This reads the live leader nibble, which a leader change
                // updates independently of the spawn order. The tactics start
                // check also excludes any pending issuer, including another
                // team's leader, before entering the sender.
                i32::from(
                    character.leader
                        && capabilities.can_tactics
                        && self
                            .world
                            .battle
                            .characters
                            .iter()
                            .all(|other| other.action.tactic.is_none()),
                )
            }
            AiStatusParam::CanFormation => i32::from(
                !character.action.formation_active
                    && self.world.battle_can_formation(0xffff, id)?,
            ),
            AiStatusParam::CanGuard => i32::from(capabilities.can_guard),
            AiStatusParam::CharacterSpecific => match character.order.character {
                // The character's main script data holds a packed motion
                // request owned by CharacterAnim.
                0x441 => i32::from(self.world.actors.get(id).is_some_and(|actor| {
                    actor
                        .anim
                        .running()
                        .is_some_and(|request| request.index & 0x00ff_ffff == 3)
                })),
                0x3ed => {
                    let seed = self.world.session_seed.as_ref().ok_or_else(|| {
                        invalid("AI item-capacity query has no persistent personal source")
                    })?;
                    let number = self.world.resolve_inventory_character(u32::from(
                        seed.state.config.current_character(),
                    ))?;
                    if let Some(person) = seed.state.people.get(number) {
                        let table = lycoris_formats::item_parameters::ItemParameters::parse(
                            &seed.resources.item_parameters,
                            1024,
                        )?;
                        let held = person.inventory.one_item_num(&table, 0x361)?;
                        i32::from(if held != 0 {
                            held < 99
                        } else {
                            person
                                .inventory
                                .free_slots(crate::inventory::special_bank(&table, 0x361)?)
                                > 0
                        })
                    } else {
                        0
                    }
                }
                0x9f => {
                    let identity = handle(self.character(engine_actor)?);
                    self.action(identity, AiAction::NavigatorSefaid)?;
                    0
                }
                _ => 0,
            },
            AiStatusParam::IsMoving => {
                // The active move is queried before testing the current
                // engine's navigator.
                i32::from(plugin.selected_move_is_moving()? || context.navigator_active)
            }
            AiStatusParam::OffHeight => {
                let actor = self
                    .world
                    .actors
                    .get(id)
                    .ok_or_else(|| invalid("off-height actor absent"))?;
                if !actor.collision_present
                    || actor.floor.last_height == crate::movement::FOLLOW_OFF_HEIGHT
                {
                    0
                } else {
                    i32::from(
                        (character.position[1]
                            - (actor.floor.last_height - plugin.movement.flying_height))
                            .abs()
                            > 10.0,
                    )
                }
            }
            AiStatusParam::ChainNumber => i32::from(character.action.chain_step),
            AiStatusParam::DamageGuardRate => {
                if capabilities.can_guard {
                    revenge_rate(
                        &plugin.ai_aux,
                        param,
                        context
                            .formation_damage_chains
                            .unwrap_or(character.action.damage_chain),
                    )?
                } else {
                    0
                }
            }
            AiStatusParam::DamageAttackRate => revenge_rate(
                &plugin.ai_aux,
                param,
                context
                    .formation_damage_chains
                    .unwrap_or(character.action.damage_chain),
            )?,
            AiStatusParam::GuardAttackRate => revenge_rate(
                &plugin.ai_aux,
                param,
                context
                    .formation_guard_chains
                    .unwrap_or(character.action.guard_chain),
            )?,
            AiStatusParam::StandNumber => i32::from(character.order.stand),
            AiStatusParam::FormationCount => checked_int(
                self.world
                    .battle
                    .formations
                    .managers
                    .iter()
                    .find(|manager| {
                        manager
                            .members
                            .iter()
                            .flatten()
                            .any(|member| member.actor == id)
                    })
                    .map_or(-1.0, |manager| manager.elapsed),
            )?,
            AiStatusParam::EscapeDirection => {
                let mut sum = [0.0f32; 3];
                let mut found = false;
                let members = self
                    .world
                    .battle
                    .characters
                    .iter()
                    .filter(|member| {
                        if character.team == 0xf {
                            member.actor == id
                        } else {
                            member.actor != id
                                && member.team == character.team
                                && member.action.formation_member
                        }
                    })
                    .map(|member| member.actor)
                    .collect::<Vec<_>>();
                for member in members {
                    let slot = self.snapshot(self.character(member)?).formation_position;
                    if let Some(point) = self.world.battle_formation_cannot_move_point(id, slot)? {
                        // `sub.s` own - point, normalized (rsqrt.s of (x*x +
                        // y*y) + z*z; a zero vector stays zero), `add.s` into
                        // the sum.
                        let difference = [
                            ee::sub(character.position[0], point[0]),
                            ee::sub(character.position[1], point[1]),
                            ee::sub(character.position[2], point[2]),
                            0.0,
                        ];
                        let inverse = ee::rsqrt(1.0, ee::length2(difference));
                        for lane in 0..3 {
                            sum[lane] = ee::add(sum[lane], ee::mul(difference[lane], inverse));
                        }
                        found = true;
                    }
                }
                if found {
                    escape_direction_degrees(sum)
                } else {
                    -1
                }
            }
            _ => {
                return Err(invalid(format!(
                    "direct AI status {} was incorrectly sent to the live host",
                    param as u8
                )));
            }
        })
    }
    fn stop_rotate(&mut self, id: ActorId) -> io::Result<()> {
        self.world.battle_stop_rotation(id)
    }
    fn process_navigator(&mut self, id: ActorId) -> io::Result<()> {
        let navigator = self
            .world
            .battle
            .plugins
            .get_mut(&id)
            .and_then(|plugin| plugin.ai_aux.navigator.take());
        if let Some(mut navigator) = navigator {
            let result = navigator.process(self, id);
            if let Some(plugin) = self.world.battle.plugins.get_mut(&id) {
                plugin.ai_aux.navigator = Some(navigator);
            }
            result?;
        }
        Ok(())
    }
}

impl ComThinkHost for BattleAiHost<'_> {
    fn publish_ai_state(&mut self, actor: u32, state: AiLocalFacts) {
        self.local.insert(actor, state);
    }
    fn take_tactics_received(&mut self, identity: u32) -> io::Result<bool> {
        let actor = self.actor(identity)?;
        Ok(self
            .world
            .battle
            .plugins
            .get_mut(&actor)
            .is_some_and(|plugin| std::mem::take(&mut plugin.ai_aux.tactics_received_pending)))
    }
    fn process_navigator(&mut self, identity: u32) -> io::Result<()> {
        let actor = self.actor(identity)?;
        BattleAiHost::process_navigator(self, actor)
    }
    fn random(&mut self) -> &mut EngineRandom {
        self.runtime.random()
    }
    fn globals(&self) -> AiGlobals {
        AiGlobals {
            hero: self
                .world
                .battle
                .characters
                .iter()
                .find(|character| character.controlled_hero)
                .map(handle),
            battle_frames: self.world.battle.elapsed,
            battle_script: self
                .world
                .battle
                .runtime
                .as_ref()
                .map_or(0, |runtime| runtime.settings().script),
            world_clock: self.world.map.world_clock.current() as u32,
            map: self.world.map.slots.slots()[0]
                .resource
                .map_or(0, |resource| resource.map as u16),
            deleted_by_team: self.world.battle.deleted_by_team,
        }
    }
    fn characters(&self) -> Vec<AiCharacter> {
        self.world
            .battle
            .characters
            .iter()
            .map(|character| self.snapshot(character))
            .collect()
    }
    fn event_value(&self, index: u8) -> io::Result<i32> {
        Ok(self.runtime.full_ref()?.values.global[usize::from(index)] as i32)
    }
    fn event_flag(&self, index: u16) -> io::Result<bool> {
        Ok(self.runtime.full_ref()?.flags.get(u32::from(index)))
    }
    fn action(&mut self, identity: u32, action: AiAction) -> io::Result<i32> {
        let actor = self.actor(identity)?;
        let result = match action {
            AiAction::StopAllMove => {
                self.world.battle_stop_movement(actor)?;
                self.stop_rotate(actor)?;
                if let Some(navigator) = self
                    .world
                    .battle
                    .plugins
                    .get_mut(&actor)
                    .ok_or_else(|| invalid("AI action control plugin was deleted"))?
                    .ai_aux
                    .navigator
                    .as_mut()
                {
                    navigator.active = false;
                }
                Ok(0)
            }
            AiAction::StopNavigator => {
                if let Some(navigator) = self
                    .world
                    .battle
                    .plugins
                    .get_mut(&actor)
                    .ok_or_else(|| invalid("AI action control plugin was deleted"))?
                    .ai_aux
                    .navigator
                    .as_mut()
                {
                    navigator.active = false;
                    self.world.battle_stop_movement(actor)?;
                }
                Ok(0)
            }
            AiAction::StopMove => {
                self.world.battle_stop_movement(actor)?;
                Ok(0)
            }
            AiAction::StopRotate => {
                self.stop_rotate(actor)?;
                Ok(0)
            }
            AiAction::MoveToCharacter {
                target,
                mode,
                distance,
                angle,
                flags,
            } => {
                let target = self.actor(target)?;
                self.world.battle_start_movement(
                    actor,
                    MovementRequest::Character {
                        target,
                        mode: i32::from(mode),
                        magnitude: distance,
                        angle_offset: angle,
                        flags,
                    },
                )?;
                Ok(0)
            }
            AiAction::MoveToPoint {
                point,
                mode,
                distance,
                angle,
                flags,
            } => {
                self.world.battle_start_movement(
                    actor,
                    MovementRequest::Point {
                        point,
                        mode: i32::from(mode),
                        magnitude: distance,
                        angle_offset: angle,
                        flags,
                    },
                )?;
                Ok(0)
            }
            AiAction::MoveDirection {
                mode,
                distance,
                angle,
                flags,
            } => {
                self.world.battle_start_movement(
                    actor,
                    MovementRequest::Direction {
                        mode: i32::from(mode),
                        magnitude: distance,
                        yaw: angle,
                        flags,
                    },
                )?;
                Ok(0)
            }
            AiAction::MoveToFormation {
                mode,
                distance,
                flags,
            } => {
                let navigator = self
                    .world
                    .battle
                    .plugins
                    .get_mut(&actor)
                    .ok_or_else(|| invalid("AI action control plugin was deleted"))?
                    .ai_aux
                    .navigator
                    .take();
                if let Some(mut navigator) = navigator {
                    let result = navigator.start(self, actor, mode as u8, distance, flags);
                    self.world
                        .battle
                        .plugins
                        .get_mut(&actor)
                        .ok_or_else(|| invalid("AI action control plugin was deleted"))?
                        .ai_aux
                        .navigator = Some(navigator);
                    result?;
                }
                Ok(0)
            }
            AiAction::Attack { id, target } => {
                let target = self.optional_actor(target)?;
                let request = match id {
                    -1 => AttackRequest::NextCombo,
                    -2 => AttackRequest::GrabLoop,
                    -3 => AttackRequest::VoltyAttack,
                    0..=255 => AttackRequest::Explicit {
                        id: id as u8,
                        wide_member_zero: false,
                    },
                    _ => return Err(invalid("native attack id exceeds action input byte")),
                };
                self.action_request(actor, move |character, catalog, _| {
                    character.action.do_attack(
                        request,
                        target,
                        character.action_parameters(),
                        catalog,
                    )
                })
            }
            AiAction::MagicCharge { level, target } => {
                let target = self.optional_actor(target)?;
                self.action_request(actor, move |character, catalog, random| {
                    character.action.do_magic_charge(
                        level,
                        target,
                        character.action_parameters(),
                        catalog,
                        random,
                    )
                })
            }
            AiAction::Pray { level } => self.action_request(actor, move |character, catalog, _| {
                character
                    .action
                    .do_pray(level, character.action_parameters(), catalog)
            }),
            AiAction::VoltyBreak => self
                .world
                .battle_start_volty(self.assets, self.runtime.full()?, actor)
                .map(|accepted| if accepted { 0 } else { -1 }),
            AiAction::Provoke => self.action_request(actor, |character, catalog, _| {
                character
                    .action
                    .do_provoke(character.action_parameters(), catalog)
            }),
            AiAction::Switch => self.action_request(actor, |character, catalog, _| {
                character
                    .action
                    .do_switch(character.action_parameters(), catalog)
            }),
            AiAction::GetUp => self.action_request(actor, |character, catalog, _| {
                character
                    .action
                    .do_get_up(character.action_parameters(), catalog)
            }),
            AiAction::BackStep => self.action_request(actor, |character, catalog, _| {
                character.action.do_backstep(
                    character.target,
                    character.action_parameters(),
                    catalog,
                )
            }),
            AiAction::FakeDown { pitch, yaw, kind } => self.world.battle_ai_damage_motion_only(
                self.assets,
                actor,
                pitch,
                yaw,
                kind,
                self.runtime.random(),
            ),
            AiAction::SetFakeDeath(fake) => {
                self.world
                    .battle
                    .character_mut(actor)
                    .ok_or_else(|| invalid("AI action character was deleted"))?
                    .action
                    .fake_death = fake;
                Ok(0)
            }
            AiAction::RotateToCharacter { target, angle } => {
                let target = self.actor(target)?;
                native_refusal(self.world.battle_rotate_to_character(actor, target, angle))
            }
            AiAction::RotateToDirection { angle, force } => {
                native_refusal(self.world.battle_rotate_to_direction(actor, angle, force))
            }
            AiAction::SetTarget(target) => {
                let target = self.optional_actor(target)?;
                self.world
                    .battle
                    .character_mut(actor)
                    .ok_or_else(|| invalid("AI target character was deleted"))?
                    .target = target;
                Ok(0)
            }
            AiAction::SetCureTarget(target) => {
                if let Some(local) = self.local.get_mut(&identity) {
                    local.cure_target = target;
                }
                Ok(0)
            }
            AiAction::Guard { direction } => {
                self.action_request(actor, move |character, catalog, _| {
                    character.action.do_guard(
                        direction == 0,
                        character.action_parameters(),
                        catalog,
                    )
                })
            }
            AiAction::SendTactics { id, first, second } => {
                let recipient = self.optional_actor(first)?;
                let target = self.optional_actor(second)?;
                self.world
                    .battle_send_tactics(
                        self.assets,
                        actor,
                        recipient,
                        id,
                        target,
                        self.runtime.random(),
                    )
                    .map(|accepted| if accepted { 0 } else { -1 })
            }
            AiAction::RemoveTactics { id } => {
                self.world.battle_remove_tactics(actor, id)?;
                Ok(0)
            }
            AiAction::StartFormation { id } => match &mut self.runtime {
                BattleAiRuntime::Full(interpreter) => {
                    self.world.battle_start_formation_with_scripts(
                        self.assets,
                        i32::from(id),
                        actor,
                        interpreter,
                    )
                }
                BattleAiRuntime::Deletion(random) => {
                    self.world
                        .battle_start_formation(self.assets, i32::from(id), actor, random)
                }
            }
            .map(|accepted| if accepted { 0 } else { -1 }),
            AiAction::FlyingHeight { height, range } => {
                self.world
                    .battle
                    .plugins
                    .get_mut(&actor)
                    .ok_or_else(|| invalid("AI flying-height writer has no movement plugin"))?
                    .movement
                    .set_flying_height(height, range)?;
                Ok(0)
            }
            AiAction::FlyingSpeed(speed) => {
                self.world
                    .battle
                    .plugins
                    .get_mut(&actor)
                    .ok_or_else(|| invalid("AI flying-speed writer has no movement plugin"))?
                    .movement
                    .set_flying_speed(speed)?;
                Ok(0)
            }
            AiAction::SuitableDistance(distance) => {
                self.world
                    .battle
                    .plugins
                    .get_mut(&actor)
                    .ok_or_else(|| invalid("AI suitable-distance writer has no movement plugin"))?
                    .movement
                    .set_suitable_distance(distance)?;
                Ok(0)
            }
            AiAction::CureHp {
                character,
                amount,
                display,
            } => {
                let character = self.actor(character)?;
                self.world
                    .battle_cure_hp(self.assets, character, amount as u32, display)?;
                Ok(0)
            }
            AiAction::SetAilment {
                character,
                ailment,
                duration,
            } => {
                let character = self.actor(character)?;
                // Ailment 0 is the full cure.
                self.world.battle_set_ailment(
                    self.assets,
                    character,
                    ailment,
                    duration,
                    &mut self.runtime.formation(),
                )?;
                Ok(0)
            }
            AiAction::NavigatorSefaid => {
                self.action(identity, AiAction::StopNavigator)?;
                let map = u32::from(self.globals().map);
                let mut points = Vec::new();
                for number in 0xa0..0xb4 {
                    points.push(
                        self.assets
                            .map_stand_position(map, number)?
                            .filter(|pose| !pose.empty)
                            .map(|pose| pose.authored),
                    );
                }
                self.world
                    .battle
                    .plugins
                    .get_mut(&actor)
                    .ok_or_else(|| invalid("AI action control plugin was deleted"))?
                    .ai_aux
                    .navigator = Some(AiSefaidNavigator::new(points)?);
                Ok(0)
            }
        };
        if result.is_ok() {
            self.refresh_metadata()?;
        }
        result
    }
    fn query(&mut self, identity: u32, query: AiHostQuery) -> io::Result<AiHostAnswer> {
        let actor = self.actor(identity)?;
        Ok(match query {
            AiHostQuery::StandPosition { number } => AiHostAnswer::Stand(
                self.assets
                    .map_stand_position(u32::from(self.globals().map), u32::from(number))?
                    .filter(|pose| !pose.empty)
                    .map(|pose| AiStandPosition {
                        position: pose.authored,
                        yaw: pose.rotation[1],
                    }),
            ),
            AiHostQuery::CanArrange { position, yaw } => AiHostAnswer::Boolean(
                self.world
                    .battle_can_arrange(self.assets, actor, position, yaw)?,
            ),
            AiHostQuery::NearestLandscape => {
                let point = self.character(actor)?.position;
                AiHostAnswer::NearestPoint(self.world.battle_nearest_landscape(
                    self.assets,
                    actor,
                    point,
                )?)
            }
            AiHostQuery::IsAilmentEffective { ailment } => {
                AiHostAnswer::Boolean(self.world.battle_is_ailment_effective(actor, ailment)?)
            }
            AiHostQuery::StatusParam {
                character,
                param,
                context,
            } => {
                let character = self.actor(character)?;
                AiHostAnswer::Status([self.status(actor, character, param, context)?, 0])
            }
        })
    }
}
