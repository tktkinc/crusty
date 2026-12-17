"""Warm Planes edits, early codegen reuse and VFS checkpoint restarts."""
import hashlib
import json
import os
from pathlib import Path
import statistics
import subprocess as sp
import tempfile
import time

from verify import app, native, out, rust

EXE = Path(os.getenv("CRUSTY_EXE", out / "package/bin/crusty")).resolve()
CACHE = ".crusty/build.cache"
APP = ".crusty/app.native"
PLATFORM = "42" * 32


def split_model(root):
    """Move the tree and keyed diff into a prebuilt Rust library."""
    text = app().decode()
    kind = text[text.index("#[derive(Clone, Copy, PartialEq, Debug)]\npub enum Kind"):text.index("#[derive(Clone, Default)]\npub struct Report")]
    tree = text[text.index("    use core::mem;"):text.index("    fn group(key:")]
    dom = text[text.index("    #[derive(Default, Debug, PartialEq)]\n    pub struct Changes"):text.rindex("}")]
    imports = "    use Element::{Rect, *};\n    use Key::{Flight, Index, Slot};\n"
    sdk = ("#![no_std]\nextern crate alloc;\nuse alloc::{vec::Vec,vec,string::String,collections::BTreeMap};\n"
           + kind + tree.replace("        fn new(", "        pub fn new(").replace(
               "        fn leaf(", "        pub fn leaf(") + dom)
    guest = text.replace(kind, "pub use widgets::Kind;\n").replace(
        tree, "    pub use widgets::{Element,Paint,Transform,Shape,Key,Tree,Changes,Dom};\n" + imports).replace(dom, "")
    sp.run(rust + native("speed") + ["-Aunused", "--crate-name=widgets", "--crate-type=rlib",
           "--emit=metadata,link", "--out-dir", root, "-"], input=sdk.encode(), check=True)
    return guest, ["--extern", f"widgets={root}/libwidgets.rmeta"]


class Worker:
    def __init__(self, root, flags, libs=(), store=None):
        self.store = store
        cmd = [EXE, "serve", *libs]
        flags = flags.copy()
        if "units" in flags:
            cmd += ["--build-cache", flags.pop("units")]
        if store is not None:
            cmd += ["--platform-id", PLATFORM]
        self.p = sp.Popen(cmd, cwd=root, stdin=sp.PIPE, stdout=sp.PIPE,
                          env={"PATH": "/no-tools", "CRUSTY_MONO_STATS": "1", **flags},
                          stderr=sp.PIPE)

    def __enter__(self):
        return self

    def __exit__(self, exc, *_):
        self.p.stdin.close()
        if exc:
            self.p.kill()
        _, status, stats = os.wait4(self.p.pid, 0)
        self.p.returncode = os.waitstatus_to_exitcode(status)
        self.rss = stats.ru_maxrss / 2**20
        self.p.stdout.close()
        self.p.stderr.close()
        assert not self.p.returncode or exc

    def build(self, src, save=False, name="planes", ok=True):
        msg = dict(project=name, op="build", invalidate=["app.rs"])
        if save:
            msg.update(persist=True, source_id=hashlib.sha256(src.encode()).hexdigest())
        payload = b""
        start = time.perf_counter()
        while True:
            self.p.stdin.write(json.dumps(msg).encode() + b"\n" + payload)
            self.p.stdin.flush()
            payload = b""
            line = self.p.stdout.readline()
            if not line:
                raise RuntimeError(self.p.stderr.read().decode())
            result = json.loads(line)
            assert result["project"] == name
            if "read" in result:
                if result.get("binary"):
                    assert result["read"] == CACHE
                    payload = self.store.get((name, CACHE), b"")
                    msg = {"bytes":len(payload)} if payload else None
                else:
                    assert result["read"] == "app.rs"
                    msg = src
            elif "write" in result:
                assert save and result["write"] in (APP, CACHE)
                data = self.p.stdout.read(result["bytes"])
                assert len(data) == result["bytes"]
                self.store[name, result["write"]] = data
                msg = True
            else:
                assert result["ok"] == ok, str(result)[:850]
                data = self.p.stdout.read(result["object_bytes"])
                result["wall"] = (time.perf_counter() - start) * 1000
                if ok:
                    tag, total, queries, us = self.p.stderr.readline().split()
                    assert tag == b"mono"
                    result.update(queries=int(queries), mono=int(us)/1000)
                return result, self.store[name, APP][80:] if save and ok else data


