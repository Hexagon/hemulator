//! RDRAM storage shared with the threaded RDP.
//!
//! The emulated RDP executes on worker threads (see [`crate::rdp`]), but
//! the emulation must behave exactly as if every queued RDP command had
//! finished the moment the CPU or RSP wrote `DPC_END`. Main-thread code
//! therefore never touches RDRAM directly: it goes through [`Rdram`],
//! whose accessors first wait until no RDP batch still in flight reads or
//! writes the 4 KiB pages concerned.
//!
//! The RDP front end (main thread) marks, for every batch it submits, the
//! pages that the batch's draws read ([`Rdram::mark_read`]) and write
//! ([`Rdram::mark_write`]) with the batch number. A main-thread read waits
//! for the last batch that writes the page; a write also waits for the last
//! batch that reads it. Results are then identical to running the RDP on
//! the main thread, whatever the thread scheduling.
//!
//! Soundness: the worker threads access RDRAM through a raw pointer
//! ([`RawMem`]) and the page fence guarantees that no byte is accessed by
//! the main thread and a worker at the same time (the batch hand-over and
//! the completion counter give the required happens-before ordering). The
//! storage is allocated once and never reallocated while a batch is in
//! flight; [`Rdram`] waits for all batches before it is dropped.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

/// Fence granularity: 4 KiB pages.
const PAGE_SHIFT: u32 = 12;

/// Batch counters shared by the RDP front end, its workers and [`Rdram`].
#[derive(Default)]
pub(crate) struct Progress {
    /// Last batch number handed to the workers (written by the main thread).
    submitted: AtomicU64,
    /// Last batch number that every worker has finished.
    done: AtomicU64,
    lock: Mutex<()>,
    cv: Condvar,
}

impl Progress {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    #[inline]
    pub fn submitted(&self) -> u64 {
        self.submitted.load(Ordering::Relaxed)
    }

    /// Allocate the next batch number (main thread only).
    pub fn next_batch(&self) -> u64 {
        self.submitted.load(Ordering::Relaxed) + 1
    }

    /// Record that batch `id` has been handed to the workers.
    pub fn set_submitted(&self, id: u64) {
        self.submitted.store(id, Ordering::Relaxed);
    }

    #[inline]
    pub fn done(&self) -> u64 {
        self.done.load(Ordering::Acquire)
    }

    /// Mark batch `id` (and every earlier one) as finished.
    pub fn complete(&self, id: u64) {
        self.done.fetch_max(id, Ordering::Release);
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.cv.notify_all();
    }

