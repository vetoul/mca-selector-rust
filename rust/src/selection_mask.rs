//! Region selections commonly cover all 1,024 slots. Keep only the key
//! and a null pointer for those regions, including inverted CSV exceptions.
use super::Mask;
use std::ops::{Deref, DerefMut};

#[derive(Debug)]
pub struct StoredMask(Option<Box<Mask>>);

impl StoredMask {
    pub const FULL: Self = Self(None);

    /// Repeated chunk rows after a whole-region row have no effect.
    pub(super) fn include(&mut self, slot: usize) {
        if let Some(mask) = self.0.as_mut() {
            mask.set(slot, true);
        }
    }

    /// A fully populated world needs only the selection count. A whole
    /// region in a sparse world needs only the terrain count.
    pub(crate) fn count_in(&self, terrain: &Mask, all_generated: bool) -> u32 {
        match (&self.0, all_generated) {
            (None, true) => 1024,
            (None, false) => terrain.len(),
            (Some(mask), true) => mask.len(),
            (Some(mask), false) => mask.intersect(*terrain).len(),
        }
    }

    /// A drag across partial terrain can alternate the same region between
    /// full and partial many times. Keep its allocation for the next edit.
    pub fn replace(&mut self, bits: Mask) {
        if let Some(mask) = &mut self.0 {
            **mask = bits;
        } else if bits != Mask::FULL {
            self.0 = Some(Box::new(bits));
        }
    }
}

impl From<Mask> for StoredMask {
    fn from(bits: Mask) -> Self {
        Self((bits != Mask::FULL).then(|| Box::new(bits)))
    }
}

impl Default for StoredMask {
    fn default() -> Self {
        Mask::default().into()
    }
}

impl Deref for StoredMask {
    type Target = Mask;

    fn deref(&self) -> &Mask {
        self.0.as_deref().unwrap_or(&Mask::FULL)
    }
}

impl DerefMut for StoredMask {
    fn deref_mut(&mut self) -> &mut Mask {
        self.0.get_or_insert_with(|| Box::new(Mask::FULL))
    }
}

impl std::borrow::Borrow<Mask> for StoredMask {
    fn borrow(&self) -> &Mask {
        self
    }
}

impl Clone for StoredMask {
    fn clone(&self) -> Self {
        // A snapshot need not retain spare space from earlier drags.
        match self.0.as_deref() {
            None => Self::FULL,
            Some(bits) => (*bits).into(),
        }
    }
}

impl PartialEq for StoredMask {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for StoredMask {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_masks_share_storage_and_only_materialize_for_writes() {
        assert_eq!(size_of::<StoredMask>(), size_of::<usize>());
        let mut mask = StoredMask::FULL;
        mask.include(72);
        assert!(mask.contains(0));
        assert!(mask.0.is_none());
        mask.set(1, false);
        assert_eq!(mask.len(), 1023);
        let old = mask.clone();
        let address = std::ptr::from_ref::<Mask>(&mask);
        mask.replace(Mask::FULL);
        assert_eq!(mask, StoredMask::FULL);
        assert!(mask.clone().0.is_none());
        mask.replace(Mask([1; 16]));
        assert_eq!(address, std::ptr::from_ref::<Mask>(&mask));
        assert_eq!(old.len(), 1023);
        assert_eq!(mask.len(), 16);
        assert!(StoredMask::default().is_empty());
    }
}
