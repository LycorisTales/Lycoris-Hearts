//! Mod feature `kh2-combo`'s limit in the battle: the command menu's
//! entry for it, its start, its prompt and the presses that answer it, the
//! time gauge, the protection while it runs, the carrying rules that move
//! Jack through its motion, and the background's tint while it runs.
//!
//! The command menu reads [`World::kh2_limit_status`] and
//! [`World::kh2_limit_prompt`], and calls [`World::kh2_limit_start`] and
//! [`World::kh2_limit_press`].
use super::{EventAssets, World};
use crate::{
    actors::ActorId,
    combat::{
        collision::{HitDisposition, HitOutcome, Reaction},
        kh2_combo::FRAME_TICKS,
        kh2_limit::{
            Carry, Carrying, Drive, FRAME, Limit, LimitData, LimitPrompt, LimitStatus, TINT_COLOUR,
            Tint,
        },
        kh2_magic::{Grant, Steps},
    },
    rng::EngineRandom,
};
use std::io;

/// Jack's turn rate toward the way the carrying rules point him, radians
/// per tick.
const TURN_RATE: f32 = std::f32::consts::PI / 16.0;

/// The body point the carrying rules measure Jack from.
const CENTRE_POINT: u32 = 0x4001;

/// A debug launch's start, in place of a command.
const DEBUG_START: u16 = 0;

