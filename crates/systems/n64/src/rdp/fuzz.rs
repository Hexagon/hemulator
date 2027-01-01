//! Random drawing: the RDP with worker threads against the one without,
//! while the emulation uses the same memory.
//!
//! `RDP_FUZZ=first..last cargo test -p emu_n64 rdp::fuzz` runs the programs
//! with these numbers instead of the few of a normal test.

use super::*;
use crate::random::{chosen, mix, Rng};

const RAM: usize = 1 << 19;

/// Commands that use the same few places in memory again and again.
struct Scene {
    rng: Rng,
    images: [u32; 3],
    width: u32,
    /// Mostly images whose lines share the 9th bits of a pixel pair.
    odd: bool,
    words: Vec<u32>,
}

impl Scene {
    fn new(mut rng: Rng) -> Self {
        let mut image = || rng.below(RAM as u32 >> 12) << 12 | rng.pick(&[0, 0, 0, 8, 0x7F0]);
        let images = [image(), image(), image()];
        Self {
            images,
            width: 64,
            odd: rng.chance(25),
            rng,
            words: Vec::new(),
        }
    }

    fn command(&mut self, id: u32, w0: u32, w1: u32) {
        // The two highest bits mean nothing.
        let unused = self.rng.word() & 0xC000_0000;
        self.words.extend([unused | id << 24 | w0 & 0xFF_FFFF, w1]);
    }

    fn address(&mut self) -> u32 {
        let near = match self.rng.below(40) {
            0 => self.rng.below(0x3000),
            1 => 1,
            2..=6 => 640 * self.rng.below(16),
            _ => 0,
        };
        self.rng.pick(&self.images) + near
    }

    fn color_image(&mut self) {
        let (size, width) = if self.odd {
            (
                self.rng.pick(&[1, 1, 1, 2]),
                self.rng.pick(&[33, 33, 33, 64]),
            )
        } else {
            let sizes = [2, 2, 2, 2, 3, 3, 1, 0];
            let widths = [64, 64, 64, 64, 80, 128, 160, 33, 31];
            (self.rng.pick(&sizes), self.rng.pick(&widths))
        };
        self.width = width;
        let format = self.rng.pick(&[0, 0, 0, 3]);
        let address = self.address();
        self.command(0x3F, format << 21 | size << 19 | (self.width - 1), address);
        self.scissor();
    }

    fn scissor(&mut self) {
        let (left, top) = (
            self.rng.pick(&[0, 0, 5, 9]),
            self.rng.pick(&[0, 0, 0, 7, 30]),
        );
        let right = self
            .rng
            .pick(&[self.width, self.width, self.width / 2, 200]);
        let bottom = self.rng.pick(&[48, 64, 64, 100, 3]);
        let field = self.rng.pick(&[0, 0, 0, 0, 2, 3]) << 24;
        self.command(
            0x2D,
            left << 14 | top << 2,
            field | right << 14 | bottom << 2,
        );
    }

    fn modes(&mut self) {
        let cycle = self.rng.pick(&[0, 0, 1, 1, 2, 3]) << 20;
        let (high, low) = (self.rng.word() & 0xF_FFFF, self.rng.word());
        self.command(0x2F, cycle | high, low);
        let (high, low) = (self.rng.word(), self.rng.word());
        self.command(0x3C, high, low);
    }

    fn color(&mut self) {
        let id = self
            .rng
            .pick(&[0x37, 0x37, 0x38, 0x39, 0x3A, 0x3B, 0x2E, 0x2A, 0x2B, 0x2C]);
        let (high, low) = (self.rng.word(), self.rng.word());
        self.command(id, high, low);
    }

