"""Compare nested positions in generated copies with Java 2.9 and nbtlib.

Requires Python 3.10+, nbtlib 2.0.4 and NumPy. All files, including both
source and destination saves, are generated inside a temporary directory.
"""

import argparse
import io
from pathlib import Path
import subprocess
import tempfile

import nbtlib as nbt

from validate_anvil import parse, records
from validate_scripts import canonical, run
from validate_versions import fixture

VERSION = 3465
START = 3, 7
END = 5, 4


def terrain(x, z):
    return nbt.File({"DataVersion": nbt.Int(VERSION), "xPos": nbt.Int(x), "zPos": nbt.Int(z),
                     "yPos": nbt.Int(-4), "Status": nbt.String("minecraft:full")})


def actors(x, z, dimension="minecraft:overworld"):
    px, pz = x * 16 + 7, z * 16 + 9
    anchor = nbt.Compound({"X": nbt.Int(px), "Y": nbt.Int(71), "Z": nbt.Int(pz)})
    memory = nbt.Compound({"dimension": nbt.String(dimension),
                           "pos": nbt.IntArray([px, 71, pz])})

    def entity(name, **fields):
        return nbt.Compound({"id": nbt.String("minecraft:" + name),
                             "Pos": nbt.List[nbt.Double]([px + 0.5, 71.0, pz + 0.5]),
                             "Motion": nbt.List[nbt.Double]([1.0, 0.5, -1.0]), **fields})

    def item(name, **tag):
        return nbt.Compound({"id": nbt.String("minecraft:" + name), "Count": nbt.Byte(1),
                             "tag": nbt.Compound(tag)})

    compass = item("compass", LodestonePos=anchor, LodestoneDimension=nbt.String(dimension))
    box = item("shulker_box", BlockEntityTag=nbt.Compound({"Items": nbt.List([compass])}))
    sniffer = entity("sniffer", Brain=nbt.Compound({"memories": nbt.Compound({
        "minecraft:sniffer_explored_positions": nbt.Compound({"value": nbt.List([memory])})
    })}))
    gateway = nbt.Compound({"id": nbt.String("minecraft:end_gateway"), "ExitPortal": anchor,
                            "x": nbt.Int(px), "y": nbt.Int(71), "z": nbt.Int(pz)})
    mobs = [
        entity("pillager", PatrolTarget=anchor, Passengers=nbt.List([sniffer])),
        entity("shulker_bullet", Owner=anchor, Target=anchor),
        entity("falling_block", TileEntityData=gateway),
        entity("item", Item=box),
        entity("zombie", Leash=anchor, HandItems=nbt.List([compass])),
    ]
    return nbt.File({"DataVersion": nbt.Int(VERSION), "Position": nbt.IntArray([x, z]),
                     "Entities": nbt.List(mobs), "extra": nbt.List[nbt.Compound]()},
                    root_name="actors")


def put(path, layer, doc, pos):
    data = io.BytesIO()
    doc.write(data)
    folder = path / layer
    folder.mkdir(parents=True, exist_ok=True)
    file = folder / "r.0.0.mca"
    raw = fixture(data.getvalue(), *pos)
    file.write_bytes(raw)
    return file, raw


def validate(root, name, cmd):
    src, dst = root / "source", root / "destination"
    before = [put(src, "region", terrain(*START), START), put(src, "entities", actors(*START), START)]
    base, original = put(dst, "region", terrain(1, 1), (1, 1))
    (dst / "entities").mkdir()
    out = root / "out" if name == "rust" else dst
    scope = root / "source.csv"
    scope.write_text("0;0;3;7\n", encoding="ascii")
    output = ["-o", out] if name == "rust" else []
    run(*cmd, "-m", "import", "-w", dst, "--source-world", src, "--source-selection", scope,
        "--x-offset", "2", "--z-offset", "-3", "--process-threads", "1", "--write-threads", "1",
        *output)
    for file, contents in before:
        assert file.read_bytes() == contents, file
    if name == "rust":
        assert base.read_bytes() == original
    (slot, _, record), = records(out / "entities/r.0.0.mca")
    assert slot == END[0] + 32 * END[1]
    actual, expected = parse(record), actors(*END)
    if name == "rust":
        assert actual.root_name == expected.root_name == "actors"
    for index, (got, want) in enumerate(zip(actual["Entities"], expected["Entities"], strict=True)):
        assert canonical(got) == canonical(want), (name, index, got, want)
    assert canonical(actual) == canonical(expected)
    print(name, "verified 5 entities and a passenger, targets, equipment and nested compasses")


