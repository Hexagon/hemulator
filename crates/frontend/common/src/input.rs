//! Generic input mapping: physical inputs (keyboard keys, gamepad buttons and
//! axes) → a virtual controller (`PadState`) → system-specific controller
//! state.
//!
//! The model is shared by every emulated system:
//!
//! - [`VirtualButton`] is a superset of the buttons found on the supported
//!   consoles (d-pad, face buttons, shoulders, N64 Z/C buttons, an analog
//!   stick, ColecoVision keypad).
//! - [`PlayerBindings`] binds each virtual button to keyboard keys and
//!   gamepad inputs ([`PadInput`], named after SDL's GameController layout so
//!   any controller in SDL's database — Xbox, PlayStation, Switch, … — works
//!   the same).
//! - Bindings are layered: built-in defaults → user "all systems" overrides →
//!   built-in per-system defaults → user per-system overrides. Only
//!   differences from the defaults have to be stored in `config.json`.
//! - [`PadState`] holds an analog value (0.0..=1.0) per virtual button, so a
//!   system can read either digital buttons or proportional stick values
//!   (e.g. the N64 analog stick) from the same bindings.
//!
//! This module is backend independent; `controls` reads the actual
//! device state through `InputDevices`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Virtual controller button that physical inputs are mapped to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum VirtualButton {
    // D-pad
    Up,
    Down,
    Left,
    Right,

    // Face buttons (SNES naming: A right, B bottom, X top, Y left)
    A,
    B,
    X,
    Y,

    Select,
    Start,

    // Shoulder buttons / triggers
    L,
    R,
    /// N64 Z trigger
    Z,

    // N64 C buttons
    CUp,
    CDown,
    CLeft,
    CRight,

    // Analog stick (keys give full deflection, gamepad axes are proportional)
    StickUp,
    StickDown,
    StickLeft,
    StickRight,

    // Numeric keypads; A-F only on the hexadecimal one of CHIP-8
    Num0,
    Num1,
    Num2,
    Num3,
    Num4,
    Num5,
    Num6,
    Num7,
    Num8,
    Num9,
    NumStar,
    NumPound,
    NumA,
    NumB,
    NumC,
    NumD,
    NumE,
    NumF,

    // PlayStation: second shoulder pair, stick clicks, right stick and
    // the DualShock Analog button
    L2,
    R2,
    L3,
    R3,
    RStickUp,
    RStickDown,
    RStickLeft,
    RStickRight,
    Analog,
}

impl VirtualButton {
    /// Every virtual button, in display order.
    pub const ALL: [VirtualButton; 48] = [
        VirtualButton::Up,
        VirtualButton::Down,
        VirtualButton::Left,
        VirtualButton::Right,
        VirtualButton::A,
        VirtualButton::B,
        VirtualButton::X,
        VirtualButton::Y,
        VirtualButton::Select,
        VirtualButton::Start,
        VirtualButton::L,
        VirtualButton::R,
        VirtualButton::Z,
        VirtualButton::CUp,
        VirtualButton::CDown,
        VirtualButton::CLeft,
        VirtualButton::CRight,
        VirtualButton::StickUp,
        VirtualButton::StickDown,
        VirtualButton::StickLeft,
        VirtualButton::StickRight,
        VirtualButton::Num0,
        VirtualButton::Num1,
        VirtualButton::Num2,
        VirtualButton::Num3,
        VirtualButton::Num4,
        VirtualButton::Num5,
        VirtualButton::Num6,
        VirtualButton::Num7,
        VirtualButton::Num8,
        VirtualButton::Num9,
        VirtualButton::NumStar,
        VirtualButton::NumPound,
        VirtualButton::NumA,
        VirtualButton::NumB,
        VirtualButton::NumC,
        VirtualButton::NumD,
        VirtualButton::NumE,
        VirtualButton::NumF,
        VirtualButton::L2,
        VirtualButton::R2,
        VirtualButton::L3,
        VirtualButton::R3,
        VirtualButton::RStickUp,
        VirtualButton::RStickDown,
        VirtualButton::RStickLeft,
        VirtualButton::RStickRight,
        VirtualButton::Analog,
    ];

