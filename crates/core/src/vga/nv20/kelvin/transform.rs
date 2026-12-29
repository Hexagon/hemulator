//! The fixed transformation, lighting and texture coordinates

use super::program::Outputs;
use super::{
    limit, Registers, Vertex, BACK_COLOR, BACK_SECOND_COLOR, COLOR, FOG, POINT_SIZE, SECOND_COLOR,
    TEXTURE, VERTEX,
};

type Vector = [f32; 3];

fn dot(a: Vector, b: Vector) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalize(v: Vector) -> Vector {
    let length = dot(v, v).sqrt();
    if length == 0.0 {
        v
    } else {
        v.map(|v| v / length)
    }
}

fn add(a: Vector, b: Vector) -> Vector {
    std::array::from_fn(|i| a[i] + b[i])
}

fn first3(v: [f32; 4]) -> Vector {
    [v[0], v[1], v[2]]
}

/// A power as the hardware approximates it: a quotient with three coefficients, which
/// the driver finds for the exponent
fn power(k: [f32; 3], v: f32) -> f32 {
    let above = v + k[0];
    let below = k[1] * v + k[2];
    if above <= 0.0 {
        0.0
    } else if below <= above {
        1.0
    } else {
        above / below
    }
}

#[derive(Debug, Clone, Copy)]
struct Matrix([[f32; 4]; 4]);

impl Matrix {
    fn row(&self, i: usize, v: [f32; 4]) -> f32 {
        let m = self.0[i];
        m[0] * v[0] + m[1] * v[1] + m[2] * v[2] + m[3] * v[3]
    }

    fn apply(&self, v: [f32; 4]) -> [f32; 4] {
        [0, 1, 2, 3].map(|i| self.row(i, v))
    }
}

/// Colors of the light for one side of the surfaces
#[derive(Debug, Clone, Copy, Default)]
struct Side {
    ambient: Vector,
    diffuse: Vector,
    specular: Vector,
}

#[derive(Debug, Clone, Copy)]
struct Light {
    /// 1 far away, 2 at a place, 3 with a cone
    kind: u32,
    sides: [Side; 2],
    direction: Vector,
    half: Vector,
    position: Vector,
    attenuation: Vector,
    range: f32,
    cone: [f32; 3],
    cone_direction: [f32; 4],
}

/// How the material of a side takes light
#[derive(Debug, Clone, Copy)]
struct Material {
    scene: Vector,
    factor: Vector,
    alpha: f32,
    shininess: [f32; 3],
    /// Which color of the vertex each part has: emission, ambient, diffuse, specular
    bound: [u32; 4],
}

#[derive(Debug, Clone)]
pub(super) struct Fixed {
    composite: Matrix,
    view: Matrix,
    normal: Matrix,
    translate: [f32; 4],
    normalize: bool,
    has_lights: bool,
    lights: Vec<Light>,
    materials: [Material; 2],
    two_sides: bool,
    separate_specular: bool,
    /// Where the viewer is seen from the light: at the origin, or in this direction
    local_viewer: bool,
    viewer: Vector,
    fog_source: u32,
    generate: [[u32; 4]; 4],
    planes: [Matrix; 4],
    texture: [Option<Matrix>; 4],
}

