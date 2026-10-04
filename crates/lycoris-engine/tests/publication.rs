//! The publication stage: shared pose pages, the page digest, and what a lease
//! is entitled to.
//!
//! Publication includes dynamic presentation inputs, preserves leased state,
//! and avoids per-Run allocation after warmup. An immutable [`PosePage`] is
//! shared while its actor's rows are unchanged and hashed once per change.
use crate::common;
use common::command;
use common::evd;

use lycoris_core::Tick;
use lycoris_engine::{
    animation_driver::{
        ANIM_KIND_SHIFT, ActorPose, ClipAddress, PoseOutcome, PoseRequest, ResolvedClip,
        TRACK_NAME_BYTES, TrackMorphWrite, TrackPose,
    },
    session::{PlaybackSession, PosePage, PublishedTrack},
    world::{EventAssets, PackageFacts, PlaybackPolicy},
};
use std::{io, sync::Arc};

use common::animation::create_with_set;

use common::animation::animate;

use common::animation::TRACKS;
const EVENT_SET_WORD: u32 = 0x0001_0000 | (5 << ANIM_KIND_SHIFT) | 2;

/// Whether the provider's pose depends on the frame it is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Motion {
    /// A clip whose sampled rows are the same every Run: the pose the actor
    /// holds does not move, however far the counter advances.
    Still,
    /// Rows that advance with the counter, as a real clip's do.
    Moving,
}

struct TestAssets {
    motion: Motion,
    length: f32,
}

impl EventAssets for TestAssets {
    common::animation::controller_fixture!();
    fn package_facts(
        &mut self,
        _disk: lycoris_core::DiskIndex,
    ) -> io::Result<Option<PackageFacts>> {
        Ok(Some(PackageFacts {
            present: true,
            ..Default::default()
        }))
    }

    fn clip_facts_at(
        &mut self,
        _address: ClipAddress,
        _sample_frame: f32,
        had_controller: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        Ok(Some(common::animation::resolved_clip(
            self.length,
            [0.0, 0.0, 0.0],
            had_controller,
        )))
    }

    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        common::animation::prepare_pose(pose)?;
        let base = match self.motion {
            Motion::Still => 1.0,
            Motion::Moving => request.frame.max(0.0),
        };
        if let Some(row) = pose.row_mut(0) {
            row.position = Some([0.0, 0.0, base]);
        }
        Ok(Some(common::animation::finish_pose(pose, base, false)))
    }
}

use common::prepared;

