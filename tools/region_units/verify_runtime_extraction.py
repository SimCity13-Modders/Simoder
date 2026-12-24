r"""@summary Verify runtime Caspiar unit-template extraction against an installed SimCityData package.

Independently reads the shipped EP1 Caspiar EGB state resources from
`SimCityData/SimCityDataEP1.package` (or another `*.package` in the supplied directory), inflates
and parses their unit tables, and verifies the twelve template records that Simoder extracts at
runtime. The record selection mirrors `crates/simoder-mods/src/schema4/synthesis/game_data.rs`
without importing or emitting any EA bytes: only resource ids, slots, sizes and SHA-256 digests are
printed. No files are written.

Usage:
    python tools/region_units/verify_runtime_extraction.py [--package-dir DIR]

The default package directory is `SIMODER_SIMCITY_DATA_DIR` when set, else
`C:\Games\SimCity\SimCityData`.
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import mmap
import os
import struct
import sys
from pathlib import Path

EGB_STATE_TYPE = 0x08068AED
CASPIAR_GROUP = 0xC240A090
PREFERRED_PACKAGE = "SimCityDataEP1.package"
DEFAULT_PACKAGE_DIR = Path(r"C:\Games\SimCity\SimCityData")

# (instance, role, raw EGB bytes, SHA-256) of the three shipped Caspiar EGB states.
STATES = {
    0x7439CB9C: (
        "region",
        2_500_336,
        "78fb1df2b19cd2102d34579ea7409edbf928aee7c39de2cfb49e6ddd7e85daf1",
    ),
    0x031BDB87: (
        "city_87",
        2_384_524,
        "48f6f0f6d126b27cbe786994e90c3dc120369a074e84e9aed78a6698cde4c56b",
    ),
    0x031BDB89: (
        "city_89",
        2_385_292,
        "25276f5f2aed0dffe2571d8bba375d3e06c07e983347e0a1441333fed93b4650",
    ),
}

# (family id, variant, source instance, source slot, raw record bytes, SHA-256) — mirrors
# TEMPLATE_RECORDS in game_data.rs and the verified extraction pins.
RECORDS = [
    (0x0EAA3965, 0, 0x7439CB9C, 8, 550, "08e4db6a865ecbc66b0d25ee5b25f08194505dde2a0a4d31b061e63af17c1b5f"),
    (0xDA9FC2BA, 0, 0x7439CB9C, 154, 1070, "e2d908203d5da0cd43e70eb5635f8358834aaede7295253a9ef1d279807c00f9"),
    (0xCF251A6B, 0, 0x7439CB9C, 2, 374, "7aa48d5f553228f8eb018a51c071c0336b9e754663c8ff26948cae4dabad01b1"),
    (0xCF251A6B, 1, 0x7439CB9C, 3, 374, "dd3c0c27ad70086adf41aaf315aa3e7edde149439dbbc03cddef508ce787144b"),
    (0xD804F93F, 0, 0x7439CB9C, 4, 382, "166cfe93179c8155e46c5a5b45d9f94d0ac94288fe15698c90f7bdbefdfb332b"),
    (0xD804F93F, 1, 0x7439CB9C, 5, 382, "cd7bdba4170c093367ca4b7cd296a3c0821a50fea78f651eafc6168abfa95a7b"),
    (0xDD4FA6FA, 0, 0x7439CB9C, 6, 382, "590737bee90b52d98a25e427b84f6c2e865841007e2201af483f3aca436aa9b4"),
    (0xDD4FA6FA, 1, 0x7439CB9C, 7, 382, "f3e99770cb320a234ed102c559eed5abb029e30207cb7311606e4392edce5414"),
    (0x98222E3C, 0, 0x7439CB9C, 52, 4862, "331a8613d45796119fed12b27abbf4b26dd62fc80d6ef348b4f61ef5c8f7d22a"),
    (0x32324E80, 0, 0x031BDB87, 8, 198, "0345b382b0a053888da848c5f7ffb28913daefdd0eca02d17a4cde275fb0fab3"),
    (0x8C214A11, 0, 0x031BDB89, 36, 1090, "f9b5bfc9012cad90c81c2efd95ba18876d1b1cddc198912f1df7376c61523eb0"),
    (0x4109A3C8, 0, 0x031BDB87, 31, 7670, "2fb88abb9c5cde476990562461994bb9116a739970e78e59d0087cdf915e1316"),
]


def refpack_decompress(data: bytes, out_size: int) -> bytes:
    """Decode one Electronic Arts RefPack block to exactly out_size bytes."""
    b0, b1 = data[0], data[1]
    is_long = bool(b0 & 0x80)
    has_more = bool(b0 & 0x01)
    extra = (4 if is_long else 3) * (2 if has_more else 1)
    pos = 2 + extra
    out = bytearray(out_size)
    off = 0
    size = len(data)

    def take(count: int) -> bytes:
        nonlocal pos
        chunk = data[pos : pos + count]
        pos += count
        return chunk

    while pos < size:
        copy_size = 0
        copy_offset = 0
        stop = False
        prefix = data[pos]
        pos += 1
        if prefix >= 0xC0:
            if prefix >= 0xE0:
                if prefix >= 0xFC:
                    stop = True
                    plain = prefix & 0x03
                else:
                    plain = ((prefix & 0x1F) + 1) * 4
            else:
                extra_bytes = take(3)
                copy_size = ((prefix & 0x0C) << 6 | extra_bytes[2]) + 5
                copy_offset = ((((prefix & 0x10) << 4) | extra_bytes[0]) << 8 | extra_bytes[1]) + 1
                plain = prefix & 0x03
        elif prefix >= 0x80:
            extra_bytes = take(2)
            copy_size = (prefix & 0x3F) + 4
            copy_offset = ((extra_bytes[0] & 0x3F) << 8 | extra_bytes[1]) + 1
            plain = extra_bytes[0] >> 6
        else:
            extra_bytes = take(1)
            copy_size = ((prefix & 0x1C) >> 2) + 3
            copy_offset = (((prefix & 0x60) << 3) | extra_bytes[0]) + 1
            plain = prefix & 0x03
        if plain:
            out[off : off + plain] = take(plain)
            off += plain
        if copy_size:
            for index in range(copy_size):
                out[off + index] = out[off - copy_offset + index]
            off += copy_size
        if stop:
            break
    return bytes(out)


def package_index(data: mmap.mmap) -> list[tuple[int, int, int, int, int, int, int]]:
    """Parse the DBPF index into (type, group, instance, offset, stored, size, compression)."""
    count = struct.unpack_from("<I", data, 0x24)[0]
    index_offset = struct.unpack_from("<I", data, 0x40)[0]
    pos = index_offset
    values = struct.unpack_from("<i", data, pos)[0]
    pos += 4
    shared: dict[str, int] = {}
    for bit, name in ((1, "type"), (2, "group"), (4, "unknown")):
        if values & bit:
            shared[name] = struct.unpack_from("<I", data, pos)[0]
            pos += 4
    entries = []
    for _ in range(count):
        fields = {}
        for name in ("type", "group", "unknown"):
            if name in shared:
                fields[name] = shared[name]
            else:
                fields[name] = struct.unpack_from("<I", data, pos)[0]
                pos += 4
        instance = struct.unpack_from("<I", data, pos)[0]
        pos += 4
        offset = struct.unpack_from("<i", data, pos)[0] & 0xFFFFFFFF
        pos += 4
        stored = struct.unpack_from("<I", data, pos)[0] & 0x7FFFFFFF
        pos += 4
        size = struct.unpack_from("<I", data, pos)[0]
        pos += 4
        compression = struct.unpack_from("<h", data, pos)[0]
        pos += 2
        pos += 2  # flags
        entries.append((fields["type"], fields["group"], instance, offset, stored, size, compression))
    return entries


def read_resource(data: mmap.mmap, entry: tuple[int, int, int, int, int, int, int]) -> bytes:
    """Read and RefPack-decompress one package resource."""
    _, _, _, offset, stored, size, compression = entry
    raw = bytes(data[offset : offset + stored])
    return refpack_decompress(raw, size) if compression == -1 else raw


def parse_units(data: bytes) -> dict[int, tuple[int, bytes]]:
    """Parse EGB header, maps and unit table; return slot -> (unit id, raw record bytes)."""
    pos = 0

    def take(count: int) -> bytes:
        nonlocal pos
        if pos + count > len(data):
            raise ValueError(f"truncated EGB state at byte {pos}: need {count} bytes")
        chunk = data[pos : pos + count]
        pos += count
        return chunk

    def u32() -> int:
        return struct.unpack(">I", take(4))[0]

    version = u32()
    if version not in (17, 18, 20):
        raise ValueError(f"unsupported EGB state version {version}")
    take(8)  # game id, scripts version
    take(8 * u32())  # addon pairs
    take(4)  # environment
    take(8 * u32())  # skill pairs
    take(8)  # ticks, next_uid
    if version <= 18:
        take(4)  # extra skill state
    map_count = u32()
    map_version = u32()
    for _ in range(map_count):
        take(4)  # map id
        count = u32()
        take(count * 4)  # map values
        take(8 if map_version == 4 else 4)  # map sum
    count = u32()
    take(8)  # max_slots, unit-table version
    units: dict[int, tuple[int, bytes]] = {}
    for _ in range(count):
        start = pos
        slot = u32()
        unit_id = u32()
        take(12)  # uid, graphics group, graphics state
        take(8)  # map x, map y
        flags = struct.unpack_from(">H", data, pos)[0]
        take(2)
        if flags & 1:
            take(4)
        if flags & 2:
            take(36)
        if flags & 4:
            take(12)
        take(16)  # control16
        take(8 * u32())  # (key, value) bins
        take(4 * u32())  # connection slots
        units[slot] = (unit_id, data[start:pos])
    return units


def candidate_packages(directory: Path) -> list[Path]:
    """Return the preferred EP1 package first, then the remaining top-level packages sorted."""
    packages = []
    preferred = directory / PREFERRED_PACKAGE
    if preferred.is_file():
        packages.append(preferred)
    try:
        others = sorted(
            path
            for path in directory.iterdir()
            if path.is_file() and path.suffix.lower() == ".package" and path != preferred
        )
    except OSError as error:
        raise ValueError(f"cannot list package directory {directory}: {error}") from error
    return packages + others


def verify(package_dir: Path) -> int:
    """Verify all required TGIs, states and template records; return a process exit code."""
    if not package_dir.is_dir():
        print(f"ERROR: package directory {package_dir} does not exist", file=sys.stderr)
        return 1
    packages = candidate_packages(package_dir)
    if not packages:
        print(
            f"ERROR: no *.package files in {package_dir}; expected {PREFERRED_PACKAGE}",
            file=sys.stderr,
        )
        return 1

    found: dict[int, bytes] = {}
    used_packages: set[Path] = set()
    for path in packages:
        try:
            with path.open("rb") as handle, mmap.mmap(handle.fileno(), 0, access=mmap.ACCESS_READ) as data:
                if bytes(data[:4]) != b"DBPF":
                    continue
                for entry in package_index(data):
                    type_id, group, instance = entry[0], entry[1], entry[2]
                    if (
                        type_id == EGB_STATE_TYPE
                        and group == CASPIAR_GROUP
                        and instance in STATES
                        and instance not in found
                    ):
                        found[instance] = read_resource(data, entry)
                        used_packages.add(path)
        except (OSError, ValueError, struct.error) as error:
            print(f"WARNING: skipping unreadable package {path}: {error}", file=sys.stderr)
            continue
        if len(found) == len(STATES):
            break

    missing = [instance for instance in STATES if instance not in found]
    if missing:
        formatted = ", ".join(
            f"{EGB_STATE_TYPE:08X}:{CASPIAR_GROUP:08X}:{instance:08X}" for instance in missing
        )
        print(f"ERROR: missing Caspiar EGB state resource(s): {formatted}", file=sys.stderr)
        return 1

    tables: dict[int, dict[int, tuple[int, bytes]]] = {}
    failures = 0
    for instance, (role, expected_size, expected_sha) in STATES.items():
        payload = found[instance]
        try:
            raw = gzip.decompress(payload)
        except OSError as error:
            print(f"ERROR: {role} state {instance:08X} is not gzip: {error}", file=sys.stderr)
            return 1
        digest = hashlib.sha256(raw).hexdigest()
        ok = len(raw) == expected_size and digest == expected_sha
        failures += 0 if ok else 1
        print(
            f"state {role:7s} {instance:08X}: raw={len(raw)} sha256={digest} "
            f"{'OK' if ok else 'MISMATCH'}"
        )
        try:
            tables[instance] = parse_units(raw)
        except ValueError as error:
            print(f"ERROR: {role} state {instance:08X}: {error}", file=sys.stderr)
            return 1

    print("\nrequired templates (runtime extraction contract):")
    print("  #  family     var  source       slot   raw   sha256")
    for index, (family, variant, instance, slot, expected_size, expected_sha) in enumerate(RECORDS, 1):
        table = tables[instance]
        entry = table.get(slot)
        if entry is None:
            print(
                f"ERROR: {STATES[instance][0]} state {instance:08X} has no slot {slot} "
                f"for template 0x{family:08X}/{variant}",
                file=sys.stderr,
            )
            failures += 1
            continue
        unit_id, raw = entry
        digest = hashlib.sha256(raw).hexdigest()
        ok = unit_id == family and len(raw) == expected_size and digest == expected_sha
        failures += 0 if ok else 1
        source = STATES[instance][0]
        print(
            f"  {index:2d} 0x{family:08X} {variant:3d}  {source:7s} {slot:5d} "
            f"{len(raw):5d}  {digest[:16]}... {'OK' if ok else 'MISMATCH'}"
        )

    print(f"\npackages: {', '.join(str(path) for path in sorted(used_packages))}")
    if failures:
        print(f"FAILED: {failures} pin mismatch(es)", file=sys.stderr)
        return 1
    print("OK: all 12 runtime template records match the verified Caspiar extraction pins")
    return 0


def main(argv: list[str] | None = None) -> int:
    """CLI entry point: verify runtime extraction from a local SimCityData package directory."""
    parser = argparse.ArgumentParser(
        description=(
            "Verify the Caspiar EGB unit-template records extracted at runtime from "
            "SimCityData without emitting EA bytes."
        )
    )
    default_dir = Path(os.environ.get("SIMODER_SIMCITY_DATA_DIR") or DEFAULT_PACKAGE_DIR)
    parser.add_argument(
        "--package-dir",
        type=Path,
        default=default_dir,
        help=f"SimCityData directory (default: {default_dir})",
    )
    args = parser.parse_args(argv)
    try:
        return verify(args.package_dir)
    except ValueError as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
