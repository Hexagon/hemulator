//! Drawing with the graphics card of the computer
//!
//! A compute program goes through the same steps for each pixel as [`super::raster`] and what
//! it uses, for all squares of the picture at the same time. The memory of the emulated card
//! has a copy on the graphics card, which gets the parts that have changed before it draws.

use super::output::Output;
use super::raster::{Batch, Fill, Scene, Work, NUMBERS};
use super::Registers;
use crate::logging::{log, LogCategory, LogLevel};
use emu_gpu::{span, wgpu, Changed, Choice, Gpu, Reading, Tiles};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

/// Words of a pass in `gpu.wgsl`, with what its alignment adds
const PASS: usize = 12;
/// The distance that cards want between two
const PASS_DISTANCE: usize = 256;
/// Squares in one go. The operating system restarts a card that does not answer for two
/// seconds.
const MOST_SQUARES: usize = 1024;
/// The instance memory is at the end of the memory. The processor uses it all the time, and
/// draws when something else is there.
const INSTANCES: usize = 1 << 20;
/// Flag of a state that is a fill
const FILLS: u32 = 8192;
/// Words of a state before its stages
const STAGES: usize = 72;

/// The program in the form that a graphics card runs
struct Built {
    pipeline: wgpu::ComputePipeline,
    groups: wgpu::BindGroupLayout,
}

/// The program for a graphics card, which builds it once. That can take seconds.
struct Program {
    gpu: Weak<Gpu>,
    built: OnceLock<Arc<Built>>,
    is_started: AtomicBool,
}

impl Program {
    fn of(gpu: &Arc<Gpu>) -> Arc<Self> {
        static ALL: Mutex<Vec<Arc<Program>>> = Mutex::new(Vec::new());
        let mut all = ALL.lock().unwrap();
        all.retain(|program| program.gpu.strong_count() > 0);
        let is_same = |program: &&Arc<Self>| std::ptr::eq(program.gpu.as_ptr(), Arc::as_ptr(gpu));
        if let Some(program) = all.iter().find(is_same) {
            return program.clone();
        }
        let program = Arc::new(Self {
            gpu: Arc::downgrade(gpu),
            built: OnceLock::new(),
            is_started: AtomicBool::new(false),
        });
        all.push(program.clone());
        program
    }

    /// Whether the card can draw now. The first call starts to build the program beside the
    /// emulation.
    fn is_ready(self: &Arc<Self>, gpu: &Arc<Gpu>) -> bool {
        if self.built.get().is_none() && !self.is_started.swap(true, Ordering::Relaxed) {
            let (program, gpu) = (self.clone(), gpu.clone());
            std::thread::spawn(move || program.get_or_build(&gpu));
        }
        self.built.get().is_some()
    }

    fn get_or_build(&self, gpu: &Gpu) -> Arc<Built> {
        self.built.get_or_init(|| Arc::new(Built::new(gpu))).clone()
    }
}

impl Built {
    fn new(gpu: &Gpu) -> Self {
        let device = gpu.device();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("kelvin"),
            source: wgpu::ShaderSource::Wgsl(include_str!("gpu.wgsl").into()),
        });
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
        let storage = |read_only| wgpu::BufferBindingType::Storage { read_only };
        let groups = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kelvin"),
            entries: &[
                entry(0, storage(false), false),
                entry(1, storage(true), false),
                entry(2, wgpu::BufferBindingType::Uniform, true),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kelvin"),
            bind_group_layouts: &[Some(&groups)],
            ..Default::default()
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("kelvin"),
            layout: Some(&layout),
            module: &module,
            entry_point: Some("draw_tile"),
            compilation_options: Default::default(),
            cache: None,
        });
        Self { pipeline, groups }
    }
}

/// The halves of a number
fn halves(v: i64) -> [u32; 2] {
    [v as u32, (v >> 32) as u32]
}

fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// The registers that are not in a scene in another form. `depths` are the limits.
pub(super) fn encode_state(
    r: &Registers,
    output: &Output,
    depths: [i64; 2],
    is_early: bool,
) -> Vec<u32> {
    let mut words = output.encode(is_early, [r.on(0x147C), r.on(0x2A4)]);
    words.extend(depths.map(halves).as_flattened());
    let stages = (r.get(0x1E60) & 0xF).clamp(1, 8) as usize;
    // The units come when it is drawn.
    words.extend([output.deepest(), stages as u32, 0]);
    words.extend([0x288, 0x28C, 0x1E20, 0x1E24].map(|method| r.get(method)));
    let [fog_r, fog_g, fog_b, fog_a] = r.get(0x2A8).to_le_bytes();
    words.push(u32::from_be_bytes([fog_a, fog_r, fog_g, fog_b]));
    words.extend([0x29C, 0x9C0, 0x9C4].map(|method| r.get(method)));
    words.extend([0; 4]);
    words.extend((0..32).map(|i| r.get(0x1480 + i * 4)));
    debug_assert_eq!(words.len(), STAGES);
    for i in (0..stages).map(|i| i * 4) {
        let methods = [0xAC0, 0x260, 0x1E40, 0xAA0, 0xA60, 0xA80];
        words.extend(methods.map(|method| r.get(method + i)));
        // Alpha has no dot products.
        let at = words.len() - 3;
        words[at] &= !(3 << 12);
    }
    words
}

/// A part of the memory that is newer on the graphics card
struct Ahead {
    range: Range<usize>,
    /// On its way
    reading: Mutex<Option<Reading>>,
    /// The bytes, as soon as something has read them. None if the card is lost
    bytes: OnceLock<Option<Vec<u8>>>,
}

/// The graphics card of the computer, if it can be used. A save state is without it, and a
/// copy has only what has been drawn.
///
/// What it draws stays there until something reads or changes it, since waiting for it takes
/// longer than most scenes. So nothing may look at the memory of the emulated card without
/// asking here, except for the instance memory: see [`INSTANCES`].
#[derive(Default)]
pub(in crate::vga::nv20) struct Card {
    painter: Option<Painter>,
    /// Do not overlap. They begin and end as the parts of [`Changed`], so that no part is
    /// newer on both sides.
    ahead: Vec<Ahead>,
    /// The processor draws now, and what it changes is noted for the painter.
    rests: bool,
    /// Chooses who draws, if nobody has
    choice: Option<Choice>,
    /// Nanoseconds that were spent with waiting, for the choice
    waited: AtomicU64,
}

impl Clone for Card {
    fn clone(&self) -> Self {
        let ahead = self.ahead.iter().map(|ahead| Ahead {
            range: ahead.range.clone(),
            reading: Mutex::new(None),
            bytes: OnceLock::from(self.bytes(ahead).map(<[u8]>::to_vec)),
        });
        Self {
            ahead: ahead.collect(),
            ..Self::default()
        }
    }
}

impl std::fmt::Debug for Card {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Card").field(&self.gpu()).finish()
    }
}

