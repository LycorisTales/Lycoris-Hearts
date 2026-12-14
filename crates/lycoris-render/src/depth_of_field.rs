use lycoris_core::r5900 as fp;
pub const FOCUS_DEPTH_PREFIX_INDEX: usize = 5;

#[must_use]
pub const fn focus_depth_node() -> FocusDepthNode {
    FocusDepthNode {
        controller_kind: 0x0A,
        background_offset: 0x14D0,
        handler: 0x0028_9F50,
    }
}

/// The focus-depth controller arm's three constants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusDepthNode {
    pub controller_kind: u8,

    pub background_offset: u32,
    /// The jump-table arm itself.
    pub handler: u32,
}

pub const SCREEN_SCALE_NUMERATOR: f32 = 3.5;

pub const APERTURE_NUMERATOR: f32 = 64.0;

pub const MAX_BLUR_RADIUS: f32 = 25.0;

pub const GAUSSIAN_COEFFICIENT: f32 = 1.625;

pub const GAUSSIAN_RAW_CUTOFF: f32 = 1.960_112_9e-4;

pub const GAUSSIAN_NORMALISED_CUTOFF: f32 = 1.960_754_4e-3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusOptics {
    pub focal: f32,

    pub f_value: f32,

    pub range: f32,

    pub reciprocal: f32,

    pub focus_distance: f32,
    /// The draw target's width in pixels. It cancels against `range`, and is
    /// kept so the transcription is legible.
    pub width: f32,
}

impl FocusOptics {
    #[must_use]
    pub fn new(
        scale_x: f32,
        window_width: f32,
        width: f32,
        f_value: f32,
        focus_distance: f32,
    ) -> Self {
        let focal = fp::div(fp::mul(scale_x, SCREEN_SCALE_NUMERATOR), window_width);
        let range = window_width / SCREEN_SCALE_NUMERATOR;
        Self {
            focal,
            f_value,
            range,
            reciprocal: fp::div(focal, fp::sub(focus_distance, focal)),
            focus_distance,
            width,
        }
    }

    #[must_use]
    pub fn aperture_gain(&self) -> f32 {
        let aperture = fp::div(fp::div(1., self.f_value), 2.);
        let per_pixel = fp::div(fp::mul(128., aperture), self.width);
        fp::mul(self.range, per_pixel)
    }

    #[must_use]
    pub fn blur_radius(&self, distance: f32) -> f32 {
        let image = fp::div(fp::mul(distance, self.focal), fp::sub(distance, self.focal));
        let focused = fp::mul(self.focal, fp::add(1., self.reciprocal));
        fp::mul(fp::sub(image, focused).abs(), self.aperture_gain())
    }

    #[must_use]
    pub fn reference_distance(&self) -> f32 {
        let denominator = fp::div(0.125, fp::mul(fp::div(128., self.width), self.range));
        fp::div(
            fp::mul(self.focal, self.focal),
            fp::mul(self.f_value, denominator),
        )
    }

    /// Nominal blur radius at [`Self::reference_distance`], capped at 25.
    /// [`DofPlan::new`] applies the projection's U(1) bound and the over-25
    /// inverse before obtaining the actual maximum radius.
    #[must_use]
    pub fn maximum_radius(&self) -> f32 {
        self.blur_radius(self.reference_distance())
            .min(MAX_BLUR_RADIUS)
    }
}

