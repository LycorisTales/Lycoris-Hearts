use super::{World, WorldHost, clock, ground::AssetGround, pad};
use crate::{
    condition::{BaseResult, Comparator, pack_control},
    fall_control::ee,
    interpreter::{ConditionSlots, ScriptHost},
    movement::GroundQuery,
};

pub const SESSION_LEADER: u16 = 1;

pub const SESSION_PARTY: [u16; 5] = [SESSION_LEADER, 0, 0, 0, 0];

pub(super) fn condition_base_with_values(
    host: &mut WorldHost<'_>,
    base: u8,
    word0: u32,
    word1: u32,
    slots: &ConditionSlots<'_>,
    get: &mut dyn FnMut(i32) -> Option<u32>,
) -> Option<BaseResult> {
    let answer = match base {
        0x03 => pad_buttons(host.world, word0, word1, slots),
        0x04 => world_clock(host.world, word0, word1),
        0x05 => selection(host.world, word0, word1),
        0x06 => distance(host, word0, word1, slots),
        0x07 => character_parameter_with_slot(host, word0, word1, slots),
        0x08 => identity_with_slot(host, word0, slots),
        0x09 => facing_orientation_with_slot(host, word0, word1, slots),
        0x0a => script_running_or_resolvable(host, word0, word1, slots),
        0x0b => land_attribute_with_slot(host, word0, word1, slots, get),
        0x0c => map_number_with_slot(host, word0, word1, slots),
        0x0d => schedule_list_with_slot(host, word0, word1, slots),
        0x0e => character_present_with_slot(host, word0, slots),
        0x0f => finish_word(host.world, word0),
        0x10 => item_count_with_slot(host, word0, word1, slots),
        0x11 => line_of_sight(host, word0, word1, slots),
        0x12 => ground_height(host, word0, word1, slots),
        0x13 => battle_attack_count(host, word0, word1, slots),

        _ => None,
    };
    if answer.is_some() {
        host.world.stats.condition_bases_answered =
            host.world.stats.condition_bases_answered.saturating_add(1);
    }
    answer
}

/// Condition 0x19 compares the active parameter's hit/guard counters.
/// Early-outs leave control bit 7 clear, so inversion remains a predicate fold.
fn battle_attack_count(
    host: &mut WorldHost<'_>,
    word0: u32,
    word1: u32,
    slots: &ConditionSlots<'_>,
) -> Option<BaseResult> {
    let battle = slots.config_flag(220).or_else(|| {
        host.world
            .session_seed
            .as_ref()
            .map(|seed| seed.state.flags.get(220))
    })?;
    if !battle {
        return Some(BaseResult::returned(false));
    }
    let (number, variant) = resolve_with_slot(host, word0 & 0xffff, (word0 >> 16) & 0xff, slots)?;
    // Visits physical character slots and compares only the order instance's
    // low byte, with no live/attach/team filter.
    let Some(character) = host
        .world
        .battle
        .characters
        .iter()
        .filter(|character| {
            character.order.character == number && character.order.instance & 0xff == variant
        })
        .min_by_key(|character| character.actor.index)
    else {
        return Some(BaseResult::returned(false));
    };
    let count = match host.world.battle.plugins.get(&character.actor)?.ids[3] {
        // The base parameter's getters both return zero, including when
        // another kept parameter object holds nonzero counters.
        0x400 => 0,
        // The standard and shot parameters read their own counters.
        0x401 | 0x402 => {
            if word0 & 0x1000_0000 != 0 {
                character.attack_hit_times
            } else {
                character
                    .attack_hit_times
                    .wrapping_add(character.attack_guard_times)
            }
        }
        _ => return None,
    };
    Some(BaseResult::compared(
        pack_control(0, (word0 >> 24) as u8),
        count as i32,
        word1 as i32,
    ))
}

/// A caller with no script data (exit rows, RMF Jump). Script abstraction
/// reads no script data for 9900..9949 or for the unused numbers that give
/// (0, 0); the other arms read near-null memory and keep the stand-in values used here.
fn resolve(world: &World, number: u32, variant: u32) -> Option<(u32, u32)> {
    // 9963..9969 and numbers above 9971 resolve to (0, 0).
    if matches!(number, 9963..=9969 | 9972..) {
        return Some((0, 0));
    }
    if variant >= 200 {
        return None;
    }
    match number {
        0 => Some((
            u32::from(world.slot_defaults.0),
            u32::from(world.slot_defaults.1),
        )),
        1..9900 => Some((number, variant)),
        9950..=9952 => world
            .equipment_reference(number, world.slot_defaults)
            .ok()
            .map(|(number, variant)| (u32::from(number), u32::from(variant))),
        9970..=9971 => world
            .person_attachment_reference(number, world.slot_defaults.0)
            .map(|(number, variant)| (u32::from(number), u32::from(variant))),
        9900..=9949 => Some((world.resolve_inventory_character(number).ok()?, variant)),
        _ => None,
    }
}

/// Condition handlers receive the caller's script data. In particular,
/// 9953..9962 are packed references in its ten locals, not global persons.
/// A 99xx number that survives script abstraction (a local holding 9900, say)
/// resolves again: the character lookup does so for every lookup, and bases
/// 07/0C/0D/0E/10 call the global abstraction explicitly, as the battle
/// number search does for base 13.
fn resolve_with_slot(
    host: &mut WorldHost<'_>,
    number: u32,
    variant: u32,
    slots: &ConditionSlots<'_>,
) -> Option<(u32, u32)> {
    let (number, variant) = abstract_with_slot(host, number, variant, slots)?;
    Some((
        host.world.resolve_inventory_character(number).ok()?,
        variant,
    ))
}

