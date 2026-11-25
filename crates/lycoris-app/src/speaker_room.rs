//! The cut Speaker Settings room: object 127 (entity 2127, disk file 1815).
//!
//! The package is a parchment floor with hand-drawn cards standing on it: the
//! listener (node 19), Flau (node 1), a centre speaker and four speaker groups
//! (nodes 25, 8, 11 and 5: front right, front left, rear left, rear right),
//! each a stand mesh and a particle emitter. Its own RMAC camera (node 17)
//! looks down at node 18 from behind the listener. No game menu draws it;
//! Settings shows it behind the Speaker Settings window, through that camera,
//! with the four speaker groups moved to the configured angles. The floor's
//! painted prompts stay, with × and ○ swapped to the menu's own buttons.
use crate::scene_pass::ordered_alpha_admission::Owner;
use crate::{
    geometry_view::{CaptureTarget, FrameRequest, GeometryView},
    scene_pass::{LivePlacement, SceneOptions, ScenePackage},
};
use egui_wgpu::wgpu;
use lycoris_assets::{camera::CameraProjectionState, skin::MatrixRows};
use lycoris_formats::{
    chain, fis,
    fis::{AlphaScale, RgbaImage},
    source::{AssetSource, DEFAULT_READ_LIMIT},
    ssf, texture,
    vfs::Vfs,
};
use lycoris_render::{
    overlay::{OverlayImage, TextureKey},
    pose::ScenePose,
    view::{DisplayMode, GameCamera, ScreenPlacement},
};
use std::{io, sync::Arc};

const ADDRESS: &str = "1815#0.1/1~0";
const NODE_LIMIT: usize = 65536;
/// Speaker group nodes in the config's speaker order (atan2(z, x) slots).
const SPEAKER_NODES: [usize; 4] = [25, 8, 11, 5];
const LISTENER_NODE: usize = 19;
/// Flau's card group, the voice the player walks round the listener.
const FLAU_NODE: usize = 1;
/// The floor's Japanese title card (20; node 15 is its dark banner).
/// Settings draws its own title on the banner. The prompt panels (24) and
/// the window shadow (16) stay.
const TEXT_NODES: [(usize, u32); 1] = [(0, 20)];
/// The prompt panels' sheet (FPS segment 15, 256x128): `× = back` and
/// `○ = pick a speaker`, the Japanese release's buttons. While the menus
/// confirm with × and back out with ○ the two glyphs trade places (same-size
/// boxes on the sheet's plain ground).
const PROMPT_SEGMENT: usize = 15;
const PROMPT_SIZE: [u32; 2] = [256, 128];
const PROMPT_SWAP: [[u32; 2]; 2] = [[1, 98], [117, 94]];
const PROMPT_BOX: [u32; 2] = [24, 26];
/// The window-shadow card (node 16, FPS segment 9, 512x256 sheet) carries
/// the screen's selector: a long spike that points at a speaker. The room
/// draws the card without it and a second copy of the card with only the
/// spike, turned round the listener to point at the focused speaker.
const SHADOW_NODE: usize = 16;
const SHADOW_SEGMENT: usize = 9;
const SHADOW_SIZE: [u32; 2] = [512, 256];
/// The spike's box on the sheet (x0, y0, x1, y1) and a texel of plain ground.
const SPIKE_BOX: [u32; 4] = [118, 0, 252, 150];
const GROUND_TEXEL: [u32; 2] = [505, 5];
/// The authored spike points in at the front-left speaker from outside the
/// speaker circle; its tip lies at about 150 degrees round the listener.
const SPIKE_AIM_DEGREES: f32 = 150.0;
/// How far out the authored tip lies from the listener, and how far beyond
/// the focused speaker the turned tip is put, so the rear pair's spike stays
/// on screen in front of the camera.
const SPIKE_TIP_RADIUS: f32 = 330.0;
const SPIKE_TIP_GAP: f32 = 45.0;
/// The quaternion turn that moves a point's atan2(z, x) angle up.
const SPIKE_TURN_SIGN: f32 = 1.0;
/// How far a speaker card rises while the cursor is on it, and while it is
/// picked up (room units; y points down).
const FOCUS_LIFT: f32 = 26.0;
const HELD_LIFT: f32 = 60.0;
/// The hidden title card's authored bounding-sphere centre (node 20, from
/// `capture-landmarks`): Settings centres its own title there.
const TITLE_CENTRE: [f32; 3] = [277.6, -12.0, 482.6];
/// The inspection target size the scene path accepts; the menu stretches the
/// picture over its 640x448 plane the way the game stretches its framebuffer.
const TARGET: CaptureTarget = CaptureTarget {
    width: 1280,
    height: 720,
    sample_count: 4,
};
/// Overlay texture id for the room picture; the revision follows each render.
const ROOM_TEXTURE: u64 = 0x5350_4B52_0000_0000;
/// The config parchment's colour, should the floor leave an edge uncovered.
const BACKGROUND: wgpu::Color = wgpu::Color {
    r: 225.0 / 255.0,
    g: 214.0 / 255.0,
    b: 192.0 / 255.0,
    a: 1.0,
};

