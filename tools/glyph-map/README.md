# Regenerate the English character lookup

The font file contains native Shift-JIS codes for its 425 character tiles.
The English font's Latin letters use fullwidth character codes; those codes
describe the visible letters correctly. Python's standard CP932 decoder and
width normalization recover their ordinary Unicode text. Native kana, kanji,
symbols and Roman numerals keep their identities.

`reviewed-labels.json` supplies 12 project-authored display aliases for controller
pictures and an ASCII apostrophe convention. These are human-readable labels,
not a claim that the picture tiles contain Unicode text. Two additional entries
preserve the text inspector's space/newline conventions for control words.
Normal engine playback continues to execute the control words and draw the
source's glyph pixels.

The previous character lookup was authored by the project owner. It is not an
input to this generator. The regenerated lookup corrects a mislabeled yen sign,
two kana characters and stray spaces, restores three omitted character tiles,
and excludes the unused blank picture tile that previously had a currency label.
The optional outline renderer reads this same character lookup and retains its
existing set of measured glyph IDs.

## Reproduce

Run from the repository root, with your own source data:

```powershell
cargo build -p lycoris-cli --bin lycoris
New-Item -ItemType Directory docs/private/glyph-regeneration -Force
target/debug/lycoris font-glyph-export --game-path game_iso/game.iso --output docs/private/glyph-regeneration/font-en.json
python tools/glyph-map/regenerate.py --font docs/private/glyph-regeneration/font-en.json --output crates/lycoris-formats/data/text-glyph-table-en.json --check
```

The exporter refuses to overwrite an existing evidence file. Remove `--check`
from the final command to regenerate the lookup. The export includes original
font pixels and belongs in ignored local research files; the generated lookup
contains character mappings, review metadata and hashes, with no image data.

The source fingerprint covers sorted glyph IDs, native codes and pixels. A
different font is rejected until its art and codes have been reviewed. Each
authored alias also pins its own tile hash. A modified source font requires a
separate review; the source's build name alone is insufficient.

For local visual review, install Pillow in your own Python environment if needed:

```powershell
python tools/glyph-map/regenerate.py --font docs/private/glyph-regeneration/font-en.json --sheets docs/private/glyph-regeneration/sheets
```

The contact sheets show glyph IDs, original pixels and the native Unicode code
points. Compare actual letter/symbol shapes before changing an alias or accepting
a new fingerprint. The 20 unused controller-picture slots have no label. If a
source adds an unrecognized picture, leave it unmapped until reviewed.

`--compare path/to/old-map.json --report docs/private/glyph-regeneration/report.json`
can report differences while regenerating. Comparison data never influences the
new mapping. Tests use entirely synthetic pixel buffers:

```powershell
python -m unittest discover -s tools/glyph-map -p test_regenerate.py
```
