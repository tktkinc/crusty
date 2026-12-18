"""Crusty's development preview adapter. The guest runs in its own process."""
import argparse
from datetime import datetime
import errno
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import ipaddress
import json
import os
from pathlib import Path
import queue
import re
import secrets
import select
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import threading
import time

WEB = Path(__file__).resolve().parent
SDK = WEB.parent
EXE = SDK / "bin/crusty"
PLATFORM = bytes.fromhex((WEB / "platform").read_text())
START = time.monotonic() - (time.time_ns() - int(sys.argv[1])) / 1e9
CACHE = ".crusty/compiler.cache"
NATIVE = ".crusty/app.native"
PRINT = threading.Lock()


def log(message, stamp=None):
    with PRINT:
        stamp = stamp or datetime.now()
        print(f"{stamp.time().isoformat(timespec='milliseconds')}  {message}", flush=True)


def new(root):
    root = root.absolute()
    if root.exists():
        raise ValueError(f"{root} already exists")
    root.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=root.parent) as tmp:
        project = Path(tmp) / "project"
        shutil.copytree(WEB / "starter", project)
        (project / ".gitignore").write_text(".crusty/\n")
        (project / "crusty").write_text('#!/bin/sh\nexec "$(dirname "$0")/.crusty/sdk/bin/crusty" "$@"\n')
        (project / "crusty").chmod(0o755)
        for folder in ("bin", "lib", "web"):
            for src in (SDK / folder).rglob("*"):
                if src.is_file() and not src.is_symlink():
                    dest = project / ".crusty/sdk" / src.relative_to(SDK)
                    dest.parent.mkdir(exist_ok=True, parents=True)
                    try:
                        os.link(src, dest)
                    except OSError as exc:
                        if exc.errno not in (errno.EXDEV, errno.EPERM, errno.ENOTSUP):
                            raise
                        shutil.copy2(src, dest)
        project.rename(root)
    log(f"Created {root}")
    print(f"  cd {root}\n  ./crusty watch")


def sources(root, platform="macos", l4=False):
    suffixes = (f".{platform}.l4", f".{platform}", ".l4", "") if l4 else (f".{platform}", "")
    priorities = {suffix: rank for rank, suffix in enumerate(suffixes)}
    selected = {}
    for folder, dirs, names in os.walk(root):
        dirs[:] = [name for name in dirs
                   if not name.startswith(".") and name != "target"]
        for name in names:
            if name.startswith(".") or not name.endswith(".rs"):
                continue
            base, separator, suffix = name[:-3].partition(".")
            rank = priorities.get(separator + suffix)
            if rank is None:
                continue
            path = Path(folder) / name
            if path.is_symlink() or not path.is_file():
                continue
            key = str(path.with_name(base + ".rs").relative_to(root))
            if key not in selected or rank < selected[key][0]:
                selected[key] = (rank, path)
    return {name: path for name, (_, path) in selected.items()}


def preview_platform_id(platform, l4):
    # The watch adapter sends resolved logical paths to the compiler service.
    # Bind its persistent artifacts to the source selection as well as the SDK.
    if platform == "macos" and not l4:
        return PLATFORM
    mode = f"{platform}\0{int(l4)}".encode("ascii")
    return hashlib.sha256(b"crusty/watch/source-selection/v1\0" + PLATFORM + mode).digest()


def edit_summary(before, after):
    """Describe the first changed line without diffing the entire project."""
    names = sorted(k for k in before.keys() | after.keys() if before.get(k) != after.get(k))
    if not names:
        return "saved without source changes"
    key = names[0]
    label = ascii(key)[1:-1] if not key.isprintable() else key
    extra = f" (+{len(names)-1} more files)" if len(names) > 1 else ""
    if key not in before or key not in after:
        return ("added " if key in after else "removed ") + label + extra

    old, new = before[key].splitlines(), after[key].splitlines()
    i = 0
    while i < min(len(old), len(new)) and old[i] == new[i]:
        i += 1
    while min(len(old), len(new)) > i and old[-1] == new[-1]:
        old.pop()
        new.pop()
    if len(old) == len(new) == i:
        return f"{label} · line endings changed{extra}"
    a, b = (lines[i].strip() if i < len(lines) else "" for lines in (old, new))
    if a and b and a != b:
        # Keep whole words, numbers and quoted JSX values together.
        left, right = (re.findall(r'"[^"]*"|\w+|[^\w\s]', s) for s in (a, b))
        start = 0
        while start < min(len(left), len(right)) and left[start] == right[start]:
            start += 1
        while min(len(left), len(right)) > start and left[-1] == right[-1]:
            left.pop()
            right.pop()
        if min(len(left), len(right)) > start:
            a, b = (" ".join(tokens[start:]) for tokens in (left, right))

    def short(value):
        clean = "".join(c if c.isprintable() else " " for c in value)
        return clean[:35] + "…" if len(clean) > 36 else clean or "∅"

    detail = f"{short(a)} → {short(b)}" if a != b else "whitespace changed"
    count = max(len(old), len(new)) - i
    span = f" ({count} lines)" if count > 1 else ""
    return f"{label}:{i+1}  {detail}{span}{extra}"


