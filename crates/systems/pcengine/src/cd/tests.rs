//! Tests of the CD-ROM unit, by its registers

use super::drive::line::{BSY, CD, IO, MSG, REQ};
use super::*;
use emu_core::apu::Msm5205;
use std::f64::consts::TAU;

/// Phases as the register shows them
const COMMAND: u8 = BSY | REQ | CD;
const DATA_IN: u8 = BSY | REQ | IO;
const STATUS: u8 = BSY | REQ | CD | IO;
const MESSAGE_IN: u8 = STATUS | MSG;

/// Sectors of the audio track of the test disc
pub const AUDIO_SECTORS: u32 = 90;
/// Where the sampled sound is in the data track
const SOUND_SECTOR: usize = 6;
pub const CD_TONE: f64 = 1000.0;
pub const ADPCM_TONE: f64 = 500.0;

const PROGRAM: &[u8] = include_bytes!("../../../../../test_roms/pcengine/cd/disc.bin");

fn wave(n: usize, hz: f64, rate: f64) -> i16 {
    ((n as f64 / rate * hz * TAU).sin() * 16_000.0) as i16
}

/// A disc with an audio track and a data track, as games have it: a tone on the left
/// side, twice as high on the right, then a program and a sampled sound
pub fn disc() -> Disc {
    let mut audio = Vec::new();
    for n in 0..AUDIO_SECTORS as usize * 588 {
        for hz in [CD_TONE, CD_TONE * 2.0] {
            audio.extend(wave(n, hz, SAMPLE_HZ).to_le_bytes());
        }
    }
    let mut data = vec![0; SOUND_SECTOR * 2048];
    data[0x820..0x837].copy_from_slice(b"PC Engine CD-ROM SYSTEM");
    data[0x1000..0x1000 + PROGRAM.len()].copy_from_slice(PROGRAM);
    // Each value is the one that comes closest to a sine.
    let mut chip = Msm5205::default();
    let mut encode = |n: usize| {
        let wanted = wave(n, ADPCM_TONE, 16_000.0) / 16;
        let distance = |&val: &u8| (chip.clone().decode(val) - wanted).abs();
        let val = (0..16).min_by_key(distance).unwrap();
        chip.decode(val);
        val
    };
    data.extend((0..4096).map(|n| encode(2 * n) << 4 | encode(2 * n + 1)));
    let cue = "FILE a BINARY\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n\
        FILE b BINARY\nTRACK 02 MODE1/2048\nPREGAP 00:02:00\nINDEX 01 00:00:00\n";
    Disc::from_cue(cue, |name| {
        let file = if name == "a" { &audio } else { &data };
        Ok(Box::new(file.clone()) as Box<dyn emu_core::optical::SectorSource>)
    })
    .unwrap()
}

const DATA_TRACK: u32 = AUDIO_SECTORS + 150;

/// A unit and the time
struct Bench {
    cd: CdUnit,
    now: u64,
}

impl Bench {
    fn new() -> Self {
        let disc = Some(Arc::new(disc()));
        Self {
            cd: CdUnit::new(CdMemory::ArcadeCard, disc, 0),
            now: 0,
        }
    }

    fn wait(&mut self, seconds: f64) {
        self.now += (seconds * MASTER_HZ) as u64;
        assert!(self.cd.run(self.now) > self.now);
    }

    fn read(&mut self, register: u32) -> u8 {
        self.now += 21;
        self.cd.run(self.now);
        self.cd.read(register, self.now)
    }

    fn write(&mut self, register: u32, val: u8) {
        self.now += 21;
        self.cd.run(self.now);
        self.cd.write(register, val, self.now);
    }

    /// Wait until the drive wants something. Returns the phase.
    fn phase(&mut self) -> u8 {
        for _ in 0..3000 {
            let lines = self.read(0);
            if lines & BSY == 0 || lines & REQ != 0 {
                return lines;
            }
            self.wait(0.001);
        }
        panic!("the drive hangs");
    }

    fn acknowledge(&mut self) {
        let mask = self.read(2);
        self.write(2, mask | 0x80);
        assert_eq!(self.read(0) & REQ, 0);
        self.write(2, mask & 0x7F);
    }

    fn take(&mut self) -> u8 {
        let val = self.read(1);
        self.acknowledge();
        val
    }

    fn send(&mut self, command: &[u8]) -> u8 {
        self.write(0, 0x81);
        for &val in command {
            assert_eq!(self.phase(), COMMAND);
            self.write(1, val);
            self.acknowledge();
        }
        self.phase()
    }

    fn finish(&mut self) -> u8 {
        assert_eq!(self.phase(), STATUS);
        let status = self.take();
        assert_eq!(self.phase(), MESSAGE_IN);
        assert_eq!(self.take(), 0);
        assert_eq!(self.phase(), 0);
        status
    }

    /// The answer to a command
    fn ask(&mut self, command: &[u8]) -> Vec<u8> {
        let mut answer = Vec::new();
        let mut phase = self.send(command);
        while phase == DATA_IN {
            answer.push(self.take());
            phase = self.phase();
        }
        assert_eq!(self.finish(), 0);
        answer
    }

