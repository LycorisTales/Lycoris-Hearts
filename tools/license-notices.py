#!/usr/bin/env python3
"""Regenerate dependency notices from the locked Cargo graph and local sources.

Requires Python 3.10+, Cargo, the pinned Rust toolchain, and cached dependencies.
No network requests, dependency installation, or compilation are performed.
Upstream supplements are checked-in, revision-pinned license texts whose hashes
are validated before use. Run after dependency or toolchain changes.
"""

from __future__ import annotations

import argparse
from collections.abc import Iterator
import hashlib
import json
import os
from pathlib import Path
import re
import struct
import subprocess
import sys

from wayland_notices import wayland_notices


ROOT = Path(__file__).resolve().parents[1]
LICENSE_PREFIXES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE")
FONT_NOTICE_NAMES = {"OFL.txt", "UFL.txt", "Hack-Regular.txt", "emoji-icon-font-mit-license.txt"}
SELECTIONS = {"self_cell": "Apache-2.0", "wgpu-hal": "MIT"}
W3C_SOURCES = {"winit": "src/keyboard.rs", "cursor-icon": "src/lib.rs"}


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def run(*args: str, env: dict[str, str] | None = None) -> str:
    return subprocess.check_output(args, cwd=ROOT, env=env, encoding="utf-8").strip()


def normalize(data: bytes) -> str:
    return data.decode("utf-8-sig").replace("\r\n", "\n").replace("\r", "\n").rstrip() + "\n"


def is_notice_file(path: Path, package: str) -> bool:
    # objc2-foundation's copying.rs implements NSCopying. It is not COPYING.
    if path.suffix.lower() == ".rs":
        return False
    return path.name.upper().startswith(LICENSE_PREFIXES) or (
        package == "epaint_default_fonts" and path.name in FONT_NOTICE_NAMES
    )


def rust_notice(path: Path, start: str, end: str) -> bytes:
    """Extract one complete line-comment notice. Fail if a crate update changes its boundaries."""
    lines = path.read_text(encoding="utf-8").splitlines()
    first = next((i for i, line in enumerate(lines) if line.startswith("// " + start)), None)
    if first is not None:
        block = []
        for line in lines[first:]:
            if line and not line.startswith("//"):
                break
            block.append(line.removeprefix("//").removeprefix(" ").rstrip())
            if end in line:
                return ("\n".join(block) + "\n").encode("utf-8")
    raise ValueError(f"Missing or incomplete source notice in {path}")


def embedded_notices(base: Path, package: str) -> Iterator[tuple[str, bytes]]:
    if package in W3C_SOURCES:
        relative = W3C_SOURCES[package]
        # Include the specification URLs and modification attribution before the license.
        data = rust_notice(base / relative, "This file contains a", "END OF W3C SHORT NOTICE")
        markers = (b"BEGINNING OF W3C LICENSE", b"END OF W3C LICENSE", b"BEGINNING OF W3C SHORT NOTICE")
        if not all(marker in data for marker in markers):
            raise ValueError(f"Incomplete W3C notice in {base / relative}")
        yield f"{relative} (W3C license and short notice)", data
    elif package == "libm":
        for relative in ("src/math/exp2.rs", "src/math/exp2f.rs"):
            data = rust_notice(base / relative, "Copyright (c) 2005 David Schultz", "SUCH DAMAGE.")
            yield f"{relative} (FreeBSD notice)", data
    elif package.startswith("wayland-"):
        yield from wayland_notices(base, package)


