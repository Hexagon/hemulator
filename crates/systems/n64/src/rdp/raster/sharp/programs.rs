//! The programs for the card. They are made while the game goes on. The slower one for all
//! kinds of primitives draws until that for its kind is there.
//!
//! Direct3D needs several seconds for the one for all kinds, so it has a thread of its own.
//! Until it is there, primitives without a program are left out. Their pixels are then other
//! ones than in RDRAM, so the television shows those of the console.

use emu_gpu::{wgpu, Gpu};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// What primitives have in common that are shaded by the same program
pub type Kind = [u32; 8];
pub const GENERIC: Kind = [u32::MAX; 8];
const KIND: [&str; 8] = [
    "FIXED_FLAGS",
    "FIXED_DITHER",
    "FIXED_RGB0",
    "FIXED_ALPHA0",
    "FIXED_RGB1",
    "FIXED_ALPHA1",
    "FIXED_RECTANGLE",
    "FIXED_TILE",
];

/// What the passes have in common that are blended by the same program
pub type Blend = [u32; 3];
const BLEND: [&str; 3] = ["FORMAT_OF_IMAGE", "HAS_DEPTH", "HAS_TWO_BLENDS"];

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Program {
    Shade(Kind),
    Blend(Blend),
    Take,
}

type Made = Arc<Mutex<HashMap<Program, wgpu::ComputePipeline>>>;

pub struct Programs {
    made: Made,
    /// All that have been asked for, and where to ask
    asked: std::collections::HashSet<Program>,
    is_closing: Arc<AtomicBool>,
    senders: Option<[Sender<Program>; 2]>,
    threads: [Option<JoinHandle<()>>; 2],
}

fn make(
    gpu: &Gpu,
    module: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    program: Program,
) -> wgpu::ComputePipeline {
    let mut constants = Vec::new();
    let entry = match program {
        Program::Shade(GENERIC) => "shade_tile",
        Program::Shade(kind) => {
            constants.extend(KIND.into_iter().zip(kind.map(f64::from)));
            constants.push(("IS_FIXED", 1.0));
            "shade_tile"
        }
        Program::Blend(blend) => {
            constants.extend(BLEND.into_iter().zip(blend.map(f64::from)));
            "blend_tile"
        }
        Program::Take => "take_memory",
    };
    (gpu.device()).create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(entry),
        layout: Some(layout),
        module,
        entry_point: Some(entry),
        compilation_options: wgpu::PipelineCompilationOptions {
            constants: &constants,
            ..Default::default()
        },
        cache: None,
    })
}

/// The one that does the same and is always there
fn general(program: Program) -> Program {
    match program {
        Program::Shade(_) => Program::Shade(GENERIC),
        Program::Blend([format, ..]) => Program::Blend([format, 1, 1]),
        Program::Take => Program::Take,
    }
}

impl Programs {
    pub fn new(gpu: Arc<Gpu>, module: wgpu::ShaderModule, layout: wgpu::PipelineLayout) -> Self {
        let made = Made::default();
        let is_closing = Arc::new(AtomicBool::new(false));
        let start = || {
            let (sender, asked) = channel();
            let (gpu, module, layout) = (gpu.clone(), module.clone(), layout.clone());
            let (to, is_over) = (made.clone(), is_closing.clone());
            let thread = std::thread::spawn(move || {
                for program in asked {
                    if is_over.load(Ordering::Relaxed) {
                        break;
                    }
                    let pipeline = make(&gpu, &module, &layout, program);
                    to.lock().unwrap().insert(program, pipeline);
                }
            });
            (sender, Some(thread))
        };
        let [(first, one), (second, other)] = [start(), start()];
        let mut programs = Self {
            made,
            asked: Default::default(),
            is_closing,
            senders: Some([first, second]),
            threads: [one, other],
        };
        programs.ask(Program::Take);
        programs.ask(Program::Shade(GENERIC));
        for format in [2, 3, 4] {
            programs.ask(Program::Blend([format, 1, 1]));
        }
        programs
    }

    /// The programs are there that everything needs.
    pub fn is_ready(&self) -> bool {
        // They are made in the order in which they are asked for.
        (self.made.lock().unwrap()).contains_key(&Program::Blend([4, 1, 1]))
    }

    fn ask(&mut self, program: Program) {
        if self.asked.insert(program) {
            if let Some([first, second]) = &self.senders {
                let sender = match program {
                    Program::Shade(GENERIC) => second,
                    _ => first,
                };
                // The thread is there as long as this.
                let _ = sender.send(program);
            }
        }
    }

    /// Wait for the program that is made for this.
    #[cfg(test)]
    pub fn wait_for(&mut self, program: Program) {
        self.ask(program);
        while !self.made.lock().unwrap().contains_key(&program) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Ask for a program. Is it there, or the general one?
    pub fn can(&mut self, program: Program) -> bool {
        self.ask(program);
        let made = self.made.lock().unwrap();
        made.contains_key(&program) || made.contains_key(&general(program))
    }

    /// The best one for this so far
    pub fn get(&mut self, program: Program) -> Option<wgpu::ComputePipeline> {
        self.ask(program);
        let made = self.made.lock().unwrap();
        let best = made.get(&program).or_else(|| made.get(&general(program)));
        best.cloned()
    }
}

impl Drop for Programs {
    fn drop(&mut self) {
        // What is not made yet is not needed any more.
        self.is_closing.store(true, Ordering::Relaxed);
        self.senders = None;
        // One can take seconds to make, and the game does not wait for that. Tests do, since
        // programs that act as a card can crash when the process ends meanwhile.
        if cfg!(test) {
            for thread in self.threads.iter_mut().filter_map(Option::take) {
                let _ = thread.join();
            }
        }
    }
}
