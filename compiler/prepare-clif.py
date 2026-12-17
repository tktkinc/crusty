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
p.write_text(s)
p=cg/'Cargo.toml'
deps='tracing="0.1"\n'+''.join(f'{name}={{path="../{name}"}}\n' for name in re.findall(r'^extern crate (rustc_\w+);',s,re.M))
s=p.read_text().replace('crate-type = ["dylib"]','crate-type = ["rlib"]').replace('"all-native-arch"','"arm64"')
if 'rustc_abi={' not in s:
    s=s.replace('[dependencies]\n','[dependencies]\n'+deps)
p.write_text(s)
p=root/'Cargo.toml'
p.write_text(p.read_text().replace('[dependencies]','[dependencies]\nrustc_codegen_cranelift={path="compiler/rustc_codegen_cranelift"}'))
