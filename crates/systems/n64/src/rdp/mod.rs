//! RDP (Reality Display Processor), low-level emulation.
//!
//! The RDP executes command lists produced by the RSP microcode (or the
//! CPU) and rasterizes directly into RDRAM: edge-walked triangles with
//! sub-pixel coverage, perspective-correct texturing from TMEM, the colour
//! combiner, the blender, the Z-buffer and dithering. There is no internal
//! framebuffer; the VI scans out whatever the RDP wrote to RDRAM.
//!
//! # Reference
//!
//! The rasterization math is a sequential port of parallel-rdp by
//! Hans-Kristian Arntzen (Themaister), MIT licence,
//! <https://github.com/Themaister/parallel-rdp>, which is bit-exact
//! against angrylion's reference RDP. File mapping:
//! - command decoding: `rdp_device.cpp` -> this file
//! - triangle/span setup, shading, depth/blend, framebuffer formats:
//!   `span_setup.comp`, `shading.h`, `interpolation.h`, `coverage.h`,
//!   `combiner.h`, `blender.h`, `depth_test.h`, `dither.h`,
//!   `memory_interfacing.h` -> [`raster`]
//! - TMEM loads and texture sampling: `tmem_update.comp`, `texture.h`,
//!   `Renderer::load_tile*` -> [`texture`]
//! - `blender_lut.dat` is parallel-rdp's `blender_lut` table (`luts.hpp`).
//!
//! parallel-rdp's copyright and MIT licence notice: `packaging/licenses/third-party.txt`.
//!
//! The DPC command interface (registers, XBUS) lives in [`super::dpc`].

mod raster;
mod texture;
mod timing;
pub(crate) mod worker;

use serde::{Deserialize, Serialize};
use std::sync::Arc;

use emu_core::logging::{log, LogCategory, LogLevel};

use super::dpc::CommandInterface;
use crate::memory::{Progress, Rdram};
use texture::{LoadTileInfo, TileInfo, Tmem, UploadMode};

/// Sign-extend the low `bits` bits of `v`.
#[inline]
pub(crate) fn sext(v: i32, bits: u32) -> i32 {
    (v << (32 - bits)) >> (32 - bits)
}

// Rasterization state flags (parallel-rdp `RASTERIZATION_*`).
const RAST_INTERLACE_FIELD: u32 = 1 << 0;
const RAST_INTERLACE_KEEP_ODD: u32 = 1 << 1;
const RAST_AA: u32 = 1 << 2;
const RAST_PERSPECTIVE: u32 = 1 << 3;
const RAST_TLUT: u32 = 1 << 4;
const RAST_TLUT_TYPE: u32 = 1 << 5;
const RAST_CVG_TIMES_ALPHA: u32 = 1 << 6;
const RAST_ALPHA_CVG_SELECT: u32 = 1 << 7;
const RAST_MULTI_CYCLE: u32 = 1 << 8;
const RAST_TEX_LOD: u32 = 1 << 9;
const RAST_SHARPEN_LOD: u32 = 1 << 10;
const RAST_DETAIL_LOD: u32 = 1 << 11;
const RAST_FILL: u32 = 1 << 12;
const RAST_COPY: u32 = 1 << 13;
const RAST_SAMPLE_QUAD: u32 = 1 << 14;
const RAST_ALPHA_TEST: u32 = 1 << 15;
const RAST_ALPHA_TEST_DITHER: u32 = 1 << 16;
const RAST_MID_TEXEL: u32 = 1 << 17;
const RAST_CONVERT_ONE: u32 = 1 << 22;
const RAST_BILERP0: u32 = 1 << 23;
const RAST_BILERP1: u32 = 1 << 24;

// Depth/blend state flags (parallel-rdp `DEPTH_BLEND_*`).
const DB_DEPTH_TEST: u32 = 1 << 0;
const DB_DEPTH_UPDATE: u32 = 1 << 1;
const DB_FORCE_BLEND: u32 = 1 << 3;
const DB_IMAGE_READ: u32 = 1 << 4;
const DB_COLOR_ON_CVG: u32 = 1 << 5;
const DB_MULTI_CYCLE: u32 = 1 << 6;
const DB_AA: u32 = 1 << 7;
const DB_DITHER: u32 = 1 << 8;

// Triangle setup flags.
const TRI_FLIP: u8 = 1 << 0;
const TRI_DO_OFFSET: u8 = 1 << 1;
const TRI_SKIP_XFRAC: u8 = 1 << 2;
const TRI_INTERLACE_FIELD: u8 = 1 << 3;
const TRI_INTERLACE_KEEP_ODD: u8 = 1 << 4;

/// Framebuffer pixel formats.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub(crate) enum FbFormat {
    I4,
    I8,
    Rgba5551,
    Ia88,
    Rgba8888,
}

/// SET_TEXTURE_IMAGE state.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub(crate) struct TextureImage {
    pub addr: u32,
    pub width: u32,
    pub size: u8,
    /// Not used by the load pipeline (the tile's format decides), kept
    /// for completeness/inspection.
    #[allow(dead_code)]
    pub fmt: u8,
}

/// Edge coefficients of a triangle or rectangle.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TriangleSetup {
    pub xh: i32,
    pub xm: i32,
    pub xl: i32,
    pub yh: i32,
    pub ym: i32,
    pub yl: i32,
    pub dxhdy: i32,
    pub dxmdy: i32,
    pub dxldy: i32,
    pub flags: u8,
    pub tile: u8,
}

/// Shade/texture/depth coefficients (16.16).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct AttributeSetup {
    pub rgba: [i32; 4],
    pub drgba_dx: [i32; 4],
    pub drgba_de: [i32; 4],
    pub drgba_dy: [i32; 4],
    /// s, t, z, w
    pub stzw: [i32; 4],
    pub dstzw_dx: [i32; 4],
    pub dstzw_de: [i32; 4],
    pub dstzw_dy: [i32; 4],
}