/// Script abstract character numbers alone, for base 0A, whose script-slot
/// search compares the result as it stands.
fn abstract_with_slot(
    host: &mut WorldHost<'_>,
    number: u32,
    variant: u32,
    slots: &ConditionSlots<'_>,
) -> Option<(u32, u32)> {
    match slots.caller() {
        Some(slot) => host
            .world
            .resolve_script_character(number, variant, &slot.defaults, &slot.values)
            .ok(),
        None => resolve(host.world, number, variant),
    }
}
fn character_parameter_with_slot(
    host: &mut WorldHost<'_>,
    word0: u32,
    word1: u32,
    slots: &ConditionSlots<'_>,
) -> Option<BaseResult> {
    let (number, variant) = resolve_with_slot(host, word0 & 0xffff, 0, slots)?;
    let code = (word0 >> 16) & 255;
    // Condition 07 passes getter mode 1. Code 26 returns the packed resolved
    // identity, including empty party slots as zero. A code of 75 or more
    // calls no getter and compares 0.
    let left = if code >= 75 {
        Some(0)
    } else if code == 26 {
        Some((number | (variant << 16)) as i32)
    } else {
        host.character_parameter(number, variant, code, None)
            .map(|v| v as i32)
    };
    if let Some(left) = left {
        return Some(BaseResult::compared(
            pack_control(0, (word0 >> 24) as u8),
            left,
            word1 as i32,
        ));
    }
    character_parameter_resolved(host.world, number, variant, word0, word1)
}
fn identity_with_slot(
    host: &mut WorldHost<'_>,
    word0: u32,
    slots: &ConditionSlots<'_>,
) -> Option<BaseResult> {
    // An unwritten variant slot is passed; abstraction fills it only for the
    // forms that carry one, and it starts at zero here.
    let (number, variant) = resolve_with_slot(host, word0 & 0xffff, 0, slots)?;
    identity_resolved(host.world, number, variant, (word0 >> 24) as u8)
}

/// Resolve character parameters from the session's owned state.

fn character_parameter_resolved(
    world: &World,
    number: u32,
    variant: u32,
    word0: u32,
    word1: u32,
) -> Option<BaseResult> {
    // Limit this newly validated service to the field opt-in.
    if !world.field_active {
        return None;
    }
    let left = match (word0 >> 16) as u8 {
        17 => {
            let spec = crate::profile::chara_para_code_field(17)?;
            let record = world.session_seed.as_ref()?.state.people.get(number)?;
            crate::profile::read_personal_field(record, spec) as i32
        }

        35 if world.persons.initialized => world
            .persons
            .get(number as u16)
            .map_or(0, |p| i32::from(p.flags[2] & 64 != 0)),

        74 if world.persons.initialized => world
            .persons
            .get(number as u16)
            .map_or(0, |p| i32::from(p.attributes & 64 != 0)),
        65 => i32::from(world.event_leave.check_leave(number, variant)),
        68 => world
            .session_seed
            .as_ref()?
            .state
            .people
            .get(number)
            .map(crate::experience::total)
            .unwrap_or(0) as i32,
        // A missing character/motion returns 0. The main motion's frame is a
        // float; cvt.w.s returns its truncated integer. This is the
        // clip-frame counter, not a float-bit comparison.
        69 => world
            .actors
            .find(number, variant)
            .and_then(|id| world.actors.get(id))
            .map_or(0, |actor| actor.anim.counter() as i32),
        _ => return None,
    };
    Some(BaseResult::compared(
        pack_control(0, (word0 >> 24) as u8),
        left,
        word1 as i32,
    ))
}

fn facing_orientation_with_slot(
    host: &mut WorldHost<'_>,
    word0: u32,
    word1: u32,
    slots: &ConditionSlots<'_>,
) -> Option<BaseResult> {
    // No field gate: the facing test also runs in battle.
    let selector = (word1 >> 28) & 7;
    // Selectors 3..7 compare against an unwritten f22.
    if selector > 2 {
        return None;
    }
    let subject = resolve_with_slot(host, word0 & 0xffff, (word0 >> 16) & 0xff, slots)?;
    // Subject presence is checked before resolving the target abstraction.
    if host.world.actors.find(subject.0, subject.1).is_none() {
        return Some(BaseResult::returned(false));
    }
    let target_code = (word0 >> 24) | ((word1 & 0xff) << 8);
    let target = if selector == 1 {
        Some(resolve_with_slot(
            host,
            target_code,
            (word1 >> 8) & 0xff,
            slots,
        )?)
    } else {
        None
    };
    let stand = if selector == 2 {
        Some(stand_lookup(host, target_code, slots)?)
    } else {
        None
    };
    facing_orientation_resolved(host.world, word1, subject, target, stand)
}

