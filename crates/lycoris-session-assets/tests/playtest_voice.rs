//! Actual recorded-map RMF owners through production Talk/VoiceChannel.
//! These are explicit packet fixtures, not an event launch or a reconstruction
//! of the missing historical caller. Audio tests own driver/dual PCM coverage;
//! app tests own production LycoState cold replay.
use lycoris_audio::{
    playback_service::{AudioRequestKind as PhysicalRequest, session_request},
    se_schedule::AudioRequest as SeRequest,
};
use lycoris_core::{GameBuild, sha256::Sha256};
use lycoris_engine::{
    commands::DecodedCommand,
    message::{AttachMode, MessagePacket, MessageSnapshot, PageStyle, TalkRmfRequest},
    rng::EngineRandom,
    world::{
        EventAssets, PlaybackPolicy,
        audio::{
            AudioNote, AudioRequestKind, AudioRequestRecord, AudioState, Decoded, ScriptIdentity,
            VoiceChannel, VoiceChannelState, decode,
        },
        talk::TalkState,
    },
};
use lycoris_formats::evd::Script;
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf};

const GENERATION: u64 = 1;
const RUN_LIMIT: usize = 4_096;

#[derive(Clone, Copy)]
struct Owner {
    map: u32,
    file: u32,
    script: u32,
    base_offset: usize,
    base: u32,
    packet: u16,
    // Packet-relative actual 0F28/1F records: offset and page-voice number.
    voices: &'static [(usize, u16)],
    evd_hash: &'static str,
    rmf_hash: &'static str,
}

const OWNERS: [Owner; 4] = [
    Owner {
        map: 135,
        file: 500,
        script: 3,
        base_offset: 0x3fd8,
        base: 10204,
        packet: 16,
        voices: &[(70, 2), (226, 3)],
        evd_hash: "9bc7db1209834d72f13d955e67b99b56f1337c19d933a8078b055f06ae532012",
        rmf_hash: "a9c8d9114bd7edeefc9b2898ed3241186d31e86ebb7f04631d1785ff749d87e0",
    },
    Owner {
        map: 165,
        file: 500,
        script: 4,
        base_offset: 0x3e0,
        base: 10301,
        packet: 2,
        voices: &[(62, 1)],
        evd_hash: "afddff398c0423bf6f88263beae2bb1c06765d3870d33b9f70c9ce8690ad2d9d",
        rmf_hash: "fcec8bd7e62e14f1ac2792bc7e7399b21a94b4c20b3279717607e4fb3a079567",
    },
    Owner {
        map: 163,
        file: 500,
        script: 5,
        base_offset: 0x5b4,
        base: 10302,
        packet: 1,
        voices: &[(58, 2)],
        evd_hash: "37a3812ce0ad6ebbe16046b11fe7879dee49c8becb230c67b77b0ab72c98468f",
        rmf_hash: "82e2dc5bc14381edf977e6f6ea053c12c49bde09518da4cd66e42f37c16b5f36",
    },
    Owner {
        map: 393,
        file: 660,
        script: 2,
        base_offset: 0x1364,
        base: 260201,
        packet: 1,
        voices: &[(54, 1)],
        evd_hash: "eece9fd7e4f0b1a21af04e350d58fd533e79093d39c6e58b63d9e81b16a15878",
        rmf_hash: "599557b6f4f3a2463f540b05b299411cff0362a77d4ec1cd1df3401df3c01cea",
    },
];

fn usa_path() -> io::Result<PathBuf> {
    std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .map(PathBuf::from)
        .ok_or_else(|| {
            io::Error::other(
                "original USA source required: set LYCORIS_USA_ISO or LYCORIS_GAME_PATH",
            )
        })
}

fn voice_stop(kind: &AudioRequestKind) -> bool {
    matches!(
        kind,
        AudioRequestKind::SeStop {
            key: 0x2000_0000,
            mask: 0x7000_0000,
            fade: 6
        }
    )
}

fn voice_aliases(records: &[AudioRequestRecord]) -> Vec<u32> {
    records
        .iter()
        .filter_map(|record| match record.kind {
            AudioRequestKind::Voice { alias, .. } => Some(alias),
            _ => None,
        })
        .collect()
}

