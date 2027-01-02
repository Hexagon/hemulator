//! The picture once more, in two or four times the resolution, drawn by the graphics card.
//!
//! The processor draws the picture that games see. The card draws the same commands in the
//! resolution of the console and in the higher one, and only the television gets to see that.
//! Where the picture of the card in the lower resolution is another one than that in RDRAM,
//! something else has been there, such as the CPU: those pixels are shown as they are.

use super::*;
use emu_core::types::Frame;
use emu_gpu::{wgpu, Gpu};
use programs::{Blend, Kind, Program, Programs, GENERIC};
use std::time::{Duration, Instant};

mod programs;

/// Pixels of a square in each direction
const TILE: i32 = 16;

/// Words of a primitive, a state and a pass in `sharp.wgsl`
const PRIMITIVE: usize = 49;
const STATE: usize = 30;
const PASS: usize = 10;
const PASS_DISTANCE: usize = 256;
/// Words of the work that are collected at most
const MOST_WORK: usize = 4 << 20;
/// Pixels that the images can have together
const IMAGE: u32 = 24 << 20;
/// Squares with a primitive in them that a pass can have
const MOST_JOBS: usize = 1 << 15;
const IS_NATIVE: u32 = 1 << 31;
const IS_FILLED: u32 = 1 << 31;
const IS_COARSE: u32 = 1 << 30;
const HAS_HALF: u32 = 1 << 29;
/// Lines of an image. None is higher.
const MOST_LINES: u32 = 576;

const USES_TEXEL0: u32 = 1 << 18;
const USES_TEXEL1: u32 = 1 << 19;
const PIPELINED: u32 = 1 << 20;
const USES_LOD: u32 = 1 << 21;
const NEEDS_NOISE: u32 = 1 << 25;
const NEEDS_NOISE_TWICE: u32 = 1 << 26;
const TRI_RECTANGLE: u32 = 1 << 5;

/// An image in RDRAM and its copies on the card
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Image {
    address: u32,
    width: u32,
    pixel_bytes: u32,
    height: u32,
    /// Pixels in each direction for one of the console. Images that are already wide have half
    /// as many.
    scale: u32,
    /// The card does not draw images that it could not improve.
    is_drawn: bool,
    /// Where the copy in the resolution of the console starts. The other one is behind it.
    at: u32,
}

/// What the processor has of an image on the card
struct Copy {
    image: Image,
    /// There have been draws since the last one.
    is_old: bool,
    /// The highest number of lines that draws had
    lines: u32,
    /// In the resolution of the console, then in the other one, as 32-bit words
    pixels: Vec<u8>,
    /// The lines of `pixels`, or those that are on their way
    there: u32,
    reading: Option<emu_gpu::Reading>,
    /// Changes only when the reconciled native and high-resolution pixels change.
    revision: u64,
}

/// The images that a draw changes
#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    color: Image,
    depth: Image,
    /// So many lines were the same as those in RDRAM before the first draw,
    lines: u32,
    /// and those of the depth too.
    has_depth: bool,
    format: u32,
}

/// A primitive in a square of the picture
#[derive(Clone, Copy)]
struct Job {
    /// Column, line from bit 15 on, and IS_NATIVE
    square: u32,
    primitive: u32,
    /// Its place in `kinds`
    kind: u32,
    pixels: Pixels,
}

/// Where the pixels of a job come from
#[derive(Clone, Copy)]
enum Pixels {
    Shaded,
    /// From this job, in the resolution of the console
    Of(u32),
    /// Every second line from this job, which has them all in the same resolution
    LinesOf(u32),
    /// All of them have the color that the primitive fills with.
    Filled,
}

/// What a pass does
#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    /// Shade primitives in so many squares.
    Shade(u32, Kind),
    /// Blend so many squares.
    Blend(u32, Blend),
    /// Take what is in RDRAM for the pixels that have changed there.
    Take,
}

pub(crate) struct Sharp {
    gpu: Arc<Gpu>,
    scale: u32,
    programs: Programs,
    /// Use the same program for all kinds.
    pub is_generic: bool,
    start: Instant,
    /// The card has until then, unless it was late for the field before.
    pub deadline: Option<Instant>,
    patience: Patience,
    /// The last picture on the television, if the card drew it
    last: Option<Frame>,
    /// The exact source and VI settings used for that picture.
    pub(crate) last_key: Option<crate::vi::SharpKey>,
    /// So many fields have been without one.
    fields_without: u32,
    pixels: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    image: wgpu::Buffer,
    tables: wgpu::Buffer,
    data: wgpu::Buffer,
    settings: wgpu::Buffer,

    /// Time for collecting the draws, for the card and for the picture (prototype)
    pub times: [Duration; 3],
    /// For the filters of the television
    pub workspaces: Vec<crate::vi::Workspace>,
    images: Vec<Image>,
    copies: Vec<Copy>,
    /// Pixels of `image` in use
    used: u32,
    /// Those from here on have to be cleared.
    cleared: u32,

    words: Vec<u32>,
    /// Settings and squares of the passes
    passes: Vec<([u32; PASS], Work)>,
    target: Option<Target>,
    jobs: Vec<Job>,
    /// The programs for the jobs, and a place for each that the pass uses
    kinds: Vec<Kind>,
    /// The flags of all depth and blender modes in the pass
    db_flags: u32,
    /// Places in `words` of what has not changed since
    state: Option<(usize, [u32; STATE])>,
    tile_infos: Option<usize>,
    tmem: Option<usize>,
}

fn bytes(words: &[u32]) -> Vec<u8> {
    let mut bytes = vec![0; words.len() * 4];
    for (to, word) in bytes.as_chunks_mut().0.iter_mut().zip(words) {
        *to = word.to_le_bytes();
    }
    bytes
}

fn packed(c: [i32; 4]) -> u32 {
    u32::from_be_bytes(c.map(|c| c as u8))
}

fn whole(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer,
            offset: 0,
            size: match binding {
                3 => std::num::NonZeroU64::new(PASS as u64 * 4),
                _ => None,
            },
        }),
    }
}

