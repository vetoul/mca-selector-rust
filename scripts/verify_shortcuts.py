"""Compare Java 2.9 menu accelerators with the GPUI keyboard scenarios on Windows.

Supply the root of Querz/mcaselector. Only OptionBar.java is read. Run from
a trusted Rust checkout with Python 3.11+, Cargo and a Direct3D desktop.
"""
import argparse
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
OPTION_BAR = "src/main/java/net/querz/mcaselector/ui/component/OptionBar.java"
SHORTCUTS = "desktop::shortcuts::tests::"
# The menu item names come from Querz/mcaselector's OptionBar. Each group
# lists the GPUI test that checks the outcome of the supplied key sequence.
SCENARIOS = {
    SHORTCUTS + "java_navigation_keeps_the_selection_and_each_grid_independent": {
        "settings": "ctrl-,", "renderSettings": "e", "chunkGrid": "ctrl-t",
        "regionGrid": "ctrl-r", "structureIcons": "ctrl-y", "goTo": "ctrl-g",
        "resetZoom": "ctrl-0",
    },
    SHORTCUTS + "java_cache_shortcuts_clear_only_the_requested_rows": {
        "clearAllCache": "ctrl-shift-k", "clearViewCache": "ctrl-k",
        "clearSelectionCache": "ctrl-j",
    },
    SHORTCUTS + "java_copy_and_paste_across_windows": {"copy": "ctrl-c", "paste": "ctrl-v"},
    SHORTCUTS + "java_file_dialogs_cancel_without_losing_selection": {
        "openWorld": "ctrl-o", "exportChunks": "ctrl-shift-e", "importChunks": "ctrl-shift-i",
        "delete": "ctrl-d", "importSelection": "ctrl-i", "exportSelection": "ctrl-e",
        "swapChunks": "ctrl-m",
    },
    SHORTCUTS + "java_panel_shortcuts_route_edits_before_selection_commands": {
        "clear": "ctrl-l", "invert": "ctrl-u", "invertRegions": "ctrl-shift-u",
        "filterChunks": "ctrl-f", "changeFields": "ctrl-n", "editOverlays": "ctrl-h",
    },
    SHORTCUTS + "java_overlay_shortcuts_skip_disabled_ranges_and_return_to_terrain": {
        "nextOverlay": "o", "nextOverlayType": "n",
    },
    "desktop::java_coordinate_shortcut_preserves_style_and_selection": {"coordinates": "ctrl-z"},
    "desktop::save_status::tests::quit_keeps_a_pending_save_open": {"quit": "ctrl-q"},
    "desktop::screenshot::tests::java_nbt_and_screenshot_shortcuts": {
        "reload": "f5", "editNBT": "ctrl-b", "saveScreenshot": "ctrl-p",
    },
}


def bindings(source):
    result = {}
    pattern = r"(\w+)\.setAccelerator\(\s*new KeyCodeCombination\(\s*KeyCode\.(\w+)([^()]*)\)\s*\);"
    for name, code, suffix in re.findall(pattern, source):
        modifiers = {part.strip() for part in suffix.split(",") if part.strip()}
        ctrl = "ctrl-" if "KeyCodeCombination.SHORTCUT_DOWN" in modifiers else ""
        shift = "shift-" if "KeyCodeCombination.SHIFT_DOWN" in modifiers else ""
        if len(modifiers) != bool(ctrl) + bool(shift):
            raise ValueError(f"Unknown modifiers for {name}: {suffix}")
        key = ctrl + shift + {"COMMA": ",", "DIGIT0": "0"}.get(code, code.lower())
        if name in result or key in result.values():
            raise ValueError(f"Duplicate accelerator: {name} {key}")
        result[name] = key
    if len(result) != source.count(".setAccelerator("):
        raise ValueError("Unrecognized accelerator in OptionBar.java")
    return result


def compare(source):
    expected = {}
    for test, actions in SCENARIOS.items():
        # Check for stale key spellings before running the actual behavior test.
        module, name = test.rsplit("::", 1)
        filename = module.removesuffix("::tests").split("::")[-1] + ".rs"
        rust = (ROOT / "rust/src" / filename).read_text(encoding="utf8")
        body = re.search(rf"^([ \t]*)fn {name}\(.*?^\1\}}", rust, re.M | re.S)
        if not body:
            raise ValueError(f"Missing GPUI test {test}")
        literals = re.findall(r'"([a-z0-9, +\-]+)"', body[0])
        keys = {key for literal in literals for key in literal.split()}
        for action, key in actions.items():
            if key not in keys or action in expected:
                raise ValueError(f"Check {action} ({key}) in {test}")
            expected[action] = key
    java = bindings(source)
    differences = sorted(java.items() ^ expected.items())
    if differences:
        raise ValueError(f"Java and GPUI scenarios disagree: {differences}")
    print(f"Matched {len(java)} Java accelerators across {len(SCENARIOS)} GPUI scenarios", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("java_checkout", type=Path)
    args = parser.parse_args()
    compare((args.java_checkout / OPTION_BAR).read_text(encoding="utf8"))
    if sys.platform != "win32":
        raise SystemExit("Native dialog and GPU tests require Windows")
    command = ["cargo", "test", "--release", "--locked", "--bin", "mca-selector", "--",
               "--exact", "--include-ignored", "--test-threads=1", *SCENARIOS]
    run = subprocess.run(command, cwd=ROOT, capture_output=True, encoding="utf8",
                         errors="replace", timeout=2400)
    print(run.stderr, file=sys.stderr, end="")
    print(run.stdout, end="")
    run.check_returncode()
    # The two private desktop children print their own progress between
    # the parent test name and its result. Require the outer summary too.
    ran = set(re.findall(r"^test (\S+) \.\.\.", run.stdout, re.M))
    if ran != set(SCENARIOS):
        raise RuntimeError(f"Unexpected scenario list. Check {ran ^ set(SCENARIOS)}")
    summary = f"test result: ok. {len(SCENARIOS)} passed; 0 failed; 0 ignored;"
    if summary not in run.stdout:
        raise RuntimeError("Missing GPUI scenario results")


if __name__ == "__main__":
    main()
