//! Four lines on some cartridges, at the addresses of ROM: a clock (Pokémon Ruby,
//! Sapphire and Emerald, Boktai), a motor (Drill Dozer, WarioWare: Twisted!) and a
//! sensor for sunlight (Boktai)
//!
//! Sources: GBATEK, "GBA Cart I/O Port (GPIO)" and "GBA Cart Solar Sensor", and mGBA for
//! what the sensor answers at which light.

use emu_core::options::OptionValue;
use emu_core::rtc_seiko::{Lines, Model, SeikoRtc};
use serde::{Deserialize, Serialize};

/// The registers from the start of the ROM: lines, directions, and whether they can be
/// read
const DATA: u32 = 0xC4;
const DIRECTION: u32 = 0xC6;
const CONTROL: u32 = 0xC8;

/// The program library for the clock has its name in the ROM.
const CLOCK_LIBRARY: &[u8] = b"SIIRTC_V";
/// Codes of the games with a motor, without the last letter, which is the region
const GAMES_WITH_MOTOR: [&[u8]; 2] = [b"V49", b"RZW"];

/// The three Boktai games
const GAMES_WITH_LIGHT_SENSOR: [&[u8]; 3] = [b"U3I", b"U32", b"U33"];

/// How bright the sun shines on the cartridge, from 0 at night to 10
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sunlight(u8);

impl Default for Sunlight {
    fn default() -> Self {
        Self(5)
    }
}

impl OptionValue for Sunlight {
    fn choices() -> Vec<Self> {
        (0..=10).map(Self).collect()
    }

    fn label(self) -> String {
        match self.0 {
            0 => "Night".into(),
            10 => "10 (brightest)".into(),
            level => level.to_string(),
        }
    }

    fn value(self) -> String {
        self.0.to_string()
    }
}

impl Sunlight {
    /// Steps of the sensor's counter until it answers: few with much light
    fn steps(self) -> u8 {
        const LIGHT: [u8; 11] = [0, 5, 11, 18, 27, 42, 62, 84, 109, 139, 183];
        0xE9 - LIGHT[self.0.min(10) as usize]
    }
}

/// Measures the light with a counter that a program moves
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct LightSensor {
    counter: u8,
    /// Steps at the last start
    limit: u8,
    clock: bool,
}

impl LightSensor {
    /// Line 0 is the clock, line 1 starts over, and line 2 turns the sensor off.
    fn set_lines(&mut self, lines: u8, sunlight: Sunlight) {
        let clock = lines & 1 != 0;
        if lines & 4 == 0 {
            if lines & 2 != 0 {
                self.counter = 0;
                self.limit = sunlight.steps();
            } else if clock && !self.clock {
                self.counter = self.counter.saturating_add(1);
            }
        }
        self.clock = clock;
    }