/// How long the game waits for the card. A picture may be one field late, while the one before is
/// shown again. With more of them all the time, the game would be too slow to play anyway, so it
/// waits then. But Windows stops the whole card for about 0.4 s when it turns a monitor on or
/// off. The game and its sound go on then.
#[derive(Default)]
struct Patience {
    late_since: Option<Instant>,
    /// More than one field was late at once, the last time
    stood_still: Option<Instant>,
}

impl Patience {
    /// The longest that the card may stand still
    const STOP: Duration = Duration::from_secs(1);
    /// A card that stands still more often is too slow
    const BETWEEN: Duration = Duration::from_secs(5);
    /// Soon enough for the next field
    const LOOK: Duration = Duration::from_millis(3);

    /// How long to wait for a picture that should be there at `deadline`. Without a limit if it
    /// is nothing.
    fn longest_wait(&self, deadline: Instant, now: Instant) -> Option<Duration> {
        let left = deadline.saturating_duration_since(now);
        let Some(since) = self.late_since else {
            return Some(left);
        };
        // The last stop can be this one.
        let is_rare = (self.stood_still)
            .is_none_or(|last| last >= since || since.duration_since(last) > Self::BETWEEN);
        (is_rare && now.duration_since(since) < Self::STOP).then_some(left.min(Self::LOOK))
    }

    /// The card did not have it in time.
    fn is_late(&mut self, now: Instant) {
        match self.late_since {
            Some(_) => self.stood_still = Some(now),
            None => self.late_since = Some(now),
        }
    }
}

