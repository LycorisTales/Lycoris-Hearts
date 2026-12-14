use super::*;
use crate::camera_runtime::r5900;

const DRAW: [i32; 2] = [576, 416];

/// A camera at the origin looking down +z with the game's depth words.
fn projection() -> ScreenProjection {
    let (near, far) = (10.0, 100_000.0);
    let terms = screen_depth_terms(
        near,
        far,
        crate::depth_of_field::Z_AT_FAR_3CC,
        crate::depth_of_field::Z_AT_NEAR_3D0,
    )
    .unwrap_or((0.0, 1.0));
    ScreenProjection {
        eye: [0.0, 0.0, 0.0],
        axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        centre: [2048.0, 2048.0],
        scale: [500.0, 500.0],
        near,
        far,
        terms,
    }
}

/// A wide quad in the plane z = `distance`, square to the view.
fn wall(distance: f32) -> Surface {
    quad([-1000.0, -1000.0], [1000.0, 1000.0], distance)
}

fn quad(low: [f32; 2], high: [f32; 2], z: f32) -> Surface {
    let corners = [
        [low[0], low[1], z],
        [high[0], low[1], z],
        [high[0], high[1], z],
        [low[0], high[1], z],
    ];
    Surface::from_triangles(vec![
        [corners[0], corners[1], corners[2]],
        [corners[0], corners[2], corners[3]],
    ])
}

fn enabled(points: u8) -> AutoFocus {
    let mut auto_focus = AutoFocus::default();
    auto_focus.manage(ManagerInputs {
        dof_3e0: true,
        byte_3df: 0x3f,
        points_3db: points,
        step_3c8: DEFAULT_STEP_3C8,
    });
    auto_focus
}

#[test]
fn screen_terms_reach_the_depth_words_at_the_planes() {
    let terms = projection().terms;
    assert_eq!(gs_depth(terms, 100_000.0), 0);
    let near = gs_depth(terms, 10.0);
    assert!((15_728_636..=15_728_640).contains(&near), "{near}");
}

#[test]
fn a_plane_at_the_focus_point_snaps_the_focus_to_its_distance() {
    let projection = projection();
    let surfaces = [wall(990.0)];
    // The ray parameter carries the triangle test's rounding: within one Z.
    let expected_z = request_depth(&projection, DRAW, 1, &surfaces).unwrap();
    assert!(expected_z.abs_diff(gs_depth(projection.terms, 990.0)) <= 1);
    let mut auto_focus = enabled(1);
    assert!(auto_focus.enabled && auto_focus.skip && auto_focus.snap);
    // A new auto focus: the first run only requests.
    let request = |points| request_depth(&projection, DRAW, points, &surfaces);
    assert_eq!(auto_focus.run(request, Some(projection.terms), 1.0), None);
    let written = auto_focus.run(request, Some(projection.terms), 1.0);
    let expected = distance_from_depth(projection.terms, expected_z);
    assert_eq!(written, Some(expected));
    assert!((expected - 990.0).abs() < 0.5, "{expected}");
    assert_eq!(auto_focus.velocity, 0.0);
    assert!(!auto_focus.snap);
}

#[test]
fn nothing_at_the_focus_point_reads_the_cleared_far_plane() {
    let projection = projection();
    // The wall is off to the side of every block: 160 pixels at z 1000 is
    // 320 units, the outer points at most 164 pixels out.
    let aside = quad([5000.0, -1000.0], [7000.0, 1000.0], 990.0);
    let surfaces = [aside];
    // The default clear sets Z to 0; no draw raises it.
    assert_eq!(request_depth(&projection, DRAW, 5, &surfaces), Some(0));
    let mut auto_focus = enabled(1);
    let request = |points| request_depth(&projection, DRAW, points, &surfaces);
    assert_eq!(auto_focus.run(request, Some(projection.terms), 1.0), None);
    // Z 0 through the inverse screen matrix is the far plane (100000), which
    // the run clamps to 50000.
    assert_eq!(
        auto_focus.run(request, Some(projection.terms), 1.0),
        Some(DISTANCE_CEILING)
    );
    assert!(!auto_focus.snap);
}

