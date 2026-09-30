//! Console reference frames and camera state, read out of extracted savestates.
//!
//! These commands never open a `.p2s` themselves. A `.p2s` is a zip whose
//! members use compression method 93 (zstd), and the decoder has no zstd
//! decoder, so `scripts/extract-savestate.py` does that step with 7-Zip and
//! leaves `GS.bin`, `PCSX2 Internal Structures.dat`, `eeMemory.bin` and
//! `Screenshot.png` in a directory. Everything here reads that directory.
//!
//! Every output path is explicit and is never overwritten: two runs sharing an
//! output would produce plausible files that neither run can account for.
use lycoris_engine::live_world::{self, CameraProjection, LiveWorld};
use lycoris_formats::catalog::Category;
use lycoris_formats::gs_frame::{
    self, COLOUR_SCALE, CRTC_FIELD_RULE, DisplayedFrame, FullFrameDecode, GsFreeze,
    PrivilegedRegisters, SUPPORTED_LAYOUTS,
};
use lycoris_validation::image::{self, Rgba8};
use serde_json::{Value, json};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Report shapes; bump on any incompatible change.
const FRAME_SCHEMA: &str = "lycoris.savestate.gs-frame.v1";
const FULL_FRAME_SCHEMA: &str = "lycoris.savestate.gs-full-frame.v1";
const COMPARE_SCHEMA: &str = "lycoris.savestate.screenshot-comparison.v1";
const CAMERA_SCHEMA: &str = "lycoris.savestate.camera.v1";

fn refuse_existing(path: &Path) -> Result<()> {
    if path.exists() {
        return Err(format!(
            "{} already exists; outputs are never overwritten",
            path.display()
        )
        .into());
    }
    Ok(())
}

fn write_new(path: &Path, text: &str) -> Result<()> {
    refuse_existing(path)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text)?;
    Ok(())
}

/// The three files a decode needs, and the screenshot when it is present.
struct Extracted {
    directory: PathBuf,
    gs: Vec<u8>,
    structures: Vec<u8>,
    screenshot: Option<PathBuf>,
}

impl Extracted {
    fn open(directory: &Path) -> Result<Self> {
        let gs_path = directory.join("GS.bin");
        let structures_path = directory.join("PCSX2 Internal Structures.dat");
        for path in [&gs_path, &structures_path] {
            if !path.is_file() {
                return Err(format!(
                    "{} is missing; run `python scripts/extract-savestate.py <p2s> --out {}` first",
                    path.display(),
                    directory.display()
                )
                .into());
            }
        }
        let screenshot = directory.join("Screenshot.png");
        Ok(Self {
            directory: directory.to_path_buf(),
            gs: fs::read(&gs_path)?,
            structures: fs::read(&structures_path)?,
            screenshot: screenshot.is_file().then_some(screenshot),
        })
    }
}

/// Decode one extracted savestate into a frame plus its register report.
fn decode(extracted: &Extracted) -> Result<(DisplayedFrame, Value, usize)> {
    let freeze = GsFreeze::parse(&extracted.gs)?;
    let (page_at, registers) = PrivilegedRegisters::locate(&extracted.structures)?;
    let frame = gs_frame::displayed_frame(&freeze, &registers)?;
    let contexts: Vec<Value> = freeze
        .contexts()
        .iter()
        .enumerate()
        .map(|(index, context)| {
            json!({
                "context": index + 1,
                "xyoffset": context.xyoffset,
                "scissor": context.scissor,
                "frame": context.frame,
                "zbuf": context.zbuf,
                "test": context.test,
                "alpha": context.alpha,
                "tex0": context.tex0,
                "tex1_raw": context.tex1,
                "clamp_raw": context.clamp,
                "miptbp1_raw": context.miptbp1,
                "miptbp2_raw": context.miptbp2,
                "fba_raw": context.fba,
            })
        })
        .collect();
    let circuits: Vec<Value> = frame
        .circuits
        .iter()
        .map(|circuit| {
            json!({
                "circuit": circuit.circuit,
                "width": circuit.width,
                "height": circuit.height,
                "format": circuit.format.name(),
                "bits_per_pixel": circuit.format.bits_per_pixel(),
                "dispfb": circuit.dispfb,
                "display": circuit.display,
                "vram_base_word": circuit.dispfb.base_word(),
                "pages_across": circuit.dispfb.pages_across(),
            })
        })
        .collect();
    let report = json!({
        "schema": FRAME_SCHEMA,
        "source_directory": extracted.directory.display().to_string(),
        "freeze": {
            "state_version": freeze.state_version(),
            "supported_state_versions": SUPPORTED_LAYOUTS.map(|(version, _)| version),
            "header_bytes": gs_frame::header_bytes(freeze.state_version()),
            "bytes": extracted.gs.len(),
            "vram_bytes": freeze.vram().len(),
            "transfer_cursor": [freeze.transfer_cursor().0, freeze.transfer_cursor().1],
            "q": freeze.q(),
        },
        "privileged_page_offset_in_structures": page_at,
        "privileged": {
            "pmode": registers.pmode,
            "smode1_raw": registers.smode1,
            "smode2": registers.smode2,
            "srfsh_raw": registers.srfsh,
            "synch1_raw": registers.synch1,
            "synch2_raw": registers.synch2,
            "syncv_raw": registers.syncv,
            "dispfb1": registers.dispfb[0],
            "display1": registers.display[0],
            "dispfb2": registers.dispfb[1],
            "display2": registers.display[1],
            "extbuf": registers.extbuf,
            "extdata_raw": registers.extdata,
            "extwrite_raw": registers.extwrite,
            "bgcolor_raw": registers.bgcolor,
            "csr_raw": registers.csr,
            "imr_raw": registers.imr,
            "busdir_raw": registers.busdir,
            "siglblid_raw": registers.siglblid,
        },
        "environment": freeze.environment(),
        "vertex": freeze.vertex(),
        "contexts": contexts,
        "display": {
            "width": frame.width,
            "height": frame.height,
            "half_height_read": frame.half_height_read,
            "extbuf_present_but_inert": frame.extbuf_ignored,
            "circuits": circuits,
            "colour_scale": COLOUR_SCALE,
        },
    });
    Ok((frame, report, page_at))
}

