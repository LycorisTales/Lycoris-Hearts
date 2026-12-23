//! Stamp the game version on every platform. On Windows, also embed the app
//! icon and version as a compiled `.res` accepted directly by MSVC's linker.
//!
//! The icon group is ordinal 1, which Explorer shows for the file and the
//! game loads as its default window icon (`game_window_icon.rs`).
use std::{env, error::Error, fs, path::Path, path::PathBuf, process::Command};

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
    println!("cargo::rerun-if-env-changed=LYCORIS_RELEASE_VERSION");
    let release = env::var("LYCORIS_RELEASE_VERSION").unwrap_or_default();
    let (version, label) = version_strings(&release, &env::var("CARGO_PKG_VERSION")?, revision);
    let numbers = numeric_version(&version)?;
    println!("cargo::rustc-env=LYCORIS_VERSION={version}");
    println!("cargo::rustc-env=LYCORIS_VERSION_LABEL={label}");
    if env::var("CARGO_CFG_TARGET_OS")? != "windows" || env::var("CARGO_CFG_TARGET_ENV")? != "msvc"
    {
        return Ok(());
    }
    // Opening Settings with game artwork can exhaust the default Windows
    // main stack in debug builds. Match the test threads' 32 MiB reserve.
    if env::var("PROFILE").as_deref() == Ok("debug") {
        println!("cargo::rustc-link-arg-bins=/STACK:33554432");
    }
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    let ico = fs::read(manifest.join(ICON))?;
    let mut res = Vec::new();
    // Every .res file starts with one empty entry.
    entry(&mut res, 0, 0, 0, 0, &[]);
    icons(&mut res, &ico)?;
    let info = version_info(&version, numbers)?;
    entry(&mut res, RT_VERSION, 1, 0x0030, LANGUAGE, &info);
    let out = PathBuf::from(env::var("OUT_DIR")?).join("LycorisHearts.res");
    fs::write(&out, res)?;
    println!("cargo::rustc-link-arg-bins={}", out.display());
    Ok(())
}

fn version_strings(
    release: &str,
    package: &str,
    revision: impl FnOnce() -> Option<String>,
) -> (String, String) {
    if !release.is_empty() {
        return (release.to_owned(), format!("Lycoris Hearts {release}"));
    }
    let version = format!("{package}-dev");
    let mut label = format!("Lycoris Hearts {version}");
    if let Some(hash) = revision() {
        label.push_str(&format!(" ({hash})"));
    }
    (version, label)
}

// Source archives can build without Git. Ask Git for paths so linked worktrees
// and submodules watch their own HEAD and the actual branch reference.
fn revision() -> Option<String> {
    if !Path::new("../../.git").exists() {
        return None;
    }
    let git = |args: &[&str]| {
        let output = Command::new("git").args(args).output().ok()?;
        output.status.success().then_some(())?;
        Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
    };
    let mut args = vec!["rev-parse", "--git-path", "HEAD"];
    let branch = git(&["symbolic-ref", "-q", "HEAD"]);
    if let Some(name) = &branch {
        args.extend(["--git-path", name]);
    }
    args.push("HEAD");
    let output = git(&args)?;
    let mut lines = output.lines();
    let hash = lines.next_back()?;
    for path in lines {
        println!("cargo::rerun-if-changed={path}");
    }
    hash.get(..8)
        .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_owned)
}

fn numeric_version(version: &str) -> Result<[u16; 3], Box<dyn Error>> {
    let (base, suffix) = version.split_once('-').unwrap_or((version, "dev"));
    if suffix != "dev"
        && !matches!(suffix.split_once('.'),
            Some(("alpha" | "beta" | "rc", n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
        )
    {
        return Err("invalid release version suffix".into());
    }
    let mut parts = base.split('.');
    let mut numbers = [0; 3];
    for number in &mut numbers {
        *number = parts.next().ok_or("missing version component")?.parse()?;
    }
    if parts.next().is_some() {
        return Err("unexpected version component".into());
    }
    Ok(numbers)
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
fn version_info(text: &str, numbers: [u16; 3]) -> Result<Vec<u8>, Box<dyn Error>> {
    let [major, minor, patch] = numbers.map(u32::from);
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
    let strings: Vec<Vec<u8>> = [
        ("FileDescription", "Lycoris Hearts"),
        ("FileVersion", text),
        ("InternalName", "LycorisHearts"),
        ("OriginalFilename", "LycorisHearts.exe"),
        ("ProductName", "Lycoris Hearts"),
        ("ProductVersion", text),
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
