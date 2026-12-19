//! PS-X EXE executable format.
//!
//! A PS-X EXE is a 2 KB header followed by the program image. The header
//! gives the entry point, the initial `$gp`, the load address and size, an
//! optional BSS area to clear and an optional initial stack.
//!
//! Reference: <https://psx-spx.consoledev.net/cdromdrive/#filenameexe-general-purpose-executable>

/// Size of the PS-X EXE header.
pub const HEADER_SIZE: usize = 0x800;

/// Address the BIOS jumps to when its kernel is set up and it starts the
/// shell. Executables are injected here when a real BIOS is used.
pub const SHELL_ENTRY: u32 = 0x8003_0000;

/// Parsed PS-X EXE.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PsxExe {
    /// Initial program counter.
    pub pc: u32,
    /// Initial global pointer (`$gp`).
    pub gp: u32,
    /// Load address of the image.
    pub dest: u32,
    /// Start of the BSS area to clear (0 = none).
    pub bss_addr: u32,
    /// Size of the BSS area in bytes.
    pub bss_size: u32,
    /// Initial stack pointer base (0 = keep the current stack).
    pub sp_base: u32,
    /// Offset added to `sp_base`.
    pub sp_offset: u32,
    /// Program image (without header).
    #[serde(with = "emu_core::serde_state::blob")]
    pub image: Vec<u8>,
}

fn le32(d: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([d[off], d[off + 1], d[off + 2], d[off + 3]])
}

impl PsxExe {
    /// Returns true if `data` starts with a PS-X EXE signature.
    pub fn is_exe(data: &[u8]) -> bool {
        data.len() >= HEADER_SIZE && &data[0..8] == b"PS-X EXE"
    }

    /// Parse an executable. Returns `None` if the header is invalid.
    pub fn parse(data: &[u8]) -> Option<Self> {
        if !Self::is_exe(data) {
            return None;
        }
        let size = le32(data, 0x1C) as usize;
        let body = &data[HEADER_SIZE..];
        // Some tools write a size that is larger than the file; load what exists.
        let image = body[..size.min(body.len())].to_vec();
        Some(Self {
            pc: le32(data, 0x10),
            gp: le32(data, 0x14),
            dest: le32(data, 0x18),
            bss_addr: le32(data, 0x28),
            bss_size: le32(data, 0x2C),
            sp_base: le32(data, 0x30),
            sp_offset: le32(data, 0x34),
            image,
        })
    }

    /// Initial stack pointer, if the header sets one.
    pub fn initial_sp(&self) -> Option<u32> {
        (self.sp_base != 0).then(|| self.sp_base.wrapping_add(self.sp_offset))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_header_fields() {
        let mut d = vec![0u8; HEADER_SIZE + 8];
        d[0..8].copy_from_slice(b"PS-X EXE");
        d[0x10..0x14].copy_from_slice(&0x8001_0000u32.to_le_bytes());
        d[0x14..0x18].copy_from_slice(&0x8002_0000u32.to_le_bytes());
        d[0x18..0x1C].copy_from_slice(&0x8001_0000u32.to_le_bytes());
        d[0x1C..0x20].copy_from_slice(&8u32.to_le_bytes());
        d[0x30..0x34].copy_from_slice(&0x801F_FF00u32.to_le_bytes());
        d[0x34..0x38].copy_from_slice(&0xF0u32.to_le_bytes());
        d[HEADER_SIZE..].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let exe = PsxExe::parse(&d).unwrap();
        assert_eq!(exe.pc, 0x8001_0000);
        assert_eq!(exe.gp, 0x8002_0000);
        assert_eq!(exe.image, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(exe.initial_sp(), Some(0x801F_FFF0));
    }

    #[test]
    fn rejects_non_exe() {
        assert!(PsxExe::parse(&[0u8; 0x900]).is_none());
    }
}
