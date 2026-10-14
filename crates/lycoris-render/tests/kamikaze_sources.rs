//! Original USA source checks; these do not run a battle or a display loop.
use lycoris_formats::{
    chain, fas,
    source::{DEFAULT_READ_LIMIT, open_source},
    ssf, vfs,
};
use lycoris_render::{
    pose::{self, ScenePose},
    published::placement_matrix,
};
use std::io;

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn usa_kamikaze_line_model_scales_its_authored_unit_endpoint() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let package = files.read(&"2359#0.1/1~0".parse()?)?;
    let animation = files.read(&"2359#5.1/2".parse()?)?;
    let animation = fas::parse(&animation, 64, fas::Limits::default())?.unwrap();
    let segments = chain::segments(&package, 64)?;
    let segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .unwrap();
    let tree = ssf::parse(segment, 64, 64)?;
    assert_eq!(tree.nodes[0].category(), 3);
    assert_eq!(tree.nodes[0].local_transform()?.scale, [0.0; 3]);
    assert_eq!(tree.nodes[2].local_transform()?.position[2], 1.0);
    let placement = lycoris_engine::placement::Placement {
        position: lycoris_engine::placement::Vector3::new(100.0, 20.0, 50.0),
        posture: lycoris_engine::placement::Posture {
            yaw: 300.0_f32.atan2(400.0),
            ..Default::default()
        },
    };
    for frame in [0.0, 7.0, 20.0] {
        let mut posed = ScenePose::sample(&tree, segment.offset, &animation, frame, false)?;
        posed.set_node_scales(segment.offset, tree.nodes.len(), [(0, [1.0, 1.0, 500.0])])?;
        let matrices = pose::evaluate_tree_posed(
            &tree,
            segment.offset,
            placement_matrix(placement)?,
            lycoris_assets::transform::ScaleFlagMode::Authored,
            64,
            &posed,
        )?;
        let tip = matrices[2].unwrap().base;
        assert!(
            (tip[0][3] - 400.0).abs() < 0.02,
            "frame{frame}: X {}",
            tip[0][3]
        );
        assert!(
            (tip[2][3] - 450.0).abs() < 0.02,
            "frame{frame}: Z {}",
            tip[2][3]
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn usa_kamikaze_tactics_separates_contact_detection_from_explosion_damage() -> io::Result<()> {
    use lycoris_assets::combat_data::{CombatDataLimits, PreparedCombatData};
    use lycoris_formats::{
        apc::ApcLimits,
        battle_sets::{BattleSetFile, BattleSetKind},
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let data = PreparedCombatData::load(source.as_ref(), CombatDataLimits::default())?;
    let table = BattleSetFile::parse(
        &data.tactics(),
        BattleSetKind::Tactics,
        ApcLimits::default(),
    )?;
    let set = table.sets().iter().find(|set| set.id == 5).unwrap();
    let attacks = set
        .parameters()
        .iter()
        .map(|parameter| {
            lycoris_engine::combat::collision::RuntimeAttack::from_apc_category(set, parameter, 0xb)
        })
        .collect::<io::Result<Vec<_>>>()?;
    assert_eq!(attacks.len(), 2);
    assert_eq!(attacks[0].damage.damage_type, 0);
    assert_eq!(attacks[0].damage.power, 0.0);
    assert_eq!(attacks[1].damage.damage_type, 1);
    assert_eq!(attacks[1].damage.power, 1.7);
    assert_eq!(attacks[1].target_filter, 3);
    assert_eq!(attacks[1].hit_effect_character, 4001);
    Ok(())
}
