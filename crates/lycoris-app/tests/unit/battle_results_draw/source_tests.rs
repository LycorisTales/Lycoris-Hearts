use super::*;
use crate::overlay_pass::{COLOUR_FORMAT, OverlayDraw, OverlayPass, read_texture};
use egui_wgpu::wgpu;
use lycoris_engine::{
    actors::ActorId,
    combat::{
        results_presentation::{
            ResultCharacter, ResultDrop, ResultsCommand, ResultsPresentationHost, ResultsState,
            ResultsWindowFacts, ResultsWindowManager, SKILL_TEXT, TECHNIQUE_TEXT_BASE,
        },
        reward_results::{LevelGrowth, ReflectionRecord, ResultInventoryRow},
        rewards::{DroppedItem, SkillLevelUp},
        tactics_presentation::{
            AnalysisDataFrame, AnalysisWindowManager, TacticsCharacterRow, TacticsItemRow,
            TacticsMode, TacticsPanel, TacticsPresentationHost, TacticsSubMode,
            TacticsWindowCommand, TacticsWindowFacts, TacticsWindowManager,
        },
        window_frame::BattleWindowTexture,
    },
    inventory::ItemInfo,
    pad,
    world::EventAssets,
};
use lycoris_session_assets::{SourceAssets, item_window::CharaNameWords};
use std::{collections::BTreeSet, path::PathBuf};

/// The PAF/text/texture sources are retail USA data. The reward records are
/// deliberately constructed inputs to exercise each UI branch independently
/// of a particular save or encounter; this is not an original console image.
struct NativeHost {
    archive: Arc<paf::PafArchive>,
    wide: bool,
    rows: Vec<ResultInventoryRow>,
    status: BTreeMap<u32, (bool, i32, u8)>,
    requested: BTreeSet<u16>,
}
impl NativeHost {
    fn selected(&self, member: u16) -> io::Result<u16> {
        if self.wide
            && let Some(next) = member.checked_add(1)
            && usize::from(next) < self.archive.kods()?.count
            && self
                .archive
                .member(usize::from(next), &paf::Limits::default())?
                .is_some()
        {
            return Ok(next);
        }
        Ok(member)
    }
}
impl ResultsPresentationHost for NativeHost {
    fn optional_paf(&mut self, member: u16) -> io::Result<Option<Arc<paf::Paf>>> {
        let selected = self.selected(member)?;
        self.requested.insert(selected);
        self.archive
            .member(usize::from(selected), &paf::Limits::default())
            .map(|source| source.map(Arc::new))
    }
    fn paf(&mut self, member: u16) -> io::Result<Arc<paf::Paf>> {
        let selected = self.selected(member)?;
        self.requested.insert(selected);
        self.archive
            .member(usize::from(selected), &paf::Limits::default())?
            .map(Arc::new)
            .ok_or_else(|| invalid(format!("USA Results PAF 4/{selected:#x} absent")))
    }
    fn paf_offset(&mut self, member: u16) -> io::Result<i16> {
        if !self.wide {
            return Ok(0);
        }
        let member = self.selected(member)?;
        let kods = self.archive.kods()?;
        if kods.has_second_table {
            Ok(kods.raw(usize::from(member), true)? as i16)
        } else {
            Ok(0)
        }
    }
    fn wide(&self) -> bool {
        self.wide
    }
    fn execute(&mut self, command: ResultsCommand) -> io::Result<()> {
        if let ResultsCommand::Recover { character, hp_max } = command {
            self.status.insert(character, (true, hp_max, 0));
        }
        Ok(())
    }
    fn swap(&mut self, index: u32, incoming: ItemInfo) -> io::Result<Option<ItemInfo>> {
        let row = self
            .rows
            .iter_mut()
            .find(|row| row.inventory_index == index)
            .ok_or_else(|| invalid("Results fixture inventory index absent"))?;
        if row.unavailable {
            return Ok(None);
        }
        Ok(Some(std::mem::replace(&mut row.item, incoming)))
    }
    fn inventory(&mut self) -> io::Result<Vec<ResultInventoryRow>> {
        Ok(self.rows.clone())
    }
    fn character_status(
        &mut self,
        character: u32,
        _actor: Option<ActorId>,
    ) -> io::Result<(bool, i32, u8)> {
        self.status
            .get(&character)
            .copied()
            .ok_or_else(|| invalid("Results fixture character absent"))
    }
}

impl TacticsPresentationHost for NativeHost {
    fn paf(&mut self, member: u16) -> io::Result<Arc<paf::Paf>> {
        ResultsPresentationHost::paf(self, member)
    }
    fn paf_offset(&mut self, member: u16) -> io::Result<i16> {
        ResultsPresentationHost::paf_offset(self, member)
    }
    fn wide(&self) -> bool {
        self.wide
    }
    fn execute(&mut self, _command: TacticsWindowCommand) -> io::Result<()> {
        Ok(())
    }
}
fn tactics_tick(
    manager: &mut TacticsWindowManager,
    facts: &TacticsWindowFacts,
    host: &mut NativeHost,
    input: u16,
) -> io::Result<()> {
    manager.run_primitives(1.0);
    manager.run(facts, input, input, 1.0, host)
}
fn tactics_idle(
    manager: &mut TacticsWindowManager,
    facts: &TacticsWindowFacts,
    host: &mut NativeHost,
    count: usize,
) -> io::Result<()> {
    for _ in 0..count {
        tactics_tick(manager, facts, host, 0)?;
    }
    Ok(())
}
fn tick(manager: &mut ResultsWindowManager, host: &mut NativeHost, input: u16) -> io::Result<()> {
    manager.run_primitives(1.0);
    manager.run(input, input, 1.0, host)
}
fn idle(manager: &mut ResultsWindowManager, host: &mut NativeHost, count: usize) -> io::Result<()> {
    for _ in 0..count {
        tick(manager, host, 0)?;
    }
    Ok(())
}
fn reach_panel(
    manager: &mut ResultsWindowManager,
    host: &mut NativeHost,
    panel: ResultsPanel,
) -> io::Result<()> {
    for _ in 0..3000 {
        if manager.frames().iter().any(|frame| frame.panel == panel) {
            return Ok(());
        }
        let input = if manager.accepting_input() {
            pad::CROSS
        } else {
            0
        };
        tick(manager, host, input)?;
    }
    Err(invalid(format!(
        "Results fixture failed to reach {panel:?}; state {:?}, result {}",
        manager.state, manager.result
    )))
}