fn facing_orientation_resolved(
    world: &mut World,
    word1: u32,
    subject_ref: (u32, u32),
    target_ref: Option<(u32, u32)>,
    stand: Option<StandLookup>,
) -> Option<BaseResult> {
    let selector = (word1 >> 28) & 7;
    if selector > 2 {
        return None;
    }
    let (subject, variant) = subject_ref;
    let Some(subject) = world.actors.find(subject, variant) else {
        return Some(BaseResult::returned(false));
    };
    let placement = world.actors.get(subject)?.placement;
    let yaw = placement.posture.yaw;
    let packed = (word1 >> 16) as u16;
    let radians = f32::from_bits(0x3c8e_fa35);
    // Condition 0x09: cvt.s.w, then mul.s by 11.25 and by the degree
    // constant; the tolerance is one mul.s of twice the count.
    let offset = ee::mul(radians, ee::mul(11.25, f32::from(packed & 0x1f)));
    let tolerance = ee::mul(radians, f32::from(((packed >> 5) & 0x7f) * 2));
    if selector == 0 {
        return Some(BaseResult::returned(facing_yaws(yaw, offset, tolerance)));
    }

    let orientation = word1 & 0x8000_0000 != 0;
    match selector {
        1 => {
            let (number, variant) = target_ref?;
            let Some(target) = world
                .actors
                .find(number, variant)
                .and_then(|id| world.actors.get(id))
            else {
                return Some(BaseResult::returned(false));
            };
            let answer = if orientation {
                facing_yaws(
                    ee::add(yaw, offset),
                    target.placement.posture.yaw,
                    tolerance,
                )
            } else {
                facing_position(
                    yaw,
                    [placement.position.x, placement.position.z],
                    [target.placement.position.x, target.placement.position.z],
                    offset,
                    tolerance,
                )
            };
            Some(BaseResult::returned(answer))
        }
        2 => {
            let pose = match stand? {
                StandLookup::Pose(pose) => pose,
                // Orientation mode compares against angle 0.
                StandLookup::Missing if orientation => {
                    return Some(BaseResult::returned(facing_yaws(
                        ee::add(yaw, offset),
                        0.0,
                        tolerance,
                    )));
                }
                StandLookup::Missing => return Some(BaseResult::returned(false)),
            };
            let answer = if orientation {
                facing_yaws(ee::add(yaw, offset), pose.rotation[1], tolerance)
            } else {
                facing_position(
                    yaw,
                    [placement.position.x, placement.position.z],
                    [pose.authored[0], pose.authored[2]],
                    offset,
                    tolerance,
                )
            };
            Some(BaseResult::returned(answer))
        }
        _ => None,
    }
}

fn facing_position(
    yaw: f32,
    subject: [f32; 2],
    target: [f32; 2],
    offset: f32,
    tolerance: f32,
) -> bool {
    // Condition 0x09: sub.s deltas, `c.eq.s 0` on both, atan2f, add.s pi,
    // sub.s offset, then the fmodf/add.s 2pi wrap before the shared compare.
    let dx = ee::sub(subject[0], target[0]);
    let dz = ee::sub(subject[1], target[1]);

    if ee::eq(0.0, dx) && ee::eq(0.0, dz) {
        return true;
    }
    let target_yaw = ee::sub(
        ee::add(
            f32::from_bits(0x4049_0fdb),
            super::fall_ground::atan2f(dx, dz),
        ),
        offset,
    );
    facing_yaws(yaw, wrap_tau(target_yaw), tolerance)
}

/// fmodf by 2pi, then add.s 2pi when below zero.
fn wrap_tau(angle: f32) -> f32 {
    let tau = f32::from_bits(0x40c9_0fdb);
    let angle = super::fall_ground::fmodf(angle, tau);
    if ee::lt(angle, 0.0) {
        ee::add(angle, tau)
    } else {
        angle
    }
}

/// Condition 0x09: both yaws wrapped, the sub.s arc folded past pi (sub.s
/// from 2pi), abs.s, then `c.le.s` against the tolerance.
fn facing_yaws(subject: f32, target: f32, tolerance: f32) -> bool {
    let tau = f32::from_bits(0x40c9_0fdb);
    let (subject, target) = (wrap_tau(subject), wrap_tau(target));
    let mut delta = ee::sub(target, subject);
    if ee::lt(delta, 0.0) {
        delta = ee::sub(subject, target);
    }
    if ee::lt(f32::from_bits(0x4049_0fdb), delta) {
        delta = ee::sub(tau, delta);
    }
    ee::le(delta, tolerance)
}

