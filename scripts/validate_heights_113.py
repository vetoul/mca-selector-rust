"""Verify all five 1.13.2 heightmaps on temporary chunks against the local game."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import struct
import subprocess
from tempfile import TemporaryDirectory
from zipfile import ZipFile

import nbtlib as nbt
import numpy as np

from validate_anvil import REGION, parse, records
from validate_scripts import canonical, run
from validate_versions import fixture


NAMES = ("WORLD_SURFACE", "OCEAN_FLOOR", "MOTION_BLOCKING",
         "MOTION_BLOCKING_NO_LEAVES", "LIGHT_BLOCKING")


def registry(jar, classpath):
    digest = hashlib.sha256(jar.read_bytes()).hexdigest()
    if digest != "3410887ba652f25792c7675bfaf9140e73b60e93cfbf113a803f8a98cb05c0f9":
        raise ValueError("Expected the official Minecraft 1.13.2 client")
    with ZipFile(jar) as game:
        # Registry bootstrap alone does not load server data packs.
        leaves = set(json.loads(game.read("data/minecraft/tags/blocks/leaves.json"))["values"])
    assert len(leaves) == 6
    source = Path(__file__).resolve().with_name("BlockHeights113.java")
    cp = os.pathsep.join([str(jar.resolve()), classpath])
    with TemporaryDirectory() as tmp:
        config = Path(tmp) / "log4j2.xml"
        config.write_text('<Configuration><Loggers><Root level="off"/></Loggers></Configuration>',
                          encoding="utf8")
        text = subprocess.check_output(
            ["java", "-Djava.awt.headless=true", f"-Dlog4j2.configurationFile={config.as_uri()}",
             "-cp", cp, source], cwd=tmp, timeout=120, encoding="utf8")
    states, defaults = [], []
    for line in text.splitlines():
        if not line.startswith(("STATE ", "DEFAULT ")):
            continue
        kind, mask, state = line.split()
        name, props = re.fullmatch(r"Block\{(minecraft:\w+)\}(?:\[(.*)\])?", state).groups()
        tag = nbt.Compound(Name=nbt.String(name))
        if props and kind == "STATE":
            pairs = (item.split("=") for item in props.split(","))
            tag["Properties"] = nbt.Compound({k: nbt.String(v) for k, v in pairs})
        flags = int(mask) & (~8 if name in leaves else 31)
        (states if kind == "STATE" else defaults).append((tag, flags))
    assert len(states) == 8599 and len({str(tag) for tag, _ in states}) == len(states)
    assert len(defaults) == 598 and len({tag["Name"] for tag, _ in defaults}) == len(defaults)
    return states, defaults


def packed(values, bits):
    """Before 1.16 an index could span two consecutive 64-bit words."""
    word = sum(int(value) << (bits * i) for i, value in enumerate(values))
    data = word.to_bytes((len(values) * bits + 63) // 64 * 8, "little")
    return nbt.LongArray(np.frombuffer(data, dtype="<i8"))


def region(states):
    raw = bytearray(8192)
    air = nbt.Compound(Name=nbt.String("minecraft:air"))
    stone = nbt.Compound(Name=nbt.String("minecraft:stone"))
    for start in range(0, len(states), 256):
        batch = states[start:start + 256]
        slot = start // 256
        x, z = slot % 32, slot // 32
        # Place one test state in each column at Y=95 and a floor at Y=80.
        palette = [air, stone] + [state for state, _ in batch]
        indices = [1] * 256 + [0] * (14 * 256) + list(range(2, len(palette))) + [0] * (256 - len(batch))
        section = nbt.Compound(Y=nbt.Byte(5), Palette=nbt.List(palette),
                               BlockStates=packed(indices, max(4, (len(palette) - 1).bit_length())))
        maps = nbt.Compound({name: nbt.LongArray([0] * 36) for name in NAMES})
        body = nbt.Compound(xPos=nbt.Int(x), zPos=nbt.Int(z), Status=nbt.String("fullchunk"),
                            Sections=nbt.List([section]), Heightmaps=maps)
        data = io.BytesIO()
        nbt.File({"Level": body, "DataVersion": nbt.Int(1631)}).write(data)
        chunk = fixture(data.getvalue(), x, z)[8192:]
        struct.pack_into(">I", raw, 4 * slot, (len(raw) // 4096 << 8) + len(chunk) // 4096)
        struct.pack_into(">I", raw, 4096 + 4 * slot, 1700000000 + slot)
        raw.extend(chunk)
    return raw


def expected_maps(batch):
    maps = nbt.Compound()
    for bit, name in enumerate(NAMES):
        tops = [96 if mask & (1 << bit) else 81 for _, mask in batch]
        maps[name] = packed(tops + [81] * (256 - len(tops)), 9)
    return maps


def verify_replacements(exe, defaults):
    """Give each target a unique source so all replacements share one pass."""
    sources = [(nbt.Compound(Name=nbt.String(f"test:c{i}")), 0) for i in range(len(defaults))]
    rules = ",".join(f'test:c{i}={tag["Name"]}' for i, (tag, _) in enumerate(defaults))
    raw = region(sources)
    with TemporaryDirectory() as tmp:
        world, edited, fixed = [Path(tmp) / name for name in ("world", "edited", "fixed")]
        (world / REGION).parent.mkdir(parents=True)
        (world / REGION).write_bytes(raw)
        run(exe, "-m", "change", "-w", world, "-o", edited, "--fields", f'ReplaceBlocks="{rules}"')
        checked = 0
        for old, new in zip(records(world / REGION), records(edited / REGION), strict=True):
            assert old[:2] == new[:2] and new[0] * 256 == checked
            level = parse(new[2])["Level"]
            section, = level["Sections"]
            assert section["Y"] == 5
            palette = section["Palette"]
            bits = max(4, (len(palette) - 1).bit_length())
            data = np.asarray(section["BlockStates"], dtype="<i8").tobytes()
            indices = int.from_bytes(data, "little") >> (15 * 256 * bits)
            batch = defaults[checked:checked + 256]
            for index, (expected, _) in enumerate(batch):
                actual = palette[(indices >> (index * bits)) & ((1 << bits) - 1)]
                assert actual == expected, (checked + index, actual, expected)
            assert canonical(level["Heightmaps"]) == canonical(expected_maps(batch)), old[0]
            checked += len(batch)
        assert checked == len(defaults) and (world / REGION).read_bytes() == raw
        run(exe, "-m", "change", "-w", edited, "-o", fixed, "--fields", "FixHeightmaps=true")
        assert list(records(edited / REGION)) == list(records(fixed / REGION))
    print(f"Verified all {checked} replacement defaults and automatic height repairs")


def verify(exe, states):
    raw = region(states)
    with TemporaryDirectory() as tmp:
        world, fixed, again = [Path(tmp) / label for label in ("world", "fixed", "again")]
        (world / REGION).parent.mkdir(parents=True)
        (world / REGION).write_bytes(raw)
        for src, dst in ((world, fixed), (fixed, again)):
            run(exe, "-m", "change", "-w", src, "-o", dst, "--fields", "FixHeightmaps=true")
        checked = 0
        for old, new in zip(records(world / REGION), records(fixed / REGION), strict=True):
            assert old[:2] == new[:2] and old[0] * 256 == checked
            expected, actual = parse(old[2]), parse(new[2])
            batch = states[checked:checked + 256]
            expected["Level"]["Heightmaps"] = expected_maps(batch)
            assert canonical(expected) == canonical(actual), old[0]
            checked += len(batch)
        assert checked == len(states) and (world / REGION).read_bytes() == raw
        assert list(records(fixed / REGION)) == list(records(again / REGION))
    print(f"All five heightmaps matched for {checked} states including 598 name-only defaults")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("client", type=Path)
    parser.add_argument("classpath", help="Absolute paths to trusted client dependencies")
    args = parser.parse_args()
    states, defaults = registry(args.client, args.classpath)
    verify(args.exe.resolve(), states + defaults)
    verify_replacements(args.exe.resolve(), defaults)
