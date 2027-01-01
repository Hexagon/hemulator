//! The 3D engine: the geometry engine that takes commands through GXFIFO
//! ($04000400) and the command ports ($04000440-$040005CB), and the
//! rendering engine that draws the polygons of a frame into engine A's BG0.
//!
//! Geometry is as the hardware does it, in 20.12 fixed point: the matrix
//! stacks, vertices, lighting and texture coordinates. Polygons are clipped
//! to the view volume, and drawn at VBlank after SWAP_BUFFERS with a depth
//! buffer (Z or W), Gouraud shading, all texture formats, alpha test and
//! blending. Not done: edge marking, fog, toon and highlight tables (toon
//! polygons are shaded as modulated), shadow polygons, anti-aliasing,
//! wireframe and the clear image.
//!
//! Source: GBATEK, "DS 3D Video".

use crate::gpu::{Region, Vram, HEIGHT, WIDTH};
use std::collections::VecDeque;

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
#[derive(Debug, Clone, Copy, Default)]
struct Vertex {
    clip: [f32; 4],
    color: [f32; 3],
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
#[derive(Debug, Clone, Copy)]
struct ScreenVertex {
    x: f32,
    y: f32,
    /// Z/W, for the Z-buffer
    z: f32,
    /// 1/W, for perspective-correct values and the W-buffer
    inv_w: f32,
    color: [f32; 3],
    tex: [f32; 2],
}

#[derive(Debug, Clone)]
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
        (alpha != 0 && alpha != 31) || matches!((self.teximage >> 26) & 7, 1 | 6)
    }
}

#[derive(Debug)]
pub struct Gpu3d {
    /// Commands of a packed GXFIFO word still to run, and their parameters
    queue: VecDeque<u8>,
    params: Vec<u32>,
    /// The command whose port is being written, and its parameters so far
    port: Option<(u8, Vec<u32>)>,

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
    /// whether that frame uses the W-buffer
    swapped: Option<(Vec<Polygon>, bool)>,

    box_test: bool,
    position_result: [i64; 4],
    vector_result: [i64; 3],

    /// The drawn picture: 15-bit color, alpha (0-31) from bit 16; alpha 0
    /// where nothing was drawn
    pub picture: Vec<u32>,
}