#[test]
fn the_largest_z_over_the_blocks_is_the_nearest_surface() {
    let projection = projection();
    // A near pillar under the +160 point only (screen x 2204..2211 is view x
    // 0.312..0.326 per unit depth, 150..157 units at z 480).
    let pillar = quad([140.0, -1000.0], [180.0, 1000.0], 480.0);
    let surfaces = [wall(990.0), pillar];
    let one = request_depth(&projection, DRAW, 1, &surfaces);
    let two = request_depth(&projection, DRAW, 2, &surfaces);
    assert_eq!(one, request_depth(&projection, DRAW, 1, &[wall(990.0)]));
    assert!(two > one, "{two:?} {one:?}");
}

#[test]
fn no_points_read_no_block() {
    let projection = projection();
    assert_eq!(request_depth(&projection, DRAW, 0, &[wall(990.0)]), Some(0));
    // Z 0 is the far plane, past the 50000 ceiling.
    let mut auto_focus = AutoFocus {
        exists: true,
        enabled: true,
        skip: false,
        readback: Some(0),
        ..AutoFocus::default()
    };
    let written = auto_focus.run(|_| Some(0), Some(projection.terms), 1.0);
    assert_eq!(written, Some(DISTANCE_CEILING));
}

#[test]
fn the_target_is_clamped_to_zero_and_the_ceiling() {
    let mut auto_focus = AutoFocus {
        exists: true,
        enabled: true,
        skip: false,
        readback: Some(0),
        ..AutoFocus::default()
    };
    // b / (0 - a) = 1000 / -100.
    assert_eq!(
        auto_focus.run(|_| Some(5), Some((100.0, 1000.0)), 1.0),
        Some(0.0)
    );
    // Z == a: the divide by zero gives +MAX.
    auto_focus.snap = true;
    assert_eq!(
        auto_focus.run(|_| None, Some((5.0, 1.0)), 1.0),
        Some(DISTANCE_CEILING)
    );
}

fn measuring(current: f32, velocity: f32, target_z: u32) -> AutoFocus {
    AutoFocus {
        exists: true,
        enabled: true,
        skip: false,
        snap: false,
        current,
        velocity,
        readback: Some(target_z),
        ..AutoFocus::default()
    }
}

#[test]
fn held_focus_samples_depth_and_accelerates_without_travel() {
    let terms = projection().terms;
    let z = gs_depth(terms, 2000.);
    let mut focus = measuring(1000., 0., z);
    assert_eq!(focus.run(|_| Some(7), Some(terms), 0.), Some(1000.));
    assert_eq!(focus.velocity, 10.);
    assert_eq!(focus.readback, Some(7));
}

#[test]
fn a_far_target_accelerates_by_the_step_each_run() {
    let terms = projection().terms;
    let z = gs_depth(terms, 2000.0);
    let target = distance_from_depth(terms, z);
    let mut auto_focus = measuring(1000.0, 0.0, z);
    let dt = r5900::div(1.0, 60.0);
    let mut expected = 1000.0;
    for run in 1..=3u8 {
        let velocity = 10.0 * f32::from(run);
        expected = r5900::add(expected, r5900::mul(60.0, r5900::mul(velocity, dt)));
        assert_eq!(
            auto_focus.run(|_| Some(z), Some(terms), 1.0),
            Some(expected)
        );
        assert_eq!(auto_focus.velocity, velocity);
    }
    assert!(expected < target);
}

