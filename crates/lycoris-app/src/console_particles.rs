use crate::scene_pass::{ParticleSourceDraws, SceneParticles};
use lycoris_engine::world::MapParticlePack;
use lycoris_formats::fisp::SpriteRecord;
use lycoris_render::particle_draw::{self, BoundsInputs, EngineDraw, PackDraw};
use std::{io, path::Path, sync::Arc};

fn other(message: impl ToString) -> io::Error {
    io::Error::other(message.to_string())
}

/// EE main memory is 32 MiB and `eeMemory.bin` is a flat image of it, so a
/// pointer's low 25 bits are its file offset. The same mask
/// `console_compare::EE_MASK` uses.
const EE_MASK: u32 = 0x01FF_FFFF;

pub const ENGINE_VTABLES: [u32; 2] = [0x0015_BD50, 0x0016_20A0];

const ELEMENT_STRIDE: u32 = 0xB0;

const TAIL_STRIDE: u32 = 0x40;

const MAX_CAPACITY: u32 = 4096;
/// The most engines one savestate may name, so a corrupt image cannot make the
/// scan allocate without bound.
const MAX_ENGINES: usize = 256;

/// One live element, exactly as the console holds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConsoleElement {
    pub slot: usize,
    /// Engine-local, the frame the pool stores.
    pub position: [f32; 4],
    /// The pool's own 0..255 colour, before the sprite record's RGBA.
    pub colour: [f32; 4],
    /// `(theta, Sx, Sy, w)`.
    pub quad: [f32; 4],
    pub record: i32,

    pub tail: Option<[f32; 4]>,

    pub tail_colour: Option<[f32; 4]>,
}

#[derive(Debug, Clone)]
pub struct ConsoleEngine {
    /// EE address, so a report can name the object the reading came from.
    pub address: u32,
    pub vtable: u32,
    pub pool: u32,
    pub capacity: usize,
    /// `engine+0xAAC`: how many elements the **last completed `Run`** wrote into
    /// the draw chain. Not the pool's occupancy — see [`ConsoleEngine::alive`]
    /// and the module note on why the two are allowed to disagree.
    pub live: usize,
    /// `engine+0x90`, as stored: `world = M * point`, translation in `m[i][3]`.
    pub matrix: [[f32; 4]; 4],

    pub width: f32,
    pub aa0: f32,
    pub aa4: f32,
    pub aa8: f32,
    /// `SSFPARTICLE+0x2F`.
    pub blend_index: u8,
    pub layer: u8,
    pub renderer: u8,

    pub transparent_gate: u8,
    pub local_sphere: [f32; 4],
    pub world_sphere: [f32; 4],
    /// The four `ALPHA_1` A+D data words of the live `TPFC` packet, one per
    /// render pass (`engine+0x6F0` quadwords 6..9).
    pub alpha_registers: [u64; 4],

    pub tex0: [u64; 2],
    pub elements: Vec<ConsoleElement>,
}

impl ConsoleEngine {
    #[must_use]
    pub fn alive(&self) -> usize {
        self.elements.len()
    }

    /// `+0xAAC - alive`: the elements the chain-building `Run` drew and then
    /// retired (positive), or the ones an emitter has spawned since that `Run`
    /// (negative). Zero on a pool observed between the two.
    #[must_use]
    pub fn chain_lag(&self) -> i64 {
        self.live as i64 - self.alive() as i64
    }

    /// This engine's world translation, the value that identifies it against a
    /// decoded pack's tree node.
    #[must_use]
    pub fn translation(&self) -> [f32; 3] {
        [self.matrix[0][3], self.matrix[1][3], self.matrix[2][3]]
    }

    /// One stored element carried through `engine+0x90`.
    #[must_use]
    pub fn world_position(&self, element: &ConsoleElement) -> [f32; 3] {
        std::array::from_fn(|axis| {
            self.matrix[axis][0] * element.position[0]
                + self.matrix[axis][1] * element.position[1]
                + self.matrix[axis][2] * element.position[2]
                + self.matrix[axis][3]
        })
    }
}

struct Memory(Vec<u8>);

