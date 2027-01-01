//! The picture once more, in two or four times the resolution, drawn by the graphics card.
//!
//! The processor draws the picture that games see. The card draws the same commands in the
//! resolution of the console and in the higher one, and only the television gets to see that.
//! Where the picture of the card in the lower resolution is another one than that in RDRAM,
//! something else has been there, such as the CPU: those pixels are shown as they are.

use super::*;
use emu_gpu::{wgpu, Gpu, TILE};

/// Words of a primitive, a state and a pass in `sharp.wgsl`
const PRIMITIVE: usize = 49;
const STATE: usize = 30;
const PASS: usize = 8;
const PASS_DISTANCE: usize = 256;
/// Words of the work that are collected at most
const MOST_WORK: usize = 4 << 20;
/// Pixels that the images can have together
const IMAGE: u32 = 24 << 20;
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
    /// Where the copy in the resolution of the console starts. The other one is behind it.
    at: u32,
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
}

/// What a pass does
#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    /// Draw lists in so many squares.
    Draw(u32),
    /// Take what is in RDRAM for the pixels that have changed there.
    Take,
}

pub(crate) struct Sharp {
    gpu: Arc<Gpu>,
    scale: u32,
    drawing: wgpu::ComputePipeline,
    taking: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    image: wgpu::Buffer,
    tables: wgpu::Buffer,
    data: wgpu::Buffer,
    settings: wgpu::Buffer,

    /// Time for collecting the draws, for the card and for the picture (prototype)
    pub times: [std::time::Duration; 3],
    images: Vec<Image>,
    /// Pixels of `image` in use
    used: u32,
    /// Those from here on have to be cleared.
    cleared: u32,

    words: Vec<u32>,
    /// Settings and squares of the passes
    passes: Vec<([u32; PASS], Work)>,
    target: Option<Target>,
    tiles: emu_gpu::Tiles,
    /// Places in `words` of what has not changed since
    state: Option<(usize, [u32; STATE])>,
    tile_infos: Option<usize>,
    tmem: Option<usize>,
}

fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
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
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("n64"),
            bind_group_layouts: &[Some(&layout)],
            ..Default::default()
        });
        let pipeline = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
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
            drawing: pipeline("draw_tile"),
            taking: pipeline("take_memory"),
            layout,
            image: gpu.buffer("images", u64::from(IMAGE) * 4, both),
            tables,
            data: gpu.buffer("work", 1 << 20, Usage::STORAGE),
            settings: gpu.buffer("passes", 64 * PASS_DISTANCE as u64, Usage::UNIFORM),
            gpu,
            times: Default::default(),
            images: Vec::new(),
            used: 0,
            cleared: 0,
            words: Vec::new(),
            passes: Vec::new(),
            target: None,
            tiles: emu_gpu::Tiles::default(),
            state: None,
            tile_infos: None,
            tmem: None,
        }
    }

    pub fn scale(&self) -> u32 {
        self.scale
    }

    /// A command that is not a draw has been executed.
    pub fn changed(&mut self, cmd_id: u32) {
        match cmd_id {
            0x30 | 0x33 | 0x34 => (self.tmem, self.tile_infos) = (None, None),
            0x32 | 0x35 => self.tile_infos = None,
            _ => {}
        }
    }

    /// Start again with empty images.
    pub fn forget(&mut self) {
        self.end_pass();
        self.passes.clear();
        self.words.clear();
        (self.state, self.tmem, self.tile_infos) = (None, None, None);
        self.images.clear();
        (self.used, self.cleared) = (0, 0);
    }

    fn image(&mut self, address: u32, width: u32, pixel_bytes: u32) -> Image {
        let same = |image: &&Image| {
            (image.address, image.width, image.pixel_bytes) == (address, width, pixel_bytes)
        };
        if let Some(image) = self.images.iter().find(same) {
            return *image;
        }
        let height = if width <= 400 {
            MOST_LINES / 2
        } else {
            MOST_LINES
        };
        let size = width * height * (1 + self.scale * self.scale);
        if self.used + size > IMAGE {
            self.send();
            self.forget();
        }
        let image = Image {
            address,
            width,
            pixel_bytes,
            height,
            at: self.used,
        };
        self.used += size;
        self.images.push(image);
        image
    }

    /// See a draw that `front` is about to execute.
    pub fn draw(&mut self, front: &Renderer, cmd_id: u32, w: &[u32], rdram: &Rdram) {
        let start = std::time::Instant::now();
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
        let color = self.image(address, fb.width, fb.pixel_bytes() as u32);
        let depth = self.image(front.depth_addr & !1, fb.width, 2);
        // The second one can have made place for itself.
        let color = if depth.at == 0 && color.at != 0 {
            self.image(address, fb.width, fb.pixel_bytes() as u32)
        } else {
            color
        };
        let most = color.height.min(depth.height);
        let last = last.min(most as i32 - 1);
        if first > last {
            return;
        }
        let uses_depth = prim.uses_depth();
        let is_same = self.target.is_some_and(|now| {
            (now.color, now.depth) == (color, depth)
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
            });
        }

        let state = self.state(front, &prim, &fb);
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
        let is_rectangle = !matches!(cmd_id, 0x08..=0x0F);
        let shape = u32::from(setup.flags) | if is_rectangle { TRI_RECTANGLE } else { 0 };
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
        self.touch(at as u32, &setup, &front.scissor, fb.width, first, last);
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
        let pass = [image.at, sharp, image.width, lines, self.scale, at, 0, 0];
        self.passes.push((pass, Work::Take));
    }

    /// Put a primitive in the lists of the squares where it can have pixels.
    fn touch(
        &mut self,
        at: u32,
        setup: &TriangleSetup,
        scissor: &Scissor,
        width: u32,
        first: i32,
        last: i32,
    ) {
        let low = (scissor.xlo >> 2).max(0);
        let high = ((scissor.xhi + 3) >> 2).min(width as i32 - 1);
        let base = i64::from(setup.yh & !3);
        let edge = |x: i32, slope: i32, from: i64, y: i64| {
            ((i64::from(x) + (y - from) * i64::from(slope)) >> 15).clamp(-9999, 9999) as i32
        };
        let mut from = first;
        while from <= last {
            let to = last.min(from | (TILE as i32 - 1));
            let (a, b) = (i64::from(from) * 4, i64::from(to) * 4 + 3);
            let middle = i64::from(setup.ym);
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
            let columns = (left - 1).max(low)..(right + 2).min(high + 1);
            if columns.start < columns.end {
                self.tiles.touch(at, from as usize, &[columns]);
            }
            from = to + 1;
        }
    }

    fn state(&mut self, front: &Renderer, prim: &Prim, fb: &Fb) -> usize {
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
        let words = [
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
            match fb.fmt {
                FbFormat::Rgba8888 => 4,
                FbFormat::Ia88 => 3,
                _ => 2,
            },
        ];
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
        let Some(Target { color, depth, .. }) = self.target.take() else {
            return;
        };
        let lists = self.tiles.finish(&mut self.words);
        if lists.squares == 0 {
            return;
        }
        for scale in [1, self.scale] {
            let place = |image: Image| match scale {
                1 => image.at,
                _ => image.at + image.width * image.height,
            };
            let pass = [
                place(color),
                place(depth),
                color.width,
                color.height.min(depth.height),
                scale,
                lists.start as u32,
                lists.lists as u32,
                (color.address / color.pixel_bytes) & 3,
            ];
            self.passes.push((pass, Work::Draw(lists.squares as u32)));
            if self.scale == 1 {
                break;
            }
        }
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
                let [.., width, lines, scale, _, _, _] = *pass;
                let (pipeline, x, y) = match *work {
                    Work::Draw(squares) => (&self.drawing, squares, scale * scale),
                    Work::Take => (
                        &self.taking,
                        width.div_ceil(TILE as u32),
                        lines.div_ceil(TILE as u32),
                    ),
                };
                compute.set_pipeline(pipeline);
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
    ) -> Option<Picture> {
        let image = *self.images.iter().find(|image| {
            let size = image.width * image.height * image.pixel_bytes;
            (image.width, image.pixel_bytes) == (width, pixel_bytes)
                && (image.address..image.address + size / 2).contains(&address)
        })?;
        let before = (address - image.address) / pixel_bytes;
        let lines = (lines + before.div_ceil(width)).min(image.height);
        let begin = std::time::Instant::now();
        self.end_pass();
        self.take(image, lines, rdram);
        self.send();
        let start = image.at + width * image.height;
        let end = start + width * lines * self.scale * self.scale;
        let range = u64::from(start) * 4..u64::from(end) * 4;
        let pixels = self.gpu.read(&[(&self.image, range)])?;
        self.times[1] += begin.elapsed();
        Some(Picture {
            before,
            lines,
            pixels,
        })
    }

    /// The pixels in the resolution of the console as the card has drawn them
    #[cfg(test)]
    pub fn drawn(&mut self, address: u32) -> Option<Vec<u32>> {
        self.send();
        let image = (self.images.iter()).find(|image| image.address == address)?;
        let end = image.at + image.width * image.height;
        let range = u64::from(image.at) * 4..u64::from(end) * 4;
        let bytes = self.gpu.read(&[(&self.image, range)])?;
        let words = bytes.as_chunks().0.iter();
        Some(words.map(|word| u32::from_le_bytes(*word)).collect())
    }
}

/// An image as the card has drawn it
pub(crate) struct Picture {
    /// Pixels in front of the address
    pub before: u32,
    pub lines: u32,
    /// In the higher resolution, as 32-bit words
    pub pixels: Vec<u8>,
}
