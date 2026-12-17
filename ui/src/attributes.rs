//! Changed fields of one typed host. No per-update name or value allocations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attributes {
    fields: &'static [&'static str],
    bits: u64,
}
impl Attributes {
    pub const fn new(fields: &'static [&'static str], bits: u64) -> Self {
        assert!(fields.len() <= 64);
        assert!(fields.len() == 64 || bits >> fields.len() == 0);
        Self { fields, bits }
    }
    pub fn bits(self) -> u64 {
        self.bits
    }
    pub fn names(self) -> impl Iterator<Item = &'static str> {
        let mut bits = self.bits;
        core::iter::from_fn(move || {
            if bits == 0 {
                return None;
            }
            let i = bits.trailing_zeros();
            bits &= bits - 1;
            Some(self.fields[i as usize])
        })
    }
    pub fn contains(self, name: &str) -> bool {
        self.names().any(|k| k == name)
    }
}
pub trait HostProps: PartialEq + 'static {
    fn visit_strings(
        &self,
        _bits: u64,
        _visit: &mut dyn FnMut(u8, Option<crate::strings::StringSource<'_>>),
    ) {
    }
    fn apply_fields(&mut self, next: &Self, fields: Attributes);
    fn changed(&self, old: &Self) -> Attributes;
}
/// Declare all named host attributes in stable mask order. Changing an
/// optional field to None sets its bit, allowing the renderer to clear it.
#[macro_export]
macro_rules! host_props {
    ($ty:ty {}) => {
        impl $crate::HostProps for $ty {
            fn apply_fields(&mut self,_:&Self,_:$crate::Attributes) {}
            fn changed(&self, _: &Self) -> $crate::Attributes {
                let Self {} = self;
                $crate::Attributes::new(&[], 0)
            }
        }
    };
    ($ty:ty { $($field:ident),+ $(,)? }) => {
        impl $crate::HostProps for $ty {
            fn visit_strings(&self,bits:u64,visit:&mut dyn FnMut(u8,Option<$crate::strings::StringSource<'_>>)) {
                let mut index=0u8;
                $(if bits & (1u64<<index) != 0 {
                    $crate::strings::visit_field(&self.$field,index,visit);
                } index+=1;)*
                let _=index;
            }
            fn apply_fields(&mut self, next:&Self, fields:$crate::Attributes) {
                let mut bits = fields.bits();
                $(if bits & 1 != 0 {self.$field.clone_from(&next.$field);} bits >>= 1;)*
                let _ = bits;
            }
            fn changed(&self, old: &Self) -> $crate::Attributes {
                // Exhaustive pattern catches new fields missing from the schema.
                let Self { $($field: _),* } = self;
                const NAMES: &[&str] = &[$(stringify!($field)),*];
                const {assert!(NAMES.len() <= 64);}
                let mut mask = 0u64;
                for (i, changed) in [$((self.$field != old.$field)),*].into_iter().enumerate() {
                    mask |= (changed as u64) << i;
                }
                $crate::Attributes::new(NAMES, mask)
            }
        }
    };
}
impl HostProps for crate::Text {
    fn visit_strings(
        &self,
        bits: u64,
        visit: &mut dyn FnMut(u8, Option<crate::strings::StringSource<'_>>),
    ) {
        if bits & 1 != 0 {
            visit(0, Some(crate::strings::StringSource::Ui(&self.0)));
        }
    }
    fn apply_fields(&mut self, next: &Self, fields: Attributes) {
        if fields.bits() & 1 != 0 {
            self.clone_from(next);
        }
    }
    fn changed(&self, old: &Self) -> Attributes {
        Attributes::new(&["text"], (self != old) as u64)
    }
}
impl HostProps for () {
    fn apply_fields(&mut self, _: &Self, _: Attributes) {}
    fn changed(&self, _: &Self) -> Attributes {
        Attributes::new(&[], 0)
    }
}
