//! What the recompilers have in common (`cpu_vr4300/jit.rs` here, the RSP's in
//! the N64 crate): Cranelift's setup, memory for native code and the thread
//! that compiles.

use cranelift_codegen::ir::{Signature, Value};
use cranelift_codegen::isa::{CallConv, OwnedTargetIsa, TargetFrontendConfig};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::Context;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_jit::{ArenaMemoryProvider, JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Module, ModuleError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

/// Functions compiled before any of them can be used.
const BATCH: usize = 32;

/// A batch can waste this much memory: its last page is made executable, and
/// the next batch starts with a new one.
const PAGE: usize = 4096;

/// Cranelift for this host.
fn isa() -> Option<OwnedTargetIsa> {
    let mut flags = settings::builder();
    let checks = if cfg!(debug_assertions) {
        "true"
    } else {
        "false"
    };
    for (name, value) in [
        // The optimizer finds little left to do and doubles compile time.
        ("opt_level", "none"),
        ("enable_verifier", checks),
        ("use_colocated_libcalls", "false"),
        ("is_pic", "false"),
        ("unwind_info", "false"),
        ("enable_probestack", "false"),
        // Tail calls need them.
        ("preserve_frame_pointers", "true"),
    ] {
        flags.set(name, value).ok()?;
    }
    cranelift_native::builder()
        .ok()?
        .finish(settings::Flags::new(flags))
        .ok()
}

/// Memory for native code.
///
/// Dropping it frees the code: whoever has a pointer to it must be gone or
/// must not use it any more.
pub struct CodeSpace {
    module: Option<JITModule>,
    builder: FunctionBuilderContext,
    context: Context,
    /// Code did not fit.
    full: bool,
}

impl CodeSpace {
    /// `None` if Cranelift does not know the host. `size` bytes are reserved
    /// in one piece, as code that is close together runs better.
    pub fn new(size: usize) -> Option<Self> {
        let mut builder = JITBuilder::with_isa(isa()?, default_libcall_names());
        let memory = ArenaMemoryProvider::new_with_size(size).ok()?;
        builder.memory_provider(Box::new(memory));
        let module = JITModule::new(builder);
        Some(Self {
            builder: FunctionBuilderContext::new(),
            context: module.make_context(),
            module: Some(module),
            full: false,
        })
    }

    /// Calling convention of the host.
    pub fn convention(&self) -> Option<CallConv> {
        Some(self.module.as_ref()?.isa().default_call_conv())
    }

    /// Compile the function that `write` writes and finalizes. Returns it with
    /// the size of its code.
    pub fn define(
        &mut self,
        signature: Signature,
        write: impl FnOnce(FunctionBuilder, TargetFrontendConfig),
    ) -> Option<(FuncId, usize)> {
        let module = self.module.as_mut()?;
        let id = module.declare_anonymous_function(&signature).ok()?;
        self.context.func.signature = signature;
        let fb = FunctionBuilder::new(&mut self.context.func, &mut self.builder);
        write(fb, module.target_config());
        let result = module.define_function(id, &mut self.context);
        if matches!(result, Err(ModuleError::Allocation { .. })) {
            self.full = true;
        } else if cfg!(debug_assertions) {
            result.as_ref().expect("invalid code");
        }
        let bytes = self
            .context
            .compiled_code()
            .map_or(0, |c| c.code_buffer().len());
        module.clear_context(&mut self.context);
        result.ok().map(|()| (id, bytes + 16))
    }

    /// [`Self::define`] for a few instructions without labels: `write` gets
    /// the parameters and has to return.
    pub fn define_stub(
        &mut self,
        signature: Signature,
        write: impl FnOnce(&mut FunctionBuilder, &[Value]),
    ) -> Option<FuncId> {
        let stub = self.define(signature, |mut fb, config| {
            let entry = fb.create_block();
            fb.append_block_params_for_function_params(entry);
            fb.switch_to_block(entry);
            let params = fb.block_params(entry).to_vec();
            write(&mut fb, &params);
            fb.seal_all_blocks();
            fb.finalize(config);
        });
        stub.map(|(id, _)| id)
    }

    /// Make the functions defined so far executable.
    pub fn finish(&mut self) -> bool {
        self.module
            .as_mut()
            .is_some_and(|m| m.finalize_definitions().is_ok())
    }

    /// Where a function is, after [`Self::finish`].
    pub fn address(&self, function: FuncId) -> Option<usize> {
        Some(self.module.as_ref()?.get_finalized_function(function) as usize)
    }
}

impl Drop for CodeSpace {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // The emulation thread knows nothing of it and runs the code.
            return;
        }
        if let Some(module) = self.module.take() {
            // SAFETY: nobody uses the code any more (see the type).
            unsafe { module.free_memory() };
        }
    }
}

enum Request<T> {
    Compile {
        generation: u32,
        what: T,
    },
    /// Free all code: nothing points to it any more.
    Reset {
        generation: u32,
    },
}

