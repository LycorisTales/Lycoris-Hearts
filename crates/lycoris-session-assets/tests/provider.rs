//! The one provider is **total**: every `EventAssets` hook has an
//! implementation here, and none of them panics or invents an answer when the
//! source holds nothing.
//!
//! This is the regression guard for the drift this crate exists to end. The
//! application's own provider left ten hooks at their trait defaults —
//! `look_facts`, `has_landscape`, `ground_height`, `ground_cross_line`,
//! `dynamics_rig`, `particle_pack`, `ez_motion` and the index-only
//! `clip_facts` among them — so the same event published a different digest in
//! each binary. A hook that silently falls back to the trait default is
//! indistinguishable, from the session's side, from a hook that answers
//! nothing; the counters below are what tells the two apart, so they are
//! asserted rather than assumed.
use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::{
    actors::ActorId,
    animation_driver::{ActorPose, ClipAddress, PoseRequest},
    message::AttachMode,
    world::EventAssets,
};
use lycoris_formats::source::AssetSource;
use lycoris_session_assets::SourceAssets;
use std::io;

fn assert_no_lookups_or_cached_answers(mut counts: lycoris_session_assets::AssetCounts) {
    // The fixed inline motion cache exists even before any lookup. Its storage
    // is reported separately from occupancy and accumulated work counters.
    assert!(counts.field_motion_fixed_bytes > 0);
    counts.field_motion_fixed_bytes = 0;
    assert_eq!(counts, Default::default());
}

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn battle_shared_pages_decode_with_native_cursor_and_fence_bindings() -> io::Result<()> {
    use lycoris_formats::paf;
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, _) = SourceAssets::open(std::path::Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    // USA battle cursor member2 selects page1 explicitly. Talk fence5/6
    // retain FenceIn's system page0. Exercise the production provider and
    // palette decoding, which a synthetic uploaded-page cache cannot check.
    for (slot, word) in [(1, 0x0051_2401), (0, 0x0021_2cff)] {
        let image = assets
            .script_texture(slot, 0)?
            .ok_or_else(|| io::Error::other(format!("shared battle page{slot} absent")))?;
        let binding = paf::TexturePage::from_word(word).binding(paf::PSMT8H);
        let rgba = image.rgba(&binding, 32 * 1024 * 1024, 1024 * 1024, 32 * 1024 * 1024)?;
        assert!(rgba.dimensions.iter().all(|&dimension| dimension > 0));
        assert_eq!(
            rgba.pixels.len(),
            (rgba.dimensions[0] * rgba.dimensions[1]) as usize
        );
        assert!(rgba.pixels.iter().any(|pixel| pixel[3] != 0));
        assert_eq!(rgba.alpha, lycoris_formats::fis::AlphaScale::GsStored);
    }
    Ok(())
}

/// A literal two-key vector controller, wrapped in the real FAS/HFAS chain.
fn cached_clip_fixture(version: u32) -> Vec<u8> {
    let mut track = vec![0u8; 0x20];
    track[..4].copy_from_slice(b"root");
    track[0x14..0x16].copy_from_slice(&1i16.to_le_bytes());
    let mut channel = vec![0u8; 0x10];
    channel[4..6].copy_from_slice(&1i16.to_le_bytes());
    channel[6..8].copy_from_slice(&2i16.to_le_bytes());
    channel[8..12].copy_from_slice(&48u32.to_le_bytes());
    for value in [0.0f32, 0.0, 0.0, 0.0, 20.0, 40.0, 60.0, 10.0] {
        channel.extend_from_slice(&value.to_le_bytes());
    }
    track.extend(channel);
    let mut header = vec![0u8; 0x20];
    header[..4].copy_from_slice(&1u32.to_le_bytes());
    header[4..8].copy_from_slice(&1u32.to_le_bytes());
    header[8..12].copy_from_slice(&version.to_le_bytes());
    header[12..16].copy_from_slice(&10.0f32.to_le_bytes());
    header.extend_from_slice(&16u32.to_le_bytes());
    let mut bytes = Vec::new();
    let first_length = track.len() as u32 + 16;
    for (magic, payload, previous, next) in [
        (*b"FAS\0", track, 0, first_length),
        (*b"HFAS", header, first_length, 0),
    ] {
        bytes.extend_from_slice(&magic);
        for word in [payload.len() as u32, previous, next] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend(payload);
    }
    bytes
}

fn clip_kods(words: &[u32]) -> Vec<u8> {
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&(words.len() as u32).to_le_bytes());
    for word in words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes
}

struct ClipSource {
    index: Vec<u8>,
    entity: Vec<u8>,
    reads: std::rc::Rc<std::cell::Cell<u32>>,
    _owner: std::rc::Rc<()>,
}

impl AssetSource for ClipSource {
    fn indices(&self) -> Vec<DiskIndex> {
        vec![DiskIndex(5), DiskIndex(1207)]
    }
    fn size(&self, disk: DiskIndex) -> io::Result<u64> {
        Ok(match disk.0 {
            5 => self.index.len() as u64,
            1207 => self.entity.len() as u64,
            _ => return Err(io::ErrorKind::NotFound.into()),
        })
    }
    fn read_range(&self, disk: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let bytes = match disk.0 {
            5 => &self.index,
            1207 => {
                self.reads.set(self.reads.get() + 1);
                &self.entity
            }
            _ => return Err(io::ErrorKind::NotFound.into()),
        };
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let end = start
            .checked_add(usize::try_from(length).map_err(io::Error::other)?)
            .ok_or_else(|| io::Error::other("fixture range overflow"))?;
        bytes
            .get(start..end)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::Error::other("fixture short read"))
    }
}

type ClipProviderFixture = (
    SourceAssets,
    std::rc::Rc<std::cell::Cell<u32>>,
    std::rc::Weak<()>,
);

fn clip_provider(budget: usize, version: u32) -> io::Result<ClipProviderFixture> {
    let clip = cached_clip_fixture(version);
    clip_provider_bytes(budget, clip)
}

fn clip_provider_bytes(budget: usize, clip: Vec<u8>) -> io::Result<ClipProviderFixture> {
    let mut entity = clip_kods(&[0, u32::MAX, clip.len() as u32]);
    entity.extend_from_slice(&clip);
    entity.extend_from_slice(&clip);
    let mut pointers = [u32::MAX; 20];
    pointers[10] = 0;
    pointers[12] = 48;
    let mut group = clip_kods(&pointers);
    let mut region_offsets = [entity.len() as u32; 10];
    region_offsets[0] = 0;
    region_offsets[1] = 0;
    group.extend(clip_kods(&region_offsets));
    group.extend(clip_kods(&[0, entity.len() as u32]));
    let mut index = clip_kods(&[u32::MAX, u32::MAX, 0]);
    index.extend_from_slice(b"SLZ\0");
    for word in [group.len() as u32, group.len() as u32, 0] {
        index.extend_from_slice(&word.to_le_bytes());
    }
    index.extend(group);
    let reads = std::rc::Rc::new(std::cell::Cell::new(0));
    let owner = std::rc::Rc::new(());
    let weak = std::rc::Rc::downgrade(&owner);
    let assets = SourceAssets::new_with_parsed_clip_budget(
        Box::new(ClipSource {
            index,
            entity,
            reads: std::rc::Rc::clone(&reads),
            _owner: owner,
        }),
        GameBuild::Unknown,
        budget,
    )?;
    Ok((assets, reads, weak))
}

fn cached_clip_address(index: u32) -> ClipAddress {
    ClipAddress {
        disk: DiskIndex(1207),
        set: 1 << 10,
        index,
        slot: 0,
    }
}

