"""Check map export and explicit cache warming while another SQLite writer is active.

Use a packaged CLI with the fixture dependencies from benchmark_images.py.
By default all tests use generated terrain in disposable profiles. Add
--sample PATH to include a copy of MCWorldLib's New World sample. See
validate_mcworldlib.py for the pinned version, license and source.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
from threading import Barrier
from time import perf_counter

from benchmark_images import FLAGS, cache as cache_rows, digest, environment, generate, snapshot
from validate_anvil import parse, records
from validate_layer_filters import coordinates
from validate_mcworldlib import sample


def run(home, command):
    start = perf_counter()
    result = subprocess.run(command, capture_output=True, timeout=45, cwd=home,
                            env=environment(home), creationflags=FLAGS)
    return result, 1000 * (perf_counter() - start)


def first_view(root, cli, reference):
    world, selection, regions = generate(root, reference, 2, False)
    original = snapshot(world), digest(selection)
    result, _ = run(root, [cli, "-m", "select", "-w", world, "--process-threads", "2",
                           "-q", "InhabitedTime < 1200 AND Status = full", "-o", root / "filter.csv"])
    assert result.returncode == 0, result.stderr
    cache = root / "MCA Selector/tiles.sqlite"

    def render(exe, label, scale):
        out = root / f"{label}-{scale}.png"
        result, ms = run(root, [exe, "-m", "image", "-w", world, "-s", selection,
                                "--process-threads", "4", "--blocks-per-pixel", str(scale), "-o", out])
        assert result.returncode == 0, result.stderr
        return digest(out), ms

    with closing(sqlite3.connect(cache.as_uri() + "?mode=rw", uri=True)) as db:
        def tables():
            return {r[0] for r in db.execute("SELECT name FROM sqlite_schema WHERE type='table'")}

        assert tables() == {"coordinate_checks"}
        saved = db.execute("SELECT * FROM coordinate_checks ORDER BY id").fetchall()
        assert len(saved) == len(regions)
        db.execute("BEGIN IMMEDIATE")
        try:
            results = {s: render(cli, "first", s) for s in (1, 16)}
        finally:
            db.rollback()
        assert tables() == {"coordinate_checks"}
        assert db.execute("SELECT * FROM coordinate_checks ORDER BY id").fetchall() == saved
        for scale, table in [(1, "tiles"), (16, "previews")]:
            actual, ms = results[scale]
            assert render(cli, "retry", scale)[0] == actual
            assert set(db.execute(f"SELECT x,z FROM {table}")) == regions.keys()
            with db:
                db.execute(f"DELETE FROM {table}")
            assert render(reference, "unlocked", scale)[0] == actual
            print(f"First view at scale {scale} matched with no tile tables in {ms:.2f} ms")
        assert db.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
    assert original == (snapshot(world), digest(selection))


def check(root, cli, reference):
    world, selection, regions = generate(root, reference, 2, False)
    original = snapshot(world), digest(selection)
    common = ["-w", world, "-s", selection, "--process-threads", "4", "--write-threads", "1"]
    overlay = ["--overlay-type", "InhabitedTime", "--overlay-min-value", "0", "--overlay-max-value", "12000"]

    def export(exe, label, scale, tinted):
        out = root / f"{label}-{scale}-{int(tinted)}.png"
        cmd = [exe, "-m", "image", *common, "-o", out, "--blocks-per-pixel", str(scale)]
        result, ms = run(root, cmd + (overlay if tinted else []))
        assert result.returncode == 0, (label, result.stderr[-480:])
        assert original == (snapshot(world), digest(selection))
        return digest(out), ms

    for scale in (1, 2, 4, 8, 16):
        expected = [export(reference, "reference", scale, t)[0] for t in (False, True)]
        assert expected[0] != expected[1]
        table = "tiles" if scale < 8 else "previews"
        cache = root / "MCA Selector/tiles.sqlite"
        with closing(sqlite3.connect(cache.as_uri() + "?mode=rw", uri=True)) as db:
            assert db.execute("PRAGMA journal_mode").fetchone() == ("wal",)
            tables = {r[0] for r in db.execute("SELECT name FROM sqlite_schema WHERE type='table'")}
            with db:
                db.execute(f"DELETE FROM {table}")
                if "coordinate_checks" in tables:
                    db.execute("DELETE FROM coordinate_checks")
            db.execute("BEGIN IMMEDIATE")
            try:
                for tinted in (False, True):
                    actual, ms = export(cli, "busy", scale, tinted)
                    assert actual == expected[tinted]
                    print(f"Scale {scale}, overlay {tinted}, locked export matched in {ms:.2f} ms")
                if scale == 1:
                    result, ms = run(root, [cli, "-m", "cache", *common])
                    assert result.returncode and b"database is locked" in result.stderr, result
                    print(f"Four-worker warm-up reported the lock after {ms:.2f} ms")
            finally:
                db.rollback()
            assert not db.execute(f"SELECT 1 FROM {table}").fetchone()
            if "coordinate_checks" in tables:
                assert not db.execute("SELECT 1 FROM coordinate_checks").fetchone()

            if scale == 1:
                result, _ = run(root, [cli, "-m", "cache", *common])
                assert result.returncode == 0, result.stderr
                assert db.execute("SELECT count(*) FROM tiles").fetchone() == (len(regions),)
            assert export(cli, "refill", scale, False)[0] == expected[0]
            assert set(db.execute(f"SELECT x,z FROM {table}")) == regions.keys()
            db.execute("BEGIN IMMEDIATE")
            try:
                db.execute(f"UPDATE {table} SET data=x'ff'")
                assert export(cli, "uncommitted", scale, True)[0] == expected[1]
            finally:
                db.rollback()
            assert db.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
    assert original == (snapshot(world), digest(selection))
    print("Verified 10 locked misses, five refills, five isolated reads and explicit warming.")


def expected_hits(world, accepts):
    hits = set()
    for path in (world / "region").glob("*.mca"):
        for _, _, raw in records(path):
            root = parse(raw)
            chunk = root.get("Level", root)
            if chunk.get("Status") not in ("full", "minecraft:full"):
                continue
            ticks = int(chunk["InhabitedTime"])
            if accepts(ticks):
                hits.add((int(chunk["xPos"]), int(chunk["zPos"])))
    assert hits
    return hits


def race(root, cli, reference, sample_path=None):
    """Race two map exports, a filter and an explicit cache fill on one profile."""
    if sample_path:
        world = root / "sample"
        sample(sample_path, world)
        regions = dict.fromkeys(tuple(map(int, p.name.split(".")[1:3]))
                                for p in (world / "region").glob("*.mca"))
        selection = root / "scope.csv"
        selection.write_text("".join(f"{x};{z}\n" for x, z in sorted(regions)), encoding="ascii")
        expected = expected_hits(world, lambda ticks: ticks > 0)
        query = "InhabitedTime > 0 AND Status = full"
    else:
        world, selection, regions = generate(root, reference, 4, True)
        expected = expected_hits(world, lambda ticks: ticks < 1200)
        query = "InhabitedTime < 1200 AND Status = full"
    original = snapshot(world), digest(selection)

    def launch(home, exe, mode, label, barrier=None):
        args = [exe, "-m", mode, "-w", world, "--process-threads", "1", "--write-threads", "1"]
        if mode == "select":
            out = home / f"{label}.csv"
            args += ["-q", query, "-o", out]
        else:
            args += ["-s", selection]
            if mode == "image":
                out = home / f"{label}.png"
                args += ["-o", out]
        if barrier:
            barrier.wait(timeout=15)
        result, _ = run(home, args)
        assert result.returncode == 0, (label, result.stderr[-480:])
        if mode == "select":
            assert coordinates(out) == expected
        if mode == "image":
            return digest(out)

    base = root / "reference"
    base.mkdir()
    png = launch(base, reference, "image", "map")
    tiles = cache_rows(base, regions)
    with ThreadPoolExecutor(max_workers=4) as pool:
        for i in range(12):
            home = root / str(i)
            home.mkdir()
            # Rotate between new, search-only and populated profiles.
            if i % 3 == 1:
                launch(home, cli, "select", "initial")
            if i % 3 == 2:
                assert launch(home, cli, "image", "initial") == png
            start = Barrier(4)
            jobs = [pool.submit(launch, home, cli, mode, j, start)
                    for j, mode in enumerate(("image", "select", "cache", "image"))]
            assert [job.result() for job in jobs] == [png, None, None, png]
            assert cache_rows(home, regions) == tiles
            launch(home, cli, "select", "after")
            assert launch(home, cli, "image", "after") == png
            assert original == (snapshot(world), digest(selection))
    if sample_path:
        sample(sample_path)
        sample(world)
    print(f"12 four-process runs verified for {world.name}, {len(expected)} hits and {len(tiles)} tiles")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("--previous", type=Path, help="Use this build for the unlocked reference PNGs")
    parser.add_argument("--sample", type=Path, help="Also race processes on a copy of MCWorldLib's pinned New World sample")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Enable assertions")
    cli = args.cli.resolve(strict=True)
    reference = (args.previous or args.cli).resolve(strict=True)
    for case in (first_view, check, race):
        with TemporaryDirectory(prefix="mca-writer-") as tmp:
            case(Path(tmp), cli, reference)
    if args.sample:
        with TemporaryDirectory(prefix="mca-sample-") as tmp:
            race(Path(tmp), cli, reference, args.sample.resolve(strict=True))


if __name__ == "__main__":
    main()
