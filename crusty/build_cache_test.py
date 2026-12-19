"""Restore trusted per-project VFS state and run bundled native objects in process."""
from pathlib import Path
import subprocess as sp
import tempfile

from build_cache_bench import Worker, APP, CACHE, units
from verify import app
from counter_link import runtime


def test(root):
    store = {}
    flags = units(16)
    source = Path("ui/fixtures/counter.rs").read_text()
    source += '\n#[inline(never)] pub extern "C-unwind" fn start() -> i32 { demo() }\n'
    edited = source.replace("initial={1}", "initial={2}").replace("{ demo() }", "{ demo().wrapping_sub(1) }")
    with Worker(root, flags, store=store) as first:
        info, original = first.build(source, save=True)
        assert info["snapshot"] == "missing" and info["cgu_count"] > 1
        assert original.startswith(b"CRCGU001")
        snapshot = store["planes", CACHE]
        assert info["build_cache_bytes"] == len(snapshot)
        first.build(source.replace("initial={1}", 'initial={"oops"}'), save=True, ok=False)
        assert store["planes", CACHE] == snapshot and store["planes", APP][80:] == original
        same, obj = first.build(source)
        assert same["cgu_count"] == same["cgu_reused"] and obj == original
    with Worker(root, flags, store=store) as second:
        info, obj = second.build(edited, save=True)
        assert info["snapshot"] == "restored" and info["graph_loaded"]
        assert 0 < info["cgu_reused"] < info["cgu_count"] and obj != original, info
        assert info["native_cache"]["hits"] > 0
        store["other", CACHE] = snapshot
        assert second.build(source, name="other")[0]["snapshot"] == "discarded"
    with Worker(root, flags, store=store) as third:
        info, obj2 = third.build(edited)
        assert info["snapshot"] == "restored" and info["cgu_reused"] == info["cgu_count"]
        assert obj2 == obj
    store["planes", CACHE] = snapshot[:-1]
    with Worker(root, flags, store=store) as clean:
        info, fresh = clean.build(edited)
        assert info["snapshot"] == "discarded" and not info["graph_loaded"]
    planes = app().decode() + """
#[inline(never)] pub extern "C-unwind" fn start() -> i32 {
    let mut app = App::new(Math{sin: |_|0., cos: |_|1., log: |_|0., exp: |_|1., sqrt: |_|0., atan2: |_,_|0., pow: |_,_|1.});
    let layers=scene::Layers{ready:[false;24],revealed:false,airports:vec![],home:None};
    let mut dom = scene::Dom::default();
    let changes = dom.commit(layers.window(app.window(0)));
    assert!(changes.created>0);
    assert!(dom.root.unwrap().find(&scene::Key::Slot("loading")).is_some());
    3
}
"""
    inputs = [planes.replace("36.1984","36.1985"), planes,
              planes.replace("28.0;", "29.0;"), planes.replace("0xffb547","0xffb548")]
    with Worker(root, flags) as fast, Worker(root, {**flags, "CRUSTY_NO_CGU_REUSE":"1",
                                                   "CRUSTY_NO_NATIVE_CACHE":"1"}) as full:
        for src in inputs:
            _, bundle = fast.build(src)
            assert bundle == full.build(src)[1]
    _, exe, _ = runtime(root, extra_imports=["fmod"])
    for data in [original, obj, fresh, bundle]:
        result = sp.run([exe], input=len(data).to_bytes(4, "little") + data, check=True,
                        timeout=10, capture_output=True, env={"PATH":"/no-tools"})
        assert result.stdout.startswith(b"3 ")
    print("VFS corruption, namespace, error recovery, restart and bundled counter and Planes execution passed.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        test(Path(tmp))
