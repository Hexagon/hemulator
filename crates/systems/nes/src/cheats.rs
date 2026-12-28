//! Codes that change what the CPU reads: those of the Game Genie, which sits between
//! the cartridge and the console, and those that name an address of the memory.

/// The letters of the Game Genie stand for 0 to 15.
const LETTERS: &str = "APZLGITYEOXUKSVN";

/// The CPU reads `value` at `address`, if there is `compare` or it is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cheat {
    address: u16,
    value: u8,
    compare: Option<u8>,
}

impl Cheat {
    /// Read a code of one of these kinds:
    ///
    /// - `SXIOPO` or `ZEXPYGLA`: Game Genie, with 6 or 8 letters
    /// - `075A:09`: the address and the value
    /// - `91D9?CE:AD`: the same with what has to be there without the code
    /// - `00075A09`: Pro Action Replay
    fn parse(code: &str) -> Option<Self> {
        if let Some(cheat) = Self::game_genie(code) {
            return Some(cheat);
        }
        let hex = |digits: &str, count: usize| {
            let is_hex = digits.len() == count && digits.bytes().all(|c| c.is_ascii_hexdigit());
            is_hex.then(|| u16::from_str_radix(digits, 16).ok())?
        };
        let (address, value, compare) = match code.split_once(':') {
            Some((place, value)) => match place.split_once('?') {
                Some((address, compare)) => (address, value, Some(hex(compare, 2)? as u8)),
                None => (place, value, None),
            },
            None => {
                let digits = code.strip_prefix("00").filter(|digits| digits.is_ascii())?;
                (digits.get(..4)?, digits.get(4..)?, None)
            }
        };
        let address = match hex(address, 4)? {
            // The RAM of the console is there four times.
            address @ 0..=0x1FFF => address & 0x07FF,
            // These are not memory.
            0x2000..=0x401F => return None,
            address => address,
        };
        Some(Self {
            address,
            value: hex(value, 2)? as u8,
            compare,
        })
    }

    fn game_genie(code: &str) -> Option<Self> {
        let n: Option<Vec<u16>> = code
            .chars()
            .map(|letter| Some(LETTERS.find(letter)? as u16))
            .collect();
        let n = n.filter(|n| matches!(n.len(), 6 | 8))?;
        // Each letter has three bits of one digit, and the first bit of the next one.
        let digits = |high: usize, low: usize, last: usize| {
            let high = (n[high] & 7) << 4 | (n[low] & 8) << 4;
            (high | n[low] & 7 | n[last] & 8) as u8
        };
        let address = (n[3] & 7) << 12 | (n[5] & 7) << 8 | (n[4] & 8) << 8;
        let address = address | (n[2] & 7) << 4 | (n[1] & 8) << 4 | n[4] & 7 | n[3] & 8;
        Some(Self {
            address: 0x8000 | address,
            value: digits(1, 0, n.len() - 1),
            compare: (n.len() == 8).then(|| digits(7, 6, 5)),
        })
    }
}

/// The codes in a text, with anything between them that is not in a code. Returns the
/// first one that is not understood otherwise.
pub fn parse(text: &str) -> Result<Vec<Cheat>, String> {
    codes(text)
        .map(|code| Cheat::parse(&code).ok_or(code))
        .collect()
}

/// The text as it is shown and stored
pub fn tidy(text: &str) -> String {
    codes(text).collect::<Vec<_>>().join(", ")
}

fn codes(text: &str) -> impl Iterator<Item = String> + '_ {
    let codes = text.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '+'));
    codes.filter(|code| !code.is_empty()).map(str::to_uppercase)
}

/// What the CPU reads instead of `value`
pub fn apply(cheats: &[Cheat], address: u16, value: u8) -> u8 {
    let address = match address {
        0..=0x1FFF => address & 0x07FF,
        _ => address,
    };
    let mut fitting = cheats
        .iter()
        .filter(|cheat| cheat.address == address && cheat.compare.is_none_or(|c| c == value));
    fitting.next().map_or(value, |cheat| cheat.value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cheat(address: u16, value: u8, compare: Option<u8>) -> Cheat {
        Cheat {
            address,
            value,
            compare,
        }
    }

    #[test]
    fn codes_are_read() {
        let codes = "SXIOPO, gossip, zexpygla;91d9?ce:ad\n0F5A:09 + 00075A09";
        let cheats = [
            cheat(0x91D9, 0xAD, None),
            cheat(0xD1DD, 0x14, None),
            cheat(0x94A7, 0x02, Some(0x03)),
            cheat(0x91D9, 0xAD, Some(0xCE)),
            cheat(0x075A, 0x09, None),
            cheat(0x075A, 0x09, None),
        ];
        assert_eq!(parse(codes), Ok(cheats.to_vec()));
        assert_eq!(parse(" "), Ok(vec![]));
        assert_eq!(tidy(" sxiopo,,075a:09 "), "SXIOPO, 075A:09");
    }

    #[test]
    fn other_text_is_not_a_code() {
        for text in [
            "SXIOP",
            "SXIOPOA",
            "SXIOPB",
            "2002:00",
            "4017:01",
            "75A:09",
            "075A:9",
            "075A:+9",
            "00075A0",
            "00ååå",
            "075A?:09",
            "075A?1:09",
            ":",
            "?",
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
        assert_eq!(parse("SXIOPO, hello"), Err("HELLO".into()));
    }

    #[test]
    fn only_the_right_byte_is_changed() {
        let cheats = [cheat(0x91D9, 0xAD, Some(0xCE)), cheat(0x075A, 9, None)];
        assert_eq!(apply(&cheats, 0x91D9, 0xCE), 0xAD);
        assert_eq!(apply(&cheats, 0x91D9, 0xCD), 0xCD);
        assert_eq!(apply(&cheats, 0x91DA, 0xCE), 0xCE);
        assert_eq!([0x075A, 0x1F5A].map(|a| apply(&cheats, a, 2)), [9, 9]);
    }
}
