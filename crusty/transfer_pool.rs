// Prototype extension compiled into the test's private copy of tonic_string_pool.
impl SharedString {
    /// Move an existing pin into a reliable queue. The channel must keep
    /// both mappings alive until drained, including on orderly shutdown.
    #[must_use = "adopt the pin exactly once, even for discarded messages"]
    pub fn into_transit(self) -> StringRef {
        let mut owner = std::mem::ManuallyDrop::new(self);
        let id = owner.id;
        // SAFETY: suppress the shared decrement but release the local Arc.
        // The only remaining field is the copied descriptor. The original
        // owner is never accessed again.
        unsafe { std::ptr::drop_in_place(&mut owner.pool) };
        id
    }
}

impl Pool {
    /// Adopt an already counted pin without a second atomic increment.
    ///
    /// # Safety
    /// The caller must consume one unique pin delivered by into_transit on
    /// these same mappings. A copied descriptor is not proof of ownership.
    /// The queue must publish with release and consume with acquire ordering.
    pub unsafe fn adopt_transit(&self, id: StringRef) -> SharedString {
        let slot = id.slot as usize;
        let state = self.entries()[slot].load(Acquire);
        assert_eq!((state >> 32) as u32, id.generation);
        assert_ne!(state as u32, 0);
        assert_eq!(self.range(slot), id.words()[0]);
        SharedString {
            pool: self.clone(),
            id,
        }
    }
}
