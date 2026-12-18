"""Integration smoke test for the installed SDK, watch server and native UI."""
from contextlib import contextmanager
from pathlib import Path
import json
import subprocess
import tempfile
import time
from urllib.request import urlopen, Request


@contextmanager
def watch(project, *flags):
    logs = []
    with subprocess.Popen(["./crusty", "watch", "--port", "0", *flags], cwd=project,
                          stdout=subprocess.PIPE, text=True) as proc:
        try:
            for line in proc.stdout:
                if "http://" in line:
                    yield line.split()[-1], logs
                    return
            raise RuntimeError("watch failed to start")
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
            logs.extend(proc.stdout)


def event(stream):
    while line := stream.readline():
        if line.startswith(b"data: "):
            return json.loads(line[6:])
    raise EOFError("preview stopped")


with tempfile.TemporaryDirectory() as tmp:
    project = Path(tmp) / "demo"
    subprocess.run(["bin/crusty", "new", project], check=True)
    app = project / "app.rs"
    src = app.read_text()
    with watch(project) as (url, logs), urlopen(url+"events", timeout=12) as stream:
        first = event(stream)
        if not first["version"]:
            first = event(stream)
        version = first["version"]
        plus = next(op[1] for op in first["ops"] if op[2:4] == ["button", "plus"])
        click = Request(f"{url}click/{version}/{plus}", method="POST", headers={"Origin":url[:-1]})
        assert urlopen(click, timeout=5).status == 204
        ops = event(stream)["ops"]
        assert {op[0] for op in ops} == {"text", "update"}
        assert any(op[2] == "1" for op in ops)
        with urlopen(url+"events", timeout=5) as reconnect:
            assert any(op[2] == "1" for op in event(reconnect)["ops"])
        app.write_text(src.replace("initial={0}", 'initial={"bad"}'))
        assert "E0308" in event(stream)["error"]
        assert urlopen(click, timeout=5).status == 204
        assert any(op[2] == "2" for op in event(stream)["ops"])
        app.write_text(src.replace("initial={0}", "initial={41}"))
        fixed = event(stream)
        assert fixed["reset"] and fixed["version"] != version and not fixed["error"]
        assert any(op[2] == "4" for op in fixed["ops"])
    summary = [line.strip() for line in logs if "app.rs:" in line and " → " in line]
    assert len(summary) == 2 and '0 → "bad"' in summary[0] and '"bad" → 41' in summary[1], summary
    print("Preview, click patch, reconnect, type error, last good app and repair passed.")


    # The alternate entry can start without app.rs. Foreign source and output
    # directories deliberately contain files that cannot be decoded.
    app.unlink()
    foreign = project / "app.macos.rs"
    foreign.write_bytes(b"\xff")
    for directory in ("target", ".hidden"):
        folder = project / directory
        folder.mkdir()
        (folder / "unused.rs").write_bytes(b"\xff")

    android = project / "app.android.rs"
    android_l4 = project / "app.android.l4.rs"
    shared_l4 = project / "app.l4.rs"
    android.write_text(src.replace("Tally", "Android"))
    android_l4.write_text(src.replace("Tally", "Android L4"))
    shared_l4.write_text(src.replace("Tally", "Shared L4"))

    def assert_label(stream, label):
        update = event(stream)
        if not update["version"]:
            update = event(stream)
        assert update["reset"] and not update["error"], update
        assert any(op[0] == "text" and op[2] == label for op in update["ops"]), update

    def native_header():
        path = project / ".crusty/app.native"
        if path.exists():
            with path.open("rb") as artifact:
                return artifact.read(72)
        return b""

    def wait_for_native(previous):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            header = native_header()
            if len(header) == 72 and header != previous:
                return header
            time.sleep(.02)
        raise TimeoutError("preview did not save its native artifact")

    default_header = native_header()
    with watch(project, "--platform", "android", "--l4") as (url, _), \
         urlopen(url+"events", timeout=12) as stream:
        assert_label(stream, "Android L4")
        first_header = wait_for_native(default_header)
        android_l4.unlink()
        assert_label(stream, "Android")
        previous = wait_for_native(first_header)
        android.unlink()
        assert_label(stream, "Shared L4")
        l4_header = wait_for_native(previous)

    app.write_text(shared_l4.read_text())
    with watch(project, "--platform", "android") as (url, logs), \
         urlopen(url+"events", timeout=12) as stream:
        assert_label(stream, "Shared L4")
        ordinary_header = wait_for_native(l4_header)
    assert ordinary_header[8:40] != l4_header[8:40]
    assert ordinary_header[40:] == l4_header[40:]
    assert not any("native cache hit" in line for line in logs), logs
    with watch(project, "--platform", "android") as (url, logs), \
         urlopen(url+"events", timeout=12) as stream:
        assert_label(stream, "Shared L4")
    assert any("native cache hit" in line for line in logs), logs
    print("Platform entry selection, removal fallback and cache isolation passed.")
