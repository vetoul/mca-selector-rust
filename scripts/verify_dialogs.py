"""Exercise Java file shortcuts and native dialogs on a private Windows desktop.

Invoked by the optional GPUI file and screenshot tests.
The child runs the same test with its own profile and generated world.
"""
import argparse
import ctypes as ct
from ctypes import wintypes as win
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import time

from check_package import require
from verify_packaged_desktop import (
    api, callback, caption, checked, enumerate_windows, exit_code, launch, send_timeout, user, wait,
)

SCREENSHOT = "desktop::screenshot::tests::java_nbt_and_screenshot_shortcuts"
WRITES = "desktop::file_workflows::save_and_reopen_selection_then_export_trim_and_swap"
FILES = "desktop::shortcuts::tests::java_file_dialogs_cancel_without_losing_selection"
TITLES = (
    "Open a Java world or region directory",
    "Choose a source world or dimension",
    "Load CSV",
    "Save CSV",
    "Choose a new directory name for selected chunks",
    "Choose a new directory for the world without selected chunks",
    "Save as a new world outside the original",
)
class_name = api(user, "GetClassNameW", ct.c_int, win.HWND, win.LPWSTR, ct.c_int)
visible = api(user, "IsWindowVisible", win.BOOL, win.HWND)
children = api(user, "EnumChildWindows", win.BOOL, win.HWND, callback, win.LPARAM)
control_id = api(user, "GetDlgCtrlID", ct.c_int, win.HWND)


def wait_for_dialog(editor, title):
    found = {}

    @callback
    def visit(window, _):
        if editor.owns(window) and visible(window):
            text = ct.create_unicode_buffer(256)
            if class_name(window, text, len(text)) and text.value == "#32770":
                if caption(window, text, len(text)):
                    found[window] = text.value
        return True

    deadline = time.monotonic() + 20
    while editor.running() and time.monotonic() < deadline:
        found.clear()
        # Before the first dialog there may be no top-level windows.
        ct.set_last_error(0)
        if not enumerate_windows(editor.desktop, visit, 0) and ct.get_last_error():
            raise ct.WinError(ct.get_last_error())
        if list(found.values()) == [title]:
            return next(iter(found))
        time.sleep(0.05)
    raise RuntimeError(f"Expected {title!r}, found {list(found.values())!r}")


def choose(editor, title, path, suggested, *, replacing=False):
    """Submit an absolute fixture path to this process's file dialog only."""
    dialog = wait_for_dialog(editor, title)
    require(path.is_absolute() and path.resolve() == path, "Unexpected file target")
    if replacing:
        require(title == "Save CSV" and path.name == "Îles 休.csv", "Only replace our selection")
        require(path.read_bytes() == b"0;0;1;2\n", "Unexpected previous selection")
    else:
        require(path.is_file() if not suggested else not path.exists(), f"Unexpected file state for {path.name}")
    fields, buttons = [], []

    @callback
    def visit(window, _):
        name = ct.create_unicode_buffer(64)
        if editor.owns(window) and visible(window) and class_name(window, name, len(name)):
            control = control_id(window)
            if name.value == "Edit" and control in (1001, 1148):
                fields.append(window)
            if name.value == "Button" and control == 1:  # IDOK
                buttons.append(window)
        return True

    def text_message(message, buffer):
        field, = fields
        require(editor.running() and editor.owns(field), "File name control changed")
        result = ct.c_size_t()
        size = len(buffer) if message == 0xD else 0
        checked(send_timeout(field, message, size, ct.addressof(buffer), 0x22, 2000, ct.byref(result)))
        return result.value

    # The dialog can become visible before the shell has populated the
    # file name. Never submit an unexpected suggestion or overwrite prompt.
    deadline = time.monotonic() + 5
    text = ct.create_unicode_buffer(32768)
    while editor.running() and editor.owns(dialog) and time.monotonic() < deadline:
        fields.clear()
        buttons.clear()
        children(dialog, visit, 0)
        if len(fields) == len(buttons) == 1:
            text_message(0xD, text)  # WM_GETTEXT
            if text.value == suggested:
                break
        time.sleep(0.03)
    else:
        raise RuntimeError(f"Missing file controls or unexpected file name in {title}")
    require(text_message(0xC, ct.create_unicode_buffer(str(path))), "WM_SETTEXT failed")
    text_message(0xD, text)
    require(text.value == str(path), "File name did not match the temporary path")
    editor.send(buttons[0], 0xF5)  # BM_CLICK
    # The click is posted asynchronously. Two consecutive saves have the
    # same title, so wait for this specific picker to go away.
    deadline = time.monotonic() + 5
    while editor.owns(dialog) and visible(dialog):
        require(time.monotonic() < deadline, f"{title} did not close")
        time.sleep(0.03)
    print("Accepted", title, flush=True)


