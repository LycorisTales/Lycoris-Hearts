//! Prepared background queries used by a staged Fall operation.
//!
//! The source snapshot owns immutable prepared geometry and private mutable
//! group/scene state. A failed prediction never publishes either those writes
//! or the shared background query payload.
use super::{EventAssets, MapResource, World, field_landscape, map_object_animation};
use crate::{
    actors::ActorId,
    fall_control::{FallCross, FallQueries, NativeQuad},
};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GroundBinding {
    pub resource: Option<MapResource>,
    /// The background slot 0 status; bit 6 enables the height and cross
    /// queries.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GroundAdmission {
    Absent,
    Disabled,
    Enabled {
        resource: MapResource,
        geometry_digest: [u8; 32],
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BackgroundPayload {
    pub words_1430_145f: [u32; 12],
    pub rejected_14e0: u32,
}

impl BackgroundPayload {
    /// Clears the state, installs [0,-1,0,1], then sets rejection 1. The
    /// absent cross branch clears it again.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BackgroundWrite {
    Preserve,
    Replace(BackgroundPayload),
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct NativeHeight {
    pub height: f32,
    pub cache_write: BackgroundWrite,
    pub source: Option<GroundSourceIdentity>,
}

/// None represents undefined query memory, rather than a zero group.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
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

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct GroundFrame {
    pub animation_frame: Option<f32>,
    pub day: f32,
    pub objects: Vec<map_object_animation::Frame>,
    pub visibility: crate::background::BackgroundVisibility,
    pub landscape_visibility: crate::background::LandscapeVisibility,
    #[serde(default)]
    pub object_visibility: crate::background::ObjectVisibility,
    /// The auto rate's visibility per object of the bound map's tree.
    #[serde(default)]
    pub object_rates: Vec<Option<f32>>,
}

impl GroundFrame {
    #[must_use]
    pub fn view(&self) -> crate::background::ObjectVisibilityView<'_> {
        crate::background::ObjectVisibilityView {
            requests: &self.visibility,
            landscape: &self.landscape_visibility,
            objects: &self.object_visibility,
            rates: &self.object_rates,
        }
    }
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
    /// The attached RLF object's immediate parent Y, provided
    /// that parent is itself attached. This is distinct from a DNAL query.
    fn water_surface_height(&mut self, _group: u8) -> io::Result<Option<f32>> {
        Err(gap(
            "prepared source does not own the water surface hierarchy",
        ))
    }
    /// The landscape line iterator's group/edge order over this exact prepared
    /// RLF incarnation. Origins/attributes use retained group state.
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
            // This is the retained, source-transcribed status bit. A
            // missing provider answer is never used to infer this branch.
            Box::new(VacantGroundSource::new(GroundAdmission::Disabled, None)?)
        } else {
            let object_rates = binding.resource.map_or_else(Vec::new, |resource| {
                world.object_visibility_rates(resource.map)
            });
            let frame = GroundFrame {
                animation_frame: world.map.animation.evaluated_frame(),
                day: world.map.background_phase()?,
                objects: world.map.object_animation.frames.clone(),
                visibility: world.map.visibility.clone(),
                landscape_visibility: world.map.landscape_visibility.clone(),
                object_visibility: world.map.object_visibility.clone(),
                object_rates,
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
        // Query memory survives resource changes until the next writer.
        // Retain its historical source here: Height/Cross replaces the complete
        // payload before reading it, using the newly qualified source.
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
        // The prepared search answers in EE words (landscape_height): an
        // exponent-255 query Y comes back as the EE height word.
        let answer = self.source.height(point)?;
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
                // The height at the slid point owns the shared height state.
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

/// The cross-vector edge slide: rotate the clipped remainder along the
/// crossed landscape line. `None` is the near-perpendicular rejection (the
/// blocked tail).
pub(crate) fn edge_slide(
    from: NativeQuad,
    to: NativeQuad,
    segment: &crate::movement::CrossSegment,
) -> io::Result<Option<NativeQuad>> {
    use crate::fall_control::ee::{add, le, length2, lt, mul, neg, sub, vsqrt};
    const PI: f32 = f32::from_bits(0x4049_0fdb);
    const TAU: f32 = f32::from_bits(0x40c9_0fdb);
    const HALF_PI: f32 = f32::from_bits(0x3fc9_0fdb);
    const REJECT_LOW: f32 = f32::from_bits(0x3f9c_61aa);
    const REJECT_HIGH: f32 = f32::from_bits(0x3ff5_be0b);
    const BIAS: f32 = f32::from_bits(0x3e19_999a);
    // fmodf(angle, 2pi), then add.s 2pi when negative.
    let wrap = |angle: f32| {
        let wrapped = fmodf(angle, TAU);
        if lt(wrapped, 0.0) {
            add(wrapped, TAU)
        } else {
            wrapped
        }
    };
    // The signed angle from `motion` to `line`, folded into -PI..PI.
    let arc = |motion: f32, line: f32| {
        let (motion, line) = (wrap(motion), wrap(line));
        let mut delta = sub(line, motion);
        let mut positive = true;
        if lt(delta, 0.0) {
            delta = sub(motion, line);
            positive = false;
        }
        if lt(PI, delta) {
            positive = !positive;
            delta = sub(TAU, delta);
        }
        if positive { delta } else { neg(delta) }
    };
    // Direction operands are FPU sub.s with Y cleared, handed to atan2f.
    let motion = atan2f(sub(to.lane(2), from.lane(2)), sub(to.lane(0), from.lane(0)));
    let mut line = atan2f(
        sub(segment.b[2], segment.a[2]),
        sub(segment.b[0], segment.a[0]),
    );
    let mut turn = arc(motion, line);
    // abs.s clears the sign bit.
    let magnitude = f32::from_bits(turn.to_bits() & 0x7fff_ffff);
    if lt(REJECT_LOW, magnitude) && lt(magnitude, REJECT_HIGH) {
        return Ok(None);
    }
    if !le(magnitude, HALF_PI) {
        line = add(line, PI);
        turn = arc(motion, line);
    }
    line = if le(turn, 0.0) {
        sub(line, BIAS)
    } else {
        add(line, BIAS)
    };
    // VU length of (cross - to) with the cross point's Y, then VSQRT.
    let distance = vsqrt(length2([
        sub(segment.cross[0], to.lane(0)),
        segment.cross[1],
        sub(segment.cross[2], to.lane(2)),
        0.0,
    ]));
    // The precise cosine and sine.
    let [cosine, sine] = crate::head_look::precious_sincos(line)?;
    let mut out = from;
    out.0[0] = add(segment.cross[0], mul(distance, cosine)).to_bits();
    out.0[2] = add(segment.cross[2], mul(distance, sine)).to_bits();
    // Y is from.y; only XYZ of the result escapes the fall caller.
    Ok(Some(out))
}

/// An fdlibm-style atan2f without NaN/Inf arms, so every EE word takes the
/// integer tests (a zero or denormal word counts as zero).
pub(crate) fn atan2f(y: f32, x: f32) -> f32 {
    use crate::fall_control::ee::{div, sub};
    const PI: f32 = f32::from_bits(0x4049_0fda);
    const PI_LO: f32 = f32::from_bits(0x3422_2168);
    const HALF_PI: f32 = f32::from_bits(0x3fc9_0fda);
    let (hx, hy) = (x.to_bits() as i32, y.to_bits() as i32);
    let (ix, iy) = (hx & 0x7fff_ffff, hy & 0x7fff_ffff);
    if hx == 0x3f80_0000 {
        return atanf(y);
    }
    // 2 * sign(x) + sign(y).
    let m = ((hy as u32) >> 31) as i32 | ((hx >> 30) & 2);
    if iy <= 0x7f_ffff {
        return match m {
            0 | 1 => y,
            2 => PI,
            _ => f32::from_bits(0xc049_0fda),
        };
    }
    if ix <= 0x7f_ffff {
        return f32::from_bits(if hy < 0 { 0xbfc9_0fda } else { 0x3fc9_0fda });
    }
    // |y/x| past 2^60, a negative x below 2^-60, else atanf(fabsf(y/x));
    // fabsf clears the sign bit.
    let k = (iy - ix) >> 23;
    let z = if k >= 0x3d {
        HALF_PI
    } else if hx < 0 && k < -0x3c {
        0.0
    } else {
        atanf(f32::from_bits(div(y, x).to_bits() & 0x7fff_ffff))
    };
    match m {
        0 => z,
        1 => f32::from_bits(z.to_bits() ^ 0x8000_0000),
        2 => sub(PI, sub(z, PI_LO)),
        _ => sub(sub(z, PI_LO), PI),
    }
}

/// An fdlibm-style atanf without a NaN arm, with its own tables.
fn atanf(x: f32) -> f32 {
    use crate::fall_control::ee::{add, div, lt, mul, neg, sub};
    const ATANHI: [u32; 4] = [0x3eed_6338, 0x3f49_0fda, 0x3f7b_985d, 0x3fc9_0fda];
    const ATANLO: [u32; 4] = [0x31ac_3769, 0x3322_2167, 0x3314_0fb4, 0x33a2_2168];
    const AT: [u32; 11] = [
        0x3eaa_aaab,
        0xbe4c_cccc,
        0x3e12_4924,
        0xbde3_8e38,
        0x3dba_2e6e,
        0xbd9d_8795,
        0x3d88_6b34,
        0xbd6e_f16a,
        0x3d4b_da59,
        0xbd15_a221,
        0x3c85_69d7,
    ];
    let at = |index: usize| f32::from_bits(AT[index]);
    let hx = x.to_bits() as i32;
    let ix = hx & 0x7fff_ffff;
    if ix > 0x507f_ffff {
        let (high, low) = (f32::from_bits(ATANHI[3]), f32::from_bits(ATANLO[3]));
        return if hx > 0 {
            add(high, low)
        } else {
            sub(neg(high), low)
        };
    }
    let mut x = x;
    let id = if ix < 0x3ee0_0000 {
        // huge + x > 1 returns a tiny x unchanged.
        if ix < 0x3100_0000 && lt(1.0, add(x, f32::from_bits(0x7149_f2c9))) {
            return x;
        }
        None
    } else {
        x = f32::from_bits(x.to_bits() & 0x7fff_ffff);
        Some(if ix < 0x3f98_0000 {
            if ix < 0x3f30_0000 {
                x = div(sub(add(x, x), 1.0), add(x, 2.0));
                0
            } else {
                x = div(sub(x, 1.0), add(x, 1.0));
                1
            }
        } else if ix < 0x401c_0000 {
            x = div(sub(x, 1.5), add(mul(x, 1.5), 1.0));
            2
        } else {
            x = div(-1.0, x);
            3
        })
    };
    // The odd and even halves in w = z*z.
    let z = mul(x, x);
    let w = mul(z, z);
    let mut odd = mul(w, at(10));
    for index in [8, 6, 4, 2] {
        odd = mul(w, add(at(index), odd));
    }
    let s1 = mul(z, add(at(0), odd));
    let mut s2 = mul(w, at(9));
    for index in [7, 5, 3, 1] {
        s2 = mul(w, add(at(index), s2));
    }
    let Some(id) = id else {
        return sub(x, mul(x, add(s1, s2)));
    };
    let tail = sub(sub(mul(x, add(s1, s2)), f32::from_bits(ATANLO[id])), x);
    let result = sub(f32::from_bits(ATANHI[id]), tail);
    if hx < 0 { neg(result) } else { result }
}

/// An fdlibm-style fmodf without NaN arms; the remainder is formed on the
/// integer significands, so any EE word has its exact answer.
pub(crate) fn fmodf(x: f32, y: f32) -> f32 {
    use crate::fall_control::ee::{div, mul};
    // Zero[] = {+0, -0}, by the sign of x.
    let zero = |sign: i32| f32::from_bits(if sign == 0 { 0 } else { 0x8000_0000 });
    let mut hx = x.to_bits() as i32;
    let mut hy = (y.to_bits() & 0x7fff_ffff) as i32;
    let sign = hx & i32::MIN;
    hx ^= sign;
    if hy <= 0x7f_ffff {
        let product = mul(x, y);
        return div(product, product);
    }
    if hx < hy {
        return x;
    }
    if hx == hy {
        return zero(sign);
    }
    let ix = (hx >> 23) - 127;
    hx = if ix < -126 {
        hx << (-126 - ix)
    } else {
        (hx & 0x7f_ffff) | 0x80_0000
    };
    let mut iy = (hy >> 23) - 127;
    let mut subnormal = iy < -126;
    hy = if subnormal {
        hy << (-126 - iy)
    } else {
        (hy & 0x7f_ffff) | 0x80_0000
    };
    // One shift-subtract step per exponent difference.
    for _ in 0..ix - iy {
        let hz = hx - hy;
        if hz < 0 {
            hx += hx;
        } else if hz == 0 {
            return zero(sign);
        } else {
            hx = hz + hz;
        }
    }
    let hz = hx - hy;
    if hz >= 0 {
        hx = hz;
    }
    if hx == 0 {
        return zero(sign);
    }
    // Renormalise, then rebuild the word.
    if hx <= 0x7f_ffff {
        while hx <= 0x7f_ffff {
            hx += hx;
            iy -= 1;
        }
        subnormal = iy < -126;
    }
    f32::from_bits(if subnormal {
        ((hx >> (-126 - iy)) | sign) as u32
    } else {
        ((hx - 0x80_0000) | ((iy + 127) << 23) | sign) as u32
    })
}

/// The background height query over an enabled prepared landscape, in EE
/// words: an exponent-255 coordinate is an ordinary value. The shared height
/// state starts as reset(true); `group` returns each retained group state
/// after its attached-object refresh, then the landscape reports. The answer
/// is the selected normal height, else the query Y.
pub fn landscape_height(
    landscape: &lycoris_formats::rlf::Landscape<'_>,
    point: NativeQuad,
    max_triangles: usize,
    mut group: impl FnMut(usize) -> io::Result<field_landscape::Group>,
) -> io::Result<(f32, BackgroundPayload)> {
    use crate::fall_control::ee::{add, le, lt, neg, sub};
    const QUERY_DROP: f32 = 28.0;
    if landscape.groups.len() > 255 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "background group count exceeds its byte",
        ));
    }
    let reset = BackgroundPayload::reset(true);
    let (mut words, mut rejected) = (reset.words_1430_145f, reset.rejected_14e0);
    // The query drops 28 below Y and the event height adds it back; the
    // ceiling starts at FLT_MAX.
    let mut height = point.lane(1);
    let query_y = sub(height, QUERY_DROP);
    let event_y = add(QUERY_DROP, query_y);
    let mut camera = f32::MAX;
    let mut nearest: Option<f32> = None;
    for (index, record) in landscape.groups.iter().enumerate() {
        let state = group(index)?;
        let query = [point.lane(0), query_y, point.lane(2)];
        let Some(hit) = group_height(record, landscape.vertices, state, query, max_triangles)?
        else {
            continue;
        };
        let tag = (index as u32) << 24;
        match hit.kind {
            0 => {
                // Past 250 below is ignored; then the first
                // hit, the nearest above, or nearer below while below.
                if lt(hit.height, sub(query_y, 250.0)) {
                    continue;
                }
                let delta = sub(hit.height, query_y);
                let accept = match nearest {
                    None => true,
                    Some(previous) if lt(previous, 0.0) => lt(previous, delta),
                    Some(previous) => !le(delta, 0.0) && !le(previous, delta),
                };
                if accept {
                    height = hit.height;
                    nearest = Some(delta);
                    words[0] = (hit.payload & 0x00ff_ffff) | tag;
                    words[8..].copy_from_slice(&hit.auxiliary);
                    words[4] |= 1;
                    rejected = 0;
                }
            }
            1 | 3 => {
                // Within 50 of the event height.
                let difference = sub(hit.height, event_y);
                let distance = if lt(difference, 0.0) {
                    neg(difference)
                } else {
                    difference
                };
                if !le(distance, 50.0) {
                    continue;
                }
                if hit.kind == 3 {
                    words[1] = hit.payload;
                    words[4] |= 8;
                } else {
                    // Header byte0 bits 4..6 keep payload bytes 0..2.
                    let mut event = hit.payload;
                    for (bit, mask) in [(0x10, 0xffu32), (0x20, 0xff00), (0x40, 0x00ff_0000)] {
                        if state.flags & bit == 0 {
                            event &= !mask;
                        }
                    }
                    words[1] |= event;
                    words[4] |= 2;
                }
            }
            _ => {
                // The lowest ceiling above the query.
                if lt(query_y, hit.height) && lt(hit.height, camera) {
                    camera = hit.height;
                    words[2] = (hit.payload & 0x00ff_ffff) | tag;
                    words[4] |= 4;
                }
            }
        }
    }
    Ok((
        height,
        BackgroundPayload {
            words_1430_145f: words,
            rejected_14e0: rejected,
        },
    ))
}

struct GroupHeight {
    kind: u8,
    height: f32,
    payload: u32,
    auxiliary: [u32; 4],
}

/// The landscape height for one group: the hidden bit and local X/Z bounds,
/// then the first triangle all three edge tests admit. Kinds 4..7 leave a
/// result flag at 1, which the caller ignores.
fn group_height(
    group: &lycoris_formats::rlf::Group<'_>,
    vertices: &[u8],
    state: field_landscape::Group,
    point: [f32; 3],
    max_triangles: usize,
) -> io::Result<Option<GroupHeight>> {
    use crate::fall_control::ee::{add, le, lt, mul, sub};
    use lycoris_formats::reader::Reader;
    if state.flags & 0x8000 != 0 {
        return Ok(None);
    }
    let header = Reader::new(group.header);
    let bound = |offset| {
        header
            .u32(offset)
            .map(f32::from_bits)
            .map_err(io::Error::other)
    };
    let x = sub(point[0], state.origin[0]);
    let z = sub(point[2], state.origin[2]);
    if !le(bound(0x18)?, x) || !le(bound(0x20)?, z) || lt(bound(0x24)?, x) || lt(bound(0x2c)?, z) {
        return Ok(None);
    }
    let (triangles, tail) = group.triangles.as_chunks::<12>();
    if !tail.is_empty() || triangles.len() > max_triangles {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid or over-budget landscape triangles",
        ));
    }
    let vertex = |index: u16| -> io::Result<[u32; 4]> {
        let reader = Reader::new(vertices);
        let base = usize::from(index) * 16;
        let mut quad = [0; 4];
        for (lane, word) in quad.iter_mut().enumerate() {
            *word = reader.u32(base + lane * 4).map_err(io::Error::other)?;
        }
        Ok(quad)
    };
    // (q - p) x (point - p) in X/Z: mula.s, then msub.s's own product.
    let edge = |p: [f32; 4], q: [f32; 4]| {
        sub(
            mul(sub(q[0], p[0]), sub(z, p[2])),
            mul(sub(q[2], p[2]), sub(x, p[0])),
        )
    };
    for triangle in triangles {
        let reader = Reader::new(triangle);
        let index = |offset| reader.u16(offset).map_err(io::Error::other);
        let [a, b, c] = [vertex(index(0)?)?, vertex(index(2)?)?, vertex(index(4)?)?]
            .map(|quad| quad.map(f32::from_bits));
        if lt(edge(a, b), 0.0) || lt(edge(b, c), 0.0) || lt(edge(c, a), 0.0) {
            continue;
        }
        let kind = (state.flags & 7) as u8;
        let (height, auxiliary) = match kind {
            0 => (cross_point_y(x, z, a, b, c), vertex(index(6)?)?),
            1..=3 => (middle_point(a[1], b[1], c[1]), [0; 4]),
            _ => return Ok(None),
        };
        return Ok(Some(GroupHeight {
            kind,
            height: add(height, state.origin[1]),
            payload: reader.u32(8).map_err(io::Error::other)?,
            auxiliary,
        }));
    }
    Ok(None)
}

