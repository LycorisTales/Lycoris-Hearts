//! Corpus scan: every `IDOM` modifier record and every `FISP` sprite pack the
//! model packages of one source hold.
//!
//! The walk is the model-package corpus: every non-empty kind-0 datacenter
//! entry's slot-1 package. For each package it parses the `FSS` tree, decodes
//! every modifier node the tree attaches by that node's own type, and reads the
//! sprite pack of every `LCTP` emitter. Nothing is applied: no skinning, no
//! morph weights, no tint, no generated UVs, no particles.
//!
//! Failures carry the package address, the node index and the segment offset;
//! a modifier that does not decode is reported, never swallowed.
use lycoris_formats::{
    chain,
    datacenter::DataCenter,
    fisp, model, physique,
    source::{DEFAULT_READ_LIMIT, open_source},
    ssf, vfs,
};
use std::{collections::BTreeMap, error::Error, path::Path};

/// Chain and tree traversal budgets. A package needing more is a finding.
const SEGMENT_LIMIT: usize = 4096;
const NODE_LIMIT: usize = 65536;
const COMMAND_LIMIT: usize = 65536;
/// Failure rows kept verbatim; the total count is always exact.
const FAILURE_ROWS: usize = 400;

fn counted<T>(counts: &BTreeMap<T, u64>) -> BTreeMap<String, u64>
where
    T: Ord + std::fmt::Display,
{
    counts
        .iter()
        .map(|(key, count)| (key.to_string(), *count))
        .collect()
}

#[derive(Default)]
struct Morphs {
    targets: u64,
    dense: u64,
    blocks: u64,
    entries: u64,
    ids: BTreeMap<u32, u64>,
    submeshes: BTreeMap<usize, u64>,
    /// Blocks whose own `+0x04` word disagrees with the mask's ascending order.
    index_disagreements: u64,
    /// `+0x10`, which no engine routine reads.
    unknown_10_nonzero: u64,
    /// Stored initial weight already outside its own clamp pair.
    initial_outside_clamp: u64,

    initial_nonzero: u64,
    /// Distinct `[low, high]` pairs, as authored bits.
    clamp_pairs: BTreeMap<String, u64>,
    /// Block list starting before the presence mask ends.
    list_overlaps_mask: u64,
}

#[derive(Default)]
struct Reflects {
    modifiers: u64,
    dense: u64,
    records: u64,
    covered: u64,
    blocks: u64,
    entries: u64,
    unknown_0c_nonzero: u64,
    list_overlaps_mask: u64,
}

#[derive(Default)]
struct Rgbas {
    modifiers: u64,
    dense: u64,
    records: u64,
    covered: u64,
    blocks: u64,
    entries: u64,
    /// All four components exactly 1.0: the engine's own inactive state.
    neutral: u64,
    unknown_18_nonzero: u64,
    list_overlaps_mask: u64,
    /// Distinct authored quads, as bit patterns, for the non-neutral records.
    quads: BTreeMap<String, u64>,
}

#[derive(Default)]
struct Packs {
    /// `LCTP` segments seen, whatever their mode.
    emitters: u64,

    with_texture: u64,
    modes: BTreeMap<u8, u64>,
    kinds: BTreeMap<i64, u64>,
    /// Kind-4 references, whose signed delta is routinely negative.
    indirect: u64,
    indirect_negative: u64,
    /// Kind-1 references, which need the runtime texture database.
    database: u64,
    chains: u64,
    chunks: u64,
    chunk_magics: BTreeMap<String, u64>,
    /// Chains that reached no `FISP` chunk.
    without_pack: u64,
    packs: u64,
    /// Distinct `FISP` offsets, since kind 4 shares another emitter's pack.
    distinct_packs: std::collections::BTreeSet<(String, usize)>,
    elements: u64,
    sprites: u64,
    loop_modes: BTreeMap<String, u64>,
    frames: BTreeMap<u8, u64>,
    passes: BTreeMap<u8, u64>,
    passes_over_four: u64,
    /// The packet's own `(passes, frames, frames*5)` disagreeing with the header.
    vu_parameter_disagreements: u64,
    /// Header `+0x04` disagreeing with the summed pass-0 frame durations.
    total_ticks_disagreements: u64,
    /// The named divergence: `id == count`, which the engine accepts.
    id_equals_count: u64,
    id_out_of_range: u64,
    selected: u64,
}

