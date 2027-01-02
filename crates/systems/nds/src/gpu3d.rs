//! The 3D engine: the geometry engine that takes commands through GXFIFO
//! ($04000400) and the command ports ($04000440-$040005CB), and the
//! rendering engine that draws the polygons of a frame into engine A's BG0.
//!
//! Geometry is as the hardware does it, in 20.12 fixed point: the matrix
//! stacks, vertices, lighting and texture coordinates. Polygons are clipped
//! to the view volume, and drawn from VBlank after SWAP_BUFFERS, beside the
//! programs if it is much. There is a depth buffer (Z or W), Gouraud shading,
//! all texture formats, toon and highlight shading, shadows, wireframes,
//! alpha test and blending. Edge marking and fog follow on the finished
//! picture. Not done: anti-aliasing.
//!
//! Source: GBATEK, "DS 3D Video".

use crate::gpu::{Region, Vram, HEIGHT, WIDTH};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::thread::JoinHandle;

/// A matrix in 20.12 fixed point, row-vector convention (v' = v × M)
type Mat = [[i64; 4]; 4];

const ONE: i64 = 1 << 12;
const IDENTITY: Mat = [
    [ONE, 0, 0, 0],
    [0, ONE, 0, 0],
    [0, 0, ONE, 0],
    [0, 0, 0, ONE],
];

fn mul(a: &Mat, b: &Mat) -> Mat {
    let mut out = [[0; 4]; 4];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            let sum = (0..4).fold(0i64, |sum, k| sum.wrapping_add(a[i][k] * b[k][j]));
            // The elements have 32 bits.
            *v = i64::from((sum >> 12) as i32);
        }
    }
    out
}

/// Parameter words that each command takes
fn param_count(command: u8) -> Option<usize> {
    Some(match command {
        0x11 | 0x15 | 0x41 => 0,
        0x10
        | 0x12
        | 0x13
        | 0x14
        | 0x20..=0x22
        | 0x24..=0x2B
        | 0x30..=0x33
        | 0x40
        | 0x50
        | 0x60
        | 0x72 => 1,
        0x23 | 0x71 => 2,
        0x1B | 0x1C | 0x70 => 3,
        0x1A => 9,
        0x17 | 0x19 => 12,
        0x16 | 0x18 => 16,
        0x34 => 32,
        _ => return None,
    })
}

/// A vertex after the clip matrix, with its color (0-31 each) and texture
/// coordinates (texels)
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Vertex {
    #[serde(with = "emu_core::serde_state::f32_bits")]
    clip: [f32; 4],
    #[serde(with = "emu_core::serde_state::f32_bits")]
    color: [f32; 3],
    #[serde(with = "emu_core::serde_state::f32_bits")]
    tex: [f32; 2],
}

impl Vertex {
    fn lerp(&self, other: &Self, t: f32) -> Self {
        let l = |a: f32, b: f32| a + (b - a) * t;
        Self {
            clip: std::array::from_fn(|i| l(self.clip[i], other.clip[i])),
            color: std::array::from_fn(|i| l(self.color[i], other.color[i])),
            tex: std::array::from_fn(|i| l(self.tex[i], other.tex[i])),
        }
    }
}