impl Sharp {
    pub fn new(gpu: Arc<Gpu>, scale: u32) -> Self {
        use wgpu::BufferUsages as Usage;
        let device = gpu.device();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("n64"),
            source: wgpu::ShaderSource::Wgsl(include_str!("sharp.wgsl").into()),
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
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("n64"),
            entries: &[
                entry(0, storage(false), false),
                entry(1, storage(true), false),
                entry(2, storage(true), false),
                entry(3, wgpu::BufferBindingType::Uniform, true),
                entry(4, storage(false), false),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("n64"),
            bind_group_layouts: &[Some(&layout)],
            ..Default::default()
        });
        let programs = Programs::new(gpu.clone(), module, pipeline_layout);
        let mut table: Vec<u32> = (PERSPECTIVE_TABLE.iter())
            .map(|&(base, slope)| base as u32 | (slope as u32) << 16)
            .collect();
        table.extend(DITHER_MATRICES.iter().flatten().map(|&d| d as u32));
        let lut = BLENDER_LUT.as_chunks::<4>().0;
        table.extend(lut.iter().map(|four| u32::from_le_bytes(*four)));
        let tables = gpu.buffer("tables", table.len() as u64 * 4, Usage::STORAGE);
        gpu.queue().write_buffer(&tables, 0, &bytes(&table));
        let both = Usage::STORAGE | Usage::COPY_SRC;
        Self {
            scale,
            is_generic: false,
            start: Instant::now(),
            deadline: None,
            patience: Patience::default(),
            last: None,
            last_key: None,
            fields_without: 0,
            pixels: gpu.buffer("pixels", MOST_JOBS as u64 * 256 * 8, Usage::STORAGE),
            programs,
            layout,
            image: gpu.buffer("images", u64::from(IMAGE) * 4, both),
            tables,
            data: gpu.buffer("work", 1 << 20, Usage::STORAGE),
            settings: gpu.buffer("passes", 64 * PASS_DISTANCE as u64, Usage::UNIFORM),
            gpu,
            times: Default::default(),
            workspaces: Vec::new(),
            images: Vec::new(),
            copies: Vec::new(),
            used: 0,
            cleared: 0,
            words: Vec::new(),
            passes: Vec::new(),
            target: None,
            jobs: Vec::new(),
            kinds: Vec::new(),
            db_flags: 0,
            state: None,
            tile_infos: None,
            tmem: None,
        }
    }

    /// Wait for the programs that can draw everything.
    #[cfg(test)]
    pub fn wait(&mut self) {
        while !self.programs.is_ready() || self.programs.get(Program::Shade(GENERIC)).is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn scale(&self) -> u32 {
        self.scale
    }

    pub fn gpu(&self) -> &Gpu {
        &self.gpu
    }

    /// The programs are there that everything needs.
    pub fn is_ready(&self) -> bool {
        self.programs.is_ready()
    }

    pub fn age(&self) -> Duration {
        self.start.elapsed()
    }

    /// The television shows pictures from the card.
    pub fn is_shown(&self) -> bool {
        self.fields_without < 60
    }

    /// The television shows this picture from the card, or none.
    pub fn note(&mut self, frame: Option<&Frame>) {
        match (frame, &mut self.last) {
            (Some(frame), Some(last)) if last.pixels.len() == frame.pixels.len() => {
                last.pixels.copy_from_slice(&frame.pixels);
                (last.width, last.height) = (frame.width, frame.height);
            }
            (frame, last) => *last = frame.cloned(),
        }
        if frame.is_none() {
            self.last_key = None;
        }
        self.fields_without = match frame {
            Some(_) => 0,
            None => self.fields_without.saturating_add(1),
        };
    }

    /// The last picture that [`Self::note`] got
    pub fn repeat(&self, or: Frame) -> Frame {
        self.last.clone().unwrap_or(or)
    }

    /// A command that is not a draw has been executed.
    pub fn changed(&mut self, cmd_id: u32) {
        match cmd_id {
            0x30 | 0x33 | 0x34 => (self.tmem, self.tile_infos) = (None, None),
            0x32 | 0x35 => self.tile_infos = None,
            0x29 => self.finish_list(),
            _ => {}
        }
    }

    /// The game has given all commands of a picture or a part of it: the card can begin.
    fn finish_list(&mut self) {
        let start = Instant::now();
        let image = self.target.map(|target| target.color);
        self.send();
        let has_image = |copy: &Copy| Some(copy.image) == image && copy.is_old;
        if let Some(number) = self.copies.iter().position(has_image) {
            // Once for each time that the television shows it
            if self.copies[number].reading.is_none() {
                self.start_read(number, 0);
            }
        }
        self.times[1] += start.elapsed();
    }

    /// Ask the card for its pixels of an image, at least so many lines.
    fn start_read(&mut self, number: usize, lines: u32) {
        let copy = &mut self.copies[number];
        let Image {
            at,
            width,
            height,
            scale,
            ..
        } = copy.image;
        copy.lines = copy.lines.max(lines).min(height);
        let sharp = at + width * height;
        let ranges = [(at, 1), (sharp, scale * scale)].map(|(start, pixels)| {
            let end = start + width * copy.lines * pixels;
            (&self.image, u64::from(start) * 4..u64::from(end) * 4)
        });
        copy.reading = self.gpu.start_read(&ranges);
        if copy.reading.is_some() {
            (copy.is_old, copy.there) = (false, copy.lines);
        }
    }

    /// Start again with empty images.
    pub fn forget(&mut self) {
        self.end_pass();
        self.passes.clear();
        self.words.clear();
        (self.state, self.tmem, self.tile_infos) = (None, None, None);
        self.images.clear();
        self.copies.clear();
        (self.last, self.patience.late_since) = (None, None);
        self.last_key = None;
        (self.used, self.cleared) = (0, 0);
    }

    /// `is_field`: only every second line is drawn, but the card draws them all.
    fn image(&mut self, address: u32, width: u32, pixel_bytes: u32, is_field: bool) -> Image {
        let same = |image: &&Image| {
            (image.address, image.width, image.pixel_bytes) == (address, width, pixel_bytes)
        };
        if let Some(at) = self.images.iter().position(|image| same(&image)) {
            let image = self.images[at];
            if image.is_drawn || !is_field {
                return image;
            }
            self.images.remove(at);
            self.copies.retain(|copy| copy.image != image);
        }
        let (height, scale) = match width {
            0..=400 => (MOST_LINES / 2, self.scale),
            _ => (MOST_LINES, self.scale / 2),
        };
        let is_drawn = scale != 1 || is_field;
        let size = match is_drawn {
            false => 0,
            true => width * height * (1 + scale * scale),
        };
        if self.used + size > IMAGE {
            self.send();
            self.forget();
        }
        let image = Image {
            address,
            width,
            pixel_bytes,
            height,
            scale,
            is_drawn,
            at: self.used,
        };
        self.used += size;
        self.images.push(image);
        image
    }

    /// See a draw that `front` is about to execute.
    pub fn draw(&mut self, front: &Renderer, cmd_id: u32, w: &[u32], rdram: &Rdram) {
        if !self.programs.is_ready() {
            return;
        }
        let start = Instant::now();
        self.collect(front, cmd_id, w, rdram);
        self.times[0] += start.elapsed();
    }

    fn collect(&mut self, front: &Renderer, cmd_id: u32, w: &[u32], rdram: &Rdram) {
        let (mut setup, mut attr) = front.decode(cmd_id, w);
        let Some((first, last)) = front.primitive_lines(&setup) else {
            return;
        };
        let fb = front.fb_info();
        if !matches!(
            fb.fmt,
            FbFormat::Rgba5551 | FbFormat::Ia88 | FbFormat::Rgba8888
        ) {
            return;
        }
        let prim = front.prepare(&mut setup, &mut attr);
        let address = front.fb_addr & !(fb.pixel_bytes() as u32 - 1);
        let is_field = front.static_flags & RAST_INTERLACE_FIELD != 0;
        let color = self.image(address, fb.width, fb.pixel_bytes() as u32, is_field);
        if !color.is_drawn {
            return;
        }
        let depth = self.image(front.depth_addr & !1, fb.width, 2, is_field);
        // The second one can have made place for itself.
        let color = if depth.at == 0 && color.at != 0 {
            self.image(address, fb.width, fb.pixel_bytes() as u32, is_field)
        } else {
            color
        };
        let most = color.height.min(depth.height);
        let last = last.min(most as i32 - 1);
        if first > last {
            return;
        }
        let uses_depth = prim.uses_depth();
        let format = match fb.fmt {
            FbFormat::Rgba8888 => 4,
            FbFormat::Ia88 => 3,
            _ => 2,
        };
        let is_same = self.target.is_some_and(|now| {
            (now.color, now.depth, now.format) == (color, depth, format)
                && now.lines > last as u32
                && (now.has_depth || !uses_depth)
        });
        if !is_same {
            self.end_pass();
            let scissored = ((front.scissor.yhi + 3) >> 2).max(0) as u32;
            let lines = scissored.clamp(last as u32 + 1, most);
            self.take(color, lines, rdram);
            if uses_depth {
                self.take(depth, lines, rdram);
            }
            self.target = Some(Target {
                color,
                depth,
                lines,
                has_depth: uses_depth,
                format,
            });
        }

        let is_rectangle = !matches!(cmd_id, 0x08..=0x0F);
        let shape = u32::from(setup.flags) | if is_rectangle { TRI_RECTANGLE } else { 0 };
        let words = Self::state_words(front, &prim, format);
        let kind = Self::kind_of(front, &prim, &words, is_rectangle, setup.tile);
        let kind = if self.is_generic { GENERIC } else { kind };
        #[cfg(test)]
        if !self.is_generic {
            self.programs.wait_for(Program::Shade(kind));
        }
        if !self.programs.can(Program::Shade(kind)) {
            return;
        }
        let state = self.state(words);
        let uses_tmem = prim.uses_texel0
            || prim.uses_texel1
            || prim.uses_pipelined_texel1
            || prim.uses_lod
            || prim.flags & RAST_COPY != 0;
        let (tmem, tile_infos) = match uses_tmem {
            true => (self.tmem(front), self.tile_infos(front)),
            false => (0, 0),
        };
        let at = self.words.len();
        self.words.extend([
            state as u32,
            shape | u32::from(setup.tile) << 8,
            front.primitive_count.wrapping_add(1),
            first as u32 | (last as u32) << 16,
        ]);
        let TriangleSetup {
            xh,
            xm,
            xl,
            yh,
            ym,
            yl,
            dxhdy,
            dxmdy,
            dxldy,
            ..
        } = setup;
        let edges = [xh, xm, xl, yh, ym, yl, dxhdy, dxmdy, dxldy];
        self.words.extend(edges.map(|v| v as u32));
        self.words.extend([tmem as u32, tile_infos as u32]);
        let gradients = [
            attr.rgba,
            attr.drgba_dx,
            attr.drgba_de,
            attr.drgba_dy,
            attr.stzw,
            attr.dstzw_dx,
            attr.dstzw_de,
            attr.dstzw_dy,
        ];
        self.words
            .extend(gradients.as_flattened().iter().map(|&v| v as u32));
        self.words
            .extend([prim.dz as u32, prim.dz_compressed as u32]);
        debug_assert_eq!(self.words.len() - at, PRIMITIVE);
        let number = match self.kinds.iter().position(|other| *other == kind) {
            Some(number) => number,
            None => {
                self.kinds.push(kind);
                self.kinds.len() - 1
            }
        };
        self.db_flags |= prim.db_flags;
        let before = self.jobs.len();
        let mut middle = before;
        for (scale, native) in [(1, IS_NATIVE), (color.scale as i32, 0)] {
            let job = Job {
                square: native,
                primitive: at as u32,
                kind: number as u32,
                pixels: Pixels::Shaded,
            };
            let lines = first * scale..(last + 1) * scale;
            let start = self.jobs.len();
            middle = start;
            self.touch(
                job,
                scale,
                is_rectangle,
                &setup,
                &front.scissor,
                fb.width,
                lines,
            );
            if !is_rectangle {
                continue;
            }
            let is_fill =
                prim.flags & RAST_FILL != 0 && shape & u32::from(TRI_INTERLACE_FIELD) == 0;
            let inner = (
                (setup.xh.min(setup.xl) >> 15).max(front.scissor.xlo >> 2) + 1
                    ..(setup.xh.max(setup.xl) >> 15).min(front.scissor.xhi >> 2),
                first + 1..last,
            );
            let (natives, jobs) = self.jobs.split_at_mut(start);
            let natives = &natives[before..];
            for job in jobs {
                let corner =
                    [job.square & 0x7FFF, job.square >> 15 & 0x7FFF].map(|n| n as i32 * TILE);
                let [x, y] = corner.map(|n| n / scale..(n + TILE - 1) / scale + 1);
                let is_in = |a: &std::ops::Range<i32>, b: &std::ops::Range<i32>| {
                    b.start <= a.start && a.end <= b.end
                };
                if is_fill && is_in(&x, &inner.0) && is_in(&y, &inner.1) {
                    job.pixels = Pixels::Filled;
                } else if native == 0 && !is_field {
                    let square =
                        (x.start / TILE) as u32 | ((y.start / TILE) as u32) << 15 | IS_NATIVE;
                    let other = natives.binary_search_by_key(&square, |job| job.square);
                    job.pixels = match other {
                        Ok(n) if matches!(natives[n].pixels, Pixels::Filled) => Pixels::Filled,
                        Ok(n) => Pixels::Of((before + n) as u32),
                        // Nothing of it is here.
                        Err(_) => Pixels::Of(u32::MAX),
                    };
                }
            }
        }
        // The end of a line can look at the next one, which the console does not have here.
        if is_field && color.scale == 1 && !prim.uses_pipelined_texel1 {
            let (jobs, all) = self.jobs.split_at_mut(middle);
            for job in &mut jobs[before..] {
                let square = job.square & !IS_NATIVE;
                if let Ok(n) = all.binary_search_by_key(&square, |job| job.square) {
                    job.pixels = Pixels::LinesOf((middle + n) as u32);
                }
            }
        }
        if self.jobs.len() > MOST_JOBS {
            // Those of this primitive belong to another pass.
            let (rest, flags, target) = (self.jobs.split_off(before), prim.db_flags, self.target);
            self.end_pass();
            (self.jobs, self.kinds, self.db_flags, self.target) = (rest, vec![kind], flags, target);
            for job in &mut self.jobs {
                job.kind = 0;
                if let Pixels::Of(other) | Pixels::LinesOf(other) = &mut job.pixels {
                    *other = other.saturating_sub(before as u32);
                }
            }
        }
        if self.words.len() > MOST_WORK {
            self.send();
        }
    }

    /// Make the first lines of an image those in RDRAM, where something else than the draws
    /// has changed them.
    fn take(&mut self, image: Image, lines: u32, rdram: &Rdram) {
        let (start, size) = (image.address as usize, image.pixel_bytes as usize);
        let lines =
            lines.min(rdram.len().saturating_sub(start) as u32 / (size as u32 * image.width));
        if lines == 0 {
            return;
        }
        let (memory, hidden) = rdram.with_hidden(start, (image.width * lines) as usize * size);
        let at = self.words.len() as u32;
        if size == 2 {
            let pixels = memory.as_chunks::<2>().0.iter().zip(hidden);
            self.words.extend(pixels.map(|(word, hidden)| {
                u32::from(u16::from_be_bytes(*word)) | u32::from(*hidden) << 16
            }));
        } else {
            let pixels = memory.as_chunks::<4>().0.iter();
            self.words
                .extend(pixels.map(|word| u32::from_be_bytes(*word)));
        }
        let sharp = image.at + image.width * image.height;
        let pass = [
            image.at,
            sharp,
            0,
            0,
            image.width,
            lines,
            image.scale,
            0,
            at,
            0,
        ];
        self.passes.push((pass, Work::Take));
    }

    /// Note the squares where a primitive can have pixels, in a resolution `scale` times that of
    /// the console.
    #[allow(clippy::too_many_arguments)]
    fn touch(
        &mut self,
        job: Job,
        scale: i32,
        is_rectangle: bool,
        setup: &TriangleSetup,
        scissor: &Scissor,
        width: u32,
        lines: std::ops::Range<i32>,
    ) {
        let low = (scissor.xlo >> 2).max(0) * scale;
        let high = (((scissor.xhi + 3) >> 2) + 1).min(width as i32) * scale;
        let margin = if is_rectangle { 1 + scale } else { 2 };
        let base = i64::from(setup.yh & !3) * i64::from(scale);
        let middle = i64::from(setup.ym) * i64::from(scale);
        let edge = |x: i32, slope: i32, from: i64, y: i64| {
            let x = i64::from(x) * i64::from(scale) + (y - from) * i64::from(slope);
            (x >> 15).clamp(-99_999, 99_999) as i32
        };
        let mut from = lines.start;
        while from < lines.end {
            let to = (lines.end - 1).min(from | (TILE - 1));
            let (a, b) = (from * 4, to * 4 + 3);
            let (a, b) = (i64::from(a), i64::from(b));
            let h = [a, b].map(|y| edge(setup.xh, setup.dxhdy, base, y));
            let (mut left, mut right) = (h[0].min(h[1]), h[0].max(h[1]));
            let mut other = |x: i32| (left, right) = (left.min(x), right.max(x));
            if a < middle {
                let m = [a, b.min(middle)].map(|y| edge(setup.xm, setup.dxmdy, base, y));
                m.into_iter().for_each(&mut other);
            }
            if b >= middle {
                let l = [a.max(middle), b].map(|y| edge(setup.xl, setup.dxldy, middle, y));
                l.into_iter().for_each(&mut other);
            }
            let (left, right) = ((left - margin).max(low), (right + 1 + margin).min(high));
            if left < right {
                let line = (from / TILE) as u32;
                for column in left / TILE..=(right - 1) / TILE {
                    self.jobs.push(Job {
                        square: job.square | column as u32 | line << 15,
                        ..job
                    });
                }
            }
            from = to + 1;
        }
    }

    fn kind_of(
        front: &Renderer,
        prim: &Prim,
        state: &[u32; STATE],
        is_rectangle: bool,
        tile: u8,
    ) -> Kind {
        let kind = |n: u8| {
            let tile = &front.tiles[usize::from(tile.wrapping_add(n) & 7)];
            u32::from(tile.fmt) | u32::from(tile.size) << 8
        };
        let many = prim.flags & RAST_TEX_LOD != 0;
        let has_second = prim.uses_texel1 && !prim.uses_pipelined_texel1;
        let tile = match many || (has_second && kind(0) != kind(1)) {
            true => 0xFFFF,
            false => kind(0),
        };
        if prim.flags & RAST_FILL != 0 {
            return [state[0], 0, 0, 0, 0, 0, u32::from(is_rectangle), 0xFFFF];
        }
        let [flags, modes, _, rgb0, alpha0, rgb1, alpha1, ..] = *state;
        [
            flags,
            modes & 0xFF,
            rgb0,
            alpha0,
            rgb1,
            alpha1,
            u32::from(is_rectangle),
            tile,
        ]
    }

    fn state_words(front: &Renderer, prim: &Prim, format: u32) -> [u32; STATE] {
        let uses = [
            (prim.uses_texel0, USES_TEXEL0),
            (prim.uses_texel1, USES_TEXEL1),
            (prim.uses_pipelined_texel1, PIPELINED),
            (prim.uses_lod, USES_LOD),
            (prim.need_noise, NEEDS_NOISE),
            (prim.need_noise_dual, NEEDS_NOISE_TWICE),
        ];
        let uses = uses.iter().filter(|(yes, _)| *yes).map(|(_, bit)| bit);
        let [c0, c1] = &prim.combiner;
        let [k0, k1] = &prim.constants;
        let modes = [0, prim.coverage_mode, prim.z_mode, 0];
        let scissor = &front.scissor;
        let constants = [k0, k1].map(|k| [k.muladd, k.mulsub, k.mul, k.add].map(packed));
        let [[k0, k1, k2, k3], [k4, k5, k6, k7]] = constants;
        [
            uses.fold(prim.flags, |flags, bit| flags | bit),
            u32::from_le_bytes(modes) | u32::from(prim.dither),
            prim.db_flags,
            u32::from_le_bytes(c0.rgb),
            u32::from_le_bytes(c0.alpha),
            u32::from_le_bytes(c1.rgb),
            u32::from_le_bytes(c1.alpha),
            k0,
            k1,
            k2,
            k3,
            k4,
            k5,
            k6,
            k7,
            u32::from_le_bytes(prim.blend_modes[0]),
            u32::from_le_bytes(prim.blend_modes[1]),
            packed(prim.fog_color),
            packed(prim.blend_color),
            prim.fill_color,
            prim.min_lod as u32,
            prim.factors[0] as u32,
            prim.factors[1] as u32,
            prim.factors[2] as u32,
            prim.factors[3] as u32,
            scissor.xlo as u32,
            scissor.ylo as u32,
            scissor.xhi as u32,
            scissor.yhi as u32,
            format,
        ]
    }

    fn state(&mut self, words: [u32; STATE]) -> usize {
        match self.state {
            Some((place, same)) if same == words => place,
            _ => {
                let place = self.words.len();
                self.words.extend(words);
                self.state = Some((place, words));
                place
            }
        }
    }

    fn tmem(&mut self, front: &Renderer) -> usize {
        *self.tmem.get_or_insert_with(|| {
            let place = self.words.len();
            let pairs = front.tmem.words.as_chunks().0.iter();
            self.words
                .extend(pairs.map(|&[low, high]| u32::from(low) | u32::from(high) << 16));
            place
        })
    }

    fn tile_infos(&mut self, front: &Renderer) -> usize {
        *self.tile_infos.get_or_insert_with(|| {
            let place = self.words.len();
            for t in &front.tiles {
                self.words.extend([
                    t.slo,
                    t.shi,
                    t.tlo,
                    t.thi,
                    t.offset,
                    t.stride,
                    u32::from_le_bytes([t.fmt, t.size, t.palette, t.flags]),
                    u32::from(t.mask_s | t.shift_s << 4)
                        | u32::from(t.mask_t | t.shift_t << 4) << 8,
                ]);
            }
            place
        })
    }

    fn end_pass(&mut self) {
        let Some(Target {
            color,
            depth,
            lines,
            format,
            ..
        }) = self.target.take()
        else {
            return;
        };
        let jobs = std::mem::take(&mut self.jobs);
        let kinds = std::mem::take(&mut self.kinds);
        let flags = std::mem::take(&mut self.db_flags);
        if jobs.is_empty() {
            return;
        }
        match self.copies.iter_mut().find(|copy| copy.image == color) {
            Some(copy) => (copy.is_old, copy.lines) = (true, copy.lines.max(lines)),
            None => self.copies.push(Copy {
                image: color,
                is_old: true,
                lines,
                pixels: Vec::new(),
                there: 0,
                reading: None,
                revision: 0,
            }),
        }
        // Those of a square stay in their order.
        let mut order: Vec<u32> = (0..jobs.len() as u32).collect();
        order.sort_by_key(|&n| jobs[n as usize].square);
        let mut places = vec![0u32; jobs.len()];
        let mut lists = vec![Vec::new(); kinds.len()];
        let mut place = 0;
        for &n in &order {
            let job = &jobs[n as usize];
            if let Pixels::Shaded = job.pixels {
                places[n as usize] = place;
                lists[job.kind as usize].extend([job.square, job.primitive, place]);
                place += 1;
            }
        }
        let primitives = self.words.len();
        let mut squares: Vec<[u32; 3]> = Vec::new();
        for &n in &order {
            let job = &jobs[n as usize];
            let place = match job.pixels {
                Pixels::Shaded => places[n as usize],
                Pixels::Filled => IS_FILLED,
                Pixels::Of(u32::MAX) => continue,
                Pixels::Of(other) => places[other as usize] | IS_COARSE,
                Pixels::LinesOf(other) => places[other as usize] | HAS_HALF,
            };
            match squares.last_mut() {
                Some([square, _, count]) if *square == job.square => *count += 1,
                _ => {
                    let first = (self.words.len() - primitives) / 2;
                    squares.push([job.square, first as u32, 1]);
                }
            }
            self.words.extend([job.primitive, place]);
        }
        let pass = |start: usize| {
            let sharp = |image: Image| image.at + image.width * image.height;
            [
                color.at,
                sharp(color),
                depth.at,
                sharp(depth),
                color.width,
                color.height.min(depth.height),
                color.scale,
                (color.address / color.pixel_bytes) & 3,
                start as u32,
                primitives as u32,
            ]
        };
        for (list, kind) in lists.iter().zip(&kinds) {
            if !list.is_empty() {
                let work = Work::Shade(list.len() as u32 / 3, *kind);
                self.passes.push((pass(self.words.len()), work));
                self.words.extend(list);
            }
        }
        let start = self.words.len();
        self.words.extend(squares.as_flattened());
        let count = squares.len();
        let blend = [
            format,
            u32::from(flags & (DB_DEPTH_TEST | DB_DEPTH_UPDATE) != 0),
            u32::from(flags & DB_MULTI_CYCLE != 0),
        ];
        self.passes
            .push((pass(start), Work::Blend(count as u32, blend)));
    }

    /// Give the collected work to the card.
    pub fn send(&mut self) {
        use wgpu::BufferUsages as Usage;
        self.end_pass();
        (self.state, self.tmem, self.tile_infos) = (None, None, None);
        let passes = std::mem::take(&mut self.passes);
        if passes.is_empty() {
            self.words.clear();
            return;
        }
        let larger = |buffer: &mut wgpu::Buffer, size: usize, name, usage| {
            if buffer.size() < size as u64 {
                *buffer = (self.gpu).buffer(name, size.next_power_of_two() as u64, usage);
            }
        };
        larger(&mut self.data, self.words.len() * 4, "work", Usage::STORAGE);
        let size = passes.len() * PASS_DISTANCE;
        larger(&mut self.settings, size, "passes", Usage::UNIFORM);
        let queue = self.gpu.queue();
        queue.write_buffer(&self.data, 0, &bytes(&self.words));
        let mut settings = vec![0u8; size];
        let slots = settings.as_chunks_mut::<PASS_DISTANCE>().0;
        for ((pass, _), slot) in passes.iter().zip(slots) {
            slot[..PASS * 4].copy_from_slice(&bytes(pass));
        }
        queue.write_buffer(&self.settings, 0, &settings);
        let group = self
            .gpu
            .device()
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("n64"),
                layout: &self.layout,
                entries: &[
                    whole(0, &self.image),
                    whole(1, &self.data),
                    whole(2, &self.tables),
                    whole(3, &self.settings),
                    whole(4, &self.pixels),
                ],
            });
        let mut commands = (self.gpu.device()).create_command_encoder(&Default::default());
        let new = u64::from(self.cleared) * 4..u64::from(self.used) * 4;
        if !new.is_empty() {
            commands.clear_buffer(&self.image, new.start, Some(new.end - new.start));
            self.cleared = self.used;
        }
        {
            let mut compute = commands.begin_compute_pass(&Default::default());
            for (index, (pass, work)) in passes.iter().enumerate() {
                let (program, x, y) = match *work {
                    Work::Shade(count, kind) => (Program::Shade(kind), count, 1),
                    Work::Blend(count, blend) => (Program::Blend(blend), count, 1),
                    Work::Take => {
                        let [x, y] = [pass[4], pass[5]].map(|n| n.div_ceil(TILE as u32));
                        (Program::Take, x, y)
                    }
                };
                let Some(program) = self.programs.get(program) else {
                    continue;
                };
                compute.set_pipeline(&program);
                compute.set_bind_group(0, &group, &[(index * PASS_DISTANCE) as u32]);
                compute.dispatch_workgroups(x, y, 1);
            }
        }
        queue.submit([commands.finish()]);
        self.words.clear();
    }

    /// The lines from `address` on that are in an image of this width, with what is in RDRAM
    /// now.
    pub fn read(
        &mut self,
        address: u32,
        width: u32,
        pixel_bytes: u32,
        lines: u32,
        rdram: &Rdram,
    ) -> Result<Picture<'_>, NoPicture> {
        let image = self.images.iter().find(|image| {
            let size = image.width * image.height * image.pixel_bytes;
            (image.width, image.pixel_bytes) == (width, pixel_bytes)
                && (image.address..image.address + size / 2).contains(&address)
        });
        let image = *image.ok_or(NoPicture::NotDrawn)?;
        let before = (address - image.address) / pixel_bytes;
        let lines = (lines + before.div_ceil(width)).min(image.height);
        let begin = Instant::now();
        self.send();
        let number = match self.copies.iter().position(|copy| copy.image == image) {
            Some(number) => number,
            None if !image.is_drawn => {
                self.copies.push(Copy {
                    image,
                    is_old: false,
                    lines,
                    pixels: Vec::new(),
                    there: lines,
                    reading: None,
                    revision: 0,
                });
                self.copies.len() - 1
            }
            None => return Err(NoPicture::NotDrawn),
        };
        if image.is_drawn && (self.copies[number].is_old || self.copies[number].there < lines) {
            self.start_read(number, lines);
            if self.copies[number].reading.is_none() {
                return Err(NoPicture::NotDrawn);
            }
        }
        let copy = &mut self.copies[number];
        let mut previous = None;
        let mut resized = false;
        if !image.is_drawn {
            copy.there = lines;
            let len = (width * lines * 8) as usize;
            resized = len != copy.pixels.len();
            copy.pixels.resize(len, 0);
        }
        if let Some(reading) = copy.reading.take() {
            // The game can go on while the card draws, if the picture before is shown again.
            let now = Instant::now();
            let longest = (self.deadline.filter(|_| self.last.is_some()))
                .and_then(|deadline| self.patience.longest_wait(deadline, now));
            if let Some(longest) = longest {
                if !self.gpu.wait_for(&reading, longest) {
                    copy.reading = Some(reading);
                    self.patience.is_late(now);
                    self.times[1] += begin.elapsed();
                    return Err(NoPicture::Late);
                }
            }
            let Some(pixels) = self.gpu.finish_read(reading) else {
                copy.is_old = true;
                return Err(NoPicture::NotDrawn);
            };
            previous = Some(std::mem::replace(&mut copy.pixels, pixels));
        }
        self.patience.late_since = None;
        self.times[1] += begin.elapsed();
        let begin = Instant::now();
        let picture = copy.reconcile(before, rdram, previous, resized);
        self.times[2] += begin.elapsed();
        Ok(picture)
    }

    /// The pixels in the resolution of the console as the card has drawn them
    #[cfg(test)]
    pub fn drawn(&mut self, address: u32) -> Option<Vec<u32>> {
        self.send();
        let drawn = self.images.iter().filter(|image| image.is_drawn);
        let image = drawn.clone().find(|image| image.address == address)?;
        let end = image.at + image.width * image.height;
        let range = u64::from(image.at) * 4..u64::from(end) * 4;
        let bytes = self.gpu.read(&[(&self.image, range)])?;
        let words = bytes.as_chunks().0.iter();
        Some(words.map(|word| u32::from_le_bytes(*word)).collect())
    }
}

