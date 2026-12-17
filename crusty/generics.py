"""Keep component, scale and length generic. Pass panel identity as data."""
from pathlib import Path
from bench import bench
from verify import native, rust, sp

original=Path('cases/dashboard.rs').read_text()
shared=original
for item in ['Props','Hooks','Card']:
    shared=shared.replace(f'{item}<const ID: usize>',item).replace(f'{item}<ID>',item)
for a,b in [
    ('const ID: usize, const SCALE: i64','const SCALE: i64'),
    ('Row<ID, ', 'Row<'),
    ('fn render(p:', 'fn render(id: usize, p:'),
    ('C::render(p,', 'C::render(id, p,'),
    ('100 + ID as i64','100 + id as i64'),
    ('fn reconcile<C: Component>(', 'fn reconcile<C: Component>(id:usize,'),
    ('reconcile::<C>(&mut', 'reconcile::<C>(id, &mut'),
    ('const N: usize>(seed:', 'const N: usize>(id:usize, seed:'),
    ('>(seed + ID as i64, frames)', '>(ID, seed + ID as i64, frames)'),
    ('>(seed + 2 * ID as i64, frames)', '>(ID, seed + 2 * ID as i64, frames)'),
]:
    assert a in shared
    shared=shared.replace(a,b)

def verify(tmp,src):
    # Compare the final edited library with the original specialization under LLVM.
    assert b'107 + ' in src
    lib=Path(tmp)/'libguest.rlib'
    host=Path('crusty/host.rs').read_text()+'\nmod reference {\n'+original.replace('100 + ','107 + ')+"""
}
#[unsafe(no_mangle)]
pub extern "C" fn main() -> i32 {
    for i in 0..1024 { assert_eq!(guest::run(i),reference::run(i)); }
    0
}
"""
    exe=Path(tmp)/'test'
    sp.run(rust+native('speed')+['--extern',f'guest={lib}','-Aunused','-o',exe,'-'],
           input=host.encode(),check=True)
    sp.run([exe],check=True)
    print('1024 seeds matched, rlib bytes',lib.stat().st_size)

for label,text in [('typed-id',original),('value-id',shared)]:
    for check in (True,False):
        bench('speed-packed',check,text.encode(),b'100 + ',label,None if check else verify)
