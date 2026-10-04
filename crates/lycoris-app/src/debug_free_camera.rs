//! step2_99's procedural CDebugFreeCameraTarget, adapted to the ordinary model
//! pipeline. The FSS root is only a transform adapter; the native object has
//! one direct-SPF packet containing eight independent three-vertex strips.
use crate::{
    debug_menu::DebugFont,
    materials::LightBindings,
    scene_pass::{LivePlacement, ScenePackage},
};
use lycoris_assets::transform::{self, NodeMatrices};
use lycoris_engine::debug_actions::{DebugFreeCameraFrame, HUD_COLOR, HUD_POSITION, HUD_SHADOW};
use lycoris_formats::palette_morph;
use lycoris_render::{
    overlay::{OverlayImage, OverlayItem},
    pose::ScenePose,
};
use std::sync::OnceLock;

pub(crate) const MODEL_INDEX: u32 = 0xffff_ff00;
const HUD_FIRST_SEQUENCE: u32 = 32768;

// TargetInitialize 0x4588C0: vertices at 0x4727A0, face colours at 0x4728C0.
const FACES: [[[i16; 3]; 3]; 8] = [
    [[0, -20, 0], [16, 0, -16], [16, 0, 16]],
    [[0, -20, 0], [16, 0, 16], [-16, 0, 16]],
    [[0, -20, 0], [-16, 0, 16], [-16, 0, -16]],
    [[0, -20, 0], [-16, 0, -16], [16, 0, -16]],
    [[0, 20, 0], [16, 0, 16], [16, 0, -16]],
    [[0, 20, 0], [-16, 0, 16], [16, 0, 16]],
    [[0, 20, 0], [-16, 0, -16], [-16, 0, 16]],
    [[0, 20, 0], [16, 0, -16], [-16, 0, -16]],
];
const FACE_COLOURS: [u32; 8] = [
    0x8020_20ff,
    0x80ff_2020,
    0x8000_ffff,
    0x8020_ff20,
    0x8000_0080,
    0x8080_0000,
    0x8000_8080,
    0x8000_8000,
];

const NODE_BYTES: usize = 0xa0;
const TREE_BYTES: usize = 0x190;
const RECORD_BYTES: usize = 0x200;
const FPS_BYTES: usize = 0x70 + FACES.len() * RECORD_BYTES;
const POSITION_PACKET: usize = 0x140;
const NORMAL_PACKET: usize = 0x160;
const UV_PACKET: usize = 0x180;
const COLOUR_PACKET: usize = 0x1a0;
const STRIP_PACKET: usize = 0x1c0;
const PRIM: u16 = 0x244;

fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

/// A checked-by-decoder structural adapter, generated once without game assets.
/// The eight FPS records preserve the eight native strips' independent face
/// colours, winding and identical draw state.
fn build_bytes() -> Vec<u8> {
    let mut bytes = vec![0; TREE_BYTES + FPS_BYTES];
    bytes[..4].copy_from_slice(b"FSS\0");
    put_u32(&mut bytes, 4, (TREE_BYTES - 16) as u32);
    put_u32(&mut bytes, 12, TREE_BYTES as u32);
    put_u32(&mut bytes, 16, 2);
    put_u32(&mut bytes, 20, 1); // named nodes
    put_u32(&mut bytes, 24, 2);
    put_u32(&mut bytes, 28, 3);

    let root = 32;
    put_u16(&mut bytes, root, NODE_BYTES as u16);
    put_u16(&mut bytes, root + 2, 0x90);
    put_u32(&mut bytes, root + 4, u32::MAX);
    bytes[root + 14] = 3; // caller-supplied runtime matrix
    bytes[root + 0x90..root + 0x94].copy_from_slice(b"Root");

    let node = root + NODE_BYTES;
    put_u16(&mut bytes, node, NODE_BYTES as u16);
    put_u16(&mut bytes, node + 2, 0x90);
    put_u32(&mut bytes, node + 4, 0);
    put_u32(&mut bytes, node + 8, TREE_BYTES as u32);
    bytes[node + 15] = 1;
    // RendererCtor 0x22D260 sets the direct target's light mask to zero:
    // the scene's base lighting/rate remains, additional mask lights do not.
    // This is an adapter for the native direct-SPF PRIM.FGE=0, rather than an
    // original FSS field (the native target has no FSS tree).
    put_u32(
        &mut bytes,
        node + 0x1c,
        lycoris_formats::ssf::SUPPRESS_TREE_FOG,
    );
    // The adapter must preserve the supplied raw quaternion rather than
    // normalize its columns through the authored scale-inheritance branch.
    put_u16(&mut bytes, node + 0x14, transform::INHERIT_SCALE_FLAGS);
    put_u32(&mut bytes, node + 0x20, 1.0f32.to_bits());
    for offset in [0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
        put_u32(&mut bytes, node + offset, 1.0f32.to_bits());
    }
    bytes[node + 0x90..node + 0x9b].copy_from_slice(b"DebugTarget");

    // Native PRIM.FGE is clear. An explicit fog-disabled adapter record keeps
    // a scene's ordinary fog from being added to this direct-SPF submission.
    put_u32(&mut bytes, node + NODE_BYTES, 4);
    put_u32(&mut bytes, node + NODE_BYTES + 36, 1);

    let mesh = &mut bytes[TREE_BYTES..];
    mesh[..4].copy_from_slice(b"FPS\0");
    put_u32(mesh, 4, (FPS_BYTES - 16) as u32);
    put_u32(mesh, 0x28, 10000.0f32.to_bits());
    put_u32(mesh, 0x44, FACES.len() as u32);
    mesh[0x4e] = 1;
    for (index, face) in FACES.iter().enumerate() {
        let record = 0x70 + index * RECORD_BYTES;
        put_u16(mesh, record + 4, RECORD_BYTES as u16);
        put_u16(mesh, record + 0x14, 1);
        for (slot, packet) in [
            POSITION_PACKET,
            NORMAL_PACKET,
            UV_PACKET,
            COLOUR_PACKET,
            STRIP_PACKET,
        ]
        .into_iter()
        .enumerate()
        {
            put_u16(mesh, record + 0x18 + slot * 2, (packet + 4) as u16);
        }
        // Keep the fixed draw words inside an UNPACK payload: GIFtag/ALPHA
        // words are VU data, and must never be scanned as VIF commands.
        put_u32(mesh, record + 0x40, 0x6c0e_0000);
        // SetStandardAttributes' ALPHA selector 0, light mode 1, cull 0.
        // PRIM 0x244: flat, untextured strip, ABE on, CTXT2; ALPHA 0 is Cs.
        put_u32(mesh, record + 0x64, 1);
        put_u64(mesh, record + 0xa0, (1u64 << 46) | (u64::from(PRIM) << 47));
        // ZMSK and two-sided remain zero: depth-writing backface culling.
        put_u32(mesh, record + POSITION_PACKET, 0x6903_0000);
        put_u32(mesh, record + NORMAL_PACKET, 0x6903_0000);
        put_u32(mesh, record + UV_PACKET, 0x6503_0000);
        put_u32(mesh, record + COLOUR_PACKET, 0x6e03_4000);
        put_u32(mesh, record + STRIP_PACKET, 0x6001_4000);
        put_u32(mesh, record + STRIP_PACKET + 4, 3);
        for (vertex, position) in face.iter().enumerate() {
            for (axis, coordinate) in position.iter().enumerate() {
                put_u16(
                    mesh,
                    record + POSITION_PACKET + 4 + vertex * 6 + axis * 2,
                    (*coordinate * 16) as u16,
                );
            }
            put_u16(
                mesh,
                record + NORMAL_PACKET + 4 + vertex * 6 + 4,
                (-4096i16) as u16,
            );
            put_u32(
                mesh,
                record + COLOUR_PACKET + 4 + vertex * 4,
                FACE_COLOURS[index],
            );
        }
    }
    bytes
}

