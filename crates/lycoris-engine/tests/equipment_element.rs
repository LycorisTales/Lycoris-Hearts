use lycoris_engine::equipment_element::EquipmentElement;
#[test]
fn removal_releases_slot_before_fade_and_preserves_error_state() -> std::io::Result<()> {
    use lycoris_engine::equipment_element::EquipmentRemovalOwner;
    struct Removal {
        available: bool,
        fail: bool,
        calls: Vec<u8>,
    }
    impl EquipmentRemovalOwner<u32> for Removal {
        type FadeContext = u32;
        fn prepare_fade(&mut self, c: &u32) -> std::io::Result<Option<u32>> {
            assert_eq!(*c, 42);
            self.calls.push(0);
            Ok(self.available.then_some(7))
        }
        fn play_fade(&mut self, c: &u32, d: f32) -> std::io::Result<()> {
            assert_eq!(*c, 7);
            assert_eq!(d, 10.);
            self.calls.push(1);
            Ok(())
        }
        fn queue_delete(&mut self, c: &u32, t: &u32) -> std::io::Result<()> {
            assert_eq!((*c, *t), (7, 42));
            self.calls.push(2);
            if self.fail {
                Err(std::io::Error::other("queue failed"))
            } else {
                Ok(())
            }
        }
        fn delete_immediately(&mut self, c: &u32) -> std::io::Result<()> {
            assert_eq!(*c, 42);
            self.calls.push(3);
            Ok(())
        }
    }
    for (duration, available, fail, expected) in [
        (0., true, false, vec![3]),
        (-0., true, false, vec![3]),
        (10., false, false, vec![0, 3]),
        (10., true, false, vec![0, 1, 2]),
        (10., true, true, vec![0, 1, 2]),
    ] {
        let mut e = EquipmentElement::<u32>::default();
        e.models[0].character = Some(42);
        e.models[0].number = 3042;
        e.models[0].flags = 0xff;
        let mut owner = Removal {
            available,
            fail,
            calls: vec![],
        };
        assert_eq!(e.delete(0, duration, &mut owner).is_err(), fail);
        assert!(e.models[0].character.is_none());
        assert_eq!(e.models[0].number, 3042);
        assert_eq!(e.models[0].flags, 0xfe);
        e.delete(0, duration, &mut owner)?;
        e.delete(2, duration, &mut owner)?;
        assert_eq!(owner.calls, expected);
    }
    Ok(())
}
