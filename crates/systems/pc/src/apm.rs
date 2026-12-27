//! Advanced Power Management 1.2: INT 15h AH=53h, and the same functions through
//! an entry for protected mode. The only thing that has an effect is to turn the
//! machine off. It is always on mains power.
//!
//! Reference: Intel and Microsoft, Advanced Power Management BIOS Interface
//! Specification, revision 1.2

use crate::bios_tables::APM_ENTRY;
use crate::cpu::PcCpu;

const VERSION: u16 = 0x0102;
const BIOS: u16 = 0x0000;
const ALL_DEVICES: u16 = 0x0001;
const OFF: u16 = 0x0003;

const ALREADY_CONNECTED: u8 = 0x02;
const NOT_CONNECTED: u8 = 0x03;
const NO_SUCH_DEVICE: u8 = 0x09;
const BAD_VALUE: u8 = 0x0A;
const NO_EVENTS: u8 = 0x80;
const NO_SUCH_FUNCTION: u8 = 0x86;

/// The connection of the operating system
#[derive(Debug, Default, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Apm {
    connected: bool,
    /// The version that both sides know, once the driver has told its own
    version: Option<u16>,
}

impl PcCpu {
    /// AL = function. The carry flag tells whether it failed, with the reason in AH.
    pub(crate) fn apm_bios(&mut self) -> u32 {
        let result = self.apm_function();
        if let Err(reason) = result {
            self.cpu.ax = self.cpu.ax & 0xFFFF_00FF | (reason as u32) << 8;
        }
        self.set_carry_flag(result.is_err());
        51
    }

    fn apm_function(&mut self) -> Result<(), u8> {
        const SEGMENT: u32 = 0xF000;
        let word = |register: &mut u32, value: u16| {
            *register = *register & 0xFFFF_0000 | value as u32;
        };
        let device = self.cpu.bx as u16;
        let value = self.cpu.cx as u16;
        let known = |device| match device {
            BIOS | ALL_DEVICES => Ok(()),
            // Classes 1 to 6, all their units, and those of the maker
            0x0100..=0x06FF | 0xE000..=0xEFFF => Ok(()),
            _ => Err(NO_SUCH_DEVICE),
        };
        let function = self.cpu.ax as u8;
        if matches!(function, 0x04..=0x10) && !self.apm.connected {
            return Err(NOT_CONNECTED);
        }
        match function {
            0x00..=0x03 if device != BIOS => return Err(NO_SUCH_DEVICE),
            0x00 => {
                word(&mut self.cpu.ax, VERSION);
                word(&mut self.cpu.bx, u16::from_be_bytes(*b"PM"));
                // Entries for protected mode with 16 and 32 bits
                word(&mut self.cpu.cx, 0x0003);
            }
            0x01..=0x03 if self.apm.connected => return Err(ALREADY_CONNECTED),
            0x01 => self.apm.connected = true,
            0x02 => {
                self.apm.connected = true;
                word(&mut self.cpu.ax, SEGMENT as u16);
                word(&mut self.cpu.bx, APM_ENTRY);
                word(&mut self.cpu.cx, SEGMENT as u16);
                word(&mut self.cpu.si, 0xFFFF);
                word(&mut self.cpu.di, 0xFFFF);
            }
            0x03 => {
                self.apm.connected = true;
                word(&mut self.cpu.ax, SEGMENT as u16);
                self.cpu.bx = APM_ENTRY as u32;
                word(&mut self.cpu.cx, SEGMENT as u16);
                word(&mut self.cpu.dx, SEGMENT as u16);
                self.cpu.si = 0xFFFF_FFFF;
                word(&mut self.cpu.di, 0xFFFF);
            }
            0x04 => {
                known(device)?;
                self.apm = Apm::default();
            }
            // Idle and busy: the host sleeps when the guest does nothing anyway
            0x05 | 0x06 => {}
            0x07 => {
                known(device)?;
                match value {
                    0..=2 => {}
                    OFF if device == ALL_DEVICES => self.cpu.memory.turn_off(),
                    OFF => {}
                    _ => return Err(BAD_VALUE),
                }
            }
            // Turn power management on or off, set the defaults, engage it
            0x08 | 0x0D | 0x0F if value > 1 => return Err(BAD_VALUE),
            0x08 | 0x09 | 0x0D | 0x0F => known(device)?,
            0x0A => {
                known(device)?;
                // On mains power, without a battery
                word(&mut self.cpu.bx, 0x01FF);
                word(&mut self.cpu.cx, 0x80FF);
                word(&mut self.cpu.dx, 0xFFFF);
            }
            0x0B => return Err(NO_EVENTS),
            0x0C => {
                known(device)?;
                word(&mut self.cpu.cx, 0); // On
            }
            0x0E => {
                let version = value.clamp(0x0100, VERSION);
                self.apm.version = Some(version);
                word(&mut self.cpu.ax, version);
            }
            0x10 if self.apm.version == Some(VERSION) => {
                // No batteries, and nothing that can wake the machine
                word(&mut self.cpu.bx, 0);
                word(&mut self.cpu.cx, 0);
            }
            _ => return Err(NO_SUCH_FUNCTION),
        }
        Ok(())
    }
}
