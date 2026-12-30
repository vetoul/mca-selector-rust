"""Compare all pre-flattening block colors on a generated 1.12.2 map.

Supply the Java 2.9 checkout, minecraft-data's pc/common/legacy.json and
a local 1.12.2 client JAR. The game assets stay inside the local archive.
"""
import argparse
from contextlib import closing
from functools import lru_cache
import hashlib
import io
import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from zipfile import ZipFile

import nbtlib as n
import numpy as np
from PIL import Image

from benchmark_sites import append
from validate_anvil import REGION
from validate_legacy_states import checked
from validate_scripts import run


def sample():
    """One column per ID/metadata pair, then repeat with the Add bit set."""
    buf = bytearray(8192)
    for slot in range(32):
        ids = np.repeat(np.arange(16, dtype='uint8') + slot % 16 * 16, 16)
        # Each byte stores an even X in the low nibble and the next X above it.
        data = np.array([x | ((x + 1) << 4) for x in range(0, 16, 2)], dtype='uint8')
        section = n.Compound(Y=n.Byte(3), Blocks=n.ByteArray(np.tile(ids, 16).view('int8')),
                             Data=n.ByteArray(np.tile(data, 256).view('int8')))
        if slot >= 16:
            section['Add'] = n.ByteArray([17] * 2048)
        level = n.Compound(xPos=n.Int(slot), zPos=n.Int(0), Sections=n.List([section]),
                           Biomes=n.ByteArray([1] * 256), TerrainPopulated=n.Byte(1),
                           HeightMap=n.IntArray([64] * 256))
        append(buf, slot, n.File({'Level': level, 'DataVersion': n.Int(1343)}))
    return bytes(buf)


def render(cmd, world, png, cache):
    cache.mkdir(exist_ok=True)
    os.environ.update(APPDATA=str(cache), LOCALAPPDATA=str(cache))
    scope = png.with_suffix('.csv')
    scope.write_text(''.join(f'0;0;{x};0\n' for x in range(32)), encoding='utf8')
    run(*cmd, '-m', 'image', '-s', scope, '-w', world, '-o', png, '--render-shade', 'false',
        '--render-water-shade', 'false', '--render-height-shade', 'false', '--process-threads', '1')
    with Image.open(png) as image:
        pixels = np.array(image.convert('RGBA'))
        assert pixels.shape == (16, 512, 4), pixels.shape
        # Arrange columns as [block ID, metadata, RGBA].
        return pixels.reshape(16, 32, 16, 4).transpose(1, 0, 2, 3).reshape(512, 16, 4)


def wood_colors(jar, registry, texture):
    """Resolve all six species by name, independently of numeric block order."""
    def face(model, side):
        model = json.loads(jar.read(f'assets/minecraft/models/block/{model}.json'))
        return texture(model['textures'][side].removeprefix('blocks/'))

    result = {}
    for wood in ('oak', 'spruce', 'birch', 'jungle', 'acacia', 'dark_oak'):
        plank = face(wood + '_planks', 'all')
        bark = face(wood + '_log', 'side')
        end = face(wood + '_log', 'end')
        prefix = 'minecraft:' + wood + '_'
        before = len(result)
        for key, state in registry.items():
            if not state.startswith(prefix):
                continue
            kind, _, props = state[len(prefix):].partition('[')
            if kind in ('planks', 'fence', 'fence_gate', 'stairs', 'slab'):
                color = plank
            elif kind in ('log', 'wood'):
                color = end if 'axis=y' in props else bark
            else:
                continue
            result[tuple(map(int, key.split(':')))] = color
        assert len(result) - before == 33, wood
    return result


def colors(args):
    source = args.checkout / 'src/main/resources/mapping/java_1_9/colors.csv'
    rows = checked(source, '90d6b006ab01d4095418fc297255d3440e7d528e').splitlines()
    known = {(int(i), int(m)) for i, m, _ in (row.split(';') for row in rows)}
    registry = json.loads(checked(args.registry, 'ec4c09040d3554643962e57b851ba6dc19d9aca2'))['blocks']
    registered = {tuple(map(int, key.split(':'))) for key in registry}
    missing = registered - known
    assert len(registered) == 1682 and len(missing) == 161
    assert hashlib.sha1(args.client.read_bytes()).hexdigest() == '0f275bc1547d01fa5f56ba34bdc87d981ee12daf'
    with ZipFile(args.client) as jar:
        @lru_cache(maxsize=None)
        def texture(name):
            data = jar.read(f'assets/minecraft/textures/blocks/{name}.png')
            with Image.open(io.BytesIO(data)) as image:
                px = np.asarray(image.convert('RGBA'))
                return tuple(int(v) for v in px[px[:, :, 3] != 0, :3].mean(axis=0)) + (255,)

        # Derive the expected top color from the game for all nine families.
        names = {35: 'wool_colored', 95: 'glass', 159: 'hardened_clay_stained',
                 160: 'glass_pane_top', 171: 'wool_colored', 222: 'shulker_top',
                 238: 'glazed_terracotta', 251: 'concrete', 252: 'concrete_powder'}
        dyed = {(i, m): texture(names[i] + '_light_blue') for i, m in registered
                if i in names and (m == 3 or i in (222, 238))}
        assert len(dyed) == 17
        special = {(200, 5): texture('chorus_flower_dead')}
        for i, cap in ((99, 'brown'), (100, 'red')):
            special[i, 0] = texture('mushroom_block_inside')
            special[i, 14] = texture('mushroom_block_skin_' + cap)
            special[i, 15] = texture('mushroom_block_skin_stem')
        for axis in (4, 8):
            special[216, axis] = texture('bone_block_side')
        assert special.keys() <= missing
        return missing, special, dyed, wood_colors(jar, registry, texture)


