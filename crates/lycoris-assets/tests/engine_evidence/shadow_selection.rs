use lycoris_assets::shadow::{CandidateLight, select_lights};

/// Map 6 (`package:USA:212/3~0`,
/// sha256 `12647083e47a7c60519da7f61aaf2a1d33041802447510b234376fc98ecf710f`,
/// container `map-archive:USA:212`
/// sha256 `7980dac61f882aaa76498575790eeb1c98d983b9d2d6ee4957e4c64beacabab6`)
/// TGIL lights, in archive order. `shadow_weight` is the record's
/// `intensity * shadow_weight_scale` (0.02*70 and 0.01*50), and `world_y` is the
/// binding's recorded `static_position` Y. Every record has `require_above = 0`.
fn map6_lights() -> [CandidateLight; 3] {
    [
        // spot_stove01, node 41, segment 26, scale 70.0.
        CandidateLight {
            casts_shadow: true,
            require_above: false,
            world_y: -783.0399,
            weight: 1.4,
        },
        // WLD_TL01, node 42, segment 27, scale 50.0.
        CandidateLight {
            casts_shadow: true,
            require_above: false,
            world_y: -5386.8193,
            weight: 0.5,
        },
        // Omni_c01, node 99, segment 71: the record's casts_shadow byte is 0.
        CandidateLight {
            casts_shadow: false,
            require_above: false,
            world_y: -86.57082,
            weight: 1.0,
        },
    ]
}

#[test]
fn shadow_selection_exchange_order() -> std::io::Result<()> {
    let candidate = |weight| CandidateLight {
        casts_shadow: true,
        require_above: false,
        world_y: 0.,
        weight,
    };

    let triple = [candidate(1.), candidate(1.), candidate(2.)];
    assert_eq!(select_lights(&triple, 0., 4, 4)?, [2, 1, 0]);
    assert_ne!(select_lights(&triple, 0., 4, 4)?, [2, 0, 1]);

    // The comparison is strict (`c.lt.s`), so the equal runtime weights recorded
    // in 500_13 exchange nothing and the first LIGHTSTATE slot stays primary.
    let recorded = [candidate(0.653_01), candidate(0.653_01)];
    assert_eq!(select_lights(&recorded, 0., 4, 4)?, [0, 1]);

    // Map 6's archive weights are already descending, and Omni_c01's cleared
    // casts_shadow byte drops it before the sort runs at all.
    let lights = map6_lights();
    assert_eq!(select_lights(&lights, 0., 4, 4)?, [0, 1]);

    // Reversing the two casting weights makes the same list exchange once.
    let mut reversed = lights;
    reversed[0].weight = 0.5;
    reversed[1].weight = 1.4;
    assert_eq!(select_lights(&reversed, 0., 4, 4)?, [1, 0]);

    Ok(())
}

#[test]
fn shadow_single_survivor_bypass() -> std::io::Result<()> {
    let mut gated = map6_lights();
    gated[0].casts_shadow = false;
    // Only WLD_TL01 survives the cast/above/positive-weight gates.
    assert_eq!(select_lights(&gated, 0., 4, 4)?, [1]);
    // Configured minimum of zero, from either byte: the survivor is retained.
    assert_eq!(select_lights(&gated, 0., 0, 0)?, [1]);
    assert_eq!(select_lights(&gated, 0., 0, 4)?, [1]);
    assert_eq!(select_lights(&gated, 0., 4, 0)?, [1]);

    // Two survivors reach the clamp, so the same zero limit empties the list.
    let both = map6_lights();
    assert!(select_lights(&both, 0., 0, 4)?.is_empty());
    assert_eq!(select_lights(&both, 0., 1, 4)?, [0]);
    // The clamp takes the smaller of the node and global bytes.
    assert_eq!(select_lights(&both, 0., 4, 1)?, [0]);

    Ok(())
}
