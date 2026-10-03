use super::*;

#[test]
fn explicit_fallback_is_preview_only_and_recurrence_is_bounded() {
    let mut journal = PreviewLimitations::default();
    let fault = UnsupportedBehavior::new("MA01", "actor 1 variant 0 detach vibration", 11401);
    assert!(
        journal
            .encounter(
                AccuracyPolicy::Strict,
                fault.clone(),
                Some(320),
                "skip unowned motor cleanup"
            )
            .is_err()
    );
    assert!(journal.counts().is_empty());
    let mut emitted = 0;
    for _ in 0..1000 {
        if let Some(line) = journal
            .encounter(
                AccuracyPolicy::Preview,
                fault.clone(),
                Some(320),
                "skip unowned motor cleanup",
            )
            .unwrap()
        {
            assert!(line.contains("qualification=preview-fallback-not-engine-accurate"));
            assert!(line.contains("map=Some(320)"));
            emitted += 1;
        }
    }
    assert_eq!(emitted, 10);
    assert_eq!(journal.counts().values().copied().sum::<u64>(), 1000);
    assert!(
        journal
            .encounter(
                AccuracyPolicy::Preview,
                UnsupportedBehavior::new("CB10c", "unowned background store", 11402),
                Some(320),
                "record the unsupported store without applying it"
            )
            .unwrap()
            .is_some()
    );
}

#[test]
fn semantic_refusal_uses_the_same_preview_journal_and_strict_latch() {
    use crate::world::{PlaybackPolicy, World};
    for policy in [AccuracyPolicy::Preview, AccuracyPolicy::Strict] {
        let mut world = World::new(
            lycoris_core::GameBuild::Usa,
            PlaybackPolicy {
                accuracy: policy,
                ..Default::default()
            },
        );
        for _ in 0..32 {
            world.refuse_accuracy("SC21", "unsupported lifecycle owner");
        }
        assert_eq!(
            world.preview_limitations.counts().values().sum::<u64>(),
            if policy == AccuracyPolicy::Preview {
                32
            } else {
                0
            }
        );
        assert_eq!(
            world.accuracy_fault.is_some(),
            policy == AccuracyPolicy::Strict
        );
    }
}

#[test]
fn overflow_counter_reports_its_shared_scope_without_relabeling_existing_forms() {
    let mut journal = PreviewLimitations::default();
    for index in 0..1024 {
        journal
            .encounter(
                AccuracyPolicy::Preview,
                UnsupportedBehavior::new("SC17", format!("distinct condition {index}"), 1),
                Some(754),
                "hold unsupported query",
            )
            .unwrap();
    }
    for (form, expected) in [("new condition A", 1), ("new condition B", 2)] {
        let line = journal
            .encounter(
                AccuracyPolicy::Preview,
                UnsupportedBehavior::new("SC17", form, 2),
                Some(754),
                "hold unsupported query",
            )
            .unwrap()
            .unwrap();
        assert!(line.contains(&format!("count={expected} counter_scope=shared_overflow")));
        assert!(line.contains(&format!("reason={form} continuation=")));
    }
    let existing = journal
        .encounter(
            AccuracyPolicy::Preview,
            UnsupportedBehavior::new("SC17", "distinct condition 0", 3),
            Some(754),
            "hold unsupported query",
        )
        .unwrap()
        .unwrap();
    assert!(existing.contains("count=2 counter_scope=form"));
    assert_eq!(journal.counts().len(), 1025);
}
