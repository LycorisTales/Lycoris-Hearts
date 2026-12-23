//! Mod feature `kh2-combo`'s spells in the battle: the cast and its motion,
//! the spell scripts run against the battle (characters, effects, attack
//! volumes), the spells' hits, Reflect's and Leaf Bracer's protection, the
//! pulling hold, and MP with MP Charge.
//!
//! Script positions are in KH2 units (Jack's divided by the retarget scale)
//! along Jack's axes. The scripts run once every second Run, two units a
//! time, as the combo rules' frames do.
use super::{EventAssets, World};
use crate::{
    actors::ActorId,
    combat::{
        action::attack_motion,
        collision::{HitDisposition, HitOutcome, Reaction, RuntimeAttack},
        kh2_casters::{self, Attach, SCALE, Table},
        kh2_combo::{self, Hit, Placed},
        kh2_magic::{
            self as magic, AttackTable, Cast, CastKind, Grant, Magic, Mp, SpellAttack, Spells,
            Steps, Tornado, Volume,
        },
    },
    interpreter::Interpreter,
    rng::EngineRandom,
};
use kh2_magic::{Host, ObjId};
use std::io;

/// Units a script frame lasts.
const DT: f32 = 2.0;

/// Ability bits the scripts test.
const LEAF_BRACER_BIT: u32 = 114;
const MAGIC_LOCK_ON_BIT: u32 = 115;

/// A turned-away swing's recoil: its push back and its air jump's height.
const REFLECT_RECOIL: f32 = 50.0;

/// The battle effect that keeps a character from being pushed back.
const NO_HIT_BACK_EFFECT: u16 = 0x4d;

/// What let a command in: the grant, the steps counted before it, whether
/// the command cuts into a running move, and whether a finisher-chain
/// window was open.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Gate {
    pub grant: Grant,
    pub steps: Steps,
    pub cut_in: bool,
    pub in_chain: bool,
}

/// A running command's steps, and whether its finisher-chain window and
/// its combo or cancel window are open.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Windows {
    pub steps: Steps,
    pub in_chain: bool,
    pub in_combo: bool,
}

/// The share of its move across a released hold (or a recoil in the air)
/// keeps each tick.
const RELEASE_KEEP: f32 = 0.95;

/// Units across within which a cast's turn holds still.
const TURN_DEAD_ZONE: f32 = 50.0;
/// Ticks a cast's motion has to start playing before the cast ends.
const CAST_START_TICKS: u64 = 15;
/// The party members a spell sees: Jack and three more.
const PARTY: usize = 4;

/// A spell hit to resolve in place of the attacker's own attack.
#[derive(Debug, Clone)]
pub(crate) struct SpellHit {
    pub hit: Hit,
    /// The attack row's element (1 Fire, 2 Blizzard, 3 Thunder).
    pub element: u8,
    pub spell: u8,
    /// The spell table the hit spark comes from.
    pub sparks: Option<(u8, u8)>,
    /// Where the striking volume stood (Jack's units).
    pub centre: [f32; 3],
}

fn obj_of(id: ActorId) -> ObjId {
    u32::from(id.index) + 1
}

fn spell_of_table(pax: u32) -> Option<(u8, u8)> {
    use crate::combat::kh2_trail::kh2_effects::bundle;
    let index = pax.checked_sub(bundle::SPELL_PAX)?;
    (pax < bundle::SPELL_TIERS).then_some(((index / 4) as u8, (index % 4) as u8))
}

impl World {
    /// Jack's spells in the battle, when he has any.
    pub(crate) fn kh2_spells(&self, id: ActorId) -> Option<&Spells> {
        self.battle.plugins.get(&id)?.kh2_magic.as_deref()
    }

    pub(crate) fn kh2_magic_data(&self) -> Option<&Magic> {
        self.kh2_combo.as_deref()?.magic.as_ref()
    }

    /// Jack's MP: kept with the game between battles, full until first used.
    pub(crate) fn kh2_mp(&self) -> Option<Mp> {
        let magic = self.kh2_magic_data()?;
        Some(
            self.session_seed
                .as_ref()
                .and_then(|seed| seed.state.kh2_mp)
                .unwrap_or_else(|| Mp::full(magic.mp_max)),
        )
    }

    pub(super) fn kh2_set_mp(&mut self, mp: Mp) {
        if let Some(seed) = self.session_seed.as_mut() {
            seed.state.kh2_mp = Some(mp);
        }
    }

    /// Whether MP Charge runs.
    pub(crate) fn kh2_mp_charging(&self) -> bool {
        self.kh2_mp().is_some_and(|mp| mp.charging())
    }

    /// One Run of MP Charge at Jack's MP Haste rate.
    pub(crate) fn kh2_mp_tick(&mut self) {
        let (Some(mut mp), Some(support)) = (
            self.kh2_mp(),
            self.kh2_combo.as_ref().and_then(|data| data.support),
        ) else {
            return;
        };
        if !mp.charging() {
            return;
        }
        mp.tick(1.0, self.kh2_abilities().mp_charge_rate(&support));
        self.kh2_set_mp(mp);
    }

    /// One Run of the HUD's MP gauge, while Jack holds a Keyblade.
    fn kh2_mp_gauge_step(&mut self, id: ActorId) -> io::Result<()> {
        if !self.kh2_combo_owner(id) {
            return Ok(());
        }
        let (Some(mp), Some(sequence)) = (
            self.kh2_mp(),
            self.kh2_magic_data().and_then(|magic| magic.gauge.clone()),
        ) else {
            return Ok(());
        };
        if let Some(hud) = self.battle.presentation.hud.as_mut() {
            hud.kh2_mp.step(&sequence, mp.charging())?;
        }
        Ok(())
    }

    /// The MP gauge a HUD draws, while Jack holds a Keyblade and leads.
    pub(crate) fn kh2_mp_gauge_frame(
        &self,
        gauge: &crate::combat::kh2_mp_gauge::Gauge,
    ) -> Option<crate::combat::kh2_mp_gauge::Frame> {
        let leads = |character: &crate::combat::character::BattleCharacter| {
            character.controlled_hero && self.kh2_combo_owner(character.actor)
        };
        if !self.battle.characters.iter().any(leads) {
            return None;
        }
        let sequence = self.kh2_magic_data()?.gauge.clone()?;
        gauge.frame(&sequence, self.kh2_mp()?).ok()
    }

    /// MP Rage: a hit cost Jack `damage` HP.
    pub(crate) fn kh2_mp_rage(&mut self, id: ActorId, damage: u32) {
        if damage == 0 || !self.kh2_combo_owner(id) {
            return;
        }
        let (Some(mut mp), Some(support), Some(hp_max)) = (
            self.kh2_mp(),
            self.kh2_combo.as_ref().and_then(|data| data.support),
            self.battle.character(id).map(|c| c.hp_max),
        ) else {
            return;
        };
        let Some(magic) = self.kh2_magic_data().cloned() else {
            return;
        };
        mp.rage(&self.kh2_abilities(), &support, damage, hp_max, &magic);
        self.kh2_set_mp(mp);
    }

    /// Plays spell sound `clip` (`bank * 1000 + sound`) from `at` (script
    /// units).
    pub(crate) fn kh2_magic_sound(&mut self, id: ActorId, clip: u32, at: [f32; 3]) {
        let mut state = self.kh2_state(id);
        self.kh2_sound(&mut state, clip, Some(at));
        self.kh2_set_state(id, state);
    }

    /// The scripted casts a debug launch asked for (game tick, spell,
    /// level). A host launch choice, never game state.
    pub fn set_kh2_debug_casts(&mut self, casts: Vec<(u64, u8, u8)>) {
        self.kh2_debug_casts = casts;
    }

