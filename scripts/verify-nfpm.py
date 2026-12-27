#!/usr/bin/env python3
"""Checks the Linux packages: what they say about themselves, and that the program inside fits to it.

Usage: scripts/verify-nfpm.py <dist-dir> <version>
"""
from __future__ import annotations
import gzip
import io
import struct
import sys
import tarfile
from pathlib import Path

VENDOR = "SLV"
MAINTAINER = "Shibly Meeran <shibme@shib.me>"
HOMEPAGE = "https://slv.sh"
LICENSE = "MIT"
SECTION = "utils"
DESCRIPTION = (
    "SLV (Secure Local Vault) - Securely store, share, and access secrets alongside "
    "your codebase with modern encryption techniques."
)

# What each package manager calls a processor, and its number in a program (`e_machine`).
ARCHES = {
    "amd64": {"deb": "amd64", "apk": "x86_64", "rpm": "x86_64", "elf": 62},
    "arm64": {"deb": "arm64", "apk": "aarch64", "rpm": "aarch64", "elf": 183},
    "armv7": {"deb": "armhf", "apk": "armv7", "rpm": "armv7hl", "elf": 40},
}


def check_program(path: Path, program: bytes, mode: int, arch: dict) -> None:
    assert mode & 0o777 == 0o755, f"{path}: wrong mode {oct(mode)}"
    assert program[:4] == b"\x7fELF", f"{path}: usr/bin/slv is no program"
    machine = struct.unpack_from("<H", program, 18)[0]
    assert machine == arch["elf"], f"{path}: the program is for the processor {machine}"


def parse_ar(data: bytes) -> dict[str, bytes]:
    assert data.startswith(b"!<arch>\n"), "invalid ar magic"
    pos = 8
    out = {}
    while pos + 60 <= len(data):
        name = data[pos : pos + 16].decode().strip().rstrip("/")
        size = int(data[pos + 48 : pos + 58])
        body = data[pos + 60 : pos + 60 + size]
        out[name] = body
        pos += 60 + size + (size % 2)
    return out


def check_deb(path: Path, version: str, arch: dict) -> None:
    members = parse_ar(path.read_bytes())
    control_tar = members.get("control.tar.gz")
    data_tar = members.get("data.tar.gz")
    assert control_tar and data_tar, f"{path}: missing deb tar members"
    with tarfile.open(fileobj=io.BytesIO(control_tar), mode="r:gz") as tf:
        control = tf.extractfile("./control").read().decode()
    fields = {}
    for line in control.splitlines():
        if ": " in line:
            key, value = line.split(": ", 1)
            fields[key] = value
    expected = {
        "Package": "slv",
        "Version": f"{version}-1",
        "Section": SECTION,
        "Priority": "optional",
        "Architecture": arch["deb"],
        "Maintainer": MAINTAINER,
        "Homepage": HOMEPAGE,
    }
    for key, value in expected.items():
        assert fields.get(key) == value, f"{path}: {key}={fields.get(key)!r} != {value!r}"
    assert fields.get("Description", "").startswith(DESCRIPTION[:40]), f"{path}: bad description"
    with tarfile.open(fileobj=io.BytesIO(data_tar), mode="r:gz") as tf:
        member = tf.getmember("./usr/bin/slv")
        check_program(path, tf.extractfile(member).read(), member.mode, arch)


def parse_pkginfo(text: str) -> dict[str, str]:
    fields = {}
    for line in text.splitlines():
        if " = " in line:
            key, value = line.split(" = ", 1)
            fields[key.strip()] = value.strip()
    return fields


def check_apk(path: Path, version: str, arch: dict) -> None:
    with tarfile.open(path, "r:gz") as tf:
        pkginfo = parse_pkginfo(tf.extractfile(".PKGINFO").read().decode())
        expected = {
            "pkgname": "slv",
            "pkgver": f"{version}-r1",
            "arch": arch["apk"],
            "url": HOMEPAGE,
            "maintainer": MAINTAINER,
            "license": LICENSE,
            "pkgdesc": DESCRIPTION,
        }
        for key, value in expected.items():
            assert pkginfo.get(key) == value, f"{path}: {key}={pkginfo.get(key)!r} != {value!r}"
        member = tf.getmember("usr/bin/slv")
        check_program(path, tf.extractfile(member).read(), member.mode, arch)