fn assert_adapter(record: &AudioRequestRecord) {
    match &record.kind {
        AudioRequestKind::Voice {
            base_word,
            page_voice,
            alias,
            key,
            params,
        } => {
            let Some(PhysicalRequest::Voice(physical)) = session_request(&record.kind) else {
                panic!("native Voice must reach the shared audio adapter");
            };
            assert_eq!(
                (
                    physical.base,
                    physical.page_voice,
                    physical.alias,
                    physical.key
                ),
                (*base_word, *page_voice, *alias, *key)
            );
            assert_eq!(
                (
                    physical.params.p5,
                    physical.params.p6,
                    physical.params.p7,
                    physical.params.p8
                ),
                (params.p5, params.p6, params.p7, params.p8)
            );
        }
        AudioRequestKind::SeStop { key, mask, fade } => {
            assert_eq!(
                session_request(&record.kind),
                Some(PhysicalRequest::Se(SeRequest::StopSe {
                    key: *key,
                    mask: *mask,
                    fade: *fade,
                }))
            );
        }
        _ => {}
    }
}

#[derive(Clone)]
struct Dialogue {
    talk: TalkState,
    audio: AudioState,
    random: EngineRandom,
    tick: u64,
    history: Vec<AudioRequestRecord>,
}

struct Boundary {
    tick: u64,
    before: VoiceChannelState,
    requests: Vec<AudioRequestRecord>,
    message: MessageSnapshot,
    audio: AudioState,
    random: EngineRandom,
}

impl Dialogue {
    fn prepare(assets: &mut SourceAssets, owner: Owner) -> io::Result<Self> {
        // SourceAssets::payload reads the same event EVD without admitting the
        // entire event's unrelated character/field launch dependencies.
        let evd = assets
            .payload(false, owner.file, owner.script)?
            .ok_or_else(|| io::Error::other("authored event EVD missing"))?;
        assert_eq!(Sha256::digest_hex(&evd), owner.evd_hash);
        let script = Script::parse_slice(&evd, evd.len(), 65_536)?;
        let base =
            DecodedCommand::from_instruction(&script.script.instruction(owner.base_offset)?)?;
        assert_eq!(
            (base.opcode, base.argument & 0x1f, base.operands.as_slice()),
            (0x74, 31, &[owner.base][..])
        );
        let Decoded::Requests(base_requests) = decode(
            &base,
            ScriptIdentity {
                mode: 1,
                script: owner.script,
            },
        ) else {
            panic!("authored Command74 voice base did not decode");
        };
        assert_eq!(
            base_requests,
            [AudioRequestKind::VoiceBase {
                word: owner.base,
                base: owner.base * 1000,
            }]
        );
        let mut audio = AudioState::default();
        assert!(audio.apply(&base_requests[0]));

        let asset = assets
            .message_asset(
                AttachMode::ScriptMessages,
                owner.file as i32,
                owner.script,
                Some(owner.map),
                (0, 0),
                owner.packet,
            )?
            .ok_or_else(|| io::Error::other("authored RMF packet missing"))?;
        let resource = asset
            .resource_bytes
            .as_ref()
            .ok_or_else(|| io::Error::other("packet lost its complete source RMF owner"))?;
        assert_eq!(Sha256::digest_hex(resource), owner.rmf_hash);
        let packet = MessagePacket::parse(
            usize::from(owner.packet),
            &asset.packet,
            PageStyle::default(),
            16_384,
        )?;
        let records: Vec<_> = packet
            .tokens
            .iter()
            .filter(|token| token.dispatch() == Some(0x28) && token.byte(2) == Some(0x1f))
            .map(|token| (token.offset, token.half(4).unwrap()))
            .collect();
        assert_eq!(records, owner.voices);
        assert_eq!(packet.pages.len(), owner.voices.len());
        let character = packet.speakers.first().copied().unwrap_or_default();
        for &(_, page) in owner.voices {
            let length = assets
                .voice_length(owner.base * 1000 + u32::from(page))?
                .ok_or_else(|| io::Error::other("actual USA kind3 voice length missing"))?;
            assert!(length.ticks() > 0);
        }
        let mut talk = TalkState::default();
        assert!(
            talk.attach_font(assets).is_none(),
            "actual source font must be available"
        );
        talk.runtime.config.build = GameBuild::Usa;
        let request = TalkRmfRequest {
            attach_mode: AttachMode::ScriptMessages,
            character,
            explicit_character: false,
            packet: owner.packet,
            raise_obi: false,
            argument5: true,
        };
        assert!(talk.start_asset(&request, asset, 0, 1)?);
        Ok(Self {
            talk,
            audio,
            random: EngineRandom::from_seed(0x1206_2026),
            tick: 0,
            history: Vec::new(),
        })
    }

