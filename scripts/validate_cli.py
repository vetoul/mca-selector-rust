"""Check Java 2.9 CLI names and catalog output against the Windows package.

Use only a trusted Java jar and module path. All exports go to a temporary
directory, including Java's updateResources operation.
"""
import argparse
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory


def check_options(exe, checkout):
    src = checkout / "src/main/java/net/querz/mcaselector/cli/ParamExecutor.java"
    definitions = src.read_text(encoding="utf8")
    help_text = subprocess.check_output([exe, "--help"], encoding="utf8", timeout=30)
    flags = set(re.findall(r'\.longOpt\("([^"]+)"\)', definitions))
    short = set(re.findall(r'Option\.builder\("([a-z])"\)\s*\.longOpt\("([a-z-]+)"\)', definitions))
    modes = set(re.findall(r'case "([^"]+)" ->', definitions))
    assert (len(flags), len(short), len(modes)) == (45, 9, 10), "Expected MCA Selector 2.9"
    exposed = set(re.findall(r"^ +(?:-\w, )?--([\w-]+)", help_text, re.M))
    exposed.update(re.findall(r"\[alias: --([\w-]+)\]", help_text))
    shortcuts = set(re.findall(r"^ +-(\w), --([\w-]+)", help_text, re.M))
    operations = set(re.findall(r"^ +\- ([\w-]+):", help_text, re.M))
    assert flags <= exposed, flags - exposed
    assert short <= shortcuts, short - shortcuts
    assert modes <= operations, modes - operations
    print(f"Found {len(flags)} long options, {len(short)} short options and {len(modes)} modes")


def check_catalogs(exe, jar, javafx, root):
    rust = [exe]
    java = ["java", "-Dfile.encoding=UTF-8", "-Dstdout.encoding=UTF-8",
            "--module-path", javafx, "--add-modules", "javafx.controls", "-jar", jar]

    def run(program, *args):
        return subprocess.check_output([*program, "-m", *args], cwd=root,
                                       encoding="utf8", timeout=30).splitlines()

    keys = run(java, "printTranslationKeys")
    assert len(set(keys)) == len(keys) == 216
    assert keys == run(rust, "printTranslationKeys")
    assert run(java, "printMissingTranslations") == run(rust, "printMissingTranslations") == []
    original = root / "src/main/resources/lang"
    original.mkdir(parents=True)
    copy = root / "exported languages"
    update = ["printTranslation", "--locale", "updateResources"]
    run(java, *update)
    run(rust, *update, "-o", copy)
    names = {p.name for p in original.iterdir()}
    assert len(names) == 19 and names == {p.name for p in copy.iterdir()}
    for name in sorted(names):
        args = ["printTranslation", "--locale", Path(name).stem]
        expected = run(java, *args)
        assert len(expected) == len(keys) and expected == run(rust, *args), name
        for folder in (original, copy):
            assert expected == (folder / name).read_text(encoding="utf8").splitlines(), name
    print(f"Matched keys, missing entries, {len(names) * len(keys):,} translations and both exports")


