"""Compare air replacement across sparse Anvil formats on generated copies only."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

import nbtlib as n

from validate_anvil import REGION, parse, records
from validate_scripts import run
from validate_transfers import put

VERSIONS = (1343, 2230, 2730, 3465, 5023)


def sample(version):
    def section(y, name):
        row = n.Compound(Y=n.Byte(y))
        if version >= 2834:
            row["biomes"] = n.Compound(palette=n.List([n.String("minecraft:desert")]))
        if not name:
            return row
        if version < 1451:
            block = 1 if name == "stone" else 0
            row.update(Blocks=n.ByteArray([block] * 4096), Data=n.ByteArray([0] * 2048))
        elif version < 2834:
            row.update(Palette=n.List([n.Compound(Name=n.String("minecraft:" + name))]),
                       BlockStates=n.LongArray([0] * 256))
        else:
            key = "Name" if version < 5009 else ""
            row["block_states"] = n.Compound(palette=n.List([n.Compound({key: n.String("minecraft:" + name)})]))
        return row

    sections = n.List([section(2, "stone"), section(4, None), section(5, "air")])
    base = n.Compound(xPos=n.Int(0), zPos=n.Int(0), Status=n.String("full"))
    if version >= 2834:
        base.update(yPos=n.Int(-4), sections=sections)
    else:
        base["Sections"] = sections
        base = n.Compound(Level=base)
    return n.File(dict(base, DataVersion=n.Int(version)))


def verify(folder, version):
    (slot, stamp, raw), = records(folder / REGION)
    assert slot == 0 and int.from_bytes(stamp, "big") == 1700000000
    doc = parse(raw)
    assert doc["DataVersion"] == version
    body = doc.get("Level", doc)
    sections = body.get("sections", body.get("Sections"))
    span = range(-4, 6) if version >= 2834 else range(16)
    assert sorted(int(row["Y"]) for row in sections) == list(span)
    for row in sections:
        y = int(row["Y"])
        if version < 1451:
            block = 1 if y == 2 else 20
            assert row["Blocks"].tobytes() == bytes([block]) * 4096
            assert row["Data"].tobytes() == bytes(2048)
            continue
        if version >= 2834:
            biome = "desert" if y in (2, 4, 5) else "plains"
            assert row["biomes"]["palette"].unpack() == ["minecraft:" + biome], (version, y)
        states = row.get("block_states", row)
        palette = states.get("palette", states.get("Palette"))
        data = states.get("data", states.get("BlockStates"))
        assert 1 <= len(palette) <= 16
        if data is None:
            assert len(palette) == 1
            index = 0
        else:
            index = int(data[0]) & 15
            assert data.tolist() == [index * 0x1111111111111111] * 256
        state = palette[index]
        name = state if isinstance(state, str) else state.get("Name", state.get("id", state.get("")))
        expected = "minecraft:stone" if y == 2 else "minecraft:glass"
        assert name == expected, (version, y, state)
    return len(span) * 4096


def generate(root, exe, version):
    folder = root / f"air-{version}"
    src, out = folder / "input", folder / "edited"
    file, original = put(src, "region", sample(version), (0, 0))
    run(exe, "-m", "change", "-w", src, "-o", out, "--fields", 'ReplaceBlocks="air=glass"')
    assert file.read_bytes() == original
    return verify(out, version)


def benchmark(exe, previous):
    """Time the uniform-state optimization on 1,024 generated chunks."""
    from statistics import median
    from time import perf_counter
    from benchmark_sites import append

    with TemporaryDirectory(prefix="mca-air-time-") as tmp:
        root = Path(tmp)
        src = root / "base"
        region = bytearray(8192)
        chunk = sample(3465)
        chunk["sections"][2]["Y"] = n.Byte(19)
        for i in range(1024):
            chunk.update(xPos=n.Int(i % 32), zPos=n.Int(i // 32))
            append(region, i, chunk)
        (src / REGION).parent.mkdir(parents=True)
        (src / REGION).write_bytes(region)
        samples = {exe: [], previous: []}
        for pair in range(7):
            for binary in (list(samples) if pair % 2 else reversed(samples)):
                dst = root / f"copy-{pair}-{int(binary == previous)}"
                start = perf_counter()
                run(binary, "-m", "change", "-w", src, "-o", dst, "--process-threads", "1",
                    "--write-threads", "4", "--fields", 'ReplaceBlocks="air=glass"')
                ms = (perf_counter() - start) * 1000
                assert (src / REGION).read_bytes() == region
                count = 0
                for slot, stamp, raw in records(dst / REGION):
                    assert int.from_bytes(stamp, "big") == 1700000000
                    doc = parse(raw)
                    assert (doc["xPos"], doc["zPos"]) == (slot % 32, slot // 32)
                    assert sorted(int(s["Y"]) for s in doc["sections"]) == list(range(-4, 20))
                    for section in doc["sections"]:
                        target = "minecraft:stone" if section["Y"] == 2 else "minecraft:glass"
                        assert section["block_states"].unpack() == {"palette": [{"Name": target}]}
                    count += 1
                assert count == 1024
                if pair:
                    samples[binary].append(ms)
                print(pair, binary.name, round(ms, 2), "ms, verified", count)
        print("Medians (ms)", [round(median(times), 2) for times in samples.values()])


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("exe", type=Path)
    args.add_argument("jar", type=Path)
    args.add_argument("--baseline", type=Path, help="Also compare two Rust builds with air fill support")
    opts = args.parse_args()
    if opts.baseline is not None:
        if opts.baseline.resolve() == opts.exe.resolve():
            args.error("Supply two different executables")
        benchmark(opts.exe.resolve(), opts.baseline.resolve())
    with TemporaryDirectory(prefix="mca-air-") as tmp:
        root = Path(tmp)
        for version in VERSIONS:
            count = generate(root, opts.exe.resolve(), version)
            reference = root / f"java-{version}"
            put(reference, "region", sample(version), (0, 0))
            run("java", "-jar", opts.jar.resolve(), "-m", "change", "-w", reference,
                "--fields", 'ReplaceBlocks="air=glass"')
            assert verify(reference, version) == count
            print(f"{version} matched {count:,} blocks and section boundaries")


if __name__ == "__main__":
    main()
