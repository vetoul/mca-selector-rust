"""Time a child process through exit and retain diagnostics for failed benchmarks."""
import os
import subprocess
from time import perf_counter


def peak_mib(process):
    """Read the final peak working set while CPython still holds the process handle."""
    if os.name != "nt":
        return None
    import ctypes as c

    class Counters(c.Structure):
        _fields_ = [("size", c.c_uint32), ("faults", c.c_uint32), ("peak", c.c_size_t),
                    ("remaining", c.c_size_t * 7)]

    usage = Counters()
    handle = c.c_void_p(int(process._handle))
    if not c.windll.psapi.GetProcessMemoryInfo(handle, c.byref(usage), c.sizeof(usage)):
        raise c.WinError()
    assert usage.peak > 0
    return usage.peak / 2**20


def measure_process(command, *, cwd=None, env=None, timeout=180, creationflags=0,
                    measure_peak=True, combined_text=False, expected_file=None):
    """Return stdout, elapsed milliseconds and the optional peak working set in MiB."""
    stderr = subprocess.STDOUT if combined_text else subprocess.PIPE
    start = perf_counter()
    with subprocess.Popen(command, cwd=cwd, env=env, creationflags=creationflags,
                          stdout=subprocess.PIPE, stderr=stderr, text=combined_text,
                          errors="replace" if combined_text else None) as child:
        try:
            output, errors = child.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            child.kill()
            child.communicate()
            raise
        elapsed = (perf_counter() - start) * 1000
        if child.returncode or (expected_file is not None and not expected_file.is_file()):
            code = str(child.returncode)
            if os.name == "nt":
                code += f" (0x{child.returncode & 0xffffffff:08X})"
            reason = f"Benchmark process exited with code {code}"
            if not child.returncode:
                reason += f" without producing {expected_file}"
            tail = output[-1500:] if combined_text else output[-500:]
            details = f"output {tail!r}"
            if errors:
                details += f"\nstderr {errors[-1000:]!r}"
            raise RuntimeError(f"{reason} after {elapsed:.2f} ms\n{command!r}\n{details}")
        peak = peak_mib(child) if measure_peak else None
        return output, elapsed, peak