def check_activity(exe, scale, root):
    """Read a generated 64 by 64 fixture. Each query uses a fresh process."""
    import os
    import sqlite3
    from contextlib import closing
    from time import perf_counter

    import numpy as np
    from verify_optional import generated

    before = generated(scale, 64)
    # Independently calculate every slot from the fixture's world coordinates.
    # Broadcasting keeps only one row and one column of coordinates in memory.
    x = np.arange(-1024, 1024, dtype=np.int32)
    z = x[:, None]
    ticks = (193 * x + 317 * z) % 12000
    env = dict(os.environ, APPDATA=str(root), LOCALAPPDATA=str(root))
    cache = root / "MCA Selector"
    exe_args = [exe, "-m", "select", "-d", "-w", scale, "--process-threads", "4", "--write-threads", "1"]

    def query(expr, expected, reused):
        output = root / "selection.csv"
        start = perf_counter()
        subprocess.run([*exe_args, "-q", expr, "-o", output], check=True, timeout=600, env=env)
        elapsed = perf_counter() - start
        log = (cache / "cli.log").read_text(encoding="utf8").splitlines()
        stats = next(line for line in reversed(log) if "verified_coordinate_regions=" in line)
        assert stats.endswith(f"cached_terrain_headers={reused} verified_coordinate_regions={reused}"), stats
        count = int(expected.sum())
        with output.open(encoding="utf-8-sig") as rows:
            for line in rows:
                fields = list(map(int, line.strip().split(";")))
                assert len(fields) in (2, 4), line
                rx, rz = fields[:2]
                assert -32 <= rx < 32 and -32 <= rz < 32, line
                if len(fields) == 2:
                    # Complete regions use one line instead of 1,024 chunk lines.
                    left, top = (rx + 32) * 32, (rz + 32) * 32
                    region = expected[top:top+32, left:left+32]
                    assert region.all(), line
                    region[:] = False
                else:
                    cx, cz = fields[2:]
                    assert (cx // 32, cz // 32) == (rx, rz), line
                    assert expected[cz + 1024, cx + 1024], line
                    expected[cz + 1024, cx + 1024] = False
        assert not expected.any(), f"{expr} missing {expected.sum()} chunks"
        output.unlink()
        print(f"{expr} matched {count:,} chunks in {elapsed:.3f}s with {reused:,} cached regions")

    def check_stored_rows():
        db = cache / "tiles.sqlite"
        with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
            activity, stages, versions, updates, lights, heights, total, largest = conn.execute(
                "SELECT count(activity), count(status), count(data_version), count(last_update), count(light), count(y_pos), "
                "sum(length(activity) + length(status) + length(data_version) + length(last_update) + length(light) + length(y_pos)), "
                "max(max(length(activity), length(status), length(data_version), length(last_update), length(light), length(y_pos))) "
                "FROM coordinate_checks"
            ).fetchone()
            counts = (activity, stages, versions, updates, lights, heights)
            assert counts == (4096,) * 6, counts
            # Every fixture region is full and has one version and one yPos, each stored
            # as a signed integer plus the 32-byte layout and payload digest.
            assert conn.execute("SELECT count(*) FROM coordinate_checks WHERE length(data_version)=36 AND length(y_pos)=36").fetchone()[0] == 4096
            # Every chunk in the generated fixture lacks isLightOn. Its
            # effective zero flag takes one byte after the layout digest.
            assert conn.execute("SELECT count(*) FROM coordinate_checks WHERE length(light)=33").fetchone()[0] == 4096
            assert total <= 16 * 1024**2 and largest <= 4096, (total, largest)

    # Each header stores a different timestamp for each of its 1,024
    # slots. A first search reading just one slot per region must not
    # certify any of them for the complete activity scan that follows.
    slots = (x % 32) + (z % 32) * 32
    query("Timestamp = 1700000001 AND InhabitedTime < 1200", (slots == 1) & (ticks < 1200), 0)
    query("InhabitedTime < 1200", ticks < 1200, 0)
    check_stored_rows()
    query("Timestamp >= 1700000500 AND InhabitedTime < 1200", (slots >= 500) & (ticks < 1200), 4096)
    query("!(Timestamp < 1700001000 OR LastUpdate >= 1234667)", (slots >= 1000) & (ticks < 100), 4096)
    query("InhabitedTime >= 11890", ticks >= 11890, 4096)
    query("yPos = -4", np.ones(ticks.shape, dtype=bool), 4096)
    query("yPos != -4", np.zeros(ticks.shape, dtype=bool), 4096)
    query("LightPopulated = 0", np.ones(ticks.shape, dtype=bool), 4096)
    query("LightPopulated != 0", np.zeros(ticks.shape, dtype=bool), 4096)
    query("LastUpdate < 1234667", ticks < 100, 4096)
    query("LastUpdate >= 1246457 AND Status = full AND DataVersion = 3465", ticks >= 11890, 4096)
    # Every generated chunk uses the namespaced spelling. The shared
    # column must distinguish the literal forms across separate launches.
    query("Status = 'minecraft:full'", np.ones(ticks.shape, dtype=bool), 4096)
    query("Status = 'full'", np.zeros(ticks.shape, dtype=bool), 4096)
    query("DataVersion != 3465", np.zeros(ticks.shape, dtype=bool), 4096)
    query("DataVersion >= 3000 AND Status = full AND InhabitedTime < 50", ticks < 50, 4096)
    query("InhabitedTime >= 11890 AND Status = full", ticks >= 11890, 4096)
    query("InhabitedTime < 1200 AND xPos >= -100 AND zPos < 200",
          (ticks < 1200) & (x >= -100) & (z < 200), 4096)
    coords = "xPos >= -32 AND xPos < 68 AND zPos >= -32 AND zPos < 68"

    def square():
        return (x >= -32) & (x < 68) & (z >= -32) & (z < 68)

    query(coords, square(), 4096)
    query("InhabitedTime < 1200", ticks < 1200, 4096)
    # Start a separate cache. A full coordinate scan should also supply
    # all activity values to the next process.
    fresh = root / "coordinate-first"
    fresh.mkdir()
    cache = fresh / "MCA Selector"
    env.update(APPDATA=str(fresh), LOCALAPPDATA=str(fresh))
    query(coords, square(), 0)
    check_stored_rows()
    query("InhabitedTime < 1200", ticks < 1200, 4096)
    query("Status = full AND xPos >= -32 AND xPos < 68 AND zPos >= -32 AND zPos < 68", square(), 4096)
    query("DataVersion = 3465 AND " + coords, square(), 4096)
    query("Timestamp < 1700000222 AND " + coords, square() & (slots < 222), 4096)
    query("LightPopulated = 0 AND " + coords, square(), 4096)
    query("yPos < 0 AND " + coords, square(), 4096)
    query("LastUpdate > 1234567 AND " + coords, square() & (ticks > 0), 4096)
    result = subprocess.run(
        [exe, "-m", "sum", "-d", "-w", scale, "--overlay-type", "LastUpdate",
         "--process-threads", "4", "--write-threads", "1"],
        check=True, timeout=600, env=env, stdout=subprocess.PIPE, text=True,
    )
    expected = int(ticks.sum(dtype=np.int64)) + 1234567 * ticks.size
    assert int(result.stdout.strip()) == expected, result.stdout
    log = (cache / "cli.log").read_text(encoding="utf8").splitlines()
    stats = next(line for line in reversed(log) if "verified_activity_regions=" in line)
    assert stats.endswith("verified_activity_regions=4096"), stats
    print(f"LastUpdate sum {expected} verified across 4,096 cached regions")
    assert before == generated(scale, 64), "Fixture size or timestamp changed"


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("checkout", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("--javafx", required=True, help="absolute JavaFX module path")
    parser.add_argument("--scale", type=Path, help="Also check cross-launch searches on a generated --side 64 world")
    args = parser.parse_args()
    check_options(args.exe.resolve(), args.checkout)
    with TemporaryDirectory(prefix="mca-cli-") as tmp:
        check_catalogs(args.exe.resolve(), args.jar.resolve(), args.javafx, Path(tmp))
    if args.scale:
        with TemporaryDirectory(prefix="mca-activity-") as tmp:
            check_activity(args.exe.resolve(), args.scale.resolve(strict=True), Path(tmp).resolve())
