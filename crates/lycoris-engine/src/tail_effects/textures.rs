//! Texture database attach and global search orders.
//! The loader prepares immutable entries; World supplies actual renderer birth
//! order. Source-cache insertion order is never a texture lookup order.
use super::TailTexture;
use crate::{actors::ActorId, animation_colour::ColourObjectId};
use lycoris_formats::{chain, fis, fisp, ssf, texture};
use std::{io, sync::Arc};

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NamedTexture {
    pub name: [u32; 2],
    #[serde_as(as = "crate::snapshot::Shared")]
    pub texture: Arc<TailTexture>,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TextureHandler {
    pub object: ColourObjectId,
    pub textures: Vec<NamedTexture>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TextureDatabaseLayout {
    /// Tree creation order, then the handler's forward SPFTEXTURE order.
    pub handlers: Vec<TextureHandler>,
}
impl TextureDatabaseLayout {
    pub fn from_package(bytes: Arc<[u8]>) -> io::Result<Self> {
        let segments = chain::segments(&bytes, 65_536)?;
        let digest = lycoris_core::digest::Digest::digest_hex(&bytes);
        let mut handlers = Vec::new();
        for segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
            let tree = ssf::parse(segment, 65_536, 65_536)?;
            for (index, node) in tree.nodes.iter().enumerate() {
                if !matches!(node.category(), 0 | 2) {
                    continue;
                }
                let Some(source) = node.referenced_segment(&segments)? else {
                    continue;
                };
                let source = &segments[source];
                let mut textures = Vec::new();
                if matches!(node.node_type(), 1 | 8) && source.magic == *b"FPS\0" {
                    if node.suppresses_spf_attach()? {
                        continue;
                    }
                    for entry in texture::entries(&bytes, source, 65_536)? {
                        // The global search ignores named/indirect entries.
                        // Only local FIS storage is an independently registered
                        // image; a copied SPFTEXTURE does not add another owner.
                        if entry.kind == 1 || entry.kind == 4 {
                            continue;
                        }
                        let texture::ImageReference::ClutHeader { package_offset } = entry.image
                        else {
                            return Err(io::Error::new(
                                io::ErrorKind::Unsupported,
                                "tail texture SPF entry has no local image",
                            ));
                        };
                        textures.push(named_texture(bytes.clone(), &digest, package_offset - 16)?);
                    }
                } else if node.node_type() == 10 && source.magic == fisp::EMITTER_MAGIC {
                    if let Some(reference) = fisp::emitter_texture(&bytes, source)? {
                        if reference.kind == 1 || reference.kind == 4 {
                            continue;
                        }
                        if let Some(chain) =
                            fisp::emitter_chain(&bytes, &reference, fisp::Limits::default())?
                            && let Some(offset) = chain.fis
                        {
                            textures.push(named_texture(bytes.clone(), &digest, offset)?);
                        }
                    }
                } else {
                    continue;
                }
                handlers.push(TextureHandler {
                    object: ColourObjectId {
                        tree_offset: segment.offset,
                        node: index,
                    },
                    textures,
                });
            }
        }
        Ok(Self { handlers })
    }
    pub fn retained_bytes(&self) -> usize {
        self.handlers.capacity() * std::mem::size_of::<TextureHandler>()
            + self
                .handlers
                .iter()
                .map(|handler| {
                    handler.textures.capacity() * std::mem::size_of::<NamedTexture>()
                        + handler
                            .textures
                            .iter()
                            .map(|entry| entry.texture.retained_bytes())
                            .sum::<usize>()
                })
                .sum::<usize>()
    }
}
fn named_texture(bytes: Arc<[u8]>, digest: &str, offset: usize) -> io::Result<NamedTexture> {
    let image = fis::parse(&bytes, offset, 32 * 1024 * 1024)?;
    let dimensions = image.dimensions()?;
    let header = lycoris_formats::reader::Reader::new(&bytes);
    let name = [
        header.u32(offset + 0x14).map_err(io::Error::other)?,
        header.u32(offset + 0x18).map_err(io::Error::other)?,
    ];
    Ok(NamedTexture {
        name,
        texture: Arc::new(TailTexture {
            bytes,
            content_digest: digest.into(),
            fis_offset: offset,
            csa: 0,
            width: dimensions[0],
            height: dimensions[1],
            raw_rgba: false,
            clamp: false,
        }),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TextureOwner {
    Actor(ActorId),
    Map(u64),
    Tail(u64),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TextureRegistry {
    // None is a live renderer without a texture layout, kept at the position it was
    // attached. An older matching handler cannot override a newer one without a layout.
    handlers: Vec<(TextureOwner, Option<TextureHandler>)>,
}
impl TextureRegistry {
    /// Called once when a real model handler is attached. A handler without a
    /// texture layout is still kept, so a later lookup does not treat it as absent.
    pub fn attach(
        &mut self,
        owner: ActorId,
        layout: Option<&TextureDatabaseLayout>,
    ) -> io::Result<()> {
        self.attach_owner(TextureOwner::Actor(owner), layout)
    }
    pub fn release(&mut self, owner: ActorId) {
        self.release_owner(TextureOwner::Actor(owner));
    }
    pub fn attach_owner(
        &mut self,
        owner: TextureOwner,
        layout: Option<&TextureDatabaseLayout>,
    ) -> io::Result<()> {
        let incoming = layout.map_or(1, |layout| layout.handlers.len());
        if self
            .handlers
            .iter()
            .filter(|(key, _)| *key != owner)
            .count()
            + incoming
            > 65_536
        {
            return Err(io::Error::other("texture database handler budget exceeded"));
        }
        self.release_owner(owner);
        if let Some(layout) = layout {
            self.handlers.extend(
                layout
                    .handlers
                    .iter()
                    .cloned()
                    .map(|handler| (owner, Some(handler))),
            );
        } else {
            self.handlers.push((owner, None));
        }
        Ok(())
    }
    pub fn attach_tail(
        &mut self,
        serial: u64,
        texture: Option<&Arc<TailTexture>>,
    ) -> io::Result<()> {
        let textures = match texture {
            Some(texture) => {
                let reader = lycoris_formats::reader::Reader::new(&texture.bytes);
                vec![NamedTexture {
                    name: [
                        reader
                            .u32(texture.fis_offset + 0x14)
                            .map_err(io::Error::other)?,
                        reader
                            .u32(texture.fis_offset + 0x18)
                            .map_err(io::Error::other)?,
                    ],
                    texture: texture.clone(),
                }]
            }
            None => Vec::new(),
        };
        // Closing the packet registers the direct SPF even without a texture.
        self.attach_owner(
            TextureOwner::Tail(serial),
            Some(&TextureDatabaseLayout {
                handlers: vec![TextureHandler {
                    object: ColourObjectId {
                        tree_offset: 0,
                        node: 0,
                    },
                    textures,
                }],
            }),
        )
    }
    pub fn release_owner(&mut self, owner: TextureOwner) {
        self.handlers.retain(|(key, _)| *key != owner);
    }
    pub fn retain_tails(&mut self, serials: &[u64]) {
        self.handlers.retain(|(owner, _)| match owner {
            TextureOwner::Tail(serial) => serials.contains(serial),
            _ => true,
        });
    }
    pub fn retain_maps(&mut self, serials: &[u64]) {
        self.handlers.retain(|(owner, _)| match owner {
            TextureOwner::Map(serial) => serials.contains(serial),
            _ => true,
        });
    }
    pub fn search(&self, name: [u32; 2]) -> io::Result<Option<Arc<TailTexture>>> {
        // Reverse global registration, forward texture entries.
        for (_, handler) in self.handlers.iter().rev() {
            let Some(handler) = handler else {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "tail texture lookup hit unresolved renderer",
                ));
            };
            if let Some(entry) = handler.textures.iter().find(|entry| entry.name == name) {
                return Ok(Some(entry.texture.clone()));
            }
        }
        Ok(None)
    }
    pub fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }
    pub fn retained_bytes(&self) -> usize {
        self.handlers.capacity() * std::mem::size_of::<(TextureOwner, Option<TextureHandler>)>()
            + self
                .handlers
                .iter()
                .filter_map(|(_, handler)| handler.as_ref())
                .map(|handler| {
                    handler.textures.capacity() * std::mem::size_of::<NamedTexture>()
                        + handler
                            .textures
                            .iter()
                            .map(|entry| entry.texture.retained_bytes())
                            .sum::<usize>()
                })
                .sum::<usize>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.handlers.len() as u32);
        for (owner, handler) in &self.handlers {
            match owner {
                TextureOwner::Actor(actor) => {
                    fold(0);
                    fold(u32::from(actor.index));
                    fold(actor.generation);
                }
                TextureOwner::Map(serial) => {
                    fold(1);
                    fold(*serial as u32);
                    fold((*serial >> 32) as u32);
                }
                TextureOwner::Tail(serial) => {
                    fold(2);
                    fold(*serial as u32);
                    fold((*serial >> 32) as u32);
                }
            }
            fold(u32::from(handler.is_some()));
            let Some(handler) = handler else {
                continue;
            };
            fold(handler.object.tree_offset as u32);
            fold(handler.object.node as u32);
            fold(handler.textures.len() as u32);
            for entry in &handler.textures {
                fold(entry.name[0]);
                fold(entry.name[1]);
                super::fold_texture(Some(&entry.texture), fold);
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/tail_effects/textures.rs"]
mod tests;
