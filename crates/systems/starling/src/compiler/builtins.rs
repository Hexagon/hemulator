//! The functions of the console. Those of the library are the same in C.

/// What a function takes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Int,
    Fixed,
    Bool,
    Str,
    /// A name in quotes, which becomes a number
    Button,
    Sound,
    Wave,
    Map,
    Image,
    Layer,
    /// The name of a note, or a number of hertz
    Pitch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gives {
    Nothing,
    Int,
    Fixed,
    Bool,
    Str,
}

pub struct Param {
    pub name: &'static str,
    pub kind: Kind,
    /// What it is if the call does not have it
    pub default: Option<i32>,
}

pub struct Builtin {
    pub name: &'static str,
    pub params: &'static [Param],
    pub gives: Gives,
}

/// Not given
pub const NONE: i32 = i32::MIN;

pub const BUTTONS: [(&str, i32); 12] = [
    ("b", 15),
    ("y", 14),
    ("select", 13),
    ("start", 12),
    ("up", 11),
    ("down", 10),
    ("left", 9),
    ("right", 8),
    ("a", 7),
    ("x", 6),
    ("l", 5),
    ("r", 4),
];

pub const SOUNDS: [&str; 11] = [
    "jump", "coin", "shoot", "laser", "boom", "hit", "blip", "select", "powerup", "die", "bounce",
];

/// The waves that are always there. Those of `@wave` follow.
pub const WAVES: [&str; 6] = ["square", "pulse", "triangle", "saw", "sine", "noise"];

const fn need(name: &'static str, kind: Kind) -> Param {
    Param {
        name,
        kind,
        default: None,
    }
}

const fn or(name: &'static str, kind: Kind, default: i32) -> Param {
    Param {
        name,
        kind,
        default: Some(default),
    }
}

macro_rules! builtins {
    ($($name:ident($($param:expr),*) -> $gives:ident;)*) => {
        pub const BUILTINS: &[Builtin] = &[$(Builtin {
            name: stringify!($name),
            params: &[$($param),*],
            gives: Gives::$gives,
        }),*];
    };
}

use Kind::*;

/// Half of the volume, in 16.16 bits
const HALF: i32 = 0x8000;

