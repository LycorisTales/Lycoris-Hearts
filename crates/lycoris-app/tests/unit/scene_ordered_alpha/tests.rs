use super::*;

fn triangle(rect: [u32; 4], additive: bool) -> Triangle {
    Triangle {
        submission: 0,
        partition: 0,
        item: 0,
        index: 0,
        footprint: gpu::Footprint {
            rect,
            fba: false,
            equation: if additive {
                gpu::Equation::Add
            } else {
                gpu::Equation::Alpha
            },
            date: false,
        },
    }
}

#[test]
fn layers_stack_overlapping_footprints_and_stop_past_the_limit() {
    // Two disjoint triangles share a layer; a third over both sits above
    // them; an additive stretch is one pass of its own.
    let run = [
        triangle([0, 0, 10, 10], false),
        triangle([20, 0, 10, 10], false),
        triangle([5, 5, 20, 2], false),
        triangle([0, 0, 4, 4], true),
    ];
    assert_eq!(
        layered_layers(&run, usize::MAX),
        Some(vec![30 * 10, 20 * 2, 0])
    );
    assert_eq!(layered_layers(&run, 3), Some(vec![300, 40, 0]));
    assert_eq!(layered_layers(&run, 2), None);
    assert_eq!(layered_layers(&run[..2], 0), None);
}

#[test]
fn a_layered_run_returns_one_unit_per_partition_with_merged_slices() {
    // Submissions 4 and 5 share partition 0; submission 9 is partition 1.
    let at = |submission, partition, index| Triangle {
        submission,
        partition,
        index,
        ..triangle([0, 0, 1, 1], false)
    };
    let run = [
        at(4, 0, 0),
        at(4, 0, 3),
        at(5, 0, 0),
        at(4, 0, 9),
        at(9, 1, 6),
    ];
    let mut units = Vec::new();
    push_layered(&mut units, &run);
    let ranges: Vec<_> = units
        .iter()
        .map(|unit| match unit {
            Unit::Layered(ranges) => ranges
                .iter()
                .map(|range| (range.submissions.clone(), range.indices.clone()))
                .collect::<Vec<_>>(),
            _ => panic!("a layered run returns as layered units"),
        })
        .collect();
    assert_eq!(
        ranges,
        [
            vec![(4..5, Some(0..6)), (5..6, Some(0..3)), (4..5, Some(9..12))],
            vec![(9..10, Some(6..9))],
        ]
    );
}

#[test]
fn destination_add_depends_on_overlapping_alpha_and_itself() {
    let a = triangle([0, 0, 10, 10], false);
    let mut b = triangle([0, 0, 10, 10], false);
    b.footprint.equation = gpu::Equation::DestinationAdd;
    let mut c = triangle([0, 0, 10, 10], false);
    c.footprint.equation = gpu::Equation::DestinationAdd;
    assert_eq!(
        layered_layers(&[a, b, c], usize::MAX),
        Some(vec![100, 100, 100])
    );
}
