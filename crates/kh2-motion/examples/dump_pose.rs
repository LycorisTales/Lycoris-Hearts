//! dump_pose <iso> <motion-name | slot> <out.json>
//! Writes world positions of all bones and helpers for every frame from start to end.

use kh2_formats::{Kh2Disc, anb, mdlx, mset};
use kh2_motion::{Evaluator, fps, frame_end, frame_start};
use std::fmt::Write as _;
use std::path::Path;

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 4 {
        eprintln!("usage: dump_pose <iso> <motion-name | slot> <out.json>");
        std::process::exit(2);
    }
    let mut disc = Kh2Disc::open(Path::new(&args[1]))?;
    let skeleton = mdlx::skeleton(&disc.read("obj/P_EX100.mdlx")?)?;
    let entries = mset::entries(&disc.read("obj/P_EX100.mset")?)?;
    let want = &args[2];
    let entry = entries
        .iter()
        .find(|e| e.motion.is_some() && (&e.name == want || e.slot.to_string() == *want))
        .ok_or_else(|| std::io::Error::other(format!("no motion {want}")))?;
    let motion = anb::parse(entry.motion.as_ref().unwrap())?;
    let mut ev = Evaluator::new(&skeleton, &motion)?;

    let pos = |m: &kh2_motion::Matrix| [m[3][0], m[3][1], m[3][2]];
    let list = |out: &mut String, v: &[[f32; 3]]| {
        out.push('[');
        for (i, p) in v.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let _ = write!(out, "[{:.4},{:.4},{:.4}]", p[0], p[1], p[2]);
        }
        out.push(']');
    };
    let ints = |v: &[i32]| {
        v.iter()
            .map(|x| x.to_string())
            .collect::<Vec<_>>()
            .join(",")
    };

    let bone_parents: Vec<i32> = skeleton[..motion.bone_count as usize]
        .iter()
        .map(|b| b.parent as i32)
        .collect();
    let helper_parents: Vec<i32> = motion.ik_helpers.iter().map(|h| h.parent as i32).collect();
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"motion\":\"{}\",\"slot\":{},\"fps\":{},\"start\":{},\"end\":{},\"bone_count\":{},\
         \"bone_parents\":[{}],\"helper_parents\":[{}],\"frames\":[",
        entry.name,
        entry.slot,
        fps(&motion),
        frame_start(&motion),
        frame_end(&motion),
        motion.bone_count,
        ints(&bone_parents),
        ints(&helper_parents)
    );
    let mut f = frame_start(&motion);
    let mut first = true;
    while f <= frame_end(&motion) {
        let pose = ev.evaluate(f);
        if !first {
            out.push(',');
        }
        first = false;
        let _ = write!(out, "{{\"frame\":{f},\"bones\":");
        list(&mut out, &pose.bones.iter().map(pos).collect::<Vec<_>>());
        out.push_str(",\"helpers\":");
        list(&mut out, &pose.helpers.iter().map(pos).collect::<Vec<_>>());
        out.push('}');
        f += 1.0;
    }
    out.push_str("]}\n");
    std::fs::write(&args[3], out)?;
    eprintln!("wrote {} ({} slot {})", args[3], entry.name, entry.slot);
    Ok(())
}
