//! An AC '97 codec: the mixer and the converters behind a digital sound controller
//!
//! The controller reads and writes 16 bit registers by their number and sends samples.
//! What is here is the part that is heard: the volumes of the sound from the
//! controller, of the CD-ROM drive and of the output. The codec has none of the
//! optional functions. The other volumes keep their values, and nothing is connected
//! to those inputs.
//!
//! # References
//! - Intel: Audio Codec '97, revision 2.1 (1998), chapter 6.3

/// Numbers of the registers
mod register {
    pub const RESET: u8 = 0x00;
    pub const MASTER: u8 = 0x02;
    pub const MASTER_MONO: u8 = 0x06;
    pub const BEEP: u8 = 0x0A;
    pub const PHONE: u8 = 0x0C;
    pub const MICROPHONE: u8 = 0x0E;
    pub const LINE: u8 = 0x10;
    pub const CD: u8 = 0x12;
    pub const AUXILIARY: u8 = 0x16;
    pub const PCM: u8 = 0x18;
    pub const RECORD_SELECT: u8 = 0x1A;
    pub const RECORD_GAIN: u8 = 0x1C;
    pub const GENERAL: u8 = 0x20;
    pub const POWER: u8 = 0x26;
    pub const VENDOR_1: u8 = 0x7C;
    pub const VENDOR_2: u8 = 0x7E;
}

const MUTE: u16 = 0x8000;
/// The converters, the mixer and the reference voltage are ready.
const READY: u16 = 0x000F;
/// Bits of the power register that switch off the output: the converters, the mixer
/// with and without the reference, and the clock
const OUTPUT_OFF: u16 = 0x2E00;
/// The mixer alone, which the CD-ROM drive goes through
const MIXER_OFF: u16 = 0x0C00;
/// "HMU", a maker that does not exist, so that no driver looks for the extras of one
const VENDOR: [u16; 2] = [0x484D, 0x5500];

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Ac97 {
    /// By number, two bytes each
    registers: Vec<u16>,
}

impl Default for Ac97 {
    fn default() -> Self {
        Self::new()
    }
}

impl Ac97 {
    pub fn new() -> Self {
        let mut codec = Self {
            registers: vec![0; 64],
        };
        for (register, value) in [
            (register::MASTER, MUTE),
            (register::MASTER_MONO, MUTE),
            (register::PHONE, 0x8008),
            (register::MICROPHONE, 0x8008),
            (register::LINE, 0x8808),
            (register::CD, 0x8808),
            (register::AUXILIARY, 0x8808),
            (register::PCM, 0x8808),
            (register::RECORD_GAIN, MUTE),
            (register::POWER, READY),
            (register::VENDOR_1, VENDOR[0]),
            (register::VENDOR_2, VENDOR[1]),
        ] {
            codec.registers[register as usize >> 1] = value;
        }
        codec
    }

    /// Whether a loaded state makes sense
    pub fn is_valid(&self) -> bool {
        self.registers.len() == 64
    }

    pub fn read(&self, register: u8) -> u16 {
        self.registers[register as usize >> 1 & 63]
    }

    pub fn write(&mut self, register: u8, value: u16) {
        let register = register & 0x7E;
        // Volumes of the output have five bits here. Software finds that out by writing
        // the sixth, which sets the others.
        let level = |value: u16| {
            if value & 0x20 != 0 {
                0x1F
            } else {
                value & 0x1F
            }
        };
        let kept = match register {
            register::RESET => {
                *self = Self::new();
                return;
            }
            register::MASTER => value & MUTE | level(value >> 8) << 8 | level(value),
            register::MASTER_MONO => value & MUTE | level(value),
            register::BEEP => value & 0x801E,
            register::PHONE => value & 0x801F,
            register::MICROPHONE => value & 0x805F,
            register::LINE | register::CD | register::AUXILIARY | register::PCM => value & 0x9F1F,
            register::RECORD_SELECT => value & 0x0707,
            register::RECORD_GAIN => value & 0x8F0F,
            register::GENERAL => value & 0x0380,
            register::POWER => {
                // A part that is off is not ready: input, output, mixer, reference
                let off = value >> 8;
                let mixer = off & 0x0C != 0;
                let not_ready = (off & 0x09) | ((off & 0x22 != 0) as u16 * 2) | (mixer as u16 * 4);
                value & 0xFF00 | READY & !not_ready
            }
            _ => return,
        };
        self.registers[register as usize >> 1] = kept;
    }

    /// How much louder an input gets, left and right: 1.5 dB for each step below `zero`
    fn gains(&self, register: u8, zero: i32) -> [f32; 2] {
        let value = self.read(register);
        if value & MUTE != 0 {
            return [0.0; 2];
        }
        [value >> 8 & 0x1F, value & 0x1F]
            .map(|step| 10f32.powf((zero - step as i32) as f32 * 1.5 / 20.0))
    }

    /// The gains of the sound from the controller and of the CD-ROM drive to the output,
    /// each left and right
    pub fn output_gains(&self) -> [[f32; 2]; 2] {
        let master = self.gains(register::MASTER, 0);
        let power = self.read(register::POWER);
        let source = |register, off| {
            if power & off != 0 {
                return [0.0; 2];
            }
            let gains = self.gains(register, 8);
            [gains[0] * master[0], gains[1] * master[1]]
        };
        [
            source(register::PCM, OUTPUT_OFF),
            source(register::CD, MIXER_OFF),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_are_as_the_standard_has_them() {
        let mut codec = Ac97::new();
        assert_eq!(codec.read(0x02), 0x8000);
        assert_eq!(codec.read(0x18), 0x8808);
        assert_eq!(codec.output_gains(), [[0.0; 2]; 2]);
        codec.write(0x02, 0);
        codec.write(0x18, 0x0808);
        assert_eq!(codec.output_gains(), [[1.0; 2], [0.0; 2]]);
        // 12 dB louder at the left, 6 dB softer at the right
        codec.write(0x18, 0x000C);
        let [[left, right], _] = codec.output_gains();
        assert!((left - 3.981).abs() < 0.001 && (right - 0.501).abs() < 0.001);
        // The output makes both softer.
        codec.write(0x02, 0x0804);
        let [[left, right], _] = codec.output_gains();
        assert!((left - 1.0).abs() < 0.001 && (right - 0.251).abs() < 0.001);
        codec.write(0x12, 0x0808);
        assert!(codec.output_gains()[1][0] > 0.25);
        codec.write(0x00, 1);
        assert_eq!(codec.output_gains(), [[0.0; 2]; 2]);
    }

    #[test]
    fn software_finds_out_what_there_is() {
        let mut codec = Ac97::new();
        codec.write(0x02, 0x2020);
        assert_eq!(codec.read(0x02), 0x1F1F);
        // Not there: headphones, tone, more rates
        for register in [0x04, 0x08, 0x22, 0x28, 0x2A] {
            codec.write(register, 0xFFFF);
            assert_eq!(codec.read(register), 0, "{register:02X}");
        }
        codec.write(0x7C, 0);
        assert_eq!(codec.read(0x7C), 0x484D);
        assert_eq!(codec.read(0x26), 0x000F);
        codec.write(0x26, 0x0300);
        assert_eq!(codec.read(0x26), 0x030C);
        codec.write(0x26, 0);
        assert_eq!(codec.read(0x26), 0x000F);
    }
}