impl Memory {
    fn word(&self, address: u32) -> io::Result<u32> {
        let offset = (address & EE_MASK) as usize;
        self.0
            .get(offset..offset + 4)
            .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
            .map(u32::from_le_bytes)
            .ok_or_else(|| other(format!("{address:#010x} is outside EE memory")))
    }
    fn long(&self, address: u32) -> io::Result<u64> {
        let offset = (address & EE_MASK) as usize;
        self.0
            .get(offset..offset + 8)
            .and_then(|slice| <[u8; 8]>::try_from(slice).ok())
            .map(u64::from_le_bytes)
            .ok_or_else(|| other(format!("{address:#010x} is outside EE memory")))
    }
    fn byte(&self, address: u32) -> io::Result<u8> {
        let offset = (address & EE_MASK) as usize;
        self.0
            .get(offset)
            .copied()
            .ok_or_else(|| other(format!("{address:#010x} is outside EE memory")))
    }
    fn float(&self, address: u32) -> io::Result<f32> {
        self.word(address).map(f32::from_bits)
    }
    fn vector(&self, address: u32) -> io::Result<[f32; 4]> {
        let mut out = [0.0f32; 4];
        for (lane, value) in out.iter_mut().enumerate() {
            *value = self.float(address + lane as u32 * 4)?;
        }
        Ok(out)
    }
}

/// Every live particle engine one savestate holds, in ascending address order.
///
/// The scan is a vtable match plus the structural invariants the object must
/// satisfy — a pool pointer that resolves, a capacity inside [`MAX_CAPACITY`],
/// an `engine+0xAAC` no larger than that capacity, an alive bitmap with no bit
/// set past the capacity, a finite draw matrix and finite live elements. A
/// candidate that fails any of them is skipped rather than reported, because
/// the alternative is inventing elements out of unrelated heap.
///
/// `engine+0xAAC` is deliberately **not** required to equal the popcount; the
/// module note transcribes why the engine lets them differ.
pub fn read_engines(memory: &Path) -> io::Result<Vec<ConsoleEngine>> {
    let bytes =
        std::fs::read(memory).map_err(|error| other(format!("{}: {error}", memory.display())))?;
    read_engine_image(bytes)
}

/// [`read_engines`] over an EE image already in memory.
pub fn read_engine_image(bytes: Vec<u8>) -> io::Result<Vec<ConsoleEngine>> {
    let memory = Memory(bytes);
    let mut engines = Vec::new();
    let words = memory.0.len() / 4;
    for index in 0..words {
        let address = (index * 4) as u32;
        let Ok(vtable) = memory.word(address) else {
            continue;
        };
        if !ENGINE_VTABLES.contains(&vtable) {
            continue;
        }
        // A candidate that fails a structural check, or whose fields reach past
        // the image, is not a pool: it is skipped rather than read anyway.
        if let Ok(Some(engine)) = read_engine(&memory, address, vtable) {
            if engines.len() >= MAX_ENGINES {
                return Err(other(format!(
                    "more than {MAX_ENGINES} particle engines in this savestate; refusing rather \
                     than truncating"
                )));
            }
            engines.try_reserve(1).map_err(other)?;
            engines.push(engine);
        }
    }
    Ok(engines)
}