fn pad_buttons(
    world: &mut World,
    word0: u32,
    word1: u32,
    slots: &ConditionSlots<'_>,
) -> Option<BaseResult> {
    // Config event flags 891/892 are read live, so a command 0x10 earlier in
    // the same Run is seen; the seed is the fallback without one.
    let flag = |id| {
        slots
            .config_flag(id)
            .or_else(|| {
                world
                    .session_seed
                    .as_ref()
                    .map(|seed| seed.state.flags.get(id))
            })
            .unwrap_or(false)
    };
    let (flag_891, flag_892) = (
        flag(pad::BUTTON_CONFIG_FLAG_A),
        flag(pad::BUTTON_CONFIG_FLAG_B),
    );

    // The fade test ORs every fade slot, the battle-in fade included, as
    // `any_fade_working` does.
    let fade_running = world
        .dissolve
        .as_ref()
        .is_some_and(|effect| effect.working() != 0)
        || (0..3).any(|slot| {
            world
                .fade
                .get(slot)
                .is_some_and(|effect| crate::fade::FadeEffect::working(effect) != 0)
        })
        || world.battle.presentation.battle_in_frame().is_some();
    world.pad.apply_policy(
        world.policy.debug_pad_auto_press,
        world.policy.debug_pad_row.unwrap_or(0),
    );
    // Mod feature `kh2-combo`: while a KH2 move holds Jack off the ground,
    // scripts do not see the decision buttons, so a map's own button check
    // (a climb, a search) cannot start an event in the air.
    let hidden = if world.kh2_field_hero_aloft() {
        crate::world::pad::DECISION_BUTTONS
    } else {
        0
    };
    let edge = world.pad.edge & !hidden;
    // Event Skip presses confirm for a script that waits on a new press of
    // it; other buttons read as the pad gives them.
    let asks_confirm_press = word0 >> 16 & 0x02 != 0 && word1 & 1 != 0;
    let edge = if world.event_skip && asks_confirm_press {
        edge | crate::pad::confirm_button()
    } else {
        edge
    };
    let test = pad::evaluate(
        word0,
        word1,
        world.pad.held & !hidden,
        edge,
        flag_891,
        flag_892,
        fade_running,
    );
    world.pad.answered = world.pad.answered.saturating_add(1);

    world.pad.observe(&test);
    world.note_once(
        "session.condition.pad_is_session_input",
        format!(
            "Condition base 0x03 reads the session button state, including queued input and automatic input (enabled {:?}, row {:?}).",
            world.policy.debug_pad_auto_press,
            world.policy.debug_pad_row,
        ),
        None,
    );
    Some(BaseResult::returned(test.result))
}

fn item_count_with_slot(
    host: &mut WorldHost<'_>,
    word0: u32,
    word1: u32,
    slots: &ConditionSlots<'_>,
) -> Option<BaseResult> {
    // Condition 0x16 abstracts the item only once the personal record exists:
    // abstract item numbers read 9900..9909 from the caller's locals and leave
    // other numbers as written.
    let item = |item: u32| match slots.caller() {
        Some(slot) => Some(crate::abstraction::item(item, &slot.values).unwrap_or(item)),
        None => (!(9900..=9909).contains(&item)).then_some(item),
    };
    if host.world.session_seed.is_none() {
        return item_count_resolved(host.world, word0, word1, 0, item);
    }
    let character = resolve_with_slot(host, word0 & 0x3fff, 0, slots)?.0;
    item_count_resolved(host.world, word0, word1, character, item)
}

fn item_count_resolved(
    world: &mut World,
    word0: u32,
    word1: u32,
    character: u32,
    abstract_item: impl Fn(u32) -> Option<u32>,
) -> Option<BaseResult> {
    let control = pack_control(0, (word0 >> 24) as u8);

    let Some(seed) = world.session_seed.as_ref() else {
        world.note_once(
            "session.condition.item_count_unseeded",
            "Condition base 0x10 requires character inventory data. This session has no initialized profile; supply a --profile session to evaluate item counts."
                .to_owned(),
            None,
        );
        return None;
    };

    let table_bytes = seed.resources.item_parameters.clone();
    let Ok(table) = lycoris_formats::item_parameters::ItemParameters::parse(&table_bytes, 1024)
    else {
        return None;
    };
    let left = match seed.state.people.get(character) {
        Some(record) => match abstract_item((word0 >> 14) & 0x3fff)? {
            0 => (record.inventory.special_count() + record.inventory.normal_count()) as i32,
            item => match record.inventory.one_item_num(&table, item) {
                Ok(count) => count as i32,
                Err(_) => return None,
            },
        },
        None => 0,
    };
    Some(BaseResult::compared(control, left, word1 as i32))
}

fn selection(world: &mut World, word0: u32, word1: u32) -> Option<BaseResult> {
    let byte0 = word0 as u8;
    let left = if byte0 & 1 == 0 {
        world.talk.runtime.selection_result()
    } else {
        world.talk.runtime.selection_elapsed()
    };
    world.note_once(
        "session.condition.selection_is_the_balloon_answer",
        format!(
            "Condition base 0x05 compares the active choice result or elapsed time; the current value is {left}.",
        ),
        Some(0x02),
    );
    Some(BaseResult::compared(
        pack_control(0, (word0 >> 24) as u8),
        left,
        word1 as i32,
    ))
}

fn world_clock(world: &mut World, word0: u32, word1: u32) -> Option<BaseResult> {
    let byte0 = word0 as u8;
    let clock = match clock::condition_clock_index(byte0) {
        Some(-1) => world.map.world_clock.current(),
        Some(index) => {
            usize::try_from(index).map_or(0, |index| world.map.world_clock.counter(index))
        }

        None => 0,
    };
    world.note_once(
        "session.condition.world_clock_is_session_input",
        format!(
            "Condition base 0x04 reads the session world clock. Its starting value is session input, and advancing depends on the active pause and event gates. The current counter is {} ticks, day frame {:.4}.",
            clock,
            clock::WorldClock::day_frame_of(clock),
        ),
        Some(0x02),
    );
    Some(BaseResult::compared(
        pack_control(0, (word0 >> 24) as u8),
        clock::condition_left(clock, byte0),
        word1 as i32,
    ))
}

