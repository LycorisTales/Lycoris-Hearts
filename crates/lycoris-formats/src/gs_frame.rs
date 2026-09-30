use crate::gs::Layout;
use serde::Serialize;
use std::io;

/// `GSState::Freeze` versions this module reads, and the size of the register
/// header each one puts before VRAM.
///
/// Version 9 adds the transfer-state block (`w`, `h`, `BITBLTBUF`, `TRXPOS`,
/// `TRXREG`, a 16-byte rect, `total`, `start`, `end`, a one-byte `write`) after
/// the version-8 header, which is 61 bytes and leaves every register offset
/// before it unchanged. Both sizes are confirmed by exact file arithmetic:
/// `header + 4 MiB + 84` is 4194752 and 4194813, the two sizes the fixtures
/// have. Any other version is refused rather than guessed at.
pub const SUPPORTED_LAYOUTS: [(u32, usize); 2] = [(8, 364), (9, 425)];
/// GS local memory.
pub const VRAM_BYTES: usize = 4 * 1024 * 1024;
/// Four GIF path tags (16 + 4 bytes each) and `Q` after VRAM, in every version
/// this module reads.
pub const TRAILER_BYTES: usize = 84;

pub const PRIVILEGED_BYTES: usize = 0x2000;

/// Register header size for a freeze version, or `None` for an unknown one.
pub fn header_bytes(state_version: u32) -> Option<usize> {
    SUPPORTED_LAYOUTS
        .iter()
        .find(|(version, _)| *version == state_version)
        .map(|(_, header)| *header)
}

/// The exact `GS.bin` size for a freeze version, or `None` for an unknown one.
pub fn freeze_bytes(state_version: u32) -> Option<usize> {
    header_bytes(state_version).map(|header| header + VRAM_BYTES + TRAILER_BYTES)
}

/// How the bytes in a decoded frame relate to what the GS held.
pub const COLOUR_SCALE: &str = "\
RGB are GS framebuffer bytes copied verbatim (0..=255, no gamma or range change). \
PSMCT16/16S 5-bit channels are expanded by <<3 (hardware zero fill), and their one \
alpha bit becomes 0x80 (set) or 0x00 (clear). PSMCT24 has no stored alpha, so 0x80 \
is supplied. GS alpha is a 0..0x80 scale in which 0x80 = 1.0 and values above 0x80 \
are legal and over-bright; per-circuit frames keep that raw byte, and the merged \
display frame is written opaque (alpha 255) because the CRTC output carries no \
transparency. The merge itself divides by 0x80, not 0xFF.";

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn read_u64(bytes: &[u8], at: usize) -> io::Result<u64> {
    bytes
        .get(at..at + 8)
        .and_then(|slice| <[u8; 8]>::try_from(slice).ok())
        .map(u64::from_le_bytes)
        .ok_or_else(|| invalid(format!("truncated at offset {at}: 8 bytes unavailable")))
}

fn read_u32(bytes: &[u8], at: usize) -> io::Result<u32> {
    bytes
        .get(at..at + 4)
        .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| invalid(format!("truncated at offset {at}: 4 bytes unavailable")))
}

/// A GS pixel storage format, limited to the ones a display circuit can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum FramebufferFormat {
    Psmct32,
    Psmct24,
    Psmct16,
    Psmct16s,
}

impl FramebufferFormat {
    /// `DISPFB.PSM` / `FRAME.PSM` encoding. Anything else is a format this
    /// module cannot read, and is reported rather than approximated.
    pub fn from_psm(psm: u8) -> io::Result<Self> {
        match psm {
            0x00 => Ok(Self::Psmct32),
            0x01 => Ok(Self::Psmct24),
            0x02 => Ok(Self::Psmct16),
            0x0A => Ok(Self::Psmct16s),
            other => Err(invalid(format!(
                "display framebuffer PSM {other:#04x} is not a colour format this decoder reads"
            ))),
        }
    }
    pub fn bits_per_pixel(self) -> u32 {
        match self {
            Self::Psmct32 | Self::Psmct24 => 32,
            Self::Psmct16 | Self::Psmct16s => 16,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Psmct32 => "PSMCT32",
            Self::Psmct24 => "PSMCT24",
            Self::Psmct16 => "PSMCT16",
            Self::Psmct16s => "PSMCT16S",
        }
    }
}

/// Halfword address of a PSMCT16/16S texel, in the same shape as
/// [`Layout::address`]: pages across is the buffer's page stride.
fn address_16(swapped: bool, x: usize, y: usize, pages_across: usize) -> io::Result<usize> {
    let page_offset = crate::gs_tables::page_offset_16(swapped, x, y);
    (y / 64)
        .checked_mul(pages_across)
        .and_then(|value| value.checked_add(x / 64))
        .and_then(|value| value.checked_mul(64 * 64))
        .and_then(|value| value.checked_add(page_offset))
        .ok_or_else(|| invalid("GS 16-bit address overflow"))
}

/// `PMODE`: which read circuits reach the screen and how they are combined.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Pmode {
    pub raw: u64,
    pub en1: bool,
    pub en2: bool,
    /// Always 1 on real hardware; a different value means this is not PMODE.
    pub crtmd: u8,
    /// false: blend alpha is circuit 1's own alpha. true: the fixed `alp`.
    pub mmod: bool,
    /// false: output alpha is circuit 1's. true: circuit 2's.
    pub amod: bool,
    /// false: circuit 1 blends over circuit 2. true: it blends over BGCOLOR.
    pub slbg: bool,
    /// Fixed blend alpha, on the same 0x80 = 1.0 scale as pixel alpha.
    pub alp: u8,
}

