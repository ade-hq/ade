"""Measure small synchronous writes on CI checkout and test filesystems."""

from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time


def cpu_time():
    with open("/proc/stat", encoding="ascii") as source:
        counters = [int(value) for value in source.readline().split()[1:9]]
    return sum(counters), counters[4]


def measure(folder, workers):
    duration = 3
    payload = bytes(4096)
    pages = 64
    start = threading.Barrier(workers + 1, timeout=10)
    before = cpu_time()
    with tempfile.TemporaryDirectory(dir=folder) as scratch:
        def writer(index):
            with open(Path(scratch) / str(index), "w+b", buffering=0) as handle:
                handle.truncate(len(payload) * pages)
                start.wait()
                deadline = time.monotonic() + duration
                syncs = 0
                while time.monotonic() < deadline:
                    offset = (syncs % pages) * len(payload)
                    os.pwrite(handle.fileno(), payload, offset)
                    os.fsync(handle.fileno())
                    syncs += 1
                return syncs

        with ThreadPoolExecutor(max_workers=workers) as pool:
            futures = [pool.submit(writer, index) for index in range(workers)]
            start.wait()
            begun = time.monotonic()
            syncs = sum(future.result() for future in futures)
            elapsed = time.monotonic() - begun
    total, wait = (end - initial for initial, end in zip(before, cpu_time()))
    return {"workers": workers, "sync_per_sec": round(syncs / elapsed, 1),
            "guest_iowait_percent": round(100 * wait / max(1, total), 2)}


if __name__ == "__main__":
    if len(sys.argv) < 4:
        raise SystemExit("Pass checkout, test tmpfs, and one or more worker counts")
    for label, folder in zip(("checkout", "test-tmpfs"), sys.argv[1:3]):
        filesystem = subprocess.check_output(["stat", "-f", "-c", "%T", "--", folder], text=True).strip()
        for threads in map(int, sys.argv[3:]):
            if not 1 <= threads <= 32:
                raise SystemExit("Sync worker count must be between 1 and 32")
            print(json.dumps({"location": label, "filesystem": filesystem,
                              **measure(folder, threads)}), flush=True)
