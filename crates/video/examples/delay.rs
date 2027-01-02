//! How long the encoder of this computer takes for a picture, 60 times a second.
//!
//! cargo run --release -p emu_video --example delay [FILE]
//!
//! With a file name, the stream of the last size is written there, for a video player.

use emu_video::{Encoded, Encoder, Format};
use std::time::{Duration, Instant};

const RATE: u32 = 60;
const PICTURES: u32 = 300;

/// A floor and a wall with a texture, which move as in a game
fn scene(width: usize, height: usize, time: u32, pixels: &mut [u32]) {
    let light = |x: i32, y: i32| ((x ^ y) & 31) as u32 * 4 + ((x * 7 + y * 13) & 15) as u32 * 3;
    for (at, pixel) in pixels.iter_mut().enumerate() {
        let (x, y) = ((at % width) as i32, (at / width) as i32);
        let below = y - height as i32 / 2;
        *pixel = if below > 0 {
            let far = 6000 / (below + 4);
            let light = light((x - width as i32 / 2) * far / 200, far + time as i32 * 2);
            (light << 16) | ((light / 2 + 90) << 8) | (light / 3)
        } else {
            let light = light((x + time as i32 * 3) / 4, y / 4);
            ((light / 2 + 60) << 16) | ((light / 2) << 8) | (light + 50)
        };
    }
}

fn open(format: Format) -> Result<(Encoder, String), String> {
    let mut encoder = Encoder::open(format)?;
    loop {
        if let Some(name) = encoder.name()? {
            let name = name.to_string();
            return Ok((encoder, name));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn main() {
    let file = std::env::args().nth(1);
    let mut stream = Vec::new();
    for (width, height, mbit) in [(640, 480, 10), (1280, 960, 20), (1024, 768, 20)] {
        let format = Format {
            width,
            height,
            rate: RATE,
            bit_rate: mbit * 1_000_000,
        };
        let begin = Instant::now();
        let (mut encoder, name) = match open(format) {
            Ok(opened) => opened,
            Err(error) => {
                println!("{width} x {height}: {error}");
                continue;
            }
        };
        let opened = begin.elapsed();
        stream.clear();
        let (mut times, mut sizes, mut keys) = (Vec::new(), Vec::new(), 0);
        let mut pixels = vec![0; width * height];
        let start = Instant::now();
        for number in 0..PICTURES {
            scene(width, height, number, &mut pixels);
            let due = start + Duration::from_secs(1) * number / RATE;
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            if number == PICTURES / 2 {
                encoder.start_again();
            }
            let begin = Instant::now();
            match encoder.encode(&pixels) {
                Ok(Encoded { data, is_whole }) => {
                    times.push(begin.elapsed().as_secs_f64() * 1000.0);
                    sizes.push(data.len());
                    keys += u32::from(is_whole);
                    stream.extend(data);
                }
                Err(error) => {
                    println!("{width} x {height}, picture {number}: {error}");
                    break;
                }
            }
        }
        if times.is_empty() {
            continue;
        }
        let first = (times[0], sizes[0]);
        times.sort_by(f64::total_cmp);
        sizes.sort_unstable();
        let (middle, nine) = (times.len() / 2, times.len() * 9 / 10);
        println!(
            "{width} x {height} at {mbit} Mbit/s with {}: opened in {} ms. First picture {:.1} ms, {} bytes. \
             Then {:.1} ms in the middle, 90 % within {:.1}, at most {:.1}. Bytes {} in the middle, \
             90 % within {}, at most {}. {} pictures, {keys} of them whole",
            name,
            opened.as_millis(),
            first.0,
            first.1,
            times[middle],
            times[nine],
            times[times.len() - 1],
            sizes[middle],
            sizes[nine],
            sizes[sizes.len() - 1],
            times.len(),
        );
    }
    if let Some(file) = file {
        if let Err(error) = std::fs::write(&file, &stream) {
            println!("{file}: {error}");
        }
    }
}
