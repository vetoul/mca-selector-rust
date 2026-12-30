"""Compare hidden Windows map draws from Java 2.9 and Rust on a generated fixture.

Use the release test binary containing desktop::preview_jump. Compare with a
second Rust build, Java 2.9 or both. Java requires a JDK and a trusted JAR.
No original Minecraft saves are needed.
"""
import argparse
from contextlib import ExitStack
import csv
from hashlib import file_digest
from itertools import permutations
from math import ceil
import os
from pathlib import Path
import re
from statistics import median
import subprocess
from tempfile import TemporaryDirectory

from benchmark_import import java_runtime
from benchmark_process import measure_process


def fingerprint(root):
    def digest(path):
        with path.open("rb") as stream:
            return file_digest(stream, "sha256").digest()

    return {path.relative_to(root): digest(path) for path in root.rglob("*") if path.is_file()}


def first_trip_stops(output, total_ms):
    """Both renderers truncate each separate interval to whole microseconds."""
    # The Rust test uses a micro sign. Windows consoles can decode it differently.
    row = re.search(r"^First trip by stop \([^\r\n)]*\) \[([0-9, ]+)\]$", output, re.M)
    if not row:
        raise ValueError("Missing first trip timings. Use a test build with per-stop output.")
    stops = [int(us) for us in row[1].split(",")]
    # The printed trip total is rounded separately to the nearest microsecond.
    if len(stops) != 13 or not 0 <= round(total_ms * 1000) - sum(stops) <= 13:
        raise ValueError(f"Invalid timings for a {total_ms} ms trip: {stops}")
    return stops