fn item(number: u16, quantity: u8) -> ItemInfo {
    let [low, high] = number.to_le_bytes();
    ItemInfo([low, high, quantity, 0])
}
fn output_directory() -> io::Result<PathBuf> {
    let root = PathBuf::from(std::env::var_os("LYCORIS_APP_TEST_OUTPUT").ok_or_else(|| {
        io::Error::other("LYCORIS_APP_TEST_OUTPUT is required for Results captures")
    })?);
    std::fs::create_dir_all(&root)?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let output = root.join(format!("native-results-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&output)?;
    Ok(output)
}

struct Capture<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    pass: OverlayPass,
    frame: BattleWindowFrame,
    page: &'a ResultsDrawPage,
    font: &'a Font,
    output: PathBuf,
    reports: Vec<serde_json::Value>,
}
impl Capture<'_> {
    fn render(
        &mut self,
        name: &str,
        manager: &ResultsWindowManager,
        display: DisplayMode,
    ) -> io::Result<()> {
        let mut items = Vec::new();
        let mut images = Vec::new();
        let mut diagnostics = Vec::new();
        self.frame.primitives.clear();
        self.frame.menus.clear();
        self.frame.results = manager.frames();
        assert!(
            !self.frame.results.is_empty(),
            "Results fixture frame is empty: {name}"
        );
        draw(
            &mut items,
            &mut images,
            &self.frame,
            &self.frame.results,
            self.page,
            display,
            self.font,
            None,
            &mut diagnostics,
        )?;
        assert!(
            !items.is_empty(),
            "USA Results drawer produced no quads: {name}: {diagnostics:?}"
        );
        assert!(
            !images.is_empty(),
            "USA Results source textures were not published: {name}"
        );
        assert!(
            diagnostics.is_empty(),
            "USA Results source draw diagnostics: {name}: {diagnostics:?}"
        );
        let mut image_ids = BTreeMap::new();
        for image in &images {
            if let Some((key, dimensions)) =
                image_ids.insert(image.key.id, (image.key, image.dimensions))
            {
                assert_eq!(
                    (key, dimensions),
                    (image.key, image.dimensions),
                    "Results conflicting texture publication in {name}: ID {:#x}",
                    image.key.id
                );
            }
        }
        for quad in &items {
            assert!(quad.rect.iter().all(|coordinate| coordinate.is_finite()));
            if let Some(texture) = &quad.texture {
                assert!(
                    images.iter().any(|image| image.key == texture.key),
                    "USA Results quad lacks its prepared texture: {name}"
                );
            }
        }
        // Restored manager state must publish exactly the same source-backed
        // quads and textures. This also checks the snapshots used by transport.
        let restored = manager.clone();
        let mut restored_items = Vec::new();
        let mut restored_images = Vec::new();
        draw(
            &mut restored_items,
            &mut restored_images,
            &self.frame,
            &restored.frames(),
            self.page,
            display,
            self.font,
            None,
            &mut Vec::new(),
        )?;
        assert_eq!(
            items, restored_items,
            "Results checkpoint draw mismatch: {name}"
        );
        assert_eq!(
            images, restored_images,
            "Results checkpoint texture mismatch: {name}"
        );

        self.submit(
            name,
            display,
            format!("{:?}", manager.state),
            self.frame
                .results
                .iter()
                .map(|frame| format!("{:?}", frame.panel))
                .collect(),
            items,
            images,
        )
    }
    fn render_tactics(
        &mut self,
        name: &str,
        manager: &TacticsWindowManager,
        page: &crate::battle_tactics_draw::TacticsDrawPage,
        display: DisplayMode,
    ) -> io::Result<()> {
        self.frame.results.clear();
        self.frame.primitives = manager.primitive_frames();
        self.frame.menus = manager.menu_frames();
        let (mut items, mut images, mut diagnostics) = (Vec::new(), Vec::new(), Vec::new());
        crate::battle_window_draw::draw(&mut items, &mut images, &self.frame, display)?;
        crate::battle_tactics_draw::draw(
            &mut items,
            &mut images,
            &self.frame,
            page,
            display,
            self.font,
            None,
            &mut diagnostics,
        )?;
        assert!(
            diagnostics.is_empty(),
            "USA Tactics source diagnostics {name}: {diagnostics:?}"
        );
        let mut restored_frame = self.frame.clone();
        let restored = manager.clone();
        restored_frame.primitives = restored.primitive_frames();
        restored_frame.menus = restored.menu_frames();
        let (mut restored_items, mut restored_images) = (Vec::new(), Vec::new());
        crate::battle_window_draw::draw(
            &mut restored_items,
            &mut restored_images,
            &restored_frame,
            display,
        )?;
        crate::battle_tactics_draw::draw(
            &mut restored_items,
            &mut restored_images,
            &restored_frame,
            page,
            display,
            self.font,
            None,
            &mut Vec::new(),
        )?;
        assert_eq!(
            items, restored_items,
            "Tactics checkpoint draw mismatch: {name}"
        );
        assert_eq!(
            images, restored_images,
            "Tactics checkpoint texture mismatch: {name}"
        );
        self.submit(
            name,
            display,
            format!("{:?}/{:?}", manager.mode, manager.sub_mode),
            self.frame
                .menus
                .iter()
                .map(|frame| format!("{:?}", frame.panel))
                .collect(),
            items,
            images,
        )
    }
    fn render_analysis(
        &mut self,
        name: &str,
        manager: &AnalysisWindowManager,
        page: &crate::battle_tactics_draw::TacticsDrawPage,
        display: DisplayMode,
    ) -> io::Result<()> {
        self.frame.results.clear();
        self.frame.primitives = manager.primitive_frames();
        self.frame.menus = manager.menu_frames();
        let (mut items, mut images, mut diagnostics) = (Vec::new(), Vec::new(), Vec::new());
        crate::battle_window_draw::draw(&mut items, &mut images, &self.frame, display)?;
        crate::battle_tactics_draw::draw(
            &mut items,
            &mut images,
            &self.frame,
            page,
            display,
            self.font,
            None,
            &mut diagnostics,
        )?;
        assert!(
            diagnostics.is_empty(),
            "USA Analyze source diagnostics: {diagnostics:?}"
        );
        let restored = manager.clone();
        assert_eq!(self.frame.menus, restored.menu_frames());
        self.submit(
            name,
            display,
            format!("Analyze/{}", manager.result),
            self.frame
                .menus
                .iter()
                .map(|frame| format!("{:?}", frame.panel))
                .collect(),
            items,
            images,
        )
    }
    fn submit(
        &mut self,
        name: &str,
        display: DisplayMode,
        state: String,
        panels: Vec<String>,
        mut items: Vec<overlay::OverlayItem>,
        images: Vec<overlay::OverlayImage>,
    ) -> io::Result<()> {
        assert!(
            !items.is_empty() && !images.is_empty(),
            "USA battle UI source draw is empty: {name}"
        );
        let mut ids = BTreeMap::new();
        for image in &images {
            if let Some(previous) = ids.insert(image.key.id, (image.key, image.dimensions)) {
                assert_eq!(
                    previous,
                    (image.key, image.dimensions),
                    "battle UI texture ID conflict: {name}/{:#x}",
                    image.key.id
                );
            }
        }
        for item in &items {
            assert!(item.rect.iter().all(|value| value.is_finite()));
            if let Some(texture) = &item.texture {
                assert!(
                    images.iter().any(|image| image.key == texture.key),
                    "battle UI texture absent: {name}"
                );
            }
        }
        overlay::submission_order(&mut items);
        let wide = display == DisplayMode::SixteenNine;
        let [width, height] = if wide { [1280, 720] } else { [640, 480] };
        let placement = overlay::Placement::draw_target([width, height])?;
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("native Results source capture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOUR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("native Results capture backdrop"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 32.0 / 255.0,
                            g: 32.0 / 255.0,
                            b: 32.0 / 255.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        self.queue.submit([encoder.finish()]);
        self.pass.composite(
            self.device,
            self.queue,
            OverlayDraw {
                target: &view,
                canvas: [width, height],
                placement: &placement,
                items: &items,
                images: &images,
            },
        )?;
        let pixels = read_texture(self.device, self.queue, &target, width, height)?;
        assert_eq!(pixels.len(), width as usize * height as usize * 4);
        let changed = pixels
            .chunks_exact(4)
            .filter(|pixel| pixel[..3] != [32, 32, 32])
            .count();
        assert!(
            changed > 500,
            "Results GPU capture has no visible source art: {name}"
        );
        let mode = if wide { "16x9" } else { "4x3" };
        let file = std::fs::File::create(self.output.join(format!("{name}-{mode}.png")))?;
        let mut png = png::Encoder::new(file, width, height);
        png.set_color(png::ColorType::Rgba);
        png.set_depth(png::BitDepth::Eight);
        png.write_header()?.write_image_data(&pixels)?;
        let mut source_digest = Sha256::new();
        source_digest.update(&pixels);
        self.reports.push(serde_json::json!({
            "name": name, "display": mode, "state": state,
            "panels": panels,
            "quads": items.len(), "images": images.len(), "changed_pixels": changed,
            "rgba_sha256": format!("{:02x?}", source_digest.finish()),
        }));
        Ok(())
    }
}

#[test]
#[ignore = "requires actual USA LYCORIS_GAME_SOURCE, LYCORIS_APP_TEST_OUTPUT and a GPU"]
fn actual_usa_results_rewards_learning_overflow_gpu_capture() -> io::Result<()> {
    let path = PathBuf::from(
        std::env::var_os("LYCORIS_GAME_SOURCE")
            .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
            .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE USA source is required"))?,
    );
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(
        build,
        GameBuild::Usa,
        "Results source fixture requires retail USA"
    );
    let tables = assets
        .prepare_battle_tables()?
        .ok_or_else(|| invalid("Results tables absent"))?;
    let archive = assets
        .script_paf(4)?
        .ok_or_else(|| invalid("USA battle PAF 4 absent"))?;
    let page = ResultsDrawPage::load(source.as_ref(), build)?;
    let tactics_page = crate::battle_tactics_draw::TacticsDrawPage::load(source.as_ref(), build)?;
    let font = Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )?;
    let names = CharaNameWords::load(source.as_ref(), build)?;
    let parameters =
        lycoris_formats::item_parameters::ItemParameters::parse(&tables.item_parameters, 4096)?;
    let mut tactics_facts = TacticsWindowFacts {
        hero: Some(ActorId {
            index: 0,
            generation: 1,
        }),
        hero_character: 1,
        hero_live: true,
        hero_leader: true,
        can_pause: true,
        can_item: true,
        can_tactics: true,
        ..Default::default()
    };
    for number in 0..tables.item_parameters.len() / 28 {
        let number = u16::try_from(number).map_err(io::Error::other)?;
        let record = parameters.record(u32::from(number))?;
        if record.kind() == 7
            && record.bytes()[0x15] & 4 != 0
            && !page.item_names.words(number).is_empty()
            && page.descriptions.packet(number).is_some()
        {
            tactics_facts.items.push(TacticsItemRow {
                number,
                count: 1 + tactics_facts.items.len() as u8,
                flags: 0,
                use_style: (record.bytes()[0x15] >> 3) & 7,
                special_effect: record.special_effect() & 0x0fff,
            });
            if tactics_facts.items.len() == 12 {
                break;
            }
        }
    }
    assert_eq!(
        tactics_facts.items.len(),
        12,
        "USA source needs twelve usable named battle items"
    );
    for index in 0..4 {
        let character = 1 + index as u16;
        let mut name = [0; 16];
        for (destination, source) in name.iter_mut().zip(names.words(character)) {
            *destination = source;
        }
        tactics_facts.party[index] = Some(TacticsCharacterRow {
            character,
            instance: 0,
            actor: Some(ActorId {
                index: index as u16,
                generation: 1,
            }),
            hp: 100,
            previous_hp: 100,
            hp_max: 120,
            enabled: true,
            name,
            ..Default::default()
        });
    }
    let tactics = lycoris_formats::battle_sets::BattleSetFile::parse(
        &tables.tactics,
        lycoris_formats::battle_sets::BattleSetKind::Tactics,
        lycoris_formats::apc::ApcLimits::default(),
    )?;
    for number in 0..tactics_facts.tactics.len() {
        tactics_facts.tactics[number] = tactics.tactics_metadata(number as u16).copied();
        tactics_facts.unlocked_tactics[number] = tactics_facts.tactics[number].is_some();
        tactics_facts.affordable_tactics[number] = tactics_facts.tactics[number].is_some();
    }
    assert!(
        tactics_facts.unlocked_tactics[9..=30]
            .iter()
            .filter(|value| **value)
            .count()
            > 8
    );
    let enemy = tables
        .enemy_parameters
        .chunks_exact(108)
        .find(|row| u16::from_le_bytes([row[0x26], row[0x27]]) >= 1000)
        .ok_or_else(|| invalid("USA source enemy name row absent"))?;
    let analysis_facts = AnalysisDataFrame {
        row: TacticsCharacterRow {
            character: u16::from_le_bytes([enemy[0x26], enemy[0x27]]),
            actor: Some(ActorId {
                index: 7,
                generation: 1,
            }),
            hp: 17,
            hp_max: 50,
            name: std::array::from_fn(|index| {
                u16::from_le_bytes([enemy[0x2c + index * 2], enemy[0x2d + index * 2]])
            }),
            enabled: true,
            ..Default::default()
        },
        level: 6,
        defence_element: 3,
        special_effects: 0x2000,
        ..Default::default()
    };
    let mut text: BTreeMap<u32, Arc<[u8]>> = tables
        .battle_window_text
        .iter()
        .map(|(member, bytes)| (u32::from(*member), bytes.clone()))
        .collect();
    text.insert(SKILL_TEXT, tables.results_skill_names.clone());
    text.insert(
        TECHNIQUE_TEXT_BASE + 1,
        assets
            .prepared_camp_technique_names(1, 0, 1)?
            .ok_or_else(|| invalid("USA prepared Jack technique-name RMF absent"))?,
    );
    let mut thresholds = [0; 100];
    for level in 0..99 {
        thresholds[level] = assets
            .party_experience_threshold(1, level as u8)?
            .ok_or_else(|| invalid("USA prepared experience threshold absent"))?;
    }
    let reward_exp = u32::try_from(thresholds[1].max(0))
        .map_err(io::Error::other)?
        .checked_add(100)
        .ok_or_else(|| invalid("Results fixture EXP overflow"))?;
    let item_numbers: Vec<_> = (1..page.icons.records())
        .filter_map(|number| u16::try_from(number).ok())
        .filter(|number| {
            !page.item_names.words(*number).is_empty()
                && page.icons.icon(*number).is_some()
                && page.descriptions.packet(*number).is_some()
        })
        .take(16)
        .collect();
    assert_eq!(
        item_numbers.len(),
        16,
        "USA Results source needs sixteen real named items"
    );
    let inventory: Vec<_> = item_numbers
        .iter()
        .enumerate()
        .map(|(index, number)| ResultInventoryRow {
            item: item(*number, 1 + index as u8),
            inventory_index: index as u32,
            unavailable: index % 5 == 4,
        })
        .collect();
    let mut drops: Vec<_> = item_numbers[..8]
        .iter()
        .enumerate()
        .map(|(index, number)| DroppedItem {
            item: *number,
            count: 1 + index as u8,
            flags: 0,
            source: 1,
        })
        .collect();
    drops.push(DroppedItem {
        item: item_numbers[0],
        count: 2,
        flags: 1,
        source: 2,
    });
    let facts = ResultsWindowFacts {
        money: 12345,
        experience: reward_exp,
        characters: vec![ResultCharacter {
            character: 1,
            actor: Some(ActorId {
                index: 0,
                generation: 1,
            }),
            name: names.words(1),
            variant: 0,
            level: 2,
            stats: [120, 12, 22, 32, 44],
            hp_cap: 9999,
            experience: reward_exp,
            hp: 73,
            ailment: 0,
            controlled_hero: true,
            party_leader: true,
            next_experience: thresholds,
            reflection: Some(ReflectionRecord {
                character: 1,
                initial_stats: [100, 10, 20, 30, 40],
                levels: vec![LevelGrowth {
                    level: 2,
                    growth: [20, 2, 2, 2, 4],
                }],
                initial_level: 1,
                initial_experience: 0,
                final_level: 2,
                final_experience: reward_exp,
            }),
        }],
        drops,
        obtained_drop_count: 8,
        leftovers: item_numbers[..7]
            .iter()
            .enumerate()
            .map(|(index, number)| ResultDrop {
                item: item(*number, 1 + index as u8),
                unavailable: index == 6,
                caution_eligible: true,
            })
            .collect(),
        inventory: inventory.clone(),
        skill_levels: vec![SkillLevelUp {
            character: 1,
            row: 1,
            level: 3,
        }],
        learned_link: 1,
        learned_skills: vec![1, 39],
        learned_attacks: vec![0x11],
        learned_volty: vec![1],
    };
    let textures = vec![
        BattleWindowTexture {
            slot: 0,
            identity: 0xffff_0000,
            image: assets
                .script_texture(0, 0)?
                .ok_or_else(|| invalid("USA system texture absent"))?,
        },
        // Caution PAF CA names the common window page in slot 1
        // (00412C01/00212C01), the disc 190/member 1 page also used by the
        // ordinary WindowFramePage and CampMenuPage source owners.
        BattleWindowTexture {
            slot: 1,
            identity: 0x0001_0001,
            image: assets
                .script_texture(1, 1)?
                .ok_or_else(|| invalid("USA common window texture 1/1 absent"))?,
        },
        BattleWindowTexture {
            slot: 0x18,
            identity: 0x0006_0001,
            image: assets
                .script_texture(6, 1)?
                .ok_or_else(|| invalid("USA battle texture 6/1 absent"))?,
        },
    ];
    // No source handle reaches NativeHost, manager Run, drawer, or the GPU.
    drop(assets);
    drop(source);
    let output = output_directory()?;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .map_err(io::Error::other)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(io::Error::other)?;
    let mut capture = Capture {
        device: &device,
        queue: &queue,
        pass: OverlayPass::new(&device, &queue)?,
        frame: BattleWindowFrame {
            huds: Vec::new(),
            fence: None,
            primitives: Vec::new(),
            menus: Vec::new(),
            results: Vec::new(),
            textures,
        },
        page: &page,
        font: &font,
        output,
        reports: Vec::new(),
    };
    let mut requested = BTreeMap::new();
    for display in [DisplayMode::FourThree, DisplayMode::SixteenNine] {
        let mut host = NativeHost {
            archive: archive.clone(),
            wide: display == DisplayMode::SixteenNine,
            rows: inventory.clone(),
            status: BTreeMap::from([(1, (true, 73, 0))]),
            requested: BTreeSet::new(),
        };
        let mut manager = ResultsWindowManager::default();
        manager.admit(tables.results_window_native.clone(), text.clone())?;
        manager.admit_ailment_icons(tables.battle_window_native.clone())?;
        manager.frame_in(facts.clone(), 0, 1.0, &mut host)?;
        manager.shown = true;
        idle(&mut manager, &mut host, 35)?;
        capture.render("rewards", &manager, display)?;
        tick(&mut manager, &mut host, pad::DOWN)?;
        capture.render("rewards-scroll", &manager, display)?;
        idle(&mut manager, &mut host, 35)?;
        tick(&mut manager, &mut host, pad::CROSS)?;
        for _ in 0..180 {
            if manager.frames().iter().any(|frame| {
                frame.panel == ResultsPanel::Level(0)
                    && frame.draws.iter().any(|draw| {
                        draw.object == 9
                            && matches!(draw.value, ResultDrawValue::Number { value: 120, .. })
                    })
            }) {
                break;
            }
            tick(&mut manager, &mut host, 0)?;
        }
        assert!(
            manager
                .frames()
                .iter()
                .any(|frame| frame.panel == ResultsPanel::Level(0)),
            "USA Results level reveal did not publish"
        );
        capture.render("level-growth", &manager, display)?;
        for panel in [
            ResultsPanel::SkillLevel(0),
            ResultsPanel::Link,
            ResultsPanel::Skill,
            ResultsPanel::Technique,
            ResultsPanel::Volty,
            ResultsPanel::Caution,
        ] {
            reach_panel(&mut manager, &mut host, panel)?;
            idle(&mut manager, &mut host, 60)?;
            if panel == ResultsPanel::SkillLevel(0) {
                // CSkillLevelUpWindow::Run3FC8B4: the 30-unit wait ends with
                // the gained star's 0xD2 effect.
                assert!(
                    manager
                        .frames()
                        .iter()
                        .any(|frame| frame.panel == ResultsPanel::SkillStar(0)),
                    "skill level-up star effect did not publish"
                );
            }
            capture.render(
                &format!("{:?}", panel)
                    .to_lowercase()
                    .replace(['(', ')'], ""),
                &manager,
                display,
            )?;
        }
        reach_panel(&mut manager, &mut host, ResultsPanel::Discard)?;
        idle(&mut manager, &mut host, 80)?;
        assert_eq!(manager.state, ResultsState::ItemChoice);
        capture.render("overflow", &manager, display)?;
        // Source one-row tracks retain five old rows and animate the sixth
        // borrowed row. L2/R2 then update an entire page without those tracks.
        for _ in 0..4 {
            tick(&mut manager, &mut host, pad::DOWN)?;
            idle(&mut manager, &mut host, 8)?;
        }
        tick(&mut manager, &mut host, pad::DOWN)?;
        capture.render("overflow-scroll", &manager, display)?;
        idle(&mut manager, &mut host, 40)?;
        tick(&mut manager, &mut host, pad::L2)?;
        idle(&mut manager, &mut host, 8)?;
        tick(&mut manager, &mut host, pad::L2)?;
        idle(&mut manager, &mut host, 8)?;
        // L2 from the first row selects End. R2 from End selects item0.
        tick(&mut manager, &mut host, pad::L2)?;
        idle(&mut manager, &mut host, 8)?;
        tick(&mut manager, &mut host, pad::R2)?;
        idle(&mut manager, &mut host, 8)?;
        capture.render("overflow-page", &manager, display)?;
        tick(&mut manager, &mut host, pad::CROSS)?;
        idle(&mut manager, &mut host, 40)?;
        capture.render("inventory-selection", &manager, display)?;
        tick(&mut manager, &mut host, pad::R2)?;
        idle(&mut manager, &mut host, 8)?;
        capture.render("inventory-page", &manager, display)?;
        tick(&mut manager, &mut host, pad::CIRCLE)?;
        idle(&mut manager, &mut host, 40)?;
        tick(&mut manager, &mut host, pad::CIRCLE)?;
        idle(&mut manager, &mut host, 40)?;
        tick(&mut manager, &mut host, pad::CIRCLE)?;
        idle(&mut manager, &mut host, 40)?;
        assert!(
            manager
                .frames()
                .iter()
                .any(|frame| frame.panel == ResultsPanel::Ask),
            "USA Results discard question did not publish"
        );
        capture.render("discard-question", &manager, display)?;
        let mut tactics = TacticsWindowManager::default();
        tactics.admit_descriptors(tables.battle_window_descriptors.clone())?;
        tactics.admit_native(tables.battle_window_native.clone())?;
        tactics.admit_text(tables.battle_window_text.clone());
        let mut current = tactics_facts.clone();
        tactics.frame_in(&current, 1.0, &mut host)?;
        tactics.request(0x3ea);
        tactics_idle(&mut tactics, &current, &mut host, 60)?;
        assert_eq!(tactics.mode, TacticsMode::Items);
        capture.render_tactics("tactics-items", &tactics, &tactics_page, display)?;
        for _ in 0..7 {
            tactics_tick(&mut tactics, &current, &mut host, pad::DOWN)?;
            tactics_idle(&mut tactics, &current, &mut host, 8)?;
        }
        tactics_tick(&mut tactics, &current, &mut host, pad::DOWN)?;
        assert!(tactics.menu_frames().iter().any(|frame| {
            frame.panel == TacticsPanel::Items
                && frame.first_row == 0
                && frame.incoming_row == Some(8)
        }));
        capture.render_tactics("tactics-item-scroll", &tactics, &tactics_page, display)?;
        tactics_idle(&mut tactics, &current, &mut host, 40)?;
        assert!(tactics.menu_frames().iter().any(|frame| {
            frame.panel == TacticsPanel::Items
                && frame.first_row == 1
                && frame.incoming_row.is_none()
        }));
        capture.render_tactics("tactics-item-settled", &tactics, &tactics_page, display)?;
        tactics_tick(&mut tactics, &current, &mut host, pad::CIRCLE)?;
        tactics_idle(&mut tactics, &current, &mut host, 40)?;
        current.order_list = true;
        tactics.request(0x3ea);
        tactics_idle(&mut tactics, &current, &mut host, 60)?;
        assert_eq!(tactics.sub_mode, Some(TacticsSubMode::Recipient));
        // Three configured companions precede the authored whole-team row.
        for _ in 0..3 {
            tactics_tick(&mut tactics, &current, &mut host, pad::DOWN)?;
            tactics_idle(&mut tactics, &current, &mut host, 8)?;
        }
        tactics_tick(&mut tactics, &current, &mut host, pad::CROSS)?;
        tactics_idle(&mut tactics, &current, &mut host, 60)?;
        assert_eq!(tactics.sub_mode, Some(TacticsSubMode::TacticsList));
        capture.render_tactics("tactics-orders", &tactics, &tactics_page, display)?;
        for _ in 0..7 {
            tactics_tick(&mut tactics, &current, &mut host, pad::DOWN)?;
            tactics_idle(&mut tactics, &current, &mut host, 8)?;
        }
        tactics_tick(&mut tactics, &current, &mut host, pad::DOWN)?;
        assert!(tactics.menu_frames().iter().any(|frame| {
            frame.panel == TacticsPanel::Tactics
                && frame.first_row == 0
                && frame.incoming_row == Some(8)
        }));
        capture.render_tactics("tactics-order-scroll", &tactics, &tactics_page, display)?;
        tactics_idle(&mut tactics, &current, &mut host, 40)?;
        capture.render_tactics("tactics-order-settled", &tactics, &tactics_page, display)?;
        let mut analysis = AnalysisWindowManager::default();
        analysis.admit(
            tables.battle_window_native.clone(),
            tables.battle_window_text.clone(),
        )?;
        analysis.frame_in(Some(analysis_facts), 1.0, &mut host)?;
        for _ in 0..60 {
            analysis.run_primitives(1.0);
            analysis.run(Some(analysis_facts), 0, 1.0, &mut host)?;
        }
        capture.render_analysis("analysis", &analysis, &tactics_page, display)?;
        requested.insert(format!("{display:?}"), host.requested);
    }
    std::fs::write(
        capture.output.join("report.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "authority": "retail USA source PAF 4, textures 1/1 and 6/1, OtherData2 members2/5/6/7, OtherData4 member2, prepared technique names, native item and APT tables",
            "fixture": "constructed reward/reflection/inventory/party facts; source-authored UI with native input and timers, item/order one-row scrolling in both display modes; not a console screenshot comparison",
            "source_revision": tables.source_revision, "paf_members": requested, "captures": capture.reports,
        }))?,
    )?;
    println!("USA Results GPU captures: {}", capture.output.display());
    Ok(())
}

