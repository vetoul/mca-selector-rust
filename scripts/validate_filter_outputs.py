"""Verify complementary outputs of the documented Isles filter example."""
from pathlib import Path
import sys
import zlib
import struct


def chunks(world):
    for path in (world / "region").glob("r.*.*.mca"):
        _, rx, rz, _ = path.name.split(".")
        data = path.read_bytes()
        for slot in range(1024):
            location, = struct.unpack_from(">I", data, 4 * slot)
            if not location:
                continue
            start = (location >> 8) * 4096
            size, = struct.unpack_from(">I", data, start)
            assert start >= 8192 and 1 < size <= (location & 255) * 4096 - 4
            body = data[start + 4:start + 4 + size]
            assert len(body) == size and body[0] == 2
            stamp = data[4096 + 4 * slot:4100 + 4 * slot]
            yield (int(rx) * 32 + slot % 32, int(rz) * 32 + slot // 32), (stamp, body)


def verify(source, exported, trimmed):
    original = dict(chunks(source))
    a = dict(chunks(exported))
    b = dict(chunks(trimmed))
    assert len(original) == 16384
    assert a and b and a.keys().isdisjoint(b)
    assert a | b == original, "lost, modified, or unexpected region record"
    for position, (_, body) in original.items():
        # Read the fixture's named TAG_Long independently of either app.
        tag = b"\x04\x00\x0dInhabitedTime"
        data = zlib.decompress(body[1:])
        assert data.count(tag) == 1
        ticks, = struct.unpack_from(">q", data, data.index(tag) + len(tag))
        assert (position in a) == (ticks < 1200), position
    assert (source / "level.dat").read_bytes() == (trimmed / "level.dat").read_bytes()
    print(f"{len(a)} exported, {len(b)} kept. All {len(original)} records and timestamps identical.")


if __name__ == "__main__":
    verify(*map(Path, sys.argv[1:]))
