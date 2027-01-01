//! Drawing with the graphics card of the computer
//!
//! A compute program goes through the same steps for each pixel as `render.rs`, in the
//! same order, and gives the same picture. The picture is divided into squares. Each has a
//! list of the triangles that touch it, which the card works through for all squares at
//! the same time.
//!
//! The memory in [`Shared`] stays the one that everything else uses. Before the card draws,
//! it gets the parts that have changed. What it has drawn is read back when something needs
//! it.

use super::render::{Argb, Job, Layout, Pixel, Shape, Shared, State, Store, Surface, Triangle};
use super::texture::ENCODED_SAMPLER;
use emu_gpu::{wgpu, Gpu};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// Width and height of a square
const TILE: usize = 16;
/// Words of a state before its samplers
const STATE: usize = 50;
/// Words of a pass in `gpu.wgsl`, and the distance that cards want between two
const PASS: usize = 12;
const PASS_DISTANCE: usize = 256;
/// Words of the work that are collected at most
const MOST_WORK: usize = 4 << 20;
/// Pixels to draw in one go. The operating system restarts a card that does not answer for
/// two seconds, and a slow one draws a hundred million pixels in a second.
const MOST_PIXELS: u32 = 16 << 20;

/// Values in a part of [`Changed`]
const PART: usize = 2048;

/// Which parts of a memory have changed, in bits
pub(super) struct Changed([AtomicU64; 64]);

impl Default for Changed {
    /// Everything
    fn default() -> Self {
        Self(std::array::from_fn(|_| AtomicU64::new(u64::MAX)))
    }
}

impl Changed {
    #[inline]
    pub fn mark(&self, address: usize) {
        let part = address / PART;
        let (word, bit) = (&self.0[part / 64 % 64], 1 << (part % 64));
        if word.load(Ordering::Relaxed) & bit == 0 {
            word.fetch_or(bit, Ordering::Relaxed);
        }
    }

    pub fn mark_all(&self, range: Range<usize>) {
        for part in range.start / PART..range.end.div_ceil(PART) {
            self.mark(part * PART);
        }
    }

    /// The changed parts of a memory with `len` values, which then count as unchanged
    fn take(&self, len: usize) -> Vec<Range<usize>> {
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for (index, word) in self.0.iter().enumerate() {
            let mut bits = word.swap(0, Ordering::Relaxed);
            while bits != 0 {
                let start = (index * 64 + bits.trailing_zeros() as usize) * PART;
                bits &= bits - 1;
                let range = start.min(len)..(start + PART).min(len);
                match ranges.last_mut() {
                    Some(last) if last.end == range.start => last.end = range.end,
                    _ if range.is_empty() => {}
                    _ => ranges.push(range),
                }
            }
        }
        ranges
    }
}

/// Programs of `gpu.wgsl`
#[derive(Clone, Copy)]
enum Program {
    Tiles,
    Pixels,
    Stores,
}

/// A command for the card
struct Pass {
    program: Program,
    groups: usize,
}

/// Triangles and cleared rectangles that are drawn in one pass
#[derive(Default)]
struct Tiles {
    layout: Option<Layout>,
    /// Squares and what touches them, in order
    touched: Vec<(u32, u32)>,
}

/// The programs in the form that a graphics card runs
pub(super) struct Built {
    pipelines: [wgpu::ComputePipeline; 3],
    groups: wgpu::BindGroupLayout,
}

/// The programs for a graphics card, which builds them once. That can take seconds.
pub(super) struct Programs {
    gpu: Weak<Gpu>,
    shares_textures: bool,
    built: OnceLock<Arc<Built>>,
    is_started: AtomicBool,
}