/// Exercises the real Flee Ball selection and authored announce window on CPU.
/// This checks sprite geometry; it is not a console screenshot comparison.
#[test]
#[ignore = "requires actual USA LYCORIS_GAME_SOURCE"]
fn actual_usa_flee_announce_text_is_centered_after_reflection() -> io::Result<()> {
    let path = PathBuf::from(
        std::env::var_os("LYCORIS_GAME_SOURCE")
            .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
            .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE USA source is required"))?,
    );
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    let tables = assets
        .prepare_battle_tables()?
        .ok_or_else(|| invalid("battle tables absent"))?;
    let archive = assets
        .script_paf(4)?
        .ok_or_else(|| invalid("battle PAF4 absent"))?;
    let page = crate::battle_tactics_draw::TacticsDrawPage::load(source.as_ref(), build)?;
    let font = Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )?;
    let parameters =
        lycoris_formats::item_parameters::ItemParameters::parse(&tables.item_parameters, 4096)?;
    let record = parameters.record(866)?;
    let item = TacticsItemRow {
        number: 866,
        count: 1,
        flags: 0,
        use_style: (record.bytes()[0x15] >> 3) & 7,
        special_effect: record.special_effect() & 0x0fff,
    };
    assert_eq!((item.use_style, item.special_effect), (4, 0x7a));
    let hero = ActorId {
        index: 0,
        generation: 1,
    };
    let mut facts = TacticsWindowFacts {
        hero: Some(hero),
        hero_character: 1,
        hero_live: true,
        hero_leader: true,
        can_pause: true,
        can_item: true,
        items: vec![item],
        ..Default::default()
    };
    facts.party[0] = Some(TacticsCharacterRow {
        character: 1,
        actor: Some(hero),
        hp: 100,
        previous_hp: 100,
        hp_max: 100,
        enabled: true,
        ..Default::default()
    });
    for display in [DisplayMode::FourThree, DisplayMode::SixteenNine] {
        let mut host = NativeHost {
            archive: archive.clone(),
            wide: display == DisplayMode::SixteenNine,
            rows: Vec::new(),
            status: BTreeMap::new(),
            requested: BTreeSet::new(),
        };
        let mut manager = TacticsWindowManager::default();
        manager.admit_descriptors(tables.battle_window_descriptors.clone())?;
        manager.admit_native(tables.battle_window_native.clone())?;
        manager.admit_text(tables.battle_window_text.clone());
        manager.frame_in(&facts, 1.0, &mut host)?;
        manager.request(0x3ea);
        tactics_idle(&mut manager, &facts, &mut host, 60)?;
        assert_eq!(manager.mode, TacticsMode::Items);
        tactics_tick(&mut manager, &facts, &mut host, pad::CROSS)?;
        tactics_idle(&mut manager, &facts, &mut host, 60)?;
        let announce = manager
            .menu_frames()
            .into_iter()
            .find(|frame| frame.panel == TacticsPanel::Announce)
            .ok_or_else(|| invalid("Flee selection did not publish its announcement"))?;
        assert_eq!((announce.announce_id, announce.announce_kind), (866, 1));
        let primitive = crate::item_window_draw::primitives(&announce.pose)[1];
        let wide = announce.pose.evaluate(0.0, [0; 2]).primitives[1].attribute(0)
            & paf::ATTRIBUTE_WIDE_SCALE
            != 0;
        let scale = if wide {
            f64::from(display.overlay_horizontal_scale())
        } else {
            1.0
        };
        let left = f64::from(primitive.position[0]) * scale;
        let width = f64::from((f32::from(primitive.size[0]) * primitive.scale[0]) as i32) * scale;
        let frame = BattleWindowFrame {
            huds: Vec::new(),
            fence: None,
            primitives: Vec::new(),
            menus: vec![announce],
            results: Vec::new(),
            textures: Vec::new(),
        };
        let (mut items, mut images, mut diagnostics) = (Vec::new(), Vec::new(), Vec::new());
        crate::battle_tactics_draw::draw(
            &mut items,
            &mut images,
            &frame,
            &page,
            display,
            &font,
            None,
            &mut diagnostics,
        )?;
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert!(!items.is_empty());
        let text_left = items
            .iter()
            .map(|item| item.rect[0])
            .fold(f64::INFINITY, f64::min);
        let text_right = items
            .iter()
            .map(|item| item.rect[0] + item.rect[2])
            .fold(f64::NEG_INFINITY, f64::max);
        // USA ChangeCenter's arithmetic right-shift permits a one-pixel bias
        // for an odd remainder; centering before reflection fails this check.
        let left_margin = text_left - left;
        let right_margin = left + width - text_right;
        assert!(
            (left_margin - right_margin).abs() <= scale + 0.001,
            "{display:?}: text [{text_left},{text_right}], object [{left},{}]",
            left + width
        );
        assert!(left_margin > 0.0);
    }
    Ok(())
}

