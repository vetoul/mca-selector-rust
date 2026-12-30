"""Regression tests for the packaged Windows editor's timing trace."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from verify_packaged_desktop import Editor


def record(message):
    return f"2026-01-01T12:00:00Z pid=42 +2.500ms {message}\n".encode("utf8")


class DesktopTraceTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.editor = Editor(None, None, Path(folder.name))
        self.log = self.editor.log
        self.log.parent.mkdir()

    def test_consumes_each_frame_once_across_partial_writes(self):
        pending = ["desktop_index regions=4 ", "desktop_ready visible=4 "]
        self.editor.read_events(pending)
        ready = record("desktop_ready visible=4 ready=4")
        self.log.write_bytes(record("desktop_index regions=4 chunks=4096")
                             + record("first_terrain ready=1") + ready[:-1])
        self.editor.read_events(pending)
        self.assertEqual(pending, ["desktop_ready visible=4 "])
        with self.log.open("ab") as stream:
            stream.write(ready[-1:])
        self.editor.read_events(pending)
        self.assertEqual(pending, [])
        self.editor.read_events([], final=True)

    def test_rejects_repeat_before_next_shortcut(self):
        self.log.write_bytes(record("view_change action=overlay visible=4")
                             + record("view_ready action=overlay visible=4")
                             + record("view_change action=overlay visible=4"))
        with self.assertRaisesRegex(ValueError, "Expected no transition, got view_change"):
            self.editor.read_events(["view_change action=overlay ", "view_ready action=overlay "])

    def test_later_valid_frame_does_not_mask_failure(self):
        self.log.write_bytes(record("view_ready action=fit visible=4 ready=3 failed=1")
                             + record("view_ready action=fit visible=4 ready=4 failed=0"))
        with self.assertRaisesRegex(ValueError, "got view_ready .*failed=1"):
            self.editor.read_events(["view_ready action=fit visible=4 ready=4 failed=0"])

    def test_rejects_unexpected_reload_at_exit(self):
        self.log.write_bytes(record("desktop_index regions=4 chunks=4096"))
        with self.assertRaisesRegex(ValueError, "got desktop_index"):
            self.editor.read_events([], final=True)

    def test_rejects_truncation_at_exit(self):
        self.log.write_bytes(record("view_change action=overlay")[:-1])
        with self.assertRaisesRegex(ValueError, "Incomplete timing record"):
            self.editor.read_events([], final=True)


if __name__ == "__main__":
    unittest.main()
