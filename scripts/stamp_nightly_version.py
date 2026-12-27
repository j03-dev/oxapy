#!/usr/bin/env python3
"""Stamp a nightly prerelease version into Cargo.toml and Cargo.lock.

Usage: python scripts/stamp_nightly_version.py 0.11.9-dev202612280200
"""

import pathlib
import re
import sys


def main() -> None:
    if len(sys.argv) != 2:
        raise SystemExit("usage: stamp_nightly_version.py <version>")

    version = sys.argv[1]

    cargo_toml = pathlib.Path("Cargo.toml")
    text = cargo_toml.read_text()
    text, replacements = re.subn(
        r'(?m)^version = "[^"]+"', f'version = "{version}"', text, count=1
    )
    if replacements != 1:
        raise SystemExit("failed to update version in Cargo.toml")
    cargo_toml.write_text(text)

    cargo_lock = pathlib.Path("Cargo.lock")
    lock_text = cargo_lock.read_text()
    lock_text, replacements = re.subn(
        r'(\[\[package\]\]\nname = "oxapy"\nversion = ")[^"]+(")',
        rf"\g<1>{version}\g<2>",
        lock_text,
        count=1,
    )
    if replacements != 1:
        raise SystemExit("failed to update oxapy version in Cargo.lock")
    cargo_lock.write_text(lock_text)

    print(f"Stamped nightly version {version}")


if __name__ == "__main__":
    main()
