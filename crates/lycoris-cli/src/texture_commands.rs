use lycoris_formats::{
    chain::{self, Segment},
    datacenter::{self, DataCenter},
    fis,
    kods::Kods,
    palette_morph, slz,
    source::{DEFAULT_READ_LIMIT, open_source},
    texture::{self, ImageReference},
};
use std::{collections::BTreeMap, error::Error, path::Path};

const SEGMENT_LIMIT: usize = 4096;
const DECODE_LIMIT: usize = 64 * 1024 * 1024;
const SLZ_BLOCK_LIMIT: usize = 1024;
const CONTAINER_DEPTH: usize = 3;
const TEXTURE_LIMIT: usize = 65536;
const IMAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_PIXELS: usize = 16 * 1024 * 1024;
const FAILURE_ROWS: usize = 400;

/// PS2 alpha distribution. 0x80 is the GS's 1.0; anything above it is
/// over-bright and cannot survive a host 0..255 expansion unchanged.
#[derive(Default)]
struct Alpha {
    total: u64,
    zero: u64,
    translucent: u64,
    opaque: u64,
    over_bright: u64,
}
impl Alpha {
    fn add(&mut self, alpha: u8) {
        self.total += 1;
        match alpha {
            0 => self.zero += 1,
            1..=0x7f => self.translucent += 1,
            0x80 => self.opaque += 1,
            _ => self.over_bright += 1,
        }
    }
    fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "values": self.total,
            "zero": self.zero,
            "below_opaque": self.translucent,
            "opaque_0x80": self.opaque,
            "over_bright_above_0x80": self.over_bright,
        })
    }
}

fn counts(map: &BTreeMap<u16, usize>) -> BTreeMap<String, usize> {
    map.iter()
        .map(|(key, count)| (format!("{key:#x}"), *count))
        .collect()
}

#[derive(Default)]
struct Report {
    packages: usize,
    packages_by_origin: BTreeMap<&'static str, usize>,
    /// SLZ/SLE members whose stream outruns their buffer: decoded from bytes
    /// the console never loaded (`slz::stream_runs_past`), so not checked.
    streams_past_buffer: usize,
    fps_segments: usize,
    texture_entries: usize,
    texture_kinds: BTreeMap<i16, usize>,
    images: usize,
    images_by_psm: BTreeMap<u16, usize>,
    special_upload_images: BTreeMap<u16, usize>,
    linear_images: BTreeMap<u16, usize>,
    clut_entries: BTreeMap<u16, usize>,
    clut_variants: BTreeMap<usize, usize>,
    csa_selected_images: usize,
    csa_ignored_images: usize,
    stored_clut_block_zero: usize,
    stored_clut_block_nonzero: BTreeMap<u16, usize>,
    palette_entries: u64,
    palette_alpha: Alpha,
    direct_images: usize,
    direct_pixels: u64,
    direct_alpha: Alpha,
    rgb24_images: usize,
    unsupported_psm_images: BTreeMap<u16, usize>,
    decode_failures: BTreeMap<String, usize>,

    packages_with_palette_morph: usize,
    palette_morph_records: usize,
    palette_morph_first_for_slot: usize,
    palette_morph_accumulating: usize,
    palette_morph_below_epsilon: usize,
    palette_morph_at_or_below_epsilon_accumulating: usize,
    palette_morph_non_finite_parameters: usize,
    overridden_cluts: usize,
    unchanged_overrides: usize,
    override_entries_written: u64,
    override_entries_past_storage: u64,
    override_changed_entries: u64,
    override_non_finite_lanes: u64,
    unresolved_override_slots: BTreeMap<String, usize>,

    failure_count: usize,
    failures: Vec<serde_json::Value>,
}

impl Report {
    fn fail(&mut self, origin: &'static str, address: &str, at: Option<usize>, error: String) {
        self.failure_count += 1;
        if self.failures.len() < FAILURE_ROWS {
            self.failures.push(serde_json::json!({
                "origin": origin,
                "address": address,
                "segment_offset": at,
                "error": error,
            }));
        }
    }

