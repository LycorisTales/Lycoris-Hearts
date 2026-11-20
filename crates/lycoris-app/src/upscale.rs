//! The built-in texture upscaler: one compact convolutional network, run on
//! the graphics device, that returns a picture four times the size.
//!
//! The network is Real-ESRGAN's `realesr-animevideov3` (BSD 3-Clause, see
//! `licensing/real-esrgan/`): a 3x3 convolution from 3 to 64 channels, sixteen more
//! from 64 to 64, each followed by a PReLU, then one to 48 channels whose
//! output is rearranged into a 4x picture and added to the input enlarged by
//! pixel repetition. Channels travel four to a `vec4`, so one convolution tap
//! is a `mat4x4` per group of inputs and outputs.
//!
//! [`Model::run_cpu`] is the same arithmetic in plain loops. It is the
//! reference the device path is tested against and is far too slow to bake
//! with.
use std::io;

/// Each side of the result over each side of the input.
pub const SCALE: u32 = 4;
const FEATURES: usize = 64;
const BODY_LAYERS: usize = 16;
const TAPS: usize = 9;
/// The tag before a layer's weights when they are stored as 16-bit floats.
const HALF_WEIGHTS: u32 = 0x0130_6b47;
/// The official weights, as the Real-ESRGAN project distributes them.
const BUILT_IN: &[u8] = include_bytes!("../assets/upscale/realesr-animevideov3-x4.bin");

fn invalid(reason: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("upscale model: {reason}"),
    )
}

struct Layer {
    inputs: usize,
    outputs: usize,
    /// `[output][input][tap]`, taps row by row.
    weights: Vec<f32>,
    bias: Vec<f32>,
    /// PReLU slopes, one per output; the last layer has none.
    slopes: Option<Vec<f32>>,
}

pub struct Model {
    layers: Vec<Layer>,
}

fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0f32 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let fraction = f32::from(bits & 0x3ff);
    sign * match exponent {
        0 => fraction * 2f32.powi(-24),
        31 if fraction == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1.0 + fraction / 1024.0) * 2f32.powi(exponent - 15),
    }
}

impl Model {
    /// The model compiled into the program.
    pub fn built_in() -> io::Result<Self> {
        Self::parse(BUILT_IN)
    }

    /// Read the weights file: per convolution a tag, the weights (16-bit
    /// floats padded to four bytes, or 32-bit), the 32-bit biases, and after
    /// every convolution but the last its 32-bit PReLU slopes.
    pub fn parse(mut bytes: &[u8]) -> io::Result<Self> {
        let mut take = |count: usize| -> io::Result<&[u8]> {
            let (head, tail) = bytes
                .split_at_checked(count)
                .ok_or_else(|| invalid("the file ends inside a layer"))?;
            bytes = tail;
            Ok(head)
        };
        let floats = |raw: &[u8]| -> Vec<f32> {
            raw.chunks_exact(4)
                .map(|word| f32::from_le_bytes([word[0], word[1], word[2], word[3]]))
                .collect()
        };
        let mut shapes = vec![(3, FEATURES)];
        shapes.extend([(FEATURES, FEATURES); BODY_LAYERS]);
        shapes.push((FEATURES, 3 * (SCALE * SCALE) as usize));
        let last = shapes.len() - 1;
        let mut layers = Vec::with_capacity(shapes.len());
        for (index, (inputs, outputs)) in shapes.into_iter().enumerate() {
            let count = outputs * inputs * TAPS;
            let tag = take(4)?;
            let weights = match u32::from_le_bytes([tag[0], tag[1], tag[2], tag[3]]) {
                HALF_WEIGHTS => {
                    let raw = take((count * 2).next_multiple_of(4))?;
                    raw[..count * 2]
                        .chunks_exact(2)
                        .map(|word| half(u16::from_le_bytes([word[0], word[1]])))
                        .collect()
                }
                0 => floats(take(count * 4)?),
                _ => return Err(invalid("a layer's weights are stored in an unknown way")),
            };
            let bias = floats(take(outputs * 4)?);
            let slopes = (index != last)
                .then(|| take(outputs * 4).map(floats))
                .transpose()?;
            layers.push(Layer {
                inputs,
                outputs,
                weights,
                bias,
                slopes,
            });
        }
        if !bytes.is_empty() {
            return Err(invalid("bytes follow the last layer"));
        }
        Ok(Self { layers })
    }