impl Fixed {
    pub(super) fn new(registers: &Registers, constants: &[f32]) -> Self {
        let r = registers;
        let row = |i: usize| -> [f32; 4] { std::array::from_fn(|part| constants[i * 4 + part]) };
        let matrix = |first: usize| Matrix([0, 1, 2, 3].map(|i| row(first + i)));
        let lights = (0..8)
            .map(|i| (i, r.get(0x3BC) >> (i * 2) & 3))
            .filter(|(_, kind)| *kind != 0)
            .map(|(i, kind)| {
                let at = 0x1000 + i * 0x80;
                let side = |at: usize| Side {
                    ambient: r.vector(at),
                    diffuse: r.vector(at + 0xC),
                    specular: r.vector(at + 0x18),
                };
                Light {
                    kind,
                    sides: [side(at), side(0xC00 + i * 0x40)],
                    range: r.float(at + 0x24),
                    half: r.vector(at + 0x28),
                    direction: r.vector(at + 0x34),
                    cone: r.vector(at + 0x40),
                    cone_direction: [0, 4, 8, 12].map(|part| r.float(at + 0x4C + part)),
                    position: first3(row(0x28 + i)),
                    attenuation: r.vector(at + 0x68),
                }
            })
            .collect();
        let material = |side: usize, scene, factor, alpha, shininess| Material {
            scene: r.vector(scene),
            factor: r.vector(factor),
            alpha: r.float(alpha),
            // Three more are for the square of a half vector that is not normalized.
            shininess: r.vector(shininess),
            bound: [0, 2, 4, 6].map(|shift| r.get(0x298) >> (side * 8 + shift) & 3),
        };
        // Drivers set this once. That it is the viewer is a guess from its place in the
        // context, next to the lights.
        let viewer = r.vector(0x17E0);
        Self {
            composite: matrix(0),
            view: matrix(8),
            normal: matrix(0xC),
            translate: row(0x3B),
            normalize: r.on(0x3A4),
            has_lights: r.on(0x314),
            lights,
            materials: [
                material(0, 0xA10, 0x3A8, 0x3B4, 0x9E0),
                material(1, 0x17A0, 0x17B0, 0x17AC, 0x1E28),
            ],
            two_sides: r.on(0x17C4),
            separate_specular: r.on(0x3B8),
            local_viewer: r.get(0x294) >> 16 & 1 != 0,
            viewer: if viewer == [0.0; 3] {
                [0.0, 0.0, 1.0]
            } else {
                viewer
            },
            fog_source: r.get(0x2A0),
            generate: [0, 1, 2, 3]
                .map(|unit| [0, 1, 2, 3].map(|part| r.get(0x3C0 + unit * 16 + part * 4))),
            planes: [0, 1, 2, 3].map(|unit| matrix(0x40 + unit * 8)),
            texture: [0, 1, 2, 3]
                .map(|unit| r.on(0x420 + unit * 4).then(|| matrix(0x44 + unit * 8))),
        }
    }

    /// Colors of a side: the first one, and that of the highlights
    fn light(
        &self,
        side: usize,
        eye: Vector,
        normal: Vector,
        colors: [[f32; 4]; 2],
    ) -> ([f32; 4], [f32; 4]) {
        let material = &self.materials[side];
        let bound = |part: usize| match material.bound[part] {
            0 => [1.0; 3],
            1 => first3(colors[0]),
            _ => first3(colors[1]),
        };
        let mut color = material.scene;
        for part in [0, 1] {
            if material.bound[part] != 0 {
                let vertex = bound(part);
                color = std::array::from_fn(|i| color[i] + material.factor[i] * vertex[i]);
                // There is one factor for both.
                break;
            }
        }
        let mut highlight = [0.0; 3];
        let to_viewer = if self.local_viewer {
            normalize(eye.map(|v| -v))
        } else {
            self.viewer
        };
        for light in &self.lights {
            let (direction, half, strength) = if light.kind == 1 {
                let half = if self.local_viewer {
                    normalize(add(light.direction, to_viewer))
                } else {
                    light.half
                };
                (light.direction, half, 1.0)
            } else {
                let way: Vector = std::array::from_fn(|i| light.position[i] - eye[i]);
                let distance = dot(way, way).sqrt();
                // Mesa does not set a range.
                if light.range > 0.0 && distance > light.range {
                    continue;
                }
                let direction = normalize(way);
                let k = light.attenuation;
                let mut strength = 1.0 / (k[0] + k[1] * distance + k[2] * distance * distance);
                if light.kind == 3 {
                    let to = light.cone_direction;
                    strength *= power(light.cone, dot(first3(to), direction) + to[3]);
                }
                (direction, normalize(add(direction, to_viewer)), strength)
            };
            let colors = &light.sides[side];
            let diffuse = dot(normal, direction).max(0.0);
            let specular = if diffuse > 0.0 {
                power(material.shininess, dot(normal, half).max(0.0))
            } else {
                0.0
            };
            let (a, d, s) = (bound(1), bound(2), bound(3));
            for i in 0..3 {
                color[i] +=
                    strength * (colors.ambient[i] * a[i] + diffuse * colors.diffuse[i] * d[i]);
                highlight[i] += strength * specular * colors.specular[i] * s[i];
            }
        }
        if !self.separate_specular {
            color = add(color, highlight);
            highlight = [0.0; 3];
        }
        let alpha = match material.bound[2] {
            0 => material.alpha,
            1 => colors[0][3],
            _ => colors[1][3],
        };
        let [r, g, b] = color;
        let [sr, sg, sb] = highlight;
        ([r, g, b, alpha], [sr, sg, sb, 0.0])
    }