#[derive(Default)]
struct Report {
    packages: u64,
    /// Kind-0 entries with no `Kods` table, where `GetKodsAddress` (USA
    /// 0x304DD0) finds no package slot at all.
    absent_packages: u64,
    packages_with_tree: u64,
    packages_with_modifiers: u64,
    packages_with_packs: u64,
    trees: u64,
    modifier_nodes: u64,
    nodes_by_kind: BTreeMap<String, u64>,
    /// Every FSS node in the 0x40..=0x4F modifier band by type, including the
    /// types this tool has no reader for (Refract 0x43, Wave 0x46, ...).
    modifier_band_by_type: BTreeMap<String, u64>,
    /// A modifier node naming a package offset no segment starts at.
    unresolved_segments: u64,
    /// A modifier node naming a segment that is not `IDOM`.
    non_idom_segments: u64,
    /// A modifier node whose parent is not a node of the same tree.
    parentless: u64,
    /// A modifier whose parent's segment is not an `FPS`.
    parent_not_mesh: u64,
    physiques: u64,
    refracts: u64,
    waves: u64,
    morphs: Morphs,
    reflects: Reflects,
    rgbas: Rgbas,
    packs: Packs,
    failure_count: u64,
    failures: Vec<serde_json::Value>,
}

impl Report {
    fn fail(&mut self, address: &str, node: Option<usize>, at: Option<usize>, error: String) {
        self.failure_count += 1;
        if self.failures.len() < FAILURE_ROWS {
            self.failures.push(serde_json::json!({
                "address": address,
                "node": node,
                "segment_offset": at,
                "error": error,
            }));
        }
    }

    fn morph_json(&self) -> serde_json::Value {
        serde_json::json!({
            "targets": self.morphs.targets,
            "dense_targets": self.morphs.dense,
            "blocks": self.morphs.blocks,
            "delta_entries": self.morphs.entries,
            "ids": counted(&self.morphs.ids),
            "submesh_counts": counted(&self.morphs.submeshes),
            "block_index_disagreements": self.morphs.index_disagreements,
            "unknown_0x10_nonzero": self.morphs.unknown_10_nonzero,
            "initial_outside_clamp": self.morphs.initial_outside_clamp,
            "initial_nonzero": self.morphs.initial_nonzero,
            "clamp_pairs": self.morphs.clamp_pairs,
            "list_overlaps_mask": self.morphs.list_overlaps_mask,
        })
    }

    fn reflect_json(&self) -> serde_json::Value {
        serde_json::json!({
            "modifiers": self.reflects.modifiers,
            "dense_modifiers": self.reflects.dense,
            "declared_records": self.reflects.records,
            "covered_records": self.reflects.covered,
            "blocks": self.reflects.blocks,
            "block_entries": self.reflects.entries,
            "unknown_0x0c_nonzero": self.reflects.unknown_0c_nonzero,
            "list_overlaps_mask": self.reflects.list_overlaps_mask,
        })
    }

    fn rgba_json(&self) -> serde_json::Value {
        serde_json::json!({
            "modifiers": self.rgbas.modifiers,
            "dense_modifiers": self.rgbas.dense,
            "declared_records": self.rgbas.records,
            "covered_records": self.rgbas.covered,
            "blocks": self.rgbas.blocks,
            "block_entries": self.rgbas.entries,
            "neutral_initial_quads": self.rgbas.neutral,
            "non_neutral_quads": self.rgbas.quads,
            "unknown_0x18_nonzero": self.rgbas.unknown_18_nonzero,
            "list_overlaps_mask": self.rgbas.list_overlaps_mask,
        })
    }