impl Pmode {
    fn decode(raw: u64) -> Self {
        Self {
            raw,
            en1: raw & 1 != 0,
            en2: raw & 2 != 0,
            crtmd: ((raw >> 2) & 7) as u8,
            mmod: (raw >> 5) & 1 != 0,
            amod: (raw >> 6) & 1 != 0,
            slbg: (raw >> 7) & 1 != 0,
            alp: ((raw >> 8) & 0xFF) as u8,
        }
    }
}

/// `SMODE2`: interlace and field mode.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Smode2 {
    pub raw: u64,
    pub interlace: bool,

    pub frame_mode: bool,
    pub dpms: u8,
}

impl Smode2 {
    fn decode(raw: u64) -> Self {
        Self {
            raw,
            interlace: raw & 1 != 0,
            frame_mode: (raw >> 1) & 1 != 0,
            dpms: ((raw >> 2) & 3) as u8,
        }
    }
    /// True when the buffer holds half the display's lines.
    pub fn half_height_read(self) -> bool {
        self.interlace && self.frame_mode
    }
}

/// `DISPFB1`/`DISPFB2`: where a read circuit takes its pixels from.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Dispfb {
    pub raw: u64,
    /// Base pointer in 2048-word pages.
    pub fbp: u32,
    /// Buffer width in 64-pixel units.
    pub fbw: u32,
    pub psm: u8,
    pub dbx: u32,
    pub dby: u32,
}

impl Dispfb {
    fn decode(raw: u64) -> Self {
        Self {
            raw,
            fbp: (raw & 0x1FF) as u32,
            fbw: ((raw >> 9) & 0x3F) as u32,
            psm: ((raw >> 15) & 0x1F) as u8,
            dbx: ((raw >> 32) & 0x7FF) as u32,
            dby: ((raw >> 43) & 0x7FF) as u32,
        }
    }
    /// Word address of the buffer's origin in GS local memory.
    pub fn base_word(self) -> usize {
        self.fbp as usize * 2048
    }
    /// Page stride, which is what [`Layout::address`] calls `pages_across`.
    pub fn pages_across(self) -> usize {
        self.fbw as usize
    }
    pub fn width_pixels(self) -> u32 {
        self.fbw * 64
    }
}

/// `DISPLAY1`/`DISPLAY2`: where and how large the circuit lands on the screen.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Display {
    pub raw: u64,
    pub dx: u32,
    pub dy: u32,
    /// Horizontal magnification, already the register field plus one.
    pub magh: u32,
    /// Vertical magnification, already the register field plus one.
    pub magv: u32,
    /// Display width in VCK units, already the register field plus one.
    pub dw: u32,
    /// Display height in raster lines, already the register field plus one.
    pub dh: u32,
}

impl Display {
    fn decode(raw: u64) -> Self {
        Self {
            raw,
            dx: (raw & 0xFFF) as u32,
            dy: ((raw >> 12) & 0x7FF) as u32,
            magh: (((raw >> 23) & 0xF) as u32) + 1,
            magv: (((raw >> 27) & 3) as u32) + 1,
            dw: (((raw >> 32) & 0xFFF) as u32) + 1,
            dh: (((raw >> 44) & 0x7FF) as u32) + 1,
        }
    }
    /// Pixels the circuit actually reads horizontally: `DW / MAGH`.
    pub fn render_width(self) -> u32 {
        self.dw / self.magh
    }
    /// Lines the circuit covers on screen: `DH / MAGV`. The number of lines
    /// *read from the buffer* is half this under interlace + FFMD.
    pub fn render_height(self) -> u32 {
        self.dh / self.magv
    }
}

/// `EXTBUF`, with `EXTWRITE` deciding whether it is doing anything at all.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Extbuf {
    pub raw: u64,
    pub exbp: u32,
    pub exbw: u32,
    pub fbin: u8,
    pub wffmd: bool,
    pub emoda: u8,
    pub emodc: u8,
    pub wdx: u32,
    pub wdy: u32,
}

impl Extbuf {
    fn decode(raw: u64) -> Self {
        Self {
            raw,
            exbp: (raw & 0x3FFF) as u32,
            exbw: ((raw >> 14) & 0x3F) as u32,
            fbin: ((raw >> 20) & 3) as u8,
            wffmd: (raw >> 22) & 1 != 0,
            emoda: ((raw >> 23) & 3) as u8,
            emodc: ((raw >> 25) & 3) as u8,
            wdx: ((raw >> 32) & 0x7FF) as u32,
            wdy: ((raw >> 43) & 0x7FF) as u32,
        }
    }
}

/// The GS privileged register page, as frozen by `SaveStateBase::gsFreeze`.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct PrivilegedRegisters {
    pub pmode: Pmode,
    pub smode1: u64,
    pub smode2: Smode2,
    pub srfsh: u64,
    pub synch1: u64,
    pub synch2: u64,
    pub syncv: u64,
    pub dispfb: [Dispfb; 2],
    pub display: [Display; 2],
    pub extbuf: Extbuf,
    pub extdata: u64,
    /// Non-zero means the feedback write is running; EXTBUF is inert otherwise.
    pub extwrite: u64,
    pub bgcolor: u64,
    pub csr: u64,
    pub imr: u64,
    pub busdir: u64,
    pub siglblid: u64,
}

