use super::*;

fn device() -> Result<(wgpu::Device, wgpu::Queue), Box<dyn std::error::Error>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    Ok(pollster::block_on(
        adapter.request_device(&Default::default()),
    )?)
}
fn solid(colour: [u8; 4]) -> Vec<u8> {
    colour.into_iter().cycle().take(IMAGE_BYTES).collect()
}
fn frame() -> BattleInFrame {
    BattleInFrame {
        id: 17,
        sequence: 1,
        capture_pending: false,
        state: 3,
        capture_size: [640, 224],
        display_size: [640, 224],
        center: [320.0, 112.0],
        uv_center: [0.5, 0.5],
        rotation: 0.0,
        zoom: 1.0,
        fan_scale: 1.0,
        capture_scale: 1.0,
        center_alpha: 128,
        edge_alpha: 128,
        clut_low: 0,
        clut_high: 128,
        previous_color: 0x80808080,
        plane_color: 0,
        restore_scene: false,
    }
}
fn centre(rgba: &[u8]) -> [u8; 4] {
    rgba[(112 * 640 + 320) * 4..(112 * 640 + 320) * 4 + 4]
        .try_into()
        .unwrap()
}

#[test]
fn black_fan_writes_destination_alpha_and_restores_live_scene()
-> Result<(), Box<dyn std::error::Error>> {
    let (device, queue) = device()?;
    let mask = BattleInArtwork {
        dimensions: [128, 128],
        alpha: vec![128; 128 * 128],
    };
    let mut pass = BattleInPass::new(&device, &queue, &mask);
    let target = Image::new(&device, "battle fade fixture scene", MEDIA_SIZE);
    let frozen = solid([40, 80, 120, 128]);
    let none = CanvasExtent::NONE;
    target.import(&queue, &frozen)?;
    pass.capture(&device, &queue, &target.view, 17, none);
    target.import(&queue, &solid([200, 20, 90, 255]))?;
    let mut frame = frame();
    pass.draw(&device, &queue, &target.view, frame, none)?;
    let outgoing = target.export(&device, &queue)?;
    assert_eq!(
        centre(&outgoing),
        [40, 80, 120, 0],
        "black additive fan must keep its source RGB; destination alpha selects frozen scene"
    );
    frame.sequence = 2;
    frame.restore_scene = true;
    target.import(&queue, &solid([200, 20, 90, 255]))?;
    pass.draw(&device, &queue, &target.view, frame, none)?;
    let incoming = target.export(&device, &queue)?;
    assert_eq!(
        centre(&incoming),
        [200, 20, 90, 0],
        "ResumePop uses the actual incoming scene through the same destination alpha"
    );
    target.import(&queue, &solid([1, 2, 3, 4]))?;
    pass.draw(&device, &queue, &target.view, frame, none)?;
    assert_eq!(
        target.export(&device, &queue)?,
        incoming,
        "redraw must reuse completed blur output without another feedback step"
    );
    frame.previous_color ^= 1;
    assert!(
        pass.draw(&device, &queue, &target.view, frame, none)
            .is_err(),
        "same native sequence cannot change colour state"
    );
    Ok(())
}

#[test]
fn strip_bounds_cover_partial_pixels_and_clip_at_canvas_edges() {
    let size = [640, 224];
    let extent = [640., 448.];
    assert_eq!(
        strip_bounds([64.5, 129., -1., 450.], extent, size),
        [63, 0, 67, 224]
    );
    assert_eq!(strip_bounds([-20., -10., 0., 448.], extent, size)[2], 0);
    assert_eq!(
        strip_bounds([f32::NAN, 1., 0., 1.], extent, size),
        [0, 0, 640, 224]
    );
}

#[test]
fn fit_canvas_continues_native_strips_to_its_edges() {
    let unscaled = canvas_strips(576.0, 9, [0.0, 0.0, 576.0, 416.0]);
    let native: Vec<[f32; 2]> = (0..9u64)
        .map(|strip| {
            [
                576.0 * (strip as f32 / 9.0),
                576.0 * ((strip + 1) as f32 / 9.0),
            ]
        })
        .collect();
    assert_eq!(unscaled, native, "the unscaled frame keeps all nine strips");
    let window = canvas_window([576.0, 416.0], CanvasExtent { x: 2.0, y: 1.0 });
    let wide = canvas_strips(576.0, 9, window);
    assert_eq!(wide.len(), 19);
    assert_eq!((wide[0][0], wide[18][1]), (-288.0, 864.0));
    assert_eq!(
        &wide[5..14],
        &native[..],
        "the composed frame's strips stay native"
    );
    assert_eq!(image_size(CanvasExtent::NONE), MEDIA_SIZE);
}

#[test]
fn frame_signature_preserves_raw_float_bits_and_complete_geometry() {
    let mut frame = frame();
    let original = frame_words(frame);
    assert_eq!(original.len(), FRAME_WORDS);
    frame.center[0] = -0.0;
    let negative = frame_words(frame);
    frame.center[0] = 0.0;
    assert_ne!(negative, frame_words(frame));
    frame.clut_high = 255;
    assert_ne!(original, frame_words(frame));
}
