//! ViewFrustumCulling (USA 1F3DA0) for particle engines: the +0x6C bit 0x10
//! CParticleEngine::Run (201068) and CParticleEmitter::Run (1FF1D8) read on
//! the next Run. The sphere is the engine's own (GetBoundingSphere 2021D0,
//! [`crate::particles::clip_out`]), refreshed by its last processed step.
//!
//! - No main camera (CObjectManager+0x4080 → +0x94 null, 1F3DF8): the walk
//!   never starts and every bit stays.
//! - `+0x6C & 0x49` (no-render 1, named visibility 0x40) skips the engine
//!   with its bit kept (1F409C). Particle engines never carry 0x400:
//!   CreateTree stores their +0x6C outright (23C250..23C2C4).
//! - An engine with a +0x80 camera holder is tested against that holder's
//!   camera (1F4170..1F42F4). SetSpecifiedCamera (311C40) gives one to the
//!   non-together emitters' engines of a character's tree whose FSS node
//!   +0x8C bit 0 is set (AttachData 281EB4, gpSubCameraManager) and to every
//!   one of a talk bustup's (2F011C, forced). The engine does not publish
//!   those cameras; such an engine counts as in view, as the character
//!   clip-out does for a specified-camera character.
//! - CreateTree stores the engine's +0x6C from its FSS node's +0x1C
//!   (23C250..23C2C4): bit 0 → 0x2, the facing gate (1F4350..1F4504), which
//!   runs before the sphere against the main camera's view. It tests the
//!   engine's own matrix, or with 0x4000 (node bit 15) the +0x208 parent's,
//!   linked for a following engine (23C324..23C350). Facing away keeps the
//!   bit; with 0x800 a facing engine takes SetAutoTransparent first.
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
    pub(super) fn cull_particle_engines(&mut self, planes: Option<&FrustumPlanes>) {
        let Some(planes) = planes else {
            return;
        };
        self.resolve_particle_texture_radii();
        let held = self.specified_camera_engines();
        // The planes' own camera, as vf20..vf23 hold it (1F3F70..1F3F98).
        let view = self
            .camera_system
            .frame
            .as_ref()
            .map(|frame| facing_view(&frame.world));
        for (index, engine) in self.particles.engines.iter_mut().enumerate() {
            if engine.draw_flags & 0x49 != 0 {
                continue;
            }
            if held.contains(&index) {
                engine.clip_out.culled = false;
                continue;
            }
            // A transient nonfinite matrix keeps the last answer.
            if engine.draw_flags & OBJECT_FACING_GATE != 0
                && let Some(view) = view.as_ref()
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
            if let Ok(class) = engine.clip_out.classify(&engine.matrix, planes) {
                engine.clip_out.culled = class == SphereFrustumClass::Outside;
            }
        }
    }

    /// Engines whose +0x80 holds a specified camera manager.
    pub(super) fn specified_camera_engines(&self) -> Vec<usize> {
        let mut held = Vec::new();
        for owner in &self.actor_particle_owners {
            let Some(pack) = owner.pack.as_ref() else {
                continue;
            };
            let forced = self
                .actors
                .get(owner.actor)
                .is_some_and(|actor| actor.specified_camera.is_some());
            for (node, &emitter) in pack.tree.iter().zip(&owner.emitters) {
                // 311CA8: a together emitter's +0x3E4 is never written.
                if node.parameters.together || !(forced || node.specified_camera) {
                    continue;
                }
                if let Some(entry) = self.particles.emitters.get(emitter)
                    && entry.engine != NO_ENGINE
                {
                    held.push(entry.engine);
                }
            }
        }
        held
    }

    /// AttachTexture (2024A0, 202620..2026A0) sets +0xAA0 to |(w, h)| of the
    /// selected ANIMHEADER_PSIF element (+0x08/+0x0A) for the renderers
    /// CreateParticles attaches a texture to (3, 4, 6; 2347B0..2348A8).
    /// Read back once per tree from its package; an unresolved element (a
    /// database reference, no FISP, an overread id) keeps the constructor's
    /// 1.0.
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

    /// Fills an unresolved +0xAA0 of the emitter's engine.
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
