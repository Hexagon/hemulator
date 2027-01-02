//! The UEFI firmware, which is EDK2's OVMF. Where it comes from: `assets/README.md`.

use flate2::read::GzDecoder;
use std::io::Read;

static CODE: &[u8] = include_bytes!("../assets/OVMF_CODE_4M.fd.gz");
static VARIABLES: &[u8] = include_bytes!("../assets/OVMF_VARS_4M.fd.gz");

/// The size of the settings
pub const VARIABLES_SIZE: usize = 0x8_4000;

fn unpack(data: &[u8]) -> Vec<u8> {
    let mut all = Vec::new();
    GzDecoder::new(data)
        .read_to_end(&mut all)
        .expect("the firmware is part of the program");
    all
}

/// The firmware, as it is in the memory
pub fn code() -> Vec<u8> {
    unpack(CODE)
}

/// The settings of the firmware of a new machine, as they are in the flash
pub fn variables() -> Vec<u8> {
    unpack(VARIABLES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_whole() {
        let (code, variables) = (code(), variables());
        assert_eq!(variables.len(), VARIABLES_SIZE);
        assert_eq!(code.len() + variables.len(), 4 << 20);
        // Each is a volume of its own, and the first instruction is at the end.
        assert_eq!(&variables[40..44], b"_FVH");
        assert_eq!(&code[40..44], b"_FVH");
        assert_eq!(code[code.len() - 16..][..2], [0x0F, 0x20]);
    }
}
