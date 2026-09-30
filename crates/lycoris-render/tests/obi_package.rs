use lycoris_render::{obi_mesh, overlay};
use std::io;

type Source = (Box<dyn lycoris_formats::source::AssetSource>, usize);

fn source() -> io::Result<Option<Source>> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(std::path::PathBuf::from) else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(None);
    };
    if !path.exists() {
        println!("skipped: LYCORIS_GAME_PATH {} is absent", path.display());
        return Ok(None);
    }
    let limit = lycoris_formats::source::DEFAULT_READ_LIMIT;
    let source = lycoris_formats::source::open_source(&path, limit)?;
    Ok(Some((source, limit as usize)))
}

fn obi_package() -> io::Result<Option<obi_mesh::ObiPackage>> {
    let Some((source, limit)) = source()? else {
        return Ok(None);
    };
    let address = obi_mesh::obi_package_address()
        .ok_or_else(|| io::Error::other("entity 4014 is outside entity file lookup' groups"))?;
    let mut vfs = lycoris_formats::vfs::Vfs::new(source.as_ref(), limit);
    let bytes = vfs.read(&address.parse()?)?;
    println!("package {address} is {} bytes", bytes.len());
    Ok(Some(obi_mesh::ObiPackage::load(&address, &bytes)?))
}

#[test]
fn the_package_address_comes_from_the_entity_and_the_modelling_selector() {
    assert_eq!(
        obi_mesh::obi_package_address().as_deref(),
        Some(obi_mesh::OBI_PACKAGE_ADDRESS)
    );
    assert_eq!(obi_mesh::OBI_MODEL_SELECTOR, 4);
}

/// The obi camera reproduces `gp2DCamera`'s own numbers.
#[test]
fn the_obi_camera_projects_one_authored_unit_to_one_display_line() {
    let distance = obi_mesh::camera::screen_distance();
    assert!(
        (distance - 288.0).abs() < 1e-6,
        "screen distance {distance}"
    );
    let aspect = obi_mesh::camera::aspect();
    assert!((aspect - 1.031_746).abs() < 1e-5, "aspect {aspect}");
    let [x, y] = obi_mesh::camera::draw_scale();
    // 0.9 columns and 13/14 rows of the 576x416 draw target per authored unit.
    assert!((x - 0.9).abs() < 1e-6, "columns per unit {x}");
    assert!((y - 13.0 / 14.0).abs() < 1e-6, "rows per unit {y}");
    let [half_x, half_y] = obi_mesh::camera::half_extent();
    assert!((half_x - 320.0).abs() < 1e-4, "half width {half_x}");
    assert!((half_y - 224.0).abs() < 1e-4, "half height {half_y}");
    assert!((half_y - overlay::OBI_CAMERA_HALF_HEIGHT).abs() < 1e-4);
    // In plane units x is one to one and y is the engine's own 15/14.
    let [plane_x, plane_y] = obi_mesh::camera::plane_scale();
    assert!((plane_x - 1.0).abs() < 1e-6, "plane columns {plane_x}");
    assert!((plane_y - 15.0 / 14.0).abs() < 1e-6, "plane rows {plane_y}");
    // The obi's GS Z sits one band above the whole 3-D world.
    const { assert!(obi_mesh::camera::GS_Z > obi_mesh::camera::WORLD_GS_Z_NEAR) };
}

#[test]
fn the_obi_package_carries_two_named_bars_at_the_console_rest_height() -> io::Result<()> {
    let Some(package) = obi_package()? else {
        return Ok(());
    };
    println!("{}", package.summary());
    for bar in package.bars() {
        println!(
            "{}: node {} rest y {} vertices {} triangles {} bucket {} blend {:?} lit {} \
             textured {} two_sided {} zmsk {:?} texture {:?} colours {:?} material {:?} \
             y span {:?} x span {:?} z span {:?}",
            bar.name,
            bar.node_index,
            bar.rest_y,
            bar.vertices,
            bar.triangles,
            bar.bucket,
            bar.blend,
            bar.lit,
            bar.textured,
            bar.two_sided,
            bar.zmsk,
            bar.texture,
            bar.colours,
            bar.texture_size,
            bar.local_y,
            bar.local_x,
            bar.local_z,
        );
    }
    assert_eq!(package.bars().len(), 2, "the package must carry both bars");
    let nodes = package.nodes();
    // `Run`'s `+0x24` is `obi_Top` and `+0x28` is `obi_Under`; `+y` is down.
    assert!((f64::from(nodes.rest[0]) + overlay::OBI_BAR_REST_Y).abs() < 1e-3);
    assert!((f64::from(nodes.rest[1]) - overlay::OBI_BAR_REST_Y).abs() < 1e-3);
    for bar in package.bars() {
        assert_eq!(bar.bucket, lycoris_render::bucket::SCREEN_LOCKED);
        // The FPS header does not opt into lighting: the band's colour is the
        // material modulated by the vertex colours and nothing else.
        assert!(!bar.lit, "{} is lit", bar.name);
        assert!(bar.textured, "{} samples no material", bar.name);
        // Two quads of four vertices each.
        assert_eq!(bar.vertices, 8);
        assert_eq!(bar.triangles, 4);
        // The mesh reaches `OBI_BAR_INNER_OFFSET` units inside its node.
        let inner = f64::from(bar.rest_y.abs()) - overlay::OBI_BAR_INNER_OFFSET;
        let measured = f64::from(bar.local_y[0].abs().min(bar.local_y[1].abs()));
        assert!(
            (measured - inner).abs() < 1e-2,
            "{} inner {measured}",
            bar.name
        );
    }
    Ok(())
}