/// One actor, one clip long enough to outlive the test, and `runs` yields after
/// it so the script stays live for that many Runs.
fn session(motion: Motion, runs: usize) -> io::Result<PlaybackSession> {
    let mut words = vec![0, 0];
    let mut create = create_with_set(1141, 0, EVENT_SET_WORD);
    create[0] |= 1 << 31;
    words.extend(create);
    words.extend(command(0x22, 1, &[1141]));
    words.extend(animate(1141, 0, 1, 3, 2));
    for _ in 0..runs {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let mut options = common::session_options();
    // The declared actor owns this fixture's sampled page; an entry hero would
    // add an independent renderer-state publication before that page.
    options.policy = PlaybackPolicy {
        hero_loaded_at_entry: false,
        ..PlaybackPolicy::default()
    };
    PlaybackSession::start(
        prepared(evd(&words)),
        Box::new(TestAssets {
            motion,
            length: 6000.0,
        }),
        options,
    )
}

fn track_rows(session: &PlaybackSession, tick: Tick) -> io::Result<Vec<PublishedTrack>> {
    let snapshot = session
        .history()
        .peek(tick)
        .ok_or_else(|| io::Error::other("tick not retained"))?;
    let pose = snapshot
        .poses
        .first()
        .ok_or_else(|| io::Error::other("no pose published"))?;
    Ok(pose.tracks.to_vec())
}

// ---------------------------------------------------------------------------
// Sharing, and what a warm Run allocates
// ---------------------------------------------------------------------------

/// Plan section 3: "no per-Run allocation once warm". A Run whose actor rows
/// are unchanged publishes the page it published last Run — the same
/// allocation, by pointer — so the copy, the allocation and the hash all
/// disappear, and the cache's own buffers stop growing after the first page.
#[test]
fn an_unchanged_pose_republishes_the_same_page_and_stops_allocating() -> io::Result<()> {
    let mut session = session(Motion::Still, 60)?;
    session.advance(6)?;
    let warm = session.publication_stats();
    let first = session
        .history()
        .newest_tick()
        .ok_or_else(|| io::Error::other("nothing published"))?;

    session.advance(40)?;
    let last = session
        .history()
        .newest_tick()
        .ok_or_else(|| io::Error::other("nothing published"))?;
    let after = session.publication_stats();

    assert!(last.0 > first.0 + 30, "the session kept running");
    assert_eq!(
        after.pages_rotated, warm.pages_rotated,
        "an unchanged pose builds no new page"
    );
    assert!(
        after.pages_reused > warm.pages_reused + 30,
        "every one of those Runs re-published the page it already had"
    );
    // The structural form of "nothing allocates once warm": the buffers the
    // publication path owns are the same size after forty more Runs.
    assert_eq!(after.scratch_capacity, warm.scratch_capacity);
    assert_eq!(after.cached_bytes, warm.cached_bytes);
    assert_eq!(after.cached_pages, warm.cached_pages);

    // And it is one page, not two copies that happen to compare equal.
    let (early, late) = (session.history().peek(first), session.history().peek(last));
    let early = early.ok_or_else(|| io::Error::other("first tick evicted"))?;
    let late = late.ok_or_else(|| io::Error::other("last tick evicted"))?;
    let early_page = early
        .poses
        .first()
        .ok_or_else(|| io::Error::other("no pose at the first tick"))?;
    let late_page = late
        .poses
        .first()
        .ok_or_else(|| io::Error::other("no pose at the last tick"))?;
    assert!(
        Arc::ptr_eq(&early_page.tracks, &late_page.tracks),
        "two retained ticks reference one immutable page"
    );
    assert_eq!(early_page.tracks.digest(), late_page.tracks.digest());
    // The per-tick fields still move: the page is the rows, not the sample.
    assert_ne!(early_page.frame.to_bits(), late_page.frame.to_bits());
    assert_ne!(early.digest(), late.digest());
    Ok(())
}

/// The counterpart: rows that move build a page per Run, and the byte
/// accounting still charges every retained tick for the page it holds, so the
/// 128 MiB ceiling is never approached by an under-count.
#[test]
fn a_moving_pose_builds_a_page_per_run_and_is_charged_for_it() -> io::Result<()> {
    let mut session = session(Motion::Moving, 60)?;
    session.advance(6)?;
    let warm = session.publication_stats();
    session.advance(20)?;
    let after = session.publication_stats();
    assert!(
        after.pages_rotated >= warm.pages_rotated + 20,
        "a moving pose rotates a fresh page each Run"
    );
    assert_eq!(after.scratch_capacity, warm.scratch_capacity);

    let newest = session
        .history()
        .newest_tick()
        .ok_or_else(|| io::Error::other("nothing published"))?;
    let snapshot = session
        .history()
        .peek(newest)
        .ok_or_else(|| io::Error::other("tick not retained"))?;
    let pose = snapshot
        .poses
        .first()
        .ok_or_else(|| io::Error::other("no pose published"))?;
    assert!(
        snapshot.bytes() > pose.tracks.retained_bytes(),
        "the snapshot is charged for the rows it holds"
    );
    assert!(
        session.history().retained_bytes() >= snapshot.bytes(),
        "and the ring is charged for the snapshot"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Leases
// ---------------------------------------------------------------------------

/// Plan section 3: "never overwrite leased state." A page is immutable once
/// published, so a reader holding a lease reads the same rows after twenty more
/// Runs have published twenty other pages — and the digest it verifies against
/// is still the one that Run reported.
#[test]
fn a_leased_snapshot_keeps_its_pose_when_later_runs_publish() -> io::Result<()> {
    let mut session = session(Motion::Moving, 60)?;
    let mut leased_tick = Tick(0);
    let mut reported = String::new();
    for _ in 0..8 {
        let outcome = session.run()?;
        leased_tick = outcome.tick;
        reported = outcome.digest;
    }
    let lease = session
        .lease(leased_tick)
        .ok_or_else(|| io::Error::other("the published tick could not be leased"))?;
    let held: Vec<PublishedTrack> = lease
        .snapshot()
        .poses
        .first()
        .map_or_else(Vec::new, |pose| pose.tracks.to_vec());
    assert_eq!(held.len(), TRACKS);
    let held_digest = lease.snapshot().digest();
    assert_eq!(
        session
            .interpreter()
            .signal_digest(session.world().seeded_digest(held_digest.clone())),
        reported
    );

    session.advance(20)?;
    let newest = session
        .history()
        .newest_tick()
        .ok_or_else(|| io::Error::other("nothing published"))?;
    assert_ne!(newest, leased_tick, "later Runs published other ticks");
    assert_ne!(
        track_rows(&session, newest)?,
        held,
        "and those Runs moved the pose"
    );

    let after: Vec<PublishedTrack> = lease
        .snapshot()
        .poses
        .first()
        .map_or_else(Vec::new, |pose| pose.tracks.to_vec());
    assert_eq!(after, held, "the leased rows are untouched");
    assert_eq!(lease.snapshot().digest(), held_digest);
    Ok(())
}

// ---------------------------------------------------------------------------
// The digest
// ---------------------------------------------------------------------------

fn track(name: &[u8], pose: TrackPose) -> PublishedTrack {
    let mut bytes = [0u8; TRACK_NAME_BYTES];
    for (slot, byte) in bytes.iter_mut().zip(name) {
        *slot = *byte;
    }
    PublishedTrack { name: bytes, pose }
}

fn driven(value: Option<f32>) -> TrackPose {
    TrackPose {
        position: Some([1.0, 2.0, 3.0]),
        rotation: Some([0.0, 0.0, 0.0, 1.0]),
        visibility: value,
        ..TrackPose::default()
    }
}

/// The page digest carries the same *content* the per-lane walk it replaces
/// carried: every track's sixteen name bytes and every lane, with "absent" and
/// "sampled to exactly zero" still distinct — the distinction the pose store
/// exists to keep, and the one a presence mask is required for.
#[test]
fn the_page_digest_covers_the_names_and_keeps_absent_apart_from_zero() -> io::Result<()> {
    let base = PosePage::shared(vec![track(b"root", driven(Some(1.0)))]);
    let same = PosePage::shared(vec![track(b"root", driven(Some(1.0)))]);
    assert_eq!(
        base.digest(),
        same.digest(),
        "two pages with identical rows hash identically, so sharing one of them \
         cannot change a digest"
    );

    let zero = PosePage::shared(vec![track(b"root", driven(Some(0.0)))]);
    let absent = PosePage::shared(vec![track(b"root", driven(None))]);
    assert_ne!(zero.digest(), absent.digest(), "absent is not zero");
    assert_ne!(base.digest(), zero.digest(), "a lane value enters in full");

    let renamed = PosePage::shared(vec![track(b"Root", driven(Some(1.0)))]);
    assert_ne!(base.digest(), renamed.digest(), "the name enters in full");

    let negative_zero = PosePage::shared(vec![track(b"root", driven(Some(-0.0)))]);
    assert_ne!(
        zero.digest(),
        negative_zero.digest(),
        "floats enter as bit patterns, so signed zero is not normalised away"
    );

    let longer = PosePage::shared(vec![
        track(b"root", driven(Some(1.0))),
        track(b"root", driven(Some(1.0))),
    ]);
    assert_ne!(base.digest(), longer.digest(), "the row count enters");

    let morph = PosePage::shared_with_morphs(
        vec![track(b"root", driven(Some(1.0)))],
        vec![TrackMorphWrite {
            track: 0,
            channel: 2,
            target_id: 7,
            weight: 42.5,
        }],
    );
    assert_ne!(
        base.digest(),
        morph.digest(),
        "an animated morph write is part of snapshot identity"
    );
    assert_eq!(
        morph.morph_writes(),
        &[TrackMorphWrite {
            track: 0,
            channel: 2,
            target_id: 7,
            weight: 42.5,
        }]
    );
    Ok(())
}

/// The whole point of the change, stated as a test: the digest a seek publishes
/// is the digest uninterrupted execution published at that tick. It has to hold
/// across the shared representation, because a seek rebuilds every page from a
/// restored world while uninterrupted playback has been re-publishing pages it
/// already held.
#[test]
fn a_seek_reproduces_the_digest_the_uninterrupted_run_published() -> io::Result<()> {
    for motion in [Motion::Still, Motion::Moving] {
        let mut session = session(motion, 60)?;
        let mut digest_at_target = String::new();
        let target = Tick(9);
        for _ in 0..24 {
            let outcome = session.run()?;
            if outcome.tick == target {
                digest_at_target = outcome.digest.clone();
            }
        }
        assert!(
            !digest_at_target.is_empty(),
            "the target tick was published"
        );
        let report = session.seek(target, |_| false)?;
        assert_eq!(
            report.digest, digest_at_target,
            "{motion:?}: the seek reproduces the published digest"
        );
    }
    Ok(())
}

#[test]
fn the_rgba_lanes_are_appended_and_leave_an_undriven_track_hashing_the_same_bytes() -> io::Result<()>
{
    use lycoris_engine::animation_driver::TRACK_POSE_LANES;
    const {
        assert!(
            TRACK_POSE_LANES > 32,
            "the RGBA lanes are the ones past the first mask word"
        )
    };
    let rows = vec![track(b"lelf02_body", driven(Some(1.0)))];
    let plain = PosePage::shared(rows.clone());

    let mut scratch = Vec::new();
    scratch.extend_from_slice(&1u32.to_le_bytes());
    for row in &rows {
        scratch.extend_from_slice(&row.name);
        let lanes = row.pose.lanes();
        let mut mask = 0u32;
        for (bit, lane) in lanes.iter().enumerate().take(32) {
            if lane.is_some() {
                mask |= 1u32 << bit;
            }
        }
        assert!(
            lanes.iter().skip(32).all(Option::is_none),
            "this row drives no lane past the first mask word"
        );
        scratch.extend_from_slice(&mask.to_le_bytes());
        for value in lanes.into_iter().flatten() {
            scratch.extend_from_slice(&value.to_bits().to_le_bytes());
        }
    }
    let mut hasher = lycoris_core::sha256::Sha256::new();
    hasher.update(&scratch);
    assert_eq!(
        plain.digest(),
        &hasher.finish(),
        "a track with no rgba modifier lane hashes the one-word-mask encoding"
    );

    // The console's own wing tint at frame 47 of `lelf02_body`'s wing clip.
    let tinted_pose = TrackPose {
        rgba: [Some(0.215_97), Some(1.473_3), Some(0.326_14), None],
        ..driven(Some(1.0))
    };
    let tinted = PosePage::shared(vec![track(b"lelf02_body", tinted_pose)]);
    assert_ne!(
        plain.digest(),
        tinted.digest(),
        "a published rgba modifier quad enters the digest"
    );

    let ones = TrackPose {
        rgba: [Some(1.0); 4],
        ..driven(Some(1.0))
    };
    let identity = PosePage::shared(vec![track(b"lelf02_body", ones)]);
    assert_ne!(plain.digest(), identity.digest());
    Ok(())
}
