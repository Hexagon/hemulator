//! Parts of the web client, in Node.js, which the tests need

use emu_stream::Encoder;
use std::io::Write;
use std::process::{Command, Stdio};

/// Pictures with all that a picture can have: areas that stand still, move and change, in
/// colors that are near, far and the same
fn scenes() -> Vec<((usize, usize), Vec<u32>)> {
    let mut random = 1u32;
    let mut noise = move || {
        random ^= random << 13;
        random ^= random >> 17;
        random ^= random << 5;
        random
    };
    let wall: Vec<u32> = (0..400 * 400).map(|_| noise() & 0xff_ffff).collect();
    let mut scenes = Vec::new();
    for size in [(256, 224), (70, 33), (320, 240)] {
        for step in 0..8 {
            let mut scene = Vec::new();
            for y in 0..size.1 {
                for x in 0..size.0 {
                    let (x, y) = (x as u32, y as u32);
                    scene.push(match (x / 48 + y / 40) % 5 {
                        0 => wall[((y + step * 2) * 400 + x + step * 5) as usize],
                        1 => ((x + step) * 0x1_0203 + y * 0x3_0100) & 0xff_ffff,
                        2 => 0x20_4060 * (y / 8 % 3),
                        3 => wall[(y * 400 + x) as usize] & 0x07_0707 | 0x80_4020,
                        _ => wall[((x / 3 + step) % 50) as usize],
                    });
                }
            }
            scenes.push((size, scene));
        }
    }
    scenes
}

#[test]
fn the_web_client_shows_the_same() {
    let mut encoder = Encoder::new();
    let mut data = Vec::new();
    for (size, scene) in scenes() {
        let (_, message) = encoder.encode(&scene, size, 1.0, usize::MAX).unwrap();
        data.extend((message.len() as u32).to_le_bytes());
        data.extend(message);
        data.extend((scene.len() as u32).to_le_bytes());
        data.extend(scene.iter().flat_map(|pixel| pixel.to_le_bytes()));
    }
    run("picture.js", &data);
}

#[test]
fn keys_are_sent_by_their_place() {
    run("controls.js", &[]);
}

#[test]
fn fingers_hold_buttons() {
    run("touch.js", &[]);
}

#[test]
fn arrows_and_sticks_are_a_mouse_and_a_keyboard() {
    run("pointer.js", &[]);
}

#[test]
fn sound_has_no_gaps_when_it_arrives_in_bunches() {
    run("sound.js", &[]);
}

#[test]
fn a_server_that_moved_is_found() {
    run("finder.js", &[]);
}

#[test]
fn a_long_list_has_groups() {
    run("library.js", &[]);
}

/// Run a file beside this one
fn run(script: &str, input: &[u8]) {
    let node = Command::new("node")
        .arg(format!("{}/tests/{script}", env!("CARGO_MANIFEST_DIR")))
        .stdin(Stdio::piped())
        .spawn();
    let mut node = match node {
        Ok(node) => node,
        // GitHub's computers have it
        Err(_) if std::env::var_os("CI").is_none() => {
            return eprintln!("Left out, since there is no Node.js");
        }
        Err(error) => panic!("Node.js: {error}"),
    };
    node.stdin.take().unwrap().write_all(input).unwrap();
    assert!(node.wait().unwrap().success());
}
