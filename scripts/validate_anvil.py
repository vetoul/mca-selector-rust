"""Check a copy of the pinned FastAnvil 1.19.4 region using an independent reader.

Requires Python 3.10+, nbtlib 2.0.4 and NumPy. The fixture belongs to the
MIT-licensed owengage/fastnbt project. It is not distributed with the app.
https://github.com/owengage/fastnbt/blob/60c7ee0de70c7ce6bfffc553fe372f834c3b32e9/fastanvil/resources/1.19.4.mca
"""

import argparse
import hashlib
import io
import json
from pathlib import Path
import subprocess
import tempfile
import zlib

import nbtlib
import numpy as np

SHA256 = "62fb4e7738ab53af93d99f54d4544474aa086ccc01601af4cff002bae1dccd90"
REGION = Path("region/r.0.0.mca")


def records(path, codec=2):
    """Require a specific codec, or a tuple for fixtures with mixed compression."""
    allowed = codec if isinstance(codec, tuple) else (codec,)
    data = path.read_bytes()
    for i in range(1024):
        offset = int.from_bytes(data[4 * i:4 * i + 3], "big") * 4096
        if not offset:
            continue
        end = offset + 4 + int.from_bytes(data[offset:offset + 4], "big")
        raw = data[offset:end]
        assert len(raw) == end - offset and raw[4] in allowed
        timestamp = data[4096 + i * 4:4100 + i * 4]
        yield i, timestamp, raw


def parse(raw):
    assert raw[4] in (1, 2)
    bits = 31 if raw[4] == 1 else 15
    return nbtlib.File.parse(io.BytesIO(zlib.decompress(raw[5:], wbits=bits)))


def states(section):
    entry = section["block_states"]
    # Compare the state including properties. The lookup uses NumPy rather
    # than the Rust reader or the application's remapping code.
    palette = np.array([json.dumps(block.unpack(), sort_keys=True) for block in entry["palette"]], object)
    if len(palette) == 1:
        return np.repeat(palette, 4096)
    bits = max(4, (len(palette) - 1).bit_length())
    per = 64 // bits
    words = np.asarray(entry["data"], dtype=np.uint64)
    assert len(words) == (4096 + per - 1) // per
    shifts = np.arange(per, dtype=np.uint64) * bits
    indices = ((words[:, None] >> shifts) & (2**bits - 1)).flatten()[:4096]
    return palette[indices]


def verify(base, heights, gold):
    total = selected = changed = 0
    stone = json.dumps({"Name": "minecraft:stone"})
    replacement = json.dumps({"Name": "minecraft:gold_block"})
    for src, repaired, edited in zip(records(base), records(heights), records(gold), strict=True):
        # The fixture already has correct heightmaps. A no-op repair must
        # preserve every compressed record, including generation-stage chunks.
        assert src == repaired, f"changed heightmap at slot {src[0]}"
        assert src[:2] == edited[:2]
        before = parse(src[2])
        total += 1
        if before["Status"] not in ("full", "minecraft:full"):
            assert src == edited
            continue
        selected += 1
        after = parse(edited[2])
        for old, new in zip(before["sections"], after["sections"], strict=True):
            assert old["Y"] == new["Y"]
            assert ("block_states" in old) == ("block_states" in new)
            if "block_states" in old:
                original = states(old)
                expected = np.where(original == stone, replacement, original)
                changed += int(np.count_nonzero(original == stone))
                assert np.array_equal(expected, states(new)), (src[0], old["Y"])
    assert (total, selected, changed) == (676, 225, 1546603)
    print(f"Verified {total} unchanged records after repair, {selected} selected chunks, {changed:,} replacements")


