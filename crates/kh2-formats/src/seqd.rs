//! SEQD 2D sequences: sprites (texture cells), parts (placed sprites), part
//! groups, animation keys and animation groups, and their evaluation at a
//! frame into textured quads.
use crate::{Reader, bad};
use std::io;

/// One texture cell with its four corner colours (RGBA, 0x80 = 1.0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sprite {
    /// u0, v0, u1, v1 in texels of the 512x256 picture.
    pub uv: [i32; 4],
    pub scroll: [f32; 2],
    /// Top-left, top-right, bottom-left, bottom-right.
    pub colours: [[u8; 4]; 4],
}

/// A sprite placed relative to its key: x0, y0, x1, y1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub rect: [i32; 4],
    pub sprite: u32,
}

/// Key flags.
pub mod flag {
    pub const LINEAR: u32 = 0x1;
    pub const ACTIVE: u32 = 0x2;
    pub const POINT: u32 = 0x4;
    pub const COSINE: u32 = 0x8;
    pub const NO_WOBBLE: u32 = 0x10;
    pub const NO_ROTATION: u32 = 0x20;
    pub const NO_SCALE: u32 = 0x40;
    pub const COLOUR_START: u32 = 0x80;
    pub const NO_COLOUR: u32 = 0x400;
    pub const NO_PIVOT: u32 = 0x4000;
    pub const END_EXCLUSIVE: u32 = 0x8000;
}

/// One animation key: a part group drawn over a frame range with its
/// values eased from start to end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    pub flags: u32,
    pub part_group: i32,
    pub start: i32,
    pub end: i32,
    pub translate: [[i32; 2]; 2],
    pub pivot: [[i32; 2]; 2],
    pub rotation: [[f32; 2]; 3],
    pub scale: [f32; 2],
    pub scale_xy: [[f32; 2]; 2],
    pub ease: [f32; 4],
    pub wobble: [[f32; 2]; 2],
    pub frequency: [u16; 2],
    pub blend: i32,
    pub rgba: [[u8; 4]; 2],
}

/// An animation group: a run of keys and how it loops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group {
    pub first: u16,
    pub count: u16,
    /// 0 loops for ever; n stops on the last frame after n wraps.
    pub plays: u16,
    pub loop_start: i32,
    pub loop_end: i32,
    pub param: [i32; 2],
    pub param_size: i32,
    pub param_spacing: i32,
}

/// How a quad blends over what is below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    /// (Cs - Cd) As + Cd.
    Normal,
    /// Cs As + Cd.
    Add,
    /// Cd - Cs As.
    Subtract,
}

/// One drawn quad: corners top-left, top-right, bottom-left, bottom-right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub corners: [[f32; 2]; 4],
    pub uv: [i32; 4],
    /// Per corner RGBA, 0x80 = 1.0.
    pub colours: [[u8; 4]; 4],
    pub blend: Blend,
    pub point: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Seqd {
    pub sprites: Vec<Sprite>,
    pub parts: Vec<Part>,
    pub part_groups: Vec<(u16, u16)>,
    pub keys: Vec<Key>,
    pub groups: Vec<Group>,
}

