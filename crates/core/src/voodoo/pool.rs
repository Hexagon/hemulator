//! Threads that draw

use super::render::{draw, Argb, Counters, Job, Pixel, Shape, Share, Shared, State, Store};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Condvar, Mutex};

/// Jobs that are handed over together
const BATCH: usize = 48;
/// The same for a graphics card, which has a long way to each batch
#[cfg(feature = "gpu")]
const GPU_BATCH: usize = 4096;
/// Most pixels in a job that the CPU writes
const MOST_PIXELS: usize = 1024;
/// Most threads that help
const MOST_THREADS: usize = 6;

/// How many batches each thread has finished
struct Progress {
    finished: Mutex<Vec<u64>>,
    changed: Condvar,
}

impl Progress {
    fn new(threads: usize) -> Arc<Self> {
        Arc::new(Self {
            finished: Mutex::new(vec![0; threads]),
            changed: Condvar::new(),
        })
    }
}

pub(super) struct Pool {
    pub shared: Arc<Shared>,
    jobs: Vec<Job>,
    /// Threads to use, 0 to draw in the caller
    threads: usize,
    /// Started with the first batch
    workers: Vec<Sender<Arc<Vec<Job>>>>,
    progress: Arc<Progress>,
    /// Batches handed over since the threads were started
    batches: u64,
    /// The last batch that draws in the color buffers at these addresses
    drawn: Vec<(usize, u64)>,
    /// Everything is drawn
    idle: bool,
    #[cfg(feature = "gpu")]
    card: Card,
}

/// The graphics card of the computer
#[cfg(feature = "gpu")]
#[derive(Default)]
struct Card {
    /// Draws instead of the threads, unless it rests
    painter: Option<super::gpu::Painter>,
    /// The threads draw now, and what they change is noted for the painter.
    rests: bool,
    /// Chooses who draws, if nobody has
    choice: Option<emu_gpu::Choice>,
    /// The buffers that the threads have drawn in since the painter did
    layout: Option<super::render::Layout>,
}

#[cfg(feature = "gpu")]
impl Card {
    fn draws(&self) -> bool {
        self.painter.is_some() && !self.rests
    }

    /// There is something to draw.
    fn note(&mut self, state: &State, shape: &Shape, shared: &Shared) {
        if let Some(choice) = &mut self.choice {
            choice.add_pixels(shape.size(state));
        }
        if !self.rests || self.layout == Some(state.layout) {
            return;
        }
        let layout = state.layout;
        self.layout = Some(layout);
        let lines = layout.lines.max(layout.y_origin + 1).max(0) as usize;
        let len = shared.frame.len();
        for surface in [Some(layout.color), layout.aux].into_iter().flatten() {
            let range = surface.range(lines);
            let wraps = range.end > len;
            (shared.changed).mark_all(if wraps { 0..len } else { range });
        }
    }
}

/// A pool with a copy of the memory. This one must be idle.
impl Clone for Pool {
    fn clone(&self) -> Self {
        #[allow(unused_mut)]
        let mut pool = Self::new(self.shared.copy());
        #[cfg(feature = "gpu")]
        pool.set_gpu(self.gpu());
        pool
    }
}

/// The memory and the counters of the threads in a save state
pub(super) mod memory {
    use super::*;
    use crate::serde_state::Blob;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::sync::atomic::{AtomicU16, Ordering};
    use std::sync::RwLock;

    #[derive(Serialize, Deserialize)]
    struct Memory {
        frame: Blob<u16>,
        texture: Vec<Blob<u8>>,
        counters: [u32; 5],
    }