    /// Block until batch `id` has finished.
    pub fn wait_for(&self, id: u64) {
        if self.done() >= id {
            return;
        }
        // Batches are short; spin briefly before sleeping.
        for _ in 0..2000 {
            std::hint::spin_loop();
            if self.done() >= id {
                return;
            }
        }
        let mut g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        while self.done() < id {
            g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Block until every submitted batch has finished.
    pub fn wait_idle(&self) {
        self.wait_for(self.submitted());
    }
}

/// Raw view of a byte buffer handed to RDP worker threads.
#[derive(Clone, Copy)]
pub(crate) struct RawMem {
    ptr: *mut u8,
    len: usize,
}

// SAFETY: see the module documentation; access is coordinated by the page
// fence and the batch protocol.
unsafe impl Send for RawMem {}
unsafe impl Sync for RawMem {}

impl RawMem {
    pub fn new(buf: &mut [u8]) -> Self {
        Self {
            ptr: buf.as_mut_ptr(),
            len: buf.len(),
        }
    }

    /// Reconstruct the slice on a worker thread.
    ///
    /// # Safety
    /// The buffer must still be alive, and the caller may only touch bytes
    /// that no other thread accesses until the batch completes.
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn slice<'a>(&self) -> &'a mut [u8] {
        std::slice::from_raw_parts_mut(self.ptr, self.len)
    }
}

/// N64 main memory with the RDP page fence.
pub struct Rdram {
    bytes: Vec<u8>,
    progress: Arc<Progress>,
    /// Main-thread cache of `progress.done()`.
    done: Cell<u64>,
    /// Per page: last batch that reads / writes it.
    rd: Vec<u64>,
    wr: Vec<u64>,
}

impl Rdram {
    pub(crate) fn new(size: usize, progress: Arc<Progress>) -> Self {
        assert!(size.is_power_of_two());
        let pages = size >> PAGE_SHIFT;
        Self {
            bytes: vec![0; size],
            progress,
            done: Cell::new(0),
            rd: vec![0; pages],
            wr: vec![0; pages],
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// True while an RDP batch may still be running.
    #[inline(always)]
    fn busy(&self) -> bool {
        self.progress.submitted() > self.done.get()
    }

    #[cold]
    fn wait_page(&self, epoch: u64) {
        if self.progress.done() < epoch {
            self.progress.wait_for(epoch);
        }
        self.done.set(self.progress.done());
    }

    /// Visit the page indices of `[off, off + len)`, wrapping at the end.
    #[inline]
    fn pages(&self, off: usize, len: usize, mut f: impl FnMut(usize)) {
        if len == 0 {
            return;
        }
        let mask = self.bytes.len() - 1;
        let n_pages = self.bytes.len() >> PAGE_SHIFT;
        let first = (off & mask) >> PAGE_SHIFT;
        let count = ((((off & mask) + len - 1) >> PAGE_SHIFT) - first + 1).min(n_pages);
        for i in 0..count {
            f((first + i) % n_pages);
        }
    }

    /// Wait until no in-flight RDP batch writes `[off, off + len)`.
    #[inline(always)]
    pub fn wait_read(&self, off: usize, len: usize) {
        if self.busy() {
            self.wait_read_slow(off, len);
        }
    }

    #[inline(never)]
    fn wait_read_slow(&self, off: usize, len: usize) {
        self.pages(off, len, |p| {
            let e = self.wr[p];
            if e > self.done.get() {
                self.wait_page(e);
            }
        });
    }

    /// Wait until no in-flight RDP batch reads or writes `[off, off + len)`.
    #[inline(always)]
    pub fn wait_write(&self, off: usize, len: usize) {
        if self.busy() {
            self.wait_write_slow(off, len);
        }
    }

    #[inline(never)]
    fn wait_write_slow(&self, off: usize, len: usize) {
        self.pages(off, len, |p| {
            let e = self.wr[p].max(self.rd[p]);
            if e > self.done.get() {
                self.wait_page(e);
            }
        });
    }

    /// Wait for every in-flight RDP batch.
    pub fn wait_all(&self) {
        if self.busy() {
            self.progress.wait_idle();
            self.done.set(self.progress.done());
        }
    }

    /// Record that batch `id` reads `[off, off + len)`.
    pub(crate) fn mark_read(&mut self, off: usize, len: usize, id: u64) {
        let mut rd = std::mem::take(&mut self.rd);
        self.pages(off, len, |p| rd[p] = id);
        self.rd = rd;
    }

    /// Record that batch `id` writes `[off, off + len)`.
    pub(crate) fn mark_write(&mut self, off: usize, len: usize, id: u64) {
        let mut wr = std::mem::take(&mut self.wr);
        self.pages(off, len, |p| wr[p] = id);
        self.wr = wr;
    }

    /// Some page of `[off, off + len)` is marked as written by batch `id`.
    pub(crate) fn writes_in(&self, off: usize, len: usize, id: u64) -> bool {
        let mut hit = false;
        self.pages(off, len, |p| hit |= self.wr[p] == id);
        hit
    }

    /// Whole memory for reading, after all RDP work has finished.
    pub fn all(&self) -> &[u8] {
        self.wait_all();
        &self.bytes
    }

    /// Whole memory for writing, after all RDP work has finished.
    pub fn all_mut(&mut self) -> &mut [u8] {
        self.wait_all();
        &mut self.bytes
    }

    /// Whole memory without waiting. Only for the RDP front end, which
    /// waits for the ranges it touches itself, and for single-threaded use.
    pub(crate) fn unfenced(&self) -> &[u8] {
        &self.bytes
    }

    /// Raw view for the RDP workers.
    pub(crate) fn raw(&mut self) -> RawMem {
        RawMem::new(&mut self.bytes)
    }

    /// `[off, off + len)` for reading, if inside memory.
    #[inline]
    pub fn get(&self, off: usize, len: usize) -> Option<&[u8]> {
        let s = self.bytes.get(off..off.checked_add(len)?)?;
        self.wait_read(off, len);
        Some(s)
    }

    /// `[off, off + len)` for writing, if inside memory.
    #[inline]
    pub fn get_mut(&mut self, off: usize, len: usize) -> Option<&mut [u8]> {
        let end = off.checked_add(len)?;
        if end > self.bytes.len() {
            return None;
        }
        self.wait_write(off, len);
        Some(&mut self.bytes[off..end])
    }

    #[inline]
    pub fn read_u8(&self, off: usize) -> u8 {
        self.get(off, 1).map_or(0, |b| b[0])
    }

    #[inline]
    pub fn read_u16(&self, off: usize) -> u16 {
        self.get(off, 2)
            .map_or(0, |b| u16::from_be_bytes([b[0], b[1]]))
    }

    #[inline]
    pub fn read_u32(&self, off: usize) -> u32 {
        self.get(off, 4)
            .map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    #[inline]
    pub fn read_u64(&self, off: usize) -> u64 {
        self.get(off, 8).map_or(0, |b| {
            u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
        })
    }

    #[inline]
    pub fn write_u8(&mut self, off: usize, v: u8) {
        if let Some(b) = self.get_mut(off, 1) {
            b[0] = v;
        }
    }

    #[inline]
    pub fn write_u16(&mut self, off: usize, v: u16) {
        if let Some(b) = self.get_mut(off, 2) {
            b.copy_from_slice(&v.to_be_bytes());
        }
    }

    #[inline]
    pub fn write_u32(&mut self, off: usize, v: u32) {
        if let Some(b) = self.get_mut(off, 4) {
            b.copy_from_slice(&v.to_be_bytes());
        }
    }
}

impl Drop for Rdram {
    fn drop(&mut self) {
        // Workers may still hold a raw pointer to the storage.
        self.progress.wait_idle();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_only_for_conflicting_pages() {
        let p = Progress::new();
        let mut ram = Rdram::new(1 << 16, p.clone());
        let id = p.next_batch();
        ram.mark_write(0x1000, 0x10, id);
        ram.mark_read(0x3000, 0x10, id);
        p.set_submitted(id);
        // Unrelated pages and reads of read-only pages never block.
        ram.wait_read(0x2000, 4);
        ram.wait_read(0x3000, 4);
        ram.wait_write(0x4000, 4);
        // Conflicting access waits for the worker.
        let p2 = p.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            p2.complete(id);
        });
        ram.wait_write(0x3008, 4);
        assert_eq!(p.done(), id);
        t.join().unwrap();
        ram.wait_read(0x1000, 4);
    }

    #[test]
    fn page_ranges_wrap() {
        let p = Progress::new();
        let mut ram = Rdram::new(1 << 16, p.clone());
        ram.mark_write(0xF800, 0x1000, 7);
        assert_eq!(ram.wr[0xF], 7);
        assert_eq!(ram.wr[0], 7);
        assert_eq!(ram.wr[1], 0);
    }
}