def cached_views(cache):
    db = cache / 'MCA Selector/tiles.sqlite'
    with closing(sqlite3.connect(db.as_uri() + '?mode=ro', uri=True)) as conn:
        return set(conn.execute('SELECT world FROM tiles WHERE x=0 AND z=0'))


def verify(root, args):
    missing, special, dyed, wood = colors(args)
    src = root / 'world'
    (src / REGION).parent.mkdir(parents=True)
    original = sample()
    (src / REGION).write_bytes(original)
    cache = root / 'rust-cache'
    java = ['java']
    if args.javafx:
        java.extend(['--module-path', args.javafx, '--add-modules', 'javafx.controls,javafx.swing'])
    java.extend(['-jar', args.jar.resolve()])
    reference = render(java, src, root / 'java.png', root / 'java-cache')
    if args.baseline:
        old = render([args.baseline.resolve()], src, root / 'old.png', cache)
        old_keys = cached_views(cache)
        assert len(old_keys) == 1
    cmd = [args.exe.resolve()]
    current = render(cmd, src, root / 'surface.png', cache)
    if args.baseline:
        assert cached_views(cache) - old_keys, 'old color cache reused'
    warm = render(cmd, src, root / 'warm.png', cache)
    assert np.array_equal(current, warm)
    for i, y in enumerate((63, 48, 64, 47, 52, 61, 63, 47, 48, 64)):
        layer = render([*cmd, '--render-layer-only', '--render-height', str(y)],
                       src, root / f'layer-{i}.png', cache)
        if 48 <= y <= 63:
            assert np.array_equal(layer, current), y
        else:
            assert not layer.any(), y
    # The two halves share low bytes. The second half uses modded IDs
    # 256..511, which should never inherit vanilla colors or transparency.
    assert np.all(current[256:] == (0, 0, 0, 255))
    for block in (0, 166, 217):
        assert np.all(current[block] == (0, 0, 0, 0))
    expected = reference[:256].copy()
    for key in missing:
        block, data = key
        assert tuple(reference[key]) == (0, 0, 0, 255)
        # Preserve the material when a bit changes power or occupancy.
        # Legacy quartz 6 and 10 decode to plain quartz in the game.
        if block == 26:
            base = data & ~4
        elif block == 43:
            base = data & 7
        else:
            base = 0
        expected[key] = special.get(key, reference[block, base])
        assert expected[key][:3].any(), key
    for key, rgba in dyed.items():
        expected[key] = rgba
    # Sixteen powered gates were absent from the reference. Their unpowered
    # variants had the wrong species, so copying that base color was insufficient.
    inherited = expected.copy()
    for key, rgba in wood.items():
        expected[key] = rgba
    wood_fixes = {key for key in wood if tuple(inherited[key]) != wood[key]}
    assert len(wood_fixes) == 42 and len(wood_fixes & missing) == 16
    assert np.count_nonzero(np.any(expected != reference[:256], axis=2)) == 204
    diff = np.argwhere(np.any(current[:256] != expected, axis=2))
    assert not len(diff), [(i, m, current[i, m], expected[i, m]) for i, m in diff[:10]]
    if args.baseline:
        changed = {tuple(k) for k in np.argwhere(np.any(old != current, axis=2))}
        transparent = {(i, m) for i in (0, 166, 217) for m in range(1, 16)}
        if np.array_equal(old[:256], inherited):
            assert changed == wood_fixes
            print('Exactly 42 wood pixels changed from the baseline')
        else:
            assert all(tuple(old[key]) == (0, 0, 0, 255) for key in missing)
            assert changed == missing | dyed.keys() | transparent | wood_fixes
            print('Exactly 249 pixels changed from the baseline, including 45 transparency fixes')
    assert (src / REGION).read_bytes() == original
    print('Verified 161 missing colors, 17 light blue variants, 3892 Java controls and 4096 extended IDs')
    print('Verified 198 wood states and 81920 layer pixels')
    print('Warm export matched and all generated input bytes stayed unchanged')
    if args.baseline:
        print('Verified upgrade from an older populated SQLite tile cache')


def main():
    if not __debug__:
        raise RuntimeError('Run with assertions enabled')
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ('exe', 'checkout', 'registry', 'client', 'jar'):
        parser.add_argument(arg, type=Path)
    parser.add_argument('--javafx', help='JavaFX module path')
    parser.add_argument('--baseline', type=Path, help='Rust CLI before the wood or initial numeric color corrections')
    args = parser.parse_args()
    with TemporaryDirectory(prefix='numeric-map-') as temp:
        verify(Path(temp).resolve(), args)


if __name__ == '__main__':
    main()
