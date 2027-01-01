//! Numbers of the registers: their addresses divided by 4, as the manuals
//! name them

pub(super) const FRAME_WINDOW: u32 = 0x40_0000;
pub(super) const TEXTURE_WINDOW: u32 = 0x80_0000;

// Configuration space, in bytes
pub(super) const INTERRUPT_LINE: usize = 0x3C;
pub(super) const INTERRUPT_PIN: usize = 0x3D;
/// Offset of the initEnable register
pub const INIT_ENABLE: usize = 0x40;
/// Offset of the cfgStatus register
pub const CONFIG_STATUS: usize = 0x4C;
pub(super) const CONFIG_SCRATCH: usize = 0x50;

pub(super) const STATUS: usize = 0x00;
pub(super) const INTR_CTRL: usize = 0x01;
pub(super) const VERTEX_AX: usize = 0x02;
pub(super) const START_R: usize = 0x08;
pub(super) const TRIANGLE_CMD: usize = 0x20;
pub(super) const FVERTEX_AX: usize = 0x22;
pub(super) const FSTART_R: usize = 0x28;
pub(super) const FTRIANGLE_CMD: usize = 0x40;
pub(super) const FBZ_COLOR_PATH: usize = 0x41;
pub(super) const FOG_MODE: usize = 0x42;
pub(super) const ALPHA_MODE: usize = 0x43;
pub(super) const FBZ_MODE: usize = 0x44;
pub(super) const LFB_MODE: usize = 0x45;
pub(super) const CLIP_LEFT_RIGHT: usize = 0x46;
pub(super) const CLIP_LOW_HIGH: usize = 0x47;
pub(super) const NOP_CMD: usize = 0x48;
pub(super) const FASTFILL_CMD: usize = 0x49;
pub(super) const SWAP_BUFFER_CMD: usize = 0x4A;
pub(super) const FOG_COLOR: usize = 0x4B;
pub(super) const ZA_COLOR: usize = 0x4C;
pub(super) const CHROMA_KEY: usize = 0x4D;
pub(super) const CHROMA_RANGE: usize = 0x4E;
pub(super) const USER_INTR_CMD: usize = 0x4F;
pub(super) const STIPPLE: usize = 0x50;
pub(super) const COLOR0: usize = 0x51;
pub(super) const COLOR1: usize = 0x52;
pub(super) const PIXELS_IN: usize = 0x53;
pub(super) const CHROMA_FAIL: usize = 0x54;
pub(super) const DEPTH_FAIL: usize = 0x55;
pub(super) const ALPHA_FAIL: usize = 0x56;
pub(super) const PIXELS_OUT: usize = 0x57;
pub(super) const FOG_TABLE: usize = 0x58;
pub(super) const FOG_TABLE_END: usize = 0x78;
pub(super) const CMD_FIFO_BASE: usize = 0x78;
pub(super) const CMD_FIFO_BUMP: usize = 0x79;
pub(super) const CMD_FIFO_READ: usize = 0x7A;
pub(super) const CMD_FIFO_MIN: usize = 0x7B;
pub(super) const CMD_FIFO_MAX: usize = 0x7C;
pub(super) const CMD_FIFO_DEPTH: usize = 0x7D;
pub(super) const CMD_FIFO_HOLES: usize = 0x7E;
pub(super) const FBI_INIT4: usize = 0x80;
pub(super) const V_RETRACE: usize = 0x81;
pub(super) const VIDEO_DIMENSIONS: usize = 0x83;
pub(super) const FBI_INIT0: usize = 0x84;
pub(super) const FBI_INIT1: usize = 0x85;
pub(super) const FBI_INIT2: usize = 0x86;
pub(super) const FBI_INIT3: usize = 0x87;
pub(super) const H_SYNC: usize = 0x88;
pub(super) const V_SYNC: usize = 0x89;
pub(super) const CLUT_DATA: usize = 0x8A;
pub(super) const DAC_DATA: usize = 0x8B;
pub(super) const HV_RETRACE: usize = 0x90;
pub(super) const FBI_INIT5: usize = 0x91;
pub(super) const FBI_INIT6: usize = 0x92;
pub(super) const FBI_INIT7: usize = 0x93;
pub(super) const SWAP_HISTORY: usize = 0x96;
pub(super) const TRIANGLES_OUT: usize = 0x97;
pub(super) const SETUP_MODE: usize = 0x98;
pub(super) const SETUP_X: usize = 0x99;
pub(super) const SETUP_ARGB: usize = 0x9B;
pub(super) const SETUP_RED: usize = 0x9C;
pub(super) const SETUP_Z: usize = 0xA0;
pub(super) const SETUP_T1: usize = 0xA7;
pub(super) const DRAW_TRI_CMD: usize = 0xA8;
pub(super) const BEGIN_TRI_CMD: usize = 0xA9;
pub(super) const BLT_SRC_BASE: usize = 0xB0;
pub(super) const BLT_DST_BASE: usize = 0xB1;
pub(super) const BLT_STRIDES: usize = 0xB2;
pub(super) const BLT_SRC_CHROMA: usize = 0xB3;
pub(super) const BLT_DST_CHROMA: usize = 0xB4;
pub(super) const BLT_CLIP_X: usize = 0xB5;
pub(super) const BLT_CLIP_Y: usize = 0xB6;
pub(super) const BLT_SRC_XY: usize = 0xB8;
pub(super) const BLT_DST_XY: usize = 0xB9;
pub(super) const BLT_SIZE: usize = 0xBA;
pub(super) const BLT_ROP: usize = 0xBB;
pub(super) const BLT_COLOR: usize = 0xBC;
pub(super) const BLT_COMMAND: usize = 0xBE;
pub(super) const BLT_DATA: usize = 0xBF;
pub(super) const TEXTURE_MODE: usize = 0xC0;
pub(super) const TEXTURE_LOD: usize = 0xC1;
pub(super) const TEXTURE_DETAIL: usize = 0xC2;
pub(super) const TEXTURE_BASE: usize = 0xC3;
pub(super) const TREX_INIT0: usize = 0xC7;
pub(super) const TREX_INIT1: usize = 0xC8;
pub(super) const NCC_TABLE: usize = 0xC9;
pub(super) const NCC_TABLE_END: usize = 0xE1;

