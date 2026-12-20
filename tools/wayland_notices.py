"""Collect notices from the Wayland protocol definitions used to generate bindings."""

from collections.abc import Iterator
from pathlib import Path
import re
from textwrap import dedent
import xml.etree.ElementTree as ET


def wayland_notices(base: Path, package_name: str) -> Iterator[tuple[str, bytes]]:
    """Yield protocol copyrights and their accompanying license texts in stable order."""
    # wayland-scanner also has XML files, but those are parser test fixtures.
    if package_name != "wayland-client" and not package_name.startswith("wayland-protocols"):
        return

    # KDE protocols refer to SPDX license IDs inside the XML. The texts live
    # in LICENSES/ under names such as MIT-CMU.txt, outside the usual scan.
    licenses = sorted(base.rglob("LICENSES/*.txt"), key=Path.as_posix)
    available = {path.stem for path in licenses}
    for path in licenses:
        yield path.relative_to(base).as_posix(), path.read_bytes()

    protocols = sorted(base.rglob("*.xml"), key=Path.as_posix)
    if not protocols:
        raise ValueError(f"{package_name}: no protocol definitions found")
    for path in protocols:
        source = path.relative_to(base).as_posix()
        # ElementTree handles both plain text and CDATA, including SPDX headers.
        blocks = [
            dedent("".join(node.itertext())).strip()
            for node in ET.parse(path).iter("copyright")
        ]
        if not blocks or not all(blocks):
            # Plasma also ships a legacy XML file with no copyright element.
            if source == "plasma-wayland-protocols/src/protocols/fullscreen-shell.xml" and not blocks:
                continue
            raise ValueError(f"{package_name}: missing protocol copyright in {source}")
        notice = "\n\n".join(blocks) + "\n"
        # Plasma uses one license ID per protocol. Flag missing texts or
        # unfamiliar expressions when updating the locked dependency.
        if package_name == "wayland-protocols-plasma":
            for identifier in re.findall(r"SPDX-License-Identifier:[ \t]*(.*)", notice):
                if identifier.strip() not in available:
                    raise ValueError(f"{package_name}: no text for {identifier} in {source}")
        yield f"{source} (copyright)", notice.encode("utf-8")
