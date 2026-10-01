use super::*;

#[test]
fn primary_speech_routes_both_releases_and_preserves_active_effects_and_music() -> io::Result<()> {
    let (Some(usa), Some(japan)) = (
        std::env::var_os("LYCORIS_USA_ISO"),
        std::env::var_os("LYCORIS_JAPAN_ISO"),
    ) else {
        eprintln!("skipped: set LYCORIS_USA_ISO and LYCORIS_JAPAN_ISO for both-source routing");
        return Ok(());
    };
    let usa = PathBuf::from(usa);
    let japan = PathBuf::from(japan);
    for (active_path, alternate_path) in [(&usa, &japan), (&japan, &usa)] {
        let active = open_source(active_path, DEFAULT_READ_LIMIT)?;
        let alternate = open_source(alternate_path, DEFAULT_READ_LIMIT)?;
        let active_index = SoundIndex::load(active.as_ref(), SOUND_INDEX_LIMIT)?;
        let alternate_index = SoundIndex::load(alternate.as_ref(), SOUND_INDEX_LIMIT)?;
        let primary = Some((Some(alternate.as_ref()), Some(&alternate_index)));
        let mut demand = AssetDemand {
            tick: 4,
            key: AssetKey::Voice(0),
            alias: 0,
            hold_ticks: 1,
            fresh: true,
            bank: None,
        };
        for kind in SOUND_KINDS.iter().filter(|kind| kind.kind <= 4) {
            let table = active_index.table(kind)?;
            let mut example = None;
            for slot in 0..table.len().saturating_sub(1) {
                let alias = table.alias(slot)?;
                let left = read_sound_entry(active.as_ref(), &active_index, kind.kind, alias)?;
                let right =
                    read_sound_entry(alternate.as_ref(), &alternate_index, kind.kind, alias)?;
                if let (Some(left), Some(right)) = (left, right)
                    && left != right
                {
                    example = Some((alias, right));
                    break;
                }
            }
            let (alias, expected) =
                example.ok_or_else(|| io::Error::other("required localized example missing"))?;
            demand.alias = alias;
            demand.bank = None;
            demand.key = match kind.kind {
                3 => AssetKey::Voice(alias),
                1 => AssetKey::FileSe { bank: -2, alias },
                2 => AssetKey::FileSe { bank: -3, alias },
                0 | 4 => {
                    let slot = if kind.kind == 4 { 7 } else { 1 };
                    demand.bank = Some(lycoris_audio::playback_service::BankLoad {
                        stamp: lycoris_audio::playback_service::BankStamp {
                            tick: 4,
                            generation: 1,
                            revision: 0,
                            slot,
                        },
                        source: BankSource::Battle {
                            kind: kind.kind,
                            alias,
                        },
                    });
                    AssetKey::Bank(slot)
                }
                _ => unreachable!(),
            };
            let event = load_one_with_primary(
                Some(active.as_ref()),
                Some(&active_index),
                None,
                &demand,
                primary,
            )
            .map_err(io::Error::other)?;
            match event {
                AssetEvent::Voice { container, .. } | AssetEvent::FileSe { container, .. } => {
                    assert_eq!(container, expected, "primary family{}", kind.kind)
                }
                AssetEvent::BankReady {
                    bank: Some(bank),
                    reason: None,
                    ..
                } => assert_eq!(bank.bytes(), expected, "primary battle family{}", kind.kind),
                _ => return Err(io::Error::other("localized asset delivery missing")),
            }
            assert!(
                load_one_with_primary(
                    Some(active.as_ref()),
                    Some(&active_index),
                    None,
                    &demand,
                    Some((None, None))
                )
                .is_err(),
                "an unavailable selected source cannot silently fall back per cue"
            );
        }
        for (slot, source) in [
            (0, BankSource::Keep),
            (8, BankSource::Map(459)),
            (9, BankSource::Event(515060)),
        ] {
            demand.key = AssetKey::Bank(slot);
            demand.bank = Some(lycoris_audio::playback_service::BankLoad {
                stamp: lycoris_audio::playback_service::BankStamp {
                    tick: 4,
                    generation: 1,
                    revision: 0,
                    slot,
                },
                source,
            });
            let original = load_one(Some(active.as_ref()), Some(&active_index), None, &demand)
                .map_err(io::Error::other)?;
            let routed = load_one_with_primary(
                Some(active.as_ref()),
                Some(&active_index),
                None,
                &demand,
                primary,
            )
            .map_err(io::Error::other)?;
            let (
                AssetEvent::BankReady {
                    bank: Some(original),
                    ..
                },
                AssetEvent::BankReady {
                    bank: Some(routed), ..
                },
            ) = (original, routed)
            else {
                return Err(io::Error::other("resident bank delivery missing"));
            };
            assert_eq!(
                &routed.bytes()[..original.bytes().len()],
                original.bytes(),
                "all active sequences and original effect samples stay intact"
            );
            if matches!(source, BankSource::Event(_)) {
                let other = SeBank::load(
                    slot,
                    "alternate",
                    read_sound_entry(alternate.as_ref(), &alternate_index, 5, 515060)?.unwrap(),
                )?;
                for program in original.programs() {
                    let routed_program = routed.program(program.program).unwrap();
                    let expected =
                        if crate::audio_language::EVENT_VOCAL_PROGRAMS.contains(&program.program) {
                            &other
                        } else {
                            &original
                        };
                    let expected_program = expected.program(program.program).unwrap();
                    for (selected, expected_zone) in
                        routed_program.zones.iter().zip(&expected_program.zones)
                    {
                        assert_eq!(
                            routed.zone_body(selected),
                            expected.zone_body(expected_zone),
                            "event program{} selects the classified source",
                            program.program
                        );
                    }
                }
            } else {
                assert_eq!(routed.bytes(), original.bytes());
            }
        }
        let tables = lycoris_audio::sac_tables::resolve(None, Some(active_path))?.tables;
        demand.key = AssetKey::Bgm(133);
        demand.alias = 133;
        demand.bank = None;
        let AssetEvent::Bgm { prepared, .. } = load_one_with_primary(
            Some(active.as_ref()),
            Some(&active_index),
            Some(&tables),
            &demand,
            primary,
        )
        .map_err(io::Error::other)?
        else {
            return Err(io::Error::other("active music delivery missing"));
        };
        let expected = prepare_music(active.as_ref(), 133, &tables)?.unwrap();
        assert_eq!(
            prepared.input(),
            expected.input(),
            "regional theme music remains active"
        );
    }
    Ok(())
}