builtins! {
    cls(or("color", Int, 0)) -> Nothing;
    pset(need("x", Int), need("y", Int), or("color", Int, 7)) -> Nothing;
    pget(need("x", Int), need("y", Int)) -> Int;
    line(need("x1", Int), need("y1", Int), need("x2", Int), need("y2", Int),
        or("color", Int, 7)) -> Nothing;
    rect(need("x", Int), need("y", Int), need("width", Int), need("height", Int),
        or("color", Int, 7)) -> Nothing;
    rectfill(need("x", Int), need("y", Int), need("width", Int), need("height", Int),
        or("color", Int, 7)) -> Nothing;
    circ(need("x", Int), need("y", Int), need("radius", Int), or("color", Int, 7)) -> Nothing;
    circfill(need("x", Int), need("y", Int), need("radius", Int), or("color", Int, 7)) -> Nothing;
    print(need("text", Str), need("x", Int), need("y", Int), or("color", Int, 7),
        or("size", Int, 1), or("back", Int, NONE)) -> Nothing;
    image(need("image", Image), or("x", Int, 0), or("y", Int, 0)) -> Nothing;
    layer(need("layer", Layer), need("x", Int), need("y", Int), or("row", Int, 0)) -> Nothing;
    textwidth(need("text", Str), or("size", Int, 1)) -> Int;
    spr(need("picture", Int), need("x", Int), need("y", Int), or("flipx", Bool, 0),
        or("flipy", Bool, 0), or("row", Int, 0), or("width", Int, 1),
        or("height", Int, 1)) -> Nothing;
    map(or("x", Int, 0), or("y", Int, 0)) -> Nothing;
    mget(need("x", Int), need("y", Int)) -> Int;
    mset(need("x", Int), need("y", Int), need("picture", Int)) -> Nothing;
    loadmap(need("map", Map)) -> Nothing;
    camera(or("x", Int, 0), or("y", Int, 0)) -> Nothing;
    behind(or("yes", Bool, 1)) -> Nothing;
    strip(need("line", Int), need("x", Int), or("y", Int, 0)) -> Nothing;
    pal(need("color", Int), need("rgb", Int)) -> Nothing;
    btn(need("button", Button), or("player", Int, 1)) -> Bool;
    btnp(need("button", Button), or("player", Int, 1)) -> Bool;
    hit(need("x1", Int), need("y1", Int), need("width1", Int), need("height1", Int),
        need("x2", Int), need("y2", Int), need("width2", Int), need("height2", Int)) -> Bool;
    sfx(need("sound", Sound), or("voice", Int, 5)) -> Nothing;
    tone(need("voice", Int), need("note", Pitch), or("frames", Int, 10), or("wave", Wave, 0),
        or("volume", Fixed, HALF)) -> Nothing;
    music(need("voice", Int), need("notes", Str), or("speed", Int, 8), or("wave", Wave, 0),
        or("volume", Fixed, HALF), or("again", Bool, 1)) -> Nothing;
    stop(or("voice", Int, NONE)) -> Nothing;
    playing(need("voice", Int)) -> Bool;
    rnd(or("limit", Fixed, 0x1_0000)) -> Fixed;
    sin(need("angle", Fixed)) -> Fixed;
    cos(need("angle", Fixed)) -> Fixed;
    atan2(need("y", Fixed), need("x", Fixed)) -> Fixed;
    sqrt(need("number", Fixed)) -> Fixed;
    sub(need("text", Str), need("first", Int), or("last", Int, 0x7FFF)) -> Str;
    save(need("slot", Int), need("number", Int)) -> Nothing;
    load(need("slot", Int)) -> Int;
    frame() -> Int;
    time() -> Fixed;
    fail(need("text", Str)) -> Nothing;
    play(need("game", Int)) -> Nothing;
    chip(need("mask", Int)) -> Bool;
    mouse_enable(or("yes", Bool, 1)) -> Nothing;
    mouse(need("axis", Int)) -> Int;
    gsu_read(need("reg", Int)) -> Int;
    gsu_write(need("reg", Int), need("value", Int)) -> Nothing;
    gsu_ram_read(need("offset", Int)) -> Int;
    gsu_ram_write(need("offset", Int), need("value", Int)) -> Nothing;
    gsu_tile(need("offset", Int), need("x", Int), need("y", Int), or("row", Int, 0)) -> Nothing;
    apu_read(need("port", Int)) -> Int;
    apu_write(need("port", Int), need("value", Int)) -> Nothing;
    apu_init() -> Bool;
    apu_dsp(need("reg", Int), need("value", Int)) -> Bool;
    apu_ram(need("address", Int), need("value", Int)) -> Bool;
    sample(need("voice", Int), need("source", Int), need("pitch", Int), or("volume", Int, 80)) -> Nothing;
    sample_stop(need("voice", Int)) -> Nothing;
    triangle(need("x1", Int), need("y1", Int), need("x2", Int), need("y2", Int),
        need("x3", Int), need("y3", Int), or("color", Int, 7)) -> Nothing;
    rotate(need("x", Fixed), need("y", Fixed), need("angle", Fixed),
        or("component", Int, 0)) -> Fixed;
    rotate_x(need("x", Fixed), need("y", Fixed), need("angle", Fixed)) -> Fixed;
    rotate_y(need("x", Fixed), need("y", Fixed), need("angle", Fixed)) -> Fixed;
    gsu_clear(or("width", Int, 256), or("height", Int, 192)) -> Bool;
    gsu_triangle(need("x1", Int), need("y1", Int), need("x2", Int), need("y2", Int),
        need("x3", Int), need("y3", Int), or("color", Int, 7)) -> Bool;
    gsu_present(need("x", Int), need("y", Int), need("width", Int), need("height", Int),
        or("row", Int, 0)) -> Bool;
    irq_count(need("level", Int)) -> Int;
    irq_native(need("level", Int), need("address", Int)) -> Bool;
}

pub fn find(name: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|builtin| builtin.name == name)
}

/// Functions that the compiler knows itself, since they take more than one type
pub const SPECIAL: [&str; 10] = [
    "abs", "min", "max", "mid", "flr", "ceil", "sgn", "str", "add", "remove",
];

/// Frequency of a note such as `C4`, `F#3` or `Bb5`, in hertz
pub fn note(name: &str) -> Option<f64> {
    let mut chars = name.chars();
    let mut step = match chars.next()? {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let mut rest = chars.as_str();
    if let Some(after) = rest.strip_prefix('#') {
        (step, rest) = (step + 1, after);
    } else if let Some(after) = rest.strip_prefix('b') {
        (step, rest) = (step - 1, after);
    }
    let octave: i32 = rest.parse().ok().filter(|n| (1..=8).contains(n))?;
    let from_a4 = step - 9 + (octave - 4) * 12;
    Some(440.0 * 2f64.powf(from_a4 as f64 / 12.0))
}
