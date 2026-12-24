"""Check filtered writes on generated worlds. No path to a user world is accepted."""
import argparse
from pathlib import Path
import subprocess
import tempfile

import nbtlib as nbt

from validate_anvil import REGION, parse, records
from validate_filters import assert_rejected, chunk, fingerprint, invalid_exclusions, make_world
from validate_scripts import canonical

LAYERS = ("region", "entities")
MODES = ("export", "delete", "change", "compact", "swap", "import")


def donor_chunk(x, z, sidecar):
    record = chunk(x, z, sidecar)
    record["Donor"] = nbt.Int(x + 32 * z)
    if not sidecar and x == 6:
        record["Status"] = nbt.String("empty")
    return record


def read_layer(world, layer):
    path = world / layer / REGION.name
    assert list((world / layer).glob("*.mca")) == [path]
    assert not any((world / layer).glob("*.mcc"))
    return {slot: (stamp, raw) for slot, stamp, raw in records(path, (1, 2))}


def verify_copy(mode, folder, layer, original, source):
    # The two adjacent swap records have different compression methods.
    swap_pair = (5 + 32 * 2, 6 + 32 * 2)
    slots = set(swap_pair) if mode == "swap" else {x + z * 32 for x in range(5, 9) for z in (2, 3)}
    # The donor has two more empty chunks in the query area. The query
    # must run on the donor before moving the chunks.
    imports = {i + 8: i for i in slots if i % 32 != 6} if mode == "import" else {}
    expected = {"export": slots, "delete": original.keys() - slots}.get(mode, original.keys())
    actual = read_layer(folder, layer)
    assert actual.keys() == expected, (mode, layer, actual.keys() ^ expected)
    if mode == "compact":
        assert (folder / layer / REGION.name).stat().st_size == 1026 * 4096
    for i, (stamp, raw) in actual.items():
        if i in imports:
            old_stamp, old_raw = source[imports[i]]
        elif mode == "swap" and i in slots:
            old_stamp, old_raw = original[swap_pair[1] if i == swap_pair[0] else swap_pair[0]]
        elif mode == "change" and i in slots and layer == "region":
            old_stamp, old_raw = original[i]
        else:
            assert (stamp, raw) == original[i], (mode, layer, i)
            continue
        assert stamp == old_stamp and raw[4] == old_raw[4], (mode, layer, i)
        wanted, got = parse(old_raw), parse(raw)
        if mode == "change":
            wanted["InhabitedTime"] = nbt.Long(888888)
        elif layer == "region":
            wanted["xPos"] = nbt.Int(i % 32)
        else:
            wanted["Position"] = nbt.IntArray([i % 32, i // 32])
        assert canonical(got) == canonical(wanted), (mode, layer, i, got, wanted)


def check(exe, root):
    world, donor = root / "Target world", root / "Source world"
    make_world(world)
    make_world(donor, donor_chunk)
    for layer in LAYERS:
        # A complete but overallocated region distinguishes compaction from copying.
        with (world / layer / REGION.name).open("ab") as file:
            file.write(bytes(4096))
    before = {folder: fingerprint(folder) for folder in (world, donor)}
    layers = {layer: (read_layer(world, layer), read_layer(donor, layer)) for layer in LAYERS}
    assert all(len(data) == 1024 for pair in layers.values() for data in pair)
    invalid = invalid_exclusions()
    for mode in MODES:
        args = [exe, "-m", mode, "-w", world, "--process-threads", "2", "--write-threads", "1"]
        if mode == "change":
            args.extend(["--fields", "InhabitedTime=888888"])
        if mode == "import":
            args.extend(["--source-world", donor, "--x-offset", "8", "--overwrite"])
        out = root / mode
        entries = set(root.iterdir())
        for expr in invalid:
            result = subprocess.run([*args, "-q", expr, "-o", out], cwd=root, capture_output=True, timeout=45)
            assert_rejected(result, expr)
            assert set(root.iterdir()) == entries, (mode, expr, "output or staging files left behind")
        assert all(fingerprint(folder) == data for folder, data in before.items())
        query = "Status != empty AND Rectangle contains 5;2;" + ("6;2" if mode == "swap" else "8;3")
        result = subprocess.run([*args, "-q", query, "-o", out], cwd=root, capture_output=True, timeout=45)
        assert result.returncode == 0 and out.is_dir(), (mode, result)
        assert set(root.iterdir()) == entries | {out}
        for layer, (original, source) in layers.items():
            verify_copy(mode, out, layer, original, source)
        assert all(fingerprint(folder) == data for folder, data in before.items())
        print(f"{mode} rejected {len(invalid)} invalid filters, verified both layers and unchanged inputs", flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        check(args.exe.resolve(strict=True), Path(temp))