    /// Index into [`PadState`] (position in [`VirtualButton::ALL`]).
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&b| b == self).unwrap_or(0)
    }

    /// Human readable name
    pub fn label(self) -> &'static str {
        match self {
            VirtualButton::Up => "D-pad Up",
            VirtualButton::Down => "D-pad Down",
            VirtualButton::Left => "D-pad Left",
            VirtualButton::Right => "D-pad Right",
            VirtualButton::A => "A",
            VirtualButton::B => "B",
            VirtualButton::X => "X",
            VirtualButton::Y => "Y",
            VirtualButton::Select => "Select",
            VirtualButton::Start => "Start",
            VirtualButton::L => "L",
            VirtualButton::R => "R",
            VirtualButton::Z => "Z",
            VirtualButton::CUp => "C Up",
            VirtualButton::CDown => "C Down",
            VirtualButton::CLeft => "C Left",
            VirtualButton::CRight => "C Right",
            VirtualButton::StickUp => "Stick Up",
            VirtualButton::StickDown => "Stick Down",
            VirtualButton::StickLeft => "Stick Left",
            VirtualButton::StickRight => "Stick Right",
            VirtualButton::Num0 => "Keypad 0",
            VirtualButton::Num1 => "Keypad 1",
            VirtualButton::Num2 => "Keypad 2",
            VirtualButton::Num3 => "Keypad 3",
            VirtualButton::Num4 => "Keypad 4",
            VirtualButton::Num5 => "Keypad 5",
            VirtualButton::Num6 => "Keypad 6",
            VirtualButton::Num7 => "Keypad 7",
            VirtualButton::Num8 => "Keypad 8",
            VirtualButton::Num9 => "Keypad 9",
            VirtualButton::NumStar => "Keypad *",
            VirtualButton::NumPound => "Keypad #",
            VirtualButton::NumA => "Keypad A",
            VirtualButton::NumB => "Keypad B",
            VirtualButton::NumC => "Keypad C",
            VirtualButton::NumD => "Keypad D",
            VirtualButton::NumE => "Keypad E",
            VirtualButton::NumF => "Keypad F",
            VirtualButton::L2 => "L2",
            VirtualButton::R2 => "R2",
            VirtualButton::L3 => "L3",
            VirtualButton::R3 => "R3",
            VirtualButton::RStickUp => "Right Stick Up",
            VirtualButton::RStickDown => "Right Stick Down",
            VirtualButton::RStickLeft => "Right Stick Left",
            VirtualButton::RStickRight => "Right Stick Right",
            VirtualButton::Analog => "Analog",
        }
    }
}

/// Virtual buttons a system's controller has, in display order. Used by the
/// input configuration dialog; `system` is the settings id used by
/// `EmulatorSystem::system_name` ("nes", "n64", …).
pub fn buttons_for_system(system: &str) -> Vec<VirtualButton> {
    use VirtualButton::*;
    let dpad = [Up, Down, Left, Right];
    let mut v: Vec<VirtualButton> = dpad.to_vec();
    match system {
        // It has no port for a controller.
        "pc64" => v.clear(),
        "gameboy" => v.extend([A, B, Select, Start]),
        // The keypad is the 12 spots of the Power Pad, see `button_label`
        "nes" => v.extend([
            A, B, Select, Start, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9, Num0,
            NumStar, NumPound,
        ]),
        "gba" => v.extend([A, B, L, R, Select, Start]),
        "snes" => v.extend([A, B, X, Y, L, R, Select, Start]),
        "starling16" => v.extend([A, B, X, Y, L, R, Select, Start]),
        "n64" => v.extend([
            StickUp, StickDown, StickLeft, StickRight, A, B, Z, L, R, Start, CUp, CDown, CLeft,
            CRight,
        ]),
        // PlayStation: B = Cross, A = Circle, Y = Square, X = Triangle,
        // L/R = L1/R1
        "ps1" => v.extend([
            B,
            A,
            Y,
            X,
            L,
            R,
            L2,
            R2,
            Select,
            Start,
            L3,
            R3,
            StickUp,
            StickDown,
            StickLeft,
            StickRight,
            RStickUp,
            RStickDown,
            RStickLeft,
            RStickRight,
            Analog,
        ]),
        // Select = C and L = Mode, see `button_label`
        "megadrive" => v.extend([A, B, Select, X, Y, Z, Start, L]),
        // A, B, Y, X, L and R = buttons I to VI, see `button_label`
        "pcengine" => v.extend([A, B, Y, X, L, R, Select, Start]),
        // Select = C, see `button_label`
        "saturn" => v.extend([
            A, B, Select, X, Y, Z, L, R, Start, StickUp, StickDown, StickLeft, StickRight,
        ]),
        // Start = Pause button on the SG-1000
        "sms" | "gamegear" | "sg1000" => v.extend([A, B, Start]),
        "c64" | "sc3000" | "msx" | "msx2" => v.extend([A, B]),
        // Atari 2600: A = fire, B/X = extra buttons of the Booster Grip and
        // Genesis pad, Select and Start = switches Select and Reset
        "atari2600" => v.extend([
            A, B, X, Select, Start, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9, NumStar,
            Num0, NumPound,
        ]),
        // Atari 7800: A/B = left/right button, Start = Reset, X = Pause
        "atari7800" => v.extend([
            A, B, Select, Start, X, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9, NumStar,
            Num0, NumPound,
        ]),
        // Atari computers: A = trigger, B = Option
        "atari800" => v.extend([A, B, Select, Start]),
        // Atari 5200: A/B = bottom/top fire, Select = Pause, Y = Reset
        "atari5200" => v.extend([
            StickUp, StickDown, StickLeft, StickRight, A, B, Start, Select, Y, Num1, Num2, Num3,
            Num4, Num5, Num6, Num7, Num8, Num9, NumStar, Num0, NumPound,
        ]),
        // PC joystick: A, B, X and Y = buttons 1-4
        "pc" => v.extend([StickUp, StickDown, StickLeft, StickRight, A, B, X, Y]),
        "colecovision" => v.extend([
            A, B, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9, NumStar, Num0, NumPound,
        ]),
        // Laid out like the keypad. The d-pad, A and B press the keys that the
        // program uses for them.
        "chip8" => v.extend([
            A, B, Num1, Num2, Num3, NumC, Num4, Num5, Num6, NumD, Num7, Num8, Num9, NumE, NumA,
            Num0, NumB, NumF,
        ]),
        "gameandwatch" => v.extend([
            StickUp, StickDown, RStickUp, RStickDown, A, B, X, Start, Select, L, R, L3,
        ]),
        _ => v.extend([
            A, B, X, Y, Select, Start, L, R, Z, CUp, CDown, CLeft, CRight, StickUp, StickDown,
            StickLeft, StickRight,
        ]),
    }
    v
}