impl World {
    /// Stand 1012 with config flag 220 set: the battle number search takes the
    /// caller's raw default through the global abstraction and the low byte
    /// of each order instance, in physical slot order. The first match's
    /// battle character stand (the order's stand) is the stand; `Some(None)`
    /// is its -1 (no match). `None`: no battle task is resident, so there is
    /// no battle code to call.
    pub(crate) fn battle_formation_stand(
        &self,
        character: u16,
        variant: u16,
    ) -> Option<Option<u32>> {
        if !self.battle.active() {
            return None;
        }
        let number = self
            .resolve_inventory_character(u32::from(character))
            .ok()?;
        Some(
            self.battle
                .characters
                .iter()
                .filter(|battler| {
                    battler.order.character == number
                        && battler.order.instance & 0xff == u32::from(variant)
                })
                .min_by_key(|battler| battler.actor.index)
                .map(|battler| u32::from(battler.order.stand)),
        )
    }
}

enum StandLookup {
    Pose(crate::trigger_entry::StandPose),
    Missing,
}

fn stand_lookup(
    host: &mut WorldHost<'_>,
    code: u32,
    slots: &ConditionSlots<'_>,
) -> Option<StandLookup> {
    let slot = slots.caller();
    let code = match code {
        1000..=1009 => slot?.values.local[(code - 1000) as usize],
        1010 => {
            let slot = slot?;
            let (number, variant) = resolve_with_slot(
                host,
                u32::from(slot.defaults.character),
                u32::from(slot.defaults.variant),
                slots,
            )?;
            let Some(actor) = host
                .world
                .actors
                .find(number, variant)
                .and_then(|id| host.world.actors.get(id))
            else {
                return Some(StandLookup::Missing);
            };
            let exit = (actor.floor.land_normal >> 16) & 0xff;
            let map = host.world.map.data_map()?;
            match host.assets.map_stand_position(map, exit + 250) {
                Ok(Some(pose)) if !pose.empty => return Some(StandLookup::Pose(pose)),
                Ok(_) => exit,
                Err(_) => return None,
            }
        }
        1011 | 1013 => {
            let slot = slot?;
            let (position, rotation) = if code == 1011 {
                (&slot.float_slot, &slot.angle_slot)
            } else {
                (&slot.angle_slot, &slot.float_slot)
            };
            return Some(StandLookup::Pose(crate::trigger_entry::StandPose {
                authored: [position[0], position[1], position[2]].map(f32::from_bits),
                rotation: [rotation[0], rotation[1], rotation[2]].map(f32::from_bits),
                empty: false,
            }));
        }
        // With config flag 220 clear 1012 fails (-1). Set, the caller's
        // default names a battle character whose formation stand is read like
        // a literal one.
        1012 => {
            let battle = slots.config_flag(220).or_else(|| {
                host.world
                    .session_seed
                    .as_ref()
                    .map(|seed| seed.state.flags.get(220))
            })?;
            if !battle {
                return Some(StandLookup::Missing);
            }
            let slot = slot?;
            match host
                .world
                .battle_formation_stand(slot.defaults.character, slot.defaults.variant)?
            {
                Some(stand) => stand,
                None => return Some(StandLookup::Missing),
            }
        }
        0..=999 => code,
        // An error is set, then -1 for values above 1013.
        _ => return Some(StandLookup::Missing),
    };
    let map = host.world.map.data_map()?;
    // The stand position returns -1 with no landscape, for an index past the
    // count and for an empty record; the provider answers `Ok(None)` for the
    // first two.
    match host.assets.map_stand_position(map, code) {
        Ok(Some(pose)) if !pose.empty => Some(StandLookup::Pose(pose)),
        Ok(_) => Some(StandLookup::Missing),
        Err(_) => None,
    }
}

/// Condition 6 compares squared distance with the encoded 14-bit radius.
fn distance(
    host: &mut WorldHost<'_>,
    word0: u32,
    word1: u32,
    slots: &ConditionSlots<'_>,
) -> Option<BaseResult> {
    let byte7 = (word1 >> 24) as u8;
    let (subject, subject_variant) =
        resolve_with_slot(host, word0 & 0xffff, (word0 >> 16) & 0xff, slots)?;
    // Subject lookup precedes both forms and a miss is an engine false.
    let Some(a) = host.world.actors.find(subject, subject_variant) else {
        return Some(BaseResult::returned(false));
    };
    let a = host.world.actors.get(a)?.placement.position;
    let b = if byte7 & 0x40 != 0 {
        let code = (word0 >> 24) | ((word1 & 0xff) << 8);
        match stand_lookup(host, code, slots)? {
            StandLookup::Pose(pose) => pose.authored,
            StandLookup::Missing => return Some(BaseResult::returned(false)),
        }
    } else {
        let target_number = (word0 >> 24) | ((word1 & 0xff) << 8);
        let (target, target_variant) =
            resolve_with_slot(host, target_number, (word1 >> 8) & 0xff, slots)?;
        let Some(b) = host.world.actors.find(target, target_variant) else {
            return Some(BaseResult::returned(false));
        };
        let b = host.world.actors.get(b)?.placement.position;
        [b.x, b.y, b.z]
    };
    let dx = ee::sub(a.x, b[0]);
    let dy = if byte7 & 0x80 != 0 {
        0.0
    } else {
        ee::sub(a.y, b[1])
    };
    let dz = ee::sub(a.z, b[2]);
    let threshold = ((word1 >> 16) & 0x3fff) as f32;
    Some(BaseResult::returned(ee::le(
        crate::vu0::length2([dx, dy, dz]),
        ee::mul(threshold, threshold),
    )))
}

