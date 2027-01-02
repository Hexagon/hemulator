//! Controls on a touch screen, laid out for each system much like its own controller

use emu_frontend::input::{button_label, VirtualButton};
use emu_frontend::{mouse, Session};
use emu_stream::{Button, Controls, Group, Kind, Place};
use VirtualButton::*;

const CROSS: [VirtualButton; 4] = [Up, Down, Left, Right];
const STICK: [VirtualButton; 4] = [StickUp, StickDown, StickLeft, StickRight];
const RIGHT_STICK: [VirtualButton; 4] = [RStickUp, RStickDown, RStickLeft, RStickRight];
const PHONE_KEYPAD: [[Option<VirtualButton>; 3]; 4] = [
    [Some(Num1), Some(Num2), Some(Num3)],
    [Some(Num4), Some(Num5), Some(Num6)],
    [Some(Num7), Some(Num8), Some(Num9)],
    [Some(NumStar), Some(Num0), Some(NumPound)],
];

pub fn controls(session: &Session) -> Controls {
    Controls {
        groups: groups(session.sys.system_name()),
        pointer: mouse::is_used(&session.sys),
        aim: mouse::aims(&session.sys),
        keyboard: session.sys.has_keyboard(),
    }
}

/// The button with the name that a client sends
pub fn button(id: &str) -> Option<VirtualButton> {
    let mut all = VirtualButton::ALL.into_iter();
    all.find(|button| self::id(*button) == id)
}

fn id(button: VirtualButton) -> String {
    format!("{button:?}")
}

fn label(system: &str, button: VirtualButton) -> &'static str {
    match (system, button) {
        (_, Up | CUp | StickUp | RStickUp) => "▲",
        (_, Down | CDown | StickDown | RStickDown) => "▼",
        (_, Left | CLeft | StickLeft | RStickLeft) => "◀",
        (_, Right | CRight | StickRight | RStickRight) => "▶",
        ("ps1", B) => "✕",
        ("ps1", A) => "○",
        ("ps1", Y) => "□",
        ("ps1", X) => "△",
        ("ps1", L) => "L1",
        ("ps1", R) => "R1",
        // As `set_pad` of the SMS has them
        ("sms" | "gamegear", B) => "1",
        ("sms" | "gamegear", A) => "2",
        ("sms" | "sg1000", Start) => "Pause",
        ("atari2600" | "atari7800", Start) => "Reset",
        ("atari7800", X) => "Pause",
        ("atari7800", A) => "L",
        ("atari7800", B) => "R",
        ("atari5200", Select) => "Pause",
        ("atari5200", Y) => "Reset",
        ("atari2600" | "msx" | "msx2" | "sc3000", A) => "Fire",
        _ => {
            let label = button_label(system, button);
            label.strip_prefix("Keypad ").unwrap_or(label)
        }
    }
}

