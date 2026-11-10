use super::*;
use commands::{angle_difference, direction_to};
use std::collections::BTreeMap;

/// Unlike IsCanComThinkTarget, the searcher tests the actual ailment mask.
fn searchable(character: &AiCharacter, exclude_disabled: bool) -> bool {
    character.attach_status >= 4
        && character.targetable
        && character.ailment_mask() & 0x200 == 0
        && (!exclude_disabled || (!character.sucking && character.status != 10))
}

/// The searcher's SortByDistanceNear predicate (QuickSort 3BAAF0): VU0
/// `vsub`, (x*x + y*y) + z*z, VSQRT.
pub(super) fn xyz_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    crate::vu0::distance(a, b)
}

fn same_team(character: &AiCharacter, origin: &AiCharacter, include_origin: bool) -> bool {
    if origin.team == 0xf {
        character.handle == origin.handle
    } else {
        character.team == origin.team && (include_origin || character.handle != origin.handle)
    }
}

fn enemy(character: &AiCharacter, origin: &AiCharacter) -> bool {
    if origin.team == 0xf {
        character.handle != origin.handle
    } else {
        character.team != origin.team
    }
}

/// USA CBtlCharacterSearcher::QuickSort 0x3B9750: first-element pivot,
/// three-element sorting network, and equality swaps only when inverted.
/// The literal algorithm matters when equivalent candidates precede a RNG draw.
fn native_sort<T>(values: &mut [T], less: impl Fn(&T, &T) -> bool + Copy, invert: bool) {
    let reverse = !invert;
    let swap_pair = |values: &mut [T], a: usize, b: usize| {
        if less(&values[b], &values[a]) == reverse {
            values.swap(a, b);
        }
    };
    match values.len() {
        0 | 1 => (),
        2 => swap_pair(values, 0, 1),
        3 => {
            swap_pair(values, 0, 1);
            swap_pair(values, 0, 2);
            swap_pair(values, 1, 2);
        }
        _ => {
            let mut partition = 0;
            for candidate in 1..values.len() {
                if less(&values[candidate], &values[0]) == reverse {
                    partition += 1;
                    values.swap(partition, candidate);
                }
            }
            values.swap(0, partition);
            let (before, pivot_after) = values.split_at_mut(partition);
            native_sort(before, less, invert);
            native_sort(&mut pivot_after[1..], less, invert);
        }
    }
}

