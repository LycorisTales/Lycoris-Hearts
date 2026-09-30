#!/usr/bin/env python3
"""Rebuild Unicode lookup data from a local font export and reviewed labels.

Font pixels stay in the local evidence export, never in the generated lookup.
Python's standard CP932 codec decodes the source's native Shift-JIS codes.
Pillow is optional and is used only for local contact-sheet review.
"""

import argparse
import hashlib
import json
import pathlib
import sys
import unicodedata


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def tile_bytes(glyph):
    pixels = bytes.fromhex(glyph["tile_hex"])
    if len(pixels) != 512:
        raise ValueError(f"glyph {glyph['word']:04x}: expected a 32x32 four-bit tile")
    return pixels


def native_character(glyph):
    code = glyph["shift_jis_bytes"]
    if code is None:
        return None
    try:
        return bytes(code).decode("cp932")
    except UnicodeDecodeError:
        return None


def normalized_character(glyph):
    character = native_character(glyph)
    if character is None:
        return None
    # Only width compatibility forms are normalised. NFKC on arbitrary symbols
    # would also turn Roman numeral glyphs into multiple Latin letters.
    return "".join(
        unicodedata.normalize("NFKC", char)
        if 0xFF01 <= ord(char) <= 0xFF5E or 0xFFE0 <= ord(char) <= 0xFFE6 else char
        for char in character
    )


def font_digest(glyphs):
    digest = hashlib.sha256()
    for glyph in sorted(glyphs, key=lambda value: value["word"]):
        digest.update(glyph["word"].to_bytes(2, "little"))
        digest.update(bytes(glyph["shift_jis_bytes"] or []))
        digest.update(tile_bytes(glyph))
    return digest.hexdigest()


def read_evidence(path):
    evidence = read_json(path)
    if evidence.get("schema") != "lycoris.font-glyph-evidence.v1":
        raise ValueError("unsupported font evidence schema")
    glyphs = evidence["glyphs"]
    if len({glyph["word"] for glyph in glyphs}) != len(glyphs):
        raise ValueError("font export contains duplicate glyph words")
    for glyph in glyphs:
        tile_bytes(glyph)
    return evidence


