//! What a client with a touch screen shows over the picture

use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Controls {
    pub groups: Vec<Group>,
    /// The rest of the screen moves the mouse
    pub pointer: bool,
    /// The app has a light gun or a pen, which is where the player points, see
    /// [`crate::Input::Aim`]
    pub aim: bool,
    /// The app is also for a keyboard
    pub keyboard: bool,
}

/// Buttons beside each other, in rows
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Group {
    pub place: Place,
    pub kind: Kind,
    /// `None` leaves a gap. A cross and a stick have one row: up, down, left and right.
    pub rows: Vec<Vec<Option<Button>>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Button {
    /// For [`crate::Input::Hold`]
    pub id: String,
    pub label: String,
}

/// Where a group is. Several in the same place are below each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Place {
    Left,
    Right,
    TopLeft,
    TopRight,
    /// At the bottom
    Middle,
    /// Only there when the player asks for it
    Keypad,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Buttons,
    Cross,
    /// Its buttons are also held in part
    Stick,
}
