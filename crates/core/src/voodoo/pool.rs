//! Threads that draw

use super::render::{draw, Job, Share, Shared};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Condvar, Mutex};

/// Jobs that are handed over together
const BATCH: usize = 48;
/// Most threads that help
const MOST_THREADS: usize = 6;

/// Batches that are not finished, counted once per thread
#[derive(Default)]
struct Pending {
    count: Mutex<usize>,
    done: Condvar,
}

pub(super) struct Pool {
    pub shared: Arc<Shared>,
    jobs: Vec<Job>,
    /// Threads to use, 0 to draw in the caller
    threads: usize,
    /// Started with the first batch
    workers: Vec<Sender<Arc<Vec<Job>>>>,
    pending: Arc<Pending>,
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
            pending: Arc::default(),
        }
    }

    /// Use this many threads instead of the number that fits the computer
    #[cfg(test)]
    pub fn set_threads(&mut self, threads: usize) {
        self.sync();
        self.workers.clear();
        self.threads = threads;
    }

    pub fn push(&mut self, job: Job) {
        self.jobs.push(job);
        if self.jobs.len() >= BATCH {
            self.submit();
        }
    }

    /// Hand over what is collected
    pub fn submit(&mut self) {
        if self.jobs.is_empty() {
            return;
        }
        let jobs = std::mem::take(&mut self.jobs);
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
        *self.pending.count.lock().unwrap() += self.workers.len();
        let jobs = Arc::new(jobs);
        for worker in &self.workers {
            worker.send(jobs.clone()).expect("the thread runs");
        }
    }

    /// Wait until everything is drawn
    pub fn sync(&mut self) {
        self.submit();
        if self.workers.is_empty() {
            return;
        }
        let mut count = self.pending.count.lock().unwrap();
        while *count > 0 {
            count = self.pending.done.wait(count).unwrap();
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
        for (index, receiver) in receivers.into_iter().enumerate() {
            let shared = self.shared.clone();
            let pending = self.pending.clone();
            let started = std::thread::Builder::new()
                .name(format!("voodoo {index}"))
                .spawn(move || {
                    while let Ok(jobs) = receiver.recv() {
                        run(&jobs, &shared, Share { index, threads });
                        let mut count = pending.count.lock().unwrap();
                        *count -= 1;
                        if *count == 0 {
                            pending.done.notify_all();
                        }
                    }
                });
            if started.is_err() {
                // Without threads the caller draws. Those already started
                // end when their channels close.
                self.workers.clear();
                self.threads = 0;
                return;
            }
        }
    }
}

fn run(jobs: &[Job], shared: &Shared, share: Share) {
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