    fn fisp_json(&self) -> serde_json::Value {
        let divergence = "attach texture bounds the element index with `sltu count, id` and so accepts id == count, reading one entry past the offset table. This reader refuses it and counts it as id_equals_count.";
        let counts = serde_json::json!({
            "emitter_segments": self.packs.emitters,
            "emitters_with_texture": self.packs.with_texture,
            "emitter_modes": counted(&self.packs.modes),
            "reference_kinds": counted(&self.packs.kinds),
            "kind4_indirect": self.packs.indirect,
            "kind4_negative_delta": self.packs.indirect_negative,
            "kind1_database": self.packs.database,
            "chains_walked": self.packs.chains,
            "chunks_walked": self.packs.chunks,
            "chunk_magics": self.packs.chunk_magics,
            "chains_without_pack": self.packs.without_pack,
        });
        let contents = serde_json::json!({
            "packs_parsed": self.packs.packs,
            "distinct_packs": self.packs.distinct_packs.len(),
            "elements": self.packs.elements,
            "sprite_records": self.packs.sprites,
            "loop_modes": self.packs.loop_modes,
            "frames_per_sequence": counted(&self.packs.frames),
            "render_passes": counted(&self.packs.passes),
            "elements_over_four_passes": self.packs.passes_over_four,
            "vu_parameter_disagreements": self.packs.vu_parameter_disagreements,
            "total_ticks_disagreements": self.packs.total_ticks_disagreements,
            "selected_elements": self.packs.selected,
            "id_equals_count": self.packs.id_equals_count,
            "id_out_of_range": self.packs.id_out_of_range,
            "divergence": divergence,
        });
        let mut merged = counts;
        if let (Some(target), serde_json::Value::Object(source)) =
            (merged.as_object_mut(), contents)
        {
            target.extend(source);
        }
        merged
    }

    fn json(&self, build: &serde_json::Value) -> serde_json::Value {
        let profile = "debug attach modifier data (morph), (reflect), (RGBA); prepare modifier/get need data pointer block walk; attach texture for the FISP container";
        let structure = serde_json::json!({
            "packages": self.packages,
            "absent_packages": self.absent_packages,
            "packages_with_tree": self.packages_with_tree,
            "packages_with_modifiers": self.packages_with_modifiers,
            "packages_with_sprite_packs": self.packages_with_packs,
            "fss_trees": self.trees,
            "modifier_nodes": self.modifier_nodes,
            "modifier_nodes_by_kind": self.nodes_by_kind,
            "modifier_band_by_type": self.modifier_band_by_type,
            "unresolved_modifier_segments": self.unresolved_segments,
            "non_idom_modifier_segments": self.non_idom_segments,
            "modifier_nodes_without_parent": self.parentless,
            "modifier_parents_without_fps": self.parent_not_mesh,
        });
        serde_json::json!({
            "build": build,
            "evidence_class": "model_modifier_and_fisp_structure_validation",
            "layout_profile": profile,
            "applied": false,
            "renderer_verified": false,
            "corpus": structure,
            "physique": {"modifiers": self.physiques},
            "refract": {"modifiers": self.refracts},
            "wave": {"modifiers": self.waves},
            "morph": self.morph_json(),
            "reflect": self.reflect_json(),
            "rgba": self.rgba_json(),
            "fisp": self.fisp_json(),
            "failures": self.failure_count,
            "failure_rows_listed": self.failures.len(),
            "failure_detail": self.failures,
        })
    }
}

fn bits(value: f32) -> String {
    format!("{:#010x}", value.to_bits())
}

