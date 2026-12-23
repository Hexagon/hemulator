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

fn compare(when: &str, a: &Value, b: &Value) -> Result<(), String> {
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