    /// Jack casts `spell` at `level` (1–3). Refused during MP Charge, without
    /// a Keyblade, under an ailment that stops attacks, or when no window
    /// lets it in ([`World::kh2_cast_grant`]). Cure centres on the party
    /// member `centre` (Jack without one); the other spells aim at the
    /// lock-on. Answers whether the cast started.
    pub(crate) fn kh2_cast(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        spell: u8,
        level: u8,
        centre: Option<ActorId>,
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        let Some(data) = self.kh2_combo.clone() else {
            return Ok(false);
        };
        let Some(magic) = data.magic.as_ref() else {
            return Ok(false);
        };
        if !self.kh2_combo_owner(id) || !(1..=3).contains(&level) {
            return Ok(false);
        }
        let Some((scripts, tiers)) = magic.scripts.as_ref() else {
            return Ok(false);
        };
        if !self.kh2_mp().is_some_and(|mp| mp.can_cast()) {
            return Ok(false);
        }
        let ailment = self.battle.character(id).map_or(0, |c| c.ailment);
        if !crate::combat::action::ailment_can_attack(ailment) {
            return Ok(false);
        }
        let state = self.kh2_state(id);
        let abilities = self.kh2_abilities();
        let Some(gate) = self.kh2_command_grant(id, &data, &state, true) else {
            return Ok(false);
        };
        let steps = gate.steps.after(gate.grant);
        let cancel = gate.cut_in;
        let air = self.kh2_in_air(id);
        // An open finisher-chain window, or the string at its limit, makes
        // the cast a finisher (never under Berserk Charge while charging).
        let finisher = self.kh2_standing(gate.in_chain, steps, air).finishes(0);
        let Some((motion, finisher)) = magic.cast_motion(spell, air, finisher) else {
            return Ok(false);
        };
        let motion = motion.clone();
        let kind = if air {
            CastKind::Air
        } else if finisher {
            CastKind::Finisher
        } else {
            CastKind::Ground
        };
        // Magic Lock-On: an offensive spell with nothing locked locks on.
        if abilities.magic_lock_on()
            && matches!(
                spell,
                magic::FIRE | magic::BLIZZARD | magic::THUNDER | magic::MAGNET
            )
        {
            self.kh2_lock_on(id);
        }
        let target = if spell == magic::CURE {
            centre.filter(|member| self.kh2_party(id).contains(member))
        } else {
            self.kh2_lock_on_target(id)
        };
        let started = self.dispatch_battle_action(assets, id, random, |character, catalog, _| {
            let parameters = character.action_parameters();
            character
                .action
                .kh2_start_move(motion.motion, cancel, parameters, catalog)
        });
        if started.is_err() {
            return Ok(false);
        }
        // The combo's own state ends; an air cast takes a new arc from here.
        let mut next = state.cleared();
        if air && let (Some(flight), Some(rules)) = (next.flight.as_mut(), self.kh2_air()) {
            flight.launch(flight.y, magic.air_height, rules.gravity);
            flight.motion = 0;
            flight.motion_tick = 0;
        }
        self.kh2_set_state(id, next);
        let variant = magic::variant(level, finisher);
        let pax = crate::combat::kh2_trail::kh2_effects::bundle::spell_pax(spell, level);
        let mut spells = self.kh2_take_spells(id);
        if spells.machine.is_none() {
            // A heal's party loop reaches the whole party.
            let widened: [Option<Vec<u8>>; kh2_magic::ELEMENTS] = std::array::from_fn(|i| {
                kh2_magic::widen_party_loop(scripts[i].as_deref()?, PARTY as u16)
            });
            let loaded: [Option<&[u8]>; kh2_magic::ELEMENTS] =
                std::array::from_fn(|i| widened[i].as_deref().or(scripts[i].as_deref()));
            match kh2_magic::Machine::new(&loaded, tiers) {
                Ok(machine) => spells.machine = Some(machine),
                Err(error) => {
                    self.note(
                        lycoris_core::Severity::Warning,
                        "session.kh2.magic",
                        format!("spell scripts refused: {error}"),
                        None,
                    );
                    self.kh2_put_spells(id, spells);
                    return Ok(false);
                }
            }
        }
        let Some(cast) = spells
            .machine
            .as_mut()
            .and_then(|machine| machine.cast(usize::from(spell), obj_of(id), pax, variant))
        else {
            self.kh2_put_spells(id, spells);
            return Ok(false);
        };
        // The previous motion can be replaced directly by a chained cast.
        spells.end_fire_charge(id);
        spells.cast = Some(Cast {
            magic: cast,
            spell,
            level,
            motion: motion.motion,
            kind,
            tick: 0,
            fired: false,
            started: false,
            live: true,
            seen: false,
            turning: false,
            begun: self.tick,
        });
        spells.target = target;
        spells.steps = steps;
        self.kh2_put_spells(id, spells);
        if motion.snap == Some(0) {
            self.kh2_snap_to_lock_on(id)?;
        }
        // A voice that cannot be found leaves the cast as it is.
        if spell == magic::CURE
            && let Err(error) = self.kh2_cure_voice(assets, id)
        {
            self.note(
                lycoris_core::Severity::Warning,
                "session.kh2.magic",
                format!("Cure's voice left out: {error}"),
                None,
            );
        }
        Ok(true)
    }

    /// Where the string stands at `steps`, with or without a finisher-chain
    /// window open, on the ground or in the air.
    pub(crate) fn kh2_standing(
        &self,
        in_chain: bool,
        steps: Steps,
        air: bool,
    ) -> kh2_combo::Standing {
        let abilities = self.kh2_abilities();
        kh2_combo::Standing {
            count: steps.count,
            chains: steps.chains,
            in_chain,
            limit: if air {
                abilities.air_limit()
            } else {
                abilities.ground_limit()
            },
            endless: abilities.endless_combo(self.kh2_mp_charging()),
        }
    }

    /// Whether a swing or a live cast runs: the commands whose own windows
    /// let the next one in.
    pub(crate) fn kh2_command_running(&self, id: ActorId) -> bool {
        self.kh2_cast_live(id)
            || self
                .battle
                .character(id)
                .is_some_and(|character| character.action.kind == 4)
    }

    /// The running swing's or live cast's steps and open windows. `None`
    /// when neither runs or its motion is unknown.
    pub(crate) fn kh2_command_windows(
        &self,
        id: ActorId,
        data: &kh2_combo::Data,
        state: &kh2_combo::State,
    ) -> Option<Windows> {
        let inside = |windows: &[(u16, u16)], tick: u16| {
            windows
                .iter()
                .any(|&(start, end)| tick >= start && tick < end.max(start + 1))
        };
        let spells = self.kh2_spells(id);
        if let Some(cast) = spells.and_then(|s| s.cast.as_ref()).filter(|c| c.live) {
            let motion = self.kh2_cast_motion(cast)?;
            return Some(Windows {
                steps: spells.map_or_else(Steps::default, |s| s.steps),
                in_chain: inside(&motion.chains, cast.tick),
                in_combo: inside(&motion.cancels, cast.tick),
            });
        }
        let attacking = self
            .battle
            .character(id)
            .is_some_and(|character| character.action.kind == 4);
        if !attacking {
            return None;
        }
        let motion = state
            .motion
            .and_then(|index| data.motions.get(usize::from(index)))?;
        let window = |w: Option<(u16, u16)>| w.map(|w| vec![w]).unwrap_or_default();
        Some(Windows {
            steps: Steps {
                count: state.count,
                chains: state.chains,
            },
            in_chain: inside(&window(motion.chain), state.tick),
            in_combo: inside(&window(motion.combo), state.tick),
        })
    }

    /// The window that lets a command in now: a live cast's finisher-chain
    /// or cancel window, a swing's finisher-chain or combo window (each only
    /// when `allow`), a defensive or air move from its free tick (the string
    /// starts over), or a standing state. `None` when nothing lets it in.
    pub(crate) fn kh2_command_grant(
        &self,
        id: ActorId,
        data: &kh2_combo::Data,
        state: &kh2_combo::State,
        allow: bool,
    ) -> Option<Gate> {
        if self.kh2_command_running(id) {
            let windows = self.kh2_command_windows(id, data, state)?;
            let grant = magic::window_grant(
                windows.in_chain,
                windows.in_combo,
                allow,
                windows.steps,
                self.kh2_abilities().finishers(),
            )?;
            return Some(Gate {
                grant,
                steps: windows.steps,
                cut_in: true,
                in_chain: windows.in_chain,
            });
        }
        let free = |cut_in| Gate {
            grant: Grant::Free,
            steps: Steps::default(),
            cut_in,
            in_chain: false,
        };
        if state.defend != 0
            && let Some(current) = data.move_for(state.defend)
        {
            return (state.defend_tick >= current.cancel).then(|| free(true));
        }
        // An air move lets a command in from its free tick.
        match self.kh2_air_attack_ready(id) {
            Some(true) => return Some(free(true)),
            Some(false) => return None,
            None => {}
        }
        Some(free(false))
    }

