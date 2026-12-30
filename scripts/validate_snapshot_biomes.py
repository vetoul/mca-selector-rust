"""Check colors across the 1.18 biome registry changes in one generated region."""
import argparse
from contextlib import closing
import hashlib
import json
import os
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

import nbtlib as n
import numpy as np
from PIL import Image

from validate_anvil import parse, records, REGION
from validate_biomes import add_chunk
from validate_legacy_states import checked
from validate_scripts import canonical, rows, run


# SHA-256 of the sorted biome paths joined with LF, without a trailing LF.
# misode/mcmeta summary registries for 21w37a, 21w40a and 21w43a.
REGISTRIES = (
    'e2033468299025780ab6e46fdf5a9c5a84ca33537bcbd38ce262b73c3dad3530',
    'a5d2bf704e95d8a0f46c020bb763039779a8c7dfed9058f06b76b0ab24369bd6',
    'ce241721b575d1f96bc93503a30f8d47a3570a03e0a885790e142997832bc744',
)
BLOCKS = ('grass_block', 'oak_leaves', 'water')


def mappings(checkout):
    base = checkout / 'src/main/resources/mapping'
    numeric = json.loads(checked(base / 'java_1_17/colors_20w45a.json',
                                 'dfecaf26214c66336350262ff738b72d7aefba00'))['tints']
    current = json.loads(checked(base / 'java_1_18/colors_21w37a.json',
                                 '8f5e984bb736e6998255634a87e28b95a85d5448'))
    modern = {key.removeprefix('minecraft:'): value for key, value in current['tints'].items()}
    interim = dict(modern, deep_warm_ocean=numeric['47'])
    peaks = {'lofty_peaks': 'jagged_peaks', 'snowcapped_peaks': 'frozen_peaks'}
    legacy = {}
    names_path = Path(__file__).resolve().parents[1] / 'rust/data/legacy.txt'
    for line in names_path.read_text(encoding='utf8').splitlines():
        if not line.startswith('M '):
            continue
        _, name, key = line.split()
        if name not in ('nether', 'invalid'):
            legacy[name] = numeric[key] if key in numeric else modern[peaks.get(name, name)]
    for names, digest in zip((legacy, interim, modern), REGISTRIES, strict=True):
        assert hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest() == digest
    base_rgb = [current['colors']['minecraft:' + b]['color'] for b in BLOCKS]

    def pixels(tints):
        result = np.empty((16, 16, 4), dtype=np.uint8)
        for i, (color, tint) in enumerate(zip(base_rgb, tints, strict=True)):
            rgb = tuple(a * b >> 8 for a, b in zip(bytes.fromhex(color), bytes.fromhex(tint)))
            result[:, i::3] = (*rgb, 255)
        return result

    return [{k: pixels(v) for k, v in table.items()} for table in (legacy, interim, modern)]


