//! SNES PPU (Picture Processing Unit): the two video chips 5C77 and 5C78
//!
//! This file has the registers $2100-$213F and the memories behind them (VRAM,
//! CGRAM and OAM). [`render`] draws the picture from them, line by line.
//!
//! Source: <https://snes.nesdev.org/wiki/PPU_registers>

mod render;

use emu_core::logging::{log, LogCategory, LogLevel};
use std::cell::Cell;

const VRAM_SIZE: usize = 0x10000; // 64KB VRAM
const CGRAM_SIZE: usize = 512; // 256 colors * 2 bytes per color
const OAM_SIZE: usize = 544; // 512 bytes main OAM + 32 bytes high table

/// Registers and memories of the PPU
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Ppu {
    /// VRAM (64KB for tiles and tilemaps)
    #[serde(with = "emu_core::serde_state::blob")]
    vram: Vec<u8>,
    /// CGRAM (Color Generator RAM - 512 bytes for 256 colors)
    #[serde(with = "emu_core::serde_state::blob")]
    cgram: Vec<u8>,
    /// OAM (Object Attribute Memory - 512 bytes main + 32 bytes high table)
    #[serde(with = "emu_core::serde_state::blob")]
    oam: Vec<u8>,

    /// VRAM address register ($2116/$2117)
    /// Uses Cell for interior mutability as VRAM reads auto-increment after high byte read
    vram_addr: Cell<u16>,
    /// VRAM address increment mode ($2115)
    /// Bit 7: Increment after high byte write (1) or low byte write (0)
    /// Bits 0-1: Address increment amount (00=1, 01=32, 10/11=128)
    vmain: u8,
    /// VRAM read buffer (hardware prefetch) - stores the word read on address set
    /// Real hardware prefetches VRAM data, returning the previous read value
    /// Uses Cell for interior mutability as reads update the buffer
    vram_read_buffer: Cell<u16>,
    /// CGRAM address register ($2121)
    /// Uses Cell for interior mutability as reads auto-increment
    cgram_addr: Cell<u8>,
    /// CGRAM write latch (alternates between low and high byte)
    cgram_write_latch: bool,
    /// CGRAM read latch (separate from write latch, toggles on read)
    cgram_read_latch: Cell<bool>,
    /// OAM reload address ($2102/$2103): a 9-bit word address
    #[serde(default)]
    oam_base: u16,
    /// Internal 10-bit OAM byte address. Loaded with `oam_base << 1` when
    /// $2102/$2103 is written and at the start of vblank, and advanced by
    /// every $2104 write and $2138 read.
    /// Uses Cell for interior mutability as reads auto-increment
    oam_addr: Cell<u16>,
    /// OAM write latch buffer (stores low byte until high byte is written)
    oam_latch_byte: u8,
    /// Sprite priority rotation enable (bit 7 of $2103)
    /// When set, sprite at (OAMAddr>>1) gets priority for next frame
    oam_priority_rotation: bool,

    /// PPU1 open bus value (last byte written to $2100-$213F)
    ppu1_open_bus: u8,
    /// PPU2 open bus value (last byte read from $2137-$213F)
    ppu2_open_bus: u8,

    /// V-blank NMI flag (cleared on read of $4210 or $213F)
    /// Uses Cell for interior mutability since reading $4210 clears the flag
    pub nmi_flag: Cell<bool>,
    /// NMI pending flag (consumed by take_nmi_pending)
    nmi_pending: bool,
    /// NMI enable register ($4200 bit 7)
    pub nmi_enable: bool,
    /// H/V-blank flag and joypad status ($4212)
    hvbjoy: u8,

    /// Sprite overflow flags for STAT77 register ($213E)
    /// Bit 7: Time over flag - set when more than 34 8x8 tiles on any scanline
    /// Bit 6: Range over flag - set when more than 32 sprites on any scanline
    /// These flags are set during sprite rendering and cleared at VBlank
    sprite_time_over: bool,
    sprite_range_over: bool,

    /// Screen display register ($2100) - bit 7 = force blank, bits 0-3 = brightness
    screen_display: u8,

    /// BG Mode and character size ($2105)
    /// Bits 0-2: BG mode (0-7)
    /// Bit 3: BG3 priority in Mode 1
    /// Bits 4-7: Character size for BG1-4 (0=8x8, 1=16x16)
    bgmode: u8,

    /// BG1 tilemap address and size ($2107)
    /// Bits 0-1: Tilemap size (00=32x32, 01=64x32, 10=32x64, 11=64x64)
    /// Bits 2-7: Tilemap base address in VRAM (address = value << 11)
    bg1sc: u8,

    /// BG2 tilemap address and size ($2108)
    bg2sc: u8,

    /// BG3 tilemap address and size ($2109)
    bg3sc: u8,

    /// BG4 tilemap address and size ($210A)
    bg4sc: u8,

    /// BG1/BG2 character data address ($210B)
    /// Bits 0-3: BG1 CHR base address (address = value << 13)
    /// Bits 4-7: BG2 CHR base address (address = value << 13)
    bg12nba: u8,

    /// BG3/BG4 character data address ($210C)
    /// Bits 0-3: BG3 CHR base address (address = value << 13)
    /// Bits 4-7: BG4 CHR base address (address = value << 13)
    bg34nba: u8,

    /// OBJ (sprite) tilemap address and size ($2101)
    /// Bits 0-2: Name base address (in 8KB units + $6000)
    /// Bits 3-4: Name select (offset in 4KB units)
    /// Bits 5-7: Object size
    obsel: u8,

    /// Main screen designation ($212C)
    /// Bits 0-4: Enable BG1-4 and OBJ on main screen
    tm: u8,

    /// Mosaic register ($2106)
    /// Bit 0: Enable mosaic on BG1
    /// Bit 1: Enable mosaic on BG2
    /// Bit 2: Enable mosaic on BG3
    /// Bit 3: Enable mosaic on BG4
    /// Bits 4-7: Mosaic pixel size (0 = 1x1 (no mosaic), 1 = 2x2, ..., 15 = 16x16)
    mosaic: u8,

    /// BG1 horizontal scroll offset ($210D) - 10-bit value, written twice
    bg1_hofs: u16,
    /// BG1 vertical scroll offset ($210E) - 10-bit value, written twice
    bg1_vofs: u16,
    /// BG2 horizontal scroll offset ($210F)
    bg2_hofs: u16,
    /// BG2 vertical scroll offset ($2110)
    bg2_vofs: u16,
    /// BG3 horizontal scroll offset ($2111)
    bg3_hofs: u16,
    /// BG3 vertical scroll offset ($2112)
    bg3_vofs: u16,
    /// BG4 horizontal scroll offset ($2113)
    bg4_hofs: u16,
    /// BG4 vertical scroll offset ($2114)
    bg4_vofs: u16,

    /// Previous write value for scroll registers (used for 2-write protocol)
    scroll_prev: u8,
    /// Latch for scroll register writes

    // Mode 7 registers
    /// Mode 7 settings ($211A)
    /// Bit 7-6: Screen over (00=wrap, 01=transparent, 10/11=tile 0)
    /// Bit 1: Flip vertically
    /// Bit 0: Flip horizontally
    m7sel: u8,
    /// Mode 7 matrix A ($211B) - signed 16-bit fixed point (8.8)
    m7a: i16,
    /// Mode 7 matrix B ($211C) - signed 16-bit fixed point (8.8)
    m7b: i16,
    /// Mode 7 matrix C ($211D) - signed 16-bit fixed point (8.8)
    m7c: i16,
    /// Mode 7 matrix D ($211E) - signed 16-bit fixed point (8.8)
    m7d: i16,
    /// Mode 7 center X ($211F) - 13-bit signed value
    m7x: i16,
    /// Mode 7 center Y ($2120) - 13-bit signed value
    m7y: i16,
    /// Mode 7 horizontal scroll ($210D) - 13-bit signed value
    /// Separate from bg1_hofs (10-bit) because Mode 7 uses more bits
    m7hofs: i16,
    /// Mode 7 vertical scroll ($210E) - 13-bit signed value
    /// Separate from bg1_vofs (10-bit) because Mode 7 uses more bits
    m7vofs: i16,
    /// Previous write for Mode 7 double-write registers
    /// Note: According to hardware documentation, all Mode 7 write-twice registers
    /// share the same previous-write latch (M7OLD)
    m7_prev: u8,

    // Window registers
    /// Window 1/2 mask settings for BG1/BG2 ($2123)
    /// Bits 0-1: BG2 Window 1 enable/invert
    /// Bits 2-3: BG2 Window 2 enable/invert
    /// Bits 4-5: BG1 Window 1 enable/invert
    /// Bits 6-7: BG1 Window 2 enable/invert
    w12sel: u8,
    /// Window 1/2 mask settings for BG3/BG4 ($2124)
    w34sel: u8,
    /// Window 1/2 mask settings for OBJ/Color ($2125)
    wobjsel: u8,
    /// Window 1 left position ($2126)
    wh0: u8,
    /// Window 1 right position ($2127)
    wh1: u8,
    /// Window 2 left position ($2128)
    wh2: u8,
    /// Window 2 right position ($2129)
    wh3: u8,
    /// Window mask logic for BG layers ($212A)
    wbglog: u8,
    /// Window mask logic for OBJ and color window ($212B)
    wobjlog: u8,

    /// Sub-screen designation ($212D) - which layers appear on sub-screen
    /// Bits 0-4: Enable BG1-4 and OBJ on sub-screen
    ts: u8,
    /// Window mask designation for main screen ($212E)
    tmw: u8,
    /// Window mask designation for sub-screen ($212F)
    tsw: u8,

    // ============================================================================
    // Color Math Registers ($2130-$2132)
    // ============================================================================
    /// Color math control ($2130) - CGWSEL
    ///
    /// Controls WHERE and WHEN color math is applied, plus color clipping
    ///
    /// Bit layout:
    /// - Bits 0-1: Direct color mode for 256-color BGs (Mode 3/4/7)
    ///   - 00 = Normal color mode (palette lookup)
    ///   - 01/10/11 = Direct color mode (pixel value is color, not palette index)
    ///   - Implementation: See get_color_with_palette() method (line 4076+)
    /// - Bits 2-3: Reserved (unused)
    /// - Bits 4-5: Color math enable control based on window regions
    ///   - 00 = Enable color math everywhere (no window masking)
    ///   - 01 = Enable inside color window
    ///   - 10 = Enable outside color window
    ///   - 11 = Disable color math everywhere
    /// - Bit 6: Prevent color math (master disable)
    ///   - 0 = Color math enabled (subject to other controls)
    ///   - 1 = Color math disabled globally
    /// - Bits 6-7: Color clipping control (clips colors to black BEFORE color math)
    ///   - 00 = Never clip colors
    ///   - 01 = Clip colors outside color window
    ///   - 10 = Clip colors inside color window
    ///   - 11 = Always clip colors to black
    cgwsel: u8,

    /// Color math designation ($2131) - CGADSUB
    ///
    /// Controls WHICH LAYERS have color math applied and the blend operation
    ///
    /// This register is the reason per-pixel layer tracking is REQUIRED.
    /// Each bit enables color math for a specific layer. Without knowing which
    /// layer each pixel came from, we cannot selectively apply color math.
    ///
    /// Bit layout:
    /// - Bit 0: Enable color math on BG1 pixels
    /// - Bit 1: Enable color math on BG2 pixels
    /// - Bit 2: Enable color math on BG3 pixels
    /// - Bit 3: Enable color math on BG4 pixels
    /// - Bit 4: Enable color math on OBJ (sprite) pixels
    /// - Bit 5: Enable color math on backdrop pixels
    /// - Bit 6: Half color math result
    ///   - 0 = Normal: result = (main ± sub)
    ///   - 1 = Half: result = (main ± sub) / 2
    /// - Bit 7: Add/subtract select
    ///   - 0 = Add colors: result = main + sub (clamped to max)
    ///   - 1 = Subtract colors: result = main - sub (clamped to 0)
    ///
    /// Example usage patterns:
    /// - 0x01: Color math on BG1 only (common for parallax scrolling effects)
    /// - 0x30: Color math on OBJ and backdrop (sprite transparency/shadows)
    /// - 0x3F: Color math on all layers (screen-wide fade effects)
    /// - 0xBF: Subtract color math on all layers (0x3F | 0x80)
    cgadsub: u8,

    /// Fixed color data ($2132) - COLDATA
    ///
    /// Defines the fixed color used in color math blending when not using sub-screen.
    /// Written 1-3 times to set R, G, and/or B components independently.
    ///
    /// Bit layout for each write:
    /// - Bits 0-4: 5-bit color component value (0-31)
    /// - Bit 5: Write to red component (if set, bits 0-4 update red)
    /// - Bit 6: Write to green component (if set, bits 0-4 update green)
    /// - Bit 7: Write to blue component (if set, bits 0-4 update blue)
    ///
    /// Example: To set RGB(31, 16, 0):
    /// - Write 0x3F (bits 5+0-4): red = 31
    /// - Write 0x50 (bits 6+0-4): green = 16
    /// - Write 0x80 (bit 7): blue = 0
    ///
    /// Common uses:
    /// - Black (0,0,0): Fade to black effect
    /// - White (31,31,31): Fade to white / flash effect
    /// - Custom colors: Tint effects (sepia, night mode, etc.)
    coldata: u8,

    /// Fixed color RGB components (extracted from COLDATA writes)
    /// These are 5-bit values (0-31) that get scaled to 8-bit (0-255) during rendering
    fixed_color_r: u8,
    fixed_color_g: u8,
    fixed_color_b: u8,

    /// Screen mode select ($2133) - SETINI
    ///
    /// Controls screen mode and video settings including interlace mode
    ///
    /// Bit layout:
    /// - Bit 0: Interlace enable
    ///   - 0 = Progressive scan (standard 240p/224 visible lines per frame)
    ///   - 1 = Interlaced scan (double field, 448 visible lines at 30Hz NTSC)
    /// - Bit 1: OBJ interlace (when bit 0 is set)
    ///   - 0 = Normal sprite positioning
    ///   - 1 = Sprite positions doubled for interlace
    /// - Bit 2: Overscan mode
    ///   - 0 = 224 lines visible (standard)
    ///   - 1 = 239 lines visible (overscan)
    /// - Bit 3: Pseudo hi-res mode
    ///   - 0 = Normal resolution
    ///   - 1 = Pseudo 512 horizontal (alternate pixels main/sub)
    /// - Bit 6: Mode 7 EXTBG (changes Mode 7 background/priority)
    ///   - 0 = Normal Mode 7
    ///   - 1 = Extended background in Mode 7
    /// - Bit 7: External sync (rarely used)
    ///
    /// Reference: https://sneslab.net/wiki/Interlacing
    setini: u8,

    // ============================================================================
    // H/V Counter Registers ($213C-$213D)
    // ============================================================================
    /// Current horizontal beam position (H counter) - 9-bit value (0-339)
    /// Tracks the current horizontal dot position within a scanline
    /// Used for raster effects and timing-sensitive code
    h_counter: u16,

    /// Current vertical beam position (V counter) - 9-bit value (0-261)
    /// Tracks the current scanline number within a frame
    /// Used for raster effects and timing-sensitive code
    v_counter: u16,

    /// H/V counter latch toggle for reading $213C/$213D
    /// The hardware latches the counter values when $2137 is read
    /// Then alternates between returning low and high byte on subsequent reads
    /// false = next read returns low byte, true = next read returns high byte
    hv_latch_toggle: Cell<bool>,

    /// Latched H counter value (from $2137 read)
    /// Uses Cell for interior mutability as reading $213C updates the toggle
    h_counter_latched: Cell<u16>,

    /// Latched V counter value (from $2137 read)
    /// Uses Cell for interior mutability as reading $213D updates the toggle
    v_counter_latched: Cell<u16>,

    /// Interlace field flag - toggles every frame when interlace is enabled.
    /// Bit 7 of $213F (STAT78). Even on non-interlaced games this toggles.
    interlace_field: bool,

    /// Counter latch flag - set when H/V counters are latched ($2137 read).
    /// Bit 6 of $213F (STAT78). Cleared when $213F is read.
    counter_latch_flag: Cell<bool>,

    /// The picture so far. Not a part of save states: the next frame draws all
    /// of it again.
    #[serde(skip)]
    picture: render::Picture,

    /// Whether the console has PAL. Follows the cartridge.
    #[serde(skip)]
    pub(crate) pal: bool,
}