    /// The cast's motion clock: its tick follows the motion's own time once
    /// the motion is seen; a cast whose motion something else took over is
    /// over, and a spell not yet fired never fires.
    pub(crate) fn kh2_cast_clock(&mut self, id: ActorId) {
        let Some(mut cast) = self
            .kh2_spells(id)
            .and_then(|spells| spells.cast.clone())
            .filter(|cast| cast.live)
        else {
            return;
        };
        let moving = self
            .battle
            .character(id)
            .is_some_and(|character| character.action.kind == 6);
        match self.kh2_clip_time(id, cast.motion) {
            Some(time) if moving => {
                cast.tick = time;
                cast.seen = true;
            }
            // A motion asked for and not yet playing; one never seen once it
            // has had time to start (refused, or something else took over
            // first) ends the cast as well.
            _ if !cast.seen && self.tick.saturating_sub(cast.begun) < CAST_START_TICKS => return,
            _ => cast.live = false,
        }
        if let Some(slot) = self
            .battle
            .plugins
            .get_mut(&id)
            .and_then(|plugin| plugin.kh2_magic.as_mut())
        {
            slot.cast = Some(cast);
        }
    }

    /// Whether a cast's motion is still playing.
    pub(crate) fn kh2_cast_live(&self, id: ActorId) -> bool {
        self.kh2_spells(id)
            .and_then(|spells| spells.cast.as_ref())
            .is_some_and(|cast| cast.live)
    }

    /// Whether a cast's motion holds Jack: before its cancel window (or
    /// through it when it has none).
    pub(crate) fn kh2_cast_holding(&self, id: ActorId) -> bool {
        let Some(cast) = self.kh2_spells(id).and_then(|spells| spells.cast.as_ref()) else {
            return false;
        };
        if !cast.live {
            return false;
        }
        let Some(motion) = self.kh2_cast_motion(cast) else {
            return false;
        };
        !motion
            .cancels
            .iter()
            .any(|&(start, end)| cast.tick >= start && cast.tick < end.max(start + 1))
    }

    /// Whether an air cast holds Jack's height this tick.
    pub(crate) fn kh2_cast_height_held(&self, id: ActorId) -> bool {
        let Some(cast) = self.kh2_spells(id).and_then(|spells| spells.cast.as_ref()) else {
            return false;
        };
        cast.live
            && self.kh2_cast_motion(cast).is_some_and(|motion| {
                motion
                    .holds
                    .iter()
                    .any(|&(start, end)| cast.tick >= start && cast.tick < end)
            })
    }

    fn kh2_cast_motion(&self, cast: &Cast) -> Option<magic::CastMotion> {
        let data = self.kh2_magic_data()?.spells.get(usize::from(cast.spell))?;
        match cast.kind {
            CastKind::Ground => data.ground.clone(),
            CastKind::Finisher => data.finisher.clone(),
            CastKind::Air => data.air.clone(),
        }
    }

    /// Whether battle motion `motion` is a casting motion.
    pub(crate) fn kh2_cast_motion_slot(&self, motion: u8) -> bool {
        self.kh2_magic_data().is_some_and(|magic| {
            magic.spells.iter().any(|spell| {
                [&spell.ground, &spell.finisher, &spell.air]
                    .into_iter()
                    .flatten()
                    .any(|m| m.motion == motion)
            })
        })
    }

    fn kh2_take_spells(&mut self, id: ActorId) -> Spells {
        self.battle
            .plugins
            .get_mut(&id)
            .and_then(|plugin| plugin.kh2_magic.take())
            .map(|spells| *spells)
            .unwrap_or_default()
    }

    fn kh2_put_spells(&mut self, id: ActorId, spells: Spells) {
        if let Some(plugin) = self.battle.plugins.get_mut(&id) {
            plugin.kh2_magic =
                (!spells.idle() || spells.machine.is_some()).then(|| Box::new(spells));
        }
    }