    fn absorb_segment(&mut self, package: &[u8], segment: &Segment<'_>) -> Result<(), String> {
        self.fps_segments += 1;
        let list = texture::entries(package, segment, TEXTURE_LIMIT).map_err(|e| e.to_string())?;
        for entry in &list {
            self.texture_entries += 1;
            *self.texture_kinds.entry(entry.kind).or_insert(0) += 1;
            let ImageReference::ClutHeader { package_offset } = entry.image else {
                continue;
            };
            let Some(start) = package_offset.checked_sub(16) else {
                *self
                    .decode_failures
                    .entry("FIS reference underflow".into())
                    .or_insert(0) += 1;
                continue;
            };
            match fis::parse(package, start, IMAGE_BYTES) {
                Err(error) => {
                    *self.decode_failures.entry(error.to_string()).or_insert(0) += 1;
                }
                Ok(image) => self.absorb_image(package, &image),
            }
        }
        self.absorb_palette_morph(package, segment)
    }

    fn absorb_image(&mut self, package: &[u8], image: &fis::Image<'_>) {
        self.images += 1;
        *self.images_by_psm.entry(image.psm).or_insert(0) += 1;
        if image.flags & 0x2000 != 0 {
            *self.special_upload_images.entry(image.psm).or_insert(0) += 1;
        } else {
            *self.linear_images.entry(image.psm).or_insert(0) += 1;
        }
        if let Err(error) = image.validate_pixel_size() {
            *self.decode_failures.entry(error.to_string()).or_insert(0) += 1;
            return;
        }
        match image.psm {
            0x13 | 0x14 => {
                *self.clut_entries.entry(image.clut_entries).or_insert(0) += 1;
                match image.stored_clut_block(package) {
                    Ok(0) => self.stored_clut_block_zero += 1,
                    Ok(block) => *self.stored_clut_block_nonzero.entry(block).or_insert(0) += 1,
                    Err(error) => {
                        *self.decode_failures.entry(error.to_string()).or_insert(0) += 1;
                    }
                }
                match image.clut_selection() {
                    Err(error) => {
                        *self.decode_failures.entry(error.to_string()).or_insert(0) += 1;
                        return;
                    }
                    Ok(selection) => {
                        *self.clut_variants.entry(selection.variants).or_insert(0) += 1;
                        if selection.csa_selected {
                            self.csa_selected_images += 1;
                        } else {
                            self.csa_ignored_images += 1;
                        }
                    }
                }
                match image.palettes_from_upload(package, 16) {
                    Err(error) => {
                        *self.decode_failures.entry(error.to_string()).or_insert(0) += 1;
                    }
                    Ok(palettes) => {
                        for colour in palettes.iter().flatten() {
                            self.palette_entries += 1;
                            self.palette_alpha.add(colour[3]);
                        }
                    }
                }
            }
            0 => match image.direct_rgba(package, MAX_PIXELS) {
                Err(error) => {
                    *self.decode_failures.entry(error.to_string()).or_insert(0) += 1;
                }
                Ok(decoded) => {
                    self.direct_images += 1;
                    for pixel in &decoded.pixels {
                        self.direct_pixels += 1;
                        self.direct_alpha.add(pixel[3]);
                    }
                }
            },
            // PSMCT24 alpha comes from the environment's TEXA, not from storage.
            1 => self.rgb24_images += 1,
            psm => *self.unsupported_psm_images.entry(psm).or_insert(0) += 1,
        }
    }

    fn absorb_palette_morph(
        &mut self,
        package: &[u8],
        segment: &Segment<'_>,
    ) -> Result<(), String> {
        let limits = palette_morph::Limits::default();
        let records = palette_morph::records(segment, limits.records).map_err(|e| e.to_string())?;
        if records.is_empty() {
            return Ok(());
        }
        self.packages_with_palette_morph += 1;
        for record in &records {
            self.palette_morph_records += 1;
            let parameter = record.parameter();
            if !parameter.is_finite() {
                self.palette_morph_non_finite_parameters += 1;
            }
            if record.first_for_slot {
                self.palette_morph_first_for_slot += 1;
                if parameter < palette_morph::MORPH_EPSILON {
                    self.palette_morph_below_epsilon += 1;
                }
            } else {
                self.palette_morph_accumulating += 1;
                if parameter <= palette_morph::MORPH_EPSILON {
                    self.palette_morph_at_or_below_epsilon_accumulating += 1;
                }
            }
        }
        for row in
            palette_morph::package_overrides(package, segment, limits).map_err(|e| e.to_string())?
        {
            match row.unresolved {
                Some(reason) => *self.unresolved_override_slots.entry(reason).or_insert(0) += 1,
                None => {
                    self.overridden_cluts += 1;
                    if row.changed_entries == 0 {
                        self.unchanged_overrides += 1;
                    }
                    self.override_changed_entries += row.changed_entries as u64;
                    self.override_entries_written += row.applied.entries_written as u64;
                    self.override_entries_past_storage += row.applied.entries_past_storage as u64;
                    self.override_non_finite_lanes += row.applied.non_finite_lanes as u64;
                }
            }
        }
        Ok(())
    }

