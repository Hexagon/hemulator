//! Primitives from vertices: clipping, the side that is seen, and triangles

use super::raster::{Shape, SUBPIXELS};
use super::{Registers, Vertex, BACK_COLOR, COLOR, POINT_SIZE};

/// Places on the screen that can be drawn; a vertex outside is clipped.
const GUARD: [f32; 2] = [-4096.0, 8192.0];
/// Smallest W in front of the viewer
const NEAREST: f32 = 1e-6;

const FLAT: u32 = 0x1D00;
const POINTS: u32 = 0x1B00;
const LINES: u32 = 0x1B01;
const CLOCKWISE: u32 = 0x900;
const FRONT: u32 = 0x404;
const BACK: u32 = 0x405;

/// Vertices of a primitive that are needed after a part of it has been drawn: how many
/// from the start, and from the end. The part has a multiple of [`WHOLE`] vertices.
pub(super) fn needed_again(primitive: u32) -> (usize, usize) {
    match primitive {
        3 | 7 | 0xA => (1, 1),
        4 => (0, 1),
        6 | 9 => (0, 2),
        _ => (0, 0),
    }
}

/// So many vertices have no part of a line, triangle or quad left over, and the next
/// triangle of a strip turns the same way as the first.
pub(super) const WHOLE: usize = 12;

struct Assembler {
    /// Mode of the polygons that show their front or back, and whether they are drawn
    modes: [u32; 2],
    is_drawn: [bool; 2],
    front_is_clockwise: bool,
    two_sides: bool,
    is_flat: bool,
    /// Least and greatest depth, or none if depth is only limited
    depth: Option<[f32; 2]>,
    /// Added to the depth of points, lines and polygons
    offsets: [bool; 3],
    factor: f32,
    units: f32,
    line_width: f32,
    point_size: f32,
    has_own_size: bool,
    shapes: Vec<Shape>,
}

/// The triangles of a primitive. `has_begun` if a part of it has been drawn, and
/// `is_end` if these are the last vertices.
pub(super) fn shapes(
    registers: &Registers,
    primitive: u32,
    vertices: &[Vertex],
    has_begun: bool,
    is_end: bool,
) -> Vec<Shape> {
    let r = registers;
    let culled = |side| r.on(0x308) && (r.get(0x39C) == side || r.get(0x39C) == 0x408);
    let mut assembler = Assembler {
        modes: [r.get(0x38C), r.get(0x390)],
        is_drawn: [!culled(FRONT), !culled(BACK)],
        front_is_clockwise: r.get(0x3A0) == CLOCKWISE,
        two_sides: r.on(0x17C4),
        is_flat: r.get(0x37C) == FLAT,
        // The clamping bits are only known from the NV30.
        depth: (r.get(0x1D78) >> 4 & 0xF == 0).then(|| [r.float(0x394), r.float(0x398)]),
        offsets: [r.on(0x330), r.on(0x334), r.on(0x338)],
        factor: r.float(0x384),
        units: r.float(0x388),
        line_width: (r.get(0x380) as f32 / 8.0).max(1.0),
        point_size: (r.get(0x43C) as f32 / 8.0).max(1.0),
        has_own_size: r.on(0x318),
        shapes: Vec::with_capacity(vertices.len()),
    };
    assembler.primitive(primitive, vertices, has_begun, is_end);
    assembler.shapes
}

