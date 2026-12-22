"""Compare hidden Windows map draws from Java 2.9 and Rust on a generated fixture.

Use the release test binary containing desktop::preview_jump. Compare with a
second Rust build, Java 2.9 or both. Java requires a JDK and a trusted JAR.
No original Minecraft saves are needed.
"""
import argparse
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

from benchmark_import import java_runtime, peak_mib


def fingerprint(root):
    def digest(path):
        with path.open("rb") as stream:
            return file_digest(stream, "sha256").digest()

    return {path.relative_to(root): digest(path) for path in root.rglob("*") if path.is_file()}


def measure(label, command, world, frames, budget):
    with TemporaryDirectory(prefix="mca-pan-") as tmp:
        env = dict(os.environ, LOCALAPPDATA=tmp, APPDATA=tmp, RAYON_NUM_THREADS="12",
                   MCA_SELECTOR_TILE_MIB=str(budget), MCA_SELECTOR_BENCH_WORLD=str(world))
        args = list(command)
        if label == "java":
            args.insert(1, "-Duser.home=" + tmp)
        with subprocess.Popen(args, cwd=tmp, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                              text=True, errors="replace") as process:
            try:
                output, _ = process.communicate(timeout=150)
            except subprocess.TimeoutExpired:
                process.kill()
                process.communicate()
                raise
            peak = peak_mib(process)
            if process.returncode:
                raise RuntimeError(output)
    signature = re.search(r"^Frames (\[.*\])$", output, re.M)
    passes = re.findall(r"^pass (\d+) .*?ms=([\d.]+)$", output, re.M)
    if not signature or [int(i) for i, _ in passes] != list(range(8)):
        raise RuntimeError(output)
    key = "java" if label == "java" else "rust"
    if frames.setdefault(key, signature[1]) != signature[1]:
        raise ValueError(f"Different {key} map frames across launches")
    if key == "rust":
        loads = re.findall(r"^pass \d+ missing=(\d+) peak_pixels=(\d+)", output, re.M)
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
    return [float(ms) for _, ms in passes], peak


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("world", type=Path, help="Generated --side 12 --terrain world")
    parser.add_argument("rust", type=Path, help="Windows unit test executable for the desktop binary")
    parser.add_argument("jar", nargs="?", type=Path, help="Trusted Java 2.9 JAR")
    parser.add_argument("--javafx", help="Absolute JavaFX module path")
    parser.add_argument("--tile-mib", type=int, choices=(32, 64, 128, 256), default=64,
                        help="Rust map texture budget in MiB")
    parser.add_argument("--baseline", type=Path, help="Previous build of the same Rust test")
    parser.add_argument("--csv", type=Path, required=True, help="New file for per-trip measurements")
    options = parser.parse_args()
    if os.name != "nt":
        parser.error("Use Windows for GPUI and working set measurements")
    world = options.world.resolve(strict=True)
    if not options.jar and not options.baseline:
        parser.error("Supply a Java JAR or --baseline for comparison")
    if bool(options.jar) != bool(options.javafx):
        parser.error("Use a Java JAR and --javafx together")
    if len(list((world / "region").glob("r.*.mca"))) != 144:
        parser.error("Generate a new fixture with -m fixture --side 12 --terrain")
    before = fingerprint(world)
    test = ["--exact", "desktop::preview_jump::pan_back_and_forth", "--ignored", "--nocapture"]
    frames = {}
    with TemporaryDirectory(prefix="mca-oracle-") as classes, options.csv.open("x", newline="") as file:
        commands = {"rust": [options.rust.resolve(strict=True), *test]}
        if options.jar:
            jar = options.jar.resolve(strict=True)
            jvm = java_runtime()
            modules = ["--module-path", options.javafx, "--add-modules", "javafx.controls,javafx.swing"]
            src = Path(__file__).with_name("PanOracle.java")
            subprocess.run([jvm.with_name("javac.exe"), "-proc:none", "-encoding", "UTF-8", *modules,
                            "-cp", jar, "-d", classes, src], check=True, timeout=60)
            commands["java"] = [jvm, *modules, "-cp", classes + os.pathsep + str(jar), "PanOracle", world]
        if options.baseline:
            commands["baseline"] = [options.baseline.resolve(strict=True), *test]
        orders = list(permutations(commands))
        if len(commands) == 2:
            orders *= 3
        writer = csv.writer(file)
        writer.writerow(["round", "position", "program", "pass", "ms", "process_peak_mib"])
        results = {label: [] for label in commands}
        for turn, order in enumerate(orders):
            for position, label in enumerate(order):
                trips, peak = measure(label, commands[label], world, frames, options.tile_mib)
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
        print(f"{name} first {cold:.2f} ms, repeat {median(warm):.2f} ms, "
              f"repeat p95 {p95:.2f} ms, peak {peak:.2f} MiB")


if __name__ == "__main__":
    main()