fn identity_resolved(
    world: &mut World,
    number: u32,
    variant: u32,
    selector: u8,
) -> Option<BaseResult> {
    if selector >= 8 {
        return Some(BaseResult::returned(false));
    }
    if matches!(selector, 0 | 1) && world.session_seed.is_none() {
        world.note_once(
            "session.condition.party_is_session_input",
            format!(
                "Condition base 0x08 selectors 0 and 1 use the session leader {SESSION_LEADER} and party {SESSION_PARTY:?}. Without an initialized profile, these entry values remain constant."
            ),
            Some(0x02),
        );
    }

    let answer = match selector {
        0 => {
            let current = world
                .session_seed
                .as_ref()
                .map_or(world.policy.current_character, |seed| {
                    seed.state.config.current_character()
                });
            number == u32::from(current)
        }

        1 => world
            .session_seed
            .as_ref()
            .map_or(SESSION_PARTY, |seed| seed.state.config.party())
            .iter()
            .any(|&member| u32::from(member) == number),
        2 => number != 0 && number < 305,
        3 => (1001..1177).contains(&number),
        4 => (2001..2251).contains(&number),
        5 => (3001..3187).contains(&number),
        6 => (4001..4300).contains(&number),
        // The battle character manager (sub-manager 0x12) holds a battle
        // character in this character's slot.
        7 => {
            world.battle.managers_present
                && world
                    .actors
                    .find(number, variant)
                    .is_some_and(|id| world.battle.character(id).is_some())
        }
        _ => unreachable!(),
    };
    Some(BaseResult::returned(answer))
}

fn schedule_list_with_slot(
    host: &mut WorldHost<'_>,
    word0: u32,
    word1: u32,
    slots: &ConditionSlots<'_>,
) -> Option<BaseResult> {
    let (number, _) = resolve_with_slot(host, word0 & 0xffff, 0, slots)?;
    schedule_list_resolved(host.world, number, word1)
}

fn schedule_list_resolved(world: &World, number: u32, word1: u32) -> Option<BaseResult> {
    if number >= crate::personal::PERSONAL_COUNT as u32 {
        return Some(BaseResult::returned(false));
    }
    if world.persons.initialized {
        return Some(BaseResult::returned(
            world.persons.get(number as u16).is_some_and(|p| {
                let actual = if word1 & 0x8000_0000 == 0 {
                    p.list
                } else {
                    p.previous_list
                };
                actual == word1 as u16
            }),
        ));
    }
    let people = &world.session_seed.as_ref()?.state.people;
    let Some(person) = people.get(number) else {
        return Some(BaseResult::returned(false));
    };
    let offset = if word1 & 0x8000_0000 == 0 { 0x70 } else { 0x72 };
    let prefix = person.prefix();
    let actual = u16::from_le_bytes([prefix[offset], prefix[offset + 1]]);
    Some(BaseResult::returned(actual == word1 as u16))
}

fn script_running_or_resolvable(
    host: &mut WorldHost<'_>,
    word0: u32,
    word1: u32,
    slots: &ConditionSlots<'_>,
) -> Option<BaseResult> {
    let byte7 = (word1 >> 24) as u8;
    let script = if byte7 & 0x20 != 0 {
        // The interpreter prepares this with the caller's locals, globals,
        // and shared RNG. The full returned 32-bit word is kept.
        slots.resolved_script_number()?
    } else {
        word1 & 0xffff
    };

    let (character, variant) = if byte7 & 0x40 != 0 {
        let (character, variant) =
            abstract_with_slot(host, word0 & 0xffff, (word0 >> 16) & 0xff, slots)?;
        (character as u16, variant as u16)
    } else {
        (0, 0)
    };

    let mode = (byte7 & 0x80 != 0).then_some((word0 >> 24) as u8);
    if byte7 & 0x10 == 0 {
        return Some(BaseResult::returned(
            slots.script_running(character, variant, mode, script),
        ));
    }

    let Some(mode) = mode else {
        return Some(BaseResult::returned(false));
    };

    let resolved = host.world.stats.nested_starts_resolved;
    let unresolved = host.world.stats.nested_starts_unresolved;
    let address = host
        .script_address(mode, script, character, variant)
        .ok()
        .flatten();
    host.world.stats.nested_starts_resolved = resolved;
    host.world.stats.nested_starts_unresolved = unresolved;
    if address.is_none() {
        // The `session.start.*` diagnostic the probe may have raised names a
        // script that "did not start"; from here it means "would not have
        // resolved", which is the answer the condition wanted.
        host.world.note_once(
            "session.condition.start_probe",
            "Condition base 0x0A checks whether a script can be resolved without starting it. Related session.start.* diagnostics may describe this probe; it does not increment nested-start counters."
                .to_owned(),
            Some(0x02),
        );
    }
    Some(BaseResult::returned(address.is_some()))
}

fn map_number_with_slot(
    host: &mut WorldHost<'_>,
    word0: u32,
    word1: u32,
    slots: &ConditionSlots<'_>,
) -> Option<BaseResult> {
    let number = if word1 >> 29 == 0 {
        Some(resolve_with_slot(host, word0 & 0xffff, 0, slots)?.0)
    } else {
        None
    };
    map_number_resolved(host.world, number, word1)
}

