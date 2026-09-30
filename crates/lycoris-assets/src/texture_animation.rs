//! Engine texture-order selection; time advancement and texture ownership are external.
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureAnimationId {
    generation: u64,
    index: usize,
}

#[derive(Debug)]
struct TextureOrderInstance {
    slot: i32,
    id: u32,
    frame: i32,
    order: lycoris_formats::texture_order::TextureOrder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimationKind {
    Scroll = 0,
    Order = 1,
    PaletteMorph = 2,
}

/// Owned order animations. Renderer lists retain IDs in engine traversal order;
/// other animation kinds do not participate in SAF texture-order binding.
/// Slots are never reused within a generation, including after retirement.
#[derive(Debug)]
pub struct TextureAnimationStore {
    generation: u64,
    capacity: usize,
    entries: Vec<Option<TextureOrderInstance>>,
}

impl TextureAnimationStore {
    pub fn new(generation: u64, capacity: usize) -> Self {
        Self {
            generation,
            capacity,
            entries: Vec::new(),
        }
    }

    pub fn insert(
        &mut self,
        slot: i32,
        order: lycoris_formats::texture_order::TextureOrder,
    ) -> io::Result<TextureAnimationId> {
        self.insert_record(slot, 0, order)
    }

    pub fn insert_record(
        &mut self,
        slot: i32,
        id: u32,
        order: lycoris_formats::texture_order::TextureOrder,
    ) -> io::Result<TextureAnimationId> {
        if self.entries.len() >= self.capacity {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "texture animation capacity exceeded",
            ));
        }
        self.entries.try_reserve(1).map_err(io::Error::other)?;
        let handle = TextureAnimationId {
            generation: self.generation,
            index: self.entries.len(),
        };
        self.entries.push(Some(TextureOrderInstance {
            slot,
            id,
            frame: 0,
            order,
        }));
        Ok(handle)
    }

    pub fn live(&self) -> impl Iterator<Item = TextureAnimationId> + '_ {
        let generation = self.generation;
        self.entries
            .iter()
            .enumerate()
            .filter_map(move |(index, entry)| {
                entry
                    .as_ref()
                    .map(|_| TextureAnimationId { generation, index })
            })
    }

    pub fn slot(&self, id: TextureAnimationId) -> io::Result<i32> {
        Ok(self.get(id)?.slot)
    }

    pub fn record_id(&self, id: TextureAnimationId) -> io::Result<u32> {
        Ok(self.get(id)?.id)
    }

    pub fn search(&self, id: u32) -> Option<TextureAnimationId> {
        self.live()
            .find(|handle| self.record_id(*handle).is_ok_and(|value| value == id))
    }

    fn get(&self, id: TextureAnimationId) -> io::Result<&TextureOrderInstance> {
        if id.generation != self.generation {
            return Err(stale_animation());
        }
        self.entries
            .get(id.index)
            .and_then(Option::as_ref)
            .ok_or_else(stale_animation)
    }

    pub fn retire(&mut self, id: TextureAnimationId) -> io::Result<()> {
        self.get(id)?;
        self.entries[id.index] = None;
        Ok(())
    }

    pub fn frame(&self, id: TextureAnimationId) -> io::Result<i32> {
        Ok(self.get(id)?.frame)
    }

    /// Publish only the frame decision. SAF winner identity/priority remains
    /// controller-owner state and must be committed even when target is null.
    pub fn publish_frame(
        &mut self,
        target: Option<TextureAnimationId>,
        update: TextureFrameUpdate,
    ) -> io::Result<()> {
        if let (Some(id), Some(frame)) = (target, update.frame) {
            self.get(id)?;
            if let Some(entry) = self.entries[id.index].as_mut() {
                entry.frame = frame;
            }
        }
        Ok(())
    }

    pub fn selected_texture(&self, id: TextureAnimationId) -> io::Result<usize> {
        let entry = self.get(id)?;
        selected_texture_offset(&entry.order, entry.frame)
    }

    pub fn bind_order(
        &self,
        renderer_orders: &[TextureAnimationId],
        requested: [u32; 2],
        scratch: &mut Option<[u32; 2]>,
        mut lookup: impl FnMut(i32) -> io::Result<Option<[u32; 2]>>,
    ) -> io::Result<Option<TextureAnimationId>> {
        if renderer_orders.len() > self.capacity {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "texture binding traversal budget exceeded",
            ));
        }
        for &id in renderer_orders {
            let entry = self.get(id)?;
            if let Some(name) = lookup(entry.slot)? {
                *scratch = Some(name);
            }
            let name = scratch.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "texture binding reads unknown initial name scratch",
                )
            })?;
            if name == requested {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }
}

