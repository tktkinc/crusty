//! Small host-side loader for trusted, same-build macOS ARM64 guest objects.
//! Only fixed unwind routines and host-supplied imports. No ambient symbol lookup.
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
compile_error!("The prototype loader targets macOS arm64");
mod app_key;
mod cache;
pub use cache::{AppKey, CacheStatus};
use object::{Object, ObjectSection, ObjectSymbol, RelocationFlags, RelocationTarget, macho::*};
use std::{collections::BTreeMap, ptr::NonNull};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
unsafe extern "C" {
    fn sys_icache_invalidate(address: *mut libc::c_void, len: usize);
}

mod unwind;

pub struct Image {
    base: NonNull<u8>,
    size: usize,
    exports: BTreeMap<String, usize>,
    frames: Vec<unwind::Registration>,
}
impl Drop for Image {
    fn drop(&mut self) {
        self.frames.clear();
        // SAFETY: Image uniquely owns this anonymous mapping.
        unsafe {
            libc::munmap(self.base.as_ptr().cast(), self.size);
        }
    }
}

impl Image {
    /// Address is valid only for the lifetime of this image. The host must
    /// verify the guest's signature and ABI before calling through it.
    pub fn symbol(&self, name: &str) -> Option<*const ()> {
        self.exports
            .get(name)
            .map(|&offset| self.base.as_ptr().wrapping_add(offset).cast_const().cast())
    }
    /// Load a single object or a bundle of independently cached codegen units.
    /// External addresses must remain valid until the last guest call completes.
    pub fn load(bytes: &[u8], mut resolve: impl FnMut(&str) -> Option<*const ()>) -> Result<Self> {
        let mut objects = Vec::new();
        if let Some(mut rest) = bytes.strip_prefix(app_key::BUNDLE) {
            while !rest.is_empty() {
                if objects.len() >= 256 {
                    return Err("too many codegen units".into());
                }
                let (len, tail) = rest.split_at_checked(8).ok_or("truncated unit size")?;
                let len = usize::try_from(u64::from_le_bytes(len.try_into()?))?;
                let (unit, tail) = tail.split_at_checked(len).ok_or("truncated codegen unit")?;
                objects.push(object::File::parse(unit)?);
                rest = tail;
            }
        } else {
            objects.push(object::File::parse(bytes)?);
        }
        let mut code_len = 0usize;
        let mut units = Vec::new();
        let mut relocations = 0;
        for object in &objects {
            if object.format() != object::BinaryFormat::MachO
                || object.architecture() != object::Architecture::Aarch64
                || object.kind() != object::ObjectKind::Relocatable
            {
                return Err("expected an arm64 Mach-O object".into());
            }
            let text = object.section_by_name("__text").ok_or("missing text")?;
            let code = text.data()?;
            if code.len() > 64 << 20 || code.len() % 4 != 0 || text.align() > 16384 {
                return Err("bad text size".into());
            }
            let start = code_len.next_multiple_of((text.align() as usize).max(4));
            code_len = start + code.len();
            relocations += text.relocations().count();
            units.push((object, text, start, BTreeMap::new()));
        }
        if code_len == 0 || code_len > 64 << 20 {
            return Err("bad combined text size".into());
        }
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if page <= 0 {
            return Err("unknown page size".into());
        }
        let page = page as usize;
        let code_size = code_len.next_multiple_of(page);
        let mut data_end = code_size;
        let mut frames = Vec::new();
        for (object, text, code_start, constants) in &mut units {
            for section in object.sections() {
                if matches!(section.name()?, "__const" | "__crusty_eh") {
                    if section.align() > page as u64 || section.size() > 64 << 20 {
                        return Err("unsupported constant data".into());
                    }
                    let start = data_end.next_multiple_of((section.align() as usize).max(1));
                    let data = section.data()?;
                    if section.name()? == "__crusty_eh" {
                        frames.push((*code_start, text.size() as usize, start, data.len()));
                    }
                    data_end = start + data.len();
                    constants.insert(section.index().0, (section.address(), start, data));
                    continue;
                }
                if section.size() != 0
                    && !matches!(
                        section.name()?,
                        "__text" | "__eh_frame" | "__compact_unwind"
                    )
                {
                    return Err(format!("unsupported guest section {}", section.name()?).into());
                }
            }
        }
        let mut got_start = data_end.next_multiple_of(8);
        let size = (got_start + relocations * 8).next_multiple_of(page);
        if size > 256 << 20 {
            return Err("guest image too large".into());
        }
        // SAFETY: allocate private writable, non-executable pages. Image
        // releases them on every error path after allocation.
        let addr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            )
        };
        if addr == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut image = Self {
            base: NonNull::new(addr.cast()).ok_or("null mapping")?,
            size,
            exports: BTreeMap::new(),
            frames: Vec::new(),
        };
        let base = addr as usize;
        // Link by raw symbol name. Demangled names are only for host lookup.
        let mut definitions = BTreeMap::new();
        for (object, text, start, constants) in &units {
            for sym in object
                .symbols()
                .filter(|s| s.is_global() && !s.is_undefined())
            {
                let raw = sym.name()?;
                let pos = if sym.section_index() == Some(text.index()) {
                    let pos =
                        start + code_offset(sym.address(), text.address(), text.data()?.len())?;
                    let name = raw.strip_prefix('_').unwrap_or(raw);
                    let name = format!("{:#}", rustc_demangle::demangle(name));
                    if image.exports.insert(name, pos).is_some() {
                        return Err("duplicate export".into());
                    }
                    pos
                } else if let Some(&(address, data_start, data)) =
                    sym.section_index().and_then(|idx| constants.get(&idx.0))
                {
                    let within = sym
                        .address()
                        .checked_sub(address)
                        .ok_or("bad data symbol")? as usize;
                    if within >= data.len() {
                        return Err("bad data symbol offset".into());
                    }
                    data_start + within
                } else {
                    continue;
                };
                if definitions.insert(raw, pos).is_some() {
                    return Err("duplicate definition".into());
                }
            }
        }
        // SAFETY: the mapping is uniquely writable and covers size bytes.
        let memory = unsafe { std::slice::from_raw_parts_mut(image.base.as_ptr(), size) };
        for (object, text, start, constants) in units {
            let code = text.data()?;
            let offset =
                |address| code_offset(address, text.address(), code.len()).map(|n| start + n);
            memory[start..start + code.len()].copy_from_slice(code);
            for &(_, start, data) in constants.values() {
                memory[start..start + data.len()].copy_from_slice(data);
            }
            // Function pointers in vtables and pointers to constant strings use
            // the same symbol namespace as the GOT. Resolve each symbol once.
            let mut resolved = BTreeMap::new();
            let mut address = |index: object::SymbolIndex| -> Result<usize> {
                if let Some(&ptr) = resolved.get(&index.0) {
                    return Ok(ptr);
                }
                let sym = object.symbol_by_index(index)?;
                let ptr = if sym.is_undefined()
                    && let Some(&pos) = definitions.get(sym.name()?)
                {
                    base + pos
                } else if sym.is_undefined() {
                    let name = sym.name()?.strip_prefix('_').ok_or("invalid import")?;
                    unwind::runtime_symbol(name)
                        .or_else(|| resolve(name))
                        .filter(|p| !p.is_null())
                        .ok_or_else(|| format!("unresolved import {name}"))?
                        as usize
                } else if sym.section_index() == Some(text.index()) {
                    base + offset(sym.address())?
                } else if let Some(&(address, start, data)) =
                    sym.section_index().and_then(|idx| constants.get(&idx.0))
                {
                    let within = sym.address().checked_sub(address).ok_or("bad constant")? as usize;
                    if within >= data.len() {
                        return Err("bad constant offset".into());
                    }
                    base + start + within
                } else {
                    return Err("unsupported GOT target".into());
                };
                resolved.insert(index.0, ptr);
                Ok(ptr)
            };
            for (&idx, &(_, start, data)) in &constants {
                let section = object.section_by_index(object::SectionIndex(idx))?;
                for (at, rel) in section.relocations() {
                    let RelocationFlags::MachO {
                        r_type: ARM64_RELOC_UNSIGNED,
                        r_pcrel: false,
                        r_length: 3,
                    } = rel.flags()
                    else {
                        return Err("expected 64-bit constant pointer".into());
                    };
                    let RelocationTarget::Symbol(index) = rel.target() else {
                        return Err("expected constant symbol".into());
                    };
                    let at = at as usize;
                    let end = at.checked_add(8).ok_or("constant relocation overflow")?;
                    let field = data
                        .get(at..end)
                        .ok_or("constant relocation outside section")?;
                    let addend = if rel.has_implicit_addend() {
                        i64::from_le_bytes(field.try_into()?)
                    } else {
                        rel.addend()
                    };
                    let ptr = address(index)?
                        .checked_add_signed(addend as isize)
                        .ok_or("constant pointer overflow")?;
                    memory[start + at..start + end].copy_from_slice(&ptr.to_le_bytes());
                }
            }
            let mut got = BTreeMap::new();
            for (at, rel) in text.relocations() {
                let at = at as usize;
                if !at.is_multiple_of(4) || at > code.len() - 4 || rel.addend() != 0 {
                    return Err("bad relocation offset or addend".into());
                }
                let RelocationFlags::MachO { r_type, .. } = rel.flags() else {
                    return Err("invalid relocation".into());
                };
                let RelocationTarget::Symbol(index) = rel.target() else {
                    return Err("expected symbol".into());
                };
                let sym = object.symbol_by_index(index)?;
                let at = start + at;
                let pc = base + at;
                let op = u32::from_le_bytes(memory[at..at + 4].try_into()?);
                let patched = match r_type {
                    ARM64_RELOC_BRANCH26
                        if op & 0x7fff_ffff == 0x1400_0000
                            && sym.section_index() == Some(text.index()) =>
                    {
                        // The 64 MiB code limit keeps all local targets in branch range.
                        let delta = offset(sym.address())? as i64 - at as i64;
                        op | (((delta >> 2) as u32) & 0x03ff_ffff)
                    }
                    ARM64_RELOC_GOT_LOAD_PAGE21 | ARM64_RELOC_GOT_LOAD_PAGEOFF12 => {
                        let next = got_start + 8 * got.len();
                        let slot = match got.entry(index.0) {
                            std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
                            std::collections::btree_map::Entry::Vacant(entry) => {
                                let ptr = address(index)?;
                                memory[next..next + 8].copy_from_slice(&ptr.to_le_bytes());
                                *entry.insert(base + next)
                            }
                        };
                        // AArch64 ADRP always addresses 4 KiB pages, independent
                        // of the operating system's mapping granularity.
                        if r_type == ARM64_RELOC_GOT_LOAD_PAGE21 && op & !31 == 0x9000_0000 {
                            let pages = (slot >> 12) - (pc >> 12);
                            op | ((pages as u32 & 3) << 29) | ((pages as u32 >> 2) << 5)
                        } else if r_type == ARM64_RELOC_GOT_LOAD_PAGEOFF12
                            && op & !1023 == 0xf940_0000
                        {
                            op | ((((slot & 4095) / 8) as u32) << 10)
                        } else {
                            return Err("unsupported GOT instruction".into());
                        }
                    }
                    _ => return Err(format!("unsupported ARM64 relocation {r_type}").into()),
                };
                memory[at..at + 4].copy_from_slice(&patched.to_le_bytes());
            }
            got_start += 8 * got.len();
        }
        // SAFETY: pages are aligned. Revoke write access before publication,
        // keep import slots non-executable, and synchronize the instruction cache.
        unsafe {
            if libc::mprotect(addr, size, libc::PROT_READ) != 0
                || libc::mprotect(addr, code_size, libc::PROT_READ | libc::PROT_EXEC) != 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
            sys_icache_invalidate(addr, code_len);
        }
        for (code, len, offset, size) in frames {
            // SAFETY: The ranges belong to this trusted image, are now immutable,
            // and Drop unregisters them before unmapping the backing pages.
            let registration = unsafe { unwind::register(base + code, len, base + offset, size)? };
            image.frames.push(registration);
        }
        Ok(image)
    }
}

fn code_offset(address: u64, origin: u64, len: usize) -> Result<usize> {
    let relative = address.checked_sub(origin).ok_or("invalid symbol")? as usize;
    if relative >= len || !relative.is_multiple_of(4) {
        return Err("invalid code offset".into());
    }
    Ok(relative)
}