    /// Jack's lock-on target: his target while locked on.
    pub(super) fn kh2_lock_on_target(&self, id: ActorId) -> Option<ActorId> {
        let locked = self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.pad.as_ref())
            .is_some_and(|pad| pad.locked);
        let me = self.battle.character(id)?;
        let target = me.target.filter(|_| locked)?;
        self.battle
            .character(target)
            .is_some_and(|other| other.hp > 0)
            .then_some(target)
    }

    /// Locks on to Jack's own target when nothing is locked.
    fn kh2_lock_on(&mut self, id: ActorId) {
        if self.kh2_lock_on_target(id).is_some() {
            return;
        }
        let Some(target) = self.kh2_target(id) else {
            return;
        };
        if let Some(character) = self.battle.character_mut(id) {
            character.target = Some(target);
        }
        if let Some(pad) = self
            .battle
            .plugins
            .get_mut(&id)
            .and_then(|plugin| plugin.pad.as_mut())
        {
            pad.locked = true;
        }
    }

    fn kh2_snap_to_lock_on(&mut self, id: ActorId) -> io::Result<()> {
        let Some(target) = self.kh2_lock_on_target(id) else {
            return Ok(());
        };
        let (Some(me), Some(other)) = (
            self.battle.character(id).map(|c| c.position),
            self.battle.character(target).map(|c| c.position),
        ) else {
            return Ok(());
        };
        let d = [other[0] - me[0], other[2] - me[2]];
        if d[0] * d[0] + d[1] * d[1] > 0.0 {
            self.kh2_face(id, d[0].atan2(d[1]))?;
        }
        Ok(())
    }

    /// Body point `bone` (0x4001 or 0x4009) on `id`, whose own matrix is
    /// `root` (KH2 units): Jack's from the pack's table; another
    /// character's lift scaled by its middle height over Jack's.
    pub(crate) fn kh2_body_point(
        &self,
        id: ActorId,
        bone: u32,
        root: [[f32; 4]; 4],
    ) -> Option<[[f32; 4]; 4]> {
        let index = magic::POINT_BONES.iter().position(|&b| b == bone)?;
        let point = self.kh2_magic_data()?.points[index]?;
        let jack = self.kh2_battle_jack();
        let scale = match jack {
            Some(jack) if jack != id => {
                let own = self.kh2_middle(jack);
                if own > 0.0 {
                    self.kh2_middle(id) / own
                } else {
                    1.0
                }
            }
            _ => 1.0,
        };
        Some(point.place(root, scale))
    }

    /// Jack's party as the spells see it: Jack, then the living members of
    /// his team, four at most.
    pub(crate) fn kh2_party(&self, id: ActorId) -> Vec<ActorId> {
        let Some(team) = self.battle.character(id).map(|c| c.team) else {
            return Vec::new();
        };
        std::iter::once(id)
            .chain(
                self.battle
                    .characters
                    .iter()
                    .filter(|c| c.actor != id && c.team == team && c.hp > 0)
                    .map(|c| c.actor),
            )
            .take(PARTY)
            .collect()
    }

    /// Whether a captured target still stands.
    fn kh2_cast_target_valid(&self, target: ActorId) -> bool {
        self.battle
            .character(target)
            .is_some_and(|other| other.hp > 0)
    }

    /// One tick of a cast's turn toward `target`: at most `rate` radians,
    /// and none while the target stands within 50 units across.
    fn kh2_cast_turn(&mut self, id: ActorId, target: ActorId, rate: f32) -> io::Result<()> {
        let (Some(me), Some(other)) = (
            self.battle.character(id).map(|c| c.position),
            self.battle.character(target).map(|c| c.position),
        ) else {
            return Ok(());
        };
        let d = [other[0] - me[0], other[2] - me[2]];
        if (d[0] * d[0] + d[1] * d[1]).sqrt() <= TURN_DEAD_ZONE * SCALE {
            return Ok(());
        }
        let yaw = self
            .actors
            .get(id)
            .map_or(0.0, |actor| actor.local_posture().yaw);
        self.kh2_face(id, super::kh2_air::turn_toward(yaw, d[0].atan2(d[1]), rate))
    }

    /// One Run of Jack's spells, after his collision: the cast's motion and
    /// spell tick, MP Charge, then on every second Run the scripts and the
    /// spells' hits.
    pub(crate) fn kh2_magic_run(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        id: ActorId,
    ) -> io::Result<()> {
        if self.kh2_magic_data().is_none() {
            return Ok(());
        }
        self.kh2_mp_tick();
        self.kh2_mp_gauge_step(id)?;
        self.kh2_scan_step(id)?;
        self.kh2_cast_clock(id);
        if let Some(&(_, spell, level)) = self
            .kh2_debug_casts
            .iter()
            .filter(|(at, ..)| *at <= self.tick)
            .min_by_key(|(at, ..)| *at)
            && self.kh2_cast(assets, id, spell, level, None, &mut interpreter.random)?
        {
            let at = self
                .kh2_debug_casts
                .iter()
                .position(|&(at, s, l)| at <= self.tick && s == spell && l == level)
                .unwrap_or(0);
            self.kh2_debug_casts.remove(at);
        }
        let Some(mut spells) = self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.kh2_magic.as_deref())
            .cloned()
        else {
            return Ok(());
        };
        self.kh2_cast_tick(id, &mut spells)?;
        spells.star = (spells.star - 1.0).max(0.0);
        for (_, record) in spells.records.iter_mut() {
            record.tick(1.0);
        }
        spells.runs = spells.runs.wrapping_add(1);
        // A swing ends with its owner too.
        spells
            .reflected
            .retain(|swing| self.battle.character(swing.attacker).is_some());
        if spells.runs % 2 == 1 {
            let mut machine = spells.machine.take();
            if let Some(machine) = machine.as_mut() {
                let attacks = self
                    .kh2_magic_data()
                    .and_then(|magic| magic.attacks.clone())
                    .unwrap_or_default();
                let mut host = MagicHost {
                    world: self,
                    assets: std::cell::RefCell::new(&mut *assets),
                    jack: id,
                    spells: &mut spells,
                    attacks: &attacks,
                    heals: Vec::new(),
                };
                let faults = machine.run(&mut host);
                let heals = std::mem::take(&mut host.heals);
                if faults > 0 {
                    self.note(
                        lycoris_core::Severity::Warning,
                        "session.kh2.magic",
                        format!("a spell script stopped at {:?}", machine.last_fault),
                        None,
                    );
                }
                for (target, amount) in heals {
                    self.battle_cure_hp(assets, target, amount, true)?;
                }
            }
            spells.machine = machine;
            if let Some(cast) = spells.cast.as_mut() {
                cast.started = true;
            }
            self.kh2_put_spells(id, spells.clone());
            self.kh2_spell_hits(assets, interpreter, id)?;
            spells = self.kh2_take_spells(id);
            spells.attacks.retain(|_, attack| !attack.volume.freed);
            spells.forget();
            // A hold whose attack is gone lets go: an enemy held on the
            // ground jumps up to 20 units, carrying its last move across;
            // one held in the air just goes.
            let (kept, gone): (Vec<Tornado>, Vec<Tornado>) = spells
                .tornadoes
                .iter()
                .partition(|tornado| spells.attacks.contains_key(&tornado.attack));
            spells.tornadoes = kept;
            let rules = self.kh2_combo.as_ref().and_then(|data| data.knock);
            for tornado in gone {
                let Some(rules) = rules else {
                    break;
                };
                if tornado.flying {
                    continue;
                }
                let up = interpreter.random.draw_float() * 20.0 * SCALE;
                let carry = [tornado.moved[0], tornado.moved[2]];
                let knock = kh2_combo::Knock::jump(&rules, up, carry, RELEASE_KEEP);
                self.kh2_put_victim_knock(tornado.victim, knock);
            }
        }
        // The held enemies follow their attack's centre, turned toward it
        // or away.
        for tornado in spells.tornadoes.iter_mut() {
            if let Some(attack) = spells.attacks.get(&tornado.attack) {
                tornado.centre = attack.volume.pos.map(|v| v * SCALE);
            }
            if let Some(centre) = self.kh2_victim_centre(tornado.victim) {
                let f = tornado.facing(centre);
                if f[0] * f[0] + f[2] * f[2] > 0.0 {
                    self.kh2_face(tornado.victim, f[0].atan2(f[2]))?;
                }
            }
        }
        // The cast stays while its motion plays, whose windows let the next
        // command in, and while its script runs.
        let ended = spells.cast.as_ref().is_some_and(|cast| {
            !cast.live
                && !spells
                    .machine
                    .as_ref()
                    .is_some_and(|m| m.running(cast.magic))
        });
        if ended {
            spells.cast = None;
        }
        if !spells
            .cast
            .as_ref()
            .is_some_and(|cast| cast.live && cast.spell == magic::FIRE && !cast.fired)
        {
            spells.end_fire_charge(id);
        }
        self.kh2_put_spells(id, spells);
        Ok(())
    }

    /// The cast's motion clock, its turns, and its spell tick: the spell
    /// fires and MP is spent. A cast whose motion something else took over
    /// is over; a spell not yet fired never fires.
    fn kh2_cast_tick(&mut self, id: ActorId, spells: &mut Spells) -> io::Result<()> {
        let Some(mut cast) = spells.cast.clone() else {
            return Ok(());
        };
        let Some(motion) = self.kh2_cast_motion(&cast) else {
            return Ok(());
        };
        if cast.live {
            if motion.snap.is_some_and(|t| t == cast.tick && t > 0) {
                self.kh2_snap_to_lock_on(id)?;
            }
            // Turns toward the target captured at the cast's start (22) or
            // the lock-on target (28); the turning stops after the window.
            let turning = motion
                .turns
                .iter()
                .find(|turn| cast.tick >= turn.start && cast.tick < turn.end)
                .copied();
            match turning {
                Some(turn) => {
                    let target = match turn.kind {
                        22 => spells.target.filter(|&t| self.kh2_cast_target_valid(t)),
                        _ => self.kh2_lock_on_target(id),
                    };
                    if let Some(target) = target.filter(|&t| t != id) {
                        self.kh2_cast_turn(id, target, turn.rate)?;
                    }
                    cast.turning = true;
                }
                None if cast.turning => {
                    self.battle_stop_rotation(id)?;
                    cast.turning = false;
                }
                None => {}
            }
            if !cast.fired && cast.started && cast.tick >= motion.fire {
                cast.fired = true;
                if let Some(machine) = spells.machine.as_mut() {
                    machine.fire(cast.magic);
                }
                if let (Some(mut mp), Some(magic)) = (self.kh2_mp(), self.kh2_magic_data()) {
                    let cost = magic.spells[usize::from(cast.spell)].cost;
                    let magic = magic.clone();
                    mp.spend(cost, &magic);
                    self.kh2_set_mp(mp);
                }
            }
        }
        spells.cast = Some(cast);
        Ok(())
    }

    /// The spells' attack volumes against the enemies, once a script frame:
    /// each volume's swept centres against each enemy's hurt volumes; a
    /// touch resolves as the attack row's hit.
    fn kh2_spell_hits(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(spells) = self.kh2_spells(id).cloned() else {
            return Ok(());
        };
        if spells.attacks.is_empty() {
            return Ok(());
        }
        let Some(magic) = self.kh2_magic_data().cloned() else {
            return Ok(());
        };
        let Some(table) = magic.attacks.as_ref() else {
            return Ok(());
        };
        let knock = magic.knock.unwrap_or_default();
        let Some(team) = self.battle.character(id).map(|c| c.team) else {
            return Ok(());
        };
        let geometry = self.battle_prepare_hit_geometry(assets)?;
        for (&handle, attack) in &spells.attacks {
            let row = &table.rows[attack.volume.row];
            // Only striking rows hit; guards and heals do not.
            if row.kind() != 1 || attack.volume.flags & magic::PLACED == 0 {
                continue;
            }
            let shapes: Vec<Placed> = attack
                .volume
                .samples()
                .into_iter()
                .map(|centre| Placed {
                    kind: if attack.volume.across == attack.volume.height {
                        3
                    } else {
                        0
                    },
                    radius: attack.volume.across * SCALE,
                    height: attack.volume.height * SCALE,
                    centre: centre.map(|v| v * SCALE),
                })
                .collect();
            let victims: Vec<ActorId> = self
                .battle
                .characters
                .iter()
                .filter(|other| other.actor != id && other.team != team && other.hp > 0)
                .map(|other| other.actor)
                .collect();
            for victim in victims {
                if !self.battle_victim_takes_damage(victim) {
                    continue;
                }
                let ready = self
                    .kh2_spells(id)
                    .and_then(|spells| {
                        spells
                            .records
                            .iter()
                            .find(|(v, r)| *v == victim && r.serial == attack.volume.serial)
                    })
                    .is_none_or(|(_, record)| record.ready());
                if !ready {
                    continue;
                }
                let Some(centre) = geometry.kh2_touch(victim, &shapes) else {
                    continue;
                };
                let hits = self
                    .kh2_spells(id)
                    .and_then(|spells| {
                        spells
                            .records
                            .iter()
                            .find(|(v, r)| *v == victim && r.serial == attack.volume.serial)
                    })
                    .map_or(0, |(_, record)| record.hits);
                let row = *table.for_hit(attack.volume.row, hits);
                let point = geometry.shortest(victim, centre, 0x20).point;
                let spell = SpellHit {
                    hit: row.hit(&knock),
                    element: row.element(),
                    spell: magic::spell_of_attack(row.id()),
                    sparks: attack.sparks,
                    centre,
                };
                let outcome =
                    self.battle_resolve_spell_hit(assets, interpreter, id, victim, point, &spell)?;
                if outcome.disposition == HitDisposition::Hit {
                    // A strike lets a press go on from the command running.
                    let mut state = self.kh2_state(id);
                    state.hit = true;
                    self.kh2_set_state(id, state);
                    let mut spells = self.kh2_take_spells(id);
                    spells
                        .record(victim, attack.volume.serial)
                        .landed(row.interval());
                    if let Some(volume) = spells.attacks.get_mut(&handle) {
                        volume.volume.flags |= magic::STRUCK;
                    }
                    // A pulling hit holds the enemy around the attack.
                    if row.react() == 5 && !outcome.guarded {
                        let [low, high] = row.knock();
                        let roll = interpreter.random.draw_float();
                        let attack_centre = attack.volume.pos.map(|v| v * SCALE);
                        // It faces the attack when its facing points against
                        // the level way from the attack's centre to its place,
                        // judged once as it is held.
                        let front = self.battle.character(victim).is_some_and(|c| {
                            let c = c.position;
                            let yaw = self
                                .actors
                                .get(victim)
                                .map_or(0.0, |actor| actor.local_posture().yaw);
                            yaw.sin() * (c[0] - attack_centre[0])
                                + yaw.cos() * (c[2] - attack_centre[2])
                                < 0.0
                        });
                        let flying = self.kh2_airborne(victim);
                        spells.tornadoes.retain(|t| t.victim != victim);
                        spells.tornadoes.push(Tornado {
                            victim,
                            attack: handle,
                            centre: attack_centre,
                            distance: f32::from(low) + roll * f32::from(high - low),
                            swirl: f32::from(row.swirl()),
                            front,
                            flying,
                            moved: [0.0; 3],
                        });
                        self.kh2_put_spells(id, spells);
                        if self
                            .actors
                            .get(victim)
                            .is_some_and(|actor| actor.fall.is_some())
                        {
                            self.apply_fall_control(
                                assets,
                                victim,
                                crate::commands::actor_requests::FallControl::FallStartDefault,
                            )?;
                        }
                        continue;
                    }
                    self.kh2_put_spells(id, spells);
                }
            }
        }
        Ok(())
    }

    /// A spell's hit on `victim`, as [`World::battle_resolve_hit`] with the
    /// spell's attack row in place of Jack's own attack.
    fn battle_resolve_spell_hit(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        attacker: ActorId,
        victim: ActorId,
        point: [f32; 3],
        spell: &SpellHit,
    ) -> io::Result<HitOutcome> {
        self.battle_resolve_hit_as(
            assets,
            interpreter,
            attacker,
            victim,
            point,
            None,
            Some(spell),
        )
    }

    /// The attack a spell hits with: the attack data of Jack's first swing,
    /// scaled by the row's power, with its reaction, element and knock.
    pub(crate) fn kh2_spell_attack(
        &self,
        attacker: ActorId,
        victim: ActorId,
        spell: &SpellHit,
    ) -> io::Result<RuntimeAttack> {
        let mut attack = self.battle_attack_for_motion(attacker, attack_motion(0), 0)?;
        attack.damage.element = magic::host_element(spell.spell);
        self.kh2_apply_hit(victim, &mut attack, &spell.hit);
        Ok(attack)
    }

    /// The element Boost percentage a spell hit's damage is scaled to.
    pub(crate) fn kh2_spell_boost(&self, spell: &SpellHit) -> Option<u32> {
        let element = match spell.element {
            1 => crate::combat::kh2_abilities::MagicElement::Fire,
            2 => crate::combat::kh2_abilities::MagicElement::Blizzard,
            3 => crate::combat::kh2_abilities::MagicElement::Thunder,
            _ => return None,
        };
        let support = self.kh2_combo.as_ref()?.support?;
        Some(self.kh2_abilities().element_boost(&support, element))
    }

    /// A spell hit's spark from the spell's own table, facing from the
    /// volume to the victim. Whether one started.
    pub(crate) fn kh2_spell_hit_spark(
        &mut self,
        attacker: ActorId,
        victim: ActorId,
        point: [f32; 3],
        spell: &SpellHit,
    ) -> bool {
        let Some((element, level)) = spell.sparks else {
            return false;
        };
        self.kh2_spell_spark(
            attacker,
            Table::Spell(element, level),
            (spell.hit.spark, spell.hit.spread),
            spell.centre,
            victim,
            point,
        )
    }

    /// Reflect and Leaf Bracer: while either protects Jack, every hit on him
    /// is dropped. Answers the dropped outcome.
    pub(crate) fn kh2_magic_shield(
        &mut self,
        attacker: ActorId,
        victim: ActorId,
    ) -> Option<HitOutcome> {
        if attacker == victim || !self.kh2_combo_owner(victim) {
            return None;
        }
        let shielded = self
            .kh2_spells(victim)
            .is_some_and(|spells| spells.shielded());
        if !shielded {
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

    /// `attacker`'s live swing against Jack's barriers, before it strikes
    /// anyone: a swing touching a barrier it has not touched before is
    /// counted on that barrier and turned away (it recoils, and hits nobody
    /// for the rest of its life). A swing that already struck Jack does not
    /// touch. Answers whether the swing is turned away.
    pub(crate) fn kh2_reflect_touch(
        &mut self,
        attacker: ActorId,
        geometry: &crate::world::battle_geometry::BattleHitGeometry,
        use_y: bool,
    ) -> io::Result<bool> {
        let Some(jack) = self.kh2_battle_jack().filter(|&jack| jack != attacker) else {
            return Ok(false);
        };
        let Some(spells) = self.kh2_spells(jack) else {
            return Ok(false);
        };
        let turned = spells.reflected.iter().any(|r| r.attacker == attacker);
        let (Some(team), Some(their_team)) = (
            self.battle.character(jack).map(|c| c.team),
            self.battle.character(attacker).map(|c| c.team),
        ) else {
            return Ok(turned);
        };
        let Some(table) = self.kh2_magic_data().and_then(|m| m.attacks.clone()) else {
            return Ok(turned);
        };
        let struck = self
            .battle
            .character(jack)
            .is_some_and(|c| c.action.is_invincible(Some(attacker), true) && !turned);
        if team == their_team || struck {
            return Ok(turned);
        }
        let barriers: Vec<(u32, Placed)> = spells
            .attacks
            .iter()
            .filter(|(handle, attack)| {
                table.rows[attack.volume.row].kind() == 3
                    && attack.volume.flags & magic::PLACED != 0
                    && !attack.volume.freed
                    && !spells
                        .reflected
                        .iter()
                        .any(|r| r.attacker == attacker && r.barriers.contains(handle))
            })
            .map(|(&handle, attack)| {
                let centre = attack.volume.pos.map(|v| v * SCALE);
                (handle, Placed::sphere(centre, attack.volume.across * SCALE))
            })
            .collect();
        let touches: Vec<(u32, [f32; 3], [f32; 3])> = barriers
            .into_iter()
            .filter_map(|(handle, shape)| {
                geometry
                    .kh2_attack_touch(attacker, use_y, std::slice::from_ref(&shape))
                    .map(|(centre, volume)| (handle, centre, volume))
            })
            .collect();
        if touches.is_empty() {
            return Ok(turned);
        }
        let touched: Vec<u32> = touches.iter().map(|&(handle, ..)| handle).collect();
        let mut spells = self.kh2_take_spells(jack);
        for &handle in &touched {
            if let Some(attack) = spells.attacks.get_mut(&handle) {
                attack.volume.clashes = attack.volume.clashes.saturating_add(1);
                if !table.rows[attack.volume.row].clash_keeps() {
                    attack.volume.flags |= magic::CLASHED;
                }
            }
        }
        let sparked = match spells.reflected.iter_mut().find(|r| r.attacker == attacker) {
            Some(swing) => {
                swing.barriers.extend(touched);
                swing.sparked
            }
            None => {
                spells.reflected.push(magic::Reflected {
                    attacker,
                    barriers: touched,
                    sparked: false,
                });
                false
            }
        };
        // A swing sparks on the first barrier that can show one, once in
        // its life.
        let sparks: Vec<_> = touches
            .iter()
            .filter_map(|&(handle, centre, volume)| {
                let attack = spells.attacks.get(&handle)?;
                Some((
                    attack.sparks?,
                    table.rows[attack.volume.row].spark(),
                    centre,
                    attack.volume.across * SCALE,
                    volume,
                ))
            })
            .collect();
        self.kh2_put_spells(jack, spells);
        if !sparked
            && sparks
                .into_iter()
                .any(|(sparks, category, centre, across, volume)| {
                    self.kh2_clash_spark(
                        jack,
                        Table::Spell(sparks.0, sparks.1),
                        category,
                        centre,
                        across,
                        volume,
                    )
                })
            && let Some(swing) = self
                .battle
                .plugins
                .get_mut(&jack)
                .and_then(|plugin| plugin.kh2_magic.as_mut())
                .and_then(|spells| spells.reflected.iter_mut().find(|r| r.attacker == attacker))
        {
            swing.sparked = true;
        }
        if !turned {
            self.kh2_reflect_recoil(attacker);
            self.kh2_reflect_response(attacker);
        }
        Ok(true)
    }

    /// `attacker`'s attack detached: its swing is over and a later one may
    /// touch the barriers again.
    pub(crate) fn kh2_reflect_swing_over(&mut self, attacker: ActorId) {
        let Some(jack) = self.kh2_battle_jack() else {
            return;
        };
        if let Some(spells) = self
            .battle
            .plugins
            .get_mut(&jack)
            .and_then(|plugin| plugin.kh2_magic.as_mut())
        {
            spells.reflected.retain(|r| r.attacker != attacker);
        }
    }

    /// A turned-away swing pushes its owner back from its own facing: along
    /// the ground 50 units, or in the air a 50-unit jump drifting back; not
    /// an enemy that resists being pushed back.
    fn kh2_reflect_recoil(&mut self, enemy: ActorId) {
        let Some(rules) = self.kh2_combo.as_ref().and_then(|data| data.knock) else {
            return;
        };
        let Some(character) = self.battle.character(enemy) else {
            return;
        };
        if character.action.super_armour
            || character.has_effect(NO_HIT_BACK_EFFECT)
            || self
                .actors
                .get(enemy)
                .is_none_or(|actor| actor.fall.is_none())
        {
            return;
        }
        let grounded = !self.kh2_airborne(enemy);
        let yaw = self
            .actors
            .get(enemy)
            .map_or(0.0, |actor| actor.local_posture().yaw);
        let back = [-yaw.sin(), -yaw.cos()];
        let knock = if grounded {
            kh2_combo::Knock::slide(&rules, back, REFLECT_RECOIL * SCALE)
        } else {
            let Some(share) = self.kh2_magic_data().and_then(|m| m.reflect_air_speed) else {
                return;
            };
            let speed = REFLECT_RECOIL * share * SCALE;
            Some(kh2_combo::Knock::jump(
                &rules,
                REFLECT_RECOIL * SCALE,
                back.map(|v| v * speed),
                RELEASE_KEEP,
            ))
        };
        if let Some(knock) = knock {
            self.kh2_put_victim_knock(enemy, knock);
        }
    }

    /// What the enemy itself does when its swing is turned away (its own
    /// motion, its next chain step): nothing, until that is chosen.
    fn kh2_reflect_response(&mut self, _enemy: ActorId) {}

    /// Sets the KH2 knock moving `victim`.
    fn kh2_put_victim_knock(&mut self, victim: ActorId, knock: kh2_combo::Knock) {
        let Some(plugin) = self.battle.plugins.get_mut(&victim) else {
            return;
        };
        match plugin.kh2_combo.as_mut() {
            Some(state) => state.knock = Some(knock),
            None => {
                plugin.kh2_combo = Some(kh2_combo::State {
                    knock: Some(knock),
                    ..kh2_combo::State::default()
                })
            }
        }
    }

    /// Whether `id`'s fall has it in the air.
    fn kh2_airborne(&self, id: ActorId) -> bool {
        self.actors
            .get(id)
            .and_then(|actor| actor.fall.as_ref())
            .is_some_and(|fall| (2..=6).contains(&fall.section))
    }

    /// `id`'s body centre: its place raised by its middle height.
    pub(super) fn kh2_victim_centre(&self, id: ActorId) -> Option<[f32; 3]> {
        let mut p = self.battle.character(id)?.position;
        p[1] -= self.kh2_middle(id);
        Some(p)
    }

    /// The pulling hold's move for `id` this tick (Jack's units), measured
    /// from its centre, while an attack holds it; kept for the hop out.
    pub(crate) fn kh2_tornado_step(&mut self, id: ActorId) -> Option<[f32; 3]> {
        let jack = self.kh2_battle_jack()?;
        let centre = self.kh2_victim_centre(id)?;
        let tornado = self
            .battle
            .plugins
            .get_mut(&jack)?
            .kh2_magic
            .as_mut()?
            .tornadoes
            .iter_mut()
            .find(|t| t.victim == id)?;
        let moved = tornado.velocity(centre, 1.0);
        tornado.moved = moved;
        Some(moved)
    }
}

/// The spell scripts' view of the battle.
struct MagicHost<'a> {
    world: &'a mut World,
    assets: std::cell::RefCell<&'a mut dyn EventAssets>,
    jack: ActorId,
    spells: &'a mut Spells,
    attacks: &'a AttackTable,
    /// Heals struck this frame: the target and the HP.
    heals: Vec<(ActorId, u32)>,
}