fn read_engine(memory: &Memory, address: u32, vtable: u32) -> io::Result<Option<ConsoleEngine>> {
    let pool = memory.word(address + 0xA80)?;
    if pool == 0 {
        return Ok(None);
    }
    let capacity = memory.word(pool + 0x0C)?;
    if capacity == 0 || capacity > MAX_CAPACITY {
        return Ok(None);
    }
    let array = memory.word(pool + 0x14)?;
    let bit_object = memory.word(pool + 0x1C)?;
    if array == 0 || bit_object == 0 {
        return Ok(None);
    }
    let alive_words = memory.word(bit_object + 0x08)?;
    if alive_words == 0 {
        return Ok(None);
    }
    let live = memory.word(address + 0xAAC)?;
    if live > capacity {
        return Ok(None);
    }
    let mut matrix = [[0.0f32; 4]; 4];
    for (row, values) in matrix.iter_mut().enumerate() {
        *values = memory.vector(address + 0x90 + row as u32 * 16)?;
    }
    if !matrix.iter().flatten().all(|value| value.is_finite()) {
        return Ok(None);
    }
    // The alive set is a bitmap of `capacity` bits, one 32-bit word at a time.
    let words = capacity.div_ceil(32);
    let mut alive = Vec::new();
    alive.try_reserve_exact(words as usize).map_err(other)?;
    for word in 0..words {
        alive.push(memory.word(alive_words + word * 4)?);
    }

    if let Some(last) = alive.last() {
        let used = capacity - (words - 1) * 32;
        if used < 32 && last >> used != 0 {
            return Ok(None);
        }
    }

    let connection = memory.word(pool + 0x10)?;
    let tail_array = (connection >= 2)
        .then(|| memory.word(pool + 0x20))
        .transpose()?
        .filter(|base| *base != 0);
    let popcount: u32 = alive.iter().map(|word| word.count_ones()).sum();
    let mut elements = Vec::new();
    elements
        .try_reserve_exact(popcount as usize)
        .map_err(other)?;
    for slot in 0..capacity {
        let word = alive[(slot / 32) as usize];
        if word & (1u32 << (slot % 32)) == 0 {
            continue;
        }
        let element = array + slot * ELEMENT_STRIDE;
        let tail = match tail_array {
            Some(base) => Some(memory.vector(base + slot * (connection - 1) * TAIL_STRIDE + 0x10)?),
            None => None,
        };
        let tail_colour = match tail_array {
            Some(base) => Some(memory.vector(base + slot * (connection - 1) * TAIL_STRIDE + 0x20)?),
            None => None,
        };
        let position = memory.vector(element + 0x10)?;
        let colour = memory.vector(element + 0x20)?;
        let quad = memory.vector(element + 0x80)?;
        // A live slot of a real pool holds numbers the VU wrote. Unrelated heap
        // that happens to sit behind a matching vtable does not, and this is
        // the second half of what the equality used to buy.
        if !position
            .iter()
            .chain(colour.iter())
            .chain(quad.iter())
            .all(|value| value.is_finite())
        {
            return Ok(None);
        }
        elements.push(ConsoleElement {
            slot: slot as usize,
            position,
            colour,
            quad,
            record: memory.word(element + 0xA4)? as i32,
            tail: tail.filter(|value| value.iter().all(|lane| lane.is_finite())),
            tail_colour: tail_colour.filter(|value| value.iter().all(|lane| lane.is_finite())),
        });
    }
    let mut alpha_registers = [0u64; 4];
    for (pass, value) in alpha_registers.iter_mut().enumerate() {
        *value = memory.long(address + 0x6F0 + 0x60 + pass as u32 * 16)?;
    }
    Ok(Some(ConsoleEngine {
        address,
        vtable,
        pool,
        capacity: capacity as usize,
        live: live as usize,
        matrix,
        width: memory.float(pool + 0x28)?,
        aa0: memory.float(address + 0xAA0)?,
        aa4: memory.float(address + 0xAA4)?,
        aa8: memory.float(address + 0xAA8)?,
        blend_index: memory.byte(address + 0xADC)?,
        layer: memory.byte(address + 0xAEC)?,
        renderer: memory.byte(address + 0xAED)?,
        transparent_gate: memory.byte(address + 0xAEE)?,
        local_sphere: memory.vector(address + 0xA50)?,
        world_sphere: memory.vector(address + 0xA60)?,
        alpha_registers,
        tex0: [
            memory.long(address + 0x6F0 + 0x30)?,
            memory.long(address + 0x6F0 + 0x40)?,
        ],
        elements,
    }))
}

/// The largest distance at which a console engine's translation is taken to be
/// a pack tree node's.
///
/// The map-6 readings match the decoded `engine_matrix` translations exactly —
/// `(332.0869, -53.7403, 213.5126)` and `(311.4103, -79.1047, 212.1151)` — so
/// this is a float-comparison tolerance, not a search radius.
pub const MATCH_EPSILON: f32 = 1.0e-2;

/// Match each console engine to the pack tree node whose authored engine matrix
/// puts it in the same place.
///
/// Returns `(engine index, tree index)` pairs. An engine that matches no node
/// belongs to a package this pack is not — an actor's tree, or another map's —
/// and is left out for the caller to name.
#[must_use]
pub fn match_nodes(engines: &[ConsoleEngine], pack: &MapParticlePack) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    for (index, engine) in engines.iter().enumerate() {
        let world = engine.translation();
        let found = pack.tree.iter().enumerate().find(|(_, node)| {
            !node.parameters.together
                && (0..3)
                    .all(|axis| (node.engine_matrix[3][axis] - world[axis]).abs() <= MATCH_EPSILON)
        });
        if let Some((tree, _)) = found {
            pairs.push((index, tree));
        }
    }
    pairs
}