def replace_selection(editor, path, *, accept):
    choose(editor, "Save CSV", path, "selection.csv", replacing=True)
    dialog = wait_for_dialog(editor, "Replace selection CSV?")
    fields, buttons = [], {}

    @callback
    def visit(window, _):
        cls = ct.create_unicode_buffer(64)
        if editor.owns(window) and visible(window) and class_name(window, cls, len(cls)):
            if cls.value == "Static":
                text = ct.create_unicode_buffer(32768)
                if send_timeout(window, 0xD, len(text), ct.addressof(text), 0x22, 2000, None):
                    fields.append(text.value)
            if cls.value == "Button":
                buttons[control_id(window)] = window
        return True

    deadline = time.monotonic() + 5
    while editor.running() and editor.owns(dialog) and time.monotonic() < deadline:
        fields.clear()
        buttons.clear()
        children(dialog, visit, 0)
        if str(path) in fields and buttons.keys() == {1, 2}:
            break
        time.sleep(0.03)
    else:
        raise RuntimeError("Unexpected confirmation controls")
    default = ct.c_size_t()
    checked(send_timeout(dialog, 0x400, 0, 0, 0x22, 2000, ct.byref(default)))  # DM_GETDEFID
    require(default.value == (0x534B << 16 | 2), "Cancel must be the default")  # DC_HASDEFID, IDCANCEL
    require(path.read_bytes() == b"0;0;1;2\n", "File changed before confirmation")
    editor.send(buttons[1 if accept else 2], 0xF5)  # BM_CLICK on IDOK or IDCANCEL
    print("Confirmed" if accept else "Declined", "CSV replacement", flush=True)


def write_files(editor, root):
    selection = root / "Îles 休.csv"
    choose(editor, "Save CSV", selection, "selection.csv")
    replace_selection(editor, selection, accept=False)
    replace_selection(editor, selection, accept=True)
    for title, suggested, output in (
        ("Load CSV", "", "Îles 休.csv"),
        ("Choose a new directory name for selected chunks", "Selected chunks", "Selected 休"),
        ("Choose a new directory for the world without selected chunks", "Trimmed world", "Trimmed 休"),
        ("Save as a new world outside the original", "Swapped world", "Swapped 休"),
        ("Save screenshot", "map-view.png", "Map 休.png"),
        ("Move chunk   ·   (31, 0) → (32, 0)   ·   Save as a new world outside the original",
         "Edited world", "Moved 休"),
        ("Entity and POI records only   ·   Choose a new directory name for selected chunks",
         "Selected chunks", "Entities 休"),
        ("Entity and POI records only   ·   Choose a new directory for the world without selected chunks",
         "Trimmed world", "Remaining 休"),
    ):
        choose(editor, title, root / output, suggested)