def parse_rpm_header(data: bytes, pos: int) -> tuple[dict[int, tuple[int, int, int, bytes]], int]:
    assert data[pos : pos + 4] == b"\x8e\xad\xe8\x01", "invalid RPM header magic"
    count, store_size = struct.unpack(">II", data[pos + 8 : pos + 16])
    entries_pos = pos + 16
    entries = {}
    for idx in range(count):
        tag, typ, off, cnt = struct.unpack(
            ">IIII", data[entries_pos + idx * 16 : entries_pos + idx * 16 + 16]
        )
        entries[tag] = (typ, off, cnt, b"")
    store_start = entries_pos + count * 16
    store = data[store_start : store_start + store_size]
    for tag, (typ, off, cnt, _) in list(entries.items()):
        entries[tag] = (typ, off, cnt, store[off:])
    return entries, store_start + store_size


def rpm_string(entries: dict[int, tuple[int, int, int, bytes]], tag: int) -> str:
    typ, _off, _cnt, store = entries[tag]
    assert typ in (6, 8, 9), f"RPM tag {tag}: unexpected type {typ}"
    return store.split(b"\0", 1)[0].decode()


def check_rpm(path: Path, version: str, arch: dict) -> None:
    data = path.read_bytes()
    assert data[:4] == b"\xed\xab\xee\xdb", f"{path}: invalid RPM lead magic"
    _sig, end = parse_rpm_header(data, 96)
    end = (end + 7) & ~7
    entries, end = parse_rpm_header(data, end)
    expected = {
        1000: "slv",
        1001: version,
        1002: "1",
        1011: VENDOR,
        1014: LICENSE,
        1020: HOMEPAGE,
        1022: arch["rpm"],
    }
    for tag, value in expected.items():
        actual = rpm_string(entries, tag)
        assert actual == value, f"{path}: RPM tag {tag}={actual!r} != {value!r}"
    # Verify gzip-compressed CPIO payload contains /usr/bin/slv with mode 0755.
    payload = None
    for pad in range(8):
        if data[end + pad : end + pad + 2] == b"\x1f\x8b":
            payload = gzip.decompress(data[end + pad :])
            break
    assert payload is not None, f"{path}: gzip payload not found"
    pos = 0
    found = False
    while pos + 110 <= len(payload):
        header = payload[pos : pos + 110]
        assert header[:6] == b"070701", f"{path}: invalid CPIO header"
        fields = [int(header[6 + i * 8 : 6 + (i + 1) * 8], 16) for i in range(13)]
        mode = fields[1]
        filesize = fields[6]
        namesize = fields[11]
        name_start = pos + 110
        name = payload[name_start : name_start + namesize - 1].decode("utf-8", "replace")
        data_start = (name_start + namesize + 3) & ~3
        if name in ("usr/bin/slv", "./usr/bin/slv"):
            check_program(path, payload[data_start : data_start + filesize], mode, arch)
            found = True
        if name == "TRAILER!!!":
            break
        pos = (data_start + filesize + 3) & ~3
    assert found, f"{path}: /usr/bin/slv missing from RPM payload"


def main() -> int:
    if len(sys.argv) < 3:
        raise SystemExit("usage: verify-nfpm.py <dist-dir> <version>")
    dist = Path(sys.argv[1])
    version = sys.argv[2].removeprefix("v")
    checked = 0
    for arch_name, arch in ARCHES.items():
        for kind in ("apk", "deb", "rpm"):
            path = dist / f"slv_linux_{arch_name}.{kind}"
            if not path.exists():
                raise SystemExit(f"missing package: {path}")
            if kind == "deb":
                check_deb(path, version, arch)
            elif kind == "apk":
                check_apk(path, version, arch)
            else:
                check_rpm(path, version, arch)
            checked += 1
    print(f"nfpm package verification ok: {checked} packages")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