/// Display name of a button on the controller of `system`, for systems whose
/// buttons are nothing like those of a gamepad.
pub fn button_label(system: &str, button: VirtualButton) -> &'static str {
    use VirtualButton::*;
    match (system, button) {
        ("gameandwatch", X) => "C",
        ("gameandwatch", StickUp) => "Left hand up",
        ("gameandwatch", StickDown) => "Left hand down",
        ("gameandwatch", RStickUp) => "Right hand up",
        ("gameandwatch", RStickDown) => "Right hand down",
        ("gameandwatch", Start) => "Game A",
        ("gameandwatch", Select) => "Game B",
        ("gameandwatch", L) => "Time",
        ("gameandwatch", R) => "Alarm",
        ("megadrive" | "saturn", Select) => "C",
        ("megadrive", L) => "Mode",
        ("pcengine", A) => "I",
        ("pcengine", B) => "II",
        ("pcengine", Y) => "III",
        ("pcengine", X) => "IV",
        ("pcengine", L) => "V",
        ("pcengine", R) => "VI",
        ("pcengine", Start) => "Run",
        ("atari7800", A) => "Left button",
        ("atari7800", B) => "Right button",
        ("atari7800", Start) => "Reset",
        ("atari7800", X) => "Pause",
        ("atari800", A) => "Fire",
        ("atari800", B) => "Option",
        ("c64", A) => "Fire",
        ("c64", B) => "Space",
        ("gameandwatch", L3) => "ACL (reset)",
        ("nes", Num1) => "Mat 1",
        ("nes", Num2) => "Mat 2",
        ("nes", Num3) => "Mat 3",
        ("nes", Num4) => "Mat 4",
        ("nes", Num5) => "Mat 5",
        ("nes", Num6) => "Mat 6",
        ("nes", Num7) => "Mat 7",
        ("nes", Num8) => "Mat 8",
        ("nes", Num9) => "Mat 9",
        ("nes", Num0) => "Mat 10",
        ("nes", NumStar) => "Mat 11",
        ("nes", NumPound) => "Mat 12",
        _ => button.label(),
    }
}

/// A gamepad input, named after SDL's GameController layout
/// (`SDL_GameControllerGetStringForButton`/`…ForAxis`), e.g. `"a"`,
/// `"leftshoulder"`, `"dpup"`, axis `"leftx"`, `"righttrigger"`.
/// Positions are Xbox-style: `a` bottom, `b` right, `x` left, `y` top.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PadInput {
    /// A digital button
    Button(String),
    /// One direction of an axis (`positive` = right/down/pressed trigger)
    Axis { axis: String, positive: bool },
}

impl PadInput {
    pub fn button(name: &str) -> Self {
        PadInput::Button(name.to_string())
    }

    pub fn axis(name: &str, positive: bool) -> Self {
        PadInput::Axis {
            axis: name.to_string(),
            positive,
        }
    }

    /// Short display name
    pub fn label(&self) -> String {
        match self {
            PadInput::Button(b) => pad_button_label(b).to_string(),
            PadInput::Axis { axis, positive } => {
                let dir = match (axis.as_str(), positive) {
                    ("leftx" | "rightx", false) => "left",
                    ("leftx" | "rightx", true) => "right",
                    ("lefty" | "righty", false) => "up",
                    ("lefty" | "righty", true) => "down",
                    (_, true) => "+",
                    (_, false) => "-",
                };
                match axis.as_str() {
                    "leftx" | "lefty" => format!("Left stick {}", dir),
                    "rightx" | "righty" => format!("Right stick {}", dir),
                    "lefttrigger" => "LT".to_string(),
                    "righttrigger" => "RT".to_string(),
                    other => format!("{} {}", other, dir),
                }
            }
        }
    }
}