impl PrivilegedRegisters {
    /// Decode a 0x2000-byte privileged register page.
    pub fn from_page(page: &[u8]) -> io::Result<Self> {
        if page.len() < PRIVILEGED_BYTES {
            return Err(invalid(format!(
                "GS privileged page needs {PRIVILEGED_BYTES} bytes, got {}",
                page.len()
            )));
        }
        let at = |offset: usize| read_u64(page, offset);
        let registers = Self {
            pmode: Pmode::decode(at(0x00)?),
            smode1: at(0x10)?,
            smode2: Smode2::decode(at(0x20)?),
            srfsh: at(0x30)?,
            synch1: at(0x40)?,
            synch2: at(0x50)?,
            syncv: at(0x60)?,
            dispfb: [Dispfb::decode(at(0x70)?), Dispfb::decode(at(0x90)?)],
            display: [Display::decode(at(0x80)?), Display::decode(at(0xA0)?)],
            extbuf: Extbuf::decode(at(0xB0)?),
            extdata: at(0xC0)?,
            extwrite: at(0xD0)?,
            bgcolor: at(0xE0)?,
            csr: at(0x1000)?,
            imr: at(0x1010)?,
            busdir: at(0x1040)?,
            siglblid: at(0x1080)?,
        };
        if registers.pmode.crtmd != 1 {
            return Err(invalid(format!(
                "PMODE.CRTMD is {} and is 1 on every real GS; this is not a privileged page",
                registers.pmode.crtmd
            )));
        }
        Ok(registers)
    }

    pub fn locate(blob: &[u8]) -> io::Result<(usize, Self)> {
        const UNMAPPED_RUN: usize = 0x1000 - 0xF0;
        const SECOND_BANK_HOLES: [usize; 5] = [0x1020, 0x1030, 0x1050, 0x1060, 0x1070];
        let mut found: Vec<usize> = Vec::new();
        let mut zeros = 0usize;
        for index in 0..blob.len() {
            if blob[index] == 0 {
                zeros += 1;
            } else {
                zeros = 0;
                continue;
            }
            if zeros < UNMAPPED_RUN {
                continue;
            }
            // Slide a window: the unmapped region is the last UNMAPPED_RUN
            // bytes ending here, and it sits at page offset 0xF0. A longer zero
            // run than that is ordinary — several privileged registers are zero
            // on a real machine — so every position in it has to be tried.
            let Some(start) = (index + 1 - UNMAPPED_RUN).checked_sub(0xF0) else {
                continue;
            };
            let Some(page) = blob.get(start..start + PRIVILEGED_BYTES) else {
                continue;
            };
            if !Self::page_shape_holds(page, &SECOND_BANK_HOLES) {
                continue;
            }
            if found.last() != Some(&start) {
                found.push(start);
            }
        }
        match found.as_slice() {
            [only] => Ok((
                *only,
                Self::from_page(&blob[*only..*only + PRIVILEGED_BYTES])?,
            )),
            [] => Err(invalid(
                "no GS privileged register page in this savestate blob",
            )),
            many => Err(invalid(format!(
                "{} candidate GS privileged register pages; refusing to guess",
                many.len()
            ))),
        }
    }

    fn page_shape_holds(page: &[u8], holes: &[usize]) -> bool {
        // Scalar field checks first: they reject almost every candidate in the
        // long zero regions of a savestate blob without touching 8 KiB.
        let (Ok(pmode), Ok(smode2), Ok(csr), Ok(display1), Ok(display2)) = (
            read_u64(page, 0x00),
            read_u64(page, 0x20),
            read_u64(page, 0x1000),
            read_u64(page, 0x80),
            read_u64(page, 0xA0),
        ) else {
            return false;
        };
        if (pmode >> 2) & 7 != 1 || smode2 > 7 || csr == 0 || (display1 | display2) == 0 {
            return false;
        }
        let slot_high_zero = |offset: usize| page[offset + 8..offset + 16].iter().all(|b| *b == 0);
        if (0..0xF0)
            .step_by(0x10)
            .any(|offset| !slot_high_zero(offset))
        {
            return false;
        }
        if [0x1000, 0x1010, 0x1040, 0x1080]
            .iter()
            .any(|offset| !slot_high_zero(*offset))
        {
            return false;
        }
        if holes
            .iter()
            .any(|offset| page[*offset..*offset + 16].iter().any(|b| *b != 0))
        {
            return false;
        }
        page[0x1090..PRIVILEGED_BYTES].iter().all(|b| *b == 0)
    }
}

