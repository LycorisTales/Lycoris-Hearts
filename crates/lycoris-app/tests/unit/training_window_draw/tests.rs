use super::*;
use lycoris_core::GameBuild;
use lycoris_engine::{message::AttachMode, world::EventAssets};

#[test]
#[ignore = "requires original USA font, PAF8 and event800 messages"]
fn actual_usa_training_raw_numbers_and_questions_compose_with_packet_text() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE required"))?;
    let path = std::path::Path::new(&path);
    let source =
        lycoris_formats::source::open_source(path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let page = CampCardPage::load(source.as_ref(), GameBuild::Usa)?;
    let font = Font::load(source.as_ref(), GameBuild::Usa, &Default::default())?;
    let (mut assets, _, _) = lycoris_session_assets::SourceAssets::open(path)?;
    let mut packets = std::collections::BTreeMap::new();
    for number in 0..=24 {
        let asset = assets
            .message_asset(
                AttachMode::ScriptMessages,
                800,
                3,
                Some(994),
                (1, 0),
                number,
            )?
            .ok_or_else(|| io::Error::other(format!("source Training packet {number} missing")))?;
        packets.insert(number, asset.packet);
    }
    let mut state = TrainingSnapshot::new(1, std::array::from_fn(|i| (i % 4) as u8));
    state.send(11);
    state.run(9., None);
    for wide in [false, true] {
        let mut items = Vec::new();
        let mut images = Vec::new();
        draw_training(
            &mut items,
            &mut images,
            &page,
            &font,
            None,
            &state,
            wide,
            |id| Ok(packets.get(&id).cloned()),
            &mut Vec::new(),
            None,
        )?;
        assert!(
            items.len() > 30,
            "real plates and text must compose, wide={wide}"
        );
    }
    let prims = primitives(page.member(320).unwrap());
    let zero = font.glyph_for_shift_jis(0x4f82).unwrap();
    let one = font.glyph_for_shift_jis(0x5082).unwrap();
    let question = font.glyph_for_shift_jis(0x4881).unwrap();
    let mut runs = Vec::new();
    select_words_run(&mut runs, &font, &prims, 8, &[zero, one, 0], [0, 0], None)?;
    assert_eq!(
        runs[0]
            .page
            .lines
            .iter()
            .map(|l| l.glyphs.len())
            .sum::<usize>(),
        2
    );
    let mut questions = vec![question; 20];
    questions.push(0);
    select_words_run(&mut runs, &font, &prims, 30, &questions, [0, 0], None)?;
    assert_eq!(
        runs[1]
            .page
            .lines
            .iter()
            .map(|l| l.glyphs.len())
            .sum::<usize>(),
        20
    );
    let invalid_packet: Vec<_> = questions
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    assert!(
        select_packet_run(
            &mut runs,
            &font,
            &prims,
            30,
            Some(&invalid_packet),
            [0, 0],
            None
        )
        .is_err(),
        "RMF header validation stays strict"
    );
    Ok(())
}
