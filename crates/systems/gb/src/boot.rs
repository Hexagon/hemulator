//! State of the hardware when the boot ROM starts the game
//!
//! It is set directly when there is no boot ROM.

use crate::bus::Bus;
use crate::Model;
use emu_core::cpu_lr35902::Registers;

/// Values for the registers, which the CPU could write too
const REGISTERS: [(u8, u8); 14] = [
    (0x26, 0x80), // Sound on
    (0x10, 0x80),
    (0x11, 0x80),
    (0x12, 0xF3),
    (0x13, 0xC1),
    (0x14, 0x87),
    (0x24, 0x77),
    (0x25, 0xF3),
    (0x40, 0x91), // Display on
    (0x47, 0xFC),
    (0x48, 0xFF),
    (0x49, 0xFF),
    (0x00, 0x00),
    (0x0F, 0x01),
];

/// Clocks of the divider at the start of the game
const DIVIDER_DMG: u16 = 0xABC8;
const DIVIDER_CGB: u16 = 0x1E98;
const DIVIDER_CGB_OLD_GAME: u16 = 0x2674;

/// Shades of the first Game Boy as colours, for games without colours on a Game
/// Boy Color. The boot ROM has nicer ones.
const GRAYS: [u16; 4] = [0x7FFF, 0x56B5, 0x294A, 0x0000];

/// Skip the boot ROM. Returns the registers of the CPU.
pub fn start(bus: &mut Bus) -> Registers {
    let Some(cartridge) = &bus.cartridge else {
        return Registers::default();
    };
    let is_color = cartridge.color_flag() & 0x80 != 0;
    let logo = cartridge.logo().to_vec();
    let checksum = cartridge.header_checksum();
    let title_sum = cartridge.title_sum();

    let mut regs = Registers {
        sp: 0xFFFE,
        pc: 0x0100,
        ..Registers::default()
    };
    if bus.model == Model::Cgb {
        bus.set_color(is_color);
        regs.set_af(0x1180);
        if is_color {
            regs.set_de(0xFF56);
            regs.set_hl(0x000D);
            // The palettes were faded to white from the first byte to the last, so
            // the address is 0 again and still counts up. Jurassic Boy 2 needs it.
            bus.set_register(0x68, 0x80);
        } else {
            regs.set_bc((title_sum as u16) << 8);
            regs.set_de(0x0008);
            regs.set_hl(0x007C);
            set_grays(bus);
        }
        bus.timer.counter = if is_color {
            DIVIDER_CGB
        } else {
            DIVIDER_CGB_OLD_GAME
        };
    } else {
        // The last operation was a subtraction from the checksum.
        regs.set_af(if checksum == 0 { 0x0180 } else { 0x01B0 });
        regs.set_bc(0x0013);
        regs.set_de(0x00D8);
        regs.set_hl(0x014D);
        bus.timer.counter = DIVIDER_DMG;
        draw_logo(bus, &logo);
    }
    for (register, val) in REGISTERS {
        if bus.model == Model::Cgb && matches!(register, 0x48 | 0x49) {
            continue;
        }
        bus.set_register(register, val);
    }
    // The tone of the start has faded away, but its channel is still active.
    for _ in 0..8 * 3 * 16 {
        bus.apu.clock_sequencer();
    }
    if bus.model == Model::Cgb {
        bus.set_register(0x00, 0x30);
        bus.ppu.set_position(144, 164);
    } else {
        bus.ppu.set_position(153, 400);
    }
    regs
}

/// Write the logo of the cartridge to VRAM, twice as large as in the header.
fn draw_logo(bus: &mut Bus, logo: &[u8]) {
    let nibbles = logo.iter().flat_map(|byte| [byte >> 4, byte & 15]);
    for (n, nibble) in nibbles.enumerate() {
        let line = (0..4).fold(0, |line, bit| {
            line | ((nibble >> bit & 1) * (3 << (2 * bit)))
        });
        let place = 0x10 + n * 4;
        bus.ppu.vram[place] = line;
        bus.ppu.vram[place + 2] = line;
    }
    for n in 0..12 {
        bus.ppu.vram[0x1904 + n] = n as u8 + 1;
        bus.ppu.vram[0x1924 + n] = n as u8 + 13;
    }
}

fn set_grays(bus: &mut Bus) {
    for (index, data, palettes) in [(0x68, 0x69, 1), (0x6A, 0x6B, 2)] {
        bus.set_register(index, 0x80);
        for _ in 0..palettes {
            for byte in GRAYS.iter().flat_map(|color| color.to_le_bytes()) {
                bus.set_register(data, byte);
            }
        }
    }
}