fn overlap(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

impl Card {
    /// Draw with a graphics card, or with the processor
    pub(in crate::vga::nv20) fn set(&mut self, gpu: Option<Arc<Gpu>>, memory: &mut [u8]) {
        self.replace(gpu, memory);
        (self.choice, self.rests) = (None, false);
    }

    /// Draw the next picture with the faster one of the processor and this graphics card. To
    /// be called for each picture. The processor draws until the card is ready.
    pub(in crate::vga::nv20) fn offer(&mut self, gpu: Option<Arc<Gpu>>, memory: &mut [u8]) {
        if gpu
            .as_ref()
            .is_some_and(|gpu| !Program::of(gpu).is_ready(gpu))
        {
            return;
        }
        self.replace(gpu, memory);
        if self.painter.is_none() {
            self.choice = None;
            return;
        }
        let choice = self.choice.get_or_insert_default();
        choice.add_time(Duration::from_nanos(*self.waited.get_mut()));
        *self.waited.get_mut() = 0;
        self.rests = !choice.next_picture();
    }

    fn replace(&mut self, gpu: Option<Arc<Gpu>>, memory: &mut [u8]) {
        if gpu.as_ref().map(Arc::as_ptr) != self.gpu().as_ref().map(Arc::as_ptr) {
            self.bring_back(&(0..memory.len()), memory);
            if let Some(reason) = self.gpu().as_ref().and_then(|gpu| gpu.lost()) {
                log(LogCategory::PPU, LogLevel::Error, || {
                    format!("The graphics card stopped, drawing with the processor: {reason}")
                });
            }
            self.painter = gpu.map(|gpu| Painter::new(gpu, memory.len()));
        }
    }

    pub(in crate::vga::nv20) fn gpu(&self) -> Option<Arc<Gpu>> {
        self.painter.as_ref().map(|painter| painter.gpu.clone())
    }

    /// Whether the scenes need their form for the card
    pub(super) fn draws(&self) -> bool {
        self.painter.is_some() && !self.rests
    }

    /// Whether the memory is not up to date everywhere
    pub(in crate::vga) fn is_ahead(&self) -> bool {
        !self.ahead.is_empty()
    }

    /// What the card has drawn there. Waits for it
    fn bytes<'a>(&self, ahead: &'a Ahead) -> Option<&'a [u8]> {
        let bytes = ahead.bytes.get_or_init(|| {
            let start = Instant::now();
            let gpu = &self.painter.as_ref()?.gpu;
            let reading = ahead.reading.lock().unwrap().take();
            let bytes = gpu.finish_read(match reading {
                Some(reading) => reading,
                None => self.start_read(&ahead.range)?,
            });
            let time = start.elapsed().as_nanos() as u64;
            self.waited.fetch_add(time, Ordering::Relaxed);
            bytes
        });
        bytes.as_deref()
    }

    fn start_read(&self, range: &Range<usize>) -> Option<Reading> {
        let painter = self.painter.as_ref()?;
        let range = range.start as u64..range.end as u64;
        painter.gpu.start_read(&[(&painter.memory, range)])
    }

    /// The picture that begins at this address will be shown, so let its bytes come.
    pub(in crate::vga::nv20) fn will_show(&self, address: usize) {
        for ahead in &self.ahead {
            if ahead.range.contains(&address) && ahead.bytes.get().is_none() {
                let mut reading = ahead.reading.lock().unwrap();
                if reading.is_none() {
                    *reading = self.start_read(&ahead.range);
                }
            }
        }
    }

    /// Put what the card has drawn in bytes from the memory that begin at `start`
    pub(in crate::vga) fn overlay(&self, start: usize, bytes: &mut [u8]) {
        let range = start..start + bytes.len();
        for ahead in self.ahead.iter().filter(|a| overlap(&a.range, &range)) {
            if let Some(drawn) = self.bytes(ahead) {
                let from = ahead.range.start.max(start);
                let to = ahead.range.end.min(range.end);
                let drawn = &drawn[from - ahead.range.start..to - ahead.range.start];
                bytes[from - start..to - start].copy_from_slice(drawn);
            }
        }
    }

    /// Bring the memory up to date where something looks at it
    pub(in crate::vga) fn bring_back(&mut self, range: &Range<usize>, memory: &mut [u8]) {
        self.bring_back_if(|ahead| overlap(ahead, range), memory);
    }

    fn bring_back_if(&mut self, is_wanted: impl Fn(&Range<usize>) -> bool, memory: &mut [u8]) {
        let mut i = 0;
        while i < self.ahead.len() {
            if !is_wanted(&self.ahead[i].range) {
                i += 1;
                continue;
            }
            let ahead = self.ahead.swap_remove(i);
            if let Some(bytes) = self.bytes(&ahead) {
                memory[ahead.range.clone()].copy_from_slice(bytes);
            }
        }
    }

    /// Something else writes to the memory. To be called before
    #[inline]
    pub(in crate::vga) fn will_change(&mut self, range: Range<usize>, memory: &mut [u8]) {
        if self.is_ahead() {
            self.bring_back(&range, memory);
        }
        if let Some(painter) = &self.painter {
            painter.changed.mark_all(range);
        }
    }

    /// The processor draws a batch.
    pub(in crate::vga::nv20) fn prepare_for(&mut self, batch: &Batch, memory: &mut [u8]) {
        self.bring_back_if(|ahead| batch.uses(ahead), memory);
        for range in batch.used.iter().filter(|range| !range.is_empty()) {
            self.will_change(range.clone(), memory);
        }
    }

    /// Draw a batch, with the card or the processor
    pub(in crate::vga::nv20) fn draw(&mut self, batch: Batch, memory: &mut [u8]) {
        let waited = *self.waited.get_mut();
        let start = Instant::now();
        let pixels = batch.pixels;
        let is_drawn = !self.rests
            && (self.painter.as_mut()).is_some_and(|painter| painter.draw(&batch, memory));
        if is_drawn {
            for range in batch.used.iter().filter(|range| !range.is_empty()) {
                self.set_ahead(range, memory.len());
            }
        } else {
            self.prepare_for(&batch, memory);
            batch.draw(memory);
        }
        if let Some(choice) = &mut self.choice {
            choice.add_pixels(pixels as u64);
            choice.add_time(start.elapsed());
            // It is in the time.
            *self.waited.get_mut() = waited;
        }
    }

    /// The card has drawn in a range. It has the whole memory as it is at this time.
    fn set_ahead(&mut self, range: &Range<usize>, memory: usize) {
        let start = range.start / Changed::PART * Changed::PART;
        let end = range.end.next_multiple_of(Changed::PART).min(memory);
        let mut all = start..end;
        self.ahead.retain(|ahead| {
            let is_apart = !overlap(&ahead.range, &all);
            if !is_apart {
                all = ahead.range.start.min(all.start)..ahead.range.end.max(all.end);
            }
            is_apart
        });
        self.ahead.push(Ahead {
            range: all,
            reading: Mutex::new(None),
            bytes: OnceLock::new(),
        });
    }
}