macro_rules! register_struct {
    ($(#[$meta:meta])* $name:ident { $($field:ident : $ty:ty = $shift:expr, $mask:expr;)* }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, Serialize)]
        pub struct $name {
            pub raw: u64,
            $(pub $field: $ty,)*
        }
        impl $name {
            fn decode(raw: u64) -> Self {
                Self { raw, $($field: (((raw >> $shift) & $mask) as $ty),)* }
            }
        }
    };
}

register_struct! {
    /// `FRAME_1`/`FRAME_2`: the draw target and its write mask.
    Frame {
        fbp: u32 = 0, 0x1FF;
        fbw: u32 = 16, 0x3F;
        psm: u8 = 24, 0x3F;
        fbmsk: u32 = 32, 0xFFFF_FFFF;
    }
}

register_struct! {
    /// `ZBUF_1`/`ZBUF_2`.
    Zbuf {
        zbp: u32 = 0, 0x1FF;
        psm: u8 = 24, 0xF;
        zmsk: u8 = 32, 1;
    }
}

register_struct! {
    /// `XYOFFSET`, in 1/16 pixel.
    XyOffset {
        ofx: u32 = 0, 0xFFFF;
        ofy: u32 = 32, 0xFFFF;
    }
}

register_struct! {
    /// `SCISSOR`, inclusive pixel bounds.
    Scissor {
        scax0: u32 = 0, 0x7FF;
        scax1: u32 = 16, 0x7FF;
        scay0: u32 = 32, 0x7FF;
        scay1: u32 = 48, 0x7FF;
    }
}

register_struct! {
    /// `TEST`: alpha, destination-alpha and depth tests.
    Test {
        ate: u8 = 0, 1;
        atst: u8 = 1, 7;
        aref: u8 = 4, 0xFF;
        afail: u8 = 12, 3;
        date: u8 = 14, 1;
        datm: u8 = 15, 1;
        zte: u8 = 16, 1;
        ztst: u8 = 17, 3;
    }
}

register_struct! {
    /// `ALPHA`: `(A - B) * C >> 7 + D`.
    Alpha {
        a: u8 = 0, 3;
        b: u8 = 2, 3;
        c: u8 = 4, 3;
        d: u8 = 6, 3;
        fix: u8 = 32, 0xFF;
    }
}

register_struct! {

    Tex0 {
        tbp0: u32 = 0, 0x3FFF;
        tbw: u32 = 14, 0x3F;
        psm: u8 = 20, 0x3F;
        tw: u8 = 26, 0xF;
        th: u8 = 30, 0xF;
        tcc: u8 = 34, 1;
        tfx: u8 = 35, 3;
        cbp: u32 = 37, 0x3FFF;
        cpsm: u8 = 51, 0xF;
        csm: u8 = 55, 1;
        csa: u8 = 56, 0x1F;
        cld: u8 = 61, 7;
    }
}

/// One of the two GS drawing contexts, as the freeze stored it.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct DrawingContext {
    pub xyoffset: XyOffset,
    pub tex0: Tex0,
    pub tex1: u64,
    pub clamp: u64,
    pub miptbp1: u64,
    pub miptbp2: u64,
    pub scissor: Scissor,
    pub alpha: Alpha,
    pub test: Test,
    pub fba: u64,
    pub frame: Frame,
    pub zbuf: Zbuf,
}

/// The global drawing registers the freeze stores before the contexts.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct DrawingEnvironment {
    pub prim: u64,
    pub prmodecont: u64,
    pub texclut: u64,
    pub scanmsk: u64,
    pub texa: u64,
    pub fogcol: u64,
    pub dimx: u64,
    pub dthe: u64,
    pub colclamp: u64,
    pub pabe: u64,
    pub bitbltbuf: u64,
    pub trxdir: u64,
    pub trxpos: u64,
    pub trxreg: u64,
}

/// The vertex latch at the moment of the freeze.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct VertexState {
    pub rgbaq: u64,
    pub st: u64,
    pub uv: u64,
    pub fog: u64,
    pub xyz: u64,
}

/// One GIF path's tag and current register index.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct GifPath {
    pub tag: [u64; 2],
    pub reg: u32,
}

/// A parsed `GS.bin`. VRAM is borrowed, not copied.
#[derive(Debug, Clone, Copy)]
pub struct GsFreeze<'a> {
    state_version: u32,
    environment: DrawingEnvironment,
    context: [DrawingContext; 2],
    vertex: VertexState,
    transfer: (u32, u32),
    vram: &'a [u8],
    path: [GifPath; 4],
    q: f32,
}