impl Ppu {
    /// Whether the memories read from a save state have the right sizes.
    pub(crate) fn check(&self) -> Result<(), String> {
        let new = Self::new();
        if self.vram.len() == new.vram.len()
            && self.cgram.len() == new.cgram.len()
            && self.oam.len() == new.oam.len()
        {
            Ok(())
        } else {
            Err("the picture memory has the wrong size".to_string())
        }
    }

    pub fn new() -> Self {
        Self {
            vram: vec![0; VRAM_SIZE],
            cgram: vec![0; CGRAM_SIZE],
            oam: vec![0; OAM_SIZE],
            vram_addr: Cell::new(0),
            vmain: 0x80, // Default: bit 7 = 1, increment after high byte write
            vram_read_buffer: Cell::new(0),
            cgram_addr: Cell::new(0),
            cgram_write_latch: false,
            cgram_read_latch: Cell::new(false),
            oam_base: 0,
            oam_addr: Cell::new(0),
            oam_latch_byte: 0,
            oam_priority_rotation: false,
            ppu1_open_bus: 0,
            ppu2_open_bus: 0,
            nmi_flag: Cell::new(false),
            nmi_pending: false,
            nmi_enable: false,
            hvbjoy: 0,
            sprite_time_over: false,
            sprite_range_over: false,
            screen_display: 0x80, // Start with screen blanked
            bgmode: 0,
            bg1sc: 0,
            bg2sc: 0,
            bg3sc: 0,
            bg4sc: 0,
            bg12nba: 0,
            bg34nba: 0,
            obsel: 0,
            tm: 0,
            mosaic: 0,
            bg1_hofs: 0,
            bg1_vofs: 0,
            bg2_hofs: 0,
            bg2_vofs: 0,
            bg3_hofs: 0,
            bg3_vofs: 0,
            bg4_hofs: 0,
            bg4_vofs: 0,
            scroll_prev: 0,
            // Mode 7 defaults
            m7sel: 0,
            m7a: 0x0100, // Identity matrix: A=1.0 (0x0100 in 8.8 fixed point)
            m7b: 0,
            m7c: 0,
            m7d: 0x0100, // Identity matrix: D=1.0
            m7x: 0,
            m7y: 0,
            m7hofs: 0,
            m7vofs: 0,
            m7_prev: 0,
            // Window defaults
            w12sel: 0,
            w34sel: 0,
            wobjsel: 0,
            wh0: 0,
            wh1: 0,
            wh2: 0,
            wh3: 0,
            wbglog: 0,
            wobjlog: 0,
            // Screen designation defaults
            ts: 0,
            tmw: 0,
            tsw: 0,
            // Color math defaults
            cgwsel: 0,
            cgadsub: 0,
            coldata: 0,
            fixed_color_r: 0,
            fixed_color_g: 0,
            fixed_color_b: 0,
            setini: 0,
            // H/V counter defaults
            h_counter: 0,
            v_counter: 0,
            hv_latch_toggle: Cell::new(false),
            h_counter_latched: Cell::new(0),
            v_counter_latched: Cell::new(0),
            interlace_field: false,
            counter_latch_flag: Cell::new(false),
            picture: render::Picture::default(),
            pal: false,
        }
    }

    /// Write to PPU registers
    pub fn write_register(&mut self, addr: u16, val: u8) {
        // Track open bus for PPU1 registers ($2100-$213F)
        if (0x2100..=0x213F).contains(&addr) {
            self.ppu1_open_bus = val;
        }

        match addr {
            // $2100 - INIDISP - Screen Display Register
            0x2100 => {
                let new_forced_blank = val & 0x80;
                self.screen_display = val;

                log(LogCategory::PPU, LogLevel::Info, || {
                    format!(
                        "SNES PPU: Screen Display=${:02X} {} (brightness: {})",
                        val,
                        if new_forced_blank != 0 {
                            "BLANKED"
                        } else {
                            "ENABLED"
                        },
                        val & 0x0F
                    )
                });
            }

            // $2101 - OBSEL - Object Size and Base Address
            0x2101 => {
                self.obsel = val;
            }

            // $2102 - OAMADDL - OAM Address (low byte)
            0x2102 => {
                self.oam_base = (self.oam_base & 0x100) | val as u16;
                self.oam_addr.set(self.oam_base << 1);
            }

            // $2103 - OAMADDH - OAM Address (bit 8) and priority rotation
            0x2103 => {
                self.oam_base = (self.oam_base & 0x0FF) | ((val as u16 & 0x01) << 8);
                self.oam_addr.set(self.oam_base << 1);
                // Bit 7 enables sprite priority rotation
                self.oam_priority_rotation = (val & 0x80) != 0;
            }

            // $2104 - OAMDATA - OAM Data Write
            // The internal address counts bytes. In the low table a write to an
            // even address only fills the latch; the write to the following odd
            // address stores the latch and the new byte as one word. The high
            // table (address bit 9 set, mirrored every 32 bytes) is written
            // directly.
            0x2104 => {
                let addr = self.oam_addr.get() as usize;
                if addr & 1 == 0 {
                    self.oam_latch_byte = val;
                }
                if addr & 0x200 != 0 {
                    self.oam[0x200 | (addr & 0x1F)] = val;
                } else if addr & 1 != 0 {
                    self.oam[addr - 1] = self.oam_latch_byte;
                    self.oam[addr] = val;
                }
                self.oam_addr.set((addr as u16 + 1) & 0x3FF);
            }

            // $2105 - BGMODE - BG Mode and Character Size
            0x2105 => {
                let old_mode = self.bgmode & 0x07;
                let new_mode = val & 0x07;
                self.bgmode = val;

                if old_mode != new_mode {
                    log(LogCategory::PPU, LogLevel::Info, || {
                        format!("SNES PPU: BG Mode changed to {}", new_mode)
                    });
                }
            }

            // $2107 - BG1SC - BG1 Tilemap Address and Size
            0x2107 => {
                log(LogCategory::PPU, LogLevel::Info, || {
                    format!(
                        "SNES PPU: BG1 tilemap base=${:04X} size={:02b}",
                        ((val >> 2) as u16) << 11,
                        val & 0x03
                    )
                });
                self.bg1sc = val;
            }

            // $2108 - BG2SC - BG2 Tilemap Address and Size
            0x2108 => {
                self.bg2sc = val;
            }

            // $2109 - BG3SC - BG3 Tilemap Address and Size
            0x2109 => {
                self.bg3sc = val;
            }

            // $210A - BG4SC - BG4 Tilemap Address and Size
            0x210A => {
                self.bg4sc = val;
            }

            // $210B - BG12NBA - BG1/BG2 Character Data Address
            0x210B => {
                self.bg12nba = val;
            }

            // $210C - BG34NBA - BG3/BG4 Character Data Address
            0x210C => {
                self.bg34nba = val;
            }

            // $210D - BG1HOFS and M7HOFS
            // Hardware behavior: no toggle latch. Every write computes scroll value
            // from current byte and shared scroll_prev, then updates scroll_prev.
            // Game writes low byte first, then high byte. Only the second write
            // produces the correct value, but that's fine since rendering reads later.
            0x210D => {
                self.bg1_hofs = ((val as u16 & 0x03) << 8) | (self.scroll_prev as u16);
                self.scroll_prev = val;
                // M7HOFS: 13-bit value from current byte + m7_prev
                let raw = ((val as u16 & 0x1F) << 8) | (self.m7_prev as u16);
                // Sign-extend from bit 12
                self.m7hofs = if raw & 0x1000 != 0 {
                    (raw | 0xE000) as i16
                } else {
                    raw as i16
                };
                self.m7_prev = val;
            }

            // $210E - BG1VOFS and M7VOFS
            0x210E => {
                self.bg1_vofs = ((val as u16 & 0x03) << 8) | (self.scroll_prev as u16);
                self.scroll_prev = val;
                // M7VOFS: 13-bit value from current byte + m7_prev
                let raw = ((val as u16 & 0x1F) << 8) | (self.m7_prev as u16);
                // Sign-extend from bit 12
                self.m7vofs = if raw & 0x1000 != 0 {
                    (raw | 0xE000) as i16
                } else {
                    raw as i16
                };
                self.m7_prev = val;
            }

            // $210F - BG2HOFS - BG2 Horizontal Scroll
            0x210F => {
                self.bg2_hofs = ((val as u16 & 0x03) << 8) | (self.scroll_prev as u16);
                self.scroll_prev = val;
            }

            // $2110 - BG2VOFS - BG2 Vertical Scroll
            0x2110 => {
                self.bg2_vofs = ((val as u16 & 0x03) << 8) | (self.scroll_prev as u16);
                self.scroll_prev = val;
            }

            // $2111 - BG3HOFS - BG3 Horizontal Scroll
            0x2111 => {
                self.bg3_hofs = ((val as u16 & 0x03) << 8) | (self.scroll_prev as u16);
                self.scroll_prev = val;
            }

            // $2112 - BG3VOFS - BG3 Vertical Scroll
            0x2112 => {
                self.bg3_vofs = ((val as u16 & 0x03) << 8) | (self.scroll_prev as u16);
                self.scroll_prev = val;
            }

            // $2113 - BG4HOFS - BG4 Horizontal Scroll
            0x2113 => {
                self.bg4_hofs = ((val as u16 & 0x03) << 8) | (self.scroll_prev as u16);
                self.scroll_prev = val;
            }

            // $2114 - BG4VOFS - BG4 Vertical Scroll
            0x2114 => {
                self.bg4_vofs = ((val as u16 & 0x03) << 8) | (self.scroll_prev as u16);
                self.scroll_prev = val;
            }

            // Mode 7 registers ($211A-$2120)

            // $211A - M7SEL - Mode 7 Settings
            0x211A => {
                self.m7sel = val;
            }

            // $211B - M7A - Mode 7 Matrix A (2 writes, low then high byte)
            0x211B => {
                self.m7a = ((val as i16) << 8) | (self.m7_prev as i16);
                self.m7_prev = val;
            }

            // $211C - M7B - Mode 7 Matrix B (2 writes, low then high byte)
            0x211C => {
                self.m7b = ((val as i16) << 8) | (self.m7_prev as i16);
                self.m7_prev = val;
            }

            // $211D - M7C - Mode 7 Matrix C (2 writes, low then high byte)
            0x211D => {
                self.m7c = ((val as i16) << 8) | (self.m7_prev as i16);
                self.m7_prev = val;
            }

            // $211E - M7D - Mode 7 Matrix D (2 writes, low then high byte)
            0x211E => {
                self.m7d = ((val as i16) << 8) | (self.m7_prev as i16);
                self.m7_prev = val;
            }

            // $211F - M7X - Mode 7 Center X (2 writes, low then high byte)
            0x211F => {
                self.m7x = ((val as i16) << 8) | (self.m7_prev as i16);
                self.m7_prev = val;
            }

            // $2120 - M7Y - Mode 7 Center Y (2 writes, low then high byte)
            0x2120 => {
                self.m7y = ((val as i16) << 8) | (self.m7_prev as i16);
                self.m7_prev = val;
            }

            // $2115 - VMAIN - VRAM Address Increment Mode
            0x2115 => {
                self.vmain = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!(
                        "SNES PPU: VMAIN=${:02X} (inc:{}, mapping:{}, inc_byte:{})",
                        val,
                        match val & 0x03 {
                            0 => 1,
                            1 => 32,
                            _ => 128,
                        },
                        (val >> 2) & 0x03,
                        if val & 0x80 != 0 { "high" } else { "low" }
                    )
                });
            }