/// The character halt bit the limit's start holds the enemies with.
const STOP_HALT: u8 = 0x80;

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn length(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

impl World {
    fn kh2_limit_data(&self) -> Option<LimitData> {
        self.kh2_combo.as_deref()?.limit_attack
    }

    /// Jack's running limit, when one runs or its motion still carries him.
    pub(crate) fn kh2_limit(&self, id: ActorId) -> Option<&Limit> {
        self.battle.plugins.get(&id)?.kh2_limit.as_deref()
    }

    fn kh2_put_limit(&mut self, id: ActorId, limit: Option<Limit>) {
        if let Some(plugin) = self.battle.plugins.get_mut(&id) {
            plugin.kh2_limit = limit.map(Box::new);
        }
    }

    fn kh2_tint_mut(&mut self, id: ActorId) -> Option<&mut Option<Tint>> {
        self.battle
            .plugins
            .get_mut(&id)
            .map(|plugin| &mut plugin.kh2_tint)
    }

    /// The background's tint from the battle's limits, per channel in
    /// 128ths: the map's colour and the fog colour are multiplied by it.
    pub(crate) fn kh2_background_tint(&self) -> [u8; 3] {
        crate::combat::kh2_limit::tint_product(
            self.battle
                .plugins
                .values()
                .filter_map(|plugin| plugin.kh2_tint.as_ref())
                .map(Tint::bytes),
        )
    }

    /// The background holds the limit's tint while the limit is `live`,
    /// turning toward it from wherever a tint still fading back has got to
    /// (a state saved before the tint existed picks it up here too), and
    /// turns back once the limit ends.
    fn kh2_limit_tint(&mut self, id: ActorId, live: bool) {
        let Some(slot) = self.kh2_tint_mut(id) else {
            return;
        };
        *slot = match (live, *slot) {
            (true, None) => Some(Tint::rise(TINT_COLOUR, 0.0)),
            (true, Some(tint)) if tint.step < 0.0 => Some(Tint::rise(TINT_COLOUR, tint.value)),
            (false, Some(mut tint)) if tint.step >= 0.0 => {
                tint.fade();
                Some(tint)
            }
            (_, now) => now,
        };
    }

    /// One tick of `id`'s background tint; a tint that has faded back to
    /// nothing is dropped.
    fn kh2_tint_run(&mut self, id: ActorId) {
        if let Some(slot) = self.kh2_tint_mut(id)
            && let Some(tint) = slot
            && !tint.tick()
        {
            *slot = None;
        }
    }

    /// The scripted limit commands a debug launch asked for (game tick,
    /// command; 0 starts the limit). A host launch choice, never game state.
    pub fn set_kh2_debug_limits(&mut self, commands: Vec<(u64, u16)>) {
        self.kh2_debug_limits = commands;
    }

    /// The menu's limit entry for Jack: unknown until the ability is on,
    /// greyed while a limit runs or the Volty gauge is short of full, else
    /// usable. `None` without KH2 combat or a limit in the pack.
    pub fn kh2_limit_status(&self, id: ActorId) -> Option<LimitStatus> {
        self.kh2_limit_data()?;
        if !self.kh2_combo_owner(id) {
            return None;
        }
        if !self.kh2_abilities().trinity_limit() {
            return Some(LimitStatus::Unknown);
        }
        let running = self.kh2_limit(id).is_some_and(|limit| limit.live);
        let alive = self.battle.character(id).is_some_and(|c| c.hp > 0);
        let full = self
            .battle
            .character(id)
            .is_some_and(|c| c.volty.value >= VOLTY_FULL);
        Some(if running || !full || !alive {
            LimitStatus::Greyed
        } else {
            LimitStatus::Usable
        })
    }

    /// While a limit runs: its finish (in place of the menu's limit entry)
    /// and, while a command could start now, its repeat (on the reaction
    /// button).
    pub fn kh2_limit_prompt(&self, id: ActorId) -> Option<LimitPrompt> {
        let data = self.kh2_limit_data()?;
        let limit = self.kh2_limit(id).filter(|limit| limit.live)?;
        if !limit.goes_on() {
            return None;
        }
        Some(LimitPrompt {
            repeat: self.kh2_limit_decide(id).then_some(data.repeat),
            finish: data.finish,
        })
    }

    /// Whether a command could start now: Jack stands, or a window of the
    /// move he plays lets one in.
    fn kh2_limit_decide(&self, id: ActorId) -> bool {
        let Some(data) = self.kh2_combo.as_deref() else {
            return false;
        };
        let state = self.kh2_state(id);
        // The limit's own motion, asked for but not yet playing, lets
        // nothing in.
        let attacking = self
            .battle
            .character(id)
            .is_some_and(|character| character.action.kind == 4);
        if !attacking
            && data
                .limit_attack
                .is_some_and(|limit| state.motion == Some(limit.motion))
        {
            return false;
        }
        self.kh2_command_grant(id, data, &state, true).is_some()
    }

    /// Starts the limit: needs it usable, a full Volty gauge, a window that
    /// lets a command in, and no ailment that stops attacks. The gauge then
    /// runs down as the limit's time. Answers whether it started.
    pub fn kh2_limit_start(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        let Some(data) = self.kh2_limit_data() else {
            return Ok(false);
        };
        if self.kh2_limit_status(id) != Some(LimitStatus::Usable) || !self.kh2_limit_decide(id) {
            return Ok(false);
        }
        let ailment = self.battle.character(id).map_or(0, |c| c.ailment);
        if !crate::combat::action::ailment_can_attack(ailment) {
            return Ok(false);
        }
        let mut limit = Limit::start(&data);
        if !self.kh2_limit_motion(assets, id, &data, &mut limit, random)? {
            return Ok(false);
        }
        self.kh2_put_limit(id, Some(limit));
        self.kh2_limit_stop_enemies(id);
        Ok(true)
    }

    /// The limit's start stops every enemy fighter for one frame: each sits
    /// out its next [`FRAME_TICKS`] Runs, held by its character halt, and is
    /// let go on the Run after. Repeats don't stop them again.
    fn kh2_limit_stop_enemies(&mut self, id: ActorId) {
        let Some(team) = self.battle.character(id).map(|c| c.team) else {
            return;
        };
        let enemies: Vec<ActorId> = self
            .battle
            .characters
            .iter()
            .filter(|c| c.team != team && !c.effect)
            .map(|c| c.actor)
            .collect();
        for enemy in enemies {
            let Some(plugin) = self.battle.plugins.get_mut(&enemy) else {
                continue;
            };
            plugin.kh2_stop = FRAME_TICKS + 1;
            self.set_character_halt(enemy, STOP_HALT, STOP_HALT);
        }
    }

    /// Before character `id`'s Run: an enemy the limit stopped sits this Run
    /// out while Runs of its stop are left, and the Run after them lets it
    /// go. A Run something else holds (a pause) doesn't count.
    pub(crate) fn kh2_limit_stop_run(&mut self, id: ActorId) {
        let Some(left) = self
            .battle
            .plugins
            .get(&id)
            .map(|plugin| plugin.kh2_stop)
            .filter(|left| *left != 0)
        else {
            return;
        };
        let held_otherwise = self
            .actors
            .get(id)
            .is_some_and(|actor| actor.halt_mask & !STOP_HALT != 0);
        let left = match left {
            1 => 0,
            left if held_otherwise => left,
            left => left - 1,
        };
        if let Some(plugin) = self.battle.plugins.get_mut(&id) {
            plugin.kh2_stop = left;
        }
        if left == 0 {
            self.set_character_halt(id, 0, STOP_HALT);
        }
    }

    /// Answers the running limit's prompt with `command`: the repeat plays
    /// the motion again at a target chosen afresh, the finish ends the
    /// limit. Needs the command offered and a window that lets a command in.
    /// Answers whether it was taken.
    pub fn kh2_limit_press(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        command: u16,
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        let Some(data) = self.kh2_limit_data() else {
            return Ok(false);
        };
        let Some(prompt) = self.kh2_limit_prompt(id) else {
            return Ok(false);
        };
        let Some(mut limit) = self.kh2_limit(id).cloned() else {
            return Ok(false);
        };
        if command == prompt.finish && self.kh2_limit_decide(id) {
            limit.offering = false;
        } else if prompt.repeat == Some(command) {
            limit.repeat(&data);
            if !self.kh2_limit_motion(assets, id, &data, &mut limit, random)? {
                return Ok(false);
            }
        } else {
            return Ok(false);
        }
        self.kh2_put_limit(id, Some(limit));
        Ok(true)
    }

    /// The limit's motion starts over at the lock-on target, else the
    /// nearest enemy within the search distance, with fresh carrying rules.
    fn kh2_limit_motion(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        data: &LimitData,
        limit: &mut Limit,
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        let Some(combo) = self.kh2_combo.clone() else {
            return Ok(false);
        };
        let row = usize::from(data.motion);
        if combo.motions.get(row).is_none_or(|motion| !motion.limit) {
            return Ok(false);
        }
        let Some(root) = self.battle.character(id).map(|c| c.position) else {
            return Ok(false);
        };
        let target = self
            .kh2_lock_on_target(id)
            .or_else(|| self.kh2_limit_search(id, data.search));
        self.kh2_start_row(
            assets,
            id,
            &combo,
            row,
            Steps::default().after(Grant::Free),
            true,
            random,
        )?;
        if self.kh2_state(id).motion != Some(data.motion) {
            return Ok(false);
        }
        let mut carry = Carrying {
            target: target.map(|t| u32::from(t.index)),
            point: root,
            ..Carrying::default()
        };
        if let Some(centre) = target.and_then(|t| self.kh2_victim_centre(t)) {
            carry.point = centre;
            let d = sub(centre, root);
            if d[0] != 0.0 || d[2] != 0.0 {
                carry.wish = Some(d[0].atan2(d[2]));
            }
        }
        limit.carry = Some(carry);
        Ok(true)
    }

    /// The nearest living enemy whose distance on the ground lies within
    /// `range`, in any direction.
    fn kh2_limit_search(&self, id: ActorId, range: f32) -> Option<ActorId> {
        let me = self.battle.character(id)?;
        self.battle
            .characters
            .iter()
            .filter(|other| other.actor != id && other.team != me.team && other.hp > 0)
            .map(|other| {
                let to = [
                    other.position[0] - me.position[0],
                    other.position[2] - me.position[2],
                ];
                ((to[0] * to[0] + to[1] * to[1]).sqrt(), other.actor)
            })
            .filter(|(distance, _)| *distance <= range)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, actor)| actor)
    }

    /// Jack's centre, the point the carrying rules measure him from.
    fn kh2_limit_centre(&self, id: ActorId) -> Option<[f32; 3]> {
        let character = self.battle.character(id)?;
        let p = character.position;
        let (s, c) = character.yaw.sin_cos();
        let root = [
            [c, 0.0, -s, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [s, 0.0, c, 0.0],
            [p[0], p[1], p[2], 1.0],
        ];
        match self.kh2_body_point(id, CENTRE_POINT, root) {
            Some(point) => Some([point[3][0], point[3][1], point[3][2]]),
            None => {
                let mut centre = p;
                centre[1] -= self.kh2_middle(id);
                Some(centre)
            }
        }
    }

    /// The distance from `point` to the surface of `target`'s body.
    fn kh2_limit_surface(&self, target: ActorId, point: [f32; 3]) -> Option<f32> {
        let centre = self.kh2_victim_centre(target)?;
        let radius = self.battle_move_collision_radius(target).unwrap_or(0.0);
        Some(length(sub(centre, point)) - radius)
    }

    fn kh2_limit_target(&self, carry: &Carrying) -> Option<ActorId> {
        let index = u16::try_from(carry.target?).ok()?;
        self.battle
            .characters
            .iter()
            .find(|c| c.actor.index == index && c.hp > 0)
            .map(|c| c.actor)
    }

    /// Every hit on Jack is dropped while his limit runs.
    pub(crate) fn kh2_limit_shield(
        &self,
        attacker: ActorId,
        victim: ActorId,
    ) -> Option<HitOutcome> {
        if attacker == victim
            || !self.kh2_combo_owner(victim)
            || !self.kh2_limit(victim).is_some_and(|limit| limit.live)
        {
            return None;
        }
        Some(HitOutcome {
            disposition: HitDisposition::Invincible,
            damage: 0,
            aux: -1,
            element: 0,
            critical: false,
            critical_bonus_applied: false,
            guarded: false,
            reaction: Reaction::None,
            died: false,
            owner: None,
            hit_kind: 3,
            effect_flags: 0,
            events: Vec::new(),
        })
    }

    /// One Run of the limit, after Jack's motion tick and before his move:
    /// a debug launch's commands; the control's test (time left and the
    /// prompt still offered, else the limit ends and the background's tint
    /// turns back); the time gauge; the carrying rules while the motion
    /// plays; then the tint's own tick, which goes on after the limit.
    pub(crate) fn kh2_limit_run(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let ran = self.kh2_limit_step(assets, id, random);
        let live = self.kh2_limit(id).is_some_and(|limit| limit.live);
        self.kh2_limit_tint(id, live);
        self.kh2_tint_run(id);
        ran
    }

    fn kh2_limit_step(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let Some(data) = self.kh2_limit_data() else {
            return Ok(());
        };
        if let Some(&(_, command)) = self
            .kh2_debug_limits
            .iter()
            .filter(|(at, _)| *at <= self.tick)
            .min_by_key(|(at, _)| *at)
        {
            let taken = if command == DEBUG_START {
                self.kh2_limit_start(assets, id, random)?
            } else {
                self.kh2_limit_press(assets, id, command, random)?
            };
            if taken
                && let Some(at) = self
                    .kh2_debug_limits
                    .iter()
                    .position(|&(at, c)| at <= self.tick && c == command)
            {
                self.kh2_debug_limits.remove(at);
            }
        }
        let Some(mut limit) = self.kh2_limit(id).cloned() else {
            return Ok(());
        };
        let state = self.kh2_state(id);
        let playing = state.motion == Some(data.motion)
            && self
                .battle
                .character(id)
                .is_some_and(|character| character.action.kind == 4);
        if limit.live {
            if limit.goes_on() {
                let rate = match self.kh2_combo.as_ref().and_then(|combo| combo.support) {
                    Some(support) => self.kh2_abilities().limit_drain_rate(&support),
                    None => 1.0,
                };
                let paused = state.motion == Some(data.motion) && data.paused(state.tick);
                limit.time = crate::combat::kh2_limit::drain(limit.time, rate, paused);
            } else {
                limit.live = false;
                limit.offering = false;
            }
            // The Volty gauge shows the time left, and is spent when it ends.
            let left = if limit.live { limit.remaining() } else { 0.0 };
            let mut gauge = crate::combat::character::VoltyGauge::default();
            gauge.set((left * f32::from(VOLTY_FULL)).ceil() as i32);
            self.battle_commit_volty(id, gauge)?;
        }
        if let Some(mut carry) = limit.carry.take() {
            if playing {
                carry.seen = true;
                self.kh2_limit_carry(id, &data, &mut carry, state.tick)?;
                limit.carry = Some(carry);
            } else if !carry.seen {
                limit.carry = Some(carry);
            }
        }
        let keep = limit.live || limit.carry.is_some();
        self.kh2_put_limit(id, keep.then_some(limit));
        Ok(())
    }

    /// One Run of the carrying rules at motion tick `tick`: on frame Runs
    /// the window's drive sets the velocity; every Run Jack turns toward
    /// the way he is pointed and moves by the velocity.
    fn kh2_limit_carry(
        &mut self,
        id: ActorId,
        data: &LimitData,
        carry: &mut Carrying,
        tick: u16,
    ) -> io::Result<()> {
        if carry.runs % 2 == 0 {
            let target = self.kh2_limit_target(carry);
            let Some(root) = self.battle.character(id).map(|c| c.position) else {
                return Ok(());
            };
            let centre = self.kh2_limit_centre(id).unwrap_or(root);
            match Carry::at(data, tick, carry.runs == 0) {
                Carry::Snap => {
                    let drive = match target {
                        Some(target) => {
                            let to = self.battle.character(target).map_or(root, |c| c.position);
                            let d = sub(to, root);
                            if d[0] != 0.0 || d[2] != 0.0 {
                                let yaw = d[0].atan2(d[2]);
                                self.kh2_face(id, yaw)?;
                                carry.wish = Some(yaw);
                            }
                            let surface = self.kh2_limit_surface(target, root).unwrap_or(0.0);
                            Drive::snap(data, d, surface)
                        }
                        None => {
                            let d = sub(carry.point, root);
                            Drive::along(d, length(d) / FRAME)
                        }
                    };
                    carry.velocity = drive.velocity(carry.velocity, carry.keep);
                }
                Carry::Approach => {
                    if let Some(target) = target {
                        if let Some(point) = self.kh2_victim_centre(target) {
                            carry.point = point;
                        }
                        if let Some(surface) = self.kh2_limit_surface(target, centre) {
                            carry.surface = surface;
                        }
                    }
                    let d = sub(carry.point, centre);
                    if d[0] != 0.0 || d[2] != 0.0 {
                        carry.wish = Some(d[0].atan2(d[2]));
                    }
                    let drive = Drive::approach(data, d, carry.surface)
                        .unwrap_or_else(|| self.kh2_limit_rise(data, carry, target, centre));
                    carry.velocity = drive.velocity(carry.velocity, carry.keep);
                }
                Carry::Rise => {
                    carry.velocity = [0.0; 3];
                    carry.keep = data.rise_keep;
                    let drive = self.kh2_limit_rise(data, carry, target, centre);
                    carry.velocity = drive.velocity(carry.velocity, carry.keep);
                }
                Carry::Coast => {
                    carry.velocity = Drive::default().velocity(carry.velocity, carry.keep);
                }
            }
        }
        carry.runs = carry.runs.wrapping_add(1);
        if let Some(wish) = carry.wish {
            let yaw = self.battle.character(id).map_or(wish, |c| c.yaw);
            self.kh2_face(id, super::kh2_air::turn_toward(yaw, wish, TURN_RATE))?;
        }
        self.kh2_limit_move(id, carry.velocity);
        Ok(())
    }

    /// Height matching toward the target (else the point last aimed at):
    /// Jack turns toward it and rises or sinks to its height.
    fn kh2_limit_rise(
        &self,
        data: &LimitData,
        carry: &mut Carrying,
        target: Option<ActorId>,
        centre: [f32; 3],
    ) -> Drive {
        if let Some(point) = target.and_then(|t| self.kh2_victim_centre(t)) {
            carry.point = point;
            let d = sub(point, centre);
            if d[0] != 0.0 || d[2] != 0.0 {
                carry.wish = Some(d[0].atan2(d[2]));
            }
        }
        Drive::rise(data, sub(carry.point, centre))
    }

    /// Adds `velocity` (Jack's units, world axes) to this Run's move, so
    /// the battle's collision resolves walls and the motion's own lift
    /// carries the rise.
    fn kh2_limit_move(&mut self, id: ActorId, velocity: [f32; 3]) {
        if velocity == [0.0; 3] {
            return;
        }
        let Some(actor) = self.actors.get_mut(id).filter(|actor| actor.data_attached) else {
            return;
        };
        let add = if actor.animation.root_delta_world_space {
            velocity
        } else {
            crate::dynamics::transform_direction(
                &crate::dynamics::inverse_rotate(&actor.world_matrix()),
                velocity,
            )
        };
        for (axis, value) in actor.animation.root_delta.iter_mut().zip(add) {
            *axis += value;
        }
    }
}