fn pad_button_label(name: &str) -> &str {
    match name {
        "a" => "A (bottom)",
        "b" => "B (right)",
        "x" => "X (left)",
        "y" => "Y (top)",
        "back" => "Back/View",
        "start" => "Start/Menu",
        "guide" => "Guide",
        "leftshoulder" => "LB",
        "rightshoulder" => "RB",
        "leftstick" => "L3",
        "rightstick" => "R3",
        "dpup" => "D-pad up",
        "dpdown" => "D-pad down",
        "dpleft" => "D-pad left",
        "dpright" => "D-pad right",
        other => other,
    }
}

/// Bindings for one player. Each virtual button can have several keys and
/// several gamepad inputs; an empty list means "unbound".
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerBindings {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keys: BTreeMap<VirtualButton, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pad: BTreeMap<VirtualButton, Vec<PadInput>>,
}

impl PlayerBindings {
    /// Apply `other` on top of `self`: every virtual button present in
    /// `other` replaces the binding in `self` (per device kind).
    pub fn overlay(&mut self, other: &PlayerBindings) {
        for (b, k) in &other.keys {
            self.keys.insert(*b, k.clone());
        }
        for (b, p) in &other.pad {
            self.pad.insert(*b, p.clone());
        }
    }

    pub fn key(mut self, b: VirtualButton, key: &str) -> Self {
        self.keys.insert(b, vec![key.to_string()]);
        self
    }

    pub fn pad(mut self, b: VirtualButton, inputs: Vec<PadInput>) -> Self {
        self.pad.insert(b, inputs);
        self
    }
}

/// Default gamepad bindings for every system: positional SNES layout on an
/// Xbox-style pad (SNES B = bottom, A = right, Y = left, X = top), d-pad and
/// left stick both drive the d-pad, left stick also drives the analog stick.
pub fn default_pad_bindings() -> BTreeMap<VirtualButton, Vec<PadInput>> {
    use VirtualButton::*;
    let mut m = BTreeMap::new();
    m.insert(
        Up,
        vec![PadInput::button("dpup"), PadInput::axis("lefty", false)],
    );
    m.insert(
        Down,
        vec![PadInput::button("dpdown"), PadInput::axis("lefty", true)],
    );
    m.insert(
        Left,
        vec![PadInput::button("dpleft"), PadInput::axis("leftx", false)],
    );
    m.insert(
        Right,
        vec![PadInput::button("dpright"), PadInput::axis("leftx", true)],
    );
    m.insert(A, vec![PadInput::button("b")]);
    m.insert(B, vec![PadInput::button("a")]);
    m.insert(X, vec![PadInput::button("y")]);
    m.insert(Y, vec![PadInput::button("x")]);
    m.insert(Select, vec![PadInput::button("back")]);
    m.insert(Start, vec![PadInput::button("start")]);
    m.insert(
        L,
        vec![
            PadInput::button("leftshoulder"),
            PadInput::axis("lefttrigger", true),
        ],
    );
    m.insert(
        R,
        vec![
            PadInput::button("rightshoulder"),
            PadInput::axis("righttrigger", true),
        ],
    );
    m.insert(Z, vec![PadInput::axis("lefttrigger", true)]);
    m.insert(CUp, vec![PadInput::axis("righty", false)]);
    m.insert(CDown, vec![PadInput::axis("righty", true)]);
    m.insert(CLeft, vec![PadInput::axis("rightx", false)]);
    m.insert(CRight, vec![PadInput::axis("rightx", true)]);
    m.insert(StickUp, vec![PadInput::axis("lefty", false)]);
    m.insert(StickDown, vec![PadInput::axis("lefty", true)]);
    m.insert(StickLeft, vec![PadInput::axis("leftx", false)]);
    m.insert(StickRight, vec![PadInput::axis("leftx", true)]);
    m
}