impl Copy {
    /// Apply CPU-side changes to the card's readback. A newly read image must be
    /// compared with the previous *reconciled* image, not with RDRAM alone:
    /// the native pixels can match while subpixels have changed.
    fn reconcile(
        &mut self,
        before: u32,
        rdram: &Rdram,
        previous: Option<Vec<u8>>,
        resized: bool,
    ) -> Picture<'_> {
        let image = self.image;
        let width = image.width;
        let (start, size) = (image.address as usize, image.pixel_bytes as usize);
        let wide = width as usize * image.scale as usize;
        let (natives, sharp) =
            (self.pixels.as_chunks_mut::<4>().0).split_at_mut((width * self.there) as usize);
        let count = (natives.len() * size).min(rdram.len().saturating_sub(start));
        let (memory, hidden) = rdram.with_hidden(start, count);
        let mut changed = false;
        let mut show = |at: usize, native: &mut [u8; 4], now: [u8; 4]| {
            if *native != now {
                changed = true;
                *native = now;
                let scale = image.scale as usize;
                let first = at / width as usize * scale * wide + at % width as usize * scale;
                for line in 0..scale {
                    sharp[first + line * wide..][..scale].fill(now);
                }
            }
        };
        if size == 2 {
            let pixels = memory.as_chunks::<2>().0.iter().zip(hidden);
            for (at, (native, (word, hidden))) in natives.iter_mut().zip(pixels).enumerate() {
                show(at, native, [word[1], word[0], *hidden, 0]);
            }
        } else {
            let pixels = memory.as_chunks::<4>().0.iter();
            for (at, (native, word)) in natives.iter_mut().zip(pixels).enumerate() {
                show(at, native, [word[3], word[2], word[1], word[0]]);
            }
        }
        let changed = match previous {
            Some(previous) => previous != self.pixels,
            None => changed || resized,
        };
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
        Picture {
            before,
            scale: image.scale,
            pixels: &self.pixels.as_chunks::<4>().0[(width * self.there) as usize..],
            source: PictureSource {
                image,
                revision: self.revision,
            },
        }
    }
}