def signature(paths):
    return {name: (path, st.st_mtime_ns, st.st_size, st.st_ino)
            for name, path in paths.items() for st in [path.stat()]}


def save(root, name, data):
    path = root / name
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as f:
        f.write(data)
    os.replace(f.name, path)


def cached(record, source, platform_id=PLATFORM):
    return (len(record) > 80 and record[:72] == b"CRMA64\0\x01"+platform_id+source
            and int.from_bytes(record[72:80], "little") == len(record)-80)


class Compiler:
    def __init__(self, root, platform_id=PLATFORM):
        self.root = root
        self.platform_id = platform_id
        self.files = {}
        self.proc = subprocess.Popen([EXE, "serve", "--platform-id", platform_id.hex()],
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     env={"PATH": "/no-tools"})

    def request(self, op, files, source, persist):
        changed = [k for k in self.files.keys() | files.keys() if self.files.get(k) != files.get(k)]
        self.files = files
        reply = {"op": op, "invalidate": changed, "persist": persist}
        if op == "build":
            reply["source_id"] = source.hex()
        blob = b""
        record = None
        while True:
            self.proc.stdin.write(json.dumps(reply, ensure_ascii=False).encode()+b"\n")
            if blob:
                self.proc.stdin.write(blob)
                blob = b""
            self.proc.stdin.flush()
            line = self.proc.stdout.readline()
            if not line:
                raise RuntimeError("compiler stopped")
            msg = json.loads(line)
            if "read" in msg:
                name = msg["read"]
                if msg.get("binary"):
                    path = self.root / CACHE
                    if name == CACHE and path.is_file() and path.stat().st_size <= 256 << 20:
                        blob = path.read_bytes()
                    reply = {"bytes": len(blob)} if blob else None
                else:
                    reply = files.get(name)
            elif "write" in msg:
                name = msg["write"]
                data = self.proc.stdout.read(msg["bytes"])
                if name not in (CACHE, NATIVE) or len(data) != msg["bytes"]:
                    raise RuntimeError("invalid artifact from compiler")
                if name == NATIVE:
                    if not cached(data, source, self.platform_id):
                        raise RuntimeError("incompatible native artifact")
                    record = data
                else:
                    save(self.root, name, data)
                reply = True
            else:
                if msg["object_bytes"]:
                    raise RuntimeError("unexpected unframed object")
                diagnostics = "\n".join(d["rendered"].rstrip() for d in msg.get("diagnostics", [])
                                        if d.get("rendered"))
                phase = "check + save" if op == "check" and persist else op
                if not msg["ok"]:
                    raise ValueError(f"{phase} failed in {msg['elapsed_us']/1000:.1f} ms\n"
                                     + (diagnostics or msg.get("error", "unknown error")))
                detail = f"  ·  {len(record)-80:,} bytes" if record else ""
                cache = msg.get("native_cache")
                if cache:
                    total = cache["hits"] + cache["misses"]
                    detail += f"  ·  {cache['hits']}/{total} function cache hits"
                log(f"{phase} OK  {msg['elapsed_us']/1000:.1f} ms" + detail)
                if diagnostics and not (op == "check" and persist):
                    print(diagnostics)
                return record


def stop(p):
    if p is None:
        return
    try:
        p.stdin.close()
        p.wait(timeout=.4)
    except (BrokenPipeError, subprocess.TimeoutExpired):
        p.kill()
        p.wait()
    p.stdout.close()


class Tree:
    """Keep only current nodes for new tabs and reconnections."""
    def __init__(self):
        self.nodes = {}
        self.children = {None: []}
        self.parent = {}

    def detach(self, node):
        if node in self.parent:
            self.children[self.parent.pop(node)].remove(node)

    def apply(self, ops):
        for kind, node, *args in ops:
            if kind in ("create", "replace", "text"):
                self.nodes[node] = ["text" if kind == "text" else "create", node, *args]
                self.children.setdefault(node, [])
            elif kind == "update":
                for i, value in enumerate(args):
                    if value is not None:
                        self.nodes[node][3+i] = value
            elif kind == "place":
                parent, before = args
                self.detach(node)
                siblings = self.children[parent]
                siblings.insert(len(siblings) if before is None else siblings.index(before), node)
                self.parent[node] = parent
            elif kind == "remove":
                self.detach(node)
                del self.nodes[node], self.children[node]

    def snapshot(self):
        return list(self.nodes.values()) + [
            ["place", child, parent, None] for parent, children in self.children.items()
            for child in children]