fn absorb_modifiers(report: &mut Report, address: &str, package: &[u8]) {
    let segments = match chain::segments(package, SEGMENT_LIMIT) {
        Ok(segments) => segments,
        Err(error) => {
            report.fail(address, None, None, error.to_string());
            return;
        }
    };
    let limits = physique::ModifierLimits::default();
    let mut package_modifiers = 0u64;
    for fss in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let tree = match ssf::parse(fss, NODE_LIMIT, COMMAND_LIMIT) {
            Ok(tree) => tree,
            Err(error) => {
                report.fail(address, None, Some(fss.offset), error.to_string());
                continue;
            }
        };
        report.trees += 1;
        for node in &tree.nodes {
            let node_type = node.node_type();
            if (0x40..=0x4f).contains(&node_type) {
                *report
                    .modifier_band_by_type
                    .entry(format!("{node_type:#04x}"))
                    .or_default() += 1;
            }
        }
        let nodes = match model::modifier_nodes(&tree) {
            Ok(nodes) => nodes,
            Err(error) => {
                report.fail(address, None, Some(fss.offset), error.to_string());
                continue;
            }
        };
        for node in nodes {
            report.modifier_nodes += 1;
            package_modifiers += 1;
            let offset = node.segment_offset as usize;
            let Some(segment) = segments.iter().find(|segment| segment.offset == offset) else {
                report.unresolved_segments += 1;
                report.fail(
                    address,
                    Some(node.node),
                    Some(offset),
                    "modifier node names no segment".into(),
                );
                continue;
            };
            if segment.magic != *b"IDOM" {
                report.non_idom_segments += 1;
                report.fail(
                    address,
                    Some(node.node),
                    Some(offset),
                    format!("modifier segment magic {:?}", segment.magic),
                );
                continue;
            }
            if node.mesh_node.is_none() {
                report.parentless += 1;
            } else if !node.mesh_segment_offset.is_some_and(|mesh| {
                segments
                    .iter()
                    .any(|segment| segment.offset == mesh as usize && segment.magic == *b"FPS\0")
            }) {
                report.parent_not_mesh += 1;
            }
            let modifier = match model::parse_modifier(node.node_type, segment, limits) {
                Ok(modifier) => modifier,
                Err(error) => {
                    report.fail(address, Some(node.node), Some(offset), error.to_string());
                    continue;
                }
            };
            *report
                .nodes_by_kind
                .entry(modifier.kind().to_owned())
                .or_insert(0) += 1;
            if let Err(error) = absorb_one(report, &modifier, limits) {
                report.fail(address, Some(node.node), Some(offset), error);
            }
        }
    }
    if package_modifiers != 0 {
        report.packages_with_modifiers += 1;
    }
}

fn absorb_one(
    report: &mut Report,
    modifier: &model::Modifier<'_>,
    limits: physique::ModifierLimits,
) -> Result<(), String> {
    match modifier {
        model::Modifier::Physique(_) => report.physiques += 1,
        model::Modifier::Refract(_) => report.refracts += 1,
        model::Modifier::Wave(_) | model::Modifier::NormalWave(_) => report.waves += 1,
        model::Modifier::Morph(target) => {
            let morphs = &mut report.morphs;
            morphs.targets += 1;
            *morphs.ids.entry(target.id).or_insert(0) += 1;
            *morphs.submeshes.entry(target.selection.count).or_insert(0) += 1;
            if target.selection.dense() {
                morphs.dense += 1;
            }
            if target.unknown_10 != 0 {
                morphs.unknown_10_nonzero += 1;
            }
            if target.clamp_weight(target.initial) != target.initial {
                morphs.initial_outside_clamp += 1;
            }
            if target.initial_clamped() != 0.0 {
                morphs.initial_nonzero += 1;
            }
            *morphs
                .clamp_pairs
                .entry(format!("{},{}", bits(target.low), bits(target.high)))
                .or_insert(0) += 1;
            if (target.list_offset as usize) < 0x20 + target.selection.mask_bytes() {
                morphs.list_overlaps_mask += 1;
            }
            let selected = target.selection.selected().map_err(|e| e.to_string())?;
            let blocks = target.blocks(limits).map_err(|e| e.to_string())?;
            for (block, &submesh) in blocks.iter().zip(&selected) {
                morphs.blocks += 1;
                morphs.entries += u64::from(block.count);
                if block.index as usize != submesh {
                    morphs.index_disagreements += 1;
                }
                block
                    .morph_deltas(limits.entries)
                    .map_err(|e| e.to_string())?;
            }
        }
        model::Modifier::Reflect(reflect) => {
            let reflects = &mut report.reflects;
            reflects.modifiers += 1;
            reflects.records += reflect.selection.count as u64;
            if reflect.selection.dense() {
                reflects.dense += 1;
            }
            if reflect.unknown_0c != 0 {
                reflects.unknown_0c_nonzero += 1;
            }
            if (reflect.list_offset as usize) < 0x10 + reflect.selection.mask_bytes() {
                reflects.list_overlaps_mask += 1;
            }
            let selected = reflect.selection.selected().map_err(|e| e.to_string())?;
            reflects.covered += selected.len() as u64;
            for block in reflect.blocks(limits).map_err(|e| e.to_string())? {
                reflects.blocks += 1;
                reflects.entries += u64::from(block.count);
            }
        }
        model::Modifier::Rgba(rgba) => {
            let rgbas = &mut report.rgbas;
            rgbas.modifiers += 1;
            rgbas.records += rgba.selection.count as u64;
            if rgba.selection.dense() {
                rgbas.dense += 1;
            }
            if rgba.neutral() {
                rgbas.neutral += 1;
            } else {
                let quad: Vec<String> = rgba.initial.iter().copied().map(bits).collect();
                *rgbas.quads.entry(quad.join(",")).or_insert(0) += 1;
            }
            if rgba.unknown_18 != [0, 0] {
                rgbas.unknown_18_nonzero += 1;
            }
            if (rgba.list_offset as usize) < 0x20 + rgba.selection.mask_bytes() {
                rgbas.list_overlaps_mask += 1;
            }
            let selected = rgba.selection.selected().map_err(|e| e.to_string())?;
            rgbas.covered += selected.len() as u64;
            for block in rgba.blocks(limits).map_err(|e| e.to_string())? {
                rgbas.blocks += 1;
                rgbas.entries += u64::from(block.count);
            }
        }
    }
    Ok(())
}

