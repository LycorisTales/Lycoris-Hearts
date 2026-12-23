//! Tail effect strips: kept four-vertex world-space strips. These use the
//! scene's ordinary paint/clip/material pipeline. They do not use a particle's
//! camera-facing expansion or substitute the anchor centre.
use super::*;
use lycoris_engine::tail_effects::{TailDraw, TailTexture};

/// The frame a tail strip samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TailFrame {
    None,
    /// The frame on display.
    Displayed,
    /// The frame being drawn, as it stands before bucket 8.
    Drawing,
}

pub(crate) fn model_index(serial: u64) -> io::Result<u32> {
    let serial = u32::try_from(serial).map_err(other)?;
    0x8000_0000u32
        .checked_add(serial)
        .ok_or_else(|| other("tail object registration exceeds the renderer index domain"))
}

pub(super) fn registration_order(paint: &[DrawItem]) -> impl Iterator<Item = (u32, u64)> + '_ {
    paint.iter().filter_map(|item| {
        (item.model_index >= 0x8000_0000)
            .then(|| (item.model_index, u64::from(item.model_index - 0x8000_0000)))
    })
}

pub(super) fn append_content(
    draws: &[TailDraw],
    options: SceneOptions,
    build: &mut ParticleBuild,
) -> io::Result<()> {
    for draw in draws {
        if draw.vertices.is_empty() {
            continue;
        }
        if draw.vertices.len() % 4 != 0 {
            return Err(other(
                "native tail strip has an incomplete four-vertex record",
            ));
        }
        if !draw.alpha.is_finite() || draw.sphere.iter().any(|value| !value.is_finite()) {
            return Err(other(
                "native tail renderer has a nonfinite colour or sphere",
            ));
        }
        let alpha = blend::TAIL_ALPHA_TABLE
            .get(usize::from(draw.transparent_mode))
            .copied()
            .ok_or_else(|| other("native tail transparency table index is out of bounds"))?;
        let blend = BlendMode::classify_checked(blend::GsAlpha::from_raw(alpha))?;
        let screen = !draw.samples.is_empty();
        let frame = match (screen, draw.drawing_frame) {
            (false, _) => TailFrame::None,
            (true, false) => TailFrame::Displayed,
            (true, true) => TailFrame::Drawing,
        };
        if screen && draw.samples.len() != draw.vertices.len() {
            return Err(other(
                "native tail strip has a sample point count unlike its vertex count",
            ));
        }
        let textured = draw.texture.is_some() || screen;
        let paint = DrawItem {
            name: Some(format!(
                "Tail {}/{}:{}",
                draw.owner.index, draw.id, draw.serial
            )),
            model_index: model_index(draw.serial)?,
            node_index: 0,
            record_index: 0,
            render_pass: 0,
            clone_passes: 0,
            // A strip over the frame being drawn paints after the bucket-8
            // copy it samples.
            bucket: if frame == TailFrame::Drawing {
                bucket::SPECIAL_TEXTURE
            } else {
                bucket::assign(bucket::BucketInputs {
                    forced_transparent: draw.forced_transparent,
                    extend_transparent: bucket::extend_transparent_for(draw.alpha)?,
                    // The packet header's +04 is 0x60 with bool1, and its
                    // +3C/+54 stay zero.
                    header: Some(fps::TransparencyHeader {
                        field_04: 0x60,
                        kind_3c: 0,
                        flags_54: 0,
                    }),
                    ..Default::default()
                })?
            },
            blend,
            texture: None,
            triangles: u32::try_from(draw.vertices.len() / 2).map_err(other)?,
            inherits_state: false,
            textured,
            // Strips set DSH_ATTRIBUTES byte 5 to 1, which marks every
            // strip two-sided.
            two_sided: true,
            // Depth writes are masked exactly for mode != 0, unless the
            // strip asks for them.
            zmsk: Some(draw.transparent_mode != 0 && !draw.depth_write),
            lit: false,
            scissoring: false,
            second_pass: false,
            uv_source: UvSource::Stored,
            shadow: false,
            screen_locked: false,
            colour_sum: 0.0,
            sphere: Some(lycoris_render::paint::BoundingSphere {
                center: [draw.sphere[0], draw.sphere[1], draw.sphere[2]],
                radius: draw.sphere[3],
            }),
            forced_sort_depth: None,
            transparent_tail: false,
        };
        let mut key = PipelineKey::from_item(&paint, options.backface);
        key.depth_always = draw.depth_always;
        key.alpha_masked = draw.alpha_masked;
        // Effects overlap heavily; the exact Alpha equation would take a pass
        // per overlap, so a masked effect blends in hardware.
        key.hardware_alpha = draw.alpha_masked && key.blend == BlendMode::Alpha;
        let mut flags = resolved_vertex_flags(key.shader_flags(options.alpha_test), draw.fog);
        if screen {
            // The alpha test never passes and fails to the frame alone, so
            // no fragment is dropped.
            flags = flags & !FLAG_ALPHA_TEST | FLAG_DISPLAYED_FRAME;
        }
        if frame == TailFrame::Drawing {
            flags |= FLAG_DRAWING_FRAME;
        }
        let vertex_base = build.positions.len();
        let mut triangles = Vec::new();
        triangles
            .try_reserve_exact(draw.vertices.len() / 2)
            .map_err(other)?;
        for index in (0..draw.vertices.len()).step_by(4) {
            let base = u32::try_from(vertex_base + index).map_err(other)?;
            triangles.push([base, base + 1, base + 2]);
            triangles.push([base + 1, base + 2, base + 3]);
        }
        build
            .positions
            .try_reserve(draw.vertices.len())
            .map_err(other)?;
        build
            .tail_vertex_bytes
            .try_reserve(draw.vertices.len() * VERTEX_STRIDE as usize)
            .map_err(other)?;
        for (index, vertex) in draw.vertices.iter().enumerate() {
            if vertex
                .position
                .iter()
                .chain(&vertex.uv)
                .any(|value| !value.is_finite())
            {
                return Err(other("native tail vertex has nonfinite position or UV"));
            }
            build.positions.push(vertex.position);
            let mut word = [0u8; VERTEX_STRIDE as usize];
            for (slot, value) in word
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(vertex.position.iter().chain(&vertex.uv))
            {
                *slot = value.to_le_bytes();
            }
            word[20..24].copy_from_slice(&vertex.rgba);
            word[23] = (f32::from(vertex.rgba[3]) * draw.alpha).clamp(0.0, 255.0) as u8;
            word[24..28].copy_from_slice(&flags.to_le_bytes());
            if let Some(sample) = draw.samples.get(index) {
                for (lane, value) in sample.iter().enumerate() {
                    word[28 + lane * 4..32 + lane * 4].copy_from_slice(&value.to_le_bytes());
                }
            }
            build.tail_vertex_bytes.extend_from_slice(&word);
        }
        build.quads += draw.vertices.len() / 4;
        build.items.push(SceneItem {
            // Generated trail geometry has its own effect registration, rather
            // than a map FSS node for the kept visibility mask.
            node: None,
            key,
            material: 0,
            tex1_1: Ok(None),
            sphere_map: false,
            multipass_target: None,
            shadow: false,
            vertex_base,
            vertex_count: draw.vertices.len(),
            triangles,
            bustup: None,
        });
        build.paint.push(paint);
        build.tail_textures.push(draw.texture.clone());
        build.tail_screens.push(frame);
    }
    Ok(())
}

