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
    }
}

#[test]
fn script_wash_preserves_gs_alpha_and_sits_below_dialogue() -> io::Result<()> {
    let clear = overlay_item(&wash(0))?.ok_or_else(|| io::Error::other("clear sprite missing"))?;
    let white =
        overlay_item(&wash(128))?.ok_or_else(|| io::Error::other("white sprite missing"))?;
    assert_eq!(clear.rect, [-320.0, -213.0, 640.0, 428.0]);
    assert_eq!(clear.corners, [0x00ff_ffff; 4]);
    assert_eq!(white.corners, [0x80ff_ffff; 4]);
    assert_eq!(white.blend, BlendMode::Alpha);
    assert!(white.priority > crate::overlay::priority::DIALOGUE_TEXT);
    assert_eq!(white.alpha.selectors(), (0, 1, 0, 1));
    Ok(())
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
fn widescreen_sprite_uses_native_flagged_horizontal_multiplier() -> io::Result<()> {
    let mut sprite = wash(128);
    sprite.sprite.attribute |= 0x0800_0000;
    sprite.sprite.position = [-403, -224];
    sprite.sprite.size = [64, 64];
    let item = overlay_item_for_display(&sprite, true)?.unwrap();
    let OverlayKind::ScriptSprite { points, .. } = item.kind else {
        panic!("wrong geometry")
    };
    assert_eq!(
        f64::from_bits(points[0][0]),
        f64::from(-403.0f32 * f32::from_bits(0x3f3f_d9a1))
    );
    let placement = crate::overlay::Placement::draw_target([1280, 720])?;
    assert!(item.pixels(&placement).span(1280, 720).is_some());
    sprite.sprite.attribute &= !0x0800_0000;
    let item = overlay_item_for_display(&sprite, true)?.unwrap();
    assert!(item.pixels(&placement).span(1280, 720).is_none());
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
fn hidden_and_textured_sprites_do_not_become_solid_washes() -> io::Result<()> {
    let mut sprite = wash(128);
    sprite.sprite.attribute |= 0x8000_0000;
    assert!(overlay_item(&sprite)?.is_none());
    sprite.sprite.attribute &= !0x8000_0000;
    sprite.render_support = RenderSupport::Textured;
    sprite.sprite.attribute |= 0x1000_0000;
    assert!(compose(&sprite, &mut TextureCache::new(), false).is_err());
    Ok(())
}
