use lycoris_formats::paf::{self, Paf};
use std::{collections::VecDeque, sync::Arc};

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Animation {
    id: u16,
    #[serde_as(as = "crate::snapshot::Shared")]
    source: Arc<Paf>,
    clock_bits: u32,
    pending: usize,
    finished: bool,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampPafWindow {
    pose: Paf,
    playing: Vec<Animation>,
    #[serde_as(as = "VecDeque<(_, crate::snapshot::Shared)>")]
    queued: VecDeque<(u16, Arc<Paf>)>,
}

impl CampPafWindow {
    /// Setup has already executed before TopInit registers row points.
    pub fn new(setup: &Paf) -> Self {
        Self {
            pose: setup.evaluate(0.0, [0, 0]).snapshot(),
            playing: Vec::new(),
            queued: VecDeque::new(),
        }
    }
    /// A newly constructed window still owns Setup's animation handle.
    /// Even a one-frame Setup blocks a wait=true entry until its next Run.
    pub fn with_setup(id: u16, setup: Arc<Paf>, sync: f32) -> Option<Self> {
        if setup.attribute != 0 || setup.duration == u16::MAX {
            return None;
        }
        let mut window = Self::new(&setup);
        // Setup's time-zero commands have already populated the pool above.
        let pending = setup
            .blocks
            .iter()
            .take_while(|block| block.timestamp == 0)
            .count();
        let duration = f32::from(setup.duration);
        let clock = sync.max(0.0);
        window.playing.push(Animation {
            id,
            source: setup,
            pending,
            clock_bits: clock.min(duration).to_bits(),
            finished: clock >= duration || clock <= 0.0,
        });
        Some(window)
    }
    pub fn pose(&self) -> &Paf {
        &self.pose
    }
    pub(super) fn pose_mut(&mut self) -> &mut Paf {
        &mut self.pose
    }
    pub fn idle(&self) -> bool {
        self.playing.is_empty() && self.queued.is_empty()
    }

    pub fn play_exit(&mut self, id: u16, source: Arc<Paf>, sync: f32) -> bool {
        if source.attribute != 0 || source.duration == u16::MAX {
            return false;
        }
        self.playing.clear();
        self.queued.clear();
        self.play(id, source, false, sync)
    }

    /// The caller admits finite forward source tracks. Loop/reverse owners
    /// require their own traced lifecycle and cannot silently use this path.
    pub fn play(&mut self, id: u16, source: Arc<Paf>, wait: bool, sync: f32) -> bool {
        if source.attribute != 0 || source.duration == u16::MAX {
            return false;
        }
        if wait && (!self.playing.is_empty() || !self.queued.is_empty()) && self.queued.len() < 7 {
            self.queued.push_back((id, source));
            return true;
        }
        // USA320654 falls through to immediate play when the ring is full.
        // No free handle is the native -1 return, not an invented eviction.
        if self.playing.len() == 16 {
            return true;
        }
        let mut animation = Animation {
            id,
            source,
            clock_bits: 0,
            pending: 0,
            finished: false,
        };
        // Setup3213E8 sets seqInfo bit0: PlayPafSequence30A154 executes Run
        // immediately, then registers the handle at30A198.
        Self::run_sequence(&mut self.pose, &mut animation, sync);
        self.playing.push(animation);
        true
    }

    fn run_sequence(pose: &mut Paf, animation: &mut Animation, sync: f32) -> bool {
        let clock = f32::from_bits(animation.clock_bits);
        let start = animation.pending;
        while animation
            .source
            .blocks
            .get(animation.pending)
            .is_some_and(|block| clock >= f32::from(block.timestamp))
        {
            animation.pending += 1;
        }
        if animation.pending != start {
            let mut pool = pose.evaluate(0.0, [0, 0]);
            for block in &animation.source.blocks[start..animation.pending] {
                for record in &block.records {
                    if let Some(primitive) = pool.primitives.get_mut(usize::from(record.primitive))
                    {
                        for command in &record.commands {
                            paf::apply_command(primitive, command, [0, 0]);
                        }
                    }
                }
            }
            *pose = pool.snapshot();
        }
        // SeqRun308C00 invokes BaseRun after applying reached commands.
        // BaseRun3099B0 returns 1 only when bit5 was already set on entry.
        if animation.finished {
            return true;
        }
        let duration = f32::from(animation.source.duration);
        let next = clock + sync.max(0.0);
        animation.finished = next >= duration || next <= 0.0;
        animation.clock_bits = next.min(duration).to_bits();
        false
    }

    /// Global primitive task Run; distinct from the window manager's Run.
    pub fn run_primitives(&mut self, sync: f32) {
        self.playing
            .retain_mut(|animation| !Self::run_sequence(&mut self.pose, animation, sync));
    }

    /// Window Run320A90..320AE4 starts at most one queued animation, only
    /// after the global manager has retired every live handle.
    pub fn run_window(&mut self, sync: f32) {
        if self.playing.is_empty()
            && let Some((id, source)) = self.queued.pop_front()
        {
            self.play(id, source, false, sync);
        }
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.playing.len() as u32);
        for a in &self.playing {
            fold(u32::from(a.id));
            fold(a.clock_bits);
            fold(a.pending as u32);
            fold(u32::from(a.finished));
        }
        fold(self.queued.len() as u32);
        for (id, _) in &self.queued {
            fold(u32::from(*id));
        }
        for block in &self.pose.blocks {
            for r in &block.records {
                fold(u32::from(r.primitive));
                fold(r.mask);
                for c in &r.commands {
                    for word in c.operand.chunks_exact(4) {
                        fold(u32::from_le_bytes(word.try_into().unwrap()));
                    }
                }
            }
        }
    }

    pub fn retained_bytes(&self) -> usize {
        use super::camp_cursor_layout::cursor_paf_heap_bytes;
        cursor_paf_heap_bytes(&self.pose)
            + self.playing.capacity() * std::mem::size_of::<Animation>()
            + self.queued.capacity() * std::mem::size_of::<(u16, Arc<Paf>)>()
            + self
                .playing
                .iter()
                .map(|a| &a.source)
                .chain(self.queued.iter().map(|(_, p)| p))
                .map(|p| {
                    std::mem::size_of::<Paf>()
                        + 2 * std::mem::size_of::<usize>()
                        + cursor_paf_heap_bytes(p)
                })
                .sum::<usize>()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RowAnimationRequest {
    pub tag: u8,
    pub member: u16,
    pub wait: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PartyCardRequest {
    Focus(u8),
    Release(u8),
    Delete,
}