pub fn engine_draws(
    engines: &[ConsoleEngine],
    pack: &MapParticlePack,
    prepared: &PackDraw,
    model_index: u32,
    notes: &mut Vec<String>,
) -> io::Result<Vec<EngineDraw>> {
    let pairs = match_nodes(engines, pack);
    if pairs.len() < engines.len() {
        notes.push(format!(
            "particles.console-engines-unmatched: {} of {} live console engine(s) sit at no tree node of {} and are not drawn (an actor's own create tree, or another package)",
            engines.len() - pairs.len(),
            engines.len(),
            pack.source_address
        ));
    }
    let mut draws = Vec::new();
    draws.try_reserve_exact(pairs.len()).map_err(other)?;
    for (index, tree) in pairs {
        let engine = &engines[index];
        let Some(entry) = prepared.entries.get(tree).and_then(Option::as_ref) else {
            // `prepare_pack` already named why this node has no draw.
            continue;
        };
        let node = pack.tree.get(tree);
        let sequence: &[SpriteRecord] = node
            .map(|node| node.sequence.as_slice())
            .unwrap_or_default();
        let mut elements = Vec::new();
        elements
            .try_reserve_exact(engine.elements.len())
            .map_err(other)?;
        let mut minimum = [f32::INFINITY; 3];
        let mut maximum = [f32::NEG_INFINITY; 3];
        // A filter sprite (renderer 5) samples the FilterTexture capture and
        // has no FISP sequence to index.
        let records = entry.textured && entry.image.is_some();
        for element in &engine.elements {
            if entry.shape == particle_draw::ElementShape::LineStrip {
                // Renderer 1: the head and the first stored tail are the
                // strip's first segment. This reader keeps one tail per slot,
                // so longer strips show only that segment.
                let centre = engine.world_position(element);
                for axis in 0..3 {
                    minimum[axis] = minimum[axis].min(centre[axis]);
                    maximum[axis] = maximum[axis].max(centre[axis]);
                }
                if let Some(previous) = element.tail {
                    let tail = engine.world_position(&ConsoleElement {
                        position: previous,
                        ..*element
                    });
                    let tail_colour = element.tail_colour.unwrap_or(element.colour);
                    elements.push(particle_draw::DrawElement {
                        centre,
                        tail: Some(tail),
                        rotation: [0.0; 3],
                        colour: element.colour,
                        tail_colour: Some(tail_colour),
                        element_colour: element.colour,
                        tail_element_colour: Some(tail_colour),
                        record_rgba: [1.0; 4],
                        corners: [[0.0; 2]; 4],
                        uvs: [[0.0; 2]; 4],
                    });
                }
                continue;
            }
            let record = usize::try_from(element.record)
                .ok()
                .and_then(|slot| sequence.get(slot));
            if records && record.is_none() {
                return Err(other(format!(
                    "{} node {}: console element {} holds sprite record {}, outside its \
                         {}-record sequence",
                    pack.source_address,
                    entry.node_index,
                    element.slot,
                    element.record,
                    sequence.len()
                )));
            }
            let record_rgba = if records {
                record.map_or([1.0; 4], |record| record.rgba)
            } else {
                [1.0; 4]
            };
            let (corners, uvs) = match entry.shape {
                particle_draw::ElementShape::FilterSprite { .. } => (
                    particle_draw::filter_corners(element.quad[3]),
                    [[0.0; 2]; 4],
                ),
                _ => (
                    record.map(SpriteRecord::corners).unwrap_or_default(),
                    record.map(SpriteRecord::uvs).unwrap_or_default(),
                ),
            };
            let centre = engine.world_position(element);
            for axis in 0..3 {
                minimum[axis] = minimum[axis].min(centre[axis]);
                maximum[axis] = maximum[axis].max(centre[axis]);
            }

            let tail = match (entry.shape, element.tail) {
                (
                    particle_draw::ElementShape::Line { extend_line, .. }
                    | particle_draw::ElementShape::BroadLine { extend_line, .. },
                    Some(previous),
                ) => {
                    let world = engine.world_position(&ConsoleElement {
                        position: previous,
                        ..*element
                    });
                    Some(std::array::from_fn(|lane| {
                        centre[lane] + extend_line * (world[lane] - centre[lane])
                    }))
                }
                _ => None,
            };
            let tail_element_colour = match (entry.shape, element.tail_colour) {
                (particle_draw::ElementShape::BroadLine { .. }, Some(colour)) => {
                    // Console Preprocedure already reduced the stored tail
                    // alpha. Program 5 reads it directly and only FTOI0s it;
                    // applying the publication adapter's loss would fade twice.
                    Some(colour)
                }
                (
                    particle_draw::ElementShape::Line {
                        tail_alpha_step, ..
                    },
                    Some(colour),
                ) => Some(particle_draw::line_tail_element_colour(
                    colour,
                    tail_alpha_step,
                )),
                _ => None,
            };
            let tail_colour = tail_element_colour.map(|colour| {
                std::array::from_fn(|lane| (colour[lane] * record_rgba[lane]).min(255.0))
            });
            elements.push(particle_draw::DrawElement {
                centre,
                tail,
                rotation: [element.quad[0], element.quad[1], element.quad[2]],
                colour: std::array::from_fn(|lane| {
                    (element.colour[lane] * record_rgba[lane]).min(255.0)
                }),
                tail_colour,
                element_colour: element.colour,
                tail_element_colour,
                record_rgba,
                corners,
                uvs,
            });
        }
        let bounds = BoundsInputs {
            width: Some(engine.width),
            aa0: engine.aa0,
            aa4: engine.aa4,
            aa8: engine.aa8,
        };
        draws.push(EngineDraw {
            label: format!(
                "{} node {} (console engine {:#010x})",
                pack.source_address, entry.node_index, engine.address
            ),
            model_index,
            node_index: entry.node_index,
            render_pass: node.map_or(0, |node| node.multipass.direct_pass),
            clone_passes: node.map_or(0, |node| node.multipass.clone_passes),
            screen_locked: false,
            bucket: entry.bucket,
            blend: entry.blend,
            // Packet +0x104 | state +0x2C, as the package fixes them
            // (particle renderer first chunk, depth_write_masked).
            zmsk: entry.zmsk,
            textured: entry.textured,
            shape: entry.shape,
            image: entry.image,
            sphere: particle_draw::engine_sphere(minimum, maximum, engine.elements.len(), bounds),
            sphere_complete: true,
            elements,
            // The savestate's pool holds the element colours **before**
            // `_$Vu1ShaderColorRateEnter` scales them: the shader writes back
            // into the VIF packet in VU memory, never into `pool+0x20`. So the
            // comparison render applies the same colour rate the playback path
            // does, from this node's own `SSFPARTICLE+0x2E`/`+0x58`.
            lit: node.is_some_and(|node| node.parameters.light_enable),
            light_rate: node.map_or(0.0, |node| node.parameters.light_rate),
            position: node.map_or([0.0; 3], |node| {
                [
                    node.engine_matrix[3][0],
                    node.engine_matrix[3][1],
                    node.engine_matrix[3][2],
                ]
            }),
            light_mask: node.map_or(0, |node| node.light_mask),
            programmable_colour_rate: [1.0; 4],
            colour_rate: None,
        });
    }
    Ok(draws)
}

