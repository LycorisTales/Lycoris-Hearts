//! Original-USA warp opener and point setter, read from source EVD bytes.
use lycoris_core::GameBuild;
use lycoris_engine::{
    commands::DecodedCommand,
    message::{
        WindowDispatch,
        window::{PlainAttach, WindowParam},
    },
    world::EventAssets,
};
use lycoris_formats::evd::Script;
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf};

#[test]
fn original_usa_warp_prediction_uses_authored_results_locals_and_literal_maps() -> io::Result<()> {
    use lycoris_engine::map_preloading::warp_destination;
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let (mut assets, build, _) = SourceAssets::open(&PathBuf::from(path))?;
    assert_eq!(build, GameBuild::Usa);
    let payload = assets
        .event_script(800, 4)?
        .ok_or_else(|| io::Error::other("USA Warp source missing"))?;
    let original = payload.to_vec();
    let destinations = [
        294, 278, 314, 249, 310, 49, 761, 237, 113, 80, 120, 220, 391, 500,
    ];
    assert_eq!(
        warp_destination(&payload, 0x530, 3),
        Some(294),
        "actual Window18 OPEN owns the hint"
    );
    for (point, map) in destinations.into_iter().enumerate() {
        assert_eq!(
            warp_destination(&payload, 0x54c, point as i32 + 3),
            Some(map)
        );
    }
    for rejected in [-1, 0, 1, 2, 17, 999] {
        assert_eq!(warp_destination(&payload, 0x54c, rejected), None);
    }
    assert_eq!(&*payload, &original, "prediction cannot write the source");
    let mut renamed = original.clone();
    for word in renamed.chunks_exact_mut(4) {
        let value = u32::from_le_bytes(word.try_into().unwrap());
        if value == 1009 || value == 0x6000_03f1 {
            word.copy_from_slice(&(value - 2).to_le_bytes());
        }
    }
    renamed[0x67c..0x680].copy_from_slice(&777u32.to_le_bytes());
    assert_eq!(warp_destination(&renamed, 0x54c, 3), Some(777));
    renamed[0x67a] |= 0x80; // native Command40 event-value operand
    assert_eq!(warp_destination(&renamed, 0x54c, 3), None);
    let mut changed_flow = original;
    changed_flow[0x5c8] = 0x14; // unproven store replaces fade; fail closed
    assert_eq!(warp_destination(&changed_flow, 0x54c, 3), None);
    Ok(())
}

#[test]
fn original_usa_map_warp_opener_and_global_point_setter_decode() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(PathBuf::from) else {
        return Ok(());
    };
    if !path.exists() {
        println!("skipped: no USA game source");
        return Ok(());
    }
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    let map = assets
        .map_script(761, 100)?
        .ok_or_else(|| io::Error::other("map761/script100 missing"))?;
    let map = Script::parse_slice(&map, 1024 * 1024, 4096)?;
    let opener = DecodedCommand::from_instruction(&map.script.instruction(0x158)?)?;
    assert_eq!(
        (opener.opcode, opener.argument, opener.word(0)?),
        (0x1b, 0, 0x0001_0012)
    );
    let dispatch = WindowDispatch::decode(&opener, (0, 0))?;
    assert_eq!((dispatch.window, dispatch.message), (18, 1));
    assert_eq!(
        dispatch.param,
        WindowParam::Plain {
            attach: Some(PlainAttach::WarpCharacterActData),
        }
    );

    let event = assets
        .event_script(800, 4)?
        .ok_or_else(|| io::Error::other("event800/script4 missing"))?;
    let event = Script::parse_slice(&event, 1024 * 1024, 4096)?;
    let setter = DecodedCommand::from_instruction(&event.script.instruction(0x30)?)?;
    assert_eq!(
        (setter.opcode, setter.argument, setter.word(0)?),
        (0x1b, 1, 0x0007_0012)
    );
    let dispatch = WindowDispatch::decode(&setter, (0, 0))?;
    assert_eq!(dispatch.param, WindowParam::Warp { point: 1 });
    Ok(())
}
