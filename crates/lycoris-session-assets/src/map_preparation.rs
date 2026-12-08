use super::*;
use lycoris_assets::map_archive::PreparedMapArchive;

#[derive(Default, Clone)]
pub struct PreparedMapBundle {
    pub map: u32,
    map_rails: BTreeMap<u32, Option<MapRailCache>>,
    map_exits: BTreeMap<u32, Vec<lycoris_engine::field_transition::ExitRecord>>,
    map_scripts: BTreeMap<u32, Option<Arc<Vec<u8>>>>,
    landscapes: BTreeMap<u32, Option<LandscapeCache>>,
    map_ground: BTreeMap<u32, fall_ground::PreparedMetadata>,
    scene_cameras: BTreeMap<u32, Arc<SceneCameraTable>>,
    map_particles: BTreeMap<u32, Option<Arc<lycoris_engine::world::MapParticlePack>>>,
    map_winds: BTreeMap<u32, Option<Arc<lycoris_engine::world::world_wind::MapWindPack>>>,
    map_object_displays: BTreeMap<u32, Option<Arc<lycoris_engine::world::map_display::Pack>>>,
    map_object_animations:
        BTreeMap<u32, Option<Arc<lycoris_engine::world::map_object_animation::Pack>>>,
    map_animation_sections: BTreeMap<u32, Option<map_object_animation::Sections>>,
    map_fog_colours: BTreeMap<u32, Option<fog::PreparedFogColour>>,
    map_rbad: BTreeMap<u32, lycoris_engine::world::background_global::PreparedRbad>,
    map_phase_consumers: BTreeMap<u32, Arc<background_globals::PhaseConsumers>>,
    map_vibration: BTreeMap<u32, lycoris_engine::world::vibration::PreparedVibMember>,
    map_sound: BTreeMap<u32, lycoris_engine::world::audio::MapSoundBank>,
}

#[cfg(test)]
#[path = "../tests/unit/map_preparation/tests.rs"]
mod tests;

