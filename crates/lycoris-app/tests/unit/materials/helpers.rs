impl PackageId {
    /// Registration order, from zero. Reporting only: two ids are equal when
    /// and only when they are the same registration.
    #[must_use]
    /// An identity for a test that needs one without opening a device.
    ///
    /// It is **not** a registration: nothing can resolve a slot under it,
    /// because [`MaterialLibrary::resolve`] looks the id up and refuses one the
    /// library did not mint. It exists so the content bookkeeping 窶・which
    /// carries an id it never dereferences 窶・is testable on its own.
    pub(crate) fn synthetic(index: u32) -> Self {
        Self(index)
    }
}

pub fn record_colours(
    geometry: &lycoris_formats::fps::Geometry,
    record_index: usize,
    tint: Option<&RgbaTint>,
) -> io::Result<Vec<[u8; 4]>> {
    record_colours_posed(geometry, record_index, tint, None)
}
