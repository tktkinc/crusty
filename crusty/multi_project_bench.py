"""Compare resident checks in separate processes and one alternating process."""
import json
import os
from pathlib import Path
import statistics
import subprocess
import time

from verify import app, out


def measure(edits, rounds=10):
    child = subprocess.Popen([out / "package/bin/crusty", "serve"], env={"PATH": "/no-tools"},
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    times = {name: [] for name in edits}
    try:
        for i in range(rounds + 1):
            for name, edit in edits.items():
                text = edit(i)
                assert text != edit(i + 1)
                req = {"op": "check", "project": name, "invalidate": ["app.rs"]}
                command = json.dumps(req).encode() + b"\n"
                data = json.dumps(text).encode() + b"\n"
                start = time.perf_counter()
                child.stdin.write(command)
                child.stdin.flush()
                assert json.loads(child.stdout.readline()) == {"project": name, "read": "app.rs"}
                child.stdin.write(data)
                child.stdin.flush()
                reply = json.loads(child.stdout.readline())
                assert reply["ok"] and reply["project"] == name and reply["graph_loaded"] == (i > 0)
                if i:
                    times[name].append((time.perf_counter() - start) * 1000)
    finally:
        child.stdin.close()
        _, status, usage = os.wait4(child.pid, 0)
        child.returncode = os.waitstatus_to_exitcode(status)
        child.stdout.close()
    assert child.returncode == 0
    print("Median warm edit ms", {k: round(statistics.median(v), 2) for k, v in times.items()},
          "peak RSS MiB", round(usage.ru_maxrss / 2**20, 1))  # macOS reports bytes


if __name__ == "__main__":
    counter = Path("ui/fixtures/counter.rs").read_text()
    planes = app().decode()
    edits = {
        "counter": lambda i: counter.replace("initial={1}", f"initial={{{i+1}}}"),
        "planes": lambda i: planes.replace("36.1984", f"36.1984{i}"),
    }
    for name, edit in edits.items():
        measure({name: edit})
    measure(edits)
