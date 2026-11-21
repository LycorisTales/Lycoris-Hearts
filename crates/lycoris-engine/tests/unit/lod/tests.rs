use super::*;
use crate::dynamics::IDENTITY;

const RECORD: usize = 0xa0;

fn put(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn header(magic: &[u8; 4], size: usize, next: usize) -> Vec<u8> {
    let mut bytes = vec![0; 16];
    bytes[..4].copy_from_slice(magic);
    put(&mut bytes, 4, size as u32);
    put(&mut bytes, 12, next as u32);
    bytes
}

/// One unnamed FSS tree of `(category, type, children)` entries, then one
/// `PRGL` segment holding `record` that every category-1 type-7 entry
/// references.
fn package(nodes: &[(u8, u8, Vec<u32>)], record: &[u8]) -> Vec<u8> {
    let size = 16 + nodes.len() * RECORD + 4;
    let mut tree = vec![0; size];
    put(&mut tree, 0, 2);
    put(&mut tree, 8, nodes.len() as u32);
    put(&mut tree, 12, 3);
    for (index, (category, node_type, children)) in nodes.iter().enumerate() {
        let at = 16 + index * RECORD;
        tree[at..at + 2].copy_from_slice(&(RECORD as u16).to_le_bytes());
        tree[at + 2..at + 4].copy_from_slice(&0x90_u16.to_le_bytes());
        put(&mut tree, at + 4, u32::MAX);
        if (*category, *node_type) == (1, 7) {
            put(&mut tree, at + 8, (16 + size) as u32);
        }
        tree[at + 0x0c..at + 0x0e].copy_from_slice(&(children.len() as i16).to_le_bytes());
        tree[at + 0x0e] = *category;
        tree[at + 0x0f] = *node_type;
        for (slot, child) in children.iter().enumerate() {
            put(&mut tree, at + 0x90 + 4 * slot, *child);
        }
    }
    put(&mut tree, size - 4, 1);
    let mut bytes = header(b"FSS\0", size, 16 + size);
    bytes.extend(tree);
    bytes.extend(header(b"PRGL", record.len(), 0));
    bytes.extend_from_slice(record);
    bytes
}

/// A whole `LGRP` record: count, `min[8]`, `max[8]`.
fn record(count: u32, ranges: &[(f32, f32)]) -> Vec<u8> {
    let mut bytes = vec![0; 0x44];
    put(&mut bytes, 0, count);
    for (level, (min, max)) in ranges.iter().enumerate() {
        put(&mut bytes, 4 + 4 * level, min.to_bits());
        put(&mut bytes, 0x24 + 4 * level, max.to_bits());
    }
    bytes
}

/// The package's groups, each point the group's node index on every axis.
fn parsed(scene: &[u8]) -> io::Result<Vec<LodGroup>> {
    let segments = chain::segments(scene, 8)?;
    let tree = ssf::parse(&segments[0], 256, 256)?;
    groups(&tree, &segments, scene, |index| Ok([index as f32; 3]))
}

const NEAR_FAR: [(f32, f32); 2] = [(0.5, 1.0), (0.0, 0.5)];

fn group(levels: &[&[u32]], never_shown: &[u32], point: [f32; 3]) -> LodGroup {
    LodGroup {
        node_index: 1,
        point,
        ranges: NEAR_FAR.to_vec(),
        levels: levels.iter().map(|level| level.to_vec()).collect(),
        never_shown: never_shown.to_vec(),
    }
}

/// The identity view moved `by` units deeper.
fn deeper(by: f32) -> Matrix {
    let mut view = IDENTITY;
    view[2][3] = by;
    view
}

#[test]
fn groups_walk_children_stop_at_modifiers_and_cap_at_64() -> io::Result<()> {
    let mut nodes = vec![
        (2, 2, vec![1]),
        (1, 7, vec![2, 5]),
        (0, 8, vec![3, 4]),
        (0, 1, vec![6]),
        (0, 0x40, vec![69]),
        (0, 8, Vec::new()),
    ];
    for node in 6..=68_u32 {
        let children = (node < 68).then(|| vec![node + 1]).unwrap_or_default();
        nodes.push((0, 6, children));
    }
    nodes.push((0, 1, Vec::new()));
    let groups = parsed(&package(&nodes, &record(2, &NEAR_FAR)))?;
    assert_eq!(groups.len(), 1);
    let group = &groups[0];
    assert_eq!(group.node_index, 1);
    assert_eq!(group.point, [1.0; 3]);
    assert_eq!(group.ranges, NEAR_FAR);
    // The near child's walk: itself, its leaf and the leaf's chain until the
    // 64 slots are full; the modifier stops with its child.
    let mut near = vec![2, 3];
    near.extend(6..=67);
    assert_eq!(group.levels, [near, Vec::new()]);
    assert_eq!(group.never_shown, [68, 5]);
    Ok(())
}

#[test]
fn a_short_lgrp_record_reads_the_following_scene_bytes_and_stops_at_the_end() -> io::Result<()> {
    let nodes = [(1, 7, vec![1, 2]), (0, 8, vec![]), (0, 8, vec![])];
    // Count and both minimums; the maximums lie past the record.
    let mut scene = package(&nodes, &record(2, &NEAR_FAR)[..12]);
    scene.extend([0; 0x18]);
    scene.extend(1.0_f32.to_le_bytes());
    scene.extend(0.5_f32.to_le_bytes());
    assert_eq!(parsed(&scene)?[0].ranges, NEAR_FAR);
    scene.truncate(scene.len() - 4);
    assert_eq!(parsed(&scene)?[0].ranges, [NEAR_FAR[0]]);
    // A count word past the end reads no ranges.
    let scene = package(&nodes, &[]);
    assert!(parsed(&scene)?[0].ranges.is_empty());
    assert_eq!(parsed(&scene)?[0].levels, [vec![1], vec![2]]);
    Ok(())
}

#[test]
fn the_count_is_signed_and_takes_at_most_eight_ranges() -> io::Result<()> {
    let nodes = [(1, 7, vec![1]), (0, 8, Vec::new())];
    let negative = package(&nodes, &record(u32::MAX, &NEAR_FAR));
    assert!(parsed(&negative)?[0].ranges.is_empty());
    let mut many = package(&nodes, &record(12, &NEAR_FAR));
    many.extend([0; 0x40]);
    assert_eq!(parsed(&many)?[0].ranges.len(), LGRP_LEVEL_SLOTS);
    Ok(())
}

/// Earth Valley map 20 Group01: the PRGL record holds levels `[0.5, 1.0)`
/// and `[0.0, 0.5)`. The LOD run measures the group's position, which the
/// tree moved by its first member LOD01's authored position (88.95, -1022.63,
/// 541.25): (455.78, 1237.34, -11441.96), not the authored (366.83, 2259.97,
/// -11983.21). The saved camera puts that point at view depth 628 (ratio
/// 1.02, no range matches), so level 0, the near cliff the game draws.
#[test]
fn selection_measures_the_absorbed_group_position() {
    let view: Matrix = [
        [-0.410_007_9, 0.0, 0.912_081_84, 8779.253],
        [0.285_839_6, 0.949_623_47, 0.128_493_4, 317.63],
        [-0.866_134_5, 0.313_392_5, -0.389_353_2, -3820.0837],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let point = [455.782_23, 1237.342_5, -11441.955];
    let lod = group(&[&[119], &[120]], &[], point);
    // Move the point `k` view units deeper along the view row (unit length).
    let deeper = |k: f32| {
        [
            point[0] - 0.866_134_5 * k,
            point[1] + 0.313_392_5 * k,
            point[2] - 0.389_353_2 * k,
        ]
    };
    assert_eq!(lod.select(&view, point), 0);
    // Depth 1000: ratio 0.64 matches the near level.
    assert_eq!(lod.select(&view, deeper(372.0)), 0);
    // Farther than 1280 view units the ratio falls below 0.5: the far level.
    assert_eq!(lod.select(&view, deeper(1000.0)), 1);
    // Behind the eye the ratio is 8.0; nothing matches, so level 0.
    assert_eq!(lod.select(&view, deeper(-1000.0)), 0);
    // A camera 100 units farther back: the absorbed point (depth 728) keeps
    // the near level, where the authored position (depth 1336) would already
    // have switched to the far one.
    let mut back = view;
    back[2][3] += 100.0;
    assert_eq!(lod.select(&back, point), 0);
    assert_eq!(lod.select(&back, [366.832_4, 2259.971_2, -11983.207]), 1);
}

#[test]
fn members_start_hidden_until_a_run_with_a_camera() -> io::Result<()> {
    let groups = [group(&[&[2, 4], &[3]], &[5], [0.0, 0.0, 1000.0])];
    let mut members = LodMembers::new(9, &groups)?;
    assert_eq!(members.serial(), 9);
    assert_eq!(members.hidden_nodes(), [2, 3, 4, 5]);
    assert_eq!(hidden_nodes(None, &groups), [2, 3, 4, 5]);
    assert!(initially_hidden(&groups, 5) && initially_hidden(&groups, 3));
    assert!(!initially_hidden(&groups, 1));
    members.run(&groups, None, None)?;
    assert_eq!(members.hidden_nodes(), [2, 3, 4, 5]);
    assert_eq!(members.selected(), [None]);
    Ok(())
}

#[test]
fn a_run_shows_only_the_selected_level_and_switches_on_change() -> io::Result<()> {
    let groups = [group(&[&[2, 4], &[3]], &[5], [0.0, 0.0, 1000.0])];
    let mut members = LodMembers::new(9, &groups)?;
    // Depth 1000: ratio 0.64, the near level.
    members.run(&groups, Some(&IDENTITY), None)?;
    assert_eq!(members.selected(), [Some(0)]);
    assert_eq!(members.hidden_nodes(), [3, 5]);
    assert!(!members.hidden(2) && members.hidden(3));
    // Depth 2000: ratio 0.32, the far level; the near one hides again and a
    // member past the 64 slots stays hidden.
    members.run(&groups, Some(&deeper(1000.0)), None)?;
    assert_eq!(members.selected(), [Some(1)]);
    assert_eq!(members.hidden_nodes(), [2, 4, 5]);
    assert_eq!(hidden_nodes(Some(&members), &groups), [2, 4, 5]);
    Ok(())
}

#[test]
fn a_run_without_a_camera_keeps_the_last_selection() -> io::Result<()> {
    let groups = [group(&[&[2], &[3]], &[], [0.0, 0.0, 1000.0])];
    let mut members = LodMembers::new(9, &groups)?;
    members.run(&groups, Some(&deeper(1000.0)), None)?;
    let selected = members.clone();
    members.run(&groups, None, None)?;
    assert_eq!(members, selected);
    assert_eq!(members.hidden_nodes(), [2]);
    Ok(())
}

#[test]
fn a_range_past_the_children_shows_nothing() -> io::Result<()> {
    let mut lod = group(&[&[2], &[3]], &[], [0.0, 0.0, 4000.0]);
    lod.ranges = vec![(0.5, 1.0), (0.25, 0.5), (0.0, 0.25)];
    let groups = [lod];
    let mut members = LodMembers::new(9, &groups)?;
    // Depth 4000: ratio 0.16 matches only the third range, which has no child.
    members.run(&groups, Some(&IDENTITY), None)?;
    assert_eq!(members.selected(), [Some(2)]);
    assert_eq!(members.hidden_nodes(), [2, 3]);
    // Back to depth 1000: level 0 shows, nothing was shown to hide.
    members.run(&groups, Some(&deeper(-3000.0)), None)?;
    assert_eq!(members.selected(), [Some(0)]);
    assert_eq!(members.hidden_nodes(), [3]);
    Ok(())
}

#[test]
fn nested_groups_share_the_member_bit_in_run_order() -> io::Result<()> {
    let outer = group(&[&[2, 3, 4], &[5]], &[], [0.0, 0.0, 1000.0]);
    let mut inner = group(&[&[3], &[4]], &[], [0.0, 0.0, 2000.0]);
    inner.node_index = 2;
    let groups = [outer, inner];
    let mut members = LodMembers::new(9, &groups)?;
    assert_eq!(members.hidden_nodes(), [2, 3, 4, 5]);
    // The outer group shows its near level, the inner group as one member;
    // the inner group selects its far level and never hid its near member.
    members.run(&groups, Some(&IDENTITY), None)?;
    assert_eq!(members.selected(), [Some(0), Some(1)]);
    assert_eq!(members.hidden_nodes(), [5]);
    // The outer group switches far and hides the whole inner group; the
    // inner group keeps its level and changes nothing.
    members.run(&groups, Some(&deeper(1000.0)), None)?;
    assert_eq!(members.selected(), [Some(1), Some(1)]);
    assert_eq!(members.hidden_nodes(), [2, 3, 4]);
    members.run(&groups, Some(&IDENTITY), None)?;
    assert_eq!(members.hidden_nodes(), [5]);
    Ok(())
}

#[test]
fn a_group_without_children_changes_nothing() -> io::Result<()> {
    let groups = [group(&[], &[7], [0.0, 0.0, 1000.0])];
    let mut members = LodMembers::new(9, &groups)?;
    members.run(&groups, Some(&IDENTITY), None)?;
    assert_eq!(members.selected(), [Some(0)]);
    assert_eq!(members.hidden_nodes(), [7]);
    Ok(())
}

#[test]
fn animated_points_override_the_created_point() -> io::Result<()> {
    let groups = [group(&[&[2], &[3]], &[], [0.0, 0.0, 1000.0])];
    let mut members = LodMembers::new(9, &groups)?;
    members.run(&groups, Some(&IDENTITY), Some(&[[0.0, 0.0, 2000.0]]))?;
    assert_eq!(members.selected(), [Some(1)]);
    // A group without a sampled point measures its created one.
    members.run(&groups, Some(&IDENTITY), Some(&[]))?;
    assert_eq!(members.selected(), [Some(0)]);
    assert_eq!(members.hidden_nodes(), [3]);
    Ok(())
}

#[test]
fn a_state_for_another_group_count_starts_again_and_folds_its_digest() -> io::Result<()> {
    let one = [group(&[&[2], &[3]], &[], [0.0, 0.0, 1000.0])];
    let mut members = LodMembers::new(9, &one)?;
    members.run(&one, Some(&IDENTITY), None)?;
    let mut words = Vec::new();
    members.fold_digest(&mut |word| words.push(word));
    assert_eq!(words, [0, 1, 3]);
    // Depth 500 under the deeper view: ratio 1.28, no range, level 0.
    let mut second = group(&[&[5]], &[], [0.0, 0.0, -500.0]);
    second.node_index = 4;
    let two = [one[0].clone(), second];
    members.run(&two, None, None)?;
    assert_eq!(members.selected(), [Some(0)]);
    members.run(&two, Some(&deeper(1000.0)), None)?;
    assert_eq!(members.serial(), 9);
    assert_eq!(members.selected(), [Some(1), Some(0)]);
    assert_eq!(members.hidden_nodes(), [2]);
    words.clear();
    members.fold_digest(&mut |word| words.push(word));
    assert_eq!(words, [1, 0, 1, 2]);
    assert!(members.retained_bytes() >= 3 * std::mem::size_of::<u32>());
    Ok(())
}
