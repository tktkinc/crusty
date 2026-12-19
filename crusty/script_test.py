"""Exercise native scripts in a relocated SDK without a tool search path."""
import json
from pathlib import Path
import struct
import subprocess as sp
import tempfile


def check_scripts(exe):
    host = exe.parent.parent / "web/host"
    with tempfile.TemporaryDirectory() as tmp:
        options = dict(env={"PATH": "/no-tools"}, cwd=tmp, timeout=10, capture_output=True)

        def run(text, code=0, check=False):
            result = sp.run([exe, "run", *(["--check"] if check else []), "-"],
                            input=text.encode(), **options)
            assert result.returncode == code, result
            return result

        example = Path("cases/script.rs").resolve()
        assert sp.run([exe, "run", example], check=True, **options).stdout == b"Input [3, 5, 13]\n42\n"
        assert run('println!("ok");').stdout == b"ok\n"
        assert run('panic!("check only")', check=True).stdout == b""
        assert b"E0308" in run('let _: u32 = false;', 1).stderr
        assert b"unsafe" in run('unsafe {}', 1).stderr
        assert b"script failed" in run('panic!("script failed")', 101).stderr
        source = """use ui::prelude::*;
let _view = jsx! { <>"ready"</> };
let tasks = executor::Executor::new(core::task::Waker::noop().clone());
tasks.live_tasks() + 42 // trailing comment"""
        assert run(source).stdout == b"42\n"
        assert not list(Path(tmp).iterdir())

        with sp.Popen([exe, "serve", "--build-cache", "16"], stdin=sp.PIPE, stdout=sp.PIPE,
                      cwd=tmp, env=options["env"]) as proc:
            def request(text, op="build", script=True):
                msg = dict(op=op, script=script, invalidate=["app.rs"])
                proc.stdin.write(json.dumps(msg).encode() + b"\n")
                proc.stdin.flush()
                assert json.loads(proc.stdout.readline()) == {"read": "app.rs"}
                proc.stdin.write(json.dumps(text).encode() + b"\n")
                proc.stdin.flush()
                reply = json.loads(proc.stdout.readline())
                assert reply["ok"], reply
                obj = proc.stdout.read(reply["object_bytes"])
                if op == "check":
                    assert not obj
                    return
                return sp.run([host, "--script"] if script else [host],
                              input=struct.pack("<I", len(obj)) + obj, **options)

            request(source, op="check")
            assert request(source).stdout == b"42\n"
            assert request(source.replace("42", "43")).stdout == b"43\n"
            app = Path("web/starter/app.rs").read_text()
            broken = app.replace("let n = count.get();",
                                 'let n = count.get(); if n == 0 { panic!("render failed"); }')
            failed = request(broken, script=False)
            assert failed.returncode == 101 and b"render failed" in failed.stderr, failed
            fixed = request(app, script=False)
            assert fixed.returncode == 0 and json.loads(fixed.stdout)[0][0] == "create", fixed
            proc.stdin.close()
            assert proc.wait(timeout=5) == 0
    print("Script file, stdin, diagnostics, VFS edits and preview panic recovery passed.")


if __name__ == "__main__":
    check_scripts(Path("target/crusty/package/bin/crusty").resolve())