    fn texture(
        &self,
        unit: usize,
        inputs: &[[f32; 4]; 16],
        eye: [f32; 4],
        normal: Vector,
    ) -> [f32; 4] {
        let mut v = inputs[9 + unit];
        let modes = self.generate[unit];
        if modes != [0; 4] {
            let way = normalize(first3(eye));
            let towards = 2.0 * dot(way, normal);
            let reflected: Vector = std::array::from_fn(|i| way[i] - towards * normal[i]);
            for (part, mode) in modes.into_iter().enumerate() {
                v[part] = match mode {
                    0x2400 => self.planes[unit].row(part, eye),
                    0x2401 => self.planes[unit].row(part, inputs[0]),
                    0x2402 if part < 2 => {
                        let [x, y, z] = reflected;
                        let m = 2.0 * (x * x + y * y + (z + 1.0) * (z + 1.0)).sqrt();
                        reflected[part] / m + 0.5
                    }
                    0x8511 if part < 3 => normal[part],
                    0x8512 if part < 3 => reflected[part],
                    _ => continue,
                }
            }
        }
        match &self.texture[unit] {
            Some(matrix) => matrix.apply(v),
            None => v,
        }
    }

    pub(super) fn transform(&self, inputs: &[[f32; 4]; 16]) -> Vertex {
        let mut vertex = [0.0; VERTEX];
        let place = self.composite.apply(inputs[0]);
        let w = place[3];
        for i in 0..3 {
            vertex[i] = place[i] + self.translate[i] * w;
        }
        vertex[3] = w;

        let eye = self.view.apply(inputs[0]);
        let source = [inputs[2][0], inputs[2][1], inputs[2][2], 0.0];
        let mut normal = [0, 1, 2].map(|i| self.normal.row(i, source));
        if self.normalize {
            normal = normalize(normal);
        }
        let mut colors = [inputs[3], inputs[4], inputs[3], inputs[4]];
        if self.has_lights {
            let given = [inputs[3], inputs[4]];
            (colors[0], colors[1]) = self.light(0, first3(eye), normal, given);
            if self.two_sides {
                let normal = normal.map(|v| -v);
                (colors[2], colors[3]) = self.light(1, first3(eye), normal, given);
            }
        }
        put_colors(&mut vertex, colors);
        for unit in 0..4 {
            let v = self.texture(unit, inputs, eye, normal);
            vertex[TEXTURE + unit * 4..][..4].copy_from_slice(&v);
        }
        vertex[FOG] = match self.fog_source {
            1 => dot(first3(eye), first3(eye)).sqrt(),
            2 => eye[2],
            3 => eye[2].abs(),
            _ => inputs[5][0],
        };
        vertex
    }
}

fn put_colors(vertex: &mut Vertex, colors: [[f32; 4]; 4]) {
    let places = [COLOR, SECOND_COLOR, BACK_COLOR, BACK_SECOND_COLOR];
    for (at, color) in places.into_iter().zip(colors) {
        for (place, v) in vertex[at..at + 4].iter_mut().zip(color) {
            // This order makes zero of what is not a number.
            *place = limit(v, 0.0, 1.0);
        }
    }
}

/// A vertex from the outputs of a program. It gives places on the screen, with the W
/// that they were divided by.
pub(super) fn from_program(outputs: &Outputs) -> Vertex {
    let mut vertex = [0.0; VERTEX];
    let [x, y, z, w] = outputs[0];
    vertex[..4].copy_from_slice(&[x * w, y * w, z * w, w]);
    // Colors for the back come after the size, where the sources have a gap: NV30 has
    // them elsewhere.
    put_colors(
        &mut vertex,
        [outputs[3], outputs[4], outputs[7], outputs[8]],
    );
    for unit in 0..4 {
        vertex[TEXTURE + unit * 4..][..4].copy_from_slice(&outputs[9 + unit]);
    }
    vertex[FOG] = outputs[5][0];
    vertex[POINT_SIZE] = outputs[6][0];
    vertex
}
