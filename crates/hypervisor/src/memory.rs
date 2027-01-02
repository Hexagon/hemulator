//! The memory of a machine. The host gives it a page when the program first uses it.

use std::io;
use std::ptr::NonNull;

const PAGE: u64 = 4096;

/// Pages of the host, which are zero and take no memory until they are used
#[cfg(target_os = "linux")]
mod pages {
    use std::ptr::{null_mut, NonNull};

    pub fn new(length: usize) -> Option<NonNull<u8>> {
        let access = libc::PROT_READ | libc::PROT_WRITE;
        let kind = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE;
        // SAFETY: new memory, wherever the host has room
        let start = unsafe { libc::mmap(null_mut(), length, access, kind, -1, 0) };
        (start != libc::MAP_FAILED).then(|| NonNull::new(start.cast()))?
    }

    /// # Safety
    /// It is from [`new`] with this length, and nothing uses it any more.
    pub unsafe fn free(start: NonNull<u8>, length: usize) {
        libc::munmap(start.as_ptr().cast(), length);
    }
}

#[cfg(windows)]
mod pages {
    use std::ptr::{null, NonNull};
    use windows_sys::Win32::System::Memory::*;

    pub fn new(length: usize) -> Option<NonNull<u8>> {
        let kind = MEM_RESERVE | MEM_COMMIT;
        // SAFETY: new memory, wherever the host has room
        NonNull::new(unsafe { VirtualAlloc(null(), length, kind, PAGE_READWRITE) }.cast())
    }

    /// # Safety
    /// It is from [`new`], and nothing uses it any more.
    pub unsafe fn free(start: NonNull<u8>, _length: usize) {
        VirtualFree(start.as_ptr().cast(), 0, MEM_RELEASE);
    }
}

/// A piece of memory of the host at an address of the machine
pub(crate) struct Piece {
    pub address: u64,
    pub length: u64,
    pub start: NonNull<u8>,
}

/// The memory. The processors and the devices use it at the same time, so it is only copied
/// from and to, and never borrowed.
pub struct Memory {
    pieces: Vec<Piece>,
}

// SAFETY: the pieces belong to this value until it is dropped, and threads only copy.
unsafe impl Send for Memory {}
// SAFETY: as above. A copy can have a part of what another thread writes meanwhile, as in a
// real machine. Any bytes are valid.
unsafe impl Sync for Memory {}

impl Memory {
    /// Addresses and lengths, in whole pages that do not overlap
    pub(crate) fn new(pieces: &[(u64, u64)]) -> Result<Self, String> {
        let mut sorted = pieces.to_vec();
        sorted.sort_unstable();
        let mut end = 0;
        for (address, length) in sorted {
            let next = address.checked_add(length);
            let fits = address >= end && address % PAGE == 0 && length % PAGE == 0 && length > 0;
            end = next
                .filter(|_| fits)
                .ok_or("the memory is not in whole pages of its own")?;
        }
        let mut memory = Self { pieces: Vec::new() };
        for &(address, length) in pieces {
            let start = pages::new(length as usize).ok_or_else(|| {
                let error = io::Error::last_os_error();
                format!("{} MB of memory: {error}", length >> 20)
            })?;
            memory.pieces.push(Piece {
                address,
                length,
                start,
            });
        }
        Ok(memory)
    }

    pub(crate) fn pieces(&self) -> &[Piece] {
        &self.pieces
    }

    /// Where `length` bytes from an address are, if they are in one piece
    fn find(&self, address: u64, length: usize) -> Option<NonNull<u8>> {
        self.pieces.iter().find_map(|piece| {
            let offset = address.checked_sub(piece.address)?;
            let fits = offset.checked_add(length as u64)? <= piece.length;
            // SAFETY: the offset is in the piece
            fits.then(|| unsafe { piece.start.add(offset as usize) })
        })
    }

    /// Copy from the memory. False, and nothing is done, if not all of it is there.
    #[must_use]
    pub fn read(&self, address: u64, data: &mut [u8]) -> bool {
        let Some(from) = self.find(address, data.len()) else {
            return false;
        };
        // SAFETY: as many bytes are there, and nobody else has `data`
        unsafe {
            from.as_ptr()
                .copy_to_nonoverlapping(data.as_mut_ptr(), data.len())
        };
        true
    }

    /// Copy to the memory. False, and nothing is done, if not all of it is there.
    #[must_use]
    pub fn write(&self, address: u64, data: &[u8]) -> bool {
        let Some(to) = self.find(address, data.len()) else {
            return false;
        };
        // SAFETY: as above
        unsafe {
            to.as_ptr()
                .copy_from_nonoverlapping(data.as_ptr(), data.len())
        };
        true
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        for piece in &self.pieces {
            // SAFETY: it is from there, with this length, and nothing uses it any more.
            unsafe { pages::free(piece.start, piece.length as usize) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_there() {
        const GB: u64 = 1 << 30;
        // Nothing is used until it is written. Linux does not mind that it is more than the
        // host has, and Windows does.
        let high = if cfg!(windows) { GB } else { 64 * GB };
        let end = 4 * GB + high;
        let memory = Memory::new(&[(0, 3 * GB), (4 * GB, high)]).unwrap();
        let mut data = [1; 4];
        assert!(memory.read(3 * GB - 4, &mut data));
        assert_eq!(data, [0; 4]);
        assert!(memory.write(end - 4, &[1, 2, 3, 4]));
        assert!(memory.read(end - 3, &mut data[..3]));
        assert_eq!(data, [2, 3, 4, 0]);
        assert!(!memory.read(3 * GB - 3, &mut data), "goes over the end");
        assert!(!memory.write(end - 3, &data));
        assert!(!memory.read(u64::MAX, &mut data));
        assert!(!memory.write(3 * GB, &data), "between the pieces");
    }

    #[test]
    fn wrong_pieces_are_refused() {
        for wrong in [
            &[(0, 0x1000), (0xFFF, 0x1000)][..],
            &[(0x1000, 0x2000), (0, 0x2000)],
            &[(0, 100)],
            &[(0, 0)],
            &[(u64::MAX - 0xFFF, 0x2000)],
        ] {
            assert!(Memory::new(wrong).is_err(), "{wrong:X?}");
        }
    }
}