/// Built-in per-system defaults, applied on top of the generic defaults.
/// Covers controllers whose layout differs from the SNES-style default.
pub fn builtin_system_bindings(system: &str, player: usize) -> PlayerBindings {
    use VirtualButton::*;
    match system {
        // N64 (layout like ares/mupen64plus): A bottom, B left, Z on the left
        // trigger, L/R on the bumpers, C buttons on the right stick, analog
        // stick on the left stick. The d-pad stays on the d-pad only.
        "n64" => {
            let mut b = PlayerBindings::default()
                .pad(Up, vec![PadInput::button("dpup")])
                .pad(Down, vec![PadInput::button("dpdown")])
                .pad(Left, vec![PadInput::button("dpleft")])
                .pad(Right, vec![PadInput::button("dpright")])
                .pad(A, vec![PadInput::button("a")])
                .pad(B, vec![PadInput::button("x")])
                .pad(
                    Z,
                    vec![PadInput::axis("lefttrigger", true), PadInput::button("b")],
                )
                .pad(L, vec![PadInput::button("leftshoulder")])
                .pad(
                    R,
                    vec![
                        PadInput::button("rightshoulder"),
                        PadInput::axis("righttrigger", true),
                    ],
                )
                .pad(
                    CUp,
                    vec![PadInput::axis("righty", false), PadInput::button("y")],
                );
            if player == 0 {
                // Keyboard: arrows = analog stick, T/F/G/H = d-pad,
                // I/J/K/L = C buttons, Z = A, X = B, A = Z trigger
                b = b
                    .key(StickUp, "Up")
                    .key(StickDown, "Down")
                    .key(StickLeft, "Left")
                    .key(StickRight, "Right")
                    .key(Up, "T")
                    .key(Down, "G")
                    .key(Left, "F")
                    .key(Right, "H")
                    .key(Z, "A")
                    .key(CUp, "I")
                    .key(CDown, "K")
                    .key(CLeft, "J")
                    .key(CRight, "L");
            }
            b
        }
        // Option, Select and Start are on F2 to F4 of the keyboard. The keys of
        // other systems for them are needed to type.
        "atari800" => {
            let mut b = PlayerBindings::default();
            for button in [B, Select, Start] {
                b.keys.insert(button, Vec::new());
            }
            if player == 0 {
                b.keys.insert(A, vec!["Z".into(), "LeftAlt".into()]);
            }
            b
        }
        // PlayStation DualShock on an Xbox-style pad: face buttons by
        // position, L1/R1 on the bumpers, L2/R2 on the triggers, sticks on
        // the sticks (the d-pad stays on the d-pad), Analog on Guide.
        "ps1" => {
            let mut b = PlayerBindings::default()
                .pad(Up, vec![PadInput::button("dpup")])
                .pad(Down, vec![PadInput::button("dpdown")])
                .pad(Left, vec![PadInput::button("dpleft")])
                .pad(Right, vec![PadInput::button("dpright")])
                .pad(L, vec![PadInput::button("leftshoulder")])
                .pad(R, vec![PadInput::button("rightshoulder")])
                .pad(L2, vec![PadInput::axis("lefttrigger", true)])
                .pad(R2, vec![PadInput::axis("righttrigger", true)])
                .pad(L3, vec![PadInput::button("leftstick")])
                .pad(R3, vec![PadInput::button("rightstick")])
                .pad(RStickUp, vec![PadInput::axis("righty", false)])
                .pad(RStickDown, vec![PadInput::axis("righty", true)])
                .pad(RStickLeft, vec![PadInput::axis("rightx", false)])
                .pad(RStickRight, vec![PadInput::axis("rightx", true)])
                .pad(Analog, vec![PadInput::button("guide")]);
            if player == 0 {
                // Keyboard: L2/R2 on 1/2 next to L1/R1 (Q/W)
                b = b.key(L2, "1").key(R2, "2");
            }
            b
        }
        // Mega Drive 6-button pad: A, B and C from the left button to the right
        // one, X, Y and Z above them on the left shoulder, the top button and
        // the right shoulder
        "megadrive" => {
            let b = PlayerBindings::default()
                .pad(A, vec![PadInput::button("x")])
                .pad(B, vec![PadInput::button("a")])
                .pad(Select, vec![PadInput::button("b")])
                .pad(X, vec![PadInput::button("leftshoulder")])
                .pad(Y, vec![PadInput::button("y")])
                .pad(Z, vec![PadInput::button("rightshoulder")])
                .pad(L, vec![PadInput::button("back")]);
            if player == 0 {
                b.key(Select, "C")
                    .key(X, "A")
                    .key(Y, "S")
                    .key(Z, "D")
                    .key(L, "Q")
            } else {
                b
            }
        }
        // Saturn Control Pad: A, B and C on the X, A and B buttons, X, Y and Z
        // on the left shoulder, the top button and the right shoulder, L and R
        // on the triggers. The stick makes it a 3D Control Pad.
        "saturn" => {
            let b = PlayerBindings::default()
                .pad(Up, vec![PadInput::button("dpup")])
                .pad(Down, vec![PadInput::button("dpdown")])
                .pad(Left, vec![PadInput::button("dpleft")])
                .pad(Right, vec![PadInput::button("dpright")])
                .pad(A, vec![PadInput::button("x")])
                .pad(B, vec![PadInput::button("a")])
                .pad(Select, vec![PadInput::button("b")])
                .pad(X, vec![PadInput::button("leftshoulder")])
                .pad(Y, vec![PadInput::button("y")])
                .pad(Z, vec![PadInput::button("rightshoulder")])
                .pad(L, vec![PadInput::axis("lefttrigger", true)])
                .pad(R, vec![PadInput::axis("righttrigger", true)]);
            if player == 0 {
                b.key(Select, "C")
                    .key(X, "A")
                    .key(Y, "S")
                    .key(Z, "D")
                    .key(L, "Q")
                    .key(R, "W")
            } else {
                b
            }
        }
        // Game & Watch: models with four corner buttons have an up/down pair
        // under each thumb. The left one is on the d-pad and the left stick,
        // the right one on Y/A and the right stick. ACL is unbound.
        "gameandwatch" => {
            let b = PlayerBindings::default()
                .pad(
                    StickUp,
                    vec![PadInput::button("dpup"), PadInput::axis("lefty", false)],
                )
                .pad(
                    StickDown,
                    vec![PadInput::button("dpdown"), PadInput::axis("lefty", true)],
                )
                .pad(
                    RStickUp,
                    vec![PadInput::button("y"), PadInput::axis("righty", false)],
                )
                .pad(
                    RStickDown,
                    vec![PadInput::button("a"), PadInput::axis("righty", true)],
                )
                .pad(A, vec![PadInput::button("a"), PadInput::button("b")])
                .pad(B, vec![PadInput::button("x")]);
            if player == 0 {
                b.key(StickUp, "W")
                    .key(StickDown, "S")
                    .key(RStickUp, "Up")
                    .key(RStickDown, "Down")
                    .key(X, "C")
                    .key(Start, "1")
                    .key(Select, "2")
                    .key(L, "3")
                    .key(R, "4")
            } else {
                b
            }
        }
        // The keypad on the left of the keyboard, so A and B are moved
        "chip8" if player == 0 => {
            let keys = [
                "X", "1", "2", "3", "Q", "W", "E", "A", "S", "D", "Z", "C", "4", "R", "F", "V",
            ];
            let bindings = HEX_KEYPAD
                .into_iter()
                .zip(keys)
                .fold(PlayerBindings::default(), |bindings, (button, key)| {
                    bindings.key(button, key)
                });
            bindings.key(A, "Space").key(B, "Enter")
        }
        "colecovision" if player == 0 => keypad_on_number_row(PlayerBindings::default()),
        // Atari 2600: fire on the bottom button, keypad on the number row
        "atari2600" => {
            let b = PlayerBindings::default()
                .pad(
                    A,
                    vec![PadInput::button("a"), PadInput::axis("righttrigger", true)],
                )
                .pad(B, vec![PadInput::button("b")])
                .pad(X, vec![PadInput::button("x")]);
            if player == 0 {
                keypad_on_number_row(b)
            } else {
                b
            }
        }
        // Atari 7800: the main fire button on the bottom button
        "atari7800" => {
            let b = PlayerBindings::default()
                .pad(A, vec![PadInput::button("a")])
                .pad(B, vec![PadInput::button("b")])
                .pad(X, vec![PadInput::button("y")]);
            keypad_on_number_row(b)
        }
        // PC: a joystick on the game port, the d-pad moves it all the way. The
        // keyboard belongs to the PC, so no keys unless the user binds some.
        // It has no port for a controller.
        "pc64" => PlayerBindings::default(),
        "pc" => {
            let mut b = PlayerBindings::default()
                .pad(Up, vec![PadInput::button("dpup")])
                .pad(Down, vec![PadInput::button("dpdown")])
                .pad(Left, vec![PadInput::button("dpleft")])
                .pad(Right, vec![PadInput::button("dpright")])
                .pad(
                    A,
                    vec![PadInput::button("a"), PadInput::axis("righttrigger", true)],
                )
                .pad(
                    B,
                    vec![PadInput::button("b"), PadInput::axis("lefttrigger", true)],
                )
                .pad(X, vec![PadInput::button("x")])
                .pad(Y, vec![PadInput::button("y")]);
            for button in [A, B, X, Y, L, R, Select, Start, Up, Down, Left, Right] {
                b.keys.insert(button, vec![]);
            }
            b
        }
        // Atari 5200: the analog stick is on the left stick and the d-pad
        // moves it all the way. The keypad keys games ask for most are on the
        // free buttons. Reset has no pad button, to avoid accidents.
        "atari5200" => {
            let b = PlayerBindings::default()
                .pad(Up, vec![PadInput::button("dpup")])
                .pad(Down, vec![PadInput::button("dpdown")])
                .pad(Left, vec![PadInput::button("dpleft")])
                .pad(Right, vec![PadInput::button("dpright")])
                .pad(
                    A,
                    vec![PadInput::button("a"), PadInput::axis("righttrigger", true)],
                )
                .pad(
                    B,
                    vec![PadInput::button("b"), PadInput::axis("lefttrigger", true)],
                )
                .pad(Y, vec![])
                .pad(Num1, vec![PadInput::button("x")])
                .pad(Num2, vec![PadInput::button("y")])
                .pad(NumStar, vec![PadInput::button("leftshoulder")])
                .pad(NumPound, vec![PadInput::button("rightshoulder")]);
            if player == 0 {
                keypad_on_number_row(b)
            } else {
                b
            }
        }
        "nes" if player == 0 => keypad_on_number_row(PlayerBindings::default()),
        _ => PlayerBindings::default(),
    }
}