fn stale_animation() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "stale texture animation ID")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureFrameUpdate {
    pub frame: Option<i32>,
    /// Replace SAF's winning-controller pointer and priority when true.
    pub select_controller: bool,
}

/// SAF dispatch table39EEF0 entries33..36. Controller values/priorities are
/// already evaluated by the caller. Binding a null target remains owner work.
pub fn frame_dispatch(
    kind: u16,
    mode: i32,
    current_priority: i32,
    controller_priority: i32,
    value: f32,
    playback_time: f32,
) -> io::Result<TextureFrameUpdate> {
    match kind {
        33 => Ok(TextureFrameUpdate {
            frame: Some(controller_frame(value, true)?),
            select_controller: false,
        }),
        34 | 35 => {
            let frame = controller_frame(value, true)?;
            let select_controller = mode != 2 && current_priority < controller_priority;
            Ok(TextureFrameUpdate {
                frame: if select_controller && mode != 0 {
                    None
                } else {
                    Some(frame)
                },
                select_controller,
            })
        }
        36 => Ok(TextureFrameUpdate {
            frame: Some(controller_frame(playback_time, false)?),
            select_controller: false,
        }),
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "not a texture frame dispatch ID",
        )),
    }
}

pub fn controller_frame(value: f32, bias_half: bool) -> io::Result<i32> {
    if !value.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "nonfinite texture frame input",
        ));
    }
    let converted = if bias_half {
        if value < 0. { value - 0.5 } else { 0.5 + value }
    } else {
        value
    };
    Ok(converted as i32)
}

/// Resolve a prepared texture address without emulating an unchecked pointer
/// table read when the engine's selector returns count.
pub fn selected_texture_offset(
    order: &lycoris_formats::texture_order::TextureOrder,
    frame: i32,
) -> io::Result<usize> {
    if order.textures.len() != order.durations.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "texture order table length mismatch",
        ));
    }
    let index = texture_order_index(frame, order.span, order.mode, &order.durations)?;
    order.textures.get(index).copied().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "texture order selected outside pointer table",
        )
    })
}

pub fn texture_order_index(
    frame: i32,
    span: i32,
    mode: u16,
    durations: &[i32],
) -> io::Result<usize> {
    if span <= 0 || durations.len() > usize::from(u16::MAX) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid texture order span/count",
        ));
    }
    let mut cycle = frame / span;
    let mut offset = frame % span;
    if frame < 0 {
        cycle = cycle.wrapping_sub(1);
    }
    if cycle != 0 {
        match mode {
            1 if cycle & 1 != 0 => offset = span.wrapping_sub(offset).wrapping_sub(1),
            2 if cycle > 0 => offset = span - 1,
            2 if cycle < 0 => offset = 0,
            _ => {}
        }
    }
    for (index, duration) in durations.iter().enumerate() {
        offset = offset.wrapping_sub(*duration);
        if offset < 0 {
            return Ok(index);
        }
    }
    // Engine can index the pointer array at count; do not silently clamp it.
    // Caller must validate the separately owned table before dereferencing.
    Ok(durations.len())
}