fn frame_image(frame: &DisplayedFrame) -> Result<Rgba8> {
    Ok(Rgba8::new(frame.width, frame.height, frame.rgba.clone())?)
}

fn decode_full(extracted: &Extracted) -> Result<(FullFrameDecode, usize)> {
    let freeze = GsFreeze::parse(&extracted.gs)?;
    let (page_at, registers) = PrivilegedRegisters::locate(&extracted.structures)?;
    Ok((gs_frame::full_frame(&freeze, &registers)?, page_at))
}

/// The full-frame report: both reads, which one the console presented, and the
/// address arithmetic behind that answer.
///
/// `field_png` is the frame already committed as `<stem>.png`. When it is
/// there its pixels are hashed and checked against this run's field read, so
/// the new outputs are demonstrably a decode of the same picture rather than an
/// assertion that they are.
fn full_frame_report(
    decoded: &FullFrameDecode,
    page_at: usize,
    field_png: &Path,
    whole_png: &Path,
) -> Result<Value> {
    let field = frame_image(&decoded.field)?;
    let whole = frame_image(&decoded.whole_frame)?;
    let committed = if field_png.is_file() {
        let existing = Rgba8::load(field_png)?;
        json!({
            "path": field_png.display().to_string(),
            "size": [existing.width(), existing.height()],
            "pixels_sha256": existing.pixels_sha256(),
            "matches_this_decode": existing.pixels_sha256() == field.pixels_sha256(),
        })
    } else {
        Value::Null
    };
    Ok(json!({
        "schema": FULL_FRAME_SCHEMA,
        "privileged_page_offset_in_structures": page_at,
        "presented_picture": decoded.presented.name(),
        "presented_reason": decoded.reason,
        "crtc_rule": CRTC_FIELD_RULE,
        "whole_frame_would_fit_in_the_display_buffer": decoded.whole_frame_would_fit,
        "field_read": {
            "read": decoded.field.read.name(),
            "width": decoded.field.width,
            "height": decoded.field.height,
            "half_height_read": decoded.field.half_height_read,
            "pixels_sha256": field.pixels_sha256(),
            "committed_png": committed,
        },
        "whole_frame_read": {
            "read": decoded.whole_frame.read.name(),
            "width": decoded.whole_frame.width,
            "height": decoded.whole_frame.height,
            "png": whole_png.display().to_string(),
            "pixels_sha256": whole.pixels_sha256(),
        },
        "buffer_extents": decoded.extents,
        "colour_scale": COLOUR_SCALE,
    }))
}

/// Compare a decoded frame with the savestate's own screenshot, or say why not.
///
/// PCSX2 writes `Screenshot.png` through `SaveMemorySnapshot(640, 480, …)` with
/// the display aspect applied, so it is a *resampled* picture of the frame, not
/// the frame. When the two sizes differ the verdict is `not_comparable` and no
/// number is produced: rescaling either side would change what is measured.
fn screenshot_comparison(frame: &Rgba8, screenshot: Option<&Path>) -> Result<Value> {
    let Some(path) = screenshot else {
        return Ok(json!({
            "schema": COMPARE_SCHEMA,
            "verdict": "no_screenshot",
            "reason": "the extracted savestate has no Screenshot.png",
            "frame_size": [frame.width(), frame.height()],
        }));
    };
    let shot = Rgba8::load(path)?;
    if (shot.width(), shot.height()) != (frame.width(), frame.height()) {
        return Ok(json!({
            "schema": COMPARE_SCHEMA,
            "verdict": "not_comparable",
            "reason": "sizes differ; neither image is rescaled, downscaled or cropped to make a \
                       comparison possible, because that would measure the resampler",
            "policy": "resize-free only",
            "frame_size": [frame.width(), frame.height()],
            "screenshot_size": [shot.width(), shot.height()],
            "screenshot_path": path.display().to_string(),
            "screenshot_origin": "PCSX2 SaveMemorySnapshot(640, 480, apply_aspect = true)",
        }));
    }
    let mut comparison = image::compare(&shot, frame)?;
    comparison.expected_path = Some(path.display().to_string());
    comparison.actual_path = Some("decoded displayed frame".to_owned());
    Ok(json!({
        "schema": COMPARE_SCHEMA,
        "verdict": "compared",
        "frame_size": [frame.width(), frame.height()],
        "screenshot_size": [shot.width(), shot.height()],
        "screenshot_path": path.display().to_string(),
        "comparison": comparison,
    }))
}

