//! Windows (MSVC) only: embed the app icon and version information in the
//! game executable. The resources are written as a compiled `.res`, which
//! MSVC's linker accepts as an input, so no resource compiler is needed.
//! Other targets build nothing here.
//!
//! The icon group is ordinal 1, which Explorer shows for the file and the
//! game loads as its default window icon (`game_window_icon.rs`).
use std::{env, error::Error, fs, path::PathBuf};

const ICON: &str = "../../platform/windows/lycoris.ico";
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
/// English (United States), with the Unicode code page in the string table.
const LANGUAGE: u16 = 0x0409;
const CODE_PAGE: u16 = 1200;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed={ICON}");
    if env::var("CARGO_CFG_TARGET_OS")? != "windows" || env::var("CARGO_CFG_TARGET_ENV")? != "msvc"
    {
        return Ok(());
    }
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    let ico = fs::read(manifest.join(ICON))?;
    let mut res = Vec::new();
    // Every .res file starts with one empty entry.
    entry(&mut res, 0, 0, 0, 0, &[]);
    icons(&mut res, &ico)?;
    entry(&mut res, RT_VERSION, 1, 0x0030, LANGUAGE, &version()?);
    let out = PathBuf::from(env::var("OUT_DIR")?).join("LycorisTales.res");
    fs::write(&out, res)?;
    println!("cargo::rustc-link-arg-bins={}", out.display());
    Ok(())
}

/// One resource: a 32-byte header with ordinal type and name, then the data,
/// padded to 32 bits.
fn entry(out: &mut Vec<u8>, kind: u16, name: u16, flags: u16, language: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for word in [0xffff, kind, 0xffff, name] {
        out.extend(u16::to_le_bytes(word));
    }
    out.extend(0u32.to_le_bytes());
    out.extend(flags.to_le_bytes());
    out.extend(language.to_le_bytes());
    out.extend(0u64.to_le_bytes());
    out.extend(data);
    align(out);
}

/// Each `.ico` image becomes an RT_ICON numbered from 1, and the directory an
/// RT_GROUP_ICON whose entries name those numbers instead of file offsets.
fn icons(out: &mut Vec<u8>, ico: &[u8]) -> Result<(), Box<dyn Error>> {
    let word = |at: usize| -> Result<u16, Box<dyn Error>> {
        let bytes = ico.get(at..at + 2).ok_or("truncated .ico")?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    };
    let dword = |at: usize| -> Result<u32, Box<dyn Error>> {
        let bytes = ico.get(at..at + 4).ok_or("truncated .ico")?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    if word(0)? != 0 || word(2)? != 1 {
        return Err("not an .ico file".into());
    }
    let count = word(4)?;
    let mut group = Vec::new();
    for unit in [0, 1, count] {
        group.extend(u16::to_le_bytes(unit));
    }
    for index in 0..count {
        let at = 6 + 16 * usize::from(index);
        let size = dword(at + 8)?;
        let offset = dword(at + 12)? as usize;
        let image = ico
            .get(offset..offset + size as usize)
            .ok_or("an .ico image lies outside the file")?;
        let id = index + 1;
        entry(out, RT_ICON, id, 0x1010, LANGUAGE, image);
        // Width, height, colour count and reserved bytes, then planes and
        // bit count, as in the file; the size; the resource number.
        group.extend(ico.get(at..at + 8).ok_or("truncated .ico")?);
        group.extend(size.to_le_bytes());
        group.extend(id.to_le_bytes());
    }
    entry(out, RT_GROUP_ICON, 1, 0x1030, LANGUAGE, &group);
    Ok(())
}

/// VS_VERSIONINFO. Task Manager and Explorer show FileDescription as the
/// program's name.
fn version() -> Result<Vec<u8>, Box<dyn Error>> {
    let part = |key: &str| -> Result<u32, Box<dyn Error>> { Ok(env::var(key)?.parse()?) };
    let (major, minor, patch) = (
        part("CARGO_PKG_VERSION_MAJOR")?,
        part("CARGO_PKG_VERSION_MINOR")?,
        part("CARGO_PKG_VERSION_PATCH")?,
    );
    let mut fixed = Vec::new();
    for value in [
        0xfeef_04bd,
        0x0001_0000,
        (major << 16) | minor,
        patch << 16,
        (major << 16) | minor,
        patch << 16,
        0x3f,
        0,
        0x0004_0004, // VOS_NT_WINDOWS32
        1,           // VFT_APP
        0,
        0,
        0,
    ] {
        fixed.extend(u32::to_le_bytes(value));
    }
    let text = env::var("CARGO_PKG_VERSION")?;
    let strings: Vec<Vec<u8>> = [
        ("FileDescription", "Lycoris Tales"),
        ("FileVersion", text.as_str()),
        ("InternalName", "LycorisTales"),
        ("OriginalFilename", "LycorisTales.exe"),
        ("ProductName", "Lycoris Tales"),
        ("ProductVersion", text.as_str()),
    ]
    .into_iter()
    .map(|(key, value)| node(key, &utf16(value), true, &[]))
    .collect::<Result<_, _>>()?;
    let table = node(
        &format!("{LANGUAGE:04X}{CODE_PAGE:04X}"),
        &[],
        true,
        &strings,
    )?;
    let string_info = node("StringFileInfo", &[], true, &[table])?;
    let mut translation = LANGUAGE.to_le_bytes().to_vec();
    translation.extend(CODE_PAGE.to_le_bytes());
    let var = node("Translation", &translation, false, &[])?;
    let var_info = node("VarFileInfo", &[], true, &[var])?;
    node("VS_VERSION_INFO", &fixed, false, &[string_info, var_info])
}

/// One version-information block: length, value length, type and key, then
/// the value and the children, each starting on a 32-bit boundary. A text
/// value's length counts UTF-16 units, a binary one bytes.
fn node(
    key: &str,
    value: &[u8],
    text: bool,
    children: &[Vec<u8>],
) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut out = vec![0; 6];
    out.extend(utf16(key));
    align(&mut out);
    out.extend(value);
    for child in children {
        align(&mut out);
        out.extend(child);
    }
    let length = u16::try_from(out.len())?;
    let value_length = u16::try_from(if text { value.len() / 2 } else { value.len() })?;
    out[0..2].copy_from_slice(&length.to_le_bytes());
    out[2..4].copy_from_slice(&value_length.to_le_bytes());
    out[4..6].copy_from_slice(&u16::from(text).to_le_bytes());
    Ok(out)
}

/// NUL-terminated UTF-16LE.
fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn align(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(4), 0);
}