def units(n):
    return dict(units=str(n))


def run(root, rounds=6):
    original = app().decode()
    split, libs = split_model(root)
    modes = [("stock", {}, original, []), ("graph", units(1), original, []),
             ("16 no reuse", {**units(16),"CRUSTY_NO_CGU_REUSE":"1"}, original, []),
             ("16", units(16), original, []), ("32", units(32), original, []),
             ("split", {}, split, libs), ("split 16", units(16), split, libs),
             ("16 save", units(16), original, [])]
    def edit(src, i):
        return src.replace("36.1984", f"36.1984{i}")
    print("mode first_ms warm_ms mono_ms mono_queries units_reused object_KiB peak_MiB", flush=True)
    for label, flags, src, deps in modes:
        store = {} if "save" in label else None
        with Worker(root, flags, deps, store) as cc:
            rows = []
            for i in range(rounds + 1):
                r, obj = cc.build(edit(src, i), store is not None)
                if flags:
                    assert r["graph_loaded"] == (i > 0)
                rows.append(r)
            same, duplicate = cc.build(edit(src, rounds))
            assert obj == duplicate
        def med(key):
            return round(statistics.median(row.get(key, 0) for row in rows[1:]), 2)
        print(label, round(rows[0]["wall"], 2), med("wall"), med("mono"), med("queries"),
              med("cgu_reused"), round(len(obj)/1024), round(cc.rss,1), flush=True)
        if store is not None:
            with Worker(root, flags, deps, store) as restarted:
                result, restored = restarted.build(edit(src, rounds))
                assert result["snapshot"] == "restored" and restored == obj
                print("restore", round(result["wall"],2), "ms", result["cgu_reused"], "units",
                      len(store["planes", CACHE]), "cache bytes", flush=True)
            with Worker(root, flags, deps, store) as restarted:
                changed, new_obj = restarted.build(edit(src, rounds+1))
                assert changed["snapshot"] == "restored" and new_obj != obj
                print("restart + edit", round(changed["wall"],2), "ms", changed["cgu_reused"], "units")
    for label, needle, text in [("tap radius", "28.0;", "{}.0;"),
                                ("SVG color", "0xffb547", "0xffb54{}"),
                                ("layout", "size.x - s.x - 36.", "size.x - s.x - {}.")] :
        assert needle in original
        with Worker(root, units(16)) as cc:
            cc.build(original)
            edits = [cc.build(original.replace(needle,text.format(i)))[0] for i in range(1, rounds+1)]
            print(label, round(statistics.median(m["wall"] for m in edits), 2), "ms",
                  statistics.median(m["cgu_reused"] for m in edits), "units reused")


def paired(root, rounds=8):
    """Interleave the same edits to reduce clock speed and scheduler bias."""
    from contextlib import ExitStack
    source = app().decode()
    split, libs = split_model(root)
    for variants in [
        [("baseline", {}, source, []), ("graph", units(1), source, []),
         ("16", units(16), source, []), ("16 save", units(16), source, [])],
        [("16", units(16), source, []), ("16 no reuse", {**units(16), "CRUSTY_NO_CGU_REUSE":"1"}, source, []),
         ("32", units(32), source, []), ("split 16", units(16), split, libs)],
    ]:
        with ExitStack() as stack:
            rows = {name: [] for name, *_ in variants}
            workers = {name: stack.enter_context(Worker(root, flags, deps, {} if name == "16 save" else None))
                       for name, flags, _, deps in variants}
            for i in range(rounds+1):
                order = variants[i % len(variants):] + variants[:i % len(variants)]
                for name, _, src, _ in order:
                    result, _ = workers[name].build(src.replace("36.1984", f"36.1984{i}"), name == "16 save")
                    if i:
                        rows[name].append(result)
            for name, results in rows.items():
                print(name, "median ms", round(statistics.median(r["wall"] for r in results), 2),
                      "collection ms", round(statistics.median(r["mono"] for r in results),2),
                      "queries", statistics.median(r["queries"] for r in results), flush=True)


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser()
    parser.add_argument("--paired", action="store_true", help="rotate the order of the configurations on each edit")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        (paired if args.paired else run)(Path(tmp))