    /// The network in plain loops: the reference for the device path.
    pub fn run_cpu(&self, dimensions: [u32; 2], rgb: &[[u8; 3]]) -> io::Result<Vec<[u8; 3]>> {
        let (width, height) = (dimensions[0] as usize, dimensions[1] as usize);
        if width * height != rgb.len() || rgb.is_empty() {
            return Err(invalid("the size disagrees with the pixels"));
        }
        let mut features: Vec<f32> = rgb
            .iter()
            .flat_map(|pixel| pixel.map(|lane| f32::from(lane) / 255.0))
            .collect();
        for layer in &self.layers {
            let mut next = vec![0.0f32; width * height * layer.outputs];
            for y in 0..height {
                for x in 0..width {
                    for output in 0..layer.outputs {
                        let mut sum = layer.bias[output];
                        for tap in 0..TAPS {
                            let (sx, sy) = (x + tap % 3, y + tap / 3);
                            if sx == 0 || sy == 0 || sx > width || sy > height {
                                continue;
                            }
                            let source = ((sy - 1) * width + sx - 1) * layer.inputs;
                            let weights = (output * layer.inputs) * TAPS + tap;
                            for input in 0..layer.inputs {
                                sum += layer.weights[weights + input * TAPS]
                                    * features[source + input];
                            }
                        }
                        if let Some(slopes) = &layer.slopes
                            && sum < 0.0
                        {
                            sum *= slopes[output];
                        }
                        next[(y * width + x) * layer.outputs + output] = sum;
                    }
                }
            }
            features = next;
        }
        Ok(shuffle(dimensions, rgb, |pixel, channel| {
            features[pixel * 3 * (SCALE * SCALE) as usize + channel]
        }))
    }
}

