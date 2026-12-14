use super::Vector;
use std::io;

const BITS_PER_WORD: usize = 64;

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TrailVertex {
    pub position: Vector,
    pub colour: Vector,
}

/// The engine's own cap on a pool allocation. A pool larger than this is a finding, not a
/// silent success: nothing on the disc authors one and the DMA packet the
/// engine builds per pass is bounded.
pub const MAX_CAPACITY: usize = 1 << 16;

/// Why a spawn produced no particle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DropReason {
    PoolFull,

    VolumeUnavailable,
}

/// Contiguous, reusable element storage plus the used-flag bit array.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Pool {
    capacity: usize,

    alive: Vec<u64>,
    /// The round-robin cursor.
    cursor: usize,
    live: usize,
    pub position: Vec<Vector>,
    pub orbit: Vec<Option<super::orbit::Orbit>>,

    pub previous: Vec<Vector>,
    pub colour: Vec<Vector>,

    pub previous_colour: Vec<Vector>,
    /// Stream tails: `connection - 1` for POINT, one for the owned
    /// BROADLINE segment. Each frame shifts position/alpha, keeping birth RGB.
    pub trails: Vec<Vec<TrailVertex>>,
    pub velocity: Vec<Vector>,
    pub acceleration: Vec<Vector>,
    pub travel: Vec<Vector>,
    pub colour_speed: Vec<Vector>,
    pub colour_accel: Vec<Vector>,

    pub rotation: Vec<[f32; 4]>,
    pub rotation_speed: Vec<[f32; 4]>,

    pub frame_reversed: Vec<bool>,

    pub frame: Vec<i32>,

    pub frame_time: Vec<f32>,

    pub loop_count: Vec<i32>,
    /// Which emitter of the engine's attached set produced this particle. Not
    /// an engine field; carried so a birth/death trace can attribute a shared
    /// pool without a second lookup.
    pub owner: Vec<u16>,
}

impl Pool {
    pub fn new(capacity: usize) -> io::Result<Self> {
        if capacity == 0 || capacity > MAX_CAPACITY {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("particle pool capacity {capacity} is outside 1..={MAX_CAPACITY}"),
            ));
        }
        let words = capacity.div_ceil(BITS_PER_WORD);
        let vector = || -> io::Result<Vec<Vector>> {
            let mut values = Vec::new();
            values
                .try_reserve_exact(capacity)
                .map_err(io::Error::other)?;
            values.resize(capacity, [0.0; 4]);
            Ok(values)
        };
        let mut alive = Vec::new();
        alive.try_reserve_exact(words).map_err(io::Error::other)?;
        alive.resize(words, 0);
        Ok(Self {
            capacity,
            alive,
            cursor: 0,
            live: 0,
            position: vector()?,
            orbit: vec![None; capacity],
            previous: vector()?,
            colour: vector()?,
            previous_colour: vector()?,
            trails: vec![Vec::new(); capacity],
            velocity: vector()?,
            acceleration: vector()?,
            travel: vector()?,
            colour_speed: vector()?,
            colour_accel: vector()?,
            rotation: vec![[0.0; 4]; capacity],
            rotation_speed: vec![[0.0; 4]; capacity],
            frame_reversed: vec![false; capacity],
            frame: vec![0; capacity],
            frame_time: vec![0.0; capacity],
            loop_count: vec![0; capacity],
            owner: vec![0; capacity],
        })
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn configure_trails(&mut self, count: usize) -> io::Result<()> {
        for trail in &mut self.trails {
            trail.try_reserve_exact(count).map_err(io::Error::other)?;
            trail.resize(count, TrailVertex::default());
        }
        Ok(())
    }

    pub fn initialize_trail(&mut self, slot: usize) {
        let vertex = TrailVertex {
            position: self.position[slot],
            colour: self.colour[slot],
        };
        self.trails[slot].fill(vertex);
    }

    /// Shift from the tail towards the head, as the game's per-frame preprocessing does.
    /// Each copied alpha loses `ordinal * alpha_step`; RGB is not shifted.
    pub fn advance_trail(&mut self, slot: usize, alpha_step: f32) {
        let head = TrailVertex {
            position: self.position[slot],
            colour: self.colour[slot],
        };
        let trail = &mut self.trails[slot];
        for index in (0..trail.len()).rev() {
            let source = if index == 0 { head } else { trail[index - 1] };
            let mut vertex = trail[index];
            vertex.position = source.position;
            vertex.colour[3] = (source.colour[3] - (index + 1) as f32 * alpha_step).max(0.0);
            trail[index] = vertex;
        }
    }
    pub fn cursor(&self) -> usize {
        self.cursor
    }
    pub fn live(&self) -> usize {
        self.live
    }
    pub fn is_alive(&self, slot: usize) -> bool {
        self.alive
            .get(slot / BITS_PER_WORD)
            .is_some_and(|word| word >> (slot % BITS_PER_WORD) & 1 != 0)
    }

    fn set_alive(&mut self, slot: usize, value: bool) {
        let (word, bit) = (slot / BITS_PER_WORD, slot % BITS_PER_WORD);
        if let Some(target) = self.alive.get_mut(word) {
            if value {
                *target |= 1u64 << bit;
            } else {
                *target &= !(1u64 << bit);
            }
        }
    }

    pub fn allocate(&mut self) -> Option<usize> {
        for _ in 0..self.capacity {
            let slot = self.cursor;
            self.cursor = (self.cursor + 1) % self.capacity;
            if !self.is_alive(slot) {
                self.set_alive(slot, true);
                self.live += 1;
                return Some(slot);
            }
        }
        None
    }

    pub fn kill(&mut self, slot: usize) {
        if self.is_alive(slot) {
            self.set_alive(slot, false);
            self.live -= 1;
        }
    }

    pub fn live_slots(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.capacity).filter(|slot| self.is_alive(*slot))
    }

    /// Reset to an empty pool without reallocating.
    pub(crate) fn clear_live(&mut self) {
        self.alive.fill(0);
        self.live = 0;
    }

    pub fn clear(&mut self) {
        self.clear_live();
        self.cursor = 0;
    }
}