    fn json(&self, build: &serde_json::Value) -> serde_json::Value {
        // Assembled in parts: one literal this wide exceeds the macro's
        // recursion limit, and widening the crate limit is not this file's call.
        let mut root = serde_json::Map::new();
        for part in [self.header(build), self.image_json(), self.morph_json()] {
            if let serde_json::Value::Object(map) = part {
                root.extend(map);
            }
        }
        serde_json::Value::Object(root)
    }
    fn header(&self, build: &serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "build": build,
            "evidence_class": "fis_texture_clut_palette_corpus",
            "decode_profile": "init texture page preload (PSMT8 CLD=2 CSA=0), PSMT4 draw CSA insert, PSMT8 selector ignored, palette-morph table payload+0x4C via add spf texture animation and set texture",
            "alpha_scale": "GS stored bytes; 0x80 is 1.0 and no host expansion was applied",
            "packages": self.packages,
            "packages_by_origin": self.packages_by_origin,
            "streams_past_buffer": self.streams_past_buffer,
            "failures": self.failure_count,
            "failure_rows_listed": self.failures.len(),
            "failure_detail": self.failures,
            "renderer_verified": false,
            "console_pixel_verified": false,
        })
    }
    fn image_json(&self) -> serde_json::Value {
        serde_json::json!({
            "fps_segments": self.fps_segments,
            "texture_entries": self.texture_entries,
            "texture_kinds": self.texture_kinds.iter()
                .map(|(kind, count)| (kind.to_string(), *count)).collect::<BTreeMap<_, _>>(),
            "images": self.images,
            "images_by_psm": counts(&self.images_by_psm),
            "special_upload_images_by_psm": counts(&self.special_upload_images),
            "linear_images_by_psm": counts(&self.linear_images),
            "declared_clut_entries": counts(&self.clut_entries),
            "clut_variants": self.clut_variants.iter()
                .map(|(v, count)| (v.to_string(), *count)).collect::<BTreeMap<_, _>>(),
            "images_whose_draw_inserts_csa": self.csa_selected_images,
            "images_whose_draw_ignores_csa": self.csa_ignored_images,
            "stored_clut_bitbltbuf_block_zero": self.stored_clut_block_zero,
            "stored_clut_bitbltbuf_block_nonzero": counts(&self.stored_clut_block_nonzero),
            "palette_entries": self.palette_entries,
            "palette_alpha": self.palette_alpha.json(),
            "direct_psmct32_images": self.direct_images,
            "direct_psmct32_pixels": self.direct_pixels,
            "direct_psmct32_alpha": self.direct_alpha.json(),
            "psmct24_images": self.rgb24_images,
            "unsupported_psm_images": counts(&self.unsupported_psm_images),
            "image_decode_failures": self.decode_failures,
        })
    }
    fn morph_json(&self) -> serde_json::Value {
        serde_json::json!({
            "packages_with_palette_morph": self.packages_with_palette_morph,
            "palette_morph_records": self.palette_morph_records,
            "palette_morph_first_record_for_slot": self.palette_morph_first_for_slot,
            "palette_morph_accumulating_records": self.palette_morph_accumulating,
            "palette_morph_first_records_below_epsilon": self.palette_morph_below_epsilon,
            "palette_morph_accumulating_records_that_do_nothing":
                self.palette_morph_at_or_below_epsilon_accumulating,
            "palette_morph_non_finite_parameters": self.palette_morph_non_finite_parameters,
            "overridden_fis_cluts": self.overridden_cluts,
            "overrides_leaving_storage_unchanged": self.unchanged_overrides,
            "override_entries_written": self.override_entries_written,
            "override_entries_past_clut_storage": self.override_entries_past_storage,
            "override_changed_entries": self.override_changed_entries,
            "override_non_finite_float_lanes": self.override_non_finite_lanes,
            "unresolved_override_slots": self.unresolved_override_slots,
        })
    }
}