            // $2116 - VMADDL - VRAM Address (low byte)
            0x2116 => {
                let current = self.vram_addr.get();
                self.vram_addr.set((current & 0xFF00) | val as u16);
                // Hardware prefetch: When VRAM address is set, the word at that address
                // is immediately read into the read buffer
                self.prefetch_vram();
            }

            // $2117 - VMADDH - VRAM Address (high byte)
            0x2117 => {
                let current = self.vram_addr.get();
                self.vram_addr.set((current & 0x00FF) | ((val as u16) << 8));
                // Hardware prefetch: When VRAM address is set, the word at that address
                // is immediately read into the read buffer
                self.prefetch_vram();
            }

            // $2118 - VMDATAL - VRAM Data Write (low byte)
            0x2118 => {
                // VRAM can only be written during VBlank or when screen is force blanked
                if !self.is_vram_accessible() {
                    log(LogCategory::PPU, LogLevel::Warn, || {
                        format!(
                            "SNES PPU: VRAM Write L attempted during active display (ignored) - addr ${:04X}",
                            self.vram_addr.get()
                        )
                    });
                    return; // Ignore write during active display
                }

                // Use remapped address for writing
                let orig_addr = self.vram_addr.get();
                let addr = self.get_remapped_vram_addr();
                self.vram[addr * 2] = val;
                log(LogCategory::PPU, LogLevel::Trace, || {
                    if orig_addr as usize != addr {
                        format!(
                            "SNES PPU: VRAM Write L ${:04X}->${:04X} = ${:02X} (remapped)",
                            orig_addr,
                            addr * 2,
                            val
                        )
                    } else {
                        format!("SNES PPU: VRAM Write L ${:04X} = ${:02X}", addr * 2, val)
                    }
                });
                // Auto-increment VRAM address if VMAIN bit 7 is CLEAR (increment on low byte write)
                // Hardware: bit 7 = 0 means increment after low byte, bit 7 = 1 means increment after high byte
                if self.vmain & 0x80 == 0 {
                    let current = self.vram_addr.get();
                    self.vram_addr
                        .set(current.wrapping_add(self.get_vram_increment()));
                }
            }

            // $2119 - VMDATAH - VRAM Data Write (high byte)
            0x2119 => {
                // VRAM can only be written during VBlank or when screen is force blanked
                if !self.is_vram_accessible() {
                    log(LogCategory::PPU, LogLevel::Warn, || {
                        format!(
                            "SNES PPU: VRAM Write H attempted during active display (ignored) - addr ${:04X}",
                            self.vram_addr.get()
                        )
                    });
                    return; // Ignore write during active display
                }

                // For high byte write, always use the current address (no subtraction needed)
                let orig_addr = self.vram_addr.get();
                let addr = self.get_remapped_vram_addr();
                self.vram[addr * 2 + 1] = val;
                log(LogCategory::PPU, LogLevel::Trace, || {
                    if orig_addr as usize != addr {
                        format!(
                            "SNES PPU: VRAM Write H ${:04X}->${:04X} = ${:02X} (remapped)",
                            orig_addr,
                            addr * 2 + 1,
                            val
                        )
                    } else {
                        format!(
                            "SNES PPU: VRAM Write H ${:04X} = ${:02X}",
                            addr * 2 + 1,
                            val
                        )
                    }
                });
                // Auto-increment VRAM address if VMAIN bit 7 is SET (increment on high byte write)
                // Hardware: bit 7 = 0 means increment after low byte, bit 7 = 1 means increment after high byte
                if self.vmain & 0x80 != 0 {
                    let current = self.vram_addr.get();
                    self.vram_addr
                        .set(current.wrapping_add(self.get_vram_increment()));
                }
            }

            // $2121 - CGADD - CGRAM Address
            0x2121 => {
                self.cgram_addr.set(val);
                self.cgram_write_latch = false; // Reset write latch
                self.cgram_read_latch.set(false); // Reset read latch
            }

            // $2122 - CGDATA - CGRAM Data Write
            0x2122 => {
                let cg_addr = self.cgram_addr.get();
                let addr = if self.cgram_write_latch {
                    // High byte
                    (cg_addr as usize * 2 + 1) % CGRAM_SIZE
                } else {
                    // Low byte
                    (cg_addr as usize * 2) % CGRAM_SIZE
                };

                self.cgram[addr] = val;

                // Log complete palette entry write (after high byte)
                if self.cgram_write_latch {
                    let color_addr = cg_addr as usize;
                    let low = self.cgram[(color_addr * 2) % CGRAM_SIZE] as u16;
                    let high = self.cgram[(color_addr * 2 + 1) % CGRAM_SIZE] as u16;
                    let color = low | (high << 8);
                    log(LogCategory::PPU, LogLevel::Debug, || {
                        format!(
                            "SNES PPU: CGRAM[{}] = ${:04X} (R:{} G:{} B:{})",
                            color_addr,
                            color,
                            color & 0x1F,
                            (color >> 5) & 0x1F,
                            (color >> 10) & 0x1F
                        )
                    });
                }

                // Toggle latch and increment address after high byte
                if self.cgram_write_latch {
                    self.cgram_addr.set(cg_addr.wrapping_add(1));
                }
                self.cgram_write_latch = !self.cgram_write_latch;
            }

            // $212C - TM - Main Screen Designation
            0x212C => {
                log(LogCategory::PPU, LogLevel::Info, || {
                    format!(
                        "SNES PPU: Main screen layers=${:02X} (BG1={} BG2={} BG3={} BG4={} OBJ={})",
                        val,
                        if val & 0x01 != 0 { "ON" } else { "OFF" },
                        if val & 0x02 != 0 { "ON" } else { "OFF" },
                        if val & 0x04 != 0 { "ON" } else { "OFF" },
                        if val & 0x08 != 0 { "ON" } else { "OFF" },
                        if val & 0x10 != 0 { "ON" } else { "OFF" }
                    )
                });
                self.tm = val;
            }