struct Done<R> {
    generation: u32,
    result: R,
    code: Option<usize>,
    bytes: usize,
}

/// A thread that turns requests `T` into code and a result `R`, seen from the
/// emulation thread. Its code lives until [`Self::reset`] or until this is
/// dropped, and must not be used afterwards.
pub struct Compiler<T, R> {
    requests: Sender<Request<T>>,
    results: Receiver<Done<R>>,
    /// There may be results.
    ready: Arc<AtomicBool>,
    /// Results for an older generation are stale.
    generation: u32,
    /// Requests not answered yet.
    pending: usize,
    /// Size of all code of this generation, and what there is room for.
    bytes: usize,
    room: usize,
}

impl<T: Send + 'static, R: Send + 'static> Compiler<T, R> {
    /// Start a thread that calls `compile` for every request and has `size`
    /// bytes for the code.
    pub fn start(
        name: &str,
        size: usize,
        compile: impl FnMut(&mut CodeSpace, T) -> (R, Option<(FuncId, usize)>) + Send + 'static,
    ) -> Option<Self> {
        // Check the host before starting a thread for it.
        isa()?;
        let (requests, requests_rx) = channel();
        let (results_tx, results) = channel();
        let ready = Arc::new(AtomicBool::new(false));
        let thread_ready = Arc::clone(&ready);
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || run(size, compile, &requests_rx, &results_tx, &thread_ready))
            .ok()?;
        Some(Self {
            requests,
            results,
            ready,
            generation: 0,
            pending: 0,
            bytes: 0,
            room: size / 8 * 7,
        })
    }

    pub fn request(&mut self, what: T) {
        let generation = self.generation;
        let request = Request::Compile { generation, what };
        if self.requests.send(request).is_ok() {
            self.pending += 1;
        }
    }

    /// There may be a result, or, with `wait`, there will be one.
    #[inline(always)]
    pub fn has_result(&self, wait: bool) -> bool {
        self.pending != 0 && (wait || self.ready.load(Ordering::Relaxed))
    }

    /// The next result and its code; `wait`: of all requests so far.
    pub fn result(&mut self, wait: bool) -> Option<(R, Option<usize>)> {
        self.ready.store(false, Ordering::Relaxed);
        while self.pending != 0 {
            let done = if wait {
                self.results.recv().ok()
            } else {
                self.results.try_recv().ok()
            }?;
            if done.generation == self.generation {
                self.pending -= 1;
                self.bytes += done.bytes;
                return Some((done.result, done.code));
            }
        }
        None
    }

    /// It is time for a [`Self::reset`].
    pub fn is_full(&self) -> bool {
        self.bytes >= self.room
    }

    /// Free all code. The caller must hold no pointer to it.
    pub fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = 0;
        self.bytes = 0;
        let generation = self.generation;
        let _ = self.requests.send(Request::Reset { generation });
    }
}

/// The thread: compiles in batches (finished code ends on a page boundary, as
/// it is made executable then) until the emulation thread hangs up.
fn run<T, R>(
    size: usize,
    mut compile: impl FnMut(&mut CodeSpace, T) -> (R, Option<(FuncId, usize)>),
    requests: &Receiver<Request<T>>,
    results: &Sender<Done<R>>,
    ready: &AtomicBool,
) {
    let mut generation = 0;
    let mut space = CodeSpace::new(size);
    let mut batch: Vec<(Done<R>, Option<FuncId>)> = Vec::new();
    while let Ok(first) = requests.recv() {
        let mut next = Some(first);
        while let Some(request) = next.take() {
            match request {
                Request::Reset { generation: g } => {
                    batch.clear();
                    generation = g;
                    // Frees the code.
                    drop(space.take());
                    space = CodeSpace::new(size);
                }
                Request::Compile {
                    generation: g,
                    what,
                } if g == generation => {
                    let Some(space) = space.as_mut() else {
                        return;
                    };
                    let (result, function) = compile(space, what);
                    let bytes = function.map_or(0, |(_, bytes)| bytes);
                    let done = Done {
                        generation,
                        result,
                        code: None,
                        bytes: if space.full { size } else { bytes },
                    };
                    batch.push((done, function.map(|(f, _)| f)));
                }
                Request::Compile { .. } => {}
            }
            if batch.len() < BATCH {
                next = requests.try_recv().ok();
            }
        }
        let finished = space.as_mut().is_some_and(CodeSpace::finish);
        if let Some((last, _)) = batch.last_mut() {
            last.bytes += PAGE;
        }
        for (mut done, function) in batch.drain(..) {
            done.code = function
                .filter(|_| finished)
                .and_then(|f| space.as_ref()?.address(f));
            if results.send(done).is_err() {
                return;
            }
        }
        ready.store(true, Ordering::Relaxed);
    }
}
