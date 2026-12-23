//! KH2's spell scripts: the script machine, the traps the six spell
//! scripts call, and the list of running spells.
//!
//! A cast starts its script at entry 20 (the cast's wait); the casting
//! motion's spell tick calls entry 21 (the spell). Each frame the list runs
//! every script once, in order; threads the scripts start join the list.

pub mod host;
mod traps;
pub mod vm;

pub use host::{Host, ObjId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use vm::{Memory, Process, Status};

/// The cast's entry: it waits until the casting motion fires the spell.
pub const ENTRY_CAST: u32 = 20;
/// The spell's entry.
pub const ENTRY_SPELL: u32 = 21;

/// Script elements: Fire, Blizzard, Thunder, Cure, Magnet, Reflect.
pub const ELEMENTS: usize = 6;

/// The head of a loop over party members 0..3: the bound pushed once and
/// duplicated each round, the index (frame word 8) taken from it, and the
/// loop left once nothing is left.
const PARTY_LOOP: [u16; 9] = [
    0x0000, 0x0003, 0x0000, // push 3
    0x0149, // dup
    0x0030, 0x0008, // push frame word 8
    0x0046, // subtract
    0x01c5, // <= 0
    0x0087, // jump if so
];

/// `script` with its one party loop running over `members` members in
/// place of three. `None` when the script has no such loop, or more than
/// one.
#[must_use]
pub fn widen_party_loop(script: &[u8], members: u16) -> Option<Vec<u8>> {
    let words: Vec<u16> = script
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let mut found = words
        .windows(PARTY_LOOP.len())
        .enumerate()
        .filter(|(_, window)| *window == PARTY_LOOP)
        .map(|(at, _)| at);
    let at = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let mut widened = script.to_vec();
    let bound = 2 * (at + 1);
    widened[bound..bound + 2].copy_from_slice(&members.to_le_bytes());
    Some(widened)
}

/// Why the machine refused its data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid(pub String);

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One running script and the character it was cast by (none for a
/// thread).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Magic {
    pub id: u32,
    pub process: Process,
    pub caster: Option<ObjId>,
}

/// Result vectors the traps hand back, one block each.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Statics {
    pub add: u32,
    pub sub: u32,
    pub scale: u32,
    pub rot_y: u32,
    pub effect_pos: u32,
    pub object: u32,
}

/// Everything the scripts can reach apart from the list itself.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct World {
    pub memory: Memory,
    pub(crate) statics: Statics,
    /// Characters' stand-ins (16 bytes, +4 = the stand-in itself).
    pub(crate) objects: BTreeMap<ObjId, u32>,
    /// Each stand-in's own target slot (20 bytes).
    pub(crate) target_slots: BTreeMap<u32, u32>,
    /// Shared blocks by key; they last until [`Machine::area_reset`].
    pub(crate) shared: Vec<(u32, u32)>,
    /// Work areas and how many scripts share each.
    pub(crate) work_refs: BTreeMap<u32, u32>,
    /// The global flag word scripts set and clear (bit 8).
    pub flags: u32,
    /// A tally scripts raise (capped at 999).
    pub tally: u16,
    pub(crate) next_id: u32,
}

impl World {
    /// The stand-in's address for character `obj`.
    pub(crate) fn object(&mut self, obj: ObjId) -> u32 {
        if let Some(&at) = self.objects.get(&obj) {
            return at;
        }
        let at = self.memory.alloc(16);
        let _ = self.memory.set_word(at + 4, at);
        self.objects.insert(obj, at);
        at
    }

    /// The character a stand-in address names.
    pub(crate) fn obj_at(&self, at: u32) -> Option<ObjId> {
        self.objects
            .iter()
            .find(|&(_, &a)| a == at)
            .map(|(&id, _)| id)
    }
}

/// The spell scripts and every running spell; saved with the game.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    pub world: World,
    /// Each element's script (its first byte), 0 when absent.
    scripts: [u32; ELEMENTS],
    /// The tier table (row count, row offsets, rows).
    tiers: u32,
    pub list: Vec<Magic>,
    /// Where the last faulting script stopped: its code word, for the log.
    #[serde(skip)]
    pub last_fault: Option<i32>,
}

impl Machine {
    /// Loads the six scripts and the tier table into the machine's memory.
    pub fn new(scripts: &[Option<&[u8]>; ELEMENTS], tiers: &[u8]) -> Result<Self, Invalid> {
        let mut world = World::default();
        let mut load = |bytes: &[u8]| {
            let at = world.memory.alloc(bytes.len() as u32);
            world.memory.write(at, bytes);
            at
        };
        let mut placed = [0; ELEMENTS];
        for (slot, script) in placed.iter_mut().zip(scripts) {
            if let Some(bytes) = script {
                if bytes.len() < 0x24 {
                    return Err(Invalid("a spell script is too short".into()));
                }
                *slot = load(bytes);
            }
        }
        if tiers.len() < 4 {
            return Err(Invalid("the tier table is too short".into()));
        }
        let tiers = load(tiers);
        let mut statics = Statics::default();
        for slot in [
            &mut statics.add,
            &mut statics.sub,
            &mut statics.scale,
            &mut statics.rot_y,
            &mut statics.effect_pos,
            &mut statics.object,
        ] {
            *slot = world.memory.alloc(16);
        }
        world.statics = statics;
        world.next_id = 1;
        Ok(Self {
            world,
            scripts: placed,
            tiers,
            list: Vec::new(),
            last_fault: None,
        })
    }

