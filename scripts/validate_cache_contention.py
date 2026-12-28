"""Check map export and explicit cache warming while another SQLite writer is active.

Use a packaged CLI with the fixture dependencies from benchmark_images.py.
All writes go to disposable generated terrain, outputs and application data.
"""
import argparse
from contextlib import closing
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
from time import perf_counter

from benchmark_images import FLAGS, digest, environment, generate, snapshot


def run(home, command):
    start = perf_counter()
    result = subprocess.run(command, capture_output=True, timeout=45, cwd=home,
                            env=environment(home), creationflags=FLAGS)
    return result, 1000 * (perf_counter() - start)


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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("--previous", type=Path, help="Use this build for the unlocked reference PNGs")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Enable assertions")
    with TemporaryDirectory(prefix="mca-writer-") as tmp:
        check(Path(tmp), args.cli.resolve(strict=True), (args.previous or args.cli).resolve(strict=True))


if __name__ == "__main__":
    main()
