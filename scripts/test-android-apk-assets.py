"""Exercise the APK checks against independently assembled ZIPs."""

import contextlib
import hashlib
import io
import runpy
import struct
import tempfile
import warnings
from pathlib import Path
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parent
MANIFEST = ROOT / "../crates/heiko-phone/android/phone-assets.json"
VERIFY = runpy.run_path(str(ROOT / "check-android-apk-assets.py"))["verify"]


def archive(path, entries):
    # Duplicate entries are deliberately part of the refusal matrix.
    with warnings.catch_warnings():
        warnings.filterwarnings("ignore", message="Duplicate name:", category=UserWarning)
        with ZipFile(path, "w") as output:
            for key, content in entries:
                output.writestr(key, content)


def main():
    content = b"current client release"
    payload = {
        "assets/client/default.bundle": content,
        "assets/client/default.sha256": hashlib.sha256(content).hexdigest().encode() + b"\n",
        "assets/licenses/LICENSE": b"license",
        "assets/licenses/THIRD_PARTY_NOTICES.md": b"notices",
        "assets/licenses/OFL-InstrumentSans.txt": b"instrument",
        "assets/licenses/OFL-JetBrainsMono.txt": b"jetbrains",
    }
    header = bytearray(64)
    header[:6] = b"\x7fELF\x02\x01"
    struct.pack_into("<H", header, 18, 183)
    libraries = {
        "lib/arm64-v8a/libheiko_phone.so": bytes(header) + b"heiko",
        "lib/arm64-v8a/libc++_shared.so": bytes(header) + b"c++",
    }
    dependency = "lib/arm64-v8a/libcamera.so"
    original = payload | libraries | {dependency: bytes(header) + b"camera"}
    stale = b"earlier client release"
    swapped = hashlib.sha256(stale).hexdigest().encode() + b"\n"
    cases = []
    for key in payload | libraries:
        missing = [(name, data) for name, data in original.items() if name != key]
        cases.append((missing, f"{key} entry, found 0"))
        cases.append((list(original.items()) + [(key, original[key])], f"{key} entry, found 2"))
    cases.append((list(original.items()) + [(dependency, original[dependency])], f"{dependency} entry, found 2"))
    cases.extend(
        [
            (list(libraries.items()), "assets/client/default.bundle entry, found 0"),
            (
                list((original | {"assets/client/default.sha256": swapped}).items()),
                "client archive SHA-256 does not match its sidecar",
            ),
            (
                list((original | {"assets/client/default.bundle": content[:-1] + b"x"}).items()),
                "client archive SHA-256 does not match its sidecar",
            ),
            (
                list(
                    (
                        original
                        | {"assets/client/default.bundle": stale, "assets/client/default.sha256": swapped}
                    ).items()
                ),
                "APK asset client/default.bundle differs from its current build input",
            ),
            (
                list((original | {"lib/x86_64/other.so": b"x"}).items()),
                "unexpected native library",
            ),
        ]
    )
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        apk = root / "fixture.apk"
        for name, data in original.items():
            file = root / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
        with contextlib.redirect_stdout(io.StringIO()):
            for entries, reason in cases:
                archive(apk, entries)
                try:
                    VERIFY(apk, MANIFEST, root / "assets", root / "lib")
                except ValueError as error:
                    assert reason in str(error), (reason, str(error))
                else:
                    raise AssertionError(f"accepted invalid APK expecting {reason}")
                archive(apk, original.items())
                VERIFY(apk, MANIFEST, root / "assets", root / "lib")
    print(f"{len(cases)} invalid APKs refused and {len(cases)} recovered APKs verified")


if __name__ == "__main__":
    main()