/// VU0 macro lanes then FPU: the plane through a, b, c at local x/z. A zero
/// is added before each product; a zero X/Z determinant divides by one.
fn cross_point_y(x: f32, z: f32, a: [f32; 4], b: [f32; 4], c: [f32; 4]) -> f32 {
    use crate::fall_control::ee::{add, div, eq, mul, sub};
    let lift = |value| add(0.0, value);
    let first = [sub(b[0], a[0]), sub(b[1], a[1]), sub(b[2], a[2])];
    let second = [sub(c[0], a[0]), sub(c[1], a[1]), sub(c[2], a[2])];
    let determinant = sub(lift(mul(first[0], second[2])), mul(first[2], second[0]));
    let normal_x = sub(
        mul(lift(first[1]), lift(second[2])),
        mul(lift(first[2]), lift(second[1])),
    );
    let normal_z = sub(
        mul(lift(first[0]), lift(second[1])),
        mul(lift(first[1]), lift(second[0])),
    );
    let sum = add(
        lift(mul(sub(x, a[0]), normal_x)),
        mul(sub(z, a[2]), normal_z),
    );
    let divisor = if eq(0.0, determinant) {
        1.0
    } else {
        determinant
    };
    add(div(sum, divisor), a[1])
}

/// The mean of the lowest and highest Y.
fn middle_point(a: f32, b: f32, c: f32) -> f32 {
    use crate::fall_control::ee::{add, le, lt, mul};
    let (mut low, mut high) = if lt(a, b) { (a, b) } else { (b, a) };
    if !le(low, c) {
        low = c;
    } else if lt(high, c) {
        high = c;
    }
    mul(0.5, add(low, high))
}