fn map_number_resolved(world: &mut World, number: Option<u32>, word1: u32) -> Option<BaseResult> {
    let selector = (word1 >> 24) >> 5;
    if selector == 0 {
        let number = number?;
        if number >= crate::person::PERSON_COUNT as u32 {
            return Some(BaseResult::returned(false));
        }
        if world.persons.initialized {
            return Some(BaseResult::returned(
                world
                    .persons
                    .get(number as u16)
                    .is_some_and(|p| p.map == word1 as u16),
            ));
        }

        let record = world.session_seed.as_ref()?.state.people.get(number)?;
        let prefix = record.prefix();
        let actual = u16::from_le_bytes([prefix[0x78], prefix[0x79]]);
        return Some(BaseResult::returned(actual == word1 as u16));
    }
    let wanted = (word1 & 0xffff) as u16;
    let index = selector - 1;

    let Some(slot) = usize::try_from(index)
        .ok()
        .and_then(|index| world.map.slots.slots().get(index))
    else {
        return Some(BaseResult::returned(wanted == 0));
    };
    Some(BaseResult::returned(slot.map == wanted))
}

fn land_attribute_with_slot(
    host: &mut WorldHost<'_>,
    word0: u32,
    word1: u32,
    slots: &ConditionSlots<'_>,
    get: &mut dyn FnMut(i32) -> Option<u32>,
) -> Option<BaseResult> {
    let byte3 = (word0 >> 24) as u8;
    if byte3 & 0x10 != 0 {
        let selector = ((byte3 >> 5) & 3) | (u8::from(slots.inverted()) << 2);
        let comparator = Comparator::from_selector(selector);
        for actor in host.world.actors.iter() {
            if !actor.data_attached {
                continue;
            }
            let left = crate::movement::land_attribute_byte(
                byte3 & 0x0f,
                actor.floor.land_normal,
                actor.floor.land_event,
                actor.floor.land_camera,
            )? as i32;

            let right = if byte3 & 0x80 != 0 {
                get(word1 as i32)? as i32
            } else {
                word1 as i32
            };
            if comparator.apply(left, right) {
                return Some(BaseResult::returned(true));
            }
        }
        return Some(BaseResult::returned(false));
    }
    let (number, variant) = resolve_with_slot(host, word0 & 0xffff, (word0 >> 16) & 0xff, slots)?;

    let Some(id) = host.world.actors.find(number, variant) else {
        return Some(BaseResult::returned(false));
    };
    let actor = host.world.actors.get(id)?;
    if !actor.data_attached {
        return Some(BaseResult::returned(false));
    }
    let left = crate::movement::land_attribute_byte(
        byte3 & 0x0f,
        actor.floor.land_normal,
        actor.floor.land_event,
        actor.floor.land_camera,
    )?;
    Some(BaseResult::compared(
        pack_control(0, byte3),
        left as i32,
        word1 as i32,
    ))
}

fn character_present_with_slot(
    host: &mut WorldHost<'_>,
    word0: u32,
    slots: &ConditionSlots<'_>,
) -> Option<BaseResult> {
    let (number, variant) = resolve_with_slot(host, word0 & 0xffff, (word0 >> 16) & 0xff, slots)?;
    character_present_resolved(host.world, number, variant)
}

fn character_present_resolved(world: &mut World, number: u32, variant: u32) -> Option<BaseResult> {
    let Some(id) = world.actors.find(number, variant) else {
        return Some(BaseResult::returned(false));
    };
    let actor = world.actors.get(id)?;
    // Condition 0x14 reads the character's own no-render bit 0. Command
    // 0x11's character hide writes the SSF handler's flag instead, so a saved
    // scene still counts its characters present; read the pre-push state
    // while that hide is live.
    let own_hidden = world
        .script_environment
        .character_hidden
        .and_then(|saved| saved.get(usize::from(id.index)).copied())
        .unwrap_or(actor.render.no_render);
    if !actor.data_attached || own_hidden {
        return Some(BaseResult::returned(false));
    }
    if variant != 0 {
        return Some(BaseResult::returned(true));
    }

    if world.persons.initialized {
        if let Some(person) = world.persons.get(number as u16) {
            return Some(BaseResult::returned(person.flags[1] & 64 == 0));
        }
    }
    Some(BaseResult::returned(true))
}

fn finish_word(world: &World, word0: u32) -> Option<BaseResult> {
    let operand = word0 as u16;
    let mut actual = if world.battle.runtime.is_some() {
        world.battle.result_word
    } else {
        world.battle_transition.script_condition_finish_word()?
    };

    if operand & 0x00ff == 0 {
        actual &= 0xff00;
    }
    if operand & 0x8000 == 0 {
        actual &= 0x7fff;
    } else if operand >> 8 == 0x80 {
        actual &= 0x80ff;
    }
    Some(BaseResult::returned(operand == actual))
}