/// Keypad 0-9 on the number row, `-` = `*`, `=` = `#`
fn keypad_on_number_row(bindings: PlayerBindings) -> PlayerBindings {
    use VirtualButton::*;
    bindings
        .key(Num0, "0")
        .key(Num1, "1")
        .key(Num2, "2")
        .key(Num3, "3")
        .key(Num4, "4")
        .key(Num5, "5")
        .key(Num6, "6")
        .key(Num7, "7")
        .key(Num8, "8")
        .key(Num9, "9")
        .key(NumStar, "Minus")
        .key(NumPound, "Equals")
}

/// The keys 0-F of a hexadecimal keypad
pub const HEX_KEYPAD: [VirtualButton; 16] = [
    VirtualButton::Num0,
    VirtualButton::Num1,
    VirtualButton::Num2,
    VirtualButton::Num3,
    VirtualButton::Num4,
    VirtualButton::Num5,
    VirtualButton::Num6,
    VirtualButton::Num7,
    VirtualButton::Num8,
    VirtualButton::Num9,
    VirtualButton::NumA,
    VirtualButton::NumB,
    VirtualButton::NumC,
    VirtualButton::NumD,
    VirtualButton::NumE,
    VirtualButton::NumF,
];

/// Analog/digital state of one virtual controller.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PadState {
    /// Value per virtual button (index = [`VirtualButton::index`]),
    /// 0.0 = released, 1.0 = fully pressed / deflected.
    pub values: [f32; VirtualButton::ALL.len()],
}

