use super::*;

/// A session's voiced lines must not accumulate in the second source: only
/// the newest few bodies stay resident, and a lookup refreshes recency.
#[test]
fn recent_containers_keep_only_the_newest_bodies() {
    let mut recent = RecentContainers::default();
    for alias in 0..(RECENT_CONTAINERS as u32 + 3) {
        assert_eq!(
            recent.insert(alias, vec![alias as u8; 16]),
            &[alias as u8; 16]
        );
        assert!(recent.len() <= RECENT_CONTAINERS);
    }
    assert_eq!(recent.len(), RECENT_CONTAINERS);
    assert_eq!(recent.retained_bytes(), RECENT_CONTAINERS * 16);
    let oldest = 3;
    assert!(recent.get(0).is_none() && recent.get(2).is_none());
    // Touching the oldest body keeps it across the next insertion.
    assert_eq!(recent.get(oldest), Some(&[oldest as u8; 16][..]));
    recent.insert(100, vec![1; 8]);
    assert!(recent.contains(oldest));
    assert!(!recent.contains(oldest + 1));
    // Re-inserting a held alias replaces it rather than duplicating it.
    recent.insert(100, vec![2; 8]);
    assert_eq!(recent.len(), RECENT_CONTAINERS);
    assert_eq!(recent.get(100), Some(&[2u8; 8][..]));
}
