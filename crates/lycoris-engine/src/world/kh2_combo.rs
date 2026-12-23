//! Mod feature `kh2-combo` in the battle: Jack's face buttons follow the KH2
//! layout (confirm attacks, Square guards standing and rolls moving), and the
//! combo's hit windows and turns follow [`crate::combat::kh2_combo`]. Damage,
//! reactions, party AI and the rest of the battle stay as they are.
use super::{EventAssets, World};
use crate::{
    actors::ActorId,
    combat::{
        action::attack_motion,
        collision::RuntimeAttack,
        kh2_abilities::{Abilities, Ability},
        kh2_combo::{
            self, BLOCK, Data, Flight, GUARD, Knock, KnockMode, KnockRules, ROLL, Seen, State,
        },
        kh2_magic::{Grant, Steps},
    },
    pad::{self, Ps2PadState},
    rng::EngineRandom,
};
use std::{io, sync::Arc};

#[path = "kh2_air.rs"]
mod kh2_air;
#[path = "kh2_field.rs"]
mod kh2_field;
#[path = "kh2_items.rs"]
mod kh2_items;
#[path = "kh2_limit.rs"]
mod kh2_limit;
#[path = "kh2_magic.rs"]
pub(super) mod kh2_magic;
#[path = "kh2_menu.rs"]
pub(super) mod kh2_menu;
#[path = "kh2_scan.rs"]
mod kh2_scan;

/// The table ids of the rows a special press starts: Square in a combo
/// window tries them in this order (Finishing Leap, Upper Slash, Horizontal
/// Slash); the attack press during a block starts Counterguard.
const SQUARE_ATTACKS: [u8; 3] = [37, 12, 38];
const COUNTERGUARD: u8 = 39;
/// Retaliating Slash's row: Square while Jack is blown away in the air.
const RETALIATE: u8 = 40;
/// Ticks after the blow before Retaliating Slash answers it: the blown-away
/// timer starts at 75 and counts down.
const RETALIATE_AFTER: f32 = 55.0;
/// The blown-away timer's start; it counts down from here.
pub(super) const BLOWN_TIME: f32 = 75.0;
/// A launching hit: the blown-away reaction thrown nearly straight up, as
/// the battle's own lifting spell throws.
const LAUNCH_PITCH: f32 = -80.0 * std::f32::consts::PI / 180.0;
const LAUNCH_KNOCKBACK: f32 = 5.0;
/// A pulling hit's shove toward Jack.
const PULL_KNOCKBACK: f32 = 4.0;
/// The area effect's base radius: the shockwave is authored at 100.
const SHOCKWAVE_RADIUS: f32 = 100.0;

/// Mod clips one Run may request; more are dropped.
const SOUNDS_PER_RUN: usize = 64;

/// Frames a KH2 motion blends into Jack's idle; negative blends without
/// carrying the swing's root velocity, so Jack does not slide.
const IDLE_BLEND: f32 = -10.0;

/// The pad Radiata's own battle controls see while the KH2 layout owns the
/// face buttons that attack, guard and roll; `reaction` while a reaction
/// command is offered.
pub(crate) fn radiata_pad(mut raw: Ps2PadState, reaction: bool) -> Ps2PadState {
    let owned = pad::CIRCLE | pad::CROSS | pad::SQUARE | kh2_menu::radiata_buttons(raw, reaction);
    raw.held &= !owned;
    raw.pressed &= !owned;
    raw.released &= !owned;
    raw
}

impl World {
    /// Mod feature `kh2-combo` for this launch; `None` turns it off. Set before
    /// the first Run; checkpoints leave it with the live host session.
    pub fn set_kh2_combo(&mut self, data: Option<Data>) {
        self.kh2_combo = data.map(Arc::new);
    }

    /// The Keyblade class, while the feature carries one.
    pub(crate) fn kh2_keyblades(&self) -> Option<kh2_combo::Keyblades> {
        self.kh2_combo.as_ref()?.keyblade
    }

    /// The class `class` reads as where the game indexes by class: a
    /// Keyblade reads as its base class.
    pub(crate) fn kh2_class_alias(&self, class: u8) -> u8 {
        self.kh2_keyblades()
            .map_or(class, |keyblades| keyblades.alias(class))
    }

    /// The class of the weapon person `number` has equipped, 0 without one.
    pub(crate) fn equipped_weapon_class(&self, number: u32) -> u8 {
        let Some(seed) = self.session_seed.as_ref() else {
            return 0;
        };
        let Some(person) = seed.state.people.get(number) else {
            return 0;
        };
        let Ok(items) = lycoris_formats::item_parameters::ItemParameters::parse(
            &seed.resources.item_parameters,
            1024,
        ) else {
            return 0;
        };
        for entry in person.inventory.entries().filter(|entry| entry.equipped()) {
            let Ok(item) = items.record(u32::from(entry.item())) else {
                continue;
            };
            if item.kind() == 1 {
                let bytes = item.bytes();
                return ((u16::from_le_bytes([bytes[0x18], bytes[0x19]]) >> 7) & 15) as u8;
            }
        }
        0
    }

    /// Whether Jack has a Keyblade equipped: KH2 combat, the growth moves in
    /// the field and the Abilities page follow it.
    pub(crate) fn kh2_keyblade_equipped(&self) -> bool {
        self.kh2_keyblades()
            .is_some_and(|keyblades| self.equipped_weapon_class(1) == keyblades.class)
    }

    /// The Keyblade Jack has equipped: its item, whose own effects, sounds,
    /// hit shapes and ability apply.
    pub(crate) fn kh2_keyblade_item(&self) -> Option<u16> {
        let keyblades = self.kh2_keyblades()?;
        let seed = self.session_seed.as_ref()?;
        let person = seed.state.people.get(1)?;
        let items = lycoris_formats::item_parameters::ItemParameters::parse(
            &seed.resources.item_parameters,
            1024,
        )
        .ok()?;
        for entry in person.inventory.entries().filter(|entry| entry.equipped()) {
            let Ok(item) = items.record(u32::from(entry.item())) else {
                continue;
            };
            if item.kind() == 1 {
                let bytes = item.bytes();
                let class = ((u16::from_le_bytes([bytes[0x18], bytes[0x19]]) >> 7) & 15) as u8;
                return (class == keyblades.class).then_some(entry.item());
            }
        }
        None
    }

    /// Puts the equipped Keyblade's own weapon effect table in use, so its
    /// casters and hit sparks start from it.
    pub(super) fn kh2_select_keyblade(&mut self) {
        let Some(data) = self.kh2_combo.as_ref() else {
            return;
        };
        let Some(effects) = data
            .casters
            .as_ref()
            .and_then(|casters| casters.effects.as_ref())
        else {
            return;
        };
        let chosen = effects.with_keyblade(self.kh2_keyblade_item());
        if chosen == *effects {
            return;
        }
        let mut data = Data::clone(data);
        if let Some(casters) = data.casters.as_mut() {
            casters.effects = Some(chosen);
        }
        self.kh2_combo = Some(Arc::new(data));
    }

    /// A bust-up's slot: while the command menu shows, every bust-up takes
    /// the right-hand slot, clear of the menu.
    pub(crate) fn kh2_bustup_slot(&self, slot: u8) -> u8 {
        if self.kh2_menu_frame().is_some() {
            KH2_BUSTUP_RIGHT
        } else {
            slot
        }
    }

    /// Whether the battle fence frames a bust-up on the screen's right: the
    /// newest bust-up stands in the right-hand slot, wherever the command
    /// menu is now.
    pub(crate) fn kh2_fence_right(&self) -> bool {
        self.kh2_combo.is_some()
            && self
                .messages
                .bustup
                .slots()
                .iter()
                .flatten()
                .max_by_key(|bustup| bustup.created_tick)
                .is_some_and(|bustup| bustup.slot() == KH2_BUSTUP_RIGHT)
    }

    /// Whether `id` is the pad-controlled Jack holding a Keyblade, while the
    /// feature is on. Once the battle's end takes the pad away, he stays so
    /// until his motion, move, jump or cast has played out.
    pub(crate) fn kh2_combo_owner(&self, id: ActorId) -> bool {
        let Some(keyblades) = self.kh2_keyblades() else {
            return false;
        };
        let Some(character) = self.battle.character(id) else {
            return false;
        };
        character.controlled_hero
            && self.battle.plugins.get(&id).is_some_and(|plugin| {
                plugin.ids[0] == 0x101
                    || (plugin.ids[0] == 0x100
                        && plugin.activation_locked
                        && (plugin.kh2_combo.as_ref().is_some_and(State::busy)
                            || self.kh2_cast_live(id)))
            })
            && self
                .battle
                .parameters
                .get(&id)
                .is_some_and(|parameters| parameters.weapon_class == keyblades.class)
    }

    /// Whether the battle's end has taken the pad from Jack while his KH2
    /// motion plays out.
    pub(crate) fn kh2_combo_settling(&self, id: ActorId) -> bool {
        self.battle
            .plugins
            .get(&id)
            .is_some_and(|plugin| plugin.ids[0] != 0x101)
            && self.kh2_combo_owner(id)
    }

