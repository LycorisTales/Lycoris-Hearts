//! CTailEffectObject::MakeSpf3144E0: retained four-vertex world-space strips.
//! These use the scene's native paint/clip/material pipeline. They do not use
//! a particle's camera-facing expansion or substitute the anchor centre.
use super::*;
use lycoris_engine::tail_effects::{TailDraw, TailTexture};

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
        let alpha = blend::TRANSPARENT_ALPHA_TABLE
            .get(usize::from(draw.transparent_mode))
            .copied()
            .ok_or_else(|| other("native tail transparency table index is out of bounds"))?;
        let blend = BlendMode::classify_checked(blend::GsAlpha::from_raw(alpha))?;
        let textured = draw.texture.is_some();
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
            bucket: bucket::assign(bucket::BucketInputs {
                forced_transparent: draw.forced_transparent,
                extend_transparent: bucket::extend_transparent_for(draw.alpha)?,
                // ClosePacket1BF35C writes header+04=0x60 with bool1, and
                // header+3C/+54 stay zero (1BF388 / 1BF3C4).
                header: Some(fps::TransparencyHeader {
                    field_04: 0x60,
                    kind_3c: 0,
                    flags_54: 0,
                }),
                ..Default::default()
            })?,
            blend,
            texture: None,
            triangles: u32::try_from(draw.vertices.len() / 2).map_err(other)?,
            inherits_state: false,
            textured,
            // MakeSpf314804 writes DSH_ATTRIBUTES+5=1. SetAttribute1BE9AC
            // publishes it to the native two-sided lane of every strip.
            two_sided: true,
            // SetAttribute1BEA34..44 masks depth writes exactly for mode!=0.
            zmsk: Some(draw.transparent_mode != 0),
            lit: false,
            second_pass: false,
            sphere_map: false,
            shadow: false,
            screen_locked: false,
            colour_sum: 0.0,
            sphere: Some(lycoris_render::paint::BoundingSphere {
                center: [draw.sphere[0], draw.sphere[1], draw.sphere[2]],
                radius: draw.sphere[3],
            }),
            forced_sort_depth: None,
        };
        let key = PipelineKey::from_item(&paint, options.backface);
        let flags = resolved_vertex_flags(key.shader_flags(options.alpha_test), draw.fog);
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
        for vertex in &draw.vertices {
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
            build.tail_vertex_bytes.extend_from_slice(&word);
        }
        build.quads += draw.vertices.len() / 4;
        build.items.push(SceneItem {
            // Generated trail geometry has its own effect admission, rather
            // than a map FSS node for the retained visibility mask.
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
    }
    Ok(())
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
        .ok_or_else(|| other("tail material range exceeds the retained scene"))?;
    for (item, texture) in build.items[start..].iter_mut().zip(&build.tail_textures) {
        item.material = match texture {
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
