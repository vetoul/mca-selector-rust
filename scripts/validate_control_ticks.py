"""Test button releases and water flow after edits using temporary Minecraft 26.4.1 test worlds.

Requires the same installed client, JDK 25 and Python libraries as validate_vanilla.
The game test server and editor use only disposable copies. No player saves or credentials are needed.
"""
import argparse
from pathlib import Path
import shutil
import tempfile

from validate_anvil import REGION, parse, records
from validate_scripts import canonical, run
from validate_vanilla import classpath, run_client

DIMENSION = Path("simulations/run/dimensions/minecraft/overworld")
RULES = ("stone_button={Name:oak_button,Properties:{face:wall,facing:east,powered:'true'}},"
         "oak_button={Name:stone_button,Properties:{face:wall,facing:west,powered:'true'}},"
         "oak_fence={Name:spruce_fence,Properties:{waterlogged:'true',"
         "north:'false',south:'false',east:'false',west:'false'}}")


def simulate(command, folder, mode, fixture=None, delays=()):
    folder.mkdir()
    if fixture is not None:
        shutil.copyfile(fixture, folder / "fixture.mca")
    output = run_client(folder, [*command, mode, *map(str, delays)])
    # The server can shut itself down cleanly before the test finishes.
    end = 12 if mode == "capture" else max(delays) + 6
    for line in output.splitlines():
        if "CONTROL_FAILED " in line:
            raise AssertionError(line)
    assert sum(
        line.endswith(f"CONTROL_OK {mode} {end}") for line in output.splitlines()
    ) == 1, f"Server stopped before {mode} completed"
    return folder / DIMENSION / REGION


def pending_updates(path):
    slot, _, raw = next(records(path))
    assert slot == 0
    chunk = parse(raw)
    ticks = chunk["block_ticks"]
    result = {(int(t["x"]), int(t["y"]), int(t["z"])): t for t in ticks}
    assert len(result) == len(ticks) == 3
    return [result[x, 80, 3] for x in (3, 8, 13)], chunk["fluid_ticks"]


def check(exe, command, root):
    capture = simulate(command, root / "capture", "capture")
    original = capture.read_bytes()
    ticks, water = pending_updates(capture)
    flow, = water
    assert (flow["i"], flow["x"], flow["y"], flow["z"], flow["t"]) == ("minecraft:water", 8, 80, 11, 5)
    assert [t["i"] for t in ticks] == ["minecraft:stone_button", "minecraft:oak_button",
                                      "minecraft:polished_blackstone_button"]
    delays = [int(t["t"]) for t in ticks]
    assert delays == [13, 23, 13], delays
    simulate(command, root / "original", "original", capture, delays)

    src, dst = root / "source", root / "edited"
    (src / REGION).parent.mkdir(parents=True)
    shutil.copyfile(capture, src / REGION)
    run(exe, "-m", "change", "-w", src, "-o", dst, "--fields", f'ReplaceBlocks="{RULES}"')
    assert (src / REGION).read_bytes() == capture.read_bytes() == original
    simulate(command, root / "replay", "edited", dst / REGION, delays)

    # Only the two swapped block IDs should change in the saved queue.
    ticks[0]["i"], ticks[1]["i"] = ticks[1]["i"], ticks[0]["i"]
    updated, fluids = pending_updates(dst / REGION)
    assert canonical(updated) == canonical(ticks)
    assert canonical(fluids) == canonical(water)
    assert list(records(dst / REGION))[1:] == list(records(capture))[1:]
    print(f"Minecraft 26.4.1 released all three buttons at {delays} ticks before and after editing, "
          "with lamps switching off four ticks later. Water flowed below both fences on tick 5.")


def main():
    if not __debug__:
        raise RuntimeError("Run without Python optimization to enable verification")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("minecraft", type=Path)
    parser.add_argument("--java", default="java")
    args = parser.parse_args()
    command = [args.java, "-Xmx2g", "-Djava.awt.headless=true", "-cp",
               classpath(args.minecraft, "26.4.1"), Path(__file__).resolve().with_name("ControlTickCheck.java")]
    with tempfile.TemporaryDirectory(prefix="mca-control-ticks-") as directory:
        check(args.exe.resolve(), command, Path(directory))


if __name__ == "__main__":
    main()
