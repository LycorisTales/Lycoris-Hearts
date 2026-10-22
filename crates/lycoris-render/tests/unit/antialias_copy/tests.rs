use super::*;
use lycoris_engine::{commands::DecodedCommand, world::global_visual::SwapAdmission};

fn filled(pixels: usize, colour: [u8; 4]) -> Vec<u8> {
    colour.repeat(pixels)
}
fn source(generation: u64) -> CompletedSource {
    CompletedSource {
        generation,
        tick: 40,
        prepared_identity: [generation as u8; 32],
    }
}
fn owner(progressive: bool) -> GlobalVisualState {
    let mut owner = GlobalVisualState::default();
    owner
        .install_config(CopyConfig::ordinary(progressive))
        .unwrap();
    owner
}
fn command(bits: u32) -> DecodedCommand {
    DecodedCommand {
        offset: 0xf5c,
        header: 0x0001_0268,
        opcode: 0x68,
        argument: 1,
        operand_count: 2,
        keep_going: false,
        operands: vec![bits, 0x0010_0001],
    }
}
fn operation(sequence: u64, source: CompletedSource, plan: CopyPlan, field: u8) -> CopyOperation {
    CopyOperation {
        sequence,
        source_generation: source.generation,
        source_tick: source.tick,
        prepared_identity: source.prepared_identity,
        plan,
        field,
    }
}
fn next(owner: &mut GlobalVisualState, flags: &mut u8, source: CompletedSource) -> CopyOperation {
    owner
        .main_loop_swap(
            SwapAdmission {
                event_serial: owner.event_serial + 1,
                source_generation: source.generation,
                source_tick: source.tick,
                prepared_identity: source.prepared_identity,
                native_field: 1,
                queue_primary: true,
            },
            flags,
        )
        .unwrap()
        .queued
        .unwrap()
}

#[test]
fn opposing_channels_use_twelve_over_128_integer_history_and_native_alpha() -> io::Result<()> {
    let config = CopyConfig::ordinary(true);
    let s = filled(SOURCE_BYTES / 4, [255, 0, 255, 37]);
    let h = filled(display_bytes(config) / 4, [0, 255, 128, 99]);
    let plan = CopyPlan::compile(config, 0x3dcc_cccd, 2, 1)?;
    let output = copy_pixels(&s, &h, plan, 0)?;
    // Independent ALPHA_2=44 integers: (255*12)>>7=23,
    // ((-255*12)>>7)+255=231, ((127*12)>>7)+128=139.
    assert!(
        output
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [23, 231, 139, 12])
    );
    let replacement = copy_pixels(
        &s,
        &h,
        CopyPlan::compile(config, 1.0f32.to_bits(), 3, 0)?,
        0,
    )?;
    assert!(
        replacement
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [255, 0, 255, 128])
    );
    let disabled = copy_pixels(&s, &h, CopyPlan::compile(config, 0, 1, 0)?, 0)?;
    assert_eq!(disabled[..4], [255, 0, 255, 37]);
    let signed_zero = copy_pixels(
        &s,
        &h,
        CopyPlan::compile(config, (-0.0f32).to_bits(), 1, 0)?,
        0,
    )?;
    assert_eq!(disabled, signed_zero);
    Ok(())
}

#[test]
fn whole_target_overwrite_bootstrap_is_independent_of_every_preceding_channel() -> io::Result<()> {
    let source_pixels: Vec<u8> = (0..SOURCE_BYTES)
        .map(|index| ((index * 37 + index / 41) % 256) as u8)
        .collect();
    for progressive in [false, true] {
        let config = CopyConfig::ordinary(progressive);
        let preceding_a = vec![0; display_bytes(config)];
        let preceding_b = vec![255; display_bytes(config)];
        for bits in [0, 0x8000_0000, 0x3f80_0000] {
            let plan = CopyPlan::compile(config, bits, 1, 0)?;
            for field in [0, 1] {
                let expected_a = copy_pixels(&source_pixels, &preceding_a, plan, field)?;
                let expected_b = copy_pixels(&source_pixels, &preceding_b, plan, field)?;
                assert_eq!(expected_a, expected_b);
                let copy = operation(17, source(3), plan, field);
                let history =
                    NativeCopyHistory::from_overwrite(9, [7; 32], source(3), copy, &source_pixels)?;
                assert_eq!(history.source_rgba(), source_pixels);
                assert_eq!(history.display_rgba(), expected_a);
                assert_eq!(history.completed_display(), Some(display_stamp(copy)));
                assert_eq!(
                    history.retained_bytes(),
                    SOURCE_BYTES + display_bytes(config)
                );
            }
        }
    }
    Ok(())
}

#[test]
fn strip_seam_uses_quantised_packet_xy_instead_of_a_uniform_rescale() -> io::Result<()> {
    let mut s = vec![0; SOURCE_BYTES];
    for y in 0..usize::from(DRAW_HEIGHT) {
        for x in 0..usize::from(DRAW_WIDTH) {
            let offset = (y * usize::from(DRAW_WIDTH) + x) * 4;
            s[offset..offset + 4].copy_from_slice(&[if x % 2 == 0 { 0 } else { 255 }, 0, 0, 83]);
        }
    }
    let config = CopyConfig::ordinary(true);
    let h = vec![7; display_bytes(config)];
    let output = copy_pixels(&s, &h, CopyPlan::compile(config, 0, 1, 0)?, 0)?;
    // Strip8 XY=[4551,5119], UV=[4096,4608]. At destination319:
    // floor((5104-4551)*512/568)+4096-8 =4586 => texel286,fraction10.
    // A uniform 0.9 map gives fraction9 and the wrong143 instead of159.
    assert_eq!(output[319 * 4], 159);
    assert_eq!(output[320 * 4], 127);
    assert_eq!(output[0], 0); // Native half-texel clamp, not black padding.
    assert_eq!(output[319 * 4 + 3], 83); // Disabled ABE/TCC RGBA.
    Ok(())
}

#[test]
fn malformed_or_undrained_history_is_rejected_before_existing_pixels_change() -> io::Result<()> {
    let mut owner = owner(true);
    let config = CopyConfig::ordinary(true);
    let mut flags = 0;
    let mut history = NativeCopyHistory::from_anchor(
        1,
        [9; 32],
        config,
        source(1),
        &filled(SOURCE_BYTES / 4, [11, 22, 33, 44]),
        &filled(display_bytes(config) / 4, [55, 66, 77, 88]),
    )?;
    let copy = next(&mut owner, &mut flags, source(1));
    assert!(history.export_cut(&owner).is_err()); // Queued Copy not completed.
    history.copy(1, copy)?;
    let cut = history.export_cut(&owner)?;
    let before = history.future_digest(&owner);
    let mut bad = cut.clone();
    bad.source_rgba.pop();
    assert!(NativeCopyHistory::from_cut(2, [9; 32], &owner, &bad).is_err());
    let mut bad = cut.clone();
    bad.display_rgba[0] ^= 1;
    assert!(NativeCopyHistory::from_cut(2, [9; 32], &owner, &bad).is_err());
    assert!(NativeCopyHistory::from_cut(2, [8; 32], &owner, &cut).is_err());
    let mut other_owner = owner.clone();
    other_owner.command(&command(0x3dcc_cccd), &mut flags)?;
    assert!(NativeCopyHistory::from_cut(2, [9; 32], &other_owner, &cut).is_err());
    assert_eq!(history.future_digest(&owner), before);
    Ok(())
}