/// From the top down, and the lowest ones are closest to the thumbs. A PC has none: its
/// games are for the mouse and the keyboard.
fn groups(system: &str) -> Vec<Group> {
    let group = |place, kind, rows: &[&[Option<VirtualButton>]]| Group {
        place,
        kind,
        rows: rows
            .iter()
            .map(|row| {
                let buttons = row.iter();
                let button = |button: VirtualButton| Button {
                    id: id(button),
                    label: label(system, button).to_string(),
                };
                buttons.map(|place| place.map(button)).collect()
            })
            .collect(),
    };
    let way = |place, kind, buttons: [VirtualButton; 4]| group(place, kind, &[&buttons.map(Some)]);
    let cross = || way(Place::Left, Kind::Cross, CROSS);
    let stick = || way(Place::Left, Kind::Stick, STICK);
    let right = |rows: &[&[Option<VirtualButton>]]| group(Place::Right, Kind::Buttons, rows);
    let row = |place, buttons: &[VirtualButton]| {
        let buttons: Vec<_> = buttons.iter().copied().map(Some).collect();
        group(place, Kind::Buttons, &[&buttons])
    };
    let corners = |left, right| [row(Place::TopLeft, left), row(Place::TopRight, right)];
    let middle = |buttons| row(Place::Middle, buttons);
    let keypad = |rows| group(Place::Keypad, Kind::Buttons, rows);
    let phone_rows = PHONE_KEYPAD.each_ref().map(|row| &row[..]);
    let phone_keypad = || keypad(&phone_rows);
    let diamond = || {
        right(&[
            &[None, Some(X), None],
            &[Some(Y), None, Some(A)],
            &[None, Some(B), None],
        ])
    };
    let slanted = || right(&[&[None, Some(A)], &[Some(B), None]]);

    match system {
        "pc" | "pc64" => Vec::new(),
        "nes" | "gameboy" => vec![cross(), slanted(), middle(&[Select, Start])],
        "gba" => {
            let mut groups = vec![cross(), slanted(), middle(&[Select, Start])];
            groups.extend(corners(&[L], &[R]));
            groups
        }
        "sms" | "gamegear" | "sg1000" => {
            vec![cross(), right(&[&[Some(B), Some(A)]]), middle(&[Start])]
        }
        "sc3000" | "msx" | "msx2" | "c64" => vec![cross(), right(&[&[Some(B), Some(A)]])],
        // Z is beside A and B, since a game wants it together with either of them while the
        // left thumb is on the stick
        "n64" => {
            let yellow = right(&[
                &[None, Some(CUp), None],
                &[Some(CLeft), None, Some(CRight)],
                &[None, Some(CDown), None],
            ]);
            let mut groups = vec![cross(), stick(), yellow];
            groups.push(right(&[&[Some(B), None], &[Some(Z), Some(A)]]));
            groups.push(middle(&[Start]));
            groups.extend(corners(&[L], &[R]));
            groups
        }
        "ps1" => {
            let right_stick = way(Place::Right, Kind::Stick, RIGHT_STICK);
            let mut groups = vec![stick(), cross(), right_stick, diamond()];
            groups.push(middle(&[L3, Select, Analog, Start, R3]));
            groups.extend(corners(&[L2, L], &[R, R2]));
            groups
        }
        // Select is C
        "megadrive" | "saturn" => {
            let six = right(&[
                &[Some(X), Some(Y), Some(Z)],
                &[Some(A), Some(B), Some(Select)],
            ]);
            let mut groups = vec![cross(), six];
            if system == "saturn" {
                groups.push(middle(&[Start]));
                groups.extend(corners(&[L], &[R]));
            } else {
                groups.push(middle(&[L, Start]));
            }
            groups
        }
        "pcengine" => vec![
            cross(),
            right(&[&[Some(X), Some(L), Some(R)], &[Some(Y), Some(B), Some(A)]]),
            middle(&[Select, Start]),
        ],
        "atari2600" => vec![
            cross(),
            right(&[&[Some(B), Some(X)], &[None, Some(A)]]),
            middle(&[Select, Start]),
            phone_keypad(),
        ],
        "atari7800" => vec![
            cross(),
            right(&[&[Some(A), Some(B)]]),
            middle(&[Select, Start, X]),
            phone_keypad(),
        ],
        "atari800" => vec![cross(), right(&[&[Some(A)]]), middle(&[B, Select, Start])],
        "atari5200" => vec![
            stick(),
            right(&[&[None, Some(B)], &[Some(A), None]]),
            middle(&[Start, Select, Y]),
            phone_keypad(),
        ],
        "colecovision" => vec![cross(), right(&[&[Some(A), Some(B)]]), phone_keypad()],
        "chip8" => vec![
            cross(),
            right(&[&[Some(B), Some(A)]]),
            keypad(&[
                &[Some(Num1), Some(Num2), Some(Num3), Some(NumC)],
                &[Some(Num4), Some(Num5), Some(Num6), Some(NumD)],
                &[Some(Num7), Some(Num8), Some(Num9), Some(NumE)],
                &[Some(NumA), Some(Num0), Some(NumB), Some(NumF)],
            ]),
        ],
        "gameandwatch" => vec![
            group(
                Place::Left,
                Kind::Buttons,
                &[&[Some(StickUp)], &[Some(StickDown)]],
            ),
            cross(),
            right(&[&[Some(X), Some(RStickUp)], &[None, Some(RStickDown)]]),
            right(&[&[Some(B), Some(A)]]),
            middle(&[Start, Select, L, R]),
        ],
        // Like the SNES, which most newer ones follow
        _ => {
            let mut groups = vec![cross(), diamond(), middle(&[Select, Start])];
            groups.extend(corners(&[L], &[R]));
            groups
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_frontend::input::buttons_for_system;
    use emu_frontend::rom_detect::SystemType;
    use std::collections::BTreeSet;

    #[test]
    fn every_button_of_a_system_is_on_the_screen() {
        for system in SystemType::ALL {
            let name = system.id();
            let groups = groups(name);
            let buttons = groups.iter().flat_map(|group| group.rows.iter().flatten());
            let shown: Vec<_> = buttons
                .flatten()
                .map(|shown| button(&shown.id).expect("a button"))
                .collect();
            let once: BTreeSet<_> = shown.iter().copied().collect();
            assert_eq!(shown.len(), once.len(), "{name} has one twice");
            let has: BTreeSet<_> = buttons_for_system(name).into_iter().collect();
            let missing: Vec<_> = has.difference(&once).copied().collect();
            let wanted: Vec<VirtualButton> = match name {
                // Mouse and keyboard
                "pc" => has.iter().copied().collect(),
                // A mat for feet
                "nes" => (Num0 as u8..=NumPound as u8)
                    .map(|at| VirtualButton::ALL[usize::from(at)])
                    .collect(),
                // With the stick it is another controller, which not all games know
                "saturn" => STICK.to_vec(),
                // The stick goes all the way too
                "atari5200" => CROSS.to_vec(),
                // Clears the clock and the scores
                "gameandwatch" => vec![L3],
                // Its buttons are those of the SNES, but it has no list of them
                "nds" => continue,
                _ => Vec::new(),
            };
            let wanted: BTreeSet<_> = wanted.into_iter().collect();
            assert_eq!(
                missing.into_iter().collect::<BTreeSet<_>>(),
                wanted,
                "{name}"
            );
            assert!(once.is_subset(&has), "{name} has a button too many");
        }
    }
}