impl Assembler {
    fn primitive(&mut self, primitive: u32, v: &[Vertex], has_begun: bool, is_end: bool) {
        match primitive {
            1 => v.iter().for_each(|v| self.point(v)),
            2 => v
                .as_chunks::<2>()
                .0
                .iter()
                .for_each(|line| self.line(&line[0], &line[1], &line[1])),
            3 | 4 => {
                // After a break the first vertex of a loop is only there for its end.
                let start = (primitive == 3 && has_begun) as usize;
                for line in v[start..].windows(2) {
                    self.line(&line[0], &line[1], &line[1]);
                }
                if primitive == 3 && is_end && v.len() > 1 {
                    self.line(&v[v.len() - 1], &v[0], &v[0]);
                }
            }
            5 => v
                .as_chunks::<3>()
                .0
                .iter()
                .for_each(|v| self.polygon(&[v[0], v[1], v[2]], 2)),
            6 => {
                for (i, v) in v.windows(3).enumerate() {
                    if i % 2 == 0 {
                        self.polygon(&[v[0], v[1], v[2]], 2);
                    } else {
                        self.polygon(&[v[1], v[0], v[2]], 2);
                    }
                }
            }
            7 | 0xA if v.len() > 2 => {
                let is_polygon = primitive == 0xA;
                if is_polygon && !has_begun && is_end {
                    return self.polygon(v, 0);
                }
                for pair in v[1..].windows(2) {
                    self.polygon(&[v[0], pair[0], pair[1]], if is_polygon { 0 } else { 2 });
                }
            }
            8 => v.as_chunks::<4>().0.iter().for_each(|v| self.polygon(v, 3)),
            9 => {
                for v in v.windows(4).step_by(2) {
                    self.polygon(&[v[0], v[1], v[3], v[2]], 2);
                }
            }
            _ => {}
        }
    }

    /// Distances from the planes that a vertex has to be in front of
    fn distances(&self, v: &Vertex) -> [f32; 7] {
        let [x, y, z, w] = [v[0], v[1], v[2], v[3]];
        // Half a step more, for the rounding errors of depths at the limit
        let (near, far) = match self.depth {
            Some([near, far]) => (z - (near - 0.5) * w, (far + 0.5) * w - z),
            None => (1.0, 1.0),
        };
        [
            w - NEAREST,
            near,
            far,
            x - GUARD[0] * w,
            GUARD[1] * w - x,
            y - GUARD[0] * w,
            GUARD[1] * w - y,
        ]
    }

    /// The part of a polygon that can be drawn, or of a line with `is_open`
    fn clip(&self, vertices: &[Vertex], is_open: bool) -> Vec<Vertex> {
        let mut result = vertices.to_vec();
        let is_inside = |v: &Vertex| self.distances(v).iter().all(|&distance| distance >= 0.0);
        if result.iter().all(is_inside) {
            return result;
        }
        if vertices
            .iter()
            .any(|v| !v[..4].iter().all(|v| v.is_finite()))
        {
            return Vec::new();
        }
        for plane in 0..7 {
            let mut next = Vec::with_capacity(result.len() + 1);
            for (i, to) in result.iter().enumerate() {
                let to_distance = self.distances(to)[plane];
                if i > 0 || !is_open {
                    let from = &result[(i + result.len() - 1) % result.len()];
                    let distance = self.distances(from)[plane];
                    if (distance >= 0.0) != (to_distance >= 0.0) {
                        let t = distance / (distance - to_distance);
                        next.push(std::array::from_fn(|i| from[i] + (to[i] - from[i]) * t));
                    }
                }
                if to_distance >= 0.0 {
                    next.push(*to);
                }
            }
            result = next;
        }
        result
    }

    /// Give vertices the colors of the side that is seen, and of one vertex if the
    /// shading is flat.
    fn paint(&self, vertices: &mut [Vertex], provoking: &Vertex, is_back: bool) {
        let colors = if is_back && self.two_sides {
            BACK_COLOR
        } else {
            COLOR
        };
        for v in vertices {
            let source = if self.is_flat { *provoking } else { *v };
            v[COLOR..BACK_COLOR].copy_from_slice(&source[colors..colors + 8]);
        }
    }

