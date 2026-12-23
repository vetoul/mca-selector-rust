"""Verify material changes on generated sections, including doors spanning two sections."""

import argparse
import io
import json
from pathlib import Path
import tempfile

import nbtlib as n

from validate_anvil import REGION, parse, records, states
from validate_scripts import run
from validate_versions import fixture

VERSIONS = (1343, 1631, 2230, 2730, 3465, 4189, 5141)
WOODS = "oak spruce birch jungle acacia dark_oak".split()
STONE = "cobblestone brick stone_brick nether_brick sandstone quartz red_sandstone purpur".split()
FACING = ("east", "south", "west", "north")
SHAPES = ("straight", "inner_left", "outer_right", "inner_right", "outer_left")


def family(names, suffix, ids):
    return {f"{name}_{suffix}": block for name, block in zip(names, ids, strict=True)}


DOORS = family(WOODS + ["iron"], "door", (64, 193, 194, 195, 196, 197, 71))
STAIRS = family(WOODS + STONE, "stairs", (53, 134, 135, 136, 163, 164, 67, 108, 109, 114, 128, 156, 180, 203))
GATES = family(WOODS, "fence_gate", (107, 183, 184, 185, 187, 186))
HATCHES = family(["oak", "iron"], "trapdoor", (96, 167))
LOGS = family(WOODS, "log", (17, 17, 17, 17, 162, 162))
IDS = DOORS | STAIRS | GATES | HATCHES | LOGS
SPECIES = {name: i % 4 for i, name in enumerate(LOGS)}


def flag(value):
    return "true" if value else "false"


