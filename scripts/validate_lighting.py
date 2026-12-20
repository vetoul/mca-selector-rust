"""Check versioned LightPopulated filters and writes on disposable synthetic chunks.

Requires nbtlib 2.0.4. If given, the Java 2.9 jar reads only the generated fixture.
"""
import argparse
import io
from pathlib import Path
import struct
import subprocess
import tempfile
import zlib

import nbtlib as nbt

from validate_anvil import REGION, parse, records
from validate_scripts import canonical


# Data version, field that controls lighting in this version, and whether
# the field exists. The other name can also be present as stale metadata.
VERSIONS = (
    (1343, "LightPopulated"),
    (1465, "LightPopulated"),
    (1466, None),
    (1631, None),
    (1920, None),
    (1921, "isLightOn"),
    (2730, "isLightOn"),
    (2844, "isLightOn"),
    (3465, "isLightOn"),
)
CASES = [(version, field, state) for version, field in VERSIONS for state in (0, 1, None)]


def fixture():
    data = bytearray(8192)
    for x, (version, field, state) in enumerate(CASES):
        body = nbt.Compound({"xPos": nbt.Int(x), "zPos": nbt.Int(0)})
        for name in ("LightPopulated", "isLightOn"):
            if name != field:
                body[name] = nbt.Byte(0 if state else 1)
            elif state is not None:
                body[name] = nbt.Byte(state)
        section = nbt.Compound({
            "Y": nbt.Byte(0),
            "BlockLight": nbt.ByteArray([2] * 2048),
            "SkyLight": nbt.ByteArray([3] * 2048),
        })
        body["sections" if version >= 2844 else "Sections"] = nbt.List[nbt.Compound]([section])
        root = nbt.File({"DataVersion": nbt.Int(version)})
        if version >= 2844:
            root.update(body)
        else:
            root["Level"] = body
        stream = io.BytesIO()
        root.write(stream)
        payload = b"\x02" + zlib.compress(stream.getvalue())
        assert len(payload) <= 4092
        struct.pack_into(">I", data, 4 * x, ((x + 2) << 8) | 1)
        struct.pack_into(">I", data, 4096 + 4 * x, 1700000000 + x)
        data += (struct.pack(">I", len(payload)) + payload).ljust(4096, b"\0")
    return data


def test_queries(root, src, cmd, label):
    output = root / f"{label}.csv"
    subprocess.run([*cmd, "-m", "select", "-w", src, "--process-threads", "1",
                    "-q", "LightPopulated = 1", "-o", output], check=True, timeout=60)
    rows = sorted(output.read_text().splitlines())
    expected = sorted(f"0;0;{x};0" for x, (_, field, state) in enumerate(CASES) if field and state)
    assert rows == expected, (label, "expected", expected, "got", rows)
    print(f"{label} selected the same {len(rows)} lit chunks as the version table", flush=True)


def test_change(root, src, cmd, name, fields, force=False):
    dst = root / name
    subprocess.run([*cmd, "-m", "change", "-w", src, "-o", dst, "--fields", fields,
                    *(["--force"] if force else [])], check=True, timeout=60)
    seen = set()
    for before, after in zip(records(src / REGION), records(dst / REGION), strict=True):
        assert before[:2] == after[:2]
        x = before[0]
        seen.add(x)
        version, field, state = CASES[x]
        expected = parse(before[2])
        body = expected if version >= 2844 else expected["Level"]
        if fields.startswith("Remove"):
            section, = body["sections" if version >= 2844 else "Sections"]
            del section["BlockLight"]
            del section["SkyLight"]
            if field == "LightPopulated":
                body.pop(field, None)
            elif field:
                body[field] = nbt.Byte(0)
        elif field and (state is not None or force):
            body[field] = nbt.Byte(1)
        else:
            assert before == after, (name, x)
        assert canonical(parse(after[2])) == canonical(expected), (name, x, CASES[x])
    assert seen == set(range(len(CASES)))
    print(f"Checked {name} in all {len(seen)} chunks", flush=True)


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path, nargs="?")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        src = root / "source"
        (src / REGION).parent.mkdir(parents=True)
        original = fixture()
        (src / REGION).write_bytes(original)
        if args.jar:
            test_queries(root, src, ["java", "-jar", args.jar.resolve()], "Java")
        rust = [args.exe.resolve()]
        test_queries(root, src, rust, "Rust")
        test_change(root, src, rust, "normal", "LightPopulated=1")
        test_change(root, src, rust, "forced", "LightPopulated=1", force=True)
        test_change(root, src, rust, "clear", "RemoveLightingInfo=1")
        assert (src / REGION).read_bytes() == original


if __name__ == "__main__":
    main()