impl MagicHost<'_> {
    fn actor(&self, obj: ObjId) -> Option<ActorId> {
        let index = u16::try_from(obj.checked_sub(1)?).ok()?;
        self.world
            .battle
            .characters
            .iter()
            .map(|c| c.actor)
            .find(|actor| actor.index == index)
    }

    fn position(&self, obj: ObjId) -> Option<[f32; 3]> {
        let id = self.actor(obj)?;
        self.world.battle.character(id).map(|c| c.position)
    }

    fn yaw(&self, obj: ObjId) -> f32 {
        self.actor(obj)
            .and_then(|id| self.world.actors.get(id))
            .map_or(0.0, |actor| actor.local_posture().yaw)
    }

    fn kh2(p: [f32; 3]) -> [f32; 4] {
        [p[0] / SCALE, p[1] / SCALE, p[2] / SCALE, 1.0]
    }
}

impl Host for MagicHost<'_> {
    fn dt(&self) -> f32 {
        DT
    }

    fn obj_motion(&self, obj: ObjId) -> i32 {
        if self.actor(obj) != Some(self.jack) {
            return 0;
        }
        match self.spells.cast.as_ref() {
            Some(cast) if cast.live => cast.magic as i32,
            _ => 0,
        }
    }

    fn obj_air_action(&self, obj: ObjId) -> bool {
        if self.actor(obj) != Some(self.jack) {
            return false;
        }
        match self.spells.cast.as_ref() {
            Some(cast) if cast.live => cast.kind == CastKind::Air,
            _ => self.world.kh2_in_air(self.jack),
        }
    }

    fn obj_is_air(&self, obj: ObjId) -> bool {
        match self.actor(obj) {
            Some(id) if id == self.jack => self.world.kh2_in_air(id),
            Some(id) => self
                .world
                .battle
                .character(id)
                .is_some_and(|c| !c.collision.on_ground),
            None => false,
        }
    }

    fn obj_exists(&self, obj: ObjId) -> bool {
        self.actor(obj).is_some()
    }

    fn obj_flag(&self, obj: ObjId, flag: u32) -> bool {
        // 0x10: a character on another team than Jack's.
        if flag != 0x10 {
            return false;
        }
        let (Some(id), Some(team)) = (
            self.actor(obj),
            self.world.battle.character(self.jack).map(|c| c.team),
        ) else {
            return false;
        };
        self.world
            .battle
            .character(id)
            .is_some_and(|other| other.team != team)
    }

    fn obj_pos(&self, obj: ObjId) -> [f32; 4] {
        self.position(obj).map_or([0.0, 0.0, 0.0, 1.0], Self::kh2)
    }

    fn obj_dir(&self, obj: ObjId) -> [f32; 4] {
        let yaw = self.yaw(obj);
        [yaw.sin(), 0.0, yaw.cos(), yaw]
    }

    fn obj_bone(&mut self, obj: ObjId, bone: u32) -> [[f32; 4]; 4] {
        let yaw = self.yaw(obj);
        let (s, c) = yaw.sin_cos();
        let p = self.obj_pos(obj);
        let root = [
            [c, 0.0, -s, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [s, 0.0, c, 0.0],
            [p[0], p[1], p[2], 1.0],
        ];
        let Some(id) = self.actor(obj) else {
            return root;
        };
        let attach = match bone {
            0x4001 | 0x4009 => {
                return self.world.kh2_body_point(id, bone, root).unwrap_or(root);
            }
            0x4003 => Some(Attach::WeaponTip),
            0..=0x3fff => i16::try_from(bone).ok().and_then(kh2_casters::attach),
            _ => None,
        };
        let Some(attach) = attach else {
            return root;
        };
        let assets = &mut **self.assets.get_mut();
        self.world
            .kh2_caster_bone(assets, id, attach)
            .ok()
            .flatten()
            .unwrap_or(root)
    }

    fn obj_centre(&self, obj: ObjId) -> [f32; 4] {
        let Some(id) = self.actor(obj) else {
            return [0.0, 0.0, 0.0, 1.0];
        };
        let Some(mut p) = self.position(obj) else {
            return [0.0, 0.0, 0.0, 1.0];
        };
        p[1] -= self.world.kh2_middle(id);
        Self::kh2(p)
    }

    fn obj_target(&self, obj: ObjId) -> Option<ObjId> {
        let id = self.actor(obj)?;
        if id != self.jack {
            return None;
        }
        self.spells
            .target
            .filter(|&t| self.world.kh2_cast_target_valid(t))
            .map(obj_of)
    }

    fn party(&self, index: i32) -> Option<ObjId> {
        self.world
            .kh2_party(self.jack)
            .get(usize::try_from(index).ok()?)
            .map(|&member| obj_of(member))
    }

    fn ability(&self, obj: ObjId, bit: u32) -> bool {
        if self.actor(obj) != Some(self.jack) {
            return false;
        }
        let abilities = self.world.kh2_abilities();
        match bit {
            LEAF_BRACER_BIT => abilities.leaf_bracer(),
            MAGIC_LOCK_ON_BIT => abilities.magic_lock_on(),
            _ => false,
        }
    }

    fn star(&mut self, obj: ObjId, time: f32) {
        if self.actor(obj) == Some(self.jack) {
            self.spells.star = time;
        }
    }

    fn hitback(&mut self, obj: ObjId, dir: [f32; 4], power: f32) {
        let Some(id) = self.actor(obj) else {
            return;
        };
        let Some(rules) = self.world.kh2_combo.as_ref().and_then(|data| data.knock) else {
            return;
        };
        let length = (dir[0] * dir[0] + dir[2] * dir[2]).sqrt();
        if length <= 0.0 {
            return;
        }
        let direction = [dir[0] / length, dir[2] / length];
        let knock = kh2_combo::Knock::slide(&rules, direction, power * SCALE);
        let mut state = self.world.kh2_state(id);
        state.knock = knock;
        self.world.kh2_set_state(id, state);
    }

    fn ground(&self, pos: [f32; 4], range: f32) -> Option<[f32; 4]> {
        let point = [pos[0] * SCALE, pos[1] * SCALE, pos[2] * SCALE];
        let map = self.world.map.data_map();
        let height = self
            .assets
            .borrow_mut()
            .ground_height(map, point)
            .ok()
            .flatten()?
            .height
            / SCALE;
        (height >= pos[1] && height <= pos[1] + range).then_some([pos[0], height, pos[2], 1.0])
    }

    fn effect_start(&mut self, pax: u32, row: u32, owner: Option<ObjId>) -> u32 {
        let Some((element, level)) = spell_of_table(pax) else {
            return 0;
        };
        let owner = owner.and_then(|obj| self.actor(obj));
        let handle = self.spells.new_effect();
        match self
            .world
            .kh2_effect_start(Table::Spell(element, level), row, owner, handle)
        {
            Some(effect) => {
                self.spells.effects.push(effect);
                handle
            }
            None => 0,
        }
    }

    fn effect_pos(&self, effect: u32) -> Option<[f32; 4]> {
        let p = self.spells.effect(effect)?.place();
        Some([p[0], p[1], p[2], 1.0])
    }

    fn effect_set_pos(&mut self, effect: u32, pos: [f32; 4]) {
        if let Some((p, ..)) = self.spells.effect_mut(effect).and_then(|e| e.free.as_mut()) {
            *p = [pos[0], pos[1], pos[2]];
        }
    }

    fn effect_set_scale(&mut self, effect: u32, scale: [f32; 4]) {
        if let Some((.., k)) = self.spells.effect_mut(effect).and_then(|e| e.free.as_mut()) {
            *k = [scale[0], scale[1], scale[2]];
        }
    }

    fn effect_set_angle(&mut self, effect: u32, angle: [f32; 3]) {
        if let Some((_, a, _)) = self.spells.effect_mut(effect).and_then(|e| e.free.as_mut()) {
            *a = angle;
        }
    }

    fn effect_loop_end(&mut self, effect: u32) {
        if let Some(e) = self.spells.effect_mut(effect)
            && e.ending.is_none()
        {
            e.ending = Some(e.runs);
        }
    }

    fn effect_is_alive(&self, effect: u32) -> bool {
        self.spells.effect(effect).is_some()
    }

    fn effect_is_active(&self, effect: u32) -> bool {
        self.spells.effect(effect).is_some()
    }

    fn effect_kill(&mut self, effect: u32) {
        self.spells.effects.retain(|e| e.handle != effect);
    }

    fn effect_fadeout(&mut self, effect: u32, time: f32, _kill: bool) {
        if time <= 0.0 {
            self.effect_kill(effect);
        } else if let Some(e) = self.spells.effect_mut(effect) {
            e.fade_out(time);
        }
    }

    fn attack_new(&mut self, _owner: ObjId, id: u32, _group: i32, sub: i32) -> u32 {
        let (Ok(id), Ok(sub)) = (u16::try_from(id), u8::try_from(sub)) else {
            return 0;
        };
        let Some(row) = self.attacks.find(id, sub) else {
            return 0;
        };
        let handle = self.spells.new_attack();
        self.spells.attacks.insert(
            handle,
            SpellAttack {
                volume: Volume::new(row, sub, handle),
                sparks: None,
                spell: magic::spell_of_attack(id),
            },
        );
        handle
    }

    fn attack_dup(&mut self, attack: u32, id: u32) -> u32 {
        let Some(source) = self.spells.attacks.get(&attack).cloned() else {
            return 0;
        };
        let Ok(id) = u16::try_from(id) else {
            return 0;
        };
        let Some(row) = self.attacks.find(id, source.volume.sub) else {
            return 0;
        };
        let handle = self.spells.new_attack();
        let mut volume = Volume::new(row, source.volume.sub, source.volume.serial);
        volume.flags = 0;
        self.spells.attacks.insert(
            handle,
            SpellAttack {
                volume,
                sparks: source.sparks,
                spell: source.spell,
            },
        );
        handle
    }

    fn attack_exists(&self, attack: u32) -> bool {
        self.spells
            .attacks
            .get(&attack)
            .is_some_and(|a| !a.volume.freed)
    }

    fn attack_set_radius(&mut self, attack: u32, across: f32, height: f32) {
        if let Some(a) = self.spells.attacks.get_mut(&attack) {
            a.volume.set_radius(across, height);
        }
    }

    fn attack_set_pos(&mut self, attack: u32, pos: [f32; 4]) {
        if let Some(a) = self.spells.attacks.get_mut(&attack) {
            a.volume.set_pos([pos[0], pos[1], pos[2]], DT);
        }
    }

    fn attack_free(&mut self, attack: u32) {
        if let Some(a) = self.spells.attacks.get_mut(&attack) {
            a.volume.freed = true;
        }
    }

    fn attack_flags(&self, attack: u32) -> u32 {
        self.spells
            .attacks
            .get(&attack)
            .map_or(0, |a| a.volume.flags)
    }

    fn attack_clashes(&self, attack: u32) -> u32 {
        self.spells
            .attacks
            .get(&attack)
            .map_or(0, |a| u32::from(a.volume.clashes))
    }

    fn attack_set_pax(&mut self, attack: u32, pax: u32) {
        let sparks = spell_of_table(pax);
        if let Some(a) = self.spells.attacks.get_mut(&attack) {
            a.sparks = sparks;
        }
    }

    fn attack_set_system_pax(&mut self, attack: u32) {
        if let Some(a) = self.spells.attacks.get_mut(&attack) {
            a.sparks = None;
        }
    }

    fn attack_strike(&mut self, attack: u32, target: ObjId, _kind: i32, _gauge: i32) {
        let Some(row) = self
            .spells
            .attacks
            .get(&attack)
            .map(|a| self.attacks.rows[a.volume.row])
        else {
            return;
        };
        let Some(target) = self.actor(target) else {
            return;
        };
        if row.kind() != 6 {
            return;
        }
        // Jack's attack stands in for the Magic stat heals use.
        let Some(caster) = self.world.battle.character(self.jack) else {
            return;
        };
        let mut amount = magic::heal_amount(i32::from(caster.damage_stats.attack), row.power());
        // Damage Control's pinch scale applies to heals on Jack as well.
        if target == self.jack
            && let (Some(support), Some(character)) = (
                self.world.kh2_combo.as_ref().and_then(|data| data.support),
                self.world.battle.character(target),
            )
        {
            amount = self.world.kh2_abilities().damage_control(
                &support,
                amount,
                character.hp,
                character.hp_max,
            );
        }
        if let Ok(amount) = u32::try_from(amount)
            && amount > 0
        {
            self.heals.push((target, amount));
        }
    }
}

