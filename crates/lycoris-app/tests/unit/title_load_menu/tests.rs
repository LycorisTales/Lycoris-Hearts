use super::*;
#[test]
fn title_sound_publication_preserves_order_and_operands() {
    use lycoris_engine::{
        message::save_load_window::Sound,
        world::audio::{AudioRequestKind, SeParams},
    };
    let p = menu_audio_publication(
        42,
        vec![
            Sound::Cursor,
            Sound::Decide,
            Sound::Cancel,
            Sound::Warning,
            Sound::Complete,
        ],
    );
    assert_eq!(p.requests.len(), 5);
    for (index, r) in p.requests.iter().enumerate() {
        assert_eq!((r.tick, r.generation, r.order), (42, 0, index));
        assert_eq!(
            r.kind,
            AudioRequestKind::SePlay {
                bank: 0,
                id: index as u32,
                packed: 0,
                positional: false,
                in_world: false,
                spatial: None,
                params: SeParams {
                    p5: 0,
                    p6: 112,
                    p7: 64,
                    p8: 0
                }
            }
        );
    }
    assert!(menu_audio_publication(43, vec![]).requests.is_empty());
}
