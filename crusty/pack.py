"""Package only precompiled rmeta inputs. The host links matching LLVM objects separately."""
from verify import *
for name in sys.argv[1:]:
    base=sdk(name)/rel
    dest=out/(name+'-packed')/rel
    dest.mkdir(parents=True,exist_ok=True)
    total=raw=0
    for dep in ['core','alloc','compiler_builtins']:
        src,=base.glob('lib'+dep+('-*.rmeta' if name=='stock' else '.rmeta'))
        data=src.read_bytes()
        frame=sp.check_output(['zstd','-q','-16','-c',src])
        packed=b'CRUSTY01'+len(data).to_bytes(8,'little')+frame
        assert sp.check_output(['zstd','-q','-dc'],input=frame)==data
        (dest/src.name).write_bytes(packed)
        raw+=len(data)
        total+=len(packed)
        print(name,dep,len(data),len(packed),flush=True)
    print('MiB',name,round(raw/2**20,3),round(total/2**20,3),flush=True)
    if name=='speed':
        import shutil
        package=out/'package'
        (package/'bin').mkdir(parents=True,exist_ok=True)
        # Publish by rename so rebuilding never mutates an SDK hard-linked
        # into an existing project.
        (package/rel).mkdir(parents=True,exist_ok=True)
        for src,dst in [(cc,package/'bin/crusty'),*((f,package/rel/f.name) for f in dest.glob('*.rmeta'))]:
            tmp=dst.with_suffix('.new')
            shutil.copy2(src,tmp)
            tmp.replace(dst)
        print('Crusty package MiB',round((cc.stat().st_size+total)/2**20,3))
