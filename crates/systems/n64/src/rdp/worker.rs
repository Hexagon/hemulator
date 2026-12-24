//! Rasterizer worker threads of the threaded RDP.
//!
//! The front end ([`super::Rdp`]) hands every worker the same batches of
//! commands. Each worker keeps its own copy of the RDP state (all copies
//! see the same commands, so they never diverge) and draws only the
//! framebuffer lines `y` with `y % workers == index`. TMEM is loaded by
//! the front end and arrives as [`TmemState`] items, so workers never read
//! textures from RDRAM.
//!
//! Lines of one image never share bytes (also not the hidden 9th bits,
//! which pair up neighbouring bytes) when the image starts at an even
//! address and its line pitch is even. Two images with the same base and
//! pitch map a line to the same bytes, so a worker owns the same bytes in
//! both. Draws run in parallel as long as every image accessed since the
//! last barrier satisfies this; any other draw waits at a barrier first
//! (all workers then agree on the same point because they see the same
//! state), and a draw whose own images could share bytes across lines is
//! done by worker 0 alone between two barriers. The result is the same as
//! drawing everything in order on one thread.
//!
//! With a single worker nothing of this applies: it draws everything.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Barrier};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::texture::TileInfo;
use super::{Renderer, Role, Rows, Surface, MAX_CMD_WORDS};
use crate::memory::{Progress, RawMem};

/// TMEM contents and tile descriptors after a load.
#[derive(Clone)]
pub(crate) struct TmemState {
    pub words: [u16; 2048],
    pub tiles: [TileInfo; 8],
}

/// One unit of work.
pub(crate) enum Item {
    Cmd {
        id: u8,
        len: u8,
        words: [u32; MAX_CMD_WORDS],
    },
    Tmem(Box<TmemState>),
}

impl Item {
    pub fn cmd(id: u32, w: &[u32]) -> Self {
        let mut words = [0; MAX_CMD_WORDS];
        words[..w.len()].copy_from_slice(w);
        Item::Cmd {
            id: id as u8,
            len: w.len() as u8,
            words,
        }
    }
}

struct Batch {
    id: u64,
    items: Vec<Item>,
    rdram: RawMem,
    /// Workers that have not finished the batch yet.
    remaining: AtomicUsize,
}

/// How long an idle worker keeps polling for the next batch before it
/// goes to sleep. The front end submits many small batches in a row while
/// a display list runs; waking a sleeping thread for each of them costs
/// the emulation thread a system call per worker and batch.
const SPIN: Duration = Duration::from_micros(200);

/// The next batch, or `None` when the pool is gone. Only how the thread
/// waits differs from a plain `recv`, never what it receives.
fn next_batch(rx: &Receiver<Arc<Batch>>) -> Option<Arc<Batch>> {
    let start = Instant::now();
    loop {
        match rx.try_recv() {
            Ok(batch) => return Some(batch),
            Err(TryRecvError::Disconnected) => return None,
            Err(TryRecvError::Empty) => {}
        }
        if start.elapsed() >= SPIN {
            return rx.recv().ok();
        }
        std::hint::spin_loop();
    }
}

/// The worker threads.
pub(crate) struct Pool {
    senders: Vec<Sender<Arc<Batch>>>,
    handles: Vec<JoinHandle<()>>,
}

impl Pool {
    /// Start `n` workers whose state is a copy of `front`'s.
    pub fn new(n: usize, front: &Renderer, progress: Arc<Progress>) -> Self {
        let barrier = Arc::new(Barrier::new(n));
        let mut senders = Vec::with_capacity(n);
        let mut handles = Vec::with_capacity(n);
        for index in 0..n {
            let (tx, rx) = channel::<Arc<Batch>>();
            let mut r = front.clone();
            r.set_role(Role::Back);
            let mut w = Worker {
                r,
                index,
                count: n,
                barrier: barrier.clone(),
                segment: Vec::new(),
            };
            w.r.rows = w.band();
            let progress = progress.clone();
            let handle = std::thread::Builder::new()
                .name(format!("n64-rdp-{index}"))
                .spawn(move || {
                    while let Some(batch) = next_batch(&rx) {
                        // SAFETY: the bus keeps RDRAM alive until every
                        // batch is done; the page fence and the band rules
                        // keep threads off each other's bytes.
                        let rdram = unsafe { batch.rdram.slice() };
                        w.run(&batch.items, rdram);
                        if batch.remaining.fetch_sub(1, Ordering::AcqRel) == 1 {
                            progress.complete(batch.id);
                        }
                    }
                })
                .expect("spawn RDP worker thread");
            senders.push(tx);
            handles.push(handle);
        }
        Self { senders, handles }
    }

    pub fn submit(&self, id: u64, items: Vec<Item>, rdram: RawMem) {
        let batch = Arc::new(Batch {
            id,
            items,
            rdram,
            remaining: AtomicUsize::new(self.senders.len()),
        });
        for tx in &self.senders {
            // A worker only stops when its sender is dropped.
            let _ = tx.send(batch.clone());
        }
    }
}