/// The party order Jack voices with his own Cure: the order to cure a
/// friend.
const CURE_ORDER: u32 = 2;
/// The member of a character's action file that holds his battle lines.
const LINE_SCRIPT: u8 = 4;
/// The battle lines' script mode.
const LINE_MODE: u8 = 13;
/// Commands a line's search walks before it gives up.
const LINE_STEPS: usize = 64;
/// The most markers a script's table holds.
const MARKERS: usize = 65535;

impl World {
    /// Jack's own spoken order to cure a friend, its voice alone: the sound
    /// his battle-line script plays for that line, with no window and no
    /// portrait.
    fn kh2_cure_voice(&mut self, assets: &mut dyn EventAssets, id: ActorId) -> io::Result<()> {
        use crate::world::audio::{self, AudioRequestKind};
        let Some((number, variant, action)) = self
            .actors
            .get(id)
            .and_then(|actor| Some((actor.number, actor.packed, actor.action?)))
        else {
            return Ok(());
        };
        let (Ok(character), Ok(variant_word)) = (u16::try_from(number), u16::try_from(variant))
        else {
            return Ok(());
        };
        let Some(script) = self.action_script_for_selection(
            assets,
            character,
            variant_word,
            action,
            LINE_SCRIPT,
            None,
        )?
        else {
            return Ok(());
        };
        let Some(command) = line_sound(&script, CURE_ORDER)? else {
            return Ok(());
        };
        let identity = audio::ScriptIdentity {
            mode: LINE_MODE,
            ..audio::ScriptIdentity::default()
        };
        let audio::Decoded::Requests(requests) = audio::decode(&command, identity) else {
            return Ok(());
        };
        for mut request in requests {
            // A character's own line: the clip is his, and it plays centred.
            let AudioRequestKind::SePlay {
                bank,
                id: clip,
                packed,
                positional,
                spatial,
                ..
            } = &mut request
            else {
                continue;
            };
            if !matches!(*bank, -2 | -3) {
                continue;
            }
            *clip = clip.wrapping_mul(10000).wrapping_add(number);
            *positional = false;
            *spatial = None;
            if (*packed >> 28) & 7 == 3 {
                *packed =
                    (*packed & 0xf000_00ff) | ((((variant & 0x7f) << 13) | (number & 0x1fff)) << 8);
            }
            if !self.native_sound_play_request(&mut request) {
                continue;
            }
            self.audio.apply(&request);
            self.push_audio_request(request);
        }
        Ok(())
    }
}

