"""Compare serial and overlapping pairs of Planes edits in one resident compiler."""
import json
import os
from statistics import median
import subprocess
import time

from verify import app, out
from compiler_io_bench import usage


def bench(op, rounds=6):
    source = app().decode()
    projects = ["west", "east"]
    rows = {False: [], True: []}
    with subprocess.Popen([out / "package/bin/crusty", "serve", "--jobs", "2"],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          env={"PATH": "/no-tools"}) as child:
        def run(names):
            for name in names:
                child.stdin.write(commands[name])
            child.stdin.flush()
            pending = set(names)
            while pending:
                msg = json.loads(child.stdout.readline())
                name = msg["project"]
                assert name in pending
                if "read" in msg:
                    assert msg["read"] == "app.rs"
                    child.stdin.write(data[name])
                    child.stdin.flush()
                else:
                    assert msg["ok"] and (op == "build" or msg["graph_loaded"] == (i > 0))
                    n = msg["object_bytes"]
                    assert (n > 0) == (op == "build")
                    assert len(child.stdout.read(n)) == n
                    pending.remove(name)

        commands = {n: json.dumps(dict(project=n, op=op, invalidate=["app.rs"])).encode() + b"\n"
                    for n in projects}
        for i in range(rounds * 2 + 1):
            data = {n: json.dumps(dict(project=n, reply=source.replace(
                "36.1984", f"36.1984{index}{i:02d}"))).encode() + b"\n"
                    for index, n in enumerate(projects)}
            assert data["west"] != data["east"]
            overlap = i % 4 in (0, 1)
            before = sum(usage(child.pid)[:2])
            start = time.perf_counter()
            if overlap:
                run(projects)
            else:
                for name in projects:
                    run([name])
            wall = (time.perf_counter() - start) * 1000
            cpu = sum(usage(child.pid)[:2]) - before
            if i:
                rows[overlap].append((wall, cpu / wall))
        child.stdin.close()
        _, status, stats = os.wait4(child.pid, 0)
        child.returncode = os.waitstatus_to_exitcode(status)
        assert not child.returncode
    print(op, "peak RSS MiB", round(stats.ru_maxrss / 2**20, 1))
    for overlap, values in rows.items():
        wall, cores = map(median, zip(*values))
        print("concurrent" if overlap else "serial", round(wall, 2), "ms per pair", round(cores, 2), "cores")


if __name__ == "__main__":
    bench("check")
    bench("build")