impl<'a> GsFreeze<'a> {
    /// Parse a `GS.bin`.
    ///
    /// Both the version word and the total length are checked: this layout is
    /// only known to hold for [`STATE_VERSION`], and a file of another size is
    /// a different layout even when the version word happens to agree.
    pub fn parse(bytes: &'a [u8]) -> io::Result<Self> {
        let state_version = read_u32(bytes, 0)?;
        let (Some(header), Some(total)) =
            (header_bytes(state_version), freeze_bytes(state_version))
        else {
            return Err(invalid(format!(
                "GS freeze state version {state_version} has no established layout; this module \
                 reads versions {:?}",
                SUPPORTED_LAYOUTS.map(|(version, _)| version)
            )));
        };
        if bytes.len() != total {
            return Err(invalid(format!(
                "GS freeze is {} bytes; version {state_version} is exactly {total} \
                 ({header} header + {VRAM_BYTES} VRAM + {TRAILER_BYTES} trailer)",
                bytes.len()
            )));
        }
        let at = |offset: usize| read_u64(bytes, offset);
        let environment = DrawingEnvironment {
            prim: at(0x04)?,
            prmodecont: at(0x0C)?,
            texclut: at(0x14)?,
            scanmsk: at(0x1C)?,
            texa: at(0x24)?,
            fogcol: at(0x2C)?,
            dimx: at(0x34)?,
            dthe: at(0x3C)?,
            colclamp: at(0x44)?,
            pabe: at(0x4C)?,
            bitbltbuf: at(0x54)?,
            trxdir: at(0x5C)?,
            trxpos: at(0x64)?,
            trxreg: at(0x6C)?,
            // 0x74 repeats TRXREG; PCSX2 writes it and marks it obsolete.
        };
        let context = [
            Self::context(bytes, 0x7C)?,
            Self::context(bytes, 0x7C + 0x60)?,
        ];
        let vertex = VertexState {
            rgbaq: at(0x13C)?,
            st: at(0x144)?,
            uv: at(0x14C)?,
            fog: at(0x154)?,
            xyz: at(0x15C)?,
        };
        let transfer = (read_u32(bytes, 0x164)?, read_u32(bytes, 0x168)?);
        let Some(vram) = bytes.get(header..header + VRAM_BYTES) else {
            return Err(invalid("GS freeze has no 4 MiB VRAM body"));
        };
        let mut path = [GifPath {
            tag: [0; 2],
            reg: 0,
        }; 4];
        for (index, slot) in path.iter_mut().enumerate() {
            let base = header + VRAM_BYTES + index * 20;
            *slot = GifPath {
                tag: [read_u64(bytes, base)?, read_u64(bytes, base + 8)?],
                reg: read_u32(bytes, base + 16)?,
            };
        }
        let q = f32::from_bits(read_u32(bytes, total - 4)?);
        Ok(Self {
            state_version,
            environment,
            context,
            vertex,
            transfer,
            vram,
            path,
            q,
        })
    }

    fn context(bytes: &[u8], base: usize) -> io::Result<DrawingContext> {
        let at = |offset: usize| read_u64(bytes, base + offset);
        Ok(DrawingContext {
            xyoffset: XyOffset::decode(at(0x00)?),
            tex0: Tex0::decode(at(0x08)?),
            tex1: at(0x10)?,
            clamp: at(0x18)?,
            miptbp1: at(0x20)?,
            miptbp2: at(0x28)?,
            scissor: Scissor::decode(at(0x30)?),
            alpha: Alpha::decode(at(0x38)?),
            test: Test::decode(at(0x40)?),
            fba: at(0x48)?,
            frame: Frame::decode(at(0x50)?),
            zbuf: Zbuf::decode(at(0x58)?),
        })
    }

    pub fn state_version(&self) -> u32 {
        self.state_version
    }
    pub fn environment(&self) -> &DrawingEnvironment {
        &self.environment
    }

    pub fn contexts(&self) -> &[DrawingContext; 2] {
        &self.context
    }
    pub fn vertex(&self) -> &VertexState {
        &self.vertex
    }
    /// The `TRXPOS`-relative transfer cursor (`x`, `y`).
    pub fn transfer_cursor(&self) -> (u32, u32) {
        self.transfer
    }
    pub fn vram(&self) -> &'a [u8] {
        self.vram
    }
    pub fn paths(&self) -> &[GifPath; 4] {
        &self.path
    }
    pub fn q(&self) -> f32 {
        self.q
    }

    /// Read one framebuffer rectangle out of GS local memory as raw RGBA bytes.
    ///
    /// `pages_across` is the buffer's page stride (`DISPFB.FBW`/`FRAME.FBW`),
    /// which is deliberately not derived from `width`: the GS pitch is a row
    /// increment and a buffer can be read narrower than it is stored.
    pub fn read_framebuffer(
        &self,
        base_word: usize,
        pages_across: usize,
        format: FramebufferFormat,
        origin: (u32, u32),
        width: u32,
        height: u32,
    ) -> io::Result<Vec<u8>> {
        if width == 0 || height == 0 {
            return Err(invalid(format!(
                "framebuffer read of {width}x{height} has no pixels"
            )));
        }
        if pages_across == 0 {
            return Err(invalid(
                "framebuffer page stride is zero; a display buffer always has a width",
            ));
        }
        let count = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| invalid("framebuffer size overflow"))?;
        let mut out = Vec::new();
        out.try_reserve_exact(count).map_err(io::Error::other)?;
        let (ox, oy) = (origin.0 as usize, origin.1 as usize);
        for y in 0..height as usize {
            for x in 0..width as usize {
                let pixel = match format {
                    FramebufferFormat::Psmct32 | FramebufferFormat::Psmct24 => {
                        let word = base_word
                            .checked_add(Layout::Psmct32.address(x + ox, y + oy, pages_across)?)
                            .ok_or_else(|| invalid("framebuffer word address overflow"))?;
                        let at = word
                            .checked_mul(4)
                            .ok_or_else(|| invalid("framebuffer byte address overflow"))?;
                        let bytes = self.vram.get(at..at + 4).ok_or_else(|| {
                            invalid(format!("framebuffer pixel at word {word} is past VRAM"))
                        })?;
                        if format == FramebufferFormat::Psmct24 {
                            [bytes[0], bytes[1], bytes[2], 0x80]
                        } else {
                            [bytes[0], bytes[1], bytes[2], bytes[3]]
                        }
                    }
                    FramebufferFormat::Psmct16 | FramebufferFormat::Psmct16s => {
                        let swapped = format == FramebufferFormat::Psmct16s;
                        // A 16-bit page is half a 32-bit page's words, so the
                        // 32-bit page base doubles into halfword units.
                        let half = base_word
                            .checked_mul(2)
                            .and_then(|base| {
                                address_16(swapped, x + ox, y + oy, pages_across)
                                    .ok()
                                    .and_then(|offset| base.checked_add(offset))
                            })
                            .ok_or_else(|| invalid("framebuffer halfword address overflow"))?;
                        let at = half
                            .checked_mul(2)
                            .ok_or_else(|| invalid("framebuffer byte address overflow"))?;
                        let bytes = self.vram.get(at..at + 2).ok_or_else(|| {
                            invalid(format!("framebuffer pixel at halfword {half} is past VRAM"))
                        })?;
                        let value = u16::from_le_bytes([bytes[0], bytes[1]]);
                        [
                            ((value & 0x1F) as u8) << 3,
                            (((value >> 5) & 0x1F) as u8) << 3,
                            (((value >> 10) & 0x1F) as u8) << 3,
                            if value & 0x8000 != 0 { 0x80 } else { 0 },
                        ]
                    }
                };
                out.extend_from_slice(&pixel);
            }
        }
        Ok(out)
    }
}