    /// Load a texture, now and then from where something has been drawn.
    fn texture(&mut self) {
        let size = self.rng.pick(&[2, 2, 1, 3]);
        let tile = self.rng.below(3) << 24;
        let address = self.address() & !7;
        self.command(0x3D, size << 19 | (self.width - 1), address);
        let (line, offset) = (self.rng.pick(&[8, 16, 0]), self.rng.pick(&[0, 0, 0x80]));
        let format = self.rng.pick(&[0, 0, 3, 4]);
        let wrap = self.rng.word() & 0xF_FFFF;
        self.command(
            0x35,
            format << 21 | size << 19 | line << 9 | offset,
            tile | wrap,
        );
        let (left, top) = (self.rng.pick(&[0, 0, 8]), self.rng.pick(&[0, 0, 5]));
        let last = self.rng.pick(&[15, 31, 7]);
        let first_corner = left << 14 | top << 2;
        let corner = tile | (left + last) << 14 | (top + last) << 2;
        match self.rng.below(5) {
            0 => {
                let texels = self.rng.pick(&[255, 63, 1023]);
                let step = self.rng.pick(&[0, 256, 128]);
                self.command(0x33, left << 12 | top, tile | texels << 12 | step);
            }
            1 => {
                self.command(0x35, 0x100, 7 << 24);
                self.command(0x30, 0, 7 << 24 | 255 << 14);
            }
            _ => self.command(0x34, first_corner, corner),
        }
        if self.rng.chance(60) {
            self.command(0x32, first_corner, corner);
        }
    }

    fn rectangle(&mut self) {
        let (left, top) = (self.rng.below(60), self.rng.below(60));
        let (right, bottom) = (left + self.rng.below(60), top + self.rng.below(30));
        let part = self.rng.pick(&[0, 0, 0, 2, 3]);
        let (w0, w1) = (
            right << 14 | (bottom << 2 | part),
            left << 14 | (top << 2 | part),
        );
        let id = self.rng.pick(&[0x36, 0x36, 0x24, 0x25]);
        let tile = self.rng.below(3) << 24;
        self.command(id, w0, w1 | tile);
        if id != 0x36 {
            let start = self.rng.word() & 0x01FF_01FF;
            let step = self
                .rng
                .pick(&[0x0400_0400, 0x1000_0400, 0xFC00_0400, 0x0200_0100]);
            self.words.extend([start, step]);
        }
    }

    fn triangle(&mut self) {
        let id = 0x08 | self.rng.below(8);
        let mut y = [0; 3].map(|_| self.rng.below(70 * 4));
        y.sort_unstable();
        let flags = self.rng.below(2) << 23 | self.rng.below(3) << 16;
        self.command(id, flags | y[2], y[1] << 16 | y[0]);
        for _ in 0..3 {
            let x = self.rng.below(80 << 16);
            let slope = (self.rng.word() as i32 >> self.rng.pick(&[13, 14, 18])) as u32;
            self.words.extend([x, slope]);
        }
        let coefficients = 16 * (id >> 2 & 1) + 16 * (id >> 1 & 1);
        for n in 0..coefficients {
            // Starting values, then steps; fractions in every second four
            let word = match n >> 2 & 3 {
                0 if n & 2 == 0 => self.rng.word() & 0x00FF_00FF,
                0 => (self.rng.word() as i32 >> 6) as u32 & 0xFFFF_0003,
                2 if n & 2 == 0 => self.rng.word() & 0x0007_0007,
                _ => self.rng.word(),
            };
            self.words.push(word);
        }
        if id & 1 != 0 {
            self.words.push(self.rng.word() >> 1);
            for _ in 0..3 {
                self.words.push((self.rng.word() as i32 >> 10) as u32);
            }
        }
    }

    /// A list of `count` things to do.
    fn list(&mut self, count: u32) -> Vec<u32> {
        self.words.clear();
        for _ in 0..count {
            match self.rng.below(32) {
                0..=2 => self.color_image(),
                3 => {
                    let address = self.address();
                    self.command(0x3E, 0, address);
                }
                4 => self.scissor(),
                5..=7 => self.modes(),
                8..=10 => self.color(),
                11..=14 => self.texture(),
                15..=20 => self.rectangle(),
                21..=29 => self.triangle(),
                30 => self.command(0x29, 0, 0),
                _ => {
                    let id = self.rng.pick(&[0x00, 0x10, 0x26, 0x27, 0x28, 0x31]);
                    self.command(id, 0, 0);
                }
            }
        }
        self.words.clone()
    }
}

/// Everything that a program sees of the RDP.
struct Seen(u64);

impl Seen {
    fn number(&mut self, value: u64) {
        self.0 = mix(self.0 ^ value).wrapping_add(value);
    }

    fn bytes(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..part.len()].copy_from_slice(part);
            self.number(u64::from_le_bytes(word));
        }
    }
}