impl ComThinkEngine {
    /// USA CharacterDeleted 0x3D8410. Called before retiring the shell so its
    /// team still qualifies the native cure-target search.
    pub fn character_deleted<H: ComThinkHost>(
        &mut self,
        deleted: u32,
        host: &mut H,
    ) -> AiResult<()> {
        if self.cure_target == Some(deleted) {
            self.cure_target = None;
            if self.self_character(host)?.live {
                let origin = host
                    .character(deleted)
                    .ok_or_else(|| AiFault::bare(AiFaultKind::MissingActor(deleted)))?;
                let mut candidates = host
                    .characters()
                    .into_iter()
                    .filter(|candidate| {
                        !candidate.effect && candidate.live && same_team(candidate, &origin, false)
                    })
                    .collect::<Vec<_>>();
                native_sort(
                    &mut candidates,
                    |a, b| a.hp_fraction() < b.hp_fraction(),
                    false,
                );
                if !candidates.is_empty() {
                    let selected = host.random().draw_modulo(candidates.len() as u32) as usize;
                    self.cure_target = Some(candidates[selected].handle);
                }
            }
        }
        if self.formation_attacker == Some(deleted) {
            self.formation_attacker = None;
        }
        host.publish_ai_state(self.actor, self.local_facts());
        Ok(())
    }
    pub(super) fn search<H: ComThinkHost>(
        &self,
        mode: u32,
        a: i32,
        b: i32,
        host: &mut H,
        shared: &mut ComThinkShared,
    ) -> AiResult<()> {
        let all = host.characters();
        let sub = mode as u16;
        let restarted = mode & 0x10000 == 0;
        if restarted {
            shared.search.handles = all
                .iter()
                .filter(|character| searchable(character, mode & 0x80000 == 0))
                .map(|character| character.handle)
                .collect();
            shared.search.filled = true;
        }
        let mut origin = self.self_character(host)?;
        if mode & 0x40000 != 0 {
            // 0x3DC7CC reads T0's union word directly, without conversion.
            if let Some(character) =
                self.resolve_character(shared.t[0].register().bits as i32, host)?
            {
                origin = character;
            }
        }
        shared.search.origin = Some(origin.handle);
        let invert = mode & 0x20000 != 0;
        shared.search.invert = invert;
        if !shared.search.filled && sub <= 24 && !matches!(sub, 8 | 9 | 12) {
            // Native count=-1 is lazy SetAll; continuing an unfilled search
            // does not add the restart targetability filter.
            shared.search.handles = all.iter().map(|character| character.handle).collect();
            shared.search.filled = true;
        }
        let by_handle: BTreeMap<_, _> = all
            .iter()
            .map(|character| (character.handle, character))
            .collect();
        let mut candidates = Vec::with_capacity(shared.search.handles.len());
        for handle in &shared.search.handles {
            candidates.push(
                (*by_handle.get(handle).ok_or_else(|| {
                    AiFault::bare(AiFaultKind::Host(format!(
                        "search contains missing character {handle:08x}"
                    )))
                })?)
                .clone(),
            );
        }
        let filter = |candidates: &mut Vec<AiCharacter>,
                      predicate: &dyn Fn(&AiCharacter) -> bool| {
            candidates.retain(|character| predicate(character) != invert);
        };
        match sub {
            0 | 6 => native_sort(
                &mut candidates,
                |a, b| {
                    xyz_distance(a.position, origin.position)
                        < xyz_distance(b.position, origin.position)
                },
                invert,
            ),
            1 => native_sort(
                &mut candidates,
                |a, b| a.hp_fraction() < b.hp_fraction(),
                invert,
            ),
            2 => {
                filter(&mut candidates, &|character| {
                    character.ailment_mask() & a as u32 != 0
                });
                const SEVERITY: [u8; 11] = [0, 3, 8, 9, 6, 10, 5, 4, 2, 7, 1];
                if candidates
                    .iter()
                    .any(|character| usize::from(character.ailment) >= SEVERITY.len())
                {
                    return Err(AiFault::bare(AiFaultKind::Host(
                        "ailment outside native severity table".into(),
                    )));
                }
                native_sort(
                    &mut candidates,
                    |a, b| SEVERITY[usize::from(a.ailment)] > SEVERITY[usize::from(b.ailment)],
                    invert,
                );
            }
            3 => {
                for i in 1..candidates.len() {
                    let j = host.random().draw_modulo(i as u32 + 1) as usize;
                    candidates.swap(i, j);
                }
            }
            4 => native_sort(&mut candidates, |a, b| a.defence > b.defence, invert),
            5 => native_sort(&mut candidates, |a, b| a.number() < b.number(), invert),
            7 => native_sort(&mut candidates, |a, b| a.hp < b.hp, invert),
            8 | 9 | 12 => (), // Retail jump-table entries lead directly to output.
            10 => filter(&mut candidates, &|character| {
                (a < 0 || i32::from(character.number()) == a)
                    && (b < 0 || i32::from(character.instance()) == b)
            }),
            11 => filter(&mut candidates, &|character| {
                character.target == Some(origin.handle)
            }),
            13 | 14 => filter(&mut candidates, &|character| {
                same_team(character, &origin, sub == 14)
            }),
            15 => {
                // The no-team special branch forces inversion while removing
                // self, irrespective of the caller's invert bit (0x3B6C14).
                if origin.team == 0xf {
                    candidates.retain(|character| character.handle != origin.handle);
                } else {
                    filter(&mut candidates, &|character| enemy(character, &origin));
                }
            }
            16 => {
                let mut counts = [0u8; 196];
                for character in all.iter().filter(|character| character.number() < 2000) {
                    if let Some(target) = character.target.and_then(|handle| by_handle.get(&handle))
                    {
                        let at = usize::from(target.slot);
                        let count = counts.get_mut(at).ok_or_else(|| {
                            AiFault::bare(AiFaultKind::Host("target pool slot exceeds 196".into()))
                        })?;
                        *count = count.wrapping_add(1);
                    }
                }
                let mut minimum = u8::MAX;
                for character in &candidates {
                    minimum =
                        minimum.min(*counts.get(usize::from(character.slot)).ok_or_else(|| {
                            AiFault::bare(AiFaultKind::Host(
                                "candidate pool slot exceeds 196".into(),
                            ))
                        })?);
                }
                // The custom least-targeted loop ignores the invert flag.
                candidates.retain(|character| counts[usize::from(character.slot)] == minimum);
            }
            17 => filter(&mut candidates, &|character| {
                if a == 0 {
                    character.eternal_tactics.is_none() && character.once_tactics.is_none()
                } else {
                    character
                        .eternal_tactics
                        .is_some_and(|id| i32::from(id) == a)
                        || character.once_tactics.is_some_and(|id| i32::from(id) == a)
                }
            }),
            18 => candidates.retain(|character| (character.ailment_mask() & 0x216 != 0) == invert),
            19 => filter(&mut candidates, &|character| {
                character.comthink_controlled
                    && character
                        .weak_triggers
                        .iter()
                        .any(|trigger| i32::from(*trigger) == a)
            }),
            20 => {
                // USA 0x3DCF14/0x3DD01C retains a null select-info pointer.
                // For ailments it tests the raw ailment id, not its bit mask.
                candidates.retain(|character| {
                    character.attack_select.as_ref().is_none_or(|select| {
                        if origin.ailment != 0 {
                            select.cure_others[0] & u16::from(origin.ailment) != 0
                        } else {
                            select.heal_others[0] != 0
                        }
                    })
                });
            }
            21 => filter(&mut candidates, &|character| {
                host.globals().hero == Some(character.handle)
            }),
            22 => {
                let center = origin.yaw + a as f32 * RAD_PER_DEG;
                let half_angle = ((b as u32) >> 1) as f32 * RAD_PER_DEG;
                filter(&mut candidates, &|character| {
                    angle_difference(direction_to(origin.position, character.position), center)
                        .abs()
                        <= half_angle
                });
            }
            23 => filter(&mut candidates, &|character| character.formation_member),
            24 => filter(&mut candidates, &|character| {
                i32::from(character.modeling_type) == a
            }),
            _ => (), // Retail sub-operation >=25 returns its retained list.
        }
        shared.search.handles = candidates
            .iter()
            .map(|character| character.handle)
            .collect();
        // USA 0x3DD548 writes count entries, even past the sixteen-register
        // allocation. Refuse that unsafe path instead of truncating silently.
        if candidates.len() > shared.r.len() {
            return Err(AiFault::bare(AiFaultKind::RegisterBounds {
                class: 5,
                index: shared.r.len() as u8,
            }));
        }
        shared.r.fill(AiRegister::integer(-1));
        for (register, character) in shared.r.iter_mut().zip(candidates) {
            *register = AiRegister::integer(character.handle as i32);
        }
        Ok(())
    }