    fn step(&mut self, assets: &mut SourceAssets, confirm: bool) -> io::Result<Boundary> {
        self.audio.advance_voice();
        let before = self.audio.voice;
        let mut requests = Vec::new();
        let mut notes: Vec<AudioNote> = Vec::new();
        let mut voice = VoiceChannel {
            tick: self.tick,
            generation: GENERATION,
            voice_timing: true,
            dual_voice_wait: false,
            voice_slot_release: PlaybackPolicy::default().voice_slot_release_runs,
            state: &mut self.audio,
            assets,
            requests: &mut requests,
            notes: &mut notes,
        };
        self.talk
            .step_with_random(1.0, self.tick, false, confirm, &mut voice, &mut self.random)?;
        assert!(
            notes.is_empty(),
            "qualified primary voice must not need a fallback: {notes:?}"
        );
        for (order, record) in requests.iter().enumerate() {
            assert_eq!(
                (record.tick, record.generation, record.order),
                (self.tick, GENERATION, order)
            );
            assert_adapter(record);
        }
        self.history.extend(requests.iter().cloned());
        let boundary = Boundary {
            tick: self.tick,
            before,
            requests,
            message: self.talk.snapshot.clone(),
            audio: self.audio.clone(),
            random: self.random.clone(),
        };
        self.tick += 1;
        Ok(boundary)
    }

    fn finish(&mut self, assets: &mut SourceAssets) -> io::Result<()> {
        for _ in 0..RUN_LIMIT {
            if !self.talk.runtime.window_open() {
                return Ok(());
            }
            self.step(assets, false)?;
        }
        Err(io::Error::other(
            "actual RMF packet did not finish within the bounded fixture",
        ))
    }
}

fn assert_native_history(dialogue: &Dialogue, owner: Owner) {
    let expected: Vec<_> = owner
        .voices
        .iter()
        .map(|&(_, page)| owner.base * 1000 + u32::from(page))
        .collect();
    assert_eq!(voice_aliases(&dialogue.history), expected);
    let mut ordinal = 0u32;
    for (index, record) in dialogue.history.iter().enumerate() {
        if let AudioRequestKind::Voice {
            base_word,
            page_voice,
            alias,
            key,
            params,
        } = record.kind
        {
            ordinal += 1;
            assert_eq!(
                (base_word, alias, key),
                (
                    owner.base,
                    owner.base * 1000 + page_voice,
                    0x2000_0000 | ordinal
                )
            );
            assert_eq!(
                (params.p5, params.p6, params.p7, params.p8),
                (0, 0x70, 0x40, 0)
            );
            assert!(
                index > 0 && voice_stop(&dialogue.history[index - 1].kind),
                "each authored sentence must publish its native stop before the successor Play"
            );
        }
    }
    assert_eq!(
        dialogue
            .history
            .iter()
            .filter(|record| voice_stop(&record.kind))
            .count(),
        owner.voices.len() + 1,
        "one unconditional stop per sentence, plus the actual RmfExit"
    );
    assert!(voice_stop(&dialogue.history.last().unwrap().kind));
    assert!(!dialogue.talk.runtime.window_open());
    assert_eq!(dialogue.audio.voice.alias, None);
}

