//! Frustum culling for particle engines: the culled bit (0x10) the engine and
//! emitter read on the next Run, from the engine's own sphere
//! ([`crate::particles::clip_out`]). With no main camera every bit stays.
//! Draw flags `& 0x49` skip the engine with its bit kept. An engine with a
//! specified camera (FSS node `+0x8C` bit 0, or a talk bust-up's) uses that view
//! for facing and sphere tests and skips the main camera's box and occlusion. FSS node `+0x1C` bit 0 → 0x2 is
//! the facing gate, tested before the sphere against the main camera's view,
//! on the engine's own matrix or with 0x4000 (node bit 15) the parent's.
//! Facing away keeps the bit; with 0x800 a facing engine fades itself first.
use super::*;
use crate::particles::{
    NO_ENGINE,
    clip_out::{UNTEXTURED_RADIUS, facing_view},
};
use lycoris_core::frustum::{FrustumPlanes, SphereFrustumClass};
use lycoris_formats::ssf::OBJECT_FACING_GATE;

impl World {
    /// Called from the clip-out phase with the main camera's frustum (`None`
    /// when this Run produced no camera frame).
    pub(super) fn cull_particle_engines(
        &mut self,
        assets: &mut dyn EventAssets,
        planes: Option<&FrustumPlanes>,
    ) -> std::io::Result<()> {
        let Some(planes) = planes else {
            return Ok(());
        };
        self.resolve_particle_texture_radii();
        let held = self.specified_camera_engines();
        let mut cameras = std::collections::BTreeMap::new();
        for &(_, slot) in &held {
            if let std::collections::btree_map::Entry::Vacant(entry) = cameras.entry(slot) {
                entry.insert(self.object_camera(assets, slot)?);
            }
        }
        // The planes' own camera.
        let view = self
            .camera_system
            .frame
            .as_ref()
            .map(|frame| facing_view(&frame.world));
        for (index, engine) in self.particles.engines.iter_mut().enumerate() {
            if engine.draw_flags & 0x49 != 0 {
                continue;
            }
            if engine.draw_flags & 0x400 != 0 {
                engine.clip_out.culled = false;
                continue;
            }
            let holder = held.iter().find(|(engine, _)| *engine == index);
            let (planes, view) = if let Some((_, slot)) = holder {
                let Some(camera) = cameras[slot].as_ref() else {
                    engine.clip_out.culled = true;
                    continue;
                };
                (&camera.planes, Some(&camera.view))
            } else {
                (planes, view.as_ref())
            };
            // A transient nonfinite matrix keeps the last answer.
            if engine.draw_flags & OBJECT_FACING_GATE != 0
                && let Some(view) = view
            {
                match engine
                    .clip_out
                    .facing(engine.draw_flags, &engine.matrix, view)
                {
                    Some(true) => {}
                    Some(false) => {
                        engine.clip_out.culled = true;
                        continue;
                    }
                    None => continue,
                }
            }
            let decision = if holder.is_some() {
                planes.classify_sphere(
                    engine.clip_out.world_centre(&engine.matrix),
                    engine.clip_out.radius,
                )
            } else {
                engine.clip_out.classify(&engine.matrix, planes)
            };
            if let Ok(class) = decision {
                engine.clip_out.culled = class == SphereFrustumClass::Outside;
            }
        }
        Ok(())
    }

    /// Engines that hold a specified camera.
    pub(super) fn specified_camera_engines(&self) -> Vec<(usize, Option<u8>)> {
        let mut held = Vec::new();
        for owner in &self.actor_particle_owners {
            let Some(pack) = owner.pack.as_ref() else {
                continue;
            };
            let camera = self
                .actors
                .get(owner.actor)
                .and_then(|actor| actor.specified_camera);
            for (node, &emitter) in pack.tree.iter().zip(&owner.emitters) {
                // A together emitter's engine never gets the camera.
                if node.parameters.together || !(camera.is_some() || node.specified_camera) {
                    continue;
                }
                if let Some(entry) = self.particles.emitters.get(emitter)
                    && entry.engine != NO_ENGINE
                {
                    held.push((entry.engine, camera));
                }
            }
        }
        held
    }