#[test]
fn a_negative_velocity_closing_too_fast_is_braked() {
    let terms = projection().terms;
    let z = gs_depth(terms, 995.0);
    let target = distance_from_depth(terms, z);
    // |c - t| about 5 < 2 * 100.
    let mut auto_focus = measuring(1000.0, -100.0, z);
    auto_focus.run(|_| Some(z), Some(terms), 0.01);
    assert_eq!(auto_focus.velocity, -90.0);
    let moved = r5900::add(
        1000.0,
        r5900::mul(60.0, r5900::mul(-90.0, r5900::div(0.01, 60.0))),
    );
    assert_eq!(auto_focus.current, moved);
    assert!(moved > target);
}

#[test]
fn passing_the_target_stops_on_it() {
    let terms = projection().terms;
    let z = gs_depth(terms, 1005.0);
    let target = distance_from_depth(terms, z);
    // A positive velocity inside the braking gap is kept, then the
    // integration passes the target and snaps onto it.
    let mut auto_focus = measuring(1000.0, 100.0, z);
    assert_eq!(auto_focus.run(|_| Some(z), Some(terms), 1.0), Some(target));
    assert_eq!(auto_focus.velocity, 0.0);
}

#[test]
fn speed_at_the_ceiling_is_not_raised() {
    let terms = projection().terms;
    let z = gs_depth(terms, 40_000.0);
    let mut auto_focus = measuring(20.0, VELOCITY_CEILING, z);
    auto_focus.run(|_| Some(z), Some(terms), 0.001);
    assert_eq!(auto_focus.velocity, VELOCITY_CEILING);
}

#[test]
fn a_clear_3df_never_creates_or_runs_the_object() {
    let mut auto_focus = AutoFocus::default();
    for dof_3e0 in [false, true] {
        assert!(!auto_focus.manage(ManagerInputs {
            dof_3e0,
            byte_3df: 0,
            points_3db: DEFAULT_POINTS_3DB,
            step_3c8: DEFAULT_STEP_3C8,
        }));
    }
    let mut asked = false;
    let written = auto_focus.run(
        |_| {
            asked = true;
            Some(0)
        },
        Some(projection().terms),
        1.0,
    );
    assert_eq!(written, None);
    assert!(!asked);
    assert_eq!(auto_focus, AutoFocus::default());
}

#[test]
fn the_object_keeps_running_while_the_depth_of_field_is_off() {
    let mut auto_focus = enabled(DEFAULT_POINTS_3DB);
    assert_eq!(auto_focus.points, 3);
    assert_eq!(auto_focus.step, DEFAULT_STEP_3C8);
    auto_focus.manage(ManagerInputs {
        dof_3e0: false,
        byte_3df: 0,
        points_3db: 1,
        step_3c8: 99.0,
    });
    assert!(auto_focus.enabled);
    assert_eq!(auto_focus.points, 3);
    auto_focus.manage(ManagerInputs {
        dof_3e0: true,
        byte_3df: 0,
        points_3db: 1,
        step_3c8: 99.0,
    });
    assert!(!auto_focus.enabled);
}

#[test]
fn a_point_count_past_the_slots_is_reported() {
    let mut auto_focus = AutoFocus::default();
    let overflow = auto_focus.manage(ManagerInputs {
        dof_3e0: true,
        byte_3df: 1,
        points_3db: 0x3f,
        step_3c8: DEFAULT_STEP_3C8,
    });
    assert!(overflow);
    assert_eq!(auto_focus.points, 63);
    assert!(auto_focus.skip);
}

#[test]
fn a_lens_the_object_did_not_write_publishes_its_own_focus() {
    let mut lens = crate::camera_runtime::CameraLens::default();
    lens.distance_244 = 321.0;
    lens.manager_3e0 = true;
    let focus = crate::depth_of_field::FocusDepthState::from_lens(&lens, 1.0, 1.0);
    assert_eq!(focus.focus_distance, 321.0);
    lens.dof_focus_244 = Some(123.0);
    let focus = crate::depth_of_field::FocusDepthState::from_lens(&lens, 1.0, 1.0);
    assert_eq!(focus.focus_distance, 123.0);
}

