//! What the spell scripts ask of the game around them. Positions and
//! directions are in the scripts' own units and axes (x right, y down,
//! z forward); `w` is 1 for points.

/// A character the scripts can name (the caster, party members, targets).
pub type ObjId = u32;

pub trait Host {
    /// Time units this frame (2 at 30 frames a second).
    fn dt(&self) -> f32;

    /// The motion id `obj` last captured; a change ends a cast's wait.
    fn obj_motion(&self, obj: ObjId) -> i32;
    /// Whether `obj`'s current action is an air action.
    fn obj_air_action(&self, obj: ObjId) -> bool;
    /// Whether `obj` is off the ground (or held in the air by its motion).
    fn obj_is_air(&self, obj: ObjId) -> bool;
    fn obj_exists(&self, obj: ObjId) -> bool;
    /// Bit `flag` of `obj`'s state flags.
    fn obj_flag(&self, obj: ObjId, flag: u32) -> bool;
    fn obj_pos(&self, obj: ObjId) -> [f32; 4];
    /// `(sin yaw, 0, cos yaw, yaw)`.
    fn obj_dir(&self, obj: ObjId) -> [f32; 4];
    /// The matrix (rows) of `obj`'s point or bone `bone`.
    fn obj_bone(&mut self, obj: ObjId, bone: u32) -> [[f32; 4]; 4];
    /// `obj`'s own body centre (its target point).
    fn obj_centre(&self, obj: ObjId) -> [f32; 4];
    /// The character `obj` targets now, if any.
    fn obj_target(&self, obj: ObjId) -> Option<ObjId>;
    /// Party member `index` (0 the player).
    fn party(&self, index: i32) -> Option<ObjId>;
    /// Ability bit `bit` of `obj`'s equipped abilities.
    fn ability(&self, obj: ObjId, bit: u32) -> bool;
    /// `obj` takes no hits for `time` units.
    fn star(&mut self, obj: ObjId, time: f32);
    /// Pushes `obj` along `dir` with strength `power`.
    fn hitback(&mut self, obj: ObjId, dir: [f32; 4], power: f32);
    /// The ground below `pos` within `range`, if any.
    fn ground(&self, pos: [f32; 4], range: f32) -> Option<[f32; 4]>;

    /// Starts row `row` of effect table `pax`, on `owner` or at its own
    /// place; 0 when nothing started.
    fn effect_start(&mut self, pax: u32, row: u32, owner: Option<ObjId>) -> u32;
    /// The effect's position, angles and scale (`None` once it is gone).
    fn effect_pos(&self, effect: u32) -> Option<[f32; 4]>;
    fn effect_set_pos(&mut self, effect: u32, pos: [f32; 4]);
    fn effect_set_scale(&mut self, effect: u32, scale: [f32; 4]);
    fn effect_set_angle(&mut self, effect: u32, angle: [f32; 3]);
    fn effect_loop_end(&mut self, effect: u32);
    fn effect_is_alive(&self, effect: u32) -> bool;
    fn effect_is_active(&self, effect: u32) -> bool;
    fn effect_kill(&mut self, effect: u32);
    /// Fades over `time` units, then frees (or kills when `kill`).
    fn effect_fadeout(&mut self, effect: u32, time: f32, kill: bool);

    /// A spell attack of row `(id, sub)` owned by `owner`; 0 when none.
    fn attack_new(&mut self, owner: ObjId, id: u32, group: i32, sub: i32) -> u32;
    /// A second volume sharing `attack`'s owner, group, sub-row and
    /// per-target hits, with row `id`.
    fn attack_dup(&mut self, attack: u32, id: u32) -> u32;
    fn attack_exists(&self, attack: u32) -> bool;
    fn attack_set_radius(&mut self, attack: u32, across: f32, height: f32);
    fn attack_set_pos(&mut self, attack: u32, pos: [f32; 4]);
    fn attack_free(&mut self, attack: u32);
    /// The attack's event flags: 2 struck, 8/0x10 hit a wall, 0x200 clashed.
    fn attack_flags(&self, attack: u32) -> u32;
    /// Enemy attacks it has stopped.
    fn attack_clashes(&self, attack: u32) -> u32;
    /// Its hit sparks come from effect table `pax`.
    fn attack_set_pax(&mut self, attack: u32, pax: u32);
    /// Its hit sparks come from the shared system table.
    fn attack_set_system_pax(&mut self, attack: u32);
    /// Applies the attack to `target` at once (heals).
    fn attack_strike(&mut self, attack: u32, target: ObjId, kind: i32, gauge: i32);
}
