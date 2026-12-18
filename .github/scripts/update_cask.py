"""Update the Elgo cask from the verified macOS release asset."""

import re
import sys
from pathlib import Path


VERSION = r"[0-9]+\.[0-9]+\.[0-9]+"
SHA256 = r"[0-9a-f]{64}"
DOWNLOAD = "https://github.com/sanftwahre/electrogoose/releases/download/"
ASSET = "#{version}/elgo-#{version}-macos-arm64.dmg"


def update_cask(text, tag, digest):
    release = re.fullmatch(rf"(v?)({VERSION})", tag)
    if not release or not re.fullmatch(SHA256, digest):
        raise ValueError("Invalid release tag or DMG checksum")
    prefix, version = release.groups()

    def field(name, pattern):
        values = re.findall(rf'^  {name} "([^"]*)"$', text, re.MULTILINE)
        if len(values) != 1 or not re.fullmatch(pattern, values[0]):
            raise ValueError(f"Expected one valid {name} in the Elgo cask")
        return values[0]

    current = field("version", VERSION)
    checksum = field("sha256", SHA256)
    url = field("url", re.escape(DOWNLOAD) + "v?" + re.escape(ASSET))
    target = DOWNLOAD + prefix + ASSET
    old = tuple(map(int, current.split(".")))
    new = tuple(map(int, version.split(".")))
    if new < old:
        return text
    if new == old:
        if (current, checksum, url) != (version, digest, target):
            raise ValueError("This version already points to a different release or DMG")
        return text

    return (
        text.replace(f'  version "{current}"', f'  version "{version}"', 1)
        .replace(f'  sha256 "{checksum}"', f'  sha256 "{digest}"', 1)
        .replace(f'  url "{url}"', f'  url "{target}"', 1)
    )


if __name__ == "__main__":
    path = Path("Casks/elgo.rb")
    original = path.read_text()
    updated = update_cask(original, *sys.argv[1:])
    if updated != original:
        path.write_text(updated)
