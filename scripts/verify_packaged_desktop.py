"""Test a trusted Windows desktop build matching a release ZIP, in all languages.

Use Python 3.11+ on a Windows GPU desktop with the matching checkout.

    python scripts/verify_packaged_desktop.py build.zip --tested "dist/MCA Selector"

Each test opens a generated world on a private desktop and sends keys
directly to its own window. Only the supplied local binaries run.
The archive is read only. Add --reload-cycles 12 to repeat the shortcut
sequence twelve times per language. To stress shutdown, add --shutdown-runs 180.
This cycles through the languages and closes each new process as soon as
the terrain is ready, without sending keyboard shortcuts.
"""
import argparse
import ctypes as ct
from ctypes import wintypes as win
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager, suppress
import hashlib
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import uuid

from check_package import REPO, check, require


class StartupInfo(ct.Structure):
    _fields_ = [
        ("size", win.DWORD), ("reserved", win.LPWSTR), ("desktop", win.LPWSTR),
        ("title", win.LPWSTR), ("position_and_flags", win.DWORD * 8),
        ("show", win.WORD), ("reserved_size", win.WORD), ("reserved_data", ct.c_void_p),
        ("stdin", win.HANDLE), ("stdout", win.HANDLE), ("stderr", win.HANDLE),
    ]


class ProcessInfo(ct.Structure):
    _fields_ = [("process", win.HANDLE), ("thread", win.HANDLE),
                ("pid", win.DWORD), ("tid", win.DWORD)]


def api(dll, name, result, *args):
    function = getattr(dll, name)
    function.restype = result
    function.argtypes = args
    return function


def checked(ok):
    if not ok:
        raise ct.WinError(ct.get_last_error())


if sys.platform == "win32":
    user = ct.WinDLL("user32", use_last_error=True)
    kernel = ct.WinDLL("kernel32", use_last_error=True)
    callback = ct.WINFUNCTYPE(win.BOOL, win.HWND, win.LPARAM)
    create_desktop = api(user, "CreateDesktopW", win.HANDLE, win.LPCWSTR, win.LPCWSTR,
                         ct.c_void_p, win.DWORD, win.DWORD, ct.c_void_p)
    close_desktop = api(user, "CloseDesktop", win.BOOL, win.HANDLE)
    enumerate_windows = api(user, "EnumDesktopWindows", win.BOOL, win.HANDLE, callback, win.LPARAM)
    owner = api(user, "GetWindowThreadProcessId", win.DWORD, win.HWND, ct.POINTER(win.DWORD))
    caption = api(user, "GetWindowTextW", ct.c_int, win.HWND, win.LPWSTR, ct.c_int)
    post = api(user, "PostMessageW", win.BOOL, win.HWND, win.UINT, win.WPARAM, win.LPARAM)
    send_timeout = api(user, "SendMessageTimeoutW", ct.c_ssize_t, win.HWND, win.UINT, win.WPARAM,
               win.LPARAM, win.UINT, win.UINT, ct.POINTER(ct.c_size_t))
    scan_code = api(user, "MapVirtualKeyW", win.UINT, win.UINT, win.UINT)
    thread_id = api(kernel, "GetCurrentThreadId", win.DWORD)
    use_desktop = api(user, "SetThreadDesktop", win.BOOL, win.HANDLE)
    peek = api(user, "PeekMessageW", win.BOOL, ct.POINTER(win.MSG), win.HWND, win.UINT, win.UINT, win.UINT)
    attach = api(user, "AttachThreadInput", win.BOOL, win.DWORD, win.DWORD, win.BOOL)
    set_keyboard = api(user, "SetKeyboardState", win.BOOL, ct.POINTER(ct.c_ubyte))
    create_process = api(kernel, "CreateProcessW", win.BOOL, win.LPCWSTR, win.LPWSTR,
                         ct.c_void_p, ct.c_void_p, win.BOOL, win.DWORD, ct.c_void_p,
                         win.LPCWSTR, ct.POINTER(StartupInfo), ct.POINTER(ProcessInfo))
    wait = api(kernel, "WaitForSingleObject", win.DWORD, win.HANDLE, win.DWORD)
    exit_code = api(kernel, "GetExitCodeProcess", win.BOOL, win.HANDLE, ct.POINTER(win.DWORD))
    terminate = api(kernel, "TerminateProcess", win.BOOL, win.HANDLE, win.UINT)
    close_handle = api(kernel, "CloseHandle", win.BOOL, win.HANDLE)