/// A full Volty gauge.
const VOLTY_FULL: u8 = 100;

#[cfg(test)]
mod tests {
    use super::STOP_HALT;
    use crate::{
        actors::ActorId,
        combat::setup::{BattleOrder, OrderFlags},
        world::{NoAssets, PlaybackPolicy, World, battle_actors::BattlePlugins},
    };
    use lycoris_core::GameBuild;
    use std::io;

    /// A battle shell of character `number` on `team`.
    fn shell(world: &mut World, number: u32, team: u8) -> io::Result<ActorId> {
        world.battle.managers_present = true;
        let id = world
            .battle_make_character(
                &mut NoAssets,
                None,
                BattleOrder {
                    character: number,
                    instance: 0,
                    stand: 0,
                    placement_a: 0,
                    placement_b: 0,
                    placement_c: 0,
                    flags: OrderFlags(0),
                },
                None,
            )?
            .ok_or_else(|| io::Error::other("fixture battle shell was not created"))?;
        world
            .battle
            .character_mut(id)
            .ok_or_else(|| io::Error::other("fixture battle shell has no character"))?
            .team = team;
        Ok(id)
    }

    /// One Run of every character; a character's clock takes the battle's
    /// elapsed time only on a Run it is let take.
    fn run(world: &mut World, elapsed: f32) -> io::Result<()> {
        world.battle.elapsed = elapsed;
        world.run_character_motion_walk(&mut NoAssets, 1.0, None)
    }

