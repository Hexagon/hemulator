//! The queue between the RDP front end and its drawing threads.
//!
//! All workers read the same stream of 32-bit words, each at its own pace.
//! The emulation thread writes it into a ring: every command as the RDP
//! reads it and, after a TMEM load, what the load changed. A *position* is
//! the number of words before a place in the stream. Positions only ever
//! grow, also when the workers are replaced by others.
//!
//! [`crate::memory::Rdram`] notes for each page the position after the last
//! command that uses it, and waits there until every worker has passed it.
//!
//! Commands are added, published and waited for by one thread at a time, the
//! emulation thread. The words themselves are atomic, so a mistake here can
//! spoil a picture but not memory safety.

use std::sync::atomic::Ordering::{Relaxed, SeqCst};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::Thread;
use std::time::{Duration, Instant};

/// Words in the ring, a power of two. The emulation waits when the slowest
/// worker is this far behind (which tests want to see).
const RING: usize = if cfg!(test) { 1 << 13 } else { 1 << 19 };

/// The most workers there can be.
pub(crate) const MAX_WORKERS: usize = 32;

/// How long a worker that runs out of commands looks for more before it goes
/// to sleep. Waking it costs the emulation thread a system call.
const SPIN: Duration = Duration::from_micros(200);

/// Keeps a value that several threads use away from others in the cache.
#[derive(Default)]
#[repr(align(128))]
struct Apart<T>(T);

/// A worker as the emulation thread sees it.
#[derive(Default)]
struct Worker {
    /// It has finished everything before this position.
    done: AtomicU64,
    /// It sleeps, or is about to, until somebody wakes it.
    asleep: AtomicBool,
    thread: Mutex<Option<Thread>>,
}

impl Worker {
    fn wake(&self) {
        let thread = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(thread) = &*thread {
            thread.unpark();
        }
    }
}

pub(crate) struct Queue {
    /// Made for the first worker.
    ring: OnceLock<Box<[AtomicU32]>>,
    /// Position after everything queued so far (only the emulation thread
    /// uses this one).
    end: AtomicU64,
    /// The ring has room up to this position at least.
    room: AtomicU64,
    /// What the commands draw into.
    memory: AtomicPtr<u8>,
    memory_len: AtomicUsize,
    /// The workers may read up to this position.
    published: Apart<AtomicU64>,
    /// No more commands will follow the published ones.
    closing: AtomicBool,
    /// How many of `workers` there are.
    count: AtomicUsize,
    workers: [Apart<Worker>; MAX_WORKERS],
    /// Position the emulation thread sleeps for, if it does.
    awaited: Apart<AtomicU64>,
    lock: Mutex<()>,
    arrived: Condvar,
    #[cfg(test)]
    dawdling: AtomicBool,
}

const NOTHING: u64 = u64::MAX;