class Editor:
    def __init__(self, desktop, child, root):
        self.desktop = desktop
        self.child = child
        self.offset = 0
        self.log = root / "MCA Selector/cli.log"

    def running(self):
        result = wait(self.child.process, 0)
        checked(result in (0, 258))  # signalled or WAIT_TIMEOUT
        return result == 258

    def owns(self, window):
        pid = win.DWORD()
        return owner(window, ct.byref(pid)) and pid.value == self.child.pid

    def window(self):
        matches = []

        @callback
        def visit(window, _):
            title = ct.create_unicode_buffer(256)
            if (self.owns(window) and caption(window, title, len(title))
                    and "MCA Selector" in title.value):
                matches.append(window)
            return True

        checked(enumerate_windows(self.desktop, visit, 0))
        require(len(matches) == 1, f"Expected one editor window, found {len(matches)}")
        return matches[0]

    def send(self, window, message, key=0, params=0):
        require(self.running() and self.owns(window), "Editor window changed")
        checked(post(window, message, key, params))

    @contextmanager
    def test_keyboard(self, window):
        # Posted WM_KEYDOWN messages do not update Windows' modifier state.
        # Use a neutral key table shared only with our private editor thread.
        # SetThreadDesktop affects this worker, without switching desktops.
        checked(use_desktop(self.desktop))
        peek(ct.byref(win.MSG()), None, 0, 0, 0)  # Create the worker's message queue.
        pid = win.DWORD()
        target = owner(window, ct.byref(pid))
        require(self.running() and pid.value == self.child.pid and target == self.child.tid,
                "Unexpected editor input thread")
        worker = thread_id()
        checked(attach(worker, target, True))
        try:
            checked(set_keyboard((ct.c_ubyte * 256)()))
            yield
        finally:
            detached = attach(worker, target, False)
            if not detached and self.running():
                checked(detached)

    def key(self, window, key, *events, hold=False):
        self.read_events([])
        flags = 1 | (scan_code(key, 0) << 16)
        self.send(window, 0x100, key, flags)  # WM_KEYDOWN
        self.expect(*events, window=window)
        if hold:
            # A slow repeat arrives after the first frame or reload completed.
            # Bit 30 means this key was already down. Leave time for a frame
            # before the next command can supersede the pending transition.
            self.send(window, 0x100, key, flags | 0x40000000)
            time.sleep(0.15)
        self.send(window, 0x101, key, flags | 0xC0000000)  # WM_KEYUP, previously pressed

    def read_events(self, pending, *, final=False):
        # Consume each transition once, including starts that never settle.
        # A repeat must not satisfy a later press of the same key.
        if not self.log.exists() and not self.offset:
            return
        with self.log.open("rb") as stream:
            stream.seek(self.offset)
            for raw in iter(stream.readline, b""):
                if not raw.endswith(b"\n"):
                    require(not final, "Incomplete timing record at exit")
                    break  # the writer may still be appending this record
                self.offset = stream.tell()
                event = raw.decode("utf8").partition("ms ")[2].rstrip()
                if event.partition(" ")[0] in ("desktop_index", "desktop_ready", "view_change", "view_ready"):
                    expected = pending.pop(0) if pending else None
                    require(expected and re.match(expected, event),
                            f"Expected {expected or 'no transition'}, got {event}")

    def status(self, window):
        if not self.running():
            result = win.DWORD()
            checked(exit_code(self.child.process, ct.byref(result)))
            return f"editor exited with {result.value:#x}"
        if window is None:
            return "editor still running"
        if not self.owns(window):
            return "editor window changed"
        # WM_NULL with SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT, only on failure.
        if not send_timeout(window, 0, 0, 0, 0x22, 500, None):
            return "editor did not answer WM_NULL"
        return "editor answered WM_NULL"

    def expect(self, *patterns, window=None):
        pending = list(patterns)
        deadline = time.monotonic() + 30
        while self.running() and time.monotonic() < deadline:
            self.read_events(pending)
            if not pending:
                return
            time.sleep(0.03)
        status = self.status(window)
        tail = self.log.read_text(encoding="utf8")[-1200:] if self.log.exists() else ""
        raise RuntimeError(f"Missing event {pending[0]} ({status})\n{tail}")

    def stop_after_failure(self):
        # Give GPUI the normal close path even when an assertion failed.
        if self.running():
            with suppress(OSError, ValueError):
                self.send(self.window(), 0x10)
                wait(self.child.process, 5000)
        if self.running():
            # This handle belongs exclusively to our temporary test process.
            checked(terminate(self.child.process, 1))
            require(wait(self.child.process, 5000) == 0, "Failed test is still running")

    def close(self, window):
        self.send(window, 0x10)  # WM_CLOSE
        require(wait(self.child.process, 15_000) == 0, "Editor did not exit after WM_CLOSE")
        result = win.DWORD()
        checked(exit_code(self.child.process, ct.byref(result)))
        require(result.value == 0, f"Editor exited with {result.value:#x}")


