"""Check platform-specific sources through directory, push and pull modes."""
import json
from pathlib import Path
import subprocess
import tempfile

EXE = (Path(__file__).resolve().parents[1] / "target/crusty/package/bin/crusty")
FLAGS = ["--platform", "android", "--l4"]
GOOD = "pub fn value() -> u32 { 1 }"
BAD = "pub fn value() -> u32 { false }"
ROOT = "mod port; pub fn value() -> u32 { port::value() }"


def directory(root):
    files = {
        "app.rs": 'compile_error!("wrong entry");',
        "app.android.l4.rs": ROOT,
        "port/mod.rs": BAD,
        "port/mod.l4.rs": BAD,
        "port/mod.android.rs": BAD,
        "port/mod.android.l4.rs": GOOD,
        "port/mod.macos.l4.rs": BAD,
    }
    (root / "port").mkdir()
    for name, text in files.items():
        (root / name).write_text(text)
    assert subprocess.run([EXE, "check", root, *FLAGS], timeout=20).returncode == 0
    archive = root / "guest.rlib"
    subprocess.run([EXE, "build", root, *FLAGS, "-o", archive], check=True, timeout=20)
    assert archive.read_bytes().startswith(b"!<arch>\n")
    (root / "port/mod.android.l4.rs").unlink()
    failed = subprocess.run(
        [EXE, "check", root, *FLAGS], text=True, capture_output=True, timeout=20
    )
    assert failed.returncode != 0 and "port/mod.android.rs" in failed.stderr, failed
    for invalid in ("../android", "Android", "android.l4"):
        rejected = subprocess.run(
            [EXE, "check", root, "--platform", invalid], text=True,
            capture_output=True, timeout=20,
        )
        assert rejected.returncode != 0 and "--platform expects" in rejected.stderr, rejected
    foreign = subprocess.run(
        [EXE, "check", root / "port/mod.macos.l4.rs", *FLAGS],
        text=True, capture_output=True, timeout=20,
    )
    assert foreign.returncode != 0 and "for platform macos" in foreign.stderr, foreign


def push():
    edits = [
        {"app.rs": ROOT, "port.rs": GOOD, "port.l4.rs": BAD,
         "port.android.rs": GOOD, "port.android.l4.rs": BAD},
        {"port.android.l4.rs": None},
        {"port.android.rs": None},
        {"port.l4.rs": None},
    ]
    result = subprocess.run(
        [EXE, "check", "--project", *FLAGS],
        input="".join(json.dumps(edit) + "\n" for edit in edits),
        text=True, capture_output=True, check=True, timeout=20,
    )
    assert [json.loads(line)["ok"] for line in result.stdout.splitlines()] == [
        False, True, False, True
    ], result


def pull():
    files = {"app.rs": ROOT, "port.rs": GOOD, "port.macos.rs": BAD}
    storage = {}
    platform_id = "01" * 32

    def exchange(child, *, persist=False, invalidate=()):
        request = {"op": "check", "persist": persist, "invalidate": invalidate}
        reads = []
        binary = b""
        while True:
            child.stdin.write(json.dumps(request).encode() + b"\n" + binary)
            child.stdin.flush()
            binary = b""
            reply = json.loads(child.stdout.readline())
            if "write" in reply:
                storage[reply["write"]] = child.stdout.read(reply["bytes"])
                request = True
            elif reply.get("binary"):
                binary = storage.get(reply["read"], b"")
                request = {"bytes": len(binary)} if binary else None
            elif "read" in reply:
                reads.append(reply["read"])
                request = files.get(reply["read"])
            else:
                return reply, reads

    def serve(flags, operation):
        child = subprocess.Popen(
            [EXE, "serve", "--platform-id", platform_id, *flags],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        )
        try:
            operation(child)
            child.stdin.close()
            assert child.wait(timeout=20) == 0
        finally:
            if child.poll() is None:
                child.kill()
                child.wait(timeout=20)
            child.stdout.close()

    def warm(child):
        reply, reads = exchange(child, persist=True)
        assert reply["ok"] and reply["snapshot"] == "missing", reply
        assert reads[:4] == ["app.android.l4.rs", "app.android.rs", "app.l4.rs", "app.rs"], reads
        assert "port.macos.rs" not in reads
        assert not exchange(child)[1]
        files["port.android.l4.rs"] = BAD
        reply, reads = exchange(child, invalidate=["port.android.l4.rs"])
        assert not reply["ok"] and reads == ["port.android.l4.rs"], (reply, reads)
        del files["port.android.l4.rs"]
        reply, reads = exchange(child, invalidate=["port.android.l4.rs"])
        assert reply["ok"] and reads == ["port.android.l4.rs"], (reply, reads)

    def expects(snapshot, ok):
        def test(child):
            reply, _ = exchange(child)
            assert reply["snapshot"] == snapshot and reply["ok"] is ok, reply
        return test

    serve(FLAGS, warm)
    serve(FLAGS, expects("restored", True))
    serve(["--platform", "macos", "--l4"], expects("discarded", False))
    serve([], expects("discarded", True))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        directory(Path(work))
    push()
    pull()
    print("Platform directory, pushed project, and VFS checks passed.")