def measure(label, command, world, frames, budget, *, threads=12, record_stops=False):
    with TemporaryDirectory(prefix="mca-pan-") as tmp:
        env = dict(os.environ, LOCALAPPDATA=tmp, APPDATA=tmp, RAYON_NUM_THREADS=str(threads),
                   MCA_SELECTOR_TILE_MIB=str(budget), MCA_SELECTOR_BENCH_WORLD=str(world))
        args = list(command)
        if label == "java":
            args.insert(1, "-Duser.home=" + tmp)
        output, _, peak = measure_process(args, cwd=tmp, env=env, timeout=150, combined_text=True)
    signature = re.search(r"^Frames (\[.*\])$", output, re.M)
    passes = re.findall(r"^(?:test .*? \.\.\. )?pass (\d+) .*?ms=([\d.]+)$", output, re.M)
    if not signature or [int(i) for i, _ in passes] != list(range(8)):
        raise RuntimeError(output)
    key = "java" if label == "java" else "rust"
    if frames.setdefault(key, signature[1]) != signature[1]:
        raise ValueError(f"Different {key} map frames across launches")
    if key == "rust":
        loads = re.findall(r"^(?:test .*? \.\.\. )?pass \d+ missing=(\d+) peak_pixels=(\d+)", output, re.M)
        if "1 passed" not in output or len(loads) != 8:
            raise ValueError(output)
        if any(int(pixels) * 4 > budget * 2**20 for _, pixels in loads):
            raise ValueError("Tile memory budget exceeded")
        if budget >= 48 and any(int(missing) for missing, _ in loads[1:]):
            raise ValueError("Revisited terrain was unexpectedly reloaded")
    else:
        retries = re.search(r"^Retried [0-9]+$", output, re.M)
        if not retries:
            raise ValueError(output)
        print(retries[0], flush=True)
    trips = [float(ms) for _, ms in passes]
    stops = first_trip_stops(output, trips[0]) if record_stops else []
    return trips, peak, stops


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("world", type=Path, help="Generated --side 12 --terrain world")
    parser.add_argument("rust", type=Path, help="Windows unit test executable for the desktop binary")
    parser.add_argument("jar", nargs="?", type=Path, help="Trusted Java 2.9 JAR")
    parser.add_argument("--javafx", help="Absolute JavaFX module path")
    parser.add_argument("--threads", type=int, default=12, help="Processing threads per app (1–128, default 12)")
    parser.add_argument("--tile-mib", type=int, choices=(32, 64, 128, 256), default=64,
                        help="Rust map texture budget in MiB")
    parser.add_argument("--baseline", type=Path, help="Previous build of the same Rust test")
    parser.add_argument("--csv", type=Path, required=True, help="New file for per-trip measurements")
    parser.add_argument("--stops-csv", type=Path,
                        help="New file for each stop on the first trip, including the initial viewport")
    options = parser.parse_args()
    if os.name != "nt":
        parser.error("Use Windows for GPUI and working set measurements")
    if not 1 <= options.threads <= 128:
        parser.error("Use 1–128 processing threads")
    world = options.world.resolve(strict=True)
    if not options.jar and not options.baseline:
        parser.error("Supply a Java JAR or --baseline for comparison")
    if bool(options.jar) != bool(options.javafx):
        parser.error("Use a Java JAR and --javafx together")
    if len(list((world / "region").glob("r.*.mca"))) != 144:
        parser.error("Generate a new fixture with -m fixture --side 12 --terrain")
    before = fingerprint(world)
    print(f"Using {options.threads} processing threads per app and a {options.tile_mib} MiB Rust pixel budget", flush=True)
    test = ["--exact", "desktop::preview_jump::pan_back_and_forth", "--ignored", "--nocapture"]
    frames = {}
    with TemporaryDirectory(prefix="mca-oracle-") as classes, ExitStack() as stack:
        file = stack.enter_context(options.csv.open("x", newline=""))
        stop_writer = None
        if options.stops_csv:
            stop_writer = csv.writer(stack.enter_context(options.stops_csv.open("x", newline="")))
            stop_writer.writerow(["round", "position", "program", "stop", "region_x", "microseconds"])
        commands = {"rust": [options.rust.resolve(strict=True), *test]}
        if options.jar:
            jar = options.jar.resolve(strict=True)
            jvm = java_runtime()
            modules = ["--module-path", options.javafx, "--add-modules", "javafx.controls,javafx.swing"]
            src = Path(__file__).with_name("PanOracle.java")
            subprocess.run([jvm.with_name("javac.exe"), "-proc:none", "-encoding", "UTF-8", *modules,
                            "-cp", jar, "-d", classes, src], check=True, timeout=60)
            commands["java"] = [jvm, *modules, "-cp", classes + os.pathsep + str(jar),
                                "PanOracle", world, str(options.threads)]
        if options.baseline:
            commands["baseline"] = [options.baseline.resolve(strict=True), *test]
        orders = list(permutations(commands))
        if len(commands) == 2:
            orders *= 3
        writer = csv.writer(file)
        writer.writerow(["round", "position", "program", "pass", "ms", "process_peak_mib"])
        results = {label: [] for label in commands}
        initial = {label: [] for label in commands}
        for turn, order in enumerate(orders):
            for position, label in enumerate(order):
                trips, peak, stops = measure(
                    label, commands[label], world, frames, options.tile_mib,
                    threads=options.threads, record_stops=stop_writer is not None,
                )
                if stop_writer is not None:
                    initial[label].append(stops[0])
                    for step, us in enumerate(stops):
                        stop_writer.writerow([turn, position, label, step, 3 - abs(step - 6), us])
                for i, ms in enumerate(trips):
                    writer.writerow([turn, position, label, i, ms, round(peak, 3)])
                file.flush()
                results[label].append((trips, peak))
                print(turn, label, trips[0], median(trips[1:]), round(peak, 2), flush=True)
    if fingerprint(world) != before:
        raise ValueError("Source files changed")
    for name, runs in results.items():
        cold = median(times[0] for times, _ in runs)
        warm = sorted(ms for times, _ in runs for ms in times[1:])
        p95 = warm[ceil(0.95 * len(warm)) - 1]
        peak = median(mib for _, mib in runs)
        if initial[name]:
            print(f"{name} first complete view {median(initial[name]) / 1000:.3f} ms")
        print(f"{name} first {cold:.2f} ms, repeat {median(warm):.2f} ms, "
              f"repeat p95 {p95:.2f} ms, peak {peak:.2f} MiB")


if __name__ == "__main__":
    main()