/// The drawn band is the package's quads, and it lands where the console's
/// does.
#[test]
fn the_band_is_the_package_quads_through_the_obi_camera() -> io::Result<()> {
    let Some(package) = obi_package()? else {
        return Ok(());
    };
    assert_eq!(package.quad_count(), 4, "two bars of two quads each");
    // Ramp 0: both bars are their whole travel outside the window, so nothing
    // is drawn at all.
    assert!(package.quads(0.0).is_empty());
    // The band appears once the ramp passes 1.6 (8 units of 40 travelled).
    assert!(package.quads(1.5).is_empty());
    assert!(!package.quads(2.0).is_empty());

    let raised = package.quads(8.0);
    assert_eq!(raised.len(), 4);
    let half = f64::from(overlay::PLANE_HEIGHT) / 2.0;
    let mut top_edge = f64::MIN;
    let mut bottom_edge = f64::MAX;
    for quad in &raised {
        println!(
            "{} rect {:?} corners {:08X?} uv {:?}",
            quad.name, quad.rect, quad.corners, quad.uv
        );
        // Every quad spans half the window's width, and the pair overhangs it.
        assert!(quad.rect[2].abs() >= f64::from(overlay::PLANE_WIDTH) / 2.0);
        if quad.name == lycoris_engine::message::obi::OBI_TOP_NODE {
            top_edge = top_edge.max(quad.rect[1] + quad.rect[3]);
        } else {
            bottom_edge = bottom_edge.min(quad.rect[1]);
        }
    }
    // The visible band, in plane units, against `obi_band_plane_height`.
    let top_band = top_edge + half;
    let bottom_band = half - bottom_edge;
    let expected = overlay::obi_band_plane_height(8.0);
    println!("top band {top_band} bottom band {bottom_band} expected {expected}");
    assert!((top_band - expected).abs() < 1e-3);
    assert!((bottom_band - expected).abs() < 1e-3);
    // 32 authored units of a 448-unit window: one fourteenth of the picture.
    let fraction = expected / f64::from(overlay::PLANE_HEIGHT);
    assert!((fraction - 1.0 / 14.0).abs() < 1e-6, "fraction {fraction}");

    // The colours are the package's own gradient, not a fill: the outer edge is
    // `0x808080` and the inner one is black, both at alpha 128.
    let mut inner = Vec::new();
    let mut outer = Vec::new();
    for quad in &raised {
        let is_top = quad.name == lycoris_engine::message::obi::OBI_TOP_NODE;
        let (outer_pair, inner_pair) = if is_top {
            (
                [quad.corners[0], quad.corners[1]],
                [quad.corners[2], quad.corners[3]],
            )
        } else {
            (
                [quad.corners[2], quad.corners[3]],
                [quad.corners[0], quad.corners[1]],
            )
        };
        outer.extend(outer_pair);
        inner.extend(inner_pair);
    }
    assert!(
        outer.iter().all(|word| *word == 0x8080_8080),
        "{outer:08X?}"
    );
    assert!(
        inner.iter().all(|word| *word == 0x8000_0000),
        "{inner:08X?}"
    );
    Ok(())
}

#[test]
fn the_slide_moves_the_package_quads_one_sync_at_a_time() -> io::Result<()> {
    let Some(package) = obi_package()? else {
        return Ok(());
    };
    let mut window = lycoris_engine::message::ObiWindow::default();
    window.start();
    window.send(lycoris_engine::message::obi::message::RAISE);
    let mut previous = 0.0f64;
    let mut rows = Vec::new();
    for run in 0..=8 {
        let quads = package.quads(window.ramp());
        // The band's own reach into the picture, in plane units.
        let half = f64::from(overlay::PLANE_HEIGHT) / 2.0;
        let reach = quads
            .iter()
            .map(|quad| {
                if quad.rect[1] < 0.0 {
                    quad.rect[1] + quad.rect[3] + half
                } else {
                    half - quad.rect[1]
                }
            })
            .fold(0.0f64, f64::max);
        rows.push((run, window.ramp(), reach));
        assert!(
            reach >= previous,
            "run {run} moved the band backwards: {reach} after {previous}"
        );
        assert!(
            (reach - overlay::obi_band_plane_height(window.ramp())).abs() < 1e-3,
            "run {run}: {reach} against the law's {}",
            overlay::obi_band_plane_height(window.ramp())
        );
        previous = reach;
        window.run(1.0);
    }
    println!("slide: {rows:?}");
    // Eight Runs at one vsync each; the first 1.6 are spent outside the window.
    assert_eq!(rows[0].2, 0.0);
    assert_eq!(rows[1].2, 0.0);
    assert!(rows[2].2 > 0.0);
    assert!((rows[8].2 - f64::from(overlay::PLANE_HEIGHT) / 14.0).abs() < 1e-9);
    assert_eq!(window.state, lycoris_engine::message::obi::state::UP);
    Ok(())
}

