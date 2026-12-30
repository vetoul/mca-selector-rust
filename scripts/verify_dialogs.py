"""Exercise Java file shortcuts and cancel native dialogs on a private Windows desktop.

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
    api, callback, caption, checked, enumerate_windows, exit_code, launch, user, wait,
)

SCREENSHOT = "desktop::screenshot::tests::java_nbt_and_screenshot_shortcuts"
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


def cancel(editor, title):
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
            editor.send(next(iter(found)), 0x10)  # WM_CLOSE
            print("Cancelled", title, flush=True)
            return
        time.sleep(0.05)
    raise RuntimeError(f"Expected {title!r}, found {list(found.values())!r}")


def check(binary, screenshot):
    test = SCREENSHOT if screenshot else FILES
    titles = ("Save screenshot",) if screenshot else TITLES
    with TemporaryDirectory(prefix="MCA dialogs ") as temp:
        root = Path(temp)
        env = dict(os.environ, APPDATA=temp, LOCALAPPDATA=temp, TEMP=temp, TMP=temp,
                   MCA_SELECTOR_DIALOG_DESKTOP=temp)
        args = [binary, "--ignored", "--exact", test, "--test-threads=1", "--nocapture"]
        with launch(args, root, env) as editor:
            for title in titles:
                cancel(editor, title)
            require(wait(editor.child.process, 15000) == 0, "Test did not exit")
            result = win.DWORD()
            checked(exit_code(editor.child.process, ct.byref(result)))
            require(result.value == 0, f"Dialog test exited with {result.value:#x}")
            require((root / "completed").is_file(),
                    "Dialog test did not finish")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--screenshot", action="store_true")
    args = parser.parse_args()
    check(args.binary.resolve(strict=True), args.screenshot)