pub(crate) struct SpeakerRoom {
    package: Arc<Vec<u8>>,
    /// The package's pixels with the prompts' × and ○ swapped while × confirms
    /// and the selector spike taken off the shadow card.
    materials: crate::materials::PreparedMaterials,
    /// Whether `materials` has the prompts' × and ○ swapped.
    prompts_traded: bool,
    /// A second copy of the package that draws only the selector spike.
    pointer: Arc<Vec<u8>>,
    pointer_hidden: Vec<(usize, u32)>,
    /// The shadow card's authored local position, turned with the spike.
    shadow: [f32; 3],
    node_count: usize,
    tree_offset: usize,
    projection: CameraProjectionState,
    camera_world: MatrixRows,
    /// Each speaker group's authored local position.
    speakers: [[f32; 3]; 4],
    /// The listener's authored x and z, which the speakers circle.
    listener: [f32; 2],
    /// Flau's authored local position.
    flau: [f32; 3],
    view: Option<GeometryView>,
    shown: Option<RoomKey>,
    image: Option<OverlayImage>,
    revision: u64,
}

type RoomKey = ([u16; 4], [u32; 2], Option<(usize, bool)>);

/// A copy of the package whose shadow sheet has its plain ground painted
/// over the spike (`inside`) or around it. The sheet's colours are palette
/// morphed live, so the edit is made on its stored indices, not on decoded
/// pixels; the copies' bytes then also differ, so each keeps its own texture.
fn mask_spike(package: &[u8], inside: bool) -> io::Result<Vec<u8>> {
    const LIMIT: usize = 1 << 24;
    let invalid = |what: &str| io::Error::other(format!("speaker room selector: {what}"));
    let segments = chain::segments(package, NODE_LIMIT)?;
    let segment = segments
        .get(SHADOW_SEGMENT)
        .ok_or_else(|| invalid("no shadow card segment"))?;
    let entries = texture::entries(package, segment, NODE_LIMIT)?;
    let texture::ImageReference::ClutHeader { package_offset } = texture::by_id(&entries, 0)?.image
    else {
        return Err(invalid("the shadow sheet is not a stored image"));
    };
    let image = fis::parse(package, package_offset - 16, LIMIT)?;
    let [width, height] = image.dimensions()?;
    if [width, height] != SHADOW_SIZE {
        return Err(invalid("the shadow sheet has another size"));
    }
    // Which stored index unit (byte, or nibble for PSMT4) each texel reads:
    // decode one bit of every unit's position at a time.
    let nibbles = image.psm == 0x14;
    let units = image.pixels.len() * if nibbles { 2 } else { 1 };
    let mut source = vec![0usize; (width * height) as usize];
    for bit in 0..usize::BITS - units.leading_zeros() {
        let probe: Vec<u8> = (0..image.pixels.len())
            .map(|byte| {
                let unit = |at: usize| ((at >> bit) & 1) as u8;
                if nibbles {
                    unit(byte * 2) | (unit(byte * 2 + 1) << 4)
                } else {
                    unit(byte)
                }
            })
            .collect();
        let read = fis::Image {
            pixels: &probe,
            ..image
        }
        .indices(package, LIMIT, LIMIT)?;
        for (texel, value) in source.iter_mut().zip(read) {
            *texel |= usize::from(value) << bit;
        }
    }
    let indices = image.indices(package, LIMIT, LIMIT)?;
    let ground = indices[(GROUND_TEXEL[1] * width + GROUND_TEXEL[0]) as usize];
    let start = image.pixels.as_ptr() as usize - package.as_ptr() as usize;
    let mut copy = package.to_vec();
    let [x0, y0, x1, y1] = SPIKE_BOX;
    for (texel, unit) in source.into_iter().enumerate() {
        let (x, y) = (texel as u32 % width, texel as u32 / width);
        if ((x0..x1).contains(&x) && (y0..y1).contains(&y)) != inside {
            continue;
        }
        if nibbles {
            let byte = &mut copy[start + unit / 2];
            let shift = (unit % 2) * 4;
            *byte = (*byte & !(0xF << shift)) | ((ground & 0xF) << shift);
        } else {
            copy[start + unit] = ground;
        }
    }
    Ok(copy)
}

