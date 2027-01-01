//! The tests set the card up as a driver does: tables in the instance memory, a push
//! buffer in the memory of the computer, and objects that the commands bind.

use super::*;
use crate::vga::{Model, Vga};

const RAMHT: u32 = 0x1_0000;
const RAMFC: u32 = 0x1_8000;
const CONTEXTS: u32 = 0x1_9000;
/// Objects, in units of 16 bytes
const PUSH_BUFFER: u32 = 0x2000;
const CARD: u32 = 0x2010;
const SYSTEM: u32 = 0x2020;
const FIRST: u32 = 0x2100;

pub(super) struct Ram(pub(super) Vec<u8>);

impl DeviceMemory for Ram {
    fn read_memory(&mut self, address: u64, data: &mut [u8]) {
        data.copy_from_slice(&self.0[address as usize..][..data.len()]);
    }

    fn write_memory(&mut self, address: u64, data: &[u8]) {
        self.0[address as usize..][..data.len()].copy_from_slice(data);
    }
}

pub(super) struct Card {
    pub(super) vga: Vga,
    pub(super) ram: Ram,
    /// Where the next command goes, for each channel
    put: [u32; 2],
    next: u32,
}

impl Card {
    pub(super) fn new() -> Self {
        let mut card = Self {
            vga: Vga::with_model(Model::Nv20),
            ram: Ram(vec![0; 0x10_0000]),
            put: [0; 2],
            next: FIRST,
        };
        // 4096 entries, 16 are searched
        card.write(0x2210, 3 << 16 | RAMHT >> 8);
        card.write(0x2214, 1 << 16 | RAMFC >> 8);
        card.write(0x40_0780, CONTEXTS >> 4);
        card.write(0x2504, 3);
        for register in [0x3200, 0x3220, 0x3250, 0x2500] {
            card.write(register, 1);
        }
        card.write(0x00_2140, u32::MAX);
        card.write(0x40_0140, u32::MAX);
        card.write(0x00_0140, 1);
        // The computer's memory from 0 and from 8_0000h, and all of the card's
        card.dma_object(PUSH_BUFFER, 2, 0, 0x7_FFFF);
        card.dma_object(SYSTEM, 2, 0x8_0000, 0x7_FFFF);
        card.dma_object(CARD, 0, 0, MEMORY_SIZE as u32 - 1);
        for channel in 0..2 {
            let context = RAMFC + channel * 64;
            card.instance(context, channel * 0x1_0000);
            card.instance(context + 4, channel * 0x1_0000);
            card.instance(context + 0xC, PUSH_BUFFER);
            card.instance(CONTEXTS + channel * 4, 0x3000 + channel * 0x400);
            card.name(channel, 0xBEEF_0001, CARD, 0);
            card.name(channel, 0xBEEF_0002, SYSTEM, 0);
        }
        card.put[1] = 0x1_0000;
        card
    }

    pub(super) fn read(&self, register: u32) -> u32 {
        u32::from_le_bytes([0, 1, 2, 3].map(|i| self.vga.nv_register_read(register + i)))
    }

    pub(super) fn write(&mut self, register: u32, v: u32) {
        for (address, byte) in (register..).zip(v.to_le_bytes()) {
            self.vga.nv_register_write(address, byte);
        }
        if self.vga.has_nv_commands() {
            self.vga.run_nv_commands(&mut self.ram);
        }
    }

    pub(super) fn instance(&mut self, offset: u32, v: u32) {
        self.write(0x70_0000 + offset, v);
    }

    pub(super) fn dma_object(&mut self, at: u32, target: u32, address: u32, limit: u32) {
        let at = at << 4;
        self.instance(at, 0x3002 | target << 16 | (address & 0xFFF) << 20);
        self.instance(at + 4, limit);
        self.instance(at + 8, address & !0xFFF | 2);
        self.instance(at + 12, address & !0xFFF | 2);
    }

    /// Put an object into the hash table
    pub(super) fn name(&mut self, channel: u32, handle: u32, instance: u32, engine: u32) {
        let mut hash = handle & 0xFFF ^ handle >> 12 & 0xFFF ^ handle >> 24 ^ channel << 8;
        while self.read(0x70_0004 + RAMHT + hash * 8) != 0 {
            hash = (hash + 1) & 0xFFF;
        }
        self.instance(RAMHT + hash * 8, handle);
        let context = 1 << 31 | channel << 24 | engine << 16 | instance;
        self.instance(RAMHT + hash * 8 + 4, context);
    }

    /// Make an object with its class as its handle, and bind it
    pub(super) fn object(&mut self, channel: u32, subchannel: u32, class: u32) {
        let at = self.next;
        self.next += 1;
        for i in 0..4 {
            self.instance((at << 4) + i * 4, if i == 0 { class } else { 0 });
        }
        self.name(channel, class, at, 1);
        self.push(channel, subchannel, 0, &[class]);
    }