impl Default for Gpu3d {
    fn default() -> Self {
        Self {
            queue: VecDeque::new(),
            params: Vec::new(),
            port: None,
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
                let (cmd, mut params) = match self.port.take() {
                    Some((cmd, params)) if cmd == command => (cmd, params),
                    _ => (command, Vec::new()),
                };
                params.push(val);
                if params.len() >= count {
                    self.execute(cmd, &params);
                } else {
                    self.port = Some((cmd, params));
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
            let params = std::mem::take(&mut self.params);
            self.execute(command, &params);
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
                self.swapped = Some((polygons, p[0] & 2 != 0));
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
                let vs = std::mem::take(&mut self.vertices);
                self.polygon(&vs);
            }
            1 if n == 4 => {
                let vs = std::mem::take(&mut self.vertices);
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
        let clipped = clip_polygon(vs, self.attr & 0x1000 != 0);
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
    /// ARM9's I/O from $04000000.
    pub fn render(&mut self, io: &[u8], vram: &Vram) {
        self.render_from(io, vram, THREADS_FROM);
    }

    /// [`Self::render`] with threads if there are `threads_from` pixels or more to draw
    fn render_from(&mut self, io: &[u8], vram: &Vram, threads_from: f32) {
        let Some((polygons, w_buffer)) = self.swapped.take() else {
            return;
        };
        let reg16 = |at: usize| u16::from_le_bytes([io[at], io[at + 1]]);
        let reg32 = |at: usize| u32::from_le_bytes(io[at..at + 4].try_into().unwrap());
        let disp3dcnt = reg16(0x60);
        let clear = reg32(0x350);
        let clear_depth = f32::from(reg16(0x354) & 0x7FFF);
        let clear_alpha = (clear >> 16) & 0x1F;
        let clear_pixel = if clear_alpha == 0 {
            0
        } else {
            clear & 0x7FFF | clear_alpha << 16
        };
        self.picture.fill(clear_pixel);
        // The clear depth as either buffer sees it: Z/W from -1 to 1, or W
        let far = if w_buffer {
            f32::MAX
        } else {
            (clear_depth / 0x7FFF as f32) * 2.0 - 1.0
        };
        let mut depth = vec![far; WIDTH * HEIGHT];
        let ctx = Context {
            vram,
            textures: disp3dcnt & 1 != 0,
            alpha_test: (disp3dcnt & 4 != 0).then(|| u32::from(io[0x340] & 0x1F)),
            blending: disp3dcnt & 8 != 0,
            w_buffer,
        };
        let (mut order, translucent): (Vec<&Polygon>, Vec<&Polygon>) =
            polygons.iter().partition(|p| !p.translucent());
        order.extend(translucent);
        // Threads draw a part of the lines each, if there is enough to draw.
        let rows = if order.iter().map(|p| p.area()).sum::<f32>() < threads_from {
            HEIGHT
        } else {
            HEIGHT.div_ceil(THREADS)
        };
        let draw = |part: usize, picture: &mut [u32], depth: &mut [f32]| {
            for polygon in &order {
                draw_polygon(&ctx, polygon, part * rows, picture, depth);
            }
        };
        let size = rows * WIDTH;
        let parts = self.picture.chunks_mut(size).zip(depth.chunks_mut(size));
        std::thread::scope(|scope| {
            let mut own = None;
            for (part, (picture, depth)) in parts.enumerate() {
                if part == 0 {
                    own = Some((picture, depth));
                } else {
                    scope.spawn(move || draw(part, picture, depth));
                }
            }
            if let Some((picture, depth)) = own {
                draw(0, picture, depth);
            }
        });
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
}

/// Draw a polygon in a part of the picture that starts with the line `top`.
fn draw_polygon(
    ctx: &Context,
    polygon: &Polygon,
    top: usize,
    picture: &mut [u32],
    depth: &mut [f32],
) {
    let alpha = polygon.alpha();
    let mode = (polygon.attr >> 4) & 3;
    if alpha == 0 || mode == 3 {
        return; // Wireframe and shadow polygons: not yet
    }
    let textured = ctx.textures && (polygon.teximage >> 26) & 7 != 0;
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
        let min_x = a.x.min(b.x).min(c.x).floor().max(0.0) as usize;
        let max_x = (a.x.max(b.x).max(c.x).ceil() as usize).min(WIDTH);
        let min_y = (a.y.min(b.y).min(c.y).floor().max(0.0) as usize).max(top);
        let max_y = (a.y.max(b.y).max(c.y).ceil() as usize).min(bottom);
        for y in min_y..max_y {
            let py = y as f32 + 0.5;
            let (from, to) = covered(&[a, b, c], area, py, min_x, max_x);
            for x in from..to {
                let px = x as f32 + 0.5;
                let Some([w0, w1, w2]) = weights(&[a, b, c], area, px, py) else {
                    continue;
                };
                let i = (y - top) * WIDTH + x;
                let inv_w = w0 * a.inv_w + w1 * b.inv_w + w2 * c.inv_w;
                let z = if ctx.w_buffer {
                    1.0 / inv_w
                } else {
                    w0 * a.z + w1 * b.z + w2 * c.z
                };
                let pass = if equal {
                    (z - depth[i]).abs() <= if ctx.w_buffer { 0.01 * z.abs() } else { 0.0005 }
                } else {
                    z < depth[i]
                };
                if !pass {
                    continue;
                }
                // Perspective-correct color and texture coordinates
                let pc = |va: f32, vb: f32, vc: f32| {
                    (w0 * va * a.inv_w + w1 * vb * b.inv_w + w2 * vc * c.inv_w) / inv_w
                };
                let color: [u32; 3] = std::array::from_fn(|k| {
                    pc(a.color[k], b.color[k], c.color[k]).clamp(0.0, 31.0) as u32
                });
                let (mut out, mut out_alpha) = (color, alpha);
                if textured {
                    let s = pc(a.tex[0], b.tex[0], c.tex[0]);
                    let t = pc(a.tex[1], b.tex[1], c.tex[1]);
                    let Some((texel, texel_alpha)) =
                        texel(ctx.vram, polygon.teximage, polygon.palette, s, t)
                    else {
                        continue;
                    };
                    let tc = rgb(u32::from(texel)).map(u32::from);
                    if mode == 1 {
                        // Decal: the texture over the vertex color by its alpha
                        out = std::array::from_fn(|k| {
                            (tc[k] * texel_alpha + color[k] * (31 - texel_alpha)) / 31
                        });
                    } else {
                        // Modulation (toon and highlight as well, for now)
                        out = std::array::from_fn(|k| ((tc[k] + 1) * (color[k] + 1) - 1) / 32);
                        out_alpha = ((texel_alpha + 1) * (alpha + 1) - 1) / 32;
                    }
                }
                if out_alpha == 0 || ctx.alpha_test.is_some_and(|r| out_alpha <= r) {
                    continue;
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

/// How much each corner counts at a point, or `None` outside the triangle
#[inline(always)]
fn weights([a, b, c]: &[&ScreenVertex; 3], area: f32, px: f32, py: f32) -> Option<[f32; 3]> {
    let w0 = ((b.x - px) * (c.y - py) - (b.y - py) * (c.x - px)) / area;
    let w1 = ((c.x - px) * (a.y - py) - (c.y - py) * (a.x - px)) / area;
    let w2 = 1.0 - w0 - w1;
    (w0 >= -1e-4 && w1 >= -1e-4 && w2 >= -1e-4).then_some([w0, w1, w2])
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

/// A texel's 15-bit color and alpha (0-31), or `None` where it is clear
fn texel(vram: &Vram, teximage: u32, palette: u32, s: f32, t: f32) -> Option<(u16, u32)> {
    let width = 8i32 << ((teximage >> 20) & 7);
    let height = 8i32 << ((teximage >> 23) & 7);
    let wrap = |v: i32, size: i32, repeat: bool, flip: bool| {
        if !repeat {
            v.clamp(0, size - 1)
        } else if flip && v.div_euclid(size) & 1 != 0 {
            size - 1 - v.rem_euclid(size)
        } else {
            v.rem_euclid(size)
        }
    };
    let s = wrap(
        s.floor() as i32,
        width,
        teximage & 0x1_0000 != 0,
        teximage & 0x4_0000 != 0,
    ) as u32;
    let t = wrap(
        t.floor() as i32,
        height,
        teximage & 0x2_0000 != 0,
        teximage & 0x8_0000 != 0,
    ) as u32;
    let base = (teximage & 0xFFFF) * 8;
    let format = (teximage >> 26) & 7;
    let transparent0 = teximage & (1 << 29) != 0;
    let i = t * width as u32 + s;
    let tex = |at: u32| vram.read_region(Region::Tex, at & 0x7_FFFF);
    let pal = |base: u32, index: u32| vram.read16(Region::TexPal, base + index * 2);
    let pal_base = palette * 16;
    let indexed =
        |index: u32, base: u32| (index != 0 || !transparent0).then(|| (pal(base, index), 31));
    match format {
        1 => {
            let b = u32::from(tex(base + i));
            let a = b >> 5;
            let a = a * 4 + a / 2;
            (a != 0).then(|| (pal(pal_base, b & 0x1F), a))
        }
        2 => {
            let b = u32::from(tex(base + i / 4));
            indexed((b >> ((i % 4) * 2)) & 3, palette * 8)
        }
        3 => {
            let b = u32::from(tex(base + i / 2));
            indexed((b >> ((i % 2) * 4)) & 0xF, pal_base)
        }
        4 => indexed(u32::from(tex(base + i)), pal_base),
        5 => compressed_texel(vram, base, width as u32, s, t, pal_base),
        6 => {
            let b = u32::from(tex(base + i));
            let a = b >> 3;
            (a != 0).then(|| (pal(pal_base, b & 7), a))
        }
        _ => {
            let c = vram.read16(Region::Tex, (base + i * 2) & 0x7_FFFF);
            (c & 0x8000 != 0).then_some((c & 0x7FFF, 31))
        }
    }
}

/// A texel of the 4×4 compressed format: 2 bits per texel in slot 0 or 2,
/// and for each block a palette entry in slot 1
fn compressed_texel(
    vram: &Vram,
    base: u32,
    width: u32,
    s: u32,
    t: u32,
    pal_base: u32,
) -> Option<(u16, u32)> {
    let block = (t / 4) * (width / 4) + s / 4;
    let word_at = base + block * 4;
    let row = vram.read_region(Region::Tex, (word_at + t % 4) & 0x7_FFFF);
    let texel = u32::from(row >> ((s % 4) * 2)) & 3;
    let slot_offset = word_at & 0x1_FFFF;
    let info_at = 0x2_0000 + (slot_offset / 2) + if word_at >= 0x4_0000 { 0x1_0000 } else { 0 };
    let info = u32::from(vram.read16(Region::Tex, info_at));
    let pal = pal_base + (info & 0x3FFF) * 4;
    let color = |i: u32| vram.read16(Region::TexPal, pal + i * 2);
    let mix = |a: u16, b: u16, wa: u32, wb: u32| {
        let (a, b) = (rgb(u32::from(a)), rgb(u32::from(b)));
        let c: [u32; 3] =
            std::array::from_fn(|k| (u32::from(a[k]) * wa + u32::from(b[k]) * wb) / (wa + wb));
        (c[0] | c[1] << 5 | c[2] << 10) as u16
    };
    let c = match (info >> 14, texel) {
        (_, 0) => color(0),
        (_, 1) => color(1),
        (0 | 2, 2) => color(2),
        (2, 3) => color(3),
        (0 | 1, 3) => return None,
        (1, 2) => mix(color(0), color(1), 1, 1),
        (_, 2) => mix(color(0), color(1), 5, 3),
        _ => mix(color(0), color(1), 3, 5),
    };
    Some((c, 31))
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
                let inside = |x: &usize| weights(&corners, area, *x as f32 + 0.5, py).is_some();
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
            gpu.picture
        };
        let alone = picture(f32::MAX);
        let colors: std::collections::HashSet<_> = alone.iter().collect();
        assert!(colors.len() > 1000, "{} colors", colors.len());
        assert!(alone == picture(0.0));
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