#[must_use]
pub fn clut_shift(focus_z: f32, ceiling: u32) -> u32 {
    let shift = if focus_z < 1.0 {
        8
    } else if focus_z < 2.0 {
        7
    } else if focus_z < 4.0 {
        6
    } else if focus_z < 8.0 {
        5
    } else if focus_z < 16.0 {
        4
    } else if focus_z < 32.0 {
        3
    } else if focus_z < 64.0 {
        2
    } else if focus_z < 128.0 {
        1
    } else {
        0
    };
    shift.min(ceiling)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerBlur {
    /// The reduction in 128ths: `128` full resolution, `91` (0.7109375) or
    /// `64` (half).
    pub scale: u16,
    /// The Gaussian radius in the reduced buffer's pixels.
    pub radius: f32,
    /// The composite alpha out of 128.
    pub alpha: u8,
}

impl LayerBlur {
    /// The reduced buffer's linear fraction of the frame, `scale / 128`.
    #[must_use]
    pub fn fraction(&self) -> f32 {
        f32::from(self.scale) / 128.0
    }
}

#[must_use]
pub fn layer_blur(radius: f32, flag: bool) -> LayerBlur {
    const LOW: f32 = 1.2;
    const MID: f32 = 2.8;
    const HIGH: f32 = f32::from_bits(0x407c_0fc1);
    if radius < LOW {
        let fraction = radius / LOW;
        // The conversion goes through an unsigned cast, so the byte wraps
        // rather than saturating; at r < 1.2 the value is at most 128.5 and
        // the cast is exact.
        let alpha = fp::add(0.5, fp::mul(128., fraction)).clamp(0.0, 255.0) as u8;
        LayerBlur {
            scale: 128,
            radius: fp::add(0.6, fp::mul(0.6, fraction)),
            alpha,
        }
    } else if radius < MID {
        LayerBlur {
            scale: 128,
            radius,
            alpha: 128,
        }
    } else if radius < HIGH || flag {
        LayerBlur {
            scale: 91,
            radius: fp::div(fp::mul(91., radius), 128.),
            alpha: 128,
        }
    } else {
        LayerBlur {
            scale: 64,
            radius: fp::div(fp::mul(64., radius), 128.),
            alpha: 128,
        }
    }
}

pub const FRONT_KNOT_EPSILON: f32 = 1.164_153_2e-4;

pub const FRONT_RADIUS_CEILING: f32 = 12.0;

pub const NEAR_REFERENCE_INDEX: f32 = 150.0;

pub const FAR_KNOT_FALLBACK: f32 = 500.0;

pub const MAX_CLUT_INDEX: f32 = 255.0;

const FRONT_SPLIT_LOW: f32 = 1.2;
const FRONT_SPLIT_HIGH: f32 = 2.4;

pub const BEHIND_ALPHA_FLOOR: i32 = 19;

pub const CLUT_OPAQUE: f32 = 128.0;

pub const MASK_SCALE: u16 = 64;

pub const MASK_SOURCE_SCALE: u16 = 128;

pub const MASK_SOURCE_MODE: u8 = 4;

pub const Z_TEXTURE_PSM: u8 = 0x31;

pub const Z_TEXTURE_FILTER: u32 = 1;

pub const Z_STAGE_HEIGHT_SCALE: u32 = 2;

#[must_use]
pub fn z_probe_pixel(index: u32, grid: u32, console: u32) -> u32 {
    if grid == 0 || console == 0 || !console.is_multiple_of(64) {
        return 0;
    }
    let point = u128::from(index.min(grid - 1)) * 16;
    let width = u128::from(console);
    let strip_step = u128::from(grid) * 64 * 16;
    // Largest k for which floor(k*strip_step/width)-8 <= point. Integer
    // inversion also handles a pixel exactly on a truncated strip boundary.
    let strip = (((point + 9) * width - 1) / strip_step).min(width / 64 - 1);
    let left = strip * strip_step / width;
    let right = (strip + 1) * strip_step / width;
    let offset = ((point + 8 - left) * 64)
        .checked_div(right - left)
        .unwrap_or(0);
    let pixel = (strip * 64 + offset).min(width - 1);
    u32::try_from(pixel).unwrap_or(0)
}

#[must_use]
pub fn palette_z_probe_row(index: u32, palette_height: u32, console_height: u32) -> u32 {
    if palette_height == 0 || console_height == 0 {
        return 0;
    }
    let numerator =
        (u128::from(index.min(palette_height - 1)) * 4 + 1) * u128::from(console_height);
    let pixel = numerator / (u128::from(palette_height) * 4);
    u32::try_from(pixel.min(u128::from(console_height - 1))).unwrap_or(0)
}

#[must_use]
pub fn console_z_probe(distances: impl IntoIterator<Item = f32>) -> f32 {
    distances
        .into_iter()
        .filter(|value| value.is_finite())
        .fold(f32::INFINITY, f32::min)
}

pub const BEHIND_MASK_GAIN: u8 = 200;

pub const FRONT_OUTER_MASK_GAIN: u8 = 182;

const FRONT_MASK_GAIN_BASE: f32 = 128.0;

const FRONT_MASK_GAIN_SLOPE: f32 = 70.0;

pub const BEHIND_MASK_RADIUS: f32 = 2.3;

pub const FRONT_OUTER_MASK_RADIUS: f32 = 5.2;

const FRONT_MASK_RADIUS_BASE: f32 = 2.6;

const MASK_DOUBLE: f32 = 2.0;

/// The GS's own colour clamp on that draw's output.
const GS_COLOUR_CLAMP: f32 = 255.0;

pub const DATE_SATURATION: f32 = 128.0;

pub const LAYER_MODE_BEHIND: u8 = 1;

pub const LAYER_MODE_FRONT: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClutBuilder {
    Behind,

    Front,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DofLayerPlan {
    pub radius: f32,

    pub blur: LayerBlur,
    /// The five z-index knots.
    pub knots: [f32; 5],

    pub knot_radius: f32,

    pub foot_ratio: f32,
    /// Which builder fills this layer's band.
    pub builder: ClutBuilder,

    pub alpha_threshold: i32,

    pub mode: u8,

    pub z_test: Option<f32>,

    pub mask_scale: u16,

    pub mask_radius: f32,
    /// The gain the second mask stamp modulates the blurred mask
    /// by before the doubling and the DATE saturation — see [`mask_weight`],
    /// [`BEHIND_MASK_GAIN`] and [`FRONT_OUTER_MASK_GAIN`].
    pub mask_gain: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DofPlan {
    pub behind: Option<DofLayerPlan>,

    pub front_inner: Option<DofLayerPlan>,

    pub front_outer: Option<DofLayerPlan>,

    pub front_ceiling: f32,
    /// `f25`: the radius at [`NEAR_REFERENCE_INDEX`], clamped to
    /// [`Self::front_ceiling`].
    pub near_radius: f32,

    pub far_knot: f32,

    pub behind_step: f32,

    pub front_step: f32,
    /// `focus_scaled * 2^shift`, the focus plane's own index on the behind
    /// side.
    pub focus_index: f32,
    /// The focus plane's z over `2^16`.
    pub focus_scaled: f32,

    pub behind_reference_index: f32,
}

impl DofPlan {
    #[must_use]
    pub fn new(
        optics: &FocusOptics,
        unscreen: impl Fn(f32) -> f32,
        layers_behind: u32,
        layers_front: u32,
        shift: u32,
        focus_scaled: f32,
    ) -> Self {
        let front_step = 65536.0f32;
        let scale = f32::from(1u16 << shift.min(15));
        let behind_step = front_step / scale;
        let focus_index = focus_scaled * scale;

        let front_ceiling = if layers_front == 1 {
            FRONT_RADIUS_CEILING / 2.0
        } else {
            FRONT_RADIUS_CEILING
        };

        let reference = optics.blur_radius(unscreen(NEAR_REFERENCE_INDEX * front_step));
        let (mut near_radius, mut far_knot) = if reference <= front_ceiling {
            (reference, NEAR_REFERENCE_INDEX)
        } else {
            (front_ceiling, FAR_KNOT_FALLBACK)
        };
        if layers_front > 0 {
            for index in 0u16..256 {
                let index = f32::from(index);
                if index > focus_scaled
                    && index <= far_knot
                    && optics.blur_radius(unscreen(index * front_step)) > front_ceiling
                {
                    far_knot = index;
                    near_radius = front_ceiling;
                    break;
                }
            }
        }
        // Invert the caller's U(z)=b/(z-a) using U(0), U(1). This form avoids
        // subtracting two tiny reciprocal distances to recover the z scale.
        let far_plane = unscreen(0.0);
        let far_reference = unscreen(1.0);
        let screen = |distance: f32| {
            far_reference * (distance - far_plane) / (distance * (far_reference - far_plane))
        };
        let reference_distance = optics.reference_distance();
        let reference_index = if reference_distance > far_reference {
            0.0
        } else {
            screen(reference_distance) / behind_step
        };

        let mut radius = optics.blur_radius(reference_distance.min(far_reference));
        let mut behind_reference_index = 0.0;
        if radius > MAX_BLUR_RADIUS {
            let focused = fp::mul(optics.focal, fp::add(1., optics.reciprocal));
            let image_delta = fp::sub(fp::div(MAX_BLUR_RADIUS, optics.aperture_gain()), focused);
            let distance = fp::div(
                optics.focal,
                fp::add(1., fp::div(optics.focal, image_delta)),
            );
            behind_reference_index = screen(distance) / behind_step;
            radius = optics.blur_radius(distance);
        }

        let behind = (layers_behind > 0 && reference_index < focus_index).then(|| {
            let span = focus_index - behind_reference_index;
            let upper = (1.0 - FRONT_KNOT_EPSILON / radius).mul_add(span, behind_reference_index);

            let knots = [upper, upper, behind_reference_index, 0.0, 0.0];

            let knot_radius = optics.blur_radius(unscreen(behind_reference_index * behind_step));
            let foot = optics.blur_radius(unscreen(upper * behind_step));
            let foot_ratio = if knot_radius > 0.0 {
                CLUT_OPAQUE * foot / knot_radius
            } else {
                0.0
            };
            DofLayerPlan {
                radius,

                blur: layer_blur(radius, layers_behind == 2),
                knots,
                knot_radius,
                foot_ratio,
                builder: ClutBuilder::Behind,
                alpha_threshold: BEHIND_ALPHA_FLOOR,
                mode: LAYER_MODE_BEHIND,

                z_test: Some((upper.max(0.0).trunc() + 1.0) * behind_step),
                mask_scale: MASK_SCALE,
                mask_radius: BEHIND_MASK_RADIUS,
                mask_gain: BEHIND_MASK_GAIN,
            }
        });
        let mut plan = Self {
            behind,
            front_inner: None,
            front_outer: None,
            front_ceiling,
            near_radius,
            far_knot,
            behind_step,
            front_step,
            focus_index,
            focus_scaled,
            behind_reference_index,
        };

        if layers_front == 0 || focus_scaled >= NEAR_REFERENCE_INDEX || near_radius <= 0.0 {
            return plan;
        }

        let near_knot = focus_scaled + FRONT_KNOT_EPSILON * (far_knot - focus_scaled) / near_radius;

        let far_knot_radius = optics.blur_radius(unscreen(far_knot * front_step));

        let split = if near_radius < FRONT_SPLIT_LOW {
            0.0
        } else if near_radius < FRONT_SPLIT_HIGH {
            0.5 * (near_radius - FRONT_SPLIT_LOW) / FRONT_SPLIT_LOW
        } else {
            0.5
        };
        if layers_front == 1 || split == 0.0 {
            plan.front_outer = Some(DofLayerPlan {
                radius: near_radius,
                blur: layer_blur(near_radius, false),
                knots: [
                    near_knot,
                    near_knot,
                    far_knot,
                    MAX_CLUT_INDEX,
                    MAX_CLUT_INDEX,
                ],
                knot_radius: far_knot_radius,
                foot_ratio: front_foot(optics, &unscreen, near_knot, front_step, far_knot_radius),
                builder: ClutBuilder::Front,
                alpha_threshold: front_threshold(front_foot(
                    optics,
                    &unscreen,
                    near_knot,
                    front_step,
                    far_knot_radius,
                )),
                mode: LAYER_MODE_FRONT,

                z_test: None,
                mask_scale: MASK_SCALE,

                mask_radius: if layers_front == 1 {
                    FRONT_MASK_RADIUS_BASE * (0.5f32).mul_add(near_radius / front_ceiling, 1.0)
                } else {
                    FRONT_MASK_RADIUS_BASE
                },
                mask_gain: FRONT_MASK_GAIN_BASE as u8,
            });
            return plan;
        }

        let split_index = (1.0 - split).mul_add(0.5 * (far_knot - near_knot), near_knot);
        let inner_radius = optics.blur_radius(unscreen(split_index * front_step));
        plan.front_inner = Some(DofLayerPlan {
            radius: inner_radius,
            blur: layer_blur(inner_radius, false),

            knots: [near_knot, near_knot, split_index, split_index, far_knot],
            // The middle knot is the split index, and `inner_radius` is the radius
            // there.
            knot_radius: inner_radius,
            foot_ratio: front_foot(optics, &unscreen, near_knot, front_step, inner_radius),
            builder: ClutBuilder::Front,
            alpha_threshold: front_threshold(front_foot(
                optics,
                &unscreen,
                near_knot,
                front_step,
                inner_radius,
            )),
            mode: LAYER_MODE_FRONT,
            z_test: None,
            mask_scale: MASK_SCALE,

            mask_radius: FRONT_MASK_RADIUS_BASE * (1.0 + split),

            mask_gain: FRONT_MASK_GAIN_SLOPE
                .mul_add(split, FRONT_MASK_GAIN_BASE)
                .clamp(0.0, 255.0) as u8,
        });
        plan.front_outer = Some(DofLayerPlan {
            radius: near_radius,
            blur: layer_blur(near_radius, false),

            knots: [
                split_index,
                split_index,
                far_knot,
                MAX_CLUT_INDEX,
                MAX_CLUT_INDEX,
            ],
            // The middle knot is the far knot; its direct radius may exceed the
            // table ceiling at the first integer saturation crossing.
            knot_radius: far_knot_radius,
            foot_ratio: front_foot(optics, &unscreen, split_index, front_step, far_knot_radius),
            builder: ClutBuilder::Front,
            alpha_threshold: front_threshold(front_foot(
                optics,
                &unscreen,
                split_index,
                front_step,
                far_knot_radius,
            )),
            mode: LAYER_MODE_FRONT,
            z_test: None,
            mask_scale: MASK_SCALE,

            mask_radius: FRONT_OUTER_MASK_RADIUS,
            mask_gain: FRONT_OUTER_MASK_GAIN,
        });
        plan
    }

    /// The largest radius any layer of this frame blurs at, in draw-target
    /// pixels. Zero when nothing is cast.
    #[must_use]
    pub fn peak_radius(&self) -> f32 {
        [&self.behind, &self.front_inner, &self.front_outer]
            .into_iter()
            .flatten()
            .map(|layer| layer.radius)
            .fold(0.0f32, f32::max)
    }
}

fn front_foot(
    optics: &FocusOptics,
    unscreen: &impl Fn(f32) -> f32,
    knot: f32,
    front_step: f32,
    knot_radius: f32,
) -> f32 {
    if knot_radius <= 0.0 || !knot_radius.is_finite() {
        return 0.0;
    }
    CLUT_OPAQUE * optics.blur_radius(unscreen(knot * front_step)) / knot_radius
}

fn front_threshold(foot: f32) -> i32 {
    if foot.is_finite() {
        (0.5 + foot) as i32
    } else {
        0
    }
}

#[must_use]
pub fn clut_g(layer: &DofLayerPlan, index: f32, radius: f32) -> Option<i32> {
    let [k0, k1, k2, k3, k4] = layer.knots;
    let ramp = |value: f32, from: f32, to: f32| {
        if (from - to).abs() <= 0.0 {
            0.0
        } else {
            (value - to) / (from - to)
        }
    };

    let normalised = if layer.knot_radius > 0.0 {
        0.5 + CLUT_OPAQUE * radius / layer.knot_radius
    } else {
        CLUT_OPAQUE
    };
    let g = match layer.builder {
        ClutBuilder::Front => {
            if index < k0 || k4 < index {
                return None;
            }
            if index < k1 {
                0.5 + layer.foot_ratio * ramp(index, k1, k0)
            } else if index <= k2 {
                normalised
            } else if index <= k3 || k3 == k4 {
                CLUT_OPAQUE
            } else {
                0.5 + CLUT_OPAQUE * ramp(index, k3, k4)
            }
        }
        ClutBuilder::Behind => {
            if index > k0 || index < k4 {
                return None;
            }
            if index > k1 {
                0.5 + layer.foot_ratio * ramp(index, k1, k0)
            } else if index > k2 {
                normalised
            } else if index > k3 || k3 == k4 {
                CLUT_OPAQUE
            } else {
                0.5 + CLUT_OPAQUE * ramp(index, k3, k4)
            }
        }
    };
    if !g.is_finite() {
        return Some(0);
    }

    Some((g as i32).clamp(0, 255))
}

#[must_use]
pub fn clut_alpha(layer: &DofLayerPlan, g: i32) -> bool {
    match layer.builder {
        ClutBuilder::Front => g > layer.alpha_threshold,
        ClutBuilder::Behind => g >= layer.alpha_threshold,
    }
}

#[must_use]
pub fn clut_weight(layer: &DofLayerPlan, index: f32, radius: f32) -> f32 {
    let Some(g) = clut_g(layer, index, radius) else {
        return 0.0;
    };
    if !clut_alpha(layer, g) {
        return 0.0;
    }
    // The palette's `G` is 0..255, which is exact in `f32`.
    let weight = (f32::from(g as i16) / CLUT_OPAQUE).clamp(0.0, 1.0);
    weight * (f32::from(layer.blur.alpha) / CLUT_OPAQUE)
}

#[must_use]
pub fn mask_weight(layer: &DofLayerPlan, blurred_g: f32) -> f32 {
    if !blurred_g.is_finite() || blurred_g <= 0.0 {
        return 0.0;
    }
    let gain = MASK_DOUBLE * f32::from(layer.mask_gain) / CLUT_OPAQUE;
    let stamped = (blurred_g * gain).min(GS_COLOUR_CLAMP);
    let saturated = stamped.min(DATE_SATURATION);
    saturated / CLUT_OPAQUE * (f32::from(layer.blur.alpha) / CLUT_OPAQUE)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlideTap {
    pub alpha: f32,

    pub offset: f32,
}

pub const MAX_SLIDE_RECORDS: usize = 128;

#[must_use]
pub fn slide_table(radius: f32) -> Vec<SlideTap> {
    let (weights, raw_index) = gaussian_kernel(radius);

    let cleared = weights
        .iter()
        .take_while(|weight| **weight >= GAUSSIAN_NORMALISED_CUTOFF)
        .count();
    let counted = if cleared == raw_index + 1 {
        cleared.saturating_sub(1)
    } else {
        cleared
    };
    let records = (counted / 2 * 2).min(MAX_SLIDE_RECORDS);
    let mut ascending: Vec<SlideTap> = Vec::with_capacity(records);
    let mut factor = 1.0f32;
    let mut previous = 0.0f32;
    for pair in 0..records / 2 {
        let low = weights.get(2 * pair + 1).copied().unwrap_or(0.0);
        let high = weights.get(2 * pair + 2).copied().unwrap_or(0.0);

        let low_units = (0.5 + CLUT_OPAQUE * low).trunc();
        let high_units = (0.5 + CLUT_OPAQUE * high).trunc();
        let sum = low_units + high_units;

        if sum == 0.0 {
            break;
        }
        // `div a0,a1` at0x001D97F4 takes an integer quotient in sixteenths.
        let split = (16.0 * high_units / sum).trunc() / 16.0;
        let offset = 1.0 + 2.0 * pair as f32 + split;
        for record in 0..2 {
            if pair > 0 || record > 0 {
                factor *= CLUT_OPAQUE / (CLUT_OPAQUE - previous).max(1.0);
            }
            let alpha = (0.5 + sum * factor).trunc().min(CLUT_OPAQUE);
            previous = alpha;
            ascending.push(SlideTap {
                alpha: alpha / CLUT_OPAQUE,
                offset,
            });
        }

        if let Some(last) = ascending.last_mut() {
            last.offset = -offset;
        }
    }
    ascending.reverse();
    ascending
}

#[must_use]
pub fn gaussian_weights(radius: f32) -> Vec<f32> {
    gaussian_kernel(radius).0
}

fn gaussian_kernel(radius: f32) -> (Vec<f32>, usize) {
    let mut raw = vec![1.0f32];
    if !radius.is_finite() || radius <= 0.0 {
        return (raw, 0);
    }
    let coefficient = -GAUSSIAN_COEFFICIENT / (radius * radius);
    let mut total = 1.0f32;
    let mut index = 1u32;
    let mut last = 0usize;
    while index < 255 {
        let weight = (coefficient * (index * index) as f32).exp();
        total += 2.0 * weight;
        raw.push(weight);
        last = index as usize;
        if weight < GAUSSIAN_RAW_CUTOFF {
            break;
        }
        index += 1;
    }
    let mut normalised = Vec::with_capacity(raw.len());
    for weight in raw {
        let value = weight / total;
        normalised.push(value);
        if value < GAUSSIAN_NORMALISED_CUTOFF {
            break;
        }
    }
    (normalised, last)
}

#[cfg(test)]
#[path = "../tests/unit/depth_of_field/tests.rs"]
mod tests;
