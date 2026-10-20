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
fn native_black_fan_writes_destination_alpha_and_restores_live_scene()
-> Result<(), Box<dyn std::error::Error>> {
    let (device, queue) = device()?;
    let mask = BattleInArtwork {
        dimensions: [128, 128],
        alpha: vec![128; 128 * 128],
    };
    let mut pass = BattleInPass::new(&device, &queue, &mask);
    let target = Image::new(&device, "battle fade fixture scene");
    let frozen = solid([40, 80, 120, 128]);
    target.import(&queue, &frozen)?;
    pass.capture(&device, &queue, &target.view, 17);
    target.import(&queue, &solid([200, 20, 90, 255]))?;
    let mut frame = frame();
    pass.draw(&device, &queue, &target.view, frame)?;
    let outgoing = target.export(&device, &queue)?;
    assert_eq!(
        centre(&outgoing),
        [40, 80, 120, 0],
        "black additive fan must keep its source RGB; destination alpha selects frozen scene"
    );
    frame.sequence = 2;
    frame.restore_scene = true;
    target.import(&queue, &solid([200, 20, 90, 255]))?;
    pass.draw(&device, &queue, &target.view, frame)?;
    let incoming = target.export(&device, &queue)?;
    assert_eq!(
        centre(&incoming),
        [200, 20, 90, 0],
        "ResumePop uses the actual incoming scene through the same destination alpha"
    );
    target.import(&queue, &solid([1, 2, 3, 4]))?;
    pass.draw(&device, &queue, &target.view, frame)?;
    assert_eq!(
        target.export(&device, &queue)?,
        incoming,
        "redraw must reuse completed blur output without another feedback step"
    );
    frame.previous_color ^= 1;
    assert!(
        pass.draw(&device, &queue, &target.view, frame).is_err(),
        "same native sequence cannot change colour state"
    );
    Ok(())
}

#[test]
fn feedback_and_capture_survive_restore_as_distinct_native_images()
-> Result<(), Box<dyn std::error::Error>> {
    let (device, queue) = device()?;
    let mask = BattleInArtwork {
        dimensions: [128, 128],
        alpha: vec![0; 128 * 128],
    };
    let mut pass = BattleInPass::new(&device, &queue, &mask);
    let target = Image::new(&device, "battle fade restore fixture");
    target.import(&queue, &solid([128, 128, 128, 128]))?;
    pass.capture(&device, &queue, &target.view, 17);
    let mut frame = frame();
    frame.clut_low = 1;
    frame.clut_high = 128;
    pass.draw(&device, &queue, &target.view, frame)?;
    let (capture, feedback) = pass.export(&device, &queue)?;
    assert_eq!(centre(&capture), [128, 128, 128, 128]);
    assert_eq!(
        centre(&feedback),
        [129, 129, 129, 0],
        "zero CLUT alpha exposes the zoomed feedback blit"
    );
    assert_ne!(capture, feedback);
    let mut restored = BattleInPass::new(&device, &queue, &mask);
    restored.import(&queue, 17, pass.sequence, &pass.words, &capture, &feedback)?;
    frame.sequence = 2;
    pass.draw(&device, &queue, &target.view, frame)?;
    let expected = pass.feedback.export(&device, &queue)?;
    restored.draw(&device, &queue, &target.view, frame)?;
    assert_eq!(restored.feedback.export(&device, &queue)?, expected);
    frame.sequence = 1;
    assert!(restored.draw(&device, &queue, &target.view, frame).is_err());
    Ok(())
}

#[test]
fn native_capture_preserves_all_framebuffer_alpha_bits_and_plane_writes()
-> Result<(), Box<dyn std::error::Error>> {
    let (device, queue) = device()?;
    let mask = BattleInArtwork {
        dimensions: [128, 128],
        alpha: vec![128; 128 * 128],
    };
    let mut pass = BattleInPass::new(&device, &queue, &mask);
    let target = Image::new(&device, "battle GS alpha boundary fixture");
    target.import(&queue, &solid([40, 80, 120, 192]))?;
    pass.capture(&device, &queue, &target.view, 17);
    let (capture, feedback) = pass.export(&device, &queue)?;
    assert_eq!(centre(&capture), [40, 80, 120, 192]);
    assert_eq!(feedback, capture);
    let mut frame = frame();
    frame.plane_color = 3 << 24;
    pass.draw(&device, &queue, &target.view, frame)?;
    assert_eq!(
        centre(&pass.feedback.export(&device, &queue)?),
        [39, 78, 117, 3]
    );
    assert_eq!(centre(&target.export(&device, &queue)?), [39, 78, 117, 3]);
    pass.copy_feedback(&device, &queue, &target.view)?;
    assert_eq!(centre(&target.export(&device, &queue)?), [39, 78, 117, 3]);
    frame.sequence += 1;
    frame.plane_color = 128 << 24;
    pass.draw(&device, &queue, &target.view, frame)?;
    assert_eq!(
        centre(&pass.feedback.export(&device, &queue)?),
        [0, 0, 0, 128]
    );
    assert_eq!(centre(&target.export(&device, &queue)?), [0, 0, 0, 128]);
    Ok(())
}

#[test]
fn native_frame_signature_preserves_raw_float_bits_and_complete_geometry() {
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

#[test]
fn restore_fan_reaches_the_draw_buffer_corners() -> Result<(), Box<dyn std::error::Error>> {
    let (device, queue) = device()?;
    let mask = BattleInArtwork {
        dimensions: [128, 128],
        alpha: vec![128; 128 * 128],
    };
    let corner = |rgba: &[u8]| -> [u8; 4] {
        let at = (640 + 2) * 4;
        rgba[at..at + 4].try_into().unwrap()
    };
    // Run_Blur state6: fan scale 0.5, a full-alpha fan from a zero CLUT.
    let restore = |display_size: [u16; 2]| BattleInFrame {
        display_size,
        center: display_size.map(|value| f32::from(value / 2)),
        fan_scale: 0.5,
        clut_high: 0,
        restore_scene: true,
        ..frame()
    };
    let draw = |display_size| -> Result<[u8; 4], Box<dyn std::error::Error>> {
        let mut pass = BattleInPass::new(&device, &queue, &mask);
        let target = Image::new(&device, "battle fade corner fixture");
        target.import(&queue, &solid([40, 80, 120, 128]))?;
        pass.capture(&device, &queue, &target.view, 17);
        target.import(&queue, &solid([200, 20, 90, 255]))?;
        pass.draw(&device, &queue, &target.view, restore(display_size))?;
        Ok(corner(&target.export(&device, &queue)?))
    };
    // DB+0x3C6C/+0x3C6E: at 576x416 the decagon's vertices sit on the
    // corners, so the live scene replaces the corner like the rest of the fan.
    assert_eq!(draw([576, 416])?, [200, 20, 90, 0]);
    // A 640x224 decagon leaves each corner outside the fan, where only
    // CurrFrmBlt's 0x40 alpha restores the live scene.
    assert_ne!(draw([640, 224])?, [200, 20, 90, 0]);
    Ok(())
}