    /// With the pad gone every button reads released: a glide or hover ends
    /// in a fall, Quick Run slows down, and a cast's clock runs on.
    pub(crate) fn kh2_combo_settle_input(&mut self, id: ActorId) {
        if !self.kh2_combo_settling(id) {
            return;
        }
        self.kh2_air_input(id, [0.0; 2], false, false);
        let mut state = self.kh2_state(id);
        state.square_held = false;
        self.kh2_set_state(id, state);
        self.kh2_cast_clock(id);
    }

    /// Jack's chosen abilities in the running game (the base kit before a
    /// game), as the Abilities screen edits them.
    pub(crate) fn kh2_chosen_abilities(&self) -> Abilities {
        self.session_seed
            .as_ref()
            .map(|seed| seed.state.kh2_abilities)
            .unwrap_or_default()
    }

    /// What Jack owns of the KH2 kit: from the story flags as last synced
    /// from the scripts, and his level (nothing without a game).
    pub(crate) fn kh2_owned(&self) -> crate::combat::kh2_progress::Owned {
        match self.session_seed.as_ref() {
            Some(seed) => crate::combat::kh2_progress::Owned::of_state(&seed.state),
            None => crate::combat::kh2_progress::Owned::derive(
                &crate::flags::EventFlags::from_words([0; 256]),
                1,
            ),
        }
    }

    /// Keeps the game in step with what Jack owns, after the story flags
    /// were synced: the chosen abilities held to the owned kit and the AP
    /// capacity (they only shrink when a record is cleared), and max MP
    /// raised or lowered to the base plus the +10 grants. MP rises with a
    /// raised maximum, except during MP Charge, which ends at the new one.
    pub(crate) fn kh2_progress_sync(&mut self) {
        if self.kh2_combo.is_none() {
            return;
        }
        let owned = self.kh2_owned();
        let base = self.kh2_magic_data().map(|magic| magic.mp_max);
        let Some(seed) = self.session_seed.as_mut() else {
            return;
        };
        seed.state.kh2_abilities.clamp(&owned.abilities, owned.ap);
        if let Some(base) = base {
            let max = base + i32::from(owned.mp_bonus);
            let mut mp = seed
                .state
                .kh2_mp
                .unwrap_or_else(|| crate::combat::kh2_magic::Mp::full(base));
            if mp.max != max {
                if !mp.charging() {
                    mp.mp += (max - mp.max).max(0);
                }
                mp.max = max;
                mp.mp = mp.mp.clamp(0, max);
                seed.state.kh2_mp = Some(mp);
            }
        }
    }

    /// The L1 shortcut panel's spells as last set.
    pub(crate) fn kh2_shortcuts(&self) -> crate::combat::kh2_shortcuts::Shortcuts {
        self.session_seed
            .as_ref()
            .map(|seed| seed.state.kh2_shortcuts)
            .unwrap_or_default()
    }

    /// Jack's abilities in effect: the chosen ones, then the equipped
    /// Keyblade's own.
    pub(crate) fn kh2_abilities(&self) -> Abilities {
        let item = self
            .kh2_combo
            .as_ref()
            .map_or(0, |data| data.keyblade_ability(self.kh2_keyblade_item()));
        self.kh2_chosen_abilities().with_item(item)
    }

    /// Jack's protective abilities against a hit, when `id` is Jack in
    /// KH2 combat.
    pub(super) fn kh2_protection(
        &self,
        id: ActorId,
    ) -> Option<crate::combat::kh2_abilities::Protection> {
        if !self.kh2_combo_owner(id) {
            return None;
        }
        Some(crate::combat::kh2_abilities::Protection {
            abilities: self.kh2_abilities(),
            support: self.kh2_combo.as_ref()?.support?,
        })
    }

    /// Jack in KH2 combat in the running battle.
    pub(super) fn kh2_battle_jack(&self) -> Option<ActorId> {
        self.battle
            .characters
            .iter()
            .map(|character| character.actor)
            .find(|actor| self.kh2_combo_owner(*actor))
    }

    /// Lucky Lucky and Jackpot: each copy counts as one more of the items
    /// whose equipment effect raises the drop rate (0x2041) or the money
    /// (0x2040), the first in the item table carrying it.
    pub(super) fn kh2_reward_revisions(
        &self,
        table: &lycoris_formats::item_parameters::ItemParameters<'_>,
    ) -> crate::combat::effects::RewardRevisions {
        use crate::combat::effects::equipment_reward_delta;
        let mut total = crate::combat::effects::RewardRevisions::default();
        if self.kh2_battle_jack().is_none() {
            return total;
        }
        let abilities = self.kh2_abilities();
        for (ability, effect) in [(Ability::LuckyLucky, 0x2041), (Ability::Jackpot, 0x2040)] {
            let Some(value) = (0..1024u32)
                .map_while(|item| table.record(item).ok())
                .find(|record| record.special_effect() == effect)
                .map(|record| record.effect_parameter())
            else {
                continue;
            };
            for _ in 0..abilities.value(ability) {
                let delta = equipment_reward_delta(effect, value);
                total.money = total.money.wrapping_add(delta.money);
                total.item = total.item.wrapping_add(delta.item);
                total.experience = total.experience.wrapping_add(delta.experience);
            }
        }
        total
    }

    /// Item Boost: Jack in KH2 combat and the percentage his healing items
    /// restore, when he has the ability.
    pub(super) fn kh2_item_boost(&self) -> Option<(ActorId, u32)> {
        let jack = self.kh2_battle_jack()?;
        let support = self.kh2_combo.as_ref()?.support?;
        let percent = self.kh2_abilities().item_heal_percent(&support);
        (percent != 100).then_some((jack, percent))
    }

    /// Experience Boost and No Experience: the experience a defeated enemy
    /// gives with Jack's HP as it stands.
    pub(super) fn kh2_experience(&self, experience: u32) -> u32 {
        let Some(jack) = self.kh2_battle_jack() else {
            return experience;
        };
        let (Some(support), Some(character)) = (
            self.kh2_combo.as_ref().and_then(|data| data.support),
            self.battle.character(jack),
        ) else {
            return experience;
        };
        self.kh2_abilities()
            .experience(&support, experience, character.hp, character.hp_max)
    }

    /// The air moves and values at Jack's growth levels.
    pub(super) fn kh2_air(&self) -> Option<kh2_combo::Air> {
        self.kh2_combo.as_ref()?.air_for(&self.kh2_abilities())
    }

