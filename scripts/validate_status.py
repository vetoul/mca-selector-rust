"""Verify status spellings, storage keys and field scope using disposable worlds."""
import argparse
import io
from pathlib import Path
import struct
import tempfile
import zlib

import nbtlib as n

from benchmark_sites import append
from validate_anvil import REGION, parse, records
from validate_layer_filters import coordinates
from validate_scripts import canonical, run

REFERENCE = (1343, 1465, 1466, 1631, 2230, 2843, 2844, 3206, 3207, 3457, 3458, 3465, 5023)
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


def status_lists(root, exe, jar, scratch):
    """Exercise both tick widths with List<Byte> under the unused lowercase key."""
    root.mkdir()
    count = 512 * 1024
    # Keep the large payload packed, including the element type and list length.
    unused = b"\x09\x00\x06status\x01" + struct.pack(">I", count) + bytes(count)
    expected = {(x, 0) for x in range(32)}
    for name, number in [("long", n.Long), ("int", n.Int)]:
        world = root / name
        region = world / REGION
        region.parent.mkdir(parents=True)
        data = bytearray(8192)
        for x in range(32):
            stream = io.BytesIO()
            n.File(dict(LastUpdate=number(42), xPos=n.Int(x), zPos=n.Int(0))).write(stream)
            tail = io.BytesIO()
            n.File(dict(Status=n.String("minecraft:full"), DataVersion=n.Int(3465))).write(tail)
            # Join the two compounds before the first end tag and after the second root name.
            payload = stream.getvalue()[:-1] + unused + tail.getvalue()[3:]
            record = b"\x02" + zlib.compress(payload)
            assert len(record) + 4 <= 4096
            struct.pack_into(">I", data, x * 4, ((x + 2) << 8) | 1)
            struct.pack_into(">I", data, 4096 + x * 4, 1700000000)
            data.extend((struct.pack(">I", len(record)) + record).ljust(4096, b"\x00"))
        region.write_bytes(data)
        programs = [("Rust", [exe])]
        if jar:
            programs.append(("Java", ["java", "-jar", jar]))
        for program, command in programs:
            result = scratch / f"{name}-{program}.csv"
            run(*command, "-m", "select", "-w", world, "-q", "Status = full",
                "--process-threads", "1", "-o", result)
            assert coordinates(result) == expected and region.read_bytes() == data
            print(program, name, "32 statuses matched with a separate 512 KiB list in each chunk")


def verify(root, exe, jar):
    targets = REFERENCE if jar else CURRENT
    spawn = tuple(v for v in targets if not 1466 <= v < 1911)
    checks = 0
    skipped = []
    for fields, name, literal, missing, force in [
        ('Status="spawn"', "spawn", False, False, False),
        ('Status="minecraft:spawn"', "spawn", False, False, False),
        ('Status="full"', "full", False, False, False),
        ('Status="minecraft:full"', "full", False, False, False),
        ('Status="\'minecraft:full\'"', "minecraft:full", True, False, False),
        ('Status="\'full\'"', "full", True, False, False),
        ('Status="\'mod:phase\'"', "mod:phase", True, False, False),
        ('Status="full"', "full", False, True, False),
        ('Status="full"', "full", False, True, True),
        ('FixStatus=true', "full", False, False, False),
    ]:
        versions = spawn if name == "spawn" else targets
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
                if not jar and version < 1911 and not literal and name == "full":
                    # Legacy clients reject the newer name emitted by Java 2.9.
                    value = "fullchunk"
                expected.get("Level", expected)[key] = n.String(value)
            assert actual[0] == slot and (jar or actual[1] == source[1])
            result = canonical(parse(actual[2]))
            if jar and fields == "FixStatus=true" and version >= 2844 and result == canonical(parse(source[2])):
                # The original 2.9 reader looks for Level.Sections in flat chunks.
                skipped.append(version)
            else:
                assert result == canonical(expected), (fields, version, missing, force, parse(actual[2]))
            checks += 1
    assert checks == 8 * len(targets) + 2 * len(spawn)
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
    parser.add_argument("--keep-list-worlds", type=Path, help="new directory for the two status filter fixtures")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        status_lists(args.keep_list_worlds or Path(tmp) / "lists", args.exe.resolve(), args.jar, Path(tmp))
        verify(Path(tmp) / "rust", args.exe.resolve(), None)
        if args.jar:
            verify(Path(tmp) / "java", None, args.jar.resolve())