fn named_proxy_fixture(root_name: &[u8], root_rotation: bool) -> Vec<u8> {
    let channel = |slot: u8, axis: u8, rotation: bool, end: f32| {
        let mut bytes = vec![0u8; 16];
        bytes[2] = axis;
        bytes[3] = slot;
        bytes[4..6].copy_from_slice(&(if rotation { 4i16 } else { 1i16 }).to_le_bytes());
        bytes[6..8].copy_from_slice(&2i16.to_le_bytes());
        for (frame, z) in [(0.0f32, 0.0f32), (10.0f32, end)] {
            if rotation {
                // Quaternion keys store time first and the value quad at +0x10.
                for value in [frame, 0.0, 0.0, 0.0, 0.0, 0.0, z, 1.0] {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            } else {
                for value in [0.0f32, 0.0, z, frame] {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
        }
        let size = bytes.len() as u32;
        bytes[8..12].copy_from_slice(&size.to_le_bytes());
        bytes
    };
    let mut root_channels = vec![
        channel(2, 0, false, 100.0),
        channel(0, 1, false, 50.0),
        channel(0, 0, false, 20.0),
    ];
    if root_rotation {
        root_channels.push(channel(1, 0, true, 0.0));
    }
    let tracks = [
        (b"ConstantDummy".as_slice(), vec![channel(0, 0, false, 0.0)]),
        (root_name, root_channels),
        (b"OtherBone".as_slice(), vec![channel(1, 0, true, 0.0)]),
    ];
    let mut payload = Vec::new();
    let mut offsets = Vec::new();
    let mut channel_count = 0u32;
    for (name, channels) in tracks {
        offsets.push(payload.len() as u32 + 16);
        let mut track = vec![0u8; 32];
        track[..name.len()].copy_from_slice(name);
        track[20..22].copy_from_slice(&(channels.len() as i16).to_le_bytes());
        channel_count += channels.len() as u32;
        for channel in channels {
            track.extend(channel);
        }
        payload.extend(track);
    }
    let mut header = vec![0u8; 32];
    header[..4].copy_from_slice(&(offsets.len() as u32).to_le_bytes());
    header[4..8].copy_from_slice(&channel_count.to_le_bytes());
    header[8..12].copy_from_slice(&9u32.to_le_bytes());
    header[12..16].copy_from_slice(&10.0f32.to_le_bytes());
    for offset in offsets {
        header.extend_from_slice(&offset.to_le_bytes());
    }
    let first_length = payload.len() as u32 + 16;
    let mut bytes = Vec::new();
    for (magic, body, previous, next) in [
        (*b"FAS\0", payload, 0, first_length),
        (*b"HFAS", header, first_length, 0),
    ] {
        bytes.extend_from_slice(&magic);
        for word in [body.len() as u32, previous, next] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend(body);
    }
    bytes
}

#[test]
fn root_proxy_uses_engine_name_and_interface_instead_of_first_bone() -> io::Result<()> {
    for budget in [0, lycoris_session_assets::PARSED_CLIP_CACHE_BYTES] {
        for rotation in [false, true] {
            let (mut assets, _, _) =
                clip_provider_bytes(budget, named_proxy_fixture(b"MoveBox", rotation))?;
            let facts = assets
                .clip_facts_at(cached_clip_address(0), 1.0, false)?
                .ok_or_else(|| io::Error::other("proxy fixture has no clip"))?;
            assert_eq!(
                facts.root_track,
                Some(1),
                "constant first bone is not the proxy"
            );
            assert_eq!(facts.clip.root_position_type, Some(1));
            assert_eq!(
                facts.clip.root_velocity,
                [0.0, 0.0, 2.0],
                "slot0/axis0 selects the actual root channel"
            );
            assert_eq!(
                facts.clip.root_rotation_type,
                rotation.then_some(4),
                "another bone's rotation is irrelevant"
            );
        }
        for name in [b"movebox".as_slice(), b"MoveBoxExtra".as_slice()] {
            let (mut assets, _, _) = clip_provider_bytes(budget, named_proxy_fixture(name, true))?;
            let facts = assets
                .clip_facts_at(cached_clip_address(0), 1.0, false)?
                .ok_or_else(|| io::Error::other("nonmatching fixture has no clip"))?;
            assert_eq!(facts.root_track, None);
            assert_eq!(facts.clip.root_position_type, None);
            assert_eq!(facts.clip.root_velocity, [0.0; 3]);
            assert_eq!(facts.clip.root_rotation_type, None);
        }
    }
    Ok(())
}

#[test]
fn parsed_clip_cache_preserves_facts_poses_and_complement_against_zero_allowance() -> io::Result<()>
{
    let (mut cached, cached_reads, _) =
        clip_provider(lycoris_session_assets::PARSED_CLIP_CACHE_BYTES, 9)?;
    let (mut fallback, fallback_reads, _) = clip_provider(0, 9)?;
    let address = cached_clip_address(0);
    let mut cached_pose = ActorPose::default();
    let mut fallback_pose = ActorPose::default();
    let mut snapshot = lycoris_engine::animation_driver::PoseSnapshot::default();
    snapshot.prepare(1)?;
    for frame in [0.0, 2.5, 10.0, 15.0, -5.0, -0.5, 0.0, 2.5] {
        let facts = cached.clip_facts_at(address, frame, true)?;
        assert!(facts.is_some());
        assert_eq!(facts, fallback.clip_facts_at(address, frame, true)?);
        for include_script_only in [false, true] {
            let request = PoseRequest {
                model_selector: None,
                clip: address,
                frame,
                blend: if frame < 0.0 { 10.0 } else { 0.0 },
                snapshot: Some(&snapshot),
                include_script_only,
                second_controller: false,
                root_only_entries: None,
                link_context: None,
            };
            let outcome = cached.sample_pose(request, &mut cached_pose)?;
            assert!(outcome.is_some());
            assert_eq!(outcome, fallback.sample_pose(request, &mut fallback_pose)?);
            assert_eq!(cached_pose, fallback_pose);
        }
        snapshot.apply_pose(&cached_pose);
    }
    assert_eq!(cached_reads.get(), 1);
    assert_eq!(fallback_reads.get(), 1);
    assert_eq!(cached.counts().parsed_clips_cached, 1);
    assert!(cached.counts().parsed_clip_bytes > 0);
    assert_eq!(cached.counts().parsed_clip_fallbacks, 0);
    assert_eq!(fallback.counts().parsed_clip_bytes, 0);
    assert_eq!(fallback.counts().parsed_clip_fallbacks, 1);
    Ok(())
}

#[test]
fn parsed_clip_budget_is_aggregate_and_provider_drop_releases_ownership() -> io::Result<()> {
    let (mut measured, _, _) = clip_provider(usize::MAX, 9)?;
    assert_eq!(
        measured
            .parsed_clip_cache_stats()
            .map(|stats| stats.budget_bytes),
        Some(lycoris_session_assets::PARSED_CLIP_CACHE_BYTES as u64)
    );
    assert!(
        measured
            .clip_facts_at(cached_clip_address(0), 0.0, false)?
            .is_some()
    );
    let charge = usize::try_from(measured.counts().parsed_clip_bytes).map_err(io::Error::other)?;
    assert!(charge > 0);
    let (mut assets, reads, owner) = clip_provider(charge, 9)?;
    for index in [0, 1, 0, 1] {
        assert!(
            assets
                .clip_facts_at(cached_clip_address(index), 0.0, false)?
                .is_some()
        );
    }
    assert_eq!(assets.counts().parsed_clip_bytes, charge as u64);
    assert_eq!(assets.counts().parsed_clips_cached, 1);
    assert_eq!(assets.counts().parsed_clip_fallbacks, 1);
    assert_eq!(assets.counts().parsed_clip_allocation_refusals, 0);
    assert_eq!(
        assets.parsed_clip_cache_stats(),
        Some(lycoris_engine::world::ParsedClipCacheStats {
            retained_bytes: charge as u64,
            clips: 1,
            fallbacks: 1,
            allocation_refusals: 0,
            budget_bytes: charge as u64,
        })
    );
    assert_eq!(reads.get(), 2);
    assert!(owner.upgrade().is_some());
    drop(assets);
    assert!(owner.upgrade().is_none());
    let (fresh, _, _) = clip_provider(charge, 9)?;
    assert_no_lookups_or_cached_answers(fresh.counts());
    let stats = fresh
        .parsed_clip_cache_stats()
        .ok_or_else(|| io::Error::other("provider cache reporting absent"))?;
    assert_eq!(stats.retained_bytes, 0);
    assert_eq!(stats.budget_bytes, charge as u64);
    Ok(())
}

#[test]
fn parsed_clip_retention_does_not_accept_a_malformed_parse() -> io::Result<()> {
    for budget in [0, lycoris_session_assets::PARSED_CLIP_CACHE_BYTES] {
        let (mut assets, _, _) = clip_provider(budget, 8)?;
        assert_eq!(
            assets
                .clip_facts_at(cached_clip_address(0), 0.0, false)
                .err()
                .map(|e| e.kind()),
            Some(io::ErrorKind::InvalidData)
        );
        assert_eq!(assets.counts().parsed_clips_cached, 0);
        assert_eq!(assets.counts().parsed_clip_fallbacks, 0);
        assert_eq!(assets.counts().clips_cached, 0);
    }
    Ok(())
}

/// A source that enumerates one disk and holds an **empty** `Kods` there.
///
/// `Kods` + a zero control word is a container of zero members: the smallest
/// input `EventFiles::load` accepts, so the provider can be built without any
/// game data and every later lookup reaches a real "not present" rather than an
/// early error.
struct EmptySource {
    index: Vec<u8>,
}

impl EmptySource {
    fn new() -> Self {
        let mut index = b"Kods".to_vec();
        index.extend_from_slice(&0u32.to_le_bytes());
        Self { index }
    }
}

impl AssetSource for EmptySource {
    fn indices(&self) -> Vec<DiskIndex> {
        vec![DiskIndex(5)]
    }

    fn size(&self, index: DiskIndex) -> io::Result<u64> {
        if index.0 == 5 {
            Ok(self.index.len() as u64)
        } else {
            Err(io::ErrorKind::NotFound.into())
        }
    }

    fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        if index.0 != 5 {
            return Ok(Vec::new());
        }
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let end = start.saturating_add(usize::try_from(length).map_err(io::Error::other)?);
        Ok(self
            .index
            .get(start..end.min(self.index.len()))
            .unwrap_or_default()
            .to_vec())
    }
}

fn provider() -> SourceAssets {
    match SourceAssets::new(Box::new(EmptySource::new()), GameBuild::Unknown) {
        Ok(assets) => assets,
        Err(error) => panic!("an empty Kods is a loadable event-file directory: {error}"),
    }
}

#[test]
fn every_hook_answers_over_a_source_that_holds_nothing() {
    let mut assets = provider();
    let disk = DiskIndex(1000);
    let address = ClipAddress {
        disk,
        set: 0,
        index: 0,
        slot: 0,
    };

    assert_eq!(assets.event_script(0, 1).ok().flatten(), None);
    assert_eq!(assets.event_script(-1, 1).ok().flatten(), None);
    assert_eq!(assets.map_script(0, 0).ok().flatten(), None);
    assert_eq!(
        assets.person_act_script(0, 0, 2, Some(0)).ok().flatten(),
        None
    );
    assert_eq!(assets.package_facts(disk).ok().flatten(), None);
    assert_eq!(assets.look_facts(disk).ok().flatten(), None);
    assert!(
        assets
            .clip_facts_at(address, 0.0, false)
            .ok()
            .flatten()
            .is_none()
    );
    assert_eq!(
        assets.ez_motion(disk, 1, 0, &[Some(0)]).ok().flatten(),
        None
    );
    assert_eq!(
        assets
            .message_packet(AttachMode::ScriptMessages, 0, 1, None, (0, 0), 0)
            .ok()
            .flatten(),
        None
    );
    assert!(!assets.has_landscape(0));
    assert_eq!(assets.ground_height(Some(0), [0.0; 3]).ok().flatten(), None);
    assert_eq!(
        assets
            .ground_cross_line(Some(0), 0, [0.0; 3], [1.0; 3])
            .ok()
            .flatten(),
        None
    );
    assert!(
        assets
            .dynamics_rig(
                ActorId {
                    index: 0,
                    generation: 0
                },
                disk
            )
            .ok()
            .flatten()
            .is_none()
    );
    assert!(assets.particle_pack(disk).ok().flatten().is_none());

    let mut pose = ActorPose::default();
    let request = PoseRequest {
        model_selector: None,
        clip: address,
        frame: 0.0,
        blend: 0.0,
        snapshot: None,
        include_script_only: false,
        second_controller: false,
        root_only_entries: None,
        link_context: None,
    };
    assert_eq!(assets.sample_pose(request, &mut pose).ok().flatten(), None);
}

#[test]
fn the_reporting_hooks_count_every_refusal() {
    let mut assets = provider();
    let disk = DiskIndex(1000);

    assert_no_lookups_or_cached_answers(assets.counts());

    let _ = assets.event_script(-1, 1);
    let _ = assets.person_act_script(0, 0, 2, None);
    let _ = assets.look_facts(disk);
    let _ = assets.particle_pack(disk);

    let counts = assets.counts();
    assert_eq!(counts.event_script_misses, 1);
    assert_eq!(counts.person_misses, 1);
    // `look_facts` resolves through `package_facts`: one `RCAD` block answers
    // both halves, so the package hook is charged for the same read.
    assert_eq!(counts.look_misses, 1);
    assert_eq!(counts.package_misses, 1);
    assert_eq!(counts.packages_cached, 1);
    // `particle_pack` and `dynamics_rig` share the model chain, cached once.
    assert_eq!(counts.pack_misses, 1);
    assert_eq!(counts.models_cached, 1);
    assert_eq!(counts.event_script_hits, 0);
    assert_eq!(counts.package_hits, 0);
    assert_eq!(counts.pack_hits, 0);
}

#[test]
fn the_build_the_provider_classifies_against_is_the_one_it_was_given() {
    let assets = provider();
    assert_eq!(assets.build(), GameBuild::Unknown);
}

#[test]
fn prewarming_deduplicates_static_packages_and_preserves_missing_answers() -> io::Result<()> {
    use lycoris_engine::session::{Dependencies, DependencyRef};
    let disk = DiskIndex(1000);
    let reference = DependencyRef {
        opcode: 0x20,
        value: 1,
        disk: Some(disk),
    };
    let dependencies = Dependencies {
        characters: vec![
            reference,
            reference,
            DependencyRef {
                disk: None,
                ..reference
            },
        ],
        // An opaque animation word is not a resolved clip address.
        animations: vec![DependencyRef {
            opcode: 0x23,
            value: 7,
            disk: None,
        }],
        ..Dependencies::default()
    };
    let mut warm = provider();
    let mut cold = provider();
    let report = warm.prewarm(&dependencies, || false)?;
    assert_eq!(
        report.notes.len(),
        2,
        "one missing facts/model pair, not one per reference"
    );
    let counts = warm.counts();
    assert_eq!(counts.packages_cached, 1);
    assert_eq!(counts.models_cached, 1);
    assert_eq!(counts.clips_cached, 0);
    assert_eq!(counts.poses_sampled, 0);
    assert_eq!(counts.event_script_hits, 0);
    assert_eq!(warm.prewarm(&dependencies, || false)?, Default::default());
    assert_eq!(
        warm.counts(),
        counts,
        "repeat prewarm performs no provider lookup"
    );
    assert_eq!(warm.package_facts(disk)?, cold.package_facts(disk)?);
    assert_eq!(warm.look_facts(disk)?, cold.look_facts(disk)?);
    Ok(())
}

#[test]
fn cancelled_prewarm_reads_no_candidate_and_returns_interrupted() {
    use lycoris_engine::session::{Dependencies, DependencyRef};
    let mut assets = provider();
    let dependencies = Dependencies {
        characters: vec![DependencyRef {
            opcode: 0x20,
            value: 1,
            disk: Some(DiskIndex(1207)),
        }],
        ..Dependencies::default()
    };
    let error = assets.prewarm(&dependencies, || true).err();
    assert_eq!(
        error.map(|error| error.kind()),
        Some(io::ErrorKind::Interrupted)
    );
    assert_no_lookups_or_cached_answers(assets.counts());
}

#[test]
fn missing_map_prewarm_reports_the_error_without_poisoning_its_runtime_answer() -> io::Result<()> {
    use lycoris_engine::session::{Dependencies, DependencyRef};
    let dependencies = Dependencies {
        maps: vec![DependencyRef {
            opcode: 0x40,
            value: 6,
            disk: Some(DiskIndex(212)),
        }],
        ..Dependencies::default()
    };
    let mut warm = provider();
    let mut cold = provider();
    let report = warm.prewarm(&dependencies, || false)?;
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.contains("map 6 landscape"))
    );
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.contains("map 6 script table"))
    );
    assert_eq!(warm.counts().landscapes_cached, 0);
    assert_eq!(
        warm.map_script(6, 0).err().map(|e| e.kind()),
        cold.map_script(6, 0).err().map(|e| e.kind())
    );
    Ok(())
}

