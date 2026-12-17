"""Exercise the relocated compiler's virtual project protocol without a tool PATH."""
import json
import statistics
import subprocess as sp
import tempfile
from pathlib import Path


def check_project(exe):
    with tempfile.TemporaryDirectory() as work:
        disk = Path(work) / "disk.rs"
        disk.write_text("pub const VALUE: i32 = 42;")
        root = "mod views; pub fn count()->i32 {views::value()}"
        good = "pub fn value()->i32 {1}"
        bad = "pub fn value()->i32 {false}"
        edits = [
            {"app.rs": root, "views/mod.rs": "mod label; pub use label::value;",
             "views/label.rs": bad, "views/label.macos.rs": good,
             "views/label.android.rs": "compile_error!(\"wrong platform\");"},
            {"views/label.macos.rs": None},
            {"views/label.rs": good},
            {"views/label.rs": None},
            {"views/label.rs": "pub fn value( {"},
            {"views/label.rs": good},
            {"app.rs": "invalid", "../outside.rs": good},
            {},
            {"app.rs": f'#[path="{disk}"] mod disk; pub fn test()->i32{{disk::VALUE}}'},
            {"app.rs": root},
            {"app.rs": None},
            {"app.rs": root},
            {"app.rs": "pub fn warns(){let unused=3;}"},
            {"app.rs": root},
        ]
        edits.extend({"views/label.rs": good.replace("1",str(n))} for n in range(10))
        data = "".join(json.dumps(edit)+"\n" for edit in edits)
        result = sp.run([exe, "check", "--project"], cwd=work, env={"PATH":"/nonexistent"},
                        input=data, text=True, capture_output=True, check=True, timeout=30)
        replies = [json.loads(line) for line in result.stdout.splitlines()]
        assert len(replies) == len(edits), result
        for i, r in enumerate(replies):
            assert r["ok"] == (i not in {1,3,4,6,8,10}), (i,r)
            if i == 6:
                assert "invalid relative" in r["error"]
            else:
                assert "diagnostics" in r, (i,r)
        d = replies[1]["diagnostics"][0]
        assert d["code"]["code"] == "E0308"
        span = next(s for s in d["spans"] if s["is_primary"])
        assert span["file_name"] == "/app/views/label.rs"
        assert bad[span["byte_start"]:span["byte_end"]] == "false"
        assert replies[12]["diagnostics"][0]["level"] == "warning"
        assert list(Path(work).iterdir()) == [disk]
        print("Virtual project checks passed. Median of 10 warm edits",
              statistics.median(r["elapsed_us"] for r in replies[-10:]), "us")


if __name__ == "__main__":
    check_project(Path("target/crusty/package/bin/crusty").resolve())
