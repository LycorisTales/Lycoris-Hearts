use lycoris_formats::reader::Reader;
use std::io;

use crate::wave_filter::{Mesh, Vertex};

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Control {
    pub first_wave: Option<[f32; 3]>,

    pub second_wave: Option<[f32; 3]>,
    /// SAF 244, packed into the high byte of the filter colour word.
    pub alpha: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BlockFilter {
    pub columns: usize,
    pub rows: usize,
    pub depth_always: bool,
    pub blend_index: u8,
    /// The first wave's three parameters.
    pub first_wave: [f32; 3],
    /// The second wave's three parameters.
    pub second_wave: [f32; 3],
    /// Half extents read from LFLB +0x1c/+0x20.
    pub half_extent: [f32; 2],
    /// The colour, component floats converted to bytes using ×128.
    pub colour: [u8; 4],
    pub texture_scale: [f32; 2],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Instance {
    pub tree_offset: usize,
    pub node: usize,
    pub world: lycoris_assets::skin::MatrixRows,
    pub filter: BlockFilter,
}

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn colour_byte(value: f32) -> io::Result<u8> {
    let scaled = value * 128.;
    if !scaled.is_finite() || !(-2147483648.0..2147483648.0).contains(&scaled) {
        return Err(invalid("block-filter colour exceeds engine integer range"));
    }
    Ok(scaled as i32 as u8)
}

impl BlockFilter {
    pub fn parse(payload: &[u8], attributes: u32) -> io::Result<Self> {
        let reader = Reader::new(payload);
        let bytes = reader.bytes(0, 0x3c).map_err(invalid)?;
        let float = |offset: usize| -> io::Result<f32> {
            let value = f32::from_bits(reader.u32(offset).map_err(invalid)?);
            if !value.is_finite() {
                return Err(invalid("nonfinite LFLB field"));
            }
            Ok(value)
        };
        let mut filter = Self {
            columns: bytes[0] as usize,
            rows: bytes[1] as usize,

            depth_always: attributes & 1 != 0,
            blend_index: bytes[3],
            first_wave: [float(4)?, float(8)?, float(12)? * std::f32::consts::TAU],
            second_wave: [float(16)?, float(20)?, float(24)? * std::f32::consts::TAU],
            half_extent: [float(0x1c)?, float(0x20)?],
            colour: [
                colour_byte(float(0x24)?)?,
                colour_byte(float(0x28)?)?,
                colour_byte(float(0x2c)?)?,
                colour_byte(float(0x30)?)?,
            ],
            texture_scale: [1.; 2],
        };
        let scale = [float(0x34)?, float(0x38)?];

        if scale[0] > 0. && scale[1] > 0. {
            filter.texture_scale = scale;
        }
        Ok(filter)
    }

    pub fn apply(&mut self, control: Control) -> io::Result<()> {
        if let Some(value) = control.first_wave {
            if !value.iter().all(|v| v.is_finite()) {
                return Err(invalid("nonfinite SAF234 block-filter wave"));
            }

            self.first_wave = [value[0], value[1], value[2] * std::f32::consts::TAU];
        }
        if let Some(value) = control.second_wave {
            if !value.iter().all(|v| v.is_finite()) {
                return Err(invalid("nonfinite SAF236 block-filter wave"));
            }

            self.second_wave = [value[0], value[1], value[2] * std::f32::consts::TAU];
        }
        if let Some(value) = control.alpha {
            self.colour[3] = colour_byte(value)?;
        }
        Ok(())
    }

    pub fn mesh(&self) -> io::Result<Mesh> {
        let n = self.columns;
        let m = self.rows;
        if n < 2 || m < 2 || n > 255 || m > 255 || n.checked_mul(m).is_none_or(|v| v > 65536) {
            return Err(invalid("block-filter grid dimensions are invalid"));
        }
        if !self
            .first_wave
            .iter()
            .chain(&self.second_wave)
            .chain(&self.half_extent)
            .all(|v| v.is_finite())
        {
            return Err(invalid("nonfinite block-filter runtime value"));
        }
        let [half_x, half_y] = self.half_extent;
        let dx = (2. * half_x) / (n as f32 - 1.);
        let dy = (2. * half_y) / (m as f32 - 1.);
        let mut mesh = Mesh {
            vertices: Vec::with_capacity(m * n * 2),
            triangles: Vec::with_capacity(m * (n - 1) * 2),
            adc_vertices: Vec::with_capacity(m * (n - 1) * 2),
        };
        let second = (0..n)
            .map(|column| {
                let phase = self.second_wave[2]
                    + (std::f32::consts::TAU * self.second_wave[1]) * (column + 1) as f32
                        / n as f32;
                lycoris_assets::trig::precious_sincos(phase)
                    .map(|pair| self.second_wave[0] * pair[1])
            })
            .collect::<io::Result<Vec<_>>>()?;
        let initial =
            lycoris_assets::trig::precious_sincos(self.first_wave[2])?[1] * self.first_wave[0];
        let mut previous_upper: Vec<Vertex> = Vec::with_capacity(n);
        for row in 0..m {
            let phase = self.first_wave[2]
                + (std::f32::consts::TAU * self.first_wave[1]) * (row + 1) as f32 / m as f32;
            let current = self.first_wave[0] * lycoris_assets::trig::precious_sincos(phase)?[1];
            let previous = if row == 0 {
                initial
            } else {
                self.first_wave[0]
                    * lycoris_assets::trig::precious_sincos(
                        self.first_wave[2]
                            + (std::f32::consts::TAU * self.first_wave[1]) * row as f32 / m as f32,
                    )?[1]
            };
            let y0 = -half_y + dy * row as f32;
            let y1 = y0 + dy;
            let mut current_upper = Vec::with_capacity(n);
            let mut pairs = Vec::with_capacity(n);
            for column in 0..n {
                let x = -half_x + dx * column as f32;
                let sign = if column & 1 == 0 { 1. } else { -1. };
                let lower = if row == 0 {
                    Vertex {
                        source: [x, y0, 0.],
                        destination: [x + sign * previous, y0 - second[column], 0.],
                        colour: self.colour,
                    }
                } else {
                    previous_upper[column]
                };
                let upper = Vertex {
                    source: [x, y1, 0.],
                    destination: [
                        x + sign * current,
                        y1 + if row == 0 || row & 1 != 0 {
                            second[column]
                        } else {
                            -second[column]
                        },
                        0.,
                    ],
                    colour: self.colour,
                };
                let first_index = u32::try_from(mesh.vertices.len()).map_err(invalid)?;
                mesh.vertices.push(lower);
                mesh.vertices.push(upper);
                pairs.push([first_index, first_index + 1]);
                current_upper.push(upper);
            }
            for pair in pairs.windows(2) {
                let first = [pair[0][0], pair[0][1], pair[1][0]];
                let second = [pair[0][1], pair[1][0], pair[1][1]];
                mesh.triangles.extend([first, second]);
                mesh.adc_vertices.extend([first, second]);
            }
            previous_upper = current_upper;
        }
        Ok(mesh)
    }
}

/// All raw type-19 LFLB nodes in the package, posed through the same hierarchy
/// evaluator used by the wave filter. A pose for another tree uses authored
/// values on this tree.
pub fn instances_posed(
    scene: &[u8],
    pose: &crate::pose::ScenePose,
    root: lycoris_assets::transform::NodeMatrices,
) -> io::Result<Vec<Instance>> {
    let segments = lycoris_formats::chain::segments(scene, 65536)?;
    let mode = crate::map_scene::package_scale_flag_mode(
        &segments,
        &crate::map_scene::MapSceneLimits::default(),
    )?;
    let mut result = Vec::new();
    for fss in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let tree = lycoris_formats::ssf::parse(fss, 65536, 65536)?;
        if !tree
            .nodes
            .iter()
            .any(|node| matches!(node.category(), 0 | 2) && node.node_type() == 19)
        {
            continue;
        }
        let authored = crate::pose::ScenePose::stored();
        let pose = if pose.applies_to(fss.offset) {
            pose
        } else {
            &authored
        };
        let matrices = lycoris_assets::lights::evaluate_tree_with(
            &tree,
            &segments,
            root,
            mode,
            65536,
            |index, local| {
                (
                    pose.node(index).local_transform(local),
                    pose.node(index).target_roll,
                )
            },
        )?;
        result.extend(extract_instances(
            &segments, &tree, fss.offset, pose, &matrices,
        )?);
    }
    Ok(result)
}

fn extract_instances(
    segments: &[lycoris_formats::chain::Segment<'_>],
    tree: &lycoris_formats::ssf::Tree<'_>,
    tree_offset: usize,
    pose: &crate::pose::ScenePose,
    matrices: &[Option<lycoris_assets::transform::NodeMatrices>],
) -> io::Result<Vec<Instance>> {
    let mut result = Vec::new();
    for (index, node) in tree.nodes.iter().enumerate() {
        if !matches!(node.category(), 0 | 2) || node.node_type() != 19 {
            continue;
        }
        let segment = node
            .referenced_segment(segments)?
            .and_then(|index| segments.get(index))
            .ok_or_else(|| invalid("block-filter LFLB attachment absent"))?;
        if segment.magic != *b"LFLB" {
            return Err(invalid("block-filter attachment is not LFLB"));
        }
        let mut filter = BlockFilter::parse(segment.payload(), node.attributes()?)?;
        filter.apply(pose.node(index).block_filter)?;
        let world = matrices
            .get(index)
            .and_then(|value| *value)
            .ok_or_else(|| invalid(format!("block-filter node{index} has no world matrix")))?
            .world;
        result.push(Instance {
            tree_offset,
            node: index,
            world,
            filter,
        });
    }
    Ok(result)
}

#[cfg(test)]
#[path = "../tests/unit/block_filter/tests.rs"]
mod tests;