    /// Of a pool that is idle
    pub fn serialize<S: Serializer>(pool: &Pool, s: S) -> Result<S::Ok, S::Error> {
        let shared = &pool.shared;
        let frame = shared.frame.iter().map(|v| v.load(Ordering::Relaxed));
        let texture = shared.texture.iter();
        let c = &shared.counters;
        let counters = [
            &c.pixels_in,
            &c.chroma_fail,
            &c.depth_fail,
            &c.alpha_fail,
            &c.pixels_out,
        ];
        Memory {
            frame: Blob(frame.collect()),
            texture: texture.map(|t| Blob(t.read().unwrap().clone())).collect(),
            counters: counters.map(|counter| counter.load(Ordering::Relaxed)),
        }
        .serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Pool, D::Error> {
        let memory = Memory::deserialize(d)?;
        let mut shared = Shared::new(0, 0, 0);
        shared.frame = memory.frame.0.into_iter().map(AtomicU16::new).collect();
        shared.texture = (memory.texture.into_iter())
            .map(|t| RwLock::new(t.0))
            .collect();
        let [pixels_in, chroma_fail, depth_fail, alpha_fail, pixels_out] =
            memory.counters.map(Into::into);
        shared.counters = Counters {
            pixels_in,
            chroma_fail,
            depth_fail,
            alpha_fail,
            pixels_out,
        };
        Ok(Pool::new(shared))
    }
}

impl Pool {
    pub fn new(shared: Shared) -> Self {
        let cores = std::thread::available_parallelism().map_or(1, |count| count.get());
        Self {
            shared: Arc::new(shared),
            jobs: Vec::new(),
            // One is left for the rest of the machine
            threads: match cores - 1 {
                0 | 1 => 0,
                threads => threads.min(MOST_THREADS),
            },
            workers: Vec::new(),
            progress: Progress::new(0),
            batches: 0,
            drawn: Vec::new(),
            idle: true,
            #[cfg(feature = "gpu")]
            card: Card::default(),
        }
    }

    /// Draw with a graphics card, or with the threads
    #[cfg(feature = "gpu")]
    pub fn set_gpu(&mut self, gpu: Option<Arc<emu_gpu::Gpu>>) {
        self.replace_painter(gpu);
        self.card.choice = None;
        self.rest_card(false);
    }

    /// Draw the next picture with the faster one of the threads and this graphics card. To
    /// be called for each picture. The threads draw until the card is ready.
    #[cfg(feature = "gpu")]
    pub fn offer_gpu(&mut self, gpu: Option<Arc<emu_gpu::Gpu>>) {
        let shares_textures = self.shared.texture.is_empty();
        let is_ready = gpu
            .as_ref()
            .is_none_or(|gpu| super::gpu::Programs::of(gpu, shares_textures).are_ready(gpu));
        if !is_ready {
            return;
        }
        self.replace_painter(gpu);
        if self.card.painter.is_none() {
            self.card.choice = None;
            return self.rest_card(false);
        }
        let uses_card = self.card.choice.get_or_insert_default().next_picture();
        self.rest_card(!uses_card);
    }

    #[cfg(feature = "gpu")]
    fn replace_painter(&mut self, gpu: Option<Arc<emu_gpu::Gpu>>) {
        let same = match (&gpu, self.gpu()) {
            (Some(new), Some(old)) => Arc::ptr_eq(new, &old),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.sync();
            self.shared.changed.mark_all(0..self.shared.frame.len());
            self.card.painter = gpu.map(|gpu| super::gpu::Painter::new(gpu, &self.shared));
        }
    }

    /// Let the threads draw for the card, or the card itself again
    #[cfg(feature = "gpu")]
    pub fn rest_card(&mut self, rests: bool) {
        if self.card.rests != rests {
            self.sync();
            self.card.rests = rests;
            self.card.layout = None;
        }
    }

    #[cfg(feature = "gpu")]
    pub fn gpu(&self) -> Option<Arc<emu_gpu::Gpu>> {
        let painter = self.card.painter.as_ref();
        painter.map(|painter| painter.gpu().clone())
    }

    /// Do something that the emulation has to wait for
    fn timed(&mut self, work: impl FnOnce(&mut Self)) {
        #[cfg(feature = "gpu")]
        if self.card.choice.is_some() {
            let start = std::time::Instant::now();
            work(self);
            if let Some(choice) = &mut self.card.choice {
                choice.add_time(start.elapsed());
            }
            return;
        }
        work(self)
    }

    /// Most jobs in a batch
    fn batch(&self) -> usize {
        #[cfg(feature = "gpu")]
        if self.card.draws() {
            return GPU_BATCH;
        }
        BATCH
    }

    /// Carry out all jobs so far before those that come now
    pub fn finish_before_next(&mut self) {
        #[cfg(feature = "gpu")]
        if self.card.draws() {
            // The card takes batches in order.
            return self.submit();
        }
        self.sync();
    }