    fn clock(world: &World, id: ActorId) -> f32 {
        world.battle.character(id).map_or(-1.0, |c| c.clock)
    }

    fn halt(world: &World, id: ActorId) -> u8 {
        world.actors.get(id).map_or(0, |actor| actor.halt_mask)
    }

    fn stop(world: &World, id: ActorId) -> u8 {
        world
            .battle
            .plugins
            .get(&id)
            .map_or(0, |plugin| plugin.kh2_stop)
    }

    #[test]
    fn the_limit_start_holds_every_enemy_fighter_for_one_frame() -> io::Result<()> {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let jack = shell(&mut world, 1, 0)?;
        let ally = shell(&mut world, 2, 0)?;
        let enemies = [shell(&mut world, 100, 1)?, shell(&mut world, 101, 1)?];
        // An enemy's blast is an effect, not a fighter.
        let blast = shell(&mut world, 4050, 1)?;
        world.kh2_limit_stop_enemies(jack);
        for id in enemies {
            assert_eq!(halt(&world, id), STOP_HALT);
        }
        for id in [jack, ally, blast] {
            assert_eq!(halt(&world, id), 0);
        }
        // Two Runs (one frame) held, then let go on the third.
        for elapsed in [1.0, 2.0] {
            run(&mut world, elapsed)?;
            for id in enemies {
                assert_eq!(clock(&world, id), 0.0);
            }
            for id in [jack, ally, blast] {
                assert_eq!(clock(&world, id), elapsed);
            }
        }
        run(&mut world, 3.0)?;
        for id in [jack, ally, blast].into_iter().chain(enemies) {
            assert_eq!(clock(&world, id), 3.0);
            assert_eq!(halt(&world, id), 0);
            assert_eq!(stop(&world, id), 0);
        }
        Ok(())
    }

