"""Verify the immutable client assets and native inputs in a debug APK."""

import argparse
import hashlib
import json
import struct
import sys
from collections import Counter
from pathlib import Path
from zipfile import BadZipFile, ZipFile

ABI = "arm64-v8a"
LIBRARIES = ("libheiko_phone.so", "libc++_shared.so")
BUNDLE = "client/default.bundle"
DIGEST = "client/default.sha256"


def verify(apk, manifest, assets, jni):
    names = json.loads(manifest.read_text(encoding="utf-8"))
    with ZipFile(apk) as package:
        counts = Counter(package.namelist())
        expected = [f"assets/{name}" for name in names]
        expected += [f"lib/{ABI}/{name}" for name in LIBRARIES]
        for name in expected:
            if counts[name] != 1:
                raise ValueError(f"expected one {name} entry, found {counts[name]}")
        # CameraX and other Android dependencies also supply native libraries.
        native = [name for name in counts if name.startswith("lib/") and not name.endswith("/")]
        for name in native:
            if not name.startswith(f"lib/{ABI}/"):
                raise ValueError(f"unexpected native library architecture: {name}")
            if counts[name] != 1:
                raise ValueError(f"expected one {name} entry, found {counts[name]}")

        damaged = package.testzip()
        if damaged is not None:
            raise ValueError(f"invalid ZIP entry {damaged}")
        bundle = package.read(f"assets/{BUNDLE}")
        digest = package.read(f"assets/{DIGEST}")
        canonical_digest = hashlib.sha256(bundle).hexdigest().encode("ascii")
        if digest not in (canonical_digest, canonical_digest + b"\n"):
            raise ValueError("client archive SHA-256 does not match its sidecar")

        for name in names:
            actual = package.read(f"assets/{name}")
            if not actual:
                raise ValueError(f"empty APK asset {name}")
            if actual != (assets / name).read_bytes():
                raise ValueError(f"APK asset {name} differs from its current build input")

        for path in native:
            library = package.read(path)
            if (
                len(library) < 20
                or library[:6] != b"\x7fELF\x02\x01"
                or struct.unpack_from("<H", library, 18)[0] != 183
            ):
                raise ValueError(f"{path} is not an ARM64 ELF library")
            name = Path(path).name
            if name in LIBRARIES:
                if library != (jni / ABI / name).read_bytes():
                    raise ValueError(f"{name} differs from its build input")
                print(f"{name} {len(library)} bytes")
        print(f"client archive {len(bundle)} bytes, SHA-256 {canonical_digest.decode()}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("apk", "manifest", "assets", "jni"):
        parser.add_argument(name, type=Path)
    options = parser.parse_args()
    try:
        verify(options.apk, options.manifest, options.assets, options.jni)
    except (BadZipFile, OSError, ValueError) as error:
        print(f"Android APK validation failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
