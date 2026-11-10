//! The explicit "reduced effects" report.
//!
//! `gui-capture-research-audit.md` finding 2 records that the legacy GUI
//! silently dropped the shadow volume, silently changed texture filtering and
//! hid roughly thirty environment switches, surfacing a reduction only inside a
//! report dict or a small fallback label. The plan's M2 rule is the opposite:
//! *do not silently reduce effects or sample count*.
//!
//! So this module states, for the scene actually on screen, every effect the
//! current renderer does not produce. It is a plain data structure with a
//! machine-readable serialisation, and the shell shows its length as a header
//! badge and its contents in the diagnostics drawer. While the inspection
//! renderer lacks shadows, lighting, transparency ordering and full material
//! state, [`report`] cannot return an empty list for a displayed scene, and a
//! test holds that.
use std::fmt::Write as _;

/// One effect the renderer does not produce, with a stable code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReducedEffect {
    /// Stable identifier; callers and tests match on this, not on prose.
    pub code: &'static str,
    /// One line for the header badge tooltip and the drawer list.
    pub summary: String,
    /// What is missing and what evidence records it.
    pub detail: String,
}

/// Facts taken from the wgpu adapter and surface that were actually created.
/// Nothing here is a request or a default: `actual_backend` and
/// `obtained_samples` are queried after device creation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GraphicsFacts {
    pub requested_backend: String,
    pub actual_backend: String,
    pub adapter: String,
    /// Sample count the shell asked egui-wgpu and the offscreen pass for.
    pub requested_samples: u32,
    /// Largest sample count the created adapter reports for the surface format.
    pub obtained_samples: u32,
    pub surface_format: String,
    /// Offscreen inspection target, width by height.
    pub offscreen_size: [u32; 2],
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SceneKind {
    #[default]
    None,
    Model,
    Map,
}

/// Facts about the scene currently displayed, from the preparation that built
/// it. Absent scene means the viewing area shows no picture.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneFacts {
    pub kind: SceneKind,
    pub address: String,
    pub triangles: usize,
    pub decoded_textures: usize,
    pub unresolved_textures: usize,
    /// Caster geometry retained by assembly but not rendered as a volume.
    pub retained_shadow_triangles: usize,
    /// True once a static volume preparation has been submitted for this scene.
    pub volume_preview_submitted: bool,
    /// True once the scene reaches the GPU through `scene_pass`, which submits
    /// the paint list in engine bucket/depth order with per-record blend, ZMSK
    /// and cull state. False keeps the older unordered-inspection reduction.
    pub ordered_submission: bool,
    /// True when every texture slot named by a **submitted** record resolved to
    /// pixels. Headers no submitted record binds are not counted, because the
    /// console never samples them.
    pub all_texture_slots_bound: bool,
    /// Records that carry no state block of their own and therefore draw with
    /// whatever object was painted before. The archive cannot answer that.
    pub inherited_state_records: usize,
    /// Of those, the ones drawn with depth writes because `ZBUF_1.ZMSK` is
    /// unknown.
    pub unknown_zmsk_records: usize,
    /// Second rasterisations the paint list emitted.
    pub second_passes: usize,
    /// Submissions whose vertex colour came out of `LightState::shade_block` —
    /// lit through the Lambert kernel or unlit through the colour-rate one.
    pub shaded_records: usize,
    /// Submissions that kept their stored colour because no LIGHTSTATE could
    /// be assembled for them.
    pub unshaded_records: usize,
    /// Submissions with FPS `+0x4E` enabled and a shaded active draw selector.
    pub lit_records: usize,
    /// What supplied the light state, or `None` when nothing did.
    pub lighting_source: Option<String>,
    /// The manager ambient was named on the command line instead of decoded.
    pub ambient_substituted: bool,
    /// The manager ambient came out of the archive: `lycoris_render::ambient`
    /// decoded the lighting package's FSS opcode-4 record (or found none, which
    /// leaves the constructor's own quadword), and any slot-4 ambient channel
    /// over it was **sampled** at the requested day frame. False keeps
    /// `lighting.no-ambient-schedule`, which now means only one thing: a live
    /// ambient channel the sampler refused.
    pub ambient_engine_derived: bool,
    /// One line naming the ambient's provenance for the row text.
    pub ambient_note: String,

    pub script_hidden_nodes: usize,
    /// True when the scene has a background placement the shadow resolve can be
    /// inserted after. False is the legitimate empty result for a model shown
    /// alone: a z-pass volume over an empty depth buffer cancels its own
    /// entries and exits.
    pub shadow_receiver: bool,
    /// Volume/resolve batches actually submitted for the shown scene.
    pub shadow_volumes: usize,
    /// Retained casters whose light selection produced no surviving row.
    pub shadow_casters_unselected: usize,

    pub game_projection: bool,

    pub game_near_plane: bool,

    pub particle_engines: usize,
    /// Live elements those draws submitted, one quad each.
    pub particle_quads: usize,

    pub particle_partial_spheres: usize,
    /// Particle images that did not decode, one line each.
    pub particle_unresolved: Vec<String>,
}