    /// Before something else writes to the frame buffer memory
    pub fn before_write(&mut self, _range: std::ops::Range<usize>) {
        #[cfg(feature = "gpu")]
        if self.card.draws() {
            self.submit();
            if !(self.card.painter.as_ref()).is_some_and(|painter| painter.has_drawn(&_range)) {
                return;
            }
        }
        self.sync();
    }

    /// Before a write to a texture memory
    pub fn before_texture_write(&mut self) {
        #[cfg(feature = "gpu")]
        if self.card.draws() {
            // The card has a copy, which changes after what it draws now.
            return self.submit();
        }
        self.sync();
    }

    /// After a write of up to 4 bytes to a texture memory
    pub fn texture_written(&mut self, _index: usize, _address: usize) {
        #[cfg(feature = "gpu")]
        if let Some(painter) = &self.card.painter {
            painter.textures[_index].mark(_address);
            painter.textures[_index].mark(_address + 3);
        }
    }

    /// Before the picture is shown from the memory. What the threads draw gets there by
    /// itself.
    pub fn show(&mut self) {
        #[cfg(feature = "gpu")]
        if self.card.draws() {
            self.sync();
        }
    }

    /// The graphics card does not answer: go on with the threads
    #[cfg(feature = "gpu")]
    fn give_up_gpu(&mut self) {
        use crate::logging::{log, LogCategory, LogLevel};
        let Some(painter) = self.card.painter.take() else {
            return;
        };
        log(LogCategory::PPU, LogLevel::Error, || {
            let reason = painter.gpu().lost().unwrap_or("no answer").to_string();
            format!("The graphics card stopped, drawing with the processor: {reason}")
        });
    }

    /// Use this many threads instead of the number that fits the computer
    #[cfg(test)]
    pub fn set_threads(&mut self, threads: usize) {
        self.sync();
        self.workers.clear();
        self.progress = Progress::new(0);
        self.threads = threads;
    }

    pub fn draw(&mut self, state: Arc<State>, shape: Shape) {
        self.note_target(state.layout.color.base);
        #[cfg(feature = "gpu")]
        self.card.note(&state, &shape, &self.shared);
        self.jobs.push(Job::Draw { state, shape });
        if self.jobs.len() >= self.batch() {
            self.submit();
        }
    }

    /// Write to the frame buffer in turn with the drawing. `buffer` is the
    /// color buffer that belongs to it.
    pub fn store(&mut self, buffer: usize, store: Store) {
        if self.idle {
            self.shared.store(store.address, store.value);
            return;
        }
        self.note_target(buffer);
        #[cfg(feature = "gpu")]
        if self.card.rests {
            let address = store.address & (self.shared.frame.len() - 1);
            self.shared.changed.mark(address);
        }
        match self.jobs.last_mut() {
            Some(Job::Stores(stores)) if stores.len() < MOST_PIXELS => stores.push(store),
            _ => {
                if self.jobs.len() >= self.batch() {
                    self.submit();
                }
                self.jobs.push(Job::Stores(vec![store]));
            }
        }
    }

    /// Send a pixel from the CPU through the pixel pipeline
    pub fn pixel(&mut self, state: Arc<State>, pixel: Pixel, color: Argb) {
        if let Some(Job::Draw {
            state: last,
            shape: Shape::Pixels(pixels),
        }) = self.jobs.last_mut()
        {
            if pixels.len() < MOST_PIXELS && Arc::ptr_eq(last, &state) {
                pixels.push((pixel, color));
                return;
            }
        }
        self.draw(state, Shape::Pixels(vec![(pixel, color)]));
    }

    /// The next batch draws in the color buffer at this address
    fn note_target(&mut self, buffer: usize) {
        self.idle = false;
        let batch = self.batches + 1;
        match self
            .drawn
            .iter_mut()
            .find(|(address, _)| *address == buffer)
        {
            Some((_, last)) => *last = batch,
            None => self.drawn.push((buffer, batch)),
        }
    }

    /// Hand over what is collected
    pub fn submit(&mut self) {
        if !self.jobs.is_empty() {
            self.timed(Self::hand_over);
        }
    }

