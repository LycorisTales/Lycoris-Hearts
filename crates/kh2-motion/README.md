# kh2-motion

Evaluates KH2 interpolated motions (ANB motion type 0) the way the game's motion
evaluator does: f-curves, initial pose, constraint activation, expressions, constraints
(position, orientation, direction, up vector pole, two-point, scale, position limit,
rotation limit), one- and two-bone IK with the extra helper joints, and limiters.

```rust
use kh2_formats::{Kh2Disc, anb, mdlx, mset};

let mut disc = Kh2Disc::open(iso)?;
let skeleton = mdlx::skeleton(&disc.read("obj/P_EX100.mdlx")?)?;
let entries = mset::entries(&disc.read("obj/P_EX100.mset")?)?;
let motion = anb::parse(entries[604].motion.as_ref().unwrap())?; // A300

// one-off pose on fresh state
let pose = kh2_motion::evaluate(&skeleton, &motion, 10.0)?;

// playback: state carries over between calls, as in the game
let mut ev = kh2_motion::Evaluator::new(&skeleton, &motion)?;
let mut f = kh2_motion::frame_start(&motion);
while f <= kh2_motion::frame_end(&motion) {
    let pose = ev.evaluate(f);
    f += 1.0;
}
```

- `Matrix = [[f32; 4]; 4]`, row vectors (`p' = p * M`), translation in row 3.
- `Pose::bones`: world matrix per model bone in model space (y up);
  `Pose::helpers`: the motion's extra IK joints, in the same space.
  Rotation rows carry the accumulated scale.
- Frames are local frames (`frame_start..=frame_end`, `fps` per second).
  `Evaluator::calc(t)` takes game time instead: 60 Hz ticks since the start frame
  (`time_of_frame` converts).
- `Evaluator::position(t)`: the motion's root position matrix.
- `frame_start`, `frame_end`, `fps`, `frame_return` read the motion's frame data.

The world matrix passed to the game's evaluator only feeds the look-at target and
ground-adjust inputs; both are left out here, so the result is the same for any world
matrix.

Examples:

- `cargo run --release -p kh2-motion --example dump_pose -- <iso> <motion-name|slot> <out.json>`
- `cargo run --release -p kh2-motion --example self_check -- <iso> [motion names]`
