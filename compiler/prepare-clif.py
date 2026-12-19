"""Wire the rustc-dev adapter to our local compiler crates, without rustc_driver."""
import re, sys
from pathlib import Path
root=Path(sys.argv[1])
cg=root/'compiler/rustc_codegen_cranelift'
p=cg/'src/lib.rs'
s=p.read_text().replace('#![feature(rustc_private)]','')
s=re.sub(r'// This prevents duplicating functions.*?extern crate rustc_driver;', '', s, flags=re.S)
s=s.replace('extern crate rustc_log;','').replace('use rustc_log::tracing::info;', 'use tracing::info;')
s=s.replace('Os::MacOs => vec![sym::neon,', 'Os::MacOs => vec![Symbol::intern("fp-armv8"), sym::neon,')
if '                Os::Android =>' not in s:
    s=s.replace('                Os::None => vec![],', '                Os::None => vec![],\n                Os::Android => vec![Symbol::intern("fp-armv8"), sym::neon],')
p.write_text(s)
p=cg/'Cargo.toml'
deps='tracing="0.1"\n'+''.join(f'{name}={{path="../{name}"}}\n' for name in re.findall(r'^extern crate (rustc_\w+);',s,re.M))
s=p.read_text().replace('crate-type = ["dylib"]','crate-type = ["rlib"]').replace('"all-native-arch"','"arm64"')
if 'rustc_abi={' not in s:
    s=s.replace('[dependencies]\n','[dependencies]\n'+deps)
p.write_text(s)
p=root/'Cargo.toml'
p.write_text(p.read_text().replace('[dependencies]','[dependencies]\nrustc_codegen_cranelift={path="compiler/rustc_codegen_cranelift"}'))

# Use Cranelift's own compiled-function cache in resident native builds.
p=cg/'Cargo.toml'
s=p.read_text()
if '"incremental-cache"' not in s:
    p.write_text(s.replace('"arm64"', '"arm64", "incremental-cache"', 1))
p=cg/'src/lib.rs'
if 'pub mod native_cache;' not in p.read_text():
    p.write_text(p.read_text()+'\npub mod native_cache;\n')
(cg/'src/native_cache.rs').write_text(Path(__file__).with_name('native_cache.rs').read_text())
p=cg/'src/unwind_module.rs'
s=p.read_text()
if 'crate::native_cache::define' not in s:
    anchor='self.module.define_function_with_control_plane(func, ctx, ctrl_plane)?;'
    assert s.count(anchor)==1
    p.write_text(s.replace(anchor,'crate::native_cache::define(&mut self.module, func, ctx, ctrl_plane)?;'))