/// `savestate-frame`: one extracted savestate to a PNG and a register report.
pub fn frame(extracted: &Path, output: &Path, report: &Path) -> Result<()> {
    refuse_existing(output)?;
    refuse_existing(report)?;
    let opened = Extracted::open(extracted)?;
    let (frame, mut document, page_at) = decode(&opened)?;
    let image = frame_image(&frame)?;
    let comparison = screenshot_comparison(&image, opened.screenshot.as_deref())?;
    if let Some(map) = document.as_object_mut() {
        map.insert("screenshot_comparison".to_owned(), comparison.clone());
        map.insert(
            "png".to_owned(),
            Value::String(output.display().to_string()),
        );
    }
    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    image.save(output)?;
    write_new(report, &serde_json::to_string_pretty(&document)?)?;
    println!(
        "{}: {}x{} from circuit(s) {} (privileged page at {page_at} in the structures blob)",
        extracted.display(),
        frame.width,
        frame.height,
        frame
            .circuits
            .iter()
            .map(|circuit| circuit.circuit.to_string())
            .collect::<Vec<_>>()
            .join("+"),
    );
    println!(
        "screenshot comparison: {}",
        comparison
            .get("verdict")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
    );
    println!("png: {}\nreport: {}", output.display(), report.display());
    Ok(())
}