#[test]
fn a_triangle_is_hit_from_either_side_at_its_view_depth() {
    let triangle = [
        [-10.0, -10.0, 500.0],
        [10.0, -10.0, 500.0],
        [0.0, 10.0, 500.0],
    ];
    let mirrored = [triangle[0], triangle[2], triangle[1]];
    for triangle in [triangle, mirrored] {
        let t = depth::ray_triangle([0.0; 3], [0.0, 0.0, 1.0], &triangle).unwrap();
        assert!((t - 500.0).abs() < 1e-3, "{t}");
    }
    assert_eq!(
        depth::ray_triangle([0.0; 3], [1.0, 0.0, 1.0], &triangle),
        None
    );
}

#[test]
fn a_block_culls_what_its_rays_cannot_reach() {
    let projection = projection();
    let blocks = focus_blocks(&projection, DRAW, 1);
    assert_eq!(blocks.len(), 1);
    let block = blocks[0];
    // In front of the centre block, and well to its side.
    assert!(!block.sphere_outside([0.0, 0.0, 1000.0], 1.0));
    assert!(block.sphere_outside([500.0, 0.0, 1000.0], 10.0));
    // Behind the near plane.
    assert!(block.sphere_outside([0.0, 0.0, 5.0], 1.0));
    let near = wall(990.0).triangles[0];
    assert!(!block.triangle_outside(&near));
    assert!(focus_blocks(&projection, DRAW, 0).is_empty());
}

fn translation(x: f32) -> crate::dynamics::Matrix {
    let mut matrix = crate::dynamics::IDENTITY;
    matrix[0][3] = x;
    matrix
}

#[test]
fn a_skinned_vertex_follows_its_weighted_bones() {
    let identity = crate::dynamics::IDENTITY;
    let mesh = depth::DepthMesh {
        tree: 0,
        local: 0,
        node: 0,
        source: 0,
        static_world: Some(identity),
        root: None,
        positions: vec![[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]],
        triangles: vec![[0, 1, 2]],
        skin: Some(depth::MeshSkin {
            bones: vec![(1, identity), (2, identity)],
            vertices: vec![
                depth::VertexSkin::Block {
                    count: 1,
                    slots: [0, 0, 0, 0],
                    weights: [1.0, 0.0, 0.0, 0.0],
                },
                depth::VertexSkin::Block {
                    count: 2,
                    slots: [0, 1, 0, 0],
                    weights: [0.5, 0.5, 0.0, 0.0],
                },
                // A record vertex with no live influence keeps its input.
                depth::VertexSkin::Record {
                    slots: [0, 1],
                    weights: [0.0, 0.0],
                },
            ],
        }),
        centre: [0.0; 3],
        radius: 0.0,
        ..depth::DepthMesh::default()
    };
    let skin = mesh.skin.as_ref().unwrap();
    // Bone 1 moved +10 in x, bone 2 at rest, the source at the origin.
    let palette = skin
        .palette(&identity, |node| {
            Some(if node == 1 {
                translation(10.0)
            } else {
                identity
            })
        })
        .unwrap();
    let placed = mesh
        .world_positions(&translation(100.0), Some(palette.as_slice()))
        .unwrap();
    assert_eq!(placed[0], [111.0, 2.0, 3.0]);
    assert_eq!(placed[1], [109.0, 5.0, 6.0]);
    assert_eq!(placed[2], [107.0, 8.0, 9.0]);
}