def font_names(path: Path) -> str:
    """Read copyright/trademark/license name records without a font dependency."""
    data = path.read_bytes()
    count = struct.unpack_from(">H", data, 4)[0]
    table = None
    for index in range(count):
        tag, _, offset, _ = struct.unpack_from(">4sIII", data, 12 + 16 * index)
        if tag == b"name":
            table = offset
            break
    if table is None:
        raise ValueError(f"Font has no name table: {path.name}")
    _, count, strings = struct.unpack_from(">HHH", data, table)
    labels = {0: "Copyright", 7: "Trademark", 8: "Manufacturer", 9: "Designer", 13: "License description", 14: "License URL"}
    entries = set()
    for index in range(count):
        platform, _, _, name_id, length, offset = struct.unpack_from(">HHHHHH", data, table + 6 + 12 * index)
        if name_id not in labels:
            continue
        raw = data[table + strings + offset:table + strings + offset + length]
        value = raw.decode("utf-16-be" if platform in (0, 3) else "mac_roman").strip()
        if value:
            entries.add((name_id, value))
    return "\n\n".join(f"{labels[key]}:\n{value}" for key, value in sorted(entries)) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", default="x86_64-pc-windows-msvc")
    parser.add_argument("--check", action="store_true", help="verify generated files without writing")
    args = parser.parse_args()
    env = os.environ.copy()
    if "CARGO_HOME" not in env and (ROOT / ".cargo-local").is_dir():
        env["CARGO_HOME"] = str(ROOT / ".cargo-local")
    metadata = json.loads(run("cargo", "metadata", "--format-version", "1", "--locked", "--offline", "--filter-platform", args.target, env=env))
    workspace_ids = set(metadata["workspace_members"])
    packages = sorted((p for p in metadata["packages"] if p["id"] not in workspace_ids), key=lambda p: (p["name"], p["version"]))
    supplements = json.loads((ROOT / "licensing/upstream/sources.json").read_text(encoding="utf-8"))
    supplemental_by_package: dict[str, list[dict]] = {}
    for entry in supplements:
        path = ROOT / entry["path"]
        if not path.resolve().is_relative_to(ROOT):
            raise ValueError("Supplement path must be inside this project")
        if digest(path.read_bytes()) != entry["sha256"]:
            raise ValueError(f"Changed pinned upstream notice: {entry['path']}")
        for package in entry["packages"]:
            supplemental_by_package.setdefault(package, []).append(entry)

    texts: dict[str, str] = {}
    records = []
    missing = []

    def add_notice(refs: list[dict], source: str, data: bytes, url: str | None = None) -> None:
        text = normalize(data)
        text_id = digest(text.encode("utf-8"))
        texts[text_id] = text
        ref = {"source": source, "sha256": digest(data), "text_id": text_id}
        if url:
            ref["source_url"] = url
        refs.append(ref)

    for package in packages:
        key = f"{package['name']}@{package['version']}"
        base = Path(package["manifest_path"]).parent
        refs: list[dict] = []
        paths = {p for p in base.rglob("*") if is_notice_file(p, package["name"]) and p.is_file()}
        if package.get("license_file"):
            explicit = base / package["license_file"]
            if explicit.is_file():
                paths.add(explicit)
            else:
                missing.append(f"{key}: declared license-file is missing")
        for path in sorted(paths, key=Path.as_posix):
            # This package offers an explicit Apache alternative. Do not
            # present its unused GPL option as a requirement of this project.
            if package["name"] == "self_cell" and "GPL" in path.name.upper():
                continue
            add_notice(refs, path.relative_to(base).as_posix(), path.read_bytes())
        for supplement in supplemental_by_package.get(key, []):
            add_notice(refs, supplement["path"], (ROOT / supplement["path"]).read_bytes(), supplement["source_url"])
        for label, data in embedded_notices(base, package["name"]):
            add_notice(refs, label, data)
        if package["name"] == "epaint_default_fonts":
            for path in sorted((base / "fonts").glob("*.ttf")):
                names = font_names(path)
                if names.strip():
                    add_notice(refs, path.relative_to(base).as_posix() + " (name-table notices)", names.encode("utf-8"))
        if package["name"] == "khronos_api":
            # Registry files carry notices omitted from the crate-level license.
            for path in sorted(base.rglob("*")):
                if not path.is_file() or path.suffix not in (".xml", ".idl"):
                    continue
                source = path.read_text(encoding="utf-8")
                blocks = re.findall(r"<!--(.*?)-->|<comment>(.*?)</comment>", source, re.DOTALL)
                for index, pair in enumerate(blocks):
                    block = next(part for part in pair if part)
                    if "copyright" in block.lower():
                        add_notice(refs, f"{path.relative_to(base).as_posix()} (notice {index + 1})", block.strip().encode("utf-8"))
                if path.suffix == ".idl":
                    header = "\n".join(line[2:].lstrip() for line in source.splitlines() if line.startswith("//"))
                    if "Copyright" in header:
                        add_notice(refs, path.relative_to(base).as_posix() + " (header)", header.encode("utf-8"))
        if not refs:
            missing.append(f"{key}: no license or notice text found")
        if not package.get("license") and not package.get("license_file"):
            missing.append(f"{key}: no declared license")
        records.append({"name": package["name"], "version": package["version"], "declared_license": package["license"], "selected_license": SELECTIONS.get(package["name"]), "repository": package.get("repository"), "source": "crates.io" if package.get("source") else "vendored", "notices": refs})

    play = ROOT / "licensing/play/License.txt"
    play_refs: list[dict] = []
    add_notice(play_refs, "licensing/play/License.txt", play.read_bytes(), "https://github.com/jpd002/Play-/blob/83700b2c31e593bc94e845b4b31b797be84dda59/License.txt")
    upscaler = ROOT / "licensing/real-esrgan/LICENSE"
    upscaler_refs: list[dict] = []
    add_notice(upscaler_refs, "licensing/real-esrgan/LICENSE", upscaler.read_bytes(), "https://github.com/xinntao/Real-ESRGAN/blob/v0.2.5.0/LICENSE")
    patches: list[dict] = []
    patch_path = ROOT / "vendor/wgpu-hal-30.0.1/PATCHES.md"
    add_notice(patches, "vendor/wgpu-hal-30.0.1/PATCHES.md", patch_path.read_bytes())

    runtime_root = Path(run("rustc", "--print", "sysroot")) / "share/doc/rust"
    runtime_file = runtime_root / "COPYRIGHT-library.html"
    runtime_outputs: dict[str, bytes] = {}
    if runtime_file.is_file():
        runtime_outputs["licensing/rust/COPYRIGHT-library.html"] = runtime_file.read_bytes()
        links = sorted(set(re.findall(r'href="(licenses/[^\"]+)"', runtime_file.read_text(encoding="utf-8"))))
        for link in links:
            runtime_outputs["licensing/rust/" + link] = (runtime_root / link).read_bytes()
    else:
        missing.append("Rust standard-library COPYRIGHT-library.html is not installed")
    runtime = {"rustc": run("rustc", "--version"), "files": [{"path": path, "sha256": digest(data)} for path, data in sorted(runtime_outputs.items())]}

    def text_link(text_id: str) -> str:
        return f"[text {text_id[:16]}](#text-{text_id})"

    def fence(text: str) -> str:
        # Longer than any backtick run, so every text stays verbatim.
        longest = max((len(run) for run in re.findall(r"`+", text)), default=0)
        return "`" * max(3, longest + 1)

    header = f"""# Lycoris Hearts third-party licenses and notices

Generated by `python tools/license-notices.py --target {args.target}`.
Inventory: [`licensing/dependencies.json`](licensing/dependencies.json)

Lycoris Hearts is distributed under the GNU General Public License, version 3
only (GPL-3.0-only). See [LICENSE](LICENSE) and the licensing history in the source tree.
Third-party components retain their existing terms.

Scope: Cargo's locked workspace dependency graph for `{args.target}`,
with default workspace features. This conservative inventory includes build
and development dependencies; it is not a claim that every package is linked
into every executable. Additional targets or features require regeneration.
License files are reproduced as supplied, including alternative permissive
terms. OR alternatives are alternatives, not cumulative requirements.
self_cell is used under its Apache-2.0 option; wgpu-hal under its MIT option.

Bundled egui fonts include Hack (MIT and Bitstream Vera notices), Noto Emoji
(SIL OFL 1.1), Ubuntu (Ubuntu Font Licence 1.0), and emoji-icon-font (MIT).
Their exact notice files and embedded font copyright records appear below.

The GS address helpers are adapted from Play! at revision
`83700b2c31e593bc94e845b4b31b797be84dda59` under the
[BSD-2-Clause license](#text-{play_refs[0]['text_id']}).

The texture upscaler bundles the `realesr-animevideov3` model weights of
Real-ESRGAN, release `v0.2.5.0`, unmodified, under the
[BSD-3-Clause license](#text-{upscaler_refs[0]['text_id']}).

The locally modified wgpu-hal retains its MIT OR Apache-2.0 terms. Its
modification notice is included below and in the vendored `PATCHES.md`.

Rust standard-library notices are reproduced in
[`licensing/rust/COPYRIGHT-library.html`](licensing/rust/COPYRIGHT-library.html)
and its accompanying license files. Distribute that directory together with
this file when distributing binaries. The Rust inventory is supplied by the
installed toolchain and includes components across supported targets; it does
not relicense this project.

This inventory does not identify files in a future release bundle.
Separately shipped DXC/native runtime DLLs and user-supplied game data/fonts
are not inventoried by Cargo. If such files are
included in a release, their exact builds and redistribution terms must also
be recorded. No complete release-bundle audit is claimed here.

- Dependency packages: {len(records)}
- Missing source-license records: {len(missing)}
"""
    if missing:
        header += "\n## Missing records\n\n" + "\n".join("- " + row for row in missing) + "\n"
    parts = [header, "\n## Package index\n"]
    for record in records:
        parts.append(f"\n### {record['name']} {record['version']}\n\n- Declared: {record['declared_license']}\n")
        if record["selected_license"]:
            parts.append(f"- Selected: {record['selected_license']}\n")
        if record["repository"]:
            parts.append(f"- Upstream: {record['repository']}\n")
        for notice in record["notices"]:
            parts.append(f"- `{notice['source']}` -> {text_link(notice['text_id'])}\n")
    parts.append("\n## Additional project components\n\n")
    for notice in play_refs + upscaler_refs + patches:
        parts.append(f"- `{notice['source']}` -> {text_link(notice['text_id'])}\n")
    parts.append("\n## Full notice texts\n")
    for text_id, text in sorted(texts.items()):
        mark = fence(text)
        parts.append(f"\n### text {text_id}\n\n{mark}text\n{text}{mark}\n")
    inventory = {"schema": 1, "target": args.target, "scope": "locked workspace default-feature graph, including build and development dependencies", "cargo_lock_sha256": digest((ROOT / "Cargo.lock").read_bytes()), "packages": records, "additional_notices": play_refs + upscaler_refs + patches, "rust_standard_library": runtime, "missing": missing}
    outputs = {"THIRD_PARTY_LICENSES.md": "".join(parts).encode("utf-8"), "licensing/dependencies.json": (json.dumps(inventory, ensure_ascii=False, indent=2) + "\n").encode("utf-8"), **runtime_outputs}
    changed = []
    for relative, data in outputs.items():
        path = ROOT / relative
        if not path.is_file() or path.read_bytes() != data:
            changed.append(relative)
            if not args.check:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
    print(f"{len(records)} packages; {len(texts)} unique notice texts; {len(missing)} missing records")
    if args.check and changed:
        print("Out-of-date generated files:\n" + "\n".join(changed), file=sys.stderr)
        return 1
    if not args.check:
        print(f"Updated {len(changed)} generated files")
    if missing:
        print("\n".join(missing), file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
