//! CVib command/source integration. Preparation never reads source bytes inside Run.
use super::*;
use crate::vibration::{
    MotorPair, QualifiedVibSource, VibAssetKey, VibAttachment, VibDescriptor, VibRetention,
    VibSourceOwner,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreparedVibMember {
    Absent,
    Ready {
        address: Arc<str>,
        bytes: Arc<[u8]>,
        retention: VibRetention,
    },
    Unsupported(String),
}
impl PreparedVibMember {
    pub fn prepare(address: Arc<str>, bytes: Option<Arc<[u8]>>) -> Self {
        let Some(bytes) = bytes else {
            return Self::Absent;
        };
        if bytes.get(..3) != Some(b"SLZ") {
            return Self::Ready {
                address,
                bytes,
                retention: VibRetention::Borrowed,
            };
        }
        match decode_vib(&bytes) {
            Ok(bytes) => Self::Ready {
                address,
                bytes: bytes.into(),
                retention: VibRetention::DecodedOwned,
            },
            Err(error) => Self::Unsupported(format!("vibration attachment preparation: {error}")),
        }
    }
    fn bind(&self, owner: VibSourceOwner, member: u32) -> QualifiedVibSource {
        match self {
            Self::Absent => QualifiedVibSource::Absent,
            Self::Unsupported(reason) => QualifiedVibSource::Unsupported(reason.clone()),
            Self::Ready {
                address,
                bytes,
                retention,
            } => QualifiedVibSource::Ready(VibAttachment::new(
                VibAssetKey {
                    owner,
                    address: Arc::clone(address),
                    member,
                },
                Arc::clone(bytes),
                *retention,
            )),
        }
    }
    pub fn retained_bytes(&self) -> usize {
        match self {
            Self::Absent => 0,
            Self::Unsupported(reason) => reason.capacity(),
            Self::Ready { address, bytes, .. } => address.len() + bytes.len(),
        }
    }
    fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        match self {
            Self::Absent => word(0),
            Self::Unsupported(reason) => {
                word(1);
                fold_bytes(reason.as_bytes(), word);
            }
            Self::Ready {
                address,
                bytes,
                retention,
            } => {
                word(2);
                word(match retention {
                    VibRetention::Borrowed => 0,
                    VibRetention::DecodedOwned => 1,
                });
                fold_bytes(address.as_bytes(), word);
                let mut hash = lycoris_core::sha256::Sha256::new();
                hash.update(bytes);
                fold_bytes(&hash.finish(), word);
            }
        }
    }
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VibrationSources {
    /// CRadiDataCenter+58 CFileObject::GetLoadStatus (raw ushort+18).
    /// Its constructor2AD620 initializes zero. A positive global load cannot
    /// publish this state until Command80 has qualified source metadata.
    pub global_file_status: u16,
    pub character: std::collections::BTreeMap<
        (crate::character_files::CharacterFileKey, u64),
        PreparedVibMember,
    >,
    pub scripts: std::collections::BTreeMap<u32, RetainedScriptVib>,
    pub next_script_incarnation: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetainedScriptVib {
    pub file: i32,
    pub incarnation: u64,
    pub archive: Arc<[u8]>,
    pub member: PreparedVibMember,
}
impl VibrationSources {
    pub fn retained_bytes(&self) -> usize {
        self.character
            .values()
            .map(PreparedVibMember::retained_bytes)
            .sum::<usize>()
            + self
                .scripts
                .values()
                .map(|s| s.archive.len() + s.member.retained_bytes())
                .sum::<usize>()
    }
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(u32::from(self.global_file_status));
        word(self.character.len() as u32);
        for ((key, incarnation), member) in &self.character {
            word(u32::from(key.character));
            word(u32::from(key.kind));
            word(u32::from(key.list));
            fold_u64(*incarnation, word);
            member.fold_digest(word);
        }
        fold_u64(self.next_script_incarnation, word);
        word(self.scripts.len() as u32);
        for (script, source) in &self.scripts {
            word(*script);
            word(source.file as u32);
            fold_u64(source.incarnation, word);
            let mut hash = lycoris_core::sha256::Sha256::new();
            hash.update(&source.archive);
            fold_bytes(&hash.finish(), word);
            source.member.fold_digest(word);
        }
    }
}
impl World {
    /// Independent task9, after SceneAfter work. Host eligibility is separate.
    pub fn run_vibration(&mut self, sync: f32, current_tick: u64) -> io::Result<()> {
        if let Err(error) = self.vibration.run(sync) {
            return self.accuracy_limitation(
                crate::accuracy::UnsupportedBehavior::new(
                    "MA01",
                    format!("native vibration task9: {error}"),
                    current_tick,
                ),
                "retain the last accepted vibration state; no partial motor or cursor write",
            );
        }
        Ok(())
    }
    pub fn committed_vibration_pair(&self) -> MotorPair {
        self.vibration.requested_pair()
    }
    pub fn set_native_vibration_option(&mut self, enabled: bool, confirmation: bool) {
        if let Some(seed) = &mut self.session_seed {
            seed.state.config.set_vibration_enabled(enabled);
        }
        self.vibration.set_config_option(enabled, confirmation);
    }
    pub(super) fn vibration_command(
        &mut self,
        assets: &mut dyn EventAssets,
        request: crate::commands::request::VibrationCommand,
        values: Option<&crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        let command = &request.command;
        let mut candidate = self.vibration.clone();
        let result = match command.opcode {
            0x80 => {
                let _number = command.word(0)? as u16;
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "USA DataIndex member8 global vibration metadata is sentinel; admitted Command80 source is unqualified",
                ))
            }
            0x81 => {
                let section = command.word(0)? as u16; // Native reads even on unselected-source return.
                let kind = u32::from(command.argument & 7) + 1;
                if kind > 4 {
                    self.executed();
                    return Ok(());
                }
                let (descriptor, source) =
                    self.resolve_vibration_source(assets, kind, request.origin.script, values)?;
                candidate.command81(descriptor, section, source).map(|_| ())
            }
            0x82 => candidate.stop().map(|_| ()), // USA2D9A40 ignores argument/payload.
            0x83 => {
                let word = command.word(0)?;
                candidate.direct_play((word >> 16) as u16, word as u8, (word >> 8) as u8);
                Ok(())
            }
            _ => {
                self.unowned_family("vibration", command);
                return Ok(());
            }
        };
        match result {
            Ok(()) => {
                self.vibration = candidate;
                self.executed();
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                self.diagnosed();
                let mut fault = crate::accuracy::UnsupportedBehavior::new(
                    "MA01",
                    format!("vibration command: {error}"),
                    self.tick,
                );
                fault.opcode = Some(command.opcode);
                fault.offset = Some(command.offset);
                self.accuracy_limitation(
                    fault,
                    "retain prior vibration state and omit unqualified source work",
                )
            }
            Err(error) => Err(error),
        }
    }
    fn resolve_vibration_source(
        &mut self,
        assets: &mut dyn EventAssets,
        kind: u32,
        script: u32,
        values: Option<&crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<(VibDescriptor, QualifiedVibSource)> {
        let mut descriptor = VibDescriptor {
            kind,
            identity: 0,
            variant: 0,
        };
        let source = match kind {
            1 => {
                let (character, variant) = if let Some(values) = values {
                    let (defaults, locals)=values.character_context();
                    crate::abstraction::character(u32::from(defaults.character), u32::from(defaults.variant),
                        defaults, locals, |code| self.resolve_inventory_character(code), |code| {
                            if matches!(code, 9950..=9952) {
                                self.equipment_reference(code, (defaults.character, defaults.variant))
                                    .map(|(a,b)| (u32::from(a),u32::from(b)))
                            } else {
                                self.person_attachment_reference(code, defaults.character)
                                    .map(|(a,b)| (u32::from(a),u32::from(b)))
                                    .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported,"vibration caller attachment reference unqualified"))
                            }
                        })?
                } else {
                    let (character, variant)=self.slot_defaults;
                    if variant >= 200 || (9953..=9962).contains(&character) {
                        return Ok((descriptor, QualifiedVibSource::Unsupported("vibration caller requires actual script-local indirection".into())));
                    }
                    (self.resolve_inventory_character(u32::from(character))?,u32::from(variant))
                };
                descriptor.identity=character as u16; descriptor.variant=variant as u16;
                // USA Command81 2D9AFC calls _get_act_data283360 in every
                // scene. Only its person-phase gate requires task2 ready;
                // battle actions use the same selected archive member3.
                if self.application.task_readiness(2) == 4 && variant == 0 && self.persons.get(character as u16).is_some_and(|p|
                    p.list != 0 && (p.phase < 2 || p.flags[1] & 64 != 0)) {
                    QualifiedVibSource::Absent
                } else if let Some(id)=self.actors.find(character, variant) {
                    if let Some(binding)=self.action_bindings.get(&id) {
                        if let Some(incarnation)=self.character_files.incarnation(binding.key) {
                            self.vibration_sources.character.get(&(binding.key, incarnation))
                                .map(|member| member.bind(VibSourceOwner::Character {
                                    character: binding.key.character, kind: binding.key.kind,
                                    list: binding.key.list, incarnation },3))
                                .unwrap_or_else(|| QualifiedVibSource::Unsupported("resident action vibration member3 has not been prepared".into()))
                        } else { QualifiedVibSource::Absent }
                    } else { QualifiedVibSource::Absent }
                } else { QualifiedVibSource::Absent }
            }
            2 => {
                let primary=&self.map.slots.slots()[0];
                if primary.status==0x2000 || primary.status & 0x40==0 || primary.resource.is_none() {
                    QualifiedVibSource::Absent
                } else if let Some(owner)=self.map.data_resource() {
                    match assets.prepared_map_vibration(owner.map)? {
                        Some(PreparedVibMember::Ready { .. })=>QualifiedVibSource::Unsupported(
                            "positive background vibration source requires native script-aware primary detach cleanup".into()),
                        Some(member)=>member.bind(VibSourceOwner::Background {map:owner.map,serial:owner.serial},7),
                        None=>QualifiedVibSource::Unsupported("background vibration root member7 has no retained preparation answer".into()),
                    }
                } else if self.map.data_map().is_none() {
                    QualifiedVibSource::Absent
                } else {
                    QualifiedVibSource::Unsupported("background vibration source map does not match the attached primary resource".into())
                }
            }
            3 => {
                descriptor.identity=script as u16;
                self.vibration_sources.scripts.get(&script).map(|s|
                    s.member.bind(VibSourceOwner::ScriptArchive { script: script as u16, incarnation:s.incarnation },2))
                    .unwrap_or_else(|| QualifiedVibSource::Unsupported("Command81 kind3 requires the actual retained per-script Kods archive".into()))
            }
            4 => QualifiedVibSource::Unsupported("USA DataIndex member8 global vibration metadata is sentinel; kind4 readiness is unqualified".into()),
            _ => QualifiedVibSource::Absent,
        };
        Ok((descriptor, source))
    }
    /// Called only at the existing source-preparation boundary, before Run freeze.
    pub(super) fn prepare_vibration_sources(&mut self) -> io::Result<()> {
        self.vibration_sources
            .character
            .retain(|(key, incarnation), _| {
                self.character_files.incarnation(*key) == Some(*incarnation)
            });
        let nodes: Vec<_> = self
            .character_files
            .nodes()
            .iter()
            .filter(|(key, node)| {
                key.kind == crate::character_files::ACTION_KIND
                    && !matches!(
                        node.phase,
                        crate::character_files::FilePhase::Pending { .. }
                    )
            })
            .map(|(key, node)| (*key, node.incarnation))
            .collect();
        for (key, incarnation) in nodes {
            if self
                .vibration_sources
                .character
                .contains_key(&(key, incarnation))
            {
                continue;
            }
            self.character_files.develop(key, incarnation)?;
            let Some(node) = self.character_files.node(key) else {
                continue;
            };
            if let crate::character_files::FilePhase::Ready { file, span, .. } = &node.phase {
                let address: Arc<str> = format!("{}#{}.{}", span.disk, key.kind, key.list).into();
                let member = member_from_archive(address, file, 3);
                self.vibration_sources
                    .character
                    .insert((key, incarnation), member);
            }
        }
        // A newly started script may have retained its archive in the previous Run.
        for (script, source) in &mut self.vibration_sources.scripts {
            source.member = member_from_archive(
                format!("event:{}/script:{script}/2", source.file).into(),
                &source.archive,
                2,
            );
        }
        Ok(())
    }
    pub(super) fn retain_script_vibration(
        &mut self,
        file: i32,
        script: u32,
        archive: Arc<[u8]>,
    ) -> io::Result<()> {
        if self
            .vibration_sources
            .scripts
            .get(&script)
            .is_some_and(|s| s.file == file && Arc::ptr_eq(&s.archive, &archive))
        {
            return Ok(());
        }
        let incarnation = self
            .vibration_sources
            .next_script_incarnation
            .checked_add(1)
            .ok_or_else(|| io::Error::other("vibration script incarnation overflow"))?;
        self.vibration_sources.next_script_incarnation = incarnation;
        // Raw member2 needs no decompression. A compressed child waits for preparation.
        let mut member = member_from_archive_raw(
            format!("event:{file}/script:{script}/2").into(),
            &archive,
            2,
        );
        if matches!(&member,PreparedVibMember::Ready {bytes,..} if bytes.get(..3)==Some(b"SLZ")) {
            member = PreparedVibMember::Unsupported(
                "retained script vibration child awaits outside-Run decode".into(),
            );
        }
        self.vibration_sources.scripts.insert(
            script,
            RetainedScriptVib {
                file,
                incarnation,
                archive,
                member,
            },
        );
        Ok(())
    }
}
fn member_from_archive_raw(address: Arc<str>, archive: &[u8], member: usize) -> PreparedVibMember {
    let result = (|| -> io::Result<Option<Arc<[u8]>>> {
        let kods = lycoris_formats::kods::Kods::parse(archive, 0)?;
        if kods.internal_address(member)?.is_none() {
            return Ok(None);
        }
        let slices = kods.internal_slices()?;
        let entry = slices.iter().find(|s| s.slot == member).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "live vibration Kods member has no bounded slice",
            )
        })?;
        Ok(Some(Arc::from(
            archive
                .get(entry.offset..entry.offset + entry.bytes)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "vibration member outside archive",
                    )
                })?,
        )))
    })();
    match result {
        Ok(None) => PreparedVibMember::Absent,
        Ok(Some(bytes)) => PreparedVibMember::Ready {
            address,
            bytes,
            retention: VibRetention::Borrowed,
        },
        Err(error) => PreparedVibMember::Unsupported(format!("vibration archive: {error}")),
    }
}
fn member_from_archive(address: Arc<str>, archive: &[u8], member: usize) -> PreparedVibMember {
    match member_from_archive_raw(address, archive, member) {
        PreparedVibMember::Ready { address, bytes, .. } => {
            PreparedVibMember::prepare(address, Some(bytes))
        }
        other => other,
    }
}
fn decode_vib(bytes: &[u8]) -> io::Result<Vec<u8>> {
    use lycoris_formats::slz;
    let header = slz::Header::parse(bytes)?;
    let end = 16usize
        .checked_add(header.compressed_size as usize)
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "vibration SLZ extent overflow")
        })?;
    let payload = bytes
        .get(16..end)
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated vibration SLZ"))?;
    let mut scratch = Vec::new();
    let payload = if header.encrypted {
        scratch.extend_from_slice(payload);
        slz::decrypt(&mut scratch);
        &scratch[..]
    } else {
        payload
    };
    slz::decode_payload(
        payload,
        header.mode,
        header.raw_size as usize,
        32 * 1024 * 1024,
    )
}
fn fold_u64(value: u64, word: &mut dyn FnMut(u32)) {
    word(value as u32);
    word((value >> 32) as u32);
}
fn fold_bytes(bytes: &[u8], word: &mut dyn FnMut(u32)) {
    word(bytes.len() as u32);
    for &byte in bytes {
        word(u32::from(byte));
    }
}