/// A one-record quad mesh in the plane z = `z`, wound `[0, 1, 2], [0, 2, 3]`
/// (clockwise on the y-down screen of [`projection`]) or the reverse.
fn quad_mesh(
    low: [f32; 2],
    high: [f32; 2],
    z: f32,
    reversed: bool,
    state: Option<depth::RecordState>,
) -> depth::DepthMesh {
    depth::DepthMesh {
        positions: vec![
            [low[0], low[1], z],
            [high[0], low[1], z],
            [high[0], high[1], z],
            [low[0], high[1], z],
        ],
        triangles: if reversed {
            vec![[0, 2, 1], [0, 3, 2]]
        } else {
            vec![[0, 1, 2], [0, 2, 3]]
        },
        records: vec![depth::DepthRecord {
            first_triangle: 0,
            triangle_count: 2,
            state,
            bound: true,
            texture: Some(0),
        }],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
        vertex_alpha: vec![Some(0x80); 4],
        ..depth::DepthMesh::default()
    }
}

fn block_state(zmsk_lane: bool, two_sided: u16, textured: bool) -> Option<depth::RecordState> {
    Some(depth::RecordState {
        zmsk_lane,
        two_sided,
        textured: Some(textured),
    })
}

fn painted(
    mesh: &depth::DepthMesh,
    textures: &[std::sync::Arc<depth::AlphaPlane>],
    object_zmsk: bool,
    carry: &mut CarryState,
) -> Surface {
    let blocks = focus_blocks(&projection(), DRAW, 1);
    let mut surface = Surface::default();
    mesh.paint(
        textures,
        Some(&mesh.positions),
        object_zmsk,
        carry,
        &blocks,
        &mut surface,
    );
    surface
}

fn plane(alpha: u8) -> std::sync::Arc<depth::AlphaPlane> {
    std::sync::Arc::new(depth::AlphaPlane {
        width: 2,
        height: 2,
        alpha: vec![alpha; 4],
    })
}

#[test]
fn a_cut_out_texel_lets_the_ray_through() {
    let projection = projection();
    let behind = request_depth(&projection, DRAW, 1, &[wall(990.0)]);
    let near = quad_mesh(
        [-1000.0, -1000.0],
        [1000.0, 1000.0],
        480.0,
        true,
        block_state(false, 1, true),
    );
    // TEST_1 ATST GREATER 0, AFAIL KEEP (the camera's 0x0005000D):
    // alpha 0 at the hit writes no Z.
    let clear = painted(&near, &[plane(0)], false, &mut CarryState::default());
    assert_eq!(clear.triangles.len(), 2);
    assert_eq!(
        request_depth(&projection, DRAW, 1, &[clear, wall(990.0)]),
        behind
    );
    // MODULATE (0x80 * 0x80) >> 7 passes.
    let opaque = painted(&near, &[plane(0x80)], false, &mut CarryState::default());
    let hit = request_depth(&projection, DRAW, 1, &[opaque, wall(990.0)]).unwrap();
    assert!(hit.abs_diff(gs_depth(projection.terms, 480.0)) <= 1);
    // An untextured record tests the vertex alpha alone.
    let mut untextured = near.clone();
    untextured.records[0].state = block_state(false, 1, false);
    untextured.vertex_alpha = vec![Some(0); 4];
    let surface = painted(
        &untextured,
        &[plane(0x80)],
        false,
        &mut CarryState::default(),
    );
    assert_eq!(
        request_depth(&projection, DRAW, 1, &[surface, wall(990.0)]),
        behind
    );
}

#[test]
fn a_back_face_is_not_hit_where_it_is_culled() {
    let projection = projection();
    let wall_z = gs_depth(projection.terms, 990.0);
    for (reversed, two_sided, drawn) in [
        // Clockwise on screen with quadword 0xE x = 0: the renderer ADCs it.
        (false, 0, false),
        (true, 0, true),
        // Non-zero takes `_$ncnlnfts_entry`, no face test.
        (false, 1, true),
        (false, 2, true),
    ] {
        let mesh = quad_mesh(
            [-1000.0, -1000.0],
            [1000.0, 1000.0],
            990.0,
            reversed,
            block_state(false, two_sided, false),
        );
        let surface = painted(&mesh, &[], false, &mut CarryState::default());
        let z = request_depth(&projection, DRAW, 1, &[surface]).unwrap();
        assert_eq!(z.abs_diff(wall_z) <= 1, drawn, "{reversed} {two_sided}");
        assert_eq!(z == 0, !drawn, "{reversed} {two_sided}");
    }
}

