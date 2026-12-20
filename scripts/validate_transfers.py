"""Compare nested positions in generated copies with Java 2.9 and nbtlib.

Requires Python 3.10+, nbtlib 2.0.4 and NumPy. All files, including both
source and destination saves, are generated inside a temporary directory.
"""

import argparse
import io
from pathlib import Path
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


def actors(x, z):
    px, pz = x * 16 + 7, z * 16 + 9
    anchor = nbt.Compound({"X": nbt.Int(px), "Y": nbt.Int(71), "Z": nbt.Int(pz)})
    memory = nbt.Compound({"dimension": nbt.String("minecraft:overworld"),
                           "pos": nbt.IntArray([px, 71, pz])})

    def entity(name, **fields):
        return nbt.Compound({"id": nbt.String("minecraft:" + name),
                             "Pos": nbt.List[nbt.Double]([px + 0.5, 71.0, pz + 0.5]),
                             "Motion": nbt.List[nbt.Double]([1.0, 0.5, -1.0]), **fields})

    def item(name, **tag):
        return nbt.Compound({"id": nbt.String("minecraft:" + name), "Count": nbt.Byte(1),
                             "tag": nbt.Compound(tag)})

    compass = item("compass", LodestonePos=anchor, LodestoneDimension=nbt.String("minecraft:overworld"))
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
                     "Entities": nbt.List(mobs)})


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
    for index, (got, want) in enumerate(zip(actual["Entities"], expected["Entities"], strict=True)):
        assert canonical(got) == canonical(want), (name, index, got, want)
    assert canonical(actual) == canonical(expected)
    print(name, "verified 5 entities and a passenger, targets, equipment and nested compasses")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path)
    args = parser.parse_args()
    for name, cmd in [("rust", [args.exe.resolve()]), ("java", ["java", "-jar", args.jar.resolve()])]:
        with tempfile.TemporaryDirectory() as tmp:
            validate(Path(tmp), name, cmd)


if __name__ == "__main__":
    main()