    /// Give methods to a channel without telling the card
    pub(super) fn queue(&mut self, channel: u32, subchannel: u32, method: u32, values: &[u32]) {
        let header = (values.len() as u32) << 18 | subchannel << 13 | method;
        let put = &mut self.put[channel as usize];
        if *put as usize + values.len() * 4 > 0x7_0000 {
            // Go on from the start of the buffer. The card has taken all before.
            let jump = 1 << 29 | channel << 16;
            self.ram.write_memory((*put).into(), &jump.to_le_bytes());
            *put = channel << 16;
            self.kick(channel);
        }
        for v in std::iter::once(&header).chain(values) {
            let put = &mut self.put[channel as usize];
            self.ram.write_memory((*put).into(), &v.to_le_bytes());
            *put += 4;
        }
    }

    pub(super) fn kick(&mut self, channel: u32) {
        let put = self.put[channel as usize];
        self.write(0x80_0040 + (channel << 16), put);
    }

    pub(super) fn push(&mut self, channel: u32, subchannel: u32, method: u32, values: &[u32]) {
        self.queue(channel, subchannel, method, values);
        self.kick(channel);
    }

    /// A surface with 64 pixels in a line, from the start of the memory
    pub(super) fn surface(&mut self, format: u32, pitch: u32) {
        self.object(0, 0, 0x62);
        self.push(0, 0, 0x184, &[0xBEEF_0001, 0xBEEF_0001]);
        self.push(0, 0, 0x300, &[format, pitch << 16 | pitch, 0, 0]);
    }

    pub(super) fn pixel(&self, x: u32, y: u32) -> u32 {
        let at = y * 256 + x * 4;
        u32::from_le_bytes([0, 1, 2, 3].map(|i| self.vga.nv_memory_read(at + i)))
    }

    pub(super) fn pixels(&self, y: u32, xs: std::ops::Range<u32>) -> Vec<u32> {
        xs.map(|x| self.pixel(x, y)).collect()
    }

    /// No error of any part of the card
    pub(super) fn assert_fine(&self) {
        assert_eq!((self.read(0x2100), self.read(0x40_0100)), (0, 0));
        assert_eq!(self.read(0x2500) & self.read(0x3250) & 1, 1);
    }
}

#[test]
fn the_card_tells_what_it_is() {
    let mut card = Card::new();
    assert_eq!(card.read(0) >> 20 & 0x1FF, 0x20);
    assert_eq!(card.read(0x10_020C), 64 << 20);
    card.vga.set_nv_rom(&[0x55, 0xAA, 1, 2]);
    assert_eq!(card.read(0x30_0000), 0x0201_AA55);
    // The instance memory is the end of the memory.
    card.instance(0, 0x1234_5678);
    let at = MEMORY_SIZE as u32 - 64;
    assert_eq!(card.vga.nv_memory_read(at), 0x78);
}

/// Set a register of the CRT controller
fn crtc(vga: &mut Vga, index: u8, v: u8) {
    vga.io_write(vga.io_base() + 4, index);
    vga.io_write(vga.io_base() + 5, v);
}

/// Set a register in memory as a BIOS does in real mode
fn set_through_ports(vga: &mut Vga, register: u32, v: u32) {
    let base = vga.io_base();
    for (what, v) in [(3, register), (5, v)] {
        crtc(vga, 0x38, what);
        for (port, byte) in (base..).zip(v.to_le_bytes()) {
            vga.io_write(port, byte);
        }
    }
    assert_eq!(vga.io_read(base), v as u8);
    crtc(vga, 0x38, 0);
}

#[test]
fn debug_summary_reports_packed_mode_and_blanking() {
    assert!(Vga::new().nv20_debug_summary().is_none());
    let mut card = Card::new();
    card.vga.set_seq(1, 0x20);
    crtc(&mut card.vga, 0x28, 3);
    crtc(&mut card.vga, 0x13, 80);
    card.write(0x60_0800, 0x1234);

    let summary = card.vga.nv20_debug_summary().unwrap();
    assert!(summary.contains("Packed pixel depth: 32"));
    assert!(summary.contains("VGA sequencer SR01: 0x20"));
    assert!(summary.contains("Scanout start (dwords in packed mode): 0x0000048D"));
    assert!(summary.contains("Line offset (8-byte units in packed mode): 80"));
    assert!(summary.contains("PCRTC_START: 0x00001234"));
    // Repeated reads must not change the registers or interrupt state.
    assert_eq!(card.vga.nv20_debug_summary().unwrap(), summary);
    assert_eq!(card.read(0x60_0800), 0x1234);
}

