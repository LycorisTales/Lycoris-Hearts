use lycoris_formats::reader::Reader;
use std::io;

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Control {
    pub angles: Option<[f32; 3]>,
    pub amplitudes: Option<[f32; 3]>,
    pub inner_alpha: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WaveFilter {
    pub angular_samples: usize,
    pub radial_samples: usize,

    pub depth_always: bool,
    pub blend_index: u8,
    /// Runtime +0x274/278/27C after SetAngles0x001D5320.
    pub angles: [f32; 3],
    /// Runtime +0x268/26C/270 after SetAmps0x001D52E0.
    pub amplitudes: [f32; 3],
    pub inner_radius: f32,
    pub outer_radius: f32,
    pub inner_colour: [u8; 4],
    pub outer_colour: [u8; 4],
    pub texture_scale: [f32; 2],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vertex {
    pub source: [f32; 3],
    pub destination: [f32; 3],
    pub colour: [u8; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mesh {
    pub vertices: Vec<Vertex>,
    pub triangles: Vec<[u32; 3]>,

    pub adc_vertices: Vec<[u32; 3]>,
}

#[derive(Debug, Clone, Copy)]
pub struct ProjectionContext {
    pub aa_size: [f32; 2],
    pub depth_bounds: [f32; 2],
    pub texture_scale: [f32; 2],
    pub capture_mode: u8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectedVertex {
    pub source_gs: [f32; 3],
    /// GS XYZ after Vu0FilterPerspective's FTOI4, expressed in pixels/depth.
    pub destination_gs: [f32; 3],
    /// Coordinates normalized to the AA image retained by the app. The GS's
    /// allocated texture padding is represented separately by capture sampling.
    pub uv: [f32; 2],
    pub rejected: bool,
}

pub fn project_vertex(
    source: [f32; 4],
    destination: [f32; 4],
    context: &ProjectionContext,
) -> io::Result<ProjectedVertex> {
    if !source
        .iter()
        .chain(&destination)
        .chain(&context.aa_size)
        .chain(&context.depth_bounds)
        .chain(&context.texture_scale)
        .all(|v| v.is_finite())
        || context.aa_size.iter().any(|value| *value <= 0.)
    {
        return Err(invalid(
            "nonfinite wave-filter projection or invalid AA extent",
        ));
    }
    let project = |point: [f32; 4]| {
        let w = if point[3].is_subnormal() {
            0f32.copysign(point[3])
        } else {
            point[3]
        };
        let q = if w == 0. {
            f32::MAX.copysign(w)
        } else {
            (1. / w).clamp(-f32::MAX, f32::MAX)
        };
        std::array::from_fn::<_, 3, _>(|lane| {
            let value = (point[lane] * q).clamp(-f32::MAX, f32::MAX);
            if value.is_subnormal() {
                0f32.copysign(value)
            } else {
                value
            }
        })
    };
    let source_gs = project(source);
    let destination = project(destination);
    // Rust's finite float-to-int conversion truncates and saturates at the
    // same signed limits as FTOI4. Overflow of multiply16 preserves sign.
    let fixed = destination.map(|value| (value * 16.) as i32);
    let depth = context
        .depth_bounds
        .map(|value| (value as i32).wrapping_shl(4));
    let mut rejected = fixed[0] < 0
        || fixed[0] >= 65536
        || fixed[1] < 0
        || fixed[1] >= 65536
        || fixed[2] < depth[0]
        || fixed[2] > depth[1];

    if context.capture_mode == 0 {
        rejected |= source_gs[0] > 2048. + context.aa_size[0] * 0.5
            || source_gs[1] > 2048. + context.aa_size[1] * 0.5;
    }

    let uv = std::array::from_fn(|lane| {
        (((source_gs[lane] - 2048.) * context.texture_scale[lane] + context.aa_size[lane] * 0.5)
            / context.aa_size[lane])
            .clamp(-f32::MAX, f32::MAX)
    });
    Ok(ProjectedVertex {
        source_gs,
        destination_gs: fixed.map(|value| value as f32 / 16.),
        uv,
        rejected,
    })
}

pub fn triangle_visible(
    mesh: &Mesh,
    triangle: usize,
    vertices: &[ProjectedVertex],
) -> io::Result<bool> {
    let kicks = mesh
        .adc_vertices
        .get(triangle)
        .ok_or_else(|| invalid("wave triangle lacks ADC kicks"))?;
    for index in kicks {
        if vertices
            .get(*index as usize)
            .ok_or_else(|| invalid("wave ADC index outside vertices"))?
            .rejected
        {
            return Ok(false);
        }
    }
    Ok(true)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Instance {
    pub tree_offset: usize,
    pub node: usize,
    pub world: lycoris_assets::skin::MatrixRows,
    pub filter: WaveFilter,
}

pub fn capture_mode(tree: &lycoris_formats::ssf::Tree<'_>) -> io::Result<u8> {
    let mut mode = 1;
    for command in &tree.commands {
        if command.opcode == 7 {
            mode = Reader::new(command.payload).u32(0).map_err(invalid)? as u8;
        }
    }
    Ok(mode)
}

pub fn package_capture_mode(scene: &[u8]) -> io::Result<u8> {
    let segments = lycoris_formats::chain::segments(scene, 65536)?;
    let mut mode = 1;
    for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
        let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
        for command in &tree.commands {
            if command.opcode == 7 {
                mode = Reader::new(command.payload).u32(0).map_err(invalid)? as u8;
            }
        }
    }
    Ok(mode)
}

pub fn instances(scene: &[u8], pose: &crate::map_pose::MapPose) -> io::Result<Vec<Instance>> {
    let segments = lycoris_formats::chain::segments(scene, 65536)?;
    let fss = segments
        .iter()
        .find(|segment| segment.offset == pose.tree_offset && segment.magic == *b"FSS\0")
        .ok_or_else(|| invalid("wave-filter pose tree is absent"))?;
    let tree = lycoris_formats::ssf::parse(fss, 65536, 65536)?;
    extract_instances(&segments, &tree, fss.offset, &pose.pose, &pose.matrices)
}

/// General package equivalent of [`instances`], including authored fallback
/// when this pose belongs to another FSS tree. Hierarchy parent/pivot and
/// target rules are shared with the light/map evaluator, never reconstructed
/// from a map-specific fixture.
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
    for fss in segments.iter().filter(|s| s.magic == *b"FSS\0") {
        let tree = lycoris_formats::ssf::parse(fss, 65536, 65536)?;
        // No filters means no additional hierarchy evaluation or draw resources.
        if !tree
            .nodes
            .iter()
            .any(|node| matches!(node.category(), 0 | 2) && node.node_type() == 18)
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
        if !matches!(node.category(), 0 | 2) || node.node_type() != 18 {
            continue;
        }
        let segment = node
            .referenced_segment(segments)?
            .and_then(|index| segments.get(index))
            .ok_or_else(|| invalid("wave-filter LFVW attachment absent"))?;
        if segment.magic != *b"LFVW" {
            return Err(invalid("wave-filter attachment is not LFVW"));
        }
        let mut filter = WaveFilter::parse(segment.payload())?;
        filter.apply(pose.node(index).wave_filter)?;
        let world = matrices
            .get(index)
            .and_then(|value| *value)
            .ok_or_else(|| {
                invalid(format!(
                    "wave-filter node{index} has no resolved world matrix"
                ))
            })?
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

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn colour_word(value: f32) -> io::Result<u32> {
    let value = value * 128.0;
    if !value.is_finite() || !(-2147483648.0..2147483648.0).contains(&value) {
        return Err(invalid("wave-filter colour exceeds engine integer range"));
    }
    Ok((value as i32) as u32)
}

fn colour(values: [f32; 4]) -> io::Result<[u8; 4]> {
    let mut word = 0;
    for (lane, value) in values.into_iter().enumerate() {
        word |= colour_word(value)? << (lane * 8);
    }
    Ok(word.to_le_bytes())
}

impl WaveFilter {
    pub fn parse(payload: &[u8]) -> io::Result<Self> {
        let reader = Reader::new(payload);
        let bytes = reader.bytes(0, 0x50).map_err(invalid)?;
        if bytes[0] != 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "wave distortion filter variant at CreateTree is not a radial filter",
            ));
        }
        let floats = |offset: usize| -> io::Result<f32> {
            let value = f32::from_bits(reader.u32(offset).map_err(invalid)?);
            if !value.is_finite() {
                return Err(invalid("nonfinite wave-filter field"));
            }
            Ok(value)
        };
        let mut result = Self {
            angular_samples: usize::from(bytes[2]).clamp(2, 256),
            radial_samples: usize::from(bytes[1]).max(2),
            depth_always: bytes[3] != 0,
            blend_index: bytes[4],
            angles: [0.; 3],
            amplitudes: [0.; 3],
            inner_radius: floats(0x20)?,
            outer_radius: floats(0x24)?,
            inner_colour: colour([floats(0x28)?, floats(0x2c)?, floats(0x30)?, floats(0x34)?])?,
            outer_colour: colour([floats(0x38)?, floats(0x3c)?, floats(0x40)?, floats(0x44)?])?,
            texture_scale: [1.; 2],
        };

        result.set_amplitudes([floats(8)?, floats(12)?, floats(16)?]);
        result.set_angles([floats(20)?, floats(24)?, floats(28)?]);
        let scale = [floats(0x48)?, floats(0x4c)?];

        if scale[0] > 0. && scale[1] > 0. {
            result.texture_scale = scale;
        }
        Ok(result)
    }

    pub fn apply(&mut self, control: Control) -> io::Result<()> {
        if let Some(value) = control.angles {
            self.set_angles(value);
        }
        if let Some(value) = control.amplitudes {
            self.set_amplitudes(value);
        }
        if let Some(value) = control.inner_alpha {
            // SetValue2280x0023A4E8 preserves low24 colour bits.
            self.inner_colour[3] = colour_word(value)? as u8;
        }
        Ok(())
    }

    fn set_angles(&mut self, value: [f32; 3]) {
        self.angles = [value[0] * f32::from_bits(0x3c8e_fa35), value[1], value[2]];
    }

    fn set_amplitudes(&mut self, value: [f32; 3]) {
        self.amplitudes = [value[0], value[1], std::f32::consts::PI * (2. * value[2])];
    }

    pub fn mesh(&self) -> io::Result<Mesh> {
        let mut mesh = Mesh {
            vertices: Vec::new(),
            triangles: Vec::new(),
            adc_vertices: Vec::new(),
        };
        let n = self.angular_samples;
        let m = self.radial_samples;
        if n < 2 || m < 2 || n > 256 || n.checked_mul(m).is_none_or(|count| count > 65536) {
            return Err(invalid("wave-filter mesh exceeds sample budget"));
        }
        if !self
            .angles
            .iter()
            .chain(&self.amplitudes)
            .chain([&self.inner_radius, &self.outer_radius])
            .all(|value| value.is_finite())
        {
            return Err(invalid("nonfinite wave-filter runtime value"));
        }
        let mut previous: Vec<u32> = Vec::new();

        let step = (self.outer_radius - self.inner_radius) / (m as f32 - 1.);

        let fan = f64::from(step) <= 0.000001;
        let mut radius = self.inner_radius + step;
        for row in 0..m {
            let fraction = 1. / m as f32;
            let lane = (row + 1) as f32;
            let phase = self.amplitudes[2]
                + fraction * ((std::f32::consts::TAU * self.amplitudes[1]) * lane);
            let sine = lycoris_assets::trig::precious_sincos(phase)?[1];
            let wave = (self.amplitudes[0]
                + (1. / (m as f32 - 1.)) * (self.angles[2] * row as f32))
                * sine;
            let destination_radius = fraction * (self.angles[1] * lane) + (radius + wave);
            let twist = fraction * (self.angles[0] * lane);
            let rgba = std::array::from_fn(|lane| {
                (f32::from(self.inner_colour[lane])
                    + fraction
                        * ((row + 1) as f32
                            * (f32::from(self.outer_colour[lane])
                                - f32::from(self.inner_colour[lane])))) as u8
            });
            let mut ring = Vec::with_capacity(n);
            for column in 0..n {
                let angle = std::f32::consts::TAU * column as f32 / (n as f32 - 1.);
                let source = lycoris_assets::trig::precious_sincos(angle)?;
                let destination = if twist == 0. {
                    source
                } else {
                    lycoris_assets::trig::precious_sincos(twist + angle)?
                };
                ring.push(u32::try_from(mesh.vertices.len()).map_err(invalid)?);
                mesh.vertices.push(Vertex {
                    source: [radius * source[0], radius * source[1], 0.],
                    destination: [
                        destination_radius * destination[0],
                        destination_radius * destination[1],
                        0.,
                    ],
                    colour: rgba,
                });
            }
            if row == 0 {
                if fan {
                    let center = u32::try_from(mesh.vertices.len()).map_err(invalid)?;
                    mesh.vertices.push(Vertex {
                        source: [0.; 3],
                        destination: [0.; 3],
                        colour: self.inner_colour,
                    });
                    for (column, pair) in ring.windows(2).enumerate() {
                        mesh.triangles.push([center, pair[0], pair[1]]);
                        mesh.adc_vertices.push([
                            if column == 0 {
                                center
                            } else {
                                ring[column - 1]
                            },
                            pair[0],
                            pair[1],
                        ]);
                    }
                } else {
                    for column in 0..n {
                        let angle = std::f32::consts::TAU * column as f32 / (n as f32 - 1.);
                        let v = lycoris_assets::trig::precious_sincos(angle)?;
                        previous.push(u32::try_from(mesh.vertices.len()).map_err(invalid)?);
                        mesh.vertices.push(Vertex {
                            source: [self.inner_radius * v[0], self.inner_radius * v[1], 0.],
                            destination: [
                                (destination_radius - step) * v[0],
                                (destination_radius - step) * v[1],
                                0.,
                            ],
                            colour: self.inner_colour,
                        });
                    }
                }
            }
            if !previous.is_empty() {
                for column in 0..n - 1 {
                    mesh.triangles
                        .push([previous[column], ring[column], previous[column + 1]]);
                    mesh.adc_vertices
                        .push([previous[column], ring[column], previous[column + 1]]);
                    mesh.triangles
                        .push([previous[column + 1], ring[column], ring[column + 1]]);
                    mesh.adc_vertices
                        .push([ring[column], previous[column + 1], ring[column + 1]]);
                }
            }
            previous = ring;
            radius += step;
        }
        Ok(mesh)
    }
}