/// Trade the prompt sheet's × and ○.
fn trade_prompts(materials: &mut crate::materials::PreparedMaterials) {
    materials.edit_images(|segment, _, image| {
        if segment == PROMPT_SEGMENT && image.dimensions == PROMPT_SIZE {
            swap_boxes(image, PROMPT_SWAP, PROMPT_BOX);
        }
    });
}

/// Trade two same-size boxes of a decoded sheet.
fn swap_boxes(image: &mut RgbaImage, at: [[u32; 2]; 2], size: [u32; 2]) {
    let width = image.dimensions[0] as usize;
    for row in 0..size[1] as usize {
        for column in 0..size[0] as usize {
            let a = (at[0][1] as usize + row) * width + at[0][0] as usize + column;
            let b = (at[1][1] as usize + row) * width + at[1][0] as usize + column;
            image.pixels.swap(a, b);
        }
    }
}

impl SpeakerRoom {
    pub(crate) fn open(source: &dyn AssetSource) -> io::Result<Self> {
        let original = Vfs::new(source, DEFAULT_READ_LIMIT as usize)
            .read(&ADDRESS.parse().map_err(io::Error::other)?)?;
        let package = Arc::new(mask_spike(&original, true)?);
        let pointer = Arc::new(mask_spike(&original, false)?);
        let mut materials = crate::materials::PreparedMaterials::prepare(
            crate::materials::PreparedMaterialSource::Entity(Arc::clone(&package)),
            crate::materials::PredecodeLimits::default(),
            || false,
        )?;
        let prompts_traded = !lycoris_engine::pad::circle_confirms();
        if prompts_traded {
            trade_prompts(&mut materials);
        }
        let segments = chain::segments(&package, NODE_LIMIT)?;
        let tree_segment = segments
            .iter()
            .find(|segment| segment.magic == *b"FSS\0")
            .ok_or_else(|| io::Error::other("the speaker room carries no FSS tree"))?;
        let tree_offset = tree_segment.offset;
        let tree = ssf::parse(tree_segment, NODE_LIMIT, NODE_LIMIT)?;
        let position = |node: usize| -> io::Result<[f32; 3]> {
            tree.nodes
                .get(node)
                .ok_or_else(|| io::Error::other(format!("the speaker room has no node {node}")))?
                .local_transform()
                .map(|local| local.position)
        };
        let mut speakers = [[0.0; 3]; 4];
        for (slot, node) in SPEAKER_NODES.into_iter().enumerate() {
            speakers[slot] = position(node)?;
        }
        let [x, _, z] = position(LISTENER_NODE)?;
        let flau = position(FLAU_NODE)?;
        let shadow = position(SHADOW_NODE)?;
        let node_count = tree.nodes.len();
        let pointer_hidden = (1..node_count as u32)
            .filter(|node| *node != SHADOW_NODE as u32)
            .map(|node| (0, node))
            .collect();
        let (cameras, _) = crate::map_view::authored_cameras(&package)?;
        let camera = cameras
            .into_iter()
            .next()
            .ok_or_else(|| io::Error::other("the speaker room carries no camera"))?;
        Ok(Self {
            package,
            materials,
            prompts_traded,
            pointer,
            pointer_hidden,
            shadow,
            node_count,
            tree_offset,
            projection: camera.projection,
            camera_world: camera.world,
            speakers,
            listener: [x, z],
            flau,
            view: None,
            shown: None,
            image: None,
            revision: 0,
        })
    }

    /// The listener's x and z: the point the speakers circle and Flau's
    /// voice is heard from.
    pub(crate) fn listener(&self) -> [f32; 2] {
        self.listener
    }

    /// Flau's authored x and z.
    pub(crate) fn flau_home(&self) -> [f32; 2] {
        [self.flau[0], self.flau[2]]
    }

