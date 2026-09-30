use super::*;
#[test]
fn orbit_nearest_crossing_differs_from_movement_file_order() -> io::Result<()> {
    let mut vertices = Vec::new();
    for p in [
        [-2.0f32, 0.0, 8.0, 1.0],
        [2.0, 0.0, 8.0, 1.0],
        [-2.0, 0.0, 3.0, 1.0],
        [2.0, 0.0, 3.0, 1.0],
    ] {
        for value in p {
            vertices.extend_from_slice(&value.to_le_bytes());
        }
    }
    let edges = [0u8, 0, 1, 0, 2, 0, 3, 0];
    let group = lycoris_formats::rlf::Group {
        offset: 0,
        flags: 2,
        id: 10,
        header: &[],
        triangles: &[],
        edges: &edges,
    };
    let state = GroupState {
        flags: 2,
        origin: [10.0, 20.0, 30.0],
    };
    let from = [10.0, 100.0, 30.0];
    let to = [10.0, -100.0, 40.0];
    assert_eq!(
        search_cross_line(&group, &vertices, state, from, to, 8)?.map(|crossing| crossing.cross),
        Some([10.0, 0.0, 38.0])
    );
    assert_eq!(
        search_cross_line_mode(&group, &vertices, state, from, to, 8, true)?
            .map(|crossing| crossing.cross),
        Some([10.0, 0.0, 33.0])
    );
    Ok(())
}