#[test]
fn a_packed_mode_is_shown_with_its_cursor() {
    let mut card = Card::new();
    // 1024x768 with 32 bits, as the timing of the VESA has it
    let vga = &mut card.vga;
    for (i, v) in [
        (0, 163),
        (1, 127),
        (6, 0x24),
        (7, 0xFD),
        (9, 0x40),
        (0x10, 2),
    ] {
        vga.set_crtc(i, v);
    }
    vga.set_crtc(0x12, 0xFF);
    vga.set_seq(4, 0x0E);
    vga.set_attr(0x10, 1);
    vga.set_crtc(0x17, 0x43);
    // Lines of 4096 bytes
    for (i, v) in [(0x13, 0), (0x19, 2 << 5), (0x28, 3)] {
        crtc(vga, i, v);
    }
    set_through_ports(vga, 0x68_0508, pll_for(65_000_000));
    let vga = &mut card.vga;
    assert_eq!(vga.resolution(), (1024, 768));
    // 60 Hz
    let (line, _) = vga.line_ns();
    let hz = 1_000_000_000 / (line * vga.vertical_total() as u64);
    assert!((59..=61).contains(&hz), "{hz} Hz");

    card.write(0x60_0800, 4096);
    for (i, byte) in 0x0012_3456u32.to_le_bytes().into_iter().enumerate() {
        card.vga.nv_memory_write(4096 * 11 + 40 + i as u32, byte);
    }
    // A cursor of 64 pixels at 2 MB: one that covers, and one that lets half through
    for (at, v) in [(0x20_0000, 0xFFAA_BBCCu32), (0x20_0004, 0x8000_0000)] {
        for (i, byte) in v.to_le_bytes().into_iter().enumerate() {
            card.vga.nv_memory_write(at + i as u32, byte);
        }
    }
    card.write(0x60_0810, 0x0201_1100);
    card.write(0x68_0300, 10 << 16 | 9);
    for (register, v) in [(0x2F, 0), (0x30, 0x80 | 0x10), (0x31, 1)] {
        card.vga.nv_register_write(0x60_13D4, register);
        card.vga.nv_register_write(0x60_13D5, v);
    }
    let mut picture = Vec::new();
    assert_eq!(card.vga.render(&mut picture), (1024, 768));
    let row = &picture[10 * 1024..];
    assert_eq!(
        row[8..12],
        [0xFF00_0000, 0xFFAA_BBCC, 0xFF09_1A2B, 0xFF00_0000]
    );

    // Hidden in the CRT controller. The driver that comes with Windows XP does not use that:
    // it turns the cursor on with bit 0 here, and has the place in a register.
    card.vga.nv_register_write(0x60_13D5, 0);
    let mut shown = |card: &mut Card, config: u32| {
        card.write(0x60_0810, config);
        card.vga.render(&mut picture);
        picture[10 * 1024 + 9..][..2].to_vec()
    };
    let hidden = [0xFF00_0000, 0xFF12_3456];
    assert_eq!(shown(&mut card, 0x0401_1101), hidden, "no place yet");
    card.write(0x60_080C, 0x20_0000);
    assert_eq!(card.read(0x60_080C), 0x20_0000);
    assert_eq!(shown(&mut card, 0x0401_1100), hidden);
    let arrow = [0xFFAA_BBCC, 0xFF09_1A2B];
    assert_eq!(shown(&mut card, 0x0401_1101), arrow);
    assert_eq!(shown(&mut card, 0x0200_1101), arrow);
    // 16 bits: the first changes nothing but with its highest bit
    for (i, byte) in [0x1F, 0x80, 0, 0].into_iter().enumerate() {
        card.vga.nv_memory_write(0x20_0000 + i as u32, byte);
    }
    assert_eq!(shown(&mut card, 0x0200_0101), [0xFF00_00FF, 0xFF12_3456]);
    card.write(0x60_0810, 0);

    // The end of the picture raises an interrupt.
    card.write(0x60_0100, 1);
    card.write(0x60_0140, 1);
    assert!(!card.vga.nv_interrupt());
    card.vga.advance(17_000_000);
    assert!(card.vga.nv_interrupt());
    assert_eq!(card.read(0x100), 1 << 24);
    card.write(0x60_0100, 1);
    assert!(!card.vga.nv_interrupt());

    // The first lines of the next picture have passed. A new start is for the rest of it
    // if the card is set so, and else for the picture that comes after it.
    card.vga.nv_memory_write(4096 * 700, 0xFF);
    for (config, start, place) in [(2, 0, 700), (1, 4096, 700), (1, 4096, 699)] {
        card.write(0x60_0804, config);
        card.write(0x60_0800, start);
        card.vga.advance(16_700_000);
        card.vga.picture(&mut picture);
        let rows = picture.chunks(1024);
        let found: Vec<_> = rows
            .enumerate()
            .filter(|(_, row)| row[0] == 0xFF00_00FF)
            .collect();
        assert_eq!(found.iter().map(|(y, _)| *y).collect::<Vec<_>>(), [place]);
    }
}

#[test]
fn high_colors_go_through_the_palette_if_it_is_on() {
    let mut card = Card::new();
    let vga = &mut card.vga;
    vga.set_crtc(1, 79);
    vga.set_crtc(0x12, 9);
    vga.set_crtc(0x17, 0x43);
    for (i, v) in [(0x13, 160), (0x28, 2)] {
        crtc(vga, i, v);
    }
    set_through_ports(vga, 0x68_0600, 1 << 12);
    let vga = &mut card.vga;
    vga.nv_memory_write(0, 0x00);
    vga.nv_memory_write(1, 0xF8);
    let first = |vga: &Vga| {
        let mut picture = Vec::new();
        vga.render(&mut picture);
        picture[0]
    };
    assert_eq!(first(vga), 0xFFFF_0000);
    card.write(0x68_0600, 0x0010_1130);
    card.vga.set_dac_entry(255, 0x81, 0, 0);
    assert_eq!(first(&card.vga), 0xFF81_0000);
}

