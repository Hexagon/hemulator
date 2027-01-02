//! Versioned snapshots of the DS. ROM, generated BIOS, derived mappings,
//! debugger configuration and host save-file bookkeeping are not serialized.
use crate::{arm7::Arm7Bus, arm9::Arm9Bus, gpu, NdsSystem, Stop, ARM7_CYCLES_PER_FRAME, LINES};
use emu_core::{cpu_arm7tdmi::CpuState, disk_storage::content_hash, serde_state::Blob};
use serde::{de::Error as _, Deserialize, Serialize};
use serde_json::{Error, Value};

const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Machine<A9, A7, Screens, Picture> {
    arm9: CpuState,
    arm7: CpuState,
    bus9: A9,
    bus7: A7,
    screens: Screens,
    picture3d: Picture,
    stop: Option<Stop>,
}

#[derive(Serialize)]
struct Pixels<'a>(#[serde(with = "emu_core::serde_state::blob")] &'a [u32]);

/// The fingerprint identifies the mounted ROM without including its contents.
fn cartridge_id(nds: &NdsSystem) -> Option<(usize, u64)> {
    nds.cartridge
        .as_ref()
        .map(|rom| (rom.len(), content_hash(rom)))
}

fn checksum(payload: &Value) -> Result<u64, Error> {
    Ok(content_hash(&serde_json::to_vec(payload)?))
}

pub fn save(nds: &NdsSystem) -> Result<Value, Error> {
    let payload = nds.arm9.memory.gpu3d.with_saved_picture(|picture| {
        serde_json::to_value(Machine {
            arm9: nds.arm9.get_state(),
            arm7: nds.arm7.get_state(),
            bus9: &nds.arm9.memory,
            bus7: &nds.arm7.memory,
            screens: [Pixels(&nds.screens[0]), Pixels(&nds.screens[1])],
            picture3d: Pixels(picture),
            stop: nds.stop,
        })
    })?;
    Ok(serde_json::json!({
        "system": "nds",
        "version": VERSION,
        "cartridge": cartridge_id(nds),
        "state_checksum": checksum(&payload)?,
        "machine": payload,
    }))
}

type Decoded = Machine<Arm9Bus, Arm7Bus, [Blob<u32>; 2], Blob<u32>>;

fn cpu_valid(cpu: &CpuState) -> bool {
    // DS buses do not distinguish sequential and non-sequential wait states.
    // ARMv5TE is a property of the ARM9 bus; CPSR contains the Q flag.
    cpu.pipeline.is_some()
        && matches!(
            cpu.cpsr & 0x1F,
            0x10 | 0x11 | 0x12 | 0x13 | 0x17 | 0x1B | 0x1F
        )
        && cpu.cycles < u64::MAX - ARM7_CYCLES_PER_FRAME * 4
}

// The shared RTC already has its own serde representation. The DS uses
// the S-35180 model, and a serial byte can never be more than seven bits in.
fn rtc_valid(rtc: &Value) -> bool {
    rtc["model"] == "S35180"
        && rtc["count"].as_u64().is_some_and(|count| count < 8)
        && rtc["bytes"]
            .as_array()
            .is_some_and(|bytes| bytes.len() <= 7)
        && rtc["step"]
            .get("Write")
            .is_none_or(|reg| reg.as_u64().is_some_and(|reg| reg < 8))
}