/// A vertex on the screen
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct ScreenVertex {
    #[serde(with = "emu_core::serde_state::f32_bit")]
    x: f32,
    #[serde(with = "emu_core::serde_state::f32_bit")]
    y: f32,
    /// Z/W, for the Z-buffer
    #[serde(with = "emu_core::serde_state::f32_bit")]
    z: f32,
    /// 1/W, for perspective-correct values and the W-buffer
    #[serde(with = "emu_core::serde_state::f32_bit")]
    inv_w: f32,
    #[serde(with = "emu_core::serde_state::f32_bits")]
    color: [f32; 3],
    #[serde(with = "emu_core::serde_state::f32_bits")]
    tex: [f32; 2],
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Polygon {
    vertices: Vec<ScreenVertex>,
    attr: u32,
    teximage: u32,
    palette: u32,
}

impl Polygon {
    fn alpha(&self) -> u32 {
        (self.attr >> 16) & 0x1F
    }

    /// Pixels of the rectangle around it, for a guess of the work
    fn area(&self) -> f32 {
        let size = |value: fn(&ScreenVertex) -> f32| {
            let values = || self.vertices.iter().map(value);
            values().fold(0.0, f32::max) - values().fold(f32::MAX, f32::min)
        };
        size(|v| v.x) * size(|v| v.y)
    }

    fn translucent(&self) -> bool {
        let alpha = self.alpha();
        (alpha != 0 && alpha != 31)
            || matches!((self.teximage >> 26) & 7, 1 | 6)
            || self.mode() == SHADOW
    }

    fn mode(&self) -> u32 {
        self.attr >> 4 & 3
    }

    fn id(&self) -> u32 {
        self.attr >> 24 & 0x3F
    }

    /// The hardware draws in this order, by the last and the first line.
    fn order(&self) -> (u32, u32) {
        let lines = || self.vertices.iter().map(|v| v.y.max(0.0) as u32);
        (lines().max().unwrap_or(0), lines().min().unwrap_or(0))
    }

    /// Whether a point inside is at most a pixel from an edge
    fn is_at_edge(&self, x: f32, y: f32) -> bool {
        let next = self.vertices.iter().cycle().skip(1);
        self.vertices.iter().zip(next).any(|(a, b)| {
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let distance = (dx * (y - a.y) - dy * (x - a.x)).abs();
            distance < dx.abs().max(dy.abs())
        })
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Gpu3d {
    /// Commands of a packed GXFIFO word still to run, and their parameters
    queue: VecDeque<u8>,
    params: Vec<u32>,
    /// The command whose port is being written, and its parameters so far
    port: Option<u8>,
    port_params: Vec<u32>,

    mode: u8,
    projection: Mat,
    projection_stack: Mat,
    projection_sp: u8,
    position: Mat,
    vector: Mat,
    position_stack: [Mat; 32],
    vector_stack: [Mat; 32],
    position_sp: u8,
    texture: Mat,
    texture_stack: Mat,
    stack_error: bool,
    clip: Mat,

    color: [u8; 3],
    texcoord: [i32; 2],
    /// Texture coordinates after the texture matrix (1/16 texels)
    texcoord_out: [i32; 2],
    last: [i32; 3],
    attr_next: u32,
    attr: u32,
    teximage: u32,
    palette: u32,
    diffuse: [u8; 3],
    ambient: [u8; 3],
    specular: [u8; 3],
    emission: [u8; 3],
    shininess_table: bool,
    #[serde(with = "emu_core::serde_state::big_array")]
    shininess: [u8; 128],
    light_vector: [[i64; 3]; 4],
    light_half: [[i64; 3]; 4],
    light_color: [[u8; 3]; 4],
    viewport: [u8; 4],

    primitive: u8,
    vertices: Vec<Vertex>,
    strip: usize,
    polygons: Vec<Polygon>,
    vertex_count: usize,
    /// The polygons of the last SWAP_BUFFERS, to be drawn at VBlank, and
    /// the command's settings
    swapped: Option<(Vec<Polygon>, u32)>,

    box_test: bool,
    position_result: [i64; 4],
    vector_result: [i64; 3],

    /// The drawn picture: 15-bit color, alpha (0-31) from bit 16; alpha 0
    /// where nothing was drawn. Empty while the next one is drawn
    #[serde(skip)]
    pub picture: Vec<u32>,
    /// The next picture, and the memory with its textures, which is kept to be used again
    #[serde(skip)]
    drawing: RefCell<Option<Drawing>>,
    #[serde(skip)]
    textures: Option<Box<Vram>>,
}

type Drawn = (Vec<u32>, Box<Vram>);

/// Saving has only shared access to the machine. It can wait for the worker,
/// but leaves its result here until the normal emulation consumes it.
#[derive(Debug)]
enum Drawing {
    Running(JoinHandle<Drawn>),
    Ready(Drawn),
}

impl Drawing {
    fn finish(self) -> Drawn {
        match self {
            Self::Ready(result) => result,
            Self::Running(worker) => match worker.join() {
                Ok(result) => result,
                Err(panic) => std::panic::resume_unwind(panic),
            },
        }
    }
}

impl Default for Gpu3d {
    fn default() -> Self {
        Self {
            queue: VecDeque::new(),
            params: Vec::new(),
            port: None,
            port_params: Vec::new(),
            mode: 0,
            projection: IDENTITY,
            projection_stack: IDENTITY,
            projection_sp: 0,
            position: IDENTITY,
            vector: IDENTITY,
            position_stack: [IDENTITY; 32],
            vector_stack: [IDENTITY; 32],
            position_sp: 0,
            texture: IDENTITY,
            texture_stack: IDENTITY,
            stack_error: false,
            clip: IDENTITY,
            color: [31; 3],
            texcoord: [0; 2],
            texcoord_out: [0; 2],
            last: [0; 3],
            attr_next: 0,
            attr: 0,
            teximage: 0,
            palette: 0,
            diffuse: [0; 3],
            ambient: [0; 3],
            specular: [0; 3],
            emission: [0; 3],
            shininess_table: false,
            shininess: [0; 128],
            light_vector: [[0; 3]; 4],
            light_half: [[0; 3]; 4],
            light_color: [[0; 3]; 4],
            viewport: [0, 0, 255, 191],
            primitive: 0,
            vertices: Vec::new(),
            strip: 0,
            polygons: Vec::new(),
            vertex_count: 0,
            swapped: None,
            box_test: true,
            position_result: [0; 4],
            vector_result: [0; 3],
            picture: vec![0; WIDTH * HEIGHT],
            drawing: RefCell::new(None),
            textures: None,
        }
    }
}

/// Sign-extend the low `bits` bits
fn sext(v: u32, bits: u32) -> i64 {
    i64::from(((v << (32 - bits)) as i32) >> (32 - bits))
}

/// A color of three 5-bit channels from a 15-bit one
fn rgb(c: u32) -> [u8; 3] {
    [
        (c & 0x1F) as u8,
        ((c >> 5) & 0x1F) as u8,
        ((c >> 10) & 0x1F) as u8,
    ]
}

impl Gpu3d {
    /// A word written to I/O at `offset` from $04000000
    pub fn write(&mut self, offset: u32, val: u32) {
        match offset {
            0x400..=0x43F => self.fifo(val),
            0x440..=0x5FF => {
                let command = ((offset - 0x400) / 4) as u8;
                let Some(count) = param_count(command) else {
                    return;
                };
                if self.port != Some(command) {
                    self.port = Some(command);
                    self.port_params.clear();
                }
                self.port_params.push(val);
                if self.port_params.len() >= count {
                    self.port = None;
                    let params = std::mem::take(&mut self.port_params);
                    self.execute(command, &params);
                    self.port_params = params;
                }
            }
            0x600 => {
                // GXSTAT: writing bit 15 acknowledges a stack error
                if val & 0x8000 != 0 {
                    self.stack_error = false;
                    self.projection_sp = 0;
                }
            }
            _ => {}
        }
    }

    /// A word to GXFIFO: packed commands, then their parameters
    fn fifo(&mut self, val: u32) {
        if self.queue.is_empty() {
            self.queue = val.to_le_bytes().into_iter().filter(|&c| c != 0).collect();
            self.params.clear();
            self.run_queue();
            return;
        }
        self.params.push(val);
        self.run_queue();
    }

    /// Run the queued commands whose parameters are all there
    fn run_queue(&mut self) {
        while let Some(&command) = self.queue.front() {
            let count = param_count(command).unwrap_or(0);
            if self.params.len() < count {
                return;
            }
            self.queue.pop_front();
            let mut params = std::mem::take(&mut self.params);
            self.execute(command, &params);
            params.clear();
            self.params = params;
        }
    }

    /// GXSTAT and the result registers
    pub fn read(&self, offset: u32) -> Option<u32> {
        Some(match offset {
            0x600 => {
                u32::from(self.box_test) << 1
                    | u32::from(self.position_sp & 0x1F) << 8
                    | u32::from(self.projection_sp & 1) << 13
                    // Bit 14 is on during a push or pop, which takes no time here
                    | u32::from(self.stack_error) << 15
                    | 3 << 25 // FIFO empty, less than half full
                    | u32::from(self.swapped.is_some()) << 27
            }
            0x604 => {
                (self.polygons.len() as u32).min(2048) | (self.vertex_count as u32).min(6144) << 16
            }
            0x620..=0x62F => self.position_result[((offset - 0x620) / 4) as usize] as u32,
            0x630..=0x635 => {
                let i = ((offset - 0x630) / 2) as usize;
                let v = (self.vector_result[i] & 0xFFFF) as u32;
                if offset & 2 != 0 {
                    v
                } else {
                    v | ((self.vector_result.get(i + 1).copied().unwrap_or(0) & 0xFFFF) as u32)
                        << 16
                }
            }
            0x640..=0x67F => {
                let i = ((offset - 0x640) / 4) as usize;
                self.clip[i / 4][i % 4] as u32
            }
            0x680..=0x6A3 => {
                let i = ((offset - 0x680) / 4) as usize;
                self.vector[i / 3][i % 3] as u32
            }
            _ => return None,
        })
    }

    /// GXFIFO interrupt: when on, the FIFO is always empty
    pub fn irq(&self, gxstat_control: u32) -> bool {
        matches!(gxstat_control >> 30, 1 | 2)
    }

    fn update_clip(&mut self) {
        self.clip = mul(&self.position, &self.projection);
    }

    /// Matrix from parameters: `rows` rows of `cols` values
    fn matrix(params: &[u32], rows: usize, cols: usize) -> Mat {
        let mut m = IDENTITY;
        for r in 0..rows {
            for c in 0..cols {
                m[r][c] = i64::from(params[r * cols + c] as i32);
            }
            if cols == 3 {
                m[r][3] = if r == 3 { ONE } else { 0 };
            }
        }
        m
    }

    /// Load (`mult` false) or multiply into the current matrix
    fn apply(&mut self, m: Mat, mult: bool, to_vector: bool) {
        let combine = |cur: &Mat| if mult { mul(&m, cur) } else { m };
        match self.mode {
            0 => self.projection = combine(&self.projection),
            1 => self.position = combine(&self.position),
            2 => {
                self.position = combine(&self.position);
                if to_vector {
                    self.vector = combine(&self.vector);
                }
            }
            _ => self.texture = combine(&self.texture),
        }
        self.update_clip();
    }

    fn execute(&mut self, command: u8, p: &[u32]) {
        match command {
            0x10 => self.mode = (p[0] & 3) as u8,
            0x11 => match self.mode {
                0 => {
                    if self.projection_sp > 0 {
                        self.stack_error = true;
                    }
                    self.projection_stack = self.projection;
                    self.projection_sp = 1;
                }
                1 | 2 => {
                    let sp = usize::from(self.position_sp & 31);
                    if self.position_sp >= 31 {
                        self.stack_error = true;
                    }
                    self.position_stack[sp] = self.position;
                    self.vector_stack[sp] = self.vector;
                    self.position_sp = (self.position_sp + 1) & 63;
                }
                _ => self.texture_stack = self.texture,
            },
            0x12 => {
                match self.mode {
                    0 => {
                        self.projection_sp = 0;
                        self.projection = self.projection_stack;
                    }
                    1 | 2 => {
                        let n = sext(p[0], 6) as i8;
                        let sp = (self.position_sp as i8).wrapping_sub(n);
                        if !(0..=31).contains(&sp) {
                            self.stack_error = true;
                        }
                        self.position_sp = (sp as u8) & 63;
                        let at = usize::from(self.position_sp & 31);
                        self.position = self.position_stack[at];
                        self.vector = self.vector_stack[at];
                    }
                    _ => self.texture = self.texture_stack,
                }
                self.update_clip();
            }
            0x13 => match self.mode {
                0 => self.projection_stack = self.projection,
                1 | 2 => {
                    let at = (p[0] & 31) as usize;
                    if at == 31 {
                        self.stack_error = true;
                    }
                    self.position_stack[at] = self.position;
                    self.vector_stack[at] = self.vector;
                }
                _ => self.texture_stack = self.texture,
            },
            0x14 => {
                match self.mode {
                    0 => self.projection = self.projection_stack,
                    1 | 2 => {
                        let at = (p[0] & 31) as usize;
                        if at == 31 {
                            self.stack_error = true;
                        }
                        self.position = self.position_stack[at];
                        self.vector = self.vector_stack[at];
                    }
                    _ => self.texture = self.texture_stack,
                }
                self.update_clip();
            }
            0x15 => self.apply(IDENTITY, false, true),
            0x16 => self.apply(Self::matrix(p, 4, 4), false, true),
            0x17 => self.apply(Self::matrix(p, 4, 3), false, true),
            0x18 => self.apply(Self::matrix(p, 4, 4), true, true),
            0x19 => self.apply(Self::matrix(p, 4, 3), true, true),
            0x1A => self.apply(Self::matrix(p, 3, 3), true, true),
            0x1B => {
                let mut m = IDENTITY;
                for i in 0..3 {
                    m[i][i] = i64::from(p[i] as i32);
                }
                // Scaling leaves the vector matrix alone
                self.apply(m, true, false);
            }
            0x1C => {
                let mut m = IDENTITY;
                for i in 0..3 {
                    m[3][i] = i64::from(p[i] as i32);
                }
                self.apply(m, true, true);
            }
            0x20 => self.color = rgb(p[0]),
            0x21 => self.normal(p[0]),
            0x22 => {
                self.texcoord = [sext(p[0], 16) as i32, sext(p[0] >> 16, 16) as i32];
                if self.teximage >> 30 == 1 {
                    // Texture coordinate source: through the texture matrix
                    let m = &self.texture;
                    let (s, t) = (i64::from(self.texcoord[0]), i64::from(self.texcoord[1]));
                    let out =
                        |c: usize| ((s * m[0][c] + t * m[1][c] + m[2][c] + m[3][c]) >> 12) as i32;
                    self.texcoord_out = [out(0), out(1)];
                } else {
                    self.texcoord_out = self.texcoord;
                }
            }
            0x23 => self.vertex([
                sext(p[0], 16) as i32,
                sext(p[0] >> 16, 16) as i32,
                sext(p[1], 16) as i32,
            ]),
            0x24 => self.vertex([
                (sext(p[0], 10) << 6) as i32,
                (sext(p[0] >> 10, 10) << 6) as i32,
                (sext(p[0] >> 20, 10) << 6) as i32,
            ]),
            0x25 => self.vertex([
                sext(p[0], 16) as i32,
                sext(p[0] >> 16, 16) as i32,
                self.last[2],
            ]),
            0x26 => self.vertex([
                sext(p[0], 16) as i32,
                self.last[1],
                sext(p[0] >> 16, 16) as i32,
            ]),
            0x27 => self.vertex([
                self.last[0],
                sext(p[0], 16) as i32,
                sext(p[0] >> 16, 16) as i32,
            ]),
            0x28 => {
                // VTX_DIFF uses signed 10-bit deltas in 1/4096 units, the
                // same fractional units as the stored VTX_16 coordinates.
                let d = |shift: u32| sext(p[0] >> shift, 10) as i32;
                self.vertex([
                    self.last[0] + d(0),
                    self.last[1] + d(10),
                    self.last[2] + d(20),
                ]);
            }
            0x29 => self.attr_next = p[0],
            0x2A => self.teximage = p[0],
            0x2B => self.palette = p[0] & 0x1FFF,
            0x30 => {
                self.diffuse = rgb(p[0]);
                self.ambient = rgb(p[0] >> 16);
                if p[0] & 0x8000 != 0 {
                    self.color = self.diffuse;
                }
            }
            0x31 => {
                self.specular = rgb(p[0]);
                self.emission = rgb(p[0] >> 16);
                self.shininess_table = p[0] & 0x8000 != 0;
            }
            0x32 => {
                let n = (p[0] >> 30) as usize;
                let v = [
                    sext(p[0], 10) << 3,
                    sext(p[0] >> 10, 10) << 3,
                    sext(p[0] >> 20, 10) << 3,
                ];
                let m = &self.vector;
                let l: [i64; 3] = std::array::from_fn(|c| {
                    (v[0] * m[0][c] + v[1] * m[1][c] + v[2] * m[2][c]) >> 12
                });
                self.light_vector[n] = l;
                // Half way between the light and the line of sight (0, 0, -1)
                self.light_half[n] = [l[0] / 2, l[1] / 2, (l[2] - ONE) / 2];
            }
            0x33 => self.light_color[(p[0] >> 30) as usize] = rgb(p[0]),
            0x34 => {
                for (i, word) in p.iter().enumerate() {
                    for (j, b) in word.to_le_bytes().into_iter().enumerate() {
                        self.shininess[i * 4 + j] = b;
                    }
                }
            }
            0x40 => {
                self.primitive = (p[0] & 3) as u8;
                self.vertices.clear();
                self.strip = 0;
                self.attr = self.attr_next;
            }
            0x41 => {}
            0x50 => {
                let polygons = std::mem::take(&mut self.polygons);
                self.vertex_count = 0;
                self.swapped = Some((polygons, p[0]));
            }
            0x60 => self.viewport = p[0].to_le_bytes(),
            0x70 => self.box_test = true,
            0x71 => {
                let v = [sext(p[0], 16), sext(p[0] >> 16, 16), sext(p[1], 16), ONE];
                self.last = [v[0] as i32, v[1] as i32, v[2] as i32];
                let m = &self.clip;
                self.position_result =
                    std::array::from_fn(|c| (0..4).map(|r| v[r] * m[r][c]).sum::<i64>() >> 12);
            }
            0x72 => {
                let v = [
                    sext(p[0], 10) << 3,
                    sext(p[0] >> 10, 10) << 3,
                    sext(p[0] >> 20, 10) << 3,
                ];
                let m = &self.vector;
                self.vector_result = std::array::from_fn(|c| {
                    let r = (v[0] * m[0][c] + v[1] * m[1][c] + v[2] * m[2][c]) >> 12;
                    // 1.3.12, sign-extended from bit 12
                    sext(r as u32, 13)
                });
            }
            _ => {}
        }
    }

    /// NORMAL: the vertex color from the lights, and texture coordinates
    /// for the normal source
    fn normal(&mut self, val: u32) {
        let n = [
            sext(val, 10) << 3,
            sext(val >> 10, 10) << 3,
            sext(val >> 20, 10) << 3,
        ];
        if self.teximage >> 30 == 2 {
            let m = &self.texture;
            let out = |c: usize| {
                (((n[0] * m[0][c] + n[1] * m[1][c] + n[2] * m[2][c]) >> 21) as i32)
                    + self.texcoord[c]
            };
            self.texcoord_out = [out(0), out(1)];
        }
        let m = &self.vector;
        let n: [i64; 3] =
            std::array::from_fn(|c| (n[0] * m[0][c] + n[1] * m[1][c] + n[2] * m[2][c]) >> 12);
        let mut color = [0i64; 3];
        for (c, v) in color.iter_mut().enumerate() {
            *v = i64::from(self.emission[c]);
        }
        for light in 0..4 {
            if self.attr & (1 << light) == 0 {
                continue;
            }
            let dot = |v: &[i64; 3]| -(v[0] * n[0] + v[1] * n[1] + v[2] * n[2]) >> 12;
            let diffuse = dot(&self.light_vector[light]).clamp(0, ONE);
            let half = dot(&self.light_half[light]).clamp(0, ONE);
            let mut shine = (half * half) >> 12;
            if self.shininess_table {
                shine = i64::from(self.shininess[(shine >> 5).min(127) as usize]) << 4;
            }
            let lc = self.light_color[light];
            for c in 0..3 {
                let l = i64::from(lc[c]);
                color[c] += ((i64::from(self.specular[c]) * l * shine) >> 12) / 31
                    + ((i64::from(self.diffuse[c]) * l * diffuse) >> 12) / 31
                    + i64::from(self.ambient[c]) * l / 31;
            }
        }
        self.color = color.map(|v| v.clamp(0, 31) as u8);
    }

    fn vertex(&mut self, v: [i32; 3]) {
        self.last = v;
        let (x, y, z) = (i64::from(v[0]), i64::from(v[1]), i64::from(v[2]));
        if self.teximage >> 30 == 3 {
            let m = &self.texture;
            let out = |c: usize| {
                (((x * m[0][c] + y * m[1][c] + z * m[2][c]) >> 24) as i32) + self.texcoord[c]
            };
            self.texcoord_out = [out(0), out(1)];
        }
        let m = &self.clip;
        let clip: [f32; 4] = std::array::from_fn(|c| {
            ((x * m[0][c] + y * m[1][c] + z * m[2][c] + ONE * m[3][c]) >> 12) as f32
        });
        self.vertices.push(Vertex {
            clip,
            color: self.color.map(f32::from),
            tex: self.texcoord_out.map(|t| t as f32 / 16.0),
        });
        self.vertex_count += 1;
        let n = self.vertices.len();
        match self.primitive {
            0 if n == 3 => {
                let vs = [0, 1, 2].map(|i| self.vertices[i]);
                self.vertices.clear();
                self.polygon(&vs);
            }
            1 if n == 4 => {
                let vs = [0, 1, 2, 3].map(|i| self.vertices[i]);
                self.vertices.clear();
                self.polygon(&vs);
            }
            2 if n == 3 => {
                let vs = &self.vertices;
                let tri = if self.strip.is_multiple_of(2) {
                    [vs[0], vs[1], vs[2]]
                } else {
                    [vs[1], vs[0], vs[2]]
                };
                self.strip += 1;
                self.vertices.remove(0);
                self.polygon(&tri);
            }
            3 if n == 4 => {
                let vs = &self.vertices;
                let quad = [vs[0], vs[1], vs[3], vs[2]];
                self.vertices.drain(..2);
                self.polygon(&quad);
            }
            _ => {}
        }
    }

    /// A polygon of the vertices: culled, clipped, and kept for drawing
    fn polygon(&mut self, vs: &[Vertex]) {
        if self.polygons.len() >= 2048 {
            return;
        }
        // Which side faces the viewer, from the determinant of x, y, w
        let (a, b, c) = (vs[0].clip, vs[1].clip, vs[2].clip);
        let det = f64::from(a[0])
            * (f64::from(b[1]) * f64::from(c[3]) - f64::from(c[1]) * f64::from(b[3]))
            - f64::from(a[1])
                * (f64::from(b[0]) * f64::from(c[3]) - f64::from(c[0]) * f64::from(b[3]))
            + f64::from(a[3])
                * (f64::from(b[0]) * f64::from(c[1]) - f64::from(c[0]) * f64::from(b[1]));
        let front = det > 0.0;
        let show = if front {
            self.attr & 0x80 != 0
        } else {
            self.attr & 0x40 != 0
        };
        if !show && det != 0.0 {
            return;
        }
        let is_inside = |v: &Vertex| {
            let [x, y, z, w] = v.clip;
            x.abs() <= w && y.abs() <= w && z.abs() <= w
        };
        let clipped = match vs.iter().all(is_inside) {
            true => Cow::Borrowed(vs),
            false => Cow::Owned(clip_polygon(vs, self.attr & 0x1000 != 0)),
        };
        if clipped.len() < 3 {
            return;
        }
        let [x1, y1, x2, y2] = self.viewport.map(f32::from);
        let (width, height) = (x2 - x1 + 1.0, y2 - y1 + 1.0);
        let vertices = clipped
            .iter()
            .map(|v| {
                let w = v.clip[3];
                let inv_w = 1.0 / w;
                ScreenVertex {
                    x: (v.clip[0] * inv_w + 1.0) * width / 2.0 + x1,
                    y: (1.0 - v.clip[1] * inv_w) * height / 2.0 + (191.0 - y2),
                    z: v.clip[2] * inv_w,
                    inv_w,
                    color: v.color,
                    tex: v.tex,
                }
            })
            .collect();
        self.polygons.push(Polygon {
            vertices,
            attr: self.attr,
            teximage: self.teximage,
            palette: self.palette,
        });
    }

    /// Draw the polygons of the last SWAP_BUFFERS, at VBlank. `io` is the
    /// ARM9's I/O from $04000000. The picture may come later: see [`Self::finish`].
    pub fn render(&mut self, io: &[u8], vram: &Vram) {
        self.render_from(io, vram, THREADS_FROM);
    }

    /// [`Self::render`] with threads if there are `threads_from` pixels or more to draw
    fn render_from(&mut self, io: &[u8], vram: &Vram, threads_from: f32) {
        self.finish();
        let Some((polygons, settings)) = self.swapped.take() else {
            return;
        };
        if polygons.iter().map(Polygon::area).sum::<f32>() < threads_from {
            return draw_picture(&polygons, settings, io, vram, 1, &mut self.picture);
        }
        // The programs go on meanwhile, with the VBlank. They may change all but the copies.
        let mut picture = std::mem::take(&mut self.picture);
        let mut textures = self.textures.take().unwrap_or_default();
        textures.copy_textures(vram);
        let io = io[..IO_SIZE].to_vec();
        *self.drawing.get_mut() = Some(Drawing::Running(std::thread::spawn(move || {
            draw_picture(&polygons, settings, &io, &textures, THREADS, &mut picture);
            (picture, textures)
        })));
    }

    /// Wait until [`Self::picture`] is the last one.
    pub fn finish(&mut self) {
        if let Some(drawing) = self.drawing.get_mut().take() {
            let (picture, textures) = drawing.finish();
            self.picture = picture;
            self.textures = Some(textures);
        }
    }

    /// The complete next picture, without consuming it early in the normal
    /// display pipeline. The texture allocation is only a reusable workspace.
    pub(crate) fn with_saved_picture<R>(&self, f: impl FnOnce(&[u32]) -> R) -> R {
        let mut drawing = self.drawing.borrow_mut();
        if let Some(job) = drawing.take() {
            *drawing = Some(Drawing::Ready(job.finish()));
        }
        match drawing.as_ref() {
            Some(Drawing::Ready((picture, _))) => f(picture),
            _ => f(&self.picture),
        }
    }

    pub(crate) fn is_valid(&self) -> bool {
        let polygons_valid = |polygons: &[Polygon]| {
            polygons.len() <= 2048
                && polygons
                    .iter()
                    .all(|p| (3..=16).contains(&p.vertices.len()))
        };
        self.mode <= 3
            && self.projection_sp <= 1
            && self.position_sp <= 63
            && self.primitive <= 3
            && self.vertices.len() <= 4
            && self.queue.len() <= 4
            && self.params.len() <= 32
            && self.port_params.len() <= 32
            && self
                .queue
                .front()
                .is_none_or(|&cmd| self.params.len() < param_count(cmd).unwrap_or(0))
            && self.port.is_none_or(|cmd| {
                param_count(cmd).is_some_and(|count| self.port_params.len() < count)
            })
            && polygons_valid(&self.polygons)
            && self.swapped.as_ref().is_none_or(|(p, _)| polygons_valid(p))
    }

    #[cfg(test)]
    pub(crate) fn drawing_pending(&self) -> bool {
        self.drawing.borrow().is_some()
    }
}

/// Registers up to those of the 3D engine
const IO_SIZE: usize = 0x3C0;

/// Draw polygons, with a number of threads.
fn draw_picture(
    polygons: &[Polygon],
    settings: u32,
    io: &[u8],
    vram: &Vram,
    threads: usize,
    picture: &mut [u32],
) {
    let w_buffer = settings & 2 != 0;
    let reg16 = |at: usize| u16::from_le_bytes([io[at], io[at + 1]]);
    let reg32 = |at: usize| u32::from_le_bytes(io[at..at + 4].try_into().unwrap());
    let disp3dcnt = reg16(0x60);
    let clear = reg32(0x350);
    let clear_id = clear >> 24 & 0x3F;
    // A depth of 15 bits as either buffer sees it: Z/W from -1 to 1, or W
    let depth_of = |depth: u16| match (depth & 0x7FFF, w_buffer) {
        (0x7FFF, true) => f32::MAX,
        (depth, true) => f32::from(depth) * W_STEP,
        (depth, false) => f32::from(depth) / MOST_DEPTH * 2.0 - 1.0,
    };
    let mut depth = vec![depth_of(reg16(0x354)); WIDTH * HEIGHT];
    let mut marks = vec![clear_id | ((clear >> 15 & 1) * HAS_FOG); WIDTH * HEIGHT];
    picture.fill(clear & 0x1F_7FFF);
    if disp3dcnt & 0x4000 != 0 {
        // A picture and its depth from texture slots 2 and 3
        let (left, top) = (usize::from(io[0x356]), usize::from(io[0x357]));
        for i in 0..WIDTH * HEIGHT {
            let (x, y) = ((i % WIDTH + left) & 0xFF, (i / WIDTH + top) & 0xFF);
            let at = 2 * (y * 256 + x) as u32;
            let color = u32::from(vram.read16(Region::Tex, 0x4_0000 + at));
            let far = vram.read16(Region::Tex, 0x6_0000 + at);
            picture[i] = color & 0x7FFF | ((color >> 15) * (31 << 16));
            depth[i] = depth_of(far);
            marks[i] = clear_id | (u32::from(far >> 15) * HAS_FOG);
        }
    }
    let ctx = Context {
        vram,
        textures: disp3dcnt & 1 != 0,
        alpha_test: (disp3dcnt & 4 != 0).then(|| u32::from(io[0x340] & 0x1F)),
        blending: disp3dcnt & 8 != 0,
        w_buffer,
        highlights: disp3dcnt & 2 != 0,
        toon: std::array::from_fn(|i| rgb(reg16(0x380 + 2 * i).into()).map(u32::from)),
    };
    let (mut order, mut translucent): (Vec<&Polygon>, Vec<&Polygon>) =
        polygons.iter().partition(|p| !p.translucent());
    order.sort_by_key(|p| p.order());
    if settings & 1 == 0 {
        translucent.sort_by_key(|p| p.order());
    }
    order.extend(translucent);
    // Threads draw a part of the lines each.
    let rows = HEIGHT.div_ceil(threads);
    let draw = |mut part: Part| {
        let mut was_mask = false;
        for polygon in &order {
            let is_mask = polygon.mode() == SHADOW && polygon.id() == 0;
            if is_mask && !was_mask {
                part.marks.iter_mut().for_each(|marks| *marks &= !IN_SHADOW);
            }
            was_mask = is_mask;
            draw_polygon(&ctx, polygon, &mut part);
        }
    };
    let size = rows * WIDTH;
    let depths = depth.chunks_mut(size).zip(marks.chunks_mut(size));
    let parts = picture.chunks_mut(size).zip(depths).enumerate();
    let mut parts = parts.map(|(part, (picture, (depth, marks)))| Part {
        top: part * rows,
        picture,
        depth,
        marks,
    });
    std::thread::scope(|scope| {
        let own = parts.next();
        for part in parts {
            scope.spawn(move || draw(part));
        }
        own.map(draw);
    });
    if disp3dcnt & 0x20 != 0 {
        let colors = std::array::from_fn(|i| reg16(0x330 + 2 * i).into());
        mark_edges(&colors, clear_id, &depth, &marks, picture);
    }
    if disp3dcnt & 0x80 != 0 {
        let fog = Fog {
            color: reg32(0x358),
            only_alpha: disp3dcnt & 0x40 != 0,
            offset: f32::from(reg16(0x35C) & 0x7FFF),
            step: f32::from(0x400u16 >> (disp3dcnt >> 8 & 0xF)),
            table: std::array::from_fn(|i| f32::from(io[0x360 + i] & 0x7F)),
        };
        for (i, pixel) in picture.iter_mut().enumerate() {
            if marks[i] & HAS_FOG != 0 {
                let depth = if w_buffer {
                    depth[i] / W_STEP
                } else {
                    (depth[i] + 1.0) / 2.0 * MOST_DEPTH
                };
                *pixel = fog.over(*pixel, depth.min(MOST_DEPTH));
            }
        }
    }
}

/// The mode of shadow polygons in POLYGON_ATTR
const SHADOW: u32 = 3;
/// The most that CLEAR_DEPTH and the fog count to, and the part of W that is a step there
const MOST_DEPTH: f32 = 0x7FFF as f32;
const W_STEP: f32 = 512.0;

// What is known of each pixel besides color and depth. The ID of the last opaque polygon
// is in the lowest bits.
const OPAQUE_ID: u32 = 0x3F;
/// The ID of the last translucent polygon, with the bit above it if there is one
const TRANSLUCENT_ID: u32 = 0x7F << 6;
const HAS_FOG: u32 = 1 << 13;
/// Where a shadow polygon is drawn: its mask was behind something here.
const IN_SHADOW: u32 = 1 << 14;

/// Some lines of the picture, from the line `top`
struct Part<'a> {
    top: usize,
    picture: &'a mut [u32],
    depth: &'a mut [f32],
    marks: &'a mut [u32],
}

/// Draw lines where polygons with different IDs meet, on the one in front.
fn mark_edges(colors: &[u32; 8], clear_id: u32, depth: &[f32], marks: &[u32], picture: &mut [u32]) {
    for i in 0..WIDTH * HEIGHT {
        if marks[i] & TRANSLUCENT_ID != 0 || picture[i] >> 16 == 0 {
            continue;
        }
        let id = marks[i] & OPAQUE_ID;
        let (x, y) = (i % WIDTH, i / WIDTH);
        let neighbours = [
            (x > 0).then(|| i - 1),
            (x + 1 < WIDTH).then(|| i + 1),
            (y > 0).then(|| i - WIDTH),
            (y + 1 < HEIGHT).then(|| i + WIDTH),
        ];
        let is_edge = neighbours.iter().any(|&n| match n {
            Some(n) => marks[n] & OPAQUE_ID != id && depth[i] < depth[n],
            None => clear_id != id,
        });
        if is_edge {
            picture[i] = picture[i] & !0x7FFF | colors[id as usize >> 3] & 0x7FFF;
        }
    }
}

struct Fog {
    /// With its alpha from bit 16
    color: u32,
    only_alpha: bool,
    /// The depth where it starts, and what is between two entries of the table
    offset: f32,
    step: f32,
    table: [f32; 32],
}

impl Fog {
    /// A pixel at a depth of 15 bits
    fn over(&self, pixel: u32, depth: f32) -> u32 {
        let place = if self.step > 0.0 {
            ((depth - self.offset) / self.step - 1.0).clamp(0.0, 31.0)
        } else if depth > self.offset {
            31.0
        } else {
            0.0
        };
        let entry = place as usize;
        let (this, next) = (self.table[entry], self.table[(entry + 1).min(31)]);
        let density = (this + (next - this) * place.fract()) as u32;
        let density = if density == 127 { 128 } else { density };
        let mix = |at: u32| {
            let (from, to) = (pixel >> at & 31, self.color >> at & 31);
            ((to * density + from * (128 - density)) / 128) << at
        };
        if self.only_alpha {
            pixel & 0x7FFF | mix(16)
        } else {
            mix(0) | mix(5) | mix(10) | mix(16)
        }
    }
}

/// Parts that the picture is divided into, with a thread for each
const THREADS: usize = 4;
/// Pixels around the polygons from which it is worth to start the threads
const THREADS_FROM: f32 = 20_000.0;

/// Clip a polygon to -W ≤ X, Y, Z ≤ W. Without `far_plane` a polygon that
/// crosses the far plane is not drawn.
fn clip_polygon(vs: &[Vertex], far_plane: bool) -> Vec<Vertex> {
    let mut poly: Vec<Vertex> = vs.to_vec();
    for axis in [2usize, 0, 1] {
        for sign in [1.0f32, -1.0] {
            if poly.is_empty() {
                return poly;
            }
            let dist = |v: &Vertex| v.clip[3] - sign * v.clip[axis];
            if axis == 2 && sign > 0.0 && !far_plane && poly.iter().any(|v| dist(v) < 0.0) {
                return Vec::new();
            }
            let mut out = Vec::with_capacity(poly.len() + 2);
            for i in 0..poly.len() {
                let (cur, next) = (&poly[i], &poly[(i + 1) % poly.len()]);
                let (dc, dn) = (dist(cur), dist(next));
                if dc >= 0.0 {
                    out.push(*cur);
                }
                if (dc >= 0.0) != (dn >= 0.0) {
                    out.push(cur.lerp(next, dc / (dc - dn)));
                }
            }
            poly = out;
        }
    }
    poly
}

struct Context<'a> {
    vram: &'a Vram,
    textures: bool,
    alpha_test: Option<u32>,
    blending: bool,
    w_buffer: bool,
    /// Toon polygons are lit by the table, and do not take their color from it
    highlights: bool,
    toon: [[u32; 3]; 32],
}

/// Draw a polygon in a part of the picture.
fn draw_polygon(ctx: &Context, polygon: &Polygon, part: &mut Part) {
    let Part {
        top,
        picture,
        depth,
        marks,
    } = part;
    let top = *top;
    let is_wireframe = polygon.alpha() == 0;
    let alpha = if is_wireframe { 31 } else { polygon.alpha() };
    let mode = polygon.mode();
    let id = polygon.id();
    let is_mask = mode == SHADOW && id == 0;
    let has_fog = polygon.attr & 0x8000 != 0;
    let textured = ctx.textures && (polygon.teximage >> 26) & 7 != 0;
    let mut texture = Texture::new(ctx.vram, polygon.teximage, polygon.palette);
    let translucent = polygon.translucent();
    let depth_write = !translucent || polygon.attr & 0x800 != 0;
    let equal = polygon.attr & 0x4000 != 0;
    let v = &polygon.vertices;
    let bottom = top + picture.len() / WIDTH;
    for i in 1..v.len() - 1 {
        let (a, b, c) = (&v[0], &v[i], &v[i + 1]);
        let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        if area.abs() < 1e-6 {
            continue;
        }
        // 1/W, Z/W, and the color and texture coordinates divided by W change evenly along a
        // line.
        let corners = [a, b, c];
        let numbers = corners.map(|v| {
            let ([red, green, blue], [s, t]) = (v.color.map(|k| k * v.inv_w), v.tex);
            [
                red,
                green,
                blue,
                s * v.inv_w,
                t * v.inv_w,
                v.inv_w,
                v.z,
                0.0,
            ]
        });
        let sum = |[w0, w1, w2]: [f32; 3]| -> [f32; 8] {
            std::array::from_fn(|k| w0 * numbers[0][k] + w1 * numbers[1][k] + w2 * numbers[2][k])
        };
        let per_area = 1.0 / area;
        let steps = sum([b.y - c.y, c.y - a.y, a.y - b.y].map(|step| step * per_area));
        let min_x = a.x.min(b.x).min(c.x).floor().max(0.0) as usize;
        let max_x = (a.x.max(b.x).max(c.x).ceil() as usize).min(WIDTH);
        let min_y = (a.y.min(b.y).min(c.y).floor().max(0.0) as usize).max(top);
        let max_y = (a.y.max(b.y).max(c.y).ceil() as usize).min(bottom);
        for y in min_y..max_y {
            let py = y as f32 + 0.5;
            let (mut from, mut to) = covered(&corners, area, py, min_x, max_x);
            let is_outside = |x: usize| !is_inside(weights(&corners, per_area, x as f32 + 0.5, py));
            while from < to && is_outside(from) {
                from += 1;
            }
            while from < to && is_outside(to - 1) {
                to -= 1;
            }
            let start = sum(weights(&corners, per_area, from as f32 + 0.5, py));
            for x in from..to {
                let px = x as f32 + 0.5;
                let i = (y - top) * WIDTH + x;
                let along = (x - from) as f32;
                let inv_w = start[5] + steps[5] * along;
                let w = 1.0 / inv_w;
                let z = if ctx.w_buffer {
                    w
                } else {
                    start[6] + steps[6] * along
                };
                let pass = if equal {
                    (z - depth[i]).abs() <= if ctx.w_buffer { 0.01 * z.abs() } else { 0.0005 }
                } else {
                    z < depth[i]
                };
                if is_mask {
                    if !pass {
                        marks[i] |= IN_SHADOW;
                    }
                    continue;
                }
                if !pass || is_wireframe && !polygon.is_at_edge(px, py) {
                    continue;
                }
                let is_own = marks[i] & OPAQUE_ID == id;
                if mode == SHADOW && (marks[i] & IN_SHADOW == 0 || is_own) {
                    continue;
                }
                // Rounding must not take a number that is whole to the one below.
                let values: [f32; 8] =
                    std::array::from_fn(|k| (start[k] + steps[k] * along) * w + 1.0 / 64.0);
                let color = [0, 1, 2].map(|k| values[k].clamp(0.0, 31.0) as u32);
                let toon = ctx.toon[color[0] as usize];
                let color = match (mode, ctx.highlights) {
                    (2, false) => toon,
                    (2, true) => [color[0]; 3],
                    _ => color,
                };
                let (mut out, mut out_alpha) = (color, alpha);
                if textured {
                    let Some((texel, texel_alpha)) = texture.texel(values[3], values[4]) else {
                        continue;
                    };
                    let tc = rgb(u32::from(texel)).map(u32::from);
                    if mode == 1 {
                        // Decal: the texture over the vertex color by its alpha
                        out = std::array::from_fn(|k| {
                            (tc[k] * texel_alpha + color[k] * (31 - texel_alpha)) / 31
                        });
                    } else {
                        out = std::array::from_fn(|k| ((tc[k] + 1) * (color[k] + 1) - 1) / 32);
                        out_alpha = ((texel_alpha + 1) * (alpha + 1) - 1) / 32;
                    }
                }
                if mode == 2 && ctx.highlights {
                    out = std::array::from_fn(|k| (out[k] + toon[k]).min(31));
                }
                if out_alpha == 0 || ctx.alpha_test.is_some_and(|r| out_alpha <= r) {
                    continue;
                }
                if out_alpha < 31 {
                    // Translucent polygons with the same ID do not shine through each other.
                    let mark = (id | 0x40) << 6;
                    if marks[i] & TRANSLUCENT_ID == mark {
                        continue;
                    }
                    marks[i] = marks[i] & !TRANSLUCENT_ID | mark;
                    if !has_fog {
                        marks[i] &= !HAS_FOG;
                    }
                } else {
                    marks[i] = id | if has_fog { HAS_FOG } else { 0 };
                }
                let dst = picture[i];
                let dst_alpha = dst >> 16;
                if out_alpha < 31 && ctx.blending && dst_alpha != 0 {
                    let d = rgb(dst).map(u32::from);
                    out = std::array::from_fn(|k| {
                        (out[k] * out_alpha + d[k] * (31 - out_alpha)) / 31
                    });
                    out_alpha = out_alpha.max(dst_alpha);
                }
                picture[i] = out[0] | out[1] << 5 | out[2] << 10 | out_alpha.min(31) << 16;
                if depth_write {
                    depth[i] = z;
                }
            }
        }
    }
}

/// How much each corner counts at a point
fn weights([a, b, c]: &[&ScreenVertex; 3], per_area: f32, px: f32, py: f32) -> [f32; 3] {
    let w0 = ((b.x - px) * (c.y - py) - (b.y - py) * (c.x - px)) * per_area;
    let w1 = ((c.x - px) * (a.y - py) - (c.y - py) * (a.x - px)) * per_area;
    [w0, w1, 1.0 - w0 - w1]
}

/// Whether the point with these weights is in the triangle
fn is_inside(weights: [f32; 3]) -> bool {
    weights.iter().all(|&weight| weight >= -1e-4)
}

/// The pixels of a line that a triangle can cover, between `min_x` and `max_x`. It may be a
/// pixel more at each end, as the exact look at each pixel follows.
fn covered(
    [a, b, c]: &[&ScreenVertex; 3],
    area: f32,
    py: f32,
    min_x: usize,
    max_x: usize,
) -> (usize, usize) {
    if area.abs() < 16.0 {
        return (min_x, max_x); // Rounding has too much to say about thin ones.
    }
    let (mut from, mut to) = (min_x as f32, max_x as f32);
    // Each weight changes evenly along the line. Find where it gets less than 0.
    for (p, q) in [(b, c), (c, a), (a, b)] {
        if (p.y - q.y).abs() < 0.05 {
            continue;
        }
        let step = (p.y - q.y) / area;
        let start = ((p.x * (q.y - py) - q.x * (p.y - py)) / area) + 1e-3;
        let zero = -start / step;
        if step > 0.0 {
            from = from.max(zero - 2.0);
        } else {
            to = to.min(zero + 2.0);
        }
    }
    (from as usize, (to.max(0.0).ceil() as usize).min(max_x))
}

/// One side of a texture
#[derive(Clone, Copy)]
struct Side {
    /// A power of two
    size: i32,
    repeats: bool,
    flips: bool,
}

impl Side {
    fn wrap(self, place: f32) -> u32 {
        // As floor(), which is a slow call on older processors
        let v = place as i32;
        let v = v.saturating_sub((place < v as f32).into());
        let inside = v & (self.size - 1);
        let v = if !self.repeats {
            v.clamp(0, self.size - 1)
        } else if self.flips && v & self.size != 0 {
            self.size - 1 - inside
        } else {
            inside
        };
        v as u32
    }
}

/// A texture, with the last block that was read if it is compressed
struct Texture<'a> {
    vram: &'a Vram,
    sides: [Side; 2],
    base: u32,
    format: u32,
    /// Color 0 of a palette is clear.
    transparent0: bool,
    palette: u32,
    block: Option<(u32, Block)>,
}

