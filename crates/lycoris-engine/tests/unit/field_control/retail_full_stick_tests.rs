use super::select_intent;
use crate::complement::field_locomotion_plan;
use crate::pad::Ps2PadState;

#[test]
fn all_full_cardinals_and_diagonals_select_running_equally() {
    for axes in [
        [0, 128],
        [255, 128],
        [128, 0],
        [128, 255],
        [0, 0],
        [0, 255],
        [255, 0],
        [255, 255],
    ] {
        let pad = Ps2PadState {
            connected: true,
            sticks: [axes[0], axes[1], 128, 128],
            ..Ps2PadState::default()
        };
        let [x, y] = pad.native_stick_position();
        let radius = x.hypot(y).min(90.);
        assert!((radius - 90.).abs() < 0.00001, "axes={axes:?}");
        let intent = select_intent(0., y.atan2(x), radius, true, 0, 1, 1);
        assert_eq!(
            (intent.motion, intent.group, intent.rate),
            (2, 1, 1.),
            "axes={axes:?}"
        );
    }
}

#[test]
fn a_fast_cardinal_ramp_retargets_each_stronger_group_without_waiting_for_a_cycle()
-> std::io::Result<()> {
    let intents = [20.0, 60.0, 90.0].map(|radius| select_intent(0.0, 0.0, radius, true, 0, 1, 1));
    assert_eq!(intents.map(|intent| intent.group), [0, 2, 1]);

    let low = field_locomotion_plan(1, 0, 2, intents[0].group, 6, 1, 1, false)
        .ok_or_else(|| std::io::Error::other("low movement did not start"))?;
    assert_eq!((low.row.start_motion, low.group), (3, 0));

    let walk = field_locomotion_plan(
        low.row.start_motion,
        low.group,
        2,
        intents[1].group,
        6,
        1,
        1,
        false,
    )
    .ok_or_else(|| std::io::Error::other("medium movement did not retarget the walk group"))?;
    assert_eq!(
        (walk.row.start_motion, walk.row.blend_flags, walk.group),
        (4, 5, 2)
    );
    let run = field_locomotion_plan(
        walk.row.start_motion,
        walk.group,
        2,
        intents[2].group,
        6,
        1,
        1,
        false,
    )
    .ok_or_else(|| std::io::Error::other("full movement did not retarget the run group"))?;
    assert_eq!(
        (run.row.start_motion, run.row.blend_flags, run.group),
        (3, 5, 1)
    );
    Ok(())
}
