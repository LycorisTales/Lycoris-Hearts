/// A priority-bearing native request row (`+354` or `+364`). The lasting row
/// has no priority byte that `GetNext` reads.
pub type PriorityRequest<T> = (u8, T);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestSource {
    Immediate,
    Lasting,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Selected<T> {
    pub source: RequestSource,
    pub request: T,
    /// `GetNext` clears `+36C` before processor selection for force flag 1.
    pub clear_direct_count: bool,
}

pub fn admit_immediate<T>(row: &mut Option<PriorityRequest<T>>, priority: u8, request: T) -> bool {
    if row.as_ref().is_some_and(|(old, _)| priority < *old) {
        return false;
    }
    *row = Some((priority, request));
    true
}

pub fn ez_active_slot(slots: &[Option<u32>], request: u8) -> Option<(u8, u32)> {
    let (kind, occurrence) = match request {
        0x00..=0x10 => (1, 0),
        0x11..=0x3b => (3, 0),
        0x3c..=0x41 => (3, 1),
        _ => return None,
    };
    let mut remaining = occurrence;
    let mut last = None;
    for (index, set) in slots.iter().copied().enumerate() {
        if let Some(set) = set.filter(|set| set >> 10 == kind) {
            let slot = u8::try_from(index).ok()?;
            last = Some((slot, set));
            if remaining == 0 {
                return last;
            }
            remaining -= 1;
        }
    }
    last
}

pub fn active_resolution(
    active_slot: u8,
    slots: &[Option<u32>],
    motion: u8,
    group: u8,
) -> Option<crate::animation_driver::EzResolution> {
    let set = slots.get(usize::from(active_slot)).copied().flatten()?;
    let (processor, stride) = match set >> crate::animation_driver::ANIM_KIND_SHIFT {
        1 => (crate::animation_driver::EzProcessor::Field, 30),
        3 => (crate::animation_driver::EzProcessor::Battle, 50),
        _ => return None,
    };
    Some(crate::animation_driver::EzResolution {
        processor,
        motion,
        group,
        index: u32::from(group) * stride + u32::from(motion),
        set,
        slot: active_slot,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BattleMotionPlan {
    pub row: crate::complement::TransitionRow,
    pub group: u8,
    pub repeats: i32,
}

const fn battle_row(
    start_motion: u8,
    blend_flags: u8,
    blend_frames: u8,
) -> crate::complement::TransitionRow {
    crate::complement::TransitionRow {
        start_motion,
        blend_flags,
        blend_frames,
    }
}

const BATTLE_TRANSITIONS: [[crate::complement::TransitionRow; 3]; 8] = [
    [
        battle_row(1, 0, 0),
        battle_row(3, 0, 0),
        battle_row(7, 1, 10),
    ],
    [
        battle_row(1, 1, 10),
        battle_row(2, 0, 0),
        battle_row(7, 2, 10),
    ],
    [
        battle_row(1, 2, 10),
        battle_row(2, 1, 4),
        battle_row(7, 2, 10),
    ],
    [
        battle_row(6, 4, 0),
        battle_row(4, 5, 4),
        battle_row(7, 2, 10),
    ],
    [
        battle_row(5, 4, 0),
        battle_row(3, 5, 4),
        battle_row(7, 2, 10),
    ],
    [
        battle_row(0, 0, 0),
        battle_row(0, 0, 0),
        battle_row(7, 2, 10),
    ],
    [
        battle_row(0, 0, 0),
        battle_row(0, 0, 0),
        battle_row(7, 2, 10),
    ],
    [
        battle_row(0, 0, 0),
        battle_row(0, 0, 0),
        battle_row(7, 10, 10),
    ],
];

pub fn battle_motion_plan(
    now: u8,
    now_group: u8,
    wanted: u8,
    group: u8,
    flags: u8,
    finished: bool,
) -> Option<BattleMotionPlan> {
    let current = usize::from(now);
    if current >= BATTLE_TRANSITIONS.len() {
        return None;
    }
    let (row, group) = if finished {
        let (successor, successor_group) = match now {
            0 | 1 => return None,
            2 | 4 => (3, now_group),
            3 => (4, now_group),
            5..=7 => (1, 0),
            _ => return None,
        };
        (battle_row(successor, 0, 0), successor_group)
    } else {
        if !(1..=3).contains(&wanted) {
            return None;
        }

        let table = if flags & 1 != 0 { 0 } else { current };
        let row = BATTLE_TRANSITIONS[table][usize::from(wanted - 1)];

        if (2..=6).contains(&now) && now_group == group && wanted == 2 && flags & 1 == 0 {
            return None;
        }
        (row, group)
    };
    if row.start_motion == 0 {
        return None;
    }
    if !finished
        && row.start_motion == now
        && group == now_group
        && flags & 1 == 0
        && row.blend_flags & 8 == 0
    {
        return None;
    }

    let repeats = if row.start_motion <= 1 || flags & 0x80 != 0 {
        -1
    } else {
        0
    };
    Some(BattleMotionPlan {
        row,
        group,
        repeats,
    })
}

pub fn get_next<T: Copy>(
    immediate: &mut Option<PriorityRequest<T>>,
    lasting: Option<T>,
    deferred: &mut Option<PriorityRequest<T>>,
    counter: f32,
    flags: impl Fn(T) -> u8,
) -> Option<Selected<T>> {
    if counter < 0.0 {
        if let Some((priority, request)) = *immediate {
            if flags(request) & 0x10 != 0 && priority > deferred.as_ref().map_or(0, |(old, _)| *old)
            {
                *deferred = Some((priority, request));
            }
        }
        return None;
    }

    if let Some((priority, request)) = deferred.take() {
        if priority > immediate.as_ref().map_or(0, |(old, _)| *old) {
            *immediate = Some((priority, request));
        }
    }
    let (source, request) = match *immediate {
        Some((_, request)) => (RequestSource::Immediate, request),
        None => (RequestSource::Lasting, lasting?),
    };
    Some(Selected {
        source,
        request,
        clear_direct_count: flags(request) & 1 != 0,
    })
}

#[cfg(test)]
#[path = "../tests/unit/animation_request_scheduler/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/animation_request_scheduler/runtime_tests.rs"]
mod runtime_tests;
