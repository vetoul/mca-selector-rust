"""Check every signed-byte section span using a generated region, never a saved world."""

import argparse
import hashlib
import io
import os
import struct
from pathlib import Path
from tempfile import TemporaryDirectory

import nbtlib as n
import numpy as np

from validate_anvil import REGION, parse, records
from validate_scripts import canonical, run
from validate_versions import fixture


def bounds(slot):
    # Four sweeps of 1..256 layers. Anchor two at each end of the Y range,
    # with and without biome data, so sometimes only the row count gives the span.
    layers = slot % 256 + 1
    low = -128 if slot < 512 else 128 - layers
    return low, low + layers - 1, layers


def section(y):
    stone = n.Compound({"Name": n.String("minecraft:stone")})
    return n.Compound({
        "Y": n.Byte(y),
        "Palette": n.List[n.Compound]([stone]),
        "BlockStates": n.LongArray(np.zeros(256, np.int64)),
    })


def sample(slot):
    low, high, layers = bounds(slot)
    rows = n.List[n.List[n.Short]]([n.List[n.Short]() for _ in range(layers)])
    rows[0].append(n.Short(173))
    sections = [section(high)]
    if low != high:
        sections.append(section(low))
    level = n.Compound({
        "xPos": n.Int(slot % 32),
        "zPos": n.Int(slot // 32),
        "Status": n.String("full"),
        "PostProcessing": rows,
        "Sections": n.List[n.Compound](sections),
        "InhabitedTime": n.Long(20 * slot + 1),
        "Marker": n.String("Île 休"),
    })
    if (slot // 256) % 2 == 0:
        level["Biomes"] = n.IntArray(np.arange(layers * 64, dtype=np.int32) % 32)
    return n.File({"Level": level, "DataVersion": n.Int(2730)})


def region():
    data = bytearray(8192)
    for slot in range(1024):
        buf = io.BytesIO()
        sample(slot).write(buf)
        payload = fixture(buf.getvalue(), slot % 32, slot // 32)[8192:]
        sectors, remainder = divmod(len(payload), 4096)
        assert not remainder and 0 < sectors < 256
        struct.pack_into(">I", data, slot * 4, (len(data) // 4096 << 8) | sectors)
        struct.pack_into(">I", data, 4096 + slot * 4, 1600000000 + slot)
        data.extend(payload)
    return bytes(data)


def check_maps(chunk, slot, height):
    maps = chunk["Level"].pop("Heightmaps")
    assert set(maps) == {
        "WORLD_SURFACE", "OCEAN_FLOOR", "MOTION_BLOCKING", "MOTION_BLOCKING_NO_LEAVES"
    }, slot
    bits = (bounds(slot)[2] * 16).bit_length()
    per_word = 64 // bits
    expected = np.zeros((256 + per_word - 1) // per_word, np.uint64)
    for i in range(256):
        expected[i // per_word] |= np.uint64(height << ((i % per_word) * bits))
    for key, values in maps.items():
        assert isinstance(values, n.LongArray), (slot, key)
        assert np.array_equal(values.astype(np.uint64), expected), (slot, key, height)


def verify(originals, output, selected=None):
    saved = list(records(output / REGION))
    for original, row in zip(originals, saved, strict=True):
        slot = original[0]
        if selected is not None and slot not in selected:
            assert row == original, slot
            continue
        assert original[:2] == row[:2], slot
        expected, actual = parse(original[2]), parse(row[2])
        height = bounds(slot)[2] * 16
        if selected is not None:
            top = expected["Level"]["Sections"].pop(0)
            assert top["Y"] == 127
            # The bottom section survives, along with every typed empty row.
            height = 16
        check_maps(actual, slot, height)
        assert canonical(actual) == canonical(expected), slot
    return saved


def check(cli, root):
    os.environ.update(APPDATA=str(root), LOCALAPPDATA=str(root), HOME=str(root))
    source = root / "input"
    run(cli, "-m", "fixture", "--side", "1", "-o", source)
    before = region()
    (source / REGION).write_bytes(before)
    print("Input SHA-256", hashlib.sha256(before).hexdigest())
    originals = list(records(source / REGION))
    assert [row[0] for row in originals] == list(range(1024))

    def edit(src, output, fields, selection=None):
        args = ["-s", selection] if selection else []
        run(cli, "-m", "change", "-w", src, "-o", output, "--fields", fields,
            "--process-threads", "4", *args)

    def select(name, slots):
        path = root / name
        rows = (f"0;0;{s % 32};{s // 32}\n" for s in sorted(slots))
        path.write_text("".join(rows), encoding="ascii")
        return path

    fixed = root / "fixed"
    edit(source, fixed, "FixHeightmaps=true")
    verify(originals, fixed)
    print("Verified 1024 full repairs, 4096 maps, 1048576 heights, timestamps and all unrelated tags")

    trimmed = root / "trimmed"
    selected = {s for s in range(1024) if bounds(s)[1] == 127 and bounds(s)[2] > 1}
    assert len(selected) == 512
    selection = select("top.csv", selected)
    edit(source, trimmed, "DeleteSections=127", selection)
    saved = verify(originals, trimmed, selected)
    again = root / "again"
    edit(trimmed, again, "FixHeightmaps=true", selection)
    assert saved == list(records(again / REGION))
    print("Verified 512 upper-bound cuts, 512 untouched records and 1024 byte-identical records on a second pass")

    rejected = root / "rejected"
    try:
        edit(source, rejected, "DeleteSections=127", select("one.csv", [512, 768]))
    except RuntimeError as error:
        assert "remove the last surface" in str(error), error
    else:
        raise AssertionError("Lost the only section of a shifted grid")
    assert not rejected.exists() and before == (source / REGION).read_bytes()
    print("Rejected lost origins without publishing output, exact input bytes preserved")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    if not __debug__:
        parser.error("Run with Python assertions enabled")
    cli = parser.parse_args().cli.resolve(strict=True)
    print("CLI SHA-256", hashlib.sha256(cli.read_bytes()).hexdigest())
    with TemporaryDirectory() as name:
        check(cli, Path(name))
