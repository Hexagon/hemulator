use super::Machine;
use crate::input::{PadState, VirtualButton as V};
use crate::rom_detect::SystemType;
use emu_core::breakpoints::BreakpointManager;
use emu_core::instruction_tracer::InstructionTracer;
use emu_nds::NdsSystem;

impl Machine for NdsSystem {
    fn system_type(&self) -> SystemType {
        SystemType::NDS
    }

    fn resolution(&self) -> (usize, usize) {
        (
            emu_nds::FRAME_WIDTH as usize,
            emu_nds::FRAME_HEIGHT as usize,
        )
    }

    fn cpu_mhz(&self) -> f64 {
        67.03 // ARM946E-S
    }

    fn controller_ports(&self) -> usize {
        1
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        if port == 0 {
            self.set_buttons(pad.gba_u16(), pad.pressed(V::X), pad.pressed(V::Y));
        }
    }

    fn is_off(&self) -> bool {
        self.is_off()
    }

    fn select_processor(&mut self, processor: usize) {
        self.select_processor(processor);
    }

    fn audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.get_audio_samples(count)
    }

    fn breakpoint_manager(&self, processor: usize) -> &BreakpointManager {
        self.get_breakpoint_manager(processor)
    }

    fn breakpoint_manager_mut(&mut self, processor: usize) -> &mut BreakpointManager {
        self.breakpoint_manager_mut(processor)
    }

    fn instruction_tracer(&self) -> Option<&InstructionTracer> {
        Some(self.get_instruction_tracer())
    }

    fn instruction_tracers_mut(&mut self) -> Vec<&mut InstructionTracer> {
        self.instruction_tracers_mut().into()
    }
}