/// One colour-combiner cycle: (muladd, mulsub, mul, add) selectors.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub(crate) struct CombinerInputs {
    pub rgb: [u8; 4],
    pub alpha: [u8; 4],
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Scissor {
    pub xlo: i32,
    pub ylo: i32,
    pub xhi: i32,
    pub yhi: i32,
}

/// Constant colours and parameters set by SET_* commands.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Constants {
    pub blend_color: u32,
    pub fog_color: u32,
    pub env_color: u32,
    pub primitive_color: u32,
    pub fill_color: u32,
    pub prim_depth: i32,
    pub prim_dz: i32,
    pub use_prim_depth: bool,
    pub convert: [i32; 6],
    pub key_center: [u8; 3],
    pub key_scale: [u8; 3],
    pub key_width: [u32; 3],
    pub min_level: u8,
    pub prim_lod_frac: u8,
}

/// Inspector data snapshot for the N64 RDP inspector tab.
#[derive(Debug, Clone)]
pub struct RdpInspectorData {
    /// DPC_STATUS register value
    pub status: u32,
    /// Color image (framebuffer) address
    pub color_image_addr: u32,
    /// Color image width in pixels
    pub color_image_width: u32,
    /// Color image pixel size (0=4bpp, 1=8bpp, 2=16bpp, 3=32bpp)
    pub color_image_size: u8,
    /// Whether depth compare is enabled in the current other modes
    pub zbuffer_enabled: bool,
    /// Renderer backend name
    pub renderer_name: &'static str,
    /// RSP halted
    pub rsp_halted: bool,
    /// RSP program counter
    pub rsp_pc: u32,
    /// DPC_START register value
    pub dpc_start: u32,
    /// DPC_END register value
    pub dpc_end: u32,
}

/// Maximum command size in 32-bit words (shade+texture+Z triangle).
pub(crate) const MAX_CMD_WORDS: usize = 44;

/// One byte per 16-bit word of the largest RDRAM (8 MiB with Expansion Pak).
const HIDDEN_RAM_SIZE: usize = 4 * 1024 * 1024;

/// What a [`Renderer`] executes.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    /// Everything (single-threaded RDP).
    #[default]
    Full,
    /// RDP front end of the threaded RDP: state and TMEM loads, no drawing.
    Front,
    /// Worker of the threaded RDP: state and drawing. TMEM contents come
    /// from the front end ([`worker::TmemState`]) instead of TMEM loads.
    Back,
}

/// The framebuffer lines a renderer draws.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rows {
    /// Draw at all (false for the front end and for workers sitting out a
    /// draw that another worker does alone).
    pub draw: bool,
    /// Lines `y` with `y % stride == phase`.
    pub stride: i32,
    pub phase: i32,
}

impl Default for Rows {
    fn default() -> Self {
        Self::ALL
    }
}

impl Rows {
    pub const ALL: Rows = Rows {
        draw: true,
        stride: 1,
        phase: 0,
    };
    pub const NONE: Rows = Rows {
        draw: false,
        stride: 1,
        phase: 0,
    };
}

/// One image (colour or depth buffer) a draw accesses, as a byte range
/// of RDRAM laid out in lines of `pitch` bytes from `base`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Surface {
    /// Byte address of line 0 (not wrapped to the RDRAM size).
    pub base: u32,
    pub pitch: u32,
    /// First byte touched (not wrapped) and length in bytes.
    pub start: u32,
    pub len: u32,
    /// The draw may write it (otherwise it is only read).
    pub write: bool,
}

/// The 9th RDRAM bits (2 bits per 16-bit word), which only the RDP sees.
/// Shared by the front end and the workers of the threaded RDP, which
/// write disjoint bytes (see [`worker`]).
pub(crate) struct HiddenRam {
    ptr: *mut u8,
    len: usize,
    _owner: std::sync::Arc<HiddenAlloc>,
}

struct HiddenAlloc {
    ptr: *mut u8,
    len: usize,
}

impl Drop for HiddenAlloc {
    fn drop(&mut self) {
        // SAFETY: allocated in `HiddenRam::from_bytes` as a boxed slice.
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(self.ptr, self.len)) });
    }
}

// SAFETY: concurrent users touch disjoint bytes (line-interleaved bands,
// barriers in between otherwise); see `worker`.
unsafe impl Send for HiddenAlloc {}
unsafe impl Sync for HiddenAlloc {}
unsafe impl Send for HiddenRam {}

impl HiddenRam {
    fn new(len: usize) -> Self {
        Self::from_bytes(vec![0; len].into_boxed_slice())
    }

    /// The contents. The RDP must be idle.
    fn bytes(&self) -> &[u8] {
        // SAFETY: valid for `len` bytes, and no worker writes them while the
        // RDP is idle.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    /// Separate storage with the same contents. The RDP must be idle.
    fn copy(&self) -> Self {
        Self::from_bytes(self.bytes().into())
    }

    fn from_bytes(b: Box<[u8]>) -> Self {
        let len = b.len();
        let ptr = Box::into_raw(b) as *mut u8;
        Self {
            ptr,
            len,
            _owner: std::sync::Arc::new(HiddenAlloc { ptr, len }),
        }
    }
}

impl Serialize for HiddenRam {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        emu_core::serde_state::blob::serialize(self.bytes(), s)
    }
}

impl<'de> Deserialize<'de> for HiddenRam {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let bytes: Vec<u8> = emu_core::serde_state::blob::deserialize(d)?;
        if bytes.len() != HIDDEN_RAM_SIZE {
            return Err(serde::de::Error::invalid_length(
                bytes.len(),
                &"RDRAM's 9th bits",
            ));
        }
        Ok(Self::from_bytes(bytes.into_boxed_slice()))
    }
}