impl PreparedMapBundle {
    /// Seed only this map's existing answers for a synchronous partial retry.
    /// Installation keeps the live sampler state; preparation fills missing
    /// families and reports only newly decoded answers, just as prewarm did.
    pub(crate) fn prepare_missing(
        assets: &SourceAssets,
        map: u32,
        archive: Option<&PreparedMapArchive>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> io::Result<(Self, PrewarmReport)> {
        let mut bundle = Self::snapshot(assets, map);
        let report = bundle.decode(map, archive, cancelled)?;
        Ok((bundle, report))
    }

    pub(crate) fn snapshot(assets: &SourceAssets, map: u32) -> Self {
        let mut bundle = Self {
            map,
            ..Self::default()
        };
        macro_rules! seed {
            ($($field:ident),*) => { $(
                if let Some(value) = assets.$field.get(&map) {
                    bundle.$field.insert(map, value.clone());
                }
            )* };
        }
        seed!(
            map_scripts,
            landscapes,
            map_ground,
            scene_cameras,
            map_particles,
            map_winds,
            map_object_displays,
            map_object_animations,
            map_animation_sections,
            map_fog_colours,
            map_rbad,
            map_phase_consumers,
            map_vibration,
            map_sound,
            map_rails,
            map_exits
        );
        bundle
    }

    pub fn prepare(
        map: u32,
        archive: Option<&PreparedMapArchive>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> io::Result<(Self, PrewarmReport)> {
        let mut bundle = Self {
            map,
            ..Self::default()
        };
        let report = bundle.decode(map, archive, cancelled)?;
        Ok((bundle, report))
    }

    fn decode(
        &mut self,
        map: u32,
        archive: Option<&PreparedMapArchive>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> io::Result<PrewarmReport> {
        if cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "provider preparation cancelled",
            ));
        }
        let mut report = PrewarmReport::default();
        let needs_landscape = !self.landscapes.contains_key(&map);
        let needs_ground = !self.map_ground.contains_key(&map);
        let needs_scripts = !self.map_scripts.contains_key(&map);
        let needs_particles = !self.map_particles.contains_key(&map);
        let needs_wind = !self.map_winds.contains_key(&map);
        let needs_object_animation = !self.map_object_animations.contains_key(&map)
            || !self.map_animation_sections.contains_key(&map);
        let needs_fog_colour = !self.map_fog_colours.contains_key(&map);
        let needs_rbad = !self.map_rbad.contains_key(&map);
        let needs_phase_consumers = !self.map_phase_consumers.contains_key(&map);
        let needs_vibration = !self.map_vibration.contains_key(&map);
        let needs_sound = !self.map_sound.contains_key(&map);
        let needs_field_binding = self
            .landscapes
            .get(&map)
            .and_then(Option::as_ref)
            .is_some_and(|cache| !cache.field_prepared);

        let needs_cameras = !self.scene_cameras.contains_key(&map);
        if !needs_landscape
            && !needs_ground
            && !needs_scripts
            && !needs_particles
            && !needs_wind
            && !needs_object_animation
            && !needs_fog_colour
            && !needs_rbad
            && !needs_phase_consumers
            && !needs_vibration
            && !needs_sound
            && !needs_cameras
            && !needs_field_binding
            && self.map_rails.contains_key(&map)
            && self.map_exits.contains_key(&map)
        {
            return Ok(report);
        }
        if cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "provider preparation cancelled",
            ));
        }
        if needs_sound {
            match prepare_map_sound_bank(archive) {
                Ok(member) => {
                    self.map_sound.insert(map, member);
                }
                Err(error) => report
                    .notes
                    .push(format!("map {map} sound member9: {error}")),
            }
        }
        if needs_landscape {
            let result = archive
                .as_ref()
                .map(|archive| SourceAssets::decode_landscape(archive))
                .transpose()
                .map(Option::flatten);
            match result {
                Ok(cache) => {
                    report.landscapes += usize::from(cache.is_some());
                    self.landscapes.insert(map, cache);
                }
                Err(error) => report.notes.push(format!("map {map} landscape: {error}")),
            }
        }
        if cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "provider preparation cancelled",
            ));
        }
        if needs_ground && let Some(archive) = archive {
            match self.landscapes.get(&map) {
                Some(cache) => {
                    match fall_ground::PreparedMetadata::prepare(archive, cache.as_ref()) {
                        Ok(metadata) => {
                            self.map_ground.insert(map, metadata);
                        }
                        Err(error) => report
                            .notes
                            .push(format!("map {map} native ground metadata: {error}")),
                    }
                }
                // The landscape decode above already reports its source
                // failure. Keep ground metadata unqualified without adding
                // a second diagnostic for that same failed dependency.
                None => {}
            }
        }
        if needs_scripts {
            // map_table's existing rule: absent/malformed attachment is None;
            // archive/source errors above remain errors and cannot poison it.
            let decoded = archive
                .as_ref()
                .and_then(|archive| archive.decode_attachment(2, DECODE_LIMIT).ok().flatten())
                .map(Arc::new);
            report.map_scripts += usize::from(decoded.is_some());
            self.map_scripts.insert(map, decoded);
        }
        if needs_particles
            || needs_wind
            || needs_object_animation
            || needs_fog_colour
            || needs_phase_consumers
            || needs_cameras
            || needs_field_binding
        {
            // Both effects decode the same attachment buffers, read once from
            // discovery/prewarm's already-open archive. No duplicate scene SLZ.
            let decoded = archive
                .as_ref()
                .map(|archive| -> io::Result<_> {
                    let scene = archive.decode_attachment(3, 32 * 1024 * 1024)?;
                    let needs_saf = scene
                        .as_ref()
                        .map(|scene| -> io::Result<bool> {
                            let segments = chain::segments(scene, SEGMENT_LIMIT)?;
                            for segment in
                                segments.iter().filter(|segment| segment.magic == *b"FSS\0")
                            {
                                let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
                                if tree
                                    .nodes
                                    .iter()
                                    .any(|node| matches!(node.node_type(), 10 | 29))
                                {
                                    return Ok(true);
                                }
                            }
                            Ok(false)
                        })
                        .transpose()?
                        .unwrap_or(false);
                    let saf = if needs_saf
                        || needs_object_animation
                        || needs_fog_colour
                        || needs_phase_consumers
                        || needs_cameras
                    {
                        archive.decode_attachment(4, 32 * 1024 * 1024)?
                    } else {
                        None
                    };
                    // A SAF CreateControllers refuses fails the map's attach;
                    // nothing reads its animation.
                    let attaches = saf
                        .as_deref()
                        .map(|saf| fas::creates_controllers(saf, SEGMENT_LIMIT))
                        .transpose()?
                        .unwrap_or(true);
                    let saf = saf.filter(|_| attaches);
                    Ok((scene, saf, attaches, format!("{}/3~0", archive.file.disk.0)))
                })
                .transpose();
            match decoded {
                Err(error) => report
                    .notes
                    .push(format!("map {map} effect attachment preparation: {error}")),
                Ok(decoded) => {
                    let (scene, saf, animation_attaches, address) =
                        decoded.unwrap_or((None, None, true, String::new()));
                    // The first tree as the object visibility writers read it,
                    // with its landscape attachments, for both the field
                    // binding and the scene table.
                    let visibility = if needs_cameras || needs_field_binding {
                        let terrain = self
                            .landscapes
                            .get(&map)
                            .and_then(Option::as_ref)
                            .map(|cache| cache.bytes.clone());
                        let terrain = terrain.as_deref().map(Vec::as_slice);
                        match scene
                            .as_deref()
                            .map(|scene| background_nodes::visibility_tree(scene, terrain))
                            .transpose()
                        {
                            Ok(tree) => tree.flatten().map(|prepared| Arc::clone(prepared.tree())),
                            Err(error) => {
                                report
                                    .notes
                                    .push(format!("map {map} object visibility tree: {error}"));
                                None
                            }
                        }
                    } else {
                        None
                    };
                    // Field rendering consumes the landscape-to-scene binding
                    // during Actors. Build it from this already-decoded scene
                    // now so a newly reached map never reopens its archive from
                    // inside a Run.
                    if let Some(cache) = self.landscapes.get_mut(&map).and_then(Option::as_mut) {
                        cache.prepare_field_binding(
                            scene.as_deref(),
                            saf.clone(),
                            visibility.clone(),
                        );
                    }
                    if needs_cameras {
                        // The same walk `load_scene_cameras` performs, over the
                        // slot-3 chain this block already decoded. A map whose
                        // scene refuses to parse installs no cached answer, so
                        // the lazy path may still try — it simply no longer has
                        // a whole archive read waiting for it.
                        match scene
                            .as_ref()
                            .map(|scene| {
                                SourceAssets::decode_scene_cameras(
                                    scene,
                                    saf.as_deref(),
                                    false,
                                    0.0,
                                )
                            })
                            .transpose()
                        {
                            Ok(entries) => {
                                let camera_scene =
                                    Arc::<[u8]>::from(scene.as_deref().unwrap_or_default());
                                let table = Arc::new(SceneCameraTable {
                                    animation_attaches,
                                    environment_colour: fog::map_install_colour(scene.as_deref())?,
                                    background_nodes: scene
                                        .as_deref()
                                        .map(|scene| {
                                            background_nodes::Nodes::prepare(scene, saf.as_deref())
                                        })
                                        .transpose()?
                                        .flatten()
                                        .map(|mut nodes| {
                                            nodes.set_visibility_tree(visibility.clone());
                                            nodes
                                        }),
                                    entries: Arc::new(entries.unwrap_or_default()),
                                    scene: camera_scene,
                                    animation: saf.as_deref().map(Arc::<[u8]>::from),
                                });
                                report.scene_cameras += table.entries.len();
                                self.scene_cameras.insert(map, table);
                            }
                            Err(error) => report
                                .notes
                                .push(format!("map {map} scene cameras: {error}")),
                        }
                    }
                    if !self.map_object_displays.contains_key(&map) {
                        let pack = if let (Some(scene), Some(archive)) = (&scene, &archive) {
                            match archive.decode_attachment(8, 32 * 1024 * 1024)? {
                                Some(collision) => {
                                    lycoris_engine::world::map_display::Pack::decode(
                                        map, scene, &collision,
                                    )?
                                }
                                None => None,
                            }
                        } else {
                            None
                        };
                        self.map_object_displays.insert(map, pack.map(Arc::new));
                    }
                    if needs_object_animation {
                        let used = self
                            .map_animation_sections
                            .values()
                            .flatten()
                            .map(|s| s.retained_bytes())
                            .sum::<usize>();
                        let pack = scene
                            .as_ref()
                            .map(|scene| {
                                map_object_animation::decode_prepared(
                                    map,
                                    scene,
                                    saf.as_deref(),
                                    (64 * 1024 * 1024usize).saturating_sub(used),
                                )
                            })
                            .transpose();
                        match pack {
                            Ok(pack) => {
                                let (pack, sections) = pack.unwrap_or((None, None));
                                self.map_object_animations.insert(map, pack.map(Arc::new));
                                self.map_animation_sections.insert(map, sections);
                            }
                            Err(error) => report
                                .notes
                                .push(format!("map {map} object animation: {error}")),
                        }
                    }
                    if needs_wind {
                        let pack = scene
                            .as_ref()
                            .map(|scene| world_wind::decode(map, scene, saf.as_deref()))
                            .transpose()
                            .map(Option::flatten);
                        match pack {
                            Ok(pack) => {
                                let bytes = self
                                    .map_winds
                                    .values()
                                    .flatten()
                                    .map(|pack| pack.retained_bytes())
                                    .sum::<usize>()
                                    + pack.as_ref().map_or(0, |pack| pack.retained_bytes());
                                if bytes > 64 * 1024 * 1024 || self.map_winds.len() >= 1000 {
                                    report.notes.push(format!(
                                        "map {map} world wind cache full (64 MiB or 1000 maps)"
                                    ));
                                } else {
                                    self.map_winds.insert(map, pack);
                                }
                            }
                            Err(error) => {
                                report.notes.push(format!("map {map} world wind: {error}"))
                            }
                        }
                    }
                    if needs_phase_consumers {
                        match background_globals::PhaseConsumers::prepare(
                            scene.as_deref(),
                            saf.as_deref(),
                        ) {
                            Ok(prepared) => {
                                self.map_phase_consumers.insert(map, Arc::new(prepared));
                            }
                            Err(error) => report
                                .notes
                                .push(format!("map {map} background phase controllers: {error}")),
                        }
                    }
                    if needs_fog_colour {
                        match fog::PreparedFogColour::prepare(saf.as_deref(), SEGMENT_LIMIT) {
                            Ok(prepared) => {
                                let bytes = self
                                    .map_fog_colours
                                    .values()
                                    .flatten()
                                    .map(fog::PreparedFogColour::retained_bytes)
                                    .sum::<usize>()
                                    + prepared
                                        .as_ref()
                                        .map_or(0, fog::PreparedFogColour::retained_bytes);
                                if bytes > 64 * 1024 * 1024 || self.map_fog_colours.len() >= 1000 {
                                    report.notes.push(format!(
                                        "map {map} FogColor cache full (64 MiB or 1000 maps)"
                                    ));
                                } else {
                                    self.map_fog_colours.insert(map, prepared);
                                }
                            }
                            Err(error) => report
                                .notes
                                .push(format!("map {map} FogColor channel: {error}")),
                        }
                    }
                    if needs_particles {
                        let pack = scene
                            .map(|scene| {
                                SourceAssets::decode_map_particle_parts(map, address, scene, saf)
                            })
                            .transpose()
                            .map(Option::flatten);
                        match pack {
                            Ok(pack) => {
                                self.map_particles.insert(map, pack);
                            }
                            Err(error) => {
                                report.notes.push(format!("map {map} particles: {error}"))
                            }
                        }
                    }
                }
            }
        }
        if !self.map_rails.contains_key(&map) {
            if let Some(table) = self.scene_cameras.get(&map) {
                match SourceAssets::decode_map_rails(&table.scene, table.animation.as_deref()) {
                    Ok(rails) => {
                        self.map_rails.insert(map, rails);
                    }
                    Err(error) => report
                        .notes
                        .push(format!("map {map} rail preparation: {error}")),
                }
            }
        }
        if needs_vibration {
            match archive
                .map(|a| a.decode_attachment(7, 32 * 1024 * 1024))
                .transpose()
                .map(Option::flatten)
            {
                Ok(bytes) => {
                    let address: Arc<str> = archive
                        .map_or_else(
                            || format!("map:{map}/7"),
                            |a| format!("{}/7", a.file.disk.0),
                        )
                        .into();
                    let prepared = lycoris_engine::world::vibration::PreparedVibMember::prepare(
                        address,
                        bytes.map(Arc::from),
                    );
                    self.map_vibration.insert(map, prepared);
                }
                Err(error) => report
                    .notes
                    .push(format!("map {map} vibration member7: {error}")),
            }
        }
        if needs_rbad || !self.map_exits.contains_key(&map) {
            // Exit records and raw header are consumers of the same member1.
            // Read it once outside Run; a decode failure cannot become Absent.
            match archive
                .map(|a| a.decode_attachment(1, DECODE_LIMIT))
                .transpose()
                .map(Option::flatten)
            {
                Ok(bytes) => {
                    if needs_rbad {
                        match lycoris_engine::world::background_global::PreparedRbad::from_decoded(
                            bytes.as_deref(),
                        ) {
                            Ok(prepared) => {
                                self.map_rbad.insert(map, prepared);
                            }
                            Err(error) => report
                                .notes
                                .push(format!("map {map} RBAD metadata: {error}")),
                        }
                    }
                    if !self.map_exits.contains_key(&map) {
                        match bytes
                            .as_ref()
                            .map(|bytes| {
                                lycoris_engine::field_transition::decode_exit_records(bytes)
                            })
                            .transpose()
                        {
                            Ok(records) => {
                                self.map_exits.insert(map, records.unwrap_or_default());
                            }
                            Err(error) => report
                                .notes
                                .push(format!("map {map} exit preparation: {error}")),
                        }
                    }
                }
                Err(error) => report
                    .notes
                    .push(format!("map {map} member1 preparation: {error}")),
            }
        }
        Ok(report)
    }

    pub fn validate(&self, report: &PrewarmReport) -> io::Result<()> {
        let map = self.map;
        let mut missing = Vec::new();
        if !self.map_rails.contains_key(&map) {
            missing.push("rails");
        }
        if !self.map_exits.contains_key(&map) {
            missing.push("exits");
        }
        if !self.map_scripts.contains_key(&map) {
            missing.push("map_scripts");
        }
        if !self.landscapes.contains_key(&map) {
            missing.push("landscapes");
        }
        if !self.map_ground.contains_key(&map) {
            missing.push("native ground metadata");
        }
        if !self.scene_cameras.contains_key(&map) {
            missing.push("scene_cameras");
        }
        if !self.map_particles.contains_key(&map) {
            missing.push("map_particles");
        }
        if !self.map_winds.contains_key(&map) {
            missing.push("map_winds");
        }
        if !self.map_object_displays.contains_key(&map) {
            missing.push("map_object_displays");
        }
        if !self.map_object_animations.contains_key(&map) {
            missing.push("map_object_animations");
        }
        if !self.map_animation_sections.contains_key(&map) {
            missing.push("map_animation_sections");
        }
        if !self.map_fog_colours.contains_key(&map) {
            missing.push("map_fog_colours");
        }
        if !self.map_rbad.contains_key(&map) {
            missing.push("map_rbad");
        }
        if !self.map_phase_consumers.contains_key(&map) {
            missing.push("map_phase_consumers");
        }
        if !self.map_vibration.contains_key(&map) {
            missing.push("map_vibration");
        }
        if !self.map_sound.contains_key(&map) {
            missing.push("map_sound");
        }
        if self
            .landscapes
            .get(&map)
            .and_then(Option::as_ref)
            .is_some_and(|cache| !cache.field_prepared)
        {
            missing.push("landscape scene binding");
        }
        if !missing.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "map {map} preparation left required caches absent ({}): {}",
                    missing.join(", "),
                    report.notes.join("; ")
                ),
            ));
        }
        Ok(())
    }

    /// Move prepared ownership into the only live provider. Validate aggregate
    /// family limits before making any change; no decode/read or payload copy.
    pub(crate) fn install(self, assets: &mut SourceAssets) -> io::Result<()> {
        let phase_bytes = assets
            .map_phase_consumers
            .values()
            .map(|p| p.retained_bytes())
            .sum::<usize>()
            + self
                .map_phase_consumers
                .iter()
                .filter(|(map, _)| !assets.map_phase_consumers.contains_key(map))
                .map(|(_, p)| p.retained_bytes())
                .sum::<usize>();
        if phase_bytes > 128 * 1024 * 1024
            || assets.map_rbad.len()
                + self
                    .map_rbad
                    .keys()
                    .filter(|map| !assets.map_rbad.contains_key(map))
                    .count()
                > 1000
        {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "background phase/RBAD cache exceeds 128MiB/1000maps",
            ));
        }
        let wind = assets
            .map_winds
            .values()
            .flatten()
            .map(|p| p.retained_bytes())
            .sum::<usize>()
            + self
                .map_winds
                .iter()
                .filter(|(m, _)| !assets.map_winds.contains_key(m))
                .filter_map(|(_, p)| p.as_ref())
                .map(|p| p.retained_bytes())
                .sum::<usize>();
        let fog = assets
            .map_fog_colours
            .values()
            .flatten()
            .map(fog::PreparedFogColour::retained_bytes)
            .sum::<usize>()
            + self
                .map_fog_colours
                .iter()
                .filter(|(m, _)| !assets.map_fog_colours.contains_key(m))
                .filter_map(|(_, p)| p.as_ref())
                .map(fog::PreparedFogColour::retained_bytes)
                .sum::<usize>();
        let sections = assets
            .map_animation_sections
            .values()
            .flatten()
            .map(|p| p.retained_bytes())
            .sum::<usize>()
            + self
                .map_animation_sections
                .iter()
                .filter(|(m, _)| !assets.map_animation_sections.contains_key(m))
                .filter_map(|(_, p)| p.as_ref())
                .map(|p| p.retained_bytes())
                .sum::<usize>();
        if wind > 64 * 1024 * 1024 || fog > 64 * 1024 * 1024 || sections > 64 * 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "map installation exceeds existing 64MiB per-family limits",
            ));
        }
        for (map, value) in self.map_rails {
            assets.map_rails.entry(map).or_insert(value);
        }
        for (map, value) in self.map_exits {
            assets.map_exits.entry(map).or_insert(value);
        }
        for (map, value) in self.map_scripts {
            assets.map_scripts.entry(map).or_insert(value);
        }
        for (map, value) in self.landscapes {
            match assets.landscapes.entry(map) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(value);
                }
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    if let (Some(existing), Some(prepared)) = (entry.get_mut(), value)
                        && !existing.field_prepared
                        && prepared.field_prepared
                    {
                        // A lazy stand/collision query can precede complete
                        // preparation. Upgrade its binding, retaining current
                        // landscape state and any already-live sampler.
                        existing.field_binding = prepared.field_binding;
                        existing.field_prepared = true;
                    }
                }
            }
        }
        for (map, value) in self.map_ground {
            assets.map_ground.entry(map).or_insert(value);
        }
        for (map, value) in self.scene_cameras {
            assets.scene_cameras.entry(map).or_insert(value);
        }
        for (map, value) in self.map_particles {
            assets.map_particles.entry(map).or_insert(value);
        }
        for (map, value) in self.map_winds {
            assets.map_winds.entry(map).or_insert(value);
        }
        for (map, value) in self.map_object_displays {
            assets.map_object_displays.entry(map).or_insert(value);
        }
        for (map, value) in self.map_object_animations {
            assets.map_object_animations.entry(map).or_insert(value);
        }
        for (map, value) in self.map_animation_sections {
            assets.map_animation_sections.entry(map).or_insert(value);
        }
        for (map, value) in self.map_fog_colours {
            assets.map_fog_colours.entry(map).or_insert(value);
        }
        for (map, value) in self.map_rbad {
            assets.map_rbad.entry(map).or_insert(value);
        }
        for (map, value) in self.map_phase_consumers {
            assets.map_phase_consumers.entry(map).or_insert(value);
        }
        for (map, value) in self.map_vibration {
            assets.map_vibration.entry(map).or_insert(value);
        }
        for (map, value) in self.map_sound {
            assets.map_sound.entry(map).or_insert(value);
        }
        Ok(())
    }

    /// Conservative allocation charge, including every separately decoded
    /// controller and BTree/Arc metadata. Shared payloads are charged once per
    /// bundle, even when the live provider holds another Arc to them.
    pub fn retained_bytes(&self) -> usize {
        use std::mem::{size_of, size_of_val};
        let mut bytes = size_of::<Self>() + 4096;
        bytes +=
            self.map_sound.len() * (size_of::<lycoris_engine::world::audio::MapSoundBank>() + 64);
        bytes += self.map_ground.len() * (size_of::<fall_ground::PreparedMetadata>() + 64);
        bytes += self
            .map_vibration
            .values()
            .map(|p| p.retained_bytes() + 64)
            .sum::<usize>();
        bytes += self
            .map_rbad
            .values()
            .map(|p| p.retained_bytes() + 64)
            .sum::<usize>();
        bytes += self
            .map_phase_consumers
            .values()
            .map(|p| p.retained_bytes() + 64)
            .sum::<usize>();
        bytes += self
            .map_scripts
            .values()
            .flatten()
            .map(|v| v.capacity())
            .sum::<usize>();
        bytes += self
            .map_exits
            .values()
            .map(|v| v.capacity() * size_of::<lycoris_engine::field_transition::ExitRecord>())
            .sum::<usize>();
        bytes += self
            .map_rails
            .values()
            .flatten()
            .map(MapRailCache::retained_bytes)
            .sum::<usize>();
        for cache in self.landscapes.values().flatten() {
            bytes += cache.bytes.capacity()
                + cache.states.capacity() * size_of::<lycoris_assets::landscape::GroupState>();
            bytes += size_of_val(cache.authored.as_ref());
            bytes += cache.field_binding.as_ref().map_or(0, |b| match b {
                Ok(b) => b.retained_bytes(),
                Err(e) => e.capacity(),
            });
        }
        for table in self.scene_cameras.values() {
            bytes += size_of::<SceneCameraTable>()
                + table.scene.len()
                + table.animation.as_ref().map_or(0, |a| a.len())
                + table.entries.capacity() * size_of::<SceneCameraEntry>()
                + table
                    .background_nodes
                    .as_ref()
                    .map_or(0, |n| n.retained_bytes());
        }
        bytes += self
            .map_particles
            .values()
            .flatten()
            .map(|p| p.retained_bytes())
            .sum::<usize>();
        bytes += self
            .map_winds
            .values()
            .flatten()
            .map(|p| p.retained_bytes())
            .sum::<usize>();
        bytes += self
            .map_fog_colours
            .values()
            .flatten()
            .map(|p| p.retained_bytes())
            .sum::<usize>();
        bytes += self
            .map_animation_sections
            .values()
            .flatten()
            .map(|p| p.retained_bytes())
            .sum::<usize>();
        for pack in self.map_object_displays.values().flatten() {
            bytes += size_of_val(pack.as_ref())
                + pack.nodes.capacity() * size_of::<lycoris_engine::world::map_display::Node>()
                + pack.volumes.capacity() * size_of::<lycoris_formats::rta::Volume>()
                + pack.descendants.capacity() * size_of::<Vec<usize>>()
                + pack
                    .descendants
                    .iter()
                    .map(|v| v.capacity() * size_of::<usize>())
                    .sum::<usize>()
                + pack
                    .nodes
                    .iter()
                    .map(|n| n.children.capacity() * size_of::<usize>())
                    .sum::<usize>()
                + pack.auto_rate.retained_bytes();
        }
        for pack in self.map_object_animations.values().flatten() {
            bytes += size_of_val(pack.as_ref())
                + pack.objects.capacity()
                    * size_of::<lycoris_engine::world::map_object_animation::Object>()
                + pack
                    .objects
                    .iter()
                    .map(|o| {
                        o.children.capacity() * size_of::<usize>()
                            + o.sections.capacity() * size_of::<(f32, f32)>()
                    })
                    .sum::<usize>();
        }
        bytes
    }
}

