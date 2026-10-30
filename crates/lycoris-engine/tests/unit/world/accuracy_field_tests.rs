use super::*;
use crate::game_state::{ITEM_PARAMETER_BYTES, SessionSeed};

struct Assets;
impl EventAssets for Assets {}

fn seeded_world() -> io::Result<World> {
    let seed = SessionSeed::blank(
        GameBuild::Usa,
        "p00-guard-fixture".into(),
        vec![0; ITEM_PARAMETER_BYTES].into(),
    )?;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    Ok(world)
}

#[test]
fn proper_current_speaker_follows_two_callbacks_in_one_packet() -> io::Result<()> {
    use crate::message::{AttachMode, SpeakerEntry, TalkRmfRequest};
    let mut world = seeded_world()?;
    for (character, words) in [(7, vec![0x61u16, 0x62]), (8, vec![0x71u16, 0x72, 0x73])] {
        let name = &mut world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .people
            .get_mut(character)
            .unwrap()
            .prefix_mut()[0x2c..0x4c];
        name.fill(0);
        for (at, word) in words.into_iter().enumerate() {
            name[at * 2..at * 2 + 2].copy_from_slice(&word.to_le_bytes());
        }
    }
    let mut packet = vec![0, 0, 0, 0, 2, 0, 0, 0];
    packet.extend_from_slice(&[7, 0, 0, 0, 8, 0, 0, 0]);
    packet.extend_from_slice(&[0x0f, 0x25, 0, 0, 0, 0]);
    packet.extend_from_slice(&[0x0e, 0x20, 1, 0, 0, 0]);
    packet.extend_from_slice(&[0x0f, 0x66, 0, 0, 0xb2, 0x26]); // 9906
    packet.extend_from_slice(&[0; 8]); // 0F 66 declares fourteen bytes
    packet.extend_from_slice(&[0x0e, 0x20, 2, 0, 0, 0]);
    packet.extend_from_slice(&[0x0f, 0x66, 0, 0, 0xb2, 0x26]); // 9906 again
    packet.extend_from_slice(&[0; 8]);
    packet.extend_from_slice(&[0, 0]);
    let request = TalkRmfRequest {
        attach_mode: AttachMode::ScriptMessages,
        character: SpeakerEntry {
            character: 1,
            variant: 0,
        },
        explicit_character: false,
        speaker_default: SpeakerEntry {
            character: 1,
            variant: 0,
        },
        packet: 0,
        raise_obi: false,
        argument5: false,
    };
    assert!(world.talk.start(&request, packet.into(), 0, 1)?);
    let mut max_revealed = 0;
    let mut max_laid = 0;
    let mut checkpoint = None;
    for tick in 1..=128 {
        world.resolve_talk_proper(&mut Assets, &[0; 256])?;
        world.talk.step(1.0, tick, false)?;
        let snapshot = world.talk.runtime.snapshot(tick);
        max_revealed = max_revealed.max(snapshot.revealed);
        max_laid = max_laid.max(snapshot.total);
        if max_revealed == 1 && checkpoint.is_none() {
            checkpoint = Some((tick, world.clone()));
        }
        if max_revealed == 5 {
            break;
        }
    }
    assert_eq!(
        max_revealed, 5,
        "each 9906 callback must use the speaker selected just before it"
    );
    assert_eq!(
        max_laid, 5,
        "the visible page reserves both active speaker names"
    );
    let (checkpoint_tick, mut restored) = checkpoint.expect("first speaker's Proper is mid-flight");
    let mut restored_revealed = 0;
    for tick in checkpoint_tick + 1..=128 {
        restored.resolve_talk_proper(&mut Assets, &[0; 256])?;
        restored.talk.step(1.0, tick, false)?;
        restored_revealed = restored_revealed.max(restored.talk.runtime.snapshot(tick).revealed);
        if restored_revealed == 5 {
            break;
        }
    }
    assert_eq!(
        restored_revealed, 5,
        "checkpoint resumes both callback-selected names"
    );
    Ok(())
}

#[test]
fn seeded_message_speed_three_consumes_glyph_without_drawing() -> io::Result<()> {
    use crate::{
        game_state::ConfigState,
        message::{AttachMode, SpeakerEntry, TalkRmfRequest},
    };
    let mut world = seeded_world()?;
    let mut config = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .config
        .bytes()
        .to_vec();
    config[0] = (config[0] & !0x30) | 0x30;
    world.session_seed.as_mut().unwrap().state.config = ConfigState::from_bytes(&config)?;
    let request = TalkRmfRequest {
        attach_mode: AttachMode::ScriptMessages,
        character: SpeakerEntry {
            character: 1,
            variant: 0,
        },
        explicit_character: false,
        speaker_default: SpeakerEntry {
            character: 1,
            variant: 0,
        },
        packet: 0,
        raise_obi: false,
        argument5: false,
    };
    let bytes: std::sync::Arc<[u8]> = vec![
        1, 0, 0, 0, 0, 0, 0, 0, // one glyph, no speakers
        0x0f, 0x25, 0, 0, 1, 0, // sentence
        0x60, 0, // glyph
        0x0f, 0x20, 1, 0, 0, 0, // wait
        0, 0,
    ]
    .into();
    assert!(world.talk.start(&request, bytes, 0, 1)?);
    let mut assets = Assets;
    let mut random = crate::rng::EngineRandom::from_seed(17);
    for _ in 0..4 {
        world.run_message(&mut assets, 1.0, &mut random)?;
    }
    assert_eq!(world.talk.runtime.config.message_speed, 3);
    assert_eq!(
        world.talk.snapshot.revealed, 0,
        "native speed 3 consumes the glyph callback without drawing it"
    );
    Ok(())
}
