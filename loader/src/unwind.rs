//! Apple Silicon libunwind integration for a process-resident host.
//! See llvm-project/libunwind/src/libunwind_ext.h. Registering individual FDEs
//! without an image header crashed in unw_set_reg on macOS 26.3.1.
use super::Result;
use object::macho::{CPU_SUBTYPE_ARM64_ALL, CPU_TYPE_ARM64, MH_MAGIC_64, MH_OBJECT};
use std::collections::BTreeMap;
use std::sync::{OnceLock, RwLock};

#[repr(C)]
struct Sections {
    dso_base: usize,
    dwarf: usize,
    dwarf_len: usize,
    compact: usize,
    compact_len: usize,
}

unsafe extern "C" {
    fn __unw_add_find_dynamic_unwind_sections(
        lookup: extern "C" fn(usize, &mut Sections) -> i32,
    ) -> i32;
}

struct Unit {
    end: usize,
    dwarf: usize,
    len: usize,
    // Stable, unique mach_header_64 for this dynamically loaded unit.
    header: Box<[u32; 8]>,
}

static UNITS: RwLock<BTreeMap<usize, Unit>> = RwLock::new(BTreeMap::new());

extern "C" fn lookup(pc: usize, result: &mut Sections) -> i32 {
    let Ok(units) = UNITS.read() else { return 0 };
    let Some((_, unit)) = units.range(..=pc).next_back() else {
        return 0;
    };
    if pc >= unit.end {
        return 0;
    }
    *result = Sections {
        dso_base: unit.header.as_ptr() as usize,
        dwarf: unit.dwarf,
        dwarf_len: unit.len,
        compact: 0,
        compact_len: 0,
    };
    1
}

pub(super) struct Registration(usize);

impl Drop for Registration {
    fn drop(&mut self) {
        UNITS
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

/// The trusted, relocated frame table and text must outlive this registration.
/// The loader itself must be linked into the host for its entire lifetime.
pub(super) unsafe fn register(
    code: usize,
    size: usize,
    dwarf: usize,
    len: usize,
) -> Result<Registration> {
    static STATUS: OnceLock<i32> = OnceLock::new();
    // SAFETY: The callback and its registry are process-resident.
    if *STATUS.get_or_init(|| unsafe { __unw_add_find_dynamic_unwind_sections(lookup) }) != 0 {
        return Err("libunwind rejected the dynamic image callback".into());
    }
    let unit = Unit {
        end: code + size,
        dwarf,
        len,
        header: Box::new([
            MH_MAGIC_64,
            CPU_TYPE_ARM64,
            CPU_SUBTYPE_ARM64_ALL,
            MH_OBJECT,
            0,
            0,
            0,
            0,
        ]),
    };
    let mut units = UNITS.write().map_err(|_| "unwind registry poisoned")?;
    if units.contains_key(&code) {
        return Err("duplicate unwind section".into());
    }
    units.insert(code, unit);
    Ok(Registration(code))
}

// Fixed runtime imports for guest-generated landing pads. No symbol search.
pub(super) fn runtime_symbol(name: &str) -> Option<*const ()> {
    unsafe extern "C" {
        fn rust_eh_personality(v: i32, a: u32, c: u64, e: *mut u8, ctx: *mut u8) -> i32;
        fn _Unwind_Resume(exception: *mut u8) -> !;
    }
    match name {
        "rust_eh_personality" => Some(rust_eh_personality as *const ()),
        "_Unwind_Resume" => Some(_Unwind_Resume as *const ()),
        _ => None,
    }
}