/// The rows and colors of a block of 4 x 4 texels
type Block = ([u8; 4], [Option<u16>; 4]);

impl<'a> Texture<'a> {
    fn new(vram: &'a Vram, teximage: u32, palette: u32) -> Self {
        let side = |size: u32, bit: u32| Side {
            size: 8 << ((teximage >> size) & 7),
            repeats: teximage >> bit & 1 != 0,
            flips: teximage >> (bit + 2) & 1 != 0,
        };
        let format = (teximage >> 26) & 7;
        Self {
            vram,
            sides: [side(20, 16), side(23, 17)],
            base: (teximage & 0xFFFF) * 8,
            format,
            transparent0: teximage & (1 << 29) != 0,
            palette: palette * if format == 2 { 8 } else { 16 },
            block: None,
        }
    }

    fn color(&self, index: u32) -> u16 {
        let at = self.palette + index * 2;
        self.vram.read16(Region::TexPal, at)
    }

    /// A texel's 15-bit color and alpha (0-31), or `None` where it is clear
    fn texel(&mut self, s: f32, t: f32) -> Option<(u16, u32)> {
        let (s, t) = (self.sides[0].wrap(s), self.sides[1].wrap(t));
        let width = self.sides[0].size as u32;
        let i = t * width + s;
        let byte = |at: u32| {
            let at = (self.base + at) & 0x7_FFFF;
            u32::from(self.vram.read_region(Region::Tex, at))
        };
        let indexed =
            |index: u32| (index != 0 || !self.transparent0).then(|| (self.color(index), 31));
        match self.format {
            1 => {
                let b = byte(i);
                let a = b >> 5;
                let a = a * 4 + a / 2;
                (a != 0).then(|| (self.color(b & 0x1F), a))
            }
            2 => indexed((byte(i / 4) >> ((i % 4) * 2)) & 3),
            3 => indexed((byte(i / 2) >> ((i % 2) * 4)) & 0xF),
            4 => indexed(byte(i)),
            5 => {
                let at = self.base + ((t / 4) * (width / 4) + s / 4) * 4;
                let (rows, colors) = match self.block {
                    Some((last, block)) if last == at => block,
                    _ => self.block.insert((at, self.read_block(at))).1,
                };
                let color = rows[t as usize % 4] >> ((s % 4) * 2) & 3;
                colors[usize::from(color)].map(|color| (color, 31))
            }
            6 => {
                let b = byte(i);
                let a = b >> 3;
                (a != 0).then(|| (self.color(b & 7), a))
            }
            _ => {
                let at = (self.base + i * 2) & 0x7_FFFF;
                let c = self.vram.read16(Region::Tex, at);
                (c & 0x8000 != 0).then_some((c & 0x7FFF, 31))
            }
        }
    }

