use super::{pressed_bits, Machine};
use crate::input::{PadState, VirtualButton as V};
use crate::rom_detect::SystemType;
use emu_core::breakpoints::BreakpointManager;
use emu_core::instruction_tracer::InstructionTracer;
use emu_gameandwatch::GameAndWatchSystem;

impl Machine for GameAndWatchSystem {
    fn system_type(&self) -> SystemType {
        SystemType::GameAndWatch
    }

    fn resolution(&self) -> (usize, usize) {
        // Size of the artwork
        let (width, height) = self.resolution();
        (width as usize, height as usize)
    }

    fn cpu_mhz(&self) -> f64 {
        0.033 // Watch crystal
    }

    fn controller_ports(&self) -> usize {
        2 // The second player of the Micro Vs. System
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        use emu_gameandwatch::input::buttons as gw;
        let map: &[(V, u32)] = if port == 0 {
            &[
                (V::Left, gw::LEFT),
                (V::Right, gw::RIGHT),
                (V::Up, gw::UP),
                (V::Down, gw::DOWN),
                (V::A, gw::A),
                (V::B, gw::B),
                (V::X, gw::C),
                (V::Y, gw::D),
                (V::StickUp, gw::LEFT_UP),
                (V::StickDown, gw::LEFT_DOWN),
                (V::RStickUp, gw::RIGHT_UP),
                (V::RStickDown, gw::RIGHT_DOWN),
                (V::Start, gw::GAME_A),
                (V::Select, gw::GAME_B),
                (V::L, gw::TIME),
                (V::R, gw::ALARM),
                (V::L3, gw::ACL),
            ]
        } else {
            &[
                (V::Left, gw::P2_LEFT),
                (V::Right, gw::P2_RIGHT),
                (V::Up, gw::P2_UP),
                (V::Down, gw::P2_DOWN),
                (V::A, gw::P2_A),
            ]
        };
        let port_mask = map.iter().fold(0, |all, (_, bit)| all | bit);
        let pressed = pressed_bits(pad, map);
        self.set_buttons(self.buttons() & !port_mask | pressed);
    }

    fn audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.generate_audio_samples(count)
    }

    fn breakpoint_manager(&self, _: usize) -> &BreakpointManager {
        self.get_breakpoint_manager()
    }

    fn breakpoint_manager_mut(&mut self, _: usize) -> &mut BreakpointManager {
        self.breakpoint_manager_mut()
    }

    fn instruction_tracer(&self) -> Option<&InstructionTracer> {
        None
    }

    fn instruction_tracers_mut(&mut self) -> Vec<&mut InstructionTracer> {
        Vec::new()
    }
}