/// Rearrange the last layer's 48 channels into the 4x picture and add the
/// input, enlarged by repeating each pixel.
fn shuffle(
    dimensions: [u32; 2],
    rgb: &[[u8; 3]],
    channel: impl Fn(usize, usize) -> f32,
) -> Vec<[u8; 3]> {
    let (width, height, scale) = (
        dimensions[0] as usize,
        dimensions[1] as usize,
        SCALE as usize,
    );
    let mut out = vec![[0u8; 3]; width * height * scale * scale];
    for y in 0..height {
        for x in 0..width {
            let pixel = y * width + x;
            for dy in 0..scale {
                for dx in 0..scale {
                    let target = &mut out[(y * scale + dy) * width * scale + x * scale + dx];
                    for lane in 0..3 {
                        let residual = channel(pixel, lane * scale * scale + dy * scale + dx);
                        let value = residual * 255.0 + f32::from(rgb[pixel][lane]);
                        target[lane] = (value + 0.5).clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
    out
}

/// The convolution for one layer shape. The device computes in 16-bit floats
/// where it can, which is about twice as fast and what the weights are
/// stored in, and in 32-bit ones elsewhere.
///
/// The sum of every out group is kept as a running value: each input is read
/// once, as it is needed, and added into all of them, so nothing but the sums
/// stays live between steps. How the work is laid out matters far more than
/// its amount, and was measured on one device (an M1 Pro), in input pixels a
/// second: holding all nine taps' inputs in an array and summing a group at a
/// time, 0.41 million; the same with every step written out, 0.21; this
/// form, 0.73 in work groups of 8 by 8 and 0.80 in 16 by 16. Weights laid
/// out input by input, to be read in order, measured slower (0.45).
///
/// One invocation computes `per` of the out groups, the ones its `z` names,
/// so a layer is dispatched `out_groups / per` deep. Every group at once
/// measured fastest (0.73 against 0.65 for four and 0.45 for eight), so that
/// is what is used; the weights' place is still worked out from `z`, as it
/// was when that was measured.
fn accumulating_shader(
    in_groups: usize,
    out_groups: usize,
    prelu: bool,
    half: bool,
    per: usize,
) -> String {
    use std::fmt::Write as _;
    let float = if half { "f16" } else { "f32" };
    let count = TAPS * in_groups;
    let mut source = String::new();
    if half {
        source.push_str("enable f16;\n");
    }
    let _ = write!(
        source,
        "struct Params {{ width: u32, height: u32, in_groups: u32, out_groups: u32, prelu: u32 }}
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> weights: array<mat4x4<{float}>>;
@group(0) @binding(2) var<storage, read> extra: array<vec4<{float}>>;
@group(0) @binding(3) var<storage, read> source: array<vec4<{float}>>;
@group(0) @binding(4) var<storage, read_write> target_map: array<vec4<{float}>>;

@compute @workgroup_size({}, {}, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
    if id.x >= params.width || id.y >= params.height {{
        return;
    }}
    let wide = i32(params.width);
    let high = i32(params.height);
    let zero = vec4<{float}>();
",
        WORK_GROUP[0], WORK_GROUP[1],
    );
    let _ = writeln!(source, "    let base = id.z * {per}u;");
    for group in 0..per {
        let _ = writeln!(source, "    var a{group} = extra[base + {group}u];");
    }
    let _ = writeln!(source, "    let first = base * {count}u;");
    let _ = writeln!(
        source,
        "    for (var tap = 0u; tap < 9u; tap += 1u) {{
        let x = i32(id.x) + i32(tap % 3u) - 1;
        let y = i32(id.y) + i32(tap / 3u) - 1;
        let inside = x >= 0 && y >= 0 && x < wide && y < high;
        let texel = (u32(max(y, 0)) * params.width + u32(max(x, 0))) * {in_groups}u;
        for (var lane = 0u; lane < {in_groups}u; lane += 1u) {{
            let v = select(zero, source[texel + lane], inside);
            let k = first + tap * {in_groups}u + lane;"
    );
    for group in 0..per {
        let _ = writeln!(
            source,
            "            a{group} += weights[k + {}u] * v;",
            group * count
        );
    }
    source.push_str("        }\n    }\n");
    let _ = writeln!(
        source,
        "    let out = (id.y * params.width + id.x) * {out_groups}u + base;"
    );
    for group in 0..per {
        if prelu {
            let _ = writeln!(
                source,
                "    a{group} = max(a{group}, zero) + extra[{}u + base] * min(a{group}, zero);",
                out_groups + group
            );
        }
        let _ = writeln!(source, "    target_map[out + {group}u] = a{group};");
    }
    source.push_str("}\n");
    source
}

struct DeviceLayer {
    in_groups: u32,
    out_groups: u32,
    prelu: bool,
    weights: wgpu::Buffer,
    extra: wgpu::Buffer,
    /// The convolution compiled for this layer's group counts.
    pipeline: wgpu::ComputePipeline,
    /// How deep the layer is dispatched: its out groups over the groups one
    /// invocation computes.
    depth: u32,
}

/// The work group's size across and down: 256 invocations, the most every
/// device allows.
const WORK_GROUP: [u32; 2] = [16, 16];

/// Working buffers of at least `bytes` each.
struct Scratch {
    bytes: u64,
    maps: [wgpu::Buffer; 2],
    /// The input picture, one word a pixel, for the last step to add.
    picture: wgpu::Buffer,
    /// The 4x picture, one word a pixel.
    result: wgpu::Buffer,
    readback: wgpu::Buffer,
}

/// The last step: the final layer's channels rearranged into the 4x picture
/// and the input, enlarged by repeating each pixel, added to it.
fn assemble_shader(out_groups: u32, half: bool) -> String {
    let float = if half { "f16" } else { "f32" };
    format!(
        "{}struct Size {{ width: u32, height: u32 }}
@group(0) @binding(0) var<uniform> size: Size;
@group(0) @binding(1) var<storage, read> features: array<vec4<{float}>>;
@group(0) @binding(2) var<storage, read> picture: array<u32>;
@group(0) @binding(3) var<storage, read_write> result: array<u32>;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
    let wide = size.width * {SCALE}u;
    if id.x >= wide || id.y >= size.height * {SCALE}u {{
        return;
    }}
    let pixel = (id.y / {SCALE}u) * size.width + id.x / {SCALE}u;
    let part = (id.y % {SCALE}u) * {SCALE}u + id.x % {SCALE}u;
    let input = picture[pixel];
    var word = 0u;
    for (var lane = 0u; lane < 3u; lane += 1u) {{
        let channel = lane * {}u + part;
        let residual = f32(features[pixel * {out_groups}u + channel / 4u][channel % 4u]);
        let value = residual * 255.0 + f32((input >> (lane * 8u)) & 255u) + 0.5;
        word |= u32(clamp(value, 0.0, 255.0)) << (lane * 8u);
    }}
    result[id.y * wide + id.x] = word;
}}
",
        if half { "enable f16;\n" } else { "" },
        SCALE * SCALE,
    )
}

/// The network on a graphics device.
pub struct Upscaler {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layers: Vec<DeviceLayer>,
    /// The last step, after the layers.
    assemble: wgpu::ComputePipeline,
    scratch: std::sync::Mutex<Option<Scratch>>,
    /// The device computes and stores 16-bit floats.
    half: bool,
}

/// The nearest 16-bit float, ties to even; past its range is infinity.
fn to_half(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32;
    let fraction = bits & 0x007f_ffff;
    if exponent == 0xff {
        return sign | 0x7c00 | if fraction != 0 { 0x200 } else { 0 };
    }
    let exponent = exponent - 127 + 15;
    if exponent >= 31 {
        return sign | 0x7c00;
    }
    // The significand with its leading one, and how far it sits above the
    // 10 bits kept: 13 for a normal number, more for a subnormal one.
    let (significand, shift) = if exponent <= 0 {
        if exponent < -10 {
            return sign;
        }
        (fraction | 0x0080_0000, (14 - exponent) as u32)
    } else {
        (fraction, 13)
    };
    let kept = significand >> shift;
    let dropped = significand & ((1 << shift) - 1);
    let midpoint = 1 << (shift - 1);
    let rounded = kept + u32::from(dropped > midpoint || (dropped == midpoint && kept & 1 == 1));
    // A carry out of the fraction lands in the exponent, as it should.
    sign | ((exponent.max(0) as u32) << 10).wrapping_add(rounded) as u16
}

fn pack(floats: impl IntoIterator<Item = f32>, half: bool) -> Vec<u8> {
    if half {
        floats
            .into_iter()
            .flat_map(|value| to_half(value).to_le_bytes())
            .collect()
    } else {
        floats.into_iter().flat_map(f32::to_le_bytes).collect()
    }
}

fn storage(device: &wgpu::Device, queue: &wgpu::Queue, floats: &[f32], half: bool) -> wgpu::Buffer {
    let bytes = pack(floats.iter().copied(), half);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("upscale layer"),
        size: bytes.len() as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&buffer, 0, &bytes);
    buffer
}

impl Upscaler {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, model: &Model) -> Self {
        let half = device.features().contains(wgpu::Features::SHADER_F16);
        // One pipeline per layer shape; the network has three.
        let mut shapes: Vec<((usize, usize, bool), wgpu::ComputePipeline)> = Vec::new();
        let mut pipeline_for = |shape: (usize, usize, bool)| {
            if let Some((_, pipeline)) = shapes.iter().find(|(held, _)| *held == shape) {
                return pipeline.clone();
            }
            let (in_groups, out_groups, prelu) = shape;
            let source = accumulating_shader(in_groups, out_groups, prelu, half, out_groups);
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("upscale convolution"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("upscale convolution"),
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            });
            shapes.push((shape, pipeline.clone()));
            pipeline
        };
        let layers = model
            .layers
            .iter()
            .map(|layer| {
                let (in_groups, out_groups) = (layer.inputs.div_ceil(4), layer.outputs.div_ceil(4));
                let mut weights = vec![0.0; out_groups * TAPS * in_groups * 16];
                for out_group in 0..out_groups {
                    for tap in 0..TAPS {
                        for in_group in 0..in_groups {
                            let matrix = (out_group * TAPS + tap) * in_groups + in_group;
                            for column in 0..4 {
                                for row in 0..4 {
                                    let (output, input) =
                                        (out_group * 4 + row, in_group * 4 + column);
                                    if output < layer.outputs && input < layer.inputs {
                                        weights[matrix * 16 + column * 4 + row] = layer.weights
                                            [(output * layer.inputs + input) * TAPS + tap];
                                    }
                                }
                            }
                        }
                    }
                }
                let padded = |values: &[f32]| {
                    let mut values = values.to_vec();
                    values.resize(out_groups * 4, 0.0);
                    values
                };
                let mut extra = padded(&layer.bias);
                extra.extend(padded(layer.slopes.as_deref().unwrap_or(&[])));
                DeviceLayer {
                    in_groups: in_groups as u32,
                    out_groups: out_groups as u32,
                    prelu: layer.slopes.is_some(),
                    weights: storage(device, queue, &weights, half),
                    extra: storage(device, queue, &extra, half),
                    pipeline: pipeline_for((in_groups, out_groups, layer.slopes.is_some())),
                    depth: 1,
                }
            })
            .collect::<Vec<DeviceLayer>>();
        let out_groups = layers.last().map_or(1, |layer| layer.out_groups);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("upscale picture"),
            source: wgpu::ShaderSource::Wgsl(assemble_shader(out_groups, half).into()),
        });
        let assemble = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("upscale picture"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        Self {
            device: device.clone(),
            queue: queue.clone(),
            layers,
            assemble,
            scratch: std::sync::Mutex::new(None),
            half,
        }
    }

    /// The 4x picture of `rgb`, `dimensions[0]` wide and `dimensions[1]` high.
    pub fn upscale(&self, dimensions: [u32; 2], rgb: &[[u8; 3]]) -> io::Result<Vec<[u8; 3]>> {
        let [width, height] = dimensions;
        let pixels = width as usize * height as usize;
        if pixels != rgb.len() || rgb.is_empty() {
            return Err(invalid("the size disagrees with the pixels"));
        }
        let widest = self
            .layers
            .iter()
            .map(|layer| layer.in_groups.max(layer.out_groups))
            .max()
            .unwrap_or(1);
        // Bytes in one `vec4` of the device's floats.
        let group_bytes = if self.half { 8 } else { 16 };
        let map_bytes = pixels as u64 * u64::from(widest) * group_bytes as u64;
        if map_bytes > u64::from(self.device.limits().max_storage_buffer_binding_size) {
            // Not a failure of the device or the model: a caller may leave
            // this one picture as it is and go on.
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "upscale: the picture is larger than the device's buffers hold",
            ));
        }
        // The feature maps and the read-back buffer are kept between
        // pictures and only replaced by larger ones.
        let mut scratch = self
            .scratch
            .lock()
            .map_err(|_| invalid("an earlier upscale failed part way"))?;
        if scratch.as_ref().is_none_or(|held| held.bytes < map_bytes) {
            let bytes = map_bytes.next_power_of_two();
            let buffer = |label, usage| {
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: bytes,
                    usage,
                    mapped_at_creation: false,
                })
            };
            let map = wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC;
            *scratch = Some(Scratch {
                bytes,
                maps: [
                    buffer("upscale features a", map),
                    buffer("upscale features b", map),
                ],
                picture: buffer(
                    "upscale input picture",
                    wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                ),
                result: buffer(
                    "upscale output picture",
                    wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                ),
                readback: buffer(
                    "upscale result",
                    wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                ),
            });
        }
        let Some(Scratch {
            maps,
            picture,
            result,
            readback,
            ..
        }) = scratch.as_ref()
        else {
            return Err(invalid("no working buffers"));
        };
        let input = pack(
            rgb.iter().flat_map(|pixel| {
                [pixel[0], pixel[1], pixel[2]]
                    .map(|lane| f32::from(lane) / 255.0)
                    .into_iter()
                    .chain([0.0])
            }),
            self.half,
        );
        let words: Vec<u8> = rgb
            .iter()
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 0])
            .collect();
        self.queue.write_buffer(&maps[0], 0, &input);
        self.queue.write_buffer(picture, 0, &words);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("upscale"),
            });
        for (index, layer) in self.layers.iter().enumerate() {
            let words = [
                width,
                height,
                layer.in_groups,
                layer.out_groups,
                u32::from(layer.prelu),
                0,
                0,
                0,
            ];
            let params = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("upscale layer size"),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
            self.queue.write_buffer(&params, 0, &bytes);
            fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
                wgpu::BindGroupEntry {
                    binding,
                    resource: buffer.as_entire_binding(),
                }
            }
            let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("upscale layer"),
                layout: &layer.pipeline.get_bind_group_layout(0),
                entries: &[
                    entry(0, &params),
                    entry(1, &layer.weights),
                    entry(2, &layer.extra),
                    entry(3, &maps[index % 2]),
                    entry(4, &maps[(index + 1) % 2]),
                ],
            });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("upscale layer"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&layer.pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(
                width.div_ceil(WORK_GROUP[0]),
                height.div_ceil(WORK_GROUP[1]),
                layer.depth,
            );
        }
        // The last step, on the device as well: the 48 channels rearranged
        // into the 4x picture, the input added, and each pixel packed into
        // one word, so what is read back is the picture itself.
        {
            let size = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("upscale picture size"),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bytes: Vec<u8> = [width, height, 0, 0]
                .iter()
                .flat_map(|word| word.to_le_bytes())
                .collect();
            self.queue.write_buffer(&size, 0, &bytes);
            fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
                wgpu::BindGroupEntry {
                    binding,
                    resource: buffer.as_entire_binding(),
                }
            }
            let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("upscale picture"),
                layout: &self.assemble.get_bind_group_layout(0),
                entries: &[
                    entry(0, &size),
                    entry(1, &maps[self.layers.len() % 2]),
                    entry(2, picture),
                    entry(3, result),
                ],
            });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("upscale picture"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.assemble);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(
                (width * SCALE).div_ceil(16),
                (height * SCALE).div_ceil(16),
                1,
            );
        }
        let result_bytes = (pixels * (SCALE * SCALE) as usize * 4) as u64;
        encoder.copy_buffer_to_buffer(result, 0, readback, 0, result_bytes);
        self.queue.submit([encoder.finish()]);
        let slice = readback.slice(..result_bytes);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .map_err(io::Error::other)?;
        receiver
            .recv()
            .map_err(io::Error::other)?
            .map_err(io::Error::other)?;
        let mapped = slice.get_mapped_range().map_err(io::Error::other)?;
        let out = mapped
            .chunks_exact(4)
            .map(|word| [word[0], word[1], word[2]])
            .collect();
        drop(mapped);
        readback.unmap();
        Ok(out)
    }
}