    fn polygon(&mut self, vertices: &[Vertex], provoking: usize) {
        let mut clipped = self.clip(vertices, false);
        if clipped.len() < 3 {
            return;
        }
        // Twice the area, positive if it turns clockwise on the screen
        let place = |v: &Vertex| {
            let w = v[3] as f64;
            [v[0] as f64 / w, v[1] as f64 / w]
        };
        let mut area = 0.0;
        let mut last = place(&clipped[clipped.len() - 1]);
        for v in &clipped {
            let next = place(v);
            area += last[0] * next[1] - next[0] * last[1];
            last = next;
        }
        let is_back = (area > 0.0) != self.front_is_clockwise;
        if !self.is_drawn[is_back as usize] {
            return;
        }
        self.paint(&mut clipped, &vertices[provoking], is_back);
        match self.modes[is_back as usize] {
            POINTS => {
                for v in &clipped {
                    self.square(v);
                }
            }
            LINES => {
                for (i, v) in clipped.iter().enumerate() {
                    self.bar(v, &clipped[(i + 1) % clipped.len()]);
                }
            }
            _ => {
                let offset = self.offset(2);
                for pair in clipped[1..].windows(2) {
                    let triangle = [&clipped[0], &pair[0], &pair[1]];
                    self.shapes.extend(Shape::new(triangle, offset));
                }
            }
        }
    }

    fn offset(&self, kind: usize) -> [f32; 2] {
        if self.offsets[kind] {
            [self.factor, self.units]
        } else {
            [0.0; 2]
        }
    }

    fn line(&mut self, from: &Vertex, to: &Vertex, provoking: &Vertex) {
        let mut line = self.clip(&[*from, *to], true);
        if line.len() == 2 {
            self.paint(&mut line, provoking, false);
            self.bar(&line[0], &line[1]);
        }
    }

    /// Move a vertex on the screen, by pixels
    fn moved(v: &Vertex, x: f32, y: f32) -> Vertex {
        let mut v = *v;
        v[0] += x * v[3];
        v[1] += y * v[3];
        v
    }

    fn quad(&mut self, corners: [Vertex; 4], kind: usize) {
        let [a, b, c, d] = &corners;
        let offset = self.offset(kind);
        self.shapes.extend(Shape::new([a, b, c], offset));
        self.shapes.extend(Shape::new([a, c, d], offset));
    }

    /// A line as a bar whose ends are upright or level: for each step along it, as many
    /// pixels are drawn as it is wide. The pixel at its end is not drawn.
    fn bar(&mut self, from: &Vertex, to: &Vertex) {
        let way = [0, 1].map(|i| to[i] / to[3] - from[i] / from[3]);
        let half = self.line_width.round() / 2.0;
        // Shapes have the pixel at their left or upper end. Going the other way, that
        // is moved by the smallest step.
        let back = |way: f32| {
            if way < 0.0 {
                1.0 / SUBPIXELS as f32
            } else {
                0.0
            }
        };
        let (side, along) = if way[0].abs() >= way[1].abs() {
            ([0.0, half], [back(way[0]), 0.0])
        } else {
            ([half, 0.0], [0.0, back(way[1])])
        };
        let corner = |v: &Vertex, sign: f32| {
            Self::moved(v, along[0] + sign * side[0], along[1] + sign * side[1])
        };
        let corners = [
            corner(from, -1.0),
            corner(to, -1.0),
            corner(to, 1.0),
            corner(from, 1.0),
        ];
        self.quad(corners, 1);
    }

    fn point(&mut self, v: &Vertex) {
        if let [v] = self.clip(&[*v], true)[..] {
            self.square(&v);
        }
    }

    fn square(&mut self, v: &Vertex) {
        let size = if self.has_own_size && v[POINT_SIZE] > 0.0 {
            v[POINT_SIZE]
        } else {
            self.point_size
        };
        let half = size.clamp(1.0, 64.0) / 2.0;
        let corners = [(-half, -half), (half, -half), (half, half), (-half, half)];
        self.quad(corners.map(|(x, y)| Self::moved(v, x, y)), 0);
    }
}
