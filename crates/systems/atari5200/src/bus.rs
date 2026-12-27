//! Atari 5200 memory map. The timing is in [`emu_core::atari8::machine`].
//!
//! ```text
//! $0000-$3FFF  16 KB RAM
//! $4000-$BFFF  Cartridge
//! $C000-$CFFF  GTIA (32 registers, mirrored)
//! $D400-$D4FF  ANTIC (16 registers, mirrored)
//! $E800-$EFFF  POKEY (16 registers, mirrored)
//! $F000-$FFFF  BIOS (2 KB, mirrored)
//! ```

use emu_core::apu::pokey::KeyMatrix;
use emu_core::apu::Pokey;
use emu_core::atari8::machine::{self, Board, Chips};
use serde::{Deserialize, Serialize};

use crate::cartridge::Cartridge;
use crate::controller::Controller;

const RAM_SIZE: usize = 0x4000;
pub const BIOS_SIZE: usize = 0x800;

/// Built-in OS: Altirra's 5200 OS ROM replacement (see `assets/README.md`)
const BUILT_IN_BIOS: &[u8; BIOS_SIZE] = include_bytes!("../assets/altirra_5200_os.rom");

pub type Hardware = machine::Hardware<Console>;
pub type Atari5200Bus = machine::Bus<Console>;

/// Memory, cartridge and controllers
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Console {
    pub cartridge: Option<Cartridge>,
    #[serde(with = "emu_core::serde_state::blob")]
    pub ram: Vec<u8>,
    #[serde(skip)]
    bios: Vec<u8>,
    #[serde(skip)]
    pub controllers: [Controller; 4],
}

/// The console without a cartridge
pub fn hardware() -> Hardware {
    let console = Console {
        cartridge: None,
        ram: vec![0; RAM_SIZE],
        bios: BUILT_IN_BIOS.to_vec(),
        controllers: Default::default(),
    };
    Hardware::new(Chips::new(Pokey::default()), console)
}

/// Power cycle: the only reset the console has.
pub fn reset(hardware: &mut Hardware) {
    hardware.power_on();
    let console = &mut hardware.board;
    console.ram.fill(0);
    if let Some(cartridge) = &mut console.cartridge {
        cartridge.reset();
    }
    console.update_inputs(&mut hardware.chips);
}

/// Continue from a saved state, keeping the mounted media.
pub fn restore(hardware: &mut Hardware, state: Hardware) {
    let old = std::mem::replace(hardware, state).board;
    let console = &mut hardware.board;
    console.bios = old.bios;
    console.controllers = old.controllers;
    if let (Some(new), Some(mut old)) = (&mut console.cartridge, old.cartridge) {
        new.restore_rom(&mut old);
    }
    console.update_inputs(&mut hardware.chips);
}

/// Set the buttons and the stick of the controller that is in a port.
pub fn set_controller(hardware: &mut Hardware, port: usize, mut controller: Controller) {
    if let Some(slot) = hardware.board.controllers.get_mut(port) {
        controller.kind = slot.kind;
        if *slot != controller {
            *slot = controller;
            hardware.board.update_inputs(&mut hardware.chips);
        }
    }
}

impl Console {
    /// Connect the controllers to the chips. CONSOL selects the controller
    /// whose keypad and top button POKEY sees, and powers the sticks.
    fn update_inputs(&mut self, chips: &mut Chips) {
        let output = chips.gtia.console_output();
        let powered = output & 0x04 != 0;
        for (i, c) in self.controllers.iter().enumerate() {
            chips.gtia.set_trigger(i, c.fire);
            let (x, y) = c.counts(powered);
            chips.pokey.set_pot(2 * i, x);
            chips.pokey.set_pot(2 * i + 1, y);
        }
        let selected = &self.controllers[output as usize & 3];
        let top = selected.top_fire;
        chips.pokey.set_keys(KeyMatrix {
            keys: selected.key_matrix(),
            control: top,
            shift: top,
            brk: top,
        });
    }

    /// Use a BIOS image, or the built-in one.
    pub fn set_bios(&mut self, image: Option<&[u8]>) {
        self.bios = image.unwrap_or(BUILT_IN_BIOS).to_vec();
    }
}

impl Board for Console {
    fn peek(&self, chips: &Chips, addr: u16) -> u8 {
        match addr {
            0x0000..=0x3FFF => self.ram[addr as usize],
            0x4000..=0xBFFF => self
                .cartridge
                .as_ref()
                .and_then(|c| c.read(addr))
                .unwrap_or(0xFF),
            0xC000..=0xCFFF => chips.gtia.read(addr),
            0xD400..=0xD4FF => chips.antic.read(addr),
            0xE800..=0xEFFF => chips.pokey.read(addr as u8),
            0xF000..=0xFFFF => self.bios[addr as usize & (BIOS_SIZE - 1)],
            _ => 0xFF,
        }
    }