    /// A block of the compressed format: 2 bits per texel in slot 0 or 2, and a palette
    /// entry in slot 1
    fn read_block(&self, at: u32) -> Block {
        let rows = [0, 1, 2, 3].map(|row| {
            let at = (at + row) & 0x7_FFFF;
            self.vram.read_region(Region::Tex, at)
        });
        let second_half = if at >= 0x4_0000 { 0x1_0000 } else { 0 };
        let info_at = 0x2_0000 + (at & 0x1_FFFF) / 2 + second_half;
        let info = u32::from(self.vram.read16(Region::Tex, info_at));
        let color = |i: u32| self.color((info & 0x3FFF) * 2 + i);
        let (first, second) = (color(0), color(1));
        let mix = |for_first: u32, for_second: u32| {
            let (a, b) = (rgb(first.into()), rgb(second.into()));
            let c: [u32; 3] = std::array::from_fn(|k| {
                (u32::from(a[k]) * for_first + u32::from(b[k]) * for_second) / 8
            });
            (c[0] | c[1] << 5 | c[2] << 10) as u16
        };
        let (third, fourth) = match info >> 14 {
            0 => (color(2), None),
            1 => (mix(4, 4), None),
            2 => (color(2), Some(color(3))),
            _ => (mix(5, 3), Some(mix(3, 5))),
        };
        (rows, [Some(first), Some(second), Some(third), fourth])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn io() -> Vec<u8> {
        let mut io = vec![0; 0x1000];
        // Clear: opaque black, depth far
        io[0x352] = 31;
        io[0x354] = 0xFF;
        io[0x355] = 0x7F;
        io
    }

    #[test]
    fn a_triangle_through_the_fifo_is_drawn_at_vblank() {
        let mut gpu = Gpu3d::default();
        let vram = Vram::default();
        // Packed: MTX_MODE, IDENTITY, POLYGON_ATTR, BEGIN_VTXS
        gpu.write(0x400, 0x40_29_15_10);
        gpu.write(0x400, 0); // projection
        gpu.write(0x400, 0x1F_00C0); // alpha 31, front and back
        gpu.write(0x400, 0); // triangles
                             // COLOR red, then three vertices by the ports
        gpu.write(0x480, 0x1F);
        let vtx = |gpu: &mut Gpu3d, x: i16, y: i16| {
            gpu.write(0x48C, u32::from(x as u16) | u32::from(y as u16) << 16);
            gpu.write(0x48C, 0);
        };
        vtx(&mut gpu, -0x800, -0x800);
        vtx(&mut gpu, 0x800, -0x800);
        vtx(&mut gpu, 0, 0x800);
        assert_eq!(gpu.read(0x604), Some(1 | 3 << 16), "1 polygon, 3 vertices");
        gpu.write(0x540, 0); // SWAP_BUFFERS
        assert_ne!(gpu.read(0x600).unwrap() & 1 << 27, 0, "busy until VBlank");
        gpu.render(&io(), &vram);
        gpu.finish();
        let at = |x: usize, y: usize| gpu.picture[y * WIDTH + x];
        assert_eq!(at(128, 96), 0x1F | 31 << 16, "red in the middle");
        assert_eq!(at(2, 2), 31 << 16, "the clear color");
        assert_eq!(at(128, 100), 0x1F | 31 << 16);
    }

    #[test]
    fn relative_vertex_differences_keep_twelve_fractional_bits() {
        let mut gpu = Gpu3d::default();
        gpu.write(0x500, 0); // BEGIN_VTXS: triangles
        gpu.write(0x48C, 0x0200_0100); // VTX_16: x = 256, y = 512
        gpu.write(0x48C, 0xFF00); // z = -256
                                  // VTX_DIFF: maximum positive delta, maximum negative delta, -1
        gpu.write(0x4A0, 0x1FF | 0x200 << 10 | 0x3FF << 20);
        assert_eq!(gpu.last, [767, 0, -257]);
        assert_eq!(gpu.vertices[1].clip, [767.0, 0.0, -257.0, 4096.0]);

        // Packed FIFO also uses these units, including a one-unit increment.
        gpu.write(0x400, 0x28);
        gpu.write(0x400, 1 | 1 << 10 | 1 << 20);
        assert_eq!(gpu.last, [768, 1, -256]);
    }

    #[test]
    fn relative_and_absolute_vertices_render_the_same_triangle() {
        let triangle = |relative: bool| {
            let mut gpu = Gpu3d::default();
            let vram = Vram::default();
            gpu.write(0x4A4, 0x1F_00C0); // POLYGON_ATTR: opaque, both faces
            gpu.write(0x500, 0); // BEGIN_VTXS: triangles
            gpu.write(0x480, 0x1F); // red
            let absolute = |gpu: &mut Gpu3d, x: i16, y: i16| {
                gpu.write(0x48C, u32::from(x as u16) | u32::from(y as u16) << 16);
                gpu.write(0x48C, 0);
            };
            absolute(&mut gpu, -240, -240);
            if relative {
                gpu.write(0x4A0, 480); // (480, 0, 0)
                gpu.write(0x4A0, 0x310 | 480 << 10); // (-240, 480, 0)
            } else {
                absolute(&mut gpu, 240, -240);
                absolute(&mut gpu, 0, 240);
            }
            assert_eq!(gpu.read(0x604), Some(1 | 3 << 16));
            gpu.write(0x540, 0);
            gpu.render(&io(), &vram);
            gpu.finish();
            gpu.picture
        };
        let absolute = triangle(false);
        let relative = triangle(true);
        assert!(absolute.iter().any(|&pixel| pixel & 0x7FFF != 0));
        let different = absolute
            .iter()
            .zip(relative)
            .filter(|(a, b)| **a != *b)
            .count();
        assert_eq!(different, 0, "relative and absolute triangle pixels differ");
    }

    /// A square with the sides -size to size, in units of 1/4096 of the screen, at a depth
    fn square(gpu: &mut Gpu3d, attr: u32, color: u32, size: i16, z: i16) {
        gpu.write(0x4A4, attr | 0xC0);
        gpu.write(0x500, 1); // BEGIN_VTXS: quads
        gpu.write(0x480, color);
        for (x, y) in [(-size, -size), (size, -size), (size, size), (-size, size)] {
            gpu.write(0x48C, u32::from(x as u16) | u32::from(y as u16) << 16);
            gpu.write(0x48C, u32::from(z as u16));
        }
    }

    /// The pixel in the middle, its alpha and the picture, after the squares that `draw` sends
    fn drawn(io: &[u8], draw: impl Fn(&mut Gpu3d)) -> (u32, Vec<u32>) {
        let mut gpu = Gpu3d::default();
        draw(&mut gpu);
        gpu.write(0x540, 0);
        gpu.render(io, &Vram::default());
        gpu.finish();
        (gpu.picture[96 * WIDTH + 128], gpu.picture)
    }

    const SOLID: u32 = 31 << 16;
    const RED: u32 = 0x1F | SOLID;

    #[test]
    fn toon_polygons_take_their_color_from_a_table() {
        let mut io = io();
        io[0x380 + 2 * 20..][..2].copy_from_slice(&0x03E4u16.to_le_bytes());
        let toon = |gpu: &mut Gpu3d| square(gpu, SOLID | 2 << 4, 20, 0x800, 0);
        assert_eq!(drawn(&io, toon).0, 0x03E4 | SOLID);
        io[0x60] = 2; // highlights: the color in gray, and that of the table
        assert_eq!(drawn(&io, toon).0, 24 | 31 << 5 | 20 << 10 | SOLID);
    }

    #[test]
    fn translucent_polygons_of_one_id_do_not_add_up() {
        let mut io = io();
        io[0x60] = 8;
        let half = |id: u32| 15 << 16 | id << 24;
        let (one, picture) = drawn(&io, |gpu| square(gpu, half(1), 31, 0x800, 0));
        assert_eq!(one, 15 | SOLID);
        // Not where the two triangles of the square meet either
        assert!(picture.iter().all(|&pixel| pixel == SOLID || pixel == one));
        let two = |second: u32| {
            drawn(&io, |gpu| {
                square(gpu, half(1), 31, 0x800, 0);
                square(gpu, half(second), 31, 0x800, -0x100);
            })
            .0
        };
        assert_eq!(two(1), one);
        assert_eq!(two(2), 22 | SOLID);
    }

    #[test]
    fn shadows_fall_on_what_is_inside_their_mask() {
        let mut io = io();
        io[0x60] = 8;
        let (middle, picture) = drawn(&io, |gpu| {
            square(gpu, SOLID | 5 << 24, 31, 0xC00, 0); // the ground
                                                        // The mask, which is behind it, and the shadow in front
            square(gpu, 15 << 16 | 3 << 4, 0, 0x400, 0x200);
            square(gpu, 15 << 16 | 3 << 4 | 1 << 24, 0, 0x800, -0x200);
        });
        assert_eq!(middle, 16 | SOLID);
        assert_eq!(picture[96 * WIDTH + 70], RED, "outside the mask");
        // Not on the thing that throws it, which has the same ID
        let own = drawn(&io, |gpu| {
            square(gpu, SOLID | 1 << 24, 31, 0xC00, 0);
            square(gpu, 15 << 16 | 3 << 4, 0, 0x400, 0x200);
            square(gpu, 15 << 16 | 3 << 4 | 1 << 24, 0, 0x800, -0x200);
        });
        assert_eq!(own.0, RED);
    }

    #[test]
    fn wireframes_and_edges_are_lines() {
        let mut io = io();
        let count = |picture: &[u32], color: u32| picture.iter().filter(|&&p| p == color).count();
        let (middle, picture) = drawn(&io, |gpu| square(gpu, 0, 31, 0x800, 0));
        assert_eq!(middle, SOLID);
        // A square of 128 x 96 pixels
        assert_eq!(count(&picture, RED), 2 * 128 + 2 * 94);
        // Edges in the color of the polygon's ID
        io[0x60] = 0x20;
        io[0x332..0x334].copy_from_slice(&0x3E0u16.to_le_bytes());
        let (middle, picture) = drawn(&io, |gpu| square(gpu, SOLID | 9 << 24, 31, 0x800, 0));
        assert_eq!(middle, RED);
        assert_eq!(count(&picture, 0x3E0 | SOLID), 2 * 128 + 2 * 94);
    }

    #[test]
    fn fog_hides_what_is_far_away() {
        let mut io = io();
        io[0x60] = 0x80; // steps of 400h
        io[0x358..0x35C].copy_from_slice(&(0x7C00 | SOLID).to_le_bytes());
        io[0x35C..0x35E].copy_from_slice(&0x3800u16.to_le_bytes());
        for i in 0..32 {
            io[0x360 + i] = (i * 8).min(127) as u8;
        }
        let at =
            |z: i16, fog: u32| drawn(&io, |gpu| square(gpu, SOLID | fog << 15, 31, 0x800, z)).0;
        assert_eq!(at(0, 0), RED);
        assert_eq!(at(-0x800, 1), RED, "nearer than the fog");
        // A depth of 4000h is one step behind the first entry of the table.
        assert_eq!(at(0x1, 1), 29 | 1 << 10 | SOLID);
        assert_eq!(at(0xF80, 1), 0x7C00 | SOLID);
    }

    #[test]
    fn the_rear_can_be_a_picture() {
        let mut vram = Vram::default();
        vram.set_control(2, 0x80);
        vram.set_control(3, 0x80);
        for (at, value) in [(0x684_0000, 0x1Fu8), (0x684_0001, 0x80), (0x686_0001, 0x7F)] {
            vram.write(at, value);
        }
        vram.set_control(2, 0x80 | 2 << 3 | 3); // C: texture slot 2
        vram.set_control(3, 0x80 | 3 << 3 | 3); // D: slot 3
        let mut io = io();
        io[0x61] = 0x40;
        let mut gpu = Gpu3d::default();
        gpu.write(0x540, 0);
        gpu.render(&io, &vram);
        gpu.finish();
        assert_eq!(gpu.picture[..2], [RED, 0]);
    }

    #[test]
    fn no_covered_pixel_is_left_out() {
        let mut seed = 1u32;
        let mut random = |range: f32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 8) as f32 / (1 << 24) as f32 * range
        };
        for n in 0..20_000 {
            // Every other one is thin: its corners are near one line.
            let (x, y) = (random(256.0), random(192.0));
            let mut corner = |k: f32| ScreenVertex {
                x: if n % 2 == 0 {
                    random(256.0)
                } else {
                    (x + k * 60.0 + random(1.5)).min(256.0)
                },
                y: if n % 2 == 0 {
                    random(192.0)
                } else {
                    (y + k * random(0.5)).min(192.0)
                },
                z: 0.0,
                inv_w: 1.0,
                color: [0.0; 3],
                tex: [0.0; 2],
            };
            let (a, b, c) = (corner(0.0), corner(1.0), corner(2.0));
            let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
            if area.abs() < 1e-6 {
                continue;
            }
            let corners = [&a, &b, &c];
            let low = a.y.min(b.y).min(c.y) as usize;
            let high = (a.y.max(b.y).max(c.y).ceil() as usize).min(HEIGHT);
            for y in (low..high).step_by(7) {
                let py = y as f32 + 0.5;
                let (from, to) = covered(&corners, area, py, 0, WIDTH);
                let inside =
                    |x: &usize| is_inside(weights(&corners, 1.0 / area, *x as f32 + 0.5, py));
                let left = (0..from.min(WIDTH)).chain(to..WIDTH).find(inside);
                assert_eq!(left, None, "line {y} of triangle {n}: {from} to {to}");
            }
        }
    }

    #[test]
    fn threads_draw_the_same_picture() {
        let picture = |threads_from: f32| {
            let mut gpu = Gpu3d::default();
            let mut vram = Vram::default();
            vram.set_control(0, 0x80);
            for at in 0..0x2_0000 {
                vram.write(0x680_0000 + at, (at * 7 + at / 251) as u8 | 0x80);
            }
            vram.set_control(0, 0x83); // textures
            let mut seed = 1u32;
            let mut random = || {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                seed >> 8
            };
            for n in 0..300 {
                let alpha = if n % 3 == 0 { 31 } else { random() % 31 + 1 };
                gpu.write(0x4A4, 0xC0 | alpha << 16);
                // Direct colors, 64 x 64, repeated, on two of three
                let texture = if n % 3 == 1 { 0 } else { 0x1F33_0000 };
                gpu.write(0x4A8, texture | (random() % 0x1000));
                gpu.write(0x500, 0);
                for _ in 0..3 {
                    gpu.write(0x480, random() & 0x7FFF);
                    gpu.write(0x488, random() & 0x0FFF_0FFF);
                    let xy = (random() % 0x2000) | (random() % 0x2000) << 16;
                    gpu.write(0x48C, xy.wrapping_sub(0x1000_1000));
                    gpu.write(0x48C, random() % 0x800);
                }
            }
            gpu.write(0x540, 0);
            let mut io = io();
            io[0x60] = 1 | 8; // textures and blending
            gpu.render_from(&io, &vram, threads_from);
            // The program goes on, and may change what is drawn from.
            vram.set_control(0, 0x80);
            (0..0x2_0000).for_each(|at| vram.write(0x680_0000 + at, 0));
            gpu.finish();
            gpu.picture
        };
        let alone = picture(f32::MAX);
        let colors: std::collections::HashSet<_> = alone.iter().collect();
        assert!(colors.len() > 1000, "{} colors", colors.len());
        assert!(alone == picture(0.0));
    }

    /// How long a scene as in games takes: a floor of large quads, and many small ones, with
    /// compressed textures. `cargo test --release -p emu_nds --lib speed -- --ignored --nocapture`
    #[test]
    #[ignore = "measures and checks nothing"]
    fn speed() {
        use std::time::{Duration, Instant};
        let mut vram = Vram::default();
        for (bank, control) in [(0, 0x83), (1, 0x8B), (4, 0x83)] {
            vram.set_control(bank, 0x80);
            let at = 0x680_0000 + [0, 0x2_0000, 0, 0, 0x8_0000][bank];
            for i in 0..0x1_0000 {
                vram.write(at + i, (i * 7 + i / 251) as u8);
            }
            vram.set_control(bank, control);
        }
        let mut io = io();
        io[0x60] = 1 | 8;
        let mut gpu = Gpu3d::default();
        let (mut sent, mut drawn) = (Duration::ZERO, Duration::ZERO);
        const PICTURES: u32 = 1000;
        for _ in 0..PICTURES {
            let start = Instant::now();
            gpu.write(0x4A4, 0xC0 | 31 << 16);
            // Format, 128 x 128, repeated
            gpu.write(0x4A8, 5 << 26 | 4 << 23 | 4 << 20 | 3 << 16);
            gpu.write(0x500, 1);
            for (count, size, z) in [(4, 0x800, 0x400), (38, 0xD8, 0)] {
                for i in 0..count * count {
                    let (x, y) = ((i % count) * size, (i / count) * size);
                    for (dx, dy) in [(0, 0), (size, 0), (size, size), (0, size)] {
                        let (x, y) = (x + dx, y + dy);
                        gpu.write(0x480, x & 0x7FFF);
                        gpu.write(0x488, (x / 4) | (y / 4) << 16);
                        let place = |v: u32| v.wrapping_sub(0x1000) & 0xFFFF;
                        gpu.write(0x48C, place(x) | place(y) << 16);
                        gpu.write(0x48C, z);
                    }
                }
            }
            gpu.write(0x540, 0);
            sent += start.elapsed();
            let start = Instant::now();
            gpu.render(&io, &vram);
            gpu.finish();
            drawn += start.elapsed();
        }
        println!(
            "commands {:?}, drawing {:?}",
            sent / PICTURES,
            drawn / PICTURES
        );
    }

    #[test]
    fn matrix_stack_push_pop_and_translate() {
        let mut gpu = Gpu3d::default();
        gpu.write(0x440, 1); // position
        gpu.write(0x444, 0); // push
        gpu.write(0x470, 2 << 12);
        gpu.write(0x470, 0);
        gpu.write(0x470, 0);
        assert_eq!(
            gpu.read(0x670),
            Some(2 << 12),
            "translation in the clip matrix"
        );
        assert_eq!(gpu.read(0x600).unwrap() >> 8 & 0x1F, 1);
        gpu.write(0x448, 1); // pop 1
        assert_eq!(gpu.read(0x670), Some(0));
        assert_eq!(gpu.read(0x600).unwrap() >> 8 & 0x1F, 0);
        // One pop too many: the error bit, until it is written, and never busy
        gpu.write(0x448, 1);
        assert_eq!(gpu.read(0x600).unwrap() >> 14 & 3, 2);
        gpu.write(0x600, 0x8000);
        assert_eq!(gpu.read(0x600).unwrap() >> 14 & 3, 0);
    }
}