def verify_block_sum(exe, src, work):
    # Same sparse mask as OverlayOracle.java. Decode every selected section
    # independently, including palettes that do not have a data array.
    wanted = {"minecraft:stone", "minecraft:deepslate", "minecraft:sand"}
    rows, uniform = [], []
    total = 0
    for index, _, raw in records(src / REGION):
        if index % 7:
            continue
        rows.append(f"0;0;{index % 32};{index // 32}")
        for section in parse(raw)["sections"]:
            if "block_states" not in section:
                continue
            names, counts = np.unique(states(section), return_counts=True)
            hits = sum(int(n) for state, n in zip(names, counts, strict=True)
                       if json.loads(state)["Name"] in wanted)
            if hits and "data" not in section["block_states"]:
                uniform.append((index, int(section["Y"]), hits))
            total += hits
    assert uniform == [(518, -1, 4096)]
    assert (len(rows), total) == (96, 847495)
    csv = work / "sample.csv"
    csv.write_text("\n".join(rows), encoding="utf-8")
    output = subprocess.check_output([exe.resolve(), "-m", "sum", "-w", src, "-s", csv,
                                      "--overlay-type", "#Blocks", "--overlay-data",
                                      "stone,deepslate,sand"], text=True)
    assert int(output) == total
    print(f"Verified {total:,} blocks across {len(rows)} chunks, including the uniform section")


def verify_partial_import(exe, src, work):
    # Move only negative Y sections to a new region in a new world copy.
    # Check references independently of the implementation's structure index.
    output = work / "underground"
    subprocess.run([exe.resolve(), "-m", "import", "-w", src, "--source-world", src,
                    "--x-offset", "-32", "--z-offset", "32", "--sections=-4:-1",
                    "--y-offset", "1", "-o", output], check=True)
    assert (output / REGION).read_bytes() == (src / REGION).read_bytes()
    layer = output / "region/r.-1.1.mca"
    delta = [-512, 16, 512] * 2
    anchors = {(21, 7), (15, 19)}
    pieces = entrances = references = chunks = 0
    for old, new in zip(records(src / REGION), records(layer), strict=True):
        assert old[:2] == new[:2]
        chunks += 1
        source, moved = parse(old[2]), parse(new[2])
        x, z = old[0] % 32, old[0] // 32
        assert moved["xPos"] == x - 32 and moved["zPos"] == z + 32
        expected = [s for s in source.get("sections", []) if -4 <= s["Y"] < 0]
        for a, b in zip(expected, moved.get("sections", []), strict=True):
            assert int(a["Y"]) + 1 == b["Y"]
            if "block_states" in a:
                assert np.array_equal(states(a), states(b)), (x, z, a["Y"])
        before = source.get("structures", {})
        after = moved.get("structures", {})
        name = "minecraft:mineshaft"
        points = after.get("starts", {})
        if (x, z) in anchors:
            assert list(points) == [name]
            start = points[name]
            assert (start["ChunkX"], start["ChunkZ"]) == (x - 32, z + 32)
            previous = before["starts"][name]["Children"]
            for a, b in zip(previous, start["Children"], strict=True):
                assert np.array_equal(np.asarray(a["BB"]) + delta, b["BB"])
                pieces += 1
                for u, v in zip(a.get("Entrances", []), b.get("Entrances", []), strict=True):
                    assert np.array_equal(np.asarray(u) + delta, v)
                    entrances += 1
        else:
            assert not points
        incoming = set(map(int, before.get("References", {}).get(name, [])))
        wanted = {((z0 + 32) << 32) | ((x0 - 32) & 0xffffffff)
                  for x0, z0 in anchors if ((z0 << 32) | x0) in incoming}
        found = {(k, int(n)) for k, arr in after.get("References", {}).items() for n in arr}
        assert found == {(name, coord) for coord in wanted}
        references += len(found)
    assert (chunks, pieces, entrances, references) == (676, 288, 6, 44)
    print(f"Verified {chunks} partial imports, {pieces} pieces, {entrances} entrances and {references} references")


