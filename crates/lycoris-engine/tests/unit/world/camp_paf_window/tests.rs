use super::*;
use std::io;
fn source() -> io::Result<paf::PafArchive> {
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE required"))?;
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    paf::read_archive(source.as_ref(), 5, 32 * 1024 * 1024)?
        .ok_or_else(|| io::Error::other("USA PAF5 missing"))
}
fn member(archive: &paf::PafArchive, id: u16) -> Arc<Paf> {
    Arc::new(
        archive
            .member(usize::from(id), &paf::Limits::default())
            .unwrap()
            .unwrap(),
    )
}
#[test]
#[ignore = "requires original USA PAF5"]
fn actual_usa_finite_row_queue_waits_for_handle_removal() -> io::Result<()> {
    let archive = source()?;
    let mut window = CampPafWindow::new(&member(&archive, 20));
    assert!(window.play(32, member(&archive, 32), false, 1.0));
    assert!(window.play(36, member(&archive, 36), true, 1.0));
    let mut positions = vec![-331];
    for tick in 1..=12 {
        window.run_primitives(1.0);
        if tick == 5 {
            assert!(window.playing[0].finished);
            assert_eq!(
                window.queued.len(),
                1,
                "finished flag is not handle retirement"
            );
        }
        window.run_window(1.0);
        positions.push(
            window.pose.evaluate(0.0, [0, 0]).primitives[2]
                .position
                .unwrap()[0],
        );
    }
    // Independent original PAF32 keys8,9,8,9,8; PAF36 keys3,3,3,3,4.
    assert_eq!(
        positions,
        [
            -331, -323, -314, -306, -297, -289, -289, -286, -283, -280, -277, -273, -273
        ]
    );
    assert!(window.playing.is_empty() && window.queued.is_empty());
    Ok(())
}
#[test]
#[ignore = "requires original USA PAF5"]
fn actual_usa_card_setup_entry_focus_release_and_exit_lifetimes() -> io::Result<()> {
    let archive = source()?;
    let mut card = CampPafWindow::with_setup(252, member(&archive, 252), 1.0).unwrap();
    assert!(card.play(254, member(&archive, 254), true, 1.0));
    assert!(card.play(260, member(&archive, 260), true, 1.0));
    let x = |card: &CampPafWindow| {
        card.pose.evaluate(0.0, [0, 0]).primitives[6]
            .position
            .unwrap()[0]
    };
    assert_eq!(x(&card), 22);
    // Original254 has no motion before key11, then -53/-54 eight times.
    // Setup's retirement postpones its first key until global Run12.
    for tick in 1..=26 {
        card.run_primitives(1.0);
        card.run_window(1.0);
        match tick {
            1 | 11 => assert_eq!(x(&card), 22),
            12 => assert_eq!(x(&card), -31),
            19 | 20 => assert_eq!(x(&card), -406),
            21 => assert_eq!(x(&card), -409),
            25 | 26 => assert_eq!(x(&card), -421),
            _ => (),
        }
    }
    assert!(card.idle());
    // OnPush releases before the following controller Run deletes the
    // list. Delete stops the remaining release and the pending queue.
    card.play(262, member(&archive, 262), true, 1.0);
    card.run_primitives(1.0);
    assert_eq!(x(&card), -418);
    card.play(260, member(&archive, 260), true, 1.0);
    assert!(card.play_exit(258, member(&archive, 258), 1.0));
    assert!(card.queued.is_empty());
    for tick in 1..=9 {
        card.run_primitives(1.0);
        card.run_window(1.0);
        if tick < 9 {
            assert!(
                !card.idle(),
                "card exit cannot use VP/money's four-frame lifetime"
            );
        }
    }
    assert_eq!(x(&card), -12); // PAF258: 53, six*50, 53.
    assert!(card.idle());
    Ok(())
}
#[test]
#[ignore = "requires original USA PAF5"]
fn actual_usa_row_repeated_callbacks_preserve_pool_without_history_growth() -> io::Result<()> {
    let archive = source()?;
    let mut window = CampPafWindow::new(&member(&archive, 20));
    let mut rest = window.pose.evaluate(0.0, [0, 0]).primitives;

    rest[1].texture_page = Some(4271114);
    for _ in 0..32 {
        window.play(32, member(&archive, 32), false, 1.0);
        window.play(36, member(&archive, 36), true, 1.0);
        for _ in 0..12 {
            window.run_primitives(1.0);
            window.run_window(1.0);
        }
        assert_eq!(
            window.pose.evaluate(0.0, [0, 0]).primitives[2].position,
            Some([-273, -119])
        );
        window.play(40, member(&archive, 40), true, 1.0);
        window.play(34, member(&archive, 34), false, 1.0);
        for _ in 0..12 {
            window.run_primitives(1.0);
            window.run_window(1.0);
        }
        assert_eq!(window.pose.evaluate(0.0, [0, 0]).primitives, rest);
        assert_eq!(window.pose.blocks.len(), 1);
        assert_eq!(window.pose.blocks[0].records.len(), 4);
        assert!(window.playing.is_empty() && window.queued.is_empty());
    }
    Ok(())
}