struct MapSource {
    index: EmptySource,
    map: Vec<u8>,
    reads: std::rc::Rc<std::cell::Cell<u32>>,
    validations: std::rc::Rc<std::cell::Cell<u32>>,
    changed: std::rc::Rc<std::cell::Cell<bool>>,
    change_on_read: std::cell::Cell<bool>,
}

fn discovery_map_source(
    bad_landscape: bool,
    changed: std::rc::Rc<std::cell::Cell<bool>>,
) -> io::Result<(SourceAssets, std::rc::Rc<std::cell::Cell<u32>>)> {
    use std::{cell::Cell, rc::Rc};
    let mut scripts = b"Kods".to_vec();
    for word in [1u32, 0] {
        scripts.extend_from_slice(&word.to_le_bytes());
    }
    scripts.extend_from_slice(b"EVD\x01payload");
    let mut map = b"Kods".to_vec();
    let words = if bad_landscape {
        vec![
            6u32,
            u32::MAX,
            u32::MAX,
            0,
            u32::MAX,
            u32::MAX,
            16 + scripts.len() as u32,
        ]
    } else {
        vec![3u32, u32::MAX, u32::MAX, 0]
    };
    for word in words {
        map.extend_from_slice(&word.to_le_bytes());
    }
    map.extend_from_slice(b"SLZ\0");
    for word in [scripts.len() as u32, scripts.len() as u32, 0] {
        map.extend_from_slice(&word.to_le_bytes());
    }
    map.extend_from_slice(&scripts);
    if bad_landscape {
        map.extend_from_slice(b"bad landscape attachment");
    }
    let reads = Rc::new(Cell::new(0));
    let assets = SourceAssets::new(
        Box::new(MapSource {
            index: EmptySource::new(),
            map,
            reads: Rc::clone(&reads),
            validations: Rc::new(Cell::new(0)),
            changed,
            change_on_read: Cell::new(false),
        }),
        GameBuild::Unknown,
    )?;
    Ok((assets, reads))
}