impl Clone for HiddenRam {
    /// Shares the same storage.
    fn clone(&self) -> Self {
        Self {
            ptr: self.ptr,
            len: self.len,
            _owner: self._owner.clone(),
        }
    }
}

impl std::ops::Index<usize> for HiddenRam {
    type Output = u8;
    #[inline]
    fn index(&self, i: usize) -> &u8 {
        assert!(i < self.len);
        // SAFETY: in bounds; see the type documentation for sharing.
        unsafe { &*self.ptr.add(i) }
    }
}

impl std::ops::IndexMut<usize> for HiddenRam {
    #[inline]
    fn index_mut(&mut self, i: usize) -> &mut u8 {
        assert!(i < self.len);
        // SAFETY: as above.
        unsafe { &mut *self.ptr.add(i) }
    }
}

/// RDP pipeline state and rasterizer (one per thread in the threaded RDP).
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Renderer {
    #[serde(skip)]
    role: Role,
    #[serde(skip)]
    pub(crate) rows: Rows,

    // Framebuffer configuration.
    fb_addr: u32,
    fb_width: u32,
    fb_fmt: FbFormat,
    fb_size_field: u8,
    depth_addr: u32,

    texture_image: TextureImage,
    tiles: [TileInfo; 8],
    tmem: Tmem,

    scissor: Scissor,
    static_flags: u32,
    dither: u8,
    combiner: [CombinerInputs; 2],
    depth_blend_flags: u32,
    coverage_mode: u8,
    z_mode: u8,
    /// Blender (1a, 1b, 2a, 2b) per cycle.
    blend_modes: [[u8; 4]; 2],
    constants: Constants,

    /// The 9th RDRAM bit pairs (2 bits per 16-bit word) used for coverage
    /// and depth precision. Only the RDP sees them.
    hidden_rdram: HiddenRam,

    /// Primitive counter (noise seeding).
    primitive_count: u32,
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

impl Renderer {
    pub fn new() -> Self {
        Self {
            role: Role::Full,
            rows: Rows::ALL,
            fb_addr: 0,
            fb_width: 0,
            fb_fmt: FbFormat::Rgba5551,
            fb_size_field: 2,
            depth_addr: 0,
            texture_image: TextureImage::default(),
            tiles: [TileInfo::default(); 8],
            tmem: Tmem::new(),
            scissor: Scissor::default(),
            static_flags: 0,
            dither: 0,
            combiner: [CombinerInputs::default(); 2],
            depth_blend_flags: 0,
            coverage_mode: 0,
            z_mode: 0,
            blend_modes: [[0; 4]; 2],
            constants: Constants::default(),
            hidden_rdram: HiddenRam::new(HIDDEN_RAM_SIZE),
            primitive_count: 0,
        }
    }

    pub(crate) fn set_role(&mut self, role: Role) {
        self.role = role;
        self.rows = if role == Role::Front {
            Rows::NONE
        } else {
            Rows::ALL
        };
    }

    pub fn color_image_address(&self) -> u32 {
        self.fb_addr
    }

    pub fn color_image_width_val(&self) -> u32 {
        self.fb_width
    }

    pub fn get_color_image_size(&self) -> u8 {
        self.fb_size_field
    }

    pub fn is_zbuffer_enabled(&self) -> bool {
        self.depth_blend_flags & DB_DEPTH_TEST != 0
    }

    /// Inspector helper: TMEM byte in N64 order.
    #[allow(dead_code)]
    pub fn tmem_byte(&self, addr: u32) -> u8 {
        self.tmem.n64_byte(addr)
    }

    /// 1/2-cycle mode (the only modes that use the depth buffer).
    fn blend_mode(&self) -> bool {
        self.static_flags & (RAST_FILL | RAST_COPY) == 0
    }

    fn reads_depth(&self) -> bool {
        self.blend_mode() && self.depth_blend_flags & DB_DEPTH_TEST != 0
    }

    fn writes_depth(&self) -> bool {
        self.blend_mode() && self.depth_blend_flags & DB_DEPTH_UPDATE != 0
    }

    pub(crate) fn tmem_state(&self) -> worker::TmemState {
        worker::TmemState {
            words: *self.tmem.words,
            tiles: self.tiles,
        }
    }

    pub(crate) fn set_tmem_state(&mut self, t: &worker::TmemState) {
        *self.tmem.words = t.words;
        self.tiles = t.tiles;
    }

    /// RDRAM the next draw command may access with the current state:
    /// the colour image and, when depth is tested or updated, the depth
    /// image, over the scissor's lines (the rasterizer never leaves the
    /// scissor box or the image width). Empty when nothing can be drawn.
    pub(crate) fn draw_surfaces(&self) -> [Option<Surface>; 2] {
        let sc = &self.scissor;
        let y0 = sc.ylo >> 2;
        let y1 = (sc.yhi - 1) >> 2;
        if self.fb_width == 0 || y1 < y0 {
            return [None, None];
        }
        let lines = (y1 - y0 + 1) as u32;
        let width = self.fb_width;
        let (base, bpp) = match self.fb_fmt {
            FbFormat::I4 | FbFormat::I8 => (self.fb_addr, 1),
            FbFormat::Rgba5551 | FbFormat::Ia88 => (self.fb_addr & !1, 2),
            FbFormat::Rgba8888 => (self.fb_addr & !3, 4),
        };
        let surface = |base: u32, bpp: u32, write: bool| {
            let pitch = width * bpp;
            Surface {
                base,
                pitch,
                start: base.wrapping_add(y0 as u32 * pitch),
                len: lines * pitch,
                write,
            }
        };
        let color = surface(base, bpp, true);
        let depth = (self.reads_depth() || self.writes_depth())
            .then(|| surface(self.depth_addr & !1, 2, self.writes_depth()));
        [Some(color), depth]
    }

    /// The command is a draw (triangle or rectangle).
    pub(crate) fn is_draw(cmd_id: u32) -> bool {
        matches!(cmd_id, 0x08..=0x0F | 0x24 | 0x25 | 0x36)
    }

    /// The command is a TMEM load.
    pub(crate) fn is_load(cmd_id: u32) -> bool {
        matches!(cmd_id, 0x30 | 0x33 | 0x34)
    }

    fn load_info(&self, w: &[u32], mode: UploadMode) -> LoadTileInfo {
        LoadTileInfo {
            image: self.texture_image,
            slo: (w[0] >> 12) & 0xFFF,
            shi: (w[1] >> 12) & 0xFFF,
            tlo: w[0] & 0xFFF,
            thi: w[1] & 0xFFF,
            mode,
        }
    }

    fn upload_mode(cmd_id: u32) -> UploadMode {
        match cmd_id {
            0x30 => UploadMode::Tlut,
            0x33 => UploadMode::Block,
            _ => UploadMode::Tile,
        }
    }

    /// RDRAM a load command reads, as `(start, len)`
    /// ([`texture::load_source_range`]).
    pub(crate) fn load_source(&self, cmd_id: u32, w: &[u32]) -> Option<(u32, u32)> {
        texture::load_source_range(&self.load_info(w, Self::upload_mode(cmd_id)))
    }

    /// Execute one command. `w` holds all words of the command.
    pub(crate) fn execute(&mut self, cmd_id: u32, w: &[u32], rdram: &mut [u8]) {
        match cmd_id {
            0x08..=0x0F => self.op_triangle(cmd_id, w, rdram),
            0x24 => self.op_texture_rectangle(w, false, rdram),
            0x25 => self.op_texture_rectangle(w, true, rdram),
            0x26..=0x29 => {} // SYNC_LOAD/PIPE/TILE/FULL
            // TODO(N64 M3): chroma key (KEY_EN) is not applied, only the
            // combiner KEY_CENTER/KEY_SCALE inputs are (parallel-rdp neither).
            0x2A => {
                let g_width = (w[0] >> 12) & 0xFFF;
                let b_width = w[0] & 0xFFF;
                self.set_color_key(1, g_width, (w[1] >> 24) as u8, (w[1] >> 16) as u8);
                self.set_color_key(2, b_width, (w[1] >> 8) as u8, w[1] as u8);
            }
            0x2B => {
                let r_width = (w[1] >> 16) & 0xFFF;
                self.set_color_key(0, r_width, (w[1] >> 8) as u8, w[1] as u8);
            }
            0x2C => {
                let merged = ((w[0] as u64) << 32) | w[1] as u64;
                let k = |shift: u32| ((merged >> shift) & 0x1FF) as i32;
                let c = &mut self.constants;
                c.convert[0] = 2 * sext(k(45), 9) + 1;
                c.convert[1] = 2 * sext(k(36), 9) + 1;
                c.convert[2] = 2 * sext(k(27), 9) + 1;
                c.convert[3] = 2 * sext(k(18), 9) + 1;
                c.convert[4] = k(9);
                c.convert[5] = k(0);
            }
            0x2D => {
                self.scissor = Scissor {
                    xlo: ((w[0] >> 12) & 0xFFF) as i32,
                    ylo: (w[0] & 0xFFF) as i32,
                    xhi: ((w[1] >> 12) & 0xFFF) as i32,
                    yhi: (w[1] & 0xFFF) as i32,
                };
                self.set_flag(RAST_INTERLACE_FIELD, w[1] & (1 << 25) != 0);
                self.set_flag(RAST_INTERLACE_KEEP_ODD, w[1] & (1 << 24) != 0);
            }
            0x2E => {
                self.constants.prim_depth = (((w[1] >> 16) & 0x7FFF) as i32) << 16;
                self.constants.prim_dz = (w[1] & 0xFFFF) as i32;
            }
            0x2F => self.op_set_other_modes(w),
            0x30 | 0x33 | 0x34 => {
                // Workers get TMEM from the front end.
                if self.role != Role::Back {
                    self.op_load(w, Self::upload_mode(cmd_id), rdram);
                }
            }
            0x32 => {
                let t = &mut self.tiles[((w[1] >> 24) & 7) as usize];
                t.slo = (w[0] >> 12) & 0xFFF;
                t.shi = (w[1] >> 12) & 0xFFF;
                t.tlo = w[0] & 0xFFF;
                t.thi = w[1] & 0xFFF;
            }
            0x35 => self.op_set_tile(w),
            0x36 => self.op_fill_rectangle(w, rdram),
            0x37 => self.constants.fill_color = w[1],
            0x38 => self.constants.fog_color = w[1],
            0x39 => self.constants.blend_color = w[1],
            0x3A => {
                self.constants.min_level = ((w[0] >> 8) & 31) as u8;
                self.constants.prim_lod_frac = w[0] as u8;
                self.constants.primitive_color = w[1];
            }
            0x3B => self.constants.env_color = w[1],
            0x3C => self.op_set_combine(w),
            0x3D => {
                self.texture_image = TextureImage {
                    fmt: ((w[0] >> 21) & 7) as u8,
                    size: ((w[0] >> 19) & 3) as u8,
                    width: (w[0] & 0x3FF) + 1,
                    addr: w[1] & 0xFF_FFFF,
                };
            }
            0x3E => self.depth_addr = w[1] & 0xFF_FFFF,
            0x3F => {
                let fmt = (w[0] >> 21) & 7;
                let size = ((w[0] >> 19) & 3) as u8;
                self.fb_width = (w[0] & 1023) + 1;
                self.fb_addr = w[1] & 0xFF_FFFF;
                self.fb_size_field = size;
                self.fb_fmt = match size {
                    0 => FbFormat::I4,
                    1 => FbFormat::I8,
                    2 => {
                        if fmt != 0 {
                            FbFormat::Ia88
                        } else {
                            FbFormat::Rgba5551
                        }
                    }
                    _ => FbFormat::Rgba8888,
                };
            }
            _ => {
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!("N64 RDP: invalid command 0x{:02X}", cmd_id)
                });
            }
        }
    }

    fn set_flag(&mut self, bit: u32, on: bool) {
        if on {
            self.static_flags |= bit;
        } else {
            self.static_flags &= !bit;
        }
    }

    fn set_db_flag(&mut self, bit: u32, on: bool) {
        if on {
            self.depth_blend_flags |= bit;
        } else {
            self.depth_blend_flags &= !bit;
        }
    }

    fn set_color_key(&mut self, component: usize, width: u32, center: u8, scale: u8) {
        self.constants.key_width[component] = width;
        self.constants.key_center[component] = center;
        self.constants.key_scale[component] = scale;
    }

    fn op_set_other_modes(&mut self, w: &[u32]) {
        let (w0, w1) = (w[0], w[1]);
        let b0 = |n: u32| w0 & (1 << n) != 0;
        let b1 = |n: u32| w1 & (1 << n) != 0;
        self.set_flag(RAST_PERSPECTIVE, b0(19));
        self.set_flag(RAST_DETAIL_LOD, b0(18));
        self.set_flag(RAST_SHARPEN_LOD, b0(17));
        self.set_flag(RAST_TEX_LOD, b0(16));
        self.set_flag(RAST_TLUT, b0(15));
        self.set_flag(RAST_TLUT_TYPE, b0(14));
        self.set_flag(RAST_SAMPLE_QUAD, b0(13));
        self.set_flag(RAST_MID_TEXEL, b0(12));
        self.set_flag(RAST_BILERP0, b0(11));
        self.set_flag(RAST_BILERP1, b0(10));
        self.set_flag(RAST_CONVERT_ONE, b0(9));
        self.set_db_flag(DB_FORCE_BLEND, b1(14));
        self.set_flag(RAST_ALPHA_CVG_SELECT, b1(13));
        self.set_flag(RAST_CVG_TIMES_ALPHA, b1(12));
        self.set_db_flag(DB_COLOR_ON_CVG, b1(7));
        self.set_db_flag(DB_IMAGE_READ, b1(6));
        self.set_db_flag(DB_DEPTH_UPDATE, b1(5));
        self.set_db_flag(DB_DEPTH_TEST, b1(4));
        self.set_flag(RAST_AA, b1(3));
        self.set_db_flag(DB_AA, b1(3));
        self.set_flag(RAST_ALPHA_TEST_DITHER, b1(1));
        self.set_flag(RAST_ALPHA_TEST, b1(0));
        self.dither = ((w0 >> 4) & 0xF) as u8;
        self.set_db_flag(DB_DITHER, (self.dither >> 2) != 3);
        self.coverage_mode = ((w1 >> 8) & 3) as u8;
        self.z_mode = ((w1 >> 10) & 3) as u8;

        self.static_flags &= !(RAST_MULTI_CYCLE | RAST_FILL | RAST_COPY);
        self.depth_blend_flags &= !DB_MULTI_CYCLE;
        match (w0 >> 20) & 3 {
            1 => {
                self.static_flags |= RAST_MULTI_CYCLE;
                self.depth_blend_flags |= DB_MULTI_CYCLE;
            }
            2 => self.static_flags |= RAST_COPY,
            3 => self.static_flags |= RAST_FILL,
            _ => {}
        }

        self.blend_modes[0] = [
            ((w1 >> 30) & 3) as u8,
            ((w1 >> 26) & 3) as u8,
            ((w1 >> 22) & 3) as u8,
            ((w1 >> 18) & 3) as u8,
        ];
        self.blend_modes[1] = [
            ((w1 >> 28) & 3) as u8,
            ((w1 >> 24) & 3) as u8,
            ((w1 >> 20) & 3) as u8,
            ((w1 >> 16) & 3) as u8,
        ];
        self.constants.use_prim_depth = b1(2);
    }

    fn op_set_combine(&mut self, w: &[u32]) {
        let (w0, w1) = (w[0], w[1]);
        self.combiner[0] = CombinerInputs {
            rgb: [
                ((w0 >> 20) & 0xF) as u8,
                ((w1 >> 28) & 0xF) as u8,
                ((w0 >> 15) & 0x1F) as u8,
                ((w1 >> 15) & 0x7) as u8,
            ],
            alpha: [
                ((w0 >> 12) & 0x7) as u8,
                ((w1 >> 12) & 0x7) as u8,
                ((w0 >> 9) & 0x7) as u8,
                ((w1 >> 9) & 0x7) as u8,
            ],
        };
        self.combiner[1] = CombinerInputs {
            rgb: [
                ((w0 >> 5) & 0xF) as u8,
                ((w1 >> 24) & 0xF) as u8,
                (w0 & 0x1F) as u8,
                ((w1 >> 6) & 0x7) as u8,
            ],
            alpha: [
                ((w1 >> 21) & 0x7) as u8,
                ((w1 >> 3) & 0x7) as u8,
                ((w1 >> 18) & 0x7) as u8,
                (w1 & 0x7) as u8,
            ],
        };
    }

    fn op_set_tile(&mut self, w: &[u32]) {
        let tile = ((w[1] >> 24) & 7) as usize;
        let t = &mut self.tiles[tile];
        t.offset = (w[0] & 511) << 3;
        t.stride = ((w[0] >> 9) & 511) << 3;
        t.size = ((w[0] >> 19) & 3) as u8;
        t.fmt = ((w[0] >> 21) & 7) as u8;
        t.palette = ((w[1] >> 20) & 15) as u8;
        t.shift_s = (w[1] & 15) as u8;
        t.mask_s = ((w[1] >> 4) & 15) as u8;
        t.shift_t = ((w[1] >> 10) & 15) as u8;
        t.mask_t = ((w[1] >> 14) & 15) as u8;
        let mut flags = 0;
        if w[1] & (1 << 8) != 0 {
            flags |= texture::TILE_MIRROR_S;
        }
        if w[1] & (1 << 9) != 0 {
            flags |= texture::TILE_CLAMP_S;
        }
        if w[1] & (1 << 18) != 0 {
            flags |= texture::TILE_MIRROR_T;
        }
        if w[1] & (1 << 19) != 0 {
            flags |= texture::TILE_CLAMP_T;
        }
        if t.mask_s > 10 {
            t.mask_s = 10;
        } else if t.mask_s == 0 {
            flags |= texture::TILE_CLAMP_S;
        }
        if t.mask_t > 10 {
            t.mask_t = 10;
        } else if t.mask_t == 0 {
            flags |= texture::TILE_CLAMP_T;
        }
        t.flags = flags;
    }

    fn op_load(&mut self, w: &[u32], mode: UploadMode, rdram: &[u8]) {
        let tile = ((w[1] >> 24) & 7) as usize;
        let info = self.load_info(w, mode);
        texture::load_tile(&mut self.tmem, &mut self.tiles, tile, &info, rdram);
    }

    fn triangle_edges(&self, w: &[u32]) -> TriangleSetup {
        let copy = self.static_flags & RAST_COPY != 0;
        let flip = w[0] & 0x80_0000 != 0;
        let sign_dxhdy = w[5] & 0x8000_0000 != 0;
        let do_offset = flip == sign_dxhdy;
        TriangleSetup {
            flags: if flip { TRI_FLIP } else { 0 }
                | if do_offset { TRI_DO_OFFSET } else { 0 }
                | if copy { TRI_SKIP_XFRAC } else { 0 },
            tile: ((w[0] >> 16) & 63) as u8,
            yl: sext(w[0] as i32, 14),
            ym: sext((w[1] >> 16) as i32, 14),
            yh: sext(w[1] as i32, 14),
            // The lowest bit is ignored; parallel-rdp shifts it out.
            xl: sext(w[2] as i32, 28) >> 1,
            xh: sext(w[4] as i32, 28) >> 1,
            xm: sext(w[6] as i32, 28) >> 1,
            dxldy: sext((w[3] >> 2) as i32, 28) >> 1,
            dxhdy: sext((w[5] >> 2) as i32, 28) >> 1,
            dxmdy: sext((w[7] >> 2) as i32, 28) >> 1,
        }
    }

    fn op_triangle(&mut self, cmd_id: u32, w: &[u32], rdram: &mut [u8]) {
        let mut setup = self.triangle_edges(w);
        let shade = cmd_id & 4 != 0;
        let texture = cmd_id & 2 != 0;
        let zbuf = cmd_id & 1 != 0;
        let mut attr = AttributeSetup::default();
        let mut off = 8;
        if shade {
            decode_rgba(&mut attr, &w[off..off + 16]);
            off += 16;
        }
        if texture {
            decode_tex(&mut attr, &w[off..off + 16]);
            off += 16;
        }
        if zbuf {
            attr.stzw[2] = w[off] as i32;
            attr.dstzw_dx[2] = w[off + 1] as i32;
            attr.dstzw_de[2] = w[off + 2] as i32;
            attr.dstzw_dy[2] = w[off + 3] as i32;
        }
        self.draw_primitive(&mut setup, &attr, rdram);
    }

    fn rect_coords(&self, w: &[u32]) -> TriangleSetup {
        let xl = (w[0] >> 12) & 0xFFF;
        let mut yl = w[0] & 0xFFF;
        let xh = (w[1] >> 12) & 0xFFF;
        let yh = w[1] & 0xFFF;
        if self.static_flags & (RAST_COPY | RAST_FILL) != 0 {
            yl |= 3;
        }
        TriangleSetup {
            xh: (xh << 13) as i32,
            xl: (xl << 13) as i32,
            xm: (xl << 13) as i32,
            ym: yl as i32,
            yl: yl as i32,
            yh: yh as i32,
            flags: TRI_FLIP,
            ..Default::default()
        }
    }

    fn op_fill_rectangle(&mut self, w: &[u32], rdram: &mut [u8]) {
        let mut setup = self.rect_coords(w);
        self.draw_primitive(&mut setup, &AttributeSetup::default(), rdram);
    }

    fn op_texture_rectangle(&mut self, w: &[u32], flip_st: bool, rdram: &mut [u8]) {
        let mut setup = self.rect_coords(w);
        setup.tile = ((w[1] >> 24) & 7) as u8;
        if self.static_flags & RAST_COPY != 0 {
            setup.flags |= TRI_SKIP_XFRAC;
        }
        let s = ((w[2] >> 16) & 0xFFFF) as i32;
        let t = (w[2] & 0xFFFF) as i32;
        let dsdx = sext(((w[3] >> 16) & 0xFFFF) as i32, 16);
        let dtdy = sext((w[3] & 0xFFFF) as i32, 16);
        let mut attr = AttributeSetup::default();
        attr.stzw[0] = s << 16;
        attr.stzw[1] = t << 16;
        if flip_st {
            attr.dstzw_dx[1] = dtdy << 11;
            attr.dstzw_de[0] = dsdx << 11;
            attr.dstzw_dy[0] = dsdx << 11;
        } else {
            attr.dstzw_dx[0] = dsdx << 11;
            attr.dstzw_de[1] = dtdy << 11;
            attr.dstzw_dy[1] = dtdy << 11;
        }
        self.draw_primitive(&mut setup, &attr, rdram);
    }
}