    /// The address of tier row `index` (row 0 for a missing one).
    fn tier_row(&self, index: i32) -> u32 {
        let memory = &self.world.memory;
        let count = memory.word(self.tiers).unwrap_or(0) as i32;
        let pick = |i: i32| memory.word(self.tiers + 4 + 4 * i as u32).unwrap_or(0);
        let mut offset = if index < count && index >= 0 {
            pick(index)
        } else {
            0
        };
        if offset == 0 {
            offset = pick(0);
        }
        if offset == 0 { 0 } else { self.tiers + offset }
    }

    /// Starts a cast of `element` by `caster`: the script's entry 20 with
    /// the caster, the spell's effect table `pax` and its `variant`
    /// (level × 2 − 2, plus 1 for a finisher). Returns the cast's id.
    pub fn cast(&mut self, element: usize, caster: ObjId, pax: u32, variant: i32) -> Option<u32> {
        let info = *self.scripts.get(element)?;
        if info == 0 {
            return None;
        }
        let row = self.tier_row(variant);
        let obj = self.world.object(caster);
        let mut process = Process::new(&mut self.world.memory, info, None, obj)?;
        if process.work != 0 {
            *self.world.work_refs.entry(process.work).or_insert(0) += 1;
        }
        let pc = process.entry(&self.world.memory, ENTRY_CAST);
        let args = [obj, pax, variant as u32, row];
        process.call_pc(&mut self.world.memory, pc, &args)?;
        let id = self.world.next_id;
        self.world.next_id = self.world.next_id.wrapping_add(1).max(1);
        self.list.push(Magic {
            id,
            process,
            caster: Some(caster),
        });
        Some(id)
    }

    /// Whether spell `id` still runs.
    pub fn running(&self, id: u32) -> bool {
        self.list.iter().any(|m| m.id == id)
    }

    /// The spell tick: cast `id` jumps to its entry 21.
    pub fn fire(&mut self, id: u32) -> bool {
        let Some(magic) = self.list.iter_mut().find(|m| m.id == id) else {
            return false;
        };
        let pc = magic.process.entry(&self.world.memory, ENTRY_SPELL);
        magic
            .process
            .call_pc(&mut self.world.memory, pc, &[])
            .is_some()
    }

    /// One frame: every script runs once, in list order; finished ones
    /// leave the list. Returns how many faulted.
    pub fn run(&mut self, host: &mut dyn Host) -> usize {
        let mut faults = 0;
        let mut i = 0;
        while i < self.list.len() {
            let last = i + 1 == self.list.len();
            let mut process = self.list[i].process.clone();
            let mut started = Vec::new();
            if process.flags & vm::ENDED == 0 {
                let status = {
                    let mut traps = traps::Context {
                        world: &mut self.world,
                        host,
                        started: &mut started,
                    };
                    process.run_with(&mut traps)
                };
                if status == Status::Fault {
                    faults += 1;
                    self.last_fault = Some(process.pc);
                }
                if status != Status::Wait {
                    process.flags |= vm::ENDED;
                }
            }
            self.list[i].process = process;
            self.list.extend(started);
            if self.list[i].process.flags & vm::ENDED != 0 {
                let gone = self.list.remove(i);
                self.release(&gone.process);
                if last {
                    break;
                }
                continue;
            }
            if last {
                break;
            }
            i += 1;
        }
        faults
    }

    fn release(&mut self, process: &Process) {
        let memory = &mut self.world.memory;
        memory.free(process.frame_block);
        memory.free(process.eval_block);
        if process.work != 0
            && let Some(refs) = self.world.work_refs.get_mut(&process.work)
        {
            *refs -= 1;
            if *refs == 0 {
                self.world.work_refs.remove(&process.work);
                memory.free(process.work);
            }
        }
    }

    /// Ends every spell at once.
    pub fn clear(&mut self) {
        for magic in std::mem::take(&mut self.list) {
            self.release(&magic.process);
        }
    }

    /// Word `offset` of shared block `key`, while that block exists.
    pub fn shared_word(&self, key: u32, offset: u32) -> Option<u32> {
        let &(_, at) = self.world.shared.iter().find(|(k, _)| *k == key)?;
        self.world.memory.word(at + offset)
    }

    /// The map unloaded: shared blocks go.
    pub fn area_reset(&mut self) {
        for (_, at) in std::mem::take(&mut self.world.shared) {
            self.world.memory.free(at);
        }
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.list.len() as u32);
        for magic in &self.list {
            let p = &magic.process;
            for v in [magic.id, p.info, p.pc as u32, p.fsp, p.esp, p.work, p.flags] {
                fold(v);
            }
        }
        fold(self.world.flags);
        fold(u32::from(self.world.tally));
        fold(self.world.memory.used() as u32);
    }
}

impl Process {
    fn run_with(&mut self, traps: &mut traps::Context<'_>) -> Status {
        let mut memory = std::mem::take(&mut traps.world.memory);
        let status = self.run(&mut memory, traps);
        traps.world.memory = memory;
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(words: &[u16]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn the_party_loop_bound_is_widened_in_place() {
        let mut words = vec![0x0089, 0x0001];
        words.extend(PARTY_LOOP);
        words.push(0x0072);
        let widened = widen_party_loop(&bytes(&words), 4).unwrap();
        words[3] = 4;
        assert_eq!(widened, bytes(&words));
    }

    #[test]
    fn a_script_without_one_party_loop_is_left_alone() {
        assert_eq!(widen_party_loop(&bytes(&[0x0089, 0x0003]), 4), None);
        let twice: Vec<u16> = PARTY_LOOP.iter().chain(&PARTY_LOOP).copied().collect();
        assert_eq!(widen_party_loop(&bytes(&twice), 4), None);
    }
}
