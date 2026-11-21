use std::{io, sync::Arc};

pub const TEXTURE_MEMBERS: [[u16; 3]; 3] = [[50, 51, 52], [53, 54, 55], [56, 57, 58]];
pub const MAX_SELECTED: usize = 24;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WarpPoint {
    pub id: u16,
    pub map: u16,
    pub x: i16,
    pub y: i16,

    pub radius: u16,
    pub kind: u8,

    pub bearing: i16,

    pub floor: i8,
    /// The record's arrow byte: nonzero shows the point cursor's arrow (object 2).
    pub arrow: u8,

    pub cover: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WarpSnapshot {
    pub base: Option<crate::world::game_mode::MapCamp>,
    pub region: u8,
    pub points: Vec<WarpPoint>,
    pub selected_index: u8,
    pub name: Option<super::layout::LaidPage>,
    pub name_map: Option<u16>,
    pub location_code: u32,

    pub cursor: Option<[i16; 2]>,
    pub cursor_orbit: crate::cursor_orbit::CursorOrbit,
    /// [`world_map_covers`]: bit i shows [`WORLD_MAP_COVERS`] entry i.
    pub covers: u16,

    pub origin_point: u16,
    pub navigable_mask: u32,
    pub animation_clock_bits: u32,
    /// The world display's base and goal icons; the town and castle ones
    /// belong to `base`.
    pub icons: WarpIcons,
}

/// The world display's two base icons, main goal and sub goal, and the
/// floor they show on, built when the display opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WarpIcons {
    pub slots: [Option<crate::world::game_mode::MapIcon>; 4],
    pub floor: i8,
}

impl WarpIcons {
    pub const EMPTY: Self = Self {
        slots: [None; 4],
        floor: 0,
    };

    /// `targets` are the two base ids, the main goal id and the sub goal id.
    /// The floor is the first current-location record's; this display has no
    /// point cursor, so a match whose map number is 0 does not hold the floor
    /// and a later match replaces it.
    #[must_use]
    pub fn new(region: &WarpRegion, location_code: u32, targets: [u32; 4]) -> Self {
        let current = location_code % 1000;
        let mut held_map = 0u16;
        let mut floor = 0i8;
        for point in &region.points {
            if u32::from(point.map) % 1000 == current && held_map == 0 {
                held_map = point.map;
                floor = point.floor;
            }
        }
        Self {
            slots: crate::world::game_mode::MapIcon::select(&region.points, targets),
            floor,
        }
    }

    pub(crate) fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.floor as u32);
        for icon in self.slots {
            match icon {
                Some(icon) => {
                    fold(u32::from(icon.setup) | (u32::from(icon.anim) << 16));
                    fold(u32::from(icon.position[0] as u16));
                    fold(u32::from(icon.position[1] as u16));
                    fold(icon.floor as u32);
                    fold(icon.record);
                }
                None => fold(u32::MAX),
            }
        }
    }
}

pub const WORLD_MAP_COVERS: [(u8, u8); 16] = [
    (8, 1),
    (9, 2),
    (10, 3),
    (11, 4),
    (12, 7),
    (13, 8),
    (14, 9),
    (15, 11),
    (16, 12),
    (17, 12),
    (18, 13),
    (19, 14),
    (20, 16),
    (21, 22),
    (22, 34),
    (23, 36),
];

/// The shown [`WORLD_MAP_COVERS`] entries as a bit mask. An index of 0x25 or
/// more reads as unset, so its object is shown.
#[must_use]
pub fn world_map_covers(mut flag: impl FnMut(u32) -> bool) -> u16 {
    WORLD_MAP_COVERS
        .iter()
        .enumerate()
        .filter(|(_, (_, index))| !(*index < 0x25 && flag(1500 + u32::from(*index))))
        .fold(0, |mask, (bit, _)| mask | (1 << bit))
}

#[serde_with::serde_as]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WarpRegion {
    pub points: Vec<WarpPoint>,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub name_rmf: Arc<[u8]>,
}

/// Name candidates are separate from kind-1 Warp icons. Conditions come from
/// the live configuration before each manager Run.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WarpNamePoint {
    pub map: u16,
    pub position: [i16; 2],
    pub radius: u16,
    pub kind: u8,
    pub unvisited: bool,
}

/// The last hit of kind 2 wins over kind 3; otherwise the last kind 3 wins. An
/// unvisited winner is hidden. The warp window answers 1 here, omitting the
/// base current-map/snap handling.
pub fn hovered_name(points: &[WarpNamePoint], position: [f32; 2]) -> Option<u16> {
    let position = position.map(|v| f32::from(v.round_ties_even() as i32 as i16));
    let mut named: Option<&WarpNamePoint> = None;
    for point in points {
        let dx = f32::from(point.position[0]) - position[0];
        let dy = f32::from(point.position[1]) - position[1];
        if (dx * dx + dy * dy).sqrt() >= f32::from(point.radius) {
            continue;
        }
        if point.kind == 2 || (point.kind == 3 && named.is_none_or(|held| held.kind != 2)) {
            named = Some(point);
        }
    }
    named
        .filter(|point| !point.unvisited && point.map != 0)
        .map(|point| point.map)
}