    fn kh2_state(&self, id: ActorId) -> State {
        self.battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.kh2_combo.clone())
            .unwrap_or_default()
    }

    fn kh2_set_state(&mut self, id: ActorId, state: State) {
        if let Some(plugin) = self.battle.plugins.get_mut(&id) {
            plugin.kh2_combo = Some(state);
        }
    }

    /// The sounds battle motion `motion` of `id` plays at `tick`: each
    /// starts where `id` stands, held in its voice slots.
    pub(super) fn kh2_cues(&mut self, id: ActorId, state: &mut State, motion: u8, tick: u16) {
        let Some(data) = self.kh2_combo.clone() else {
            return;
        };
        let Some(cues) = data.cues.get(&motion) else {
            return;
        };
        let at = self.kh2_voice_place(id);
        for cue in cues.iter().filter(|cue| cue.tick == tick) {
            self.kh2_sound_held(state, cue.sound, at, Some(u32::from(id.index)));
        }
    }

    /// Starts sound clip `clip`, from the equipped Keyblade's own bank
    /// where it names the weapon's.
    pub(super) fn kh2_sound(&mut self, state: &mut State, clip: u32, at: Option<[f32; 3]>) {
        self.kh2_sound_held(state, clip, at, None);
    }

    /// [`Self::kh2_sound`], held in `owner`'s voice slots.
    fn kh2_sound_held(
        &mut self,
        state: &mut State,
        clip: u32,
        at: Option<[f32; 3]>,
        owner: Option<u32>,
    ) {
        let clip = self.kh2_combo.as_ref().map_or(clip, |data| {
            data.keyblade_clip(self.kh2_keyblade_item(), clip)
        });
        let random = state.sound.pitch(self.tick);
        let gain = at.map(|at| self.kh2_sound_gain(at));
        if self.audio.kh2_sounds.len() < SOUNDS_PER_RUN {
            self.audio.kh2_sounds.push(super::audio::Kh2Sound {
                clip,
                random,
                gain,
                owner,
            });
        }
    }

    /// The left and right gains of a clip at `at` (script units), placed as
    /// the game places its own sounds; flat without a listener.
    fn kh2_sound_gain(&self, at: [f32; 3]) -> [f32; 2] {
        let source = at.map(|v| v * crate::combat::kh2_casters::SCALE);
        match self.position_sound_volume(source, 0) {
            Ok(Some(volume)) => [volume.left, volume.right].map(|lane| f32::from(lane) / 16383.0),
            _ => [1.0; 2],
        }
    }

    /// Where `id`'s motion sounds are placed (script units): its place.
    fn kh2_voice_place(&self, id: ActorId) -> Option<[f32; 3]> {
        let place = match self.battle.character(id) {
            Some(character) => character.position,
            None => self.actors.get(id)?.local_position().as_array(),
        };
        Some(place.map(|v| v / crate::combat::kh2_casters::SCALE))
    }

    /// Before `id`'s motion sounds this Run: whether a clip started since
    /// the last Run (its held sounds then fade out).
    pub(super) fn kh2_voices_begin(&mut self, id: ActorId) -> bool {
        let Some(switches) = self.actors.get(id).map(|actor| actor.anim.switches()) else {
            return false;
        };
        let owner = u32::from(id.index);
        self.audio.kh2_clip_starts.0.insert(owner, switches) != Some(switches)
    }

    /// After `id`'s motion sounds this Run: its held sounds follow it, and
    /// fall silent while it is stopped.
    pub(super) fn kh2_voices_end(&mut self, id: ActorId, restarted: bool) {
        let Some(at) = self.kh2_voice_place(id) else {
            return;
        };
        let stopped = self
            .actors
            .get(id)
            .is_some_and(|actor| actor.halt_mask != 0);
        let gain = self.kh2_sound_gain(at);
        self.audio.kh2_voices.push(super::audio::Kh2Voices {
            owner: u32::from(id.index),
            restarted,
            gain,
            stopped,
        });
    }

    /// The enemy the KH2 rules aim at: Jack's own target, else the nearest
    /// living enemy, those in front of him first (KH2's auto-target).
    pub(super) fn kh2_target(&self, id: ActorId) -> Option<ActorId> {
        let me = self.battle.character(id)?;
        let alive = |actor: ActorId| {
            self.battle
                .character(actor)
                .is_some_and(|other| other.team != me.team && other.hp > 0)
        };
        if let Some(target) = me.target.filter(|target| alive(*target)) {
            return Some(target);
        }
        let facing = [me.yaw.sin(), me.yaw.cos()];
        self.battle
            .characters
            .iter()
            .filter(|other| other.actor != id && alive(other.actor))
            .map(|other| {
                let to = [
                    other.position[0] - me.position[0],
                    other.position[2] - me.position[2],
                ];
                let distance = (to[0] * to[0] + to[1] * to[1]).sqrt();
                let ahead = to[0] * facing[0] + to[1] * facing[1] >= 0.0;
                (!ahead, distance, other.actor)
            })
            .min_by(|a, b| {
                (a.0, a.1)
                    .partial_cmp(&(b.0, b.1))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(_, _, actor)| actor)
    }

    /// Enemies as the attack table sees them: distance on the ground and the
    /// cosine against the aim (at the target, else straight ahead).
    fn kh2_seen(&self, id: ActorId) -> Vec<Seen> {
        let target = self.kh2_target(id);
        let Some(me) = self.battle.character(id) else {
            return Vec::new();
        };
        let flat = |to: [f32; 3]| [to[0] - me.position[0], to[2] - me.position[2]];
        let length = |v: [f32; 2]| (v[0] * v[0] + v[1] * v[1]).sqrt();
        let aim = target
            .and_then(|target| self.battle.character(target))
            .map(|target| flat(target.position))
            .filter(|v| length(*v) > 1e-3)
            .unwrap_or([me.yaw.sin(), me.yaw.cos()]);
        let aim_length = length(aim).max(1e-6);
        self.battle
            .characters
            .iter()
            .filter(|other| other.actor != id && other.team != me.team && other.hp > 0)
            .map(|other| {
                let to = flat(other.position);
                let distance = length(to);
                let cos = if distance > 1e-3 {
                    (to[0] * aim[0] + to[1] * aim[1]) / (distance * aim_length)
                } else {
                    1.0
                };
                // Measured to the enemy's middle.
                Seen {
                    distance,
                    cos,
                    dy: other.position[1] - self.kh2_middle(other.actor) - me.position[1],
                    is_target: target == Some(other.actor),
                }
            })
            .collect()
    }

    /// Half `id`'s height: its middle above its feet.
    pub(super) fn kh2_middle(&self, id: ActorId) -> f32 {
        self.actors
            .get(id)
            .and_then(|actor| actor.camera_walk)
            .map_or(0.0, |walk| walk.height.abs() / 2.0)
    }

    /// Jack's KH2 buttons this frame: confirm attacks; back jumps, and in the
    /// air dodges; Square guards when standing, rolls when moving and glides
    /// in the air.
    pub(crate) fn kh2_combo_buttons(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        raw: Ps2PadState,
        movement: Option<[f32; 3]>,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        if !raw.connected {
            return Ok(());
        }
        let stick = movement.map_or([0.0; 2], |m| [m[0], m[2]]);
        let jump = pad::cancel_button();
        // An ailment that stops attacks (curse among them) stops the attacks
        // and the growth moves too; one that stops guarding stops the guard.
        let ailment = self.battle.character(id).map_or(0, |c| c.ailment);
        let can_act = crate::combat::action::ailment_can_attack(ailment);
        let can_guard = crate::combat::action::ailment_can_guard(ailment);
        self.kh2_air_input(
            id,
            stick,
            can_act && raw.held & jump != 0,
            can_act && raw.held & pad::SQUARE != 0,
        );
        let mut held = self.kh2_state(id);
        held.square_held = can_act && raw.held & pad::SQUARE != 0;
        self.kh2_set_state(id, held);
        // A cast holds Jack until its cancel window; its own windows let the
        // attack and Square presses in throughout.
        self.kh2_cast_clock(id);
        let attack = can_act && raw.pressed & pad::confirm_button() != 0;
        let square = raw.pressed & pad::SQUARE != 0;
        let casting = self.kh2_cast_live(id);
        if attack && casting {
            self.kh2_combo_press(assets, id, random)?;
        }
        // Square in a running swing's or cast's window tries the ability
        // attacks first.
        let mut square_taken = false;
        if square && can_act && self.kh2_command_running(id) {
            square_taken = self.kh2_ability_attack_press(assets, id, random)?;
        }
        if self.kh2_cast_holding(id) {
            return Ok(());
        }
        if can_act
            && raw.pressed & jump != 0
            && !self.kh2_aerial_recovery(assets, id, stick, random)?
        {
            self.kh2_jump_press(assets, id, stick, random)?;
        }
        if attack && !casting {
            self.kh2_combo_press(assets, id, random)?;
        }
        if square_taken {
            return Ok(());
        }
        if can_act && square && self.kh2_retaliate(assets, id, random)? {
            return Ok(());
        }
        let swinging = self.kh2_combo_running(id)
            && self
                .battle
                .character(id)
                .is_some_and(|character| character.action.kind == 4);
        if square && !swinging {
            let moving = movement.is_some_and(|m| m[0] * m[0] + m[2] * m[2] > 1e-6);
            if self.kh2_in_air(id) {
                if can_act {
                    self.kh2_glide_press(assets, id, random)?;
                }
            } else if (moving && can_act) || (!moving && can_guard) {
                self.kh2_combo_defend(assets, id, movement, random)?;
            }
        }
        if stick[0] * stick[0] + stick[1] * stick[1] > 0.01 {
            self.kh2_walk_out(assets, id, random)?;
        }
        Ok(())
    }

    /// The stick past a roll's, guard's, block's or landing's cancel tick
    /// ends it, so Jack walks off instead of waiting out the motion.
    fn kh2_walk_out(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let Some(data) = self.kh2_combo.clone() else {
            return Ok(());
        };
        let state = self.kh2_state(id);
        if state.flight.is_some() || state.block_pending {
            return Ok(());
        }
        let Some(current) = data.move_for(state.defend) else {
            return Ok(());
        };
        if state.defend_tick < current.cancel {
            return Ok(());
        }
        let _ = self.dispatch_battle_action(assets, id, random, |character, catalog, _| {
            let parameters = character.action_parameters();
            character.action.kh2_end_move(parameters, catalog)
        });
        Ok(())
    }

    /// Jack's attack press. A press the rules drop does nothing. Inside a
    /// swing's or a cast's window it needs a strike since that command
    /// began, or Combo Master.
    pub(crate) fn kh2_combo_press(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let Some(data) = self.kh2_combo.clone() else {
            return Ok(());
        };
        let attacking = self
            .battle
            .character(id)
            .is_some_and(|character| character.action.kind == 4);
        let state = self.kh2_state(id);
        let abilities = self.kh2_abilities();
        // Counterguard: the attack press during a block.
        if state.defend == BLOCK
            && let Some(row) = kh2_combo::special(&data, COUNTERGUARD)
            && kh2_combo::row_allowed(
                &data.motions[row],
                &kh2_combo::Standing {
                    count: 0,
                    chains: 0,
                    in_chain: false,
                    limit: u8::MAX,
                    endless: false,
                },
                false,
                &abilities,
            )
        {
            return self.kh2_start_row(
                assets,
                id,
                &data,
                row,
                Steps::default().after(Grant::Free),
                true,
                random,
            );
        }
        let allow = state.hit || abilities.combo_master();
        let Some(gate) = self.kh2_command_grant(id, &data, &state, allow) else {
            return Ok(());
        };
        let steps = gate.steps.after(gate.grant);
        let airborne = self.kh2_in_air(id);
        let standing = self.kh2_standing(gate.in_chain, steps, airborne);
        let playing = if attacking { state.motion } else { None };
        let Some(next) = kh2_combo::choose(
            &data,
            playing,
            &standing,
            &self.kh2_seen(id),
            airborne,
            &abilities,
        ) else {
            return Ok(());
        };
        // A swing chains into the next by the attack's own chain.
        let cut_in = gate.cut_in && !attacking;
        self.kh2_start_row(assets, id, &data, next, steps, cut_in, random)
    }

    /// Starts row `next` of the attack table at `steps` of the string. A
    /// row with a jump launches it, from the ground as well, and launched
    /// from the ground the string starts over.
    #[allow(clippy::too_many_arguments)]
    fn kh2_start_row(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        data: &Data,
        next: usize,
        steps: Steps,
        cancel: bool,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let row = &data.motions[next];
        let (attack, slot) = (row.attack, row.slot);
        let previous = self.kh2_state(id);
        if previous.open_hit.is_some() {
            self.kh2_close_hit(id)?;
        }
        if previous.turning {
            self.battle_stop_rotation(id)?;
        }
        let steps = if row.air.is_some() && !self.kh2_in_air(id) {
            Steps::default().after(Grant::Free)
        } else {
            steps
        };
        let state = State {
            motion: Some(next as u8),
            count: steps.count,
            chains: steps.chains,
            flight: previous.flight.clone(),
            ..State::default()
        };
        // Set first: the motion request this dispatch makes reads it.
        self.kh2_set_state(id, state);
        let started = self.dispatch_battle_action(assets, id, random, |character, catalog, _| {
            let parameters = character.action_parameters();
            character
                .action
                .kh2_start_attack(attack, slot, cancel, parameters, catalog)
        });
        if started.is_err() {
            self.kh2_set_state(id, previous);
        } else if row.air.is_some() {
            if !self.kh2_in_air(id) {
                self.kh2_air_takeoff(assets, id)?;
            }
            self.kh2_air_attack_launch(id, row);
        }
        Ok(())
    }

    /// Retaliating Slash: Square while Jack is blown away through the air,
    /// once the blow has carried him a while. Returns whether it started.
    fn kh2_retaliate(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        let Some(data) = self.kh2_combo.clone() else {
            return Ok(false);
        };
        if self.kh2_abilities().value(Ability::RetaliatingSlash) == 0 {
            return Ok(false);
        }
        let Some(row) = kh2_combo::special(&data, RETALIATE) else {
            return Ok(false);
        };
        let blown = self.battle.character(id).is_some_and(|character| {
            character.action.kind == 16 && character.action.damage_chain_time <= RETALIATE_AFTER
        }) && self
            .actors
            .get(id)
            .and_then(|actor| actor.fall.as_ref())
            .is_some_and(|fall| (2..=6).contains(&fall.section));
        if !blown {
            return Ok(false);
        }
        self.kh2_air_takeoff(assets, id)?;
        self.kh2_start_row(
            assets,
            id,
            &data,
            row,
            Steps::default().after(Grant::Free),
            true,
            random,
        )?;
        Ok(true)
    }

    /// The area effect around Jack as an area hit opens: the battle's own
    /// shockwave, sized to the hit.
    fn kh2_area_effect(&mut self, assets: &mut dyn EventAssets, id: ActorId, reach: f32) {
        let Some(actor) = self.actors.get(id) else {
            return;
        };
        let position = actor.local_position().as_array();
        let posture = actor.local_posture();
        let scale = (reach / SHOCKWAVE_RADIUS).max(0.1);
        let _ = self.battle_play_character_effect_with_scripts(
            assets,
            None,
            [4237, 1, 1, 1],
            position,
            posture,
            Some([scale; 3]),
            0,
        );
    }

    /// Square inside a swing's or cast's combo, cancel or finisher-chain
    /// window: Finishing Leap, Upper Slash or Horizontal Slash, the first
    /// whose row allows it at the steps before the press. A row that is not
    /// a finisher also needs a string that has not finished. Only a strike
    /// since the last command lets it through the gate. Returns whether it
    /// started.
    fn kh2_ability_attack_press(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        let Some(data) = self.kh2_combo.clone() else {
            return Ok(false);
        };
        let state = self.kh2_state(id);
        let Some(windows) = self
            .kh2_command_windows(id, &data, &state)
            .filter(|windows| windows.in_chain || windows.in_combo)
        else {
            return Ok(false);
        };
        let airborne = self.kh2_in_air(id);
        let abilities = self.kh2_abilities();
        let standing = self.kh2_standing(windows.in_chain, windows.steps, airborne);
        let Some(row) = SQUARE_ATTACKS
            .into_iter()
            .filter_map(|special| kh2_combo::special(&data, special))
            .find(|&row| {
                let motion = &data.motions[row];
                kh2_combo::row_allowed(motion, &standing, airborne, &abilities)
                    && (motion.finisher || !standing.finishes(0))
            })
        else {
            return Ok(false);
        };
        let Some(gate) = self.kh2_command_grant(id, &data, &state, state.hit) else {
            return Ok(false);
        };
        let attacking = self
            .battle
            .character(id)
            .is_some_and(|character| character.action.kind == 4);
        // A swing chains into the next by the attack's own chain.
        let cut_in = gate.cut_in && !attacking;
        let steps = gate.steps.after(gate.grant);
        self.kh2_start_row(assets, id, &data, row, steps, cut_in, random)?;
        Ok(true)
    }

    /// Jack's Square press: a roll toward the stick when moving, else a guard.
    /// Not during a swing; a roll, guard or block lets one in from its cancel
    /// tick.
    fn kh2_combo_defend(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        movement: Option<[f32; 3]>,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let Some(data) = self.kh2_combo.clone() else {
            return Ok(());
        };
        let Some(defense) = data.defense else {
            return Ok(());
        };
        let Some(character) = self.battle.character(id) else {
            return Ok(());
        };
        if character.action.kind == 4 {
            return Ok(());
        }
        let state = self.kh2_state(id);
        let cancel = match data.move_for(state.defend) {
            Some(current) if state.defend_tick < current.cancel => return Ok(()),
            Some(_) => true,
            None => false,
        };
        let direction = movement.filter(|m| m[0] * m[0] + m[2] * m[2] > 1e-6);
        let abilities = self.kh2_abilities();
        // Without Dodge Roll, a moving Square is Quick Run.
        if let Some(m) = direction
            && abilities.value(Ability::DodgeRoll) == 0
            && abilities.value(Ability::QuickRun) > 0
        {
            let l = (m[0] * m[0] + m[2] * m[2]).sqrt();
            self.kh2_quick_run(assets, id, [m[0] / l, m[2] / l], random)?;
            return Ok(());
        }
        let (defend, chosen, invincible) = match direction {
            Some(_) if abilities.value(Ability::DodgeRoll) > 0 => {
                (ROLL, defense.roll, data.roll_invincible_for(&abilities))
            }
            None if abilities.value(Ability::Guard) > 0 => (GUARD, defense.guard, 0),
            _ => return Ok(()),
        };
        let started = self.dispatch_battle_action(assets, id, random, |character, catalog, _| {
            let parameters = character.action_parameters();
            let effects =
                character
                    .action
                    .kh2_start_move(chosen.motion, cancel, parameters, catalog)?;
            if invincible > 0 {
                character.action.post_get_up_window = f32::from(invincible);
            }
            Ok(effects)
        });
        if started.is_err() {
            return Ok(());
        }
        // The roll snaps to the stick's direction.
        if let Some(m) = direction {
            self.kh2_face(id, m[0].atan2(m[2]))?;
        }
        self.kh2_set_state(
            id,
            State {
                defend,
                ..State::default()
            },
        );
        Ok(())
    }

    /// A hit `victim` guarded: Jack's KH2 guard turns it into a block, facing
    /// the attacker and briefly invincible.
    pub(crate) fn kh2_combo_blocked(
        &mut self,
        assets: &mut dyn EventAssets,
        victim: ActorId,
        attacker: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        if !self.kh2_combo_guarding(victim) {
            return Ok(());
        }
        let mut state = self.kh2_state(victim);
        state.block_pending = true;
        self.kh2_set_state(victim, state);
        self.kh2_start_block(assets, victim, Some(attacker), random)
    }

    /// Starts the block motion for a pending block. When it cannot start yet
    /// the guard keeps blocking and a later frame tries again.
    fn kh2_start_block(
        &mut self,
        assets: &mut dyn EventAssets,
        victim: ActorId,
        attacker: Option<ActorId>,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let Some(defense) = self.kh2_combo.as_ref().and_then(|data| data.defense) else {
            return Ok(());
        };
        let block = defense.success;
        let invincible = f32::from(defense.success_invincible);
        let started =
            self.dispatch_battle_action(assets, victim, random, |character, catalog, _| {
                let parameters = character.action_parameters();
                let effects =
                    character
                        .action
                        .kh2_start_move(block.motion, true, parameters, catalog)?;
                character.action.post_get_up_window = invincible;
                Ok(effects)
            });
        if started.is_err() {
            return Ok(());
        }
        if let Some(attacker) = attacker.filter(|a| self.battle.character(*a).is_some()) {
            self.battle_rotate_to(victim, attacker, 0.0)?;
        }
        self.kh2_set_state(
            victim,
            State {
                defend: BLOCK,
                ..State::default()
            },
        );
        Ok(())
    }

    /// Whether Jack's KH2 guard is blocking now.
    pub(crate) fn kh2_combo_guarding(&self, id: ActorId) -> bool {
        self.kh2_combo_owner(id)
            && self
                .battle
                .plugins
                .get(&id)
                .and_then(|plugin| plugin.kh2_combo.as_ref())
                .is_some_and(|state| state.defend == GUARD)
            && self
                .battle
                .character(id)
                .is_some_and(|character| character.action.guard_latch != 0)
    }

    /// Whether a roll, guard or block motion runs: its clip's own script
    /// (Jack's guard, back step or Volty charge) stays off.
    pub(crate) fn kh2_combo_quiet_motion(&self, id: ActorId, motion: u8, kind: u8) -> bool {
        let Some(data) = self.kh2_combo.as_ref() else {
            return false;
        };
        let defense = data
            .defense
            .is_some_and(|d| [d.roll.motion, d.guard.motion, d.success.motion].contains(&motion));
        let air = data.air.is_some_and(|a| {
            [a.jump, a.fall, a.land, a.dodge, a.glide, a.hover]
                .iter()
                .chain(a.high_jump.as_ref())
                .chain(a.recover.as_ref().map(|recover| &recover.motion))
                .chain(
                    a.quick_run
                        .iter()
                        .flat_map(|moves| [&moves.run, &moves.end]),
                )
                .any(|m| m.motion == motion)
        });
        kind == 6
            && (defense || air || self.kh2_cast_motion_slot(motion))
            && self.kh2_combo_owner(id)
    }

    /// The blend into a KH2 air move: 8 frames into the fall, 16 into Glide
    /// or the hover, without carrying the previous motion's root velocity.
    pub(crate) fn kh2_combo_move_blend(&self, id: ActorId, motion: u8) -> Option<f32> {
        let data = self.kh2_combo.as_ref()?;
        let air = data.air?;
        if !self.kh2_combo_owner(id) {
            return None;
        }
        if self.kh2_combo_move_start(id, motion) > 0.0 {
            // A loop goes on without a blend.
            return Some(0.0);
        }
        // Dodge Roll and Quick Run cut straight to their motions.
        let roll = data
            .defense
            .is_some_and(|defense| defense.roll.motion == motion);
        let run = air
            .quick_run
            .is_some_and(|moves| moves.run.motion == motion || moves.end.motion == motion);
        if roll || run {
            return Some(0.0);
        }
        let dropped = self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.kh2_combo.as_ref())
            .and_then(|state| state.flight.as_ref())
            .is_some_and(|flight| flight.dropped);
        if motion == air.fall.motion && dropped {
            Some(-16.0)
        } else if motion == air.fall.motion {
            Some(-8.0)
        } else if motion == air.glide.motion || motion == air.hover.motion {
            Some(-16.0)
        } else {
            None
        }
    }

    /// The tick a KH2 air motion starts from: its return frame when it
    /// loops, else its start.
    pub(crate) fn kh2_combo_move_start(&self, id: ActorId, motion: u8) -> f32 {
        let Some(air) = self.kh2_combo.as_ref().and_then(|data| data.air) else {
            return 0.0;
        };
        let lap = self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.kh2_combo.as_ref())
            .is_some_and(|state| state.lap);
        if !lap || !self.kh2_combo_owner(id) {
            return 0.0;
        }
        [air.fall, air.glide, air.hover]
            .into_iter()
            .find(|m| m.motion == motion)
            .map_or(0.0, |m| f32::from(m.lap))
    }

    /// The motion whose attack data a KH2 motion hits with: air attacks sit
    /// in attack slots that carry none, so they hit with the first swing's.
    pub(crate) fn kh2_combo_attack_motion(&self, id: ActorId, motion: u8) -> u8 {
        let Some(row) = self
            .kh2_combo
            .as_ref()
            .and_then(|data| data.motions.iter().find(|m| m.slot == motion))
        else {
            return motion;
        };
        if !self.kh2_combo_owner(id) {
            motion
        } else if row.air_row {
            attack_motion(0)
        } else {
            attack_motion(row.attack)
        }
    }

    /// Whether a KH2 combo motion is running on `id`: its clip script still
    /// plays the trail, sounds and voice, but the combo owns hits and chains.
    pub(crate) fn kh2_combo_running(&self, id: ActorId) -> bool {
        // A weapon changed in the battle camp leaves no KH2 motion behind.
        self.kh2_combo_owner(id)
            && self
                .battle
                .plugins
                .get(&id)
                .and_then(|plugin| plugin.kh2_combo.as_ref())
                .is_some_and(|state| state.motion.is_some())
    }

    /// A KH2 motion ends in Sora's own stance, so its hand-over to idle
    /// blends instead of cutting.
    pub(crate) fn kh2_combo_idle_blend(&self, id: ActorId, kind: u8, blend: f32) -> f32 {
        let defending = self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.kh2_combo.as_ref())
            .is_some_and(|state| state.defend != 0);
        if kind == 1 && blend == 0.0 && (self.kh2_combo_running(id) || defending) {
            IDLE_BLEND
        } else {
            blend
        }
    }

    /// One battle frame for Jack: advance the motion clock, open or close the
    /// hit window, and turn toward the target inside turn windows; his
    /// motion sounds follow him.
    pub(crate) fn kh2_combo_tick(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let restarted = self.kh2_voices_begin(id);
        let result = self.kh2_combo_step(assets, id, random);
        self.kh2_voices_end(id, restarted);
        result
    }

    fn kh2_combo_step(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        self.kh2_select_keyblade();
        let Some(data) = self.kh2_combo.clone() else {
            return Ok(());
        };
        let mut state = self.kh2_state(id);
        if state.flight.is_some() {
            state = self.kh2_air_tick(assets, id, &data, random, state)?;
        }
        if state.run.is_some() {
            state = self.kh2_quick_run_tick(assets, id, &data, random, state)?;
        }
        if state.defend != 0 {
            return self.kh2_defense_tick(assets, id, &data, random, state);
        }
        let Some(index) = state.motion else {
            return Ok(());
        };
        let attacking = self
            .battle
            .character(id)
            .is_some_and(|character| character.action.kind == 4);
        let motion = &data.motions[usize::from(index)];
        // The motion's triggers count its clip's own time, which waits out
        // the blend-in.
        let clip_time = self.kh2_clip_time(id, motion.slot);
        if let Some(time) = clip_time {
            state.tick = time;
        }
        // In the air the fall motion follows the attack at once.
        let tail = if state.flight.is_some() { 0 } else { 8 };
        if !attacking || state.tick >= motion.length.saturating_add(tail) {
            if state.open_hit.is_some() {
                self.kh2_close_hit(id)?;
            }
            if state.turning {
                self.battle_stop_rotation(id)?;
            }
            self.kh2_set_state(id, state.cleared());
            return Ok(());
        }
        let tick = state.tick;
        self.kh2_cues(id, &mut state, motion.slot, tick);
        let open = kh2_combo::open_hit(motion, state.tick).map(|hit| hit as u8);
        // A repeating hit closes and opens again every interval, so the same
        // enemies are hit again.
        let repeat = open
            .and_then(|hit| motion.hits.get(usize::from(hit)))
            .is_some_and(|hit| {
                hit.interval > 0
                    && state.tick > hit.start
                    && (state.tick - hit.start) % hit.interval == 0
            });
        if repeat && open == state.open_hit {
            self.kh2_close_hit(id)?;
            state.tests.clear();
            self.kh2_open_hit(assets, id)?;
        }
        if open != state.open_hit {
            if state.open_hit.is_some() {
                self.kh2_close_hit(id)?;
                state.tests.clear();
            }
            if let Some(hit) = open {
                self.kh2_open_hit(assets, id)?;
                // The battle's shockwave stands in only for a motion whose
                // own KH2 effects are not there to play.
                let own_effects = crate::combat::kh2_casters::of(&data).is_some_and(|casters| {
                    casters.effects.is_some() && casters.any(usize::from(index))
                });
                if let Some(hit) = motion.hits.get(usize::from(hit)).filter(|hit| hit.area)
                    && !own_effects
                {
                    self.kh2_area_effect(assets, id, hit.reach);
                }
            }
            state.open_hit = open;
        }
        let target = self.kh2_target(id);
        match (kh2_combo::turn_at(motion, state.tick), target) {
            (Some(turn), Some(target)) if self.battle.character(target).is_some() => {
                if !state.turning {
                    self.battle_rotate_to(id, target, 0.0)?;
                    state.turning = true;
                }
                if let Some(actor) = self.actors.get_mut(id) {
                    let default = actor.default_rotation_speed;
                    actor.rotate.set_speed_limit(turn.rate, 0.0, default);
                }
            }
            _ if state.turning => {
                self.battle_stop_rotation(id)?;
                state.turning = false;
            }
            _ => {}
        }
        // A held stretch on the ground lifts Jack off the floor: the motion's
        // own travel moves him until it lets go.
        if state.flight.is_none()
            && kh2_combo::holding(motion, state.tick)
            && let Some(y) = self.actors.get(id).map(|actor| actor.local_position().y)
        {
            state.flight = Some(Flight::carried(y));
            self.kh2_set_state(id, state.clone());
            self.battle_kh2_air_ground(assets, id, true)?;
        }
        if clip_time.is_none() {
            state.tick = state.tick.saturating_add(1);
        }
        self.kh2_set_state(id, state);
        Ok(())
    }

    /// The time of Jack's clip for battle motion `motion` in ticks, held at
    /// its start through the blend-in; `None` while another clip plays.
    pub(super) fn kh2_clip_time(&self, id: ActorId, motion: u8) -> Option<u16> {
        let actor = self.actors.get(id)?;
        let running = actor.anim.running()?;
        (running.index & 0x00ff_ffff == u32::from(motion))
            .then(|| actor.anim.counter().max(0.0) as u16)
    }

    /// A roll, guard or block frame: the guard blocks inside its window, and
    /// the state clears when the motion ends or something else interrupts it.
    fn kh2_defense_tick(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        data: &Data,
        random: &mut EngineRandom,
        mut state: State,
    ) -> io::Result<()> {
        if state.block_pending && state.defend == GUARD {
            if let Some(character) = self.battle.character_mut(id) {
                character.action.guard_latch = 2;
            }
            self.kh2_start_block(assets, id, None, random)?;
            state = self.kh2_state(id);
            if state.defend == BLOCK {
                return Ok(());
            }
        }
        let current = data.move_for(state.defend);
        let clip_time = current.and_then(|current| self.kh2_clip_time(id, current.motion));
        if let Some(time) = clip_time {
            state.defend_tick = time;
        }
        if let Some(current) = current {
            let tick = state.defend_tick;
            self.kh2_cues(id, &mut state, current.motion, tick);
        }
        // Dodge Roll's quick-run check: Square still held turns it into
        // Quick Run along the roll.
        if state.defend == ROLL
            && data
                .air
                .and_then(|air| air.quick_run)
                .and_then(|moves| moves.from_roll)
                == Some(state.defend_tick)
            && state.square_held
            && self.kh2_abilities().value(Ability::QuickRun) > 0
        {
            let yaw = self
                .actors
                .get(id)
                .map_or(0.0, |actor| actor.local_posture().yaw);
            self.kh2_set_state(id, state.clone());
            if self.kh2_quick_run(assets, id, [yaw.sin(), yaw.cos()], random)? {
                return Ok(());
            }
        }
        let moving = self
            .battle
            .character(id)
            .is_some_and(|character| character.action.kind == 6);
        if current.is_none_or(|c| !moving || state.defend_tick >= c.length + 8) {
            self.kh2_set_state(id, state.cleared());
            return Ok(());
        }
        if state.defend == GUARD
            && let Some((start, end)) = data.defense.map(|d| d.guard_window)
            && state.defend_tick >= start
            && state.defend_tick < end
            && let Some(character) = self.battle.character_mut(id)
        {
            character.action.guard_latch = 2;
        }
        if clip_time.is_none() {
            state.defend_tick = state.defend_tick.saturating_add(1);
        }
        self.kh2_set_state(id, state);
        Ok(())
    }

    /// The clip script's attack-window open, on the replaced attack's first
    /// parameter.
    fn kh2_open_hit(&mut self, assets: &mut dyn EventAssets, id: ActorId) -> io::Result<()> {
        self.battle_set_attack_parameter(id, 0)?;
        let attack = self.battle_current_attack(id)?;
        let mut radius = attack.reach;
        if attack.damage.flags & 4 != 0 {
            radius += self
                .battle
                .parameters
                .get(&id)
                .map_or(0.0, |parameters| parameters.weapon_reach);
            radius = radius.max(0.0);
        }
        let mut angle = attack.attack_angle;
        // An area hit reaches all round Jack; a blade hit reaches at least as
        // far as its own volume does.
        match self.kh2_open_hit_shape(id) {
            Some((reach, true)) => {
                radius = reach;
                angle = std::f32::consts::TAU;
            }
            Some((reach, false)) => radius = radius.max(reach),
            None => {}
        }
        self.battle_set_collision_size(assets, id, radius, angle)?;
        if let Some(field) = self
            .actors
            .get_mut(id)
            .filter(|field| field.collision_present)
        {
            field.floor.attribute = (field.floor.attribute & !0xffc0_0000)
                | ((u32::from(attack.collision_attribute) >> 2) << 22);
        }
        Ok(())
    }

    /// The hit window `id`'s attack has open.
    pub(super) fn kh2_open_window(&self, id: ActorId) -> Option<kh2_combo::Hit> {
        let data = self.kh2_combo.as_ref()?;
        let state = self.battle.plugins.get(&id)?.kh2_combo.as_ref()?;
        let motion = data.motions.get(usize::from(state.motion?))?;
        motion.hits.get(usize::from(state.open_hit?)).cloned()
    }

    /// The open hit window's reach, and whether it is an area hit.
    fn kh2_open_hit_shape(&self, id: ActorId) -> Option<(f32, bool)> {
        let data = self.kh2_combo.as_ref()?;
        let state = self.battle.plugins.get(&id)?.kh2_combo.as_ref()?;
        let motion = data.motions.get(usize::from(state.motion?))?;
        let index = kh2_combo::open_hit(motion, state.tick)?;
        let item = self.kh2_keyblade_item();
        motion
            .hits
            .get(index)
            .map(|hit| (data.keyblade_reach(item, hit), hit.area))
    }

    /// The open hit window's shapes placed on Jack's pose this Run, or `None`
    /// when no window with shapes is open.
    pub(super) fn kh2_strike_shapes(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<Option<Vec<kh2_combo::Placed>>> {
        if !self.kh2_combo_owner(id) {
            return Ok(None);
        }
        let Some(data) = self.kh2_combo.clone() else {
            return Ok(None);
        };
        let Some(hit) = self.kh2_open_window(id) else {
            return Ok(None);
        };
        let shapes = data.keyblade_hit_shapes(self.kh2_keyblade_item(), &hit);
        if shapes.is_empty() {
            return Ok(None);
        }
        let Some(actor) = self.actors.get(id).filter(|actor| actor.data_attached) else {
            return Ok(None);
        };
        let root = actor.hierarchy_root();
        let Some(graph) = self.attach_graph(assets, id)? else {
            return Ok(None);
        };
        self.attach_graphs[graph].posed_this_run = false;
        self.pose_attach_graph(graph, root)?;
        let weapon = self.kh2_weapon_attach(id).map(|attach| {
            let mut name = [0u8; crate::animation_driver::TRACK_NAME_BYTES];
            let text = format!("Weapon{attach:02}");
            name[..text.len()].copy_from_slice(text.as_bytes());
            name
        });
        let graph = &mut self.attach_graphs[graph];
        let mut node_matrix = |name: &[u8; crate::animation_driver::TRACK_NAME_BYTES]| {
            let index = graph.names.iter().position(|candidate| candidate == name)?;
            let skeleton = graph.skeleton.as_mut()?;
            (index < skeleton.nodes()).then(|| skeleton.render_world(index))
        };
        let column = |m: &crate::dynamics::Matrix, c: usize| [m[0][c], m[1][c], m[2][c]];
        let mut placed = Vec::with_capacity(shapes.len());
        for shape in shapes {
            let [x, y, z] = shape.offset;
            let centre = if !hit.area {
                // The blade runs from the grip along the weapon node's −Y;
                // the shape's offset runs along −x from the grip.
                let Some(m) = weapon.as_ref().and_then(&mut node_matrix) else {
                    continue;
                };
                let (ax, ay, az, p) = (column(&m, 0), column(&m, 1), column(&m, 2), column(&m, 3));
                std::array::from_fn(|i| p[i] + x * ay[i] - y * ax[i] + z * az[i])
            } else {
                let m = if shape.bone & 0x4000 != 0 {
                    root
                } else {
                    match crate::combat::kh2_casters::attach((shape.bone & 0x3fff) as i16) {
                        Some(crate::combat::kh2_casters::Attach::Node(name)) => {
                            let mut text = [0u8; crate::animation_driver::TRACK_NAME_BYTES];
                            text[..name.len()].copy_from_slice(name.as_bytes());
                            let Some(m) = node_matrix(&text) else {
                                continue;
                            };
                            m
                        }
                        Some(crate::combat::kh2_casters::Attach::Root) => root,
                        _ => continue,
                    }
                };
                let (ax, ay, az, p) = (column(&m, 0), column(&m, 1), column(&m, 2), column(&m, 3));
                let mut centre: [f32; 3] =
                    std::array::from_fn(|i| p[i] + x * ax[i] + y * ay[i] + z * az[i]);
                centre[1] -= shape.rise;
                centre
            };
            if centre.iter().all(|v| v.is_finite()) {
                placed.push(kh2_combo::Placed {
                    kind: shape.kind,
                    radius: shape.radius,
                    height: shape.height,
                    centre,
                });
            }
        }
        Ok(Some(placed))
    }

    /// The attach number of the weapon `id` holds (class × 10 + hand).
    fn kh2_weapon_attach(&self, id: ActorId) -> Option<u8> {
        let number = self.actors.get(id)?.number;
        let seed = self.session_seed.as_ref()?;
        let person = seed.state.people.get(number)?;
        let items = lycoris_formats::item_parameters::ItemParameters::parse(
            &seed.resources.item_parameters,
            1024,
        )
        .ok()?;
        for entry in person.inventory.entries().filter(|entry| entry.equipped()) {
            let item = items.record(u32::from(entry.item())).ok()?;
            if item.kind() == 1 {
                let bytes = item.bytes();
                let class = ((u16::from_le_bytes([bytes[0x18], bytes[0x19]]) >> 7) & 15) as u8;
                return Some(self.kh2_class_alias(class) * 10 + (bytes[0x1b] >> 6));
            }
        }
        None
    }

    /// The clip script's attack-window close: hits stop and every other
    /// character's re-hit lock against Jack drops, so the next window hits.
    fn kh2_close_hit(&mut self, id: ActorId) -> io::Result<()> {
        self.kh2_note_window(id);
        if let Some(field) = self
            .actors
            .get_mut(id)
            .filter(|field| field.collision_present)
        {
            field.floor.attribute &= !0xffc0_0000;
        }
        self.kh2_reflect_swing_over(id);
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
        Ok(())
    }

    /// The hit sound of `id`'s open KH2 window, when it has one.
    pub(crate) fn kh2_window_hit_sound(&self, id: ActorId) -> Option<u32> {
        let state = self.battle.plugins.get(&id)?.kh2_combo.as_ref()?;
        let motion = self
            .kh2_combo
            .as_ref()?
            .motions
            .get(usize::from(state.motion?))?;
        motion.hits.get(usize::from(state.open_hit?))?.sound
    }

    /// A hit landed on someone: the swing may now chain, and the open
    /// window's hit sound plays.
    pub(crate) fn kh2_combo_hit_landed(&mut self, id: ActorId) {
        let Some(mut state) = self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.kh2_combo.clone())
            .filter(|state| state.motion.is_some())
        else {
            return;
        };
        state.hit = true;
        if let Some(clip) = self.kh2_window_hit_sound(id) {
            // It sounds where the striker stands.
            let at = self
                .battle
                .character(id)
                .map(|c| c.position.map(|v| v / crate::combat::kh2_casters::SCALE));
            self.kh2_sound(&mut state, clip, at);
        }
        self.kh2_set_state(id, state);
    }

    /// The open window's power and reaction applied to Jack's attack.
    pub(crate) fn kh2_combo_adjust_attack(
        &self,
        id: ActorId,
        victim: ActorId,
        attack: &mut RuntimeAttack,
    ) {
        let Some(data) = self.kh2_combo.as_ref() else {
            return;
        };
        let Some(state) = self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.kh2_combo.as_ref())
        else {
            return;
        };
        let Some(hit) = state
            .motion
            .and_then(|index| data.motions.get(usize::from(index)))
            .zip(state.open_hit)
            .and_then(|(motion, hit)| motion.hits.get(usize::from(hit)))
        else {
            return;
        };
        let pulled = self.kh2_apply_hit(victim, attack, &hit);
        // A limit's hits give its user no Volty, as a Volty attack's don't.
        if state
            .motion
            .and_then(|index| data.motions.get(usize::from(index)))
            .is_some_and(|motion| motion.limit)
        {
            attack.runtime_set_flag = 1;
        }
        // Combo Boost (ground finishers) or Air Combo Boost (air finishers).
        let abilities = self.kh2_abilities();
        let boost = if hit.kind & 1 != 0 && abilities.combo_boost(false) > 0 {
            Some((abilities.combo_boost(false), abilities.ground_limit()))
        } else if hit.kind & 2 != 0 && abilities.combo_boost(true) > 0 {
            Some((abilities.combo_boost(true), abilities.air_limit()))
        } else {
            None
        };
        if let Some((percent, limit)) = boost {
            let hits = f32::from(state.count.min(limit));
            attack.damage.power *= 1.0 + f32::from(percent) * hits / 100.0;
        }
        if pulled {
            return;
        }
        // Guard Break breaks a guard.
        if state
            .motion
            .and_then(|index| data.motions.get(usize::from(index)))
            .is_some_and(|motion| motion.ability == Some(Ability::GuardBreak))
        {
            attack.damage.flags |= 2;
        }
    }
}