    /// The room with the speakers at `angles` (degrees, atan2(z, x)), the
    /// focused speaker raised and Flau at `flau` (x, z), seen through its own
    /// camera. Rendered again only when one of those changes.
    pub(crate) fn picture(
        &mut self,
        owner: &Owner,
        angles: [u16; 4],
        flau: [f32; 2],
        focus: Option<(usize, bool)>,
    ) -> io::Result<&OverlayImage> {
        // The Confirm Button setting can change while the room is loaded.
        if self.prompts_traded == lycoris_engine::pad::circle_confirms() {
            trade_prompts(&mut self.materials);
            self.prompts_traded = !self.prompts_traded;
            self.view = None;
            self.image = None;
        }
        let key = (angles, flau.map(f32::to_bits), focus);
        if self.shown != Some(key) || self.image.is_none() {
            self.image = None;
            self.shown = None;
            let image = self.render(owner, angles, flau, focus)?;
            self.image = Some(image);
            self.shown = Some(key);
        }
        self.image
            .as_ref()
            .ok_or_else(|| io::Error::other("speaker room picture missing"))
    }

    /// The authored camera at 4:3. The cut screen's floor fills that frame;
    /// a 16:9 menu stretches the picture over its plane like the parchment
    /// it replaces, rather than widening past the floor's edges.
    fn camera(&self) -> io::Result<GameCamera> {
        let mut projection = self.projection;
        lycoris_render::view::apply_system_zoom(&mut projection, DisplayMode::FourThree, 1.0)?;
        GameCamera::new(&projection, ScreenPlacement::default(), &self.camera_world)
    }

    /// A room point in the menu's object coordinates (centre 320, 224),
    /// where the picture shows it. The picture spans the plane's whole 480
    /// rows (`overlay::PLANE_HEIGHT`), like a framebuffer on screen.
    fn plane_point(&self, point: [f32; 3]) -> io::Result<Option<[f32; 2]>> {
        let camera = self.camera()?;
        let Some([x, y, _]) = camera.project_to_window(point)? else {
            return Ok(None);
        };
        let [x0, y0, x1, y1] = camera.window();
        let rows = lycoris_render::overlay::PLANE_HEIGHT as f32;
        Ok(Some([
            (x - x0) * 640.0 / (x1 - x0),
            (y - y0) * rows / (y1 - y0) - (rows - 448.0) / 2.0,
        ]))
    }

    /// Where the floor's own title sat, for the window's title.
    pub(crate) fn title_point(&self) -> io::Result<Option<[f32; 2]>> {
        self.plane_point(TITLE_CENTRE)
    }

    /// Each speaker keeps its authored distance from the listener; the
    /// focused one (`slot`, picked up or not) rises off the floor.
    fn placed(&self, angles: [u16; 4], focus: Option<(usize, bool)>) -> Vec<(usize, [f32; 3])> {
        let [lx, lz] = self.listener;
        SPEAKER_NODES
            .into_iter()
            .zip(self.speakers)
            .zip(angles)
            .enumerate()
            .map(|(slot, ((node, [x, y, z]), degrees))| {
                let radius = (x - lx).hypot(z - lz);
                let (sin, cos) = f32::from(degrees).to_radians().sin_cos();
                let lift = match focus {
                    Some((focused, true)) if focused == slot => HELD_LIFT,
                    Some((focused, false)) if focused == slot => FOCUS_LIFT,
                    _ => 0.0,
                };
                (node, [lx + radius * cos, y - lift, lz + radius * sin])
            })
            .collect()
    }