struct Painter {
    gpu: Arc<Gpu>,
    program: Arc<Built>,
    /// As the memory of the emulated card
    memory: wgpu::Buffer,
    /// These two grow with the work.
    data: wgpu::Buffer,
    settings: wgpu::Buffer,
    /// What the card has not seen of the memory
    changed: Changed,
}

impl Painter {
    fn new(gpu: Arc<Gpu>, memory: usize) -> Self {
        use wgpu::BufferUsages as Usage;
        let both = Usage::STORAGE | Usage::COPY_SRC;
        Self {
            program: Program::of(&gpu).get_or_build(&gpu),
            memory: gpu.buffer("memory", memory as u64, both),
            data: gpu.buffer("work", 1 << 20, Usage::STORAGE),
            settings: gpu.buffer("passes", 64 * PASS_DISTANCE as u64, Usage::UNIFORM),
            changed: Changed::new(memory),
            gpu,
        }
    }

    /// Draw a batch. False if the processor has to do it
    fn draw(&mut self, batch: &Batch, card: &[u8]) -> bool {
        if self.gpu.lost().is_some() || batch.uses(&(card.len() - INSTANCES..card.len())) {
            return false;
        }
        let Some(planes) = planes(batch) else {
            return false;
        };
        self.send_changes(card);
        let (mut words, mut tiles) = (Vec::new(), Tiles::default());
        for work in &batch.scenes {
            match work {
                Work::Scene(scene) => encode(scene, &mut words, &mut tiles),
                Work::Fill(fill) => encode_fill(fill, &mut words, &mut tiles),
            }
        }
        let lists = tiles.finish(&mut words);
        if lists.squares != 0 {
            self.dispatch(&words, &planes, lists);
        }
        self.gpu.lost().is_none()
    }

    fn send_changes(&mut self, card: &[u8]) {
        for range in self.changed.take(card.len()) {
            let start = range.start as u64;
            self.gpu
                .queue()
                .write_buffer(&self.memory, start, &card[range]);
        }
    }

    fn dispatch(&mut self, words: &[u32], planes: &[u32; 8], lists: emu_gpu::Lists) {
        use wgpu::BufferUsages as Usage;
        let (device, queue) = (self.gpu.device(), self.gpu.queue());
        let larger = |buffer: &mut wgpu::Buffer, size: usize, name, usage| {
            if buffer.size() < size as u64 {
                let size = size.next_power_of_two() as u64;
                *buffer = self.gpu.buffer(name, size, usage);
            }
        };
        let passes = lists.squares.div_ceil(MOST_SQUARES);
        larger(&mut self.data, words.len() * 4, "work", Usage::STORAGE);
        let size = passes * PASS_DISTANCE;
        larger(&mut self.settings, size, "passes", Usage::UNIFORM);
        queue.write_buffer(&self.data, 0, &bytes(words));
        let mut settings = vec![0; size];
        let slots = settings.as_chunks_mut::<PASS_DISTANCE>().0;
        for (pass, slot) in slots.iter_mut().enumerate() {
            let start = lists.start + pass * MOST_SQUARES * 3;
            let work = [start as u32, lists.lists as u32, 0, 0];
            slot[..PASS * 4].copy_from_slice(&bytes(&[&planes[..], &work].concat()));
        }
        queue.write_buffer(&self.settings, 0, &settings);
        let entry = |binding, buffer| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::Buffer(buffer),
        };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("kelvin"),
            layout: &self.program.groups,
            entries: &[
                entry(0, self.memory.as_entire_buffer_binding()),
                entry(1, self.data.as_entire_buffer_binding()),
                entry(
                    2,
                    wgpu::BufferBinding {
                        buffer: &self.settings,
                        offset: 0,
                        size: std::num::NonZeroU64::new(PASS as u64 * 4),
                    },
                ),
            ],
        });
        for pass in 0..passes {
            let mut commands = device.create_command_encoder(&Default::default());
            let mut compute = commands.begin_compute_pass(&Default::default());
            compute.set_pipeline(&self.program.pipeline);
            compute.set_bind_group(0, &group, &[(pass * PASS_DISTANCE) as u32]);
            let squares = (lists.squares - pass * MOST_SQUARES).min(MOST_SQUARES);
            compute.dispatch_workgroups(squares as u32, 1, 1);
            drop(compute);
            queue.submit([commands.finish()]);
        }
    }
}

