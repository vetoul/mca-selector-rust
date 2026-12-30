"""Compare ForceBlend with MCA Selector 2.9 on disposable chunks across version boundaries."""
import argparse
import io
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

import nbtlib as nbt

from validate_anvil import REGION, parse, records
from validate_scripts import canonical, run
from validate_versions import fixture


VERSIONS = (2844, 2860, 3465, 4189, 4316, 4317, 4323, 4324, 4325, 4440)
CASES = [(v, ys) for v in VERSIONS for ys in (None, (), (-4, 0, 19), (-8, 24))]


def create(world):
    data = bytearray(8192)
    for x, (version, ys) in enumerate(CASES):
        root = nbt.File(dict(
            xPos=nbt.Int(x % 32), zPos=nbt.Int(x // 32), DataVersion=nbt.Int(version),
            Status=nbt.String("minecraft:full"), isLightOn=nbt.Byte(1),
            Heightmaps=nbt.Compound(WORLD_SURFACE=nbt.LongArray([0] * 37)),
            blending_data=nbt.Compound(existing=nbt.Int(1)),
            extra=nbt.String("retained"),
        ))
        if ys is not None:
            root["sections"] = nbt.List[nbt.Compound]([
                nbt.Compound(Y=nbt.Byte(y), BlockLight=nbt.ByteArray([5] * 2048))
                for y in ys
            ])
        stream = io.BytesIO()
        root.write(stream)
        chunk = fixture(stream.getvalue(), x % 32, x // 32)
        assert len(chunk) == 12288
        struct.pack_into(">I", data, x * 4, ((x + 2) << 8) | 1)
        struct.pack_into(">I", data, 4096 + x * 4, 1700000000 + x)
        data.extend(chunk[8192:])
    (world / REGION).parent.mkdir(parents=True)
    (world / REGION).write_bytes(data)
    return data


def verify(label, src, dst):
    seen = set()
    for before, after in zip(records(src / REGION), records(dst / REGION), strict=True):
        x = before[0]
        assert x == after[0]
        seen.add(x)
        version, ys = CASES[x]
        expected = parse(before[2])
        if 4317 <= version < 4324:
            expected["DataVersion"] = nbt.Int(4189)
        elif ys is not None:
            expected["blending_data"] = nbt.Compound(
                min_section=nbt.Int(min([-4, *ys])), max_section=nbt.Int(max([20, *ys])))
            del expected["Heightmaps"]
            del expected["isLightOn"]
        actual = parse(after[2])
        assert canonical(expected) == canonical(actual), (label, x, version, ys, actual.keys())
        if label == "Rust":
            assert before[1] == after[1]
            if ys is None and not 4317 <= version < 4324:
                assert before == after
    assert seen == set(range(len(CASES)))
    print(f"{label} matched {len(seen)} expected chunk trees across {len(VERSIONS)} versions", flush=True)


def conflicting_range(base, exe):
    """A second region with terrain beyond its declared height must abort the whole copy."""
    src, out = base / "inconsistent", base / "rejected"
    original = create(src)
    rows = nbt.List([nbt.List() for _ in range(16)])
    blocks = nbt.Compound(palette=nbt.List([nbt.String("minecraft:stone")]))
    section = nbt.Compound(Y=nbt.Byte(16), block_states=blocks)
    data = nbt.File(dict(xPos=nbt.Int(32), zPos=nbt.Int(0), yPos=nbt.Int(0),
                         DataVersion=nbt.Int(5141), status=nbt.String("minecraft:full"),
                         PostProcessing=rows, sections=nbt.List([section])))
    buf = io.BytesIO()
    data.write(buf)
    bad = src / "region/r.1.0.mca"
    before = fixture(buf.getvalue(), 0, 0)
    bad.write_bytes(before)
    for flags in ([], ["--force"]):
        p = subprocess.run([exe, "-m", "change", "-w", src, "-o", out, "--fields", "ForceBlend=1",
                            "--process-threads", "1", *flags], capture_output=True, timeout=90)
        assert p.returncode and b"terrain outside saved height range" in p.stderr, p.stderr[-600:]
        assert not out.exists()
        assert (src / REGION).read_bytes() == original and bad.read_bytes() == before
    print("Conflicting terrain cancelled both edits and preserved both input regions")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path, nargs="?")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        src = base / "source"
        original = create(src)
        change = ["-m", "change", "--fields", "ForceBlend=true", "-w"]
        if args.jar:
            java = base / "java"
            shutil.copytree(src, java)
            run("java", "-jar", args.jar, *change, java)
            verify("Java", src, java)
        out = base / "rust"
        run(args.exe, *change, src, "-o", out)
        verify("Rust", src, out)
        assert original == (src / REGION).read_bytes()
        conflicting_range(base, args.exe)


if __name__ == "__main__":
    main()