    #[test]
    fn a_run_another_halt_holds_does_not_count_toward_the_stop() -> io::Result<()> {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let jack = shell(&mut world, 1, 0)?;
        let enemy = shell(&mut world, 100, 1)?;
        world.kh2_limit_stop_enemies(jack);
        let full = stop(&world, enemy);
        // A pause over the stop: its Runs leave the stop's count alone.
        world.set_character_halt(enemy, 8, 8);
        for elapsed in [1.0, 2.0, 3.0] {
            run(&mut world, elapsed)?;
            assert_eq!(stop(&world, enemy), full);
        }
        world.set_character_halt(enemy, 0, 8);
        for elapsed in [4.0, 5.0] {
            run(&mut world, elapsed)?;
            assert_eq!(clock(&world, enemy), 0.0);
        }
        run(&mut world, 6.0)?;
        assert_eq!(clock(&world, enemy), 6.0);
        assert_eq!(halt(&world, enemy), 0);
        assert_eq!(clock(&world, jack), 6.0);
        Ok(())
    }

    #[test]
    fn letting_go_of_the_stop_keeps_another_halt() -> io::Result<()> {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let jack = shell(&mut world, 1, 0)?;
        let enemy = shell(&mut world, 100, 1)?;
        world.kh2_limit_stop_enemies(jack);
        run(&mut world, 1.0)?;
        run(&mut world, 2.0)?;
        world.set_character_halt(enemy, 8, 8);
        run(&mut world, 3.0)?;
        assert_eq!(halt(&world, enemy), 8);
        assert_eq!(stop(&world, enemy), 0);
        assert_eq!(clock(&world, enemy), 0.0);
        Ok(())
    }

    #[test]
    fn the_stop_is_part_of_the_enemys_state() {
        let digest = |plugin: &BattlePlugins| {
            let mut words = Vec::new();
            plugin.fold_digest(&mut |word| words.push(word));
            words
        };
        let mut plugin = BattlePlugins::default();
        let free = digest(&plugin);
        plugin.kh2_stop = 2;
        assert_ne!(digest(&plugin), free);
    }
}