#[test]
fn the_timer_raises_an_alarm() {
    let mut card = Card::new();
    card.write(0x9140, 1);
    card.write(0x9410, 2);
    card.write(0x9400, 0x1000);
    card.write(0x9420, 0x2000);
    card.vga.advance(0xFE0);
    assert_eq!((card.read(0x9410), card.read(0x9400)), (2, 0x1FE0));
    assert!(!card.vga.nv_interrupt());
    card.vga.advance(0x40);
    assert!(card.vga.nv_interrupt());
    card.write(0x9100, 1);
    assert!(!card.vga.nv_interrupt());
}

#[test]
fn rectangles_blits_and_raster_operations() {
    let mut card = Card::new();
    card.surface(0xA, 256);
    card.object(0, 1, 0x4A);
    card.push(0, 1, 0x198, &[0x62]);
    card.push(0, 1, 0x2FC, &[3, 3]);
    // X and width are in the upper half here.
    card.push(0, 1, 0x3FC, &[0x0011_2233, 4 << 16 | 2, 8 << 16 | 3]);
    let filled = 0xFF11_2233;
    assert_eq!(card.pixels(2, 3..5), [0, filled]);
    assert_eq!(card.pixels(4, 11..13), [filled, 0]);
    assert_eq!(card.pixel(4, 5), 0);
    // The clip of the second kind
    card.push(0, 1, 0x5F4, &[2 << 16 | 21, 4 << 16 | 23, 0xFF]);
    card.push(0, 1, 0x600, &[20, 10 << 16 | 40]);
    assert_eq!(card.pixels(2, 20..24), [0, 0xFF00_00FF, 0xFF00_00FF, 0]);
    assert_eq!(card.pixel(21, 1), 0);

    // A copy that covers a part of itself, down and to the right
    card.object(0, 2, 0x9F);
    card.push(0, 2, 0x19C, &[0x62]);
    card.push(0, 2, 0x2FC, &[3, 2 << 16 | 4, 3 << 16 | 5, 3 << 16 | 8]);
    assert_eq!(
        card.pixels(5, 4..14),
        [vec![0], vec![filled; 8], vec![0]].concat()
    );

    // Invert what is there
    card.object(0, 3, 0x43);
    card.push(0, 3, 0x300, &[0x55]);
    card.push(0, 1, 0x2FC, &[1]);
    card.push(0, 1, 0x3FC, &[0, 4 << 16 | 2, 1 << 16 | 1]);
    assert_eq!(card.pixels(2, 4..6), [!filled, filled]);
    card.assert_fine();
}

#[test]
fn a_pattern_and_a_color_key() {
    let mut card = Card::new();
    card.surface(0xA, 256);
    card.object(0, 1, 0x44);
    // Colors with 32 bits, bitmap with the first pixel in bit 0
    card.push(
        0,
        1,
        0x300,
        &[3, 2, 0, 1, 0xFF00_0000, 0xFFFF_FFFF, 0x0000_0201, 0],
    );
    card.object(0, 2, 0x43);
    card.push(0, 2, 0x300, &[0xF0]);
    card.object(0, 3, 0x4A);
    card.push(0, 3, 0x2FC, &[1, 3]);
    card.push(0, 3, 0x3FC, &[0, 0, 10 << 16 | 2]);
    let (black, white) = (0xFF00_0000, 0xFFFF_FFFF);
    assert_eq!(card.pixels(0, 0..3), [white, black, black]);
    assert_eq!(card.pixels(1, 0..3), [black, white, black]);
    assert_eq!(card.pixel(8, 0), white);

    card.object(0, 4, 0x57);
    card.push(0, 4, 0x300, &[3, 0xFF00_0000]);
    card.object(0, 5, 0x9F);
    card.push(0, 5, 0x184, &[0x57]);
    card.push(0, 5, 0x2FC, &[3, 0, 20 << 16, 1 << 16 | 3]);
    // Black is left out.
    assert_eq!(card.pixels(20, 0..3), [white, 0, 0]);
    card.assert_fine();
}

#[test]
fn a_pattern_without_a_format_has_32_bits() {
    // As the driver for OpenGL in Mesa sets it
    let mut card = Card::new();
    card.object(0, 1, 0x44);
    card.push(0, 1, 0x304, &[2, 0, 1]);
    card.push(0, 1, 0x310, &[0, 0xFF12_3456, !0, !0]);
    card.surface(0xA, 256);
    card.object(0, 2, 0x43);
    card.push(0, 2, 0x300, &[0xF0]);
    card.object(0, 3, 0x4A);
    card.push(0, 3, 0x2FC, &[1, 3]);
    card.push(0, 3, 0x3FC, &[0, 0, 2 << 16 | 1]);
    assert_eq!(card.pixels(0, 0..3), [0xFF12_3456, 0xFF12_3456, 0]);
    card.assert_fine();
}