impl Default for PadState {
    fn default() -> Self {
        Self {
            values: [0.0; VirtualButton::ALL.len()],
        }
    }
}

impl PadState {
    pub fn value(&self, b: VirtualButton) -> f32 {
        self.values[b.index()]
    }

    /// Digital state: pressed when more than half way.
    pub fn pressed(&self, b: VirtualButton) -> bool {
        self.value(b) >= 0.5
    }

    /// Combine an input value (max of all bound inputs)
    pub fn feed(&mut self, b: VirtualButton, v: f32) {
        let slot = &mut self.values[b.index()];
        if v > *slot {
            *slot = v.min(1.0);
        }
    }

    /// Combine with another controller for the same player
    pub fn add(&mut self, other: &PadState) {
        for (value, more) in self.values.iter_mut().zip(other.values) {
            *value = value.max(more);
        }
    }

    /// Analog stick position in -1.0..=1.0 (x right, y up)
    pub fn stick(&self) -> (f32, f32) {
        (
            self.value(VirtualButton::StickRight) - self.value(VirtualButton::StickLeft),
            self.value(VirtualButton::StickUp) - self.value(VirtualButton::StickDown),
        )
    }

    /// Right analog stick position in -1.0..=1.0 (x right, y up)
    pub fn right_stick(&self) -> (f32, f32) {
        (
            self.value(VirtualButton::RStickRight) - self.value(VirtualButton::RStickLeft),
            self.value(VirtualButton::RStickUp) - self.value(VirtualButton::RStickDown),
        )
    }

    /// The Atari keypad uses row-major order, rather than digit order.
    pub fn atari_keypad(&self) -> u16 {
        let pressed = self.keypad_u16();
        emu_core::atari_input::KEY_LAYOUT
            .into_iter()
            .enumerate()
            .filter(|(_, key)| {
                let bit = match key {
                    '*' => 10,
                    '#' => 11,
                    digit => *digit as u8 - b'0',
                };
                pressed >> bit & 1 != 0
            })
            .fold(0, |keys, (n, _)| keys | 1 << n)
    }

    /// Keypad buttons 0-9, *, # as bits 0-11
    pub fn keypad_u16(&self) -> u16 {
        use VirtualButton::*;
        let order = [
            Num0, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9, NumStar, NumPound,
        ];
        order
            .into_iter()
            .enumerate()
            .filter(|(_, b)| self.pressed(*b))
            .fold(0, |s, (bit, _)| s | 1 << bit)
    }

    /// The keys of a hexadecimal keypad as bits 0-15
    pub fn hex_keypad_u16(&self) -> u16 {
        HEX_KEYPAD
            .into_iter()
            .enumerate()
            .filter(|(_, button)| self.pressed(*button))
            .fold(0, |keys, (key, _)| keys | 1 << key)
    }

    /// Standard 8-bit layout used by most systems:
    /// bit 0 A, 1 B, 2 Select, 3 Start, 4 Up, 5 Down, 6 Left, 7 Right.
    pub fn standard_u8(&self) -> u8 {
        use VirtualButton::*;
        let mut s = 0u8;
        for (bit, b) in [A, B, Select, Start, Up, Down, Left, Right]
            .into_iter()
            .enumerate()
        {
            if self.pressed(b) {
                s |= 1 << bit;
            }
        }
        s
    }