impl World {
    /// A KH2 hit's power, reaction and knock applied to the attack data it
    /// borrows. Answers whether it is a pulling hit (no knock follows).
    pub(crate) fn kh2_apply_hit(
        &self,
        victim: ActorId,
        attack: &mut RuntimeAttack,
        hit: &kh2_combo::Hit,
    ) -> bool {
        let Some(data) = self.kh2_combo.as_ref() else {
            return false;
        };
        attack.damage.power *= f32::from(hit.power) / 100.0;
        // The window's own once-per-opening rule replaces the borrowed row's
        // re-hit lock, which would also block the next window.
        attack.rehit_lock = 0.0;
        // KH2 has no evasion roll.
        attack.damage.sure_hit = true;
        // A victim a KH2 blow carries, or one thrown back, lying down or
        // getting up (action kinds 16, 17 and 14), stays open to hits: the
        // battle's own invincibility in those reactions gives way.
        let blown = self
            .battle
            .plugins
            .get(&victim)
            .and_then(|plugin| plugin.kh2_combo.as_ref())
            .and_then(|state| state.knock.as_ref())
            .is_some_and(|knock| knock.rise.is_some());
        let reacting = self
            .battle
            .character(victim)
            .is_some_and(|character| matches!(character.action.kind, 14 | 16 | 17));
        if blown || reacting {
            attack.damage.flags |= 0x40;
        }
        if hit.pull {
            attack.damage.power = 0.0;
            attack.damage.flags &= !1;
            attack.knockback = -PULL_KNOCKBACK;
            attack.launch_angle = 0.0;
            return true;
        }
        if hit.knocks_down() {
            attack.damage.flags |= 1;
        } else {
            attack.damage.flags &= !1;
        }
        // A launching hit throws the enemy up into the air.
        if hit.react == 4 {
            attack.damage.flags = (attack.damage.flags | 1) & !8;
            attack.launch_angle = LAUNCH_PITCH;
            attack.knockback = LAUNCH_KNOCKBACK;
        }
        // With the KH2 movement rules the battle's own shove gives way: a
        // blow launches at its own speeds (the rules then carry it), any
        // other hit moves the victim only by the rules.
        let grounded = self
            .battle
            .character(victim)
            .is_some_and(|victim| victim.collision.on_ground);
        if data.knock.is_some() {
            match (KnockRules::mode(hit.react), hit.blow, hit.slide) {
                (KnockMode::Blow, Some((up, out)), _) => {
                    attack.knockback = (up * up + out * out).sqrt();
                    attack.launch_angle = -up.atan2(out);
                    attack.blow = true;
                }
                // A flinch in the air keeps the battle's own air hit.
                (KnockMode::Flinch, ..) if !grounded => {}
                (KnockMode::Still, ..) | (KnockMode::Slide | KnockMode::Flinch, _, Some(_)) => {
                    attack.knockback = 0.0;
                    attack.launch_angle = 0.0;
                }
                _ => {}
            }
        }
        false
    }
}