            // $2106 - MOSAIC - Mosaic Size and Enable
            0x2106 => {
                self.mosaic = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    let size = ((val >> 4) & 0x0F) + 1;
                    format!(
                        "SNES PPU: Mosaic size={}x{} (BG1={} BG2={} BG3={} BG4={})",
                        size,
                        size,
                        if val & 0x01 != 0 { "ON" } else { "OFF" },
                        if val & 0x02 != 0 { "ON" } else { "OFF" },
                        if val & 0x04 != 0 { "ON" } else { "OFF" },
                        if val & 0x08 != 0 { "ON" } else { "OFF" }
                    )
                });
            }

            // $2123-$212B - Window registers
            0x2123 => {
                self.w12sel = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!("SNES PPU: W12SEL (BG1/BG2 window) = ${:02X}", val)
                });
            }
            0x2124 => {
                self.w34sel = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!("SNES PPU: W34SEL (BG3/BG4 window) = ${:02X}", val)
                });
            }
            0x2125 => {
                self.wobjsel = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!("SNES PPU: WOBJSEL (OBJ/Color window) = ${:02X}", val)
                });
            }
            0x2126 => {
                self.wh0 = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!("SNES PPU: WH0 (Window 1 left) = ${:02X}", val)
                });
            }
            0x2127 => {
                self.wh1 = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!("SNES PPU: WH1 (Window 1 right) = ${:02X}", val)
                });
            }
            0x2128 => {
                self.wh2 = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!("SNES PPU: WH2 (Window 2 left) = ${:02X}", val)
                });
            }
            0x2129 => {
                self.wh3 = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!("SNES PPU: WH3 (Window 2 right) = ${:02X}", val)
                });
            }
            0x212A => {
                self.wbglog = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!("SNES PPU: WBGLOG (BG window logic) = ${:02X}", val)
                });
            }
            0x212B => {
                self.wobjlog = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!("SNES PPU: WOBJLOG (OBJ window logic) = ${:02X}", val)
                });
            }

            // $212D - TS - Sub-screen Designation
            0x212D => {
                self.ts = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!("SNES PPU: TS (Sub-screen) = ${:02X}", val)
                });
            }

            // $212E-$212F - Window mask designation
            0x212E => {
                self.tmw = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!("SNES PPU: TMW (Main screen window mask) = ${:02X}", val)
                });
            }
            0x212F => {
                self.tsw = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!("SNES PPU: TSW (Sub-screen window mask) = ${:02X}", val)
                });
            }

            // $2130-$2132 - Color math and screen mode registers
            // Color math is now fully implemented with per-pixel layer tracking
            0x2130 => {
                self.cgwsel = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    let direct_color = val & 0x03;
                    let prevent_math = (val & 0x40) != 0;
                    let math_clip_mode = (val >> 4) & 0x03;
                    let color_clip_mode = (val >> 6) & 0x03;
                    format!(
                        "SNES PPU: CGWSEL (Color math control) = ${:02X} [direct_color={}, prevent_math={}, math_clip={}, color_clip={}]",
                        val, direct_color, prevent_math,
                        match math_clip_mode {
                            0 => "always",
                            1 => "inside_window",
                            2 => "outside_window",
                            3 => "never",
                            _ => "?",
                        },
                        match color_clip_mode {
                            0 => "never",
                            1 => "outside_window",
                            2 => "inside_window",
                            3 => "always",
                            _ => "?",
                        }
                    )
                });
            }
            0x2131 => {
                self.cgadsub = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    let half = (val & 0x40) != 0;
                    let targets = [
                        if val & 0x01 != 0 { "BG1 " } else { "" },
                        if val & 0x02 != 0 { "BG2 " } else { "" },
                        if val & 0x04 != 0 { "BG3 " } else { "" },
                        if val & 0x08 != 0 { "BG4 " } else { "" },
                        if val & 0x10 != 0 { "OBJ " } else { "" },
                        if val & 0x20 != 0 { "backdrop " } else { "" },
                    ]
                    .concat();
                    format!(
                        "SNES PPU: CGADSUB (Color math designation) = ${:02X} [{}{}, targets: {}]",
                        val,
                        if val & 0x80 != 0 { "subtract" } else { "add" },
                        if half { ", half" } else { "" },
                        if targets.is_empty() {
                            "none"
                        } else {
                            targets.trim_end()
                        }
                    )
                });
            }
            0x2132 => {
                self.coldata = val;
                // Extract color components (5-bit each) based on which bits are set
                if val & 0x20 != 0 {
                    self.fixed_color_r = val & 0x1F;
                }
                if val & 0x40 != 0 {
                    self.fixed_color_g = val & 0x1F;
                }
                if val & 0x80 != 0 {
                    self.fixed_color_b = val & 0x1F;
                }
                log(LogCategory::PPU, LogLevel::Debug, || {
                    let components = [
                        if val & 0x20 != 0 { "R" } else { "" },
                        if val & 0x40 != 0 { "G" } else { "" },
                        if val & 0x80 != 0 { "B" } else { "" },
                    ]
                    .concat();
                    format!(
                        "SNES PPU: COLDATA (Fixed color) = ${:02X} -> RGB({},{},{}) [updated: {}]",
                        val,
                        self.fixed_color_r,
                        self.fixed_color_g,
                        self.fixed_color_b,
                        if components.is_empty() {
                            "none"
                        } else {
                            &components
                        }
                    )
                });
            }
            0x2133 => {
                // $2133 - SETINI - Screen mode/video select
                self.setini = val;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    let interlace = val & 0x01 != 0;
                    let obj_interlace = val & 0x02 != 0;
                    let overscan = val & 0x04 != 0;
                    let pseudo_hires = val & 0x08 != 0;
                    let extbg = val & 0x40 != 0;

                    let mut flags = Vec::new();
                    if interlace {
                        flags.push("interlace");
                    }
                    if obj_interlace {
                        flags.push("obj-interlace");
                    }
                    if overscan {
                        flags.push("overscan");
                    }
                    if pseudo_hires {
                        flags.push("pseudo-hires");
                    }
                    if extbg {
                        flags.push("extbg");
                    }

                    let flags_str = if flags.is_empty() {
                        "none".to_string()
                    } else {
                        flags.join(" ")
                    };

                    format!("SNES PPU: SETINI = ${:02X} ({})", val, flags_str)
                });
            }

            // Other registers - stub (just accept writes)
            _ => {
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!(
                        "SNES PPU: Unhandled register write: 0x{:04X} = 0x{:02X}",
                        addr, val
                    )
                });
            }
        }
    }

    /// Read from PPU registers
    pub fn read_register(&self, addr: u16) -> u8 {
        match addr {
            // $2134 - MPYL - Mode 7 Multiplication Result (low byte)
            // Result = M7A * (M7B >> 8), signed 24-bit
            0x2134 => {
                let result = self.get_mode7_multiply_result();
                (result & 0xFF) as u8
            }

            // $2135 - MPYM - Mode 7 Multiplication Result (middle byte)
            0x2135 => {
                let result = self.get_mode7_multiply_result();
                ((result >> 8) & 0xFF) as u8
            }

            // $2136 - MPYH - Mode 7 Multiplication Result (high byte)
            0x2136 => {
                let result = self.get_mode7_multiply_result();
                ((result >> 16) & 0xFF) as u8
            }

            // $2137 - SLHV - Software Latch for H/V Counter
            0x2137 => {
                // Reading this register latches H/V counter values
                // Store current counter values into latched values
                self.h_counter_latched.set(self.h_counter);
                self.v_counter_latched.set(self.v_counter);
                // Set counter latch flag (bit 6 of $213F)
                self.counter_latch_flag.set(true);
                // Reset toggle to prepare for reading low byte first
                self.hv_latch_toggle.set(false);
                0 // Reading $2137 always returns 0 (write-only functionality)
            }

            // $2138 - OAMDATAREAD - OAM Data Read
            0x2138 => {
                let addr = self.oam_addr.get() as usize;
                // The high table is mirrored through the upper half
                let index = if addr & 0x200 != 0 {
                    0x200 | (addr & 0x1F)
                } else {
                    addr
                };
                self.oam_addr.set((addr as u16 + 1) & 0x3FF);
                self.oam[index]
            }

            // $2139 - VMDATALREAD - VRAM Data Read (low byte)
            0x2139 => {
                // Return buffered low byte (hardware prefetch behavior)
                let result = (self.vram_read_buffer.get() & 0xFF) as u8;
                // Increment mode 0 (after low byte): the buffer is reloaded
                // from the current address *before* it is incremented, so the
                // first word after setting VMADD is returned twice (hence the
                // customary dummy read).
                if self.vmain & 0x80 == 0 {
                    self.prefetch_vram();
                    let current = self.vram_addr.get();
                    self.vram_addr
                        .set(current.wrapping_add(self.get_vram_increment()));
                }
                result
            }

            // $213A - VMDATAHREAD - VRAM Data Read (high byte)
            0x213A => {
                // Return buffered high byte
                let result = (self.vram_read_buffer.get() >> 8) as u8;
                // Increment mode 1 (after high byte): reload the buffer from
                // the current address, then increment (see $2139).
                if self.vmain & 0x80 != 0 {
                    self.prefetch_vram();
                    let current = self.vram_addr.get();
                    self.vram_addr
                        .set(current.wrapping_add(self.get_vram_increment()));
                }
                result
            }

            // $213B - CGDATAREAD - CGRAM Data Read
            // Uses its own read latch (separate from write latch)
            // Auto-increments cgram_addr after reading high byte
            0x213B => {
                let cg_addr = self.cgram_addr.get();
                let read_latch = self.cgram_read_latch.get();
                let addr = if read_latch {
                    (cg_addr as usize * 2 + 1) % CGRAM_SIZE
                } else {
                    (cg_addr as usize * 2) % CGRAM_SIZE
                };
                let result = self.cgram[addr];
                // Toggle read latch and increment address after high byte
                if read_latch {
                    self.cgram_addr.set(cg_addr.wrapping_add(1));
                }
                self.cgram_read_latch.set(!read_latch);
                result
            }

            // $213C - OPHCT - Horizontal Counter
            // Returns latched H counter value, alternating between low and high byte
            // 9-bit value (0-339), requires two reads to get full value
            0x213C => {
                let value = self.h_counter_latched.get();
                let toggle = self.hv_latch_toggle.get();

                // Return low byte first, then high byte (bit 8 only)
                let result = if !toggle {
                    // Low byte (bits 0-7)
                    (value & 0xFF) as u8
                } else {
                    // High byte (bit 8 only, in bit 0 position)
                    ((value >> 8) & 0x01) as u8
                };

                // Toggle for next read
                self.hv_latch_toggle.set(!toggle);
                result
            }

            // $213D - OPVCT - Vertical Counter
            // Returns latched V counter value, alternating between low and high byte
            // 9-bit value (0-261), requires two reads to get full value
            0x213D => {
                let value = self.v_counter_latched.get();
                let toggle = self.hv_latch_toggle.get();

                // Return low byte first, then high byte (bit 8 only)
                let result = if !toggle {
                    // Low byte (bits 0-7)
                    (value & 0xFF) as u8
                } else {
                    // High byte (bit 8 only, in bit 0 position)
                    ((value >> 8) & 0x01) as u8
                };

                // Toggle for next read
                self.hv_latch_toggle.set(!toggle);
                result
            }

            // $213E - STAT77 - PPU Status
            0x213E => {
                // Bit 7: Time over flag - more than 34 8x8 tiles on any scanline
                // Bit 6: Range over flag - more than 32 sprites on any scanline
                // Bits 0-5: PPU version
                let time_over = if self.sprite_time_over { 0x80 } else { 0x00 };
                let range_over = if self.sprite_range_over { 0x40 } else { 0x00 };
                time_over | range_over | 0x01 // Version 1
            }

            // $213F - STAT78 - PPU2 Status Register
            0x213F => {
                // Bit 7: Interlace field (even/odd, toggles each frame)
                // Bit 6: External latch flag (set by $2137 read, cleared by reading $213F)
                // Bit 4: PAL (1) or NTSC (0)
                // Bits 0-3: PPU2 chip version number
                let field = if self.interlace_field { 0x80 } else { 0x00 };
                let latch = if self.counter_latch_flag.get() {
                    0x40
                } else {
                    0x00
                };
                // Clear counter latch flag on read
                self.counter_latch_flag.set(false);
                // Reset H/V counter toggle so next $213C/$213D read starts with low byte
                self.hv_latch_toggle.set(false);
                let pal = if self.pal { 0x10 } else { 0x00 };
                field | latch | pal | 0x01 // Version 1
            }

            // $4212 - HVBJOY - H/V-Blank and Joypad Status
            0x4212 => {
                // Bit 7: V-blank flag
                // Bit 6: H-blank flag
                // Bit 0: Joypad auto-read in progress
                self.hvbjoy
            }

            // Most PPU registers are write-only
            // Return open bus value (last written value) for undefined reads
            _ => {
                if (0x2100..=0x213F).contains(&addr) {
                    self.ppu1_open_bus
                } else {
                    self.ppu2_open_bus
                }
            }
        }
    }

    /// Update H/V counters based on elapsed cycles
    ///
    /// This should be called periodically by the system to update the beam position.
    /// The SNES has 262 scanlines (V=0-261) and 340 dots per scanline (H=0-339).
    ///
    /// # Arguments
    /// * `scanline` - Current scanline number (0-261)
    /// * `dot` - Current horizontal dot position (0-339)
    pub fn update_counters(&mut self, scanline: u16, dot: u16) {
        self.v_counter = scanline;
        self.h_counter = dot;
    }

    /// Get remapped VRAM address based on VMAIN bits 2-3
    /// This handles the address translation used for efficient tilemap writing
    ///
    /// Address Remapping (bits 2-3):
    /// - 00: No remapping
    /// - 01: Remap addressing aaaaaaaaBBBccccc => aaaaaaaacccccBBB
    /// - 10: Remap addressing aaaaaaaBBBBcccc => aaaaaaaccccBBBB  
    /// - 11: Remap addressing aaaaaaBBBBBccccc => aaaaaacccccBBBBB
    ///
    /// Reference: https://snes.nesdev.org/wiki/PPU_registers#VMAIN_-_Video_Port_Control
    fn get_remapped_vram_addr(&self) -> usize {
        let addr = self.vram_addr.get() as usize;
        let mapping = (self.vmain >> 2) & 0x03;

        let remapped = match mapping {
            0 => addr, // No remapping
            1 => {
                // Mode 1: aaaaaaaaBBBccccc => aaaaaaaacccccBBB (8-bit)
                // Takes bits 5-7 (BBB) and bits 0-4 (ccccc) and swaps them
                (addr & 0xFF00) | ((addr & 0x00E0) >> 5) | ((addr & 0x001F) << 3)
            }
            2 => {
                // Mode 2: aaaaaaaBBBcccccc => aaaaaaaccccccBBB (9-bit)
                // BBB is always 3 bits (bits 6-8), cccccc is 6 bits (bits 0-5)
                // Rotate the low 9 bits: move BBB to the bottom
                (addr & 0xFE00) | ((addr & 0x01C0) >> 6) | ((addr & 0x003F) << 3)
            }
            3 => {
                // Mode 3: aaaaaaBBBccccccc => aaaaaacccccccBBB (10-bit)
                // BBB is always 3 bits (bits 7-9), ccccccc is 7 bits (bits 0-6)
                // Rotate the low 10 bits: move BBB to the bottom
                (addr & 0xFC00) | ((addr & 0x0380) >> 7) | ((addr & 0x007F) << 3)
            }
            _ => addr,
        };

        remapped % (VRAM_SIZE / 2)
    }

    /// Get VRAM address increment amount based on VMAIN register
    #[inline]
    fn get_vram_increment(&self) -> u16 {
        match self.vmain & 0x03 {
            0 => 1,   // Increment by 1 word
            1 => 32,  // Increment by 32 words
            _ => 128, // Increment by 128 words (both 2 and 3)
        }
    }

    /// Calculate Mode 7 multiplication result
    /// Result = M7A * (M7B >> 8), signed 24-bit
    /// M7A is signed 16-bit, M7B high byte is treated as signed 8-bit
    fn get_mode7_multiply_result(&self) -> i32 {
        // M7A is a signed 16-bit value
        let m7a = self.m7a as i32;
        // Extract high byte of M7B and treat as signed 8-bit value
        let m7b_high_byte = (self.m7b >> 8) as i8;
        // The result is a signed 24-bit value
        m7a * (m7b_high_byte as i32)
    }

    /// Set V-blank flag (called by system during vertical blanking)
    pub fn set_vblank(&mut self, vblank: bool) {
        if vblank {
            // The OAM address is reloaded at the start of vblank unless the
            // screen is in forced blank
            if self.screen_display & 0x80 == 0 {
                self.oam_addr.set(self.oam_base << 1);
            }
            self.nmi_flag.set(true);
            self.hvbjoy |= 0x80; // Set V-blank bit
                                 // Trigger NMI if enabled
            if self.nmi_enable {
                self.nmi_pending = true;
            }
        } else {
            self.hvbjoy &= !0x80; // Clear V-blank bit
                                  // Reference: "The internal timer sets its NMI output high at H=0 V=0"
                                  // Clear NMI flag at start of new frame (V=0 H=0)
            self.nmi_flag.set(false);
            // Clear sprite overflow flags at start of new frame
            self.sprite_time_over = false;
            self.sprite_range_over = false;
            // Toggle interlace field each frame (used by $213F bit 7)
            self.interlace_field = !self.interlace_field;
        }
    }

    /// Set H-blank flag (called by system during horizontal blanking)
    pub fn set_hblank(&mut self, hblank: bool) {
        if hblank {
            self.hvbjoy |= 0x40; // Set H-blank bit
        } else {
            self.hvbjoy &= !0x40; // Clear H-blank bit
        }
    }

    /// Check if NMI is pending and consume the flag
    pub fn take_nmi_pending(&mut self) -> bool {
        let pending = self.nmi_pending;
        self.nmi_pending = false;
        pending
    }

    /// If NMI is enabled during VBlank, trigger a pending NMI immediately.
    pub fn notify_nmi_enable(&mut self, enabled: bool) {
        if enabled && self.nmi_flag.get() {
            self.nmi_pending = true;
        }
    }

    /// Clear NMI flag (called when $4210 is read)
    pub fn clear_nmi_flag(&self) {
        self.nmi_flag.set(false);
    }

    /// Get tile viewer data for debugging
    pub fn get_tile_viewer_data(&self) -> crate::TileViewerData {
        // Convert CGRAM colors to RGB
        let mut palette = Vec::new();
        for i in 0..256 {
            let idx = i * 2;
            if idx + 1 < self.cgram.len() {
                let low = self.cgram[idx] as u16;
                let high = self.cgram[idx + 1] as u16;
                let bgr15 = low | (high << 8);

                // Convert 15-bit BGR to 32-bit ARGB
                let r = ((bgr15 & 0x1F) as u32) << 3;
                let g = (((bgr15 >> 5) & 0x1F) as u32) << 3;
                let b = (((bgr15 >> 10) & 0x1F) as u32) << 3;
                // Expand 5-bit to 8-bit
                let r = r | (r >> 5);
                let g = g | (g >> 5);
                let b = b | (b >> 5);
                palette.push(0xFF000000 | (r << 16) | (g << 8) | b);
            } else {
                palette.push(0xFF000000); // Black
            }
        }

        crate::TileViewerData {
            vram: self.vram.to_vec(),
            cgram: self.cgram.to_vec(),
            oam: self.oam.to_vec(),
            palette,
            bg_mode: self.bgmode & 0x07,
            screen_enabled: (self.screen_display & 0x80) == 0,
            bg1sc: self.bg1sc,
            bg2sc: self.bg2sc,
            bg3sc: self.bg3sc,
            bg4sc: self.bg4sc,
            bg12nba: self.bg12nba,
            bg34nba: self.bg34nba,
            bg1_hofs: self.bg1_hofs,
            bg1_vofs: self.bg1_vofs,
            bg2_hofs: self.bg2_hofs,
            bg2_vofs: self.bg2_vofs,
            bg3_hofs: self.bg3_hofs,
            bg3_vofs: self.bg3_vofs,
            bg4_hofs: self.bg4_hofs,
            bg4_vofs: self.bg4_vofs,
            tm: self.tm,
        }
    }

    /// Check if VRAM is accessible.
    ///
    /// On real hardware, VRAM access via $2118/$2119 is available during VBlank,
    /// during HBlank, or when the screen is force-blanked.
    fn is_vram_accessible(&self) -> bool {
        // Force blank: bit 7 of screen_display register ($2100)
        let force_blank = (self.screen_display & 0x80) != 0;
        // VBlank: bit 7 of HVBJOY register ($4212)
        let in_vblank = (self.hvbjoy & 0x80) != 0;
        // HBlank: bit 6 of HVBJOY register ($4212)
        let in_hblank = (self.hvbjoy & 0x40) != 0;

        force_blank || in_vblank || in_hblank
    }

    /// Prefetch VRAM word at current address into read buffer
    /// Hardware behavior: When VRAM address is set or after a read, the word at that
    /// address is immediately loaded into the read buffer for subsequent read operations
    fn prefetch_vram(&self) {
        // Apply address remapping for CPU access
        let addr = self.get_remapped_vram_addr();
        let low_byte = self.vram.get(addr * 2).copied().unwrap_or(0);
        let high_byte = self.vram.get(addr * 2 + 1).copied().unwrap_or(0);
        self.vram_read_buffer
            .set((low_byte as u16) | ((high_byte as u16) << 8));
    }
}