def render_sheets(glyphs, directory, labels=None):
    from PIL import Image, ImageDraw, ImageFont

    directory.mkdir(parents=True, exist_ok=True)
    label_font = ImageFont.load_default(size=12)
    for group in range(0, len(glyphs), 64):
        rows = glyphs[group:group + 64]
        sheet = Image.new("RGB", (8 * 132, 8 * 115), "#303030")
        draw = ImageDraw.Draw(sheet)
        for index, glyph in enumerate(rows):
            x, y = (index % 8) * 132, (index // 8) * 115
            raw = tile_bytes(glyph)
            # Show the original index values; source-3 icon palettes differ,
            # but both silhouette and interior details remain visible.
            indices = bytes(value * 17 for byte in raw for value in (byte & 15, byte >> 4))
            tile = Image.frombytes("L", (32, 32), indices).resize((80, 80), Image.Resampling.NEAREST)
            sheet.paste(tile, (x + 20, y + 2))
            native = native_character(glyph)
            codepoints = " ".join(f"{ord(char):04X}" for char in native or "") or "picture"
            draw.text((x + 4, y + 84), f"{glyph['word']:04X}  U+{codepoints}", fill="white", font=label_font)
            if labels is not None:
                character = labels.get(str(glyph["word"]))
                label = "omit" if character is None else " ".join(f"{ord(ch):04X}" for ch in character)
                draw.text((x + 4, y + 99), f"label U+{label}", fill="#87cefa", font=label_font)
        sheet.save(directory / f"glyphs-{group:03d}.png")


def regenerate(evidence, review):
    if evidence["build"] not in review["builds"]:
        raise ValueError(f"unreviewed source build: {evidence['build']}")
    glyphs = sorted(evidence["glyphs"], key=lambda value: value["word"])
    fingerprint = font_digest(glyphs)
    if fingerprint not in review["font_sha256"]:
        raise ValueError("source font changed; review its contact sheets before approving its hash")
    overrides = {int(word): entry for word, entry in review["labels"].items()}
    present = {glyph["word"] for glyph in glyphs}
    if set(overrides) - present:
        raise ValueError("review contains a glyph absent from this font")
    result = {int(word): value for word, value in review["text_controls"].items()}
    counts = {"native_code": 0, "reviewed_label": 0, "omitted": 0, "text_control": len(result)}
    for glyph in glyphs:
        word = glyph["word"]
        value = normalized_character(glyph)
        if word in overrides:
            entry = overrides[word]
            if hashlib.sha256(tile_bytes(glyph)).hexdigest() != entry["tile_sha256"]:
                raise ValueError(f"glyph {word:04x} no longer matches its reviewed pixels")
            value = entry["text"]
            kind = "reviewed_label"
        else:
            kind = "native_code"
        if value is None:
            counts["omitted"] += 1
            continue
        if not isinstance(value, str) or not value:
            raise ValueError(f"glyph {word:04x} has an empty/non-string label")
        result[word] = value
        counts[kind] += 1
    document = {
        "table": "english_glyphs",
        "build_coverage": "Reviewed English font; regeneration accepts only recorded source fingerprints.",
        "provenance": (
            "GAME-VERIFIED: regenerated from the font's native Shift-JIS code tables, "
            "with project-authored display aliases reviewed against the actual glyph pixels. "
            "Native fullwidth ASCII and currency forms are width-normalized; the apostrophe and "
            "picture-glyph display aliases are recorded separately in tools/glyph-map/reviewed-labels.json. "
            "Space/newline entries are text-inspection conventions for control tokens, not font tiles. "
            "No font pixels are bundled in this lookup. The previous lookup was authored by the project owner "
            "and is not an input to regeneration."
        ),
        "source_file": "local source font export (not distributed)",
        "source_sha256": fingerprint,
        "generator": "tools/glyph-map/regenerate.py",
        "review_manifest_sha256": hashlib.sha256(
            json.dumps(review, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode("utf-8")
        ).hexdigest(),
        "entry_count": len(result),
        "derivation": counts,
        "glyphs": {str(word): result[word] for word in sorted(result)},
    }
    return document


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--font", type=pathlib.Path, required=True)
    parser.add_argument("--review", type=pathlib.Path, default=pathlib.Path(__file__).with_name("reviewed-labels.json"))
    parser.add_argument("--output", type=pathlib.Path)
    parser.add_argument("--check", action="store_true", help="Compare with --output without writing it")
    parser.add_argument("--sheets", type=pathlib.Path, help="Write local source-pixel review sheets (requires Pillow)")
    parser.add_argument("--compare", type=pathlib.Path, help="Comparison only; never an input to generated mappings")
    parser.add_argument("--report", type=pathlib.Path, help="Write a private regeneration/comparison report")
    args = parser.parse_args()
    evidence = read_evidence(args.font)
    document = regenerate(evidence, read_json(args.review)) if args.output else None
    if args.sheets:
        render_sheets(sorted(evidence["glyphs"], key=lambda glyph: glyph["word"]), args.sheets,
                      document["glyphs"] if document else None)
    if document is None:
        print(json.dumps({"font_sha256": font_digest(evidence["glyphs"]), "glyphs": len(evidence["glyphs"])}))
        return
    text = json.dumps(document, ensure_ascii=False, indent=2) + "\n"
    if args.check:
        if args.output.read_text(encoding="utf-8") != text:
            raise ValueError(f"{args.output} differs from the regenerated mapping")
    else:
        args.output.write_text(text, encoding="utf-8", newline="\n")
    report = {"entry_count": document["entry_count"], "derivation": document["derivation"],
              "source_sha256": document["source_sha256"]}
    if args.compare:
        previous = read_json(args.compare)["glyphs"]
        current = document["glyphs"]
        report["differences"] = [
            {"word": word, "previous": previous.get(word), "regenerated": current.get(word)}
            for word in sorted(set(previous) | set(current), key=int)
            if previous.get(word) != current.get(word)
        ]
    if args.report:
        args.report.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(report, ensure_ascii=True))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError) as error:
        sys.exit(str(error))