impl World {
    /// A KH2 window's landed hit moves `victim` by the KH2 rules (see
    /// [`kh2_combo::knock_for`]). Guarded hits leave it be. Answers a blow's
    /// launch (speed, pitch, yaw) for [`Self::kh2_lift`] once the hit's own
    /// events have run.
    pub(crate) fn kh2_start_knock(
        &mut self,
        attacker: ActorId,
        victim: ActorId,
        outcome: &crate::combat::collision::HitOutcome,
        hit: Option<kh2_combo::Hit>,
    ) -> Option<[f32; 3]> {
        use crate::combat::collision::{HitDisposition, HitEvent};
        if outcome.disposition != HitDisposition::Hit || outcome.guarded {
            return None;
        }
        let rules = self.kh2_combo.as_ref().and_then(|data| data.knock)?;
        let hit = match hit {
            Some(hit) => hit,
            None => self.kh2_open_window(attacker)?,
        };
        let moves = outcome
            .events
            .iter()
            .any(|event| matches!(event, HitEvent::Inertia { victim: v, .. } if *v == victim));
        let held = outcome.events.iter().any(|event| {
            matches!(event, HitEvent::Knockback { victim: v, stop: true, .. } if *v == victim)
        });
        let (Some(from), Some(to)) = (
            self.battle.character(attacker).map(|c| c.position),
            self.battle.character(victim),
        ) else {
            return None;
        };
        let grounded = to.collision.on_ground;
        let to = to.position;
        let level = [to[0] - from[0], to[2] - from[2]];
        let length = (level[0] * level[0] + level[1] * level[1]).sqrt();
        let direction = if length > 0.0 {
            [level[0] / length, level[1] / length]
        } else {
            [0.0, 0.0]
        };
        let knock = kh2_combo::knock_for(&rules, &hit, direction, grounded, moves, held);
        let lift = knock
            .as_ref()
            .filter(|knock| knock.rise.is_some())
            .and(hit.blow)
            .map(|(up, out)| {
                [
                    (up * up + out * out).sqrt(),
                    -up.atan2(out),
                    direction[0].atan2(direction[1]),
                ]
            });
        if let Some(state) = self
            .battle
            .plugins
            .get_mut(&victim)
            .and_then(|plugin| plugin.kh2_combo.as_mut())
        {
            state.knock = knock;
        } else if let Some(knock) = knock
            && let Some(plugin) = self.battle.plugins.get_mut(&victim)
        {
            plugin.kh2_combo = Some(State {
                knock: Some(knock),
                ..State::default()
            });
        }
        lift
    }

