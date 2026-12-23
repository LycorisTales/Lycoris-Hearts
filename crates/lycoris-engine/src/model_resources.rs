//! Model and animation loading, and model development.
//! Source I/O remains explicit; this holds counters, placeholders and decoded buffers.
use crate::{
    character_files::SourceSpan,
    model_development::{
        Buffer, DevelopmentOwner, DevelopmentResult, ModelDevelopment, split::SplitDecoder,
    },
};
use lycoris_formats::{kods::Kods, slz};
use std::{io, sync::Arc};
/// Output bound for every model member decode.
pub const LIMIT: usize = 32 * 1024 * 1024;
const PREFIX: [u16; 4] = [0x400, 0xc00, 0x1400, 0x1800];

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Key {
    pub character: u16,
    pub selector: u16,
}
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Source {
    pub span: SourceSpan,
    #[serde_as(as = "Option<crate::snapshot::SharedBytes>")]
    pub packed: Option<Arc<[u8]>>,
}
pub trait Locator {
    fn locate(&mut self, character: u16, kind: u8, list: u16) -> io::Result<Option<Source>>;
    /// A whole animation set (`selector`) read from the character's file.
    fn character_set(&mut self, character: u16, selector: u16) -> io::Result<Option<Arc<[u8]>>> {
        let _ = (character, selector);
        Ok(None)
    }
}
/// Production source-index/packing bridge. The session prepares metadata before
/// loading; direct bytes are completed at the host I/O boundary afterward.
pub struct SourceLocator<'a> {
    pub assets: &'a mut dyn crate::world::EventAssets,
    pub packing: &'a crate::world::packing_files::PackingFiles,
}
impl Locator for SourceLocator<'_> {
    fn locate(&mut self, character: u16, kind: u8, list: u16) -> io::Result<Option<Source>> {
        if !self.assets.character_file_source_owned() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "shared model source metadata is unowned",
            ));
        }
        let Some(span) = self.assets.character_file_span(character, kind, list)? else {
            return Ok(None);
        };
        let packed = self.packing.character_member(character, kind, list as u8)?;
        Ok(Some(Source { span, packed }))
    }
    fn character_set(&mut self, character: u16, selector: u16) -> io::Result<Option<Arc<[u8]>>> {
        let kind = (selector >> 10) as u8;
        let Some(span) = self
            .assets
            .character_file_span(character, kind, selector & 0x3ff)?
        else {
            return Ok(None);
        };
        self.assets
            .animation_set_source(lycoris_core::DiskIndex(span.disk), u32::from(selector))
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct File {
    pub incarnation: u64,
    pub source: SourceSpan,
    pub status: u16,
    #[serde_as(as = "Option<crate::snapshot::SharedBytes>")]
    pub data: Option<Arc<[u8]>>,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AnimationNode {
    pub key: Key,
    pub references: u32,
    pub file: File,
}
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelNode {
    pub key: Key,
    pub references: u32,
    pub file: File,
    #[serde_as(as = "Option<crate::snapshot::SharedBytes>")]
    pub attributes: Option<Arc<[u8]>>,
    #[serde_as(as = "Option<crate::snapshot::SharedBytes>")]
    pub collision: Option<Arc<[u8]>>,
    pub development: Option<ModelDevelopment>,
    work: Work,
}
#[serde_with::serde_as]
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Work {
    #[serde_as(as = "Option<crate::snapshot::SharedBytes>")]
    model: Option<Arc<[u8]>>,
    #[serde_as(as = "[Option<crate::snapshot::SharedBytes>; 4]")]
    animations: [Option<Arc<[u8]>>; 4],
    split: Option<(Buffer, SplitDecoder)>,
    /// The disc key of the member the split decode reads, so its output can be
    /// named in a snapshot ([`lycoris_core::snapshot::disc`]).
    split_key: Option<lycoris_core::snapshot::disc::DiscKey>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ModelResources {
    models: Vec<ModelNode>,
    animations: Vec<AnimationNode>,
    next_incarnation: u64,
    fast: bool,
}
fn add(count: u32, amount: u32) -> u32 {
    if amount & 0x8000_0000 != 0 {
        count | 0x8000_0000
    } else {
        count.wrapping_add(amount)
    }
}
fn subtract(count: u32, amount: u32) -> u32 {
    if amount == u32::MAX {
        0
    } else if amount & 0x8000_0000 != 0 {
        count & 0x7fff_ffff
    } else {
        (count & 0x8000_0000) | (count & 0x7fff_ffff).saturating_sub(amount)
    }
}
fn invalid(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s)
}
impl ModelResources {
    pub fn fast(&self) -> bool {
        self.fast
    }
    pub fn set_fast(&mut self, fast: bool) {
        self.fast = fast;
    }
    /// Uses the kept fast-run bit that field/map producers set.
    pub fn run(&mut self, locator: &mut impl Locator) -> io::Result<()> {
        self.run_models(self.fast, locator)
    }
    pub fn is_pristine(&self) -> bool {
        !self.fast
            && self.next_incarnation == 0
            && self.models.is_empty()
            && self.animations.is_empty()
    }
    /// Charge all owned heap storage, deduplicating shared Arc allocations within
    /// this value. Separate checkpoints conservatively charge their kept Arcs.
    pub fn retained_bytes(&self) -> usize {
        let mut seen = std::collections::HashSet::new();
        let mut arc_bytes = |data: &Option<Arc<[u8]>>| {
            data.as_ref().map_or(0, |data| {
                if seen.insert((data.as_ptr(), data.len())) {
                    data.len()
                } else {
                    0
                }
            })
        };
        let mut total = self.models.capacity() * std::mem::size_of::<ModelNode>()
            + self.animations.capacity() * std::mem::size_of::<AnimationNode>();
        for node in &self.models {
            total += arc_bytes(&node.file.data)
                + arc_bytes(&node.attributes)
                + arc_bytes(&node.collision)
                + arc_bytes(&node.work.model);
            for animation in &node.work.animations {
                total += arc_bytes(animation);
            }
            if let Some((_, decoder)) = &node.work.split {
                total += decoder.retained_bytes();
            }
        }
        for node in &self.animations {
            total += arc_bytes(&node.file.data);
        }
        total
    }
    pub fn fold_digest(&self, bytes: &mut dyn FnMut(&[u8])) {
        self.fold_with_blobs(bytes, &mut |data, bytes| bytes(data));
    }
    /// Mutable resource state is folded every Run. Only the immutable source
    /// payload is represented by its full content hash; never by an address.
    pub(crate) fn fold_content_digest(
        &self,
        bytes: &mut dyn FnMut(&[u8]),
        cache: &mut crate::immutable_digest::ImmutableDigestCache,
    ) {
        self.fold_with_blobs(bytes, &mut |data, bytes| bytes(&cache.digest(data)));
    }
    fn fold_with_blobs(
        &self,
        bytes: &mut dyn FnMut(&[u8]),
        content: &mut dyn FnMut(&Arc<[u8]>, &mut dyn FnMut(&[u8])),
    ) {
        fn blob(
            data: &Option<Arc<[u8]>>,
            bytes: &mut dyn FnMut(&[u8]),
            content: &mut dyn FnMut(&Arc<[u8]>, &mut dyn FnMut(&[u8])),
        ) {
            bytes(&[data.is_some() as u8]);
            if let Some(data) = data {
                bytes(&(data.len() as u64).to_le_bytes());
                content(data, bytes);
            }
        }
        fn file(
            key: Key,
            references: u32,
            file: &File,
            bytes: &mut dyn FnMut(&[u8]),
            content: &mut dyn FnMut(&Arc<[u8]>, &mut dyn FnMut(&[u8])),
        ) {
            bytes(&key.character.to_le_bytes());
            bytes(&key.selector.to_le_bytes());
            bytes(&references.to_le_bytes());
            bytes(&file.incarnation.to_le_bytes());
            bytes(&file.source.disk.to_le_bytes());
            bytes(&file.source.offset.to_le_bytes());
            bytes(&file.source.length.to_le_bytes());
            bytes(&file.status.to_le_bytes());
            blob(&file.data, bytes, content);
        }
        bytes(&[self.fast as u8]);
        bytes(&self.next_incarnation.to_le_bytes());
        bytes(&(self.models.len() as u64).to_le_bytes());
        for node in &self.models {
            file(node.key, node.references, &node.file, bytes, content);
            blob(&node.attributes, bytes, content);
            blob(&node.collision, bytes, content);
            bytes(&[node.development.is_some() as u8]);
            if let Some(development) = &node.development {
                development.fold_digest(bytes);
            }
            blob(&node.work.model, bytes, content);
            for animation in &node.work.animations {
                blob(animation, bytes, content);
            }
            bytes(&[node.work.split.is_some() as u8]);
            if let Some((destination, decoder)) = &node.work.split {
                match destination {
                    Buffer::Model => bytes(&[0, 0]),
                    Buffer::Action => bytes(&[1, 0]),
                    Buffer::Animation(index) => bytes(&[2, *index]),
                }
                decoder.fold_digest(bytes);
            }
        }
        bytes(&(self.animations.len() as u64).to_le_bytes());
        for node in &self.animations {
            file(node.key, node.references, &node.file, bytes, content);
        }
    }
    pub fn models(&self) -> &[ModelNode] {
        &self.models
    }
    pub fn animations(&self) -> &[AnimationNode] {
        &self.animations
    }
    pub fn model(&self, key: Key) -> Option<&ModelNode> {
        self.models.iter().find(|n| n.key == key)
    }
    pub fn animation(&self, key: Key) -> Option<&AnimationNode> {
        self.animations.iter().find(|n| n.key == key)
    }
    fn file(&mut self, source: Source, placeholder: bool) -> File {
        self.next_incarnation = self.next_incarnation.wrapping_add(1).max(1);
        File {
            incarnation: self.next_incarnation,
            source: source.span,
            status: if placeholder {
                0x82
            } else if source.packed.is_some() {
                4
            } else {
                2
            },
            data: if placeholder { None } else { source.packed },
        }
    }
    /// Signed result: -1 refused, 0 pending, 1 ready. Flags-10 action coupling
    /// requires the shared action owner and is explicitly unsupported here.
    pub fn load_model(
        &mut self,
        key: Key,
        flags: u8,
        count: u32,
        locator: &mut impl Locator,
    ) -> io::Result<i32> {
        if flags & 0x10 != 0 {
            return Err(io::Error::other(
                "model action-coupling flag10 has no shared owner",
            ));
        }
        let existing = self.models.iter().position(|n| n.key == key);
        let source = if existing.is_none() {
            let Some(source) = locator.locate(key.character, 0, key.selector)? else {
                return Ok(-1);
            };
            Some(source)
        } else {
            None
        };
        let from_model = existing.is_none_or(|i| self.models[i].file.status & 0x18 == 0);
        if let Some(i) = existing
            && flags & 7 != 0
            && from_model
        {
            let Some(development) = self.models[i].development.as_mut() else {
                return Ok(-1);
            };
            development.requested |= flags & 7;
        }
        for index in 0..3 {
            if flags & (1 << index) != 0
                && self.load_animation(
                    Key {
                        character: key.character,
                        selector: key.selector | PREFIX[index],
                    },
                    count,
                    from_model,
                    None,
                    locator,
                )? < 0
            {
                return Ok(-1);
            }
        }
        // An existing model always calls this with from_model=false.
        let linked = self.load_animation(
            Key {
                character: key.character,
                selector: key.selector | 0x1800,
            },
            count,
            existing.is_none(),
            None,
            locator,
        )?;
        if let Some(index) = existing {
            let node = &mut self.models[index];
            node.references = add(node.references, count);
            return Ok(i32::from(node.file.status & 0x10 != 0));
        }
        let file = self.file(source.unwrap(), false);
        self.models.push(ModelNode {
            key,
            references: count,
            file,
            attributes: None,
            collision: None,
            development: Some(ModelDevelopment::new(
                key.selector,
                flags | if linked == 0 { 8 } else { 0 },
            )),
            work: Work::default(),
        });
        Ok(0)
    }
    /// Loads an animation. Supplied model data only replaces a status-0x80
    /// placeholder. A missing node with supplied data returns 2 after metadata
    /// lookup; no node is created.
    pub fn load_animation(
        &mut self,
        key: Key,
        count: u32,
        from_model: bool,
        supplied: Option<Arc<[u8]>>,
        locator: &mut impl Locator,
    ) -> io::Result<i32> {
        if let Some(index) = self.animations.iter().position(|n| n.key == key) {
            let node = &mut self.animations[index];
            if let Some(data) = supplied
                && node.file.status & 0x80 != 0
            {
                match file_decompress(data) {
                    Ok((bytes, status)) => {
                        node.file.data = Some(bytes);
                        node.file.status = status;
                        return Ok(0);
                    }
                    Err(error) => {
                        self.animations.remove(index);
                        return Err(error);
                    }
                }
            }
            node.references = add(node.references, count);
            return Ok(i32::from(
                node.file.status & 0x54 != 0 && node.file.data.is_some(),
            ));
        }
        let Some(source) = locator.locate(
            key.character,
            (key.selector >> 10) as u8,
            key.selector & 0x3ff,
        )?
        else {
            return Ok(-1);
        };
        if from_model && supplied.is_some() {
            return Ok(2);
        }
        let file = self.file(source, from_model);
        self.animations.push(AnimationNode {
            key,
            references: count,
            file,
        });
        Ok(0)
    }
    pub fn complete_model(
        &mut self,
        key: Key,
        incarnation: u64,
        data: Arc<[u8]>,
    ) -> io::Result<bool> {
        let Some(node) = self
            .models
            .iter_mut()
            .find(|n| n.key == key && n.file.incarnation == incarnation)
        else {
            return Ok(false);
        };
        complete(&mut node.file, data)
    }
    pub fn complete_animation(
        &mut self,
        key: Key,
        incarnation: u64,
        data: Arc<[u8]>,
    ) -> io::Result<bool> {
        let Some(node) = self
            .animations
            .iter_mut()
            .find(|n| n.key == key && n.file.incarnation == incarnation)
        else {
            return Ok(false);
        };
        if node.file.status & 0x80 != 0 {
            return Err(invalid(
                "model-linked animation needs model publication, not a file completion",
            ));
        }
        complete(&mut node.file, data)
    }
    /// A normal run stops after the first model with status bits 0x0c set, even when its
    /// development is unfinished. A fast run visits every such model in append
    /// order. The caller owns the fast bit; this is only the model-list portion of
    /// the run (not the separate cache aging).
    pub fn run_models(&mut self, fast: bool, locator: &mut impl Locator) -> io::Result<()> {
        for index in 0..self.models.len() {
            if self.models[index].file.status & 0x0c == 0 {
                continue;
            }
            self.develop(self.models[index].key, fast, locator)?;
            if !fast {
                break;
            }
        }
        Ok(())
    }
    pub fn develop(
        &mut self,
        key: Key,
        fast: bool,
        locator: &mut impl Locator,
    ) -> io::Result<DevelopmentResult> {
        let Some(index) = self.models.iter().position(|n| n.key == key) else {
            return Ok(DevelopmentResult::SourceUnavailable);
        };
        let mut node = self.models.remove(index);
        let result = if let Some(mut development) = node.development.take() {
            let mut owner = PacketOwner {
                node: &mut node,
                pool: self,
                locator,
            };
            let result = development.run(fast, &mut owner);
            if !matches!(result, Ok(DevelopmentResult::Complete)) {
                node.development = Some(development);
            }
            result
        } else {
            Ok(DevelopmentResult::Complete)
        };
        self.models.insert(index, node);
        result
    }
    /// Model lookup: missing=-1, not developed=-2. Null model buffers
    /// remain distinguishable from an absent entry or an unfinished read.
    pub fn get_model(&self, key: Key) -> Result<&ModelNode, i32> {
        let node = self.model(key).ok_or(-1)?;
        if node.file.status & 0x10 == 0 {
            Err(-2)
        } else {
            Ok(node)
        }
    }
    pub fn release_model(&mut self, key: Key, amount: u32) {
        release(
            &mut self.models,
            key,
            amount,
            |n| (&n.key, n.references),
            |n, v| n.references = v,
        );
    }
    pub fn release_animation(&mut self, key: Key, amount: u32) {
        release(
            &mut self.animations,
            key,
            amount,
            |n| (&n.key, n.references),
            |n, v| n.references = v,
        );
    }
}
fn complete(file: &mut File, data: Arc<[u8]>) -> io::Result<bool> {
    if file.status != 2 {
        return Ok(false);
    }
    if data.len() as u64 != file.source.length {
        return Err(invalid("model file length differs from requested span"));
    }
    // The host read exactly this span of the disc.
    lycoris_core::snapshot::disc::note(
        &data,
        lycoris_core::snapshot::disc::DiscKey::Range {
            disk: file.source.disk,
            offset: file.source.offset,
            length: file.source.length,
        },
    );
    file.data = Some(data);
    file.status = 4;
    Ok(true)
}
fn release<T>(
    nodes: &mut Vec<T>,
    key: Key,
    mut amount: u32,
    get: impl Fn(&T) -> (&Key, u32),
    set: impl Fn(&mut T, u32),
) {
    let mut index = 0;
    while index < nodes.len() {
        let (current, count) = get(&nodes[index]);
        if current.character != key.character
            || (key.selector != 0 && current.selector != key.selector)
        {
            index += 1;
            continue;
        }
        if amount < 0x8000_0000 {
            amount = amount.min(count & 0x7fff_ffff);
        }
        let count = subtract(count, amount);
        set(&mut nodes[index], count);
        let removed = count == 0;
        if removed {
            nodes.remove(index);
        }
        if key.selector != 0 {
            break;
        }
        // Unlinking changes current to its successor before the loop increment.
        index += 1;
    }
}
/// A model member's SLZ/SLE stream, decoded; `None` when `block` holds none.
/// `block` runs from a member to the end of the loaded packet (see
/// `PacketOwner::member`). The decoder takes only a source pointer, so a
/// stream that outruns the packet reads on into memory the load never wrote:
/// the output then ends with the last byte the loaded input decodes to
/// (`slz::decode_loaded_prefix`). A header the packet's end cuts is itself
/// unknowable, so that member alone loads nothing, as a member without a
/// header does. Disc readers rebuild a member a snapshot names with this same
/// function.
pub fn decoded(block: &[u8]) -> io::Result<Option<Arc<[u8]>>> {
    if !matches!(block.get(..3), Some(b"SLZ") | Some(b"SLE")) || block.len() < 16 {
        return Ok(None);
    }
    let h = slz::Header::parse(block)?;
    let end = 16usize
        .checked_add(h.compressed_size as usize)
        .ok_or_else(|| invalid("model compression member length overflow"))?;
    let mut bytes = block
        .get(16..end.min(block.len()))
        .ok_or_else(|| invalid("truncated model compression member"))?
        .to_vec();
    if h.encrypted {
        slz::decrypt(&mut bytes);
    }
    let data = if block.len() < end {
        slz::decode_loaded_prefix(&bytes, h.mode, h.raw_size as usize, LIMIT)?
    } else {
        slz::decode_payload(&bytes, h.mode, h.raw_size as usize, LIMIT)?
    };
    Ok(Some(data.into()))
}
fn file_decompress(data: Arc<[u8]>) -> io::Result<(Arc<[u8]>, u16)> {
    if data.get(..3) == Some(b"SLZ") {
        let bytes = decoded(&data)?.ok_or_else(|| invalid("truncated SLZ header"))?;
        note_decoded(&bytes, &data, 0, false);
        Ok((bytes, 0x14))
    } else {
        Ok((data, 4))
    }
}
/// Name a decoded model member by the buffer it was decoded from, when that
/// buffer has a disc key.
fn note_decoded(output: &Arc<[u8]>, packet: &Arc<[u8]>, offset: usize, split: bool) {
    use lycoris_core::snapshot::disc::{self, DiscKey};
    if let Some(parent) = disc::key_of(packet) {
        let (parent, offset) = (Box::new(parent), offset as u64);
        disc::note(
            output,
            if split {
                DiscKey::SplitDecoded { parent, offset }
            } else {
                DiscKey::Decoded { parent, offset }
            },
        );
    }
}

struct PacketOwner<'a, L> {
    node: &'a mut ModelNode,
    pool: &'a mut ModelResources,
    locator: &'a mut L,
}
impl<L: Locator> PacketOwner<'_, L> {
    /// The packet and a member's offset in it. A member lookup yields a bare
    /// pointer into the loaded packet and the decoders take no input length, so a
    /// member's bytes run on through the members after it to the end of the packet.
    fn member(&self, index: u8) -> io::Result<Option<(Arc<[u8]>, usize)>> {
        let Some(data) = &self.node.file.data else {
            return Ok(None);
        };
        let packet = Kods::parse(data, 0)?;
        if usize::from(index) >= packet.count {
            return Ok(None);
        }
        let span = packet
            .internal_slices()?
            .into_iter()
            .find(|m| m.slot == usize::from(index));
        Ok(span.map(|m| (data.clone(), m.offset)))
    }
    fn store(&mut self, destination: Buffer, data: Arc<[u8]>) -> io::Result<()> {
        match destination {
            Buffer::Model => self.node.work.model = Some(data),
            Buffer::Animation(i) if i < 4 => self.node.work.animations[i as usize] = Some(data),
            _ => return Err(invalid("unowned model development destination")),
        }
        Ok(())
    }
}
impl<L: Locator> DevelopmentOwner for PacketOwner<'_, L> {
    fn source_available(&mut self) -> io::Result<bool> {
        Ok(self.node.file.status & 0x54 != 0 && self.node.file.data.is_some())
    }
    fn decode_auxiliary(&mut self, member: u8) -> io::Result<()> {
        let data = match self.member(member)? {
            Some((packet, offset)) => decoded(&packet[offset..])?,
            None => None,
        };
        match member {
            0 => self.node.attributes = data,
            2 => self.node.collision = data,
            _ => return Err(invalid("unknown auxiliary model member")),
        }
        Ok(())
    }
    fn set_file_status(&mut self, status: u16) -> io::Result<()> {
        self.node.file.status = status;
        Ok(())
    }
    fn member_exists(&mut self, member: u8) -> io::Result<bool> {
        Ok(self.member(member)?.is_some())
    }
    fn animation_available(&mut self, selector: u16) -> io::Result<bool> {
        Ok(self
            .pool
            .animation(Key {
                character: self.node.key.character,
                selector,
            })
            .is_some_and(|n| n.file.status & 0x54 != 0 && n.file.data.is_some()))
    }
    fn begin_decode(
        &mut self,
        member: u8,
        destination: Buffer,
        padding: usize,
        alignment: usize,
        split: bool,
    ) -> io::Result<bool> {
        let expected = if destination == Buffer::Model {
            128
        } else {
            64
        };
        if padding != expected || alignment != expected {
            return Err(invalid("model buffer alignment contract mismatch"));
        }
        let Some((packet, offset)) = self.member(member)? else {
            return Ok(false);
        };
        let block = &packet[offset..];
        // A header the packet's end cuts loads nothing (see `decoded`).
        if !matches!(block.get(..3), Some(b"SLZ") | Some(b"SLE")) || block.len() < 16 {
            return Ok(false);
        }
        // A stream that outruns the packet still decodes and is published:
        // development stores the buffer once the header and allocation
        // succeed, ignores the immediate decode's result, and its publish arm
        // hands every stored animation buffer to the animation loader, which
        // replaces the status-0x82 placeholder the loading wait checks. Only
        // the output the unloaded tail would write is unknowable (`decoded`,
        // `SplitDecoder::new`).
        if split {
            if self.node.work.split.is_some() {
                return Err(invalid("model decoder replaced before completion"));
            }
            self.node.work.split = Some((destination, SplitDecoder::new(block, LIMIT)?));
            self.node.work.split_key =
                lycoris_core::snapshot::disc::key_of(&packet).map(|parent| {
                    lycoris_core::snapshot::disc::DiscKey::SplitDecoded {
                        parent: Box::new(parent),
                        offset: offset as u64,
                    }
                });
        } else if let Some(data) = decoded(block)? {
            note_decoded(&data, &packet, offset, false);
            self.store(destination, data)?;
        }
        Ok(true)
    }
    fn continue_decode(&mut self, budget: u32) -> io::Result<bool> {
        let Some((_, decoder)) = self.node.work.split.as_mut() else {
            return Err(invalid("model split state missing"));
        };
        if !decoder.step(budget)? {
            return Ok(false);
        }
        let (destination, decoder) = self.node.work.split.take().unwrap();
        let output: Arc<[u8]> = Arc::from(decoder.output());
        if let Some(key) = self.node.work.split_key.take() {
            lycoris_core::snapshot::disc::note(&output, key);
        }
        self.store(destination, output)?;
        Ok(true)
    }
    fn publish_model(&mut self) -> io::Result<()> {
        self.node.file.data = self.node.work.model.take();
        self.node.file.status = 0x10;
        Ok(())
    }
    fn has_buffer(&self, buffer: Buffer) -> bool {
        match buffer {
            Buffer::Model => self.node.work.model.is_some(),
            Buffer::Animation(i) if i < 4 => self.node.work.animations[i as usize].is_some(),
            _ => false,
        }
    }
    fn publish_buffer(&mut self, buffer: Buffer, selector: u16) -> io::Result<()> {
        let Buffer::Animation(i) = buffer else {
            return Err(invalid("model action publication has no shared owner"));
        };
        let data = self
            .node
            .work
            .animations
            .get_mut(i as usize)
            .ok_or_else(|| invalid("model animation index outside4"))?
            .take();
        // Mod feature `kh2-combo`: Jack's field and battle motion sets come from
        // his character file, which carries the mod's motions, never from the
        // copy inside his model package.
        let from_file = crate::world::packing_files::unpacked_motions()
            == Some(self.node.key.character)
            && matches!((selector >> 10) & 15, 1 | 3);
        let data = if from_file {
            self.locator
                .character_set(self.node.key.character, selector)?
                .or(data)
        } else {
            data
        };
        self.pool.load_animation(
            Key {
                character: self.node.key.character,
                selector,
            },
            0,
            true,
            data,
            self.locator,
        )?;
        Ok(())
    }
    fn release_development(&mut self) -> io::Result<()> {
        self.node.work = Work::default();
        Ok(())
    }
}

