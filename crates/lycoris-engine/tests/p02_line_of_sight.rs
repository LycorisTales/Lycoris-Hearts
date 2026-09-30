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

// The authored condition goes through the real Interpreter and WorldHost.
// Local 9953/9954 are SCR_DATA+0x34 packed character references.
use crate::common::{command, evd};
use lycoris_core::GameBuild;
use lycoris_engine::{
    actors::CreateOutcome,
    flags::EventFlags,
    interpreter::Interpreter,
    placement::Vector3,
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use std::sync::Arc;

struct LosAssets {
    bytes: Vec<u8>,
    script: Arc<[u8]>,
}

impl EventAssets for LosAssets {
    fn event_script(&mut self, file: i32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok((file == 1 && script == 1).then(|| self.script.clone()))
    }

    fn has_landscape(&mut self, map: u32) -> bool {
        map == 303
    }

    fn ground_cross_line(
        &mut self,
        map: Option<u32>,
        group: u8,
        from: [f32; 3],
        to: [f32; 3],
    ) -> io::Result<Option<CrossSegment>> {
        if map != Some(303) || group != 0 {
            return Ok(None);
        }
        let landscape = lycoris_formats::rlf::parse(&self.bytes, 8, 64)?;
        let state = lycoris_assets::landscape::GroupState::from_authored(&landscape.groups[0])?;
        Ok(lycoris_assets::landscape::search_cross_line(
            &landscape.groups[0],
            landscape.vertices,
            state,
            from,
            to,
            64,
        )?
        .map(|hit| CrossSegment {
            a: hit.a,
            b: hit.b,
            cross: hit.cross,
        }))
    }

    fn ground_height(
        &mut self,
        _map: Option<u32>,
        point: [f32; 3],
    ) -> io::Result<Option<GroundHit>> {
        Ok(Some(GroundHit {
            height: point[1],
            accepted: true,
            payload: 0,
            group: 0,
            land_event: 0,
            camera_payload: 0,
        }))
    }
}

fn authored_los_result(base: u8, word0: u32, word1: u32, target_x: f32) -> io::Result<bool> {
    let mut words = vec![0, 0];
    words.extend(command(0x05, base, &[word0, word1]));
    words.extend(command(0x0f, 0, &[]));
    let mut assets = LosAssets {
        bytes: fixture(),
        script: Arc::from(evd(&words)),
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.event_file = Some(1);
    world.map.displayed = Some(303);
    for (number, x) in [(1061, 110.0), (1062, target_x)] {
        let CreateOutcome::Created(id) = world.actors.create(number, 0, None, 0)? else {
            return Err(io::Error::other("actor creation failed"));
        };
        let actor = world
            .actors
            .get_mut(id)
            .ok_or_else(|| io::Error::other("actor missing"))?;
        actor.data_attached = true;
        actor.placement.position = Vector3 {
            x,
            y: 0.0,
            z: 100.0,
        };
        actor.floor.group = 0;
    }
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(19),
    );
    interpreter.set_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        1,
        1,
        0,
        0,
        0.0,
    )?;
    let slot = interpreter
        .slot_mut(0)
        .ok_or_else(|| io::Error::other("script slot missing"))?;
    slot.values.local[0] = 1061;
    slot.values.local[1] = 1062;
    interpreter.run(&mut WorldHost {
        world: &mut world,
        assets: &mut assets,
    })?;
    Ok(!interpreter
        .slot(0)
        .ok_or_else(|| io::Error::other("script slot missing"))?
        .live())
}

#[test]
fn authored_condition_11_character_local_refs_branch_on_real_geometry() -> io::Result<()> {
    assert!(authored_los_result(0x11, 9953, 9954, 210.0)?);
    assert!(!authored_los_result(0x11, 9953, 9954, 150.0)?);
    assert!(!authored_los_result(0x91, 9953, 9954, 210.0)?);
    assert!(authored_los_result(0x91, 9953, 9954, 150.0)?);
    Ok(())
}

#[test]
fn authored_condition_11_point_uses_low16_radius_and_high15_angle() -> io::Result<()> {
    // From x=110, a 100-unit +X projection crosses x=200. The previously
    // documented reversed interpretation (radius=90, angle=100) would miss.
    let point = 0x8000_0000 | (90 << 16) | 100;
    assert!(authored_los_result(0x11, 9953, point, 150.0)?);
    assert!(!authored_los_result(0x91, 9953, point, 150.0)?);
    Ok(())
}
