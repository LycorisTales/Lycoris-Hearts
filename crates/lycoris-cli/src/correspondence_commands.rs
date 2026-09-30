use lycoris_assets::{
    assembly,
    transform::{self, ScaleFlagMode},
};
use lycoris_formats::{
    chain, model,
    source::{DEFAULT_READ_LIMIT, open_source},
    ssf, vfs,
};
use lycoris_render::{paint::BoundingSphere, scene};
use lycoris_validation::correspondence::{
    self, CameraDescription, DisplacementMeasurement, InspectionCamera, Landmark, LandmarkSet,
};
use std::{collections::BTreeMap, error::Error, io};

/// Chain traversal budget, matching `scene_commands`.
const SEGMENT_LIMIT: usize = 4096;
/// Node budget for a tree walk, matching `assembly::prepare`.
const NODE_LIMIT: usize = 65536;

/// The landmark list and the bounds the inspection camera is framed from.
pub struct SceneLandmarks {
    pub set: LandmarkSet,
    pub centre: [f64; 3],
    pub extent: f64,
}

pub fn scene_landmarks(package: &[u8], model: &str) -> io::Result<SceneLandmarks> {
    let segments = chain::segments(package, SEGMENT_LIMIT)?;
    let trees: Vec<_> = segments
        .iter()
        .filter(|segment| segment.magic == *b"FSS\0")
        .collect();
    let [tree_segment] = trees.as_slice() else {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "landmark_export_needs_one_tree: {model} holds {} FSS trees, and a draw item names a node index without naming its tree, so a landmark id would be ambiguous",
                trees.len()
            ),
        ));
    };
    let tree = ssf::parse(tree_segment, NODE_LIMIT, NODE_LIMIT)?;
    let root = transform::translated_root([0.0; 3])?;
    let matrices = transform::evaluate_tree(&tree, root, ScaleFlagMode::ForceInherit, NODE_LIMIT)?;

    // The authored sphere per node, from the render crate's own scene build.
    // Every record of a node shares it, so the map keeps the first.
    let prepared = scene::build_package(package, &segments, &scene::BuildOptions::default())?;
    let mut spheres: BTreeMap<u32, BoundingSphere> = BTreeMap::new();
    for item in &prepared.list.items {
        if let Some(sphere) = item.sphere {
            spheres.entry(item.node_index).or_insert(sphere);
        }
    }

    let mut landmarks = Vec::new();
    for (index, node) in tree.nodes.iter().enumerate() {
        if !matches!(node.category(), 0 | 2)
            || node.node_type() != 1
            || node.suppresses_spf_attach()?
        {
            continue;
        }
        let Some(world) = matrices.get(index).and_then(Option::as_ref) else {
            continue;
        };
        let pivot = [world.world[0][3], world.world[1][3], world.world[2][3]];
        if pivot.iter().all(|value| value.is_finite()) {
            landmarks.push(Landmark {
                id: format!("node{index}#pivot"),
                world: pivot.map(f64::from),
            });
        }
        let key = match u32::try_from(index) {
            Ok(key) => key,
            Err(_) => continue,
        };
        if let Some(sphere) = spheres.get(&key) {
            let centre = transform_position(&world.world, sphere.center);
            if centre.iter().all(|value| value.is_finite()) {
                landmarks.push(Landmark {
                    id: format!("node{index}#sphere"),
                    world: centre.map(f64::from),
                });
            }
        }
    }

    // The capture path's own framing bounds: every triangle-referenced vertex
    // `GeometryView` uploads, shadow instances included.
    let instances = assembly::prepare(
        &segments,
        root,
        ScaleFlagMode::ForceInherit,
        model::Limits {
            records: NODE_LIMIT,
            vertices: 4 * 1024 * 1024,
            triangles: 4 * 1024 * 1024,
        },
    )?;
    let mut minimum = [f32::INFINITY; 3];
    let mut maximum = [f32::NEG_INFINITY; 3];
    let mut vertices = 0usize;
    for instance in &instances {
        for mesh in &instance.prepared.meshes {
            for triangle in &mesh.geometry.triangles {
                for position in triangle {
                    let point = mesh
                        .geometry
                        .positions
                        .get(*position as usize)
                        .ok_or_else(|| io::Error::other("geometry index out of range"))?;
                    vertices += 1;
                    for axis in 0..3 {
                        minimum[axis] = minimum[axis].min(point[axis]);
                        maximum[axis] = maximum[axis].max(point[axis]);
                    }
                }
            }
        }
    }
    if vertices == 0 {
        return Err(io::Error::other("model has no stored triangles"));
    }
    let centre: [f32; 3] = std::array::from_fn(|axis| minimum[axis] * 0.5 + maximum[axis] * 0.5);
    let extent = (0..3)
        .map(|axis| maximum[axis] - minimum[axis])
        .fold(0.0f32, f32::max)
        .max(0.001);
    if !extent.is_finite() || !centre.iter().all(|value| value.is_finite()) {
        return Err(io::Error::other("geometry bounds overflow"));
    }

    let set = LandmarkSet {
        schema: correspondence::LANDMARK_SCHEMA.to_owned(),
        model: Some(model.to_owned()),
        producer: Some(
            "lycoris capture-landmarks: node pivots from lycoris_assets::transform::evaluate_hierarchy over the SPF branch, and authored FPS bounding-sphere centres from lycoris_render::scene::build_package, each transformed by the node's evaluated world matrix. Stored pose, no animation sampled."
                .to_owned(),
        ),
        notes: vec![
            format!(
                "framing bounds over {vertices} triangle-referenced vertices from {} instances, matching GeometryView's own bounds (shadow instances included)",
                instances.len()
            ),
            "the authored sphere radius is not scaled: VU micro 0x154's factor is undecoded and a centre does not need it".to_owned(),
        ],
        landmarks,
    };
    set.validate()?;
    Ok(SceneLandmarks {
        set,
        centre: centre.map(f64::from),
        extent: f64::from(extent),
    })
}

