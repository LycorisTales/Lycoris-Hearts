use super::*;

const NAME: [u32; 2] = [0x3132_6172, 9530];

fn actor(index: u16) -> ActorId {
    ActorId {
        index,
        generation: 1,
    }
}

fn image(digest: &str) -> Arc<TailTexture> {
    let mut bytes = vec![0u8; 32];
    bytes[0x14..0x18].copy_from_slice(&NAME[0].to_le_bytes());
    bytes[0x18..0x1c].copy_from_slice(&NAME[1].to_le_bytes());
    Arc::new(TailTexture {
        bytes: Arc::from(bytes),
        content_digest: digest.into(),
        fis_offset: 0,
        csa: 0,
        width: 64,
        height: 32,
        raw_rgba: false,
        clamp: false,
    })
}

fn handler(entries: &[&str]) -> TextureHandler {
    TextureHandler {
        object: ColourObjectId {
            tree_offset: 0x120,
            node: 2,
        },
        textures: entries
            .iter()
            .map(|digest| NamedTexture {
                name: NAME,
                texture: image(digest),
            })
            .collect(),
    }
}

fn layout(entries: &[&str]) -> TextureDatabaseLayout {
    TextureDatabaseLayout {
        handlers: vec![handler(entries)],
    }
}

#[test]
fn renderer_birth_order_is_reverse_and_texture_entry_order_is_forward() -> io::Result<()> {
    let mut registry = TextureRegistry::default();
    registry.attach(actor(1), Some(&layout(&["old-first", "old-second"])))?;
    registry.attach(actor(2), Some(&layout(&["new-first", "new-second"])))?;
    assert_eq!(registry.search(NAME)?.unwrap().content_digest, "new-first");
    registry.release(actor(2));
    assert_eq!(registry.search(NAME)?.unwrap().content_digest, "old-first");
    registry.attach(actor(1), Some(&layout(&["replacement"])))?;
    assert_eq!(
        registry.search(NAME)?.unwrap().content_digest,
        "replacement"
    );
    registry.release(actor(1));
    assert!(registry.search(NAME)?.is_none());
    Ok(())
}

#[test]
fn direct_tail_packet_keeps_its_admitted_fis_after_the_producing_model_is_detached()
-> io::Result<()> {
    let mut registry = TextureRegistry::default();
    registry.attach(actor(1), Some(&layout(&["model"])))?;
    let held = registry.search(NAME)?.unwrap();
    registry.attach_tail(7, Some(&held))?;
    registry.release(actor(1));
    assert!(Arc::ptr_eq(&registry.search(NAME)?.unwrap(), &held));
    registry.attach_tail(8, None)?;
    assert!(Arc::ptr_eq(&registry.search(NAME)?.unwrap(), &held));
    registry.retain_tails(&[8]);
    assert!(registry.search(NAME)?.is_none());
    registry.retain_tails(&[]);
    assert!(registry.is_empty());
    Ok(())
}
