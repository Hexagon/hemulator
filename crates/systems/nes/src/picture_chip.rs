//! The kinds of picture chip. They differ in their colors.
//!
//! The arcade machines of the Vs. System have chips for an RGB monitor, with
//! three bits for each of red, green and blue. In most of them the colors are in
//! another order, and some have two registers in each other's place, so that a
//! game only works with its own chip.

use emu_core::apu::TimingMode;
use emu_core::options::OptionValue;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PictureChip {
    /// 2C02 and 2C07, in the NES and the Famicom
    #[default]
    Console,
    /// 2C03, with the colors in the usual order
    Rgb,
    /// 2C04-0001 to -0004
    Mixed1,
    Mixed2,
    Mixed3,
    Mixed4,
    /// 2C05-01 to -05
    Swapped1,
    Swapped2,
    Swapped3,
    Swapped4,
    Swapped5,
}

impl OptionValue for PictureChip {
    /// Those in arcade machines
    fn choices() -> Vec<Self> {
        (0..=0xC)
            .map(Self::from_header)
            .fold(vec![], |mut all, chip| {
                if !all.contains(&chip) {
                    all.push(chip);
                }
                all
            })
    }

    fn label(self) -> String {
        match self {
            Self::Console => "2C02",
            Self::Rgb => "RP2C03",
            Self::Mixed1 => "RP2C04-0001",
            Self::Mixed2 => "RP2C04-0002",
            Self::Mixed3 => "RP2C04-0003",
            Self::Mixed4 => "RP2C04-0004",
            Self::Swapped1 => "RC2C05-01",
            Self::Swapped2 => "RC2C05-02",
            Self::Swapped3 => "RC2C05-03",
            Self::Swapped4 => "RC2C05-04",
            Self::Swapped5 => "RC2C05-05",
        }
        .into()
    }
}

impl PictureChip {
    /// The chip that a NES 2.0 header of an arcade game says, in byte 13
    pub fn from_header(number: u8) -> Self {
        match number & 0xF {
            2 => Self::Mixed1,
            3 => Self::Mixed2,
            4 => Self::Mixed3,
            5 => Self::Mixed4,
            8 => Self::Swapped1,
            9 => Self::Swapped2,
            0xA => Self::Swapped3,
            0xB => Self::Swapped4,
            0xC => Self::Swapped5,
            _ => Self::Rgb,
        }
    }

    /// $2000 and $2001 are in each other's place, and $2002 gives a number in the bits
    /// that nothing drives on the other chips. Games ask for it.
    pub fn swapped_id(self) -> Option<u8> {
        Some(match self {
            Self::Swapped1 | Self::Swapped4 => 0x1B,
            Self::Swapped2 => 0x3D,
            Self::Swapped3 => 0x1C,
            Self::Swapped5 => 0,
            _ => return None,
        })
    }

    fn rgb_colors(self) -> Option<&'static [u16; 64]> {
        Some(match self {
            Self::Console => return None,
            Self::Mixed1 => &MIXED[0],
            Self::Mixed2 => &MIXED[1],
            Self::Mixed3 => &MIXED[2],
            Self::Mixed4 => &MIXED[3],
            _ => &RGB,
        })
    }

    /// All colors, 64 for each value of the upper three bits of $2001
    pub fn colors(self, timing: TimingMode) -> Vec<u32> {
        let color = |index: usize| {
            let (entry, emphasis) = (index & 0x3F, index >> 6);
            let mut channels = match self.rgb_colors() {
                Some(colors) => {
                    [6, 3, 0].map(|shift| (colors[entry] >> shift & 7) as u32 * 255 / 7)
                }
                None => {
                    let [_, channels @ ..] = CONSOLE[entry].to_be_bytes();
                    channels.map(u32::from)
                }
            };
            // Red, green and blue have a bit each. The first two are in each other's place
            // in the chip for PAL.
            let order = if timing == TimingMode::Pal {
                [1, 0, 2]
            } else {
                [0, 1, 2]
            };
            let is_on = order.map(|bit| emphasis >> bit & 1 != 0);
            for (i, channel) in channels.iter_mut().enumerate() {
                let is_other_on = (0..3).any(|other| other != i && is_on[other]);
                if self != Self::Console {
                    // These chips set the channel to its highest value
                    if is_on[i] {
                        *channel = 255;
                    }
                } else if is_other_on {
                    *channel = (*channel * 191) >> 8;
                }
            }
            let [r, g, b] = channels;
            0xFF00_0000 | r << 16 | g << 8 | b
        };
        (0..512).map(color).collect()
    }
}

