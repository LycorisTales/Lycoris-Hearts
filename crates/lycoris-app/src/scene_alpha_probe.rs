//! Bounded CPU input histogram only. Never changes a draw or proves a shader
//! fragment's alpha by inference from normalized filtering/interpolation.
use super::{BlendMode, COLOUR_LANE_OFFSET, ClipState, ScenePass, VERTEX_STRIDE};
use std::{
    cell::Cell,
    collections::BTreeMap,
    marker::PhantomData,
    rc::Rc,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Instant,
};

const PICTURE_PERIOD: u64 = 30;
const MAX_PICTURES: usize = 256;
const MAX_BINS: usize = 256;
const MAX_TRIANGLES: u64 = 65_536;

#[derive(Clone, Copy)]
struct PictureTag {
    epoch: u64,
    tick: u64,
    map: i64,
}

thread_local! {
    static PICTURE_TAG: Cell<Option<PictureTag>> = const { Cell::new(None) };
}

/// Keep the exact packet identity even when an ahead picture is encoded before
/// it is accepted/displayed. This guard cannot move to another thread.
pub(crate) struct PictureContext {
    previous: Option<PictureTag>,
    _same_thread: PhantomData<Rc<()>>,
}

pub(crate) fn picture_context(epoch: u64, tick: u64, map: i64) -> Option<PictureContext> {
    enabled().then(|| PictureContext {
        previous: PICTURE_TAG.replace(Some(PictureTag { epoch, tick, map })),
        _same_thread: PhantomData,
    })
}

impl Drop for PictureContext {
    fn drop(&mut self) {
        PICTURE_TAG.set(self.previous);
    }
}

pub(crate) fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        let requested = std::env::var_os("LYCORIS_ALPHA_INPUT_PROBE")
            .is_some_and(|value| value == "1");
        if !requested { return false; }
        if !crate::metrics::cadence_probe::enabled() {
            eprintln!("ALPHAINPUT requested=1 active=0 reason=LYCORIS_CADENCE_PROBE is required");
            return false;
        }
        eprintln!("ALPHAINPUT requested=1 active=1 period={PICTURE_PERIOD} max_pictures={MAX_PICTURES} max_bins={MAX_BINS} max_triangles={MAX_TRIANGLES}; CPU input facts, not fragment alpha");
        true
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TextureExtent {
    pub minimum: u8,
    pub maximum: u8,
    pub levels: u32,
}