/// Condition 0x17 (condition base 0x11, point mode): cvt.s.w of the unsigned
/// radius (word1 low half) and degrees (bits 16..30), add.s(mul.s(degree
/// constant, degrees), yaw), fast sin/cos, (0, 0, radius) turned by
/// mula.s/madd.s, then add.s of the character's position.
fn line_of_sight_point(position: [f32; 3], yaw: f32, word1: u32) -> [f32; 3] {
    let radius = (word1 & 0xffff) as f32;
    let degrees = (word1 >> 16) & 0x7fff;
    let angle = ee::add(ee::mul(f32::from_bits(0x3c8e_fa35), degrees as f32), yaw);
    let [cos, sin] = crate::particles::math::fast_sincos(angle);
    let x = ee::add(ee::mul(0.0, cos), ee::mul(radius, sin));
    let z = ee::add(ee::mul(0.0, ee::neg(sin)), ee::mul(radius, cos));
    [
        ee::add(x, position[0]),
        ee::add(0.0, position[1]),
        ee::add(z, position[2]),
    ]
}

fn line_of_sight(
    host: &mut WorldHost<'_>,
    word0: u32,
    word1: u32,
    slots: &ConditionSlots<'_>,
) -> Option<BaseResult> {
    let (number, variant) = resolve_with_slot(host, word0 & 0xffff, (word0 >> 16) & 0xff, slots)?;
    let Some(source) = host
        .world
        .actors
        .find(number, variant)
        .and_then(|id| host.world.actors.get(id))
    else {
        return Some(BaseResult::returned(false));
    };
    let source_position = [
        source.placement.position.x,
        source.placement.position.y,
        source.placement.position.z,
    ];
    let source_group = source.floor.group;
    let source_yaw = source.placement.posture.yaw;
    let source_collision = source.data_attached;
    if !source_collision {
        return Some(BaseResult::returned(false));
    }
    let point_mode = word1 & 0x8000_0000 != 0;
    let target = if point_mode {
        (
            line_of_sight_point(source_position, source_yaw, word1),
            source_group,
        )
    } else {
        let (target_number, target_variant) =
            resolve_with_slot(host, word1 & 0xffff, (word1 >> 16) & 0x7fff, slots)?;
        let Some(target) = host
            .world
            .actors
            .find(target_number, target_variant)
            .and_then(|id| host.world.actors.get(id))
        else {
            return Some(BaseResult::returned(false));
        };
        if !target.data_attached {
            return Some(BaseResult::returned(false));
        }
        (
            [
                target.placement.position.x,
                target.placement.position.y,
                target.placement.position.z,
            ],
            target.floor.group,
        )
    };
    let map = host.world.map.data_map();
    let mut ground = AssetGround::new(host.assets, map);
    // The between-land-line checks return 0 when the background has no
    // landscape.
    if !ground.landscape() {
        return Some(BaseResult::returned(false));
    }
    let clear = if point_mode {
        super::line_of_sight::between_character_and_point(
            &mut ground,
            source_position,
            source_group,
            target.0,
        )
    } else {
        super::line_of_sight::between_characters(
            &mut ground,
            source_position,
            source_group,
            target.0,
            target.1,
        )
    }
    .ok()?;
    Some(BaseResult::returned(clear))
}

fn ground_height(
    host: &mut WorldHost<'_>,
    word0: u32,
    word1: u32,
    slots: &ConditionSlots<'_>,
) -> Option<BaseResult> {
    let byte3 = (word0 >> 24) as u8;
    let point = if byte3 & 0x10 != 0 {
        match stand_lookup(host, word0 & 0xffff, slots)? {
            StandLookup::Pose(pose) => pose.authored,
            StandLookup::Missing => return None,
        }
    } else {
        let (number, variant) =
            resolve_with_slot(host, word0 & 0xffff, (word0 >> 16) & 0xff, slots)?;
        // Null character skips the ground query and compares zero.
        let Some(id) = host.world.actors.find(number, variant) else {
            return Some(BaseResult::compared(
                pack_control(0, byte3),
                0,
                word1 as i32,
            ));
        };
        let position = host.world.actors.get(id)?.placement.position;
        [position.x, position.y, position.z]
    };
    let map = host.world.map.data_map();
    if !AssetGround::new(host.assets, map).landscape() {
        host.world.note_once(
            "session.condition.ground_unowned",
            "Condition base 0x12 requires the ground height for a character or stand position, but the displayed zone has no loaded landscape."
                .to_owned(),
            Some(0x02),
        );
        return None;
    }
    let mut ground = AssetGround::new(host.assets, map);
    let hit = ground.height(point).ok()?;
    let left = crate::camera_runtime::r5900::cvt_w_s(ee::sub(hit.height, point[1]));
    Some(BaseResult::compared(
        pack_control(0, byte3),
        left,
        word1 as i32,
    ))
}

#[cfg(test)]
#[path = "../../tests/unit/world/conditions/event_leave_parameter_tests.rs"]
mod event_leave_parameter_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/conditions/facing_orientation_tests.rs"]
mod facing_orientation_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/conditions/battle_attack_count_tests.rs"]
mod battle_attack_count_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/conditions/item_count_tests.rs"]
mod item_count_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/conditions/character_parameter_getter_tests.rs"]
mod character_parameter_getter_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/conditions/helpers.rs"]
mod test_helpers;

#[cfg(test)]
use test_helpers::character_parameter;
#[cfg(test)]
use test_helpers::facing_orientation;
#[cfg(test)]
use test_helpers::map_number;
#[cfg(test)]
use test_helpers::schedule_list;
