"""Verify status spellings, storage keys and field scope using disposable worlds."""
import argparse
from pathlib import Path
import tempfile

import nbtlib as n

from benchmark_sites import append
from validate_anvil import REGION, parse, records
from validate_scripts import canonical, run

REFERENCE = (1343, 1465, 1466, 2230, 2843, 2844, 3206, 3207, 3457, 3458, 3465, 5023)
CURRENT = REFERENCE + (5115, 5116, 5136, 5141)


def fixture(versions, missing):
    data = bytearray(8192)
    for i, version in enumerate(versions):
        tag = n.File(dict(DataVersion=n.Int(version)))
        body = n.Compound(xPos=n.Int(i), zPos=n.Int(0), LastUpdate=n.Long(42))
        key, other = ("status", "Status") if version >= 5116 else ("Status", "status")
        if not missing:
            body[key] = n.String("empty")
        body[other] = n.String("mod:shadow")
        wrapped = version < 2844
        body["Sections" if wrapped else "sections"] = n.List([n.Compound(Y=n.Byte(0))])
        if wrapped:
            tag["Level"] = body
        else:
            tag.update(body)
        append(data, i, tag)
    return data


def verify(root, exe, jar):
    versions = REFERENCE if jar else CURRENT
    checks = 0
    skipped = []
    for fields, name, literal, missing, force in [
        ('Status="spawn"', "spawn", False, False, False),
        ('Status="minecraft:spawn"', "spawn", False, False, False),
        ('Status="\'minecraft:full\'"', "minecraft:full", True, False, False),
        ('Status="\'full\'"', "full", True, False, False),
        ('Status="\'mod:phase\'"', "mod:phase", True, False, False),
        ('Status="full"', "full", False, True, False),
        ('Status="full"', "full", False, True, True),
        ('FixStatus=true', "full", False, False, False),
    ]:
        src = root / str(checks)
        file = src / REGION
        file.parent.mkdir(parents=True)
        original = fixture(versions, missing)
        file.write_bytes(original)
        before = list(records(file))
        args = ["-m", "change", "-w", src, "--fields", fields]
        if force:
            args.append("--force")
        if jar:
            run("java", "-jar", jar, *args)
            output = file
        else:
            output = src.with_name(src.name + "-out") / REGION
            run(exe, *args, "-o", output.parents[1])
            assert file.read_bytes() == original
        for source, actual in zip(before, records(output), strict=True):
            slot = source[0]
            version = versions[slot]
            expected = parse(source[2])
            key = "status" if version >= 5116 else "Status"
            if version >= 1466 and (force or not missing):
                value = name if literal or version < 3207 else "minecraft:" + name
                expected.get("Level", expected)[key] = n.String(value)
            assert actual[0] == slot and (jar or actual[1] == source[1])
            result = canonical(parse(actual[2]))
            if jar and fields == "FixStatus=true" and version >= 2844 and result == canonical(parse(source[2])):
                # The original 2.9 reader looks for Level.Sections in flat chunks.
                skipped.append(version)
            else:
                assert result == canonical(expected), (fields, version, missing, force, parse(actual[2]))
            checks += 1
    assert checks == 8 * len(versions)
    print("Java" if jar else "Rust", checks - len(skipped), "of", checks, "status edits matched typed NBT")
    if skipped:
        assert skipped == [version for version in REFERENCE if version >= 2844]
        print("Java left empty status unchanged in modern chunks at", skipped)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--jar", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        verify(Path(tmp) / "rust", args.exe.resolve(), None)
        if args.jar:
            verify(Path(tmp) / "java", None, args.jar.resolve())