    /// The command fails with this code.
    fn fails(&mut self, command: &[u8], error: u8) {
        assert_eq!(self.send(command), STATUS);
        assert_eq!(self.finish(), 2, "{command:x?}");
        let sense = self.ask(&[3, 0, 0, 0, 10, 0]);
        assert_eq!((sense.len(), sense[9]), (10, error), "{command:x?}");
    }

    fn read_command(sector: u32, count: u8) -> [u8; 6] {
        let [_, high, middle, low] = (DATA_TRACK + sector).to_be_bytes();
        [8, high, middle, low, count, 0]
    }

    /// The loudness of both sides
    fn level(&mut self, seconds: f64) -> [f64; 2] {
        self.cd.samples.clear();
        self.wait(seconds);
        let sum = |side: usize| {
            let samples = self.cd.samples.iter();
            samples.map(|s| f64::from(s[side]).powi(2)).sum::<f64>()
        };
        let count = self.cd.samples.len() as f64;
        [0, 1].map(|side| (sum(side) / count).sqrt())
    }
}

fn play(start_mode: u8, end_mode: u8) -> [[u8; 10]; 2] {
    // From second 2 to 3 of the disc
    [
        [0xD8, start_mode, 0, 2, 0, 0, 0, 0, 0, 0x40],
        [0xD9, end_mode, 0, 3, 0, 0, 0, 0, 0, 0x40],
    ]
}