/// One read circuit's pixels, exactly as they sit in GS local memory.
#[derive(Debug, Clone)]
pub struct CircuitFrame {
    /// 1 or 2.
    pub circuit: u8,
    pub width: u32,
    pub height: u32,
    pub format: FramebufferFormat,
    pub dispfb: Dispfb,
    pub display: Display,
    /// RGBA bytes; alpha is the raw GS byte, 0x80 = 1.0.
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameRead {
    /// What one field takes out of the buffer: `DISPLAY.DH / MAGV` lines,
    /// halved and rounded up under interlace + FFMD, read as consecutive buffer
    /// rows starting at `DISPFB.DBY`.
    Field,
    /// Every line the display covers — `DISPLAY.DH / MAGV`, never halved — read
    /// in buffer line order. Under interlace + FFMD this reaches past the field
    /// read into whatever follows the display buffer in GS local memory, which
    /// is the point: it shows what is there rather than assuming.
    WholeFrame,
}

impl FrameRead {
    pub fn name(self) -> &'static str {
        match self {
            Self::Field => "field",
            Self::WholeFrame => "whole_frame",
        }
    }
}

/// Which of the two reads is the picture the console put on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PresentedPicture {
    /// The half-height read. Each stored line reaches the screen on alternate
    /// raster lines across the two fields; the buffer holds no second field.
    FieldRead,

    WholeFrame,
}

impl PresentedPicture {
    pub fn name(self) -> &'static str {
        match self {
            Self::FieldRead => "field_read",
            Self::WholeFrame => "whole_frame",
        }
    }
    pub fn read(self) -> FrameRead {
        match self {
            Self::FieldRead => FrameRead::Field,
            Self::WholeFrame => FrameRead::WholeFrame,
        }
    }
}

pub const CRTC_FIELD_RULE: &str = "\
SMODE2 with INT = 1 and FFMD = 1 is a half-height read: one field takes \
ceil((DISPLAY.DH / MAGV) / 2) consecutive lines from the display buffer at \
DISPFB.DBY, and the CRTC spreads them over DISPLAY.DH raster lines by \
alternating fields. The buffer therefore holds one picture of that half height, \
not two interleaved fields. PCSX2 implements the same rule in \
GS/GSState.cpp (GSPCRTCRegs::SetRects: framebufferRect.w = (renderHeight + 1) \
>> (FFMD * interlaced), commented \"Half height read if FFMD + INT enabled\") \
and reads exactly that contiguous rectangle in \
GS/Renderers/SW/GSRendererSW.cpp (GetOutput). Both were consulted as encoding references.";

#[derive(Debug, Clone)]
pub struct DisplayedFrame {
    pub width: u32,
    pub height: u32,

    pub rgba: Vec<u8>,
    /// The AMOD-selected GS alpha byte per pixel, on the 0x80 = 1.0 scale.
    pub alpha: Vec<u8>,
    /// The enabled circuits, in circuit order.
    pub circuits: Vec<CircuitFrame>,
    /// True when interlace + FFMD meant only half the display's lines were read.
    pub half_height_read: bool,
    /// Set when EXTBUF is configured but `EXTWRITE` is zero, i.e. inert.
    pub extbuf_ignored: bool,
    /// Which read produced this frame.
    pub read: FrameRead,
}

pub fn displayed_frame(
    freeze: &GsFreeze<'_>,
    registers: &PrivilegedRegisters,
) -> io::Result<DisplayedFrame> {
    displayed_frame_read(freeze, registers, FrameRead::Field)
}

