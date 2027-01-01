//! A test picture and a tone for any Moonlight client, without an emulator:
//!
//! ```text
//! cargo run -p emu_stream --example pattern -- <folder for the keys>
//! ```
//!
//! Enter the PIN of the client here. What the player does is written here too.

use emu_stream::{App, Host, Options, Rumble, Server, Stream};
use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, FrameType, UsageType};
use openh264::formats::YUVBuffer;
use openh264::OpenH264API;
use std::sync::Mutex;
use std::time::{Duration, Instant};

struct Pattern(Mutex<Option<u32>>);

impl Host for Pattern {
    fn apps(&self) -> Vec<App> {
        vec![App {
            id: 1,
            title: "Pattern".into(),
        }]
    }

    fn running(&self) -> Option<u32> {
        *self.0.lock().unwrap()
    }

    fn launch(&self, app: u32) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(app);
        Ok(())
    }

    fn connect(&self, stream: Stream) {
        std::thread::spawn(move || play(stream));
    }

    fn quit(&self) {
        *self.0.lock().unwrap() = None;
    }
}

fn play(mut stream: Stream) {
    println!("{} gets {:?}", stream.connection.client(), stream.config);
    let config = stream.config;
    let encoder = EncoderConfig::new()
        .bitrate(BitRate::from_bps(config.kilobits * 1000))
        .max_frame_rate(FrameRate::from_hz(config.fps as f32))
        .usage_type(UsageType::ScreenContentRealTime);
    let mut encoder = Encoder::with_api_config(OpenH264API::from_source(), encoder).unwrap();
    let (width, height) = (config.width as usize, config.height as usize);
    let start = Instant::now();
    let (mut needs_key, mut sound) = (true, 0u64);
    for frame in 0.. {
        let time = Duration::from_secs(frame) / config.fps;
        std::thread::sleep((start + time).saturating_duration_since(Instant::now()));
        if !stream.connection.is_open() {
            break;
        }
        for event in stream.events.try_iter() {
            println!("{event:?}");
            needs_key |= event == emu_stream::Event::NeedsKeyFrame;
        }
        let mut samples = Vec::new();
        while sound < (time.as_secs_f64() * 48_000.0) as u64 {
            let value = (sound as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin();
            samples.extend([(value * 6000.0) as i16; 2]);
            sound += 1;
        }
        stream.audio.send(&samples);
        if !stream.video.is_ready() {
            continue;
        }
        if frame % 120 == 0 {
            let strength = [(frame % 240 * 200) as u16, 1000];
            stream.connection.rumble(Rumble { pad: 0, strength });
        }
        // Bars of color, and a white line that moves
        let mut picture = vec![128; width * height * 3 / 2];
        let (light, colors) = picture.split_at_mut(width * height);
        for (i, pixel) in light.iter_mut().enumerate() {
            let line = (i / width + height - frame as usize * 4 % height) % height < 8;
            *pixel = if line { 235 } else { 90 };
        }
        for (i, color) in colors.iter_mut().enumerate() {
            *color = 60 + (i % (width / 2) * 8 / (width / 2) * 20) as u8;
        }
        if std::mem::take(&mut needs_key) {
            encoder.force_intra_frame();
        }
        let picture = YUVBuffer::from_vec(picture, width, height);
        let encoded = encoder.encode(&picture).unwrap();
        let key = matches!(encoded.frame_type(), FrameType::IDR | FrameType::I);
        needs_key = !stream.video.send(&encoded.to_vec(), key);
    }
    println!("The client left");
}

fn main() {
    let folder = std::env::args().nth(1).expect("a folder for the keys");
    let options = Options::new("Pattern", folder);
    let server = Server::start(options, Pattern(Mutex::default())).unwrap();
    println!("Enter the PIN of a client here:");
    for line in std::io::stdin().lines() {
        if !server.enter_pin(line.unwrap().trim()) {
            println!("No client waits for a PIN");
        }
    }
    // Without a keyboard
    loop {
        std::thread::park();
    }
}
