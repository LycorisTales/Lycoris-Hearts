//! Structural draw-list comparison against the frozen legacy baseline.
//!
//! `render_baseline.json` in the legacy tree records, per model, the fields of
//! the draw list that need no GPU: name, node index, blend, bucket, texture id,
//! triangle count, `inherits_state`, `textured` and the sum of the vertex
//! colour columns. This command rebuilds that list with
//! `lycoris_render::scene` and compares it item by item.
//!
//! **The baseline is a change detector, not a correctness oracle.** It records
//! what the legacy renderer did when a human last looked. Where the Rust result
//! differs because the legacy relied on a dict iteration order or on an
//! unevidenced depth, the difference is reported as such; the Rust side is not
//! adjusted to match, and the baseline is never rewritten from here.
//!
//! The supplied baseline is read without modification.
use lycoris_formats::{
    chain, fas,
    source::{DEFAULT_READ_LIMIT, open_source},
    ssf, vfs,
};
use lycoris_render::{
    paint::DrawItem,
    pose::ScenePose,
    scene::{self, ScenePreparation},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, error::Error, fs, path::Path};

/// Chain traversal budget. A package needing more is a finding.
const SEGMENT_LIMIT: usize = 4096;
/// The legacy stored `round(sum, 3)`, so any value within half of the last
/// stored place agrees. Colour sums are exact multiples of `1/128`, well
/// outside this band, so the tolerance cannot hide a real difference — it only
/// absorbs the two languages' different half-way rounding.
const COLOUR_SUM_TOLERANCE: f64 = 5.05e-4;
/// Mismatching items kept verbatim per model; the counts are always exact.
const EXAMPLE_LIMIT: usize = 8;

#[derive(Debug, Default)]
struct FieldCounts {
    map: BTreeMap<&'static str, usize>,
}

impl FieldCounts {
    fn note(&mut self, field: &'static str) {
        *self.map.entry(field).or_insert(0) += 1;
    }
    fn to_json(&self) -> Value {
        Value::Object(
            self.map
                .iter()
                .map(|(field, count)| ((*field).to_string(), json!(count)))
                .collect(),
        )
    }
}

fn text(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

fn integer(value: Option<&Value>) -> Option<i64> {
    value.and_then(Value::as_i64)
}

/// Compare one legacy row against one Rust item, returning the fields that
/// differ and the fields that could not be compared at all.
fn compare_item(
    row: &[Value],
    item: &DrawItem,
    counts: &mut FieldCounts,
    skipped: &mut FieldCounts,
) -> Vec<String> {
    let mut differences = Vec::new();
    let mut note = |field: &'static str, expected: String, actual: String| {
        counts.note(field);
        differences.push(format!("{field}: legacy {expected}, rust {actual}"));
    };
    match (text(row.first()), item.name.as_deref()) {
        (Some(expected), Some(actual)) if expected != actual => {
            note("name", format!("{expected:?}"), format!("{actual:?}"));
        }
        (Some(_), None) => skipped.note("name"),
        _ => {}
    }
    if let Some(expected) = integer(row.get(1))
        && expected != i64::from(item.node_index)
    {
        note("node", expected.to_string(), item.node_index.to_string());
    }
    if let Some(expected) = text(row.get(2))
        && expected != item.blend.name()
    {
        note("blend", expected.to_string(), item.blend.name().to_string());
    }
    if let Some(expected) = integer(row.get(3))
        && expected != i64::from(item.bucket)
    {
        note("bucket", expected.to_string(), item.bucket.to_string());
    }
    // The legacy column is `-1` for "the mesh resolved some texture" and null
    // for none: its `_texture_id` helper never found an integer id on a
    // Texture, and its `texture_by_id` falls back to the first entry when the
    // stored id matches nothing. So only presence is comparable, and presence
    // is what is compared.
    let expected_texture = row.get(4).is_some_and(|value| !value.is_null());
    if expected_texture != item.texture.is_some() {
        note(
            "texture_present",
            expected_texture.to_string(),
            item.texture.is_some().to_string(),
        );
    }
    if let Some(expected) = integer(row.get(5))
        && expected != i64::from(item.triangles)
    {
        note(
            "triangles",
            expected.to_string(),
            item.triangles.to_string(),
        );
    }
    if let Some(expected) = row.get(6).and_then(Value::as_bool)
        && expected != item.inherits_state
    {
        note(
            "inherits_state",
            expected.to_string(),
            item.inherits_state.to_string(),
        );
    }
    if let Some(expected) = row.get(7).and_then(Value::as_bool)
        && expected != item.textured
    {
        note("textured", expected.to_string(), item.textured.to_string());
    }
    if let Some(expected) = row.get(8).and_then(Value::as_f64)
        && (expected - item.colour_sum).abs() > COLOUR_SUM_TOLERANCE
    {
        note(
            "colour_sum",
            format!("{expected}"),
            format!("{}", item.colour_sum),
        );
    }
    differences
}

