use super::*;
use crate::shadow_pass::{ProjectedShadowDraw, SceneShadowDraw};
use lycoris_engine::animation_shadow::ShadowObject;

fn object(
    model: u32,
    node: usize,
    registration: u64,
    sorted: bool,
    class: ShadowClass,
) -> RetainedShadow {
    RetainedShadow {
        framebuffer_alpha_msb: true,
        native: ShadowObject {
            tree_offset: 128,
            node,
            primary: node,
            class,
        },
        model_index: model,
        registration,
        sorted_at_map_attach: sorted,
        records: Vec::new(),
        projected_parameters: None,
        attachment: None,
        mesh_segment: 0,
        flags: 0x4000,
        parameters: None,
        vertices: Vec::new(),
        shadow_position: [0.; 3],
        caster_position: [0.; 3],
        caster_light_mask: 1,
        probe_y_offset: 0.,
        root_local_y: 0.,
        programmable_colour_rate: [1.; 4],
    }
}

fn volume(caster: usize, rank: usize, marker: f32) -> SceneShadowDraw {
    SceneShadowDraw {
        setup: crate::shadow_pass::SCENE_COUNTER_SETUP,
        phase: crate::shadow_pass::ShadowPhase::COLOUR,
        light_rank: rank,
        vertices: vec![[marker, 0., 0.]; 3],
        rgb: [caster as u8; 3],
        alpha: 64,
        light_index: caster * 4 + rank,
        plane: [0., 1., 0., 0.],
        caster_node: 0,
        caster,
        identity: caster as u64 * 4 + rank as u64,
    }
}

#[test]
fn usa_fixed_marker_sort_precedes_new_volume_append() -> io::Result<()> {
    let casters = [
        object(2, 1, 90, true, ShadowClass::Volume),
        object(7, 1, 80, true, ShadowClass::Volume),
        object(7, 4, 81, true, ShadowClass::Volume),
        object(1, 1, 100, false, ShadowClass::Volume),
        object(9, 1, 99, false, ShadowClass::Volume),
    ];
    let mut plan = SceneShadowPlan {
        selected_slots: (0..casters.len()).map(|i| (i, 1)).collect(),
        draws: (0..casters.len()).map(|i| volume(i, 0, i as f32)).collect(),
        ..Default::default()
    };
    arrange(&casters, &mut plan)?;
    assert_eq!(
        plan.draws
            .iter()
            .map(|draw| draw.caster)
            .collect::<Vec<_>>(),
        [2, 1, 0, 4, 3]
    );
    Ok(())
}

#[test]
fn usa_children_use_own_light_projection_and_one_primary_resolve_per_rank() -> io::Result<()> {
    let mut casters = [
        object(2, 1, 10, false, ShadowClass::Volume),
        object(2, 3, 10, false, ShadowClass::Volume),
        object(2, 2, 10, false, ShadowClass::Volume),
    ];
    casters[1].native.primary = 1;
    casters[2].native.primary = 1;
    let mut plan = SceneShadowPlan {
        draws: vec![
            volume(1, 0, 30.),
            volume(0, 0, 10.),
            volume(2, 0, 20.),
            volume(1, 1, 31.),
            volume(0, 1, 11.),
            volume(2, 1, 21.),
            volume(1, 2, 32.),
        ],
        selected_slots: vec![(0, 2), (1, 3), (2, 2)],
        ..Default::default()
    };
    arrange(&casters, &mut plan)?;
    assert_eq!(
        plan.draws
            .iter()
            .map(|draw| draw.vertices[0][0])
            .collect::<Vec<_>>(),
        [21., 31., 11., 20., 30., 10.]
    );
    assert_eq!(
        plan.draws
            .iter()
            .map(|draw| draw.light_rank)
            .collect::<Vec<_>>(),
        [1, 1, 1, 0, 0, 0]
    );
    assert_eq!(
        plan.draws
            .iter()
            .map(|draw| draw.setup.prime_seven)
            .collect::<Vec<_>>(),
        [true, true, false, true, true, false]
    );
    assert_eq!(
        plan.draws
            .iter()
            .map(|draw| draw.phase.resolve_colour)
            .collect::<Vec<_>>(),
        [false, false, true, false, false, true]
    );
    assert_eq!(
        plan.draws
            .iter()
            .filter(|draw| draw.phase.resolve_colour)
            .count(),
        2
    );
    Ok(())
}

#[test]
fn usa_suppressed_primary_keeps_child_counter_and_missing_slots_skip_children() -> io::Result<()> {
    let mut casters = [
        object(2, 1, 10, false, ShadowClass::Volume),
        object(2, 2, 10, false, ShadowClass::Volume),
    ];
    casters[1].native.primary = 1;
    let mut plan = SceneShadowPlan {
        draws: vec![volume(1, 0, 20.), volume(1, 1, 21.)],
        selected_slots: vec![(0, 1), (1, 2)],
        ..Default::default()
    };
    arrange(&casters, &mut plan)?;
    assert_eq!(plan.draws.len(), 1);
    assert!(plan.draws[0].setup.prime_seven);
    assert!(!plan.draws[0].phase.resolve_colour);
    assert_eq!(plan.draws[0].vertices[0][0], 20.);
    Ok(())
}

#[test]
fn usa_projected_newest_object_and_secondary_slots_paint_first() -> io::Result<()> {
    let casters = [
        object(9, 1, 20, false, ShadowClass::Projected),
        object(2, 1, 21, false, ShadowClass::Projected),
    ];
    let identity = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let mut plan = SceneShadowPlan {
        projected: (0..2)
            .flat_map(|caster| {
                (0..3).map(move |light_rank| ProjectedShadowDraw {
                    force_alpha: false,
                    caster,
                    light_index: caster * 3 + light_rank,
                    light_rank,
                    records: vec![caster],
                    flatten: identity,
                    colour_rate: 1.,
                })
            })
            .collect(),
        ..Default::default()
    };
    arrange(&casters, &mut plan)?;
    assert_eq!(
        plan.projected
            .iter()
            .map(|draw| (draw.caster, draw.light_rank))
            .collect::<Vec<_>>(),
        [(1, 2), (1, 1), (1, 0), (0, 2), (0, 1), (0, 0)]
    );
    Ok(())
}
