"""Remove architecture intrinsics from a private copy of core for metadata checks."""
import shutil
from pathlib import Path
import sys

original=Path(sys.argv[1])
dest=Path(sys.argv[2])
shutil.copytree(original/'core',dest/'core',dirs_exist_ok=True)
assert not (dest/'portable-simd').is_symlink()
shutil.copytree(original/'portable-simd',dest/'portable-simd',dirs_exist_ok=True)
for path in (dest/'portable-simd/crates/core_simd/src').glob('*.rs'):
    t=path.read_text()
    if 'target_arch = "aarch64"' in t:
        path.write_text(t.replace('target_arch = "aarch64"', 'any()'))
for name in ['stdarch']:
    if not (dest/name).exists():
        (dest/name).symlink_to(original/name, target_is_directory=True)
for name, old, new in [
    ('lib.rs', 'mod core_arch;', '#[cfg(any())]\nmod core_arch;'),
    ('arch.rs', 'pub use crate::core_arch::arch::*;', '#[cfg(any())]\npub use crate::core_arch::arch::*;'),
    ('slice/ascii.rs', 'all(target_arch = "aarch64", target_feature = "neon")', 'any()'),
    ('hint.rs', 'unsafe { crate::arch::aarch64::__isb(crate::arch::aarch64::SY) }', '()'),
]:
    p=dest/'core/src'/name
    t=p.read_text()
    assert old in t
    p.write_text(t.replace(old,new))

# No rustdoc in the embedded profile. Drop line documentation while
# retaining line numbers in the copied sources for compiler diagnostics.
shutil.copytree(original/'alloc',dest/'alloc',dirs_exist_ok=True)
for package in ('alloc','core','portable-simd'):
    for path in (dest/package).rglob('*.rs'):
        lines=path.read_text().splitlines(keepends=True)
        path.write_text(''.join('\n' if line.lstrip().startswith(('///','//!')) else line for line in lines))
