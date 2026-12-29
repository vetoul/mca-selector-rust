"""Stress the Windows GPUI exit path with independent hidden-window processes.

The marker test draws in every language, then quits with a live window.
A successful final frame is insufficient. Check the process exit too.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import csv
import os
from pathlib import Path

from verify_optional import discover, run_test


CASE = "mca-selector::desktop::compact_layout::compact_marker_groups_in_every_language"


def verify(output, runs, jobs):
    exe, name = discover(binary="mca-selector")[CASE]
    print(f"Running {name} from {exe}", flush=True)
    env = {key: value for key, value in os.environ.items() if not key.startswith("MCA_")}
    output.mkdir(parents=True, exist_ok=False)

    def launch(index):
        log = output / f"{index:03}.log"
        return index, run_test(exe, name, env, log), log.name

    failed = 0
    with (output / "results.csv").open("x", newline="", encoding="utf-8") as file:
        writer = csv.writer(file)
        writer.writerow(["launch", "result", "log"])
        with ThreadPoolExecutor(max_workers=jobs) as pool:
            for index, status, log in pool.map(launch, range(1, runs + 1)):
                writer.writerow([index, status, log])
                file.flush()
                if status != "passed":
                    print(f"Launch {index} {status} ({log})", flush=True)
                    failed += 1
                if index % 15 == 0:
                    print(f"{index}/{runs} complete", flush=True)
    print(f"{runs - failed} passed, {failed} failed ({jobs} workers)")
    if failed:
        raise SystemExit(1)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new directory for test logs and results")
    parser.add_argument("--runs", type=int, default=180)
    parser.add_argument("--jobs", type=int, default=3)
    args = parser.parse_args()
    if os.name != "nt" or not 1 <= args.jobs <= args.runs:
        parser.error("Use Windows and specify 1 <= jobs <= runs")
    verify(args.output, args.runs, args.jobs)