impl Programs {
    /// `shares_textures`: they are in the frame buffer memory, as on the Voodoo3
    pub fn of(gpu: &Arc<Gpu>, shares_textures: bool) -> Arc<Self> {
        static ALL: Mutex<Vec<Arc<Programs>>> = Mutex::new(Vec::new());
        let mut all = ALL.lock().unwrap();
        all.retain(|programs| programs.gpu.strong_count() > 0);
        let known = all.iter().find(|programs| {
            programs.shares_textures == shares_textures
                && std::ptr::eq(programs.gpu.as_ptr(), Arc::as_ptr(gpu))
        });
        if let Some(programs) = known {
            return programs.clone();
        }
        let programs = Arc::new(Self {
            gpu: Arc::downgrade(gpu),
            shares_textures,
            built: OnceLock::new(),
            is_started: AtomicBool::new(false),
        });
        all.push(programs.clone());
        programs
    }

    /// Whether the card can draw now. The first call starts to build the programs beside
    /// the emulation.
    pub fn are_ready(self: &Arc<Self>, gpu: &Arc<Gpu>) -> bool {
        if self.built.get().is_none() && !self.is_started.swap(true, Ordering::Relaxed) {
            let (programs, gpu) = (self.clone(), gpu.clone());
            std::thread::spawn(move || programs.get_or_build(&gpu));
        }
        self.built.get().is_some()
    }

    fn get_or_build(&self, gpu: &Gpu) -> Arc<Built> {
        let build = || Arc::new(Built::new(gpu, self.shares_textures));
        self.built.get_or_init(build).clone()
    }
}

impl Built {
    fn new(gpu: &Gpu, shares_textures: bool) -> Self {
        let device = gpu.device();
        let source = format!(
            "const SHARED_TEXTURES: bool = {};\n{}",
            shares_textures,
            include_str!("gpu.wgsl")
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("voodoo"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let storage = |read_only| wgpu::BufferBindingType::Storage { read_only };
        let entry = |binding, ty, has_dynamic_offset| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset,
                min_binding_size: None,
            },
            count: None,
        };
        let groups = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("voodoo"),
            entries: &[
                entry(0, storage(false), false),
                entry(1, storage(true), false),
                entry(2, storage(true), false),
                entry(3, storage(false), false),
                entry(4, wgpu::BufferBindingType::Uniform, true),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("voodoo"),
            bind_group_layouts: &[Some(&groups)],
            ..Default::default()
        });
        let pipelines = ["draw_tile", "draw_pixels", "store_pixels"].map(|name| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(name),
                layout: Some(&layout),
                module: &module,
                entry_point: Some(name),
                compilation_options: Default::default(),
                cache: None,
            })
        });
        Self { pipelines, groups }
    }
}

pub(super) struct Painter {
    gpu: Arc<Gpu>,
    programs: Arc<Built>,
    frame: wgpu::Buffer,
    texture: wgpu::Buffer,
    counters: wgpu::Buffer,
    /// These two grow with the work.
    data: wgpu::Buffer,
    settings: wgpu::Buffer,
    /// For each texture memory, what the card has not seen
    pub textures: Vec<Changed>,

    // The work that is being collected
    words: Vec<u32>,
    passes: Vec<Pass>,
    /// Settings of the passes
    pass_words: Vec<u32>,
    states: HashMap<usize, u32>,
    colors: HashMap<usize, u32>,
    tiles: Tiles,
    pixels: u32,

    /// Parts of the frame buffer memory that the card has drawn and the processor has not
    /// seen, with the address of the buffer they belong to if it is known
    drawn: Vec<(Option<usize>, Range<usize>)>,
    /// A color buffer that is on its way to the processor, as it is in `drawn`
    coming: Option<(usize, Range<usize>, emu_gpu::Reading)>,
}

fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

fn packed(color: Argb) -> u32 {
    u32::from_be_bytes(color.map(|part| part as u8))
}

