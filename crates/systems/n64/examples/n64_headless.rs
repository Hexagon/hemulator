//! Headless N64 runner: runs a ROM for N frames and writes the final frame as PPM.
//! Usage: n64_headless <rom> <frames> <out.ppm>
use emu_core::System;
use emu_n64::N64System;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = std::fs::read(&args[1]).expect("read rom");
    let frames: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(60);
    let out = args.get(3).cloned().unwrap_or_else(|| "out.ppm".into());
    let mut sys = N64System::new_for_test();
    sys.mount("Cartridge", &rom).expect("mount");
    // N64_SHARP=2|4: show the picture in that resolution.
    if let Ok(scale) = std::env::var("N64_SHARP") {
        let value = match scale.as_str() {
            "4" => "Quadruple",
            _ => "Double",
        };
        let gpu = emu_gpu::Gpu::open(emu_gpu::Kind::Real)
            .or_else(|_| emu_gpu::Gpu::open(emu_gpu::Kind::Any))
            .expect("graphics card");
        eprintln!("{}", gpu.name());
        sys.set_graphics_card(gpu);
        sys.set_machine_option("resolution", value)
            .expect("resolution");
    }
    let t = std::time::Instant::now();
    let mut frame = None;
    let trace = std::env::var("N64_PC").is_ok();
    let wav = std::env::var("N64_WAV").ok();
    let mut audio: Vec<i16> = Vec::new();
    let snap: Option<u32> = std::env::var("N64_SNAP")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&n| n > 0);
    // N64_PICTURES: print a hash of all pictures together.
    let mut pictures = std::env::var("N64_PICTURES").map(|_| DefaultHasher::new());
    // N64_FRAME_HASHES: individual field hashes (including dimensions), for
    // locating the first visual regression instead of comparing only a final hash.
    let frame_hashes = std::env::var_os("N64_FRAME_HASHES").is_some();
    // N64_INPUT="<from>-<to>:<buttons>[;...]": hold controller 1 buttons for
    // a frame range. Buttons: A B Z S(tart) U D L R (d-pad) l r (triggers)
    // cu cd cl cr (C buttons) x+NN / x-NN / y+NN / y-NN (stick).
    let input: Vec<(u32, u32, String)> = std::env::var("N64_INPUT")
        .ok()
        .map(|v| {
            v.split(';')
                .filter_map(|e| {
                    let (range, btn) = e.split_once(':')?;
                    let (a, b) = range.split_once('-')?;
                    Some((a.parse().ok()?, b.parse().ok()?, btn.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    // N64_STATE=<n>[,<n>...]: before these frames, save the state, start a new
    // machine and load it there. Nothing in the output may change.
    let reload: Vec<u32> = std::env::var("N64_STATE")
        .map(|v| v.split(',').filter_map(|n| n.parse().ok()).collect())
        .unwrap_or_default();
    // N64_STATE_OUT=<n>:<path>: write the state before frame n to a file.
    // N64_STATE_IN=<path>: start from such a file instead of a cold start.
    let state_out = std::env::var("N64_STATE_OUT").ok().and_then(|v| {
        let (n, path) = v.split_once(':')?;
        Some((n.parse::<u32>().ok()?, path.to_string()))
    });
    if let Ok(path) = std::env::var("N64_STATE_IN") {
        let text = std::fs::read_to_string(path).expect("read state");
        let state = serde_json::from_str(&text).expect("state text");
        sys.load_state(&state).expect("load state");
    }
    // N64_PEEK=<hex address>[,...]: print these RDRAM words before each frame.
    let peek: Vec<usize> = std::env::var("N64_PEEK")
        .map(|v| {
            v.split(',')
                .filter_map(|a| usize::from_str_radix(a, 16).ok())
                .map(|a| a & 0x7F_FFFC)
                .collect()
        })
        .unwrap_or_default();
    let fps_every: Option<u32> = std::env::var("N64_FPS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&n| n > 0);
    let mut window_start = std::time::Instant::now();
    let mut longest = std::time::Duration::ZERO;
    let mut window_times = [std::time::Duration::ZERO; 3];
    for i in 0..frames {
        let frame_start = std::time::Instant::now();
        if !peek.is_empty() {
            let ram = sys.rdram();
            let words: Vec<String> = peek
                .iter()
                .filter_map(|&a| ram.get(a..a + 4))
                .map(|w| format!("{:02X}{:02X}{:02X}{:02X}", w[0], w[1], w[2], w[3]))
                .collect();
            eprintln!("frame {i} {}", words.join(" "));
        }
        if let Some((_, path)) = state_out.as_ref().filter(|(n, _)| *n == i) {
            std::fs::write(path, sys.save_state().to_string()).expect("write state");
        }
        if reload.contains(&i) {
            let t = std::time::Instant::now();
            let text = sys.save_state().to_string();
            sys = N64System::new_for_test();
            sys.mount("Cartridge", &rom).expect("mount");
            let state = serde_json::from_str(&text).expect("state text");
            sys.load_state(&state).expect("load state");
            eprintln!(
                "frame {}: state of {} KB saved and loaded in {:.0?}",
                i,
                text.len() / 1024,
                t.elapsed()
            );
        }
        let mut st = emu_n64::ControllerState::default();
        for (a, b, btns) in &input {
            if (*a..=*b).contains(&i) {
                for t in btns.split(',') {
                    let bt = &mut st.buttons;
                    match t {
                        "A" => bt.a = true,
                        "B" => bt.b = true,
                        "Z" => bt.z = true,
                        "S" => bt.start = true,
                        "U" => bt.d_up = true,
                        "D" => bt.d_down = true,
                        "L" => bt.d_left = true,
                        "R" => bt.d_right = true,
                        "l" => bt.l = true,
                        "r" => bt.r = true,
                        "cu" => bt.c_up = true,
                        "cd" => bt.c_down = true,
                        "cl" => bt.c_left = true,
                        "cr" => bt.c_right = true,
                        _ if t.starts_with('x') => st.stick_x = t[1..].parse().unwrap_or(0),
                        _ if t.starts_with('y') => st.stick_y = t[1..].parse().unwrap_or(0),
                        _ => {}
                    }
                }
            }
        }
        sys.set_controller1(st);
        if trace
            && i % std::env::var("N64_PC")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(30)
                == 0
        {
            let vi = sys.get_vi_inspector_data();
            let d = sys.get_debug_info();
            eprintln!("frame {} pc={:016X} vi_origin={:08X} vi_status={:08X} rsp={} rsp_pc={:03X} rdp={:03X}", i, d.pc, vi.origin, vi.status, d.rsp_state, d.rsp_pc, d.rdp_status);
        }
        let f = sys.step_frame().expect("step");
        // N64_WAV=<path>: record the AI output (44.1 kHz stereo).
        if wav.is_some() {
            audio.extend(sys.get_audio_samples(735));
        }
        print!("{}", sys.take_debug_output());
        // N64_SNAP=<n>: also write every n-th frame as <out>.<frame>.ppm.
        if let Some(n) = snap {
            if (i + 1) % n == 0 {
                write_ppm(&format!("{}.{:05}.ppm", out, i + 1), &f);
            }
        }
        if let Ok(hasher) = &mut pictures {
            f.pixels.hash(hasher);
        }
        if frame_hashes {
            let mut hash = DefaultHasher::new();
            (f.width, f.height, &f.pixels).hash(&mut hash);
            eprintln!("field {i}: {:016x}", hash.finish());
        }
        frame = Some(f);
        longest = longest.max(frame_start.elapsed());
        // N64_FPS=<n>: print the speed of every n frames (find slow scenes).
        if let Some(n) = fps_every.filter(|&n| (i + 1) % n == 0) {
            let now = std::time::Instant::now();
            eprintln!(
                "frames {}-{}: {:.1} fps, longest {:.0?}",
                i + 1 - n,
                i,
                n as f64 / (now - window_start).as_secs_f64(),
                std::mem::take(&mut longest)
            );
            {
                let times = sys.sharp_times();
                let [draws, card, picture] = std::array::from_fn(|i| {
                    (times[i] - window_times[i]).as_secs_f64() * 1000.0 / n as f64
                });
                eprintln!("  draws {draws:.2} ms, card {card:.2} ms, picture {picture:.2} ms");
                window_times = times;
            }
            window_start = now;
        }
    }
    let el = t.elapsed();
    eprintln!(
        "{} frames in {:.2?} ({:.1} fps)",
        frames,
        el,
        frames as f64 / el.as_secs_f64()
    );
    if let Ok(hasher) = pictures {
        eprintln!("picture hash {:016x}", hasher.finish());
    }
    // N64_HASH: print an FNV-1a hash of RDRAM (compare RDP configurations).
    if std::env::var("N64_HASH").is_ok() {
        let h = sys.rdram().iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
            (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
        });
        eprintln!("rdram hash {:016x} (rdp threads {})", h, sys.rdp_threads());
        let h = audio.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &s| {
            (h ^ s as u16 as u64).wrapping_mul(0x100_0000_01b3)
        });
        eprintln!("audio hash {:016x} ({} samples)", h, audio.len());
    }
    // N64_DIS=<hex address>,<count>: disassemble code at a (mapped) address.
    if let Some((addr, count)) = std::env::var("N64_DIS").ok().and_then(|v| {
        let (a, n) = v.split_once(',')?;
        Some((u32::from_str_radix(a, 16).ok()?, n.parse::<usize>().ok()?))
    }) {
        if let Some(d) = sys.debugger() {
            for i in d.disassemble_range(addr, count) {
                eprintln!("{:08X}: {}", i.address, i.mnemonic);
            }
        }
    }
    if std::env::var("N64_VI").is_ok() {
        let vi = sys.get_vi_inspector_data();
        eprintln!(
            "VI status={:08X} origin={:08X} width={} h_start={:08X} v_start={:08X} x_scale={:08X} y_scale={:08X}",
            vi.status, vi.origin, vi.width, vi.h_start, vi.v_start, vi.x_scale, vi.y_scale
        );
    }
    // N64_FB=<path>[:height]: dump the VI framebuffer straight from RDRAM
    // (no VI scaling), decoded per VI_STATUS pixel size.
    if let Ok(spec) = std::env::var("N64_FB") {
        let (path, h) = match spec.split_once(':') {
            Some((p, h)) => (p.to_string(), h.parse().unwrap_or(240)),
            None => (spec, 240usize),
        };
        let vi = sys.get_vi_inspector_data();
        let ram = sys.rdram();
        let w = vi.width as usize;
        let bpp32 = vi.status & 3 == 3;
        let base = (vi.origin & 0xFF_FFFF) as usize;
        let mut buf = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let px = if bpp32 {
                    let o = (base + (y * w + x) * 4) & (ram.len() - 1);
                    [ram[o], ram[o + 1], ram[o + 2]]
                } else {
                    let o = (base + (y * w + x) * 2) & (ram.len() - 1);
                    let v = u16::from_be_bytes([ram[o], ram[o + 1]]);
                    let c = |s: u16| {
                        let c = ((v >> s) & 31) as u8;
                        (c << 3) | (c >> 2)
                    };
                    [c(11), c(6), c(1)]
                };
                buf.extend_from_slice(&px);
            }
        }
        let mut file = std::fs::File::create(&path).unwrap();
        write!(file, "P6\n{} {}\n255\n", w, h).unwrap();
        file.write_all(&buf).unwrap();
    }
    write_ppm(&out, &frame.unwrap());
    if let Some(path) = wav {
        write_wav(&path, &audio);
    }
}

fn write_wav(path: &str, samples: &[i16]) {
    let mut f = std::fs::File::create(path).unwrap();
    let data_len = (samples.len() * 2) as u32;
    f.write_all(b"RIFF").unwrap();
    f.write_all(&(36 + data_len).to_le_bytes()).unwrap();
    f.write_all(b"WAVEfmt ").unwrap();
    f.write_all(&16u32.to_le_bytes()).unwrap();
    f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
    f.write_all(&2u16.to_le_bytes()).unwrap(); // stereo
    f.write_all(&44_100u32.to_le_bytes()).unwrap();
    f.write_all(&(44_100u32 * 4).to_le_bytes()).unwrap();
    f.write_all(&4u16.to_le_bytes()).unwrap();
    f.write_all(&16u16.to_le_bytes()).unwrap();
    f.write_all(b"data").unwrap();
    f.write_all(&data_len.to_le_bytes()).unwrap();
    for s in samples {
        f.write_all(&s.to_le_bytes()).unwrap();
    }
}

fn write_ppm(path: &str, f: &emu_core::types::Frame) {
    let mut file = std::fs::File::create(path).unwrap();
    write!(file, "P6\n{} {}\n255\n", f.width, f.height).unwrap();
    let mut buf = Vec::with_capacity(f.pixels.len() * 3);
    for p in &f.pixels {
        buf.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
    }
    file.write_all(&buf).unwrap();
}
