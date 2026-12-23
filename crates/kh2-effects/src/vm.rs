//! The particle interpreter: one effect instance running a PDT.
//!
//! Every frame the game calls [`Instance::calc_tick`] then
//! [`Instance::draw_tick`]. Parts are spawned per entry, run their items'
//! programs against a byte-addressed state block, advance 0x1000 per tick,
//! loop and die by their entry's frame numbers.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::dpd::{Dpd, Shape, Tex0, Vsf};
use crate::emit::Birth;
use crate::math::{self, IDENTITY, Mat4, Vec4};
use crate::model::Model;
use crate::particles::Emitter;
use crate::pdt::{FRAME_INFINITE, FRAME_ONE, Item, Pdt};
use crate::programs::{self, Ctx};
use crate::read::i32_at;
use crate::render::ModelDraw;
use crate::rng::Rng;
use crate::screen::ScreenDraw;
use crate::shape::ShapeDraw;
use crate::table::PROGRAMS;
use crate::trail::Locus;

pub type PartId = usize;

/// A program slot of the game's program table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Slot {
    Calc = 1,
    Draw = 3,
    ManagerInit = 4,
    ManagerCalc = 5,
    ManagerDraw = 6,
    Construct = 7,
    Reset = 8,
    Destroy = 9,
}

/// Program table name of an id, if the id is in the table.
pub fn program_name(id: u32) -> Option<&'static str> {
    PROGRAMS.get(id as usize).map(|p| p.0)
}

/// Whether a program id fills a slot.
pub fn has_slot(id: u32, slot: Slot) -> bool {
    PROGRAMS
        .get(id as usize)
        .is_some_and(|p| p.1 >> slot as u16 & 1 != 0)
}

/// Programs whose calc is left out while a looping part fast-forwards.
fn skipped_in_fast_forward(id: u32) -> bool {
    matches!(id, 201 | 208 | 241)
}

/// What the draw slots ask the renderer to draw.
#[derive(Clone, Debug, PartialEq)]
pub enum DrawRequest {
    /// A shape frame's sprites, in view space.
    Shape(ShapeDraw),
    /// A finished model draw (the weapon trail and the other model programs).
    Model(ModelDraw),
    /// A model drawn with a frame buffer as its texture.
    Screen(ScreenDraw),
    /// A draw program that is not ported yet, with the part's draw matrix.
    Unported {
        program: u32,
        entry: usize,
        item: usize,
        part: PartId,
        matrix: Mat4,
    },
}

/// A program slot that ran but is not ported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Unported {
    pub program: u32,
    pub slot: Slot,
}

#[derive(Clone, Debug)]
pub struct Part {
    pub next: Option<PartId>,
    /// The emitting part, for parts born by an emitter.
    pub parent: Option<PartId>,
    pub group: usize,
    /// Frame counter in 1/4096 units.
    pub frame: i32,
    /// Local matrix (part+0x10) and draw matrix (part+0x50).
    pub local: Mat4,
    pub draw: Mat4,
    pub word90: u32,
    pub word94: u32,
    /// Skips this tick's frame advance (part+0x9c); set for emitted parts.
    pub skip: bool,
    /// Set when the part looped (part+0x9d).
    pub looped: bool,
    /// Restart at frame 0 on the next pass (part+0x9e).
    pub restart: bool,
    /// Variable block (part+0xa0), addressed by the items' variable offsets.
    pub state: Vec<u8>,
    /// Body offset of each item's current record.
    pub records: Vec<u32>,
    /// Sample buffers the trail program allocates, per item.
    pub history: Vec<Option<Vec<Locus>>>,
    /// Vertices a morph program left for this part's later draws and
    /// emitters (part+0x90).
    pub(crate) vertices: Option<Vec<[i16; 3]>>,
    /// Particle pools of the burst program, per item.
    pub(crate) emitters: Vec<Option<Box<Emitter>>>,
    /// Ribbon program state, per item.
    pub(crate) ribbons: Vec<Option<Box<crate::shipoly::State>>>,
}

/// Parts of one entry (the manager's 16-byte group rows).
#[derive(Clone, Debug)]
pub struct Group {
    pub entry: usize,
    pub first: Option<PartId>,
    /// Manager frame at which the entry spawns; 0x7fffffff once spawned.
    pub start: i32,
    pub count: u16,
    pub index: u8,
}

