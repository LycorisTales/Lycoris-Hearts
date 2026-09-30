use super::*;
#[derive(Default)]
struct Owner {
    log: Vec<String>,
    source: bool,
    exists: bool,
    available: bool,
    allocate: bool,
    splits: std::collections::VecDeque<bool>,
    buffers: Vec<Buffer>,
    fail_publish: bool,
}
impl DevelopmentOwner for Owner {
    fn source_available(&mut self) -> io::Result<bool> {
        self.log.push("source".into());
        Ok(self.source)
    }
    fn decode_auxiliary(&mut self, m: u8) -> io::Result<()> {
        self.log.push(format!("aux:{m}"));
        Ok(())
    }
    fn set_file_status(&mut self, s: u16) -> io::Result<()> {
        self.log.push(format!("status:{s}"));
        Ok(())
    }
    fn member_exists(&mut self, m: u8) -> io::Result<bool> {
        self.log.push(format!("member:{m}"));
        Ok(self.exists)
    }
    fn animation_available(&mut self, s: u16) -> io::Result<bool> {
        self.log.push(format!("available:{s:x}"));
        Ok(self.available)
    }
    fn begin_decode(
        &mut self,
        m: u8,
        b: Buffer,
        p: usize,
        a: usize,
        split: bool,
    ) -> io::Result<bool> {
        self.log.push(format!("decode:{m}:{b:?}:{p}:{a}:{split}"));
        if self.allocate {
            self.buffers.push(b);
        }
        Ok(self.allocate)
    }
    fn continue_decode(&mut self, b: u32) -> io::Result<bool> {
        assert_eq!(b, 65536);
        self.log.push("split".into());
        Ok(self.splits.pop_front().expect("unexpected split poll"))
    }
    fn publish_model(&mut self) -> io::Result<()> {
        self.log.push("model".into());
        if self.fail_publish {
            Err(io::Error::other("resource owner failed"))
        } else {
            Ok(())
        }
    }
    fn has_buffer(&self, b: Buffer) -> bool {
        self.buffers.contains(&b)
    }
    fn publish_buffer(&mut self, b: Buffer, s: u16) -> io::Result<()> {
        self.log.push(format!("publish:{b:?}:{s:x}"));
        self.buffers.retain(|v| *v != b);
        Ok(())
    }
    fn release_development(&mut self) -> io::Result<()> {
        self.log.push("release".into());
        Ok(())
    }
}
fn owner() -> Owner {
    Owner {
        source: true,
        exists: true,
        allocate: true,
        ..Default::default()
    }
}
#[test]
fn asynchronous_model_and_animation_wait_for_real_split_results() -> io::Result<()> {
    let mut d = ModelDevelopment::new(1, 8);
    let mut o = owner();
    o.splits = [false, true, false, true].into();
    let expected = [3, 1, 1, 1, 1, 2, 2, 4, 5, 5, 6];
    for phase in expected {
        assert_eq!(d.run(false, &mut o)?, DevelopmentResult::Pending);
        assert_eq!(d.phase, phase);
    }
    assert_eq!(d.run(false, &mut o)?, DevelopmentResult::Complete);
    assert_eq!(o.log.iter().filter(|s| s.as_str() == "split").count(), 4);
    assert!(o.log.contains(&"decode:7:Animation(3):64:64:true".into()));
    assert!(o.log.contains(&"decode:1:Model:128:128:true".into()));
    assert_eq!(
        &o.log[o.log.len() - 3..],
        ["model", "publish:Animation(3):1801", "release"]
    );
    let before = o.log.len();
    assert_eq!(d.run(true, &mut o)?, DevelopmentResult::Complete);
    assert_eq!(o.log.len(), before);
    Ok(())
}
#[test]
fn fast_mode_finishes_all_requested_buffers_in_native_publication_order() -> io::Result<()> {
    let mut d = ModelDevelopment::new(3, 15);
    let mut o = owner();
    o.buffers.push(Buffer::Action);
    assert_eq!(d.run(true, &mut o)?, DevelopmentResult::Complete);
    assert_eq!(
        &o.log[o.log.len() - 7..],
        [
            "model",
            "publish:Action:3",
            "publish:Animation(0):403",
            "publish:Animation(1):c03",
            "publish:Animation(2):1403",
            "publish:Animation(3):1803",
            "release"
        ]
    );
    assert!(!o.log.iter().any(|s| s == "split" || s.ends_with(":true")));
    Ok(())
}
#[test]
fn fast_flag_changed_mid_split_keeps_decoding_until_finished() -> io::Result<()> {
    let mut d = ModelDevelopment::new(1, 0);
    d.phase = 5;
    let mut o = owner();
    o.splits = [false, false, true].into();
    assert_eq!(d.run(true, &mut o)?, DevelopmentResult::Complete);
    assert_eq!(
        o.log,
        ["source", "split", "split", "split", "model", "release"]
    );
    Ok(())
}
#[test]
fn unavailable_source_missing_animation_and_empty_allocation_do_not_invent_data() -> io::Result<()>
{
    let mut d = ModelDevelopment::new(1, 8);
    let mut o = owner();
    o.source = false;
    assert_eq!(d.run(false, &mut o)?, DevelopmentResult::SourceUnavailable);
    assert_eq!(d.phase, 0);
    o.source = true;
    o.exists = false;
    o.allocate = false;
    o.log.clear();
    assert_eq!(d.run(true, &mut o)?, DevelopmentResult::Complete);
    assert!(
        !o.log
            .iter()
            .any(|s| s.starts_with("available:") || s.starts_with("publish:"))
    );
    assert!(o.log.contains(&"model".into()));
    let mut d = ModelDevelopment::new(1, 8);
    let mut o = owner();
    o.available = true;
    d.run(true, &mut o)?;
    assert!(!o.log.iter().any(|s| s.starts_with("decode:7:")));
    Ok(())
}
#[test]
fn checkpointed_phase_replays_same_decoder_protocol_and_errors_latch() -> io::Result<()> {
    let mut d = ModelDevelopment::new(1, 0);
    let mut o = owner();
    d.run(false, &mut o)?;
    assert_eq!(d.phase, 3);
    let saved = d.clone();
    d.run(false, &mut o)?;
    assert_eq!(d.phase, 4);
    d = saved;
    d.run(false, &mut o)?;
    assert_eq!(d.phase, 4);
    o.allocate = false;
    d.run(false, &mut o)?;
    assert_eq!(d.phase, 6);
    o.fail_publish = true;
    assert!(d.run(false, &mut o).is_err());
    let n = o.log.len();
    assert!(d.run(false, &mut o).is_err());
    assert_eq!(o.log.len(), n);
    Ok(())
}