/// State of the [`Rdp`] in a save state.
#[derive(Serialize, Deserialize)]
pub struct RdpState {
    cmd: CommandInterface,
    renderer: Renderer,
    #[serde(default)]
    busy: timing::Busy,
}

/// The Reality Display Processor: the DPC command interface, the RDP
/// front end and, when threaded, the rasterizer workers.
///
/// The front end reads commands at the pace [`timing`] sets, executes state
/// changes and TMEM loads on the calling thread and hands the draws to
/// [`worker`] threads. [`timing`] also decides when the machine sees them
/// finished (`SYNC_FULL` and the DP interrupt). Main memory is fenced per page ([`Rdram`]) so that
/// the emulation can never observe that drawing is still in progress.
pub struct Rdp {
    /// DP command interface (DPC registers).
    pub cmd: CommandInterface,
    busy: timing::Busy,
    /// Front-end state (also the whole RDP when not threaded).
    front: Renderer,
    pool: Option<worker::Pool>,
    threads: usize,
    progress: Arc<Progress>,
}

impl Default for Rdp {
    fn default() -> Self {
        Self::new()
    }
}

impl Rdp {
    /// A single-threaded RDP (see [`Rdp::set_threads`]).
    pub fn new() -> Self {
        Self {
            cmd: CommandInterface::new(),
            busy: timing::Busy::default(),
            front: Renderer::new(),
            pool: None,
            threads: 0,
            progress: Progress::new(),
        }
    }