impl Queue {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            ring: OnceLock::new(),
            end: AtomicU64::new(0),
            room: AtomicU64::new(RING as u64),
            memory: AtomicPtr::new(std::ptr::null_mut()),
            memory_len: AtomicUsize::new(0),
            published: Apart::default(),
            closing: AtomicBool::new(false),
            count: AtomicUsize::new(0),
            workers: std::array::from_fn(|_| Apart::default()),
            awaited: Apart(AtomicU64::new(NOTHING)),
            lock: Mutex::new(()),
            arrived: Condvar::new(),
            #[cfg(test)]
            dawdling: AtomicBool::new(false),
        })
    }

    fn ring(&self) -> &[AtomicU32] {
        self.ring
            .get_or_init(|| (0..RING).map(|_| AtomicU32::new(0)).collect())
    }

    fn workers(&self) -> impl Iterator<Item = &Worker> {
        self.workers[..self.count.load(Relaxed)]
            .iter()
            .map(|w| &w.0)
    }

    // ----- Emulation thread -----

    /// Prepare for `count` new workers, which start at the current end.
    pub fn open(&self, count: usize) {
        assert!(self.count.load(Relaxed) == 0 && count <= MAX_WORKERS);
        self.ring();
        for worker in &self.workers[..count] {
            worker.0.done.store(self.end(), Relaxed);
        }
        self.count.store(count, SeqCst);
    }

    /// The thread to wake when worker `index` sleeps.
    pub fn set_thread(&self, index: usize, thread: Thread) {
        let slot = &self.workers[index].0.thread;
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(thread);
    }

    /// Let the workers finish what is queued and then end; `join` waits for
    /// their threads.
    pub fn close(&self, join: impl FnOnce()) {
        self.publish();
        self.closing.store(true, SeqCst);
        for worker in self.workers() {
            worker.wake();
        }
        join();
        self.count.store(0, SeqCst);
        self.closing.store(false, SeqCst);
    }

    /// Position after everything queued so far.
    pub fn end(&self) -> u64 {
        self.end.load(Relaxed)
    }

    /// Add `words` to the queue. The workers see them after
    /// [`Self::publish`], and all of them at once.
    pub fn push(&self, words: &[u32]) {
        let start = self.end();
        let end = start + words.len() as u64;
        if end > self.room.load(Relaxed) {
            self.wait_for(end - RING as u64);
            self.room.store(self.done() + RING as u64, Relaxed);
        }
        let ring = self.ring();
        for (at, &word) in (start..).zip(words) {
            ring[at as usize % RING].store(word, Relaxed);
        }
        self.end.store(end, Relaxed);
    }

    /// Hand everything queued so far to the workers.
    pub fn publish(&self) {
        let end = self.end();
        if self.published.0.load(Relaxed) != end {
            self.published.0.store(end, SeqCst);
        }
        // Either this sees that a worker falls asleep, or the worker sees the
        // new commands before it does.
        for worker in self.workers() {
            if worker.asleep.load(SeqCst) && worker.done.load(Relaxed) != end {
                worker.wake();
            }
        }
    }

    /// Everything before this position is finished.
    pub fn done(&self) -> u64 {
        let done = self.workers().map(|worker| worker.done.load(SeqCst));
        done.min().unwrap_or(self.end())
    }

    /// Wait until everything before `position` is finished.
    pub fn wait_for(&self, position: u64) {
        if self.done() >= position {
            return;
        }
        self.publish();
        // It does not take long, as a rule.
        for _ in 0..2000 {
            std::hint::spin_loop();
            if self.done() >= position {
                return;
            }
        }
        let mut guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.awaited.0.store(position, SeqCst);
        while self.done() < position {
            guard = self.arrived.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        self.awaited.0.store(NOTHING, Relaxed);
    }

    /// Choose the memory that the commands queued from now on draw into.
    pub fn set_memory(&self, memory: &mut [u8]) {
        let (start, len) = (memory.as_mut_ptr(), memory.len());
        if (self.memory.load(Relaxed), self.memory_len.load(Relaxed)) != (start, len) {
            self.wait_for(self.end());
            self.memory.store(start, Relaxed);
            self.memory_len.store(len, Relaxed);
        }
    }

    /// Make the workers slow, each at other commands, so that it shows when
    /// something does not wait for them.
    #[cfg(test)]
    pub fn dawdle(&self, yes: bool) {
        self.dawdling.store(yes, Relaxed);
    }

    // ----- Workers -----

    /// The position up to which worker `index` can read, once that is more
    /// than `at`, or `None` if nothing will follow.
    pub fn more(&self, index: usize, at: u64) -> Option<u64> {
        let me = &self.workers[index].0;
        let mut since = None;
        loop {
            // In this order, so as not to miss what was published last.
            let closing = self.closing.load(SeqCst);
            let end = self.published.0.load(SeqCst);
            if end != at {
                return Some(end);
            }
            if closing {
                return None;
            }
            if since.get_or_insert_with(Instant::now).elapsed() < SPIN {
                std::hint::spin_loop();
                continue;
            }
            me.asleep.store(true, SeqCst);
            if self.published.0.load(SeqCst) == at && !self.closing.load(SeqCst) {
                std::thread::park();
            }
            me.asleep.store(false, SeqCst);
        }
    }

    /// Take some time before the command at `position`, if that is wanted.
    #[cfg(test)]
    pub fn rest(&self, index: usize, position: u64) {
        if self.dawdling.load(Relaxed) {
            let random = crate::random::mix(position << 5 | index as u64);
            match random % 64 {
                0 => std::thread::sleep(Duration::from_micros(random >> 32 & 0xFF)),
                1..=20 => (0..random >> 32 & 0xFFF).for_each(|_| std::hint::spin_loop()),
                _ => {}
            }
        }
    }

    /// The published word at `position`.
    #[inline]
    pub fn word(&self, position: u64) -> u32 {
        self.ring()[position as usize % RING].load(Relaxed)
    }

    /// The memory to draw into.
    ///
    /// # Safety
    /// Only for a worker with published commands it has not finished. It may
    /// touch only the bytes that these commands let it use.
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn memory(&self) -> &mut [u8] {
        std::slice::from_raw_parts_mut(self.memory.load(Relaxed), self.memory_len.load(Relaxed))
    }

    /// Worker `index` has finished everything before `position`.
    pub fn finish(&self, index: usize, position: u64) {
        self.workers[index].0.done.store(position, SeqCst);
        // Either this sees that the emulation thread waits, or that thread
        // sees the new position before it sleeps.
        if self.awaited.0.load(SeqCst) <= position {
            drop(self.lock.lock());
            self.arrived.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread::JoinHandle;

    /// Workers that add up the words they read and stop to rest now and then.
    fn readers(queue: &Arc<Queue>, rests: &[u64]) -> Vec<JoinHandle<u64>> {
        queue.open(rests.len());
        let start = |(index, &rest): (usize, &u64)| {
            let (mine, mut at) = (queue.clone(), queue.end());
            let thread = std::thread::spawn(move || {
                let mut sum = 0u64;
                while let Some(end) = mine.more(index, at) {
                    while at < end {
                        assert_eq!(mine.word(at), at as u32, "word {at}");
                        sum += u64::from(mine.word(at));
                        at += 1;
                        if rest != 0 && at % rest == 0 {
                            std::thread::sleep(Duration::from_micros(300));
                        }
                        mine.finish(index, at);
                    }
                }
                sum
            });
            queue.set_thread(index, thread.thread().clone());
            thread
        };
        rests.iter().enumerate().map(start).collect()
    }

    fn push_numbers(queue: &Queue, count: usize) {
        let start = queue.end() as u32;
        let words: Vec<u32> = (start..start + count as u32).collect();
        queue.push(&words);
    }

    fn close(queue: &Queue, readers: Vec<JoinHandle<u64>>) -> Vec<u64> {
        let mut sums = Vec::new();
        queue.close(|| sums = readers.into_iter().map(|r| r.join().unwrap()).collect());
        sums
    }

    /// Everybody gets every word, also when the ring is full and when a
    /// worker sleeps, and positions go on with the next workers.
    #[test]
    fn everybody_reads_everything() {
        let queue = Queue::new();
        let mut before = 0;
        for rests in [&[0][..], &[0, 200_000], &[90_000, 0, 170_000]] {
            let readers = readers(&queue, rests);
            for n in 0..3000 {
                push_numbers(&queue, 1 + n * 7 % 1500);
                if n % 3 == 0 {
                    queue.publish();
                }
                if n % 1000 == 999 {
                    queue.wait_for(queue.end());
                    assert_eq!(queue.done(), queue.end());
                    std::thread::sleep(2 * SPIN);
                }
            }
            let end = queue.end();
            assert!(end - before > 3 * RING as u64);
            let sum: u64 = (before..end).sum();
            assert_eq!(close(&queue, readers), vec![sum; rests.len()]);
            assert_eq!(queue.done(), end, "without workers nothing is open");
            before = end;
        }
    }

    /// Waiting for a position hands out the commands before it, wakes the
    /// workers and lasts until the slowest one is there.
    #[test]
    fn waits_for_the_slowest() {
        let queue = Queue::new();
        let readers = readers(&queue, &[0, 1]);
        for _ in 0..40 {
            push_numbers(&queue, 3);
            let position = queue.end();
            push_numbers(&queue, 5);
            assert!(queue.done() < position, "nothing is published yet");
            queue.wait_for(position);
            assert!(queue.done() >= position);
            assert!(queue.workers().all(|w| w.done.load(SeqCst) >= position));
        }
        close(&queue, readers);
    }
}
