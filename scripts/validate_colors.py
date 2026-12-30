"""Compare unshaded CLI exports to local vanilla colors on generated chunks."""
from functools import lru_cache
import io
import re
from zipfile import ZipFile

import nbtlib as n
import numpy as np
from PIL import Image

from benchmark_sites import append
from validate_anvil import REGION
from validate_scripts import run


def parse_state(state):
    match = re.fullmatch(r"Block\{minecraft:([^}]+)\}(?:\[([^]]+)\])?", state)
    assert match, state
    name, properties = match.groups()
    props = dict(pair.split("=") for pair in properties.split(",")) if properties else {}
    return name, props


def texture(name, props):
    if name.endswith(("_concrete_stairs", "_concrete_slab")):
        return name.rsplit("_", 1)[0]
    if name == "brittle_ice":
        return name + "_" + props["age"]
    if name == "icicle":
        return name + "_" + props["thickness"]
    if name == "calcite_pillar":
        return name + ("_top" if props["axis"] == "y" else "_side")
    if name in ("ice_crystal", "chiseled_packed_ice", "chiseled_soulshale"):
        return name
    for base in ("snow_brick", "packed_ice_brick", "polished_calcite_brick", "polished_calcite", "calcite"):
        full = base + "s" if base.endswith("brick") else base
        if name == full or name in (base + suffix for suffix in ("_stairs", "_slab", "_wall")):
            return full
    return None


