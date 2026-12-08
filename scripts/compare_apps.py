"""Head-to-head: how long a GUI viewer takes to open a file, and its memory.

Launches an app with `open -a`, then samples the process's cumulative CPU
time every 50 ms. The file counts as loaded once the CPU used per sample has
stayed below IDLE_CPU percent for IDLE_SECONDS; the reported time runs from
launch to the last busy sample. Deltas of cumulative CPU time are used on
purpose: `ps %cpu` on macOS is a decaying average that keeps reporting
"busy" for seconds after the work ends, which inflated earlier numbers. Memory is the
physical footprint, the "Memory" column in Activity Monitor. It excludes
clean memory-mapped file pages, which the OS can drop at any time, and
includes everything the app actually allocated.

This is a black-box measurement, so it includes app startup for both apps
alike. Run it with a warm page cache (the script reads the file first) so
disk speed does not decide the result.

    python3 scripts/compare_apps.py "Dadroit JSON Viewer" DadroitViewer bench-data/records.json
"""

from __future__ import annotations

import re
import subprocess
import sys
import time

IDLE_CPU = 3.0
IDLE_SECONDS = 1.5
TIMEOUT = 180.0


def pid_of(name: str) -> int | None:
    out = subprocess.run(["pgrep", "-x", name], capture_output=True, text=True).stdout.split()
    return int(out[0]) if out else None


def cpu_seconds(pid: int) -> float | None:
    """Total CPU time the process has used, from `ps -o time=` ([[dd-]hh:]mm:ss.ss)."""
    out = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    if not out:
        return None
    days, _, rest = out.rpartition("-")
    parts = [float(p) for p in rest.split(":")]
    secs = 0.0
    for p in parts:
        secs = secs * 60 + p
    return secs + (float(days) * 86400 if days else 0)


def footprint(pid: int) -> int | None:
    """Physical footprint in bytes via /usr/bin/footprint (Activity Monitor's number)."""
    out = subprocess.run(["footprint", "-p", str(pid)], capture_output=True, text=True).stdout
    m = re.search(r"Footprint:\s*([\d.]+)\s*([KMG]B)", out)
    if not m:
        return None
    return int(float(m.group(1)) * {"KB": 1 << 10, "MB": 1 << 20, "GB": 1 << 30}[m.group(2)])


def main() -> None:
    app, proc, path = sys.argv[1], sys.argv[2], sys.argv[3]
    if pid_of(proc):
        sys.exit(f"{proc} is already running; quit it first so the measurement starts cold")
    with open(path, "rb") as f:  # warm the page cache
        while f.read(1 << 24):
            pass

    start = time.monotonic()
    subprocess.run(["open", "-a", app, path], check=True)
    pid = None
    while pid is None and time.monotonic() - start < 10:
        pid = pid_of(proc)
        time.sleep(0.02)
    if pid is None:
        sys.exit(f"{proc} did not start")

    last_busy = start
    peak_fp = 0
    prev_cpu, prev_t = cpu_seconds(pid) or 0.0, time.monotonic()
    while time.monotonic() - start < TIMEOUT:
        time.sleep(0.05)
        cpu = cpu_seconds(pid)
        if cpu is None:
            sys.exit(f"{proc} exited")
        now = time.monotonic()
        busy_pct = 100 * (cpu - prev_cpu) / max(now - prev_t, 1e-3)
        prev_cpu, prev_t = cpu, now
        if busy_pct >= IDLE_CPU or now - start < 0.5:
            last_busy = now
        elif now - last_busy >= IDLE_SECONDS:
            break
        peak_fp = max(peak_fp, footprint(pid) or 0)

    settled = footprint(pid) or 0
    print(f"{app.rstrip('/').rsplit('/', 1)[-1]}: loaded in {last_busy - start:.2f} s; memory {settled / 2**20:.0f} MB settled, {max(peak_fp, settled) / 2**20:.0f} MB peak")
    name = app.rstrip("/").rsplit("/", 1)[-1].removesuffix(".app")
    subprocess.run(["osascript", "-e", f'quit app "{name}"'], capture_output=True)
    for _ in range(50):
        if not pid_of(proc):
            break
        time.sleep(0.1)


if __name__ == "__main__":
    main()