/// The colors of the 2C02, as 0xFFRRGGBB. This is a usual approximation: the chip makes
/// a television signal, and every television shows it in its own way.
const CONSOLE: [u32; 64] = [
    0xFF545454, 0xFF001E74, 0xFF081090, 0xFF300088, 0xFF440064, 0xFF5C0030, 0xFF540400, 0xFF3C1800,
    0xFF202A00, 0xFF083A00, 0xFF004000, 0xFF003C00, 0xFF00323C, 0xFF000000, 0xFF000000, 0xFF000000,
    0xFF989698, 0xFF084CC4, 0xFF3032EC, 0xFF5C1EE4, 0xFF8814B0, 0xFFA01464, 0xFF982220, 0xFF783C00,
    0xFF545A00, 0xFF287200, 0xFF087C00, 0xFF007628, 0xFF006678, 0xFF000000, 0xFF000000, 0xFF000000,
    0xFFECEEEC, 0xFF4C9AEC, 0xFF787CEC, 0xFFB062EC, 0xFFE454EC, 0xFFEC58B4, 0xFFEC6A64, 0xFFD48820,
    0xFFA0AA00, 0xFF74C400, 0xFF4CD020, 0xFF38CC6C, 0xFF38B4CC, 0xFF3C3C3C, 0xFF000000, 0xFF000000,
    0xFFECEEEC, 0xFFA8CCEC, 0xFFBCBCEC, 0xFFD4B2EC, 0xFFECAEEC, 0xFFECAED4, 0xFFECC4B0, 0xFFE4D4A0,
    0xFFCCDCA0, 0xFFB4E4A0, 0xFFA8E4B4, 0xFFA0E4CC, 0xFFA0D4E4, 0xFFA0A2A0, 0xFF000000, 0xFF000000,
];

/// The other chips have three bits for each channel, so these are octal numbers.
#[rustfmt::skip]
const RGB: [u16; 64] = [
    0o333, 0o014, 0o006, 0o326, 0o403, 0o503, 0o510, 0o420,
    0o320, 0o120, 0o031, 0o040, 0o022, 0o000, 0o000, 0o000,
    0o555, 0o036, 0o027, 0o407, 0o507, 0o704, 0o700, 0o630,
    0o430, 0o140, 0o040, 0o053, 0o044, 0o000, 0o000, 0o000,
    0o777, 0o357, 0o447, 0o637, 0o707, 0o737, 0o740, 0o750,
    0o660, 0o360, 0o070, 0o276, 0o077, 0o000, 0o000, 0o000,
    0o777, 0o567, 0o657, 0o757, 0o747, 0o755, 0o764, 0o772,
    0o773, 0o572, 0o473, 0o276, 0o467, 0o000, 0o000, 0o000,
];