fn discovery_map_dependencies() -> lycoris_engine::session::Dependencies {
    lycoris_engine::session::Dependencies {
        maps: vec![lycoris_engine::session::DependencyRef {
            opcode: 0x40,
            value: 6,
            disk: Some(DiskIndex(212)),
        }],
        ..Default::default()
    }
}

#[test]
fn preparation_batch_reuses_map_answers_and_rejects_changed_source_before_publish() -> io::Result<()>
{
    use std::{cell::Cell, rc::Rc};
    let changed = Rc::new(Cell::new(false));
    let (assets, reads) = discovery_map_source(false, changed.clone())?;
    let (mut assets, payload) = assets.prepare_batch(|assets| {
        let report = assets.prepare_map_for_script(6, || false)?;
        assert_eq!(report.map_scripts, 1);
        assert_eq!(
            assets.prewarm(&discovery_map_dependencies(), || false)?,
            Default::default()
        );
        assets.map_script(6, 0)
    })?;
    assert_eq!(reads.get(), 1);
    assert_eq!(payload.as_deref(), Some(b"EVD\x01payload".as_slice()));
    assert_eq!(assets.map_script(6, 0)?, payload);

    let (assets, reads) = discovery_map_source(false, changed.clone())?;
    let refused = assets.prepare_batch(|assets| {
        assets.prepare_map_for_script(6, || false)?;
        changed.set(true);
        assets.map_script(6, 0)
    });
    assert!(
        refused
            .err()
            .unwrap()
            .to_string()
            .contains("source changed")
    );
    assert_eq!(
        reads.get(),
        1,
        "changed source is read but neither provider nor result escapes"
    );

    changed.set(false);
    let (assets, reads) = discovery_map_source(false, changed)?;
    let cancelled = assets.prepare_batch(|assets| assets.prepare_map_for_script(6, || true));
    assert_eq!(cancelled.err().unwrap().kind(), io::ErrorKind::Interrupted);
    assert_eq!(reads.get(), 0);
    Ok(())
}

#[test]
fn discovery_map_preparation_and_later_prewarm_share_one_archive_and_report() -> io::Result<()> {
    let (mut assets, reads) = discovery_map_source(false, Default::default())?;
    assert_eq!(
        assets.map_wind_pack(6).err().map(|error| error.kind()),
        Some(io::ErrorKind::WouldBlock)
    );
    assert_eq!(
        reads.get(),
        0,
        "an unprepared runtime wind lookup must not read VFS"
    );
    assert_eq!(
        assets
            .sample_map_fog_colour(6, 0)
            .err()
            .map(|error| error.kind()),
        Some(io::ErrorKind::WouldBlock),
        "an unprepared runtime fog lookup must not read or parse the map"
    );
    assert_eq!(reads.get(), 0);
    let mut report = assets.prepare_map_for_script(6, || false)?;
    assert_eq!(report.map_scripts, 1);
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    assert!(
        assets.map_wind_pack(6)?.is_none(),
        "the map's authored no-wind answer is prepared too"
    );
    assert_eq!(
        assets.map_script(6, 0)?.as_deref(),
        Some(b"EVD\x01payload".as_slice())
    );
    assert!(!assets.has_landscape(6));
    assert_eq!(assets.sample_map_fog_colour(6, 0)?, None);
    assert_eq!(assets.sample_map_fog_colour(6, 5_225_119)?, None);
    report.merge(assets.prewarm(&discovery_map_dependencies(), || false)?);
    assert_eq!(
        report.map_scripts, 1,
        "early work stays counted exactly once"
    );
    assert!(report.notes.is_empty());
    assert_eq!(
        reads.get(),
        1,
        "later prewarm and runtime reuse both map answers"
    );
    assert_eq!(
        assets.prepare_map_for_script(6, || false)?,
        Default::default()
    );
    assert_eq!(reads.get(), 1);
    Ok(())
}