/// The whole hook: one savestate's live pools as a [`SceneParticles`].
///
/// `page` is `None` — there is no published sprite page, and the content key
/// falls back to the pinned pack's own address and length, which is exactly the
/// identity a static comparison needs.
pub fn scene_particles(
    memory: &Path,
    pack: &Arc<MapParticlePack>,
    prepared: &PackDraw,
    model_index: u32,
) -> io::Result<SceneParticles> {
    let engines = read_engines(memory)?;
    let mut notes = Vec::new();
    let draws = engine_draws(&engines, pack, prepared, model_index, &mut notes)?;
    let live: usize = draws.iter().map(|draw| draw.elements.len()).sum();
    notes.push(format!(
        "particles.console-pool: {} live element(s) in {} engine(s) read out of {}, not simulated (particle engine vtables {:#010x}/{:#010x}, pool +0x14/+0x1C/+0x28)",
        live,
        draws.len(),
        memory.display(),
        ENGINE_VTABLES[0],
        ENGINE_VTABLES[1]
    ));
    for engine in &engines {
        if engine.chain_lag() != 0 {
            notes.push(format!(
                "particles.console-pool-chain-lag: engine {:#010x} holds {} alive slot(s) while engine+0xAAC reads {} ({:+}); the bitmap is what the pool holds, +0xAAC is the element count of the last Run's chain (zeroed, accumulated), and the pool procedure draws and counts an element (,) before retiring it",
                engine.address,
                engine.alive(),
                engine.live,
                engine.chain_lag()
            ));
        }
    }
    Ok(SceneParticles {
        // A console comparison is a still: there is no published tick.
        tick: 0,
        page: None,
        sources: vec![ParticleSourceDraws {
            pack: Arc::clone(pack),
            draws,
            persistence_flags_59d: None,
        }],
        tails: Vec::new(),
        notes,
    })
}
