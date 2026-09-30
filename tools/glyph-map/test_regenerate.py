"""Synthetic tests: no source font bytes are embedded in this test suite."""

import copy
import hashlib
import unittest

import regenerate


def fixture():
    glyphs = []
    for word, character in [(0x63, "Ａ"), (0x41, "￥"), (0x405b, "Ⅰ")]:
        glyphs.append({"word": word, "shift_jis_bytes": list(character.encode("cp932")),
                       "tile_hex": bytes([word & 255] * 512).hex()})
    glyphs.append({"word": 0xc014, "shift_jis_bytes": None, "tile_hex": bytes([5] * 512).hex()})
    evidence = {"build": "Usa", "glyphs": glyphs}
    review = {"builds": ["Usa"], "font_sha256": [regenerate.font_digest(glyphs)],
              "text_controls": {"1": " ", "10": "\n"}, "labels": {
                  str(0xc014): {"text": "[R1]", "tile_sha256": hashlib.sha256(bytes([5] * 512)).hexdigest()}}}
    return evidence, review


class RegenerationTests(unittest.TestCase):
    def test_native_width_normalization_preserves_symbol_identity(self):
        evidence, review = fixture()
        document = regenerate.regenerate(evidence, review)
        self.assertEqual(document["glyphs"][str(0x63)], "A")
        self.assertEqual(document["glyphs"][str(0x41)], "¥")
        self.assertEqual(document["glyphs"][str(0x405b)], "Ⅰ")
        self.assertEqual(document["glyphs"][str(0xc014)], "[R1]")
        self.assertNotIn("tile_hex", str(document))

    def test_changed_font_cannot_silently_reuse_reviewed_labels(self):
        evidence, review = fixture()
        changed = copy.deepcopy(evidence)
        changed["glyphs"][-1]["tile_hex"] = bytes([6] * 512).hex()
        with self.assertRaisesRegex(ValueError, "source font changed"):
            regenerate.regenerate(changed, review)
        # Even approving a new overall font does not approve changed icon art.
        review["font_sha256"].append(regenerate.font_digest(changed["glyphs"]))
        with self.assertRaisesRegex(ValueError, "reviewed pixels"):
            regenerate.regenerate(changed, review)

    def test_wrong_build_and_stale_label_entries_are_rejected(self):
        evidence, review = fixture()
        evidence["build"] = "Japan"
        with self.assertRaisesRegex(ValueError, "unreviewed source build"):
            regenerate.regenerate(evidence, review)
        evidence["build"] = "Usa"
        review["labels"]["65535"] = {"text": "x", "tile_sha256": "0" * 64}
        with self.assertRaisesRegex(ValueError, "absent from this font"):
            regenerate.regenerate(evidence, review)


if __name__ == "__main__":
    unittest.main()
