use super::*;
use lycoris_engine::script_sprites::RenderSupport;
use lycoris_engine::script_sprites::Sprite;

fn wash(alpha: u32) -> PublishedSprite {
    PublishedSprite {
        group: 0,
        slot: 1,
        group_priority: 100,
        depth: 1000,
        sequence: 1,
        sprite: Sprite {
            attribute: 0x4000_0000,
            position: [-320, -213],
            size: [640, 428],
            corners: [alpha << 24 | 0x00ff_ffff; 4],
            ..Sprite::default()
        },
        render_support: RenderSupport::AxisAlignedUntextured,
        texture: None,
        texture_identity: 0,
        packet_descriptors: None,
    }
}

#[test]
fn native_mirror_swaps_edges_without_reflecting_origin() -> io::Result<()> {
    let mut sprite = wash(128);
    sprite.sprite.position = [100, 200];
    sprite.sprite.origin = [3, 4];
    sprite.sprite.size = [20, 10];
    sprite.sprite.scale = [-1.5, 2.0];
    let item = overlay_item(&sprite)?.unwrap();
    let OverlayKind::ScriptSprite { points, .. } = item.kind else {
        panic!("wrong geometry")
    };
    let points = points.map(|point| point.map(f64::from_bits));
    assert_eq!(
        points,
        [[126.0, 192.0], [96.0, 192.0], [126.0, 212.0], [96.0, 212.0]]
    );
    Ok(())
}

#[test]
fn rotated_adjacent_tiles_keep_their_shared_edges() -> io::Result<()> {
    // The console's 811/6 sprites are 512x256, scaled to 512x285 and
    // rotated by pi/2. Host-nearest trig shortened the width to 284.
    for (width, height, scale) in [(512, 256, 1.117f32), (96, 64, 1.0), (127, 53, 1.75)] {
        let step = (f32::from(height) * scale).trunc() as i16;
        let mut left = wash(128);
        left.sprite.position = [-200, 100];
        left.sprite.size = [width, height];
        left.sprite.scale = [1.0, scale];
        left.sprite.rotation = f32::from_bits(0x3fc9_0fdb);
        let mut right = left.clone();
        right.sprite.position[0] += step;
        for wide in [false, true] {
            left.sprite.attribute |= 0x0800_0000;
            right.sprite.attribute |= 0x0800_0000;
            let a = overlay_item_for_display(&left, wide)?.unwrap();
            let b = overlay_item_for_display(&right, wide)?.unwrap();
            let placement = crate::overlay::Placement::draw_target([1280, 720])?;
            let pa = a.pixel_corners(&placement);
            let pb = b.pixel_corners(&placement);
            assert_eq!(pa[2], pb[0]);
            assert_eq!(pa[3], pb[1]);
        }
    }
    Ok(())
}

#[test]
fn a_packet_without_vertex_one_draws_triangle_v0_v2_v3() -> io::Result<()> {
    // Descriptor 8 = UV (0x69 helper 5): the strip queues v0, v2, v3 only.
    let mut sprite = wash(128);
    sprite.sprite.position = [0, 0];
    sprite.sprite.size = [8, 4];
    sprite.sprite.corners = [1, 2, 3, 4];
    sprite.packet_descriptors = Some(0x13);
    let item = overlay_item(&sprite)?.unwrap();
    let OverlayKind::ScriptSprite { points, .. } = item.kind else {
        panic!("wrong geometry")
    };
    let points = points.map(|point| point.map(f64::from_bits));
    assert_eq!(points, [[0.0, 0.0], [0.0, 0.0], [8.0, 4.0], [0.0, 4.0]]);
    assert_eq!(item.corners, [1, 1, 4, 3]);
    Ok(())
}

/// Fit to window: a flat sheet a script draws over the whole picture (the
/// heal circle's flash) reaches the window's edges, wider or taller. One that
/// leaves an edge of the picture showing, a turned one, and any sheet in a
/// window of the picture's own shape stay as they are.
#[test]
fn a_flat_sheet_over_the_whole_picture_reaches_the_window_edges() -> io::Result<()> {
    use crate::overlay::{PixelBox, Placement, Reach};
    let boxed = |x, y, width, height| PixelBox {
        x,
        y,
        width,
        height,
    };
    let edges = |item: &OverlayItem, placement: &Placement| {
        let rect = item.pixels(placement);
        (rect.x0, rect.y0, rect.x1, rect.y1)
    };
    let composed = |sprite: &PublishedSprite| -> io::Result<OverlayItem> {
        let (item, image) = compose(sprite, &mut TextureCache::new(), false)?.unwrap();
        assert!(image.is_none());
        Ok(item)
    };
    let wide = Placement {
        canvas: [1720, 720],
        frame: boxed(0, 0, 1720, 720),
        plane: boxed(220, 0, 1280, 720),
    };
    let tall = Placement {
        canvas: [1280, 1000],
        frame: boxed(0, 0, 1280, 1000),
        plane: boxed(0, 140, 1280, 720),
    };
    let exact = Placement::draw_target([1280, 720])?;

    let mut sheet = wash(64);
    sheet.sprite.position = [-320, -240];
    sheet.sprite.size = [640, 480];
    let item = composed(&sheet)?;
    assert_eq!(item.reach, Reach::Cover);
    assert_eq!(edges(&item, &wide), (0.0, 0.0, 1720.0, 720.0));
    assert!(wide.covers_plane(item.pixels(&wide)));
    assert_eq!(edges(&item, &tall), (0.0, 0.0, 1280.0, 1000.0));
    assert_eq!(edges(&item, &exact), (0.0, 0.0, 1280.0, 720.0));

    let mut band = sheet.clone();
    band.sprite.size = [640, 100];
    let item = composed(&band)?;
    let (left, top, right, bottom) = edges(&item, &wide);
    assert_eq!((left, top, right), (220.0, 0.0, 1500.0));
    assert!(bottom < 160.0);
    assert!(!wide.covers_plane(item.pixels(&wide)));

    let mut turned = sheet.clone();
    turned.sprite.rotation = 0.5;
    assert_eq!(composed(&turned)?.reach, Reach::Layout);
    Ok(())
}