fn absorb_packs(report: &mut Report, address: &str, package: &[u8]) {
    let Ok(segments) = chain::segments(package, SEGMENT_LIMIT) else {
        return;
    };
    let limits = fisp::Limits::default();
    let mut found = 0u64;
    for segment in segments
        .iter()
        .filter(|segment| segment.magic == fisp::EMITTER_MAGIC)
    {
        report.packs.emitters += 1;
        let texture = match fisp::emitter_texture(package, segment) {
            Ok(Some(texture)) => texture,
            Ok(None) => continue,
            Err(error) => {
                report.fail(address, None, Some(segment.offset), error.to_string());
                continue;
            }
        };
        report.packs.with_texture += 1;
        *report.packs.modes.entry(texture.mode).or_insert(0) += 1;
        *report
            .packs
            .kinds
            .entry(i64::from(texture.kind))
            .or_insert(0) += 1;
        match texture.source {
            fisp::PackSource::Database { .. } => {
                report.packs.database += 1;
                continue;
            }
            fisp::PackSource::Indirect { delta, .. } => {
                report.packs.indirect += 1;
                if delta < 0 {
                    report.packs.indirect_negative += 1;
                }
            }
            fisp::PackSource::Inline(_) => {}
        }
        let chain = match fisp::emitter_chain(package, &texture, limits) {
            Ok(Some(chain)) => chain,
            Ok(None) => continue,
            Err(error) => {
                report.fail(address, None, Some(segment.offset), error.to_string());
                continue;
            }
        };
        report.packs.chains += 1;
        report.packs.chunks += chain.chunks.len() as u64;
        for chunk in &chain.chunks {
            let magic: String = chunk
                .magic
                .iter()
                .map(|byte| {
                    if byte.is_ascii_graphic() {
                        char::from(*byte)
                    } else {
                        '.'
                    }
                })
                .collect();
            *report.packs.chunk_magics.entry(magic).or_insert(0) += 1;
        }
        let Some(offset) = chain.fisp else {
            report.packs.without_pack += 1;
            report.fail(
                address,
                None,
                Some(segment.offset),
                format!("no FISP chunk in the chain from {:#x}", chain.start),
            );
            continue;
        };
        let pack = match fisp::parse(package, offset, limits) {
            Ok(pack) => pack,
            Err(error) => {
                report.fail(address, None, Some(offset), error.to_string());
                continue;
            }
        };
        found += 1;
        report.packs.packs += 1;
        report
            .packs
            .distinct_packs
            .insert((address.to_owned(), offset));
        report.packs.elements += pack.elements.len() as u64;
        for element in &pack.elements {
            report.packs.sprites += element.sprites.len() as u64;
            *report
                .packs
                .loop_modes
                .entry(format!(
                    "{}:{}",
                    element.loop_mode.byte(),
                    element.loop_mode.name()
                ))
                .or_insert(0) += 1;
            *report.packs.frames.entry(element.frames).or_insert(0) += 1;
            *report.packs.passes.entry(element.passes).or_insert(0) += 1;
            if element.passes > 4 {
                report.packs.passes_over_four += 1;
            }
            if !matches!(element.vu_parameters_agree(), Ok(true)) {
                report.packs.vu_parameter_disagreements += 1;
            }
            let ticks = f32::from(element.total_ticks);
            if element.passes != 0
                && !matches!(element.pass_duration_ticks(0), Ok(sum) if sum == ticks)
            {
                report.packs.total_ticks_disagreements += 1;
            }
        }
        match pack.select(texture.texture_id) {
            fisp::Selection::Element(_) => report.packs.selected += 1,
            fisp::Selection::EngineOverread => {
                report.packs.id_equals_count += 1;
                report.fail(
                    address,
                    None,
                    Some(offset),
                    format!(
                        "element index {} equals the element count; the engine accepts this and \
reads one entry past the table",
                        texture.texture_id
                    ),
                );
            }
            fisp::Selection::OutOfRange(id) => {
                report.packs.id_out_of_range += 1;
                report.fail(
                    address,
                    None,
                    Some(offset),
                    format!("element index {id} outside {} elements", pack.count),
                );
            }
        }
    }
    if found != 0 {
        report.packages_with_packs += 1;
    }
}