    pub(super) fn set_target<H: ComThinkHost>(
        &self,
        mut target: Option<AiCharacter>,
        host: &mut H,
        shared: &mut ComThinkShared,
    ) -> AiResult<()> {
        let me = self.self_character(host)?;
        if self.secondary & DECOY_AWARE != 0 {
            let mut decoys: Vec<_> = host
                .characters()
                .into_iter()
                .filter(|character| {
                    searchable(character, true)
                        && enemy(character, &me)
                        && character.decoy_time.is_some_and(|time| time >= 0.0)
                })
                .collect();
            native_sort(
                &mut decoys,
                |a, b| a.decoy_time.unwrap_or(-1.0) > b.decoy_time.unwrap_or(-1.0),
                false,
            );
            if let Some(decoy) = decoys.first() {
                target = Some(decoy.clone());
            }
        }
        // Native confusion only randomizes an already non-null target.
        if me.ailment == 2 && target.is_some() {
            let candidates: Vec<_> = host
                .characters()
                .into_iter()
                .filter(|character| searchable(character, true) && character.handle != me.handle)
                .collect();
            target = if candidates.is_empty() {
                None
            } else {
                Some(
                    candidates[host.random().draw_modulo(candidates.len() as u32) as usize].clone(),
                )
            };
        }
        shared.r[0] = AiRegister::ZERO;
        // Native IsCanComThinkTarget(NULL) returns true: clearing succeeds.
        if target
            .as_ref()
            .is_none_or(|target| target.can_think_target(true))
        {
            self.emit(
                host,
                AiAction::SetTarget(target.map(|character| character.handle)),
            )?;
            shared.r[0] = AiRegister::integer(1);
        }
        Ok(())
    }