#[test]
fn contents() {
    let mut bench = Bench::new();
    let mut ask = |kind, track| bench.ask(&[0xDE, kind, track, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(ask(0, 0), [1, 2, 0, 0]);
    assert_eq!(ask(2, 1), [0, 2, 0, 0]);
    // 90 + 150 + 150 sectors
    assert_eq!(ask(2, 2), [0, 5, 0x15, 4]);
    assert_eq!(ask(1, 0), [0, 5, 0x23, 0]);
    assert_eq!(ask(2, 0xAA), [0, 5, 0x23, 4]);
}

#[test]
fn errors() {
    let mut bench = Bench::new();
    bench.fails(&[0x12, 0, 0, 0, 0, 0], 0x20);
    bench.fails(&Bench::read_command(7, 2), 0x21);
    bench.fails(&[8, 0, 0, 10, 1, 0], 0x1D);
    bench.fails(&[0xD8, 0, 2, 0, 0, 0, 0, 0, 0, 0x80], 0x1C);
    bench.fails(&[0xDA, 0, 0, 0, 0, 0, 0, 0, 0, 0], 0x2C);
    bench.fails(&[0xDE, 2, 5, 0, 0, 0, 0, 0, 0, 0], 0x22);
    assert!(bench.ask(&[0; 6]).is_empty());
    bench.cd.drive.set_disc(None);
    bench.fails(&[0; 6], 0x0B);
}

#[test]
fn sectors() {
    let mut bench = Bench::new();
    bench.write(2, irq::DATA);
    assert_eq!(bench.send(&Bench::read_command(1, 2)), DATA_IN);
    assert!(bench.cd.irq());
    // By the register that takes the byte
    let sector: Vec<u8> = (0..2048).map(|_| bench.read(8)).collect();
    assert_eq!(sector[0x20..0x29], *b"PC Engine");
    // The next sector comes a 75th of a second after this one.
    assert_eq!(bench.read(0), BSY | IO);
    assert!(!bench.cd.irq());
    assert_eq!(bench.phase(), DATA_IN);
    assert_eq!(bench.take(), PROGRAM[0]);
    (1..2048).for_each(|_| {
        bench.read(8);
    });
    bench.write(2, irq::DONE);
    assert!(bench.cd.irq());
    assert_eq!(bench.finish(), 0);
    assert!(!bench.cd.irq());
}

#[test]
fn a_command_can_be_stopped() {
    let mut bench = Bench::new();
    assert_eq!(bench.send(&Bench::read_command(0, 0x20)), STATUS);
    bench.finish();
    assert_eq!(bench.send(&Bench::read_command(0, 4)), DATA_IN);
    bench.write(0, 0);
    assert_eq!(bench.finish(), 0);
    // The reset line stops everything.
    bench.send(&Bench::read_command(0, 4));
    bench.write(4, 2);
    assert_eq!(bench.read(0), 0);
}

#[test]
fn plays_audio() {
    let mut bench = Bench::new();
    for command in play(0, 3) {
        assert_eq!(bench.level(0.01), [0.0; 2]);
        assert_eq!(bench.send(&command), STATUS);
        assert_eq!(bench.finish(), 0);
    }
    let full = 16_000.0 / 2f64.sqrt() * f64::from(CD_GAIN);
    for level in bench.level(0.1) {
        assert!((level - full).abs() < 10.0, "{level} {full}");
    }
    let state = |bench: &mut Bench| {
        let data = bench.ask(&[0xDD, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(data[1..4], [0x01, 1, 1]);
        assert_eq!(data[8], 2);
        (data[0], data[9])
    };
    let (playing, frame) = state(&mut bench);
    assert!(playing == 0 && (7..=9).contains(&frame), "{frame:x}");
    assert!(bench.ask(&[0xDA, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_empty());
    let paused = state(&mut bench);
    assert_eq!(bench.level(0.1), [0.0; 2]);
    assert_eq!((paused.0, state(&mut bench)), (2, paused));
    // On from there, until the end
    bench.ask(&play(0, 3)[1]);
    assert!(bench.level(0.1)[0] > full - 10.0);
    bench.wait(1.0);
    assert_eq!(bench.level(0.1), [0.0; 2]);
    assert_eq!(bench.ask(&[0xDD, 0, 0, 0, 0, 0, 0, 0, 0, 0])[0], 3);
}

#[test]
fn the_end_of_the_audio() {
    // Again and again
    let mut bench = Bench::new();
    for command in play(1, 1) {
        bench.ask(&command);
    }
    for _ in 0..3 {
        bench.wait(1.2);
        assert!(bench.cd.drive.is_playing());
    }
    // The command to play ends with the sound.
    let [search, end] = play(0, 2);
    bench.ask(&search);
    bench.write(2, irq::DONE);
    bench.write(0, 0);
    for val in end {
        assert_eq!(bench.phase(), COMMAND);
        bench.write(1, val);
        bench.acknowledge();
    }
    bench.wait(0.9);
    assert!(bench.read(0) == BSY && !bench.cd.irq());
    bench.wait(0.2);
    assert!(bench.read(0) == STATUS && bench.cd.irq());
    assert_eq!(bench.finish(), 0);
}

#[test]
fn fader() {
    let mut bench = Bench::new();
    for command in play(1, 1) {
        bench.ask(&command);
    }
    let full = bench.level(0.1)[0];
    for (val, seconds) in [(0x08, 3.0), (0x0C, 1.25)] {
        bench.write(0xF, val);
        bench.wait(seconds - 0.05);
        let half = bench.level(0.1)[0] / full;
        assert!((half - 0.5).abs() < 0.02, "{half}");
        bench.wait(seconds);
        assert_eq!(bench.level(0.1)[0], 0.0);
        bench.write(0xF, 0);
        assert!((bench.level(0.1)[0] / full - 1.0).abs() < 0.02);
    }
    // The other sound fades, not this one.
    bench.write(0xF, 0x0E);
    bench.wait(2.5);
    assert!((bench.level(0.1)[0] / full - 1.0).abs() < 0.02);
}

#[test]
fn the_drive_writes_to_the_ram_for_sound() {
    let mut bench = Bench::new();
    bench.write(8, 0);
    bench.write(9, 0x20);
    bench.write(0xD, 3);
    bench.write(0xD, 0);
    assert_eq!(bench.send(&Bench::read_command(1, 2)), DATA_IN);
    bench.write(0xB, 1);
    bench.wait(0.05);
    assert_eq!(bench.phase(), STATUS);
    assert_eq!(bench.read(0xB), 0);
    assert_eq!(bench.finish(), 0);
    bench.write(9, 0x28);
    bench.write(0xD, 0xC);
    bench.write(0xD, 0);
    bench.read(0xA);
    let copy: Vec<u8> = PROGRAM.iter().map(|_| bench.read(0xA)).collect();
    assert_eq!(copy, PROGRAM);
}

#[test]
fn a_program_can_hear_the_disc() {
    let mut bench = Bench::new();
    for command in play(1, 1) {
        bench.ask(&command);
    }
    let (mut left, mut right) = (0, 0);
    for _ in 0..500 {
        bench.wait(0.0001);
        let is_right = bench.read(3) & SIDE != 0;
        let val = i16::from_le_bytes([bench.read(5), bench.read(6)]);
        let side = if is_right { &mut left } else { &mut right };
        *side = val.max(*side);
    }
    assert!(left > 15_000 && right > 15_000, "{left} {right}");
}

#[test]
fn memory() {
    for (memory, has_super, has_arcade) in [
        (CdMemory::CdRom, false, false),
        (CdMemory::SuperCdRom, true, false),
        (CdMemory::ArcadeCard, true, true),
    ] {
        let mut cd = CdUnit::new(memory, None, 0);
        assert_eq!(cd.read(0xC1, 0) == 0xAA, has_super);
        assert_eq!(cd.read(0x2FF, 0) == 0x51, has_arcade);
        cd.write_card(0x68 << 13, 5);
        assert_eq!(cd.read_card(0x68 << 13), has_super.then_some(5));
        cd.write_card(0x40 << 13, 6);
        assert_eq!(cd.read_card(0x40 << 13), has_arcade.then_some(6));
        assert_eq!(cd.read_card(0x20 << 13), None);
        cd.write_ram(0x87 << 13, 7);
        assert_eq!(cd.read_ram(0x87 << 13), 7);
    }
}