    fn render(
        &mut self,
        owner: &Owner,
        angles: [u16; 4],
        flau: [f32; 2],
        focus: Option<(usize, bool)>,
    ) -> io::Result<OverlayImage> {
        let mut positions = self.placed(angles, focus);
        positions.push((FLAU_NODE, [flau[0], self.flau[1], flau[1]]));
        let pose = ScenePose::from_set_positions(self.tree_offset, &positions)?;
        // The selector turns round the listener from its authored aim (the
        // front-left place) to the focused speaker.
        // The selector follows the focused speaker: turned round the listener
        // from its authored aim (the front-left place) to the speaker's angle,
        // then slid along that aim so its tip reaches the speaker's distance.
        let [lx, lz] = self.listener;
        let radius = |slot: usize| {
            let [x, _, z] = self.speakers[slot];
            (x - lx).hypot(z - lz)
        };
        let (aim, reach) = focus.map_or((SPIKE_AIM_DEGREES, 0.0), |(slot, _)| {
            (
                f32::from(angles[slot]),
                radius(slot) + SPIKE_TIP_GAP - SPIKE_TIP_RADIUS,
            )
        });
        let turn = (aim - SPIKE_AIM_DEGREES).to_radians() * SPIKE_TURN_SIGN;
        let (sin, cos) = turn.sin_cos();
        let (aim_sin, aim_cos) = aim.to_radians().sin_cos();
        let [sx, sy, sz] = self.shadow;
        let (dx, dz) = (sx - lx, sz - lz);
        let pointer_pose = ScenePose::from_set_positions(
            self.tree_offset,
            &[(
                SHADOW_NODE,
                [
                    lx + dx * cos - dz * sin + reach * aim_cos,
                    sy,
                    lz + dx * sin + dz * cos + reach * aim_sin,
                ],
            )],
        )?
        .with_measured_node_rotation(
            self.tree_offset,
            self.node_count,
            SHADOW_NODE,
            [0.0, (turn / 2.0).sin(), 0.0, (turn / 2.0).cos()],
        )?;
        self.revision = self.revision.wrapping_add(1);
        let packages = [
            ScenePackage {
                model_camera_binding: None,
                renderer_constructor_flags_59d: None,
                filter_capture_mode: None,
                prepared_materials: Some(&self.materials),
                label: ADDRESS.to_owned(),
                bytes: &self.package[..],
                position: [0.0; 3],
                model_index: 0,
                receiver: false,
                focus: true,
                hidden_nodes: &TEXT_NODES,
                palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
                node_palette_morphs: &[],
                texture_modifiers: &[],
                static_texture_comparison: false,
                colour_rate: [1.0; 4],
                bustup: None,
            },
            ScenePackage {
                model_camera_binding: None,
                renderer_constructor_flags_59d: None,
                filter_capture_mode: None,
                prepared_materials: None,
                label: format!("{ADDRESS} selector"),
                bytes: &self.pointer[..],
                position: [0.0; 3],
                model_index: 1,
                receiver: false,
                focus: false,
                hidden_nodes: &self.pointer_hidden,
                palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
                node_palette_morphs: &[],
                texture_modifiers: &[],
                static_texture_comparison: false,
                colour_rate: [1.0; 4],
                bustup: None,
            },
        ];
        let live = [
            Some(LivePlacement {
                root: crate::inspection_camera::ModelTransform {
                    position: [0.0; 3],
                    rotation: [0.0; 3],
                }
                .root()?,
                pose: &pose,
                page: self.revision,
                colour_page: 0,
                node_colour_rates: &[],
                shadow_colour_rate: [1.0; 4],
            }),
            Some(LivePlacement {
                root: crate::inspection_camera::ModelTransform {
                    position: [0.0; 3],
                    rotation: [0.0; 3],
                }
                .root()?,
                pose: &pointer_pose,
                page: self.revision,
                colour_page: 0,
                node_colour_rates: &[],
                shadow_colour_rate: [1.0; 4],
            }),
        ];
        let lights = crate::materials::LightBindings::from_packages(ADDRESS, &[&self.package[..]])?;
        let rewritten = match self.view.as_mut() {
            Some(view) => view
                .rewrite_scene_content(
                    owner.device(),
                    owner.queue(),
                    &packages,
                    &live,
                    lights.as_ref(),
                    None,
                )
                .is_ok(),
            None => false,
        };
        if !rewritten {
            self.view = Some(GeometryView::new_with_live_scene_owned(
                owner,
                &packages,
                &live,
                TARGET,
                SceneOptions::default(),
                lights.as_ref(),
            )?);
        }
        let camera = self.camera()?;
        let view = self.view.as_ref().unwrap();
        view.render_frame(
            owner.device(),
            owner.queue(),
            &FrameRequest {
                projected: &[],
                clip: camera.wgpu_clip()?,
                view: *camera.view(),
                viewport: None,
                background: BACKGROUND,
                shadows: &[],
                camera: Some(&camera),
                focus: None,
                shadow_clip: None,
            },
        )?;
        let bytes = view
            .read_pixels(owner.device(), owner.queue())
            .map_err(|error| io::Error::other(error.to_string()))?;
        // The picture is opaque; the overlay's GS alpha scale stores 1.0 as 0x80.
        let pixels = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&[r, g, b, _]| [r, g, b, 0x80])
            .collect();
        OverlayImage::new(
            TextureKey {
                id: ROOM_TEXTURE,
                revision: self.revision,
            },
            &RgbaImage {
                dimensions: [TARGET.width, TARGET.height],
                pixels,
                alpha: AlphaScale::GsStored,
            },
        )
    }
}
