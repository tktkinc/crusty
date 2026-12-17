"""macOS ARM64. Measure Crusty CPU and host wall time across the serve protocol."""
from collections import defaultdict
import ctypes as c
import json
from pathlib import Path
from statistics import median
import subprocess
import time

from verify import app, out

lib = c.CDLL(None)
timebase = (c.c_uint32 * 2)()
assert lib.mach_timebase_info(timebase) == 0
tick_ms = timebase[0] / timebase[1] / 1e6


def usage(pid):
    # PROC_PIDTASKINFO includes terminated compiler threads. Times are Mach ticks.
    info = (c.c_uint64 * 12)()
    if lib.proc_pidinfo(pid, 4, 0, info, c.sizeof(info)) != c.sizeof(info):
        raise RuntimeError("cannot read child CPU time")
    return info[2] * tick_ms, info[3] * tick_ms, info[7] & 0xffffffff


def sample(rows, sources, op, rounds):
    def request(project, data, phase, launch=False):
        nonlocal child
        msg = dict(project=project, op=op)
        if data:
            msg["invalidate"] = ["app.rs"]
        command = json.dumps(msg).encode() + b"\n"
        before = (0, 0, 0) if launch else usage(child.pid)
        start = time.perf_counter_ns()
        if launch:
            child = subprocess.Popen([out / "package/bin/crusty", "serve"],
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     env={"PATH": "/no-tools"})
        child.stdin.write(command)
        child.stdin.flush()
        if data:
            assert json.loads(child.stdout.readline()) == {"project": project, "read": "app.rs"}
            child.stdin.write(data)
            child.stdin.flush()
        reply = json.loads(child.stdout.readline())
        assert reply["ok"] and reply["project"] == project, reply
        n = reply["object_bytes"]
        assert bool(n) == (op == "build")
        assert len(child.stdout.read(n)) == n
        wall = (time.perf_counter_ns() - start) / 1e6
        user, system, pages = (a - b for a, b in zip(usage(child.pid), before))
        cpu = user + system
        rows[project, op, phase].append((wall, cpu, system, 100 * cpu / wall,
                                         pages, wall - reply["elapsed_us"] / 1000))

    child = None
    try:
        for project, edit in sources:
            request(project, edit(0), "launch" if child is None else "second", child is None)
        for i in range(1, rounds + 1):
            for project, edit in sources:
                data = edit(i)
                request(project, data, "edit")
                # Identical warm inputs with and without a fresh VFS transfer.
                controls = [(data, "resend"), (None, "cached")]
                for payload, label in controls[::1 if i % 2 else -1]:
                    request(project, payload, label)
    finally:
        if child:
            child.stdin.close()
            child.wait()
            child.stdout.close()


if __name__ == "__main__":
    def encoded(text):
        return json.dumps(text).encode() + b"\n"

    counter = Path("ui/fixtures/counter.rs").read_text()
    planes = app().decode()
    sources = [
        ("counter", lambda i: encoded(counter.replace("initial={1}", f"initial={{{i+1}}}"))),
        ("planes", lambda i: encoded(planes.replace("36.1984", f"36.1984{i}"))),
    ]
    rows = defaultdict(list)
    for i in range(10):
        for op in ("check", "build"):
            sample(rows, sources[::1 if i % 2 else -1], op, 2)
    print("Median ms by project, op and phase. CPU includes system time.")
    print("project op phase n wall cpu system cpu% pageins outside_service")
    for key, values in sorted(rows.items()):
        print(*key, len(values), *(round(median(col), 3) for col in zip(*values)))
