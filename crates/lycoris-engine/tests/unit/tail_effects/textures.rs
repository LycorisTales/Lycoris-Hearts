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
fn unresolved_renderer_blocks_only_matches_older_than_its_actual_registration() -> io::Result<()> {
    let mut registry = TextureRegistry::default();
    registry.attach(actor(1), None)?;
    registry.attach(actor(2), Some(&layout(&["newer-proven"])))?;
    assert_eq!(
        registry.search(NAME)?.unwrap().content_digest,
        "newer-proven"
    );
    assert_eq!(
        registry.search([0, 0]).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    registry.attach(actor(3), None)?;
    assert_eq!(
        registry.search(NAME).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    registry.release(actor(3));
    assert_eq!(
        registry.search(NAME)?.unwrap().content_digest,
        "newer-proven"
    );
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

#[test]
fn rejected_renderer_budget_preserves_the_previous_database_and_lookup() -> io::Result<()> {
    let mut registry = TextureRegistry::default();
    registry.attach(actor(1), Some(&layout(&["retained"])))?;
    let before = registry.clone();
    let incoming = TextureDatabaseLayout {
        handlers: vec![handler(&[]); 65_536],
    };
    assert!(registry.attach(actor(2), Some(&incoming)).is_err());
    assert_eq!(registry, before);
    assert_eq!(registry.search(NAME)?.unwrap().content_digest, "retained");
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source"]
fn all_authored_combat_tail_materials_resolve_from_their_actual_model_one_handler()
-> Result<(), Box<dyn std::error::Error>> {
    use lycoris_formats::{source, vfs};
    let path = std::env::var_os("LYCORIS_GAME_PATH").ok_or("game path missing")?;
    let source = source::open_source(std::path::Path::new(&path), source::DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), source::DEFAULT_READ_LIMIT as usize);
    // Source census of all 24 creates: these nine model-one producers cover
    // the three exact name/key pairs used by their authored Command37 calls.
    for (index, (package, name)) in [
        (2160, [0x3030_6172, 6012]),
        (2320, [0x3030_6172, 6012]),
        (2195, NAME),
        (2236, NAME),
        (2308, NAME),
        (2382, NAME),
        (2385, [0x3030_6172, 6933]),
        (2390, [0x3030_6172, 6933]),
        (2396, [0x3030_6172, 6933]),
    ]
    .into_iter()
    .enumerate()
    {
        let address = format!("{package}#0.1/1~0").parse()?;
        let bytes = Arc::<[u8]>::from(files.read(&address)?);
        let layout = TextureDatabaseLayout::from_package(bytes)?;
        let mut registry = TextureRegistry::default();
        registry.attach(actor(index as u16), Some(&layout))?;
        let texture = registry.search(name)?.ok_or("authored Tail FIS missing")?;
        assert!(texture.width > 0 && texture.height > 0, "package {package}");
        assert_eq!(
            &texture.bytes[texture.fis_offset..texture.fis_offset + 4],
            b"FIS\0"
        );
    }
    Ok(())
}