impl Painter {
    pub fn new(gpu: Arc<Gpu>, shared: &Shared) -> Self {
        use wgpu::BufferUsages as Usage;
        let programs = Programs::of(&gpu, shared.texture.is_empty());
        let programs = programs.get_or_build(&gpu);
        let texture_bytes: usize = (shared.texture.iter())
            .map(|memory| memory.read().unwrap().len())
            .sum();
        let both = Usage::STORAGE | Usage::COPY_SRC;
        Self {
            programs,
            frame: gpu.buffer("frame", shared.frame.len() as u64 * 4, both),
            texture: gpu.buffer("textures", texture_bytes.max(4) as u64, Usage::STORAGE),
            counters: gpu.buffer("counters", 16, both),
            data: gpu.buffer("work", 1 << 20, Usage::STORAGE),
            settings: gpu.buffer("passes", 64 * PASS_DISTANCE as u64, Usage::UNIFORM),
            textures: shared.texture.iter().map(|_| Changed::default()).collect(),
            words: Vec::new(),
            passes: Vec::new(),
            pass_words: Vec::new(),
            states: HashMap::new(),
            colors: HashMap::new(),
            tiles: Tiles::default(),
            pixels: 0,
            drawn: Vec::new(),
            coming: None,
            gpu,
        }
    }

    pub fn gpu(&self) -> &Arc<Gpu> {
        &self.gpu
    }

    /// Whether the card has drawn something that the processor has not seen near this
    /// range. A change there sends the whole parts that it is in to the card.
    pub fn has_drawn(&self, range: &Range<usize>) -> bool {
        let (start, end) = (range.start / PART * PART, range.end.next_multiple_of(PART));
        (self.drawn.iter()).any(|(_, drawn)| drawn.start < end && start < drawn.end)
    }

    /// Give the jobs to the card
    pub fn run(&mut self, jobs: &[Job], shared: &Shared) {
        self.send_changes(shared);
        for (index, job) in jobs.iter().enumerate() {
            match job {
                Job::Draw { state, shape } => match shape {
                    Shape::Triangle(triangle) => self.triangle(state, triangle, shared),
                    Shape::Clear => self.clear(state, shared),
                    Shape::Pixels(pixels) => self.pixels(state, pixels, shared),
                },
                Job::Stores(stores) => self.stores(stores),
            }
            let is_full = self.words.len() > MOST_WORK || self.pixels > MOST_PIXELS;
            if is_full || index + 1 == jobs.len() {
                self.dispatch(shared);
            }
        }
    }

    fn send_changes(&mut self, shared: &Shared) {
        let queue = self.gpu.queue();
        for range in shared.changed.take(shared.frame.len()) {
            let words = (shared.frame[range.clone()].iter())
                .flat_map(|value| u32::from(value.load(Ordering::Relaxed)).to_le_bytes());
            let words: Vec<u8> = words.collect();
            queue.write_buffer(&self.frame, range.start as u64 * 4, &words);
        }
        let mut base = 0;
        for (memory, changed) in shared.texture.iter().zip(&self.textures) {
            let memory = memory.read().unwrap();
            for range in changed.take(memory.len()) {
                queue.write_buffer(&self.texture, (base + range.start) as u64, &memory[range]);
            }
            base += memory.len();
        }
    }

    /// Place of a state in the work, which has it once
    fn state(&mut self, state: &Arc<State>, shared: &Shared) -> u32 {
        if let Some(&place) = self.states.get(&place_in_memory(state)) {
            return place;
        }
        let colors: Vec<u32> = (state.samplers.iter())
            .map(|sampler| {
                let colors = sampler.colors();
                *self
                    .colors
                    .entry(place_in_memory(colors))
                    .or_insert_with(|| {
                        let place = self.words.len() as u32;
                        self.words.extend(colors.iter().map(|color| packed(*color)));
                        place
                    })
            })
            .collect();
        let place = self.words.len();
        let (window, clip) = match state.window {
            None => (0, [0; 4]),
            Some(window) => (1 + u32::from(window.exclusive), window.clip),
        };
        let words = &mut self.words;
        words.extend([
            state.color_path,
            state.fog_mode,
            state.alpha_mode,
            state.fbz_mode,
            state.za_color,
            state.chroma_key,
            state.chroma_range,
            packed(state.fog_color),
            state.stipple,
            packed(state.color0),
            packed(state.color1),
            window,
        ]);
        words.extend(clip.map(|value| value as u32));
        words.extend([state.layout.y_origin as u32, state.samplers.len() as u32]);
        let pairs = state.fog_table.as_chunks::<2>().0;
        words.extend(
            pairs
                .iter()
                .map(|[[a, b], [c, d]]| u32::from_le_bytes([*a, *b, *c, *d])),
        );
        debug_assert_eq!(words.len() - place, STATE);
        let mut base = 0;
        for (index, (sampler, colors)) in state.samplers.iter().zip(colors).enumerate() {
            let bytes = match shared.texture.get(index) {
                Some(memory) => memory.read().unwrap().len(),
                None => shared.frame.len() * 2,
            };
            sampler.encode(words, colors, base, bytes);
            if !shared.texture.is_empty() {
                base += bytes as u32;
            }
        }
        debug_assert_eq!(
            words.len() - place,
            STATE + state.samplers.len() * ENCODED_SAMPLER
        );
        self.states.insert(place_in_memory(state), place as u32);
        place as u32
    }

