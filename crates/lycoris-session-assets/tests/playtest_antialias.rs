//! Original USA event500/script3 Command68 bytes through the actual source
//! provider and production writer. This is not a reconstructed map135 launch
//! or a recording of its unavailable native GS interrupt/painting order.
use lycoris_core::{GameBuild, sha256::Sha256};
use lycoris_engine::{
    accuracy::AccuracyPolicy,
    checkpoint::WorldState,
    commands::{
        DecodedCommand,
        request::{EffectCommand, EngineRequest, RequestOrigin},
    },
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_formats::evd::Script;
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf};

#[test]
#[ignore = "requires the original USA ISO; set LYCORIS_USA_ISO"]
fn actual_event500_3_aa_signatures_keep_raw_pending_state_and_strict_video_guard() -> io::Result<()>
{
    let path = std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("original USA ISO required"))?;
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    let payload = assets
        .payload(false, 500, 3)?
        .ok_or_else(|| io::Error::other("event500/script3 EVD is absent"))?;
    assert_eq!(payload.len(), 32_144);
    assert_eq!(
        Sha256::digest_hex(&payload),
        "9bc7db1209834d72f13d955e67b99b56f1337c19d933a8078b055f06ae532012"
    );
    let script = Script::parse_slice(&payload, payload.len(), 65_536)?;
    let mut preview = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Preview,
            ..PlaybackPolicy::default()
        },
    );
    preview.application.flags_174 = 0x81;
    for (tick, offset, header, words) in [
        (4182, 0xf5c, 0x0001_0268, [0x3dcc_cccd, 0x0010_0001]),
        (4344, 0x110c, 0x8001_0268, [0x3f80_0000, 0]),
    ] {
        let command = DecodedCommand::from_instruction(&script.script.instruction(offset)?)?;
        assert_eq!(
            (
                command.header,
                command.argument,
                command.operands.as_slice()
            ),
            (header, 1, words.as_slice())
        );
        assert_eq!(command.ordinary_next(), offset + 12);
        let request = EngineRequest::Effect(EffectCommand {
            origin: RequestOrigin {
                tick,
                slot: 2,
                mode: 1,
                script: 3,
            },
            command,
        });
        let mut strict = World::new(GameBuild::Usa, PlaybackPolicy::default());
        strict.application.flags_174 = 1;
        let error = strict.execute(&mut assets, request.clone()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(error.to_string().contains("CB10d"));
        assert!(strict.global_visual.is_pristine());
        assert_eq!(strict.application.flags_174, 1);
        preview.execute(&mut assets, request)?;
        assert_eq!(preview.global_visual.blend_bits, words[0]);
        assert!(preview.global_visual.enabled);
        assert!(preview.global_visual.rebuild_requested);
        assert_eq!(preview.application.flags_174, 0x83);
        // No event/Copy is invented merely because source code was reached.
        assert_eq!(
            (
                preview.global_visual.event_serial,
                preview.global_visual.copy_serial
            ),
            (0, 0)
        );
        let checkpoint = WorldState::capture(&preview);
        let saved = preview.global_visual.clone();
        let digest = preview.seeded_digest("source-fixture".into());
        preview
            .global_visual
            .reset_parameter(&mut preview.application.flags_174)?;
        checkpoint.restore(&mut preview)?;
        assert_eq!(preview.global_visual, saved);
        assert_eq!(preview.seeded_digest("source-fixture".into()), digest);
    }
    assert_eq!(preview.global_visual.writer_serial, 2);
    Ok(())
}