impl Default for Ppu {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ppu_creation() {
        let ppu = Ppu::new();
        assert_eq!(ppu.vram.len(), VRAM_SIZE);
        assert_eq!(ppu.cgram.len(), CGRAM_SIZE);
        assert_eq!(ppu.screen_display, 0x80); // Screen blanked by default
    }

    #[test]
    fn test_vram_write() {
        let mut ppu = Ppu::new();

        // Set VRAM address to $1000
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x10);

        // Write data
        ppu.write_register(0x2118, 0xAA);
        ppu.write_register(0x2119, 0xBB);

        // Check that data was written and address incremented
        assert_eq!(ppu.vram[0x1000 * 2], 0xAA);
        assert_eq!(ppu.vram[0x1000 * 2 + 1], 0xBB);
        assert_eq!(ppu.vram_addr.get(), 0x1001); // Incremented after low byte write
    }

    #[test]
    fn test_cgram_write() {
        let mut ppu = Ppu::new();

        // Set CGRAM address to color 1
        ppu.write_register(0x2121, 0x01);

        // Write color (white: $7FFF)
        ppu.write_register(0x2122, 0xFF); // Low byte
        ppu.write_register(0x2122, 0x7F); // High byte

        // Check that color was written
        assert_eq!(ppu.cgram[2], 0xFF);
        assert_eq!(ppu.cgram[3], 0x7F);
        assert_eq!(ppu.cgram_addr.get(), 0x02); // Incremented
    }

    #[test]
    fn test_bg_registers() {
        let mut ppu = Ppu::new();

        // Test BGMODE register
        ppu.write_register(0x2105, 0x03); // Mode 3
        assert_eq!(ppu.bgmode, 0x03);

        // Test BG tilemap registers
        ppu.write_register(0x2107, 0x04); // BG1 tilemap at $0800
        ppu.write_register(0x2108, 0x08); // BG2 tilemap at $1000
        assert_eq!(ppu.bg1sc, 0x04);
        assert_eq!(ppu.bg2sc, 0x08);

        // Test BG CHR registers
        ppu.write_register(0x210B, 0x12); // BG1 CHR at $2000, BG2 CHR at $4000
        assert_eq!(ppu.bg12nba, 0x12);

        // Test main screen designation
        ppu.write_register(0x212C, 0x01); // Enable BG1
        assert_eq!(ppu.tm, 0x01);
    }

    #[test]
    fn test_scroll_registers() {
        let mut ppu = Ppu::new();

        // Test BG1 horizontal scroll (2-write protocol)
        ppu.write_register(0x210D, 0x34); // Low byte
        ppu.write_register(0x210D, 0x12); // High byte (only bits 0-1 used)
        assert_eq!(ppu.bg1_hofs, 0x0234); // 10-bit value

        // Test BG1 vertical scroll
        ppu.write_register(0x210E, 0x78); // Low byte
        ppu.write_register(0x210E, 0x01); // High byte
        assert_eq!(ppu.bg1_vofs, 0x0178);

        // Test BG2 scrolls
        ppu.write_register(0x210F, 0xFF); // HOFS low
        ppu.write_register(0x210F, 0x03); // HOFS high
        assert_eq!(ppu.bg2_hofs, 0x03FF); // Max 10-bit value

        ppu.write_register(0x2110, 0x00); // VOFS low
        ppu.write_register(0x2110, 0x00); // VOFS high
        assert_eq!(ppu.bg2_vofs, 0x0000);

        // Test BG3 and BG4
        ppu.write_register(0x2111, 0x10); // BG3 HOFS
        ppu.write_register(0x2111, 0x00);
        assert_eq!(ppu.bg3_hofs, 0x0010);

        ppu.write_register(0x2112, 0x20); // BG3 VOFS
        ppu.write_register(0x2112, 0x00);
        assert_eq!(ppu.bg3_vofs, 0x0020);

        ppu.write_register(0x2113, 0x30); // BG4 HOFS
        ppu.write_register(0x2113, 0x00);
        assert_eq!(ppu.bg4_hofs, 0x0030);

        ppu.write_register(0x2114, 0x40); // BG4 VOFS
        ppu.write_register(0x2114, 0x00);
        assert_eq!(ppu.bg4_vofs, 0x0040);
    }

    #[test]
    fn test_oam_registers() {
        let mut ppu = Ppu::new();

        // Test OBSEL register
        ppu.write_register(0x2101, 0xE3);
        assert_eq!(ppu.obsel, 0xE3);

        // Test OAM address registers
        ppu.write_register(0x2102, 0x40); // Low byte
        ppu.write_register(0x2103, 0x01); // High byte (only bit 0 used)
                                          // $2102/$2103 hold a word address: word $140 is byte $280, which
                                          // lies in the high table (mirrored every 32 bytes)
        assert_eq!(ppu.oam_base, 0x0140);
        assert_eq!(ppu.oam_addr.get(), 0x0280);
        ppu.write_register(0x2104, 0xAA);
        ppu.write_register(0x2104, 0xBB);
        assert_eq!(ppu.oam[0x0200], 0xAA);
        assert_eq!(ppu.oam[0x0201], 0xBB);
        assert_eq!(ppu.oam_addr.get(), 0x0282);

        // Low table: word $17 is byte $2E. The first write only fills the
        // latch, the second stores both bytes.
        ppu.write_register(0x2102, 0x17);
        ppu.write_register(0x2103, 0x00);
        ppu.write_register(0x2104, 0x12);
        assert_eq!(ppu.oam[0x2E], 0x00);
        ppu.write_register(0x2104, 0x34);
        assert_eq!(ppu.oam[0x2E], 0x12);
        assert_eq!(ppu.oam[0x2F], 0x34);
        assert_eq!(ppu.oam_addr.get(), 0x30);

        // The address is reloaded at the start of vblank, but not in forced blank
        ppu.write_register(0x2100, 0x0F);
        ppu.set_vblank(true);
        assert_eq!(ppu.oam_addr.get(), 0x2E);
        ppu.write_register(0x2104, 0x56);
        ppu.write_register(0x2100, 0x8F);
        ppu.set_vblank(false);
        ppu.set_vblank(true);
        assert_eq!(ppu.oam_addr.get(), 0x2F);
    }

    #[test]
    fn test_vmain_register() {
        let mut ppu = Ppu::new();

        // Test default VMAIN (0x80 - increment on low byte)
        assert_eq!(ppu.vmain, 0x80);
        assert_eq!(ppu.get_vram_increment(), 1);

        // Test increment mode 0 (increment by 1)
        ppu.write_register(0x2115, 0x00);
        assert_eq!(ppu.vmain, 0x00);
        assert_eq!(ppu.get_vram_increment(), 1);

        // Test increment mode 1 (increment by 32)
        ppu.write_register(0x2115, 0x01);
        assert_eq!(ppu.vmain, 0x01);
        assert_eq!(ppu.get_vram_increment(), 32);

        // Test increment mode 2 (increment by 128)
        ppu.write_register(0x2115, 0x02);
        assert_eq!(ppu.vmain, 0x02);
        assert_eq!(ppu.get_vram_increment(), 128);

        // Test increment mode 3 (also increment by 128)
        ppu.write_register(0x2115, 0x03);
        assert_eq!(ppu.vmain, 0x03);
        assert_eq!(ppu.get_vram_increment(), 128);

        // Test increment on high byte (VMAIN bit 7 SET = increment after high byte write)
        ppu.write_register(0x2115, 0x80); // Bit 7 = 1: increment on high byte
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x10); // Address $1000
        ppu.write_register(0x2118, 0xAA); // Write low byte
        assert_eq!(ppu.vram_addr.get(), 0x1000); // Should not increment yet (bit 7=1)
        ppu.write_register(0x2119, 0xBB); // Write high byte
        assert_eq!(ppu.vram_addr.get(), 0x1001); // Should increment after high byte (bit 7=1)

        // Test increment on low byte (VMAIN bit 7 CLEAR = increment after low byte write)
        ppu.write_register(0x2115, 0x00); // Bit 7 = 0: increment on low byte
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x20); // Address $2000
        ppu.write_register(0x2118, 0xCC); // Write low byte
        assert_eq!(ppu.vram_addr.get(), 0x2001); // Should increment after low byte (bit 7=0)
    }

    #[test]
    fn test_vram_read_registers() {
        let mut ppu = Ppu::new();

        // Set up some test data in VRAM
        ppu.vram[0x1000 * 2] = 0xAA;
        ppu.vram[0x1000 * 2 + 1] = 0xBB;
        ppu.vram[0x1002 * 2] = 0xCC;
        ppu.vram[0x1002 * 2 + 1] = 0xDD;

        // Set VRAM address to $1000 - this should prefetch $1000
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x10);

        // Read low byte - should return prefetched value
        let low = ppu.read_register(0x2139);
        assert_eq!(low, 0xAA);

        // Read high byte - should return prefetched high byte and auto-increment address
        let high = ppu.read_register(0x213A);
        assert_eq!(high, 0xBB);

        // Address should have auto-incremented to $1001 after high byte read
        assert_eq!(ppu.vram_addr.get(), 0x1001);
    }

    #[test]
    fn test_vram_read_buffer_prefetch() {
        let mut ppu = Ppu::new();

        // Set up test data
        ppu.vram[0x2000 * 2] = 0x11;
        ppu.vram[0x2000 * 2 + 1] = 0x22;
        ppu.vram[0x2001 * 2] = 0x33;
        ppu.vram[0x2001 * 2 + 1] = 0x44;

        // Set VRAM address - should prefetch $2000 (0x2211)
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x20);

        // Read both bytes
        let low1 = ppu.read_register(0x2139);
        let high1 = ppu.read_register(0x213A);
        assert_eq!(low1, 0x11);
        assert_eq!(high1, 0x22);

        // The read reloaded the buffer from $2000 before incrementing, so the
        // first word comes back twice (the reason for the usual dummy read).
        assert_eq!(ppu.read_register(0x2139), 0x11);
        assert_eq!(ppu.read_register(0x213A), 0x22);

        // Then the word at $2001 follows.
        let low2 = ppu.read_register(0x2139);
        let high2 = ppu.read_register(0x213A);
        assert_eq!(low2, 0x33);
        assert_eq!(high2, 0x44);
    }

    #[test]
    fn test_vram_write_read_consistency() {
        let mut ppu = Ppu::new();

        // Force blank to allow VRAM writes
        ppu.write_register(0x2100, 0x80);

        // Write data to VRAM with increment on high byte (VMAIN bit 7 = 1)
        ppu.write_register(0x2115, 0x80);
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x30);
        ppu.write_register(0x2118, 0x12);
        ppu.write_register(0x2119, 0x34);

        // Address should have incremented to $3001 after high byte write
        assert_eq!(ppu.vram_addr.get(), 0x3001);

        // Write another word
        ppu.write_register(0x2118, 0x56);
        ppu.write_register(0x2119, 0x78);

        // Read back the data - reset address to $3000
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x30);

        // Dummy read: returns the word prefetched when the address was set
        assert_eq!(ppu.read_register(0x2139), 0x12);
        assert_eq!(ppu.read_register(0x213A), 0x34);

        // First word again (buffer reloaded before the increment)
        assert_eq!(ppu.read_register(0x2139), 0x12);
        assert_eq!(ppu.read_register(0x213A), 0x34);

        // Second word
        assert_eq!(ppu.read_register(0x2139), 0x56);
        assert_eq!(ppu.read_register(0x213A), 0x78);
    }

    #[test]
    fn test_cgram_read_register() {
        let mut ppu = Ppu::new();

        // Write a color to CGRAM
        ppu.write_register(0x2121, 0x05); // Address color 5
        ppu.write_register(0x2122, 0x1F); // Red low byte
        ppu.write_register(0x2122, 0x00); // Red high byte

        // Reset address to color 5
        ppu.write_register(0x2121, 0x05);

        // Read the color back
        let low = ppu.read_register(0x213B);
        assert_eq!(low, 0x1F);
    }

    #[test]
    fn test_oam_read_register() {
        let mut ppu = Ppu::new();

        // Write a pair of bytes to OAM (main table uses 2-write latching)
        ppu.write_register(0x2102, 0x10); // OAM address $10
        ppu.write_register(0x2103, 0x00);
        ppu.write_register(0x2104, 0xAB); // Even byte: buffered in latch
        ppu.write_register(0x2104, 0xCD); // Odd byte: commits both to OAM[0x10]=0xAB, OAM[0x11]=0xCD

        // Reset address to read back
        ppu.write_register(0x2102, 0x10);
        ppu.write_register(0x2103, 0x00);

        // Read back (auto-increments after each read)
        let val = ppu.read_register(0x2138);
        assert_eq!(val, 0xAB);
        let val2 = ppu.read_register(0x2138);
        assert_eq!(val2, 0xCD);
    }

    #[test]
    fn test_status_registers() {
        let mut ppu = Ppu::new();

        // Test STAT77 (PPU version)
        let stat77 = ppu.read_register(0x213E);
        assert_eq!(stat77 & 0x0F, 0x01); // Version 1

        // Test STAT78 ($213F) - PPU2 status register
        // Bit 7: interlace field, bit 6: counter latch flag, bit 4: PAL, bits 0-3: version
        let stat78 = ppu.read_register(0x213F);
        assert_eq!(stat78 & 0x0F, 0x01); // Version 1
        assert_eq!(stat78 & 0x10, 0x00); // NTSC mode
        ppu.pal = true;
        assert_eq!(ppu.read_register(0x213F) & 0x10, 0x10);
        assert_eq!(stat78 & 0x80, 0x00); // interlace_field starts false

        // Interlace field toggles at start of each frame (when vblank ends)
        ppu.set_vblank(true); // Enter vblank (no toggle yet)
        ppu.set_vblank(false); // Start of new frame → toggle
        let stat78_toggled = ppu.read_register(0x213F);
        assert_eq!(stat78_toggled & 0x80, 0x80); // interlace_field now true

        // Counter latch flag: set by reading $2137, cleared by reading $213F
        ppu.read_register(0x2137); // Latch H/V counters
        let stat78_latch = ppu.read_register(0x213F);
        assert_eq!(stat78_latch & 0x40, 0x40); // Latch flag set
                                               // Reading $213F clears the latch flag
        let stat78_cleared = ppu.read_register(0x213F);
        assert_eq!(stat78_cleared & 0x40, 0x00); // Latch flag cleared
    }

    #[test]
    fn test_hvbjoy_register() {
        let mut ppu = Ppu::new();

        // Initially no flags should be set
        let hvbjoy = ppu.read_register(0x4212);
        assert_eq!(hvbjoy, 0x00);

        // Set V-blank
        ppu.set_vblank(true);
        let hvbjoy_vblank = ppu.read_register(0x4212);
        assert_eq!(hvbjoy_vblank & 0x80, 0x80);

        // Set H-blank
        ppu.set_hblank(true);
        let hvbjoy_both = ppu.read_register(0x4212);
        assert_eq!(hvbjoy_both & 0xC0, 0xC0); // Both V-blank and H-blank set

        // Clear V-blank
        ppu.set_vblank(false);
        let hvbjoy_hblank = ppu.read_register(0x4212);
        assert_eq!(hvbjoy_hblank & 0x80, 0x00); // V-blank clear
        assert_eq!(hvbjoy_hblank & 0x40, 0x40); // H-blank still set
    }

    #[test]
    fn test_vram_write_protection() {
        let mut ppu = Ppu::new();

        // Test 1: VRAM writes should fail during active display (screen enabled, not in blanking)
        ppu.write_register(0x2100, 0x0F); // Enable screen, full brightness
        ppu.set_vblank(false);
        ppu.set_hblank(false);

        // Try to write to VRAM during active display
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x10);
        ppu.write_register(0x2118, 0xAA); // Should be ignored
        ppu.write_register(0x2119, 0xBB); // Should be ignored

        // Data should NOT have been written
        assert_eq!(ppu.vram[0x1000 * 2], 0x00);
        assert_eq!(ppu.vram[0x1000 * 2 + 1], 0x00);

        // Test 2: VRAM writes should succeed during V-blank
        ppu.set_vblank(true);
        ppu.write_register(0x2118, 0xCC);
        ppu.write_register(0x2119, 0xDD);

        // Data should have been written
        assert_eq!(ppu.vram[0x1000 * 2], 0xCC);
        assert_eq!(ppu.vram[0x1000 * 2 + 1], 0xDD);

        // Test 3: VRAM writes should succeed during H-blank
        ppu.set_vblank(false);
        ppu.set_hblank(true);
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x20);
        ppu.write_register(0x2118, 0xEE);
        ppu.write_register(0x2119, 0xFF);

        // Data should have been written
        assert_eq!(ppu.vram[0x2000 * 2], 0xEE);
        assert_eq!(ppu.vram[0x2000 * 2 + 1], 0xFF);

        // Test 4: VRAM writes should succeed when screen is force-blanked
        ppu.write_register(0x2100, 0x80); // Force blank
        ppu.set_vblank(false);
        ppu.set_hblank(false);
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x30);
        ppu.write_register(0x2118, 0x11);
        ppu.write_register(0x2119, 0x22);

        // Data should have been written
        assert_eq!(ppu.vram[0x3000 * 2], 0x11);
        assert_eq!(ppu.vram[0x3000 * 2 + 1], 0x22);
    }

    #[test]
    fn test_sprite_overflow_flags() {
        let mut ppu = Ppu::new();

        // Initially no overflow flags should be set
        let stat77 = ppu.read_register(0x213E);
        assert_eq!(stat77 & 0x80, 0x00); // Time over clear
        assert_eq!(stat77 & 0x40, 0x00); // Range over clear

        // Simulate sprite overflow by setting the flags directly
        ppu.sprite_time_over = true;
        ppu.sprite_range_over = true;

        let stat77_overflow = ppu.read_register(0x213E);
        assert_eq!(stat77_overflow & 0x80, 0x80); // Time over set
        assert_eq!(stat77_overflow & 0x40, 0x40); // Range over set

        // Flags should be cleared at VBlank
        ppu.set_vblank(false); // Clearing VBlank (start of frame) clears overflow flags
        assert!(!ppu.sprite_time_over);
        assert!(!ppu.sprite_range_over);

        let stat77_cleared = ppu.read_register(0x213E);
        assert_eq!(stat77_cleared & 0x80, 0x00); // Time over cleared
        assert_eq!(stat77_cleared & 0x40, 0x00); // Range over cleared
    }

    #[test]
    fn test_mode7_matrix_registers() {
        let mut ppu = Ppu::new();

        // Test M7A register (2-byte write)
        ppu.write_register(0x211B, 0x00); // Low byte
        ppu.write_register(0x211B, 0x01); // High byte
        assert_eq!(
            ppu.m7a, 0x0100,
            "M7A should be 0x0100 (1.0 in 8.8 fixed point)"
        );

        // Test M7B register
        ppu.write_register(0x211C, 0x80); // Low byte
        ppu.write_register(0x211C, 0x00); // High byte
        assert_eq!(
            ppu.m7b, 0x0080,
            "M7B should be 0x0080 (0.5 in 8.8 fixed point)"
        );

        // Test M7C register (negative value)
        ppu.write_register(0x211D, 0x00); // Low byte
        ppu.write_register(0x211D, 0xFF); // High byte (negative)
        assert_eq!(
            ppu.m7c, -256,
            "M7C should be -256 (-1.0 in 8.8 fixed point)"
        );

        // Test M7D register
        ppu.write_register(0x211E, 0x00); // Low byte
        ppu.write_register(0x211E, 0x02); // High byte
        assert_eq!(
            ppu.m7d, 0x0200,
            "M7D should be 0x0200 (2.0 in 8.8 fixed point)"
        );

        // Test M7X register
        ppu.write_register(0x211F, 0x80); // Low byte
        ppu.write_register(0x211F, 0x00); // High byte
        assert_eq!(ppu.m7x, 0x0080, "M7X should be 0x0080 (center X = 128)");

        // Test M7Y register
        ppu.write_register(0x2120, 0x70); // Low byte
        ppu.write_register(0x2120, 0x00); // High byte
        assert_eq!(ppu.m7y, 0x0070, "M7Y should be 0x0070 (center Y = 112)");

        // Test M7SEL register
        ppu.write_register(0x211A, 0x03); // Flip H and V
        assert_eq!(ppu.m7sel, 0x03, "M7SEL should be 0x03");
    }

    #[test]
    fn test_mode7_multiply_result() {
        let mut ppu = Ppu::new();

        // Helper to read and sign-extend 24-bit result to i32
        fn read_mode7_result(ppu: &Ppu) -> i32 {
            let result_low = ppu.read_register(0x2134) as u32;
            let result_mid = ppu.read_register(0x2135) as u32;
            let result_high = ppu.read_register(0x2136) as u32;
            let unsigned_result = result_low | (result_mid << 8) | (result_high << 16);
            // Sign-extend from 24-bit to 32-bit
            if unsigned_result & 0x800000 != 0 {
                (unsigned_result | 0xFF000000) as i32
            } else {
                unsigned_result as i32
            }
        }

        // Test 1: Simple positive multiplication
        // M7A = 0x0100 (1.0 in 8.8 fixed point = 256)
        // M7B = 0x0100 (high byte = 1)
        // Result = 256 * 1 = 256
        ppu.write_register(0x211B, 0x00); // M7A low
        ppu.write_register(0x211B, 0x01); // M7A high = 0x0100
        ppu.write_register(0x211C, 0x00); // M7B low
        ppu.write_register(0x211C, 0x01); // M7B high = 0x0100

        let result = read_mode7_result(&ppu);
        assert_eq!(result, 256, "256 * 1 should equal 256");

        // Test 2: Larger multiplication
        // M7A = 0x0200 (2.0 in 8.8 = 512)
        // M7B = 0x0300 (high byte = 3)
        // Result = 512 * 3 = 1536
        ppu.write_register(0x211B, 0x00); // M7A low
        ppu.write_register(0x211B, 0x02); // M7A high = 0x0200
        ppu.write_register(0x211C, 0x00); // M7B low
        ppu.write_register(0x211C, 0x03); // M7B high = 0x0300

        let result = read_mode7_result(&ppu);
        assert_eq!(result, 1536, "512 * 3 should equal 1536");

        // Test 3: Zero multiplication
        // M7A = 0x0100
        // M7B = 0x0000 (high byte = 0)
        // Result = 256 * 0 = 0
        ppu.write_register(0x211B, 0x00);
        ppu.write_register(0x211B, 0x01);
        ppu.write_register(0x211C, 0x00);
        ppu.write_register(0x211C, 0x00);

        let result = read_mode7_result(&ppu);
        assert_eq!(result, 0, "256 * 0 should equal 0");

        // Test 4: Negative M7B high byte
        // M7A = 0x0100 (256)
        // M7B = 0xFF00 (high byte = -1 as signed)
        // Result = 256 * -1 = -256
        ppu.write_register(0x211B, 0x00);
        ppu.write_register(0x211B, 0x01); // M7A = 0x0100
        ppu.write_register(0x211C, 0x00);
        ppu.write_register(0x211C, 0xFF); // M7B high = 0xFF = -1 signed

        let result = read_mode7_result(&ppu);
        assert_eq!(result, -256, "256 * -1 should equal -256");

        // Test 5: Negative M7A
        // M7A = 0xFF00 (-256 as signed 16-bit)
        // M7B = 0x0200 (high byte = 2)
        // Result = -256 * 2 = -512
        ppu.write_register(0x211B, 0x00);
        ppu.write_register(0x211B, 0xFF); // M7A = 0xFF00 = -256
        ppu.write_register(0x211C, 0x00);
        ppu.write_register(0x211C, 0x02); // M7B high = 2

        let result = read_mode7_result(&ppu);
        assert_eq!(result, -512, "-256 * 2 should equal -512");

        // Test 6: Both negative (result positive)
        // M7A = 0xFF00 (-256)
        // M7B = 0xFF00 (high byte = -1)
        // Result = -256 * -1 = 256
        ppu.write_register(0x211B, 0x00);
        ppu.write_register(0x211B, 0xFF); // M7A = -256
        ppu.write_register(0x211C, 0x00);
        ppu.write_register(0x211C, 0xFF); // M7B high = -1

        let result = read_mode7_result(&ppu);
        assert_eq!(result, 256, "-256 * -1 should equal 256");
    }

    #[test]
    fn test_sprite_priority_rotation() {
        let mut ppu = Ppu::new();

        // Test default: priority rotation disabled
        assert!(!ppu.oam_priority_rotation);

        // Set OAM address to word 0x28 (sprite 20)
        ppu.write_register(0x2102, 0x28); // Low byte
        ppu.write_register(0x2103, 0x00); // High byte, bit 7 = 0 (rotation off)
        assert_eq!(ppu.oam_addr.get(), 0x50);
        assert!(!ppu.oam_priority_rotation);

        // Enable priority rotation (bit 7 of $2103)
        ppu.write_register(0x2103, 0x80); // Bit 7 = 1 (rotation on)
        assert!(ppu.oam_priority_rotation);
        // Address should be preserved (bit 0 of value is for bit 8 of address)
        assert_eq!(ppu.oam_addr.get(), 0x50);

        // Test that address bit 8 works independently
        ppu.write_register(0x2102, 0x00);
        ppu.write_register(0x2103, 0x81); // Bit 7 = 1 (rotation), bit 0 = 1 (addr bit 8)
        assert_eq!(ppu.oam_addr.get(), 0x200);
        assert!(ppu.oam_priority_rotation);

        // Disable priority rotation again
        ppu.write_register(0x2103, 0x01); // Bit 7 = 0 (rotation off), bit 0 = 1
        assert_eq!(ppu.oam_addr.get(), 0x200);
        assert!(!ppu.oam_priority_rotation);
    }

    #[test]
    fn test_cgwsel_direct_color_bit() {
        let mut ppu = Ppu::new();

        // Test that CGWSEL bit 0 can be set
        ppu.write_register(0x2130, 0x01); // Set direct color mode
        assert_eq!(ppu.cgwsel & 0x01, 0x01);

        // Test that other bits can be set independently
        ppu.write_register(0x2130, 0x42); // Set prevent math + no direct color
        assert_eq!(ppu.cgwsel & 0x01, 0x00, "Direct color should be disabled");
        assert_eq!(ppu.cgwsel & 0x40, 0x40, "Prevent math should be enabled");

        // Test all combinations
        ppu.write_register(0x2130, 0x43); // Prevent math + direct color
        assert_eq!(ppu.cgwsel & 0x01, 0x01, "Direct color should be enabled");
        assert_eq!(ppu.cgwsel & 0x40, 0x40, "Prevent math should be enabled");
    }

    // ========================================
    // Edge Case Tests
    // ========================================

    #[test]
    fn test_oam_address_wraparound() {
        let mut ppu = Ppu::new();

        // Word $1FF is byte $3FE: the last word of the (mirrored) high table
        ppu.write_register(0x2102, 0xFF);
        ppu.write_register(0x2103, 0x01);
        assert_eq!(ppu.oam_addr.get(), 0x3FE);

        ppu.write_register(0x2104, 0x11);
        ppu.write_register(0x2104, 0x22);
        assert_eq!(ppu.oam[0x21E], 0x11);
        assert_eq!(ppu.oam[0x21F], 0x22);
        assert_eq!(ppu.oam_addr.get(), 0, "the 10-bit address wraps to 0");

        // Reads advance the same address and mirror the high table
        ppu.write_register(0x2102, 0x0F);
        ppu.write_register(0x2103, 0x01);
        assert_eq!(ppu.read_register(0x2138), 0x11);
        assert_eq!(ppu.read_register(0x2138), 0x22);
        assert_eq!(ppu.oam_addr.get(), 0x220);
    }

    #[test]
    fn test_vram_address_wraparound() {
        let mut ppu = Ppu::new();

        // VRAM is 64KB (32K words), addressed as 16-bit words
        // VRAM address register is 16-bit, so max is 0xFFFF
        // But VRAM only has 0x8000 words (0-0x7FFF)
        // Hardware wraps using modulo in the implementation

        // Set VRAM address to near maximum
        ppu.write_register(0x2116, 0xFE); // Low byte
        ppu.write_register(0x2117, 0x7F); // High byte = 0x7FFE

        // Set increment mode to 1 word
        ppu.write_register(0x2115, 0x80); // Increment after high byte

        // Write data - increment happens after high byte write
        ppu.write_register(0x2118, 0xAA); // Write low byte (no increment yet)
        ppu.write_register(0x2119, 0xBB); // Write high byte (triggers increment)

        // Address should increment to 0x7FFF
        assert_eq!(ppu.vram_addr.get(), 0x7FFF);

        // Write again - should wrap past VRAM size
        ppu.write_register(0x2118, 0xCC);
        ppu.write_register(0x2119, 0xDD); // Increment from 0x7FFF

        // After increment, address is 0x8000 (32768)
        // This is stored in the register but will be masked when accessing VRAM
        assert_eq!(
            ppu.vram_addr.get(),
            0x8000,
            "VRAM address register stores full 16-bit value"
        );

        // The actual VRAM access uses modulo to wrap
        // So 0x8000 % 0x8000 = 0 when accessing the actual VRAM array
    }

    #[test]
    fn test_cgram_read_latch_unchanged() {
        let mut ppu = Ppu::new();

        // Write a complete color (2 bytes)
        ppu.write_register(0x2121, 0x00); // Address 0
        ppu.write_register(0x2122, 0x1F); // Low byte (R=31)
        ppu.write_register(0x2122, 0x00); // High byte

        // Latch should be at low byte for next write
        assert!(!ppu.cgram_write_latch, "Latch should be at low byte");

        // Read CGRAM - should NOT toggle latch
        ppu.write_register(0x2121, 0x00); // Reset address
        let _val = ppu.read_register(0x213B); // Read
        assert!(!ppu.cgram_write_latch, "Latch should not toggle on read");

        // Another read - still should not toggle
        let _val2 = ppu.read_register(0x213B);
        assert!(
            !ppu.cgram_write_latch,
            "Latch should still not toggle after second read"
        );
    }

    #[test]
    fn test_cgram_partial_write_then_address_change() {
        let mut ppu = Ppu::new();

        // Write low byte of color 0
        ppu.write_register(0x2121, 0x00); // Address 0
        ppu.write_register(0x2122, 0xFF); // Low byte only

        // Verify low byte is written
        assert_eq!(ppu.cgram[0], 0xFF);
        assert_eq!(ppu.cgram[1], 0x00); // High byte still 0

        // Change address mid-color - should reset latch
        ppu.write_register(0x2121, 0x01); // Address 1
        assert!(
            !ppu.cgram_write_latch,
            "Latch should reset on address write"
        );

        // Write complete color to address 1
        ppu.write_register(0x2122, 0xAA); // Low byte
        ppu.write_register(0x2122, 0xBB); // High byte

        // Verify color 1 is correct
        assert_eq!(ppu.cgram[2], 0xAA);
        assert_eq!(ppu.cgram[3], 0xBB);

        // Verify color 0 still has partial write
        assert_eq!(ppu.cgram[0], 0xFF);
        assert_eq!(ppu.cgram[1], 0x00);
    }

    #[test]
    fn test_scroll_register_shared_latch() {
        let mut ppu = Ppu::new();

        // Hardware behavior: scroll registers have NO toggle latch.
        // Every write computes value = (d & 0x03) << 8 | scroll_prev,
        // then updates scroll_prev = d.

        // Write first byte to BG1H (low byte, stored as scroll_prev)
        ppu.write_register(0x210D, 0x12); // scroll_prev = 0x12, bg1_hofs = (0x12 & 0x03) << 8 | 0 = 0x200
        assert_eq!(ppu.scroll_prev, 0x12);

        // Write to different register (BG2H) - uses 0x12 as scroll_prev
        ppu.write_register(0x210F, 0x34); // bg2_hofs = (0x34 & 0x03) << 8 | 0x12 = 0x12, scroll_prev = 0x34
        assert_eq!(
            ppu.bg2_hofs, 0x12,
            "BG2HOFS should use 0x12 as low byte, high bits masked"
        );

        // Now write complete value to BG1H
        ppu.write_register(0x210D, 0x56); // bg1_hofs = (0x56 & 0x03) << 8 | 0x34 = 0x234, scroll_prev = 0x56
        ppu.write_register(0x210D, 0x03); // bg1_hofs = (0x03 & 0x03) << 8 | 0x56 = 0x356, scroll_prev = 0x03
        assert_eq!(ppu.bg1_hofs, 0x356);
    }

    #[test]
    fn test_mode7_extreme_center_points() {
        let mut ppu = Ppu::new();

        // Mode 7 center point is 13-bit signed: -4096 to +4095

        // Test maximum positive value (+4095)
        ppu.write_register(0x211F, 0xFF);
        ppu.write_register(0x211F, 0x0F); // 0x0FFF = 4095
        assert_eq!(ppu.m7x, 0x0FFF);

        // Test maximum negative value (-4096)
        // In two's complement 13-bit: 0x1000 = -4096
        ppu.write_register(0x211F, 0x00);
        ppu.write_register(0x211F, 0x10); // 0x1000 = -4096
                                          // When stored in i16, this becomes sign-extended
        assert_eq!(ppu.m7x, 0x1000);

        // Test sign extension works correctly
        // 0x1FFF in 13-bit should be -1 when sign-extended
        ppu.write_register(0x211F, 0xFF);
        ppu.write_register(0x211F, 0x1F); // 0x1FFF = -1 in 13-bit
        assert_eq!(ppu.m7x, 0x1FFF);
    }

    #[test]
    fn test_mode7_matrix_overflow() {
        let mut ppu = Ppu::new();

        // Test extreme matrix values that could cause coordinate overflow
        // M7A = maximum positive (0x7FFF = 127.996 in 8.8 fixed point)
        ppu.write_register(0x211B, 0xFF);
        ppu.write_register(0x211B, 0x7F);
        assert_eq!(ppu.m7a, 0x7FFF);

        // M7D = maximum negative (0x8000 = -128.0 in 8.8 fixed point)
        ppu.write_register(0x211E, 0x00);
        ppu.write_register(0x211E, 0x80);
        assert_eq!(ppu.m7d as u16, 0x8000);

        // The rendering code should handle these extreme values gracefully
        // by wrapping coordinates according to M7SEL screen over mode
    }

    #[test]
    fn test_vram_increment_after_correct_byte() {
        let mut ppu = Ppu::new();

        // Test increment after low byte (VMAIN bit 7 = 0)
        ppu.write_register(0x2115, 0x00); // Increment after low byte
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x10); // Address = 0x1000

        // Write low byte - should increment
        ppu.write_register(0x2118, 0xAA);
        assert_eq!(
            ppu.vram_addr.get(),
            0x1001,
            "Should increment after low byte"
        );

        // Write high byte - should NOT increment again
        ppu.write_register(0x2119, 0xBB);
        assert_eq!(
            ppu.vram_addr.get(),
            0x1001,
            "Should not increment after high byte"
        );

        // Test increment after high byte (VMAIN bit 7 = 1)
        ppu.write_register(0x2115, 0x80); // Increment after high byte
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x20); // Address = 0x2000

        // Write low byte - should NOT increment
        ppu.write_register(0x2118, 0xCC);
        assert_eq!(
            ppu.vram_addr.get(),
            0x2000,
            "Should not increment after low byte"
        );

        // Write high byte - should increment
        ppu.write_register(0x2119, 0xDD);
        assert_eq!(
            ppu.vram_addr.get(),
            0x2001,
            "Should increment after high byte"
        );
    }

    #[test]
    fn test_vram_increment_amounts() {
        let mut ppu = Ppu::new();

        // Test increment by 1 (VMAIN bits 0-1 = 00)
        ppu.write_register(0x2115, 0x80); // Increment by 1 after high byte
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x00);
        ppu.write_register(0x2118, 0x00);
        ppu.write_register(0x2119, 0x00); // Triggers increment
        assert_eq!(ppu.vram_addr.get(), 1);

        // Test increment by 32 (VMAIN bits 0-1 = 01)
        ppu.write_register(0x2115, 0x81); // Increment by 32 after high byte
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x00);
        ppu.write_register(0x2118, 0x00);
        ppu.write_register(0x2119, 0x00); // Triggers increment
        assert_eq!(ppu.vram_addr.get(), 32);

        // Test increment by 128 (VMAIN bits 0-1 = 10)
        ppu.write_register(0x2115, 0x82); // Increment by 128 after high byte
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x00);
        ppu.write_register(0x2118, 0x00);
        ppu.write_register(0x2119, 0x00); // Triggers increment
        assert_eq!(ppu.vram_addr.get(), 128);

        // Test increment by 128 (VMAIN bits 0-1 = 11, same as 10)
        ppu.write_register(0x2115, 0x83); // Increment by 128 after high byte
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x00);
        ppu.write_register(0x2118, 0x00);
        ppu.write_register(0x2119, 0x00); // Triggers increment
        assert_eq!(ppu.vram_addr.get(), 128);
    }

    #[test]
    fn test_sprite_priority_rotation_calculation() {
        let mut ppu = Ppu::new();

        ppu.write_register(0x2103, 0x80);
        assert!(ppu.oam_priority_rotation);

        // With rotation enabled the sprite the OAM address points at is drawn
        // first: word $28 is byte $50, i.e. sprite 20
        ppu.write_register(0x2102, 0x28);
        ppu.write_register(0x2103, 0x80);
        assert_eq!(ppu.oam_addr.get(), 0x50);
        assert_eq!((ppu.oam_addr.get() >> 2) & 0x7F, 20);

        // An odd word address points into the same sprite
        ppu.write_register(0x2102, 0x29);
        ppu.write_register(0x2103, 0x80);
        assert_eq!((ppu.oam_addr.get() >> 2) & 0x7F, 20);
    }

    #[test]
    fn test_vram_address_remapping() {
        let mut ppu = Ppu::new();

        // Mode 0: No remapping
        ppu.write_register(0x2115, 0x00);
        ppu.write_register(0x2116, 0x20); // Address $0020
        ppu.write_register(0x2117, 0x00);
        assert_eq!(ppu.get_remapped_vram_addr(), 0x0020);

        // Mode 1: 8-bit remapping (aaaaaaaaBBBccccc => aaaaaaaacccccBBB)
        // Example: $0020 = 0b00000000_00100000 = 0b00000000_BBBccccc
        //   BBB = 001 (bits 5-7), ccccc = 00000 (bits 0-4)
        //   Result: 0b00000000_00000001 = $0001
        ppu.write_register(0x2115, 0x04); // Bits 2-3 = 01
        ppu.write_register(0x2116, 0x20);
        ppu.write_register(0x2117, 0x00);
        assert_eq!(ppu.get_remapped_vram_addr(), 0x0001);

        // Another example: $00FF = 0b00000000_11111111
        //   BBB = 111 (bits 5-7), ccccc = 11111 (bits 0-4)
        //   Result: 0b00000000_11111111 = $00FF (same because all bits set)
        ppu.write_register(0x2116, 0xFF);
        ppu.write_register(0x2117, 0x00);
        assert_eq!(ppu.get_remapped_vram_addr(), 0x00FF);

        // Example: $0007 = 0b00000000_00000111
        //   BBB = 000, ccccc = 00111
        //   Result: 0b00000000_00111000 = $0038
        ppu.write_register(0x2116, 0x07);
        ppu.write_register(0x2117, 0x00);
        assert_eq!(ppu.get_remapped_vram_addr(), 0x0038);

        // Mode 2: 9-bit rotation (aaaaaaaBBBcccccc => aaaaaaaccccccBBB)
        // BBB is always 3 bits (bits 8-6), cccccc is 6 bits (bits 5-0)
        // Example: $0080 = 0b00000000_10000000
        //   BBB = 010 (bits 8-6), cccccc = 000000 (bits 5-0)
        //   Result: 0b00000000_00000010 = $0002
        ppu.write_register(0x2115, 0x08); // Bits 2-3 = 10
        ppu.write_register(0x2116, 0x80);
        ppu.write_register(0x2117, 0x00);
        assert_eq!(ppu.get_remapped_vram_addr(), 0x0002);

        // Mode 3: 10-bit rotation (aaaaaaBBBccccccc => aaaaaacccccccBBB)
        // BBB is always 3 bits (bits 9-7), ccccccc is 7 bits (bits 6-0)
        // Example: $0100 = 0b00000001_00000000
        //   BBB = 010 (bits 9-7), ccccccc = 0000000 (bits 6-0)
        //   Result: 0b00000000_00000010 = $0002
        ppu.write_register(0x2115, 0x0C); // Bits 2-3 = 11
        ppu.write_register(0x2116, 0x00);
        ppu.write_register(0x2117, 0x01);
        assert_eq!(ppu.get_remapped_vram_addr(), 0x0002);
    }
}