    fn triangle(&mut self, state: &Arc<State>, triangle: &Triangle, shared: &Shared) {
        let mut rows = triangle.rows(state).peekable();
        let Some(&(y, _)) = rows.peek() else { return };
        let start = self.words.len() as u32;
        let mut covered = Vec::new();
        let (mut pixels, mut end) = (0, y);
        for (y, row) in rows {
            pixels += (row.end - row.start).max(0) as u32;
            covered.push(row);
            end = y;
        }
        shared
            .counters
            .pixels_in
            .fetch_add(pixels, Ordering::Relaxed);
        if pixels == 0 {
            return;
        }
        // From the top of the memory
        if state.line(end) < state.line(y) {
            covered.reverse();
        }
        let first = state.line(y).min(state.line(end));
        (self.words).extend(covered.iter().map(|row| span(row.clone())));
        let place = self.state(state, shared);
        let at = self.words.len() as u32;
        let prepared = triangle.prepared(state);
        let words = &mut self.words;
        words.extend([place, 0, first as u32, start]);
        words.extend([triangle.x[0] >> 4, triangle.y[0] >> 4].map(|v| v as u32));
        for gradient in prepared.color.iter().chain([&prepared.z]) {
            words.extend([gradient.start, gradient.dx, gradient.dy].map(|v| v as u32));
        }
        for gradient in [&prepared.w]
            .into_iter()
            .chain(prepared.texture.iter().flatten())
        {
            for value in [gradient.start, gradient.dx, gradient.dy] {
                words.extend([value as u32, (value >> 32) as u32]);
            }
        }
        words.extend(prepared.lod.map(|lod| lod as u32));
        words.push(covered.len() as u32);
        self.touch(state, at, first, &covered);
    }

    fn clear(&mut self, state: &Arc<State>, shared: &Shared) {
        let [left, right, top, bottom] = state.clip;
        let lines: Vec<i32> = (top..bottom)
            .map(|y| state.line(y))
            .filter(|&l| l >= 0)
            .collect();
        let (Some(&first), Some(&last)) = (lines.iter().min(), lines.iter().max()) else {
            return;
        };
        let pixels = (right - left).max(0) as u32 * lines.len() as u32;
        shared
            .counters
            .pixels_out
            .fetch_add(pixels, Ordering::Relaxed);
        let rows = vec![left.max(0)..right; (last - first + 1) as usize];
        let start = self.words.len() as u32;
        self.words.extend(rows.iter().map(|row| span(row.clone())));
        let place = self.state(state, shared);
        let at = self.words.len();
        self.words.extend([place, 1, first as u32, start]);
        self.words.resize(at + 65, 0);
        self.words.push(rows.len() as u32);
        self.touch(state, at as u32, first, &rows);
    }

