"""Time native and Java changes on disposable terrain, entity and POI records.

Use Python 3.10+, nbtlib 2.0.4, NumPy and a trusted MCA Selector 2.9 JAR.
The optional previous Rust CLI runs only the standalone script comparison.
"""
import argparse
import csv
import io
from pathlib import Path
import shutil
from statistics import median
import struct
import subprocess
import tempfile
from time import perf_counter
import zlib

import nbtlib as nbt

from benchmark_import import java_runtime, peak_mib
from benchmark_scripts import snapshot
from validate_anvil import parse, records
from validate_scripts import canonical, run


SCRIPT = """import net.querz.mcaselector.io.mca.ChunkData;
void before() {}
void apply(ChunkData data) {
    data.region().getData().putLong("InhabitedTime", 901);
}
void after() {}
"""
BODY = ('region.putLong("InhabitedTime", region.getLong("InhabitedTime") + entities.getInt("offset"));'
        'entities.putLong("ticks", region.getLong("InhabitedTime"));'
        'poi.putLong("ticks", entities.getLong("ticks") + 1);')
FIELDS = 'InhabitedTime=900,Custom="' + BODY.replace('"', r'\"') + '",InhabitedTime=42'


def sidecars(source, regions):
    """Each slot has a distinct offset, and all three layers have real coordinates."""
    for folder in ("entities", "poi"):
        (source / folder).mkdir()
    for index, name in enumerate(regions):
        _, rx, rz, _ = name.split(".")
        layers = {"entities": bytearray(8192), "poi": bytearray(8192)}
        for i in range(1024):
            x, z = int(rx) * 32 + i % 32, int(rz) * 32 + i // 32
            offset = index * 1024 + i + 1
            fields = {
                "entities": dict(Position=nbt.IntArray([x, z]), offset=nbt.Int(offset),
                                 Entities=nbt.List([nbt.Compound(id=nbt.String("minecraft:pig"))])),
                "poi": dict(Sections=nbt.Compound(), original=nbt.Long(-offset)),
            }
            for layer, data in layers.items():
                buffer = io.BytesIO()
                nbt.File({"DataVersion": nbt.Int(3465), **fields[layer]}).write(buffer)
                raw = b"\x02" + zlib.compress(buffer.getvalue())
                assert len(raw) <= 4092
                struct.pack_into(">I", data, 4 * i, (len(data) // 4096 << 8) + 1)
                struct.pack_into(">I", data, 4096 + 4 * i, 1700000000)
                data += (struct.pack(">I", len(raw)) + raw).ljust(4096, b"\0")
        for layer, data in layers.items():
            (source / layer / name).write_bytes(data)


def verify(source, dest, regions, inline, native):
    for layer in ("region", "entities", "poi"):
        assert sorted(p.name for p in (dest / layer).glob("*.mca")) == regions
        for index, name in enumerate(regions):
            path = Path(layer) / name
            if not inline and native and layer != "region":
                assert (source / path).read_bytes() == (dest / path).read_bytes()
                continue
            count = 0
            for old, new in zip(records(source / path), records(dest / path), strict=True):
                i, stamp, raw = old
                assert new[0] == i == count
                if native:
                    assert new[1] == stamp
                expected = parse(raw)
                if layer == "region":
                    expected["InhabitedTime"] = nbt.Long(42 if inline else 901)
                elif inline:
                    expected["ticks"] = nbt.Long(901 + index * 1024 + i + (layer == "poi"))
                assert canonical(expected) == canonical(parse(new[2])), (path, i)
                count += 1
            assert count == 1024


def timed(command, cwd, *, timeout=180, env=None, creationflags=0):
    start = perf_counter()
    with subprocess.Popen(command, cwd=cwd, env=env, creationflags=creationflags,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
        try:
            out, err = child.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            child.kill()
            child.communicate()
            raise
        ms = (perf_counter() - start) * 1000
        if child.returncode:
            raise RuntimeError((command, out[-500:], err[-1000:]))
        return ms, peak_mib(child)


def compare(args, root, writer):
    java = [java_runtime(), "-Xmx512m", "-jar", args.jar.resolve(strict=True)]
    rust = [args.cli.resolve(strict=True)]
    source = root / "generated"
    run(*rust, "-m", "fixture", "--side", str(args.side), "--terrain", "-o", source)
    regions = sorted(p.name for p in (source / "region").glob("*.mca"))
    assert len(regions) == args.side ** 2
    sidecars(source, regions)
    script = root / "terrain.groovy"
    script.write_text(SCRIPT, encoding="utf-8")
    original = snapshot(source)
    for job, options in [("inline", ["--fields", FIELDS]), ("terrain", ["--script", script])]:
        commands = {"java": java, "rust": rust}
        if job == "terrain" and args.previous:
            commands["previous"] = [args.previous.resolve(strict=True)]
        order = list(commands)
        times = {name: [] for name in order}
        for turn in range(1 + len(order) * args.cycles):
            for position, name in enumerate(order):
                with tempfile.TemporaryDirectory(dir=root) as tmp:
                    world = Path(tmp) / "world"
                    shutil.copytree(source, world)
                    dest = world if name == "java" else Path(tmp) / "saved"
                    cmd = [*commands[name], "-m", "change", "-w", world, *options,
                           "--process-threads", "1", "--write-threads", "1"]
                    if name != "java":
                        cmd.extend(["-o", dest])
                    ms, peak = timed(cmd, tmp)
                    verify(source, dest, regions, job == "inline", name != "java")
                    assert snapshot(source) == original
                    if name != "java":
                        assert snapshot(world) == {world / p.relative_to(source): h for p, h in original.items()}
                    writer.writerow([job, turn, position, name, round(ms, 3), peak, len(regions) * 1024])
                    if turn:
                        times[name].append(ms)
                    print(f"{job} {turn} {name} {ms:.1f} ms", flush=True)
            order = order[1:] + order[:1]
        for name, values in times.items():
            print(f"{job} {name} median {median(values):.1f} ms", flush=True)


def main():
    if not __debug__:
        raise RuntimeError("Keep Python assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("csv", type=Path)
    parser.add_argument("--previous", type=Path)
    parser.add_argument("--side", type=int, default=2)
    parser.add_argument("--cycles", type=int, default=2)
    args = parser.parse_args()
    if not 1 <= args.side <= 16 or args.cycles < 1:
        parser.error("Use 1–16 regions per side and at least one cycle")
    with tempfile.TemporaryDirectory(prefix="MCA layer edits ") as tmp, \
            args.csv.open("x", encoding="utf-8", newline="") as f:
        writer = csv.writer(f)
        writer.writerow(["job", "run", "position", "program", "ms", "peak_mib", "chunks"])
        compare(args, Path(tmp), writer)


if __name__ == "__main__":
    main()
