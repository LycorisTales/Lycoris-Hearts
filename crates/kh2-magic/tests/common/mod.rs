//! A recording host for the script tests.
#![allow(dead_code)]

use kh2_magic::{Host, ObjId};
use std::collections::BTreeMap;

pub const CASTER: ObjId = 1;
pub const ENEMY: ObjId = 2;

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    EffectStart {
        pax: u32,
        row: u32,
        owner: Option<ObjId>,
        id: u32,
    },
    EffectPos {
        id: u32,
        pos: [f32; 4],
    },
    EffectScale {
        id: u32,
        scale: [f32; 4],
    },
    EffectLoopEnd(u32),
    EffectKill(u32),
    EffectFade {
        id: u32,
        time: f32,
    },
    AttackNew {
        id: u32,
        row: u32,
        sub: i32,
    },
    AttackDup {
        id: u32,
        of: u32,
        row: u32,
    },
    AttackRadius {
        id: u32,
        across: f32,
        height: f32,
    },
    AttackPos {
        id: u32,
        pos: [f32; 4],
    },
    AttackFree(u32),
    Strike {
        attack: u32,
        target: ObjId,
    },
    Hitback {
        power: f32,
        dir: [f32; 4],
    },
    Star(f32),
}

#[derive(Debug, Clone)]
pub struct Effect {
    pub pos: [f32; 4],
    /// Frames left before it ends on its own (`None`: never).
    pub life: Option<u32>,
    pub alive: bool,
}

#[derive(Default)]
pub struct Mock {
    pub frame: u32,
    pub motion: i32,
    pub air: bool,
    pub target: Option<ObjId>,
    pub caster_pos: [f32; 4],
    pub enemy_pos: [f32; 4],
    pub ground_y: Option<f32>,
    pub abilities: Vec<u32>,
    /// The party after the caster (index 1 on), standing on the caster.
    pub party: Vec<ObjId>,
    pub effects: BTreeMap<u32, Effect>,
    /// How long new effects of a row last, by row.
    pub effect_life: BTreeMap<u32, u32>,
    pub attacks: BTreeMap<u32, (u32, i32)>,
    pub clashes: BTreeMap<u32, u32>,
    pub next: u32,
    /// (frame, event).
    pub log: Vec<(u32, Event)>,
}

impl Mock {
    pub fn new() -> Self {
        Self {
            motion: 56,
            caster_pos: [0.0, 0.0, 0.0, 1.0],
            enemy_pos: [0.0, 0.0, 500.0, 1.0],
            next: 100,
            ..Self::default()
        }
    }

    fn note(&mut self, e: Event) {
        self.log.push((self.frame, e));
    }

    /// Ages the effects one frame (2 units).
    pub fn tick(&mut self) {
        self.frame += 1;
        for e in self.effects.values_mut() {
            if let Some(life) = e.life.as_mut() {
                *life = life.saturating_sub(2);
                if *life == 0 {
                    e.alive = false;
                }
            }
        }
    }

    pub fn events(&self) -> impl Iterator<Item = &(u32, Event)> {
        self.log.iter()
    }
}