/// What lies past a picture's edge on one axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// The edge texel repeated: a picture drawn once.
    Clamp,
    /// The opposite edge: a picture that tiles.
    Wrap,
}

/// Texels of surround the network is given past each edge, so an edge texel
/// is upscaled from its real neighbours and not from black.
pub const SURROUND: u32 = 10;

/// Whether each axis of a picture tiles: its two edges differ no more than
/// neighbouring columns (or rows) do. Columns first, then rows.
pub fn tiling(dimensions: [u32; 2], rgb: &[[u8; 3]]) -> [Edge; 2] {
    let (width, height) = (dimensions[0] as usize, dimensions[1] as usize);
    let apart = |a: usize, b: usize| -> u64 {
        rgb[a]
            .iter()
            .zip(rgb[b])
            .map(|(a, b)| u64::from(a.abs_diff(b)))
            .sum()
    };
    let axis = |length: usize, other: usize, at: &dyn Fn(usize, usize) -> usize| {
        if length < 4 {
            return Edge::Clamp;
        }
        let (mut seam, mut inner) = (0, 0);
        for across in 0..other {
            seam += 2 * apart(at(0, across), at(length - 1, across));
            inner += apart(at(0, across), at(1, across))
                + apart(at(length - 2, across), at(length - 1, across));
        }
        // Twice the neighbouring difference, and a little for flat pictures.
        if seam <= 2 * inner + 8 * 3 * other as u64 {
            Edge::Wrap
        } else {
            Edge::Clamp
        }
    };
    [
        axis(width, height, &|x, y| y * width + x),
        axis(height, width, &|y, x| y * width + x),
    ]
}