    fn hand_over(&mut self) {
        if self.jobs.is_empty() {
            return;
        }
        #[cfg(feature = "gpu")]
        if (self.gpu()).is_some_and(|gpu| gpu.lost().is_some()) {
            self.give_up_gpu();
        }
        let jobs = std::mem::take(&mut self.jobs);
        #[cfg(feature = "gpu")]
        if self.card.draws() {
            let painter = self.card.painter.as_mut().expect("it draws");
            return painter.run(&jobs, &self.shared);
        }
        if self.threads > 0 && self.workers.is_empty() {
            self.start();
        }
        if self.workers.is_empty() {
            let share = Share {
                index: 0,
                threads: 1,
            };
            run(&jobs, &self.shared, share);
            return;
        }
        self.batches += 1;
        let jobs = Arc::new(jobs);
        for worker in &self.workers {
            worker.send(jobs.clone()).expect("the thread runs");
        }
    }

    /// Hand over the end of a picture in the color buffer at this address, to be shown soon
    pub fn submit_picture(&mut self, _buffer: usize) {
        self.submit();
        #[cfg(feature = "gpu")]
        if self.card.draws() {
            self.timed(|pool| {
                let painter = pool.card.painter.as_mut().expect("it draws");
                painter.prepare(_buffer, &pool.shared);
            });
        }
    }

    /// Wait until everything is drawn
    pub fn sync(&mut self) {
        if !self.idle {
            self.timed(Self::finish);
        }
    }

    fn finish(&mut self) {
        self.hand_over();
        #[cfg(feature = "gpu")]
        if self.card.draws() {
            let painter = self.card.painter.as_mut().expect("it draws");
            if !painter.read_all(&self.shared) {
                self.give_up_gpu();
            }
        }
        self.wait(self.batches);
        self.drawn.clear();
        self.idle = true;
    }

    /// Wait for what is drawn in the color buffer at this address
    pub fn sync_buffer(&mut self, buffer: usize) {
        let batch = self.drawn.iter().find(|(address, _)| *address == buffer);
        if let Some(&(_, batch)) = batch {
            self.timed(|pool| pool.finish_buffer(buffer, batch));
        }
    }

    fn finish_buffer(&mut self, _buffer: usize, batch: u64) {
        #[cfg(feature = "gpu")]
        if self.card.draws() {
            self.hand_over();
            // It may have stopped there.
            if let Some(painter) = &mut self.card.painter {
                if !painter.read_buffer(_buffer, &self.shared) {
                    self.give_up_gpu();
                    // No thread has these batches.
                    self.drawn.clear();
                    self.idle = true;
                }
                return;
            }
        }
        if batch > self.batches {
            self.hand_over();
        }
        self.wait(batch);
    }

    fn wait(&self, batch: u64) {
        let mut finished = self.progress.finished.lock().unwrap();
        while finished.iter().any(|&last| last < batch) {
            finished = self.progress.changed.wait(finished).unwrap();
        }
    }

    fn start(&mut self) {
        let mut receivers = Vec::new();
        for _ in 0..self.threads {
            let (sender, receiver) = channel::<Arc<Vec<Job>>>();
            self.workers.push(sender);
            receivers.push(receiver);
        }
        let threads = self.threads;
        self.progress = Progress::new(threads);
        self.batches = 0;
        for (index, receiver) in receivers.into_iter().enumerate() {
            let shared = self.shared.clone();
            let progress = self.progress.clone();
            let started = std::thread::Builder::new()
                .name(format!("voodoo {index}"))
                .spawn(move || {
                    while let Ok(jobs) = receiver.recv() {
                        run(&jobs, &shared, Share { index, threads });
                        progress.finished.lock().unwrap()[index] += 1;
                        progress.changed.notify_all();
                    }
                });
            if started.is_err() {
                // Without threads the caller draws. Those already started
                // end when their channels close.
                self.workers.clear();
                self.progress = Progress::new(0);
                self.threads = 0;
                return;
            }
        }
    }
}

fn run(jobs: &[Job], shared: &Shared, share: Share) {
    if shared.texture.is_empty() {
        let textures = [&*shared.frame; 2];
        for job in jobs {
            draw(job, shared, &textures, share).add_to(&shared.counters);
        }
        return;
    }
    let guards: Vec<_> = shared
        .texture
        .iter()
        .map(|memory| memory.read().unwrap())
        .collect();
    let textures: Vec<&[u8]> = guards.iter().map(|memory| memory.as_slice()).collect();
    for job in jobs {
        draw(job, shared, &textures, share).add_to(&shared.counters);
    }
}
