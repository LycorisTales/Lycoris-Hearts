//! Tactics histories. Permanent orders have two history slots; temporary and
//! once orders share one slot. Processing visits every history, including
//! inactive permanent histories.
use crate::actors::ActorId;
use std::{io, mem::size_of};

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TacticsOrder {
    pub id: u8,
    pub sender: ActorId,
    pub target: Option<ActorId>,
    pub lifetime: f32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum TacticsHistoryKind {
    Once,
    Time {
        remaining: f32,
    },
    Think {
        elapsed: f32,
        breach_timer: f32,
        check: TacticsBreachCheck,
    },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum TacticsBreachCheck {
    None,
    AttackToMyTarget { initialized: bool },
    HelpCure { remaining: f32 },
    HelpSupport { previous: i32, accumulated: i32 },
    GoToFar { cursor: usize },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TacticsHistory {
    pub serial: u64,
    pub order: TacticsOrder,
    pub active: bool,
    pub finished: bool,
    pub kind: TacticsHistoryKind,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TacticsActorFacts {
    pub live: bool,
    pub team: u8,
    /// The character's live role, which a leader change rewrites; zero is a
    /// plain member.
    pub role: u8,
    pub controlled_hero: bool,
    pub hp_percent: f32,
    pub ailment: u8,
    /// The last damage record's monotonically updated damage serial.
    pub support_count: Option<u32>,
    pub position: [f32; 3],
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TacticsCommand {
    AbortEffectGroup {
        actor: ActorId,
        group: u8,
    },
    ThinkChanged {
        actor: ActorId,
        order: Option<TacticsOrderKey>,
    },
    ResetBreachInvestigator {
        actor: ActorId,
    },
    DeleteBreachInvestigator {
        actor: ActorId,
    },
    BreachLine {
        actor: ActorId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TacticsOrderKey {
    pub id: u8,
    pub target: Option<ActorId>,
}

pub trait TacticsHost {
    fn actor(&self, actor: ActorId) -> Option<TacticsActorFacts>;
    fn other_team_characters(&self, actor: ActorId) -> Vec<ActorId>;
    fn closest_point(&mut self, actor: ActorId, point: [f32; 3]) -> io::Result<[f32; 3]>;
    fn breach_investigator(&mut self, actor: ActorId) -> io::Result<Option<bool>>;
    fn execute(&mut self, command: TacticsCommand) -> io::Result<()>;
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TacticsUser {
    next_serial: u64,
    /// Oldest to newest, matching the game's first/back traversal.
    pub permanent: Vec<TacticsHistory>,
    pub temporary: Vec<TacticsHistory>,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

impl TacticsHistory {
    fn new(order: TacticsOrder) -> io::Result<Self> {
        if !order.lifetime.is_finite() || order.lifetime < 0.0 {
            return Err(invalid("tactics lifetime is not a native finite value"));
        }
        let kind = if order.lifetime == f32::MAX {
            let check = match order.id {
                1 => TacticsBreachCheck::AttackToMyTarget { initialized: false },
                2 => TacticsBreachCheck::HelpCure { remaining: 1800.0 },
                3 => TacticsBreachCheck::HelpSupport {
                    previous: -1,
                    accumulated: 0,
                },
                5 => TacticsBreachCheck::GoToFar { cursor: 0 },
                _ => TacticsBreachCheck::None,
            };
            TacticsHistoryKind::Think {
                elapsed: 0.0,
                breach_timer: 0.0,
                check,
            }
        } else if order.lifetime > 0.1 {
            TacticsHistoryKind::Time {
                remaining: order.lifetime,
            }
        } else {
            TacticsHistoryKind::Once
        };
        Ok(Self {
            serial: 0,
            order,
            active: false,
            finished: false,
            kind,
        })
    }
    fn activate(&mut self) {
        if !self.active {
            if let TacticsHistoryKind::Time { remaining } = &mut self.kind {
                *remaining = self.order.lifetime;
            }
            self.active = true;
        }
    }
    fn deactivate(&mut self, actor: ActorId, host: &mut impl TacticsHost) -> io::Result<()> {
        match self.kind {
            TacticsHistoryKind::Think { ref check, .. } => {
                if matches!(check, TacticsBreachCheck::AttackToMyTarget { .. }) {
                    host.execute(TacticsCommand::DeleteBreachInvestigator { actor })?;
                }
            }
            _ => host.execute(TacticsCommand::AbortEffectGroup { actor, group: 0xb })?,
        }
        self.active = false;
        Ok(())
    }
    fn process(
        &mut self,
        actor: ActorId,
        sync: f32,
        host: &mut impl TacticsHost,
    ) -> io::Result<()> {
        match &mut self.kind {
            TacticsHistoryKind::Once => self.finished = true,
            TacticsHistoryKind::Time { remaining } => {
                let next = *remaining - sync;
                if next <= 0.0 {
                    self.finished = true;
                } else {
                    *remaining = next;
                }
            }
            TacticsHistoryKind::Think {
                elapsed,
                breach_timer,
                check,
            } => {
                if *elapsed < 1_000_000.0 {
                    *elapsed += sync;
                }
                let owner = host
                    .actor(actor)
                    .ok_or_else(|| invalid("tactics history owner is absent"))?;
                // Breach work is the controlled hero's, and only while its
                // order carries no role.
                if self.active && owner.controlled_hero && owner.role == 0 {
                    if *breach_timer > 0.0 {
                        *breach_timer -= sync;
                    } else {
                        let breached = match check {
                            TacticsBreachCheck::None => false,
                            TacticsBreachCheck::AttackToMyTarget { initialized } => {
                                if *elapsed < 300.0 {
                                    false
                                } else {
                                    if !*initialized {
                                        host.execute(TacticsCommand::ResetBreachInvestigator {
                                            actor,
                                        })?;
                                        *initialized = true;
                                    }
                                    host.breach_investigator(actor)?.unwrap_or(false)
                                }
                            }
                            TacticsBreachCheck::HelpCure { remaining } => {
                                if let Some(target) =
                                    self.order.target.and_then(|target| host.actor(target))
                                {
                                    *remaining -= sync;
                                    if *remaining > 0.0 {
                                        false
                                    } else {
                                        *remaining += 1200.0;
                                        target.hp_percent <= 0.4 || target.ailment != 0
                                    }
                                } else {
                                    // A vanished target ends the order as
                                    // a breach.
                                    self.finished = true;
                                    true
                                }
                            }
                            TacticsBreachCheck::HelpSupport {
                                previous,
                                accumulated,
                            } => {
                                if let Some(target) =
                                    self.order.target.and_then(|target| host.actor(target))
                                {
                                    if let Some(count) = target.support_count {
                                        let count = count.min(i32::MAX as u32) as i32;
                                        if *previous >= 0 {
                                            *accumulated = accumulated
                                                .wrapping_add(count.wrapping_sub(*previous));
                                        }
                                        *previous = count;
                                    }
                                    *accumulated >= 5
                                } else {
                                    self.finished = true;
                                    true
                                }
                            }
                            TacticsBreachCheck::GoToFar { cursor } => {
                                if *elapsed < 300.0 {
                                    false
                                } else {
                                    let targets = host.other_team_characters(actor);
                                    if *cursor >= targets.len() {
                                        *cursor = 0;
                                    }
                                    let target = targets.get(*cursor).copied().ok_or_else(|| invalid("native GoToFar dereferences an empty other-team search"))?;
                                    let point = host.closest_point(target, owner.position)?;
                                    *cursor += 1;
                                    // Breach check: VU0 owner - point, its
                                    // length, then `<= 300` in EE float.
                                    use crate::fall_control::ee;
                                    let delta = std::array::from_fn::<_, 3, _>(|i| {
                                        ee::sub(owner.position[i], point[i])
                                    });
                                    ee::le(
                                        crate::vu0::length([delta[0], delta[1], delta[2]]),
                                        300.0,
                                    )
                                }
                            }
                        };
                        if breached {
                            host.execute(TacticsCommand::BreachLine { actor })?;
                            match check {
                                TacticsBreachCheck::HelpSupport {
                                    previous,
                                    accumulated,
                                } => {
                                    *previous = -1;
                                    *accumulated = 0;
                                }
                                TacticsBreachCheck::AttackToMyTarget { initialized } => {
                                    *initialized = false
                                }
                                _ => {}
                            }
                            *breach_timer = 1200.0;
                        }
                    }
                }
                if matches!(check, TacticsBreachCheck::AttackToMyTarget { .. })
                    && !self
                        .order
                        .target
                        .and_then(|target| host.actor(target))
                        .is_some_and(|target| target.live)
                {
                    self.finished = true;
                }
            }
        }
        Ok(())
    }
}

impl TacticsUser {
    pub fn active_permanent(&self) -> Option<&TacticsHistory> {
        self.permanent.last()
    }
    pub fn active_temporary(&self) -> Option<&TacticsHistory> {
        self.temporary.last()
    }
    pub fn active_think(&self) -> Option<TacticsOrderKey> {
        self.permanent.last().map(|h| TacticsOrderKey {
            id: h.order.id,
            target: h.order.target,
        })
    }
    fn active_identity(&self) -> Option<u64> {
        self.permanent.last().map(|h| h.serial)
    }
    fn remove_one(
        group: &mut Vec<TacticsHistory>,
        index: usize,
        actor: ActorId,
        host: &mut impl TacticsHost,
    ) -> io::Result<()> {
        if index + 1 == group.len() {
            group[index].deactivate(actor, host)?;
        }
        group.remove(index);
        if let Some(active) = group.last_mut() {
            active.activate();
        }
        Ok(())
    }
    pub fn add(
        &mut self,
        actor: ActorId,
        order: TacticsOrder,
        host: &mut impl TacticsHost,
    ) -> io::Result<()> {
        let old = self.active_identity();
        let mut history = TacticsHistory::new(order)?;
        history.serial = self.next_serial;
        self.next_serial = self
            .next_serial
            .checked_add(1)
            .ok_or_else(|| invalid("tactics history serial overflow"))?;
        let (group, capacity) = if order.lifetime == f32::MAX {
            (&mut self.permanent, 2)
        } else {
            (&mut self.temporary, 1)
        };
        if group.len() >= capacity {
            Self::remove_one(group, 0, actor, host)?;
        }
        if let Some(previous) = group.last_mut() {
            previous.deactivate(actor, host)?;
        }
        history.activate();
        group.push(history);
        if old != self.active_identity() {
            host.execute(TacticsCommand::ThinkChanged {
                actor,
                order: self.active_think(),
            })?;
        }
        Ok(())
    }
    pub fn delete(
        &mut self,
        actor: ActorId,
        selector: i32,
        permanent: bool,
        host: &mut impl TacticsHost,
    ) -> io::Result<()> {
        let old = self.active_identity();
        for (is_permanent, group) in [(true, &mut self.permanent), (false, &mut self.temporary)] {
            if selector >= 0 && permanent != is_permanent {
                continue;
            }
            for index in (0..group.len()).rev() {
                if selector < 0 || i32::from(group[index].order.id) == selector {
                    Self::remove_one(group, index, actor, host)?;
                }
            }
        }
        if old != self.active_identity() {
            host.execute(TacticsCommand::ThinkChanged {
                actor,
                order: self.active_think(),
            })?;
        }
        Ok(())
    }
    pub fn process(
        &mut self,
        actor: ActorId,
        sync: f32,
        host: &mut impl TacticsHost,
    ) -> io::Result<()> {
        if !sync.is_finite() || sync < 0.0 {
            return Err(invalid("tactics sync is invalid"));
        }
        let old = self.active_identity();
        for group in [&mut self.permanent, &mut self.temporary] {
            // The first entry is the newest; deleting the active entry may
            // activate the preceding entry before it is processed.
            for index in (0..group.len()).rev() {
                group[index].process(actor, sync, host)?;
                if group[index].finished {
                    Self::remove_one(group, index, actor, host)?;
                }
            }
        }
        if old != self.active_identity() {
            host.execute(TacticsCommand::ThinkChanged {
                actor,
                order: self.active_think(),
            })?;
        }
        Ok(())
    }
    pub fn character_deleted(&mut self, deleted: ActorId) {
        for history in self.permanent.iter_mut().chain(&mut self.temporary) {
            if history.order.target == Some(deleted) {
                history.order.target = None;
            }
        }
    }
    pub fn retained_bytes(&self) -> usize {
        (self.permanent.capacity() + self.temporary.capacity()) * size_of::<TacticsHistory>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.next_serial as u32);
        fold((self.next_serial >> 32) as u32);
        for group in [&self.permanent, &self.temporary] {
            fold(group.len() as u32);
            for h in group {
                fold(h.serial as u32);
                fold((h.serial >> 32) as u32);
                fold(u32::from(h.order.id));
                fold_actor(h.order.sender, fold);
                fold_optional_actor(h.order.target, fold);
                fold(h.order.lifetime.to_bits());
                fold(u32::from(h.active));
                fold(u32::from(h.finished));
                match &h.kind {
                    TacticsHistoryKind::Once => fold(0),
                    TacticsHistoryKind::Time { remaining } => {
                        fold(1);
                        fold(remaining.to_bits());
                    }
                    TacticsHistoryKind::Think {
                        elapsed,
                        breach_timer,
                        check,
                    } => {
                        fold(2);
                        fold(elapsed.to_bits());
                        fold(breach_timer.to_bits());
                        match check {
                            TacticsBreachCheck::None => fold(0),
                            TacticsBreachCheck::AttackToMyTarget { initialized } => {
                                fold(1);
                                fold(u32::from(*initialized));
                            }
                            TacticsBreachCheck::HelpCure { remaining } => {
                                fold(2);
                                fold(remaining.to_bits());
                            }
                            TacticsBreachCheck::HelpSupport {
                                previous,
                                accumulated,
                            } => {
                                fold(3);
                                fold(*previous as u32);
                                fold(*accumulated as u32);
                            }
                            TacticsBreachCheck::GoToFar { cursor } => {
                                fold(4);
                                fold(*cursor as u32);
                            }
                        }
                    }
                }
            }
        }
    }
}
fn fold_actor(actor: ActorId, fold: &mut impl FnMut(u32)) {
    fold(u32::from(actor.index));
    fold(actor.generation);
}
fn fold_optional_actor(actor: Option<ActorId>, fold: &mut impl FnMut(u32)) {
    fold(u32::from(actor.is_some()));
    if let Some(actor) = actor {
        fold_actor(actor, fold);
    }
}

/// Reply priorities keep the first recipient on ties.
pub fn reply_for(result: i32) -> Option<(u16, u8)> {
    match result {
        0 => Some((0xcc, 1)),
        -2 => Some((0xca, 2)),
        -3 => Some((0xda, 3)),
        -4 => Some((0xcb, 3)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Host {
        commands: Vec<TacticsCommand>,
    }
    impl TacticsHost for Host {
        fn actor(&self, _: ActorId) -> Option<TacticsActorFacts> {
            Some(TacticsActorFacts {
                live: true,
                ..Default::default()
            })
        }
        fn other_team_characters(&self, _: ActorId) -> Vec<ActorId> {
            Vec::new()
        }
        fn closest_point(&mut self, _: ActorId, point: [f32; 3]) -> io::Result<[f32; 3]> {
            Ok(point)
        }
        fn breach_investigator(&mut self, _: ActorId) -> io::Result<Option<bool>> {
            Ok(None)
        }
        fn execute(&mut self, command: TacticsCommand) -> io::Result<()> {
            self.commands.push(command);
            Ok(())
        }
    }
    fn actor() -> ActorId {
        ActorId {
            index: 0,
            generation: 1,
        }
    }
    fn order(id: u8, lifetime: f32) -> TacticsOrder {
        TacticsOrder {
            id,
            lifetime,
            sender: actor(),
            target: None,
        }
    }
    #[test]
    fn permanent_history_retains_two_and_restores_previous() {
        let mut user = TacticsUser::default();
        let mut host = Host::default();
        for id in [4, 6, 7] {
            user.add(actor(), order(id, f32::MAX), &mut host).unwrap();
        }
        assert_eq!(
            user.permanent
                .iter()
                .map(|h| h.order.id)
                .collect::<Vec<_>>(),
            [6, 7]
        );
        user.delete(actor(), 7, true, &mut host).unwrap();
        assert_eq!(user.active_think().unwrap().id, 6);
        assert!(user.permanent[0].active);
    }
    #[test]
    fn temporary_and_once_share_one_slot_and_abort_only_their_group() {
        let mut user = TacticsUser::default();
        let mut host = Host::default();
        user.add(actor(), order(13, 60.0), &mut host).unwrap();
        user.process(actor(), 59.0, &mut host).unwrap();
        assert_eq!(user.temporary.len(), 1);
        user.add(actor(), order(8, 0.0), &mut host).unwrap();
        user.process(actor(), 1.0, &mut host).unwrap();
        assert!(user.temporary.is_empty());
        assert_eq!(
            host.commands
                .iter()
                .filter(|c| matches!(c, TacticsCommand::AbortEffectGroup { group: 0xb, .. }))
                .count(),
            2
        );
    }
    #[test]
    fn duplicate_orders_are_distinct_history_entries() {
        let mut user = TacticsUser::default();
        let mut host = Host::default();
        for _ in 0..2 {
            user.add(actor(), order(4, f32::MAX), &mut host).unwrap();
        }
        assert_eq!(user.permanent.len(), 2);
        user.delete(actor(), 4, true, &mut host).unwrap();
        assert!(user.permanent.is_empty());
    }
    #[test]
    fn deleting_target_only_clears_the_retained_reference() {
        let mut user = TacticsUser::default();
        let mut host = Host::default();
        let mut next = order(1, f32::MAX);
        next.target = Some(actor());
        user.add(actor(), next, &mut host).unwrap();
        user.character_deleted(actor());
        user.process(actor(), 1.0, &mut host).unwrap();
        assert!(user.permanent.is_empty());
    }
    /// A host whose only known character is the owner, so an order's target
    /// is always gone.
    struct Alone {
        owner: TacticsActorFacts,
        commands: Vec<TacticsCommand>,
    }
    impl TacticsHost for Alone {
        fn actor(&self, id: ActorId) -> Option<TacticsActorFacts> {
            (id == actor()).then_some(self.owner)
        }
        fn other_team_characters(&self, _: ActorId) -> Vec<ActorId> {
            Vec::new()
        }
        fn closest_point(&mut self, _: ActorId, point: [f32; 3]) -> io::Result<[f32; 3]> {
            Ok(point)
        }
        fn breach_investigator(&mut self, _: ActorId) -> io::Result<Option<bool>> {
            Ok(None)
        }
        fn execute(&mut self, command: TacticsCommand) -> io::Result<()> {
            self.commands.push(command);
            Ok(())
        }
    }
    fn alone(role: u8) -> Alone {
        Alone {
            owner: TacticsActorFacts {
                live: true,
                role,
                controlled_hero: true,
                ..Default::default()
            },
            commands: Vec::new(),
        }
    }
    fn help_order(id: u8) -> TacticsOrder {
        TacticsOrder {
            target: Some(ActorId {
                index: 1,
                generation: 1,
            }),
            ..order(id, f32::MAX)
        }
    }
    fn breach_lines(host: &Alone) -> usize {
        host.commands
            .iter()
            .filter(|command| matches!(command, TacticsCommand::BreachLine { .. }))
            .count()
    }
    /// The cure and support orders end as a breach when their target is gone.
    #[test]
    fn a_help_order_whose_target_is_gone_ends_as_a_breach() {
        for id in [2, 3] {
            let mut user = TacticsUser::default();
            let mut host = alone(0);
            user.add(actor(), help_order(id), &mut host).unwrap();
            user.process(actor(), 1.0, &mut host).unwrap();
            assert_eq!(breach_lines(&host), 1, "order {id}");
            assert!(user.permanent.is_empty(), "order {id}");
        }
    }
    /// A hero whose order carries a role does no breach work at all, so the
    /// same order stays and says nothing.
    #[test]
    fn a_hero_with_a_role_does_no_breach_work() {
        for id in [2, 3] {
            let mut user = TacticsUser::default();
            let mut host = alone(1);
            user.add(actor(), help_order(id), &mut host).unwrap();
            user.process(actor(), 1.0, &mut host).unwrap();
            assert_eq!(breach_lines(&host), 0, "order {id}");
            assert_eq!(user.permanent.len(), 1, "order {id}");
        }
    }
}