/// The landscape's cross-line search in the first-crossing form the cross
/// vector uses (nearest false), in EE words: local X/Z straddle tests per
/// edge, the crossing as start + motion*num/den, and the outputs moved by the
/// retained origin with cross Y zero.
pub fn landscape_cross_line(
    group: &lycoris_formats::rlf::Group<'_>,
    vertices: &[u8],
    state: field_landscape::Group,
    from: NativeQuad,
    to: NativeQuad,
    max_edges: usize,
) -> io::Result<Option<crate::movement::CrossSegment>> {
    use crate::fall_control::ee::{add, div, eq, lt, mul, sub};
    use lycoris_formats::reader::Reader;
    let (edges, tail) = group.edges.as_chunks::<4>();
    if !tail.is_empty() || edges.len() > max_edges {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid or over-budget landscape edges",
        ));
    }
    let origin = state.origin;
    let start = [sub(from.lane(0), origin[0]), sub(from.lane(2), origin[2])];
    let end = [sub(to.lane(0), origin[0]), sub(to.lane(2), origin[2])];
    let motion = [sub(end[0], start[0]), sub(end[1], start[1])];
    let vertex = |index: u16| -> io::Result<[f32; 3]> {
        let reader = Reader::new(vertices);
        let base = usize::from(index) * 16;
        let mut point = [0.0; 3];
        for (lane, value) in point.iter_mut().enumerate() {
            *value = f32::from_bits(reader.u32(base + lane * 4).map_err(io::Error::other)?);
        }
        Ok(point)
    };
    let placed = |p: [f32; 3]| {
        [
            add(p[0], origin[0]),
            add(p[1], origin[1]),
            add(p[2], origin[2]),
        ]
    };
    for edge in edges {
        let reader = Reader::new(edge);
        let first = vertex(reader.u16(0).map_err(io::Error::other)?)?;
        let second = vertex(reader.u16(2).map_err(io::Error::other)?)?;
        // The edge's ends lie on both sides of the motion.
        let behind = sub(start[1], first[2]);
        let side_a = add(
            mul(motion[0], behind),
            mul(motion[1], sub(first[0], start[0])),
        );
        let side_b = add(
            mul(motion[0], sub(start[1], second[2])),
            mul(motion[1], sub(second[0], start[0])),
        );
        if !lt(mul(side_a, side_b), 0.0) {
            continue;
        }
        // The motion's ends lie on both sides of the edge.
        let span = [sub(second[0], first[0]), sub(second[2], first[2])];
        let across = mul(span[1], sub(start[0], first[0]));
        let side_from = add(mul(span[0], sub(first[2], start[1])), across);
        let side_to = add(
            mul(span[0], sub(first[2], end[1])),
            mul(span[1], sub(end[0], first[0])),
        );
        if !lt(mul(side_from, side_to), 0.0) {
            continue;
        }
        // The product divides, not a precomputed parameter.
        let denominator = sub(mul(motion[0], span[1]), mul(motion[1], span[0]));
        if eq(0.0, denominator) {
            continue;
        }
        let numerator = sub(mul(span[0], behind), across);
        let cross = [
            add(start[0], div(mul(motion[0], numerator), denominator)),
            add(start[1], div(mul(motion[1], numerator), denominator)),
        ];
        return Ok(Some(crate::movement::CrossSegment {
            a: placed(first),
            b: placed(second),
            cross: [add(cross[0], origin[0]), 0.0, add(cross[1], origin[2])],
        }));
    }
    Ok(None)
}

fn runtime_digest(runtime: Option<&field_landscape::Runtime>) -> Option<[u8; 32]> {
    runtime.map(|runtime| {
        let mut hash = lycoris_core::digest::Digest::new();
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
