use super::*;
#[test]
#[ignore = "requires source ISO through LYCORIS_GAME_PATH"]
fn source_negative_bank_file_se_produces_pcm() -> io::Result<()> {
    use lycoris_audio::{
        bank::SeBankSet,
        mixer::Mixer,
        sequencer::{PlaySe, SeParams, Synth, VOICE_COUNT},
    };
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let index = SoundIndex::load(source.as_ref(), SOUND_INDEX_LIMIT)?;
    let mut banks = SeBankSet::new();
    for (bank, kind) in [(-2, 1), (-3, 2)] {
        let mut selected = 0;
        // Exact supplied replay utterances and Thanos32 authored member4.
        let aliases = if bank == -3 {
            vec![
                60053, 40053, 30058, 50076, 50028, 10032, 20032, 30032, 40032, 330032,
            ]
        } else {
            vec![20027, 30027]
        };
        let expected = aliases.len();
        for alias in aliases {
            if alias == 0 {
                continue;
            }
            let demand = AssetDemand {
                tick: 4,
                key: AssetKey::FileSe { bank, alias },
                alias,
                hold_ticks: 0,
                fresh: true,
                bank: None,
            };
            let Ok(AssetEvent::FileSe { container, .. }) =
                load_one(Some(source.as_ref()), Some(&index), None, &demand)
            else {
                panic!("authored NPC sound kind{kind} alias{alias} missing");
            };
            banks.insert_file(
                bank,
                alias,
                SeBank::load(bank, format!("kind{kind}/{alias}"), container)?,
            );
            let mut synth = Synth::new();
            let play = PlaySe {
                bank,
                id: alias,
                packed: 0x90000000 | alias,
                positional: false,
                spatial: None,
                params: SeParams {
                    p5: 0,
                    p6: 0x70,
                    p7: 0x40,
                    p8: 0,
                },
            };
            assert!(synth.play_se(&banks, &play)?.is_some());
            let mut mixer = Mixer::new(VOICE_COUNT, 800);
            let mut pcm = vec![0i16; 1600];
            let mut energy = 0u64;
            for _ in 0..120 {
                synth.begin_frame();
                let events = synth.frame(&banks).to_vec();
                mixer.apply(&events);
                mixer.render(&banks, &mut synth, &mut pcm);
                energy += pcm
                    .iter()
                    .map(|v| i64::from(*v).unsigned_abs())
                    .sum::<u64>();
            }
            assert!(energy > 0, "kind{kind} alias{alias} produced silence");
            eprintln!("FILE_SE kind={kind} alias={alias} energy={energy}");
            selected += 1;
            if selected == expected {
                break;
            }
        }
        assert_eq!(selected, expected, "required source sounds decoded");
    }
    Ok(())
}