#[test]
fn bitmaps_have_their_first_pixel_in_the_highest_bit() {
    let mut card = Card::new();
    card.surface(0xA, 256);
    card.object(0, 1, 0x4A);
    card.push(0, 1, 0x2FC, &[3, 3, 1]);
    let all = 64 << 16 | 64;
    let size = 2 << 16 | 8;
    card.push(
        0,
        1,
        0xBE4,
        &[0, all, 0x111111, 0x222222, size, size, 1 << 16 | 2],
    );
    card.push(0, 1, 0xC00, &[0x01 << 8 | 0xA0]);
    let (a, b) = (0xFF11_1111, 0xFF22_2222);
    assert_eq!(card.pixels(1, 1..11), [0, b, a, b, a, a, a, a, a, 0]);
    assert_eq!(card.pixels(2, 8..11), [a, b, 0]);
    // Without a background
    card.push(0, 1, 0x7EC, &[0, all, 0x333333, size, 5 << 16 | 2]);
    card.push(0, 1, 0x800, &[0x41]);
    assert_eq!(card.pixels(5, 2..5), [0, 0xFF33_3333, 0]);
    // The XP driver sets the clip rectangle through the object for rectangles, and size and
    // place through the one with a background.
    card.push(0, 1, 0x5F4, &[7 << 16, all]);
    card.push(0, 1, 0x7F4, &[0x444444]);
    card.push(0, 1, 0xBF4, &[size, 2 << 16 | 2, 6 << 16 | 2]);
    card.push(0, 1, 0x800, &[0xE0 << 8 | 0xE0]);
    assert_eq!(card.pixels(6, 2..5), [0; 3]);
    assert_eq!(card.pixels(7, 2..5), [0xFF44_4444, 0xFF44_4444, 0]);
    card.assert_fine();
}

#[test]
fn lines_and_triangles() {
    let mut card = Card::new();
    card.surface(0xA, 256);
    card.object(0, 1, 0x5C);
    card.push(0, 1, 0x2FC, &[3, 3, 0xFFFFFF]);
    card.push(0, 1, 0x400, &[1 << 16 | 1, 3 << 16 | 5]);
    let on = u32::MAX;
    assert_eq!(card.pixels(1, 0..4), [0, on, on, 0]);
    assert_eq!(card.pixels(2, 1..6), [0, 0, on, on, 0]);
    // Not the last pixel
    assert_eq!(card.pixels(3, 3..6), [0, 0, 0]);
    card.object(0, 2, 0x5D);
    card.push(0, 2, 0x2FC, &[3, 3, 0xFFFFFF]);
    card.push(0, 2, 0x310, &[10 << 16 | 10, 10 << 16 | 14, 14 << 16 | 10]);
    let shown: Vec<_> = (9..15)
        .map(|y| card.pixels(y, 9..16).iter().filter(|v| **v == on).count())
        .collect();
    // The middle of the pixels on the long edge is on the edge itself.
    assert_eq!(shown, [0, 3, 2, 1, 0, 0]);
    card.assert_fine();
}

#[test]
fn pictures_from_the_processor() {
    let mut card = Card::new();
    card.surface(4, 256);
    card.object(0, 1, 0x8A);
    // 32 bits in, 16 bits out, two of three pixels shown
    card.push(0, 1, 0x2FC, &[3, 5, 1 << 16 | 1, 2 << 16 | 2, 2 << 16 | 3]);
    card.push(
        0,
        1,
        0x400,
        &[0xFF0000, 0x00FF00, 0x0000FF, 0xFFFFFF, 0, 0xFFFFFF],
    );
    let pixel = |x: u32, y: u32| card.pixel(x / 2, y) >> (x % 2 * 16) & 0xFFFF;
    assert_eq!([0, 1, 2, 3].map(|x| pixel(x, 1)), [0, 0xF800, 0x07E0, 0]);
    assert_eq!([0, 1, 2, 3].map(|x| pixel(x, 2)), [0, 0xFFFF, 0, 0]);
    card.assert_fine();
}

/// Windows XP gives the smooth edges of its text like this.
#[test]
fn pictures_with_four_bits_begin_with_the_upper_ones() {
    let mut card = Card::new();
    card.surface(0xA, 256);
    for i in 0..16u32 {
        let color = 0xFF00_0000 | i;
        card.ram
            .write_memory(0x8_0000 + i as u64 * 4, &color.to_le_bytes());
    }
    card.object(0, 1, 0x64);
    card.push(0, 1, 0x184, &[0xBEEF_0002]);
    // A plain copy with 32 bits, four bits for each pixel, and the table at 0
    card.push(0, 1, 0x3E4, &[3, 4, 1, 0, 0, 1 << 16 | 8, 1 << 16 | 8]);
    card.push(0, 1, 0x400, &[0x7856_3412]);
    let colors: Vec<u32> = (1..=8).map(|i| 0xFF00_0000 | i).collect();
    assert_eq!(card.pixels(0, 0..8), colors);
    card.assert_fine();
}

