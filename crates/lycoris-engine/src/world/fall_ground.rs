//! Prepared native background queries used by a staged Fall operation.
//!
//! The source snapshot owns immutable prepared geometry and private mutable
//! group/scene state. A failed prediction never publishes either those writes
//! or the shared Background+1430 query payload.
use super::{EventAssets, MapResource, World, field_landscape, map_object_animation};
use crate::{
    actors::ActorId,
    fall_control::{FallCross, FallQueries, NativeQuad},
};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroundBinding {
    pub resource: Option<MapResource>,
    /// Native slot0 status at Background+6; bit6 enables GetHeight/GetCross.
    pub status: u16,
}

impl GroundBinding {
    pub fn from_world(world: &World) -> Self {
        let slot = &world.map.slots.slots()[0];
        Self {
            resource: slot.resource,
            status: slot.status,
        }
    }
    pub fn enabled(self) -> bool {
        self.status & 0x40 != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroundAdmission {
    Absent,
    Disabled,
    Enabled {
        resource: MapResource,
        geometry_digest: [u8; 32],
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroundSourceIdentity {
    pub resource: MapResource,
    pub archive_digest: [u8; 32],
    /// None is a verified null attachment5 in this exact prepared archive.
    pub geometry_digest: Option<[u8; 32]>,
}

impl GroundSourceIdentity {
    pub(crate) fn fold(&self, word: &mut impl FnMut(u32)) {
        word(self.resource.map);
        word(self.resource.serial as u32);
        word((self.resource.serial >> 32) as u32);
        word(self.resource.disk.is_some().into());
        if let Some(disk) = self.resource.disk {
            word(disk.0);
        }
        for chunk in self.archive_digest.chunks_exact(4) {
            word(u32::from_le_bytes(chunk.try_into().unwrap()));
        }
        word(self.geometry_digest.is_some().into());
        if let Some(hash) = self.geometry_digest {
            for chunk in hash.chunks_exact(4) {
                word(u32::from_le_bytes(chunk.try_into().unwrap()));
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackgroundPayload {
    pub words_1430_145f: [u32; 12],
    pub rejected_14e0: u32,
}

impl BackgroundPayload {
    /// USA2730F0..273120 clears 48 bytes, installs [0,-1,0,1], then
    /// sets rejection1. The absent Cross branch2738E0..273910 clears it again.
    pub fn reset(rejected: bool) -> Self {
        let mut words = [0; 12];
        words[9] = (-1.0f32).to_bits();
        words[11] = 1.0f32.to_bits();
        Self {
            words_1430_145f: words,
            rejected_14e0: rejected.into(),
        }
    }
    pub fn selector(self) -> u8 {
        (self.words_1430_145f[0] >> 24) as u8
    }
    pub fn accepted(self) -> bool {
        self.rejected_14e0 == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundWrite {
    Preserve,
    Replace(BackgroundPayload),
}

#[derive(Debug, Clone, Copy)]
pub struct NativeHeight {
    pub height: f32,
    pub cache_write: BackgroundWrite,
    pub source: Option<GroundSourceIdentity>,
}

/// None represents undefined native query memory, rather than a zero group.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackgroundQueryState {
    pub payload: Option<BackgroundPayload>,
    pub source: Option<GroundSourceIdentity>,
}

impl BackgroundQueryState {
    pub fn selector(&self) -> io::Result<u8> {
        self.payload
            .map(BackgroundPayload::selector)
            .ok_or_else(|| gap("Fall background1433 was read before a qualified native writer"))
    }
    pub fn apply(&mut self, write: BackgroundWrite, source: Option<GroundSourceIdentity>) {
        if let BackgroundWrite::Replace(payload) = write {
            self.payload = Some(payload);
            self.source = source;
        }
    }
    pub fn is_pristine(&self) -> bool {
        self.payload.is_none() && self.source.is_none()
    }
    pub fn fold_digest(&self, mut word: impl FnMut(u32)) {
        word(self.payload.is_some().into());
        if let Some(payload) = self.payload {
            for lane in payload.words_1430_145f {
                word(lane);
            }
            word(payload.rejected_14e0);
        }
        word(self.source.is_some().into());
        if let Some(source) = self.source {
            source.fold(&mut word);
        }
    }
}

#[derive(Clone)]
pub struct GroundFrame {
    pub animation_frame: Option<f32>,
    pub day: f32,
    pub objects: Vec<map_object_animation::Frame>,
    pub visibility: crate::background::BackgroundVisibility,
    pub landscape_visibility: crate::background::LandscapeVisibility,
}

/// Implementations must snapshot prepared data only: no file access,
/// decompression, callbacks or provider-global group mutations during Run.
pub trait PreparedGroundSource {
    fn admission(&self) -> GroundAdmission;
    fn identity(&self) -> Option<GroundSourceIdentity>;
    fn height(&mut self, point: NativeQuad) -> io::Result<NativeHeight>;
    fn cross_line(
        &mut self,
        group: u8,
        from: NativeQuad,
        to: NativeQuad,
    ) -> io::Result<Option<crate::movement::CrossSegment>>;
    fn runtime(&self) -> io::Result<Option<field_landscape::Runtime>>;
    /// USA294284: the attached RLF object's immediate parent Y, provided
    /// that parent is itself attached. This is distinct from a DNAL query.
    fn water_surface_height(&mut self, _group: u8) -> io::Result<Option<f32>> {
        Err(gap(
            "prepared source does not own the water surface hierarchy",
        ))
    }
    /// CLandscapeLineIterator's group/edge order over this exact prepared RLF
    /// incarnation. Origins/attributes use retained native group state.
    fn battle_lines(&mut self) -> io::Result<Vec<crate::combat::movement::LandscapeLine>> {
        Err(gap(
            "prepared source does not own battlefield line iteration",
        ))
    }
}

pub struct VacantGroundSource {
    admission: GroundAdmission,
    source: Option<GroundSourceIdentity>,
}
impl VacantGroundSource {
    pub fn new(
        admission: GroundAdmission,
        source: Option<GroundSourceIdentity>,
    ) -> io::Result<Self> {
        if matches!(admission, GroundAdmission::Enabled { .. }) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "vacant source cannot admit geometry",
            ));
        }
        Ok(Self { admission, source })
    }
}
impl PreparedGroundSource for VacantGroundSource {
    fn admission(&self) -> GroundAdmission {
        self.admission
    }
    fn identity(&self) -> Option<GroundSourceIdentity> {
        self.source
    }
    fn height(&mut self, point: NativeQuad) -> io::Result<NativeHeight> {
        Ok(NativeHeight {
            height: point.to_f32()[1],
            cache_write: BackgroundWrite::Preserve,
            source: self.source,
        })
    }
    fn cross_line(
        &mut self,
        _: u8,
        _: NativeQuad,
        _: NativeQuad,
    ) -> io::Result<Option<crate::movement::CrossSegment>> {
        Ok(None)
    }
    fn runtime(&self) -> io::Result<Option<field_landscape::Runtime>> {
        Ok(None)
    }
    fn water_surface_height(&mut self, _group: u8) -> io::Result<Option<f32>> {
        Ok(None)
    }
    fn battle_lines(&mut self) -> io::Result<Vec<crate::combat::movement::LandscapeLine>> {
        Ok(Vec::new())
    }
}

pub struct PreparedFallGround {
    binding: GroundBinding,
    base_query: BackgroundQueryState,
    base_runtime: Option<[u8; 32]>,
    query: BackgroundQueryState,
    source: Box<dyn PreparedGroundSource>,
    failed: bool,
}

impl PreparedFallGround {
    pub fn new(world: &World, assets: &mut dyn EventAssets) -> io::Result<Self> {
        let binding = GroundBinding::from_world(world);
        let runtime = binding
            .resource
            .and_then(|resource| world.map.landscape_runtimes.get(&resource.serial));
        let source: Box<dyn PreparedGroundSource> = if !binding.enabled() {
            // This is the retained, source-transcribed native status bit. A
            // missing provider answer is never used to infer this branch.
            Box::new(VacantGroundSource::new(GroundAdmission::Disabled, None)?)
        } else {
            let frame = GroundFrame {
                animation_frame: world.map.animation.evaluated_frame(),
                day: world.map.background_phase()?,
                objects: world.map.object_animation.frames.clone(),
                visibility: world.map.visibility.clone(),
                landscape_visibility: world.map.landscape_visibility.clone(),
            };
            assets.prepare_native_fall_ground(binding, runtime, &frame)?
        };
        match source.admission() {
            GroundAdmission::Enabled {
                resource,
                geometry_digest,
            } => {
                if binding.resource != Some(resource)
                    || !binding.enabled()
                    || source.identity().is_none_or(|identity| {
                        identity.resource != resource
                            || identity.geometry_digest != Some(geometry_digest)
                    })
                {
                    return Err(gap(
                        "Fall prepared geometry/resource identity is unqualified",
                    ));
                }
                if let Some(runtime) = runtime
                    && (runtime.resource != resource || runtime.ground_source != source.identity())
                {
                    return Err(gap(
                        "Fall retained terrain has no matching prepared content identity",
                    ));
                }
            }
            GroundAdmission::Absent
                if source.identity().is_none_or(|identity| {
                    Some(identity.resource) != binding.resource
                        || identity.geometry_digest.is_some()
                }) =>
            {
                return Err(gap(
                    "Fall landscape absence has no matching prepared source proof",
                ));
            }
            GroundAdmission::Disabled if binding.enabled() => {
                return Err(gap(
                    "Fall provider cannot disable an attached native background",
                ));
            }
            _ => {}
        }
        // Native query memory survives resource changes until the next writer.
        // Retain its historical source here: Height/Cross replaces the complete
        // payload before reading1433, using the newly qualified source.
        Ok(Self {
            binding,
            base_query: world.background_query.clone(),
            base_runtime: runtime_digest(runtime),
            query: world.background_query.clone(),
            source,
            failed: false,
        })
    }

    pub fn query_state(&self) -> &BackgroundQueryState {
        &self.query
    }

    pub fn water_surface_height(&mut self, group: u8) -> io::Result<Option<f32>> {
        if self.failed {
            return Err(gap("ground transaction contains a refused query"));
        }
        let result = self.source.water_surface_height(group).and_then(|height| {
            if height.is_some_and(|height| !height.is_finite()) {
                Err(gap("water surface height is nonfinite"))
            } else {
                Ok(height)
            }
        });
        self.failed |= result.is_err();
        result
    }

    pub fn battle_lines(&mut self) -> io::Result<Vec<crate::combat::movement::LandscapeLine>> {
        if self.failed {
            return Err(gap("ground transaction contains a refused query"));
        }
        let result = self.source.battle_lines().and_then(|lines| {
            if lines.len() > crate::combat::movement::MAX_BATTLE_LINES {
                Err(gap("prepared battlefield line budget exceeded"))
            } else {
                Ok(lines)
            }
        });
        self.failed |= result.is_err();
        result
    }

    pub fn validate(&self, world: &World, actor: ActorId) -> io::Result<()> {
        if self.failed {
            return Err(gap("Fall ground transaction contains a refused query"));
        }
        if world.actors.get(actor).is_none() {
            return Err(gap("Fall actor incarnation changed before ground commit"));
        }
        let runtime = self
            .binding
            .resource
            .and_then(|resource| world.map.landscape_runtimes.get(&resource.serial));
        if GroundBinding::from_world(world) != self.binding
            || world.background_query != self.base_query
            || runtime_digest(runtime) != self.base_runtime
        {
            return Err(gap(
                "Fall background/query incarnation changed before ground commit",
            ));
        }
        Ok(())
    }

    pub fn commit(self, world: &mut World, actor: ActorId) -> io::Result<()> {
        // Collect/validate every fallible result before changing either owner.
        let runtime = self.source.runtime()?;
        if let Some(runtime) = &runtime {
            runtime.validate_bounds()?;
            if Some(runtime.resource) != self.binding.resource {
                return Err(gap("Fall staged terrain belongs to a different resource"));
            }
            if runtime.ground_source != self.source.identity() {
                return Err(gap(
                    "Fall staged terrain changed its prepared content identity",
                ));
            }
        }
        self.validate(world, actor)?;
        world.background_query = self.query;
        if let Some(runtime) = runtime {
            world
                .map
                .landscape_runtimes
                .insert(runtime.resource.serial, runtime);
        }
        Ok(())
    }

    fn get_height(&mut self, point: NativeQuad) -> io::Result<f32> {
        finite_xyz(point)?;
        let answer = self.source.height(point)?;
        if !answer.height.is_finite() {
            return Err(gap("Fall native height is nonfinite"));
        }
        if matches!(self.source.admission(), GroundAdmission::Enabled { .. })
            && matches!(answer.cache_write, BackgroundWrite::Preserve)
        {
            return Err(gap(
                "Fall enabled height omitted its complete native cache write",
            ));
        }
        if matches!(answer.cache_write, BackgroundWrite::Replace(_))
            && answer.source != self.source.identity()
        {
            return Err(gap(
                "Fall height cache write changed its qualified source identity",
            ));
        }
        self.query.apply(answer.cache_write, answer.source);
        Ok(answer.height)
    }

    fn get_cross(
        &mut self,
        selector: u32,
        from: NativeQuad,
        to: NativeQuad,
    ) -> io::Result<FallCross> {
        finite_xyz(from)?;
        finite_xyz(to)?;
        if !matches!(self.source.admission(), GroundAdmission::Enabled { .. }) {
            self.query.apply(
                BackgroundWrite::Replace(BackgroundPayload::reset(false)),
                self.source.identity(),
            );
            return Ok(FallCross {
                out: to,
                accepted: true,
                selector: self.query.selector()?,
            });
        }
        let high = selector >> 8;
        let destination_y = self.get_height(to)?;
        let destination = self
            .query
            .payload
            .ok_or_else(|| gap("Fall destination query omitted background1433"))?;
        if destination.accepted()
            && crate::movement::take_height(destination.words_1430_145f[0], high)
        {
            let mut out = to;
            out.0[1] = destination_y.to_bits();
            return Ok(FallCross {
                out,
                accepted: true,
                selector: self.query.selector()?,
            });
        }
        let first = selector as u8;
        let mut segment = self.source.cross_line(first, from, to)?;
        if segment.is_none() && first != destination.selector() {
            segment = self.source.cross_line(destination.selector(), from, to)?;
        }
        if let Some(segment) = segment.filter(|_| high & 4 != 0) {
            if let Some(slid) = edge_slide(from, to, &segment)? {
                // USA272E10..272E5C: GetHeight(slid) owns the 1430 payload.
                let slid_y = self.get_height(slid)?;
                let answer = self
                    .query
                    .payload
                    .ok_or_else(|| gap("Fall edge-slide query omitted background1433"))?;
                if answer.accepted()
                    && crate::movement::take_height(answer.words_1430_145f[0], high)
                {
                    let mut out = slid;
                    out.0[1] = slid_y.to_bits();
                    return Ok(FallCross {
                        out,
                        accepted: true,
                        selector: self.query.selector()?,
                    });
                }
            }
        }
        let floor = self.get_height(from)?;
        let mut out = from;
        out.0[1] = floor.to_bits();
        Ok(FallCross {
            out,
            accepted: false,
            selector: self.query.selector()?,
        })
    }
}

impl FallQueries for PreparedFallGround {
    fn height(&mut self, point: NativeQuad) -> io::Result<f32> {
        if self.failed {
            return Err(gap("Fall ground transaction contains a refused query"));
        }
        let result = self.get_height(point);
        self.failed |= result.is_err();
        result
    }
    fn cross(&mut self, selector: u32, from: NativeQuad, to: NativeQuad) -> io::Result<FallCross> {
        if self.failed {
            return Err(gap("Fall ground transaction contains a refused query"));
        }
        let result = self.get_cross(selector, from, to);
        self.failed |= result.is_err();
        result
    }
}

/// CBackGround::GetCrossVector edge slide, USA272AD8..272E0C: rotate the
/// clipped remainder along the crossed landscape line. `None` is the native
/// near-perpendicular rejection (branch to the blocked tail at 272E68).
fn edge_slide(
    from: NativeQuad,
    to: NativeQuad,
    segment: &crate::movement::CrossSegment,
) -> io::Result<Option<NativeQuad>> {
    use crate::camera_runtime::r5900::{add, mul, sub};
    const PI: f32 = f32::from_bits(0x4049_0fdb);
    const TAU: f32 = f32::from_bits(0x40c9_0fdb);
    const HALF_PI: f32 = f32::from_bits(0x3fc9_0fdb);
    const REJECT_LOW: f32 = f32::from_bits(0x3f9c_61aa);
    const REJECT_HIGH: f32 = f32::from_bits(0x3ff5_be0b);
    const BIAS: f32 = f32::from_bits(0x3e19_999a);
    // fmodf(angle, 2pi), then add.s 2pi when negative.
    let wrap = |angle: f32| {
        let wrapped = angle % TAU;
        if wrapped < 0.0 {
            add(wrapped, TAU)
        } else {
            wrapped
        }
    };
    // USA272B10..272BE8 (repeated at 272C58..272D38).
    let arc = |motion: f32, line: f32| {
        let (motion, line) = (wrap(motion), wrap(line));
        let mut delta = sub(line, motion);
        let mut positive = true;
        if delta < 0.0 {
            delta = sub(motion, line);
            positive = false;
        }
        if PI < delta {
            positive = !positive;
            delta = sub(TAU, delta);
        }
        if positive { delta } else { -delta }
    };
    let (from_f, to_f) = (from.to_f32(), to.to_f32());
    // 2729BC..2729FC: direction operands are FPU sub.s with Y cleared.
    // atan2f(z, x) is the SDK libm wrapper121678, evaluated in host f32.
    let motion = sub(to_f[2], from_f[2]).atan2(sub(to_f[0], from_f[0]));
    let mut line = sub(segment.b[2], segment.a[2]).atan2(sub(segment.b[0], segment.a[0]));
    let mut turn = arc(motion, line);
    let magnitude = turn.abs();
    if REJECT_LOW < magnitude && magnitude < REJECT_HIGH {
        return Ok(None);
    }
    if !(magnitude <= HALF_PI) {
        line = add(line, PI);
        turn = arc(motion, line);
    }
    line = if turn <= 0.0 {
        sub(line, BIAS)
    } else {
        add(line, BIAS)
    };
    // 272D78..272DC8: VU length of (cross - to) with the cross point's Y.
    let dx = sub(segment.cross[0], to_f[0]);
    let dy = segment.cross[1];
    let dz = sub(segment.cross[2], to_f[2]);
    let distance = add(add(mul(dx, dx), mul(dy, dy)), mul(dz, dz)).sqrt();
    // precious_cosf1E8F70 / precious_sinf1E9140.
    let [cosine, sine] = crate::head_look::precious_sincos(line)?;
    let mut out = from;
    out.0[0] = add(segment.cross[0], mul(distance, cosine)).to_bits();
    out.0[2] = add(segment.cross[2], mul(distance, sine)).to_bits();
    // Y is from.y (272DE8); only XYZ of the result escapes the Fall caller.
    finite_xyz(out)?;
    Ok(Some(out))
}

fn finite_xyz(point: NativeQuad) -> io::Result<()> {
    if point.to_f32()[..3].iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(gap("Fall background query has unqualified nonfinite XYZ"))
    }
}
fn runtime_digest(runtime: Option<&field_landscape::Runtime>) -> Option<[u8; 32]> {
    runtime.map(|runtime| {
        let mut hash = lycoris_core::sha256::Sha256::new();
        runtime.fold(&mut |word| hash.update(&word.to_le_bytes()));
        hash.finish()
    })
}
fn gap(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}

#[cfg(test)]
#[path = "../../tests/unit/world/fall_ground/tests.rs"]
mod tests;