    pub(super) fn check_weak_points<H: ComThinkHost>(
        &mut self,
        host: &mut H,
        shared: &mut ComThinkShared,
        execution: &mut Execution,
    ) -> AiResult<()> {
        let was_decoy_aware = self.secondary & DECOY_AWARE != 0;
        self.secondary &= !DECOY_AWARE;
        for index in 0..4 {
            let point = self.weak_points[index];
            if point.trigger == 0 {
                continue;
            }
            let me = self.self_character(host)?;
            let triggered = match point.trigger {
                1 => {
                    if self.damage_age > 0.0 {
                        false
                    } else if let Some(attacker) = me
                        .last_damage
                        .and_then(|info| info.owner.or(info.other))
                        .and_then(|handle| host.character(handle))
                    {
                        angle_difference(me.yaw, direction_to(me.position, attacker.position)).abs()
                            >= RAD_PER_DEG * (180.0 - 0.5 * point.p1)
                    } else {
                        false
                    }
                }
                2 => {
                    if self.damage_age > 0.0 {
                        false
                    } else if let Some(attacker) = me.last_damage.and_then(|info| info.other) {
                        let mut count = 0i32;
                        let mut attacker_found = false;
                        for character in host.characters().into_iter().filter(|character| {
                            searchable(character, true) && enemy(character, &me)
                        }) {
                            if xyz_distance(character.position, me.position) <= point.p1 {
                                count += 1;
                                attacker_found |= character.handle == attacker;
                            }
                        }
                        attacker_found
                            && count >= i32::from(registers::truncate_u32_bits(point.p2)? as u8)
                    } else {
                        false
                    }
                }
                3 => {
                    me.team != 0xf
                        && host.globals().deleted_by_team[usize::from(me.team)]
                            >= u32::from(registers::truncate_u32_bits(point.p1)? as u8)
                }
                4 => host.characters().into_iter().any(|character| {
                    searchable(&character, false)
                        && enemy(&character, &me)
                        && character.decoy_time.is_some_and(|time| time >= 0.0)
                }),
                _ => false,
            };
            if triggered {
                match point.reaction {
                    1 | 2 => {
                        let ailment = if point.reaction == 1 { 2 } else { 7 };
                        if me.hp_fraction() <= f32::from_bits(0x3e99_999a)
                            && me.ailment != ailment
                            && self
                                .boolean_query(host, AiHostQuery::IsAilmentEffective { ailment })?
                        {
                            self.emit(
                                host,
                                AiAction::SetAilment {
                                    character: me.handle,
                                    ailment,
                                    duration: -1.0,
                                },
                            )?;
                        }
                    }
                    3 => {
                        if !was_decoy_aware {
                            self.clear(true, host, shared, execution)?;
                        }
                        self.secondary |= DECOY_AWARE;
                    }
                    _ => (),
                }
            }
            self.weak_points[index].active = triggered;
            self.weak_points[index].ever_triggered |= triggered;
        }
        Ok(())
    }
}