fn prepare_map_sound_bank(
    archive: Option<&PreparedMapArchive>,
) -> io::Result<lycoris_engine::world::audio::MapSoundBank> {
    use lycoris_engine::world::audio::MapSoundBank;
    use lycoris_formats::seqw::{self, MapSlot, Seqw};
    let Some(archive) = archive else {
        return Ok(MapSoundBank::Absent);
    };
    match seqw::map_bank_from_archive(
        archive.bytes(),
        lycoris_engine::native_sound::SOUND_BANK_LIMIT,
    )? {
        MapSlot::Absent => Ok(MapSoundBank::Absent),
        MapSlot::NotABank => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "present map member9 has no valid compressed sound body",
        )),
        MapSlot::Bank(bytes) => {
            let seqw = Seqw::parse(&bytes)?;
            let bank = seqw.sequence_bank()?;
            if !bank.indexed {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "map sound bank has no native indexed sequence-count table",
                ));
            }
            let member = MapSoundBank::Bank {
                content_digest: lycoris_formats::sac::work::hash(&bytes),
                bytes: bytes.len() as u64,
                sequence_count: u32::try_from(bank.id_count)
                    .map_err(|_| io::Error::other("map sequence count overflow"))?,
            };
            member.validate()?;
            Ok(member)
        }
    }
}