impl TextureExtent {
    pub(crate) fn from_levels<'a>(levels: impl Iterator<Item = &'a [[u8; 4]]>) -> Option<Self> {
        let mut result = Self {
            minimum: u8::MAX,
            maximum: 0,
            levels: 0,
        };
        for level in levels {
            if level.is_empty() {
                return None;
            }
            result.levels = result.levels.checked_add(1)?;
            for pixel in level {
                result.minimum = result.minimum.min(pixel[3]);
                result.maximum = result.maximum.max(pixel[3]);
            }
        }
        (result.levels != 0).then_some(result)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct TextureReceipt {
    pub kind: &'static str,
    pub extent: Option<TextureExtent>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Bin {
    material: usize,
    kind: &'static str,
    texture_min: i16,
    texture_max: i16,
    texture_levels: u32,
    vertex_min: i16,
    vertex_max: i16,
}

impl Bin {
    fn unknown(material: usize, reason: &'static str) -> Self {
        Self {
            material,
            kind: reason,
            texture_min: -1,
            texture_max: -1,
            texture_levels: 0,
            vertex_min: -1,
            vertex_max: -1,
        }
    }

    fn native_128_inputs(&self) -> bool {
        self.vertex_min == 128
            && self.vertex_max == 128
            && (self.kind == "untextured"
                || (self.kind == "immutable_upload"
                    && self.texture_min == 128
                    && self.texture_max == 128))
    }
}

pub(crate) struct AlphaInputProbe {
    owner: u64,
    picture: u64,
    active: bool,
    tag: Option<PictureTag>,
    alpha_triangles: u64,
    inspected: u64,
    triangle_limit_excluded: u64,
    feedback_groups: u64,
    native_128_input_triangles: u64,
    native_128_input_groups: u64,
    mixed_input_groups: u64,
    overflow_bin_triangles: u64,
    elapsed_ms: f64,
    bins: BTreeMap<Bin, u64>,
    texture_receipts: BTreeMap<usize, TextureReceipt>,
}

impl AlphaInputProbe {
    pub(crate) fn new() -> Option<Self> {
        if !enabled() {
            return None;
        }
        static OWNER: AtomicU64 = AtomicU64::new(1);
        Some(Self {
            owner: OWNER.fetch_add(1, Ordering::Relaxed),
            picture: 0,
            active: false,
            tag: None,
            alpha_triangles: 0,
            inspected: 0,
            triangle_limit_excluded: 0,
            feedback_groups: 0,
            native_128_input_triangles: 0,
            native_128_input_groups: 0,
            mixed_input_groups: 0,
            overflow_bin_triangles: 0,
            elapsed_ms: 0.0,
            bins: BTreeMap::new(),
            texture_receipts: BTreeMap::new(),
        })
    }

    pub(crate) fn begin_picture(&mut self) {
        self.picture = self.picture.saturating_add(1);
        self.active = false;
        if self.picture % PICTURE_PERIOD != 1 {
            return;
        }
        static PICTURES: AtomicUsize = AtomicUsize::new(0);
        if PICTURES
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                (count < MAX_PICTURES).then_some(count + 1)
            })
            .is_err()
        {
            static EXHAUSTED: AtomicBool = AtomicBool::new(false);
            if !EXHAUSTED.swap(true, Ordering::Relaxed) {
                eprintln!(
                    "ALPHAINPUT sample_budget_exhausted={MAX_PICTURES}; later pictures are unmeasured"
                );
            }
            return;
        }
        self.active = true;
        self.tag = PICTURE_TAG.get();
        self.alpha_triangles = 0;
        self.inspected = 0;
        self.triangle_limit_excluded = 0;
        self.feedback_groups = 0;
        self.native_128_input_triangles = 0;
        self.native_128_input_groups = 0;
        self.mixed_input_groups = 0;
        self.overflow_bin_triangles = 0;
        self.elapsed_ms = 0.0;
        self.bins.clear();
        self.texture_receipts.clear();
    }

    pub(super) fn observe_group(
        &mut self,
        scene: &ScenePass,
        state: &ClipState,
        selected: &[(usize, u32, u32)],
        feedback: bool,
    ) {
        if !self.active {
            return;
        }
        let started = Instant::now();
        let mut group_triangles = 0;
        let mut group_native = 0;
        if feedback {
            self.feedback_groups += 1;
        }
        for &(index, start, count) in selected {
            let Some(item) = scene.items.get(index) else {
                continue;
            };
            if item.shadow || item.key.blend != BlendMode::Alpha {
                continue;
            }
            let texture = if !item.key.textured {
                TextureReceipt {
                    kind: "untextured",
                    extent: None,
                }
            } else if let Some(receipt) = self.texture_receipts.get(&item.material) {
                *receipt
            } else if self.texture_receipts.len() < MAX_BINS {
                let receipt = scene.materials.alpha_input_receipt(item.material);
                self.texture_receipts.insert(item.material, receipt);
                receipt
            } else {
                TextureReceipt {
                    kind: "material_cache_limit",
                    extent: None,
                }
            };
            let triangles = u64::from(count / 3);
            self.alpha_triangles += triangles;
            group_triangles += triangles;
            for ordinal in 0..triangles {
                if self.inspected >= MAX_TRIANGLES {
                    self.triangle_limit_excluded += triangles - ordinal;
                    break;
                }
                self.inspected += 1;
                let bin = start.checked_add((ordinal * 3) as u32).map_or_else(
                    || Bin::unknown(item.material, "index_range"),
                    |triangle| triangle_bin(scene, state, index, triangle, texture),
                );
                if bin.native_128_inputs() {
                    group_native += 1;
                    self.native_128_input_triangles += 1;
                }
                if let Some(count) = self.bins.get_mut(&bin) {
                    *count += 1;
                } else if self.bins.len() < MAX_BINS {
                    self.bins.insert(bin, 1);
                } else {
                    self.overflow_bin_triangles += 1;
                }
            }
        }
        if feedback && group_triangles != 0 {
            if group_native == group_triangles {
                self.native_128_input_groups += 1;
            } else if group_native != 0 {
                self.mixed_input_groups += 1;
            }
        }
        self.elapsed_ms += started.elapsed().as_secs_f64() * 1000.0;
    }

    pub(crate) fn finish_picture(&mut self, alpha_cap: bool) {
        if !self.active {
            return;
        }
        self.active = false;
        crate::metrics::cadence_probe::record(
            "alpha_input_summary",
            &format!(
                "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{:.6}",
                self.owner,
                self.picture,
                self.tag.map_or(-1, |tag| i128::from(tag.epoch)),
                self.tag.map_or(-1, |tag| i128::from(tag.tick)),
                self.tag.map_or(-1, |tag| tag.map),
                u8::from(alpha_cap),
                self.alpha_triangles,
                self.inspected,
                self.triangle_limit_excluded,
                self.feedback_groups,
                self.native_128_input_triangles,
                self.native_128_input_groups,
                self.mixed_input_groups,
                self.overflow_bin_triangles,
                self.elapsed_ms
            ),
        );
        for (bin, count) in &self.bins {
            crate::metrics::cadence_probe::record(
                "alpha_input_bin",
                &format!(
                    "{},{},{},{},{},{},{},{},{},{}",
                    self.owner,
                    self.picture,
                    bin.material,
                    bin.kind,
                    bin.texture_min,
                    bin.texture_max,
                    bin.texture_levels,
                    bin.vertex_min,
                    bin.vertex_max,
                    count
                ),
            );
        }
    }
}