/// `savestate-frames`: every `references/*.p2s` in one pass.
///
/// `--references` names the savestates so the run is defined by the fixture set
/// rather than by whatever happens to be extracted; `--extracted` says where
/// their extracted members are. A savestate that has not been extracted is
/// reported by name, not skipped silently.
///
/// `full_frame` selects a different output set rather than adding to this one:
/// `<stem>.full.png`, `<stem>.full-frame.json` and `index.full-frame.json`, and
/// none of the base outputs. That is what lets it run into a directory that
/// already holds the committed frames — nothing is overwritten, because nothing
/// it writes has been written before.
pub fn frames(
    references: &Path,
    extracted_root: &Path,
    out: &Path,
    full_frame: bool,
) -> Result<()> {
    let mut stems: Vec<(String, PathBuf)> = Vec::new();
    for entry in fs::read_dir(references)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "p2s")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            stems.push((stem.to_owned(), path.clone()));
        }
    }
    stems.sort_by(|left, right| left.0.cmp(&right.0));
    if stems.is_empty() {
        return Err(format!("no .p2s savestates under {}", references.display()).into());
    }
    fs::create_dir_all(out)?;

    let mut rows = Vec::new();
    let mut missing = Vec::new();
    let mut failures = Vec::new();
    let mut written = 0usize;
    for (stem, source) in &stems {
        let directory = extracted_root.join(stem);
        if !directory.join("GS.bin").is_file() {
            missing.push(stem.clone());
            continue;
        }
        let opened = match Extracted::open(&directory) {
            Ok(opened) => opened,
            Err(error) => {
                failures.push(json!({"savestate": stem, "error": error.to_string()}));
                continue;
            }
        };
        if full_frame {
            let (decoded, page_at) = match decode_full(&opened) {
                Ok(decoded) => decoded,
                Err(error) => {
                    failures.push(json!({"savestate": stem, "error": error.to_string()}));
                    continue;
                }
            };
            let field_png = out.join(format!("{stem}.png"));
            let whole_png = out.join(format!("{stem}.full.png"));
            let report = out.join(format!("{stem}.full-frame.json"));
            for path in [&whole_png, &report] {
                refuse_existing(path)?;
            }
            let mut document = full_frame_report(&decoded, page_at, &field_png, &whole_png)?;
            if let Some(map) = document.as_object_mut() {
                map.insert("savestate".to_owned(), Value::String(stem.clone()));
                map.insert(
                    "source_p2s".to_owned(),
                    Value::String(source.display().to_string()),
                );
            }
            frame_image(&decoded.whole_frame)?.save(&whole_png)?;
            write_new(&report, &serde_json::to_string_pretty(&document)?)?;
            written += 1;
            rows.push(json!({
                "savestate": stem,
                "presented_picture": decoded.presented.name(),
                "field_read": [decoded.field.width, decoded.field.height],
                "whole_frame_read": [decoded.whole_frame.width, decoded.whole_frame.height],
                "half_height_read": decoded.field.half_height_read,
                "whole_frame_would_fit": decoded.whole_frame_would_fit,
                "buffer_extents": decoded.extents,
                "full_png": whole_png.display().to_string(),
                "committed_field_png_matches": document
                    .pointer("/field_read/committed_png/matches_this_decode")
                    .cloned(),
            }));
            println!(
                "{stem}: presented {} ({}x{}); whole-frame read {}x{} -> {}",
                decoded.presented.name(),
                decoded.field.width,
                decoded.field.height,
                decoded.whole_frame.width,
                decoded.whole_frame.height,
                whole_png.display()
            );
            continue;
        }
        let (frame, mut document, _) = match decode(&opened) {
            Ok(decoded) => decoded,
            Err(error) => {
                failures.push(json!({"savestate": stem, "error": error.to_string()}));
                continue;
            }
        };
        let image = frame_image(&frame)?;
        let comparison = screenshot_comparison(&image, opened.screenshot.as_deref())?;
        let png = out.join(format!("{stem}.png"));
        let gs_json = out.join(format!("{stem}.gs.json"));
        let compare_json = out.join(format!("{stem}.screenshot-compare.json"));
        for path in [&png, &gs_json, &compare_json] {
            refuse_existing(path)?;
        }
        if let Some(map) = document.as_object_mut() {
            map.insert("savestate".to_owned(), Value::String(stem.clone()));
            map.insert(
                "source_p2s".to_owned(),
                Value::String(source.display().to_string()),
            );
        }
        image.save(&png)?;
        write_new(&gs_json, &serde_json::to_string_pretty(&document)?)?;
        let mut comparison_document = comparison.clone();
        if let Some(map) = comparison_document.as_object_mut() {
            map.insert("savestate".to_owned(), Value::String(stem.clone()));
        }
        write_new(
            &compare_json,
            &serde_json::to_string_pretty(&comparison_document)?,
        )?;
        written += 1;
        rows.push(json!({
            "savestate": stem,
            "width": frame.width,
            "height": frame.height,
            "circuits": frame.circuits.iter().map(|c| c.circuit).collect::<Vec<_>>(),
            "format": frame.circuits.first().map(|c| c.format.name()),
            "half_height_read": frame.half_height_read,
            "screenshot_verdict": comparison.get("verdict").cloned(),
            "screenshot_size": comparison.get("screenshot_size").cloned(),
            "pixels_sha256": image.pixels_sha256(),
        }));
        println!("{stem}: {}x{}", frame.width, frame.height);
    }
    let summary = json!({
        "schema": if full_frame {
            FULL_FRAME_SCHEMA.to_owned() + ".index"
        } else {
            FRAME_SCHEMA.to_owned() + ".index"
        },
        "references": references.display().to_string(),
        "extracted_root": extracted_root.display().to_string(),
        "out": out.display().to_string(),
        "savestates": stems.len(),
        "written": written,
        "not_extracted": missing,
        "failures": failures,
        "colour_scale": COLOUR_SCALE,
        "crtc_rule": if full_frame { Value::String(CRTC_FIELD_RULE.to_owned()) } else { Value::Null },
        "frames": rows,
    });
    let index = out.join(if full_frame {
        "index.full-frame.json"
    } else {
        "index.json"
    });
    write_new(&index, &serde_json::to_string_pretty(&summary)?)?;
    println!(
        "{written}/{} savestates decoded into {}",
        stems.len(),
        out.display()
    );
    if !missing.is_empty() {
        println!(
            "not extracted ({}): {} — run `python scripts/extract-savestate.py --all`",
            missing.len(),
            missing.join(", ")
        );
    }
    if !failures.is_empty() {
        return Err(format!(
            "{} savestates failed to decode; see {}",
            failures.len(),
            index.display()
        )
        .into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Camera state out of EE memory
// ---------------------------------------------------------------------------

/// EE physical RAM, which is what `eeMemory.bin` is a straight image of.
const EE_RAM_BYTES: usize = 32 * 1024 * 1024;

struct BuildSignature {
    name: &'static str,
    address: u32,
    words: [u32; 16],
    /// Globals this build's camera reader needs, or `None` when they have not
    /// been established for it.
    globals: Option<CameraGlobals>,
}

/// The two pointers the camera stage documents, per build.
#[derive(Clone, Copy)]
struct CameraGlobals {
    camera_manager_pointer: u32,
    /// `+0x94` on the manager is the camera being rendered with.
    manager_active_camera: u32,

    manager_vtable_offset: u32,
    manager_vtable: u32,

    background_pointer: u32,
    background_map_id: u32,
}

const DEBUG_SIGNATURE: BuildSignature = BuildSignature {
    name: "debug",
    address: 0x001C_74C0,
    words: [
        0x27BD_FFD0,
        0xFFBF_0020,
        0x7FB1_0010,
        0x7FB0_0000,
        0x0080_882D,
        0x0C07_8510,
        0x00A0_802D,
        0x3C02_0016,
        0x3C04_0016,
        0x2442_F840,
        0x3C03_0016,
        0xAE22_0000,
        0x2484_8E10,
        0xAE20_0210,
        0x3C02_0016,
        0xAE20_0214,
    ],
    globals: Some(CameraGlobals {
        camera_manager_pointer: 0x003B_0CE8,
        manager_active_camera: 0x94,
        manager_vtable_offset: 0x10,
        manager_vtable: 0x0015_8FF0,
        background_pointer: 0x003B_2CE8,
        background_map_id: 0x04,
    }),
};

const RETAIL_SIGNATURE: BuildSignature = BuildSignature {
    name: "usa",
    address: 0x001B_5330,
    words: [
        0x27BD_FFD0,
        0xFFBF_0020,
        0x7FB1_0010,
        0x7FB0_0000,
        0x0080_882D,
        0x0C07_3BFC,
        0x00A0_802D,
        0x3C02_0015,
        0x3C04_0015,
        0x2442_5260,
        0x3C03_0015,
        0xAE22_0000,
        0x2484_E7D0,
        0xAE20_0210,
        0x3C02_0015,
        0xAE20_0214,
    ],

    globals: None,
};

const SIGNATURES: [&BuildSignature; 2] = [&DEBUG_SIGNATURE, &RETAIL_SIGNATURE];

struct EeMemory(Vec<u8>);

impl EeMemory {
    fn open(path: &Path) -> Result<Self> {
        let bytes = fs::read(path)?;
        if bytes.len() != EE_RAM_BYTES {
            return Err(format!(
                "{} is {} bytes; EE RAM is exactly {EE_RAM_BYTES}",
                path.display(),
                bytes.len()
            )
            .into());
        }
        Ok(Self(bytes))
    }
    fn slice(&self, address: u32, length: usize) -> Result<&[u8]> {
        let base = (address & 0x01FF_FFFF) as usize;
        self.0
            .get(base..base + length)
            .ok_or_else(|| format!("{address:#010X}+{length} is past EE RAM").into())
    }
    fn u8_at(&self, address: u32) -> Result<u8> {
        Ok(self.slice(address, 1)?[0])
    }
    fn u16_at(&self, address: u32) -> Result<u16> {
        let bytes = self.slice(address, 2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }
    fn u32_at(&self, address: u32) -> Result<u32> {
        let bytes = self.slice(address, 4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
    fn i32_at(&self, address: u32) -> Result<i32> {
        Ok(self.u32_at(address)? as i32)
    }
    fn f32_at(&self, address: u32) -> Result<f32> {
        Ok(f32::from_bits(self.u32_at(address)?))
    }
    fn floats(&self, address: u32, count: usize) -> Result<Vec<f32>> {
        (0..count)
            .map(|index| self.f32_at(address + (index as u32) * 4))
            .collect()
    }
    fn matched_words(&self, signature: &BuildSignature) -> usize {
        signature
            .words
            .iter()
            .enumerate()
            .filter(|(index, word)| {
                self.u32_at(signature.address + (*index as u32) * 4)
                    .is_ok_and(|value| value == **word)
            })
            .count()
    }
    fn contains(&self, needle: &[u8]) -> bool {
        self.0.windows(needle.len()).any(|window| window == needle)
    }
}

/// Which build this dump is, decided only by what the code in it says.
fn identify_build(memory: &EeMemory) -> Result<(&'static BuildSignature, Value)> {
    let evidence: Vec<Value> = SIGNATURES
        .iter()
        .map(|signature| {
            json!({
                "build": signature.name,
                "probe": "camera(CDB*) prologue",
                "address": format!("{:#010X}", signature.address),
                "words_expected": signature.words.len(),
                "words_matched": memory.matched_words(signature),
            })
        })
        .collect();
    // The disc the machine booted, which is a separate fact from the build.
    let boot = if memory.contains(b"cdrom0:\\SLUS_212.62;1") {
        "SLUS_212.62 (USA disc)"
    } else if memory.contains(b"SLPM_658.00") {
        "SLPM_658.00 (Japanese disc)"
    } else {
        "no boot path found in EE RAM"
    };
    let matched: Vec<&&BuildSignature> = SIGNATURES
        .iter()
        .filter(|signature| memory.matched_words(signature) == signature.words.len())
        .collect();
    let report = json!({
        "method": "code words at each build's own camera address; filenames are never used",
        "boot_path": boot,
        "candidates": evidence,
    });
    match matched.as_slice() {
        [only] => Ok((**only, report)),
        [] => Err(format!(
            "no build signature matched this EE memory; evidence: {}",
            serde_json::to_string(&report)?
        )
        .into()),
        many => Err(format!(
            "{} build signatures matched the same dump, which cannot be true; evidence: {}",
            many.len(),
            serde_json::to_string(&report)?
        )
        .into()),
    }
}

pub fn camera(extracted: &Path, build: &str, report: &Path) -> Result<()> {
    refuse_existing(report)?;
    let path = extracted.join("eeMemory.bin");
    if !path.is_file() {
        return Err(format!(
            "{} is missing; run `python scripts/extract-savestate.py <p2s> --out {}` first",
            path.display(),
            extracted.display()
        )
        .into());
    }
    let memory = EeMemory::open(&path)?;
    let (signature, evidence) = identify_build(&memory)?;
    if signature.name != build {
        return Err(format!(
            "--build {build} was asked for, but this dump's code is the {} build; \
             the build is read from EE memory, never from the file name",
            signature.name
        )
        .into());
    }
    let Some(globals) = signature.globals else {
        return Err(format!(
            "this dump is the {} build, whose camera manager and background state layout is unsupported; only the debug build layout is available",
            signature.name
        )
        .into());
    };

    let manager = memory.u32_at(globals.camera_manager_pointer)?;
    if manager == 0 || manager as usize >= EE_RAM_BYTES {
        return Err(format!(
            "[{:#010X}] is {manager:#010X}, which is not a CCameraManager",
            globals.camera_manager_pointer
        )
        .into());
    }
    let manager_vtable = memory.u32_at(manager + globals.manager_vtable_offset)?;
    if manager_vtable != globals.manager_vtable {
        return Err(format!(
            "manager {manager:#010X} carries vtable {manager_vtable:#010X}, not the expected \
             {:#010X}; this is not the camera manager",
            globals.manager_vtable
        )
        .into());
    }
    let camera = memory.u32_at(manager + globals.manager_active_camera)?;
    if camera == 0 || camera as usize + 0x880 > EE_RAM_BYTES {
        return Err(format!(
            "manager+{:#x} is {camera:#010X}, which is not a live camera",
            globals.manager_active_camera
        )
        .into());
    }

    let background = memory.u32_at(globals.background_pointer)?;
    let map_id = if background != 0 && (background as usize) < EE_RAM_BYTES {
        Some(memory.u16_at(background + globals.background_map_id)?)
    } else {
        None
    };

    let field = |offset: u32| memory.f32_at(camera + offset);
    let document = json!({
        "schema": CAMERA_SCHEMA,
        "source_directory": extracted.display().to_string(),
        "ee_memory_bytes": EE_RAM_BYTES,
        "build": {
            "declared": build,
            "detected": signature.name,
            "evidence": evidence,
        },
        "map": {
            "gp_background": format!("{background:#010X}"),
            "map_id": map_id,
            "map_id_source": "u16 at background state+0x04 (slot 0 is the displayed map); get map file number turns it into disk file map_id + 206",
            "map_file_number": map_id.map(|id| u32::from(id) + 206),
        },
        "camera": {
            "manager": format!("{manager:#010X}"),
            "address": format!("{camera:#010X}"),
            "vtable_word": format!("{:#010X}", memory.u32_at(camera)?),
            "position_20": memory.floats(camera + 0x20, 3)?,
            "world_matrix_90": memory.floats(camera + 0x90, 16)?,
            "target_ref_210": format!("{:#010X}", memory.u32_at(camera + 0x210)?),
            "target_ref_214": format!("{:#010X}", memory.u32_at(camera + 0x214)?),
            "zoom_254": field(0x254)?,
            "zoom_258": field(0x258)?,
            "fov_260": field(0x260)?,
            "factor_274": field(0x274)?,
            "scale_x_278": field(0x278)?,
            "aspect_27c": field(0x27C)?,
            "euler_z_280": field(0x280)?,
            "screen_centre_284": field(0x284)?,
            "screen_centre_288": field(0x288)?,
            "viewport_min_290": memory.floats(camera + 0x290, 4)?,
            "near_298": field(0x298)?,
            "viewport_max_2a0": memory.floats(camera + 0x2A0, 4)?,
            "far_2a8": field(0x2A8)?,
            "view_matrix_2c0": memory.floats(camera + 0x2C0, 16)?,
            "screen_matrix_300": memory.floats(camera + 0x300, 16)?,
            "clip_matrix_340": memory.floats(camera + 0x340, 16)?,
            "zmin_3cc": memory.i32_at(camera + 0x3CC)?,
            "zmax_3d0": memory.i32_at(camera + 0x3D0)?,
            "target_follow_3da": memory.u8_at(camera + 0x3DA)?,
            "auto_near_3dd": memory.u8_at(camera + 0x3DD)?,
            "shake_3f0": field(0x3F0)?,
            "shake_3f4": field(0x3F4)?,
            "target_object_3e4": format!("{:#010X}", memory.u32_at(camera + 0x3E4)?),
        },
        "derived": {
            "note": "sx = (+0x258 * +0x254) * (+0x2A0[0] - +0x290[0]) / 2 / tan(+0x260 / 2) and sy = +0x27C * sx (make camera matrix); the stored +0x278 is the value the engine computed and is the one to use.",
            "near_rule": "+0x3DD set means near = +0x278 / 16; clear means the authored +0x298. \
                          far is always +0x2A8.",
            "view_space": "+Z into the screen, +Y down; +0x2C0 is InverseRotateMatrix(world).",
        },
    });
    write_new(report, &serde_json::to_string_pretty(&document)?)?;
    println!(
        "{}: {} build, map {:?}, camera {camera:#010X} at ({:.3}, {:.3}, {:.3}) sx {:.3}",
        extracted.display(),
        signature.name,
        map_id,
        field(0x20)?,
        field(0x24)?,
        field(0x28)?,
        field(0x278)?,
    );
    println!("report: {}", report.display());
    Ok(())
}

// ---------------------------------------------------------------------------
// The live world out of EE memory
// ---------------------------------------------------------------------------

/// Report shape for `savestate-world`; bump on any incompatible change.
const WORLD_SCHEMA: &str = "lycoris.savestate.live-world.v1";

/// Read `view_matrix_2c0`, `screen_matrix_300` and the two viewport corners out
/// of a `lycoris.savestate.camera.v1` report.
///
/// Nothing is defaulted: a missing or short field is an error naming it, so a
/// projection is never computed against a matrix that was not there.
fn camera_projection(path: &Path) -> Result<CameraProjection> {
    let document: Value = serde_json::from_str(&fs::read_to_string(path)?)?;
    let camera = document
        .get("camera")
        .ok_or_else(|| format!("{} has no \"camera\" object", path.display()))?;
    let floats = |name: &str, count: usize| -> Result<Vec<f32>> {
        let values = camera
            .get(name)
            .and_then(Value::as_array)
            .ok_or_else(|| format!("{} has no camera.{name} array", path.display()))?;
        if values.len() < count {
            return Err(format!(
                "{}: camera.{name} has {} entries, {count} are needed",
                path.display(),
                values.len()
            )
            .into());
        }
        values
            .iter()
            .take(count)
            .map(|value| {
                value.as_f64().map(|number| number as f32).ok_or_else(|| {
                    format!("{}: camera.{name} holds a non-number", path.display()).into()
                })
            })
            .collect()
    };
    let view = floats("view_matrix_2c0", 16)?;
    let screen = floats("screen_matrix_300", 16)?;
    let min = floats("viewport_min_290", 2)?;
    let max = floats("viewport_max_2a0", 2)?;
    let mut projection = CameraProjection {
        view: [0.0; 16],
        screen: [0.0; 16],
        viewport_min: [min[0], min[1]],
        viewport_max: [max[0], max[1]],
    };
    projection.view.copy_from_slice(&view);
    projection.screen.copy_from_slice(&screen);
    Ok(projection)
}

fn json_placement(placement: &live_world::Placement) -> Value {
    json!({
        "node": format!("{:#010X}", placement.node),
        "node_type_0f": placement.node_type,
        "world_position_9c_ac_bc": placement.world_position,
        "object_matrix_90": placement.object_matrix,
        "local_position_20": placement.local_position,
        "rotation_quaternion_30": placement.rotation_quaternion,
        "scale_40": placement.scale,
        "visibility_200": placement.visibility,
        "visibility_flags_20c": placement.visibility_flags,
        "draw_flags_6c": placement.draw_flags,
        "parent_208": format!("{:#010X}", placement.parent),
        "pivot_position_1d0": placement.pivot_position,
        "pivot_posture_1e0": placement.pivot_posture,
        "pivot_scale_1f0": placement.pivot_scale,
    })
}

fn json_block(block: &live_world::AnimationBlock) -> Value {
    json!({
        "address": block.address.map(|address| format!("{address:#010X}")),
        "clip_word": format!("{:#010X}", block.clip_word),
        "animation_slot": block.animation_slot,
        "clip_index": block.clip_index,
        "kods_member": block.kods_member,
        "behaviour": format!("{:#010X}", block.behaviour),
        "repeat": block.repeat,
        "start_frame": block.start_frame,
        "end_frame": block.end_frame,
        "play_speed": block.play_speed,
        "blend_frames_t": block.blend_frames,
    })
}

fn json_animation(animation: &live_world::AnimationState) -> Value {
    json!({
        "address": format!("{:#010X}", animation.address),
        "flags_91": animation.flags,
        "frame_counter_98": animation.frame_counter,
        "counter_multiplier_9c": animation.counter_multiplier,
        "blending": animation.frame_counter < 0.0,
        "data_slots": animation.data_slots.iter().map(|slot| json!({
            "slot": slot.slot,
            "data": format!("{:#010X}", slot.data),
            "packed_set": slot.packed_set,
            "kind": slot.kind,
            "member": slot.member,
        })).collect::<Vec<_>>(),
        "running": json_block(&animation.running),
        "parked": animation.parked.iter().map(json_block).collect::<Vec<_>>(),
        "ring_read_cursor_2f0": animation.read_cursor,
        "ring_write_cursor_2f2": animation.write_cursor,
        "controller_94": format!("{:#010X}", animation.controller),
        "controller_entries_38": animation.controller_entries,
        "controller_length_64": animation.controller_length,
        "velocity_controller_300": format!("{:#010X}", animation.velocity_controller),
        "root_position_delta_1a0": animation.root_position_delta,
        "root_rotation_delta_1b0": animation.root_rotation_delta,
    })
}

fn json_character(
    character: &live_world::LiveCharacter,
    projection: Option<&CameraProjection>,
    frame: Option<[f32; 2]>,
) -> Value {
    let projected = projection
        .zip(character.placement.as_ref())
        .map(|(camera, node)| {
            let point = camera.project(node.world_position);
            json!({
                "method": "the character's own node origin through the camera report's view (+0x2C0) and screen (+0x300) matrices; a position-only test, because get bounding sphere returns the global default sphere whose radius is 1,000,000",
                "view_space": point.view,
                "screen": point.screen,
                "draw_target_pixel": point.draw,
                "frame_pixel": point.draw.zip(frame)
                    .map(|(draw, frame)| camera.draw_to_frame(draw, frame)),
                "inside_viewport": point.inside,
                "behind_eye": point.behind,
            })
        });
    json!({
        "slot": character.slot,
        "address": format!("{:#010X}", character.address),
        "number": character.number,
        "packed_variant_04": format!("{:#010X}", character.packed),
        "modelling_member_08": character.modelling_member,
        "halt_flags_09": character.halt_flags,
        "flags_0a": character.flags,
        "no_render": character.no_render,
        "differential_motion": character.differential_motion,
        "hierarchy_transform": character.hierarchy_transform,
        "floor_follow": character.floor_follow,
        "within_scan_bound": character.within_scan_bound,
        "visible": character.visible(),
        "file": character.file.as_ref().map(|file| json!({
            "category": file.category.singular(),
            "group": file.group,
            "disk": file.disk,
            "id_in_category": file.id_in_category,
            "rule": "entity file lookup (debug 002C21F0): disk = base + (id - bias) for the group whose id range contains the character number",
        })),
        "root_differ_10": character.root_differ,
        "rotation_differ_20": character.rotation_differ,
        "clone_master_50": format!("{:#010X}", character.clone_master),
        "model_handler_58": format!("{:#010X}", character.model_handler),
        "attr_data_70": format!("{:#010X}", character.attr_data),
        "placement": character.placement.as_ref().map(json_placement),
        "animation": character.animation.as_ref().map(json_animation),
        "equipment": character.equipment.iter().map(|model| json!({
            "element": format!("{:#010X}", model.element),
            "index": model.index,
            "model_number": model.model_number,
            "character": format!("{:#010X}", model.character),
            "character_slot": model.character_slot,
        })).collect::<Vec<_>>(),
        "projection": projected,
    })
}

pub fn world(
    extracted: &Path,
    build: &str,
    report: &Path,
    camera_report: Option<&Path>,
    frame_size: Option<(u32, u32)>,
) -> Result<()> {
    refuse_existing(report)?;
    let path = extracted.join("eeMemory.bin");
    if !path.is_file() {
        return Err(format!(
            "{} is missing; run `python scripts/extract-savestate.py <p2s> --out {}` first",
            path.display(),
            extracted.display()
        )
        .into());
    }
    let bytes = fs::read(&path)?;
    let world = LiveWorld::read(&bytes, build)?;
    let projection = camera_report.map(camera_projection).transpose()?;
    let frame = frame_size.map(|(width, height)| [width as f32, height as f32]);

    let document = json!({
        "schema": WORLD_SCHEMA,
        "source_directory": extracted.display().to_string(),
        "ee_memory_bytes": EE_RAM_BYTES,
        "camera_report": camera_report.map(|path| path.display().to_string()),
        "console_frame_size": frame_size.map(|(width, height)| [width, height]),
        "build": {
            "declared": build,
            "detected": world.build,
            "evidence": {
                "method": world.evidence.method,
                "boot_path": world.evidence.boot_path,
                "candidates": world.evidence.candidates.iter().map(|probe| json!({
                    "build": probe.build,
                    "probe": "camera(CDB*) prologue",
                    "address": format!("{:#010X}", probe.address),
                    "words_expected": probe.words_expected,
                    "words_matched": probe.words_matched,
                })).collect::<Vec<_>>(),
            },
        },
        "map": {
            "gp_background": format!("{:#010X}", world.map.background),
            "map_id": world.map.map_id,
            "map_file_number": world.map.map_file_number,
            "map_id_source": "u16 at background state+0x04 (slot 0 is the displayed map); get map file number turns it into disk file map_id + 206",
        },
        "manager": {
            "address": format!("{:#010X}", world.manager.address),
            "class_id_0c": format!("{:#010X}", world.manager.class_id),
            "scan_bound_10": world.manager.scan_bound,
            "slot_array_14": format!("{:#010X}", world.manager.slot_array),
            "priority_bytes_18": format!("{:#010X}", world.manager.priority_bytes),
            "priority_order_1c": format!("{:#010X}", world.manager.priority_order),
            "slots": live_world::CHARACTER_SLOTS,
            "stride": live_world::CHARACTER_STRIDE,
            "equipment_manager": world.manager.equipment_manager
                .map(|address| format!("{address:#010X}")),
            "sub_managers": world.manager.sub_managers.iter().map(|node| json!({
                "address": format!("{:#010X}", node.address),
                "vtable": format!("{:#010X}", node.vtable),
                "get_class_id_40": format!("{:#010X}", node.get_class_id),
                "get_priority_44": format!("{:#010X}", node.get_priority),
            })).collect::<Vec<_>>(),
        },
        "summary": {
            "live": world.live_count(),
            "visible": world.visible_count(),
            "inside_viewport": projection.as_ref().map(|camera| world.characters.iter()
                .filter(|character| character.placement.as_ref().is_some_and(|node|
                    camera.project(node.world_position).inside))
                .count()),
            "visible_and_inside_viewport": projection.as_ref().map(|camera| world.characters.iter()
                .filter(|character| character.visible()
                    && character.placement.as_ref().is_some_and(|node|
                        camera.project(node.world_position).inside))
                .count()),
            "by_category": {
                "character": world.in_category(Category::Character).count(),
                "object": world.in_category(Category::Object).count(),
                "weapon": world.in_category(Category::Weapon).count(),
                "effect": world.in_category(Category::Effect).count(),
            },
        },
        "characters": world.characters.iter()
            .map(|character| json_character(character, projection.as_ref(), frame))
            .collect::<Vec<_>>(),
        "diagnostics": world.diagnostics.iter().map(|diagnostic| json!({
            "code": diagnostic.code,
            "detail": diagnostic.detail,
        })).collect::<Vec<_>>(),
        "not_read": [
            "No per-character bounding sphere: get bounding sphere returns the file-scope default, radius 1,000,000 (__sinit). Frustum membership is a position-only test.",
            "person manager's 305 x 880-byte records are not read; every NPC it places is already a live character in the array above.",
            "object manager (gpObjectManager) is the render-side object list and is not walked; object and effect instances are reported as the live characters entity file lookup files under those groups.",
        ],
    });
    write_new(report, &serde_json::to_string_pretty(&document)?)?;
    println!(
        "{}: {} build, map {:?}, {} live / {} visible character(s)",
        extracted.display(),
        world.build,
        world.map.map_id,
        world.live_count(),
        world.visible_count(),
    );
    for character in &world.characters {
        let position = character
            .placement
            .as_ref()
            .map_or([f32::NAN; 3], |node| node.world_position);
        let clip = character.animation.as_ref().map_or_else(
            || "no character anim".to_string(),
            |animation| {
                format!(
                    "{:#010X} @ {:.2}",
                    animation.running.clip_word, animation.frame_counter
                )
            },
        );
        println!(
            "  slot {:3} number {:5} {} at ({:.1}, {:.1}, {:.1}) clip {clip}",
            character.slot,
            character.number,
            if character.visible() {
                "visible"
            } else {
                "hidden "
            },
            position[0],
            position[1],
            position[2],
        );
    }
    println!("report: {}", report.display());
    Ok(())
}
