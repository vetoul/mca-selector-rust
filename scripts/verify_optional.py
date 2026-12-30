"""Run the optional Windows release tests in isolated processes.

Use generated worlds only. Requires Python 3.10+, nbtlib, NumPy, a Windows GPU,
a JDK, JavaFX and the original MCA Selector 2.9 JAR. See docs/testing.md.
"""
import argparse
import csv
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from time import perf_counter

import nbtlib

from validate_anvil import parse, records
from validate_mcworldlib import sample


ROOT = Path(__file__).resolve().parents[1]
JAVA_SHA256 = "8e35eaa6a5119ce711b53530c22aaac531332e8fdffda2357d16eb6f52327267"
PAN_TESTS = {"pan_back_and_forth", "pan_and_pinch_on_the_map", "change_activity_range", "redraw_height_views",
             "change_path_range", "change_block_range"}


def generated(path, side, *, terrain=False):
    """Check the fixture identity, the region grid and the input files after testing."""
    level = nbtlib.load(path / "level.dat")
    if level["Data"]["LevelName"] != "Windward Isles" or level["Data"]["DataVersion"] != 3465:
        raise ValueError(f"Expected a generated MCA Selector fixture at {path}")
    coords = range(-side // 2, side // 2)
    expected = {f"r.{x}.{z}.mca" for x in coords for z in coords}
    files = list((path / "region").glob("*.mca"))
    if {p.name for p in files} != expected:
        raise ValueError(f"Expected a {side} by {side} generated region grid at {path}")
    slot, stamp, raw = next(records(path / "region" / "r.0.0.mca"))
    states = parse(raw)["sections"][0]["block_states"]
    if (slot != 0 or int.from_bytes(stamp, "big") != 1700000000
            or len(states["palette"]) != (7 if terrain else 1)):
        raise ValueError(f"Unexpected fixture at {path}, expected terrain={terrain}")
    metadata = {}
    for p in files + [path / "level.dat"]:
        st = p.stat()
        metadata[p] = st.st_size, st.st_mtime_ns
    return metadata


def discover(*, binary=None):
    """Use Cargo's current test targets, optionally limiting the build to one binary."""
    targets = ["--bin", binary] if binary else ["--workspace"]
    cmd = ["cargo", "test", *targets, "--release", "--locked", "--no-run", "--message-format=json"]
    build = subprocess.run(cmd, cwd=ROOT, stdout=subprocess.PIPE, encoding="utf-8")
    tests = {}
    for line in build.stdout.splitlines():
        event = json.loads(line)
        if event["reason"] == "compiler-message" and build.returncode:
            print(event["message"]["rendered"])
        if (event["reason"] != "compiler-artifact" or not event["profile"]["test"]
                or not event["executable"]):
            continue
        exe = Path(event["executable"])
        target = event["target"]["name"]
        names = subprocess.check_output([exe, "--ignored", "--list", "--format", "terse"],
                                        cwd=ROOT / "rust", encoding="utf-8", timeout=60)
        for row in names.splitlines():
            if row.endswith(": test"):
                name = row.removesuffix(": test")
                key = f"{target}::{name}"
                if key in tests:
                    raise ValueError(f"Ambiguous test {key}")
                tests[key] = exe, name
    build.check_returncode()
    if not tests:
        raise RuntimeError("No ignored tests discovered")
    return tests


def run_test(exe, name, base, log):
    # GPUI owns the thread and process event loop. Isolate caches and preferences too.
    with TemporaryDirectory(prefix="MCA optional ") as temp, log.open("xb") as output:
        env = dict(base, APPDATA=temp, LOCALAPPDATA=temp)
        cmd = [exe, "--ignored", "--exact", name, "--test-threads=1", "--nocapture"]
        try:
            result = subprocess.run(cmd, env=env, cwd=ROOT / "rust", stdout=output,
                                    stderr=subprocess.STDOUT, timeout=900)
        except subprocess.TimeoutExpired:
            return "timeout"
    if result.returncode:
        return f"exit {result.returncode}"
    if b"test result: ok. 1 passed; 0 failed;" not in log.read_bytes():
        return "missing test result"
    return "passed"


def verify(args):
    for world in (args.terrain, args.scale, args.entities):
        if args.output.resolve().is_relative_to(world.resolve(strict=True)):
            raise ValueError(f"Keep test logs outside {world}")
    if args.output.exists():
        raise FileExistsError(args.output)
    if sha256(args.jar.read_bytes()).hexdigest() != JAVA_SHA256:
        raise ValueError("Expected the original MCA Selector 2.9 release JAR")
    modules = os.pathsep.join(str(Path(p).resolve(strict=True)) for p in args.javafx.split(os.pathsep))
    scale = generated(args.scale, 64)
    terrain = generated(args.terrain, 12, terrain=True)
    tests = discover()
    if args.only:
        for pattern in args.only:
            if not pattern or not any(pattern in key for key in tests):
                raise ValueError(f"No optional tests match --only {pattern!r}")
        tests = {key: case for key, case in tests.items() if any(s in key for s in args.only)}
    args.output.mkdir(parents=True, exist_ok=False)
    print(f"Found {len(tests)} optional tests", flush=True)
    failed = skipped = 0
    with TemporaryDirectory(prefix="MCA entities ") as temp, \
            (args.output / "results.csv").open("x", newline="", encoding="utf-8") as results:
        sample(args.entities, Path(temp))
        env = {key: val for key, val in os.environ.items()
               if not key.startswith("MCA_")}
        env.update(MCA_SELECTOR_REFERENCE_JAR=str(args.jar.resolve()), MCA_SELECTOR_JAVAFX_PATH=modules,
                   MCA_SELECTOR_ENTITY_FIXTURE=temp, MCA_SELECTOR_SCALE_FIXTURE=str(args.scale.resolve()),
                   MCA_BENCHMARK_ROOT=str(args.scale.resolve()), RAYON_NUM_THREADS=str(args.threads))
        writer = csv.writer(results)
        writer.writerow(["target_and_test", "result", "seconds", "log"])
        for number, (key, (exe, name)) in enumerate(sorted(tests.items()), start=1):
            bench = args.terrain if name.split("::")[-1] in PAN_TESTS else args.scale
            env["MCA_SELECTOR_BENCH_WORLD"] = str(bench.resolve())
            log = args.output / f"{number:03}.log"
            print(f"[{number}/{len(tests)}] {key}", flush=True)
            start = perf_counter()
            if name.split("::")[-1] == "live_release_check" and not args.live:
                status = "skipped live request"
                skipped += 1
            else:
                status = run_test(exe, name, env, log)
                failed += status != "passed"
            writer.writerow([key, status, round(perf_counter() - start, 3), log.name if log.exists() else ""])
            results.flush()
            if status != "passed":
                print(f"{key} {status}", flush=True)
    if scale != generated(args.scale, 64) or terrain != generated(args.terrain, 12, terrain=True):
        raise RuntimeError("Generated input sizes or modification times changed")
    print(f"{len(tests) - failed - skipped} passed, {skipped} skipped, {failed} failed")
    if failed:
        raise SystemExit(1)


if __name__ == "__main__":
    if os.name != "nt":
        raise SystemExit("Run on a Windows desktop to include the native tests")
    if not __debug__:
        raise RuntimeError("Keep Python assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="New directory for logs and results.csv")
    parser.add_argument("--scale", type=Path, required=True, help="Generated --side 64 world")
    parser.add_argument("--terrain", type=Path, required=True, help="Generated --side 12 --terrain world")
    parser.add_argument("--entities", type=Path, required=True, help="Pinned MCWorldLib New World")
    parser.add_argument("--jar", type=Path, required=True, help="Trusted MCA Selector 2.9 JAR")
    parser.add_argument("--javafx", required=True, help="Trusted JavaFX module path")
    parser.add_argument("--threads", type=int, default=12)
    parser.add_argument("--live", action="store_true", help="Include the anonymous GitHub release check")
    parser.add_argument("--only", action="append", help="Run tests containing this substring, repeatable")
    options = parser.parse_args()
    if not 1 <= options.threads <= 128:
        parser.error("Use 1–128 worker threads")
    verify(options)