def verify_connected(exe, src, work):
    # An independent set-based fixed point. Only accept links to a real
    # start in this copy, with exactly the same structure key.
    starts, references, boxes, occupied = {}, [], [], set()
    for slot, _, raw in records(src / REGION):
        occupied.add(slot)
        data = parse(raw).get("structures", {})
        pos = ((slot // 32) << 32) | (slot % 32)
        for name, meta in data.get("starts", {}).items():
            if meta.get("id") and meta["id"] != "INVALID":
                starts[(name, pos)] = slot
                for piece in meta.get("Children", []) or [meta]:
                    boxes.append((slot, list(map(int, piece["BB"]))))
        for name, ids in data.get("References", {}).items():
            references.extend((slot, (name, int(i))) for i in ids)
    links = [{src_slot, starts[key]} for src_slot, key in references if key in starts]
    assert links
    original = (src / REGION).read_bytes()
    # All recorded footprints in this vanilla fixture fit inside eight chunks.
    # Both search scopes must therefore produce the very same link graph.
    for scope, extra in (("nearby", []), ("dimension", ["--include-distant-links"])):
        edits = work / scope
        edits.mkdir()
        print(f"Checking {scope} structure links")
        for mode in ("swap", "import"):
            verify_transfers(exe, src, edits, starts, references, mode, extra)
        verify_deletions(exe, src, edits, starts, references, extra)
        assert (src / REGION).read_bytes() == original

    def row(slot):
        return f"0;0;{slot % 32};{slot // 32}"

    # Check the inclusive block extents against every occupied column
    # independently of the region and row masks used by Rust.
    pieces = [{start, slot} for start, (x0, _, z0, x1, _, z1) in boxes for slot in occupied
              if x0 <= (slot % 32) * 16 + 15 and x1 >= (slot % 32) * 16
              and z0 <= (slot // 32) * 16 + 15 and z1 >= (slot // 32) * 16]
    linked = set(starts.values()).union(*links)
    covered = linked.union(*pieces)
    assert (len(boxes), len(linked), len(covered)) == (465, 61, 185)
    exercise_expansion(exe, src, work, row, starts, links, "--include-structures")
    exercise_expansion(exe, src, work, row, starts, links + pieces, "--include-structure-pieces")
    exercise_exclusion(exe, src, work, row, occupied, links + pieces)
    # Expansion is strictly a selection preview. An edit must refuse the option.
    dest = work / "refused"
    reject = subprocess.run([exe.resolve(), "-m", "change", "-w", src, "--include-structure-pieces",
                             "--fields", "InhabitedTime=7", "-o", dest], capture_output=True)
    assert reject.returncode and b"require select mode" in reject.stderr and not dest.exists()


def verify_deletions(exe, src, work, starts, references, extra):
    """Check sparse, grouped and inverted deletions against the recorded links."""
    before = {i: (stamp, raw) for i, stamp, raw in records(src / REGION)}
    selected = sorted(set(starts.values()))
    removed = changed = intact = 0
    for n, slots in enumerate([selected[:1], selected[1::2], selected]):
        deleted = set(slots)
        inverted = n == 2
        listed = sorted(before.keys() - deleted) if inverted else slots
        csv = work / "delete.csv"
        csv.write_text(("inverted\n" if inverted else "") +
                       "".join(f"0;0;{i % 32};{i // 32}\n" for i in listed))
        out = work / f"pruned-{n}"
        subprocess.run([exe.resolve(), "-m", "delete", "--prune-structure-references", *extra,
                        "-w", src, "-s", csv, "-o", out], check=True, stdout=subprocess.DEVNULL)
        deleted_ids = {((i // 32) << 32) | (i % 32) for i in deleted}
        affected = {i for i, (_, ref) in references if ref in deleted_ids}
        after = {i: (stamp, raw) for i, stamp, raw in records(out / REGION)}
        assert after.keys() == before.keys() - deleted
        for i, (stamp, raw) in after.items():
            old_stamp, old_raw = before[i]
            assert stamp == old_stamp
            if i not in affected:
                assert raw == old_raw
                intact += 1
                continue
            old, new = parse(old_raw), parse(raw)
            original = old["structures"].pop("References")
            current = new["structures"].pop("References")
            assert original.keys() == current.keys()
            for name, ids in original.items():
                keep = [int(ref) for ref in ids if int(ref) not in deleted_ids]
                assert type(current[name]) is nbtlib.LongArray
                assert list(current[name]) == keep
                removed += len(ids) - len(keep)
            left, right = io.BytesIO(), io.BytesIO()
            old.write(left)
            new.write(right)
            assert left.getvalue() == right.getvalue()
            changed += 1
    assert removed and changed and intact
    print(f"Verified 3 deletions, {removed} removed links, {changed} neighbors, {intact} intact records")


def verify_transfers(exe, src, work, starts, references, mode, extra):
    """Compare every resulting link with the original footprint in X/Z space."""
    def point(i):
        return i % 32, i // 32

    def without_links(chunk):
        fields = chunk.get("structures", {})
        fields.pop("References", None)
        if not fields:
            chunk.pop("structures", None)
        stream = io.BytesIO()
        chunk.write(stream)
        return stream.getvalue()

    before = {point(i): (stamp, raw) for i, stamp, raw in records(src / REGION)}
    original = {(point(i), name, ref) for i, (name, ref) in references}
    assert len(original) == len(references)
    pairs = [(245, 623), (601, 537), (184, 354), (366, 645), (294, 396)]
    assert set(starts.values()) == {i for pair in pairs for i in pair} - {396}
    moved = patched = intact = 0
    if mode == "import":
        pairs += [(b, a) for a, b in pairs]
    for a, b in pairs:
        output = work / f"{mode}-{a}-{b}"
        csv = work / "pair.csv"
        origins = {point(b): point(a)}
        if mode == "swap":
            origins[point(a)] = point(b)
            options = ["-s", csv]
        else:
            options = ["--source-selection", csv, "--source-world", src, "--overwrite",
                       "--x-offset", str(point(b)[0] - point(a)[0]),
                       "--z-offset", str(point(b)[1] - point(a)[1])]
        csv.write_text("".join(f"0;0;{x};{z}\n" for x, z in origins.values()))
        subprocess.run([exe.resolve(), "-m", mode, "--move-structure-references", *extra,
                        "-w", src, *options, "-o", output], check=True, stdout=subprocess.DEVNULL)
        destinations = {start: target for target, start in origins.items()}
        expected = set()
        for here, name, ref in original:
            anchor = (ref & 0xffffffff, ref >> 32)
            slot = starts.get((name, ref))
            if anchor not in origins or (mode == "swap" and slot is None):
                expected.add((here, name, ref))
            if slot is None or point(slot) not in destinations:
                continue
            start = point(slot)
            dx, dz = here[0] - start[0], here[1] - start[1]
            assert max(abs(dx), abs(dz)) <= 8
            x, z = destinations[start]
            translated = x + dx, z + dz
            if translated in before:
                moved += 1
                expected.add((translated, name, (z << 32) | x))
        changed = {here for here, _, _ in original ^ expected}
        seen, actual = set(), []
        for i, stamp, raw in records(output / REGION):
            here = point(i)
            seen.add(here)
            old_stamp, old_raw = before[origins.get(here, here)]
            assert stamp == old_stamp
            if here not in changed and here not in origins:
                assert raw == old_raw, (a, b, here)
                intact += 1
                continue
            chunk = parse(raw)
            structures = chunk.get("structures", {})
            for key, ids in structures.get("References", {}).items():
                actual.extend((here, key, int(ref)) for ref in ids)
            if here in origins:
                assert (chunk["xPos"], chunk["zPos"]) == here
                old = parse(old_raw)
                assert structures.get("starts", {}).keys() == old.get("structures", {}).get("starts", {}).keys()
                for start in structures.get("starts", {}).values():
                    if start.get("id") != "INVALID":
                        assert (start["ChunkX"], start["ChunkZ"]) == here
            else:
                assert without_links(chunk) == without_links(parse(old_raw)), (a, b, here)
                patched += 1
        assert seen == before.keys()
        affected = changed | origins.keys()
        assert sorted(actual) == sorted(row for row in expected if row[0] in affected)
    assert moved and patched
    print(f"Verified {len(pairs)} linked {mode}s, {moved} translated links, {patched} neighbors, {intact} intact records")


def exercise_exclusion(exe, src, work, row, occupied, links):
    """Remove both ends of each split link to a fixed point."""
    option = "--exclude-partial-structures"
    selected = work / "partial.csv"
    vertices = sorted(set().union(*links))
    untouched = (src / REGION).read_bytes()
    patterns = [set(vertices), set(vertices[::2]), set(occupied)]
    patterns.extend(occupied - {i} for i in vertices[::7])
    counts = []
    for i, mask in enumerate(patterns):
        expected = mask.copy()
        while True:
            before = len(expected)
            for link in links:
                if not link <= expected:
                    expected.difference_update(link)
            if len(expected) == before:
                break
        counts.append(len(mask - expected))
        for inverse in (False, True):
            # CSVs can contain generated and vacant coordinates. An inverted
            # input here excludes only occupied chunks outside the chosen set.
            prefix = ["inverted"] if inverse else []
            entries = occupied - mask if inverse else mask
            selected.write_text("\n".join(prefix + [row(s) for s in entries]) + "\n")
            out = work / f"whole-{i}-{inverse}.csv"
            subprocess.run([exe.resolve(), "-m", "select", "-w", src, "-s", selected,
                            option, "-o", out], check=True, stdout=subprocess.DEVNULL)
            lines = out.read_text().splitlines()
            assert (lines[:1] == ["inverted"]) == inverse
            desired = occupied - expected if inverse else expected
            assert set(lines[len(prefix):]) == {row(s) for s in desired}, (i, inverse)
    assert max(counts) > 1 and counts[0] == counts[2] == 0
    for mode, extra in [("delete", []), ("select", ["--include-structures"]),
                        ("select", ["--include-structure-pieces"])]:
        dest = work / "refused-exclusion"
        reject = subprocess.run([exe.resolve(), "-m", mode, "-w", src, "-s", selected,
                                 option, *extra, "-o", dest], capture_output=True)
        assert reject.returncode and not dest.exists()
    assert (src / REGION).read_bytes() == untouched
    print(f"Verified {len(patterns)*2} exclusion masks, up to {max(counts)} chunks deselected")


def exercise_expansion(exe, src, work, row, starts, links, option):
    seeds = set(starts.values())
    if option == "--include-structure-pieces":
        seeds.update(set().union(*links))
    else:
        seeds.update(min(pair) for pair in links)
    largest = 0
    for seed in sorted(seeds):
        expected = {seed}
        while True:
            previous = len(expected)
            for pair in links:
                if expected.intersection(pair):
                    expected.update(pair)
            if len(expected) == previous:
                break
        largest = max(largest, len(expected))
        selection = work / "seed.csv"
        selection.write_text(row(seed) + "\n")
        result = work / f"expanded-{option}-{seed}.csv"
        subprocess.run([exe.resolve(), "-m", "select", "-w", src, "-s", selection,
                        option, "-o", result], check=True, stdout=subprocess.DEVNULL)
        assert set(result.read_text().splitlines()) == {row(slot) for slot in expected}, seed
    assert largest > 1
    print(f"Verified {len(seeds)} {option} expansions, largest component {largest} chunks")


def verify_structures(exe, src, work):
    # A structure may touch many chunks but has just one map marker.
    refs, starts = {}, {}
    for slot, _, raw in records(src / REGION):
        data = parse(raw).get("structures", {})
        row = f"0;0;{slot % 32};{slot // 32}"
        for name, ids in data.get("References", {}).items():
            if len(ids):
                refs.setdefault(name, set()).add(row)
        for name, meta in data.get("starts", {}).items():
            if meta.get("id") != "INVALID":
                starts.setdefault(name, set()).add(row)
    assert len(refs["minecraft:mineshaft"]) == 80
    assert sum(map(len, starts.values())) == 9
    for field, expected in (("Structures", refs), ("StructureStarts", starts)):
        for i, (name, rows) in enumerate(expected.items()):
            output = work / f"{field}-{i}.csv"
            subprocess.run([exe.resolve(), "-m", "select", "-w", src, "-q", f'{field} contains "{name}"',
                            "-o", output], check=True, stdout=subprocess.DEVNULL)
            assert set(output.read_text().splitlines()) == rows, (field, name)
    print(f"Verified {len(refs)} structure footprints and 9 start positions")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("fixture", type=Path)
    args = parser.parse_args()
    payload = args.fixture.read_bytes()
    if hashlib.sha256(payload).hexdigest() != SHA256:
        raise ValueError("Only the pinned test fixture is accepted")
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        src = work / "fixture"
        (src / REGION).parent.mkdir(parents=True)
        (src / REGION).write_bytes(payload)
        change = [args.exe.resolve(), "-m", "change", "-w", src]
        subprocess.run([*change, "--fields", "FixHeightmaps=1", "-o", work / "heights"], check=True)
        subprocess.run([*change, "-q", "Status = full", "--fields", "ReplaceBlocks=stone=gold_block",
                        "-o", work / "gold"], check=True)
        verify_structures(args.exe, src, work)
        verify_connected(args.exe, src, work)
        verify_block_sum(args.exe, src, work)
        verify_partial_import(args.exe, src, work)
        assert (src / REGION).read_bytes() == payload
        verify(src / REGION, work / "heights" / REGION, work / "gold" / REGION)


if __name__ == "__main__":
    main()