fn effect(code: &'static str, summary: &str, detail: String) -> ReducedEffect {
    ReducedEffect {
        code,
        summary: summary.to_owned(),
        detail,
    }
}

fn automatic_backend_request(requested: &str) -> bool {
    requested == "Auto" || requested.starts_with("Auto (")
}

/// Every reduction that holds right now. Order is stable so the drawer does
/// not reshuffle between frames.
pub fn report(graphics: &GraphicsFacts, scene: Option<&SceneFacts>) -> Vec<ReducedEffect> {
    let mut entries = Vec::new();

    if !graphics.requested_backend.is_empty()
        && !automatic_backend_request(&graphics.requested_backend)
        && !graphics.actual_backend.is_empty()
        && !graphics
            .actual_backend
            .eq_ignore_ascii_case(&graphics.requested_backend)
    {
        entries.push(effect(
            "backend.fallback",
            "backend differs from the requested one",
            format!(
                "requested {}, created {} on {}. An explicitly requested backend must fail rather \
                 than substitute; report this before trusting any picture.",
                graphics.requested_backend, graphics.actual_backend, graphics.adapter
            ),
        ));
    }
    if graphics.obtained_samples != 0 && graphics.obtained_samples < graphics.requested_samples {
        entries.push(effect(
            "msaa.sample-count",
            "fewer MSAA samples than requested",
            format!(
                "requested {}x, adapter reports {}x for {}. The M2 exit names 1280x720 at 4x MSAA; \
                 a reduced sample count fails it.",
                graphics.requested_samples, graphics.obtained_samples, graphics.surface_format
            ),
        ));
    }

    let Some(scene) = scene else {
        entries.push(effect(
            "scene.none",
            "no scene is being rendered",
            "The viewing area shows no prepared scene, so no rendered-effect claim is made."
                .to_owned(),
        ));
        return entries;
    };

    if scene.retained_shadow_triangles != 0 && !scene.shadow_receiver {
        // `paint.rs::shadow_resolve_index` returns None with no receiver, and a
        // z-pass volume over an empty depth buffer cancels its own entries and
        // exits. That is an engine consequence, not a pass defect, so it is
        // reported as an empty result rather than as work left undone.
        entries.push(effect(
            "shadows.no-receiver",
            "shadow volumes have nothing to fall on",
            format!(
                "{} retained caster triangles are excluded from the RGB/depth pass, as make tag submits them with FBMSK = 0x00FFFFFF and ZMSK = 1. The scene has no background placement, so `PaintList::shadow_resolve_index` has no insertion point and no volume is prepared: a z-pass volume with nothing drawn before it cancels its own entries and exits. Draw this model over a map to obtain a receiver.",
                scene.retained_shadow_triangles
            ),
        ));
    } else if scene.retained_shadow_triangles != 0 && scene.shadow_volumes == 0 {
        entries.push(effect(
            "shadows.pending",
            "stencil shadow volumes are not rendered",
            format!(
                "{} retained caster triangles are excluded from the RGB/depth pass and no volume \
                 or resolve pass runs for this scene; {} retained casters selected no light{}.",
                scene.retained_shadow_triangles,
                scene.shadow_casters_unselected,
                if scene.volume_preview_submitted {
                    ", and a static-volume preview has been submitted for this scene"
                } else {
                    ""
                }
            ),
        ));
    }
    // The scene pass binds every slot a submitted record names, with the GS
    // address mode and the frozen nearest filter, and outputs real alpha; the
    // old first-slot row describes a path that no longer runs. What can still
    // be missing is a reference that resolves to nothing, which keeps its own
    // `materials.unresolved` row below.
    if !scene.ordered_submission {
        entries.push(effect(
            "materials.first-slot-rgb-only",
            "first texture slot RGB only, opaque output",
            format!(
                "{} decoded texture assets are sampled linear/repeat from slot one with opaque output. \
             GS alpha, alpha test, blending, clamp/filter state and second passes are not applied.",
                scene.decoded_textures
            ),
        ));
    }
    match &scene.lighting_source {
        // Nothing was shaded: the pass has no light state at all, which is the
        // wave-2 behaviour and the GUI's when a package carries no lights.
        None => entries.push(effect(
            "lighting.none",
            "no lighting",
            "No ambient multiply, no authored light state and no time-of-day term. Records whose FPS header opts into lighting draw with their vertex colour alone; `prepare light` and the light manager's direction/colour matrices are not applied."
                .to_owned(),
        )),
        Some(source) => {
            if scene.ambient_substituted {
                entries.push(effect(
                    "lighting.ambient-substituted",
                    "the ambient term was supplied by the operator",
                    format!(
                        "`gpLightManager+0x310` was set on the command line, so it is not the value the archive holds. `lycoris_render::ambient` decodes the FSS opcode-4 record `create tree` seeds the manager with and would have supplied it; `--ambient` overrides that decode. {} Light state: {source}.",
                        scene.ambient_note
                    ),
                ));
            }
            if scene.unshaded_records != 0 {
                entries.push(effect(
                    "lighting.partial",
                    "some records were not shaded",
                    format!(
                        "{} of {} submissions came out of `LightState::shade_block` against {}; \
                         the other {} kept their stored vertex colour and each one is named in \
                         the scene diagnostics — an object with no FSS node has no world position \
                         to assemble a LIGHTSTATE at, and a record whose FPS +0x4E and active q8.y select the \
                         Lambert path without a normal stream cannot take it.",
                        scene.shaded_records,
                        scene.shaded_records + scene.unshaded_records,
                        source,
                        scene.unshaded_records
                    ),
                ));
            }

            if !scene.ambient_engine_derived {
                entries.push(effect(
                    "lighting.no-ambient-schedule",
                    "the ambient this map holds at a day frame is not resolved",
                    format!(
                        "Light rows, rates, cones, attenuation and base colour come from {}. The ambient value is {} from map initialization; the animated ambient channel could not be sampled at the requested day frame. The ambient diagnostic records the reason. {} of {} submissions use Lambert shading; the rest use vertex-colour scaling.",
                        source,
                        scene.ambient_note,
                        scene.lit_records,
                        scene.shaded_records + scene.unshaded_records
                    ),
                ));
            }
            entries.push(effect(
                "lighting.manager-state-partial",
                "hemisphere shading and the cached light matrices are not modelled",
                format!(
                    "The ambient value is {}. Hemisphere shading, cached light matrices and additional-light matrices are not modelled. Caster light rows come from {source} through the ordinary lighting path.",
                    scene.ambient_note
                ),
            ));
        }
    }
    if !scene.ordered_submission {
        entries.push(effect(
            "transparency.unordered",
            "no transparency ordering",
            "Every record is drawn opaque with depth writes. Blend buckets, per-record blend/flag \
             selection and ordered submission are not implemented in this inspection path."
                .to_owned(),
        ));
    }
    if scene.ordered_submission {
        entries.push(effect(
            "colour.framebuffer-alpha-scale",
            "framebuffer alpha retains native bytes",
            "The named RGB blend equations use GS integer arithmetic, including ordered \
             per-sample destination reads for Alpha. Framebuffer alpha stores the complete \
             native byte independently of RGB's As/128 coefficient. Qualified polygon FBA \
             flags OR its most significant bit after blending, and captures retain all \
             eight bits. This is not a claim of general framebuffer-format or DATE parity."
                .to_owned(),
        ));
        // The alpha test is no reduction: every model and particle packet copies
        // the camera's TEST_1 (ATE=1, ATST=GREATER, AREF=0; ChangeParameter USA
        // 20E89C..20E938, particle PrepareForRendering USA 201E74..201ED0), so
        // one form for every submission is what the console draws. See
        // `scene_pass::AlphaTestPolicy`.
        if scene.game_projection && scene.game_near_plane {
            // Projection, near-plane stage and depth key are all the engine's:
            // there is no camera reduction left to declare.
        } else if scene.game_projection {
            entries.push(effect(
                "camera.near-plane-inspection",
                "game projection, inspection near-plane stage",
                "The picture is drawn with `view::GameCamera`: `make camera matrix`'s screen scales, the `+0x3DD` near rule, `clip matrix` and a restricted viewport for the 4:3/16:9 letterbox. `ScenePass::prepare` still runs the CPU near-plane policy at the inspection volume's own near_z with `screen_scales: None`, so `clip matrix`'s side bands reject nothing, and the within-bucket depth key is scored from an eye placed behind the fitted centre rather than from the camera position."
                    .to_owned(),
            ));
        } else {
            entries.push(effect(
                "camera.inspection-projection",
                "inspection camera, not a game camera",
                "An orthographic orbit fitted to the model's bounds. No RMAC/script camera, no perspective near/far, and therefore no `clip matrix` side bands: the CPU near-plane stage runs the EngineFrustum policy with no screen scales."
                    .to_owned(),
            ));
        }
    }
    if scene.particle_engines != 0 {
        entries.push(effect(
            "particles.state-unread",
            "particle depth writes follow the drawn blend, not the engine's two flags",
            format!(
                "{} particle engine(s) are drawn two-sided, depth-tested and alpha-tested as the console draws them: the sprite program makes no facing test, and TEST_1 is the camera's (ZTST=GEQUAL, ATE=1 GREATER 0). ZBUF_1.ZMSK is the one remaining difference. The console masks depth when the FISP element's four +0x0C bytes or the authored blend index are non-zero (particle renderer first chunk, VU 0x0F.y | VU 0x61.w); this pass masks it for every blended equation. The two differ only for the engines a `particles.zmsk-source-split` note names.",
                scene.particle_engines
            ),
        ));
        entries.push(effect(
            "particles.bucket-overrides-unevaluated",
            "two runtime IsTransparent inputs are held at their constructor values",
            format!(
                "{} particle engine(s) take their draw bucket from CParticleEngine::IsTransparent (USA 202260): the forced-transparent node flag, the filter renderer, the +0xAEE gate and the layer are evaluated. Engine +0x59D bit 4 (bucket 10) and +0x210 (default bucket 2) are runtime state this pass does not hold and reads as clear. A set flag would move an engine in the draw order, not change its quads.",
                scene.particle_engines
            ),
        ));
    }
    if scene.particle_partial_spheres != 0 {
        entries.push(effect(
            "particles.sort-sphere-partial",
            "particle sort spheres omit the renderer's width term",
            format!(
                "{} of {} particle engine(s) were prepared without the pool's width (SSFPARTICLE+0x20), the term CParticleEngine::Run adds to +0xAA4 before the radius (USA 2018D4..2018DC), so their sort radius is a lower bound. This can affect ordering among transparent objects without changing their quad geometry.",
                scene.particle_partial_spheres, scene.particle_engines
            ),
        ));
    }
    for line in &scene.particle_unresolved {
        entries.push(effect(
            "particles.unresolved-image",
            "a particle image did not decode",
            format!(
                "{line}. The engine's draw samples the neutral GS-identity image instead, which \
                 returns the element colour unchanged; it is named rather than substituted \
                 silently."
            ),
        ));
    }
    if scene.inherited_state_records != 0 {
        entries.push(effect(
            "state.inherited-across-objects",
            "some records inherit GS state the archive cannot answer",
            format!(
                "{} records carry no state block, so the console draws them with whatever object \
                 was painted before; {} of those are drawn with depth writes because ZBUF_1.ZMSK \
                 is equally unknown. The reference's defaults (textured, two-sided, ZMSK unset) \
                 are used and counted, not treated as readings.",
                scene.inherited_state_records, scene.unknown_zmsk_records
            ),
        ));
    }
    if scene.unresolved_textures != 0 {
        entries.push(effect(
            "materials.unresolved",
            "some texture references are unresolved",
            format!(
                "{} references (runtime filter targets and database names) have no decoded asset. \
                 Those records draw through the neutral GS-identity image (128 on every lane, so \
                 MODULATE returns the vertex colour unchanged) instead of substituted pixels, and \
                 the capture report names each reference by segment, slot, id and CSA.",
                scene.unresolved_textures
            ),
        ));
    }
    if scene.kind == SceneKind::Model {
        entries.push(effect(
            "animation.static",
            "static pose only",
            "The package is displayed in its assembled bind pose. Animation slots, sub-animation \
             clocks, morph weights, head-look and cloth are not driven. Texture flip-book/scroll \
             orders and the animated palette-morph parameter are equally undriven: a morphed CLUT \
             is decoded at its load-time value, which is the CLUT at attach and not at a frame."
                .to_owned(),
        ));
    }
    if scene.kind == SceneKind::Map {
        entries.push(effect(
            "map.static-preview-only",
            "map scene is a static integration preview",
            format!(
                "The scene uses the supplied world-clock day frame and map-animation frame; neither advances automatically. Map scripts are inspected in file order without interpreter state, so conditional visibility calls may be applied unconditionally. Camera-facing gates are applied, but runtime bounding-sphere and camera-radius culling are unavailable. {}",
                if scene.script_hidden_nodes == 0 {
                    "The slot-2 entry script's visibility is the caller's stated policy and this \
                     scene applied no hide: either `ScriptVisibility::Ignore`, the configuration \
                     `render_baseline.json` was frozen under, or a map whose entry script hides \
                     nothing."
                        .to_owned()
                } else {
                    format!(
                        "The slot-2 entry script's `set bg visibility` hides are applied: {} node(s) resolved by `map_scene::prepare` are carried in `ScenePackage::hidden_nodes` and skipped at submission, which is where the engine's own take effect — `setting map` starts that script and `change map process` will not leave its phase until no type-3 script runs. What is still not evaluated is the script itself: `map_scene` takes the union of every mode-1 0x47 call in file order and skips mode-2 calls, which need interpreter state.",
                        scene.script_hidden_nodes
                    )
                }
            ),
        ));
        entries.push(effect(
            "map.zone-zero-only",
            "one BGDATINFO load slot drawn, record 0",
            concat!(
                "`background` holds four `BGDATINFO` load slots and `back ground process` walks them ",
                "only to advance their load state machine; every drawing step is ",
                "gated on record 0 alone, so drawing one is the engine's behaviour. ",
                "What is unmodelled is a composed multi-archive frame, which no shipped path ",
                "builds. The spatial zone is the separate Zone-node rule of change bg zone ",
                ", armed only by character control by joy pad and ",
                "implemented by map_scene::zone_selection."
            )
            .to_owned(),
        ));
        entries.push(effect(
            "map.placement-model-index",
            "every placement shares one paint-order model index",
            "`map_scene.md` step 2 makes each `FSS\\0` segment of the slot-3 chain a placement \
             whose chain ordinal is its `model_index`, the paint-order tie-break. `ScenePackage` \
             carries one index per package and the chain is one package, so the GPU order breaks \
             ties between placements on node/record order instead. Each placement's own ordinal \
             is reported in the inspector."
                .to_owned(),
        ));
    }
    entries
}

