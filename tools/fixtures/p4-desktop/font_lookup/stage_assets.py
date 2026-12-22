#!/usr/bin/env python3
"""Stage only the disposable font lookup fixture's pinned asset directory."""
import argparse
import hashlib
from pathlib import Path


STOCK = {
    "DejaVuSansMono.ttf": "b5babc084554ebdd142fe099d8b7c573ff161738bca913723d3e84f5c3df1c78",
    "DejaVuSans.ttf": "6038a160b491e121c1f12c7bccb4a9c8730296e3adc1086a059404ed84b7451c",
}
MAX_FONT_BYTES = 4 * 1024 * 1024


def exact_font(source, expected):
    with source.open("rb") as stream:
        data = stream.read(MAX_FONT_BYTES + 1)
    if len(data) > MAX_FONT_BYTES or hashlib.sha256(data).hexdigest() != expected:
        raise ValueError(f"unexpected stock fixture font: {source}")
    return data


def stage(fonts, overlay):
    mono, sans = (exact_font(fonts / name, sha256) for name, sha256 in STOCK.items())
    # No replacement or merging of an already staged profile.
    overlay.mkdir()
    prefix = overlay / "assets/p4-font-lookup"
    nested = prefix / "candidates/nested.ttf"
    nested.mkdir(parents=True)
    (prefix / "startup.toml").write_bytes(Path(__file__).with_name("startup.toml").read_bytes())
    (nested / "ignored.ttf").write_bytes(b"fixture data under an ignored subdirectory\n")
    for name, data in {
        "10-Mono.ttf": mono,
        "00-Sans.ttf": sans,
        "20-Mono-alias.TTF": mono,
        "99-broken.ttf": b"not a TrueType file\n",
        "readme.txt": b"synthetic directory capability test; no user files\n",
    }.items():
        (nested.parent / name).write_bytes(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--font-assets", type=Path, required=True)
    parser.add_argument("--overlay", type=Path, required=True)
    args = parser.parse_args()
    try:
        stage(args.font_assets, args.overlay)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