/// Uses the actual one-shot USA PAF; rewards are constructed to reach a single
/// level reveal. No GPU, wall-clock delay, or guessed effect lifetime is used.
#[test]
#[ignore = "requires actual USA LYCORIS_GAME_SOURCE"]
fn actual_usa_level_growth_stays_hidden_after_its_authored_last_frame() -> io::Result<()> {
    let path = PathBuf::from(
        std::env::var_os("LYCORIS_GAME_SOURCE")
            .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
            .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE USA source is required"))?,
    );
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    let tables = assets
        .prepare_battle_tables()?
        .ok_or_else(|| invalid("battle tables absent"))?;
    let archive = assets
        .script_paf(4)?
        .ok_or_else(|| invalid("USA battle PAF4 absent"))?;
    let growth = archive
        .member(0xd2, &paf::Limits::default())?
        .ok_or_else(|| invalid("USA growth PAF4/0xD2 absent"))?;
    assert_eq!(
        (growth.attribute, growth.duration, growth.primitive_count),
        (0, 37, 1)
    );
    assert_eq!(growth.blocks.last().map(|block| block.timestamp), Some(36));
    drop(assets);
    let mut thresholds = [0; 100];
    thresholds[1] = 100;
    thresholds[2] = 250;
    let facts = ResultsWindowFacts {
        experience: 100,
        characters: vec![ResultCharacter {
            character: 1,
            actor: Some(ActorId {
                index: 0,
                generation: 1,
            }),
            name: "Jack".encode_utf16().collect(),
            variant: 0,
            level: 2,
            stats: [120, 12, 22, 32, 44],
            hp_cap: 9999,
            experience: 100,
            hp: 73,
            ailment: 0,
            controlled_hero: true,
            party_leader: true,
            next_experience: thresholds,
            reflection: Some(ReflectionRecord {
                character: 1,
                initial_stats: [100, 10, 20, 30, 40],
                levels: vec![LevelGrowth {
                    level: 2,
                    growth: [20, 2, 2, 2, 4],
                }],
                initial_level: 1,
                initial_experience: 0,
                final_level: 2,
                final_experience: 100,
            }),
        }],
        ..Default::default()
    };
    for wide in [false, true] {
        let mut host = NativeHost {
            archive: archive.clone(),
            wide,
            rows: Vec::new(),
            status: BTreeMap::from([(1, (true, 73, 0))]),
            requested: BTreeSet::new(),
        };
        let mut manager = ResultsWindowManager::default();
        manager.admit(tables.results_window_native.clone(), BTreeMap::new())?;
        manager.admit_ailment_icons(tables.battle_window_native.clone())?;
        manager.frame_in(facts.clone(), 0, 1.0, &mut host)?;
        manager.shown = true;
        for _ in 0..500 {
            if manager
                .frames()
                .iter()
                .any(|frame| matches!(frame.panel, ResultsPanel::Growth(0, _)))
            {
                break;
            }
            tick(&mut manager, &mut host, 0)?;
        }
        let first: Vec<_> = manager
            .frames()
            .into_iter()
            .filter(|frame| matches!(frame.panel, ResultsPanel::Growth(0, _)))
            .collect();
        assert_eq!(
            first.len(),
            6,
            "USA stat reveal did not create six growth windows"
        );
        let mut anchors = BTreeMap::new();
        for frame in &first {
            let pose = frame.pose.evaluate(0.0, [0; 2]);
            assert!(!pose.primitives[0].hidden(0));
            assert_ne!(pose.primitives[0].position, Some([0; 2]));
            anchors.insert(frame.panel, pose.primitives[0].position);
        }
        for age in 1..=70 {
            tick(&mut manager, &mut host, 0)?;
            let frames: Vec<_> = manager
                .frames()
                .into_iter()
                .filter(|frame| matches!(frame.panel, ResultsPanel::Growth(0, _)))
                .collect();
            if age < 36 {
                assert_eq!(frames.len(), 6, "growth retired before its authored hide");
            }
            for frame in frames {
                let pose = frame.pose.evaluate(0.0, [0; 2]);
                // Both absolute position keys (0 and33) are [0,0] in D2.
                // Every visible frame must therefore retain its stat anchor.
                assert_eq!(
                    pose.primitives[0].position, anchors[&frame.panel],
                    "growth lost its native sequence offset: wide={wide} age={age} panel={:?}",
                    frame.panel
                );
                if age < 36 {
                    assert!(
                        !pose.primitives[0].hidden(0),
                        "growth hid before its authored frame36: wide={wide} age={age} panel={:?}",
                        frame.panel
                    );
                } else {
                    assert!(
                        pose.primitives.iter().all(|primitive| primitive.hidden(0)),
                        "growth reappeared after authored hide: wide={wide} age={age} panel={:?} pose={:?}",
                        frame.panel,
                        pose.primitives
                    );
                }
            }
        }
        assert!(
            manager
                .frames()
                .iter()
                .all(|frame| !matches!(frame.panel, ResultsPanel::Growth(0, _)))
        );
    }
    Ok(())
}
