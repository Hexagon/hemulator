//! SNES cartridge adapter for the shared Super FX board.
use super::{ChipType, EnhancementChip};
pub use emu_core::superfx::{GsuRevision, SuperFx};
use serde_json::Value;

impl EnhancementChip for SuperFx {
    fn read(&mut self, addr: u32) -> u8 {
        SuperFx::read(self, addr)
    }
    fn write(&mut self, addr: u32, value: u8) {
        SuperFx::write(self, addr, value);
    }
    fn reset(&mut self) {
        SuperFx::reset(self);
    }
    fn chip_type(&self) -> ChipType {
        match self.revision() {
            GsuRevision::Gsu1 => ChipType::SuperFx,
            GsuRevision::Gsu2 => ChipType::SuperFx2,
        }
    }
    fn save_state(&self) -> Result<Value, serde_json::Error> {
        SuperFx::save_state(self)
    }
    fn load_state(&mut self, state: &Value) -> Result<(), String> {
        SuperFx::load_state(self, state)
    }
    fn tick(&mut self, cycles: u64) {
        self.run(cycles);
    }
    fn board_ram(&self) -> Option<&[u8]> {
        Some(self.ram())
    }
    fn board_ram_mut(&mut self) -> Option<&mut [u8]> {
        Some(self.ram_mut())
    }
    fn maps_address(&self, addr: u32) -> bool {
        SuperFx::maps_address(self, addr)
    }
    fn irq_line(&self) -> bool {
        SuperFx::irq_line(self)
    }
}