impl WarpRegion {
    pub fn parse(point_member: &[u8], name_rmf: Arc<[u8]>) -> io::Result<Self> {
        let count = point_member
            .get(..4)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "warp point count absent"))?;
        let count = u32::from_le_bytes(count.try_into().unwrap()) as usize;
        let required = 4usize
            .checked_add(count.checked_mul(16).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "warp point count overflow")
            })?)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "warp point bytes overflow")
            })?;
        let records = point_member.get(4..required).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "warp point records truncated")
        })?;
        let points = records
            .chunks_exact(16)
            .map(|row| WarpPoint {
                id: u16::from_le_bytes([row[14], row[15]]),
                map: u16::from_le_bytes([row[0], row[1]]),
                x: i16::from_le_bytes([row[2], row[3]]),
                y: i16::from_le_bytes([row[4], row[5]]),
                radius: u16::from_le_bytes([row[6], row[7]]),
                kind: row[10],
                bearing: i16::from_le_bytes([row[8], row[9]]),
                floor: row[12] as i8,
                arrow: row[13],
                cover: row[11],
            })
            .collect();
        Ok(Self { points, name_rmf })
    }

    pub fn selected_ids(&self, mut flag: impl FnMut(u16) -> bool) -> Vec<u16> {
        self.points
            .iter()
            .filter(|point| {
                point.kind == 1 && (1..=25).contains(&point.id) && flag(point.id + 1599)
            })
            .take(MAX_SELECTED)
            .map(|point| point.id)
            .collect()
    }
}

#[must_use]
pub const fn region(location_code: u32) -> Option<u8> {
    // Return the internal OtherData member selector, not geographic order.
    if location_code < 1000 {
        Some(1)
    } else if location_code < 2000 {
        Some(0)
    } else if location_code < 3000 {
        Some(2)
    } else {
        None
    }
}

#[must_use]
pub const fn point_member(region: u8) -> Option<u16> {
    if region < 3 {
        Some(1 + (region as u16) * 2)
    } else {
        None
    }
}

/// The free cursor's object 1, built from PAF member 2 of the window's
/// archive, whose single record sets size 42 x 42 and scale 1.0 x 1.0 in both
/// the field archive (PAF slot 8) and the Camp one (slot 5) (read from disc
/// file 203 through disc 5's PAF directory, members 8 and 5).
pub const FREE_CURSOR_EXTENT: [i32; 2] = [42, 42];
pub const FREE_CURSOR_SCALE: [f32; 2] = [1.0, 1.0];

/// The free cursor's half extent: `cvt.w.s((float)(u16)width * scale)`
/// divided by two with C truncation (the `+1` before `sra` for a negative
/// word).
#[must_use]
pub fn free_cursor_half_extent(axis: usize) -> i32 {
    use crate::camera_runtime::r5900;
    let size = r5900::cvt_s_w(FREE_CURSOR_EXTENT[axis] & 0xFFFF);
    r5900::cvt_w_s(r5900::mul_register(size, FREE_CURSOR_SCALE[axis])) / 2
}

pub const HOVER_MOVE_FRAMES: f32 = 4.0;

pub const SHOULDER_MOVE_FRAMES: f32 = 6.0;

#[must_use]
pub fn free_cursor_step(position: [f32; 2], axis: [i16; 2], analog: bool, sync: f32) -> [f32; 2] {
    let mut next = position;
    if analog && axis != [0, 0] {
        for (value, word) in next.iter_mut().zip(axis) {
            *value += f32::from(word / 16) * sync;
        }
    }
    // Below `-(320 - half)` the position becomes that bound; above 320 (240)
    // it becomes 320 (240).
    let clamp = |value: f32, half: i32, limit: f32| {
        let low = -(limit - half as f32);
        let value = if value < low { low } else { value };
        if value <= limit { value } else { limit }
    };
    [
        clamp(next[0], free_cursor_half_extent(0), 320.0),
        clamp(next[1], free_cursor_half_extent(1), 240.0),
    ]
}

#[must_use]
pub fn hovered_point(points: &[(u16, i16, i16, u16)], position: [f32; 2]) -> Option<u16> {
    let cursor = position.map(|value| f32::from(value as i32 as i16));
    points.iter().find_map(|&(id, x, y, radius)| {
        let dx = f32::from(x) - cursor[0];
        let dy = f32::from(y) - cursor[1];
        ((dx * dx + dy * dy).sqrt() < f32::from(radius)).then_some(id)
    })
}

#[must_use]
pub fn cursor_move_position(from: [f32; 2], to: [f32; 2], frames: f32, remaining: f32) -> [f32; 2] {
    if frames <= 0.0 || remaining <= 0.0 {
        return to;
    }
    let s = ((frames - remaining) / frames).clamp(0.0, 1.0);
    let h1 = s * s * (3.0 - 2.0 * s);
    std::array::from_fn(|axis| from[axis] + (to[axis] - from[axis]) * h1)
}

#[must_use]
pub const fn name_member(region: u8) -> Option<u16> {
    if region < 3 {
        Some(2 + (region as u16) * 2)
    } else {
        None
    }
}

#[must_use]
pub const fn name_packet(map: u16) -> u16 {
    map % 1000
}

#[must_use]
pub const fn result_for_point(point_id: u16) -> i32 {
    point_id as i32 + 2
}

#[cfg(test)]
#[path = "../../tests/unit/message/warp/tests.rs"]
mod tests;
