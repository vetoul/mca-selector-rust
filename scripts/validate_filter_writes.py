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
    # Both save roots exist, but neither contains player records. Negating a
    # location or spawn filter on the wrong directory must not match all slots.
    wrong_folder = [
        f'PlayerLocation !contains "{world};minecraft:overworld"',
        f'!(PlayerSpawn contains "{donor};0")',
    ]
    for mode in MODES:
        args = [exe, "-m", mode, "-w", world, "--process-threads", "2", "--write-threads", "1"]
        if mode == "change":
            args.extend(["--fields", "InhabitedTime=888888"])
        if mode == "import":
            args.extend(["--source-world", donor, "--x-offset", "8", "--overwrite"])
        out = root / mode
        entries = set(root.iterdir())
        for expr in invalid + wrong_folder:
            result = subprocess.run([*args, "-q", expr, "-o", out], cwd=root, capture_output=True, timeout=45)
            if expr in wrong_folder:
                assert result.returncode and b"No UUID-named player" in result.stderr, (expr, result)
            else:
                assert_rejected(result, expr)
            assert set(root.iterdir()) == entries, (mode, expr, "output or staging files left behind")
        assert all(fingerprint(folder) == data for folder, data in before.items())
        # Select the same slots by physical area and by the two rows of
        # timestamps in the fixture. A swap needs just two adjacent slots.
        rectangle = "Rectangle contains 5;2;" + ("6;2" if mode == "swap" else "8;3")
        if mode == "swap":
            header = "Timestamp >= 1700000069 AND Timestamp <= 1700000070"
        else:
            header = ("(Timestamp >= 1700000069 AND Timestamp <= 1700000072) OR "
                      "(Timestamp >= 1700000101 AND Timestamp <= 1700000104)")
        for label, area in [("rectangle", rectangle), ("timestamp", header)]:
            query = f"Status != empty AND ({area})"
            out = root / f"{mode}-{label}"
            result = subprocess.run([*args, "-q", query, "-o", out], cwd=root, capture_output=True, timeout=45)
            assert result.returncode == 0 and out.is_dir(), (mode, query, result)
            entries.add(out)
            assert set(root.iterdir()) == entries
            for layer, (original, source) in layers.items():
                verify_copy(mode, out, layer, original, source)
            assert all(fingerprint(folder) == data for folder, data in before.items())
        print(f"{mode} rejected {len(invalid) + len(wrong_folder)} invalid filters, "
              "verified area and timestamp edits on both layers and unchanged inputs", flush=True)


def check_entity_writes(exe, root):
    """Compare the actual edited slots with independent sets in a mixed-version region."""
    def mixed(x, z, sidecar):
        tag = chunk(x, z, sidecar)
        if sidecar:
            return tag
        # Live pigs in the terrain deliberately conflict with the separate list.
        tag["Entities"] = nbt.List[nbt.Compound]([nbt.Compound({"id": nbt.String("minecraft:pig")})])
        if x < 16:
            del tag["DataVersion"]
            tag = nbt.File({"DataVersion": nbt.Int(2567), "Level": nbt.Compound(tag)})
        elif x % 2 == 0:
            del tag["entities"]
        return tag

    world = root / "Entity input"
    make_world(world, mixed)
    original = {layer: read_layer(world, layer) for layer in LAYERS}
    before = fingerprint(world)
    all_slots = set(range(1024))
    listed = {i for i in all_slots if i % 32 >= 16 and i % 2 == 1}
    with_entities = {i for i in all_slots if i % 32 < 16 or (i % 32) % 3 != 0}
    tests = [
        ("export", "#ProtoEntities > 0 OR xPos >= 0", listed),
        ("delete", "!(#ProtoEntities > 0)", {i for i in listed if (i // 32) % 3 == 0}),
        ("change", "#Entities = 0", all_slots - with_entities),
    ]
    for mode, expr, selected in tests:
        out = root / f"{mode}-entities"
        args = [exe, "-m", mode, "-w", world, "-q", expr, "-o", out, "--process-threads", "2"]
        if mode == "change":
            args.extend(["--fields", "InhabitedTime=888888"])
        p = subprocess.run(args, cwd=root, capture_output=True, timeout=45)
        assert p.returncode == 0 and out.is_dir(), (mode, p)
        expected = {"export": selected, "delete": all_slots - selected, "change": all_slots}[mode]
        for layer, old in original.items():
            actual = read_layer(out, layer)
            assert actual.keys() == expected, (mode, layer, actual.keys() ^ expected)
            for i, (stamp, raw) in actual.items():
                if mode == "change" and layer == "region" and i in selected:
                    old_stamp, old_raw = old[i]
                    assert (stamp, raw[4]) == (old_stamp, old_raw[4])
                    wanted = parse(old_raw)
                    wanted["InhabitedTime"] = nbt.Long(888888)
                    assert canonical(parse(raw)) == canonical(wanted), (mode, layer, i)
                else:
                    assert (stamp, raw) == old[i], (mode, layer, i)
        assert fingerprint(world) == before
        print(f"{mode} verified {len(selected)} entity-filtered chunks and both layers", flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        exe = args.exe.resolve(strict=True)
        check(exe, Path(temp))
        check_entity_writes(exe, Path(temp))