/// One container level: a Kods table, an SLZ/SLE chain, or a package chain.
fn scan(report: &mut Report, origin: &'static str, address: &str, data: &[u8], depth: usize) {
    if depth >= CONTAINER_DEPTH || data.len() < 4 {
        return;
    }
    if data.get(..4) == Some(b"Kods") {
        let Ok(table) = Kods::parse(data, 0) else {
            return;
        };
        for slot in 0..table.count {
            let Ok(Some(start)) = table.internal_address(slot) else {
                continue;
            };
            let Some(tail) = data.get(start..) else {
                continue;
            };
            scan(
                report,
                origin,
                &format!("{address}/{slot}"),
                tail,
                depth + 1,
            );
        }
        return;
    }
    if matches!(data.get(..3), Some(b"SLZ") | Some(b"SLE")) {
        if slz::stream_runs_past(data, SLZ_BLOCK_LIMIT) {
            report.streams_past_buffer += 1;
            return;
        }
        match slz::decode_chain(data, DECODE_LIMIT, SLZ_BLOCK_LIMIT) {
            Ok(blocks) => {
                for (index, block) in blocks.iter().enumerate() {
                    scan(
                        report,
                        origin,
                        &format!("{address}~{index}"),
                        block,
                        depth + 1,
                    );
                }
            }
            Err(error) => report.fail(origin, address, None, error.to_string()),
        }
        return;
    }
    let Ok(segments) = chain::segments(data, SEGMENT_LIMIT) else {
        return;
    };
    let mut counted = false;
    for segment in segments.iter().filter(|s| &s.magic == b"FPS\0") {
        if !counted {
            counted = true;
            report.packages += 1;
            *report.packages_by_origin.entry(origin).or_insert(0) += 1;
        }
        if let Err(error) = report.absorb_segment(data, segment) {
            report.fail(origin, address, Some(segment.offset), error);
        }
    }
}

pub fn run(game_path: &Path, output: Option<&Path>) -> Result<(), Box<dyn Error>> {
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let build = lycoris_formats::build::identify(source.as_ref())?;
    let mut center = DataCenter::load(source.as_ref(), DEFAULT_READ_LIMIT as usize)?;
    let mut report = Report::default();
    let mut entries = 0usize;
    let mut maps = 0usize;

    for entity in datacenter::entity_ids() {
        let Some(location) = datacenter::entity_lookup(entity) else {
            continue;
        };
        let size = match source.size(location.disk) {
            Ok(size) => size,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                report.fail("entity", &location.disk.0.to_string(), None, e.to_string());
                continue;
            }
        };
        if size == 0 {
            continue;
        }
        let regions = match center.regions(entity, size) {
            Ok(regions) => regions,
            Err(e) => {
                report.fail("entity", &location.disk.0.to_string(), None, e.to_string());
                continue;
            }
        };
        for region in regions {
            for entry in region.entries.iter().filter(|e| e.bytes != 0) {
                let address = format!("{}#{}.{}", location.disk.0, region.kind, entry.slot);
                if entry.bytes > DEFAULT_READ_LIMIT {
                    report.fail(
                        "entity",
                        &address,
                        None,
                        "datacenter entry exceeds the read budget".into(),
                    );
                    continue;
                }
                let data = match source.read_range(location.disk, entry.offset, entry.bytes) {
                    Ok(data) => data,
                    Err(e) => {
                        report.fail("entity", &address, None, e.to_string());
                        continue;
                    }
                };
                scan(&mut report, "entity", &address, &data, 0);
                entries += 1;
                if entries.is_multiple_of(500) {
                    eprintln!(
                        "Scanned {entries} datacenter entries, {} FIS images; Ctrl+C cancels",
                        report.images
                    );
                }
            }
        }
    }

    for map in 0..1000u32 {
        let file = match datacenter::map_file(source.as_ref(), map) {
            Ok(Some(file)) => file,
            Ok(None) => continue,
            Err(e) => {
                report.fail("map", &map.to_string(), None, e.to_string());
                continue;
            }
        };
        if file.bytes == 0 || file.bytes > DEFAULT_READ_LIMIT {
            continue;
        }
        let address = file.disk.0.to_string();
        let data = match source.read_range(file.disk, 0, file.bytes) {
            Ok(data) => data,
            Err(e) => {
                report.fail("map", &address, None, e.to_string());
                continue;
            }
        };
        scan(&mut report, "map", &address, &data, 0);
        maps += 1;
        if maps.is_multiple_of(200) {
            eprintln!(
                "Scanned {maps} map archives, {} FIS images; Ctrl+C cancels",
                report.images
            );
        }
    }

    source.validate_revision(&revision)?;
    let json = report.json(&serde_json::to_value(&build)?);
    match output {
        Some(path) => {
            std::fs::write(path, serde_json::to_string(&json)?)?;
            eprintln!("Wrote {}", path.display());
        }
        None => println!("{json}"),
    }
    if report.failure_count != 0 {
        return Err("texture corpus contains failures; see the JSON report".into());
    }
    Ok(())
}