impl crate::world::World {
    /// Host I/O boundary; decoding and publication wait for the after-scene step.
    pub fn prepare_pending_shared_model_reads(
        &mut self,
        assets: &mut dyn crate::world::EventAssets,
    ) -> io::Result<()> {
        let pending: Vec<_> = self
            .model_resources
            .models()
            .iter()
            .filter(|node| node.file.status == 2)
            .map(|node| (node.key, node.file.incarnation, node.file.source))
            .collect();
        for (key, incarnation, span) in pending {
            let bytes = assets.prepare_character_file(span)?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "shared model source read is unowned",
                )
            })?;
            self.model_resources
                .complete_model(key, incarnation, bytes)?;
        }
        let pending: Vec<_> = self
            .model_resources
            .animations()
            .iter()
            .filter(|node| node.file.status == 2)
            .map(|node| (node.key, node.file.incarnation, node.file.source))
            .collect();
        for (key, incarnation, span) in pending {
            let bytes = assets.prepare_character_file(span)?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "shared animation source read is unowned",
                )
            })?;
            self.model_resources
                .complete_animation(key, incarnation, bytes)?;
        }
        Ok(())
    }
    /// The after-scene step reaches this tail on both pause branches.
    pub fn run_shared_model_resources(
        &mut self,
        assets: &mut dyn crate::world::EventAssets,
    ) -> io::Result<()> {
        let mut locator = SourceLocator {
            assets,
            packing: &self.packing_files,
        };
        self.model_resources.run(&mut locator)
    }
}

#[cfg(test)]
#[path = "../tests/unit/model_resources/tests.rs"]
mod tests;