#[test]
fn retail_keep_and_map_residency_reads_the_proven_sources() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH")
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .map(PathBuf::from)
    else {
        eprintln!("skipped: set LYCORIS_GAME_PATH or LYCORIS_USA_ISO for audio sources");
        return Ok(());
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    for (slot, origin, expected) in [
        (0, BankSource::Keep, Some("keep")),
        (8, BankSource::Map(303), Some("map:303")),
        (8, BankSource::Map(1_000), None),
    ] {
        let stamp = lycoris_audio::playback_service::BankStamp {
            tick: 4,
            generation: 1,
            revision: 0,
            slot,
        };
        let demand = AssetDemand {
            tick: 4,
            key: AssetKey::Bank(slot),
            alias: 0,
            hold_ticks: 0,
            fresh: true,
            bank: Some(lycoris_audio::playback_service::BankLoad {
                stamp,
                source: origin,
            }),
        };
        // No SoundIndex: KEEPSE and map archives must not use event aliases.
        let result =
            load_one(Some(source.as_ref()), None, None, &demand).map_err(io::Error::other)?;
        let AssetEvent::BankReady {
            stamp: delivered,
            bank,
            reason,
        } = result
        else {
            return Err(io::Error::other("typed bank delivery expected"));
        };
        assert_eq!(delivered, stamp);
        assert_eq!(bank.as_ref().map(SeBank::label), expected);
        assert!(reason.is_none());
    }
    Ok(())
}
use lycoris_audio::playback_service::{AssetInbox, asset_channel};

/// Spawn a loader over a path that holds no game, which is enough to
/// exercise the record-and-refuse half without reading the disc.
fn loader(delivery: AssetDelivery) -> Option<AssetLoader> {
    AssetLoader::spawn_with_second_voice_source(
        PathBuf::from("this-path-holds-no-game"),
        None,
        None,
        delivery,
    )
    .ok()
}

fn wait_until(deadline: Duration, mut ready: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + deadline;
    while Instant::now() < until {
        if ready() {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    ready()
}

#[test]
fn a_demand_the_loader_cannot_answer_is_refused_by_name_not_dropped() {
    let (delivery, inbox): (AssetDelivery, AssetInbox) = asset_channel();
    let Some(mut loader) = loader(delivery) else {
        panic!("the loader thread starts");
    };
    let sender = loader.demand_sender();
    assert!(
        sender
            .send(AssetDemand {
                tick: 4,
                key: AssetKey::Bgm(25),
                alias: 25,
                hold_ticks: 0,
                fresh: true,
                bank: None,
            })
            .is_ok()
    );
    let ready = wait_until(Duration::from_secs(10), || {
        !loader.report().facts.notes.is_empty()
    });
    assert!(ready, "a demand the loader cannot answer is named");
    let report = loader.finish();
    assert_eq!(report.outcome.music, vec![25]);
    assert_eq!(report.outcome.ticks, 0, "no probe ran");
    assert!(report.outcome.seconds >= 0.0);
    drop(inbox);
}

#[test]
fn a_voice_page_is_recorded_once_per_page_and_read_once() {
    let (delivery, inbox): (AssetDelivery, AssetInbox) = asset_channel();
    let Some(mut loader) = loader(delivery) else {
        panic!("the loader thread starts");
    };
    let sender = loader.demand_sender();
    for (tick, fresh) in [(79u64, true), (400, false)] {
        assert!(
            sender
                .send(AssetDemand {
                    tick,
                    key: AssetKey::Voice(340_201_001),
                    alias: 340_201_001,
                    hold_ticks: 21,
                    fresh,
                    bank: None,
                })
                .is_ok()
        );
    }
    let ready = wait_until(Duration::from_secs(10), || {
        loader.report().outcome.voices.len() >= 2
    });
    assert!(ready, "both pages were recorded");
    let report = loader.finish();
    assert_eq!(
        report.outcome.voices.len(),
        2,
        "a page spoken twice is two voiced pages in the report"
    );
    assert_eq!(
        report.outcome.voice_aliases,
        vec![340_201_001],
        "and one alias, read once"
    );
    assert_eq!(report.outcome.voices[0].hold_ticks, 21);
    assert_eq!(report.outcome.voices[0].tick, 79);
    drop(inbox);
}
