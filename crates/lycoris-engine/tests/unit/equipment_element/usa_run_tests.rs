use super::*;
#[derive(Default)]
struct Owner {
    calls: Vec<String>,
    loading: i32,
    hidden: bool,
    failure: bool,
}
impl EquipmentRunOwner<u32> for Owner {
    fn is_loading(&mut self, child: &u32, mask: u16) -> io::Result<i32> {
        assert_eq!(mask, 0xffff);
        self.calls.push(format!("load:{child}"));
        Ok(self.loading)
    }
    fn parent_no_render(&mut self, parent: &u32) -> io::Result<bool> {
        self.calls.push(format!("parent:{parent}"));
        Ok(self.hidden)
    }
    fn attach_data(&mut self, child: &u32, hidden: bool) -> io::Result<()> {
        self.calls.push(format!("data:{child}:{hidden}"));
        Ok(())
    }
    fn attach_parent(&mut self, child: &u32, parent: &u32, bone: &[u8; 9]) -> io::Result<bool> {
        assert_eq!(bone[8], 0);
        self.calls.push(format!(
            "attach:{child}:{parent}:{}",
            String::from_utf8_lossy(&bone[..8])
        ));
        Ok(!self.failure)
    }
    fn delete_character(&mut self, child: &u32) -> io::Result<()> {
        self.calls.push(format!("delete:{child}"));
        Ok(())
    }
    fn reset_transform(&mut self, child: &u32) -> io::Result<()> {
        self.calls.push(format!("reset:{child}"));
        Ok(())
    }
    fn clear_collision(&mut self, child: &u32) -> io::Result<()> {
        self.calls.push(format!("collision:{child}"));
        Ok(())
    }
    fn clear_render_flags(&mut self, child: &u32) -> io::Result<()> {
        self.calls.push(format!("flags:{child}"));
        Ok(())
    }
    fn play_attach_fade(&mut self, child: &u32, duration: f32) -> io::Result<()> {
        self.calls
            .push(format!("fade:{child}:{:08x}", duration.to_bits()));
        Ok(())
    }
}
fn element() -> EquipmentElement<u32> {
    EquipmentElement {
        category: 1,
        attachment_code: 12,
        models: [
            EquipmentModelSlot {
                number: 3001,
                flags: 0xf4,
                character: Some(1),
            },
            EquipmentModelSlot {
                number: 3186,
                flags: 4,
                character: Some(2),
            },
        ],
        ..Default::default()
    }
}
#[test]
fn loading_holds_each_child_including_missing_manager_minus_one() -> io::Result<()> {
    for loading in [1, -1] {
        let mut element = element();
        let mut owner = Owner {
            loading,
            ..Default::default()
        };
        element.run(&7, 0., &mut owner)?;
        assert_eq!(owner.calls, ["load:1", "load:2"]);
        assert_eq!(element.models[0].flags, 0xf4);
        assert_eq!(element.models[1].flags, 4);
    }
    Ok(())
}
#[test]
fn two_slot_success_preserves_order_and_completed_slots_run_again() -> io::Result<()> {
    let mut element = element();
    let mut owner = Owner {
        hidden: true,
        ..Default::default()
    };
    element.run(&7, 0., &mut owner)?;
    let expected = [
        "load:1",
        "parent:7",
        "data:1:true",
        "attach:1:7:Weapon12",
        "reset:1",
        "collision:1",
        "flags:1",
        "load:2",
        "parent:7",
        "data:2:true",
        "attach:2:7:Weapon12",
        "reset:2",
        "collision:2",
        "flags:2",
    ];
    assert_eq!(owner.calls, expected);
    assert_eq!(element.models[0].flags, 0xf9);
    assert_eq!(element.models[1].flags, 9);
    owner.calls.clear();
    element.run(&7, 0., &mut owner)?;
    assert_eq!(owner.calls, expected);
    Ok(())
}
#[test]
fn attach_failure_deletes_and_clears_both_aliases_before_next_slot() -> io::Result<()> {
    let mut element = element();
    element.models[1].character = Some(1);
    let mut owner = Owner {
        failure: true,
        hidden: true,
        ..Default::default()
    };
    element.run(&7, 3., &mut owner)?;
    assert_eq!(
        owner.calls,
        [
            "load:1",
            "parent:7",
            "data:1:true",
            "attach:1:7:Weapon12",
            "delete:1"
        ]
    );
    assert!(element.models.iter().all(|s| s.character.is_none()));
    assert_eq!(element.models[0].flags, 0xfa);
    assert_eq!(element.models[1].flags, 6);
    owner.calls.clear();
    element.run(&7, 3., &mut owner)?;
    assert!(owner.calls.is_empty());
    Ok(())
}
#[test]
fn null_disabled_and_outside_model_band_follow_distinct_paths() -> io::Result<()> {
    let mut element = element();
    let mut owner = Owner::default();
    element.models[0].character = None;
    element.models[1].flags = 3;
    element.run(&7, 0., &mut owner)?;
    assert!(owner.calls.is_empty());
    element.models[0].character = Some(1);
    element.models[0].number = 3000;
    element.models[1].flags = 4;
    element.models[1].number = 3187;
    element.run(&7, 0., &mut owner)?;
    assert_eq!(owner.calls, ["load:1", "load:2"]);
    assert_eq!(element.models[0].flags, 0xf8);
    assert_eq!(element.models[1].flags, 8);
    Ok(())
}
#[test]
fn bone_digits_and_nonzero_fade_include_negative_and_nan() -> io::Result<()> {
    for (category, prefix) in [(2, "Shield"), (3, "Acceso")] {
        // Code153 produces quotient15 ('?') and remainder3, not "153".
        let mut element = element();
        element.category = category;
        element.attachment_code = 153;
        element.models[1].character = None;
        let mut owner = Owner::default();
        let duration = if category == 2 { -2.0 } else { f32::NAN };
        element.run(&7, duration, &mut owner)?;
        assert!(owner.calls.contains(&format!("attach:1:7:{prefix}?3")));
        assert_eq!(
            owner.calls.last(),
            Some(&format!("fade:1:{:08x}", duration.to_bits()))
        );
    }
    Ok(())
}