    /// Batch counters, shared with [`Rdram`]'s fence.
    pub(crate) fn progress(&self) -> Arc<Progress> {
        self.progress.clone()
    }

    /// Number of rasterizer threads (0: the RDP runs on the emulation
    /// thread; 1: one worker thread; n > 1: n workers drawing interleaved
    /// lines). The output is identical in every configuration.
    pub fn set_threads(&mut self, threads: usize) {
        self.drain();
        self.threads = threads;
        if threads == 0 {
            self.front.set_role(Role::Full);
        } else {
            self.front.set_role(Role::Front);
            self.pool = Some(worker::Pool::new(
                threads,
                &self.front,
                self.progress.clone(),
            ));
        }
    }

    pub fn threads(&self) -> usize {
        self.threads
    }

    /// Finish all queued work and stop the workers.
    fn drain(&mut self) {
        if let Some(pool) = self.pool.take() {
            drop(pool);
        }
        self.progress.wait_idle();
    }

    pub fn reset(&mut self) {
        let threads = self.threads;
        self.drain();
        self.cmd = CommandInterface::new();
        self.busy = timing::Busy::default();
        self.front = Renderer::new();
        self.set_threads(threads);
    }

    /// Everything the RDP remembers, after all queued drawing has finished.
    pub fn save_state(&self) -> RdpState {
        self.progress.wait_idle();
        let mut renderer = self.front.clone();
        renderer.hidden_rdram = renderer.hidden_rdram.copy();
        RdpState {
            cmd: self.cmd.clone(),
            busy: self.busy.clone(),
            renderer,
        }
    }