/// The buffers, as a pass has them. None if the program cannot draw in them
fn planes(batch: &Batch) -> Option<[u32; 8]> {
    let layouts = batch.layouts?;
    let mut planes = [0; 8];
    for (i, used) in batch.used.iter().enumerate() {
        if used.is_empty() {
            continue;
        }
        let layout = &layouts[i];
        // Two pixels with 16 bits are in one word, and no more.
        let has_words = used.start % 4 == 0 && layout.pitch % 4 == 0;
        if layout.size == 1 || !has_words && layout.size == 2 || used.start % layout.size != 0 {
            return None;
        }
        let (start, sides) = match layout.swizzle {
            Some((w, h)) => (used.start, 1 << 31 | h << 8 | w),
            None => {
                let before = batch.rows.start as usize * layout.pitch;
                (used.start.wrapping_sub(before), 0)
            }
        };
        let plane = [start as u32, layout.pitch as u32, layout.size as u32, sides];
        planes[i * 4..][..4].copy_from_slice(&plane);
    }
    (batch.scenes.iter())
        .all(|work| match work {
            Work::Scene(scene) => scene.shader.is_aligned(),
            Work::Fill(_) => true,
        })
        .then_some(planes)
}

/// A fill is a shape without numbers, with a state of its own.
fn encode_fill(fill: &Fill, words: &mut Vec<u32>, tiles: &mut Tiles) {
    let state = words.len();
    words.push(FILLS);
    words.extend(fill.masks);
    words.extend(fill.values);
    for clip in &fill.clips {
        for columns in &clip.columns {
            let rows = vec![columns.clone(); clip.rows.len()];
            let spans = words.len();
            words.extend(rows.iter().cloned().map(span));
            let at = words.len();
            let first = clip.rows.start as usize;
            words.extend([state, 0, 0, spans, first, rows.len()].map(|v| v as u32));
            tiles.touch(at as u32, first, &rows);
        }
    }
}

fn encode(scene: &Scene<'static>, words: &mut Vec<u32>, tiles: &mut Tiles) {
    let units = scene.shader.encode_units(words);
    let state = words.len();
    words.extend(&scene.state);
    words[state + 27] = units.len() as u32;
    words[state + 36..][..units.len()].copy_from_slice(&units);
    let mut columns = Vec::new();
    for shape in &scene.shapes {
        for clip in &scene.clips {
            let start = shape.rows.start.max(clip.rows.start).max(scene.rows.start);
            let end = shape.rows.end.min(clip.rows.end).min(scene.rows.end);
            for part in &clip.columns {
                columns.clear();
                columns.extend((start..end).map(|y| {
                    let span = shape.span(y);
                    span.start.max(part.start)..span.end.min(part.end)
                }));
                // Many have empty rows at the ends.
                let first = columns.iter().take_while(|row| row.is_empty()).count();
                let last = columns.iter().rposition(|row| !row.is_empty());
                let Some(rows) = last.map(|last| &columns[first..=last]) else {
                    continue;
                };
                let spans = words.len();
                words.extend(rows.iter().cloned().map(span));
                let at = words.len();
                words.extend([state as u32, shape.first[0] as u32, shape.first[1] as u32]);
                let first = start as usize + first;
                words.extend([spans, first, rows.len()].map(|v| v as u32));
                words.extend(shape.depth.map(halves).as_flattened());
                for numbers in [&shape.start, &shape.dx, &shape.dy] {
                    words.extend(numbers.map(f32::to_bits));
                }
                debug_assert_eq!(words.len(), at + 12 + NUMBERS * 3);
                tiles.touch(at as u32, first, rows);
            }
        }
    }
}
