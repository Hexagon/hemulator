//! Game port of the PC (IBM Game Control Adapter, port 201h)
//!
//! The port has four one-shots (an NE558) whose length depends on the
//! resistance of the potentiometers in the joysticks. A write starts all of
//! them, and programs measure how long the bits stay high. Up to two joysticks
//! with two axes and two buttons each share the connector.
//!
//! IBM gives the time as 24.2 µs + 0.011 µs per ohm, with potentiometers of
//! 0-100 kΩ.

/// Buttons 1-4, bits 0-3 of [`GamePort::set_buttons`]
pub const BUTTONS: u8 = 0x0F;

/// Length of a one-shot with the potentiometer at 0 Ω
const BASE_NS: f32 = 24_200.0;
/// What the potentiometer adds at its other end, 100 kΩ
const RANGE_NS: f32 = 1_100_000.0;

/// The game port with what is connected to it
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct GamePort {
    /// Time that each one-shot takes, for the axes that are connected
    axes: [Option<u64>; 4],
    /// Time left of the one-shots that run
    running: [Option<u64>; 4],
    /// Pressed buttons
    buttons: u8,
}

impl GamePort {
    /// Position of axis 0-3 (X and Y of the first joystick, then of the
    /// second), -1.0 (left, up) to 1.0, or `None` without a joystick
    pub fn set_axis(&mut self, axis: usize, position: Option<f32>) {
        self.axes[axis] = position
            .map(|p| (BASE_NS + (p.clamp(-1.0, 1.0) + 1.0) / 2.0 * RANGE_NS).round() as u64);
    }

    /// Pressed buttons, bit 0 = button 1. Buttons 3 and 4 are those of the
    /// second joystick.
    pub fn set_buttons(&mut self, pressed: u8) {
        self.buttons = pressed & BUTTONS;
    }

    pub fn buttons(&self) -> u8 {
        self.buttons
    }

    /// How long the one-shot of `axis` takes, in nanoseconds
    pub fn axis_time(&self, axis: usize) -> Option<u64> {
        self.axes[axis]
    }

    /// Any write starts the one-shots. Those without a potentiometer never end.
    pub fn write(&mut self) {
        self.running = self.axes.map(|time| Some(time.unwrap_or(u64::MAX)));
    }

    /// Bits 0-3: the one-shots that run, bits 4-7: the buttons, 0 = pressed
    pub fn read(&self) -> u8 {
        let running = (0..4)
            .filter(|&axis| self.running[axis].is_some())
            .fold(0, |bits, axis| bits | (1 << axis));
        (!self.buttons << 4) | running
    }

    pub fn advance(&mut self, ns: u64) {
        for (running, time) in self.running.iter_mut().zip(self.axes) {
            // An axis that nothing is connected to stays high
            if let (Some(left), Some(_)) = (*running, time) {
                *running = left.checked_sub(ns).filter(|&left| left > 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Time until each bit goes low, in µs
    fn measure(port: &mut GamePort) -> [Option<u32>; 4] {
        port.write();
        let mut times = [None; 4];
        for us in 1..=2000 {
            port.advance(1000);
            for (axis, time) in times.iter_mut().enumerate() {
                if time.is_none() && port.read() & (1 << axis) == 0 {
                    *time = Some(us);
                }
            }
        }
        times
    }

    #[test]
    fn axes_take_time_by_position() {
        let mut port = GamePort::default();
        port.set_axis(0, Some(-1.0));
        port.set_axis(1, Some(0.0));
        port.set_axis(2, Some(5.0));
        assert_eq!(port.read(), 0xF0);
        assert_eq!(
            measure(&mut port),
            [Some(25), Some(575), Some(1125), None],
            "the last one has no joystick"
        );
        assert_eq!(port.read(), 0xF8);
    }

    #[test]
    fn joystick_connected_while_running() {
        let mut port = GamePort::default();
        port.write();
        port.set_axis(0, Some(0.0));
        assert_eq!(port.read(), 0xFF);
        // The next measurement is right
        assert_eq!(measure(&mut port)[0], Some(575));
    }

    #[test]
    fn buttons_are_low_when_pressed() {
        let mut port = GamePort::default();
        port.set_buttons(0b0101);
        assert_eq!(port.read(), 0b1010_0000);
    }
}
