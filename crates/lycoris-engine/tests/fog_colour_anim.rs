use lycoris_core::GameBuild;
use lycoris_engine::camera_runtime::{
    AUTO_RATE_END_MARGIN, FogColourAnim, SYNC_COUNT, environment_colour_word,
};
use lycoris_engine::checkpoint::WorldState;
use lycoris_engine::world::{EventAssets, PlaybackPolicy, World};
use std::io;

fn other(message: impl ToString) -> io::Error {
    io::Error::other(message.to_string())
}

#[test]
fn the_rate_law_is_duration_plus_a_tenth_advanced_by_gfsynccount() -> io::Result<()> {
    assert_eq!(AUTO_RATE_END_MARGIN, 0.1_f32);
    let from = [1.0, 0.0, 0.0];
    let to = [0.0, 0.0, 1.0];
    let mut anim = FogColourAnim::set_param(0, 4.0, from, to)?;
    assert_eq!(anim.rate().end(), 4.1_f32, "end is duration + 0.1");
    assert_eq!(anim.rate().time(), 0.0, "t starts at zero");

    assert_eq!(anim.run(SYNC_COUNT), [0.75, 0.0, 0.25]);
    assert_eq!(anim.rate().time(), 1.0);
    for _ in 0..3 {
        anim.run(SYNC_COUNT);
    }
    assert_eq!(anim.rate().time(), 4.0, "t = 4 after four ticks");
    assert_eq!(
        anim.rate().value(),
        to,
        "the destination is reached at t = N"
    );
    assert!(!anim.finished(), "4.0 < 4.1, so one more tick is live");
    // t = 5 is past `end`; the loop bit is clear, so `Run` returns zero — and
    // the tail still samples, which holds the destination colour.
    assert_eq!(anim.run(SYNC_COUNT), to);
    assert!(anim.finished());
    assert_eq!(anim.run(SYNC_COUNT), to, "a finished slot is not released");
    assert_eq!(anim.rate().time(), 5.0, "and t stops advancing");
    Ok(())
}

struct MapFogAssets {
    colour: Option<[f32; 3]>,
    // This synthetic FogColor controller receives the native direct frame;
    // no clock reconstruction, wrap or source archive supplies its colour.
    calls: Vec<(u32, u32)>,
}

impl EventAssets for MapFogAssets {
    fn sample_map_fog_colour_at_frame(
        &mut self,
        map: u32,
        frame: f32,
    ) -> io::Result<Option<[f32; 3]>> {
        self.calls.push((map, frame.to_bits()));
        Ok(self.colour)
    }
}

#[test]
fn world_camera_keeps_the_day_colour_for_implicit_animation_starts() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(312);
    world.map.world_clock.counters[0] = 17_325_120;
    let day = [148.0 / 255.0, 188.0 / 255.0, 205.0 / 255.0];
    let mut assets = MapFogAssets {
        colour: Some(day),
        calls: Vec::new(),
    };

    world.run_camera(&mut assets, SYNC_COUNT)?;
    let expected_frame = world.map.background_phase()?;
    assert_eq!(assets.calls, [(312, expected_frame.to_bits())]);
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(0x00cd_bc94)
    );
    assert_eq!(world.map.environment_colour, Some(0x00cd_bc94));

    let checkpoint = WorldState::capture(&world);
    assets.colour = Some([1.0, 0.0, 0.0]);
    world.run_camera(&mut assets, SYNC_COUNT)?;
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(0x0000_00ff)
    );
    checkpoint.restore(&mut world)?;
    assert_eq!(world.map.environment_colour, Some(0x00cd_bc94));
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(0x00cd_bc94),
        "checkpoint restore keeps the implicit-start source with its published map word"
    );
    assets.colour = Some(day);

    let current = world
        .camera_system
        .system
        .environment_colour()
        .ok_or_else(|| other("the map day colour was not installed"))?;
    world
        .camera_system
        .system
        .play_fog_colour_anim(0, 2.0, None, [0.0; 3], current)?;
    let start = world
        .camera_system
        .system
        .fog_colour_anim()
        .and_then(|anim| anim.rate().controller().points().first())
        .map(|point| environment_colour_word(point.value));
    assert_eq!(start, Some(0x00cd_bc94));

    world.run_camera(&mut assets, SYNC_COUNT)?;
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(0x0066_5e4a),
        "the event animation overwrites the sampled day vector at t=1/2"
    );
    world
        .camera_system
        .system
        .play_fog_colour_anim(0, -1.0, None, [0.0; 3], 0)?;
    world.run_camera(&mut assets, SYNC_COUNT)?;
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(0x00cd_bc94),
        "release yields to a present map day writer"
    );

    assets.colour = None;
    world
        .camera_system
        .system
        .play_fog_colour_anim(0, 0.0, Some([0.0; 3]), [1.0, 0.0, 0.0], 0)?;
    world
        .camera_system
        .system
        .play_fog_colour_anim(0, -1.0, None, [0.0; 3], 0)?;
    world.run_camera(&mut assets, SYNC_COUNT)?;
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(0x0000_00ff),
        "without a day writer SetWldFog makes no call and retains the last word"
    );
    Ok(())
}