#[test]
#[ignore = "requires original USA source; explicit MA07 authored RMF acceptance"]
fn usa_recorded_map_rmf_owners_publish_native_voice_keys_params_and_stops() -> io::Result<()> {
    let (mut assets, build, _) = SourceAssets::open(&usa_path()?)?;
    assert_eq!(build, GameBuild::Usa);
    for owner in OWNERS {
        let mut dialogue = Dialogue::prepare(&mut assets, owner)?;
        dialogue.finish(&mut assets)?;
        assert_native_history(&dialogue, owner);
        println!(
            "MA07 source map{} event{}/{} packet{}: {} voices, {} Stops, {} Runs; RMF {}",
            owner.map,
            owner.file,
            owner.script,
            owner.packet,
            owner.voices.len(),
            owner.voices.len() + 1,
            dialogue.tick,
            owner.rmf_hash
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA source; explicit MA07 authored replacement acceptance"]
fn usa_packet500_3_16_midbody_confirm_stops_before_successor_and_restores_requests()
-> io::Result<()> {
    let (mut assets, build, _) = SourceAssets::open(&usa_path()?)?;
    assert_eq!(build, GameBuild::Usa);
    let owner = OWNERS[0];
    let mut dialogue = Dialogue::prepare(&mut assets, owner)?;
    for _ in 0..RUN_LIMIT {
        if dialogue.talk.runtime.waiting() && dialogue.audio.voice.audible() {
            break;
        }
        dialogue.step(&mut assets, false)?;
    }
    assert_eq!(voice_aliases(&dialogue.history), [10204002]);
    assert!(dialogue.talk.runtime.waiting() && dialogue.audio.voice.audible());
    let mut restored = dialogue.clone();
    let mut cut_during_body = false;
    for index in 0..64 {
        // This is a real session confirm at the packet's flags3 wait. No
        // voice timer, packet, stream cursor or story flag is changed.
        let confirm = index == 0;
        let expected = dialogue.step(&mut assets, confirm)?;
        let replayed = restored.step(&mut assets, confirm)?;
        assert_eq!(expected.tick, replayed.tick);
        assert_eq!(expected.requests, replayed.requests);
        assert_eq!(expected.message, replayed.message);
        assert_eq!(expected.audio, replayed.audio);
        assert_eq!(expected.random, replayed.random);
        cut_during_body |= expected.before.alias == Some(10204002)
            && expected.before.audible()
            && expected
                .requests
                .iter()
                .any(|record| voice_stop(&record.kind));
    }
    assert!(
        cut_during_body,
        "actual packet16 sentence transition must stop the still-audible first body"
    );
    assert_eq!(voice_aliases(&dialogue.history), [10204002, 10204003]);
    dialogue.finish(&mut assets)?;
    assert_native_history(&dialogue, owner);
    Ok(())
}

#[test]
#[ignore = "requires original USA source; explicit MA07 authored dismissal acceptance"]
fn usa_single_page_midbody_confirm_reaches_rmf_exit_without_successor() -> io::Result<()> {
    let (mut assets, build, _) = SourceAssets::open(&usa_path()?)?;
    assert_eq!(build, GameBuild::Usa);
    let owner = Owner {
        packet: 3,
        voices: &[(62, 2)],
        ..OWNERS[1]
    };
    let mut dialogue = Dialogue::prepare(&mut assets, owner)?;
    for _ in 0..RUN_LIMIT {
        if dialogue.talk.runtime.waiting() && dialogue.audio.voice.audible() {
            break;
        }
        dialogue.step(&mut assets, false)?;
    }
    assert_eq!(voice_aliases(&dialogue.history), [10301002]);
    assert!(dialogue.talk.runtime.waiting() && dialogue.audio.voice.audible());
    let mut stopped_during_body = false;
    for index in 0..32 {
        let boundary = dialogue.step(&mut assets, index == 0)?;
        stopped_during_body |= boundary.before.alias == Some(10301002)
            && boundary.before.audible()
            && boundary
                .requests
                .iter()
                .any(|record| voice_stop(&record.kind));
        if !dialogue.talk.runtime.window_open() {
            break;
        }
    }
    assert!(
        stopped_during_body,
        "RmfExit must publish the native fade while the source body is still audible"
    );
    assert_native_history(&dialogue, owner);
    Ok(())
}