/// The animation an entry poses, and the frame it poses it at.
///
/// `render_baseline.py`'s `MODELS` table carries `(label, model path,
/// animation path, frame)` and `structural()` passes the animation column
/// straight to `lycoris_anim.load_animation(vfs, anim_path)` and the frame to
/// `lycoris_anim.sample` — the same string it also hands
/// `model_viewer.py --anim`. So the column **is** the VFS address; nothing is
/// resolved from the entity id. For all eight animated entries it is
/// `<entity>#5.1/2`.
fn animation_of(entry: &Value) -> Option<(String, f32)> {
    let animation = entry.get("anim").and_then(Value::as_str)?;
    let frame = entry
        .get("frame")
        .and_then(Value::as_f64)
        .unwrap_or_default();
    Some((animation.to_owned(), frame as f32))
}

/// Why an unposed build cannot be compared against a posed baseline row.
fn unsampled_reason(address: &str, frame: f32) -> String {
    format!(
        "legacy entry samples animation {address} at frame {frame}; this check builds the \
         stored pose, so posed colour and alpha rates (colour_sum) and posed visibility \
         (item_count) are not comparable. Re-run with --animate."
    )
}

/// One model's build: the paint list plus, when it was posed, what the pose
/// could not answer.
struct Built {
    prepared: ScenePreparation,
    pose_diagnostics: Vec<String>,
    unbound_tracks: usize,
    refused_channels: usize,
    tracks: usize,
}

fn build_model(
    vfs: &mut vfs::Vfs<'_>,
    address: &str,
    options: &scene::BuildOptions,
    animation: Option<(&str, f32)>,
) -> Result<Built, Box<dyn Error>> {
    let package = vfs.read(&address.parse()?)?;
    let segments = chain::segments(&package, SEGMENT_LIMIT)?;
    let Some((animation_address, frame)) = animation else {
        return Ok(Built {
            prepared: scene::build_package(&package, &segments, options)?,
            pose_diagnostics: Vec::new(),
            unbound_tracks: 0,
            refused_channels: 0,
            tracks: 0,
        });
    };
    let tree_segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or("model package carries no FSS tree to pose")?;
    let tree = ssf::parse(tree_segment, 65536, 65536)?;
    let animation_package = vfs.read(&animation_address.parse()?)?;
    let decoded = fas::parse(&animation_package, SEGMENT_LIMIT, fas::Limits::default())?
        .ok_or("animation package carries no HFAS header")?;

    let pose = ScenePose::sample(&tree, tree_segment.offset, &decoded, frame, false)?;
    let unbound = pose
        .bindings()
        .iter()
        .filter(|binding| binding.node.is_none())
        .count();
    Ok(Built {
        prepared: scene::build_package_posed(&package, &segments, options, &pose)?,
        pose_diagnostics: pose
            .diagnostics()
            .iter()
            .map(|diagnostic| {
                format!(
                    "track {:?} channel {:?} type {:?}: {}",
                    diagnostic.track, diagnostic.channel, diagnostic.type_id, diagnostic.message
                )
            })
            .collect(),
        unbound_tracks: unbound,
        refused_channels: pose.refusals(),
        tracks: pose.bindings().len(),
    })
}