impl Drop for Pool {
    /// Finish the queued batches and join the threads.
    fn drop(&mut self) {
        self.senders.clear();
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

/// How a draw can run, given the images accessed since the last barrier.
#[derive(PartialEq, Eq, Debug)]
enum Plan {
    /// In parallel with what came before.
    Parallel,
    /// In parallel, after all workers finished what came before.
    AfterBarrier,
    /// By worker 0 alone, between two barriers.
    Alone,
}

struct Worker {
    r: Renderer,
    index: usize,
    count: usize,
    barrier: Arc<Barrier>,
    /// Images accessed since the last barrier.
    segment: Vec<Surface>,
}

impl Worker {
    fn band(&self) -> Rows {
        Rows {
            draw: true,
            stride: self.count as i32,
            phase: self.index as i32,
        }
    }

    fn run(&mut self, items: &[Item], rdram: &mut [u8]) {
        for item in items {
            match item {
                Item::Tmem(t) => self.r.set_tmem_state(t),
                Item::Cmd { id, len, words } => {
                    let id = *id as u32;
                    let w = &words[..*len as usize];
                    if self.count > 1 && Renderer::is_draw(id) {
                        self.draw(id, w, rdram);
                    } else {
                        self.r.execute(id, w, rdram);
                    }
                }
            }
        }
    }

    fn draw(&mut self, id: u32, w: &[u32], rdram: &mut [u8]) {
        let surfaces: Vec<Surface> = self.r.draw_surfaces().into_iter().flatten().collect();
        match plan(&self.segment, &surfaces, rdram.len() as u32) {
            Plan::Parallel => {}
            Plan::AfterBarrier => {
                self.barrier.wait();
                self.segment.clear();
            }
            Plan::Alone => {
                self.barrier.wait();
                self.segment.clear();
                self.r.rows = if self.index == 0 {
                    Rows::ALL
                } else {
                    Rows::NONE
                };
                self.r.execute(id, w, rdram);
                self.r.rows = self.band();
                self.barrier.wait();
                return;
            }
        }
        for s in surfaces {
            if !self.segment.contains(&s) {
                self.segment.push(s);
            }
        }
        self.r.execute(id, w, rdram);
    }
}

/// Byte range of a surface, if it does not wrap at the end of RDRAM.
fn range(s: &Surface, ram_len: u32) -> Option<(u32, u32)> {
    let start = s.start & (ram_len - 1);
    let end = start.checked_add(s.len)?;
    (end <= ram_len).then_some((start, end))
}

fn overlap(a: (u32, u32), b: (u32, u32)) -> bool {
    a.0 < b.1 && b.0 < a.1
}

/// Same base and pitch: a line maps to the same bytes in both images.
fn same_layout(a: &Surface, b: &Surface, ram_len: u32) -> bool {
    let m = ram_len - 1;
    (a.base & m) == (b.base & m) && a.pitch == b.pitch
}

fn plan(segment: &[Surface], draw: &[Surface], ram_len: u32) -> Plan {
    for (i, s) in draw.iter().enumerate() {
        let Some(rs) = range(s, ram_len) else {
            return Plan::Alone;
        };
        if s.base & 1 != 0 || s.pitch & 1 != 0 {
            return Plan::Alone;
        }
        for t in &draw[..i] {
            if let Some(rt) = range(t, ram_len) {
                if overlap(rs, rt) && !same_layout(s, t, ram_len) {
                    return Plan::Alone;
                }
            }
        }
    }
    for s in draw {
        let rs = range(s, ram_len).expect("checked above");
        for t in segment {
            let rt = range(t, ram_len).expect("segment surfaces do not wrap");
            if overlap(rs, rt) && !same_layout(s, t, ram_len) {
                return Plan::AfterBarrier;
            }
        }
    }
    Plan::Parallel
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surf(base: u32, pitch: u32, lines: u32) -> Surface {
        Surface {
            base,
            pitch,
            start: base,
            len: pitch * lines,
            write: true,
        }
    }

    const RAM: u32 = 1 << 23;

    #[test]
    fn plans() {
        let fb = surf(0x10_0000, 640, 240);
        let z = surf(0x20_0000, 640, 240);
        assert_eq!(plan(&[], &[fb, z], RAM), Plan::Parallel);
        assert_eq!(plan(&[fb, z], &[fb], RAM), Plan::Parallel);
        // Same buffer viewed with another pitch.
        assert_eq!(
            plan(&[fb], &[surf(0x10_0000, 1280, 120)], RAM),
            Plan::AfterBarrier
        );
        // Odd pitch (8bpp, odd width): lines share hidden bits.
        assert_eq!(plan(&[], &[surf(0x10_0000, 319, 240)], RAM), Plan::Alone);
        // Colour and depth overlapping with different layouts.
        assert_eq!(
            plan(&[], &[fb, surf(0x10_0000 + 640, 320, 10)], RAM),
            Plan::Alone
        );
        // Wrapping at the end of RDRAM.
        assert_eq!(plan(&[], &[surf(RAM - 640, 640, 2)], RAM), Plan::Alone);
    }
}