    /// Put something in the lists of the squares where it has pixels
    fn touch(&mut self, state: &State, at: u32, first: i32, rows: &[Range<i32>]) {
        if self.tiles.layout != Some(state.layout) {
            self.end_tiles();
            self.tiles.layout = Some(state.layout);
        }
        let size = TILE as i32;
        let mut row = 0;
        let (mut left, mut right) = (i32::MAX, 0);
        while row < rows.len() {
            let tile = (first + row as i32) / size;
            let end = (((tile + 1) * size - first) as usize).min(rows.len());
            let (mut from, mut to) = (i32::MAX, 0);
            for row in rows[row..end].iter().filter(|row| row.start < row.end) {
                (from, to) = (from.min(row.start), to.max(row.end));
            }
            if from < to {
                for column in from / size..(to + size - 1) / size {
                    (self.tiles.touched).push(((tile as u32) << 16 | column as u32, at));
                }
            }
            (left, right) = (left.min(from), right.max(to));
            row = end;
        }
        if left < right {
            let lines = first as usize..first as usize + rows.len();
            self.note(&state.layout, left as usize..right as usize, lines);
        }
    }

    /// The card draws in these columns and lines.
    fn note(&mut self, layout: &Layout, columns: Range<usize>, lines: Range<usize>) {
        for surface in [Some(layout.color), layout.aux].into_iter().flatten() {
            let Surface { base, pitch, tiled } = surface;
            let range = if tiled {
                base + lines.start / 32 * pitch * 2048..base + lines.end.div_ceil(32) * pitch * 2048
            } else {
                base + lines.start * pitch + columns.start
                    ..base + (lines.end - 1) * pitch + columns.end
            };
            self.note_range(Some(base), range);
        }
    }

    fn note_range(&mut self, base: Option<usize>, range: Range<usize>) {
        let changes = |coming: &mut (usize, Range<usize>, emu_gpu::Reading)| {
            range.start < coming.1.end && coming.1.start < range.end
        };
        self.coming.take_if(changes);
        match self.drawn.iter_mut().find(|(other, _)| *other == base) {
            Some((_, drawn)) => {
                *drawn = drawn.start.min(range.start)..drawn.end.max(range.end);
            }
            None => self.drawn.push((base, range)),
        }
    }

    /// Sort the lists by square
    fn end_tiles(&mut self) {
        let Some(layout) = self.tiles.layout.take() else {
            return;
        };
        let mut touched = std::mem::take(&mut self.tiles.touched);
        // The order within a square stays.
        touched.sort_by_key(|(tile, _)| *tile);
        let squares: Vec<&[(u32, u32)]> = touched.chunk_by(|a, b| a.0 == b.0).collect();
        let start = self.words.len();
        let lists = start + squares.len() * 3;
        let mut offset = 0;
        for square in &squares {
            self.words
                .extend([square[0].0, offset, square.len() as u32]);
            offset += square.len() as u32;
        }
        self.words.extend(touched.iter().map(|(_, at)| at));
        for (index, _) in squares.chunks(65535).enumerate() {
            let start = start + index * 65535 * 3;
            let count = (squares.len() - index * 65535).min(65535);
            self.pass(Program::Tiles, &layout, [start, count, lists], count);
        }
        touched.clear();
        self.tiles.touched = touched;
    }

    fn pass(&mut self, program: Program, layout: &Layout, work: [usize; 3], groups: usize) {
        let surface = |surface: Option<Surface>| match surface {
            Some(Surface { base, pitch, tiled }) => {
                [base as u32, pitch as u32, u32::from(tiled), 1]
            }
            None => [0; 4],
        };
        self.pass_words.extend(surface(Some(layout.color)));
        self.pass_words.extend(surface(layout.aux));
        // The mask is filled in later.
        self.pass_words.push(0);
        self.pass_words.extend(work.map(|value| value as u32));
        self.passes.push(Pass { program, groups });
    }