    /// A blow lifts its victim itself: the launch is set and the fall
    /// started, whatever reaction the battle chose and its hit-back
    /// resistance.
    pub(crate) fn kh2_lift(
        &mut self,
        assets: &mut dyn EventAssets,
        victim: ActorId,
        [speed, pitch, yaw]: [f32; 3],
    ) -> io::Result<()> {
        if self
            .actors
            .get(victim)
            .is_none_or(|actor| actor.fall.is_none())
        {
            return Ok(());
        }
        self.battle_polar_inertia(victim, speed, pitch, yaw)?;
        self.apply_fall_control(
            assets,
            victim,
            crate::commands::actor_requests::FallControl::FallStartDefault,
        )?;
        Ok(())
    }

    /// `id`'s KH2 knock and the rules it moves by, taken out for one tick.
    pub(super) fn kh2_take_knock(&mut self, id: ActorId) -> Option<(Knock, KnockRules)> {
        let rules = self.kh2_combo.as_ref()?.knock?;
        let knock = self
            .battle
            .plugins
            .get_mut(&id)?
            .kh2_combo
            .as_mut()?
            .knock
            .take()?;
        Some((knock, rules))
    }

    /// Puts back what is left of `id`'s knock after a tick.
    pub(super) fn kh2_put_knock(&mut self, id: ActorId, knock: Option<Knock>) {
        if let Some(state) = self
            .battle
            .plugins
            .get_mut(&id)
            .and_then(|plugin| plugin.kh2_combo.as_mut())
        {
            state.knock = knock;
        }
    }
}