pub fn load(nds: &mut NdsSystem, state: &Value) -> Result<(), Error> {
    if state["system"] != "nds" || state["version"] != VERSION {
        return Err(Error::custom(format!(
            "not a DS save state of version {VERSION}"
        )));
    }
    if state.get("cartridge") != Some(&serde_json::to_value(cartridge_id(nds))?) {
        return Err(Error::custom("the save state belongs to another cartridge"));
    }
    let payload = &state["machine"];
    if state["state_checksum"].as_u64() != Some(checksum(payload)?) {
        return Err(Error::custom("the save state checksum does not match"));
    }

    // Decode and prepare every component before touching the running machine.
    let mut decoded = Decoded::deserialize(payload)?;
    let pixels = gpu::WIDTH * gpu::HEIGHT;
    let valid_stop = decoded.stop.is_none_or(|stop| {
        stop.line < LINES
            && stop.left > 0
            && stop.left <= ARM7_CYCLES_PER_FRAME / u64::from(LINES)
            && stop.cpu <= crate::io::ARM7
            && stop.end < u64::MAX - ARM7_CYCLES_PER_FRAME * 4
            && stop.line == decoded.bus9.shared.vcount
    });
    if !rtc_valid(&payload["bus9"]["io"]["rtc"])
        || !rtc_valid(&payload["bus7"]["io"]["rtc"])
        || !cpu_valid(&decoded.arm9)
        || !cpu_valid(&decoded.arm7)
        || !valid_stop
        || decoded
            .screens
            .iter()
            .any(|screen| screen.0.len() != pixels)
        || decoded.picture3d.0.len() != pixels
        || !decoded.bus9.prepare_state()
        || !decoded.bus7.prepare_state()
        || !decoded
            .bus9
            .shared
            .card
            .prepare_state(nds.cartridge.clone())
    {
        return Err(Error::custom("the DS state is damaged"));
    }
    decoded.bus9.gpu3d.picture = decoded.picture3d.0;

    // Join the old worker only once the load is known to succeed. Its output
    // must not arrive after the restored one. Keep the mounted save file's
    // baseline, so a restored chip that differs is flushed as a change.
    nds.arm9.memory.gpu3d.finish();
    decoded
        .bus9
        .shared
        .backup
        .keep_save_file(&mut nds.arm9.memory.shared.backup);
    nds.arm9.memory = decoded.bus9;
    nds.arm7.memory = decoded.bus7;
    nds.arm9.set_state(&decoded.arm9);
    nds.arm7.set_state(&decoded.arm7);
    nds.screens = decoded.screens.map(|screen| screen.0);
    nds.stop = decoded.stop;
    for debug in &mut nds.debug {
        debug.breakpoints.forget_stop();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{io, tests::cartridge, CARTRIDGE, SAVE_RAM};
    use emu_core::{cpu_arm7tdmi::MemoryArm7, state_check::check_save_state, System};

    /// Both CPUs execute original test programs: ARM9 changes the backdrop
    /// and ARM7 counts in its own work RAM.
    fn machine() -> NdsSystem {
        let arm9 = [
            0xE3A0_1405, // MOV R1, #0x05000000
            0xE280_0001, // ADD R0, R0, #1
            0xE1C1_00B0, // STRH R0, [R1]
            0xEAFF_FFFC, // B loop
        ];
        let arm7 = [
            0xE3A0_1403, // MOV R1, #0x03000000
            0xE281_1502, // ADD R1, R1, #0x00800000
            0xE280_0001, // ADD R0, R0, #1
            0xE581_0000, // STR R0, [R1]
            0xEAFF_FFFC, // B loop
        ];
        let mut nds = NdsSystem::new();
        nds.mount(CARTRIDGE, &cartridge(&arm9, &arm7)).unwrap();
        nds.mount(SAVE_RAM, &[0xFF; 512]).unwrap();
        nds
    }

    /// Leave repeating HBlank DMA, an IPC message and cascade timers running;
    /// a held save and firmware SPI transaction; a partially read cartridge
    /// block and an ADPCM channel with a nonzero loop point.
    fn start_devices(nds: &mut NdsSystem) {
        let bus = &mut nds.arm9.memory;
        bus.write_word(0x0400_0000, 0x1_0000); // normal display, backdrop
        bus.write_word(0x0400_1000, 0x1_0000);
        bus.write_byte(0x0400_0240, 0x80);
        bus.write_word(0x0000_1000, 0x1357_9BDF); // ITCM
        bus.write_word(0x0300_0010, 0x2468_ACE0); // DTCM
        for i in 0..256 {
            bus.write_word(0x0201_0000 + i * 4, i.wrapping_mul(0x4321_9876));
        }
        bus.write_word(0x0400_00B0, 0x0201_0000);
        bus.write_word(0x0400_00B4, 0x0680_0000);
        bus.write_word(0x0400_00B8, 0x9600_0001); // repeat, HBlank, words
        bus.write_word(0x0400_0100, 0x00C1_FFFE);
        bus.write_word(0x0400_0104, 0x00C4_FFF0);
        bus.write_halfword(0x0400_0184, 0x8000);
        bus.write_word(0x0400_0188, 0x1234_5678);
        bus.shared.card.write_control(0x8100_0000, [0x00; 8]);
        bus.shared.card.read_data();

        let backup = &mut bus.shared.backup;
        backup.transfer(0x06, 0xA000); // write enable
        for byte in [0x02, 0x20, 0x42] {
            backup.transfer(byte, 0xA040);
        }
        let spi = &mut bus.shared.spi;
        for byte in [0x03, 0x00, 0x00] {
            spi.transfer(byte, 0x8900); // firmware, hold
        }

        // ADPCM header followed by sample nibbles, then a short looping stream
        bus.write_word(0x0201_1000, 0x0020_0100);
        bus.write_word(0x0201_1004, 0x1234_789A);
        bus.write_word(0x0201_1008, 0xABCD_0123);
        nds.swap_shared();
        let bus = &mut nds.arm7.memory;
        bus.write_word(0x0400_0500, 0x807F);
        bus.write_word(0x0400_0404, 0x0201_1000);
        bus.write_word(0x0400_0408, 0x0001_F000);
        bus.write_word(0x0400_040C, 2);
        bus.write_word(0x0400_0400, 0xC840_007F);
        // Enable the receiver after the send to keep the IPC word pending.
        bus.write_halfword(0x0400_0184, 0x8400);
        nds.swap_shared();
    }

    fn step(nds: &mut NdsSystem, frame: usize) -> Vec<i16> {
        nds.set_buttons(frame as u16 & 3, frame & 4 != 0, false);
        nds.set_pen(Some([0.3, 0.8]));
        if frame == 0 {
            let shared = &mut nds.arm9.memory.shared;
            shared.backup.transfer(0x73, 0xA000); // finish held write
            shared.spi.transfer(0x20, 0x8900); // finish firmware address
        }
        // Exercise the in-progress transfer in both machines.
        nds.arm9.memory.shared.card.read_data();
        nds.arm9.memory.shared.spi.transfer(0, 0x8900);
        nds.get_audio_samples(735)
    }

    #[test]
    fn continues_2d_audio_dma_and_serial_transfers() {
        let mut original = machine();
        start_devices(&mut original);
        original.step_frame().unwrap();
        assert!(original.arm9.memory.shared.card.data_ready());
        assert!(original.get_audio_samples(256).iter().any(|&v| v != 0));
        assert_ne!(original.screen(false)[0], original.screen(false)[256]);
        let mut other = machine();
        other.step_frame().unwrap();
        check_save_state(&mut original, &mut other, 12, step).unwrap();
    }

    /// A large square starts the worker; another polygon, matrix stack and a
    /// partially written VTX_16 remain in the geometry engine.
    fn square(nds: &mut NdsSystem, color: u32) {
        let bus = &mut nds.arm9.memory;
        bus.write_word(0x0400_0000, 0x1_0108); // BG0 is 3D
        bus.write_word(0x0400_0350, 31 << 16);
        bus.write_word(0x0400_0354, 0x7FFF);
        let gpu = &mut bus.gpu3d;
        gpu.write(0x4A4, 0x1F_00C0);
        gpu.write(0x500, 1);
        gpu.write(0x480, color);
        for (x, y) in [
            (-3900i16, -3900i16),
            (3900, -3900),
            (3900, 3900),
            (-3900, 3900),
        ] {
            gpu.write(0x48C, u32::from(x as u16) | u32::from(y as u16) << 16);
            gpu.write(0x48C, 0);
        }
        gpu.write(0x540, 0);
    }

    fn start_3d(nds: &mut NdsSystem) {
        start_devices(nds);
        square(nds, 0x001F);
        nds.step_frame().unwrap();
        let gpu = &mut nds.arm9.memory.gpu3d;
        assert!(
            gpu.drawing_pending(),
            "must save before the worker result is consumed"
        );
        gpu.write(0x440, 2); // matrix mode position/vector
        gpu.write(0x444, 0); // push
        gpu.write(0x500, 0); // triangle
        gpu.write(0x480, 0x03E0);
        for (x, y) in [(-0x800i16, -0x800i16), (0x800, -0x800), (0, 0x800)] {
            gpu.write(0x48C, u32::from(x as u16) | u32::from(y as u16) << 16);
            gpu.write(0x48C, 0);
        }
        assert_eq!(gpu.read(0x604).unwrap() & 0xFFFF, 1);
        gpu.write(0x48C, 0x0800_0800); // first half of a vertex
        gpu.write(0x400, 0x1B); // packed matrix scale: three parameters
        gpu.write(0x400, 4096); // only one has arrived
        assert!(gpu.read(0x600).unwrap() & (31 << 8) != 0);
    }

    fn step_3d(nds: &mut NdsSystem, frame: usize) -> Vec<i16> {
        if frame == 0 {
            let gpu = &mut nds.arm9.memory.gpu3d;
            gpu.write(0x48C, 0);
            gpu.write(0x400, 4096);
            gpu.write(0x400, 4096);
            gpu.write(0x448, 1); // pop the saved matrix
        }
        square(nds, ((frame as u32 & 31) << 5) | 31);
        step(nds, frame)
    }

    #[test]
    fn continues_3d_including_unconsumed_worker_picture() {
        let mut original = machine();
        start_3d(&mut original);
        let mut other = machine();
        start_3d(&mut other); // old worker must also finish on load
        assert!(other.arm9.memory.gpu3d.drawing_pending());
        check_save_state(&mut original, &mut other, 12, step_3d).unwrap();
        assert!(
            original.screen(false).contains(&0xFFFF_5200)
                || original
                    .screen(false)
                    .iter()
                    .any(|&p| p & 0x00FF_00FF == 0x00FF_0000)
        );
    }

    #[test]
    fn saving_does_not_change_the_running_machine() {
        let mut original = machine();
        let mut untouched = machine();
        start_3d(&mut original);
        start_3d(&mut untouched);
        let before = original.draw().pixels;
        let saved = original.save_state();
        assert_eq!(before, original.draw().pixels);
        assert!(original.arm9.memory.gpu3d.drawing_pending());
        assert!(untouched.arm9.memory.gpu3d.drawing_pending());
        for frame in 0..4 {
            assert_eq!(
                step_3d(&mut original, frame),
                step_3d(&mut untouched, frame)
            );
            assert_eq!(
                original.step_frame().unwrap().pixels,
                untouched.step_frame().unwrap().pixels
            );
        }
        assert_eq!(original.save_state(), untouched.save_state());
        assert_ne!(original.save_state(), saved);
    }

    #[test]
    fn resumes_in_the_middle_of_a_frame_without_loading_breakpoints() {
        let mut original = machine();
        start_devices(&mut original);
        original
            .breakpoint_manager_mut(io::ARM9)
            .add_execute(0x0200_4008);
        original.step_frame().unwrap();
        assert!(original.stop.is_some());
        // Remove the test's breakpoint, not the machine's saved scheduler stop.
        original.breakpoint_manager_mut(io::ARM9).clear();
        let mut other = machine();
        other
            .breakpoint_manager_mut(io::ARM7)
            .add_execute(0xF000_0000);
        check_save_state(&mut original, &mut other, 4, step).unwrap();
        assert!(other.get_breakpoint_manager(io::ARM7).is_armed());
        assert!(!original.get_breakpoint_manager(io::ARM7).is_armed());
    }

    #[test]
    fn bad_states_are_atomic_and_save_file_baseline_is_kept() {
        let mut original = machine();
        start_3d(&mut original);
        let before = original.save_state();
        assert!(original.supports_save_states());
        let mut version = before.clone();
        version["version"] = 2.into();
        let mut system = before.clone();
        system["system"] = "gba".into();
        let mut corrupt = before.clone();
        corrupt["machine"]["bus9"]["shared"]["main_ram"] = "z:AwA=".into();
        // Even a recalculated checksum cannot hide an invalid memory size.
        let mut damaged = corrupt.clone();
        damaged["state_checksum"] = checksum(&damaged["machine"]).unwrap().into();
        let mut other = machine();
        other
            .mount(CARTRIDGE, &cartridge(&[0xEAFF_FFFE], &[0xEAFF_FFFE]))
            .unwrap();
        for bad in [
            Value::Null,
            version,
            system,
            corrupt,
            damaged,
            other.save_state(),
        ] {
            assert!(original.load_state(&bad).is_err());
            assert_eq!(original.save_state(), before);
            assert!(original.arm9.memory.gpu3d.drawing_pending());
        }
        // The snapshot includes the chip, but never changes which file is mounted.
        original.mark_media_saved(SAVE_RAM);
        original.arm9.memory.shared.backup.transfer(0x73, 0xA000);
        original.mark_media_saved(SAVE_RAM);
        original.load_state(&before).unwrap();
        assert!(original.is_mounted(SAVE_RAM));
        assert!(original.modified_media(SAVE_RAM).is_some());
        assert_eq!(original.save_state(), before);
        assert!(!original.arm9.memory.gpu3d.drawing_pending());
    }
}