    /// Pixels from the CPU. Those at the same place go in different passes.
    fn pixels(&mut self, state: &Arc<State>, pixels: &[(Pixel, Argb)], shared: &Shared) {
        self.end_tiles();
        let place = self.state(state, shared);
        let mut rest = pixels;
        while !rest.is_empty() {
            let mut seen = HashSet::new();
            let count = (rest.iter())
                .take_while(|(pixel, _)| seen.insert((pixel.x, pixel.line)))
                .count();
            let (part, after) = rest.split_at(count);
            rest = after;
            let start = self.words.len();
            for (pixel, color) in part {
                (self.words).extend([place, pixel.x as u32, pixel.y as u32, pixel.line as u32]);
                let (low, high) = (pixel.w as u32, (pixel.w >> 32) as u32);
                (self.words).extend([pixel.z as u32, low, high, packed(*color)]);
                let (x, line) = (pixel.x as usize, pixel.line as usize);
                self.note(&state.layout, x..x + 1, line..line + 1);
            }
            let work = [start, count, 0];
            self.pass(Program::Pixels, &state.layout, work, count.div_ceil(64));
        }
    }

    /// Values from the CPU. Only the last one counts for each place.
    fn stores(&mut self, stores: &[Store]) {
        self.end_tiles();
        let mut seen = HashSet::new();
        let start = self.words.len();
        for store in stores.iter().rev() {
            if seen.insert(store.address) {
                self.words
                    .extend([store.address as u32, store.value.into()]);
                // Near a buffer that is there already, or on its own
                let range = store.address..store.address + 1;
                let near = (self.drawn.iter())
                    .find(|(_, drawn)| {
                        drawn.start <= range.end + PART && range.start <= drawn.end + PART
                    })
                    .and_then(|(base, _)| *base);
                self.note_range(near, range);
            }
        }
        let count = seen.len();
        let layout = Layout::default();
        self.pass(
            Program::Stores,
            &layout,
            [start, count, 0],
            count.div_ceil(64),
        );
    }

