"""Compare sparse Anvil selections to generated coordinates and optionally Java 2.9."""
import argparse
import gzip
import io
import os
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory
import zlib

import nbtlib as nbt

from validate_filters import chunk, fingerprint
from validate_layer_filters import coordinates


def append(folder, data, slot, point, value):
    stream = io.BytesIO()
    value.write(stream)
    raw = stream.getvalue()
    codec = slot % 3 + 1
    if codec == 1:
        raw = gzip.compress(raw, mtime=0)
    elif codec == 2:
        raw = zlib.compress(raw)
    if slot % 113 == 0 and folder.name == "region":
        x, z = point
        (folder / f"c.{x}.{z}.mcc").write_bytes(raw)
        raw = b""
        codec |= 128
    record = bytes([codec]) + raw
    assert len(record) <= 4092
    struct.pack_into(">I", data, slot * 4, ((len(data) // 4096) << 8) | 1)
    data += (struct.pack(">I", len(record)) + record).ljust(4096, b"\0")


def generate(world):
    terrain, entities = world / "region", world / "entities"
    terrain.mkdir(parents=True)
    entities.mkdir()
    slots, ticks, axes = set(), {}, {}
    for rx in range(-2, 2):
        for rz in range(-1, 2):
            blocks, mobs = bytearray(8192), bytearray(8192)
            for slot in range(1024):
                u, v = slot % 32, slot // 32
                x, z = point = (32 * rx + u, 32 * rz + v)
                slots.add(point)
                # Preserve a populated square spanning four regions at the origin.
                if (13 * x + 29 * z) % 23 > 3 and max(abs(x), abs(z)) > 3:
                    continue
                ticks[point] = (177 * x + 91 * z) % 6031
                # Some records disagree with their slot on one or both axes.
                sx, sz = axes[point] = (x if slot % 11 else x - 96, z if slot % 17 else z + 95)
                value = chunk(u, v, False)
                value.update(xPos=nbt.Int(sx), zPos=nbt.Int(sz), InhabitedTime=nbt.Long(ticks[point]))
                append(terrain, blocks, slot, point, value)
                value = chunk(u, v, True)
                value["Position"] = nbt.IntArray(point)
                append(entities, mobs, slot, point, value)
            for layer, data in ((terrain, blocks), (entities, mobs)):
                (layer / f"r.{rx}.{rz}.mca").write_bytes(data)
    return slots, ticks, axes


def expand(points, radius):
    # The Java disc includes centers up to 0.3 chunks beyond the integer radius.
    span = range(-radius, radius + 1)
    offsets = [(a, b) for a in span for b in span if a * a + b * b <= (radius + 0.3)**2]
    return {(x + a, z + b) for x, z in points for a, b in offsets}


def check(command, world, occupied, query, expected, radius=0, *, rust, limit=None):
    root = world.parent
    output = root / "selection.csv"
    args = ["--selection", limit] if limit else []
    if radius:
        args.extend(["--radius", str(radius)])
    result = subprocess.run(
        [*command, "-m", "select", "-w", world, "-q", query, "--process-threads", "1",
         "--write-threads", "1", *args, "-o", output],
        env=dict(os.environ, LOCALAPPDATA=str(root), APPDATA=str(root)),
        capture_output=True, timeout=90,
    )
    assert result.returncode == 0 and output.exists(), (
        query, result.stdout[-300:], result.stderr[-300:])
    actual = coordinates(output)
    assert actual == expected, (command[0], query, len(actual), sorted(actual ^ expected)[:5])
    if rust:
        count = len(expected & occupied)
        message = (f"{count} chunks" if count == len(expected)
                   else f"{len(expected)} positions ({count} generated chunks)")
        assert result.stdout.decode().strip() == message, (query, result.stdout, message)
    output.unlink()


def compare(root, exe, jar):
    world = root / "sparse"
    slots, ticks, axes = generate(world)
    occupied = set(ticks)

    def snapshot():
        return {p: (digest, p.stat().st_mtime_ns) for p, digest in fingerprint(world).items()}

    original = snapshot()
    # Vacant terrain contributes zero ticks to a CSV query.
    low = slots - {p for p, t in ticks.items() if t >= 2026}
    full = {p for p in occupied if p[0] % 32 != 2}
    mobs = {p for p in occupied if p[0] % 32 % 3 == 2}
    area = {(x, z) for x, z in slots if (x + 29)**2 + (z - 8)**2 <= 30.3**2}
    rust = [exe]
    java = ["java", f"-Duser.home={root}", f"-DlogDir={root}", "-jar", jar]
    # A partial search seeds the cache before a full search. These two checks
    # use stored axes, which Java 2.9 may skip based on region filenames.
    scope = root / "scope.csv"
    scope.write_text("-2;-1\n-2;0\n", encoding="utf8")
    hits = {p for p, (sx, _) in axes.items() if sx >= -50}
    scoped = {p for p in hits if p[0] // 32 == -2 and p[1] // 32 in (-1, 0)}
    check(rust, world, occupied, "xPos >= -50", scoped, rust=True, limit=scope)
    hits = {p for p, (_, sz) in axes.items() if sz < 21}
    check(rust, world, occupied, "zPos < 21", expand(hits, 1), 1, rust=True)
    cases = [
        ("InhabitedTime < 2026", low, 0),
        ('InhabitedTime < 2026 AND Circle contains "-29;8;30"', low & area, 0),
        ("InhabitedTime < 2026 AND Status = full", low & full, 2),
        ("InhabitedTime < 2026 AND #Entities > 1", low & mobs, 4),
        ("InhabitedTime >= 2026 AND Status = full", full - low, 0),
    ]
    for query, seeds, radius in cases:
        expected = expand(seeds, radius)
        check(rust, world, occupied, query, expected, radius, rust=True)
        if jar:
            check(java, world, occupied, query, expected, radius, rust=False)
    assert snapshot() == original, "input files changed"
    print(f"{len(occupied)} chunks in {len(slots)} slots. All seven Rust selections and counts matched.")
    if jar:
        print(f"Java matched all {len(cases)} shared searches.")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path, nargs="?")
    args = parser.parse_args()
    with TemporaryDirectory() as temp:
        compare(Path(temp), args.exe.resolve(), args.jar.resolve() if args.jar else None)
