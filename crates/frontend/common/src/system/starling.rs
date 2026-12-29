use super::{pressed_bits, Machine};
use crate::input::{PadState, VirtualButton as V};
use crate::rom_detect::SystemType;
use emu_core::breakpoints::BreakpointManager;
use emu_core::instruction_tracer::InstructionTracer;
use emu_starling::{StarlingSystem, HEIGHT, WIDTH};

impl Machine for StarlingSystem {
    fn system_type(&self) -> SystemType {
        SystemType::Starling
    }

    fn resolution(&self) -> (usize, usize) {
        (WIDTH as usize, HEIGHT as usize)
    }

    fn cpu_mhz(&self) -> f64 {
        0.0 // It has no processor
    }

    fn controller_ports(&self) -> usize {
        1
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        // In the order of `emu_starling::machine::BUTTONS`
        const BUTTONS: [V; 12] = [
            V::Up,
            V::Down,
            V::Left,
            V::Right,
            V::A,
            V::B,
            V::X,
            V::Y,
            V::L,
            V::R,
            V::Start,
            V::Select,
        ];
        if port == 0 {
            let map: [(V, u16); 12] = std::array::from_fn(|bit| (BUTTONS[bit], 1 << bit));
            self.set_buttons(pressed_bits(pad, &map));
        }
    }

    fn audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.generate_audio_samples(count)
    }

    fn breakpoint_manager(&self, _: usize) -> &BreakpointManager {
        &self.breakpoints
    }

    fn breakpoint_manager_mut(&mut self, _: usize) -> &mut BreakpointManager {
        &mut self.breakpoints
    }

    fn instruction_tracer(&self) -> Option<&InstructionTracer> {
        None
    }

    fn instruction_tracers_mut(&mut self) -> Vec<&mut InstructionTracer> {
        Vec::new()
    }
}