#[test]
fn a_picture_from_memory_is_scaled() {
    let mut card = Card::new();
    card.surface(0xA, 256);
    for (i, v) in [0xFF00_0000u32, 0xFF40_8000].into_iter().enumerate() {
        card.ram
            .write_memory(0x8_0000 + i as u64 * 4, &v.to_le_bytes());
    }
    card.object(0, 1, 0x89);
    card.push(0, 1, 0x184, &[0xBEEF_0002]);
    card.push(0, 1, 0x198, &[0x62]);
    let all = 64 << 16 | 64;
    let picture = |smooth: u32, x: u32| {
        // Twice as wide and high
        let half = 1 << 19;
        let size = 2 << 16 | 4;
        vec![3, 3, 0, all, x, size, half, half, smooth, x, size]
    };
    let mut draw = |smooth: u32, x: u32| {
        let p = picture(smooth, x);
        card.push(0, 1, 0x300, &p[..8]);
        card.push(
            0,
            1,
            0x400,
            &[1 << 16 | 2, smooth << 24 | 2 << 16 | 8, 0, 0],
        );
        card.pixels(1, x..x + 4)
    };
    let (a, b) = (0xFF00_0000, 0xFF40_8000);
    assert_eq!(draw(0, 0), [a, a, b, b]);
    assert_eq!(draw(1, 8), [a, 0xFF10_2000, 0xFF30_6000, b]);
    card.assert_fine();
}

#[test]
fn copies_between_memories_and_their_notifiers() {
    let mut card = Card::new();
    let text: Vec<u8> = (1..=32).collect();
    card.ram.write_memory(0x8_0100, &text);
    card.object(0, 0, 0x39);
    card.push(0, 0, 0x180, &[0xBEEF_0002, 0xBEEF_0002, 0xBEEF_0001]);
    card.ram.write_memory(0x8_000C, &[0xFF; 4]);
    card.ram.write_memory(0x8_001C, &[0xFF; 4]);
    // An interrupt when it is done
    card.push(0, 0, 0x104, &[1]);
    card.push(0, 0, 0x30C, &[0x100, 0x2000, 16, 64, 8, 2, 0x101, 0]);
    let byte = |at: u32| card.vga.nv_memory_read(at);
    assert_eq!([0x1FFF, 0x2000, 0x2007, 0x2008].map(byte), [0, 1, 8, 0]);
    assert_eq!([0x2040, 0x2047].map(byte), [17, 24]);
    assert_eq!(card.ram.0[0x8_000C..][..4], [0; 4]);
    assert_eq!(card.ram.0[0x8_001C..][..4], [0; 4]);
    // Its reason is that the program has asked for it. The driver finds the object with
    // where it is, which is the first one of the test.
    assert_eq!((card.read(0x40_0100), card.read(0x40_0108)), (1, 1));
    assert_eq!((card.read(0x40_0704), card.read(0x40_0708)), (0x30C, 0x100));
    assert_eq!(card.read(0x40_014C) & 0xFF, 0x39);
    assert_eq!(card.read(0x40_0150) >> 16, SYSTEM);
    assert_eq!((card.read(0x40_0158), card.read(0x40_01C0)), (FIRST, FIRST));
    assert_eq!(card.read(0x100), 1 << 12);
    card.write(0x40_0100, 1);
    assert_eq!(card.read(0x40_0108), 0);
    // There is a notification, and the program waits for it. The driver clears the first.
    assert_eq!(card.read(0x40_0718), 1 << 20 | 1 << 16);
    card.write(0x40_0718, 1 << 20);
    assert_eq!(card.read(0x40_0718), 1 << 20);
    card.assert_fine();
    // Another object has the subchannel for a while. The XP driver does that.
    card.object(0, 0, 0x62);
    card.push(0, 0, 0x184, &[0xBEEF_0001, 0xBEEF_0001]);
    card.push(0, 0, 0, &[0x39]);
    card.push(0, 0, 0x30C, &[0x100, 0x3000, 16, 64, 8, 1, 0x101, 0]);
    assert_eq!(
        [0x3000, 0x3007].map(|at| card.vga.nv_memory_read(at)),
        [1, 8]
    );
    card.assert_fine();
    // Beyond the end of the object
    card.push(0, 0, 0x30C, &[0x7_FFFF, 0, 16, 64, 8, 2, 0x101, 0]);
    assert_eq!((card.read(0x40_0100), card.read(0x40_0108)), (1 << 20, 4));
}

#[test]
fn jumps_and_a_call_in_the_push_buffer() {
    let mut card = Card::new();
    let write = |card: &mut Card, at: u32, words: &[u32]| {
        for (i, v) in words.iter().enumerate() {
            card.ram
                .write_memory(u64::from(at + i as u32 * 4), &v.to_le_bytes());
        }
    };
    let reference = |v: u32| [1 << 18 | 0x50, v];
    write(&mut card, 0, &[0x2000_0100]);
    write(&mut card, 0x100, &[0x200 | 2, 0x300 | 1]);
    write(&mut card, 0x200, &[reference(7), [0x2_0000, 0]].concat());
    write(&mut card, 0x300, &[0]);
    card.write(0x80_0040, 0x304);
    assert_eq!((card.read(0x80_0044), card.read(0x80_0048)), (0x304, 7));
    card.assert_fine();
    // Not a command
    write(&mut card, 0x304, &[0xE000_0000]);
    card.write(0x80_0040, 0x308);
    assert_eq!(card.read(0x2100), 1 << 12);
    assert_eq!(card.read(0x3228) >> 29, 4);
    assert!(card.vga.nv_interrupt());
}