    /// Attaching a texture sets the engine's texture radius to |(w, h)| of the
    /// selected animation-header element (`+0x08`/`+0x0A`) for the renderers
    /// that take a texture (3, 4, 6). Read back once per tree from its
    /// package; an unresolved element (a database reference, no FISP, an
    /// overread id) keeps the default 1.0.
    fn resolve_particle_texture_radii(&mut self) {
        let pending = |particles: &crate::particles::ParticleWorld, emitters: &[usize]| {
            emitters.iter().any(|&emitter| {
                particles
                    .emitters
                    .get(emitter)
                    .and_then(|entry| particles.engines.get(entry.engine))
                    .is_some_and(|engine| engine.clip_out.texture_radius.is_none())
            })
        };
        let mut work: Vec<(std::sync::Arc<MapParticlePack>, Vec<usize>)> = Vec::new();
        let owners = self
            .map_particle_owner
            .iter()
            .chain(self.staged_particle_owners.iter().map(|(_, owner)| owner))
            .map(|owner| (&owner.pack, &owner.emitters))
            .chain(
                self.actor_particle_owners
                    .iter()
                    .filter_map(|owner| owner.pack.as_ref().map(|pack| (pack, &owner.emitters))),
            );
        for (pack, emitters) in owners {
            if pending(&self.particles, emitters.as_slice()) {
                work.push((std::sync::Arc::clone(pack), emitters.clone()));
            }
        }
        for (pack, emitters) in work {
            let radii = texture_radii(&pack);
            for (slot, (node, &emitter)) in pack.tree.iter().zip(&emitters).enumerate() {
                if node.parameters.together {
                    continue;
                }
                let radius = radii
                    .as_ref()
                    .and_then(|radii| radii.get(slot).copied().flatten());
                self.set_texture_radius(emitter, radius.unwrap_or(UNTEXTURED_RADIUS));
            }
            // Whatever stayed unread keeps the constructor value, so the
            // package is walked once.
            for &emitter in &emitters {
                self.set_texture_radius(emitter, UNTEXTURED_RADIUS);
            }
        }
    }

    /// Fills an unresolved texture radius of the emitter's engine.
    fn set_texture_radius(&mut self, emitter: usize, radius: f32) {
        let Some(engine) = self
            .particles
            .emitters
            .get(emitter)
            .map(|entry| entry.engine)
        else {
            return;
        };
        if let Some(engine) = self.particles.engines.get_mut(engine)
            && engine.clip_out.texture_radius.is_none()
        {
            engine.clip_out.texture_radius = Some(radius);
        }
    }
}

/// One radius per type-10 FSS node, in `pack.tree` order, or `None` when the
/// walk does not line up with the tree.
fn texture_radii(pack: &MapParticlePack) -> Option<Vec<Option<f32>>> {
    use lycoris_formats::{chain, fisp, ssf};
    const LIMIT: usize = 65_536;
    let package: &[u8] = &pack.package;
    let segments = chain::segments(package, LIMIT).ok()?;
    let limits = fisp::Limits::default();
    let mut radii = Vec::new();
    for segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let tree = ssf::parse(segment, LIMIT, LIMIT).ok()?;
        for node in tree.nodes.iter().filter(|node| node.node_type() == 10) {
            radii.push(element_radius(package, &segments, node, limits));
        }
    }
    (radii.len() == pack.tree.len()).then_some(radii)
}

fn element_radius(
    package: &[u8],
    segments: &[lycoris_formats::chain::Segment<'_>],
    node: &lycoris_formats::ssf::Node<'_>,
    limits: lycoris_formats::fisp::Limits,
) -> Option<f32> {
    use lycoris_formats::fisp;
    let segment = segments.get(node.referenced_segment(segments).ok()??)?;
    let texture = fisp::emitter_texture(package, segment).ok()??;
    let chain = fisp::emitter_chain(package, &texture, limits).ok()??;
    let parsed = fisp::parse(package, chain.fisp?, limits).ok()?;
    let fisp::Selection::Element(index) = parsed.select(texture.texture_id) else {
        return None;
    };
    parsed
        .elements
        .get(index)
        .map(fisp::Element::bounding_radius)
}
