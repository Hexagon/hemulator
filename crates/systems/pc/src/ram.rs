//! The memory of the machine. It begins at the start of a page of the host, so that a
//! virtual machine can have the same memory.

use emu_core::serde_state::blob;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::alloc::{alloc_zeroed, dealloc, handle_alloc_error, Layout};
use std::ops::{Deref, DerefMut};
use std::ptr::NonNull;

const PAGE: usize = 4096;

pub struct Ram {
    start: NonNull<u8>,
    length: usize,
    /// No other memory has had it, also not one at the same place.
    #[cfg(any(
        all(windows, target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64")
    ))]
    id: u64,
}

impl Ram {
    pub fn new(length: usize) -> Self {
        let layout = Self::layout(length);
        // SAFETY: the layout has a size
        let start = unsafe { alloc_zeroed(layout) };
        Self {
            start: NonNull::new(start).unwrap_or_else(|| handle_alloc_error(layout)),
            length,
            #[cfg(any(
                all(windows, target_arch = "x86_64"),
                all(target_os = "linux", target_arch = "x86_64")
            ))]
            id: Self::next_id(),
        }
    }

    fn layout(length: usize) -> Layout {
        Layout::from_size_align(length.max(1), PAGE).expect("the memory of a PC is small")
    }

    #[cfg(any(

        all(windows, target_arch = "x86_64"),

        all(target_os = "linux", target_arch = "x86_64")

    ))]
    fn next_id() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }

    #[cfg(any(

        all(windows, target_arch = "x86_64"),

        all(target_os = "linux", target_arch = "x86_64")

    ))]
    pub fn id(&self) -> u64 {
        self.id
    }
}

impl Drop for Ram {
    fn drop(&mut self) {
        // SAFETY: allocated in `new` with the same layout
        unsafe { dealloc(self.start.as_ptr(), Self::layout(self.length)) }
    }
}

// SAFETY: it owns the memory, like a `Vec<u8>`.
unsafe impl Send for Ram {}
// SAFETY: as above
unsafe impl Sync for Ram {}

impl Deref for Ram {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        // SAFETY: `length` bytes that were zeroed when they were allocated
        unsafe { std::slice::from_raw_parts(self.start.as_ptr(), self.length) }
    }
}

impl DerefMut for Ram {
    fn deref_mut(&mut self) -> &mut [u8] {
        // SAFETY: as in `deref`, and `self` is borrowed alone
        unsafe { std::slice::from_raw_parts_mut(self.start.as_ptr(), self.length) }
    }
}

impl Serialize for Ram {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        blob::serialize::<S, u8>(self, s)
    }
}

impl<'de> Deserialize<'de> for Ram {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let bytes: Vec<u8> = blob::deserialize(d)?;
        let mut ram = Self::new(bytes.len());
        ram.copy_from_slice(&bytes);
        Ok(ram)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_zero_and_starts_with_a_page() {
        for length in [0, 1, PAGE + 1, 1 << 20] {
            let mut ram = Ram::new(length);
            assert_eq!(ram.as_ptr() as usize % PAGE, 0);
            assert_eq!(ram.len(), length);
            assert!(ram.iter().all(|byte| *byte == 0));
            ram.fill(1);
        }
        #[cfg(any(
            all(windows, target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "x86_64")
        ))]
        assert_ne!(Ram::new(1).id(), Ram::new(1).id());
    }
}