/// Run program `seed` and return a hash of everything it sees. Without
/// threads, check that memory read later is what it was.
fn run(seed: u64, threads: usize, steps: u32) -> u64 {
    let mut rng = Rng(seed);
    let mut scene = Scene::new(Rng(!seed));
    let mut rdp = Rdp::new();
    rdp.set_threads(threads);
    rdp.queue.dawdle(threads != 0);
    let mut ram = Rdram::new(RAM, rdp.queue(), rdp.hidden_ram());
    for word in ram.all_mut().as_chunks_mut().0 {
        *word = rng.next().to_le_bytes();
    }
    let mut dmem = [0; 4096];
    let mut seen = Seen(0);
    let mut later = Vec::new();
    for step in 0..steps {
        match rng.below(16) {
            0..=5 => {
                // A new list, once the RDP has read the last one
                while rdp.cmd.has_more() {
                    seen.number(rdp.tick(3000, &mut ram, &dmem).into());
                }
                let count = 1 + rng.below(6);
                let list = scene.list(count);
                let bytes: Vec<u8> = list.iter().flat_map(|w| w.to_be_bytes()).collect();
                let xbus = rng.chance(30) && bytes.len() < 4096;
                let start = if xbus {
                    dmem[..bytes.len()].copy_from_slice(&bytes);
                    0
                } else {
                    // Mostly beside the pictures
                    let place = match rng.below(4) {
                        0 => rng.pick(&scene.images) as usize & (RAM / 2 - 8),
                        _ => rng.below(RAM as u32 / 2) as usize & !7,
                    };
                    ram.get_mut(place, bytes.len())
                        .unwrap()
                        .copy_from_slice(&bytes);
                    place
                };
                rdp.write_register(0x0C, 1 + u32::from(xbus));
                rdp.write_register(0x00, start as u32);
                if rdp.write_register(0x04, (start + bytes.len()) as u32) {
                    rdp.process_commands(&mut ram, &dmem);
                }
            }
            6..=8 => {
                let units = rng.pick(&[1, 300, 5000, 100_000]);
                seen.number(rdp.tick(units, &mut ram, &dmem).into());
            }
            9 | 10 => {
                // The CPU or a DMA reads,
                let start = scene.address() as usize & (RAM - 1);
                let len = rng.pick(&[4, 16, 0x800]).min(RAM - start);
                seen.bytes(ram.get(start, len).unwrap());
            }
            11 | 12 => {
                // or writes.
                let start = scene.address() as usize & (RAM - 1);
                let len = rng.pick(&[1, 16, 0x800]).min(RAM - start);
                let bytes = ram.get_mut(start, len).unwrap();
                bytes.fill(rng.word() as u8);
            }
            13 | 14 => {
                // A line of the picture is shown.
                let start = scene.address() as usize & (RAM - 1);
                let len = rng.pick(&[128, 1280, 2]);
                if let Some(number) = ram.read_later(start, len) {
                    let now = (threads == 0).then(|| ram.get(start, len).unwrap().to_vec());
                    later.push((number, now));
                }
            }
            _ if rng.chance(50) => {
                for (number, now) in later.drain(..) {
                    let (bytes, hidden) = ram.later(number);
                    assert!(now.is_none_or(|now| now == bytes), "{seed}: step {step}");
                    seen.bytes(bytes);
                    seen.bytes(hidden);
                }
                ram.forget_later();
            }
            _ if rng.chance(20) => {
                // Continue from a saved state, maybe with fewer threads.
                let state = rdp.save_state();
                rdp.load_state(state);
                for (number, _) in later.drain(..) {
                    let (bytes, hidden) = ram.later(number);
                    seen.bytes(bytes);
                    seen.bytes(hidden);
                }
                ram.set_hidden(rdp.hidden_ram());
                let fewer = rng.below(3) as usize;
                if threads != 0 {
                    rdp.set_threads(threads.saturating_sub(fewer).max(1));
                }
            }
            _ => seen.bytes(ram.all()),
        }
    }
    seen.bytes(ram.all());
    let state = rdp.save_state();
    seen.bytes(state.renderer.hidden_rdram.bytes());
    seen.number(u64::from(state.renderer.primitive_count));
    seen.0
}

#[test]
fn fuzz_threads() {
    let (programs, steps) = match chosen("RDP_FUZZ") {
        Some(range) => (range, 1500),
        None => (0..12, 300),
    };
    for seed in programs {
        let expected = run(seed, 0, steps);
        let threads = [2, 1, 3, 4][seed as usize % 4];
        assert_eq!(
            run(seed, threads, steps),
            expected,
            "{seed}, {threads} threads"
        );
    }
}
