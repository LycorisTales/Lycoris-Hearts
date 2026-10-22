use lycoris_engine::{
    movement::{CrossSegment, GroundHit, GroundQuery},
    world::line_of_sight::{between_character_and_point, between_characters},
};
use std::io;

fn fixture() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"RLF2");
    out.extend_from_slice(&[1, 0]);
    out.extend_from_slice(&4u16.to_le_bytes());
    out.extend_from_slice(&72u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    let mut header = [0u8; 48];
    header[2] = 1;
    header[6..8].copy_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&header);
    for edge in [[1u16, 2u16], [0u16, 3u16]] {
        out.extend_from_slice(&edge[0].to_le_bytes());
        out.extend_from_slice(&edge[1].to_le_bytes());
    }
    for vertex in [
        [0.0f32, 0.0, 0.0, 1.0],
        [200.0, 0.0, 0.0, 1.0],
        [200.0, 0.0, 200.0, 1.0],
        [0.0, 0.0, 200.0, 1.0],
    ] {
        for lane in vertex {
            out.extend_from_slice(&lane.to_le_bytes());
        }
    }
    out
}

struct RlfGround<'a> {
    landscape: lycoris_formats::rlf::Landscape<'a>,
    group: lycoris_assets::landscape::GroupState,
    casts: Vec<u8>,
    point_group: Option<u8>,
}

impl GroundQuery for RlfGround<'_> {
    fn height(&mut self, point: [f32; 3]) -> io::Result<GroundHit> {
        Ok(GroundHit {
            height: point[1],
            accepted: self.point_group.is_some(),
            payload: 0,
            group: self.point_group.unwrap_or(0),
            land_event: 0,
            camera_payload: 0,
        })
    }

    fn cross_line(
        &mut self,
        group: u8,
        from: [f32; 3],
        to: [f32; 3],
    ) -> io::Result<Option<CrossSegment>> {
        self.casts.push(group);
        if group != 0 {
            return Ok(None);
        }
        let hit = lycoris_assets::landscape::search_cross_line(
            &self.landscape.groups[0],
            self.landscape.vertices,
            self.group,
            from,
            to,
            64,
        )?;
        Ok(hit.map(|hit| CrossSegment {
            a: hit.a,
            b: hit.b,
            cross: hit.cross,
        }))
    }
}

#[test]
fn condition_11_character_cast_uses_real_rlf_edge_geometry() -> io::Result<()> {
    let bytes = fixture();
    let landscape = lycoris_formats::rlf::parse(&bytes, 8, 64)?;
    let group = lycoris_assets::landscape::GroupState::from_authored(&landscape.groups[0])?;
    let mut ground = RlfGround {
        landscape,
        group,
        casts: Vec::new(),
        point_group: None,
    };
    assert!(between_characters(
        &mut ground,
        [150.0, 0.0, 100.0],
        0,
        [250.0, 0.0, 100.0],
        0
    )?);
    assert_eq!(ground.casts, [0]);
    ground.casts.clear();
    assert!(!between_characters(
        &mut ground,
        [50.0, 0.0, 100.0],
        0,
        [150.0, 0.0, 100.0],
        0
    )?);
    assert_eq!(ground.casts, [0]);
    Ok(())
}

#[test]
fn condition_11_point_cast_checks_second_group_only_after_accepted_ground() -> io::Result<()> {
    let bytes = fixture();
    let landscape = lycoris_formats::rlf::parse(&bytes, 8, 64)?;
    let group = lycoris_assets::landscape::GroupState::from_authored(&landscape.groups[0])?;
    let mut ground = RlfGround {
        landscape,
        group,
        casts: Vec::new(),
        point_group: Some(1),
    };
    assert!(between_character_and_point(
        &mut ground,
        [150.0, 0.0, 100.0],
        0,
        [250.0, 0.0, 100.0]
    )?);
    assert_eq!(ground.casts, [0]);
    ground.casts.clear();
    assert!(!between_character_and_point(
        &mut ground,
        [50.0, 0.0, 100.0],
        0,
        [150.0, 0.0, 100.0]
    )?);
    assert_eq!(ground.casts, [0, 1]);
    ground.casts.clear();
    ground.point_group = None;
    assert!(!between_character_and_point(
        &mut ground,
        [50.0, 0.0, 100.0],
        0,
        [150.0, 0.0, 100.0]
    )?);
    assert_eq!(ground.casts, [0]);
    Ok(())
}