/// The prepared simulation channel uses the same source maps/day frames as the
/// established native fog-state evidence. Interiors author no `FogColor`;
/// map 312 supplies the live sky word later read by an implicit event fade.
#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn source_map_fog_colour_matches_the_native_state_inputs() -> io::Result<()> {
    use std::path::Path;
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    for map in [6u32, 754, 312, 490, 305, 438] {
        assets.prepare_map_for_script(map, || false)?;
    }
    assert_eq!(assets.sample_map_fog_colour(6, 6_678_000)?, None);
    assert_eq!(assets.sample_map_fog_colour(754, 0)?, None);

    let colour = assets
        .sample_map_fog_colour(312, 6_915_960)?
        .ok_or_else(|| io::Error::other("map 312 has no prepared FogColor"))?;
    let bytes = std::array::from_fn::<_, 3, _>(|lane| (f64::from(colour[lane]) * 255.0) as u8);
    assert_eq!(bytes, [148, 188, 205], "savestate 4's SetWldFog day colour");

    let colour = assets
        .sample_map_fog_colour(490, 8_454_840)?
        .ok_or_else(|| io::Error::other("map 490 has no prepared FogColor"))?;
    let bytes = std::array::from_fn::<_, 3, _>(|lane| (f64::from(colour[lane]) * 255.0) as u8);
    assert_eq!(
        bytes,
        [147, 188, 205],
        "savestate 9's implicit event key retained this exact installed word"
    );

    // The full USA FogColor census found these two shipped key-time outliers:
    // map 305 ends at frame 239 and map 438 at 476. The day clock still only
    // samples 0..120, so both must remain valid prepared writers rather than
    // being rejected by a key-time bound copied from the sampling range.
    for map in [305, 438] {
        assert!(
            assets.sample_map_fog_colour(map, 5_183_999)?.is_some(),
            "map {map}'s long FogColor controller must stay in the shipped profile"
        );
    }
    Ok(())
}

/// Runtime travel prepares whatever destinations the authored RBAD tables
/// name, rather than relying on the two maps startup discovery happened to
/// visit. Exercise multiple real destinations plus the 500/501 field pair
/// from the reported room-transition states, and then cross every map-owned
/// provider cache that a Run can read.
#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn source_runtime_map_loading_prepares_multiple_authored_destinations() -> io::Result<()> {
    use lycoris_engine::background::{BackgroundVisibility, LandscapeVisibility};
    use std::path::Path;

    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);

    let mut maps = Vec::new();
    for source in [740u32, 560] {
        for exit in assets.map_exit_records(source)? {
            let destination = u32::from(exit.destination);
            // Zero is the RBAD sentinel/no-destination value, not map 0.
            if destination != 0 && !maps.contains(&destination) {
                maps.push(destination);
            }
            if maps.len() == 4 {
                break;
            }
        }
        if maps.len() == 4 {
            break;
        }
    }
    for regression_map in [500u32, 501] {
        if !maps.contains(&regression_map) {
            maps.push(regression_map);
        }
    }
    assert!(
        maps.len() >= 4,
        "real RBAD tables supplied too few destinations"
    );

    for map in maps {
        assert!(assets.prepare_map_load(map)?, "SourceAssets owns map {map}");
        let _ = assets.map_script(map, 0)?;
        let _ = assets.map_particle_pack(map)?;
        let _ = assets.map_wind_pack(map)?;
        let _ = assets.map_object_animation_pack(map)?;
        let _ = assets.map_animation_section(map, b"", 0.0)?;
        let _ = assets.sample_map_fog_colour(map, 0)?;
        assets.update_field_landscape(
            map,
            None,
            0.0,
            &[],
            &BackgroundVisibility::default(),
            &LandscapeVisibility::default(),
        )?;
    }
    Ok(())
}

/// Map 994 loads character 264/variant 100 with action id 1, then starts its
/// mode-2 script 1. The live action id is the part `_get_act_data` reads from
/// the character-manager slot; resolving some fixed package entry would make
/// this test pass for the room and fail as soon as a script loads another id.
#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn source_action_id_resolves_blackjacks_idle_and_player_look_script() -> io::Result<()> {
    use lycoris_engine::commands::DecodedCommand;
    use lycoris_formats::evd::Script;
    use std::path::Path;

    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    let look = assets
        .look_facts(DiskIndex(1470))?
        .ok_or_else(|| io::Error::other("1470 RCAD facts did not resolve"))?;
    let bounds = look
        .interaction_bounds
        .ok_or_else(|| io::Error::other("1470 RCAD interaction bounds missing"))?;
    assert_eq!(
        [
            bounds.radius,
            bounds.min_y,
            bounds.max_y,
            bounds.offset_x,
            bounds.offset_z,
        ],
        [300.0, -120.0, 120.0, 0.0, 0.0]
    );
    let payload = assets
        .person_act_script_for_action(264, 100, 1, 2, Some(1))?
        .ok_or_else(|| io::Error::other("1470#7.1/2/1 did not resolve"))?;
    assert_eq!(payload.len(), 92);
    let script = Script::parse(&payload, 1024, 0)?;
    let command_at = |offset| {
        script
            .instruction(offset)
            .and_then(|instruction| DecodedCommand::from_instruction(&instruction))
    };

    let enable_interaction = command_at(12)?;
    assert_eq!(
        (enable_interaction.opcode, enable_interaction.argument),
        (0x14, 0)
    );
    assert_eq!(
        enable_interaction.operands,
        [0x0000_0f20, 0x1100_0000, 1],
        "default character character parameter 17 := 1 must precede talk availability"
    );

    let lighting = command_at(32)?;
    assert_eq!((lighting.opcode, lighting.argument), (0x32, 0));
    assert_eq!(
        lighting.operands,
        [10, 0, 0.6f32.to_bits(), 0.6f32.to_bits(), 0.6f32.to_bits(),],
        "instant programmable colour-rate slot 1, matching native object+0x820"
    );
    let idle = command_at(56)?;
    assert_eq!((idle.opcode, idle.argument), (0x23, 0));
    assert_eq!(idle.operands, [7, 1], "field animation request 1");
    let look = command_at(68)?;
    assert_eq!((look.opcode, look.argument), (0x2d, 2));
    assert_eq!(
        look.operands,
        [0xffff_02d1, 0, 0, 9900],
        "indefinite option target: the current-player abstraction"
    );

    let talk = assets
        .person_act_script_for_action(264, 100, 1, 4, None)?
        .ok_or_else(|| io::Error::other("1470#7.1/4 talk script did not resolve"))?;
    assert_eq!(talk.len(), 4100);
    assert_eq!(talk.get(..4), Some(&b"EVD\x01"[..]));
    Script::parse(&talk, 8192, 4096)?;
    let kick = assets
        .person_act_script_for_action(264, 100, 1, 5, None)?
        .ok_or_else(|| io::Error::other("1470#7.1/5 kick script did not resolve"))?;
    assert_eq!(kick.len(), 1764);
    assert_eq!(kick.get(..4), Some(&b"EVD\x01"[..]));
    Script::parse(&kick, 4096, 4096)?;

    let dialogue = assets
        .character_action_message_asset((264, 100), 1, 2)?
        .ok_or_else(|| io::Error::other("1470#7.1/1 RMF packet 2 did not resolve"))?;
    assert!(
        !dialogue.packet.is_empty(),
        "Blackjack's mode-D Command89 packet must come from current action 1 member 1"
    );
    assert!(
        assets
            .character_action_message_asset((264, 100), 5, 2)?
            .is_none(),
        "absent action 5 must not reuse action 1's RMF member"
    );

    let cached = assets
        .person_act_script_for_action(264, 100, 1, 2, Some(1))?
        .ok_or_else(|| io::Error::other("cached action script vanished"))?;
    assert!(std::sync::Arc::ptr_eq(&payload, &cached));
    assert!(
        assets
            .person_act_script_for_action(264, 100, 5, 2, Some(1))?
            .is_none(),
        "1470 kind 7 has entries 1, 2, 3, 4 and 20 only; absent action 5 is not replaced with action 1"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn source_debug_room_effect_actions_and_sub_clips_reach_actor_pose() -> io::Result<()> {
    use lycoris_engine::commands::DecodedCommand;
    use lycoris_formats::evd::Script;
    use std::path::Path;

    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);

    for (character, expected_len, offset, expected_animation) in [
        (2126, 296, 88, 2),
        (2215, 2284, 1984, 2),
        (2219, 772, 12, 2),
    ] {
        let payload = assets
            .person_act_script_for_action(character, 100, 1, 2, Some(1))?
            .ok_or_else(|| io::Error::other(format!("character {character} action 1 missing")))?;
        assert_eq!(payload.len(), expected_len);
        let script = Script::parse(&payload, 4096, 4096)?;
        let command = script
            .instruction(offset)
            .and_then(|instruction| DecodedCommand::from_instruction(&instruction))?;
        assert_eq!(command.opcode, 0x23);
        assert_ne!(command.argument & 0x40, 0, "the native sub-animation path");
        assert_eq!(
            command.operands.get(1).copied(),
            Some(0x0800_0000 | expected_animation)
        );
    }

    let mut save_flag = ActorPose::default();
    let save_clip = ClipAddress {
        disk: DiskIndex(1814),
        set: 6145,
        index: 1,
        slot: 7,
    };
    let save_outcome = assets
        .sample_pose(
            PoseRequest {
                model_selector: None,
                clip: save_clip,
                frame: 10.0,
                blend: 0.0,
                snapshot: None,
                include_script_only: false,
                second_controller: true,
                root_only_entries: None,
                link_context: None,
            },
            &mut save_flag,
        )?
        .ok_or_else(|| io::Error::other("1814#6.1/2 did not sample"))?;
    assert_eq!(save_outcome.tracks, 1);
    assert_eq!(save_flag.name(0), Some(b"flag".as_slice()));
    assert_eq!(save_flag.morph_writes().len(), 1);
    assert_eq!(save_flag.morph_writes()[0].track, 0);

    for disk in [1903, 1907] {
        let mut effect = ActorPose::default();
        let outcome = assets
            .sample_pose(
                PoseRequest {
                    model_selector: None,
                    clip: ClipAddress {
                        disk: DiskIndex(disk),
                        set: 6145,
                        index: 2,
                        slot: 7,
                    },
                    frame: 10.0,
                    blend: 0.0,
                    snapshot: None,
                    include_script_only: false,
                    second_controller: true,
                    root_only_entries: None,
                    link_context: None,
                },
                &mut effect,
            )?
            .ok_or_else(|| io::Error::other(format!("{disk}#6.1/4 did not sample")))?;
        assert!(outcome.tracks > 0);
        assert!(
            effect.driven() > 0,
            "effect {disk} publishes visible pose lanes"
        );
    }
    Ok(())
}

