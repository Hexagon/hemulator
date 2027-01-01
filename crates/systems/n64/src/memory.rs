//! RDRAM storage shared with the threaded RDP.
//!
//! The emulated RDP executes on worker threads (see [`crate::rdp`]), but
//! the emulation must behave exactly as if every queued RDP command had
//! finished the moment the RDP read it. Main-thread code therefore never
//! touches RDRAM directly: it goes through [`Rdram`], whose accessors first
//! wait until no queued RDP command reads or writes the 4 KiB pages
//! concerned.
//!
//! The RDP front end (main thread) marks, for every draw it queues, the
//! pages that the draw reads and writes ([`Rdram::mark`]) with the draw's
//! position in the [`Queue`]. A main-thread read waits for the last draw
//! that writes the page; a write also waits for the last draw that reads it.
//! Results are then identical to running the RDP on the main thread,
//! whatever the thread scheduling.
//!
//! The picture on the screen is only needed at the end of a field, but with
//! the contents memory had when the VI got to each line. [`Rdram::read_later`]
//! reads without waiting for the RDP: it takes note of the range, and only
//! if something is about to change it, the contents are copied before that.
//!
//! Soundness: the worker threads access RDRAM through a raw pointer
//! ([`Queue::memory`]) and the page fence guarantees that no byte is
//! accessed by the main thread and a worker at the same time (publishing
//! commands and reporting them done give the required happens-before
//! ordering). The storage is allocated once and never reallocated; [`Rdram`]
//! waits for all commands before it is dropped.

use std::cell::Cell;
use std::sync::Arc;

use crate::rdp::queue::Queue;
use crate::rdp::HiddenRam;

/// Fence granularity: 4 KiB pages.
const PAGE_SHIFT: u32 = 12;

/// The pages of `[off, off + len)` in a memory of `size` bytes, wrapping at
/// its end.
#[inline]
fn pages(size: usize, off: usize, len: usize) -> impl Iterator<Item = usize> {
    let count = size >> PAGE_SHIFT;
    let first = (off & (size - 1)) >> PAGE_SHIFT;
    let end = ((off & (size - 1)) + len).div_ceil(1 << PAGE_SHIFT);
    let touched = if len == 0 {
        0
    } else {
        (end - first).min(count)
    };
    (0..touched).map(move |n| (first + n) & (count - 1))
}

/// A range noted by [`Rdram::read_later`].
struct Later {
    start: usize,
    len: usize,
    /// Where `kept` has the contents, if they have been copied.
    kept: Option<usize>,
}

/// N64 main memory with the RDP page fence.
pub struct Rdram {
    bytes: Vec<u8>,
    /// The 9th bits, of which two belong to every two bytes. Only the RDP
    /// changes them, together with the bytes.
    hidden: HiddenRam,
    queue: Arc<Queue>,
    /// Commands before this position are done, as far as noticed here.
    done: Cell<u64>,
    /// The last position in `rd` and `wr`: reads need care until then.
    marked: u64,
    /// The same for writes, or `u64::MAX` while there are ranges to read
    /// later.
    guarded: u64,
    /// Per page: position after the last command that reads / writes it.
    rd: Vec<u64>,
    wr: Vec<u64>,
    /// Ranges to read later, and per page whether there are any in it that
    /// have not been copied.
    later: Vec<Later>,
    wanted: Vec<bool>,
    kept: Vec<u8>,
}

impl Rdram {
    pub(crate) fn new(size: usize, queue: Arc<Queue>, hidden: HiddenRam) -> Self {
        assert!(size.is_power_of_two());
        let pages = size >> PAGE_SHIFT;
        Self {
            bytes: vec![0; size],
            hidden,
            queue,
            done: Cell::new(0),
            marked: 0,
            guarded: 0,
            rd: vec![0; pages],
            wr: vec![0; pages],
            later: Vec::new(),
            wanted: vec![false; pages],
            kept: Vec::new(),
        }
    }

    /// Memory without an RDP.
    #[cfg(test)]
    pub(crate) fn alone(size: usize) -> Self {
        Self::new(size, Queue::new(), HiddenRam::new(size / 2))
    }

    /// The RDP has other storage for the 9th bits now.
    pub(crate) fn set_hidden(&mut self, hidden: HiddenRam) {
        self.forget_later();
        self.hidden = hidden;
    }