def layout():
    # All legal lower/upper combinations. The halves are stored independently.
    for i, name in enumerate(DOORS):
        for pair in range(32):
            x, z = divmod(i * 32 + pair, 16)
            lower, upper = divmod(pair, 4)
            props = dict(facing=FACING[lower & 3], open=flag(lower & 4),
                         hinge="right" if upper & 1 else "left", powered=flag(upper & 2))
            yield (x, 15, z), name, dict(props, half="lower"), lower
            yield (x, 16, z), name, dict(props, half="upper"), upper | 8
    for x, name in enumerate(LOGS):
        for z, axis in enumerate("yxz"):
            yield (x, 4, z), name, dict(axis=axis), z * 4
    slot = 0
    for group, count in ((STAIRS, 8), (GATES, 16), (HATCHES, 16)):
        for name in group:
            for meta in range(count):
                props = dict(facing=FACING[meta & 3])
                if group is GATES:
                    props.update(open=flag(meta & 4), powered=flag(meta & 8), in_wall=flag(meta & 2))
                else:
                    props.update(waterlogged=flag(meta & 1))
                    if group is STAIRS:
                        props.update(half="top" if meta & 4 else "bottom", shape=SHAPES[meta % 5])
                    else:
                        props.update(half="top" if meta & 8 else "bottom", open=flag(meta & 4), powered=flag(meta & 2))
                yield (slot % 16, 32, slot // 16), name, props, meta
                slot += 1


def make_section(version, y, mapping):
    indices, metadata = bytearray(4096), bytearray(2048)
    modern = version >= 5141
    air = n.Compound({"": n.String("minecraft:air")}) if modern else n.Compound(Name=n.String("minecraft:air"))
    palette = n.List[n.Compound]([air])
    for (x, height, z), source, props, bits in layout():
        if height // 16 != y:
            continue
        name = mapping.get(source, source)
        i = (height % 16) * 256 + z * 16 + x
        if version == 1343:
            indices[i] = IDS[name]
            metadata[i // 2] |= (bits | SPECIES.get(name, 0)) << (4 * (i % 2))
        else:
            block = n.String("minecraft:" + name)
            attrs = n.Compound({k: n.String(v) for k, v in props.items()})
            indices[i] = len(palette)
            palette.append(n.Compound(id=block, properties=attrs) if modern else n.Compound(Name=block, Properties=attrs))
    section = n.Compound(Y=n.Byte(y))
    if version == 1343:
        section.update(Blocks=n.ByteArray(memoryview(indices).cast("b")), Data=n.ByteArray(memoryview(metadata).cast("b")))
    else:
        # Eight bits per index works for both the compact and padded encodings.
        assert 128 < len(palette) <= 256
        data = n.LongArray([int.from_bytes(indices[i:i+8], "little", signed=True) for i in range(0, 4096, 8)])
        if version < 2800:
            section.update(Palette=palette, BlockStates=data)
        else:
            section["block_states"] = n.Compound(palette=palette, data=data)
    return section


def materials(version):
    rules = {}
    for group in (DOORS, STAIRS, GATES, HATCHES, LOGS):
        names = list(group)
        rules.update(zip(names, names[1:] + names[:1]))
    sections = n.List([make_section(version, y, {}) for y in range(3)])
    body = n.Compound(xPos=n.Int(0), zPos=n.Int(0))
    body["status" if version >= 5116 else "Status"] = n.String("minecraft:full" if version >= 2800 else "full")
    if version < 2800:
        body.update(Sections=sections, TileEntities=n.List[n.Compound]())
        body = n.Compound(Level=body)
    else:
        body.update(sections=sections, block_entities=n.List[n.Compound](), yPos=n.Int(-4))
    buf = io.BytesIO()
    n.File(dict(body, DataVersion=n.Int(version))).write(buf)
    before, after = {}, {}
    for pos, name, props, _ in layout():
        # Let the game's data fixer derive the full states from numeric metadata.
        before[pos] = ("minecraft:" + name, props if version != 1343 else {})
        after[pos] = ("minecraft:" + rules[name], before[pos][1])
    assert len(before) == 706
    return bytes(fixture(buf.getvalue(), 0, 0)), rules, before, after


def expanded(section):
    if "Palette" in section:
        section = {"block_states": {"palette": section["Palette"], "data": section["BlockStates"]}}
    return states(section)


def verify(exe, root, version):
    source, rules, before, _ = materials(version)
    world = root / "source"
    (world / REGION).parent.mkdir(parents=True)
    (world / REGION).write_bytes(source)
    original, = records(world / REGION)
    for label, changes, expected in (("edited", rules, rules), ("restored", {v: k for k, v in rules.items()}, {})):
        dst = root / label
        fields = ",".join(f"{old}={new}" for old, new in changes.items())
        run(exe, "-m", "change", "-w", world, "-o", dst, "--fields", f'ReplaceBlocks="{fields}"')
        updated, = records(dst / REGION)
        assert original[:2] == updated[:2]
        chunk = parse(updated[2])
        body = chunk.get("Level", chunk)
        sections = {int(s["Y"]): s for s in body.get("Sections", body.get("sections"))}
        assert set(sections) == {0, 1, 2}
        for y, actual in sections.items():
            wanted = make_section(version, y, expected)
            if version == 1343:
                for key in ("Blocks", "Data"):
                    assert actual[key].tobytes() == wanted[key].tobytes(), (version, label, y, key)
            else:
                got, want = expanded(actual), expanded(wanted)
                different = (got != want).nonzero()[0]
                if len(different):
                    i = different[0]
                    raise AssertionError((version, label, y, i, got[i], want[i]))
        world = dst
    assert (root / "source" / REGION).read_bytes() == source
    print(f"DataVersion {version} changed and restored {len(before)} blocks across three sections")


def compare_doors(root, jar, version):
    """Measure preservation for one rule on a separate, disposable Java input."""
    original, _, before, _ = materials(version)
    path = root / REGION
    path.parent.mkdir(parents=True)
    path.write_bytes(original)
    run("java", "-jar", jar, "-m", "change", "-w", root, "--fields", 'ReplaceBlocks="oak_door=birch_door"')
    record, = records(path)
    doc = parse(record[2])
    body = doc.get("Level", doc)
    sections = {int(s["Y"]): s for s in body.get("Sections", body.get("sections"))}
    if version != 1343:
        sections = {y: expanded(s) for y, s in sections.items() if y in (0, 1)}
    changed, kept = 0, 0
    for pos, name, _, meta in layout():
        if name != "oak_door":
            continue
        x, y, z = pos
        section = sections[y // 16]
        i = (y % 16) * 256 + z * 16 + x
        if version == 1343:
            changed += (int(section["Blocks"][i]) & 255) == DOORS["birch_door"]
            kept += ((int(section["Data"][i // 2]) >> (4 * (i % 2))) & 15) == meta
        else:
            state = json.loads(section[i])
            changed += state["Name"] == "minecraft:birch_door"
            kept += state.get("Properties") == before[pos][1]
    assert changed == 64, (version, changed)
    print(f"Java {version} converted {changed} door halves and retained {kept} matching states")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--jar", type=Path, help="Compare an oak door conversion with MCA Selector 2.9")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        for version in VERSIONS:
            verify(args.exe.resolve(), Path(tmp) / str(version), version)
        if args.jar:
            for version in (1343, 3465):
                compare_doors(Path(tmp) / f"java-{version}", args.jar.resolve(), version)