pub fn baseline_check(
    game_path: &Path,
    baseline: &Path,
    output: Option<&Path>,
    animate: bool,
) -> Result<(), Box<dyn Error>> {
    let raw = fs::read(baseline)?;
    let parsed: Value = serde_json::from_slice(&raw)?;
    let models = parsed
        .get("models")
        .and_then(Value::as_object)
        .ok_or("baseline has no models object")?;
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let build = lycoris_formats::build::identify(source.as_ref())?;
    let mut vfs = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);

    let options = scene::BuildOptions {
        specified_camera: if animate { Some(false) } else { None },
        ..scene::BuildOptions::default()
    };

    let mut reports = Vec::new();
    let mut matched_models = 0usize;
    let mut mismatched_models = 0usize;
    let mut unsupported_models = 0usize;
    let mut failed_models = 0usize;
    let mut items_compared = 0usize;
    let mut items_matched = 0usize;
    let mut totals = FieldCounts::default();

    // serde_json preserves the file's own key order only with a feature this
    // workspace does not enable, so the map is already sorted; iterate it
    // explicitly rather than relying on any incidental order.
    for (label, entry) in models {
        let address = entry
            .get("path")
            .and_then(Value::as_str)
            .ok_or("baseline entry has no path")?;
        let rows: Vec<&Vec<Value>> = entry
            .get("items")
            .and_then(Value::as_array)
            .ok_or("baseline entry has no items")?
            .iter()
            .filter_map(Value::as_array)
            .collect();
        let animation = animation_of(entry);
        // An entry naming an animation is only "unsupported for want of a
        // pose" when this run did not sample one.
        let unsampled = animation
            .as_ref()
            .filter(|_| !animate)
            .map(|(address, frame)| unsampled_reason(address, *frame));
        let mut reasons: Vec<String> = unsampled.iter().cloned().collect();
        let mut report = json!({
            "label": label,
            "path": address,
            "legacy_items": rows.len(),
        });
        if let Some((animation_address, frame)) = &animation {
            report["animation"] = json!(animation_address);
            report["frame"] = json!(frame);
            report["posed"] = json!(animate);
        }

        let built = build_model(
            &mut vfs,
            address,
            &options,
            animation
                .as_ref()
                .filter(|_| animate)
                .map(|(address, frame)| (address.as_str(), *frame)),
        );
        let Built {
            prepared,
            pose_diagnostics,
            unbound_tracks,
            refused_channels,
            tracks,
        } = match built {
            Ok(built) => built,
            Err(error) => {
                failed_models += 1;
                report["status"] = json!("error");
                report["error"] = json!(error.to_string());
                reports.push(report);
                continue;
            }
        };
        if animation.is_some() && animate {
            report["tracks"] = json!(tracks);
            report["unbound_tracks"] = json!(unbound_tracks);
            report["refused_channels"] = json!(refused_channels);
            report["raised_by_pose"] = json!(prepared.raised_by_pose.len());
            report["pose_diagnostics"] = json!(pose_diagnostics);
        }

        let mut counts = FieldCounts::default();
        let mut skipped = FieldCounts::default();
        let mut examples = Vec::new();
        let paired = rows.len().min(prepared.list.items.len());
        for (index, (row, item)) in rows.iter().zip(&prepared.list.items).enumerate() {
            items_compared += 1;
            let differences = compare_item(row, item, &mut counts, &mut skipped);
            if differences.is_empty() {
                items_matched += 1;
            } else if examples.len() < EXAMPLE_LIMIT {
                examples.push(json!({
                    "index": index,
                    "legacy_name": text(row.first()),
                    "rust_name": item.name,
                    "differences": differences,
                }));
            }
        }
        if rows.len() != prepared.list.items.len() {
            counts.note("item_count");
        }
        // What an unsupported reason is allowed to explain away, named per
        // model rather than assumed: posed colour and alpha rates move
        // colour_sum, and posed visibility can un-hide a node the stored value
        // hides — but only when this build actually hid one.
        let mut covered: Vec<&'static str> = Vec::new();
        if unsampled.is_some() {
            covered.push("colour_sum");
            if !prepared.hidden_at_spawn.is_empty() && prepared.list.items.len() < rows.len() {
                covered.push("item_count");
                reasons.push(format!(
                    "{} node(s) are hidden at spawn by their stored visibility and the legacy \
                     animation raises them; {} of {} legacy items are therefore absent here",
                    prepared.hidden_at_spawn.len(),
                    rows.len() - prepared.list.items.len(),
                    rows.len()
                ));
            }
        }
        let unexplained = counts.map.keys().any(|field| !covered.contains(field));
        let status = if counts.map.is_empty() {
            matched_models += 1;
            "matched"
        } else if unexplained {
            mismatched_models += 1;
            "mismatched"
        } else {
            unsupported_models += 1;
            "unsupported"
        };
        for (field, count) in &counts.map {
            *totals.map.entry(field).or_insert(0) += count;
        }
        report["status"] = json!(status);
        report["unsupported_reasons"] = json!(reasons);
        report["rust_items"] = json!(prepared.list.items.len());
        report["paired_items"] = json!(paired);
        report["field_mismatches"] = counts.to_json();
        report["fields_not_compared"] = skipped.to_json();
        report["examples"] = Value::Array(examples);
        report["hidden_at_spawn"] = json!(prepared.hidden_at_spawn.len());
        report["diagnostics"] = Value::Array(
            prepared
                .diagnostics
                .iter()
                .take(EXAMPLE_LIMIT)
                .map(|diagnostic| {
                    json!({
                        "node": diagnostic.node_index,
                        "record": diagnostic.record_index,
                        "message": diagnostic.message,
                    })
                })
                .collect(),
        );
        report["diagnostic_count"] = json!(prepared.diagnostics.len());
        reports.push(report);
    }

    let document = json!({
        "check": "render-baseline-check",
        "source": {
            "path": game_path.display().to_string(),
            "build": format!("{:?}", build.build),
            "product_code": build.product_code,
            "save_namespace": build.save_namespace,
            "build_evidence_sites": build.evidence.len(),
            "revision_files": match &revision {
                lycoris_formats::revision::SourceRevision::Iso(_) => 1,
                lycoris_formats::revision::SourceRevision::Folder { files, .. } => files.len(),
            },
        },
        "baseline": {
            "path": baseline.display().to_string(),
            "bytes": raw.len(),
        },
        // The reference configuration this comparison assumes. Every one
        // of these changes the record set or a record's fields.
        "configuration": {
            "include_shadow": options.include_shadow,
            "include_effects": options.include_effects,
            "specified_camera": options.specified_camera,
            "runtime_bucket": options.runtime_bucket,
            "extend_transparent": options.extend_transparent,
            "sphere": format!("{:?}", options.sphere),
            "unnamed_alpha": format!("{:?}", options.unnamed_alpha),
            "pinned_background": "33,36,43",
            "pose": if animate {
                "the baseline entry's own anim/frame, sampled and applied statically: set visibility, the renderer object+0x570 colour/alpha rate and the rgba modifier quad, plus node transforms. No blending, no play table"
            } else {
                "stored; no animation sampled"
            },
        },
        "totals": {
            "models": models.len(),
            "matched_models": matched_models,
            "mismatched_models": mismatched_models,
            "unsupported_models": unsupported_models,
            "failed_models": failed_models,
            "items_compared": items_compared,
            "items_matched": items_matched,
            "field_mismatches": totals.to_json(),
        },
        "models": reports,
    });
    let text = serde_json::to_string_pretty(&document)?;
    match output {
        Some(path) => {
            if path.exists() {
                return Err(format!("{} already exists", path.display()).into());
            }
            fs::write(path, text)?;
            println!("wrote {}", path.display());
        }
        None => println!("{text}"),
    }
    println!(
        "models {} matched, {} mismatched, {} unsupported, {} failed; items {}/{} matched",
        matched_models,
        mismatched_models,
        unsupported_models,
        failed_models,
        items_matched,
        items_compared
    );
    Ok(())
}