/// The camera and effect transforms the matrix programs read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scene {
    /// Effect to world.
    pub world: Mat4,
    /// World to view.
    pub view: Mat4,
    /// View to screen; identity keeps draw matrices in view space.
    pub proj: Mat4,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            world: IDENTITY,
            view: IDENTITY,
            proj: IDENTITY,
        }
    }
}

/// Matrices derived from a [`Scene`] the way the game prepares them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frames {
    pub world: Mat4,
    pub view: Mat4,
    pub proj: Mat4,
    /// world · view.
    pub world_view: Mat4,
    /// world · view · proj.
    pub world_view_proj: Mat4,
    /// view · proj (world positions to clip space).
    pub view_proj: Mat4,
    /// Camera-facing rotation about the effect's up axis, at the effect's view position.
    pub billboard_y: Mat4,
    pub billboard_y_proj: Mat4,
    /// Lengths of the world matrix's first three rows.
    pub scale: [f32; 3],
    pub position: [f32; 4],
}

impl Frames {
    pub fn new(s: &Scene) -> Self {
        let world_view = math::mul(&s.view, &s.world);
        let world_view_proj = math::mul(&s.proj, &world_view);
        let u = math::normalize3(&[world_view[1][0], world_view[1][1], world_view[1][2], 0.0]);
        let r0 = math::normalize3(&[u[1], -u[0], 0.0, 0.0]);
        let r2 = math::normalize3(&math::cross(&r0, &u));
        let billboard_y = [r0, u, r2, world_view[3]];
        let mut scale = [0.0; 3];
        for (i, sc) in scale.iter_mut().enumerate() {
            let l = math::len_sq3(&s.world[i]);
            *sc = if 0.0 < l { l.sqrt() } else { 0.0 };
        }
        Self {
            world: s.world,
            view: s.view,
            proj: s.proj,
            world_view,
            world_view_proj,
            view_proj: math::mul(&s.proj, &s.view),
            billboard_y,
            billboard_y_proj: math::mul(&s.proj, &billboard_y),
            scale,
            position: s.world[3],
        }
    }
}

/// What every effect of one DPD shares, read once: its PDTs, models,
/// shapes, vertex sets and own texture registers.
#[derive(Clone, Debug)]
pub struct DpdAssets {
    pub pdts: Vec<Arc<Pdt>>,
    pub models: Vec<Model>,
    pub shapes: Arc<Vec<Shape>>,
    pub vsfs: Arc<Vec<Option<Vsf>>>,
    pub own_textures: Vec<Tex0>,
}

impl DpdAssets {
    pub fn new(dpd: &Dpd) -> Self {
        Self {
            pdts: dpd.pdts.iter().cloned().map(Arc::new).collect(),
            models: dpd.models.clone(),
            shapes: Arc::new(dpd.shapes.clone()),
            vsfs: Arc::new(dpd.vsfs.iter().map(|v| Vsf::parse(v).ok()).collect()),
            own_textures: dpd.textures.iter().map(|t| t.tex0).collect(),
        }
    }
}

/// Fields (1/60 s) one effect step takes.
pub const FIELDS_PER_STEP: f32 = 2.0;

/// One running effect (the game's part manager).
#[derive(Clone, Debug)]
pub struct Instance {
    pdt: Arc<Pdt>,
    pub groups: Vec<Group>,
    parts: Vec<Option<Part>>,
    free: Vec<PartId>,
    head: Option<PartId>,
    /// Manager frame and the previous one.
    pub frame: i32,
    pub prev_frame: i32,
    /// The PDT's loop bit: the effect runs until ended.
    pub looping: bool,
    /// End requested: loops stop and parts die at their total.
    pub ending: bool,
    /// Global pause: programs, records and frames hold.
    pub paused: bool,
    /// This manager's stop mask is set: same effect as `paused`.
    pub stopped: bool,
    /// Elapsed time, in 1/60 s fields, not yet taken by a step.
    pub pace: f32,
    pub rng: Rng,
    /// State of the C library's `rand` (64-bit LCG, starts at 1).
    pub crand: u64,
    /// Colour multiplier the Color program applies (1.0 each).
    pub colour: [f32; 4],
    /// Grey-scale colour output.
    pub monochrome: bool,
    frames: Frames,
    /// Scratch target of random programs aimed at variable -1.
    pub scratch: [u8; 16],
    /// Matrix the SMatrix program selected: part and state offset.
    pub s_matrix: Option<(PartId, i32)>,
    /// Set while a looping part replays ticks to its loop start.
    fast_forward: bool,
    unported: BTreeSet<Unported>,
    errors: Vec<String>,
    draws: Vec<DrawRequest>,
    models: Vec<Model>,
    shapes: Arc<Vec<Shape>>,
    /// The DPD's vertex sets: model slot and vertex indices.
    vsfs: Arc<Vec<Option<Vsf>>>,
    own_textures: Vec<Tex0>,
    locus: Option<Locus>,
    /// Effect position the trail last moved to its newest base sample.
    pub anchor: Option<Vec4>,
}

