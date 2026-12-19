"""Compare one native app linked with the SDK vs loading it into a prebuilt host."""
import json
from pathlib import Path
import statistics
import struct
import subprocess as sp
import tempfile
import time

from serve_test import loader_flags, toolchain
from verify import native, out, rel, rust


def runtime(work, web=False, extra_imports=()):
    # All tooling here runs at SDK build time. Include UI once in a static
    # library shared by the two variants, independent of the app's imports.
    archive = work / "libruntime.a"
    source = Path("crusty/host.rs").read_bytes() + b"\nextern crate ui;\n"
    extra = []
    if web:
        source += b"extern crate web;\nextern crate executor;\nextern crate script;\n"
        extra = ["--extern", f"script={work}/libscript.rmeta", "--extern", f"script={work}/libscript.rlib",
                 "--extern", f"executor={out}/ui/libexecutor.rlib", "--extern", f"executor={out}/package/{rel}/libexecutor.rmeta",
                 "--extern", f"web={work}/libweb.rmeta", "--extern", f"web={work}/libweb.rlib"]
    sp.run(rust + native("speed") + extra + ["--cfg", "loaded", "--crate-name=runtime", "--crate-type=staticlib",
           "--extern", f"ui={out}/ui/libui.rlib",
           "--extern", f"ui={out}/package/{rel}/libui.rmeta",
           "-Aunused", "-o", archive, "-"], input=source, check=True)
    symbols = sp.check_output(["nm", "-gU", archive], text=True, stderr=sp.DEVNULL)
    names = {"memcpy", "memset", "memmove", "memcmp", *extra_imports}
    for line in symbols.splitlines():
        parts = line.split()
        if len(parts) == 3 and parts[2].startswith("__R") and "." not in parts[2]:
            names.add(parts[2][1:])
    names = sorted(names)
    with (work / "exports.h").open("w") as header:
        for i, name in enumerate(names):
            assert name.isascii() and name.replace("_", "").isalnum()
            print(f'extern const char sym{i} __asm__("_{name}");', file=header)
        print("static const struct {const char *name; const void *ptr;} exports[] = {", file=header)
        for i, name in enumerate(names):
            print(f'{{"{name}", &sym{i}}},', file=header)
        print("};", file=header)
    bridge = work / "libloader.dylib"
    install = ["-Clink-arg=-Wl,-install_name,@loader_path/libloader.dylib"] if web else []
    sp.run(["rustc", toolchain, *install, "--edition", "2024", "-O", "-Cpanic=unwind", "-Cstrip=symbols",
            "--crate-type=cdylib", "crusty/counter_loader.rs", *loader_flags(),
            "-o", bridge], check=True)
    host = work / "resident"
    sp.run(["clang", "-O2", "-DLOAD", "-I", work, "-Icrusty", "web/main.c" if web else "crusty/counter_main.c",
            archive, bridge, "-Wl,-dead_strip,-x", "-o", host], check=True)
    return archive, host, bridge


def compile_guest(cwd, count):
    exe = out / "package/bin/crusty"
    src = Path("ui/fixtures/counter.rs").read_text()
    src += '\npub extern "C-unwind" fn start() -> i32 { demo() }\n'
    with sp.Popen([exe, "serve"], stdin=sp.PIPE, stdout=sp.PIPE, cwd=cwd,
                  env={"PATH": "/no-tools"}) as child:
        for i in range(count):
            # A different literal for every edit while keeping the result
            # constant. The in-guest assertion checks both click handlers.
            text = src.replace("initial={1}", f"initial={{{i+1}}}").replace(
                "start() -> i32 { demo() }", f"start() -> i32 {{ demo().wrapping_sub({i}) }}")
            request = {"op":"build","invalidate":["app.rs"]}
            child.stdin.write(json.dumps(request).encode()+b"\n")
            child.stdin.flush()
            assert json.loads(child.stdout.readline()) == {"read":"app.rs"}
            child.stdin.write(json.dumps(text).encode()+b"\n")
            child.stdin.flush()
            reply = json.loads(child.stdout.readline())
            assert reply["ok"], reply
            yield child.stdout.read(reply["object_bytes"]),reply["elapsed_us"]/1000
        child.stdin.close()
        assert child.wait(timeout=5)==0


def run(work, rounds=15):
    archive, host, bridge = runtime(work)
    empty = work/"empty"
    empty.mkdir()
    guest = work/"guest.o"
    direct = work/"linked"
    main = work/"main.o"
    sdk = sp.check_output(["xcrun","--show-sdk-path"],text=True).strip()
    sdk_version = sp.check_output(["xcrun", "--show-sdk-version"], text=True).strip()
    ld = sp.check_output(["xcrun","--find","ld"],text=True).strip()
    cmd = [ld,"-arch","arm64","-platform_version","macos","14.0",sdk_version,"-syslibroot",sdk,
           "-dead_strip","-x",main,guest,archive,bridge,"-lSystem","-o",direct]
    rows=[]
    def launch(path):
        return sp.Popen([path],stdin=sp.PIPE,stdout=sp.PIPE,cwd=empty,env={"PATH":"/no-tools"})
    def measure(proc,blob,t):
        if blob:
            proc.stdin.write(struct.pack("<I",len(blob))+blob)
            proc.stdin.flush()
        result=proc.stdout.readline()
        elapsed=(time.perf_counter_ns()-t)/1e6
        assert result,proc.poll()
        value,load,first=map(int,result.split())
        assert value==3
        steady=float(proc.stdout.readline())
        return elapsed,load/1e6,first/1000,steady
    with launch(host) as resident:
        for i,(obj,build) in enumerate(compile_guest(empty,rounds+1)):
            if not i:
                guest.write_bytes(obj)
                syms=sp.check_output(["nm","-gU",guest],text=True)
                entry,=[s.split()[-1] for s in syms.splitlines() if s.endswith("5guest5start")]
                sp.run(["clang","-mmacosx-version-min=14.0","-O2",f'-DENTRY="{entry}"',"-c","crusty/counter_main.c","-o",main],check=True)
            t=time.perf_counter_ns()
            guest.write_bytes(obj)
            sp.run(cmd,check=True)
            link=(time.perf_counter_ns()-t)/1e6
            times={}
            for key in (["static","relaunch","fresh","resident"] if i%2 else ["resident","fresh","static","relaunch"]):
                t=time.perf_counter_ns()
                if key=="resident":
                    times[key]=measure(resident,obj,t)
                else:
                    with launch(host if key=="fresh" else direct) as p:
                        times[key]=measure(p,obj if key=="fresh" else None,t)
                        p.stdin.close()
                        assert p.wait(timeout=5)==0
            if i:
                rows.append(dict(build=build,link=link,**times))
        resident.stdin.close()
        assert resident.wait(timeout=5)==0
    assert not list(empty.iterdir())
    print("Bytes:",{p.name:p.stat().st_size for p in (guest,direct,host,bridge,archive)})
    print("Warm rounds",rounds,"median ms", {k:statistics.median(r[k] for r in rows) for k in ("build","link")})
    for k in ("static","relaunch","fresh","resident"):
        values=[statistics.median(r[k][i] for r in rows) for i in range(4)]
        total=statistics.median(r["build"]+(r["link"] if k=="static" else 0)+r[k][0] for r in rows) if k!="relaunch" else None
        print(k,"to result ms, bind ms, first call us, steady ns, build to result ms:",
              *[round(v,4) for v in values], round(total,4) if total else "already built")
    return rows


if __name__=="__main__":
    with tempfile.TemporaryDirectory() as tmp:
        run(Path(tmp))