def check(root, exe, client, version):
    """The Java height fixture places a registered state in each column."""
    src, png = root / "input", root / "map.png"
    original = (src / REGION).read_bytes()
    run(exe, "-m", "image", "-w", src, "-o", png, "--render-shade", "false",
        "--render-water-shade", "false", "--render-height-shade", "false")
    assert (src / REGION).read_bytes() == original
    rows = (root / "expected.tsv").read_text(encoding="utf-8").splitlines()
    seen = set()
    checked = 0
    with ZipFile(client) as jar, Image.open(png) as image:
        @lru_cache(maxsize=None)
        def average(block):
            data = jar.read(f"assets/minecraft/textures/block/{block}.png")
            with Image.open(io.BytesIO(data)) as raw:
                rgba = np.asarray(raw.convert("RGBA"))
                rgb = rgba[rgba[:, :, 3] != 0, :3]
                return tuple(int(v) for v in rgb.mean(axis=0)) + (255,)

        pixels = image.convert("RGBA")
        for index, row in enumerate(rows):
            state = row.split("\t")[1]
            name, props = parse_state(state)
            block = texture(name, props)
            if block is None:
                continue
            slot, column = divmod(index, 256)
            pos = (slot % 32 * 16 + column % 16, slot // 32 * 16 + column // 16)
            actual = pixels.getpixel(pos)
            assert actual == average(block), (state, pos, actual, average(block))
            seen.add(name)
            checked += 1
    assert len(seen) == (33 if version == "26.3" else 58), len(seen)
    print(f"Matched {checked:,} unshaded map pixels across {len(seen)} block types")


def render_region(root, exe, label, data):
    src, png = root / label, root / (label + ".png")
    (src / REGION).parent.mkdir(parents=True)
    (src / REGION).write_bytes(data)
    run(exe, "-m", "image", "-w", src, "-o", png, "--render-shade", "false")
    assert (src / REGION).read_bytes() == data
    with Image.open(png) as image:
        return image.convert("RGBA")


def check_defaults(root, exe, version):
    """A string palette must render exactly like the game's explicit defaults."""
    states = [parse_state(line) for line in (root / "defaults.txt").read_text(encoding="utf-8").splitlines()]
    assert len(states) == (1286 if version == 5023 else 1311)

    def palette_entry(name, props, compact):
        key = n.String("minecraft:" + name)
        if compact:
            return key
        if not props:
            return n.Compound({"": key})
        return n.Compound(id=key, properties=n.Compound({k: n.String(v) for k, v in props.items()}))

    def render(compact):
        data = bytearray(8192)
        # Each X coordinate indexes a different block in all 256 rows.
        packed = n.LongArray([0xfedcba9876543210 - (1 << 64)] * 256)
        for start in range(0, len(states), 16):
            slot = start // 16
            entries = states[start:start + 16]
            entries += [("air", {})] * (16 - len(entries))
            palette = n.List([palette_entry(name, props, compact) for name, props in entries])
            blocks = n.Compound(palette=palette, data=packed)
            biomes = n.Compound(palette=n.List([n.String("minecraft:plains")]))
            section = n.Compound(Y=n.Byte(0), block_states=blocks, biomes=biomes)
            key = "status" if version >= 5116 else "Status"
            chunk = n.File({"DataVersion": n.Int(version), "xPos": n.Int(slot % 32), "zPos": n.Int(slot // 32),
                            "yPos": n.Int(-4), "sections": n.List([section]), key: n.String("minecraft:full")})
            append(data, slot, chunk)
        return render_region(root, exe, "compact" if compact else "explicit", data)

    compact, explicit = render(True), render(False)
    assert compact.size == explicit.size == (512, 16 * ((len(states) + 511) // 512)), explicit.size
    assert explicit.getbbox()
    for i, (name, _) in enumerate(states):
        pos = (i % 512, i // 512 * 16)
        a, b = compact.getpixel(pos), explicit.getpixel(pos)
        assert a == b, (name, pos, a, b)
    assert compact.tobytes() == explicit.tobytes()
    print(f"Matched compact and explicit palettes for all {len(states):,} default block states")


def check_mixed(root, exe):
    """Mixed chunks must match their standalone colors in any storage order."""

    def chunk(x, version, name):
        if version == 1343:
            # Java 2.9 assigns both wool dyes the blue texture. Minecraft
            # 1.12.2 distinguishes light blue (3) from blue (11).
            dye = {"light_blue_wool": 3, "blue_wool": 11}[name]
            packed = np.full(2048, dye | (dye << 4), dtype=np.uint8)
            section = n.Compound(Y=n.Byte(0), Blocks=n.ByteArray([35] * 4096),
                                 Data=n.ByteArray(packed.view(np.int8)))
            level = n.Compound(xPos=n.Int(x), zPos=n.Int(0), Sections=n.List([section]))
            return n.File(dict(DataVersion=n.Int(version), Level=level))
        states = n.Compound(palette=n.List([n.String("minecraft:" + name)]))
        biome = "ice_caves" if version >= 5122 else "plains"
        biomes = n.Compound(palette=n.List([n.String("minecraft:" + biome)]))
        section = n.Compound(Y=n.Byte(0), block_states=states, biomes=biomes)
        key = "status" if version >= 5116 else "Status"
        return n.File({"DataVersion": n.Int(version), "xPos": n.Int(x), "zPos": n.Int(0),
                       "yPos": n.Int(-4), "sections": n.List([section]), key: n.String("minecraft:full")})

    def render(label, chunks, reverse=False):
        data = bytearray(8192)
        slots = list(enumerate(chunks))
        for x, (version, name) in reversed(slots) if reverse else slots:
            append(data, x, chunk(x, version, name))
        image = render_region(root, exe, label, data)
        return [image.getpixel((x * 16 + 7, 7)) for x, _ in slots]

    controls = [
        ((1343, "light_blue_wool"), (58, 175, 217, 255)),
        ((1343, "blue_wool"), (53, 57, 157, 255)),
        ((5023, "blue_concrete_slab"), (44, 46, 143, 255)),
        ((5141, "chiseled_soulshale"), (33, 78, 78, 255)),
        ((5141, "grass_block"), (73, 103, 86, 255)),
    ]
    cases, expected = zip(*controls, strict=True)
    for i, (case, color) in enumerate(controls):
        actual = render(f"control-{i}", [case])[0]
        assert actual == color, (case, actual, color)
    for i in range(len(cases)):
        rotated = cases[i:] + cases[:i]
        for reverse in (False, True):
            pixels = render(f"mixed-{i}-{reverse}", rotated, reverse)
            assert tuple(pixels) == expected[i:] + expected[:i], (i, reverse, pixels, expected)
    print(f"Matched {len(cases)} standalone map colors in all {2 * len(cases)} mixed region layouts")