impl Host for Mock {
    fn dt(&self) -> f32 {
        2.0
    }
    fn obj_motion(&self, _: ObjId) -> i32 {
        self.motion
    }
    fn obj_air_action(&self, _: ObjId) -> bool {
        self.air
    }
    fn obj_is_air(&self, _: ObjId) -> bool {
        self.air
    }
    fn obj_exists(&self, obj: ObjId) -> bool {
        obj == CASTER || obj == ENEMY || self.party.contains(&obj)
    }
    fn obj_flag(&self, _: ObjId, _: u32) -> bool {
        false
    }
    fn obj_pos(&self, obj: ObjId) -> [f32; 4] {
        if obj == ENEMY {
            self.enemy_pos
        } else {
            self.caster_pos
        }
    }
    fn obj_dir(&self, _: ObjId) -> [f32; 4] {
        [0.0, 0.0, 1.0, 0.0]
    }
    fn obj_bone(&mut self, obj: ObjId, _: u32) -> [[f32; 4]; 4] {
        let p = self.obj_pos(obj);
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            p,
        ]
    }
    fn obj_centre(&self, obj: ObjId) -> [f32; 4] {
        let p = self.obj_pos(obj);
        [p[0], p[1] - 90.0, p[2], 1.0]
    }
    fn obj_target(&self, _: ObjId) -> Option<ObjId> {
        self.target
    }
    fn party(&self, index: i32) -> Option<ObjId> {
        match usize::try_from(index).ok()? {
            0 => Some(CASTER),
            i => self.party.get(i - 1).copied(),
        }
    }
    fn ability(&self, _: ObjId, bit: u32) -> bool {
        self.abilities.contains(&bit)
    }
    fn star(&mut self, _: ObjId, time: f32) {
        self.note(Event::Star(time));
    }
    fn hitback(&mut self, _: ObjId, dir: [f32; 4], power: f32) {
        self.note(Event::Hitback { power, dir });
    }
    fn ground(&self, pos: [f32; 4], range: f32) -> Option<[f32; 4]> {
        let y = self.ground_y?;
        (y >= pos[1] && y <= pos[1] + range).then_some([pos[0], y, pos[2], 1.0])
    }
    fn effect_start(&mut self, pax: u32, row: u32, owner: Option<ObjId>) -> u32 {
        self.next += 1;
        let id = self.next;
        let pos = owner.map_or([0.0, 0.0, 0.0, 1.0], |o| self.obj_pos(o));
        let life = self.effect_life.get(&row).copied();
        self.effects.insert(
            id,
            Effect {
                pos,
                life,
                alive: true,
            },
        );
        self.note(Event::EffectStart {
            pax,
            row,
            owner,
            id,
        });
        id
    }
    fn effect_pos(&self, effect: u32) -> Option<[f32; 4]> {
        self.effects.get(&effect).map(|e| e.pos)
    }
    fn effect_set_pos(&mut self, effect: u32, pos: [f32; 4]) {
        if let Some(e) = self.effects.get_mut(&effect) {
            e.pos = pos;
        }
        self.note(Event::EffectPos { id: effect, pos });
    }
    fn effect_set_scale(&mut self, effect: u32, scale: [f32; 4]) {
        self.note(Event::EffectScale { id: effect, scale });
    }
    fn effect_set_angle(&mut self, _: u32, _: [f32; 3]) {}
    fn effect_loop_end(&mut self, effect: u32) {
        self.note(Event::EffectLoopEnd(effect));
    }
    fn effect_is_alive(&self, effect: u32) -> bool {
        self.effects.get(&effect).is_some_and(|e| e.alive)
    }
    fn effect_is_active(&self, effect: u32) -> bool {
        self.effect_is_alive(effect)
    }
    fn effect_kill(&mut self, effect: u32) {
        if let Some(e) = self.effects.get_mut(&effect) {
            e.alive = false;
        }
        self.note(Event::EffectKill(effect));
    }
    fn effect_fadeout(&mut self, effect: u32, time: f32, _: bool) {
        if let Some(e) = self.effects.get_mut(&effect) {
            e.life = Some(time.max(0.0) as u32);
        }
        self.note(Event::EffectFade { id: effect, time });
    }
    fn attack_new(&mut self, _: ObjId, id: u32, _: i32, sub: i32) -> u32 {
        self.next += 1;
        let handle = self.next;
        self.attacks.insert(handle, (id, sub));
        self.note(Event::AttackNew {
            id: handle,
            row: id,
            sub,
        });
        handle
    }
    fn attack_dup(&mut self, attack: u32, id: u32) -> u32 {
        self.next += 1;
        let handle = self.next;
        let sub = self.attacks.get(&attack).map_or(0, |a| a.1);
        self.attacks.insert(handle, (id, sub));
        self.note(Event::AttackDup {
            id: handle,
            of: attack,
            row: id,
        });
        handle
    }
    fn attack_exists(&self, attack: u32) -> bool {
        self.attacks.contains_key(&attack)
    }
    fn attack_set_radius(&mut self, attack: u32, across: f32, height: f32) {
        self.note(Event::AttackRadius {
            id: attack,
            across,
            height,
        });
    }
    fn attack_set_pos(&mut self, attack: u32, pos: [f32; 4]) {
        self.note(Event::AttackPos { id: attack, pos });
    }
    fn attack_free(&mut self, attack: u32) {
        self.attacks.remove(&attack);
        self.note(Event::AttackFree(attack));
    }
    fn attack_flags(&self, _: u32) -> u32 {
        0
    }
    fn attack_clashes(&self, attack: u32) -> u32 {
        self.clashes.get(&attack).copied().unwrap_or(0)
    }
    fn attack_set_pax(&mut self, _: u32, _: u32) {}
    fn attack_set_system_pax(&mut self, _: u32) {}
    fn attack_strike(&mut self, attack: u32, target: ObjId, _: i32, _: i32) {
        self.note(Event::Strike { attack, target });
    }
}
