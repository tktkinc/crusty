"""One-thread worker timings, excluding the protocol, process startup and final host link."""
from tempfile import TemporaryDirectory
from verify import app, cc, env, os, out, rel, sdk, sp, st, sys

def bench(name, check, source=app(), edit=b'28.0;', label='planes', verify=None):
    assert source.count(edit)==1
    root=sdk(name)
    size=(cc.stat().st_size+sum(p.stat().st_size for p in (root/rel).glob('*.rmeta')))/2**20
    with TemporaryDirectory(dir=out) as tmp:
        args=[cc,root,'--worker']
        if check:
            args.append('--check')
        p=sp.Popen(args,env=dict(env,TONIC_MEMORY_CHECK='1'),cwd=tmp,stdin=sp.PIPE,stdout=sp.PIPE)
        times=[]
        for i in range(8):
            number=edit.split(b'.')[0].split()[0]
            src=source.replace(edit,edit.replace(number,str(int(number)+i).encode()))
            p.stdin.write(f'{len(src)}\n'.encode()+src)
            p.stdin.flush()
            us,n=map(int,p.stdout.readline().split())
            assert len(p.stdout.read(n))==n
            times.append(us/1000)
        p.stdin.close()
        _,status,usage=os.wait4(p.pid,0)
        p.returncode=os.waitstatus_to_exitcode(status)
        assert p.returncode==0
        print(label,name,'check' if check else 'build',*(round(x,2) for x in
              (size,times[0],st.median(times[1:]),usage.ru_maxrss/2**20)),flush=True)
        if verify:
            verify(tmp,src)

if __name__=='__main__':
    print('case SDK mode total_MiB first_ms warm_median_ms peak_RSS_MiB')
    for name in sys.argv[1:]:
        bench(name,True)
        if not name.startswith('check'):
            bench(name,False)
