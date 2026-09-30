/// One glyph measured on the real device: what the field path drew, in the
/// units the cell geometry was measured in.
#[derive(Debug, Clone, PartialEq)]
pub struct SdfGlyphCase {
    pub name: String,
    /// Which character was drawn: `H` for the ring, `a` for the phase sweep.
    pub glyph: char,
    /// The canvas the composite ran at.
    pub canvas: [u32; 2],
    /// Picture pixels per primitive-plane unit, from the quad's own rectangle.
    pub pixels_per_plane: f64,
    /// The ring's width to the side of the stem, in **plane units**. The law
    /// is `OUTLINE_RING` cell units across, i.e. 1.461 plane units.
    pub ring_across: f64,
    /// The ring's width above the glyph, in plane units: 2.922 by the same law,
    /// because the cell is a 2:1 horizontal pre-stretch and the field is round
    /// in the cell.
    pub ring_down: f64,
    /// Total ink of the glyph's own box, `sum(max(r,g,b)) / 255`, in pixels
    /// **per square plane unit** — a scale-free measure of how much of the
    /// glyph was drawn, so the same glyph at different positions and different
    /// canvases can be compared directly.
    pub ink_density: f64,
}

/// Measure the signed-distance glyph path on the real device.
///
/// Three things are measured, all of them claims this work makes:
///
/// 1. the ring's width on screen, at two canvas sizes, against the measured
///    1.461 plane units across and 2.922 down — the anisotropy the cell's own
///    2:1 stretch produces from one isotropic cell-space number;
/// 2. the same glyph drawn at successive plane positions, whose ink must not
///    change with the sub-pixel phase. A 32-texel cell point-sampled into a
///    ~33-pixel box duplicates a different texel column at every phase;
/// 3. the same, with the atlas filled by the **colour** raster instead, so the
///    comparison is between the two paths in one binary rather than between
///    two builds.
///
/// `None` is returned when no cut of the family is installed, because the
/// typeface is never distributed with this workspace.
pub fn check_sdf_glyph(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> io::Result<Option<Vec<SdfGlyphCase>>> {
    use lycoris_render::font_glyphs as glyphs;
    let Some(path) = glyphs::find_cut(glyphs::DEFAULT_CUT) else {
        return Ok(None);
    };
    let mut font = glyphs::GlyphFont::load(&path, Some(glyphs::DEFAULT_CUT))?;
    let mut cases = Vec::new();
    for format in [
        glyphs::CellFormat::SignedDistance,
        glyphs::CellFormat::Colour,
    ] {
        let scale = match format {
            glyphs::CellFormat::SignedDistance => [
                glyphs::DEFAULT_CELL_SCALE,
                glyphs::DEFAULT_CELL_SCALE * glyphs::CELL_ASPECT,
            ],
            // The density the box-filtered raster shipped at.
            glyphs::CellFormat::Colour => [1, glyphs::CELL_ASPECT],
        };
        for canvas in [[1280u32, 720u32], [2560, 1440]] {
            for (index, offset) in [0i32, 1, 2, 3, 5, 7, 11, 13].into_iter().enumerate() {
                let ring = index == 0;
                let measured = measure_one_glyph(
                    device, queue, &mut font, format, scale, canvas, offset, ring,
                )?;
                cases.push(SdfGlyphCase {
                    name: format!("{format:?}/{}x{}/x+{offset}", canvas[0], canvas[1]),
                    ..measured
                });
            }
        }
    }
    Ok(Some(cases))
}

fn probe_font_page(
    count: usize,
) -> io::Result<(lycoris_formats::font::TilePage, lycoris_formats::font::Clut)> {
    let mut block = Vec::new();
    for tile in 0..count {
        for byte in 0..lycoris_formats::font::TILE_BYTES {
            let low = ((tile * 7 + byte * 3) % 16) as u8;
            let high = ((tile * 5 + byte) % 16) as u8;
            block.push(low | (high << 4));
        }
    }
    let page = lycoris_formats::font::TilePage::new(
        lycoris_formats::font::DIALOGUE_FONT_PAGE,
        0,
        lycoris_formats::font::TileOrigin::FontMember(2),
        &block,
        &lycoris_formats::font::Limits::default(),
    )?;
    // The dialogue bank the note measured: index 8 (80,80,80,128), index 9
    // (91,91,91,128), index 15 (255,255,255,128).
    let mut words = [0u32; lycoris_formats::font::CLUT_ENTRIES];
    for (index, word) in words.iter_mut().enumerate() {
        let entry = index % 16;
        let grey = match entry {
            0 => 0u32,
            1..=8 => 80,
            _ => 91 + (entry as u32 - 9) * 27,
        };
        let alpha = if entry == 0 { 0u32 } else { 128 };
        *word = (alpha << 24) | (grey << 16) | (grey << 8) | grey;
    }
    Ok((page, lycoris_formats::font::Clut::from_words(words)))
}

#[expect(
    clippy::too_many_arguments,
    reason = "the device, the queue and the font are borrowed, and the other five are the measurement's own axes"
)]
fn measure_one_glyph(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    font: &mut lycoris_render::font_glyphs::GlyphFont,
    format: lycoris_render::font_glyphs::CellFormat,
    cell_scale: [u32; 2],
    canvas: [u32; 2],
    offset: i32,
    ring: bool,
) -> io::Result<SdfGlyphCase> {
    use lycoris_render::font_glyphs as glyphs;
    use lycoris_render::overlay::{self as ov, Aspect, TextureRef};
    // 'H' for the ring — two flat stems and a flat top — and 'a' for the
    // sub-pixel consistency.
    let ch = if ring { 'H' } else { 'a' };
    let word = glyphs::GLYPH_CHARS
        .iter()
        .find(|&&(_, mapped)| mapped == ch)
        .map(|&(word, _)| word)
        .ok_or_else(|| other("the probe character is not in the glyph table"))?;
    let index = usize::from(word) - 0x10;
    let columns = 16u32;
    let count = index + 1;
    let (page, clut) = probe_font_page(count)?;
    let key = TextureKey {
        id: 0x5DF,
        revision: u64::from(word),
    };
    let (atlas, _) = glyphs::font_page_atlas_scaled(
        &page,
        &clut,
        &glyphs::AtlasRequest {
            bank: lycoris_formats::font::DIALOGUE_BANK,
            first: 0,
            count,
            columns,
            key,
            cell_scale,
            format,
        },
        Some(font),
    )?;
    let rows = u32::try_from(count.div_ceil(columns as usize)).map_err(other)?;
    let uv = ov::atlas_uv(u32::try_from(index).map_err(other)?, columns, rows)?;
    let placement = Placement::new(canvas, Aspect::NARROW)?;
    // The engine's own 22x44 glyph box, near the plane centre.
    let rect = ov::PlaneRect {
        x: offset - 8,
        y: -22,
        width: 22,
        height: 44,
    };
    let mut items = vec![ov::glyph_quad(rect, 0x8080_8080, TextureRef { key, uv }, 0)];
    ov::submission_order(&mut items);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sdf glyph probe"),
        size: wgpu::Extent3d {
            width: canvas[0],
            height: canvas[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOUR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    // Clear to black once, so a drawn byte is `colour * alpha / 128` and the
    // two coverages can be read straight off it.
    {
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sdf glyph clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        queue.submit([encoder.finish()]);
    }
    let mut pass = OverlayPass::new(device, queue)?;
    pass.composite(
        device,
        queue,
        OverlayDraw {
            target: &view,
            canvas,
            placement: &placement,
            items: &items,
            images: std::slice::from_ref(&atlas),
        },
    )?;
    let pixels = read_texture(device, queue, &target, canvas[0], canvas[1])?;
    let box_rect = items
        .first()
        .map(|item| item.pixels(&placement))
        .ok_or_else(|| other("the probe item vanished"))?;
    let per_plane = (box_rect.x1 - box_rect.x0) / f64::from(rect.width);
    let value = |x: usize, y: usize| -> f64 {
        let at = (y * canvas[0] as usize + x) * 4;
        pixels
            .get(at..at + 3)
            .map_or(0.0, |rgb| f64::from(*rgb.iter().max().unwrap_or(&0)))
    };
    // The glyph's own box, generously widened by the ring, clamped.
    let x0 = (box_rect.x0 as isize - 8).max(0) as usize;
    let x1 = ((box_rect.x1 as isize) + 8).min(canvas[0] as isize) as usize;
    let y0 = (box_rect.y0 as isize - 8).max(0) as usize;
    let y1 = ((box_rect.y1 as isize) + 8).min(canvas[1] as isize) as usize;
    let mut ink = 0.0;
    for y in y0..y1 {
        for x in x0..x1 {
            ink += value(x, y) / 255.0;
        }
    }
    let plane_area = (box_rect.x1 - box_rect.x0) * (box_rect.y1 - box_rect.y0)
        / (f64::from(rect.width) * f64::from(rect.height));
    let ink_density = if plane_area > 0.0 {
        ink / plane_area
    } else {
        0.0
    };
    // The silhouette's edge sits at half of the ring's own byte, 80; the fill's
    // at half way up its own ramp, (91 + 255) / 2.
    let silhouette_level = 40.0;
    let fill_level = 173.0;
    let (mut ring_across, mut ring_down) = (0.0, 0.0);
    if ring {
        // A row above `H`'s crossbar and below its cap, so both stems are two
        // clean vertical edges there.
        let row = (box_rect.y0 + (box_rect.y1 - box_rect.y0) * 0.35) as usize;
        let rising = |level: f64, from: usize| -> Option<f64> {
            let mut previous = value(from, row);
            for x in from + 1..x1 {
                let here = value(x, row);
                if previous < level && here >= level {
                    let t = (level - previous) / (here - previous).max(1e-9);
                    return Some(x as f64 - 1.0 + t);
                }
                previous = here;
            }
            None
        };
        let falling = |level: f64, from: usize| -> Option<f64> {
            let mut previous = value(from, row);
            for x in from + 1..x1 {
                let here = value(x, row);
                if previous >= level && here < level {
                    let t = (previous - level) / (previous - here).max(1e-9);
                    return Some(x as f64 - 1.0 + t);
                }
                previous = here;
            }
            None
        };
        let outer = rising(silhouette_level, x0);
        let inner = rising(fill_level, x0);
        if let (Some(outer), Some(inner)) = (outer, inner) {
            ring_across = (inner - outer) / per_plane;
        }
        // The left stem's own centre column, so the cap's ring is measured on
        // the flat top and not on a rounded corner.
        if let Some(inner) = inner
            && let Some(right) = falling(fill_level, inner as usize + 1)
        {
            let column = (((inner + right) / 2.0) as usize).min(canvas[0] as usize - 1);
            let cross_down = |level: f64| -> Option<f64> {
                let mut previous = value(column, y0);
                for y in y0 + 1..y1 {
                    let here = value(column, y);
                    if previous < level && here >= level {
                        let t = (level - previous) / (here - previous).max(1e-9);
                        return Some(y as f64 - 1.0 + t);
                    }
                    previous = here;
                }
                None
            };
            if let (Some(outer), Some(inner)) =
                (cross_down(silhouette_level), cross_down(fill_level))
            {
                ring_down = (inner - outer) / per_plane;
            }
        }
    }
    Ok(SdfGlyphCase {
        name: String::new(),
        glyph: ch,
        canvas,
        pixels_per_plane: per_plane,
        ring_across,
        ring_down,
        ink_density,
    })
}
