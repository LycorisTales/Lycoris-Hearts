use super::*;

#[test]
fn a_book_fades_out_loads_reads_and_returns_through_the_retail_stages() -> std::io::Result<()> {
    assert!(
        CampBook::open(0x2A1, 3, true).is_none(),
        "only kind 4 reads"
    );
    assert!(
        CampBook::open(0x2A1, 4, false).is_none(),
        "OnPush warns instead"
    );
    let (mut book, first) = CampBook::open(0x2A1, 4, true).unwrap_or_else(|| unreachable!());
    assert_eq!(
        first,
        CampBookEffect::Fade {
            from: 0,
            to: 0x8000_0000
        }
    );
    // The view waits for the fade, then is created (windows hidden).
    assert!(book.run(true, 0, 1.0)?.0.is_empty());
    assert_eq!(book.run(false, 0, 1.0)?.0, vec![CampBookEffect::Created]);
    assert_eq!(book.message(), 10);
    // Loading waits for the talk data's packet count.
    assert!(book.run(false, 0, 1.0)?.0.is_empty());
    book.admit_pages(3);
    assert_eq!(
        book.run(false, 0, 1.0)?.0,
        vec![CampBookEffect::Fade {
            from: 0x8000_0000,
            to: 0
        }]
    );
    assert_eq!(book.arrow_clocks()[0], None, "no previous page on page 0");
    assert!(book.arrow_clocks()[1].is_some());
    // Input is ignored while the fade-in runs.
    assert!(book.run(true, crate::pad::R1, 1.0)?.0.is_empty());
    assert_eq!(
        book.run(false, crate::pad::L1, 1.0)?.0,
        vec![],
        "page 0 has no L1"
    );
    for page in 1..=2 {
        assert_eq!(
            book.run(false, crate::pad::R1, 1.0)?.0,
            vec![CampBookEffect::PageSound]
        );
        assert_eq!(book.page, page);
    }
    assert!(
        book.run(false, crate::pad::R1, 1.0)?.0.is_empty(),
        "last page"
    );
    assert!(book.arrow_clocks()[1].is_none() && book.arrow_clocks()[0].is_some());
    assert_eq!(
        book.run(false, crate::pad::CIRCLE, 1.0)?.0,
        vec![CampBookEffect::Fade {
            from: 0,
            to: 0x8000_0000
        }]
    );
    assert!(book.run(true, 0, 1.0)?.0.is_empty());
    let (effects, finished) = book.run(false, 0, 1.0)?;
    assert!(finished);
    assert_eq!(
        effects,
        vec![
            CampBookEffect::Deleted,
            CampBookEffect::Fade {
                from: 0x8000_0000,
                to: 0
            }
        ]
    );
    Ok(())
}

#[test]
fn the_book_holds_its_fade_to_black_until_the_next_fade() -> std::io::Result<()> {
    use crate::fade::{ColorFade, FadeEffect};
    let mut fade = ColorFade::new(0, 0x8000_0000, FADE_FRAMES, FADE_FLAGS | FADE_HOLD, 0)?;
    for _ in 0..20 {
        fade.run(1.0, false)?;
    }
    // Finished but still drawn black, so the book's stages move on (they
    // wait only for `IsWorkingFade` 1) without a frame of the scene.
    assert_eq!(FadeEffect::working(&fade), 3);
    assert!(fade.run(1.0, false)?.is_some());
    Ok(())
}
