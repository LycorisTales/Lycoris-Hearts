//! A bounded asset/lifetime probe, without battle or audio simulation.
use super::*;
use lycoris_engine::{
    animation_driver::ClipAddress,
    model_resources::{Key, ModelResources, SourceLocator},
    world::{EventAssets, packing_files::PackingFiles},
};
use lycoris_formats::kods::Kods;

#[test]
#[ignore = "requires original USA ISO through LYCORIS_GAME_PATH"]
fn usa_countdown_4174_retains_authored_model_main_and_needle_then_releases_resources()
-> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) = SourceAssets::open(std::path::Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    let script = assets
        .payload(true, 2, 1)?
        .ok_or_else(|| io::Error::other("original countdown script absent"))?;
    assert_eq!(script.len(), 2360);
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(&script),
        "f34da43524795c2d06d238aadc7e34998b07c3dce315bf005f2d1937dea03a91"
    );
    assert_eq!(
        script.get(0x4d0..0x4d8),
        Some([0x1b, 1, 0, 0x80, 0x0f, 0, 8, 0].as_slice())
    );
    assets.prepare_script_resource_metadata()?;
    assets.prepare_battle_character_models(&[(4174, 1)])?;
    let packing = PackingFiles::default();
    let model = Key {
        character: 4174,
        selector: 1,
    };
    let main = Key {
        character: 4174,
        selector: 0x1401,
    };
    let needle = Key {
        character: 4174,
        selector: 0x1801,
    };
    let mut pool = ModelResources::default();
    {
        let mut locator = SourceLocator {
            assets: &mut assets,
            packing: &packing,
        };
        assert_eq!(pool.load_model(model, 0, 1, &mut locator)?, 0);
        assert_eq!(pool.load_animation(main, 1, false, None, &mut locator)?, 0);
    }
    // Model development admits the normal slot7 animation dependency. Read
    // only pending source spans, at this explicit host preparation boundary.
    for _ in 0..24 {
        let models = pool
            .models()
            .iter()
            .filter(|node| node.file.status == 2)
            .map(|node| (node.key, node.file.clone()))
            .collect::<Vec<_>>();
        for (key, file) in models {
            assert_eq!(file.source.disk, 2300);
            let bytes = assets
                .prepare_character_file(file.source)?
                .ok_or_else(|| io::Error::other("countdown model source span unavailable"))?;
            assert!(pool.complete_model(key, file.incarnation, bytes)?);
        }
        let animations = pool
            .animations()
            .iter()
            .filter(|node| node.file.status == 2)
            .map(|node| (node.key, node.file.clone()))
            .collect::<Vec<_>>();
        for (key, file) in animations {
            assert_eq!(file.source.disk, 2300);
            let bytes = assets
                .prepare_character_file(file.source)?
                .ok_or_else(|| io::Error::other("countdown animation source span unavailable"))?;
            assert!(pool.complete_animation(key, file.incarnation, bytes)?);
        }
        let mut locator = SourceLocator {
            assets: &mut assets,
            packing: &packing,
        };
        pool.run(&mut locator)?;
        if pool.get_model(model).is_ok() {
            break;
        }
    }
    let model_node = pool.get_model(model).map_err(|status| {
        io::Error::other(format!("countdown model development incomplete: {status}"))
    })?;
    let bytes = model_node
        .file
        .data
        .as_ref()
        .ok_or_else(|| io::Error::other("developed countdown model absent"))?;
    assert_eq!(bytes.len(), 125360);
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(bytes),
        "5bb0e7acd0e9890898d6c66891c938d01ee725b63bad18b9331dc7f964be9744"
    );
    assert_eq!(model_node.references, 1);
    let main_node = pool
        .animation(main)
        .ok_or_else(|| io::Error::other("countdown main resource absent"))?;
    let source = main_node
        .file
        .data
        .as_ref()
        .ok_or_else(|| io::Error::other("countdown main resource bytes absent"))?;
    let table = Kods::parse(source, 0)?;
    let member = table
        .internal_slices()?
        .into_iter()
        .find(|member| member.slot == 2)
        .ok_or_else(|| io::Error::other("countdown main motion1 absent"))?;
    let saf = source
        .get(member.offset..member.offset + member.bytes)
        .ok_or_else(|| io::Error::other("countdown main motion1 span truncated"))?;
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(saf),
        "9fd51c70b6ec44b971e43fec9fe74e45b973a5d187b2cd72710dedc8755397b1"
    );
    assert!(
        table.count <= 3 || table.internal_address(3)?.is_none(),
        "actual countdown motion has no paired private script"
    );
    for (key, slot, duration, tracks) in [(main, 3, 5941.0, 40), (needle, 7, 60.0, 1)] {
        let address = ClipAddress {
            disk: DiskIndex(2300),
            set: u32::from(key.selector),
            index: 1,
            slot,
        };
        let facts = assets
            .clip_facts_at(address, 0.0, false)?
            .ok_or_else(|| io::Error::other("countdown authored clip facts absent"))?;
        assert_eq!((facts.clip.length, facts.tracks), (duration, tracks));
        let bindings = assets
            .animation_binding_tracks(address)?
            .ok_or_else(|| io::Error::other("countdown authored bindings absent"))?;
        assert_eq!(bindings.len(), tracks);
        assert!(
            bindings
                .iter()
                .any(|track| track.name.starts_with(b"time_hari\0"))
        );
        assert!(assets.animation_script(address)?.is_none());
        assert_eq!(pool.animation(key).map(|node| node.references), Some(1));
    }
    let checkpoint = pool.clone();
    pool.release_model(model, 1);
    pool.release_animation(main, 1);
    pool.release_animation(needle, 1);
    assert!(pool.models().is_empty() && pool.animations().is_empty());
    assert_eq!(checkpoint.model(model).map(|node| node.references), Some(1));
    assert_eq!(
        checkpoint.animation(main).map(|node| node.references),
        Some(1)
    );
    assert_eq!(
        checkpoint.animation(needle).map(|node| node.references),
        Some(1)
    );
    Ok(())
}