pub(crate) fn marker(
    frame: &DebugFreeCameraFrame,
) -> (ScenePackage<'static>, Option<LivePlacement<'static>>) {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    static POSE: OnceLock<ScenePose> = OnceLock::new();
    let world =
        transform::quaternion_translation_rows(frame.marker_quaternion, frame.marker_position);
    let colour_rate = [1.0, 1.0, 1.0, frame.marker_alpha];
    (
        ScenePackage {
            model_camera_binding: None,
            renderer_constructor_flags_59d: None,
            filter_capture_mode: None,
            prepared_materials: None,
            label: "Debug free-camera target".into(),
            bytes: BYTES.get_or_init(build_bytes),
            position: frame.marker_position,
            model_index: MODEL_INDEX,
            receiver: false,
            focus: false,
            hidden_nodes: &[],
            palette_morph: palette_morph::LiveParameters::default(),
            node_palette_morphs: &[],
            texture_modifiers: &[],
            static_texture_comparison: false,
            colour_rate,
            bustup: None,
        },
        Some(LivePlacement {
            root: NodeMatrices { base: world, world },
            pose: POSE.get_or_init(ScenePose::stored),
            page: 0,
            colour_page: 0,
            node_colour_rates: &[],
            shadow_colour_rate: colour_rate,
        }),
    )
}

pub(crate) fn compose_hud(
    font: &DebugFont,
    frame: &DebugFreeCameraFrame,
) -> (Vec<OverlayItem>, Vec<OverlayImage>) {
    let mut out = Vec::new();
    if let Some(hud) = frame.hud {
        font.ascii_shadow(
            &mut out,
            HUD_POSITION[0],
            HUD_POSITION[1],
            &hud.lines().join("\n"),
            HUD_COLOR,
            Some(HUD_SHADOW),
        );
    }
    for (index, item) in out.iter_mut().enumerate() {
        item.sequence = HUD_FIRST_SEQUENCE + index as u32;
    }
    let images = if out.is_empty() {
        Vec::new()
    } else {
        vec![font.image().clone()]
    };
    (out, images)
}

/// Native gpLightManager exists even before a map publishes any light rows.
/// Preserve that constructor state for this direct target alone; an ordinary
/// package with no supplied light state retains the scene pipeline's behavior.
pub(crate) fn lighting(
    model_index: u32,
    supplied: Option<&LightBindings>,
) -> Option<&LightBindings> {
    static CONSTRUCTED: OnceLock<LightBindings> = OnceLock::new();
    supplied.or_else(|| {
        (model_index == MODEL_INDEX).then(|| {
            CONSTRUCTED
                .get_or_init(|| LightBindings::empty("Debug free-camera default manager".into()))
        })
    })
}

#[cfg(test)]
#[path = "../tests/unit/debug_free_camera/tests.rs"]
mod tests;