pub fn corpus_check(game_path: &Path, output: Option<&Path>) -> Result<(), Box<dyn Error>> {
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let build = lycoris_formats::build::identify(source.as_ref())?;
    let mut center = DataCenter::load(source.as_ref(), DEFAULT_READ_LIMIT as usize)?;
    let mut vfs = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let mut report = Report::default();

    for entity in lycoris_formats::datacenter::entity_ids() {
        let Some(location) = lycoris_formats::datacenter::entity_lookup(entity) else {
            continue;
        };
        let size = match source.size(location.disk) {
            Ok(size) => size,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                report.fail(&location.disk.0.to_string(), None, None, error.to_string());
                continue;
            }
        };
        if size == 0 {
            continue;
        }
        let regions = match center.regions(entity, size) {
            Ok(regions) => regions,
            Err(error) => {
                report.fail(&location.disk.0.to_string(), None, None, error.to_string());
                continue;
            }
        };
        for region in regions.into_iter().filter(|region| region.kind == 0) {
            for entry in region.entries.into_iter().filter(|entry| entry.bytes != 0) {
                let address = format!("{}#0.{}/1~0", location.disk.0, entry.slot);
                let package = match address.parse().map_err(std::io::Error::other) {
                    Ok(parsed) => vfs.read(&parsed),
                    Err(error) => Err(error),
                };
                let package = match package {
                    Ok(package) => package,
                    Err(error) if vfs::is_absent(&error) => {
                        report.absent_packages += 1;
                        continue;
                    }
                    Err(error) => {
                        report.fail(&address, None, None, error.to_string());
                        continue;
                    }
                };
                report.packages += 1;
                let before = report.trees;
                absorb_modifiers(&mut report, &address, &package);
                if report.trees != before {
                    report.packages_with_tree += 1;
                }
                absorb_packs(&mut report, &address, &package);
                if report.packages.is_multiple_of(200) {
                    eprintln!(
                        "Scanned {} model packages, {} modifiers, {} sprite packs; Ctrl+C cancels",
                        report.packages, report.modifier_nodes, report.packs.packs
                    );
                }
            }
        }
    }

    source.validate_revision(&revision)?;
    let json = report.json(&serde_json::to_value(&build)?);
    match output {
        Some(path) => {
            std::fs::write(path, serde_json::to_string_pretty(&json)?)?;
            eprintln!("Wrote {}", path.display());
        }
        None => println!("{json}"),
    }
    if report.failure_count != 0 {
        return Err("modifier corpus contains failures; see the JSON report".into());
    }
    Ok(())
}