#[test]
fn a_record_without_a_block_draws_with_the_last_painted_block() {
    let projection = projection();
    // The earlier object's last block masks Z (q8.w); it lies off the focus.
    let earlier = quad_mesh(
        [5000.0, -1000.0],
        [7000.0, 1000.0],
        990.0,
        true,
        block_state(true, 1, false),
    );
    let later = quad_mesh([-1000.0, -1000.0], [1000.0, 1000.0], 990.0, true, None);
    let mut carry = CarryState::default();
    assert!(painted(&earlier, &[], false, &mut carry).is_empty());
    assert!(carry.zmsk_lane);
    let surface = painted(&later, &[], false, &mut carry);
    assert_eq!(request_depth(&projection, DRAW, 1, &[surface]), Some(0));
    // The frame's draw environment ZBUF masks nothing.
    let surface = painted(&later, &[], false, &mut CarryState::default());
    assert_ne!(request_depth(&projection, DRAW, 1, &[surface]), Some(0));
}

#[test]
fn a_faded_object_writes_no_depth() {
    // The colour rate sets extended transparency for alpha below 1, and
    // rendering raises VU 0x0F.y for every record.
    let mesh = quad_mesh(
        [-1000.0, -1000.0],
        [1000.0, 1000.0],
        990.0,
        true,
        block_state(false, 1, false),
    );
    assert!(painted(&mesh, &[], true, &mut CarryState::default()).is_empty());
    let surface = painted(&mesh, &[], false, &mut CarryState::default());
    assert_eq!(surface.triangles.len(), 2);
}

#[test]
fn map_mesh_hidden_follows_the_tree() -> std::io::Result<()> {
    use crate::background::{
        ObjectVisibility, VisibilityInputs, VisibilityObject, VisibilityRequest, VisibilityTarget,
        VisibilityTree,
    };
    const MAP: u32 = 12;
    let request = |name: &[u8], value: f32| {
        let mut bytes = [0u8; crate::background::VISIBILITY_NAME_BYTES];
        bytes[..name.len()].copy_from_slice(name);
        VisibilityRequest {
            slot: 0,
            target: VisibilityTarget::Named,
            value,
            with_children: false,
            light_shadow_mode: None,
            name: bytes,
            name_len: name.len(),
        }
    };
    let mut leaf = VisibilityObject::new(b"Leaf", 0, 1);
    leaf.gated = true;
    leaf.renderer = true;
    leaf.stored = 0.0;
    let tree =
        VisibilityTree::from_objects(vec![VisibilityObject::new(b"Tree", 0, 2), leaf], Vec::new())?;
    let mut mesh = depth::DepthMesh {
        local: 1,
        ..depth::DepthMesh::default()
    };
    let mut state = ObjectVisibility::default();
    let inputs = VisibilityInputs::default();
    // Gated and stored at 0: hidden at spawn.
    assert!(map_mesh_hidden(&tree, &inputs, &state, MAP, &mesh));
    // A named write shows it.
    tree.resolve_named(&request(b"Leaf", 1.0), &inputs, MAP, &mut state)?;
    assert!(!map_mesh_hidden(&tree, &inputs, &state, MAP, &mesh));
    // Once the stage has run, a rate below one half hides it.
    state.advance_stage();
    let rated = VisibilityInputs {
        rates: vec![None, Some(0.25)],
        ..Default::default()
    };
    assert!(map_mesh_hidden(&tree, &rated, &state, MAP, &mesh));
    // The tree answers only for its own meshes.
    mesh.tree = 1;
    assert!(!map_mesh_hidden(&tree, &rated, &state, MAP, &mesh));
    mesh.tree = 0;
    mesh.local = 9;
    assert!(!map_mesh_hidden(&tree, &rated, &state, MAP, &mesh));
    Ok(())
}