@contextmanager
def launch(args, root, env):
    # STARTUPINFO.lpDesktop is unavailable through subprocess.Popen.
    startup = StartupInfo()
    startup.size = ct.sizeof(startup)
    startup.desktop = "MCASelectorTest" + uuid.uuid4().hex
    child = ProcessInfo()
    command = ct.create_unicode_buffer(subprocess.list2cmdline(args))
    block = ct.create_unicode_buffer("".join(f"{k}={env[k]}\0" for k in sorted(env, key=str.upper)))
    # DESKTOP_READOBJECTS | DESKTOP_CREATEWINDOW | DESKTOP_ENUMERATE
    desk = create_desktop(startup.desktop, None, None, 0, 0x43, None)
    checked(desk)
    try:
        flags = 0x400  # CREATE_UNICODE_ENVIRONMENT
        checked(create_process(str(args[0]), command, None, None, False, flags,
                               block, str(root), ct.byref(startup), ct.byref(child)))
        close_handle(child.thread)
        editor = Editor(desk, child, root)
        try:
            yield editor
        finally:
            try:
                editor.stop_after_failure()
            finally:
                close_handle(child.process)
    finally:
        checked(close_desktop(desk))


def snapshot(world):
    return {p.relative_to(world): hashlib.sha256(p.read_bytes()).digest()
            for p in world.rglob("*") if p.is_file()}


def profile(root):
    env = {k: v for k, v in os.environ.items() if not k.startswith("MCA_")}
    env.update(APPDATA=str(root), LOCALAPPDATA=str(root), TMP=str(root), TEMP=str(root))
    return env


def fixture(folder, root):
    world = root / "Windward Îles 休"
    subprocess.run([folder / "mca-selector-cli.exe", "-m", "fixture", "--side", "2", "-o", world],
                   cwd=root, env=profile(root), timeout=60, check=True, creationflags=subprocess.CREATE_NO_WINDOW)
    require(len(list(world.glob("region/*.mca"))) == 4, "Expected a four-region fixture")
    return world