pub fn displayed_frame_read(
    freeze: &GsFreeze<'_>,
    registers: &PrivilegedRegisters,
    read: FrameRead,
) -> io::Result<DisplayedFrame> {
    let half = registers.smode2.half_height_read();
    let mut circuits = Vec::new();
    for index in 0..2usize {
        let enabled = if index == 0 {
            registers.pmode.en1
        } else {
            registers.pmode.en2
        };
        if !enabled {
            continue;
        }
        let dispfb = registers.dispfb[index];
        let display = registers.display[index];
        let width = display.render_width();
        let mut height = display.render_height();
        if half && read == FrameRead::Field {
            height = height.div_ceil(2);
        }
        if width == 0 || height == 0 {
            return Err(invalid(format!(
                "read circuit {} is enabled but DISPLAY decodes to {width}x{height}",
                index + 1
            )));
        }
        let format = FramebufferFormat::from_psm(dispfb.psm)?;
        let rgba = freeze.read_framebuffer(
            dispfb.base_word(),
            dispfb.pages_across(),
            format,
            (dispfb.dbx, dispfb.dby),
            width,
            height,
        )?;
        circuits.push(CircuitFrame {
            circuit: (index + 1) as u8,
            width,
            height,
            format,
            dispfb,
            display,
            rgba,
        });
    }
    if circuits.is_empty() {
        return Err(invalid(
            "PMODE enables neither read circuit; there is no displayed frame",
        ));
    }
    if registers.extwrite != 0 {
        return Err(invalid(
            "EXTWRITE is active: this frame includes a feedback write this decoder does not model",
        ));
    }
    let extbuf_ignored = registers.extbuf.raw != 0;

    let background = [
        (registers.bgcolor & 0xFF) as u8,
        ((registers.bgcolor >> 8) & 0xFF) as u8,
        ((registers.bgcolor >> 16) & 0xFF) as u8,
    ];
    let (width, height) = (circuits[0].width, circuits[0].height);
    let pixels = (width as usize) * (height as usize);
    let mut rgba = Vec::new();
    let mut alpha = Vec::new();
    rgba.try_reserve_exact(pixels * 4)
        .map_err(io::Error::other)?;
    alpha.try_reserve_exact(pixels).map_err(io::Error::other)?;

    if circuits.len() == 1 {
        let only = &circuits[0];
        for pixel in only.rgba.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 0xFF]);
            alpha.push(pixel[3]);
        }
        return Ok(DisplayedFrame {
            width,
            height,
            rgba,
            alpha,
            circuits,
            half_height_read: half,
            extbuf_ignored,
            read,
        });
    }

    // Both circuits: they must land on the same raster for a merge to have one
    // unambiguous answer. Differing geometry is reported, never centred or
    // padded into agreement.
    let (first, second) = (&circuits[0], &circuits[1]);
    if (first.width, first.height) != (second.width, second.height) {
        return Err(invalid(format!(
            "both read circuits are enabled with different sizes ({}x{} and {}x{}); \
             this decoder will not invent a common raster",
            first.width, first.height, second.width, second.height
        )));
    }
    if (first.display.dx, first.display.dy) != (second.display.dx, second.display.dy) {
        return Err(invalid(format!(
            "both read circuits are enabled at different screen positions \
             (DX/DY {}/{} and {}/{}); this decoder will not offset them",
            first.display.dx, first.display.dy, second.display.dx, second.display.dy
        )));
    }
    let fixed = u32::from(registers.pmode.alp);
    for (one, two) in first
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(second.rgba.as_chunks::<4>().0)
    {
        let scale = if registers.pmode.mmod {
            fixed
        } else {
            u32::from(one[3])
        }
        .min(0x80);
        let base = if registers.pmode.slbg {
            background
        } else {
            [two[0], two[1], two[2]]
        };
        let mut blended = [0u8; 3];
        for channel in 0..3 {
            let value = u32::from(one[channel]) * scale + u32::from(base[channel]) * (0x80 - scale);
            blended[channel] = (value / 0x80).min(0xFF) as u8;
        }
        rgba.extend_from_slice(&[blended[0], blended[1], blended[2], 0xFF]);
        alpha.push(if registers.pmode.amod { two[3] } else { one[3] });
    }
    Ok(DisplayedFrame {
        width,
        height,
        rgba,
        alpha,
        circuits,
        half_height_read: half,
        extbuf_ignored,
        read,
    })
}

/// Words one buffer line occupies in GS local memory, for a display format.
///
/// `FBW` counts 64-pixel units, so a 32-bit line is `FBW * 64` words and a
/// 16-bit line is half that. This is the row increment the GS address rule
/// walks, which is what makes the extent arithmetic below exact.
fn words_per_line(dispfb: Dispfb, format: FramebufferFormat) -> usize {
    let pixels = dispfb.pages_across() * 64;
    match format {
        FramebufferFormat::Psmct32 | FramebufferFormat::Psmct24 => pixels,
        FramebufferFormat::Psmct16 | FramebufferFormat::Psmct16s => pixels / 2,
    }
}

/// Where one circuit's display buffer ends, and what the freeze says is next.
///
/// The GS registers do not record an allocation size, so the question "does the
/// display buffer hold a whole frame or only one field?" is answered by
/// arithmetic on addresses that *are* recorded: the words a field read spans,
/// the words a whole frame would span, and the lowest drawing-target base above
/// the display buffer's own base. A whole frame that would run into the next
/// target cannot be stored there.
#[derive(Debug, Clone, Serialize)]
pub struct BufferExtent {
    /// 1 or 2.
    pub circuit: u8,
    pub format: &'static str,
    pub base_word: usize,
    pub words_per_line: usize,
    /// Lines one field takes: the height `displayed_frame` returns.
    pub field_lines: u32,
    /// Lines a whole frame would take: `DISPLAY.DH / MAGV`.
    pub whole_frame_lines: u32,
    /// First word past the field read.
    pub field_end_word: usize,
    /// First word past a whole-frame read.
    pub whole_frame_end_word: usize,
    /// The lowest `FRAME`/`ZBUF` base strictly above `base_word`, named.
    pub next_allocation_register: Option<String>,
    pub next_allocation_word: Option<usize>,
    /// `Some(false)`: a whole frame would overrun the next allocation, so the
    /// buffer holds only the field. `Some(true)`: it would fit. `None`: nothing
    /// in the freeze sits above this buffer, so the freeze does not decide it.
    pub whole_frame_fits: Option<bool>,
}