    fn read(&mut self, chips: &mut Chips, addr: u16) -> u8 {
        let val = self.peek(chips, addr);
        if let (0x4000..=0xBFFF, Some(cartridge)) = (addr, &mut self.cartridge) {
            cartridge.access(addr);
        }
        val
    }

    fn write(&mut self, chips: &mut Chips, addr: u16, val: u8) {
        match addr {
            0x0000..=0x3FFF => self.ram[addr as usize] = val,
            0x4000..=0xBFFF => {
                if let Some(cartridge) = &mut self.cartridge {
                    cartridge.access(addr);
                }
            }
            0xC000..=0xCFFF => {
                chips.gtia.write(addr, val);
                if addr & 0x1F == 0x1F {
                    self.update_inputs(chips);
                }
            }
            0xD400..=0xD4FF => chips.write_antic(addr, val),
            0xE800..=0xEFFF => chips.pokey.write(addr as u8, val),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::{ControllerKind, UNPOWERED};
    use emu_core::cpu_6502::Memory6502;

    fn bus() -> Atari5200Bus {
        Atari5200Bus::new(hardware())
    }

    #[test]
    fn memory_map() {
        let mut b = bus();
        b.write(0x3FFF, 0x12);
        assert_eq!(b.read(0x3FFF), 0x12);
        assert_eq!(b.read(0x8000), 0xFF); // no cartridge
        b.write(0xF900, 0x00);
        assert_eq!(b.read(0xF900), BUILT_IN_BIOS[0x100]);
        assert_eq!(b.read(0xF100), BUILT_IN_BIOS[0x100]);
        // Mirrors
        b.write(0xCFFF, 0x05);
        assert_eq!(b.read(0xC01F), 0x0A);
        assert_eq!(b.read(0xD4FB), b.peek(0xD40B));
        b.write(0xD402, 0x34);
        assert_eq!(b.hardware().chips.antic.display_list(), 0x34);
    }

    #[test]
    fn refresh_steals_nine_cycles_per_line() {
        let b = bus();
        for _ in 0..262 * (114 - 9) {
            b.read(0);
        }
        let h = b.hardware();
        assert_eq!((h.chips.antic.scanline(), h.chips.antic.cycle()), (0, 0));
        assert_eq!(h.cycles, 262 * 114);
    }

    #[test]
    fn wsync_stops_reads_until_cycle_105() {
        let mut b = bus();
        b.write(0xD40A, 0);
        b.read(0); // one more cycle runs
        assert_eq!(b.hardware().chips.antic.cycle(), 2);
        b.read(0);
        assert_eq!(b.hardware().chips.antic.cycle(), 106);
        assert_eq!(b.hardware().chips.antic.scanline(), 0);
        // Too late for this line
        b.write(0xD40A, 0);
        b.read(0);
        b.read(0);
        assert_eq!(b.hardware().chips.antic.cycle(), 106);
        assert_eq!(b.hardware().chips.antic.scanline(), 1);
    }

    #[test]
    fn consol_selects_controller_and_powers_sticks() {
        let mut b = bus();
        let run_scan = |b: &mut Atari5200Bus| {
            b.write(0xE80F, 0x03);
            b.write(0xE80B, 0);
            for _ in 0..262 * 105 {
                b.read(0);
            }
        };
        let mut c = Controller::default();
        c.set_stick(-1.0, 1.0);
        c.fire = true;
        set_controller(b.hardware_mut(), 1, c);
        run_scan(&mut b);
        assert_eq!(b.read(0xE802), UNPOWERED);
        b.write(0xC01F, 0x04);
        run_scan(&mut b);
        assert!(b.read(0xE802) < 20);
        assert!(b.read(0xE803) > 200);
        assert_eq!(b.read(0xC010), 1);
        assert_eq!(b.read(0xC011), 0);
    }

    #[test]
    fn games_can_find_the_trackball() {
        let mut b = bus();
        let mut counts = |power: u8, ball: [f32; 2]| {
            b.hardware_mut().board.controllers[0].kind = ControllerKind::Trackball;
            let mut c = Controller::default();
            c.roll(ball[0], ball[1]);
            set_controller(b.hardware_mut(), 0, c);
            b.write(0xC01F, power);
            b.write(0xE80F, 0x03);
            b.write(0xE80B, 0);
            for _ in 0..262 * 105 {
                b.read(0);
            }
            [b.read(0xE800), b.read(0xE801)]
        };
        let still = counts(0, [0.0; 2]);
        assert!(still[0] < UNPOWERED);
        assert_eq!(counts(4, [0.0; 2]), still);
        assert_eq!(counts(4, [2.0, -5.0]), [still[0] + 6, still[1] - 15]);
    }
}
