"""Offline regression checks for the notice generator and current target inventory."""

import json
from pathlib import Path
import re
import runpy
from tempfile import TemporaryDirectory
import unittest

from wayland_notices import wayland_notices


ROOT = Path(__file__).resolve().parents[1]
generator = runpy.run_path(str(ROOT / "tools/license-notices.py"))


class NoticeTests(unittest.TestCase):
    def test_source_files_are_not_license_files(self):
        for name in ("src/copying.rs", "src/tests/copying.rs", "LICENSE.rs"):
            self.assertFalse(generator["is_notice_file"](Path(name), "objc2-foundation"))
        for name in ("COPYING", "COPYING.LIB", "LICENSE-MIT.txt"):
            self.assertTrue(generator["is_notice_file"](Path(name), "example"))

    def test_foundation_has_full_mit_notices(self):
        copies = json.loads((ROOT / "licensing/upstream/sources.json").read_text("utf-8"))
        for version in ("0.2.2", "0.3.2"):
            texts = [(ROOT / entry["path"]).read_text("utf-8") for entry in copies
                     if f"objc2-foundation@{version}" in entry["packages"]]
            self.assertTrue(any("Permission is hereby granted" in t for t in texts), version)

    def test_truncated_rust_notice_fails_before_following_code(self):
        with TemporaryDirectory() as temp:
            path = Path(temp) / "lib.rs"
            path.write_text("// Start\nfn main() {}\n// End\n", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "incomplete"):
                generator["rust_notice"](path, "Start", "End")

    def test_wayland_protocol_and_spdx_license(self):
        with TemporaryDirectory() as temp:
            base = Path(temp)
            (base / "test.xml").write_text(
                "<protocol><copyright><![CDATA[Copyright A & B\nSPDX-License-Identifier: MIT]]>"
                "</copyright></protocol>", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "no text for MIT"):
                list(wayland_notices(base, "wayland-protocols-plasma"))
            (base / "LICENSES").mkdir()
            (base / "LICENSES/MIT.txt").write_bytes(b"Example license")
            notices = dict(wayland_notices(base, "wayland-protocols-plasma"))
            self.assertEqual(notices["LICENSES/MIT.txt"], b"Example license")
            self.assertIn(b"Copyright A & B", notices["test.xml (copyright)"])
            self.assertFalse(list(wayland_notices(base, "wayland-scanner")))

    def test_generated_embedded_notices(self):
        content = (ROOT / "THIRD_PARTY_LICENSES.md").read_text("utf-8")
        for name in ("src/keyboard.rs", "src/lib.rs"):
            self.assertIn(f"{name} (W3C license and short notice)", content)
        self.assertEqual(content.count("END OF W3C SHORT NOTICE"), 2)
        for name in ("exp2.rs", "exp2f.rs"):
            self.assertIn(f"src/math/{name} (FreeBSD notice)", content)
        self.assertIn("Copyright (c) 2005 David Schultz", content)

    def test_release_links_resolve(self):
        content = (ROOT / "THIRD_PARTY_LICENSES.md").read_text("utf-8")
        index, texts = content.split("## Full notice texts\n", 1)
        anchors = set(re.findall(r"^### text ([a-f0-9]{64})$", texts, re.MULTILINE))
        files = {"LICENSE", "licensing/dependencies.json", "licensing/rust/COPYRIGHT-library.html"}
        for link in re.findall(r"\]\(([^)]+)\)", index):
            if link.startswith("#text-"):
                self.assertIn(link[6:], anchors)
            elif not link.startswith(("http://", "https://")):
                self.assertIn(link, files)
                self.assertTrue((ROOT / link).is_file(), link)


if __name__ == "__main__":
    unittest.main()