/// Both reads of one freeze, with which of them the console presented.
#[derive(Debug, Clone)]
pub struct FullFrameDecode {
    pub field: DisplayedFrame,
    /// Every `DISPLAY.DH / MAGV` line in buffer order. Equal to `field` when
    /// interlace + FFMD is not in effect, because then they are the same read.
    pub whole_frame: DisplayedFrame,
    pub presented: PresentedPicture,
    /// Why, in one sentence, with the numbers behind it.
    pub reason: String,
    /// Per circuit, the address arithmetic the reason rests on.
    pub extents: Vec<BufferExtent>,
    /// Set when a buffer under interlace + FFMD has room for a whole frame, so
    /// the field read may not be the whole stored picture. Never suppressed.
    pub whole_frame_would_fit: bool,
}

pub fn full_frame(
    freeze: &GsFreeze<'_>,
    registers: &PrivilegedRegisters,
) -> io::Result<FullFrameDecode> {
    let field = displayed_frame_read(freeze, registers, FrameRead::Field)?;
    let half = registers.smode2.half_height_read();
    let whole_frame = if half {
        displayed_frame_read(freeze, registers, FrameRead::WholeFrame)?
    } else {
        field.clone()
    };

    // Every drawing-target base the freeze records, as a word address.
    let mut allocations: Vec<(String, usize)> = Vec::new();
    for (index, context) in freeze.contexts().iter().enumerate() {
        allocations.push((
            format!("FRAME_{}", index + 1),
            context.frame.fbp as usize * 2048,
        ));
        allocations.push((
            format!("ZBUF_{}", index + 1),
            context.zbuf.zbp as usize * 2048,
        ));
    }

    let mut extents = Vec::new();
    for circuit in &field.circuits {
        let base = circuit.dispfb.base_word();
        let stride = words_per_line(circuit.dispfb, circuit.format);
        let whole_lines = circuit.display.render_height();
        let span = |lines: u32| base.saturating_add(stride.saturating_mul(lines as usize));
        let next = allocations
            .iter()
            .filter(|(_, word)| *word > base)
            .min_by_key(|(_, word)| *word);
        let whole_end = span(whole_lines);
        extents.push(BufferExtent {
            circuit: circuit.circuit,
            format: circuit.format.name(),
            base_word: base,
            words_per_line: stride,
            field_lines: circuit.height,
            whole_frame_lines: whole_lines,
            field_end_word: span(circuit.height),
            whole_frame_end_word: whole_end,
            next_allocation_register: next.map(|(name, _)| name.clone()),
            next_allocation_word: next.map(|(_, word)| *word),
            whole_frame_fits: next.map(|(_, word)| whole_end <= *word),
        });
    }
    let whole_frame_would_fit = half && extents.iter().all(|e| e.whole_frame_fits == Some(true));

    let presented = if half {
        PresentedPicture::FieldRead
    } else {
        PresentedPicture::WholeFrame
    };
    let reason = if !half {
        format!(
            "SMODE2 = {:#x} is not interlace + FFMD, so the CRTC reads every stored line: the \
             field read and the whole-frame read are the same {}x{} picture and it is the \
             presented one.",
            registers.smode2.raw, field.width, field.height
        )
    } else {
        let mut sentence = format!(
            "SMODE2 = {:#x} is interlace + FFMD, so the presented picture is the {}x{} field \
             read. {CRTC_FIELD_RULE}",
            registers.smode2.raw, field.width, field.height
        );
        for extent in &extents {
            match (
                extent.whole_frame_fits,
                &extent.next_allocation_register,
                extent.next_allocation_word,
            ) {
                (Some(false), Some(name), Some(word)) => sentence.push_str(&format!(
                    " Circuit {}: the buffer starts at word {} and the field read ends at word {}, \
                     exactly where {name} begins ({}); a whole {}-line frame would end at word {} \
                     and overrun it, so lines {}..{} of a whole-frame read are the next \
                     allocation, not a second field.",
                    extent.circuit,
                    extent.base_word,
                    extent.field_end_word,
                    word,
                    extent.whole_frame_lines,
                    extent.whole_frame_end_word,
                    extent.field_lines,
                    extent.whole_frame_lines,
                )),
                (Some(true), Some(name), Some(word)) => sentence.push_str(&format!(
                    " Circuit {}: a whole {}-line frame would end at word {} and {name} does not \
                     begin until word {}, so this buffer has room for one; the CRTC still reads \
                     only the field, and the whole-frame read is kept for inspection.",
                    extent.circuit, extent.whole_frame_lines, extent.whole_frame_end_word, word,
                )),
                _ => sentence.push_str(&format!(
                    " Circuit {}: no FRAME or ZBUF base in this freeze sits above word {}, so the \
                     freeze alone does not bound the display buffer.",
                    extent.circuit, extent.base_word,
                )),
            }
        }
        sentence
    };

    Ok(FullFrameDecode {
        field,
        whole_frame,
        presented,
        reason,
        extents,
        whole_frame_would_fit,
    })
}