impl Upscaler {
    /// [`Self::upscale`] with [`SURROUND`] texels of real surround past every
    /// edge, taken as `edges` says for columns and rows.
    pub fn upscale_edged(
        &self,
        dimensions: [u32; 2],
        rgb: &[[u8; 3]],
        edges: [Edge; 2],
    ) -> io::Result<Vec<[u8; 3]>> {
        let [width, height] = dimensions;
        if width as usize * height as usize != rgb.len() || rgb.is_empty() {
            return Err(invalid("the size disagrees with the pixels"));
        }
        let pad = SURROUND as i64;
        let source = |at: i64, length: u32, edge: Edge| -> usize {
            let length = i64::from(length);
            match edge {
                Edge::Clamp => at.clamp(0, length - 1) as usize,
                Edge::Wrap => at.rem_euclid(length) as usize,
            }
        };
        let (wide, high) = (width + 2 * SURROUND, height + 2 * SURROUND);
        let mut padded = Vec::with_capacity(wide as usize * high as usize);
        for y in 0..i64::from(high) {
            let row = source(y - pad, height, edges[1]) * width as usize;
            for x in 0..i64::from(wide) {
                padded.push(rgb[row + source(x - pad, width, edges[0])]);
            }
        }
        let big = self.upscale([wide, high], &padded)?;
        let (scale, skip) = (SCALE as usize, (SURROUND * SCALE) as usize);
        let (big_wide, out_wide) = (wide as usize * scale, width as usize * scale);
        let mut out = Vec::with_capacity(rgb.len() * scale * scale);
        for y in 0..height as usize * scale {
            let row = (y + skip) * big_wide + skip;
            out.extend_from_slice(&big[row..row + out_wide]);
        }
        Ok(out)
    }
}

#[cfg(test)]
#[path = "../tests/unit/upscale/tests.rs"]
mod tests;
