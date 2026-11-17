use super::*;
use lycoris_engine::particles::parameters;

/// One FSS entry of a synthetic scene.
#[derive(Clone)]
pub(crate) struct Entry {
    pub(crate) name: &'static str,
    pub(crate) category: u8,
    pub(crate) node_type: u8,
    pub(crate) parent: i32,
    /// Record `+0x14`.
    pub(crate) flags: u16,
    /// Record `+0x1C`.
    pub(crate) attributes: u32,
    pub(crate) stored: f32,
    pub(crate) children: Vec<u32>,
    /// The emitter's LCTP fields: together, partner entry and follow-node.
    pub(crate) emitter: Option<(bool, i32, bool)>,
}

impl Entry {
    pub(crate) fn new(name: &'static str, category: u8, node_type: u8, parent: i32) -> Self {
        Self {
            name,
            category,
            node_type,
            parent,
            flags: 0,
            attributes: 0,
            stored: 1.0,
            children: Vec::new(),
            emitter: None,
        }
    }
}

const RECORD: usize = 0xb0;

pub(crate) fn put(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn segment(magic: &[u8; 4], payload: Vec<u8>, last: bool) -> Vec<u8> {
    let mut bytes = vec![0; 16];
    bytes[..4].copy_from_slice(magic);
    put(&mut bytes, 4, payload.len() as u32);
    if !last {
        put(&mut bytes, 12, payload.len() as u32 + 16);
    }
    bytes.extend(payload);
    bytes
}

/// One named FSS tree, then one LCTP segment per emitter entry.
pub(crate) fn scene(entries: &[Entry]) -> Vec<u8> {
    let emitters = entries
        .iter()
        .filter(|entry| entry.emitter.is_some())
        .count();
    let tree_bytes = 32 + entries.len() * RECORD + 4;
    let lctp_bytes = 16 + parameters::PAYLOAD_BYTES;
    let mut tree = vec![0; tree_bytes - 16];
    // Opcode 2: flags (names follow each record) and the entry count, then
    // opcode 3 and the records, then opcode 1.
    put(&mut tree, 0, 2);
    put(&mut tree, 4, 1);
    put(&mut tree, 8, entries.len() as u32);
    put(&mut tree, 12, 3);
    let mut lctp = 0;
    for (index, entry) in entries.iter().enumerate() {
        let at = 16 + index * RECORD;
        tree[at..at + 2].copy_from_slice(&(RECORD as u16).to_le_bytes());
        tree[at + 2..at + 4].copy_from_slice(&0x90_u16.to_le_bytes());
        put(&mut tree, at + 4, entry.parent as u32);
        if entry.emitter.is_some() {
            put(&mut tree, at + 8, (tree_bytes + lctp * lctp_bytes) as u32);
            lctp += 1;
        }
        let count = entry.children.len() as i16;
        tree[at + 0x0c..at + 0x0e].copy_from_slice(&count.to_le_bytes());
        tree[at + 0x0e] = entry.category;
        tree[at + 0x0f] = entry.node_type;
        tree[at + 0x14..at + 0x16].copy_from_slice(&entry.flags.to_le_bytes());
        put(&mut tree, at + 0x1c, entry.attributes);
        put(&mut tree, at + 0x20, entry.stored.to_bits());
        for offset in [0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
            put(&mut tree, at + offset, 1.0_f32.to_bits());
        }
        put(
            &mut tree,
            at + 0x84,
            entry.name.bytes().map(u32::from).sum(),
        );
        tree[at + 0x90..at + 0x90 + entry.name.len()].copy_from_slice(entry.name.as_bytes());
        for (slot, child) in entry.children.iter().enumerate() {
            put(&mut tree, at + 0xa0 + slot * 4, *child);
        }
    }
    let end = tree.len() - 4;
    put(&mut tree, end, 1);
    let mut bytes = segment(b"FSS\0", tree, emitters == 0);
    let mut left = emitters;
    for (together, partner, follow) in entries.iter().filter_map(|entry| entry.emitter) {
        let mut payload = vec![0; parameters::PAYLOAD_BYTES];
        payload[parameters::offsets::VERSION] = parameters::VERSION;
        put(&mut payload, parameters::offsets::POOL_SIZE, 4);
        payload[parameters::offsets::TOGETHER] = u8::from(together);
        put(
            &mut payload,
            parameters::offsets::PARTNER_NODE,
            partner as u32,
        );
        payload[parameters::offsets::FOLLOW_NODE] = u8::from(follow);
        left -= 1;
        bytes.extend(segment(b"LCTP", payload, left == 0));
    }
    bytes
}

/// An RLF2 file of empty groups, each `(flags, id)`.
pub(crate) fn terrain(groups: &[(u16, u8)]) -> Vec<u8> {
    let end = 16 + groups.len() * 48;
    let mut bytes = vec![0; end];
    bytes[..4].copy_from_slice(b"RLF2");
    bytes[4] = groups.len() as u8;
    put(&mut bytes, 8, end as u32);
    for (index, (flags, id)) in groups.iter().enumerate() {
        let at = 16 + index * 48;
        bytes[at..at + 2].copy_from_slice(&flags.to_le_bytes());
        bytes[at + 2] = *id;
    }
    bytes
}

/// One SAF track named `track`: scalar channels `(type, value)` keyed at
/// frame 0, then a runtime parent link to `link` when given.
pub(crate) fn animation(track: &str, scalars: &[(i16, f32)], link: Option<&str>) -> Vec<u8> {
    let mut body = vec![0; 0x20];
    body[..track.len()].copy_from_slice(track.as_bytes());
    let channels = scalars.len() + usize::from(link.is_some());
    body[0x14..0x16].copy_from_slice(&(channels as i16).to_le_bytes());
    for &(type_id, value) in scalars {
        let mut channel = vec![0; 0x10];
        channel[4..6].copy_from_slice(&type_id.to_le_bytes());
        channel[6..8].copy_from_slice(&1_i16.to_le_bytes());
        put(&mut channel, 8, 0x18);
        channel.extend_from_slice(&0.0_f32.to_le_bytes());
        channel.extend_from_slice(&value.to_le_bytes());
        body.extend(channel);
    }
    if let Some(link) = link {
        let mut channel = vec![0; 0x10];
        channel[4..6].copy_from_slice(&26_i16.to_le_bytes());
        channel[6..8].copy_from_slice(&1_i16.to_le_bytes());
        put(&mut channel, 8, 0x10 + 20);
        channel[0x0d] = 1;
        channel.extend_from_slice(&0.0_f32.to_le_bytes());
        let mut name = [0u8; 16];
        name[..link.len()].copy_from_slice(link.as_bytes());
        channel.extend_from_slice(&name);
        body.extend(channel);
    }
    let mut header = vec![0; 0x24];
    put(&mut header, 0, 1);
    put(&mut header, 4, channels as u32);
    put(&mut header, 8, lycoris_formats::fas::HFAS_VERSION);
    put(&mut header, 12, 99.0_f32.to_bits());
    put(&mut header, 0x20, 16);
    let mut bytes = segment(b"FAS\0", body, false);
    bytes.extend(segment(b"HFAS", header, true));
    bytes
}

fn build(entries: &[Entry], groups: &[(u16, u8)]) -> io::Result<PreparedVisibilityTree> {
    let scene = scene(entries);
    let terrain = terrain(groups);
    visibility_tree(&scene, Some(&terrain))?
        .ok_or_else(|| io::Error::other("the scene has no tree"))
}

#[test]
fn the_builder_reads_presence_parents_inherit_gates_and_stored_values() -> io::Result<()> {
    let mut mesh = Entry::new("MESH", 0, 1, 0);
    mesh.flags = 0x200;
    mesh.attributes = 8;
    mesh.stored = 0.0;
    mesh.children = vec![2];
    let mut dummy = Entry::new("DUMMY", 0, 6, 1);
    dummy.flags = 0x200;
    dummy.attributes = 8;
    dummy.stored = 0.25;
    let mut orphan = Entry::new("ORPHAN", 0, 2, 3);
    orphan.flags = 0x200;
    let mut light = Entry::new("LIGHT", 1, 4, 0);
    light.attributes = 8;
    light.stored = 0.0;
    let prepared = build(
        &[
            Entry::new("Root", 3, 0, -1),
            mesh,
            dummy,
            Entry::new("GONE", 0, 4, 0),
            orphan,
            light,
        ],
        &[],
    )?;
    assert_eq!(prepared.tree_offset(), 0);
    assert_eq!(prepared.nodes(), 6);
    let objects = prepared.tree().objects();
    let present: Vec<bool> = objects.iter().map(|object| object.present).collect();
    assert_eq!(present, [true, true, true, false, true, true]);
    assert_eq!(objects[1].name(), b"MESH");
    assert_eq!(objects[1].parent, Some(0));
    assert!(objects[1].inherits && objects[1].gated);
    assert_eq!(objects[1].stored, 0.0);
    assert_eq!(objects[1].child_count, 1);
    assert_eq!(objects[1].children, [2]);
    assert_eq!(objects[2].parent, Some(1));
    assert!(objects[2].gated);
    assert_eq!(objects[2].stored, 0.25);
    // A parent with no object is no parent.
    assert_eq!(objects[4].parent, None);
    assert!(objects[4].inherits);
    // Category 1 stores no visibility and takes no gate.
    assert_eq!(objects[5].stored, 1.0);
    assert!(!objects[5].gated);
    assert_eq!(prepared.tree().base(1), Some((0.0, true)));
    Ok(())
}

#[test]
fn renderer_is_only_meshes_and_lod_members() -> io::Result<()> {
    let entries = [
        Entry::new("A", 0, 1, -1),
        Entry::new("B", 0, 8, -1),
        Entry::new("C", 0, 9, -1),
        Entry::new("D", 0, 6, -1),
        Entry::new("E", 0, 2, -1),
        Entry::new("F", 2, 1, -1),
        Entry::new("G", 1, 1, -1),
    ];
    let prepared = build(&entries, &[])?;
    let renderers: Vec<bool> = prepared
        .tree()
        .objects()
        .iter()
        .map(|object| object.renderer)
        .collect();
    assert_eq!(renderers, [true, true, false, false, false, true, false]);
    Ok(())
}

#[test]
fn groups_attach_the_first_present_rlf_name_and_seed_it() -> io::Result<()> {
    let mut camera = Entry::new("RLF_Camera10x", 0, 1, 0);
    camera.attributes = 8;
    let prepared = build(
        &[
            Entry::new("Root", 3, 0, -1),
            Entry::new("RLF_Event03", 0, 4, 0),
            Entry::new("RLF_Event03", 0, 2, 0),
            camera,
            Entry::new("RLF_Zone01", 0, 2, 0),
        ],
        &[(1, 3), (2 | 0x8000, 10), (5, 1), (3, 1)],
    )?;
    let tree = prepared.tree();
    let groups = tree.groups();
    assert_eq!((groups[0].kind, groups[0].node), (1, Some(2)));
    assert_eq!((groups[1].kind, groups[1].node), (2, Some(3)));
    assert!(groups[1].authored_hidden);
    // Kinds 4..7 name no RLF object.
    assert_eq!((groups[2].kind, groups[2].node), (5, None));
    assert_eq!(groups[3].node, Some(4));
    for (node, seeded) in [(1, false), (2, true), (3, true), (4, true)] {
        assert_eq!(tree.seeded(node), seeded, "node {node}");
    }
    // The gated camera mesh stored at 1 is seeded hidden.
    assert_eq!(tree.base(3), Some((0.0, true)));
    assert!(!tree.quiet(&lycoris_engine::background::ObjectVisibility::default(), 1));
    Ok(())
}

#[test]
fn an_emitter_takes_partner_follow_and_gate_from_its_record() -> io::Result<()> {
    let emitter = |name, link: Option<(bool, i32, bool)>| {
        let mut entry = Entry::new(name, 0, 0x0a, 0);
        entry.emitter = link;
        entry
    };
    let mut owner = emitter("P_OWNER", Some((false, -1, true)));
    owner.flags = 0x200;
    owner.attributes = 8;
    let prepared = build(
        &[
            Entry::new("Root", 3, 0, -1),
            owner,
            // A sibling partner, not the tree parent.
            emitter("P_SHARE", Some((true, 1, false))),
            // An earlier together partner gives the engine it was given.
            emitter("P_CHAIN", Some((true, 2, false))),
            // A later together partner has none yet.
            emitter("P_LATER", Some((true, 5, false))),
            emitter("P_LAST", Some((true, 1, false))),
            emitter("P_BARE", None),
            emitter("P_SOLO", Some((false, -1, false))),
        ],
        &[],
    )?;
    let tree = prepared.tree();
    let objects = tree.objects();
    assert_eq!(
        objects[1].emitter,
        Some(VisibilityEmitter {
            together: false,
            partner: None,
            engine: Some(VisibilityEngine {
                parent: Some(0),
                inherits: true,
                gated: true,
            }),
        })
    );
    assert!(objects[1].gated);
    let partners: Vec<Option<u32>> = objects[2..6]
        .iter()
        .map(|object| object.emitter.and_then(|emitter| emitter.partner))
        .collect();
    assert_eq!(partners, [Some(1), Some(1), None, Some(1)]);
    assert_eq!(tree.engine_node(2), Some(1));
    assert_eq!(tree.engine_node(4), None);
    // An entry with no LCTP makes no emitter.
    assert!(!objects[6].present);
    assert_eq!(objects[6].emitter, None);
    assert_eq!(
        objects[7].emitter.and_then(|emitter| emitter.engine),
        Some(VisibilityEngine {
            parent: None,
            inherits: false,
            gated: false,
        })
    );
    Ok(())
}

#[test]
fn visibility_inputs_take_the_last_scalar_and_named_links() -> io::Result<()> {
    // Dummies: a type-2 light would need its own TGIL segment.
    let source = scene(&[
        Entry::new("Root", 3, 0, -1),
        Entry::new("LINKED", 0, 6, 0),
        Entry::new("KID", 0, 6, 0),
    ]);
    let saf = animation("KID", &[(23, 0.25), (23, 0.75), (10, 5.0)], Some("LINKED"));
    let nodes = Nodes::prepare(&source, Some(&saf))?
        .ok_or_else(|| io::Error::other("the scene has no tree"))?;
    let mut state = BackgroundPoseState::default();
    let inputs = nodes.visibility_inputs(&mut None, 241, Some(0.0), 0.0, &[], &mut state)?;
    assert_eq!(inputs.sampled, [None, None, Some(0.75)]);
    assert_eq!(inputs.links, [None, None, Some(1)]);
    assert!(inputs.rates.is_empty());
    // A static map has neither.
    let still =
        Nodes::prepare(&source, None)?.ok_or_else(|| io::Error::other("the scene has no tree"))?;
    let inputs = still.visibility_inputs(&mut None, 241, Some(0.0), 0.0, &[], &mut state)?;
    assert_eq!(inputs, VisibilityInputs::default());
    Ok(())
}

/// `scene` with one more segment after its last, `magic` over `payload`,
/// which `node`'s record references.
fn with_segment(mut scene: Vec<u8>, node: usize, magic: &[u8; 4], payload: Vec<u8>) -> Vec<u8> {
    let mut last = 0;
    loop {
        let link = &scene[last + 12..last + 16];
        let next = u32::from_le_bytes([link[0], link[1], link[2], link[3]]) as usize;
        if next == 0 {
            break;
        }
        last += next;
    }
    let offset = scene.len();
    put(&mut scene, last + 12, (offset - last) as u32);
    put(&mut scene, 32 + node * RECORD + 8, offset as u32);
    scene.extend(segment(magic, payload, true));
    scene
}

/// Writes `node`'s authored position.
fn place(scene: &mut [u8], node: usize, position: [f32; 3]) {
    for (axis, value) in position.into_iter().enumerate() {
        put(scene, 32 + node * RECORD + 0x34 + 4 * axis, value.to_bits());
    }
}

fn with_children(mut entry: Entry, children: &[u32]) -> Entry {
    entry.children = children.to_vec();
    entry
}

/// An `LGRP` record: count 2, levels `[0.5, 1.0)` and `[0.0, 0.5)`.
fn lgrp() -> Vec<u8> {
    let mut record = vec![0; 0x44];
    put(&mut record, 0, 2);
    put(&mut record, 4, 0.5_f32.to_bits());
    put(&mut record, 0x24, 1.0_f32.to_bits());
    put(&mut record, 0x28, 0.5_f32.to_bits());
    record
}

#[test]
fn a_lod_group_reaches_the_tree_with_ranges_levels_point_and_cap() -> io::Result<()> {
    let mut entries = vec![
        with_children(Entry::new("Root", 3, 0, -1), &[1]),
        with_children(Entry::new("GROUP", 1, 7, 0), &[2, 5]),
        with_children(Entry::new("NEAR", 0, 8, 1), &[3, 4]),
        with_children(Entry::new("LEAF", 0, 1, 2), &[6]),
        Entry::new("MOD", 0, 0x40, 2),
        Entry::new("FAR", 0, 8, 1),
    ];
    // A chain under the near level's leaf, one node past the 64 slots.
    for node in 6..=68_u32 {
        let entry = Entry::new("M", 0, 6, if node == 6 { 3 } else { node as i32 - 1 });
        let children: Vec<u32> = (node < 68).then(|| vec![node + 1]).unwrap_or_default();
        entries.push(with_children(entry, &children));
    }
    let mut source = with_segment(scene(&entries), 1, b"PRGL", lgrp());
    place(&mut source, 1, [10.0, 20.0, 30.0]);
    place(&mut source, 2, [1.0, 2.0, 3.0]);
    let prepared =
        visibility_tree(&source, None)?.ok_or_else(|| io::Error::other("the scene has no tree"))?;
    let groups = prepared.tree().lod_groups();
    assert_eq!(groups.len(), 1);
    let group = &groups[0];
    assert_eq!(group.node_index, 1);
    // The group's authored position plus its first member's.
    assert_eq!(group.point, [11.0, 22.0, 33.0]);
    assert_eq!(group.ranges, [(0.5, 1.0), (0.0, 0.5)]);
    // The walk recurses into the leaf's chain and stops at the modifier.
    let mut near = vec![2, 3];
    near.extend(6..=67);
    assert_eq!(group.levels, [near, Vec::new()]);
    assert_eq!(group.never_shown, [68, 5]);
    Ok(())
}

#[test]
fn a_scene_without_lod_groups_builds_none() -> io::Result<()> {
    // A group node whose segment is no `PRGL` record makes no group.
    let entries = [
        with_children(Entry::new("Root", 3, 0, -1), &[1]),
        with_children(Entry::new("GROUP", 1, 7, 0), &[2]),
        Entry::new("NEAR", 0, 8, 1),
    ];
    let prepared = build(&entries, &[])?;
    assert!(prepared.tree().lod_groups().is_empty());
    Ok(())
}

#[test]
fn positions_come_only_for_position_tracked_nodes() -> io::Result<()> {
    let source = scene(&[
        Entry::new("Root", 3, 0, -1),
        with_children(Entry::new("GROUP", 1, 7, 0), &[2]),
        Entry::new("NEAR", 0, 8, 1),
        Entry::new("OTHER", 0, 6, 0),
    ]);
    let saf = animation("GROUP", &[(10, 5.0)], None);
    let nodes = Nodes::prepare(&source, Some(&saf))?
        .ok_or_else(|| io::Error::other("the scene has no tree"))?;
    let mut state = BackgroundPoseState::default();
    let mut positions = |nodes: &Nodes, list: &[u32]| {
        nodes.object_positions(&mut None, 20, list, Some(0.0), 0.0, &[], &mut state)
    };
    // No listed node has a position track: no sampling, no answer.
    assert_eq!(positions(&nodes, &[3])?, None);
    assert_eq!(
        positions(&nodes, &[1, 3])?,
        Some(vec![[5.0, 0.0, 0.0], [0.0, 0.0, 0.0]])
    );
    // A static map has no animation to move a group.
    let still =
        Nodes::prepare(&source, None)?.ok_or_else(|| io::Error::other("the scene has no tree"))?;
    assert_eq!(positions(&still, &[1])?, None);
    Ok(())
}