/// The source map writer and the native mode-2 script command meet at the
/// exact implicit-start boundary measured in savestate 9. This is deliberately
/// an ignored source test: neither half is replaced by a handwritten fixture.
#[test]
#[ignore = "requires original USA game source and extracted savestate 9"]
fn source_map_490_and_native_script_15_reproduce_the_implicit_fog_start() -> io::Result<()> {
    use lycoris_engine::{
        camera_runtime::{SYNC_COUNT, environment_colour_word},
        commands::{
            DecodedCommand,
            request::{EngineRequest, RequestOrigin},
        },
        world::{PlaybackPolicy, World},
    };
    use lycoris_formats::evd::Script;
    use std::path::Path;

    const MAP: u32 = 490;
    const DAY_TICKS: i32 = 8_454_840;
    const ARM_OFFSET: usize = 744;
    const RELEASE_OFFSET: usize = 2_232;
    const NATIVE_START: u32 = 0x00cd_bc93;

    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, _, _) = SourceAssets::open(Path::new(&path))?;
    assets.prepare_map_for_script(MAP, || false)?;
    let memory_path = std::env::var_os("LYCORIS_TEST_EE_MEMORY")
        .ok_or_else(|| io::Error::other("LYCORIS_TEST_EE_MEMORY required"))?;
    let memory = std::fs::read(memory_path)?;
    let word = |address: usize| -> io::Result<u32> {
        let at = address & 0x01ff_ffff;
        memory
            .get(at..at + 4)
            .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
            .map(u32::from_le_bytes)
            .ok_or_else(|| io::Error::other(format!("{address:#010x} is outside EE memory")))
    };
    let half = |address: usize| -> io::Result<u16> {
        let at = address & 0x01ff_ffff;
        memory
            .get(at..at + 2)
            .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
            .map(u16::from_le_bytes)
            .ok_or_else(|| io::Error::other(format!("{address:#010x} is outside EE memory")))
    };
    let scripts = usize::try_from(word(0x003b_2cd8)?).map_err(io::Error::other)?;
    let slot = scripts;
    assert_eq!(
        half(slot)? & 0xf,
        2,
        "the native owner is a mode-2 act script"
    );
    assert_eq!(word(slot + 4)?, 15);
    assert_eq!((half(slot + 0x10)?, half(slot + 0x12)?), (1, 0));
    let base = usize::try_from(word(slot + 8)?).map_err(io::Error::other)? & 0x01ff_ffff;
    let command_extent = RELEASE_OFFSET + 12;
    let payload = memory
        .get(base..base + command_extent)
        .ok_or_else(|| io::Error::other("native mode-2/script-15 command extent is absent"))?;
    let script = Script::parse_slice(
        payload,
        command_extent,
        lycoris_engine::trigger_entry::MARKER_LIMIT,
    )?
    .script;
    let command_at = |offset| {
        script
            .instruction(offset)
            .and_then(|instruction| DecodedCommand::from_instruction(&instruction))
    };
    let arm = command_at(ARM_OFFSET)?;
    assert_eq!((arm.opcode, arm.argument), (0x59, 0xe0));
    assert_eq!(arm.operands, [0, 30.0_f32.to_bits()]);
    let release = command_at(RELEASE_OFFSET)?;
    assert_eq!((release.opcode, release.argument), (0x59, 0xe0));
    assert_eq!(release.operands, [0, (-1.0_f32).to_bits()]);

    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(MAP);
    world.map.world_clock.counters[0] = DAY_TICKS;

    world.run_camera(&mut assets, SYNC_COUNT)?;
    assert_eq!(world.map.environment_colour, Some(NATIVE_START));
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(NATIVE_START)
    );

    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 2,
        script: 15,
    };
    world.execute(&mut assets, EngineRequest::from_family(origin, arm))?;
    let anim = world
        .camera_system
        .system
        .fog_colour_anim()
        .ok_or_else(|| {
            io::Error::other("native mode-2/script-15 offset 744 did not arm fog colour")
        })?;
    let points = anim.rate().controller().points();
    assert_eq!(points.len(), 2);
    assert_eq!(points[0].frame, 0.0);
    assert_eq!(
        points[0].value.map(f32::to_bits),
        [0x3f13_9394, 0x3f3c_bcbd, 0x3f4d_cdce],
        "the implicit key is the measured native byte/255 vector"
    );
    assert_eq!(environment_colour_word(points[0].value), NATIVE_START);
    assert_eq!((points[1].frame, points[1].value), (30.0, [0.0; 3]));

    for frame in 1..=30 {
        world.run_camera(&mut assets, SYNC_COUNT)?;
        let word = world
            .camera_system
            .system
            .environment_colour()
            .ok_or_else(|| io::Error::other("fog animation did not publish its colour"))?;
        if frame == 29 {
            assert_ne!(word, 0, "the thirty-frame fade ended one Run early");
        }
        if frame == 30 {
            assert_eq!(word, 0, "the thirty-frame fade did not reach black");
        }
    }
    assert!(world.camera_system.system.fog_colour_anim().is_some());
    world.execute(
        &mut assets,
        EngineRequest::from_family(RequestOrigin { tick: 30, ..origin }, release),
    )?;
    assert!(world.camera_system.system.fog_colour_anim().is_none());
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(0),
        "release itself installs no replacement colour"
    );
    world.run_camera(&mut assets, SYNC_COUNT)?;
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(NATIVE_START),
        "the prepared map day writer must resume after the event release"
    );
    Ok(())
}