def exercise(folder, root, world, locale, *, shutdown, cycles=1, dimension="minecraft:overworld"):
    args = [folder / "MCA Selector.exe", "--debug", "--world", world, "--locale", locale,
            "--process-threads", "4", "--write-threads", "1"]
    indexed = r"desktop_index regions=4 chunks=4096 "
    complete = r"visible=4 ready=4 failed=0 .*view=terrain"

    ready = "desktop_ready " + complete

    def transition(action):
        return (f"view_change action={action} visible=4 ", f"view_ready action={action} " + complete)

    def shortcuts(editor, window):
        with editor.test_keyboard(window):
            for cycle in range(1, cycles + 1):
                try:
                    editor.key(window, ord("H"), *transition("overlay"), hold=True)
                    # Separate the two toggles with a distinct frame. Even a late
                    # held-key repeat must fail before the next H can be sent.
                    editor.key(window, ord("F"), *transition("fit"))
                    editor.key(window, ord("H"), *transition("overlay"))
                    editor.key(window, 0x74, indexed, ready, hold=True)  # F5
                    editor.key(window, ord("F"), *transition("fit"))
                except Exception as error:
                    error.add_note(f"Shortcut cycle {cycle}/{cycles}")
                    raise

    with launch(args, root, profile(root)) as editor:
        editor.expect(indexed, ready)
        window = editor.window()
        if not shutdown:
            # A new worker has no windows on the interactive desktop. Let
            # it exit before the test desktop and process handles are closed.
            with ThreadPoolExecutor(max_workers=1) as worker:
                worker.submit(shortcuts, editor, window).result()
        editor.close(window)
        editor.read_events([], final=True)

    history = root / "MCA Selector/recent.sqlite"
    with closing(sqlite3.connect(history.as_uri() + "?mode=ro", uri=True)) as db:
        rows = db.execute("SELECT root, dimension FROM recent").fetchall()
        require(len(rows) == 1 and Path(rows[0][0]).samefile(world)
                and rows[0][1] == dimension, f"Unexpected history {rows}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--tested", type=Path, required=True, help="trusted local Windows package directory")
    stress = parser.add_mutually_exclusive_group()
    stress.add_argument("--shutdown-runs", type=int, metavar="N",
                        help="close immediately after the terrain draw on N separate launches")
    stress.add_argument("--reload-cycles", type=int, default=1, metavar="N",
                        help="repeat the full shortcut sequence N times per language")
    args = parser.parse_args()
    if args.shutdown_runs is not None and args.shutdown_runs < 1:
        parser.error("--shutdown-runs must be positive")
    if args.reload_cycles < 1:
        parser.error("--reload-cycles must be positive")
    if sys.platform != "win32":
        parser.error("This check requires Windows")
    folder = args.tested.resolve(strict=True)
    check(args.archive, folder)
    locales = (REPO / "rust/data/native.tsv").read_text(encoding="utf8").splitlines()[0].split("\t")
    require(all(locales) and len(set(locales)) == len(locales), "Missing or duplicate locale")
    runs = args.shutdown_runs or len(locales)
    with tempfile.TemporaryDirectory(prefix="MCA desktop ") as temp:
        root = Path(temp).resolve()
        world = fixture(folder, root)
        before = snapshot(world)
        for i in range(runs):
            locale = locales[i % len(locales)]
            with tempfile.TemporaryDirectory(dir=root) as home:
                try:
                    exercise(folder, Path(home), world, locale, shutdown=args.shutdown_runs is not None,
                             cycles=args.reload_cycles)
                except Exception as error:
                    error.add_note(f"Launch {i+1}/{runs} ({locale})")
                    raise
            require(snapshot(world) == before, "Opening the generated world changed its files")
            if args.shutdown_runs:
                print(f"{i+1}/{runs} {locale} verified terrain draw, exit, history and input hashes", flush=True)
            else:
                print(locale, "verified startup, fit, both overlay toggles, reload, held keys, exit, history and input hashes",
                      f"({args.reload_cycles} shortcut cycles)", flush=True)
        if not args.shutdown_runs:
            loose = shutil.copytree(world / "region", root / "terrain-backup")
            (loose / "notes.txt").write_bytes(b"unrelated")
            before = snapshot(loose)
            with tempfile.TemporaryDirectory(dir=root) as home:
                exercise(folder, Path(home), loose, locales[0], shutdown=False, dimension="@terrain")
            require(snapshot(loose) == before, "Opening loose terrain changed the folder")
            print("Verified loose terrain draw, overlay, reload, history and input hashes", flush=True)


if __name__ == "__main__":
    main()