def validate_identities(root, name, cmd, dx):
    """A live entity and its passenger are copied, a player is external."""
    src, dst = root / "source", root / "destination"
    doc = actors(*START)
    leader, *_, mob = doc["Entities"]
    vehicle = [1, 2, 3, 4]
    passenger = [5, 6, 7, 8]
    player = [13, 14, 15, 16]
    leader["UUID"] = nbt.IntArray(vehicle)
    leader["Passengers"][0]["UUID"] = nbt.IntArray(passenger)
    mob["Leash"] = nbt.Compound({"UUID": nbt.IntArray(vehicle)})
    mob["Owner"] = nbt.IntArray(player)
    before = [put(src, "region", terrain(*START), START), put(src, "entities", doc, START)]
    base, original = put(dst, "region", terrain(1, 1), (1, 1))
    (dst / "entities").mkdir()
    out = root / "out" if name == "rust" else dst
    scope = root / "source.csv"
    scope.write_text("0;0;3;7\n", encoding="ascii")
    output = ["-o", out] if name == "rust" else []
    run(*cmd, "-m", "import", "-w", dst, "--source-world", src, "--source-selection", scope,
        "--x-offset", str(dx), "--process-threads", "1", "--write-threads", "1", *output)
    for file, contents in before:
        assert file.read_bytes() == contents
    if name == "rust":
        assert base.read_bytes() == original
    (slot, _, record), = records(out / "entities/r.0.0.mca")
    assert slot == START[0] + dx + 32 * START[1]
    copy, *_, linked = parse(record)["Entities"]
    current = list(copy["UUID"])
    child = list(copy["Passengers"][0]["UUID"])
    assert current not in [vehicle, passenger, player]
    assert child not in [vehicle, passenger, player, current]
    assert list(linked["Owner"]) == player
    target = list(linked["Leash"]["UUID"])
    assert target == (current if name == "rust" else vehicle)
    print(name, f"offset={dx} verified fresh entity IDs and external owner,",
          "leash followed copy" if target == current else "leash still targets source")


def validate_ambiguous_mobs(root, exe):
    """Inject duplicate NBT keys without passing them through a Python dict."""
    src, dst = root / "source", root / "destination"
    original = [put(src, "region", terrain(*START), START), put(dst, "region", terrain(1, 1), (1, 1))]
    (dst / "entities").mkdir()
    scope = root / "selection.csv"
    scope.write_text("0;0;3;7\n", encoding="ascii")
    for case in ("mob", "passenger", "riding", "position", "list", "level"):
        doc = actors(*START)
        lead = doc["Entities"][0]
        if case == "level":
            doc["Level"] = nbt.Compound()
        elif case == "list":
            lead["Passengers"] = nbt.Compound()
        elif case != "position":
            if case == "riding":
                lead["Riding"] = lead.pop("Passengers")[0]
                lead = lead["Riding"]
            elif case == "passenger":
                lead = lead["Passengers"][0]
            lead["UUID"] = nbt.IntArray([1, 2, 3, 4])
        buf = io.BytesIO()
        doc.write(buf)
        raw = buf.getvalue()
        if case == "position":
            start = raw.index(b"\x09\0\x03Pos")
            # List header with three doubles.
            raw = raw[:start] + raw[start:start + 35] + raw[start:]
        elif case not in ("list", "level"):
            header = b"\x0b\0\x04UUID\0\0\0\x04"
            start = raw.index(header)
            raw = raw[:start] + header + bytes(16) + raw[start:]
        region = src / "entities/r.0.0.mca"
        region.parent.mkdir(exist_ok=True)
        data = fixture(raw, *START)
        region.write_bytes(data)
        for dx in (0, 2):
            out = root / f"{case}-{dx}"
            result = subprocess.run([exe, "-m", "import", "-w", dst, "--source-world", src,
                                     "--source-selection", scope, "--x-offset", str(dx), "-o", out],
                                    capture_output=True, timeout=90)
            assert result.returncode and b"entities chunk (3, 7)" in result.stderr, (case, dx, result)
            assert not out.exists() and region.read_bytes() == data
            assert all(file.read_bytes() == before for file, before in original)
    print("Rejected 12 ambiguous entity imports without publishing output")


def validate_dimension_folders(root, exe):
    """Compare direct folder imports with imports by ID into the same nested dimension."""
    save = root / "save"
    run(exe, "-m", "fixture", "--side", "1", "-o", save)
    src = save / "DIM-1"
    dst = save / "dimensions/test/sky/moon"
    before = [put(src, "region", terrain(*START), START),
              put(src, "entities", actors(*START, "minecraft:the_nether"), START),
              put(dst.parent, "region", terrain(2, 2), (2, 2)),
              put(dst, "region", terrain(1, 1), (1, 1))]
    (dst / "entities").mkdir()
    for dx in (0, 2):
        out = root / f"copy-{dx}"
        run(exe, "-m", "import", "-w", dst, "--source-world", src / "region",
            "--x-offset", str(dx), "-o", out)
        assert not (out / "level.dat").exists() and not (out / "DIM-1").exists()
        full = root / f"save-{dx}"
        run(exe, "-m", "import", "-w", save, "--dimension", "test:sky/moon",
            "--source-world", save, "--source-dimension", "the_nether",
            "--x-offset", str(dx), "-o", full)
        for file, contents in before:
            assert file.read_bytes() == contents, file
            if dst not in file.parents:
                assert (full / file.relative_to(save)).read_bytes() == contents, file
        x, z = START[0] + dx, START[1]
        expected = actors(x, z, "test:sky/moon")
        for copied in (out, full / dst.relative_to(save)):
            (slot, _, record), = records(copied / "entities/r.0.0.mca")
            assert slot == x + 32 * z
            assert canonical(parse(record)) == canonical(expected), (copied, dx)
    print("Rust verified standalone and whole-save imports into test:sky/moon at offsets 0 and 2")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        validate_dimension_folders(Path(tmp), args.exe.resolve())
    with tempfile.TemporaryDirectory() as tmp:
        validate_ambiguous_mobs(Path(tmp), args.exe.resolve())
    for name, cmd in [("rust", [args.exe.resolve()]), ("java", ["java", "-jar", args.jar.resolve()])]:
        with tempfile.TemporaryDirectory() as tmp:
            validate(Path(tmp), name, cmd)
        for dx in (0, 2):
            with tempfile.TemporaryDirectory() as tmp:
                validate_identities(Path(tmp), name, cmd, dx)


if __name__ == "__main__":
    main()