/// Every pipeline an effect strip (one that keeps the frame's alpha) can ask
/// for: each tail blend slot, depth writes and depth test on or off, with
/// and without a texture, fogged or not. Built through [`append_content`]
/// so the keys are the ones the strips get.
pub(super) fn effect_strip_keys(options: SceneOptions) -> Vec<PipelineKey> {
    let texture = Arc::new(TailTexture {
        bytes: vec![0; 4].into(),
        content_digest: String::new(),
        fis_offset: 0,
        csa: 0,
        width: 1,
        height: 1,
        raw_rgba: true,
        clamp: false,
    });
    let corner = lycoris_engine::tail_effects::TailVertex {
        position: [0.0; 3],
        uv: [0.0; 2],
        rgba: [0x80; 4],
    };
    let mut keys: Vec<PipelineKey> = Vec::new();
    for mode in 1..blend::TAIL_ALPHA_TABLE.len() {
        for bits in 0..16u8 {
            let draw = TailDraw {
                owner: lycoris_engine::actors::ActorId {
                    index: 0,
                    generation: 0,
                },
                serial: 0,
                id: 0,
                vertices: vec![corner; 4],
                texture: (bits & 1 != 0).then(|| Arc::clone(&texture)),
                transparent_mode: mode as u8,
                fog: bits & 2 != 0,
                forced_transparent: false,
                alpha: 1.0,
                sphere: [0.0, 0.0, 0.0, 1.0],
                depth_always: bits & 4 != 0,
                depth_write: bits & 8 != 0,
                alpha_masked: true,
                samples: Vec::new(),
                drawing_frame: false,
            };
            let mut build = ParticleBuild::default();
            // A slot the renderer cannot blend is refused when drawn too.
            if append_content(&[draw], options, &mut build).is_err() {
                continue;
            }
            for item in &build.items {
                if !keys.contains(&item.key) {
                    keys.push(item.key);
                }
            }
        }
    }
    keys
}

pub(super) fn resolve_materials(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    library: &mut MaterialLibrary,
    build: &mut ParticleBuild,
) -> io::Result<()> {
    let start = build
        .items
        .len()
        .checked_sub(build.tail_textures.len())
        .ok_or_else(|| other("tail material range exceeds scene"))?;
    for ((item, texture), &screen) in build.items[start..]
        .iter_mut()
        .zip(&build.tail_textures)
        .zip(&build.tail_screens)
    {
        item.material = match texture {
            None if screen == TailFrame::Displayed => library.displayed_frame_material()?,
            None if screen == TailFrame::Drawing => library.drawing_frame_material()?,
            Some(texture) if texture.raw_rgba => {
                library.resolve_tail_rgba(device, queue, texture)?
            }
            Some(texture) => library.resolve_tail(
                device,
                queue,
                materials::ParticleImageRequest {
                    source: &texture.bytes,
                    digest: &texture.content_digest,
                    fis_offset: texture.fis_offset,
                    csa: u8::try_from(texture.csa).map_err(other)?,
                    address: materials::AddressMode::Repeat,
                },
            )?,
            None => 0,
        };
    }
    Ok(())
}

pub(super) fn material_digests(
    textures: &[Option<Arc<TailTexture>>],
) -> impl Iterator<Item = String> + '_ {
    textures.iter().filter_map(|texture| {
        texture
            .as_ref()
            .map(|texture| texture.content_digest.clone())
    })
}

#[cfg(test)]
#[path = "../tests/unit/scene_tail_tests.rs"]
mod tests;
