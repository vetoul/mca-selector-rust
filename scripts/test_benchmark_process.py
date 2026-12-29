"""Exercise benchmark diagnostics with short, disposable child processes."""
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from benchmark_process import measure_process


class BenchmarkProcessTests(unittest.TestCase):
    def test_reads_peak_after_process_exit(self):
        output, ms, peak = measure_process([sys.executable, "-c", "print('ready')"])
        self.assertEqual(output.strip(), b"ready")
        self.assertGreater(ms, 0)
        if os.name == "nt":
            self.assertGreater(peak, 0)
        else:
            self.assertIsNone(peak)

    def test_combined_output_and_optional_peak(self):
        code = "import sys\nprint('frames')\nprint('log', file=sys.stderr)"
        output, _, peak = measure_process([sys.executable, "-c", code],
                                          combined_text=True, measure_peak=False)
        self.assertCountEqual(output.splitlines(), ["frames", "log"])
        self.assertIsNone(peak)

    def test_failure_after_reporting_completion(self):
        code = "import sys\nprint('saved')\nprint('100%', file=sys.stderr)\nsys.exit(23)"
        with self.assertRaisesRegex(RuntimeError, "code 23") as caught:
            measure_process([sys.executable, "-c", code])
        message = str(caught.exception)
        self.assertIn("output b'saved", message)
        self.assertIn("stderr b'100%", message)
        if os.name == "nt":
            self.assertIn("0x00000017", message)

    def test_missing_output_after_successful_exit(self):
        with TemporaryDirectory() as folder:
            path = Path(folder) / "missing.csv"
            with self.assertRaisesRegex(RuntimeError, r"without producing .*missing\.csv"):
                measure_process([sys.executable, "-c", "pass"], cwd=folder, expected_file=path)

    def test_timeout(self):
        with self.assertRaises(subprocess.TimeoutExpired):
            measure_process([sys.executable, "-c", "import time\ntime.sleep(30)"], timeout=0.2)


if __name__ == "__main__":
    unittest.main()