def check_outputs(root):
    from nbtlib import Int
    from PIL import Image
    from validate_anvil import REGION, parse, records
    from validate_scripts import canonical

    def region(folder):
        base = root / folder
        require(list((base / "region").glob("*.mca")) == [base / REGION], f"Unexpected regions in {folder}")
        return {i: (timestamp, raw) for i, timestamp, raw in records(base / REGION)}

    lines = (root / "Îles 休.csv").read_text(encoding="utf8").splitlines()
    require(lines == ["0;0;1;2", "0;0;2;2"], f"Wrong selection {lines}")
    pair = {65: 66, 66: 65}
    source = region("source")
    require(source.keys() == set(range(1024)), "Incomplete input")
    require(region("Selected 休") == {i: source[i] for i in pair}, "Wrong exported records")
    require(region("Trimmed 休") == {i: r for i, r in source.items() if i not in pair}, "Wrong trim")
    swapped = region("Swapped 休")
    require(swapped.keys() == source.keys(), "Incomplete swapped world")
    for i, record in swapped.items():
        if i not in pair:
            require(record == source[i], f"Changed unrelated record {i}")
            continue
        stamp, raw = source[pair[i]]
        expected = parse(raw)
        expected["xPos"], expected["zPos"] = Int(i % 32), Int(i // 32)
        require(record[0] == stamp and canonical(parse(record[1])) == canonical(expected),
                f"Wrong timestamp or NBT after moving {pair[i]} to {i}")
    moved = root / "Moved 休"
    remaining = {i: (t, raw) for i, t, raw in records(moved / REGION)}
    require(remaining == {i: r for i, r in source.items() if i != 31}, "Wrong vacated chunk")
    (slot, stamp, raw), = records(moved / "region/r.1.0.mca")
    expected = parse(source[31][1])
    expected["xPos"] = Int(32)
    require(slot == 0 and stamp == source[31][0] and canonical(parse(raw)) == canonical(expected),
            "Wrong coordinates, timestamp or NBT in new terrain region")

    def entities(folder):
        return {i: (t, raw) for i, t, raw in records(root / folder / "entities/r.1.0.mca")}

    original = entities("source")
    require(original.keys() == {1, 2, 3} and entities("Moved 休") == original, "Changed nearby entities")
    require(entities("Entities 休") == {i: original[i] for i in (1, 2)}
            and not list((root / "Entities 休/region").glob("*.mca")), "Wrong entity-only export")
    require(entities("Remaining 休") == {3: original[3]} and region("Remaining 休") == source,
            "Entity-only trim affected other records")
    with Image.open(root / "Map 休.png") as image:
        require(image.format == "PNG" and min(image.size) > 0, "Invalid screenshot")
        require(any(lo != hi for lo, hi in image.convert("RGB").getextrema()), "Blank map")
    print("Verified CSV, export, trim, swap, screenshot, cross-region move and entity-only edits")


def check(binary, screenshot, writes):
    test = WRITES if writes else SCREENSHOT if screenshot else FILES
    titles = ("Save screenshot",) if screenshot else TITLES
    with TemporaryDirectory(prefix="MCA dialogs ") as temp:
        root = Path(temp)
        env = dict(os.environ, APPDATA=temp, LOCALAPPDATA=temp, TEMP=temp, TMP=temp,
                   MCA_SELECTOR_DIALOG_DESKTOP=temp)
        args = [binary, "--ignored", "--exact", test, "--test-threads=1", "--nocapture"]
        with launch(args, root, env) as editor:
            if writes:
                write_files(editor, root)
            else:
                for title in titles:
                    editor.send(wait_for_dialog(editor, title), 0x10)  # WM_CLOSE
                    print("Cancelled", title, flush=True)
            require(wait(editor.child.process, 15000) == 0, "Test did not exit")
            result = win.DWORD()
            checked(exit_code(editor.child.process, ct.byref(result)))
            require(result.value == 0, f"Dialog test exited with {result.value:#x}")
            require((root / "completed").is_file(),
                    "Dialog test did not finish")
        if writes:
            check_outputs(root)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--screenshot", action="store_true")
    mode.add_argument("--writes", action="store_true")
    args = parser.parse_args()
    check(args.binary.resolve(strict=True), args.screenshot, args.writes)