#[test]
fn an_unselected_lod_level_leaves_the_depth_query() -> std::io::Result<()> {
    use crate::{
        background::{VisibilityObject, VisibilityTree},
        lod::{LodGroup, LodMembers},
    };
    let groups = vec![LodGroup {
        node_index: 0,
        point: [0.0, 0.0, 1000.0],
        ranges: vec![(0.5, 1.0), (0.0, 0.5)],
        levels: vec![vec![1], vec![2]],
        never_shown: Vec::new(),
    }];
    let objects = vec![
        VisibilityObject::new(b"Group", 1, 7),
        VisibilityObject::new(b"Near", 0, 8),
        VisibilityObject::new(b"Far", 0, 8),
    ];
    let tree = VisibilityTree::from_objects(objects, Vec::new())?.with_lod_groups(groups)?;
    let mesh = |tree: u32, local: u32| depth::DepthMesh {
        tree,
        local,
        ..depth::DepthMesh::default()
    };
    // Before the tree's first Run every level is hidden.
    assert!(map_mesh_lod_hidden(None, &tree, &mesh(0, 1)));
    assert!(map_mesh_lod_hidden(None, &tree, &mesh(0, 2)));
    assert!(!map_mesh_lod_hidden(None, &tree, &mesh(0, 0)));
    // Depth 1000 selects the near level.
    let mut state = LodMembers::new(4, tree.lod_groups())?;
    state.run(tree.lod_groups(), Some(&crate::dynamics::IDENTITY), None)?;
    assert!(!map_mesh_lod_hidden(Some(&state), &tree, &mesh(0, 1)));
    assert!(map_mesh_lod_hidden(Some(&state), &tree, &mesh(0, 2)));
    // Another tree's meshes are not the first tree's members.
    assert!(!map_mesh_lod_hidden(Some(&state), &tree, &mesh(1, 2)));
    assert!(!map_mesh_lod_hidden(None, &tree, &mesh(1, 1)));
    Ok(())
}

#[test]
fn a_waved_vertex_is_hit_at_its_displaced_position() {
    let projection = projection();
    // Stored far below the focus blocks; the wave modifier writes each
    // vertex's y from its cell.
    let mut mesh = quad_mesh(
        [-1000.0, 5000.0],
        [1000.0, 7000.0],
        990.0,
        true,
        block_state(false, 1, false),
    );
    mesh.waves = vec![depth::DepthWave {
        modifier_node: 7,
        cells: vec![0, 0, 1, 1],
    }];
    let stored = painted(&mesh, &[], false, &mut CarryState::default());
    assert_eq!(request_depth(&projection, DRAW, 1, &[stored]), Some(0));
    let field = [[-1000.0, 0.0, 0.0, 0.0], [1000.0, 0.0, 0.0, 0.0]];
    // Another modifier's grid moves nothing.
    assert_eq!(mesh.waved_positions(&[(3, &field[..])]), None);
    let waved = mesh.waved_positions(&[(7, &field[..])]).unwrap();
    assert_eq!(waved[0], [-1000.0, -1000.0, 990.0]);
    assert_eq!(waved[2], [1000.0, 1000.0, 990.0]);
    let world = crate::dynamics::IDENTITY;
    let positions = mesh.world_positions_from(&waved, &world, None).unwrap();
    let blocks = focus_blocks(&projection, DRAW, 1);
    let mut surface = Surface::default();
    mesh.paint(
        &[],
        Some(&positions),
        false,
        &mut CarryState::default(),
        &blocks,
        &mut surface,
    );
    let z = request_depth(&projection, DRAW, 1, &[surface]).unwrap();
    assert!(z.abs_diff(gs_depth(projection.terms, 990.0)) <= 1);
}