// Of the Voodoo3, where the older cards have other registers
pub(super) const COLOR_ADDRESS: usize = 0x7B;
// The stride of each buffer comes after its address.
pub(super) const AUX_ADDRESS: usize = 0x7D;
pub(super) const AUX_STRIDE: usize = 0x7E;
pub(super) const WINDOW_LEFT_RIGHT: usize = 0x80;
pub(super) const WINDOW_LOW_HIGH: usize = 0x81;
pub(super) const SWAP_PENDING: usize = 0x93;
pub(super) const LEFT_OVERLAY: usize = 0x94;
pub(super) const RIGHT_OVERLAY: usize = 0x95;

/// Bit of fbiInit7 that turns on the command FIFO
pub(super) const COMMAND_FIFO: u32 = 1 << 8;

/// Whether writes to a register take effect at once instead of waiting in
/// the FIFO for the commands before them
pub(super) fn immediate(register: usize) -> bool {
    matches!(
        register,
        STATUS | INTR_CTRL | CMD_FIFO_BASE..=CMD_FIFO_HOLES
    ) || (FBI_INIT4..=FBI_INIT7).contains(&register) && register != CLUT_DATA
}

/// Usual number of a register given in the alternate map, where the three
/// values of each parameter of a triangle follow each other
pub(super) fn straight(register: usize) -> usize {
    let first = match register {
        START_R..TRIANGLE_CMD => START_R,
        FSTART_R..FTRIANGLE_CMD => FSTART_R,
        _ => return register,
    };
    let index = register - first;
    first + index / 3 + index % 3 * 8
}