impl Instance {
    pub fn new(pdt: Arc<Pdt>) -> Self {
        let groups = pdt
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| Group {
                entry: i,
                first: None,
                start: e.start,
                count: 0,
                index: i as u8,
            })
            .collect();
        let mut s = Self {
            looping: pdt.loops(),
            pdt,
            groups,
            parts: Vec::new(),
            free: Vec::new(),
            head: None,
            frame: 0,
            prev_frame: 0,
            ending: false,
            paused: false,
            stopped: false,
            pace: 0.0,
            rng: Rng::default(),
            crand: 1,
            colour: [1.0; 4],
            monochrome: false,
            frames: Frames::new(&Scene::default()),
            scratch: [0; 16],
            s_matrix: None,
            fast_forward: false,
            unported: BTreeSet::new(),
            errors: Vec::new(),
            draws: Vec::new(),
            models: Vec::new(),
            shapes: Arc::new(Vec::new()),
            vsfs: Arc::new(Vec::new()),
            own_textures: Vec::new(),
            locus: None,
            anchor: None,
        };
        let unknown: Vec<u32> = s
            .pdt
            .entries
            .iter()
            .flat_map(|e| e.items.iter().map(|i| i.program))
            .filter(|&p| program_name(p).is_none())
            .collect();
        for program in unknown {
            s.unported.insert(Unported {
                program,
                slot: Slot::Calc,
            });
        }
        s.manager_hooks(Slot::ManagerInit);
        s
    }

    /// An effect with its DPD's models and textures, which the model
    /// programs need. Each instance keeps its own copy of the models.
    pub fn from_dpd(dpd: &Dpd, pdt: usize) -> Option<Self> {
        let mut s = Self::new(Arc::new(dpd.pdts.get(pdt)?.clone()));
        s.models = dpd.models.clone();
        s.shapes = Arc::new(dpd.shapes.clone());
        s.vsfs = Arc::new(dpd.vsfs.iter().map(|v| Vsf::parse(v).ok()).collect());
        s.own_textures = dpd.textures.iter().map(|t| t.tex0).collect();
        Some(s)
    }

    /// The same from a DPD's assets read once: only the models are copied.
    pub fn from_assets(assets: &DpdAssets, pdt: usize) -> Option<Self> {
        let mut s = Self::new(Arc::clone(assets.pdts.get(pdt)?));
        s.models = assets.models.clone();
        s.shapes = Arc::clone(&assets.shapes);
        s.vsfs = Arc::clone(&assets.vsfs);
        s.own_textures = assets.own_textures.clone();
        Some(s)
    }

    /// Shapes, vertex sets and models for the program tests.
    #[cfg(test)]
    pub(crate) fn set_assets(
        &mut self,
        shapes: Vec<Shape>,
        vsfs: Vec<Option<Vsf>>,
        models: Vec<Model>,
    ) {
        self.shapes = Arc::new(shapes);
        self.vsfs = Arc::new(vsfs);
        self.models = models;
    }

    /// The models as the programs left them.
    pub fn models(&self) -> &[Model] {
        &self.models
    }

    /// This frame's weapon base and tip, in world space (w = 1). Set it
    /// before each tick while the weapon has a trail; the trail neither
    /// updates nor draws without it.
    pub fn set_locus(&mut self, base: [f32; 3], tip: [f32; 3]) {
        self.locus = Some([
            [base[0], base[1], base[2], 1.0],
            [tip[0], tip[1], tip[2], 1.0],
        ]);
    }

    /// The same with the four components the bone sampling produced.
    pub fn set_locus4(&mut self, locus: Locus) {
        self.locus = Some(locus);
    }

    pub fn clear_locus(&mut self) {
        self.locus = None;
    }

    pub fn locus(&self) -> Option<Locus> {
        self.locus
    }

    fn error(&mut self, msg: String) {
        if self.errors.len() < 64 && !self.errors.contains(&msg) {
            self.errors.push(msg);
        }
    }

    pub fn pdt(&self) -> &Pdt {
        &self.pdt
    }

    pub fn set_scene(&mut self, scene: &Scene) {
        self.frames = Frames::new(scene);
    }

    pub fn frames(&self) -> &Frames {
        &self.frames
    }

    /// Program slots that ran unported, each listed once.
    pub fn unported(&self) -> impl Iterator<Item = &Unported> {
        self.unported.iter()
    }

    /// Data problems met while running (bad offsets and the like).
    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    /// Draw requests of the last draw tick.
    pub fn draws(&self) -> &[DrawRequest] {
        &self.draws
    }

    pub fn part(&self, id: PartId) -> Option<&Part> {
        self.parts.get(id)?.as_ref()
    }

    /// Live parts in list (priority) order.
    pub fn part_ids(&self) -> Vec<PartId> {
        let mut out = Vec::new();
        let mut p = self.head;
        while let Some(id) = p {
            if out.len() > self.parts.len() {
                break;
            }
            out.push(id);
            p = self.parts[id].as_ref().and_then(|x| x.next);
        }
        out
    }

    /// Ask the effect to finish: loops stop and parts die at their total.
    pub fn end(&mut self) {
        self.ending = true;
    }

    fn halted(&self) -> bool {
        self.paused || self.stopped
    }

    /// One displayed frame `fields` (1/60 s each) long. The effect steps
    /// once per two fields: extra whole steps run undrawn, and a frame too
    /// short for a step still runs calc and draw with the frame held.
    /// Returns true when finished.
    pub fn run_fields(&mut self, fields: f32, draw: bool) -> bool {
        self.pace += fields;
        let held = if self.pace >= FIELDS_PER_STEP {
            self.pace -= FIELDS_PER_STEP;
            while self.pace >= FIELDS_PER_STEP {
                if self.tick(false) {
                    return true;
                }
                self.pace -= FIELDS_PER_STEP;
            }
            false
        } else {
            true
        };
        let stopped = self.stopped;
        self.stopped |= held;
        let finished = self.tick(draw);
        self.stopped = stopped;
        finished
    }

    /// One frame: calc tick then draw tick. Returns true when finished.
    pub fn tick(&mut self, draw: bool) -> bool {
        self.calc_tick();
        self.draw_tick(draw)
    }

    /// Manager calc hooks, due spawns, then calc for items without a draw slot.
    pub fn calc_tick(&mut self) {
        self.manager_hooks(Slot::ManagerCalc);
        self.spawn_due();
        self.calc_pass();
    }

    /// Calc and draw of draw items, frame advance, loops and deaths, then the
    /// manager frame. Returns true when the effect is finished.
    pub fn draw_tick(&mut self, draw: bool) -> bool {
        self.draws.clear();
        self.draw_pass(draw);
        self.manager_hooks(Slot::ManagerDraw);
        if self.halted() {
            return false;
        }
        self.prev_frame = self.frame;
        self.frame = self.frame.wrapping_add(FRAME_ONE);
        if self.looping {
            if self.ending {
                return self.head.is_none();
            }
            if self.frame > 0x6fff_ffff {
                self.frame = 0x7000_0000;
                self.prev_frame = FRAME_INFINITE;
            }
            false
        } else {
            self.frame >= self.pdt.length
        }
    }

    fn manager_hooks(&mut self, slot: Slot) {
        let pdt = self.pdt.clone();
        for &p in &pdt.programs {
            if !has_slot(p, slot) {
                continue;
            }
            // DrawMatrixWood's manager calc does nothing.
            if p == 115 && slot == Slot::ManagerCalc {
                continue;
            }
            self.unported.insert(Unported { program: p, slot });
        }
    }

    fn spawn_due(&mut self) {
        for g in 0..self.groups.len() {
            if self.frame < self.groups[g].start {
                continue;
            }
            self.groups[g].start = 0x7fff_ffff;
            let id = self.spawn(g, None);
            self.parts[id].as_mut().expect("just spawned").skip = false;
        }
    }

    /// Creates a part of a group, links it by priority and constructs it.
    /// Emitted parts keep `skip` set so they do not advance on their birth tick.
    pub fn spawn(&mut self, group: usize, parent: Option<PartId>) -> PartId {
        let pdt = self.pdt.clone();
        let entry = &pdt.entries[self.groups[group].entry];
        let part = Part {
            next: None,
            parent,
            group,
            frame: 0,
            local: IDENTITY,
            draw: IDENTITY,
            word90: 0,
            word94: 0,
            skip: true,
            looped: false,
            restart: false,
            state: vec![0; entry.state_len()],
            records: entry.items.iter().map(|i| i.records).collect(),
            history: vec![None; entry.items.len()],
            vertices: None,
            emitters: vec![None; entry.items.len()],
            ribbons: vec![None; entry.items.len()],
        };
        let id = match self.free.pop() {
            Some(id) => {
                self.parts[id] = Some(part);
                id
            }
            None => {
                self.parts.push(Some(part));
                self.parts.len() - 1
            }
        };
        if self.head.is_none() {
            self.groups[group].first = Some(id);
            self.head = Some(id);
        } else if let Some(first) = self.groups[group].first {
            // Same group: right after its first part.
            let after = self.parts[first].as_ref().and_then(|p| p.next);
            self.p(id).next = after;
            self.p(first).next = Some(id);
        } else {
            // New group: before the first part whose priority is not lower.
            let prio = entry.prio;
            let mut prev: Option<PartId> = None;
            let mut cur = self.head;
            while let Some(c) = cur {
                let cg = self.parts[c].as_ref().map(|p| p.group).unwrap_or(0);
                let cprio = pdt.entries[self.groups[cg].entry].prio;
                if cprio >= prio {
                    break;
                }
                prev = Some(c);
                cur = self.parts[c].as_ref().and_then(|p| p.next);
            }
            self.p(id).next = cur;
            match prev {
                Some(pr) => self.p(pr).next = Some(id),
                None => self.head = Some(id),
            }
            self.groups[group].first = Some(id);
        }
        self.groups[group].count = self.groups[group].count.wrapping_add(1);
        self.rewind(id, Slot::Construct);
        id
    }

    fn entry_of(&self, id: PartId) -> usize {
        let g = self.parts[id].as_ref().expect("live part").group;
        self.groups[g].entry
    }

    fn p(&mut self, id: PartId) -> &mut Part {
        self.parts[id].as_mut().expect("live part")
    }

    /// Record pointers back to the first record, then each item's slot.
    fn rewind(&mut self, id: PartId, slot: Slot) {
        let pdt = self.pdt.clone();
        let entry = &pdt.entries[self.entry_of(id)];
        for (k, item) in entry.items.iter().enumerate() {
            self.p(id).records[k] = item.records;
            if has_slot(item.program, slot) {
                self.run(id, k, slot);
            }
        }
    }

    fn destroy(&mut self, id: PartId) {
        let pdt = self.pdt.clone();
        let group = self.p(id).group;
        for (k, item) in pdt.entries[self.groups[group].entry]
            .items
            .iter()
            .enumerate()
        {
            if has_slot(item.program, Slot::Destroy) {
                self.run(id, k, Slot::Destroy);
            }
        }
        let g = &mut self.groups[group];
        g.count = g.count.wrapping_sub(1);
        if g.count == 0 {
            g.first = None;
        } else if g.first == Some(id) {
            g.first = self.parts[id].as_ref().and_then(|p| p.next);
        }
        self.parts[id] = None;
        self.free.push(id);
    }

    /// Parts of a group in list order, as the passes walk them.
    fn group_parts(&self, g: usize) -> Vec<PartId> {
        let mut out = Vec::new();
        let mut p = self.groups[g].first;
        for _ in 0..self.groups[g].count {
            let Some(id) = p else { break };
            out.push(id);
            p = self.parts[id].as_ref().and_then(|x| x.next);
        }
        out
    }

    /// Moves an item to its next record when that record's frame is now.
    fn advance_record(&mut self, id: PartId, k: usize, item: &Item) {
        let cur = self.p(id).records[k];
        let next = cur.wrapping_add(item.stride as u32);
        let frame = self.p(id).frame;
        if i32_at(&self.pdt.body, next as usize, "record").ok() == Some(frame) {
            self.p(id).records[k] = next;
        }
    }

    /// The pass-time restart check followed by the record step.
    fn prepare(&mut self, id: PartId, k: usize, item: &Item) {
        if !self.halted() && self.p(id).restart {
            let p = self.p(id);
            p.frame = 0;
            p.looped = true;
            self.rewind(id, Slot::Reset);
            self.p(id).restart = false;
        }
        self.advance_record(id, k, item);
    }

    fn calc_pass(&mut self) {
        let pdt = self.pdt.clone();
        for g in 0..self.groups.len() {
            if self.groups[g].count == 0 {
                continue;
            }
            for (k, item) in pdt.entries[self.groups[g].entry].items.iter().enumerate() {
                if !has_slot(item.program, Slot::Calc) || has_slot(item.program, Slot::Draw) {
                    continue;
                }
                for id in self.group_parts(g) {
                    if self.parts[id].is_none() || self.p(id).skip {
                        continue;
                    }
                    self.prepare(id, k, item);
                    self.run(id, k, Slot::Calc);
                }
            }
        }
    }

    fn draw_pass(&mut self, draw: bool) {
        let pdt = self.pdt.clone();
        for g in 0..self.groups.len() {
            if self.groups[g].count == 0 {
                continue;
            }
            for (k, item) in pdt.entries[self.groups[g].entry].items.iter().enumerate() {
                if !has_slot(item.program, Slot::Draw) {
                    continue;
                }
                let calc = has_slot(item.program, Slot::Calc);
                for id in self.group_parts(g) {
                    if self.parts[id].is_none() || self.p(id).skip {
                        continue;
                    }
                    if calc {
                        self.prepare(id, k, item);
                        self.run(id, k, Slot::Calc);
                    } else {
                        self.advance_record(id, k, item);
                    }
                    if draw {
                        self.run(id, k, Slot::Draw);
                    }
                }
            }
            if !self.halted() {
                for id in self.group_parts(g) {
                    let p = self.p(id);
                    if p.skip {
                        p.skip = false;
                    } else {
                        p.frame = p.frame.wrapping_add(FRAME_ONE);
                        if p.frame > 0x6fff_ffff {
                            p.frame = FRAME_INFINITE;
                        }
                    }
                }
            }
        }
        if self.halted() {
            return;
        }
        self.loops_and_deaths(&pdt);
    }

    fn loops_and_deaths(&mut self, pdt: &Pdt) {
        let mut totals = 0i32;
        let mut prev: Option<PartId> = None;
        let mut cur = self.head;
        while let Some(id) = cur {
            let next = self.p(id).next;
            let e = &pdt.entries[self.entry_of(id)];
            let frame = self.p(id).frame;
            if !self.ending
                && frame >= e.loop_end
                && e.loop_start <= 0x6fff_ffff
                && e.loop_end <= 0x6fff_ffff
            {
                let p = self.p(id);
                p.frame = 0;
                p.looped = true;
                self.rewind(id, Slot::Reset);
                self.fast_forward = true;
                if e.loop_start == 0 {
                    self.fast_tick(id);
                    self.p(id).restart = true;
                } else {
                    let mut guard = 0;
                    while self.p(id).frame < e.loop_start {
                        self.fast_tick(id);
                        guard += 1;
                        if guard > 0x70000 {
                            self.error(format!("loop start {:#x} never reached", e.loop_start));
                            break;
                        }
                    }
                }
                self.fast_forward = false;
                prev = Some(id);
                cur = next;
                continue;
            }
            totals |= e.total;
            if (frame as u32) < (e.total as u32) {
                prev = Some(id);
            } else {
                match prev {
                    Some(pr) => self.p(pr).next = next,
                    None => self.head = next,
                }
                self.destroy(id);
            }
            cur = next;
        }
        if self.looping && self.ending && totals == 0x7000_0000 {
            let mut cur = self.head;
            while let Some(id) = cur {
                cur = self.p(id).next;
                self.destroy(id);
            }
            self.head = None;
        }
    }

    /// One tick of a single part: records, calc of every item, frame step.
    fn fast_tick(&mut self, id: PartId) {
        let pdt = self.pdt.clone();
        let entry = &pdt.entries[self.entry_of(id)];
        for (k, item) in entry.items.iter().enumerate() {
            self.advance_record(id, k, item);
            if has_slot(item.program, Slot::Calc) && !skipped_in_fast_forward(item.program) {
                self.run(id, k, Slot::Calc);
            }
        }
        if !self.halted() {
            let p = self.p(id);
            p.frame = p.frame.wrapping_add(FRAME_ONE);
            if p.frame > 0x6fff_ffff {
                p.frame = FRAME_INFINITE;
            }
        }
    }

    /// Spawns an emitted part of a group and writes its position.
    fn birth(&mut self, parent: PartId, b: Birth) {
        if b.group >= self.groups.len() {
            self.error(format!("emitter: group {} past the entries", b.group));
            return;
        }
        let child = self.spawn(b.group, Some(parent));
        let p = self.p(child);
        let end = b.state + 12;
        match p.state.get_mut(b.state..end) {
            Some(s) => {
                for (k, v) in b.position.iter().enumerate() {
                    s[4 * k..4 * k + 4].copy_from_slice(&v.to_le_bytes());
                }
            }
            None => self.error(format!("emitter: state {:#x} past the part", b.state)),
        }
        if let Some((at, words)) = b.extra {
            let p = self.p(child);
            match p.state.get_mut(at..at + 12) {
                Some(s) => {
                    for (k, v) in words.iter().enumerate() {
                        s[4 * k..4 * k + 4].copy_from_slice(&v.to_le_bytes());
                    }
                }
                None => self.error(format!("emitter: state {at:#x} past the part")),
            }
        }
    }

    /// Runs one slot of one item for one part.
    fn run(&mut self, id: PartId, k: usize, slot: Slot) {
        let pdt = self.pdt.clone();
        let group = self.p(id).group;
        let entry_index = self.groups[group].entry;
        let item = pdt.entries[entry_index].items[k];
        if program_name(item.program).is_none() {
            self.unported.insert(Unported {
                program: item.program,
                slot,
            });
            return;
        }
        let parent_local = self
            .p(id)
            .parent
            .and_then(|pp| self.parts.get(pp)?.as_ref().map(|x| x.local));
        let halted = self.halted();
        let colour = self.colour;
        let monochrome = self.monochrome;
        let frames = self.frames;
        let shapes = self.shapes.clone();
        let vsfs = self.vsfs.clone();
        let mut births = Vec::new();
        let mut part = self.parts[id].take().expect("live part");
        let mut cx = Ctx {
            body: &pdt.body,
            item: &item,
            rec: part.records[k],
            part: &mut part,
            part_id: id,
            parent_local,
            frames: &frames,
            rng: &mut self.rng,
            crand: &mut self.crand,
            halted,
            paused: self.paused,
            fast_forward: self.fast_forward,
            colour,
            monochrome,
            scratch: &mut self.scratch,
            s_matrix: &mut self.s_matrix,
            item_index: k,
            models: &mut self.models,
            own_textures: &self.own_textures,
            locus: self.locus,
            anchor: &mut self.anchor,
            draws: &mut self.draws,
            shapes: &shapes,
            vsfs: &vsfs,
            births: &mut births,
        };
        let result = programs::run(&mut cx, slot);
        self.parts[id] = Some(part);
        for b in births {
            self.birth(id, b);
        }
        match result {
            Ok(true) => {}
            Ok(false) => {
                self.unported.insert(Unported {
                    program: item.program,
                    slot,
                });
                if slot == Slot::Draw {
                    let matrix = self.p(id).draw;
                    self.draws.push(DrawRequest::Unported {
                        program: item.program,
                        entry: entry_index,
                        item: k,
                        part: id,
                        matrix,
                    });
                }
            }
            Err(e) => self.error(format!(
                "{} ({:?}): {e}",
                program_name(item.program).unwrap_or("?"),
                slot
            )),
        }
    }
}