    /// Send the collected work
    fn dispatch(&mut self, shared: &Shared) {
        use wgpu::BufferUsages as Usage;
        self.end_tiles();
        self.pixels = 0;
        self.states.clear();
        self.colors.clear();
        let passes = std::mem::take(&mut self.passes);
        if passes.is_empty() {
            self.words.clear();
            return;
        }
        let device = self.gpu.device();
        let queue = self.gpu.queue();
        let larger = |buffer: &mut wgpu::Buffer, size: usize, name, usage| {
            if buffer.size() < size as u64 {
                *buffer = self
                    .gpu
                    .buffer(name, size.next_power_of_two() as u64, usage);
            }
        };
        larger(&mut self.data, self.words.len() * 4, "work", Usage::STORAGE);
        let size = passes.len() * PASS_DISTANCE;
        larger(&mut self.settings, size, "passes", Usage::UNIFORM);
        queue.write_buffer(&self.data, 0, &bytes(&self.words));
        let mut settings = vec![0u8; size];
        let slots = settings.as_chunks_mut::<PASS_DISTANCE>().0;
        for (pass, slot) in (self.pass_words.as_chunks_mut::<PASS>().0.iter_mut()).zip(slots) {
            pass[8] = shared.frame.len() as u32 - 1;
            slot[..PASS * 4].copy_from_slice(&bytes(pass));
        }
        queue.write_buffer(&self.settings, 0, &settings);

        let buffers = [&self.frame, &self.texture, &self.data, &self.counters];
        let mut entries: Vec<_> = (0..)
            .zip(buffers)
            .map(|(binding, buffer)| wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            })
            .collect();
        entries.push(wgpu::BindGroupEntry {
            binding: 4,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &self.settings,
                offset: 0,
                size: std::num::NonZeroU64::new(PASS as u64 * 4),
            }),
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("voodoo"),
            layout: &self.programs.groups,
            entries: &entries,
        });
        let mut commands = device.create_command_encoder(&Default::default());
        {
            let mut compute = commands.begin_compute_pass(&Default::default());
            for (index, pass) in passes.iter().enumerate() {
                compute.set_pipeline(&self.programs.pipelines[pass.program as usize]);
                compute.set_bind_group(0, &group, &[(index * PASS_DISTANCE) as u32]);
                compute.dispatch_workgroups(pass.groups as u32, 1, 1);
            }
        }
        queue.submit([commands.finish()]);
        self.words.clear();
        self.pass_words.clear();
    }

    /// Read what the card has drawn and counted. Whether that worked
    pub fn read_all(&mut self, shared: &Shared) -> bool {
        self.coming = None;
        let drawn = std::mem::take(&mut self.drawn);
        let ranges = drawn.into_iter().map(|(_, range)| range).collect();
        self.read(ranges, true, shared)
    }

    /// The color buffer at this address will be read soon. That takes less time then.
    pub fn prepare(&mut self, buffer: usize, shared: &Shared) {
        let mut drawn = (self.drawn.iter()).filter(|(base, _)| base.is_none_or(|b| b == buffer));
        let (Some((Some(_), range)), None) = (drawn.next(), drawn.next()) else {
            return;
        };
        if range.end <= shared.frame.len() {
            let bytes = range.start as u64 * 4..range.end as u64 * 4;
            let reading = self.gpu.start_read(&[(&self.frame, bytes)]);
            self.coming = reading.map(|reading| (buffer, range.clone(), reading));
        }
    }

    /// Read what the card has drawn in the color buffer at this address
    pub fn read_buffer(&mut self, buffer: usize, shared: &Shared) -> bool {
        let wanted = |(base, _): &mut (Option<usize>, _)| base.is_none_or(|base| base == buffer);
        let ranges: Vec<_> = (self.drawn.extract_if(.., wanted))
            .map(|(_, range)| range)
            .collect();
        if let Some((_, range, reading)) = self.coming.take_if(|coming| coming.0 == buffer) {
            if ranges == [range.clone()] {
                let bytes = self.gpu.finish_read(reading);
                return bytes.is_some_and(|bytes| {
                    store(shared, range, &mut words(&bytes));
                    true
                });
            }
        }
        ranges.is_empty() || self.read(ranges, false, shared)
    }

    fn read(&mut self, mut ranges: Vec<Range<usize>>, counters: bool, shared: &Shared) -> bool {
        let len = shared.frame.len();
        for range in &mut ranges {
            if range.end > len {
                // Around the end of the memory
                *range = 0..len;
            }
        }
        let mut parts: Vec<_> = (ranges.iter())
            .map(|range| (&self.frame, range.start as u64 * 4..range.end as u64 * 4))
            .collect();
        if counters {
            parts.push((&self.counters, 0..16));
        }
        let Some(bytes) = self.gpu.read(&parts) else {
            return false;
        };
        let mut words = words(&bytes);
        for range in ranges {
            store(shared, range, &mut words);
        }
        if counters {
            let all = &shared.counters;
            let all = [
                &all.chroma_fail,
                &all.depth_fail,
                &all.alpha_fail,
                &all.pixels_out,
            ];
            for (counter, count) in all.into_iter().zip(words) {
                counter.fetch_add(count, Ordering::Relaxed);
            }
            self.gpu.queue().write_buffer(&self.counters, 0, &[0; 16]);
        }
        true
    }
}

/// The words in what the card has sent
fn words(bytes: &[u8]) -> impl Iterator<Item = u32> + '_ {
    let (words, _) = bytes.as_chunks::<4>();
    words.iter().map(|word| u32::from_le_bytes(*word))
}

fn store(shared: &Shared, range: Range<usize>, words: &mut impl Iterator<Item = u32>) {
    for (address, word) in range.zip(words) {
        shared.draw(address, word as u16);
    }
}

/// First and last column of a line in one word
fn span(row: Range<i32>) -> u32 {
    if row.start >= row.end {
        return 0;
    }
    row.start as u32 | (row.end as u32) << 16
}

/// Tells things in the same batch apart. The jobs keep them alive until it is sent.
fn place_in_memory<T>(thing: &Arc<T>) -> usize {
    Arc::as_ptr(thing) as usize
}