fn transform_position(matrix: &[[f32; 4]; 4], vector: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|row| {
        let mut value = matrix[row][0] * vector[0];
        value += matrix[row][1] * vector[1];
        value += matrix[row][2] * vector[2];
        value += matrix[row][3];
        value
    })
}

#[derive(Debug, Clone, clap::Args)]
pub struct LandmarkArgs {
    #[arg(long)]
    pub game_path: std::path::PathBuf,
    #[arg(long)]
    pub model: String,
    /// Write the landmark JSON here; must not already exist.
    #[arg(long)]
    pub output: std::path::PathBuf,
    /// Also write the inspection camera description here.
    #[arg(long)]
    pub camera_output: Option<std::path::PathBuf>,
    #[arg(long, default_value_t = 30.0, allow_hyphen_values = true)]
    pub yaw: f64,
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    pub pitch: f64,
    #[arg(long, default_value_t = 1.0)]
    pub zoom: f64,
    #[arg(long, num_args = 2, value_names = ["W", "H"], default_values_t = [1280, 720])]
    pub capture_size: Vec<u32>,
}

/// `capture-displacement`.
#[derive(Debug, Clone, clap::Args)]
pub struct DisplacementArgs {
    #[arg(long)]
    pub landmarks: std::path::PathBuf,
    #[arg(long)]
    pub reference_camera: std::path::PathBuf,
    #[arg(long)]
    pub candidate_camera: std::path::PathBuf,
    /// Supplied together with `--actual` or not at all.
    #[arg(long, requires = "actual")]
    pub expected: Option<std::path::PathBuf>,
    #[arg(long, requires = "expected")]
    pub actual: Option<std::path::PathBuf>,
    /// Write the measurement JSON here; must not already exist.
    #[arg(long)]
    pub report: std::path::PathBuf,
    #[arg(long, default_value_t = correspondence::DEFAULT_WINDOW_RADIUS)]
    pub window_radius: u32,
}