/// Identifies the contents of a copy, including all its native and sharp pixels.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct PictureSource {
    image: Image,
    revision: u64,
}

/// Why there is no picture from the card
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoPicture {
    /// The card needs more time.
    Late,
    /// The picture is identical to the one already shown.
    Same,
    /// The RDP has not drawn what the television shows, or the card cannot.
    NotDrawn,
}

/// An image as the card has drawn it
pub(crate) struct Picture<'a> {
    /// Pixels in front of the address
    pub before: u32,
    pub scale: u32,
    /// In the higher resolution, as 32-bit words, lowest byte first
    pub pixels: &'a [[u8; 4]],
    pub source: PictureSource,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vi::VideoInterface;

    /// The revision tracks the corrected source, not a readback or a CPU correction itself.
    #[test]
    fn the_game_goes_on_when_the_card_stands_still_but_waits_for_a_slow_one() {
        let start = Instant::now();
        let field = Duration::from_millis(16);
        // Whether it waits without a limit, in each of the fields from `from` on
        let late = |patience: &mut Patience, from: u32, count: u32| -> Vec<bool> {
            let fields = (from..from + count).map(|number| {
                let now = start + field * number;
                let longest = patience.longest_wait(now + field / 2, now);
                if longest.is_some() {
                    patience.is_late(now);
                } else {
                    patience.late_since = None;
                }
                longest.is_none()
            });
            fields.collect()
        };
        let mut patience = Patience::default();
        assert_eq!(patience.longest_wait(start + field, start), Some(field));
        // 0.4 s is nothing, but not for ever
        assert!(late(&mut patience, 0, 25).iter().all(|&waits| !waits));
        patience.late_since = None;
        // Soon after that it is a slow card, which gets every second field
        assert_eq!(late(&mut patience, 30, 4), [false, true, false, true]);
        let long = late(&mut patience, 500, 100);
        assert_eq!(long.iter().position(|&waits| waits), Some(63));
    }

    #[test]
    fn picture_source_changes_only_with_pixels() {
        let image = Image {
            address: 0,
            width: 2,
            pixel_bytes: 4,
            height: 1,
            scale: 2,
            is_drawn: true,
            at: 0,
        };
        let mut copy = Copy {
            image,
            is_old: false,
            lines: 1,
            pixels: bytes(&[0; 10]),
            there: 1,
            reading: None,
            revision: 0,
        };
        let mut ram = Rdram::alone(1 << 12);
        let first = copy.reconcile(0, &ram, None, false).source;
        let drawn = bytes(&[0, 0, 1, 2, 3, 4, 5, 6, 7, 8]);
        let previous = std::mem::replace(&mut copy.pixels, drawn.clone());
        let next = copy.reconcile(0, &ram, Some(previous), false).source;
        assert!(
            first != next,
            "matching native pixels do not imply matching subpixels"
        );

        let previous = std::mem::replace(&mut copy.pixels, drawn.clone());
        let same = copy.reconcile(0, &ram, Some(previous), false).source;
        assert!(
            next == same,
            "an identical readback may reuse the filtered picture"
        );

        ram.write_u32(0, 0x1234_5678);
        let changed = copy.reconcile(0, &ram, None, false).source;
        assert!(same != changed, "CPU writes change the source too");
        let previous = std::mem::replace(&mut copy.pixels, drawn);
        let same = copy.reconcile(0, &ram, Some(previous), false).source;
        assert!(
            changed == same,
            "the same CPU corrections applied to a new readback still match"
        );
    }

    /// A draw can change subpixels without changing any pixel in RDRAM.
    /// The new readback, not the last filtered field, must reach the VI.
    #[test]
    fn new_sharp_picture_with_unchanged_native_pixels() {
        let Some(gpu) = emu_gpu::for_tests() else {
            return;
        };
        for scale in [2, 4] {
            let mut sharp = Sharp::new(gpu.clone(), scale);
            let image = sharp.image(0, 320, 4, false);
            let mut vi = VideoInterface::new();
            vi.write_register(0, 0x303); // RGBA8888, nearest-neighbour
            let rdram = Rdram::alone(1 << 20);
            let count = image.width * image.height;
            sharp.copies.push(Copy {
                image,
                is_old: true,
                lines: image.height,
                pixels: Vec::new(),
                there: 0,
                reading: None,
                revision: 0,
            });
            let middle = |frame: &Frame| {
                frame.pixels[(frame.height / 2 * frame.width + frame.width / 2) as usize]
                    & 0xFF_FFFF
            };
            for (native, color, expected) in
                [(1, 0xFF00_00FF, 0x00FF_0000), (0, 0x0000_FFFF, 0x0000_00FF)]
            {
                // In the first picture just the first native pixel differs from RDRAM.
                // In the second one every native pixel matches, but the high-resolution
                // picture is completely different.
                gpu.queue()
                    .write_buffer(&sharp.image, u64::from(image.at) * 4, &bytes(&[native]));
                let high = bytes(&vec![color; (count * scale * scale) as usize]);
                gpu.queue()
                    .write_buffer(&sharp.image, u64::from(image.at + count) * 4, &high);
                sharp.copies[0].is_old = true;
                let frame = vi.sharp_field(&mut sharp, &rdram, Frame::new(640, 480));
                assert_eq!(
                    middle(&frame),
                    expected,
                    "{scale}x: new readback was not shown"
                );
            }

            // A stable source and the same VI settings can repeat. But unchanged
            // memory must not hide a change to the VI display window.
            let previous = vi.sharp_field(&mut sharp, &rdram, Frame::new(640, 480));
            let before = sharp.last_key;
            let repeated = vi.sharp_field(&mut sharp, &rdram, Frame::new(640, 480));
            assert_eq!(repeated.pixels, previous.pixels);
            assert!(sharp.last_key == before);
            vi.write_register(0x24, 0x01A0_02EC); // move the left edge right
            let moved = vi.sharp_field(&mut sharp, &rdram, Frame::new(640, 480));
            assert_ne!(moved.pixels, previous.pixels);
            assert!(sharp.last_key != before);

            // The very same sharp pixels may produce different fields when
            // the VI's gamma dither is enabled.
            vi.write_register(0, 0x307);
            let dithered = vi.sharp_field(&mut sharp, &rdram, Frame::new(640, 480));
            let before = sharp.last_key;
            vi.update_scanline(262);
            vi.update_scanline(0);
            let next = vi.sharp_field(&mut sharp, &rdram, Frame::new(640, 480));
            assert_ne!(dithered.pixels, next.pixels);
            assert!(sharp.last_key != before);
        }
    }
}