    /// The 9th bits of `[off, off + len)`, after the RDP has written them.
    fn hidden_bits(&self, off: usize, len: usize) -> &[u8] {
        let (start, end) = (off / 2, (off + len).div_ceil(2));
        self.hidden.get(start, end - start)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Wait for the RDP commands before `position`.
    #[cold]
    fn wait(&self, position: u64) {
        self.queue.wait_for(position);
        self.done.set(self.queue.done());
    }

    /// Wait until no queued RDP command writes `[off, off + len)`.
    #[inline(always)]
    pub fn wait_read(&self, off: usize, len: usize) {
        if self.marked > self.done.get() {
            self.wait_read_slow(off, len);
        }
    }

    #[inline(never)]
    fn wait_read_slow(&self, off: usize, len: usize) {
        for page in pages(self.len(), off, len) {
            if self.wr[page] > self.done.get() {
                self.wait(self.wr[page]);
            }
        }
    }

    /// Prepare for a change of `[off, off + len)`: wait until no queued RDP
    /// command reads or writes it, and copy what is to be read later.
    #[inline(always)]
    fn prepare_write(&mut self, off: usize, len: usize) {
        if self.guarded > self.done.get() {
            self.prepare_write_slow(off, len);
        }
    }

    #[inline(never)]
    fn prepare_write_slow(&mut self, off: usize, len: usize) {
        for page in pages(self.len(), off, len) {
            if self.wanted[page] {
                self.keep(page);
            }
            let last = self.wr[page].max(self.rd[page]);
            if last > self.done.get() {
                self.wait(last);
            }
        }
    }

    /// Record that the RDP command which ends at `position` of the queue
    /// uses `[off, off + len)`. Call this before the command is queued.
    pub(crate) fn mark(&mut self, off: usize, len: usize, write: bool, position: u64) {
        for page in pages(self.len(), off, len) {
            if !write {
                self.rd[page] = position;
                continue;
            }
            if self.wanted[page] {
                self.keep(page);
            }
            self.wr[page] = position;
        }
        self.marked = position;
        self.guarded = self.guarded.max(position);
    }

    /// Note that `[start, start + len)` will be read later, with the contents
    /// it has now (when the RDP has done what is queued). Returns a number
    /// for [`Self::later`], or `None` if the range is not inside memory.
    pub fn read_later(&mut self, start: usize, len: usize) -> Option<usize> {
        if start.checked_add(len)? > self.len() {
            return None;
        }
        for page in pages(self.len(), start, len) {
            self.wanted[page] = true;
        }
        self.guarded = u64::MAX;
        self.later.push(Later {
            start,
            len,
            kept: None,
        });
        Some(self.later.len() - 1)
    }

    /// The contents of a range when [`Self::read_later`] was called for it,
    /// and its 9th bits, two for every two bytes.
    pub fn later(&self, number: usize) -> (&[u8], &[u8]) {
        let &Later { start, len, kept } = &self.later[number];
        match kept {
            Some(at) => {
                let hidden = (start + len).div_ceil(2) - start / 2;
                self.kept[at..at + len + hidden].split_at(len)
            }
            None => {
                self.wait_read(start, len);
                (
                    &self.bytes[start..start + len],
                    self.hidden_bits(start, len),
                )
            }
        }
    }

    /// The contents of a range and its 9th bits
    #[cfg(feature = "gpu")]
    pub(crate) fn with_hidden(&self, start: usize, len: usize) -> (&[u8], &[u8]) {
        self.wait_read(start, len);
        (
            &self.bytes[start..start + len],
            self.hidden_bits(start, len),
        )
    }

    /// Whether a range noted by [`Self::read_later`] has not changed since.
    pub fn is_unchanged(&self, number: usize) -> bool {
        self.later[number].kept.is_none()
    }

    /// No range noted by [`Self::read_later`] will be read any more.
    pub fn forget_later(&mut self) {
        self.later.clear();
        self.kept.clear();
        self.wanted.fill(false);
        self.guarded = self.marked;
    }

    /// Copy the ranges to be read later that touch `page`: it will change.
    #[cold]
    fn keep(&mut self, page: usize) {
        let size = self.len();
        let mut later = std::mem::take(&mut self.later);
        for range in &mut later {
            let touches = |range: &Later| pages(size, range.start, range.len).any(|p| p == page);
            if range.kept.is_none() && touches(range) {
                self.wait_read(range.start, range.len);
                range.kept = Some(self.kept.len());
                let Later { start, len, .. } = *range;
                self.kept.extend_from_slice(&self.bytes[start..start + len]);
                let hidden = self
                    .hidden
                    .get(start / 2, (start + len).div_ceil(2) - start / 2);
                self.kept.extend_from_slice(hidden);
            }
        }
        self.later = later;
        self.wanted[page] = false;
    }

    /// Whole memory for reading, after all RDP work has finished.
    pub fn all(&self) -> &[u8] {
        self.wait_read(0, self.len());
        &self.bytes
    }

    /// Whole memory for writing, after all RDP work has finished.
    pub fn all_mut(&mut self) -> &mut [u8] {
        self.prepare_write(0, self.len());
        &mut self.bytes
    }

    /// Whole memory without waiting. Only for the RDP front end, which
    /// waits for the ranges it touches itself, and for single-threaded use.
    pub(crate) fn unfenced(&self) -> &[u8] {
        &self.bytes
    }

    /// Whole memory without waiting, for the RDP, which marks what it draws.
    pub(crate) fn unfenced_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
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
        self.prepare_write(off, len);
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
        // The workers may still be using the storage.
        self.queue.wait_for(self.queue.end());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    /// A worker that finishes what is queued once it is allowed to.
    fn slow_worker(queue: &Arc<Queue>, go: &Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
        queue.open(1);
        let (commands, go, mut at) = (queue.clone(), go.clone(), queue.end());
        let worker = std::thread::spawn(move || {
            while let Some(end) = commands.more(0, at) {
                while !go.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                at = end;
                commands.finish(0, at);
            }
        });
        // Or nobody could wake it.
        queue.set_thread(0, worker.thread().clone());
        worker
    }

    #[test]
    fn waits_only_for_conflicting_pages() {
        let queue = Queue::new();
        let go = Arc::new(AtomicBool::new(false));
        let worker = slow_worker(&queue, &go);
        let mut ram = Rdram::new(1 << 16, queue.clone(), HiddenRam::new(1 << 15));
        ram.mark(0x1000, 0x10, true, 1);
        ram.mark(0x3000, 0x10, false, 1);
        queue.push(&[0]);
        // Unrelated pages and reads of read-only pages never block.
        ram.wait_read(0x2000, 4);
        ram.wait_read(0x3000, 4);
        ram.write_u32(0x4000, 4);
        assert_eq!(queue.done(), 0);
        // Conflicting access waits for the worker.
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            go.store(true, Ordering::SeqCst);
        });
        ram.write_u32(0x3008, 4);
        assert_eq!(queue.done(), 1);
        ram.wait_read(0x1000, 4);
        release.join().unwrap();
        queue.close(|| worker.join().unwrap());
    }

    #[test]
    fn page_ranges_wrap() {
        let mut ram = Rdram::alone(1 << 16);
        ram.mark(0xF800, 0x1000, true, 7);
        assert_eq!((ram.wr[0xF], ram.wr[0], ram.wr[1]), (7, 7, 0));
        let touched = |off, len| pages(1 << 16, off, len).collect::<Vec<_>>();
        assert_eq!(touched(0x1FFF, 1), [1]);
        assert_eq!(touched(0x1FFF, 2), [1, 2]);
        assert_eq!(touched(0x2000, 0x1000), [2]);
        assert!(touched(0x1_2000, 0).is_empty());
        assert_eq!(touched(0x1_F000, 0x9_0000).len(), 16);
    }

    /// A range read later has the contents of the moment it was noted.
    #[test]
    fn reading_later() {
        let mut ram = Rdram::alone(1 << 16);
        for i in 0..0x4000 {
            ram.write_u8(i, (i >> 4) as u8);
        }
        let before = ram.all().to_vec();
        let ranges = [
            (0x0FF0, 0x20),
            (0x1000, 0x10),
            (0x1800, 0x1800),
            (0x3000, 4),
        ];
        let numbers = ranges.map(|(start, len)| ram.read_later(start, len).unwrap());
        assert_eq!(ram.read_later(0xFFF0, 0x20), None, "not inside memory");
        ram.write_u32(0x0800, !0); // The same page as the first range
        ram.write_u32(0x1004, !0);
        let same_place = ram.read_later(0x1000, 0x10).unwrap();
        ram.write_u8(0x1005, 0);
        ram.get_mut(0x1FFF, 2).unwrap().fill(0);
        for (number, (start, len)) in numbers.into_iter().zip(ranges) {
            assert_eq!(
                ram.later(number).0,
                &before[start..start + len],
                "{start:X}"
            );
        }
        assert_eq!(
            ram.later(same_place).0[4..8],
            [!0; 4],
            "noted after a change"
        );
        assert_eq!(ram.read_u8(0x1005), 0);
        ram.forget_later();
        assert_eq!(ram.guarded, 0, "writes are quick again");
        // Changing everything at once
        let all = ram.read_later(0, 1 << 16).unwrap();
        let before = ram.all().to_vec();
        ram.all_mut().fill(0x55);
        assert!(ram.later(all).0 == before);
    }

    /// A draw into a range to be read later waits until it has been copied,
    /// with the result of the draws before it.
    #[test]
    fn reading_later_and_drawing() {
        let queue = Queue::new();
        let go = Arc::new(AtomicBool::new(false));
        let worker = slow_worker(&queue, &go);
        let mut ram = Rdram::new(1 << 16, queue.clone(), HiddenRam::new(1 << 15));
        ram.mark(0x1000, 0x100, true, 1);
        queue.push(&[0]);
        let number = ram.read_later(0x1000, 0x10).unwrap();
        ram.mark(0x2000, 0x100, true, 2);
        queue.push(&[0]);
        assert_eq!(queue.done(), 0, "nothing to wait for");
        go.store(true, Ordering::SeqCst);
        ram.mark(0x1800, 0x100, true, 3);
        assert!(queue.done() >= 1, "copied after the first draw");
        assert_eq!(ram.later[number].kept, Some(0));
        queue.push(&[0]);
        ram.all();
        assert_eq!(queue.done(), 3);
        queue.close(|| worker.join().unwrap());
    }
}