/// Read one model from a source and write its landmarks, and optionally the
/// inspection camera the capture path would frame it with.
pub fn export_landmarks(args: &LandmarkArgs) -> Result<(), Box<dyn Error>> {
    let (Some(width), Some(height)) = (
        args.capture_size.first().copied(),
        args.capture_size.get(1).copied(),
    ) else {
        return Err("capture_size_incomplete: --capture-size takes a width and a height".into());
    };
    let source = open_source(&args.game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let package =
        vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize).read(&args.model.parse()?)?;
    source.validate_revision(&revision)?;
    let scene = scene_landmarks(&package, &args.model)?;
    scene.set.save(&args.output)?;
    println!(
        "landmarks: {} ({} points from {})",
        args.output.display(),
        scene.set.landmarks.len(),
        args.model
    );
    if let Some(path) = &args.camera_output {
        let camera = correspondence::inspection_camera(
            "capture inspection camera",
            InspectionCamera {
                yaw: args.yaw,
                pitch: args.pitch,
                zoom: args.zoom,
            },
            scene.centre,
            scene.extent,
            width,
            height,
        )?;
        camera.save(path)?;
        println!(
            "camera: {} (yaw {} pitch {} zoom {} at {width}x{height}, centre {:?}, extent {})",
            path.display(),
            args.yaw,
            args.pitch,
            args.zoom,
            scene.centre,
            scene.extent
        );
    }
    Ok(())
}

/// Measure projected displacement between two cameras over one landmark set,
/// optionally also on the pixels of two captures.
pub fn displacement(args: &DisplacementArgs) -> Result<(), Box<dyn Error>> {
    let set = LandmarkSet::load(&args.landmarks)?;
    let reference = CameraDescription::load(&args.reference_camera)?;
    let candidate = CameraDescription::load(&args.candidate_camera)?;
    let images = match (args.expected.as_deref(), args.actual.as_deref()) {
        (Some(expected), Some(actual)) => Some((
            lycoris_validation::image::Rgba8::load(expected)?,
            lycoris_validation::image::Rgba8::load(actual)?,
        )),
        (None, None) => None,
        _ => {
            return Err(
                "capture_pair_incomplete: --expected and --actual are supplied together or not at all".into(),
            );
        }
    };
    let measurement = correspondence::measure(
        &set,
        &reference,
        &candidate,
        images.as_ref().map(|(left, right)| (left, right)),
        args.window_radius,
    )?;
    print_report(&measurement);
    measurement.save(&args.report)?;
    println!(
        "report: {} ({}); the gate is enforced by `lycoris capture-gate` over a capture-compare report",
        args.report.display(),
        if measurement.within_tolerance() {
            "within the migration tolerance"
        } else {
            "over the migration tolerance"
        }
    );
    Ok(())
}

fn print_report(measurement: &DisplacementMeasurement) {
    let matrix = &measurement.matrix_space;
    println!(
        "matrix space: {} correspondences, mean {:.6} px, p99 {:.6} px, max {:.6} px, {} over {} px",
        matrix.points,
        matrix.mean_pixels,
        matrix.p99_pixels,
        matrix.max_pixels,
        matrix.over_tolerance,
        matrix.tolerance_pixels
    );
    for excluded in &measurement.matrix_correspondences.excluded {
        println!("  not counted: {} ({})", excluded.id, excluded.reason);
    }
    match (&measurement.image_space, &measurement.image_correspondences) {
        (Some(image), Some(details)) => {
            println!(
                "image space: {} correspondences over a {}-pixel window radius, mean {:.6} px, p99 {:.6} px, max {:.6} px, {} over {} px",
                image.points,
                details.window_radius,
                image.mean_pixels,
                image.p99_pixels,
                image.max_pixels,
                image.over_tolerance,
                image.tolerance_pixels
            );
            for excluded in &details.excluded {
                println!("  not located: {} ({})", excluded.id, excluded.reason);
            }
        }
        _ => println!(
            "image space: not measured; supply --expected and --actual to measure on actual pixels"
        ),
    }
    for note in &measurement.notes {
        println!("note: {note}");
    }
}

#[cfg(test)]
#[path = "../tests/unit/correspondence_commands/tests.rs"]
mod tests;
