"""Integration smoke test for the installed SDK, watch server and native UI."""
from contextlib import contextmanager
from pathlib import Path
import json
import subprocess
import tempfile
from urllib.request import urlopen, Request


@contextmanager
def watch(project):
    logs = []
    with subprocess.Popen(["./crusty", "watch", "--port", "0"], cwd=project,
                          stdout=subprocess.PIPE, text=True) as proc:
        try:
            for line in proc.stdout:
                if "http://" in line:
                    yield line.split()[-1], logs
                    return
            raise RuntimeError("watch failed to start")
        finally:
            proc.terminate()
            proc.wait(timeout=5)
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