#[rustfmt::skip]
const MIXED: [[u16; 64]; 4] = [
    [
        0o755, 0o637, 0o700, 0o447, 0o044, 0o120, 0o222, 0o704,
        0o777, 0o333, 0o750, 0o503, 0o403, 0o660, 0o320, 0o777,
        0o357, 0o653, 0o310, 0o360, 0o467, 0o657, 0o764, 0o027,
        0o760, 0o276, 0o000, 0o200, 0o666, 0o444, 0o707, 0o014,
        0o003, 0o567, 0o757, 0o070, 0o077, 0o022, 0o053, 0o507,
        0o000, 0o420, 0o747, 0o510, 0o407, 0o006, 0o740, 0o000,
        0o000, 0o140, 0o555, 0o031, 0o572, 0o326, 0o770, 0o630,
        0o020, 0o036, 0o040, 0o111, 0o773, 0o737, 0o430, 0o473,
    ],
    [
        0o000, 0o750, 0o430, 0o572, 0o473, 0o737, 0o044, 0o567,
        0o700, 0o407, 0o773, 0o747, 0o777, 0o637, 0o467, 0o040,
        0o020, 0o357, 0o510, 0o666, 0o053, 0o360, 0o200, 0o447,
        0o222, 0o707, 0o003, 0o276, 0o657, 0o320, 0o000, 0o326,
        0o403, 0o764, 0o740, 0o757, 0o036, 0o310, 0o555, 0o006,
        0o507, 0o760, 0o333, 0o120, 0o027, 0o000, 0o660, 0o777,
        0o653, 0o111, 0o070, 0o630, 0o022, 0o014, 0o704, 0o140,
        0o000, 0o077, 0o420, 0o770, 0o755, 0o503, 0o031, 0o444,
    ],
    [
        0o507, 0o737, 0o473, 0o555, 0o040, 0o777, 0o567, 0o120,
        0o014, 0o000, 0o764, 0o320, 0o704, 0o666, 0o653, 0o467,
        0o447, 0o044, 0o503, 0o027, 0o140, 0o430, 0o630, 0o053,
        0o333, 0o326, 0o000, 0o006, 0o700, 0o510, 0o747, 0o755,
        0o637, 0o020, 0o003, 0o770, 0o111, 0o750, 0o740, 0o777,
        0o360, 0o403, 0o357, 0o707, 0o036, 0o444, 0o000, 0o310,
        0o077, 0o200, 0o572, 0o757, 0o420, 0o070, 0o660, 0o222,
        0o031, 0o000, 0o657, 0o773, 0o407, 0o276, 0o760, 0o022,
    ],
    [
        0o430, 0o326, 0o044, 0o660, 0o000, 0o755, 0o014, 0o630,
        0o555, 0o310, 0o070, 0o003, 0o764, 0o770, 0o040, 0o572,
        0o737, 0o200, 0o027, 0o747, 0o000, 0o222, 0o510, 0o740,
        0o653, 0o053, 0o447, 0o140, 0o403, 0o000, 0o473, 0o357,
        0o503, 0o031, 0o420, 0o006, 0o407, 0o507, 0o333, 0o704,
        0o022, 0o666, 0o036, 0o020, 0o111, 0o773, 0o444, 0o707,
        0o757, 0o777, 0o320, 0o700, 0o760, 0o276, 0o777, 0o467,
        0o000, 0o750, 0o637, 0o567, 0o360, 0o657, 0o077, 0o120,
    ],
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emphasis_darkens_the_other_channels() {
        let ntsc = PictureChip::Console.colors(TimingMode::Ntsc);
        let pal = PictureChip::Console.colors(TimingMode::Pal);
        let white = 0x30;
        assert_eq!(ntsc[white], 0xFFEC_EEEC);
        // Red
        assert_eq!(ntsc[0x40 | white], 0xFFEC_B1B0);
        assert_eq!(pal[0x80 | white], 0xFFEC_B1B0);
        // All of them
        assert_eq!(ntsc[0x1C0 | white], 0xFFB0_B1B0);
        // An RGB chip makes black red
        assert_eq!(PictureChip::Rgb.colors(TimingMode::Ntsc)[0x4F], 0xFFFF_0000);
    }

    #[test]
    fn mixed_chips_have_the_same_colors_in_another_order() {
        let sorted = |chip: PictureChip| {
            let mut colors = chip.colors(TimingMode::Ntsc)[..64].to_vec();
            colors.sort();
            colors
        };
        let first = sorted(PictureChip::Mixed1);
        for chip in [
            PictureChip::Mixed2,
            PictureChip::Mixed3,
            PictureChip::Mixed4,
        ] {
            assert_eq!(sorted(chip), first);
        }
    }
}
