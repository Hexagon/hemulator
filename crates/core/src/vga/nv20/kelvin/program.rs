//! Vertex programs: the instructions of the NV20 and what they do
//!
//! An instruction gives work to two units at the same time: one for vectors, with up
//! to three sources, and one for functions of a scalar, which has the third source.
//! What the operations do is in the specifications of the OpenGL extensions
//! NV_vertex_program and NV_vertex_program1_1.

/// Instructions that fit
pub(super) const INSTRUCTIONS: usize = 136;
/// Constants with four numbers
pub(super) const CONSTANTS: usize = 192;
const TEMPORARIES: usize = 12;
/// The register after the temporary ones reads what was written to the position.
const POSITION: usize = 12;

/// What a program leaves for the vertex, by number: position, colors and so on
pub(super) type Outputs = [[f32; 4]; 16];

/// Where a source is read from
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum From {
    Temporary(usize),
    Input,
    Constant,
}

#[derive(Debug, Clone, Copy)]
struct Source {
    from: From,
    swizzle: [usize; 4],
    negate: bool,
}

impl Source {
    fn decode(v: u32) -> Self {
        Self {
            from: match v & 3 {
                2 => From::Input,
                3 => From::Constant,
                _ => From::Temporary((v >> 2 & 0xF) as usize),
            },
            swizzle: [12, 10, 8, 6].map(|shift| (v >> shift & 3) as usize),
            negate: v >> 14 & 1 != 0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Instruction {
    vector: u32,
    scalar: u32,
    sources: [Source; 3],
    input: usize,
    constant: i32,
    /// The address register is added to the number of the constant.
    is_indexed: bool,
    temporary: usize,
    vector_mask: u32,
    scalar_mask: u32,
    output: usize,
    output_mask: u32,
    /// The output is one of the vertex, not a constant.
    is_output: bool,
    output_is_scalar: bool,
    is_last: bool,
}

impl Instruction {
    /// From the four words that a program is uploaded with, the highest first
    pub(super) fn decode(words: &[u32]) -> Self {
        let bits = words.iter().fold(0, |all, &v| all << 32 | v as u128);
        let field = |low: u32, size: u32| (bits >> low) as u32 & ((1 << size) - 1);
        Self {
            is_last: field(0, 1) != 0,
            is_indexed: field(1, 1) != 0,
            output_is_scalar: field(2, 1) != 0,
            output: field(3, 8) as usize,
            is_output: field(11, 1) != 0,
            output_mask: field(12, 4),
            scalar_mask: field(16, 4),
            temporary: field(20, 4) as usize,
            vector_mask: field(24, 4),
            sources: [58, 43, 28].map(|low| Source::decode(field(low, 15))),
            input: field(73, 4) as usize,
            constant: field(77, 8) as i32,
            vector: field(85, 4),
            scalar: field(89, 3),
        }
    }
}

/// Zero times anything is zero, also infinity.
fn mul(a: f32, b: f32) -> f32 {
    if a == 0.0 || b == 0.0 {
        0.0
    } else {
        a * b
    }
}

fn dot(a: [f32; 4], b: [f32; 4], count: usize) -> f32 {
    (0..count).map(|i| mul(a[i], b[i])).sum()
}

fn zip(a: [f32; 4], b: [f32; 4], f: impl Fn(f32, f32) -> f32) -> [f32; 4] {
    std::array::from_fn(|i| f(a[i], b[i]))
}

fn reciprocal_clamped(v: f32) -> f32 {
    // Between 2^-64 and 2^64, with the sign
    let (low, high) = (f32::from_bits(0x1F80_0000), f32::from_bits(0x5F80_0000));
    let r = 1.0 / v;
    r.abs().clamp(low, high).copysign(r)
}

fn log(v: f32) -> [f32; 4] {
    let v = v.abs();
    if v == 0.0 {
        [f32::NEG_INFINITY, 1.0, f32::NEG_INFINITY, 1.0]
    } else if v.is_infinite() {
        [f32::INFINITY, 1.0, f32::INFINITY, 1.0]
    } else {
        let exponent = v.log2().floor();
        [exponent, v / exponent.exp2(), v.log2(), 1.0]
    }
}

/// Factors for ambient, diffuse and specular light
fn light(v: [f32; 4]) -> [f32; 4] {
    const LIMIT: f32 = 128.0 - 1.0 / 256.0;
    let (diffuse, specular) = (v[0].max(0.0), v[1].max(0.0));
    let power = v[3].clamp(-LIMIT, LIMIT);
    let specular = if diffuse > 0.0 {
        mul(power, specular.log2()).exp2()
    } else {
        0.0
    };
    [1.0, diffuse, specular, 1.0]
}

fn write(register: &mut [f32], mask: u32, v: [f32; 4]) {
    for (i, v) in v.into_iter().enumerate() {
        if mask & 8 >> i != 0 {
            register[i] = v;
        }
    }
}

/// Run the program from an instruction for a vertex
pub(super) fn run(
    program: &[Instruction],
    start: usize,
    inputs: &[[f32; 4]; 16],
    constants: &mut [f32],
) -> Outputs {
    let mut outputs = [[0.0, 0.0, 0.0, 1.0]; 16];
    let mut temporaries = [[0.0; 4]; TEMPORARIES];
    let mut address = 0;
    for instruction in program.iter().skip(start) {
        let i = instruction;
        let constant = i.constant + if i.is_indexed { address } else { 0 };
        let constant = usize::try_from(constant).unwrap_or(CONSTANTS) * 4;
        let source = |n: usize| {
            let source = &i.sources[n];
            let v: [f32; 4] = match source.from {
                From::Input => inputs[i.input],
                From::Constant => constants
                    .get(constant..constant + 4)
                    .map_or([0.0; 4], |v| [v[0], v[1], v[2], v[3]]),
                From::Temporary(POSITION) => outputs[0],
                From::Temporary(r) => temporaries.get(r).copied().unwrap_or_default(),
            };
            source
                .swizzle
                .map(|from| if source.negate { -v[from] } else { v[from] })
        };
        let vector = match i.vector {
            0 => [0.0; 4],
            1 => source(0),
            2 => zip(source(0), source(1), mul),
            3 => zip(source(0), source(2), |a, b| a + b),
            4 => zip(zip(source(0), source(1), mul), source(2), |a, b| a + b),
            5 => [dot(source(0), source(1), 3); 4],
            6 => {
                let (a, b) = (source(0), source(1));
                [dot(a, b, 3) + b[3]; 4]
            }
            7 => [dot(source(0), source(1), 4); 4],
            8 => {
                let (a, b) = (source(0), source(1));
                [1.0, mul(a[1], b[1]), a[2], b[3]]
            }
            9 => zip(source(0), source(1), f32::min),
            0xA => zip(source(0), source(1), f32::max),
            0xB => zip(source(0), source(1), |a, b| (a < b) as u32 as f32),
            0xC => zip(source(0), source(1), |a, b| (a >= b) as u32 as f32),
            0xD => {
                // Any number outside this range is no constant.
                address = source(0)[0].floor().clamp(-1024.0, 1024.0) as i32;
                [0.0; 4]
            }
            _ => [0.0; 4],
        };
        let c = source(2);
        let scalar = match i.scalar {
            1 => c,
            2 => [1.0 / c[0]; 4],
            3 => [reciprocal_clamped(c[0]); 4],
            4 => [1.0 / c[0].abs().sqrt(); 4],
            5 => {
                let whole = c[0].floor();
                [whole.exp2(), c[0] - whole, c[0].exp2(), 1.0]
            }
            6 => log(c[0]),
            7 => light(c),
            _ => [0.0; 4],
        };
        if i.vector != 0 && i.vector != 0xD {
            if let Some(register) = temporaries.get_mut(i.temporary) {
                write(register, i.vector_mask, vector);
            }
        }
        if i.scalar != 0 {
            // With both units at work the scalar one writes R1. That is known from
            // programs for the Xbox, not from the sources here.
            let register = if i.vector != 0 { 1 } else { i.temporary };
            if let Some(register) = temporaries.get_mut(register) {
                write(register, i.scalar_mask, scalar);
            }
        }
        let result = if i.output_is_scalar { scalar } else { vector };
        if i.is_output {
            if let Some(output) = outputs.get_mut(i.output) {
                write(output, i.output_mask, result);
            }
        } else if let Some(constant) = constants.get_mut(i.output * 4..i.output * 4 + 4) {
            write(constant, i.output_mask, result);
        }
        if i.is_last {
            break;
        }
    }
    outputs
}