impl World {
    /// Keeps what a KH2 window's test against `victim` came to: the latest,
    /// unless a hit already landed.
    pub(crate) fn kh2_note_test(
        &mut self,
        attacker: ActorId,
        victim: ActorId,
        outcome: &crate::combat::collision::HitOutcome,
    ) {
        use crate::combat::collision::{HitDisposition, HitEvent};
        let Some(character) = self.battle.character(victim) else {
            return;
        };
        let action = &character.action;
        let result = match outcome.disposition {
            HitDisposition::Invincible => {
                let mut windows = Vec::new();
                if action
                    .rehit_locks
                    .iter()
                    .any(|lock| lock.attacker == attacker)
                {
                    windows.push("re-hit lock");
                }
                if action.grab.is_some() {
                    windows.push("grab");
                }
                if action.guard_counter_window > 0.0 {
                    windows.push("guard counter window");
                }
                if action.post_get_up_window > 0.0 {
                    windows.push("post get-up window");
                }
                if action.status_invincibility != 0 {
                    windows.push("status invincibility");
                }
                let blown = self
                    .battle
                    .plugins
                    .get(&victim)
                    .and_then(|plugin| plugin.kh2_combo.as_ref())
                    .and_then(|state| state.knock.as_ref())
                    .is_some_and(|knock| knock.rise.is_some());
                format!(
                    "invincible ({}; action kind {}, status bits {:#x}, KH2 blow {})",
                    windows.join(", "),
                    action.kind,
                    action.status_invincibility,
                    if blown { "on" } else { "off" },
                )
            }
            HitDisposition::Immune => "immune".to_owned(),
            HitDisposition::Miss => "missed".to_owned(),
            HitDisposition::Hit if outcome.guarded => "guarded".to_owned(),
            HitDisposition::Hit => "hit".to_owned(),
        };
        let stopped = outcome.events.iter().any(|event| {
            matches!(event, HitEvent::Knockback { victim: v, stop: true, .. } if *v == victim)
        });
        let text = format!(
            "{result}, reaction {:?}, knockback stop {}, distance {:.0}",
            outcome.reaction,
            if stopped { "yes" } else { "no" },
            self.kh2_flat_distance(attacker, victim),
        );
        let hit = outcome.disposition == HitDisposition::Hit && !outcome.guarded;
        let landed = outcome.disposition == HitDisposition::Hit;
        let Some(state) = self
            .battle
            .plugins
            .get_mut(&attacker)
            .and_then(|plugin| plugin.kh2_combo.as_mut())
        else {
            return;
        };
        match state.tests.iter_mut().find(|test| test.victim == victim) {
            Some(test) if !test.hit => {
                test.hit = hit;
                test.landed |= landed;
                test.text = text;
            }
            Some(_) => {}
            None => state.tests.push(kh2_combo::WindowTest {
                victim,
                hit,
                landed,
                text,
            }),
        }
    }

