"""Check platform-specific sources through directory, push and pull modes."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

EXE = Path(os.environ.get("CRUSTY_TEST_EXE", Path(__file__).resolve().parents[1] / "target/crusty/package/bin/crusty"))
FLAGS = ["--platform", "android"]
GOOD = "pub fn value() -> u32 { 1 }"
BAD = "pub fn value() -> u32 { false }"
ROOT = "mod port; pub fn value() -> u32 { port::value() }"


def directory(root):
    files = {
        "app.rs": 'compile_error!("wrong entry");',
        "app.android.rs": ROOT,
        "app.android.l4.rs": BAD,
        "port/mod.rs": BAD,
        "port/mod.l4.rs": BAD,
        "port/mod.android.rs": GOOD,
        "port/mod.android.l4.rs": BAD,
        "port/mod.macos.rs": BAD,
    }
    (root / "port").mkdir()
    for name, text in files.items():
        (root / name).write_text(text)
    assert subprocess.run([EXE, "check", root, *FLAGS], timeout=20).returncode == 0
    archive = root / "guest.rlib"
    subprocess.run([EXE, "build", root, *FLAGS, "-o", archive], check=True, timeout=20)
    assert archive.read_bytes().startswith(b"!<arch>\n")
    (root / "port/mod.android.rs").write_text(BAD)
    failed = subprocess.run(
        [EXE, "check", root, *FLAGS], text=True, capture_output=True, timeout=20
    )
    assert failed.returncode != 0 and "port/mod.android.rs" in failed.stderr, failed
    (root / "port/mod.android.rs").unlink()
    (root / "port/mod.rs").write_text(GOOD)
    subprocess.run([EXE, "check", root, *FLAGS], check=True, timeout=20)
    for invalid in ("../android", "Android", "android.l4", "l4"):
        rejected = subprocess.run(
            [EXE, "check", root, "--platform", invalid], text=True,
            capture_output=True, timeout=20,
        )
        assert rejected.returncode != 0 and "--platform expects" in rejected.stderr, rejected
    foreign = subprocess.run(
        [EXE, "check", root / "port/mod.macos.rs", *FLAGS],
        text=True, capture_output=True, timeout=20,
    )
    assert foreign.returncode != 0 and "for platform macos" in foreign.stderr, foreign
    retired = subprocess.run(
        [EXE, "check", root / "app.android.l4.rs"], text=True, capture_output=True, timeout=20
    )
    assert retired.returncode != 0 and "retired source profile" in retired.stderr, retired
    removed_flag = subprocess.run(
        [EXE, "check", root, "--l4"], text=True, capture_output=True, timeout=20
    )
    assert removed_flag.returncode != 0 and "unexpected argument --l4" in removed_flag.stderr


def push():
    edits = [
        {"app.rs": ROOT, "port.rs": GOOD, "port.l4.rs": BAD,
         "port.android.rs": GOOD, "port.android.l4.rs": BAD},
        {"port.android.rs": BAD},
        {"port.android.rs": None},
    ]
    result = subprocess.run(
        [EXE, "check", "--project", *FLAGS],
        input="".join(json.dumps(edit) + "\n" for edit in edits),
        text=True, capture_output=True, check=True, timeout=20,
    )
    assert [json.loads(line)["ok"] for line in result.stdout.splitlines()] == [
        True, False, True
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
        assert reads[:2] == ["app.android.rs", "app.rs"], reads
        assert not any(name.endswith(".l4.rs") for name in reads), reads
        assert "port.macos.rs" not in reads
        assert not exchange(child)[1]
        files["port.android.rs"] = BAD
        reply, reads = exchange(child, invalidate=["port.android.rs"])
        assert not reply["ok"] and reads == ["port.android.rs"], (reply, reads)
        del files["port.android.rs"]
        reply, reads = exchange(child, invalidate=["port.android.rs"])
        assert reply["ok"] and reads == ["port.android.rs"], (reply, reads)

    def expects(snapshot, ok):
        def test(child):
            reply, _ = exchange(child)
            assert reply["snapshot"] == snapshot and reply["ok"] is ok, reply
        return test

    serve(FLAGS, warm)
    serve(FLAGS, expects("restored", True))
    serve(["--platform", "macos"], expects("discarded", False))
    serve([], expects("discarded", True))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        directory(Path(work))
    push()
    pull()
    print("Platform directory, pushed project, and VFS checks passed.")