def sample(root, tables):
    raw = bytearray(8192)
    cases = []
    # A four-bit palette index for every X, repeated on each row and layer.
    word = sum((x % 3) << (4 * x) for x in range(16))
    blocks = n.Compound(palette=n.List([n.Compound(Name=n.String('minecraft:' + b)) for b in BLOCKS]),
                        data=n.LongArray([word] * 256))
    for version, index in ((2834, 0), (2837, 0), (2838, 1), (2842, 1), (2844, 2), (2860, 2)):
        # Preserve the release table's forward-compatible spellings and
        # expire retired names at each boundary, including in mixed worlds.
        control = ('windswept_hills', 'mountains', 'deep_warm_ocean')[index]
        for path in sorted(tables[index]) + ['example:mountains', control]:
            name = path if ':' in path else 'minecraft:' + path
            slot = len(cases)
            row = n.Compound(Y=n.Byte(0), block_states=blocks,
                             biomes=n.Compound(palette=n.List([n.String(name)])))
            body = n.Compound(xPos=n.Int(slot % 32), zPos=n.Int(slot // 32),
                              yPos=n.Int(-4), Status=n.String('full'))
            wrapped = version < 2844
            body['Sections' if wrapped else 'sections'] = n.List([row])
            chunk = n.File({'Level': body} if wrapped else body)
            chunk['DataVersion'] = n.Int(version)
            add_chunk(raw, slot, chunk)
            cases.append((version, index, path))
    world = root / 'sample'
    (world / REGION).parent.mkdir(parents=True)
    (world / REGION).write_bytes(raw)
    return world, bytes(raw), cases


def render(cmd, world, scope, cache, png, count):
    cache.mkdir(exist_ok=True)
    os.environ.update(APPDATA=str(cache), LOCALAPPDATA=str(cache))
    run(*cmd, '-m', 'image', '-s', scope, '-w', world, '-o', png, '--render-shade', 'false',
        '--render-water-shade', 'false', '--render-height-shade', 'false', '--process-threads', '1')
    with Image.open(png) as im:
        out = np.asarray(im.convert('RGBA'))
    rows = (count + 31) // 32
    assert out.shape == (rows * 16, 512, 4), out.shape
    chunks = out.reshape(rows, 16, 32, 16, 4).transpose(0, 2, 1, 3, 4).reshape(-1, 16, 16, 4)
    assert not chunks[count:].any()
    return chunks[:count]


def verify_edits(root, cmd, world, scope, cache, cases, tables):
    # Each field crosses both name transitions in a single operation.
    assignments = {
        3: ('mountains', 'windswept_hills', 'windswept_hills'),
        47: ('deep_warm_ocean', 'deep_warm_ocean', 'warm_ocean'),
        134: ('swamp_hills', 'swamp', 'swamp'),
        180: ('snowcapped_peaks', 'frozen_peaks', 'frozen_peaks'),
        181: ('lofty_peaks', 'jagged_peaks', 'jagged_peaks'),
    }
    for key, names in assignments.items():
        dest = root / f'edited-{key}'
        run(*cmd, '-w', world, '-m', 'change', '--fields', f'Biome={key}', '-o', dest)
        before = records(world / REGION)
        after = records(dest / REGION)
        for slot, (old, new, case) in enumerate(zip(before, after, cases, strict=True)):
            version, index, _ = case
            assert old[:2] == new[:2] and old[0] == slot
            doc = parse(old[2])
            sections = doc['Level']['Sections'] if version < 2844 else doc['sections']
            sections[0]['biomes']['palette'][0] = n.String('minecraft:' + names[index])
            assert canonical(doc) == canonical(parse(new[2])), (key, slot)
        csv = root / f'hits-{key}.csv'
        run(*cmd, '-w', dest, '-m', 'select', '-q', f'Biome = {key}', '-o', csv)
        assert rows(csv) == set(range(len(cases))), key
        expected = np.stack([tables[i][names[i]] for _, i, _ in cases])
        painted = render(cmd, dest, scope, cache, root / f'edited-{key}.png', len(cases))
        assert np.array_equal(painted, expected), key
    print(f'Verified {len(cases) * len(assignments)} records, timestamps, selections and edited map colors')


def cached_tiles(cache):
    path = cache / 'MCA Selector/tiles.sqlite'
    with closing(sqlite3.connect(path.as_uri() + '?mode=ro', uri=True)) as db:
        return dict(db.execute('SELECT world, saved FROM tiles WHERE x=0 AND z=0'))


def verify(root, args):
    tables = mappings(args.checkout)
    world, raw, cases = sample(root, tables)
    scope = root / 'scope.csv'
    scope.write_text(''.join(f'0;0;{i%32};{i//32}\n' for i in range(len(cases))), encoding='ascii')
    cache = root / 'rust-cache'
    plains = tables[-1]['plains']
    expected = np.stack([tables[i].get(name, tables[-1].get(name, plains)) for _, i, name in cases])
    previous = np.stack([tables[-1].get(name, plains) for _, _, name in cases])
    differences = np.any(expected != previous, axis=3)
    assert differences.sum() == 14880 and differences.any(axis=(1, 2)).sum() == 80
    old_tiles = {}
    if args.baseline:
        old = render([args.baseline.resolve()], world, scope, cache, root / 'before.png', len(cases))
        assert np.array_equal(old, previous), np.argwhere(np.any(old != previous, axis=(1, 2, 3)))[:10]
        old_tiles = cached_tiles(cache)
        assert len(old_tiles) == 1
    if args.jar:
        java = ['java']
        if args.javafx:
            java.extend(['--module-path', args.javafx, '--add-modules', 'javafx.controls,javafx.swing'])
        java.extend(['-jar', args.jar.resolve()])
        reference = render(java, world, scope, root / 'java-cache', root / 'java.png', len(cases))
        assert np.array_equal(reference, previous)
        print('Java 2.9 reproduced the release table fallback in 80 chunks')
    cmd = [args.exe.resolve()]
    image = render(cmd, world, scope, cache, root / 'after.png', len(cases))
    wrong = np.any(image != expected, axis=3)
    assert not wrong.any(), [(cases[i], image[i, 0, :3].tolist(), expected[i, 0, :3].tolist())
                             for i in np.flatnonzero(wrong.any(axis=(1, 2)))[:3]]
    updated = cached_tiles(cache)
    assert len(updated.keys() - old_tiles.keys()) == 1
    assert np.array_equal(render(cmd, world, scope, cache, root / 'warm.png', len(cases)), image)
    assert cached_tiles(cache) == updated
    print(f'Verified {wrong.size} pixels including 14880 corrections and a warm cache hit')
    verify_edits(root, cmd, world, scope, cache, cases, tables)
    assert (world / REGION).read_bytes() == raw
    print('Generated source bytes preserved')


def main():
    if not __debug__:
        raise RuntimeError('Run with assertions enabled')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('exe', type=Path)
    parser.add_argument('checkout', type=Path)
    parser.add_argument('--baseline', type=Path, help='Rust CLI with the original 1.18 biome table')
    parser.add_argument('--jar', type=Path)
    parser.add_argument('--javafx')
    args = parser.parse_args()
    with TemporaryDirectory(prefix='snapshot-biomes-') as temp:
        verify(Path(temp).resolve(), args)


if __name__ == '__main__':
    main()