#[test]
fn a_channel_waits_for_a_semaphore_of_another() {
    let mut card = Card::new();
    for channel in 0..2 {
        card.push(channel, 0, 0x60, &[0xBEEF_0002, 0x40]);
    }
    card.push(0, 0, 0x68, &[5]);
    card.push(0, 0, 0x50, &[1]);
    assert_eq!(card.read(0x80_0048), 0);
    // The context of the other, and its own reference counter
    card.push(1, 0, 0x50, &[2]);
    assert_eq!(card.read(0x81_0048), 2);
    assert_eq!(card.read(0x80_0048), 0);
    card.push(1, 0, 0x6C, &[5]);
    assert_eq!(card.ram.0[0x8_0040], 5);
    assert_eq!(card.read(0x80_0048), 1);
    card.assert_fine();
}

/// The XP driver turns the graphics engine off and on after an error, and goes on with the
/// channels that it has.
#[test]
fn channels_live_on_when_the_engine_has_been_off() {
    let mut card = Card::new();
    for channel in 0..2 {
        card.object(channel, 0, 0x39);
        card.push(channel, 0, 0x180, &[0xBEEF_0002]);
    }
    // Both have been saved, and the first one is in the engine.
    card.push(0, 0, 0x100, &[0]);
    card.push(1, 0, 0x100, &[0]);
    card.push(0, 0, 0x100, &[0]);
    card.write(0x200, !(1 << 12));
    card.write(0x200, !0);
    card.write(0x40_0780, CONTEXTS >> 4);
    for channel in [1, 0] {
        card.ram.write_memory(0x8_000C, &[0xFF; 4]);
        card.push(channel, 0, 0x104, &[0]);
        card.push(channel, 0, 0x100, &[0]);
        assert_eq!(card.ram.0[0x8_000C..][..4], [0; 4]);
        card.assert_fine();
    }
    // A new channel has nothing from an old one with its number.
    card.push(0, 0, 0x100, &[0]);
    card.instance(0x3_4004, 0);
    card.push(1, 0, 0x104, &[0]);
    card.push(1, 0, 0x100, &[0]);
    assert_eq!(card.read(0x40_0100), 1 << 20);
}

/// The Linux driver takes a channel away and turns off the pusher, but never turns it
/// on again.
#[test]
fn a_switch_to_a_channel_turns_the_pusher_on() {
    let mut card = Card::new();
    card.write(0x2500, 0);
    card.write(0x3200, 0);
    card.write(0x3204, 31);
    card.write(0x3220, 0);
    card.write(0x3200, 1);
    card.write(0x2500, 1);
    card.push(0, 0, 0x50, &[42]);
    assert_eq!(card.read(0x3220) & 1, 1);
    assert_eq!(card.read(0x80_0048), 42);
}

#[test]
fn channels_have_their_own_drawing_state() {
    let mut card = Card::new();
    card.surface(0xA, 256);
    card.object(0, 1, 0x4A);
    card.push(0, 1, 0x2FC, &[3, 3]);
    // The other channel has no surface.
    card.object(1, 1, 0x43);
    card.push(1, 1, 0x300, &[0xCC]);
    card.push(0, 1, 0x3FC, &[0x55, 0, 1 << 16 | 1]);
    assert_eq!(card.pixel(0, 0), 0xFF00_0055);
    assert_eq!(card.read(0x40_0148) >> 24, 0);
    card.assert_fine();
}

#[test]
fn the_driver_carries_out_software_methods() {
    let mut card = Card::new();
    card.name(0, 0x506E, 0, 0);
    card.push(0, 3, 0, &[0x506E]);
    // The driver takes the method out of the cache.
    let skip = |card: &mut Card| {
        let get = card.read(0x3270);
        assert_eq!(card.read(0x2100), 1);
        let entry = 0x3800 + get * 2;
        let method = (card.read(entry), card.read(entry + 4));
        card.write(0x2100, 1);
        card.write(0x3270, get + 4);
        card.write(0x3250, 1);
        method
    };
    assert_eq!(card.read(0x3250) & 0x100, 0x100);
    assert_eq!(skip(&mut card), (3 << 13, 0x506E));
    card.push(0, 3, 0x500, &[42]);
    card.push(0, 3, 0x50, &[9]);
    assert_eq!(card.read(0x80_0048), 0);
    assert_eq!(skip(&mut card), (3 << 13 | 0x500, 42));
    assert_eq!(card.read(0x80_0048), 9);
    // An unknown object
    card.push(0, 4, 0, &[0x1234]);
    assert_eq!(card.read(0x3250) & 0x10, 0x10);
}