/// JSON for tools and reports. Written by hand so the app manifest gains no
/// dependency; every string is escaped.
pub fn to_json(graphics: &GraphicsFacts, scene: Option<&SceneFacts>) -> String {
    let entries = report(graphics, scene);
    let mut out = String::new();
    out.push_str("{\"schema\":\"lycoris.reduced-effects.1\",\"graphics\":{");
    let _ = write!(
        out,
        "\"requested_backend\":{},\"actual_backend\":{},\"adapter\":{},\
         \"requested_samples\":{},\"obtained_samples\":{},\"surface_format\":{},\
         \"offscreen_size\":[{},{}]",
        quote(&graphics.requested_backend),
        quote(&graphics.actual_backend),
        quote(&graphics.adapter),
        graphics.requested_samples,
        graphics.obtained_samples,
        quote(&graphics.surface_format),
        graphics.offscreen_size[0],
        graphics.offscreen_size[1],
    );
    out.push_str("},\"scene\":");
    match scene {
        None => out.push_str("null"),
        Some(scene) => {
            let _ = write!(
                out,
                "{{\"kind\":{},\"address\":{},\"triangles\":{},\"decoded_textures\":{},\
                 \"unresolved_textures\":{},\"retained_shadow_triangles\":{},\
                 \"volume_preview_submitted\":{},\"ordered_submission\":{},\
                 \"all_texture_slots_bound\":{},\"inherited_state_records\":{},\
                 \"unknown_zmsk_records\":{},\"second_passes\":{},\
                 \"shaded_records\":{},\"unshaded_records\":{},\"lit_records\":{},\
                 \"lighting_source\":{},\"ambient_substituted\":{},\
                 \"ambient_engine_derived\":{},\"ambient_note\":{},\"shadow_receiver\":{},\
                 \"shadow_volumes\":{},\"shadow_casters_unselected\":{}}}",
                quote(match scene.kind {
                    SceneKind::None => "none",
                    SceneKind::Model => "model",
                    SceneKind::Map => "map",
                }),
                quote(&scene.address),
                scene.triangles,
                scene.decoded_textures,
                scene.unresolved_textures,
                scene.retained_shadow_triangles,
                scene.volume_preview_submitted,
                scene.ordered_submission,
                scene.all_texture_slots_bound,
                scene.inherited_state_records,
                scene.unknown_zmsk_records,
                scene.second_passes,
                scene.shaded_records,
                scene.unshaded_records,
                scene.lit_records,
                scene
                    .lighting_source
                    .as_deref()
                    .map_or_else(|| "null".to_owned(), quote),
                scene.ambient_substituted,
                scene.ambient_engine_derived,
                quote(&scene.ambient_note),
                scene.shadow_receiver,
                scene.shadow_volumes,
                scene.shadow_casters_unselected,
            );
        }
    }
    let _ = write!(
        out,
        ",\"reduced_effect_count\":{},\"reduced_effects\":[",
        entries.len()
    );
    for (index, entry) in entries.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"code\":{},\"summary\":{},\"detail\":{}}}",
            quote(entry.code),
            quote(&entry.summary),
            quote(&entry.detail)
        );
    }
    out.push_str("]}");
    out
}

fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
#[path = "../tests/unit/effects_report/tests.rs"]
mod tests;