class Preview:
    def __init__(self):
        self.lock = threading.Lock()
        self.clients = set()
        self.proc = None
        self.tree = Tree()
        self.version = None
        self.error = ""
        self.frame = None

    def send(self, **msg):
        for client in self.clients:
            try:
                client.put_nowait(msg)
            except queue.Full:
                # A slow browser can resync from current state in one message.
                while True:
                    try:
                        client.get_nowait()
                    except queue.Empty:
                        break
                client.put_nowait(self.snapshot())

    def snapshot(self):
        return dict(reset=True, version=self.version, ops=self.tree.snapshot(), error=self.error)

    def fail(self, message):
        with self.lock:
            self.error = re.sub(r"\x1b\[[0-9;]*m", "", message)
            log(message)
            self.send(error=self.error)

    def mount(self, record, started):
        before = time.monotonic()
        p = subprocess.Popen([WEB/"host"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             env={"PATH": "/no-tools"})
        try:
            obj = memoryview(record)[80:]
            p.stdin.write(struct.pack("<I",len(obj)))
            p.stdin.write(obj)
            p.stdin.flush()
            if not select.select([p.stdout], [], [], 5)[0]:
                raise RuntimeError("guest timed out before first render")
            first = p.stdout.readline()
            if not first:
                raise RuntimeError("guest stopped before first render")
            ops = json.loads(first)
            tree = Tree()
            tree.apply(ops)
        except BaseException:
            stop(p)
            raise
        with self.lock:
            previous, self.proc = self.proc, p
            self.tree = tree
            self.version = secrets.token_hex(8)
            self.error = ""
            self.frame = started if self.clients else None
            self.frame_origin = "build start"
            self.send(reset=True, version=self.version, ops=ops, error="")
            now = time.monotonic()
            log(f"UI ready  {(now-before)*1000:.1f} ms native  ·  {len(ops)} ops  ·  "
                f"{(now-started)*1000:.1f} ms total")
        threading.Thread(target=self.listen, args=(p,), daemon=True).start()
        stop(previous)

    def listen(self, p):
        try:
            for line in p.stdout:
                ops = json.loads(line)
                with self.lock:
                    if self.proc is not p:
                        return
                    self.tree.apply(ops)
                    if ops:
                        self.send(version=self.version, ops=ops)
        finally:
            with self.lock:
                if self.proc is p:
                    self.error = "Guest stopped. Save a change to restart."
                    log(self.error)
                    self.send(error=self.error)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def local(self):
        host = self.headers.get("Host")
        if host not in self.server.hosts or self.headers.get("Origin", "http://"+host) != "http://"+host:
            self.send_error(403)
            return False
        return True

    def do_GET(self):
        if not self.local():
            return
        path = self.path.split("?")[0]
        if path == "/events":
            return self.stream()
        if path == "/":
            file, mime = WEB/"index.html", "text/html"
        elif path == "/client.js":
            file, mime = WEB/"client.js", "text/javascript"
        elif path == "/style.css":
            file, mime = self.server.project/"style.css", "text/css"
        else:
            return self.send_error(404)
        data = file.read_bytes() if file.is_file() and not file.is_symlink() else b""
        self.send_response(200)
        self.send_header("Content-Type", mime+"; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Security-Policy", "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'")
        self.end_headers()
        self.wfile.write(data)

    def stream(self):
        preview = self.server.preview
        client = queue.Queue(maxsize=32)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        with preview.lock:
            preview.clients.add(client)
            if preview.version and not preview.clients and preview.frame is None:
                preview.frame = time.monotonic()
                preview.frame_origin = "browser connection"
            client.put_nowait(preview.snapshot())
        try:
            while True:
                try:
                    msg = client.get(timeout=5)
                    self.wfile.write(b"data: "+json.dumps(msg).encode()+b"\n\n")
                except queue.Empty:
                    self.wfile.write(b"event: heartbeat\ndata: {}\n\n")
        except (OSError, ConnectionError):
            pass
        finally:
            with preview.lock:
                preview.clients.discard(client)

    def do_POST(self):
        if not self.local():
            return
        preview = self.server.preview
        route = self.path.strip("/").split("/")
        status = 409
        with preview.lock:
            if preview.version and route == ["frame", preview.version]:
                if preview.frame:
                    log(f"browser frame confirmed  {(time.monotonic()-preview.frame)*1000:.1f} ms since {preview.frame_origin}")
                    preview.frame = None
                status = 204
            elif (len(route)==3 and route[:2]==["click",preview.version] and
                  route[2].isascii() and route[2].isdigit() and len(route[2])<=16):
                node = int(route[2])
                state = preview.tree.nodes.get(node)
                if state and state[0]=="create" and state[2]=="button" and not state[4]:
                    try:
                        preview.proc.stdin.write(struct.pack("<Q",node))
                        preview.proc.stdin.flush()
                        status=204
                    except BrokenPipeError:
                        pass
        self.send_response(status)
        self.end_headers()


def watch(project, addr, port, platform="macos", l4=False):
    log("crusty watch", datetime.fromtimestamp(int(sys.argv[1]) / 1e9))
    root = project.resolve()
    if not root.is_dir() or "app.rs" not in sources(root, platform, l4):
        raise ValueError(f"missing app.rs in {root}")
    if (root/".crusty").is_symlink():
        raise ValueError("expected a local .crusty directory")
    (root/".crusty").mkdir(exist_ok=True)
    if addr.is_unspecified or addr.is_multicast:
        raise ValueError("choose a specific local IPv4 address")
    server = ThreadingHTTPServer((str(addr),port),Handler)
    suffix = "" if server.server_port == 80 else f":{server.server_port}"
    server.hosts = {f"{addr}{suffix}"}
    if addr.is_loopback:
        server.hosts.add(f"localhost{suffix}")
    server.project = root
    server.preview = preview = Preview()
    threading.Thread(target=server.serve_forever,daemon=True).start()
    log(f"Watching {root}  ·  http://{addr}{suffix}/")
    platform_id = preview_platform_id(platform, l4)
    compiler = None
    seen = css = None
    files = {}
    first = True
    checkpoint = None
    try:
        while True:
            try:
                style = root/"style.css"
                stamp = style.stat().st_mtime_ns if style.exists() else 0
                if css is not None and stamp != css:
                    with preview.lock:
                        preview.send(css=True)
                    log("stylesheet updated")
                css = stamp
                paths = sources(root, platform, l4)
                sig = signature(paths)
                if seen != sig:
                    checkpoint = None
                    started = START if first else time.monotonic()
                    if not first:
                        time.sleep(.015)
                        paths = sources(root, platform, l4)
                        sig = signature(paths)
                    seen = sig
                    updated = {name:path.read_text() for name,path in paths.items()}
                    if not first:
                        log(edit_summary(files, updated))
                    files = updated
                    source = hashlib.sha256(json.dumps(files, sort_keys=True).encode()).digest()
                    native = root/NATIVE
                    record = native.read_bytes() if native.is_file() and native.stat().st_size <= 64<<20 else b""
                    hit = cached(record, source, platform_id)
                    if hit:
                        log("native cache hit")
                        preview.mount(record,started)
                    else:
                        if compiler is None:
                            compiler=Compiler(root, platform_id)
                        # A build already type-checks. Leave the standalone
                        # check for an idle moment to refresh the checkpoint.
                        record=compiler.request("build",files,source,True)
                        preview.mount(record,started)
                        save(root,NATIVE,record)
                    checkpoint = time.monotonic() + 0.75
                    first=False
                elif checkpoint is not None and time.monotonic() >= checkpoint:
                    checkpoint = None
                    if compiler is None:
                        compiler = Compiler(root, platform_id)
                    compiler.request("check", files, source, True)
            except (OSError, RuntimeError, ValueError) as exc:
                first=False
                preview.fail(str(exc))
                if compiler and compiler.proc.poll() is not None:
                    stop(compiler.proc)
                    compiler=None
            time.sleep(.06)
    finally:
        with preview.lock:
            proc, preview.proc = preview.proc, None
        stop(proc)
        if compiler:
            stop(compiler.proc)
        server.shutdown()
        server.server_close()


def main():
    parser=argparse.ArgumentParser(prog="crusty")
    cmds=parser.add_subparsers(dest="cmd",required=True)
    cmds.add_parser("new").add_argument("directory",type=Path)
    serve=cmds.add_parser("watch")
    serve.add_argument("directory",type=Path,nargs="?",default=Path("."))
    serve.add_argument("--addr", type=ipaddress.IPv4Address, default="127.0.0.1",
                       help="specific local IPv4 address (default 127.0.0.1)")
    serve.add_argument("--port",type=int,default=5173)
    serve.add_argument("--platform", default="macos", metavar="NAME",
                       help="select source variants (default macos)")
    serve.add_argument("--l4", action="store_true", help="include L4 source variants")
    args=parser.parse_args(sys.argv[2:])
    if args.cmd=="new":
        new(args.directory)
    else:
        if not 0 <= args.port <= 65535:
            parser.error("port must be between 0 and 65535")
        if not re.fullmatch(r"[a-z][a-z0-9]{0,31}", args.platform):
            parser.error("--platform expects a lowercase platform name with optional digits")
        watch(args.directory, args.addr, args.port, args.platform, args.l4)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_:sys.exit(0))
    try:
        main()
    except KeyboardInterrupt:
        pass
    except (ValueError,OSError) as error:
        sys.exit(f"crusty: {error}")