#[test]
fn a_prepared_map_answers_scene_cameras_without_reading_inside_a_run() -> io::Result<()> {
    let (mut assets, reads) = discovery_map_source(false, Default::default())?;
    let report = assets.prepare_map_for_script(6, || false)?;
    assert_eq!(
        report.scene_cameras, 0,
        "this fixture's archive has no slot-3 scene chain"
    );
    let prepared_reads = reads.get();
    assert_eq!(prepared_reads, 1, "one archive read prepared every answer");
    // Both an absent camera and a repeated lookup stay off the source.
    assert!(assets.camera_scene_lens(Some(6), 0, 1)?.is_none());
    assert!(assets.camera_scene_lens(Some(6), 0, 2)?.is_none());
    assert!(assets.camera_scene_lens(Some(6), 1, 1)?.is_none());
    assert_eq!(
        reads.get(),
        prepared_reads,
        "a prepared map answers opcode 0x50 from its own cache; no Run reads the disc"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn a_prepared_camera_table_equals_the_lazy_one_for_every_name() -> io::Result<()> {
    use std::path::Path;
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let mut resolved = 0usize;
    for map in [6u32, 303] {
        let (mut prepared, _, _) = SourceAssets::open(Path::new(&path))?;
        prepared.prepare_map_for_script(map, || false)?;
        let (mut lazy, _, _) = SourceAssets::open(Path::new(&path))?;
        for selector in 0u8..4 {
            for cut in 0u32..=40 {
                let expected = lazy.camera_scene_lens(Some(map), selector, cut)?;
                let actual = prepared.camera_scene_lens(Some(map), selector, cut)?;
                assert_eq!(
                    actual, expected,
                    "map {map} selector {selector} cut {cut} disagreed"
                );
                resolved += usize::from(actual.is_some());
            }
        }
    }
    assert!(
        resolved > 0,
        "neither map resolved a single authored camera, so the comparison proved nothing"
    );
    Ok(())
}

#[test]
fn discovery_map_partial_failure_does_not_reload_for_each_nested_script() -> io::Result<()> {
    let (mut assets, reads) = discovery_map_source(true, Default::default())?;
    let mut report = assets.prepare_map_for_script(6, || false)?;
    assert_eq!(report.notes.len(), 1);
    assert!(report.notes[0].contains("map 6 landscape"));
    assert_eq!(report.map_scripts, 1);
    assert_eq!(
        assets.counts().landscapes_cached,
        0,
        "bad landscape is not cached as absent"
    );
    let prepared_reads = reads.get();
    let error = assets
        .prepared_ground_admission(lycoris_engine::world::fall_ground::GroundBinding {
            resource: Some(lycoris_engine::world::MapResource {
                map: 6,
                serial: 1,
                disk: Some(DiskIndex(212)),
            }),
            status: 0x40,
        })
        .unwrap_err();
    assert_eq!(
        error.kind(),
        io::ErrorKind::Unsupported,
        "malformed geometry remains unqualified despite a good script cache"
    );
    assert_eq!(
        reads.get(),
        prepared_reads,
        "ground admission never retries source reads"
    );
    for _ in 0..12 {
        report.merge(assets.prepare_map_for_script(6, || false)?);
        assert!(assets.map_script(6, 0)?.is_some());
    }
    assert_eq!(
        reads.get(),
        1,
        "a good table prevents a malformed-landscape discovery retry loop"
    );
    report.merge(assets.prewarm(&discovery_map_dependencies(), || false)?);
    assert_eq!(
        reads.get(),
        2,
        "ordinary prewarm retains its one landscape retry"
    );
    assert_eq!(
        report.notes.len(),
        2,
        "both actual failed attempts remain visible"
    );
    assert_eq!(report.map_scripts, 1);
    Ok(())
}

#[test]
fn discovery_map_cancellation_and_source_failure_never_install_absent_answers() -> io::Result<()> {
    use std::{cell::Cell, rc::Rc};
    let changed = Rc::new(Cell::new(false));
    let (mut assets, reads) = discovery_map_source(false, Rc::clone(&changed))?;
    assert_eq!(
        assets
            .prepare_map_for_script(6, || true)
            .err()
            .map(|error| error.kind()),
        Some(io::ErrorKind::Interrupted)
    );
    assert_eq!(reads.get(), 0);
    assert_eq!(
        assets
            .prepare_map_for_script(6, || reads.get() != 0)
            .err()
            .map(|error| error.kind()),
        Some(io::ErrorKind::Interrupted)
    );
    assert_eq!(assets.counts().landscapes_cached, 0);
    changed.set(true);
    assert!(assets.prepare_map_for_script(6, || false).is_err());
    assert_eq!(assets.counts().landscapes_cached, 0);
    changed.set(false);
    let report = assets.prepare_map_for_script(6, || false)?;
    assert_eq!(
        report.map_scripts, 1,
        "cancelled/invalid revisions did not cache a script answer"
    );
    assert_eq!(reads.get(), 3);
    assert!(assets.map_script(6, 0)?.is_some());
    Ok(())
}
impl AssetSource for MapSource {
    fn revision(&self) -> io::Result<lycoris_formats::revision::SourceRevision> {
        Ok(lycoris_formats::revision::SourceRevision::Folder {
            root: "fixture".into(),
            files: vec![],
        })
    }
    fn validate_revision(&self, _: &lycoris_formats::revision::SourceRevision) -> io::Result<()> {
        self.validations.set(self.validations.get() + 1);
        if self.changed.get() {
            Err(io::Error::other("source changed"))
        } else {
            Ok(())
        }
    }
    fn indices(&self) -> Vec<DiskIndex> {
        vec![DiskIndex(5), DiskIndex(212)]
    }
    fn size(&self, disk: DiskIndex) -> io::Result<u64> {
        if disk.0 == 212 {
            Ok(self.map.len() as u64)
        } else {
            self.index.size(disk)
        }
    }
    fn read_range(&self, disk: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        if disk.0 == 212 {
            self.reads.set(self.reads.get() + 1);
            if self.change_on_read.replace(false) {
                self.changed.set(true);
            }
            assert_eq!((offset, length), (0, self.map.len() as u64));
            Ok(self.map.clone())
        } else {
            self.index.read_range(disk, offset, length)
        }
    }
}

#[test]
fn map_prewarm_shares_one_validated_archive_and_never_caches_a_changed_source() -> io::Result<()> {
    use lycoris_engine::session::{Dependencies, DependencyRef};
    use std::{cell::Cell, rc::Rc};
    // Map attachment 2 is a real nested Kods with one EVD member; particle
    // slot 3 and landscape slot 5 are absent. All three answers share one
    // validated archive, and only a successful validation may retain them.
    let mut scripts = b"Kods".to_vec();
    for word in [1u32, 0] {
        scripts.extend_from_slice(&word.to_le_bytes());
    }
    scripts.extend_from_slice(b"EVD\x01payload");
    let mut map = b"Kods".to_vec();
    for word in [3u32, u32::MAX, u32::MAX, 0] {
        map.extend_from_slice(&word.to_le_bytes());
    }
    map.extend_from_slice(b"SLZ\0");
    for word in [scripts.len() as u32, scripts.len() as u32, 0] {
        map.extend_from_slice(&word.to_le_bytes());
    }
    map.extend_from_slice(&scripts);
    let reads = Rc::new(Cell::new(0));
    let validations = Rc::new(Cell::new(0));
    let changed = Rc::new(Cell::new(false));
    let mut assets = SourceAssets::new(
        Box::new(MapSource {
            index: EmptySource::new(),
            map,
            reads: Rc::clone(&reads),
            validations: Rc::clone(&validations),
            changed: Rc::clone(&changed),
            change_on_read: Cell::new(true),
        }),
        GameBuild::Unknown,
    )?;
    let dependencies = Dependencies {
        maps: vec![DependencyRef {
            opcode: 0x40,
            value: 6,
            disk: Some(DiskIndex(212)),
        }],
        ..Dependencies::default()
    };
    let refused = assets.prewarm(&dependencies, || false)?;
    assert_eq!(
        refused.notes,
        [
            "map 6 landscape: source changed",
            "map 6 script table: source changed",
            "map 6 particles: source changed",
        ]
    );
    assert_eq!(refused.map_scripts, 0);
    assert_eq!(assets.counts().landscapes_cached, 0);
    assert_eq!(
        assets.counts().map_particles_cached,
        0,
        "a rejected revision must not install even an absent particle answer"
    );
    changed.set(false);
    let report = assets.prewarm(&dependencies, || false)?;
    assert!(report.notes.is_empty());
    assert_eq!(report.map_scripts, 1);
    assert_eq!(
        reads.get(),
        2,
        "one read per preparation, including refused preparation"
    );
    assert_eq!(
        validations.get(),
        2,
        "each read retains its post-read revision check"
    );
    assert_eq!(
        assets.map_script(6, 0)?.as_deref(),
        Some(b"EVD\x01payload".as_slice())
    );
    assert!(!assets.has_landscape(6));
    assert_eq!(assets.counts().map_particles_cached, 1);
    assert!(assets.map_particle_pack(6)?.is_none());
    assert_eq!(assets.prewarm(&dependencies, || false)?, Default::default());
    assert_eq!(
        reads.get(),
        2,
        "runtime and repeat preparation reuse decoded answers"
    );
    Ok(())
}

#[test]
fn runtime_map_preparation_reuses_session_identity_and_installs_all_absent_answers()
-> io::Result<()> {
    use std::{cell::Cell, rc::Rc};
    let mut map = b"Kods".to_vec();
    map.extend_from_slice(&10u32.to_le_bytes());
    for _ in 0..10 {
        map.extend_from_slice(&u32::MAX.to_le_bytes());
    }
    let reads = Rc::new(Cell::new(0));
    let validations = Rc::new(Cell::new(0));
    let mut assets = SourceAssets::new(
        Box::new(MapSource {
            index: EmptySource::new(),
            map,
            reads: Rc::clone(&reads),
            validations: Rc::clone(&validations),
            changed: Rc::new(Cell::new(false)),
            change_on_read: Cell::new(false),
        }),
        GameBuild::Unknown,
    )?;
    assert_eq!(assets.prepared_map_sound_bank(6)?, None);
    assert!(assets.prepare_map_load(6)?);
    assert_eq!(reads.get(), 1);
    assert_eq!(
        validations.get(),
        0,
        "runtime must not perform whole-source metadata scans"
    );
    assert!(assets.map_script(6, 0)?.is_none());
    assert!(assets.map_particle_pack(6)?.is_none());
    assert!(assets.map_wind_pack(6)?.is_none());
    assert!(assets.map_object_animation_pack(6)?.is_none());
    assert!(assets.sample_map_fog_colour(6, 0)?.is_none());
    assert_eq!(
        assets.prepared_map_sound_bank(6)?,
        Some(lycoris_engine::world::audio::MapSoundBank::Absent)
    );
    assert!(assets.prepare_map_load(6)?);
    assert_eq!(
        reads.get(),
        1,
        "a repeated resident request reuses every prepared cache"
    );
    assert_eq!(validations.get(), 0);
    Ok(())
}

#[test]
fn invalid_present_map_sound_member_never_installs_an_absent_loading_answer() -> io::Result<()> {
    use std::{cell::Cell, rc::Rc};
    let mut map = b"Kods".to_vec();
    map.extend_from_slice(&10u32.to_le_bytes());
    for slot in 0..10 {
        map.extend_from_slice(&if slot == 9 { 0u32 } else { u32::MAX }.to_le_bytes());
    }
    map.extend_from_slice(b"invalid sound member9");
    let reads = Rc::new(Cell::new(0));
    let mut assets = SourceAssets::new(
        Box::new(MapSource {
            index: EmptySource::new(),
            map,
            reads: reads.clone(),
            validations: Rc::new(Cell::new(0)),
            changed: Rc::new(Cell::new(false)),
            change_on_read: Cell::new(false),
        }),
        GameBuild::Unknown,
    )?;
    let error = assets.prepare_map_load(6).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(
        error.to_string().contains("background sound root member9"),
        "{error}"
    );
    assert!(
        error
            .to_string()
            .contains("present map member9 has no valid compressed sound body"),
        "{error}"
    );
    assert_eq!(assets.prepared_map_sound_bank(6)?, None);
    assert_eq!(reads.get(), 1);
    Ok(())
}

#[test]
fn map_prewarm_keeps_good_script_when_landscape_decode_fails_and_honors_postread_cancel()
-> io::Result<()> {
    use lycoris_engine::session::{Dependencies, DependencyRef};
    use std::{cell::Cell, rc::Rc};
    let mut scripts = b"Kods".to_vec();
    for word in [1u32, 0] {
        scripts.extend_from_slice(&word.to_le_bytes());
    }
    scripts.extend_from_slice(b"EVD\x01payload");
    let mut map = b"Kods".to_vec();
    for word in [
        6u32,
        u32::MAX,
        u32::MAX,
        0,
        u32::MAX,
        u32::MAX,
        16 + scripts.len() as u32,
    ] {
        map.extend_from_slice(&word.to_le_bytes());
    }
    map.extend_from_slice(b"SLZ\0");
    for word in [scripts.len() as u32, scripts.len() as u32, 0] {
        map.extend_from_slice(&word.to_le_bytes());
    }
    map.extend_from_slice(&scripts);
    map.extend_from_slice(b"bad landscape attachment");
    let reads = Rc::new(Cell::new(0));
    let mut assets = SourceAssets::new(
        Box::new(MapSource {
            index: EmptySource::new(),
            map,
            reads: Rc::clone(&reads),
            validations: Rc::new(Cell::new(0)),
            changed: Rc::new(Cell::new(false)),
            change_on_read: Cell::new(false),
        }),
        GameBuild::Unknown,
    )?;
    let dependencies = Dependencies {
        maps: vec![DependencyRef {
            opcode: 0x40,
            value: 6,
            disk: Some(DiskIndex(212)),
        }],
        ..Dependencies::default()
    };
    let cancelled = assets.prewarm(&dependencies, || reads.get() != 0).err();
    assert_eq!(
        cancelled.map(|error| error.kind()),
        Some(io::ErrorKind::Interrupted)
    );
    assert_eq!(assets.counts().landscapes_cached, 0);
    let report = assets.prewarm(&dependencies, || false)?;
    assert_eq!(report.notes.len(), 1);
    assert!(report.notes[0].contains("map 6 landscape"));
    assert_eq!(
        report.map_scripts, 1,
        "cancelled preparation did not install either answer"
    );
    assert_eq!(assets.counts().landscapes_cached, 0);
    assert_eq!(
        assets.map_script(6, 0)?.as_deref(),
        Some(b"EVD\x01payload".as_slice())
    );
    assert_eq!(reads.get(), 2);
    Ok(())
}
