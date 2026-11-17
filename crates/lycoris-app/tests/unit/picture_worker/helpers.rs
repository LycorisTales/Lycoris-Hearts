/// A prepared map scene with no geometry, for the rules that do not depend on
/// one.
///
/// The cache's keying, its shared byte budget and its unreferenced-only
/// eviction are properties of the service; the paint order is a property of the
/// composition. Neither reads the archive, so this states the fields they do
/// read and nothing else, and every figure a report quotes still comes from a
/// real preparation. It lives beside the type it builds, not inside one test
/// module, because `presentation` composes the same scene this one caches.
pub(crate) fn map_scene_fixture(
    map: u32,
    revision: u64,
    bytes: usize,
    receiver: bool,
) -> PreparedMapScene {
    let mut report = lycoris_render::map_scene::MapSceneReport {
        map,
        ..Default::default()
    };
    // `PreparedMap::is_receiver` is `terrain_attached != 0`: a map whose `RLF2`
    // groups bound to scene objects is the package painted before the resolve.
    report.terrain_attached = usize::from(receiver);
    PreparedMapScene {
        map,
        revision,
        prepared: Arc::new(PreparedMap {
            animation: None,
            scripts: None,
            map,
            disk: map + 206,
            address: format!("{}/3~0", map + 206),
            scene: Vec::new(),
            capture_mode: 1,
            retain_camera_visibility: true,
            terrain_data: None,
            terrain_present: receiver,
            controls: playback_map_controls(crate::playback::DEFAULT_WORLD_CLOCK_TICKS),
            placements: Vec::new(),
            terrain: Vec::new(),
            lights: Vec::new(),
            schedules: Vec::new(),
            live_day: None,
            cameras: Vec::new(),
            ambient: None,
            live_lights: None,
            pose: None,
            billboards: Default::default(),
            report,
            blocked: None,
            unsupported: Vec::new(),
            object_visibility: None,
        }),
        prepared_materials: None,
        lights: None,
        hidden_nodes: Vec::new(),
        notes: Vec::new(),
        bytes,
    }
}