    /// SNES controller (16-bit): B Y Select Start Up Down Left Right A X L R
    /// from bit 15 down to bit 4.
    pub fn snes_u16(&self) -> u16 {
        use VirtualButton::*;
        let order = [B, Y, Select, Start, Up, Down, Left, Right, A, X, L, R];
        let mut s = 0u16;
        for (i, b) in order.into_iter().enumerate() {
            if self.pressed(b) {
                s |= 1 << (15 - i);
            }
        }
        s
    }

    /// GBA KEYINPUT bits (active high): A B Select Start Right Left Up Down R L
    pub fn gba_u16(&self) -> u16 {
        use VirtualButton::*;
        let order = [A, B, Select, Start, Right, Left, Up, Down, R, L];
        let mut s = 0u16;
        for (i, b) in order.into_iter().enumerate() {
            if self.pressed(b) {
                s |= 1 << i;
            }
        }
        s
    }

    /// N64 analog stick in controller units. A real stick reaches about
    /// ±85 on the axes and ±69 on the diagonals (octagonal gate).
    pub fn n64_stick(&self) -> (i8, i8) {
        let (x, y) = self.stick();
        let (mut x, mut y) = (x * 85.0, y * 85.0);
        const K: f32 = 16.0 / 69.0;
        let edge = (x.abs() + K * y.abs()).max(y.abs() + K * x.abs());
        if edge > 85.0 {
            x *= 85.0 / edge;
            y *= 85.0 / edge;
        }
        (x.round() as i8, y.round() as i8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_matches_all() {
        for (i, b) in VirtualButton::ALL.iter().enumerate() {
            assert_eq!(b.index(), i);
        }
    }

    #[test]
    fn standard_and_snes_layouts() {
        let mut p = PadState::default();
        p.feed(VirtualButton::A, 1.0);
        p.feed(VirtualButton::Right, 1.0);
        assert_eq!(p.standard_u8(), 0x81);
        assert_eq!(p.snes_u16(), (1 << 7) | (1 << 8));
        p.feed(VirtualButton::L, 1.0);
        assert_eq!(p.gba_u16(), 1 | (1 << 4) | (1 << 9));
    }

    #[test]
    fn keypad_layout() {
        let mut p = PadState::default();
        p.feed(VirtualButton::Num1, 1.0);
        p.feed(VirtualButton::NumPound, 1.0);
        assert_eq!(p.keypad_u16(), 0x802);
    }

    #[test]
    fn hex_keypad_layout() {
        let bindings = builtin_system_bindings("chip8", 0);
        // 1 2 3 C, 4 5 6 D, 7 8 9 E, A 0 B F from the top left
        let rows = [
            ("1234", 0x123C),
            ("QWER", 0x456D),
            ("ASDF", 0x789E),
            ("ZXCV", 0xA0BF),
        ];
        for (row, keypad) in rows {
            for (position, key) in row.chars().enumerate() {
                let button = HEX_KEYPAD[keypad >> (12 - 4 * position) & 0xF];
                assert_eq!(bindings.keys[&button], [key.to_string()]);
            }
        }
        let mut p = PadState::default();
        p.feed(VirtualButton::Num0, 1.0);
        p.feed(VirtualButton::NumF, 1.0);
        assert_eq!(p.hex_keypad_u16(), 0x8001);
    }

    #[test]
    fn analog_threshold() {
        let mut p = PadState::default();
        p.feed(VirtualButton::Up, 0.4);
        assert!(!p.pressed(VirtualButton::Up));
        p.feed(VirtualButton::Up, 0.6);
        assert!(p.pressed(VirtualButton::Up));
    }

    #[test]
    fn n64_stick_octagon() {
        let mut p = PadState::default();
        p.feed(VirtualButton::StickRight, 1.0);
        assert_eq!(p.n64_stick(), (85, 0));
        p.feed(VirtualButton::StickUp, 1.0);
        assert_eq!(p.n64_stick(), (69, 69));
        let mut p = PadState::default();
        p.feed(VirtualButton::StickLeft, 0.5);
        p.feed(VirtualButton::StickDown, 1.0);
        let (x, y) = p.n64_stick();
        // (-42.5, -85) is outside the octagonal gate and is pulled onto its edge
        assert_eq!((x, y), (-38, -76));
    }

    #[test]
    fn overlay_replaces_per_button() {
        let mut base = PlayerBindings::default()
            .key(VirtualButton::A, "Z")
            .key(VirtualButton::B, "X");
        base.overlay(&PlayerBindings::default().key(VirtualButton::A, "Space"));
        assert_eq!(base.keys[&VirtualButton::A], vec!["Space".to_string()]);
        assert_eq!(base.keys[&VirtualButton::B], vec!["X".to_string()]);
    }

    #[test]
    fn bindings_round_trip_json() {
        let b = builtin_system_bindings("n64", 0);
        let s = serde_json::to_string(&b).unwrap();
        let back: PlayerBindings = serde_json::from_str(&s).unwrap();
        assert_eq!(b, back);
    }
}
