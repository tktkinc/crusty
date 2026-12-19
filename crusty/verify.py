"""Build the full Planes replay with the selected SDK and an independent LLVM oracle."""
from pathlib import Path
import os, subprocess as sp, sys, json, statistics as st,re
os.chdir(Path(__file__).resolve().parent.parent)
out=Path('target/crusty').resolve()
stock=Path('target/clif/alloc').resolve()
rel=Path('lib/rustlib/aarch64-apple-darwin/lib')
triple='aarch64-apple-darwin'
cc=out/f'app/target/{triple}/release/crusty'
rust=['rustc','+nightly-2026-11-25','--edition=2024','-O','-Cpanic=unwind','-Coverflow-checks=yes']
env=dict(PATH='/nonexistent',CLIF_OPT='1',TMIR_THREADS='1',TONIC_MOVES='1',TONIC_INLINE='150',TONIC_COPY_LIMIT='192')
def host():
    h=Path('planes-svg/host.rs').read_text().split('    if std::env::args().nth')[0]
    h=h.replace('mod replay;','').replace('fn main() {','#[unsafe(no_mangle)] pub extern "C" fn main() -> i32 {')
    for k,v in [('sin','sin'),('cos','cos'),('ln','log'),('exp','exp'),('sqrt','sqrt'),('atan2','atan2'),('powf','pow')]:
        args='x,y' if k in ['atan2','powf'] else 'x'
        h=h.replace('f64::'+k, f'|{args}| unsafe{{{v}({args})}}')
    r=Path('planes-svg/replay.rs').read_text().replace('use super::*;','').replace('use std::{fmt::Write, time::Instant};','use core::fmt::Write;')
    r=r.replace('std::env::args().any(|a| a == "--batch")','false').replace('std::fs::write("target/replay.json", json).unwrap();','output(1,json.as_bytes());')
    assert 'std::' not in r
    return (Path('crusty/host.rs').read_text()+h+'run(app,layers);0\n}\n'+r).encode()
def sdk(name):
    return stock if name=='stock' else out/name
def native(name):
    if name=='stock':return []
    base=out/name
    merged=base/'link'/rel
    merged.mkdir(parents=True,exist_ok=True)
    for p in [*(base/rel).glob('*.rmeta'),*(base/'native').glob('*.rlib')]:
        if not (merged/p.name).exists():(merged/p.name).symlink_to(p)
    return ['--sysroot',base/'link']
def app():
    return (Path('planes-svg/lib.rs').read_text().removeprefix('#![no_std]\n')+Path('planes-svg/scene.rs').read_text()).encode()
def build(name,compiler,packed):
    directory=out/(name+'-'+compiler)
    directory.mkdir(exist_ok=True)
    lib=directory/'libguest.rlib'
    if compiler=='llvm':
        sp.run(rust+['--crate-type=rlib','--crate-name=guest','-o',lib,'-'],input=b'#![no_std]\n'+app(),check=True)
    else:
        tool=cc
        sp.run([tool,out/(name+'-packed') if packed else sdk(name)],env=env,cwd=directory,input=app(),stdout=sp.DEVNULL,check=True)
    sp.run(rust+native(name)+['--extern',f'planes={lib}','-Aunused','-o',directory/'host','-'],input=host(),check=True)
    return directory/'host'
def replay(path):
    r=sp.run([path],capture_output=True,check=True)
    log=r.stderr.decode()
    feed,ticks=map(float,re.search(r'feed \+ layout ([.\d]+) ms, 240 timed layouts ([.\d]+)',log).groups())
    rows=[json.loads(l[6:]) for l in log.splitlines() if l.startswith('TIMES ')]
    assert len(rows)==3 and all(len(row)==267 for row in rows)
    return r.stdout,feed+ticks+st.median(map(sum,rows))
if __name__=='__main__':
    oracle,_=replay(build('stock','llvm',False))
    data=json.loads(oracle)
    assert len(data['frames'])==242 and len(data['events'])==267
    print('242 frames, 267 commits. Host KiB and median CPU ms')
    paths={name:build(name,'clif','--packed' in sys.argv) for name in sys.argv[1:] if name!='--packed'}
    results={name:[] for name in paths}
    for i in range(5):
        for name,path in list(paths.items())[::(-1 if i%2 else 1)]:
            actual,ms=replay(path)
            assert actual==oracle,name
            results[name].append(round(ms,2))
    for n,p in paths.items():print(n,round(p.stat().st_size/1024),st.median(results[n]),results[n])