fn triangle_bin(
    scene: &ScenePass,
    state: &ClipState,
    item_index: usize,
    triangle: u32,
    texture: TextureReceipt,
) -> Bin {
    let Some(item) = scene.items.get(item_index) else {
        return Bin::unknown(usize::MAX, "missing_item");
    };
    let unknown = |reason| Bin::unknown(item.material, reason);
    if item_index >= scene.particle_offset.item_base {
        return unknown("particle");
    }
    let Some(package) = scene
        .offsets
        .partition_point(|offset| offset.item_base <= item_index)
        .checked_sub(1)
    else {
        return unknown("package_owner");
    };
    let Some((build, offset)) = scene.builds.get(package).zip(scene.offsets.get(package)) else {
        return unknown("package_owner");
    };
    let Some(local_item) = item_index
        .checked_sub(offset.item_base)
        .and_then(|index| build.items.get(index))
    else {
        return unknown("package_owner");
    };
    let Some(begin) = usize::try_from(triangle)
        .ok()
        .and_then(|index| index.checked_sub(state.index_base))
    else {
        return unknown("index_range");
    };
    let Some(indices) = begin
        .checked_add(3)
        .and_then(|end| state.output.get(begin..end))
    else {
        return unknown("index_range");
    };
    let mut minimum = u8::MAX;
    let mut maximum = 0;
    for &index in indices {
        let Some(local) = usize::try_from(index)
            .ok()
            .and_then(|index| index.checked_sub(offset.vertex_base))
        else {
            return unknown("vertex_range");
        };
        if local < local_item.vertex_base
            || local
                .checked_sub(local_item.vertex_base)
                .is_none_or(|relative| relative >= local_item.vertex_count)
        {
            return unknown("vertex_range");
        }
        if build.reflect_records.iter().any(|record| {
            record.fresnel.is_some()
                && local
                    .checked_sub(record.vertex_base)
                    .is_some_and(|relative| relative < record.positions.len())
        }) {
            return unknown("late_fresnel");
        }
        let Some(begin) = local.checked_mul(VERTEX_STRIDE as usize) else {
            return unknown("vertex_range");
        };
        let Some(bytes) = begin
            .checked_add(VERTEX_STRIDE as usize)
            .and_then(|end| build.vertex_bytes.get(begin..end))
        else {
            return unknown("vertex_range");
        };
        let Some(flags) = bytes
            .get(24..28)
            .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
            .map(u32::from_le_bytes)
        else {
            return unknown("vertex_flags");
        };
        if (flags & 1 != 0) != item.key.textured {
            return unknown("vertex_flags");
        }
        let alpha = bytes[COLOUR_LANE_OFFSET + 3];
        minimum = minimum.min(alpha);
        maximum = maximum.max(alpha);
    }
    Bin {
        material: item.material,
        kind: texture.kind,
        texture_min: texture
            .extent
            .map_or(-1, |extent| i16::from(extent.minimum)),
        texture_max: texture
            .extent
            .map_or(-1, |extent| i16::from(extent.maximum)),
        texture_levels: texture.extent.map_or(0, |extent| extent.levels),
        vertex_min: i16::from(minimum),
        vertex_max: i16::from(maximum),
    }
}

#[cfg(test)]
mod tests {
    use super::{Bin, TextureExtent};

    #[test]
    fn texture_extent_includes_all_uploaded_levels() {
        let base = [[19, 23, 27, 128]; 4];
        let mip = [[0, 0, 0, 127]];
        assert_eq!(
            TextureExtent::from_levels([base.as_slice(), mip.as_slice()].into_iter()),
            Some(TextureExtent {
                minimum: 127,
                maximum: 128,
                levels: 2
            })
        );
        assert_eq!(
            TextureExtent::from_levels([base.as_slice(), &[]].into_iter()),
            None
        );
    }

    #[test]
    fn native_input_bucket_requires_exact_uniform_bytes_and_qualified_owner() {
        let mut bin = Bin {
            material: 1,
            kind: "immutable_upload",
            texture_min: 128,
            texture_max: 128,
            texture_levels: 3,
            vertex_min: 128,
            vertex_max: 128,
        };
        assert!(bin.native_128_inputs());
        bin.vertex_min = 127;
        assert!(!bin.native_128_inputs());
        bin.vertex_min = 128;
        bin.texture_min = 0;
        assert!(!bin.native_128_inputs());
        bin.texture_min = 128;
        bin.kind = "camera_scroll";
        assert!(!bin.native_128_inputs());
        bin.kind = "gpu_target";
        assert!(!bin.native_128_inputs());
        bin.kind = "animated_upload";
        assert!(!bin.native_128_inputs());
    }
}