#[test]
fn a_program_waits_for_the_next_picture() {
    let mut card = Card::new();
    card.surface(0xA, 256);
    card.object(0, 1, 0x9F);
    card.push(0, 1, 0x120, &[0, 0, 2]);
    card.push(0, 1, 0x130, &[0]);
    card.push(0, 1, 0x50, &[3]);
    assert_eq!(card.read(0x80_0048), 0);
    card.write(0x40_071C, 2);
    assert_eq!(card.read(0x80_0048), 3);
}

#[test]
fn dma_instance_loads_control_and_limit_before_the_first_command() {
    let mut card = Card::new();
    card.write(0x3220, 0);
    card.write(0x3204, 31);
    assert_eq!(card.read(0x3230), 0);
    card.write(0x322C, 0);
    assert_eq!(card.read(0x3230), 1 << 31);
    card.write(0x3230, 0);
    assert_eq!(card.read(0x3230), 1 << 31);
    card.dma_object(SYSTEM, 2, 0x8_0ABC, 0x1234);
    card.write(0x322C, SYSTEM);
    assert_eq!(card.read(0x3230), 0x8002_3ABC);
    assert_eq!(card.read(0x3234), 0x1234);
    // Rewrite the same object. Invalidating the cached copy must reload
    // the new fields, not just set VALID on the old control word.
    card.dma_object(SYSTEM, 3, 0x100, 0x4567);
    assert_eq!(card.read(0x3234), 0x1234);
    card.write(0x3230, card.read(0x3230) & !(1 << 31));
    assert_eq!(card.read(0x3230), 0x8003_3100);
    assert_eq!(card.read(0x3234), 0x4567);
    assert_eq!(card.read(0x3244), 0);
    assert_eq!(card.read(0x2100), 0);
}

#[test]
fn channel_switch_reloads_the_dma_descriptor() {
    let mut card = Card::new();
    card.dma_object(SYSTEM, 3, 0, 0x3_FFFF);
    card.instance(RAMFC + 64 + 0xC, SYSTEM);
    card.push(0, 0, 0x50, &[1]);
    assert_eq!(card.read(0x3230), 0x8002_3000);
    assert_eq!(card.read(0x3234), 0x7_FFFF);
    card.push(1, 0, 0x50, &[2]);
    assert_eq!(card.read(0x3230), 0x8003_3000);
    assert_eq!(card.read(0x3234), 0x3_FFFF);
}

/// The XP driver waits for this bit before it takes the drawing engine for itself.
#[test]
fn the_pusher_says_that_its_buffer_is_empty() {
    let mut card = Card::new();
    for v in [0, 1] {
        card.write(0x3220, v);
        assert_eq!(card.read(0x3220), v | 1 << 8);
    }
}

#[test]
fn auxiliary_ddc_releases_the_clock_without_a_monitor() {
    let mut card = Card::new();
    for (drive, expected) in [(0x21, 4), (0x11, 8), (1, 0), (0x31, 12), (0, 12)] {
        card.vga.nv_register_write(0x60_13D4, 0x37);
        card.vga.nv_register_write(0x60_13D5, drive);
        card.vga.nv_register_write(0x60_13D4, 0x36);
        card.vga.nv_register_write(0x60_13D5, !expected);
        assert_eq!(card.vga.nv_register_read(0x60_13D5), expected);
    }
}

#[test]
fn the_monitor_answers_on_the_ddc_lines() {
    let mut card = Card::new();
    let mut lines = |clock: bool, data: bool| {
        card.vga.nv_register_write(0x60_13D4, 0x3F);
        let v = (clock as u8) << 5 | (data as u8) << 4 | 1;
        card.vga.nv_register_write(0x60_13D5, v);
        card.vga.nv_register_write(0x60_13D4, 0x3E);
        card.vga.nv_register_read(0x60_13D5) & 8 != 0
    };
    lines(true, true);
    lines(true, false);
    for bit in (0..8).rev() {
        let bit = 0xA0 >> bit & 1 != 0;
        lines(false, bit);
        lines(true, bit);
    }
    lines(false, true);
    assert!(!lines(true, true), "the monitor acknowledges its address");
}

#[test]
fn swizzled_positions() {
    // X is first, and the rest of the longer side is above
    assert_eq!(two_d::swizzle(3, 0, (3, 1)), 0b101);
    assert_eq!(two_d::swizzle(0, 1, (3, 1)), 0b010);
    assert_eq!(two_d::swizzle(4, 0, (3, 1)), 0b1000);
}

#[test]
fn the_state_survives_saving() {
    let mut card = Card::new();
    card.surface(0xA, 256);
    card.object(0, 1, 0x4A);
    card.push(0, 1, 0x2FC, &[3, 3, 0]);
    // Only the parts of the card: the memory is that of any VGA.
    let nv = card.vga.nv.as_ref().unwrap();
    let saved = serde_json::to_string(nv).unwrap();
    card.vga.nv = Some(serde_json::from_str(&saved).unwrap());
    card.push(0, 1, 0x3FC, &[0x55, 0, 1 << 16 | 1]);
    assert_eq!(card.pixel(0, 0), 0xFF00_0055);
}