#[test]
fn both_bars_retain_mirrored_geometry_and_the_authored_texture_ramp() -> io::Result<()> {
    let Some(package) = obi_package()? else {
        return Ok(());
    };
    let image = package
        .image(overlay::TextureKey { id: 0, revision: 1 })
        .ok_or_else(|| io::Error::other("obi package material is absent"))?;
    for ramp in [0.0, 1.5, 2.0, 4.0, 6.0, 8.0] {
        let quads = package.quads(ramp);
        for top in quads.iter().filter(|quad| quad.node == package.nodes().top) {
            let bottom = quads
                .iter()
                .find(|quad| {
                    quad.node == package.nodes().bottom
                        && (quad.rect[0] + top.rect[0] + top.rect[2]).abs() < 1e-3
                })
                .ok_or_else(|| io::Error::other("top quad has no mirrored bottom quad"))?;
            assert!((top.rect[1] + top.rect[3] + bottom.rect[1]).abs() < 1e-3);
            assert!((top.rect[2] - bottom.rect[2]).abs() < 1e-3);
            assert!((top.rect[3] - bottom.rect[3]).abs() < 1e-3);
            assert_eq!(top.blend, bottom.blend);
            assert_eq!(top.textured, bottom.textured);
            assert_eq!(
                top.corners,
                [
                    bottom.corners[3],
                    bottom.corners[2],
                    bottom.corners[1],
                    bottom.corners[0]
                ]
            );
            // A nonempty alpha ramp must survive at either inner edge. Sampling
            // the same authored texels also catches reversed/rotated UV windows.
            for horizontal in [0.25, 0.5, 0.75] {
                let mut intermediate = 0;
                for row in 0..=128 {
                    let vertical = row as f32 / 128.0;
                    let alpha = |quad: &obi_mesh::ObiQuad, x: f32, y: f32| -> io::Result<u8> {
                        let u = quad.uv[0] + (quad.uv[2] - quad.uv[0]) * x;
                        let v = quad.uv[1] + (quad.uv[3] - quad.uv[1]) * y;
                        let x = (u * image.dimensions[0] as f32).floor() as usize;
                        let y = (v * image.dimensions[1] as f32).floor() as usize;
                        image
                            .pixels
                            .get(y * image.dimensions[0] as usize + x)
                            .map(|pixel| pixel[3])
                            .ok_or_else(|| io::Error::other("obi UV lies outside its material"))
                    };
                    let top_alpha = alpha(top, horizontal, vertical)?;
                    assert_eq!(
                        top_alpha,
                        alpha(bottom, 1.0 - horizontal, 1.0 - vertical)?,
                        "ramp {ramp}, x {horizontal}, row {row}"
                    );
                    intermediate += usize::from(top_alpha > 0 && top_alpha < 128);
                }
                assert!(intermediate >= 2, "the material's alpha ramp disappeared");
                if ramp == 8.0 {
                    println!(
                        "{} x {}: mirrored intermediate-alpha samples {intermediate}/129",
                        top.name,
                        top.rect[0] + f64::from(horizontal) * top.rect[2]
                    );
                }
            }
        }
    }

    for quad in package.quads(8.0) {
        let bar = package
            .bars()
            .iter()
            .find(|bar| bar.node_index as usize == quad.node)
            .ok_or_else(|| io::Error::other("quad has no source bar"))?;
        let [sx, sy] = obi_mesh::camera::plane_scale();
        for (slot, (dx, dy)) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
            .into_iter()
            .enumerate()
        {
            let x = (quad.rect[0] + dx * quad.rect[2]) / sx;
            let y = (quad.rect[1] + dy * quad.rect[3]) / sy;
            let expected = [
                if dx == 0.0 { quad.uv[0] } else { quad.uv[2] },
                if dy == 0.0 { quad.uv[1] } else { quad.uv[3] },
            ];
            assert!(
                bar.points.iter().any(|(position, colour, uv)| {
                    (f64::from(position[0]) - x).abs() < 1e-3
                        && (f64::from(position[1]) - y).abs() < 1e-3
                        && (uv[0] - expected[0]).abs() < 1e-5
                        && (uv[1] - expected[1]).abs() < 1e-5
                        && u32::from_le_bytes(*colour) == quad.corners[slot]
                }),
                "{} corner {slot} differs from its authored vertex",
                quad.name
            );
        }
    }
    Ok(())
}