    fn output(&self) -> bool {
        self.counter >= self.limit
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Gpio {
    rtc: Option<SeikoRtc>,
    has_motor: bool,
    light_sensor: Option<LightSensor>,
    data: u8,
    /// Lines that the console drives
    direction: u8,
    is_readable: bool,
    /// The motor was on at some time since [`Gpio::start_frame`].
    has_rumbled: bool,
}

impl Gpio {
    /// What the cartridge with this ROM has, if anything
    pub fn new(rom: &[u8]) -> Option<Self> {
        let has_clock = rom
            .windows(CLOCK_LIBRARY.len())
            .any(|bytes| bytes == CLOCK_LIBRARY);
        let code = rom.get(0xAC..0xAF);
        let has_motor = code.is_some_and(|code| GAMES_WITH_MOTOR.contains(&code));
        let has_light_sensor = code.is_some_and(|code| GAMES_WITH_LIGHT_SENSOR.contains(&code));
        (has_clock || has_motor || has_light_sensor).then(|| Self {
            rtc: has_clock.then(|| SeikoRtc::new(Model::S3511)),
            has_motor,
            light_sensor: has_light_sensor.then(LightSensor::default),
            data: 0,
            direction: 0,
            is_readable: false,
            has_rumbled: false,
        })
    }

    /// The register at an offset in the ROM, or `None` if the ROM is there
    pub fn read(&self, offset: u32) -> Option<u16> {
        if !self.is_readable {
            return None;
        }
        Some(match offset {
            DATA => {
                let clock = self.rtc.as_ref().is_some_and(SeikoRtc::output);
                // The sensor is on while the clock is not.
                let light = self.data & self.direction & 4 == 0
                    && self.light_sensor.as_ref().is_some_and(LightSensor::output);
                let inputs = u8::from(clock) << 1 | u8::from(light) << 3;
                u16::from(self.data & self.direction | inputs & !self.direction & 0x0F)
            }
            DIRECTION => self.direction.into(),
            CONTROL => self.is_readable.into(),
            _ => return None,
        })
    }

    pub fn write(&mut self, offset: u32, value: u16, sunlight: Sunlight) {
        let lines = value as u8 & 0x0F;
        match offset {
            DATA => self.data = lines,
            DIRECTION => self.direction = lines,
            CONTROL => self.is_readable = value & 1 != 0,
            _ => return,
        }
        let driven = self.data & self.direction;
        self.has_rumbled |= self.is_rumbling();
        if let Some(sensor) = &mut self.light_sensor {
            sensor.set_lines(driven, sunlight);
        }
        if let Some(rtc) = &mut self.rtc {
            rtc.set_lines(Lines {
                select: driven & 4 != 0,
                clock: driven & 1 != 0,
                data: driven & 2 != 0,
            });
        }
    }

    fn is_rumbling(&self) -> bool {
        self.has_motor && self.data & self.direction & 8 != 0
    }

    pub fn start_frame(&mut self) {
        self.has_rumbled = self.is_rumbling();
    }

    pub fn has_rumbled(&self) -> bool {
        self.has_rumbled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found_in_the_rom() {
        let mut rom = vec![0; 0x200];
        assert!(Gpio::new(&rom).is_none());
        rom[0xAC..0xB0].copy_from_slice(b"V49E");
        assert!(Gpio::new(&rom).is_some_and(|gpio| gpio.has_motor && gpio.rtc.is_none()));
        rom[0x100..0x10B].copy_from_slice(b"SIIRTC_V001");
        assert!(Gpio::new(&rom).is_some_and(|gpio| gpio.rtc.is_some()));
    }

    #[test]
    fn clock() {
        let mut gpio = Gpio::new(b"SIIRTC_V001").unwrap();
        assert_eq!(gpio.read(DATA), None, "the ROM");
        gpio.write(CONTROL, 1, Sunlight(0));
        gpio.write(DATA, 1, Sunlight(0));
        gpio.write(DATA, 5, Sunlight(0));
        gpio.write(DIRECTION, 7, Sunlight(0));
        // Read the status register, with the highest bit first
        for bit in (0..8).rev() {
            let data = (0x63 >> bit & 1) << 1;
            gpio.write(DATA, 4 | data, Sunlight(0));
            gpio.write(DATA, 5 | data, Sunlight(0));
        }
        gpio.write(DIRECTION, 5, Sunlight(0));
        let mut status = 0;
        for bit in 0..8 {
            gpio.write(DATA, 4, Sunlight(0));
            gpio.write(DATA, 5, Sunlight(0));
            status |= (gpio.read(DATA).unwrap() >> 1 & 1) << bit;
        }
        assert_eq!(status, 0x40, "24 hours");
    }

    #[test]
    fn light_sensor() {
        let mut rom = vec![0; 0x200];
        rom[0xAC..0xB0].copy_from_slice(b"U3IE");
        let mut gpio = Gpio::new(&rom).unwrap();
        gpio.write(CONTROL, 1, Sunlight(0));
        gpio.write(DIRECTION, 7, Sunlight(0));
        let mut measure = |sunlight| {
            gpio.write(DATA, 2, sunlight);
            gpio.write(DATA, 0, sunlight);
            let mut steps = 0;
            while gpio.read(DATA).unwrap() & 8 == 0 {
                gpio.write(DATA, 1, sunlight);
                gpio.write(DATA, 0, sunlight);
                steps += 1;
            }
            steps
        };
        assert_eq!(
            [0, 5, 10].map(|level| measure(Sunlight(level))),
            [0xE9, 0xBF, 0x32]
        );
        // Off
        gpio.write(DATA, 4, Sunlight(10));
        assert_eq!(gpio.read(DATA).unwrap() & 8, 0);
    }

    #[test]
    fn motor() {
        let mut rom = vec![0; 0x200];
        rom[0xAC..0xB0].copy_from_slice(b"RZWE");
        let mut gpio = Gpio::new(&rom).unwrap();
        gpio.write(DATA, 8, Sunlight(0));
        assert!(!gpio.has_rumbled());
        gpio.write(DIRECTION, 8, Sunlight(0));
        gpio.write(DATA, 0, Sunlight(0));
        assert!(gpio.has_rumbled(), "earlier in the frame");
        gpio.start_frame();
        assert!(!gpio.has_rumbled());
    }
}