/// The first sound command battle line `line` plays in a line script: the
/// script's opening seek names the marker kind its lines are filed under.
fn line_sound(script: &[u8], line: u32) -> io::Result<Option<crate::commands::DecodedCommand>> {
    use crate::commands::{DecodedCommand, flow};
    use lycoris_formats::evd::{ENTRY_OFFSET, Script};
    let parsed = Script::parse_slice(script, script.len(), MARKERS)?.script;
    let seek = DecodedCommand::from_instruction(&parsed.instruction(ENTRY_OFFSET)?)?;
    if seek.opcode != 0x0d {
        return Ok(None);
    }
    let kind = u32::from(flow::command_0d(&seek)?.marker_kind);
    let mut marker = 0;
    let start = loop {
        let Some(entry) = parsed.marker_entry(marker)? else {
            return Ok(None);
        };
        if entry.kind() == kind && entry.percent_hundredths() == line {
            break entry.resume_offset();
        }
        marker += 1;
    };
    let mut offset = start;
    for _ in 0..LINE_STEPS {
        let instruction = parsed.instruction(offset)?;
        match instruction.opcode() {
            0x00 => return Ok(None),
            0x75 => return DecodedCommand::from_instruction(&instruction).map(Some),
            _ => offset = instruction.next_offset(),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(text: &str) -> Vec<u8> {
        lycoris_formats::evd_writer::assemble_program(text)
            .and_then(|program| program.encode())
            .unwrap()
    }

    const LINES: &str = "flags 0x0
    op 0x0d arg=0x0a 0x3e8
    op 0x00 yield
@m0:
    word 0x800001f0
    op 0x89 arg=0x02 0x0
    op 0x75 arg=0x40 0x3e0000 0x5 0x7f
    op 0x03 yield 0x4
    op 0x00 yield
@m1:
    word 0x800002f0
    op 0x89 arg=0x02 0x1
    op 0x75 arg=0x40 0x3e0000 0x6 0x7f
    op 0x03 yield 0x4
    op 0x00 yield
@m2:
    word 0x800003f0
    op 0x89 arg=0x02 0x2
    op 0x00 yield
markers pad=0x0000
marker @m0
marker @m1
marker @m2
";

    #[test]
    fn a_line_plays_the_sound_under_its_own_marker() {
        let bytes = script(LINES);
        let command = line_sound(&bytes, 2).unwrap().unwrap();
        assert_eq!((command.opcode, command.operands[1]), (0x75, 6));
        let command = line_sound(&bytes, 1).unwrap().unwrap();
        assert_eq!(command.operands[1], 5);
    }

    #[test]
    fn a_line_without_a_sound_or_a_marker_plays_nothing() {
        let bytes = script(LINES);
        assert!(line_sound(&bytes, 3).unwrap().is_none());
        assert!(line_sound(&bytes, 302).unwrap().is_none());
    }
}