    /// Whether the open KH2 window has already landed on `victim`: a window
    /// strikes each victim once per opening.
    pub(crate) fn kh2_window_landed(&self, attacker: ActorId, victim: ActorId) -> bool {
        self.battle
            .plugins
            .get(&attacker)
            .and_then(|plugin| plugin.kh2_combo.as_ref())
            .is_some_and(|state| {
                state
                    .tests
                    .iter()
                    .any(|test| test.victim == victim && test.landed)
            })
    }

    /// The level distance between two characters.
    fn kh2_flat_distance(&self, a: ActorId, b: ActorId) -> f32 {
        match (self.battle.character(a), self.battle.character(b)) {
            (Some(a), Some(b)) => {
                let d = [b.position[0] - a.position[0], b.position[2] - a.position[2]];
                (d[0] * d[0] + d[1] * d[1]).sqrt()
            }
            _ => f32::NAN,
        }
    }

    /// The closing window's playtest line per enemy: what its tests came
    /// to, or that no shape touched it.
    fn kh2_note_window(&mut self, id: ActorId) {
        let Some(state) = self
            .battle
            .plugins
            .get_mut(&id)
            .and_then(|plugin| plugin.kh2_combo.as_mut())
        else {
            return;
        };
        let tests = std::mem::take(&mut state.tests);
        let (Some(index), Some(open)) = (state.motion, state.open_hit) else {
            return;
        };
        let Some((name, window)) = self.kh2_combo.as_ref().and_then(|data| {
            let motion = data.motions.get(usize::from(index))?;
            let hit = motion.hits.get(usize::from(open))?;
            Some((motion.name.clone(), (hit.start, hit.end)))
        }) else {
            return;
        };
        let Some(team) = self.battle.character(id).map(|character| character.team) else {
            return;
        };
        let enemies = self
            .battle
            .characters
            .iter()
            .filter(|other| other.actor != id && other.team != team && other.hp > 0)
            .map(|other| other.actor)
            .collect::<Vec<_>>();
        for victim in enemies {
            let text = match tests.iter().find(|test| test.victim == victim) {
                Some(test) => test.text.clone(),
                None => format!(
                    "not touched, distance {:.0}",
                    self.kh2_flat_distance(id, victim)
                ),
            };
            self.note(
                lycoris_core::Severity::Info,
                "session.kh2.hit_window",
                format!(
                    "{name} (row {index}) window {}-{} vs actor {}: {text}",
                    window.0, window.1, victim.index
                ),
                None,
            );
        }
    }
}

/// The battle's hit geometry with the attacker's own volumes replaced by its
/// KH2 hit shapes; every other source tests as before.
pub(super) struct Kh2Strike<'a> {
    pub geometry: &'a mut super::battle_geometry::BattleHitGeometry,
    pub attacker: ActorId,
    pub shapes: &'a [kh2_combo::Placed],
    /// Each victim struck and the centre of the shape that struck it.
    pub struck: Vec<(ActorId, [f32; 3])>,
}

impl crate::combat::collision::HitGeometry for Kh2Strike<'_> {
    fn overlaps(
        &mut self,
        source: ActorId,
        victim: ActorId,
        use_y: bool,
        attack_mask: u32,
        hurt_mask: u32,
    ) -> bool {
        if source != self.attacker {
            return self
                .geometry
                .overlaps(source, victim, use_y, attack_mask, hurt_mask);
        }
        match self.geometry.kh2_touch(victim, self.shapes) {
            Some(centre) => {
                self.struck.push((victim, centre));
                true
            }
            None => false,
        }
    }

    fn shortest_point(&mut self, victim: ActorId, centre: [f32; 3], hurt_mask: u32) -> [f32; 3] {
        let centre = self
            .struck
            .iter()
            .rev()
            .find(|(struck, _)| *struck == victim)
            .map_or(centre, |(_, centre)| *centre);
        self.geometry.shortest_point(victim, centre, hurt_mask)
    }
}

/// The bust-up slot on the screen's right.
const KH2_BUSTUP_RIGHT: u8 = 1;
