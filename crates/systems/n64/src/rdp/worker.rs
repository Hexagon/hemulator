//! Rasterizer worker threads of the threaded RDP.
//!
//! All workers read the same commands from the front end's [`Queue`]. Each
//! keeps its own copy of the RDP state (all copies see the same commands, so
//! they never diverge) and draws only the framebuffer lines `y` with
//! `y % workers == index`. TMEM is loaded by the front end, which sends the
//! result along ([`Renderer::loaded`]), so workers never read textures from
//! RDRAM.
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

use std::sync::{Arc, Barrier};
use std::thread::JoinHandle;

use super::queue::Queue;
use super::{CommandInterface, Renderer, Role, Rows, Surface, LOADED_WORDS, MAX_CMD_WORDS};

/// The worker threads.
pub(crate) struct Pool {
    queue: Arc<Queue>,
    threads: Vec<JoinHandle<()>>,
}

impl Pool {
    /// Start `count` workers whose state is a copy of `front`'s.
    pub fn new(count: usize, front: &Renderer, queue: Arc<Queue>) -> Self {
        queue.open(count);
        let barrier = Arc::new(Barrier::new(count));
        let start = |index| {
            let mut worker = Worker {
                r: front.clone(),
                index,
                count,
                barrier: barrier.clone(),
                segment: Vec::new(),
            };
            worker.r.set_role(Role::Back);
            worker.r.rows = worker.band();
            let (commands, start) = (queue.clone(), queue.end());
            let thread = std::thread::Builder::new()
                .name(format!("n64-rdp-{index}"))
                .spawn(move || worker.work(&commands, start))
                .expect("spawn RDP worker thread");
            queue.set_thread(index, thread.thread().clone());
            thread
        };
        Self {
            threads: (0..count).map(start).collect(),
            queue,
        }
    }
}

impl Drop for Pool {
    /// Finish the queued commands and join the threads.
    fn drop(&mut self) {
        let threads = &mut self.threads;
        self.queue.close(|| {
            for thread in threads.drain(..) {
                let _ = thread.join();
            }
        });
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

    /// Do everything in the queue from position `at` on, until it closes.
    fn work(&mut self, queue: &Queue, mut at: u64) {
        while let Some(end) = queue.more(self.index, at) {
            // SAFETY: the bus keeps RDRAM alive until every command is done;
            // the page fence and the band rules keep threads off each
            // other's bytes.
            let rdram = unsafe { queue.memory() };
            while at < end {
                #[cfg(test)]
                queue.rest(self.index, at);
                at = self.step(queue, at, rdram);
                queue.finish(self.index, at);
            }
        }
    }

    /// Execute the command at position `at`. Returns the next one's position.
    fn step(&mut self, queue: &Queue, at: u64, rdram: &mut [u8]) -> u64 {
        let id = queue.word(at) >> 24 & 0x3F;
        let mut words = [0; MAX_CMD_WORDS];
        let w = &mut words[..CommandInterface::command_size(id) as usize / 4];
        let next = at + w.len() as u64;
        for (word, position) in w.iter_mut().zip(at..) {
            *word = queue.word(position);
        }
        if Renderer::is_load(id) {
            let end = next + LOADED_WORDS as u64;
            self.r.take_loaded(w, (next..end).map(|p| queue.word(p)));
            return end;
        }
        if self.count > 1 && Renderer::is_draw(id) {
            self.draw(id, w, rdram);
        } else {
            self.r.execute(id, w, rdram);
        }
        next
    }

    fn draw(&mut self, id: u32, w: &[u32], rdram: &mut [u8]) {
        let lines = self.r.scissor_lines();
        let surfaces: Vec<Surface> = self.r.draw_surfaces(lines).into_iter().flatten().collect();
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
