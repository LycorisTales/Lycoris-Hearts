use lycoris_engine::equipment_element::{EquipmentElement, EquipmentModelOwner};
#[derive(Default)]
struct Owner {
    calls: Vec<(u8, u32, u32)>,
    fail_load: bool,
}
impl EquipmentModelOwner<u32> for Owner {
    fn request_data(&mut self, n: u16) -> std::io::Result<()> {
        self.calls.push((0, u32::from(n), 0));
        Ok(())
    }
    fn empty_variant(&mut self, n: u16) -> std::io::Result<u32> {
        self.calls.push((1, u32::from(n), 0));
        Ok(0x80000007)
    }
    fn create_character(&mut self, n: u16, p: u32) -> std::io::Result<Option<u32>> {
        self.calls.push((2, u32::from(n), p));
        Ok(Some(42))
    }
    fn load_character(&mut self, c: &u32) -> std::io::Result<()> {
        self.calls.push((3, *c, 0));
        if self.fail_load {
            Err(std::io::Error::other("load failed"))
        } else {
            Ok(())
        }
    }
}
#[test]
fn model_creation_orders_requests_and_retains_failed_load_state() -> std::io::Result<()> {
    let mut e = EquipmentElement::<u32>::default();
    let mut o = Owner::default();
    for (i, n) in [(2, 3042), (0, 3000), (0, 3187)] {
        e.set_number(i, n, &mut o)?;
    }
    assert!(o.calls.is_empty());
    e.set_number(0, 3042, &mut o)?;
    e.set_number(0, 3043, &mut o)?;
    assert_eq!(o.calls, [(0, 3042, 0)]);
    e.category = 3;
    e.models[0].flags = 0xf3;
    e.create(0, 0x12340003, 2, &mut o)?;
    assert_eq!(
        o.calls,
        [
            (0, 3042, 0),
            (1, 3042, 0),
            (2, 3042, 0xb0200307),
            (3, 42, 0)
        ]
    );
    assert_eq!(e.models[0].flags, 0xf7);
    e.create(0, 0, 0, &mut o)?;
    assert_eq!(o.calls.len(), 4);
    e.set_number(1, 3186, &mut o)?;
    o.fail_load = true;
    assert!(e.create(1, 3, 0, &mut o).is_err());
    assert_eq!(e.models[1].character, Some(42));
    assert_eq!(e.models[1].flags, 0);
    Ok(())
}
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
#[test]
fn destruction_releases_each_model_then_animation_in_slot_order() -> std::io::Result<()> {
    use lycoris_engine::equipment_element::{EquipmentRemovalOwner, EquipmentResourceOwner};
    struct Release {
        calls: Vec<(u8, u32)>,
        fail: bool,
    }
    impl EquipmentRemovalOwner<u32> for Release {
        type FadeContext = ();
        fn prepare_fade(&mut self, _: &u32) -> std::io::Result<Option<()>> {
            unreachable!()
        }
        fn play_fade(&mut self, _: &(), _: f32) -> std::io::Result<()> {
            unreachable!()
        }
        fn queue_delete(&mut self, _: &(), _: &u32) -> std::io::Result<()> {
            unreachable!()
        }
        fn delete_immediately(&mut self, c: &u32) -> std::io::Result<()> {
            self.calls.push((0, *c));
            Ok(())
        }
    }
    impl EquipmentResourceOwner<u32> for Release {
        fn release_model(&mut self, n: u16) -> std::io::Result<()> {
            self.calls.push((1, u32::from(n)));
            Ok(())
        }
        fn release_animation(&mut self, n: u16) -> std::io::Result<()> {
            self.calls.push((2, u32::from(n)));
            if self.fail {
                Err(std::io::Error::other("release failed"))
            } else {
                Ok(())
            }
        }
    }
    for fail in [false, true] {
        let mut e = EquipmentElement::<u32>::default();
        e.models[0].number = 3042;
        e.models[0].character = Some(42);
        e.models[1].number = 3043; // asset loaded, no live character
        let mut o = Release {
            calls: vec![],
            fail,
        };
        assert_eq!(e.destroy(0., &mut o).is_err(), fail);
        let mut expected = vec![(0, 42), (1, 3042), (2, 3042)];
        if !fail {
            expected.extend([(1, 3043), (2, 3043)]);
        }
        assert_eq!(o.calls, expected);
    }
    Ok(())
}