    /// Continue from a saved state, with the current number of threads.
    pub fn load_state(&mut self, state: RdpState) {
        let threads = self.threads;
        self.drain();
        self.cmd = state.cmd;
        self.busy = state.busy;
        self.front = state.renderer;
        self.set_threads(threads);
    }

    pub fn renderer_name(&self) -> &'static str {
        match self.threads {
            0 => "Software (LLE)",
            1 => "Software (LLE, RDP thread)",
            _ => "Software (LLE, multithreaded)",
        }
    }

    pub fn color_image_address(&self) -> u32 {
        self.front.color_image_address()
    }

    pub fn color_image_width_val(&self) -> u32 {
        self.front.color_image_width_val()
    }

    pub fn get_color_image_size(&self) -> u8 {
        self.front.get_color_image_size()
    }

    pub fn is_zbuffer_enabled(&self) -> bool {
        self.front.is_zbuffer_enabled()
    }

    /// Inspector helper: TMEM byte in N64 order.
    #[allow(dead_code)]
    pub fn tmem_byte(&self, addr: u32) -> u8 {
        self.front.tmem_byte(addr)
    }

    /// Read a DPC register (byte offset 0x00..0x1C).
    pub fn read_register(&self, offset: u32) -> u32 {
        self.cmd.read((offset & 0x1F) >> 2)
    }

    /// Write a DPC register. Returns true when queued commands should run.
    pub fn write_register(&mut self, offset: u32, value: u32) -> bool {
        self.cmd.write((offset & 0x1F) >> 2, value)
    }

    /// Run queued commands from RDRAM or, in XBUS mode, from RSP DMEM.
    /// A command that is not completely inside [current, end) waits for
    /// more data. Stops when the RDP has enough to do for a while;
    /// [`Self::tick`] goes on and reports when a SYNC_FULL is reached.
    pub fn process_commands(&mut self, rdram: &mut Rdram, dmem: &[u8; 4096]) {
        loop {
            self.process_buffer(rdram, dmem);
            if self.busy.full() || !self.cmd.next_buffer() {
                break;
            }
        }
    }

    fn process_buffer(&mut self, rdram: &mut Rdram, dmem: &[u8; 4096]) {
        if !self.cmd.pending() || self.busy.full() {
            return;
        }
        self.cmd.begin();
        let xbus = self.cmd.xbus;
        let mut batch = Batch::new(&self.progress);
        let mut words = [0u32; MAX_CMD_WORDS];
        while self.cmd.pending() && !self.busy.full() {
            let addr = self.cmd.current;
            let fetch = |rdram: &Rdram, a: u32| -> u32 {
                if xbus {
                    let o = (a & 0xFFF) as usize;
                    let b = |i: usize| dmem[(o + i) & 0xFFF];
                    u32::from_be_bytes([b(0), b(1), b(2), b(3)])
                } else {
                    rdram.read_u32((a & 0xFF_FFFF) as usize)
                }
            };
            // The list itself may lie where this batch draws.
            let threaded_list = !xbus && self.pool.is_some();
            if threaded_list {
                self.ensure_readable(&mut batch, rdram, addr & 0xFF_FFFF, 4);
            }
            let cmd_id = (fetch(rdram, addr) >> 24) & 0x3F;
            let size = CommandInterface::command_size(cmd_id);
            if addr + size > self.cmd.end {
                self.cmd.wait_for_rest();
                break;
            }
            if threaded_list {
                self.ensure_readable(&mut batch, rdram, addr & 0xFF_FFFF, size);
            }
            let n = (size / 4) as usize;
            for (i, w) in words.iter_mut().enumerate().take(n) {
                *w = fetch(rdram, addr + 4 * i as u32);
            }
            log(LogCategory::PPU, LogLevel::Trace, || {
                format!(
                    "N64 RDP: Command 0x{:02X} at 0x{:06X}: {:08X} {:08X}",
                    cmd_id, addr, words[0], words[1]
                )
            });
            self.busy
                .add_clocks(self.front.command_clocks(cmd_id, &words[..n]));
            if self.pool.is_some() {
                self.queue(&mut batch, cmd_id, &words[..n], rdram);
            } else {
                self.front.execute(cmd_id, &words[..n], rdram.all_mut());
            }
            self.cmd.current = addr + size;
            if cmd_id == 0x29 {
                self.busy.add_sync();
            }
        }
        self.submit(batch, rdram);
        if !self.cmd.pending() {
            self.cmd.finish();
        }
    }

    /// The RDP has accepted work it has not finished yet.
    pub fn drawing(&self) -> bool {
        !self.busy.idle()
    }

    /// Advance the RDP by `units` (3 per RCP clock) and read the commands it
    /// gets to. Returns true when it reached a SYNC_FULL (DP interrupt).
    pub fn tick(&mut self, units: u32, rdram: &mut Rdram, dmem: &[u8; 4096]) -> bool {
        self.cmd.tick(units);
        let sync_full = self.busy.tick(units);
        if sync_full && self.busy.idle() {
            self.cmd.sync_full();
        }
        if self.busy.low() {
            self.process_commands(rdram, dmem);
        }
        sync_full
    }

    /// Threaded mode: run one command's front-end part and queue the rest.
    fn queue(&mut self, batch: &mut Batch, cmd_id: u32, w: &[u32], rdram: &mut Rdram) {
        if Renderer::is_load(cmd_id) {
            if let Some((start, len)) = self.front.load_source(cmd_id, w) {
                self.ensure_readable(batch, rdram, start, len);
            }
            self.front
                .op_load(w, Renderer::upload_mode(cmd_id), rdram.unfenced());
            batch
                .items
                .push(worker::Item::Tmem(Box::new(self.front.tmem_state())));
            return;
        }
        if Renderer::is_draw(cmd_id) {
            for s in self.front.draw_surfaces().into_iter().flatten() {
                if s.write {
                    rdram.mark_write(s.start as usize, s.len as usize, batch.id);
                } else {
                    rdram.mark_read(s.start as usize, s.len as usize, batch.id);
                }
            }
        }
        // The front end tracks all state (draws only count primitives).
        self.front.execute(cmd_id, w, &mut []);
        if !matches!(cmd_id, 0x26..=0x29) {
            batch.items.push(worker::Item::cmd(cmd_id, w));
        }
    }

    /// Wait until `[start, start + len)` holds what the commands queued so
    /// far leave there. Queued draws into it are submitted first.
    fn ensure_readable(&mut self, batch: &mut Batch, rdram: &mut Rdram, start: u32, len: u32) {
        let (start, len) = (start as usize, len as usize);
        if !batch.items.is_empty() && rdram.writes_in(start, len, batch.id) {
            let full = std::mem::replace(batch, Batch::empty());
            let id = full.id;
            self.submit(full, rdram);
            self.progress.wait_for(id);
            *batch = Batch::new(&self.progress);
        }
        rdram.wait_read(start, len);
    }

    fn submit(&mut self, batch: Batch, rdram: &mut Rdram) {
        if batch.items.is_empty() {
            return;
        }
        if let Some(pool) = &self.pool {
            self.progress.set_submitted(batch.id);
            pool.submit(batch.id, batch.items, rdram.raw());
        }
    }
}

