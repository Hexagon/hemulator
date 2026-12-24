//! Check that a system's save states are complete.
//!
//! A state is complete when a machine that loads it goes on exactly like the
//! one it was saved from. Used by the tests of the system crates, which can
//! run it on any ROM.

use crate::System;
use serde_json::Value;

/// Save `original`, load the state into `other` (the same ROM, but in any
/// other situation) and run both for `frames` frames.
///
/// `step` runs one frame's worth of input and audio on a machine: it gets the
/// frame number, and what it returns must be the same for both.
///
/// Returns what differed first.
pub fn check_save_state<S: System, A: PartialEq>(
    original: &mut S,
    other: &mut S,
    frames: usize,
    mut step: impl FnMut(&mut S, usize) -> A,
) -> Result<(), String> {
    let saved = original.save_state();
    // As in the frontend, by way of text
    let text = serde_json::to_string(&saved).map_err(|e| e.to_string())?;
    let read: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    other.load_state(&read).map_err(|e| e.to_string())?;
    compare("after loading", &saved, &other.save_state())?;

    for frame in 0..frames {
        if step(original, frame) != step(other, frame) {
            return Err(format!("frame {frame}: the output of `step` differs"));
        }
        let (a, b) = match (original.step_frame(), other.step_frame()) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => return Err(format!("frame {frame}: {e}")),
        };
        if (a.width, a.height) != (b.width, b.height) || a.pixels != b.pixels {
            return Err(format!("frame {frame}: the picture differs"));
        }
    }
    compare("at the end", &original.save_state(), &other.save_state())
}

/// Check that reset is the same as switching the power off and on: a machine from
/// `new` that has run for `used` frames and is reset must be in the same state as
/// one that was never used, and go on like it for `frames` frames.
///
/// The program must not save anything, since saved data stays. `step` is as for
/// [`check_save_state`].
pub fn check_reset<S: System, A: PartialEq>(
    new: impl Fn() -> S,
    used: usize,
    frames: usize,
    mut step: impl FnMut(&mut S, usize) -> A,
) -> Result<(), String> {
    let mut reset = new();
    for frame in 0..used {
        step(&mut reset, frame);
        reset.step_frame().map_err(|e| e.to_string())?;
    }
    reset.reset();
    let mut fresh = new();
    // The same buttons on both
    if step(&mut fresh, 0) != step(&mut reset, 0) {
        return Err("after reset: the output of `step` differs".to_string());
    }
    compare("after reset", &fresh.save_state(), &reset.save_state())?;
    check_save_state(&mut fresh, &mut reset, frames, step)
}

/// Compare two saved states, and tell where they differ.
pub fn compare(when: &str, a: &Value, b: &Value) -> Result<(), String> {
    match difference(a, b, String::new()) {
        Some(path) => Err(format!("{when}: the states differ in {path}")),
        None => Ok(()),
    }
}

/// Path to the first value that differs.
fn difference(a: &Value, b: &Value, path: String) -> Option<String> {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) if a.len() == b.len() => {
            a.iter().find_map(|(key, a)| {
                let path = format!("{path}/{key}");
                match b.get(key) {
                    Some(b) => difference(a, b, path),
                    None => Some(path),
                }
            })
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => a
            .iter()
            .zip(b)
            .enumerate()
            .find_map(|(i, (a, b))| difference(a, b, format!("{path}/{i}"))),
        _ => (a != b).then_some(path),
    }
}

/// Check the save file of a cartridge with a battery ([`System::save_ram_mount`]).
///
/// `new` makes a machine with the game inserted, and `write` lets the game save
/// the given byte.
pub fn check_save_file<S: System>(
    new: impl Fn() -> S,
    write: impl Fn(&mut S, u8),
) -> Result<(), String> {
    let id = new().save_ram_mount().ok_or("the game cannot save")?;
    let expect = |ok: bool, what: &str| ok.then_some(()).ok_or_else(|| what.to_string());

    let mut first = new();
    expect(
        !first.is_mounted(id),
        "a file is there before it is mounted",
    )?;
    first.mount(id, &[]).map_err(|e| e.to_string())?;
    expect(first.is_mounted(id), "the file is not mounted")?;
    expect(first.modified_media(id).is_none(), "changed before a write")?;
    write(&mut first, 0x5A);
    let save = first.modified_media(id).ok_or("the write is not seen")?;
    let save = save.into_owned();
    expect(save.contains(&0x5A), "the write is not in the file")?;
    first.mark_media_saved(id);
    expect(first.modified_media(id).is_none(), "changed after saving")?;

    let mut second = new();
    second.mount(id, &save).map_err(|e| e.to_string())?;
    expect(second.modified_media(id).is_none(), "changed by loading")?;
    write(&mut second, 0x5A);
    expect(
        second.modified_media(id).is_none(),
        "the saved byte was not loaded",
    )?;
    write(&mut second, 0xA5);
    expect(
        second.modified_media(id).is_some(),
        "a new write is not seen",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_the_field_that_differs() {
        let a = json!({"cpu": {"pc": 1, "r": [1, 2]}});
        let b = json!({"cpu": {"pc": 1, "r": [1, 3]}});
        assert_eq!(difference(&a, &a, String::new()), None);
        assert_eq!(difference(&a, &b, String::new()).unwrap(), "/cpu/r/1");
        assert!(compare("now", &a, &json!({})).is_err());
    }
}