fn table<T>(
    data: &[u8],
    count: u32,
    offset: u32,
    size: usize,
    read: impl Fn(&mut Reader<'_>) -> io::Result<T>,
) -> io::Result<Vec<T>> {
    let count = count as usize;
    if count > data.len() / size.max(1) {
        return Err(bad(format!("SEQD table of {count} records past the end")));
    }
    (0..count)
        .map(|i| {
            let mut reader = Reader::at(data, offset as usize + i * size)?;
            read(&mut reader)
        })
        .collect()
}

fn rgba(word: u32) -> [u8; 4] {
    word.to_le_bytes()
}

fn pair_i(r: &mut Reader<'_>) -> io::Result<[i32; 2]> {
    Ok([r.i32()?, r.i32()?])
}

fn pair_f(r: &mut Reader<'_>) -> io::Result<[f32; 2]> {
    Ok([r.f32()?, r.f32()?])
}

impl Seqd {
    pub fn parse(data: &[u8]) -> io::Result<Self> {
        if !data.starts_with(b"SEQD") {
            return Err(bad("not a SEQD sequence"));
        }
        let mut header = Reader::at(data, 8)?;
        let mut counts = [(0u32, 0u32); 5];
        for entry in &mut counts {
            *entry = (header.u32()?, header.u32()?);
        }
        let sprites = table(data, counts[0].0, counts[0].1, 0x2c, |r| {
            r.i32()?;
            let uv = [r.i32()?, r.i32()?, r.i32()?, r.i32()?];
            let scroll = pair_f(r)?;
            let colours = [
                rgba(r.u32()?),
                rgba(r.u32()?),
                rgba(r.u32()?),
                rgba(r.u32()?),
            ];
            Ok(Sprite {
                uv,
                scroll,
                colours,
            })
        })?;
        let parts = table(data, counts[1].0, counts[1].1, 0x14, |r| {
            Ok(Part {
                rect: [r.i32()?, r.i32()?, r.i32()?, r.i32()?],
                sprite: r.u32()?,
            })
        })?;
        let part_groups = table(data, counts[2].0, counts[2].1, 4, |r| {
            Ok((r.u16()?, r.u16()?))
        })?;
        let keys = table(data, counts[3].0, counts[3].1, 0x90, |r| {
            Ok(Key {
                flags: r.u32()?,
                part_group: r.i32()?,
                start: r.i32()?,
                end: r.i32()?,
                translate: [pair_i(r)?, pair_i(r)?],
                pivot: [pair_i(r)?, pair_i(r)?],
                rotation: [pair_f(r)?, pair_f(r)?, pair_f(r)?],
                scale: pair_f(r)?,
                scale_xy: [pair_f(r)?, pair_f(r)?],
                ease: [r.f32()?, r.f32()?, r.f32()?, r.f32()?],
                wobble: [pair_f(r)?, pair_f(r)?],
                frequency: [r.u16()?, r.u16()?],
                blend: r.i32()?,
                rgba: [rgba(r.u32()?), rgba(r.u32()?)],
            })
        })?;
        let groups = table(data, counts[4].0, counts[4].1, 0x24, |r| {
            let first = r.u16()?;
            let count = r.u16()?;
            let plays = r.u16()?;
            r.u16()?;
            Ok(Group {
                first,
                count,
                plays,
                loop_start: r.i32()?,
                loop_end: r.i32()?,
                param: pair_i(r)?,
                param_size: r.i32()?,
                param_spacing: r.i32()?,
            })
        })?;
        let seqd = Self {
            sprites,
            parts,
            part_groups,
            keys,
            groups,
        };
        seqd.check()?;
        Ok(seqd)
    }

    fn check(&self) -> io::Result<()> {
        for group in &self.groups {
            if usize::from(group.first) + usize::from(group.count) > self.keys.len() {
                return Err(bad("SEQD group names keys past the end"));
            }
        }
        for &(first, count) in &self.part_groups {
            if usize::from(first) + usize::from(count) > self.parts.len() {
                return Err(bad("SEQD part group names parts past the end"));
            }
        }
        if self
            .parts
            .iter()
            .any(|part| part.sprite as usize >= self.sprites.len())
        {
            return Err(bad("SEQD part names a sprite past the end"));
        }
        Ok(())
    }

    fn keys_of(&self, group: usize) -> &[Key] {
        self.groups.get(group).map_or(&[], |g| {
            &self.keys[usize::from(g.first)..usize::from(g.first) + usize::from(g.count)]
        })
    }

    /// The frames group `group` runs: its last key end (one less for a key
    /// left out on its end frame), capped by the loop end, plus one.
    pub fn length(&self, group: usize) -> i32 {
        let mut last = 0;
        for key in self.keys_of(group) {
            if last < key.end {
                last = if key.flags & flag::END_EXCLUSIVE != 0 {
                    key.end - 1
                } else {
                    key.end
                };
            }
        }
        if let Some(g) = self.groups.get(group)
            && g.loop_end != 0
            && g.loop_end < last
        {
            last = g.loop_end;
        }
        last + 1
    }

    /// The frame shown `elapsed` frames after group `group` started, and
    /// whether a group that does not loop has finished.
    pub fn frame(&self, group: usize, elapsed: u32) -> (i32, bool) {
        let length = self.length(group);
        let elapsed = i32::try_from(elapsed).unwrap_or(i32::MAX);
        if elapsed < length {
            return (elapsed, false);
        }
        let Some(g) = self.groups.get(group) else {
            return (length - 1, true);
        };
        let span = length - g.loop_start.clamp(0, length);
        if span <= 0 {
            return (length - 1, g.plays != 0);
        }
        let past = elapsed - length;
        let wraps = past / span + 1;
        if g.plays != 0 && wraps >= i32::from(g.plays) {
            return (length - 1, true);
        }
        (g.loop_start.max(0) + past % span, false)
    }

    /// The place of the group's active key at `frame`: its position plus
    /// its pivot, scaled by its axis scales and turned by its rotation.
    pub fn active_position(&self, group: usize, frame: i32) -> Option<[i32; 2]> {
        let key = self.active_key(group, frame)?;
        let t = eased(key, progress(key, frame));
        let (_, position, _) = evaluate_position(key, t);
        let lerp = |pair: [f32; 2]| pair[0] + (pair[1] - pair[0]) * t;
        let lerp_i = |pair: [i32; 2]| pair[0] + ((pair[1] - pair[0]) as f32 * t) as i32;
        let scale = if key.flags & flag::NO_SCALE != 0 {
            [1.0, 1.0]
        } else {
            [lerp(key.scale_xy[0]), lerp(key.scale_xy[1])]
        };
        let offset = [
            lerp_i(key.pivot[0]) as f32 * scale[0],
            lerp_i(key.pivot[1]) as f32 * scale[1],
        ];
        let [m0, m1, m2, m3] = if key.flags & flag::NO_ROTATION != 0 {
            [1.0, 0.0, 0.0, 1.0]
        } else {
            rotation(
                lerp(key.rotation[0]),
                lerp(key.rotation[1]),
                lerp(key.rotation[2]),
            )
        };
        Some([
            position[0] + (offset[0] * m0 + offset[1] * m2) as i32,
            position[1] + (offset[0] * m1 + offset[1] * m3) as i32,
        ])
    }

    /// The first active key whose frame range holds `frame`, its end frame
    /// included.
    fn active_key(&self, group: usize, frame: i32) -> Option<&Key> {
        self.keys_of(group)
            .iter()
            .find(|key| key.flags & flag::ACTIVE != 0 && key.start <= frame && frame <= key.end)
    }

    /// The colour (RGBA, 0x80 = 1.0) of the group's active key at `frame`.
    pub fn active_colour(&self, group: usize, frame: i32) -> Option<[u8; 4]> {
        let key = self.active_key(group, frame)?;
        if key.flags & flag::COLOUR_START != 0 {
            return Some(key.rgba[0]);
        }
        let t = eased(key, progress(key, frame));
        Some(std::array::from_fn(|i| {
            let [a, b] = [i32::from(key.rgba[0][i]), i32::from(key.rgba[1][i])];
            (a + ((b - a) as f32 * t) as i32) as u8
        }))
    }

    /// The quads group `group` draws at `frame`, placed at `origin`, with
    /// alpha scaled by `alpha` (1.0 = as authored).
    pub fn quads(&self, group: usize, frame: i32, origin: [f32; 2], alpha: f32) -> Vec<Quad> {
        let mut out = Vec::new();
        for key in self.keys_of(group) {
            if frame < key.start
                || frame > key.end
                || (frame == key.end && key.flags & flag::END_EXCLUSIVE != 0)
            {
                continue;
            }
            let Some(&(first, count)) = usize::try_from(key.part_group)
                .ok()
                .and_then(|index| self.part_groups.get(index))
            else {
                continue;
            };
            let t = eased(key, progress(key, frame));
            let lerp = |pair: [f32; 2]| pair[0] + (pair[1] - pair[0]) * t;
            let (_, position, pivot) = evaluate_position(key, t);
            let scale = if key.flags & flag::NO_SCALE != 0 {
                [1.0, 1.0]
            } else {
                let uniform = lerp(key.scale);
                [
                    uniform * lerp(key.scale_xy[0]),
                    uniform * lerp(key.scale_xy[1]),
                ]
            };
            let [m0, m1, m2, m3] = if key.flags & flag::NO_ROTATION != 0 {
                [1.0, 0.0, 0.0, 1.0]
            } else {
                rotation(
                    lerp(key.rotation[0]),
                    lerp(key.rotation[1]),
                    lerp(key.rotation[2]),
                )
            };
            let colour = if key.flags & flag::NO_COLOUR != 0 {
                None
            } else if key.flags & flag::COLOUR_START != 0 {
                Some(key.rgba[0])
            } else {
                Some(std::array::from_fn(|i| {
                    let [a, b] = [i32::from(key.rgba[0][i]), i32::from(key.rgba[1][i])];
                    (a + ((b - a) as f32 * t) as i32).clamp(0, 255) as u8
                }))
            };
            let origin = [
                origin[0] + position[0] as f32,
                origin[1] + position[1] as f32,
            ];
            for part in &self.parts[usize::from(first)..usize::from(first) + usize::from(count)] {
                let sprite = &self.sprites[part.sprite as usize];
                let xs = [
                    (part.rect[0] + pivot[0]) as f32 * scale[0],
                    (part.rect[2] + pivot[0]) as f32 * scale[0],
                ];
                let ys = [
                    (part.rect[1] + pivot[1]) as f32 * scale[1],
                    (part.rect[3] + pivot[1]) as f32 * scale[1],
                ];
                let corner =
                    |x: f32, y: f32| [origin[0] + x * m0 + y * m2, origin[1] + x * m1 + y * m3];
                let colours = sprite.colours.map(|corner| {
                    let mut out = corner;
                    if let Some(colour) = colour {
                        for i in 0..4 {
                            if colour[i] != 0x80 {
                                out[i] = ((u32::from(corner[i]) * u32::from(colour[i])) >> 7)
                                    .min(255) as u8;
                            }
                        }
                    }
                    out[3] = (f32::from(out[3]) * alpha).clamp(0.0, 255.0) as u8;
                    out
                });
                out.push(Quad {
                    corners: [
                        corner(xs[0], ys[0]),
                        corner(xs[1], ys[0]),
                        corner(xs[0], ys[1]),
                        corner(xs[1], ys[1]),
                    ],
                    uv: sprite.uv,
                    colours,
                    blend: match key.blend {
                        1 => Blend::Add,
                        2 => Blend::Subtract,
                        _ => Blend::Normal,
                    },
                    point: key.flags & flag::POINT != 0,
                });
            }
        }
        out
    }
}

/// The 2D part of the X, Y and Z rotation: x' = x m0 + y m2,
/// y' = x m1 + y m3.
fn rotation(rx: f32, ry: f32, rz: f32) -> [f32; 4] {
    let (sx, cx) = rx.sin_cos();
    let (sy, cy) = ry.sin_cos();
    let (sz, cz) = rz.sin_cos();
    [
        cy * cz,
        -cy * sz,
        sx * sy * cz + cx * sz,
        -sx * sy * sz + cx * cz,
    ]
}

fn progress(key: &Key, frame: i32) -> f32 {
    let span = key.end - key.start;
    if span == 0 {
        1.0
    } else {
        (frame - key.start) as f32 / span as f32
    }
}

/// The key's time eased through the cubic from 0 through its two control
/// values to 1, unless it is linear.
fn eased(key: &Key, t: f32) -> f32 {
    if key.flags & flag::LINEAR != 0 {
        return t;
    }
    let u = 1.0 - t;
    1.0 - (u * u * u
        + u * u * 3.0 * t * (1.0 - key.ease[1])
        + u * 3.0 * t * t * (1.0 - key.ease[3]))
}

/// The key's position (with its wobble) and pivot at eased time `t`.
fn evaluate_position(key: &Key, t: f32) -> (f32, [i32; 2], [i32; 2]) {
    let lerp_i = |pair: [i32; 2]| pair[0] + ((pair[1] - pair[0]) as f32 * t) as i32;
    let lerp_f = |pair: [f32; 2]| pair[0] + (pair[1] - pair[0]) * t;
    let mut position = [lerp_i(key.translate[0]), lerp_i(key.translate[1])];
    if key.flags & flag::NO_WOBBLE == 0 {
        let wave = |phase: f32| {
            if key.flags & flag::COSINE != 0 {
                phase.cos()
            } else {
                phase.sin()
            }
        };
        for axis in 0..2 {
            let phase = t * std::f32::consts::PI * f32::from(key.frequency[axis]);
            position[axis] += (lerp_f(key.wobble[axis]) * wave(phase)) as i32;
        }
    }
    let pivot = if key.flags & flag::NO_PIVOT != 0 {
        [0, 0]
    } else {
        [lerp_i(key.pivot[0]), lerp_i(key.pivot[1])]
    };
    (t, position, pivot)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let mut data = vec![0u8; 0x30];
        data[..4].copy_from_slice(b"SEQD");
        data[4..8].copy_from_slice(&0x160u32.to_le_bytes());
        let put = |data: &mut Vec<u8>, at: usize, count: u32, bytes: &[u8]| {
            let offset = data.len() as u32;
            data[at..at + 4].copy_from_slice(&count.to_le_bytes());
            data[at + 4..at + 8].copy_from_slice(&offset.to_le_bytes());
            data.extend_from_slice(bytes);
        };
        let mut sprite = vec![0u8; 0x2c];
        for (i, v) in [0i32, 16, 32, 48].iter().enumerate() {
            sprite[4 + 4 * i..8 + 4 * i].copy_from_slice(&v.to_le_bytes());
        }
        for c in 0..4 {
            sprite[0x1c + 4 * c..0x20 + 4 * c].copy_from_slice(&0x8080_8080u32.to_le_bytes());
        }
        put(&mut data, 8, 1, &sprite);
        let mut part = Vec::new();
        for v in [-8i32, -4, 8, 4, 0] {
            part.extend_from_slice(&v.to_le_bytes());
        }
        put(&mut data, 0x10, 1, &part);
        put(&mut data, 0x18, 1, &[0, 0, 1, 0]);
        let mut key = vec![0u8; 0x90];
        let flags = flag::LINEAR | flag::ACTIVE | flag::NO_WOBBLE | flag::NO_ROTATION;
        key[0..4].copy_from_slice(&flags.to_le_bytes());
        key[0x0c..0x10].copy_from_slice(&10i32.to_le_bytes());
        key[0x10..0x14].copy_from_slice(&0i32.to_le_bytes());
        key[0x14..0x18].copy_from_slice(&20i32.to_le_bytes());
        for at in [0x48, 0x4c, 0x50, 0x54, 0x58, 0x5c] {
            key[at..at + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        key[0x88..0x8c].copy_from_slice(&0x0080_8080u32.to_le_bytes());
        key[0x8c..0x90].copy_from_slice(&0x8080_8080u32.to_le_bytes());
        put(&mut data, 0x20, 1, &key);
        let mut group = vec![0u8; 0x24];
        group[2..4].copy_from_slice(&1u16.to_le_bytes());
        group[8..12].copy_from_slice(&5i32.to_le_bytes());
        put(&mut data, 0x28, 1, &group);
        data
    }

    #[test]
    fn evaluates_a_linear_key() {
        let seqd = Seqd::parse(&sample()).unwrap();
        assert_eq!(seqd.length(0), 11);
        let quads = seqd.quads(0, 5, [100.0, 50.0], 1.0);
        assert_eq!(quads.len(), 1);
        assert_eq!(quads[0].corners[0], [102.0, 46.0]);
        assert_eq!(quads[0].corners[3], [118.0, 54.0]);
        assert_eq!(quads[0].uv, [0, 16, 32, 48]);
        assert_eq!(quads[0].colours[0][3], 0x40);
        assert_eq!(seqd.active_position(0, 10), Some([20, 0]));
    }

    #[test]
    fn loops_from_the_loop_start() {
        let seqd = Seqd::parse(&sample()).unwrap();
        assert_eq!(seqd.frame(0, 10), (10, false));
        assert_eq!(seqd.frame(0, 11), (5, false));
        assert_eq!(seqd.frame(0, 17), (5, false));
    }
}
