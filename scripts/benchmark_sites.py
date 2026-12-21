"""Time sparse workstation edits on generated worlds with matching POI records."""
import argparse
import io
from pathlib import Path
import shutil
from statistics import median
import struct
from tempfile import TemporaryDirectory
from time import perf_counter
import zlib

import nbtlib as n

from benchmark_import import digest
from validate_anvil import parse, records
from validate_scripts import canonical, run


def append(data, slot, chunk):
    stream = io.BytesIO()
    chunk.write(stream)
    raw = b"\x02" + zlib.compress(stream.getvalue(), level=1)
    assert len(raw) + 4 <= 4096
    struct.pack_into(">I", data, 4 * slot, (len(data) // 4096 << 8) + 1)
    struct.pack_into(">I", data, 4096 + 4 * slot, 1700000000)
    data.extend((struct.pack(">I", len(raw)) + raw).ljust(4096, b"\0"))


def fixture(root, count, slots):
    def state(name):
        return n.Compound(Name=n.String("minecraft:" + name))

    sections = n.List[n.Compound]()
    for y in range(-4, 20):
        block = "stone" if y < 4 else "air"
        storage = n.Compound(palette=n.List([state(block)]))
        sections.append(n.Compound(Y=n.Byte(y), block_states=storage))
    sites = sections[8]["block_states"]
    sites["data"] = n.LongArray([1] + [0] * 255)
    sites["palette"].append(state("cauldron"))
    for layer in ("region", "poi"):
        (root / layer).mkdir(parents=True)
    for rx in range(count):
        region = bytearray(8192)
        poi = bytearray(8192)
        for i in range(slots):
            x, z = rx * 32 + i % 32, i // 32
            # Only one in eight workstations needs filling.
            name = "cauldron" if i % 8 == 0 else "water_cauldron"
            sites["palette"][1] = state(name)
            append(region, i, n.File(dict(DataVersion=n.Int(3465), xPos=n.Int(x), zPos=n.Int(z),
                                          Status=n.String("minecraft:full"), yPos=n.Int(-4), sections=sections)))
            site = n.Compound(type=n.String("minecraft:leatherworker"), free_tickets=n.Int(z % 2),
                              pos=n.IntArray([16*x, 64, 16*z]))
            section = n.Compound(Valid=n.Byte(1), Records=n.List([site]))
            append(poi, i, n.File(dict(DataVersion=n.Int(3465), Sections=n.Compound({"4": section}))))
        for layer, data in [("region", region), ("poi", poi)]:
            (root / layer / f"r.{rx}.0.mca").write_bytes(data)


def verify(source, result):
    paths = {p.relative_to(source) for p in source.glob("*/*.mca")}
    assert paths == {p.relative_to(result) for p in result.glob("*/*.mca")}
    count = changed = 0
    for path in sorted(source.glob("*/*.mca")):
        other = result / path.relative_to(source)
        for old, new in zip(records(path), records(other), strict=True):
            assert old[:2] == new[:2], (path, old[:2], new[:2])
            if path.parent.name == "poi":
                if old != new:
                    assert canonical(parse(old[2])) == canonical(parse(new[2]))
                count += 1
                continue
            # Java may add unused palette entries to uniform sections.
            # Decode any rewritten chunk, even if its workstation was full.
            if old[0] % 8 and old == new:
                continue
            before, after = parse(old[2]), parse(new[2])
            for key in ("xPos", "zPos", "yPos", "DataVersion", "Status"):
                assert before[key] == after[key]
            sections = {int(s["Y"]): s for s in after["sections"]}
            assert sorted(sections) == list(range(-4, 20)) and len(after["sections"]) == 24
            section = sections.pop(4)
            for y, untouched in sections.items():
                palette = untouched["block_states"]["palette"]
                expected = "minecraft:stone" if y < 4 else "minecraft:air"
                assert palette[0]["Name"] == expected
                data = untouched["block_states"].get("data")
                assert data is None or (len(data) == 256 and not any(data.tolist()))
            blocks = section["block_states"]
            index = int(blocks["data"][0]) & 15
            assert index in (0, 1)
            assert blocks["palette"][index]["Name"] == "minecraft:water_cauldron"
            assert len(blocks["palette"]) == 2
            air = 1 - index
            assert blocks["palette"][air]["Name"] == "minecraft:air"
            word = air * 0x1111111111111111
            assert len(blocks["data"]) == 256 and blocks["data"][1:].tolist() == [word] * 255
            assert int(blocks["data"][0]) >> 4 == word >> 4
            changed += int(old[0] % 8 == 0)
    assert count > 0 and count == changed * 8
    return count, changed


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest="action", required=True)
    generate = actions.add_parser("generate", help="Create a small sample for benchmark.ps1")
    generate.add_argument("root", type=Path)
    compare = actions.add_parser("compare", help="Time two Rust builds on four full regions")
    compare.add_argument("rust", type=Path)
    compare.add_argument("baseline", type=Path)
    compare.add_argument("--runs", type=int, default=6)
    args = parser.parse_args()
    if args.action == "generate":
        fixture(args.root, 1, 128)
        return
    if args.runs < 1:
        parser.error("positive --runs required")

    samples = {"rust": [], "baseline": []}
    with TemporaryDirectory(prefix="mca-sites-") as tmp:
        source = Path(tmp) / "sample"
        fixture(source, 4, 1024)
        files = {path: digest(path) for path in source.glob("*/*.mca")}
        for pair in range(args.runs + 1):
            for name in (list(samples) if pair % 2 else reversed(samples)):
                with TemporaryDirectory(prefix="mca-claims-") as work:
                    world = Path(work) / "sample"
                    shutil.copytree(source, world)
                    result = Path(work) / "edited"
                    exe = getattr(args, name).resolve()
                    start = perf_counter()
                    run(exe, "-m", "change", "-w", world, "-o", result,
                        "--process-threads", "1", "--write-threads", "4",
                        "--fields", 'ReplaceBlocks="cauldron=water_cauldron"')
                    ms = (perf_counter() - start) * 1000
                    count, changed = verify(source, result)
                    assert count == 4096
                    assert all(digest(path) == sha for path, sha in files.items())
                    assert all(digest(world / path.relative_to(source)) == sha for path, sha in files.items())
                    print(f"{pair} {name} {ms:.2f} ms, {changed} changed, {count} sites verified", flush=True)
                    if pair:
                        samples[name].append(ms)
    print({name: round(median(times), 2) for name, times in samples.items()})


if __name__ == "__main__":
    main()