impl Drop for Rdp {
    fn drop(&mut self) {
        self.drain();
    }
}

/// Commands queued for the workers by one `process_commands` call.
struct Batch {
    id: u64,
    items: Vec<worker::Item>,
}

impl Batch {
    fn new(progress: &Progress) -> Self {
        Self {
            id: progress.next_batch(),
            items: Vec::new(),
        }
    }

    fn empty() -> Self {
        Self {
            id: 0,
            items: Vec::new(),
        }
    }
}

fn split(hi: u32, lo: u32, upper: bool) -> i32 {
    // Combine the integer half from `hi` and the fraction half from `lo`.
    if upper {
        ((hi & 0xFFFF_0000) | ((lo >> 16) & 0xFFFF)) as i32
    } else {
        ((hi << 16) | (lo & 0xFFFF)) as i32
    }
}

fn decode_rgba(attr: &mut AttributeSetup, w: &[u32]) {
    let quad = |i: usize, j: usize| {
        [
            split(w[i], w[j], true),
            split(w[i], w[j], false),
            split(w[i + 1], w[j + 1], true),
            split(w[i + 1], w[j + 1], false),
        ]
    };
    attr.rgba = quad(0, 4);
    attr.drgba_dx = quad(2, 6);
    attr.drgba_de = quad(8, 12);
    attr.drgba_dy = quad(10, 14);
}

fn decode_tex(attr: &mut AttributeSetup, w: &[u32]) {
    let set = |dst: &mut [i32; 4], i: usize, j: usize| {
        dst[0] = split(w[i], w[j], true);
        dst[1] = split(w[i], w[j], false);
        dst[3] = split(w[i + 1], w[j + 1], true);
    };
    set(&mut attr.stzw, 0, 4);
    set(&mut attr.dstzw_dx, 2, 6);
    set(&mut attr.dstzw_de, 8, 12);
    set(&mut attr.dstzw_dy, 10, 14);
}

#[cfg(test)]
mod tests;
