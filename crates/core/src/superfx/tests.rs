use super::registers::sfr;
use super::*;

const STOP: u8 = 0x00;
const NOP: u8 = 0x01;

/// Build a 32 KB LoROM image with `program` at $00:8000.
fn rom_with(program: &[u8]) -> Vec<u8> {
    let mut rom = vec![0u8; 0x8000];
    rom[..program.len()].copy_from_slice(program);
    rom
}

/// Start the GSU at $00:8000 the way a game does and run it to STOP.
fn run_program(program: &[u8]) -> SuperFx {
    let mut sfx = SuperFx::new(GsuRevision::Gsu1, rom_with(program), 0x10000);
    start(&mut sfx, 0x80);
    run_to_stop(&mut sfx);
    sfx
}

fn start(sfx: &mut SuperFx, cfgr: u8) {
    sfx.write(0x3039, 1); // 21 MHz
    sfx.write(0x3037, cfgr);
    sfx.write(0x303A, 0x18); // RON | RAN, 2bpp, 128 lines
    sfx.write(0x301E, 0x00);
    sfx.write(0x301F, 0x80); // R15 = $8000, GO
}

fn run_to_stop(sfx: &mut SuperFx) {
    for _ in 0..10_000 {
        if !sfx.running() {
            return;
        }
        sfx.run(100);
    }
    panic!("GSU did not stop");
}

fn r(sfx: &SuperFx, n: usize) -> u16 {
    sfx.registers().r[n]
}

fn flags(sfx: &SuperFx) -> (bool, bool, bool, bool) {
    let regs = sfx.registers();
    (
        regs.flag(sfr::OV),
        regs.flag(sfr::S),
        regs.flag(sfr::CY),
        regs.flag(sfr::Z),
    )
}

#[test]
fn add_sets_flags() {
    // iwt r1,#$7FFF ; iwt r0,#$8001 ; with r1 ; add r0
    let sfx = run_program(&[0xF1, 0xFF, 0x7F, 0xF0, 0x01, 0x80, 0x21, 0x50, STOP, NOP]);
    assert_eq!(r(&sfx, 1), 0x0000);
    assert_eq!(flags(&sfx), (false, false, true, true));

    // iwt r0,#$7FFF ; iwt r1,#$7FFF ; add r1
    let sfx = run_program(&[0xF0, 0xFF, 0x7F, 0xF1, 0xFF, 0x7F, 0x51, STOP, NOP]);
    assert_eq!(r(&sfx, 0), 0xFFFE);
    assert_eq!(flags(&sfx), (true, true, false, false));
}

#[test]
fn sub_and_cmp() {
    // iwt r0,#5 ; ibt r1,#7 ; sub r1 -> -2, borrow (CY=0)
    let sfx = run_program(&[0xF0, 0x05, 0x00, 0xA1, 0x07, 0x61, STOP, NOP]);
    assert_eq!(r(&sfx, 0), 0xFFFE);
    assert_eq!(flags(&sfx), (false, true, false, false));

    // cmp leaves R0 alone: ibt r0,#7 ; ibt r1,#7 ; alt3 ; sub r1 (=cmp r1)
    let sfx = run_program(&[0xA0, 0x07, 0xA1, 0x07, 0x3F, 0x61, STOP, NOP]);
    assert_eq!(r(&sfx, 0), 7);
    assert_eq!(flags(&sfx), (false, false, true, true));
}

#[test]
fn branch_executes_delay_slot() {
    // ibt r0,#1 ; bra $8006 ; inc r0 (delay slot) ; inc r0 (skipped) ; stop ; nop
    // The displacement is relative to the byte after the branch instruction.
    let sfx = run_program(&[0xA0, 0x01, 0x05, 0x02, 0xD0, 0xD0, STOP, NOP]);
    assert_eq!(r(&sfx, 0), 2);
}

#[test]
fn loop_counts_r12_and_runs_delay_slot() {
    // ibt r12,#4 ; sub r0 ; move r13,r15 ; loop ; inc r0 ; stop ; nop
    let sfx = run_program(&[0xAC, 0x04, 0x60, 0x2F, 0x1D, 0x3C, 0xD0, STOP, NOP]);
    assert_eq!(r(&sfx, 12), 0);
    assert_eq!(r(&sfx, 0), 4);
}

#[test]
fn link_and_jmp_return() {
    // $8000: link #4        -> r11 = $8005
    // $8001: iwt r15,#$8008 (call)
    // $8004: nop            (delay slot)
    // $8005: stop ; nop     (return lands here)
    // $8008: ibt r0,#$42 ; jmp r11 ; nop
    let sfx = run_program(&[
        0x94, 0xFF, 0x08, 0x80, NOP, STOP, NOP, NOP, 0xA0, 0x42, 0x9B, NOP,
    ]);
    assert_eq!(r(&sfx, 0), 0x42);
    assert_eq!(r(&sfx, 11), 0x8005);
}

#[test]
fn ram_store_load_and_sbk() {
    // iwt r0,#$1234 ; iwt r1,#$0100 ; stw (r1) ; to r2 ; ldw (r1)
    // iwt r0,#$5678 ; sbk ; stop
    let sfx = run_program(&[
        0xF0, 0x34, 0x12, 0xF1, 0x00, 0x01, 0x31, 0x12, 0x41, 0xF0, 0x78, 0x56, 0x90, STOP, NOP,
    ]);
    assert_eq!(r(&sfx, 2), 0x1234);
    assert_eq!(&sfx.ram()[0x100..0x102], &[0x78, 0x56]);
}

#[test]
fn lms_sms_use_word_addresses() {
    // iwt r3,#$BEEF ; alt2 ; sms ($10),r3 ; alt1 ; lms r4,($10)
    let sfx = run_program(&[
        0xF3, 0xEF, 0xBE, 0x3E, 0xA3, 0x08, 0x3D, 0xA4, 0x08, STOP, NOP,
    ]);
    assert_eq!(&sfx.ram()[0x10..0x12], &[0xEF, 0xBE]);
    assert_eq!(r(&sfx, 4), 0xBEEF);
}

#[test]
fn getb_reads_rom_buffer_at_r14() {
    // iwt r14,#$8010 ; getb ; stop ; nop ... data $AB at $8010
    let mut program = vec![0xFE, 0x10, 0x80, 0xEF, STOP, NOP];
    program.resize(0x11, 0);
    program[0x10] = 0xAB;
    let sfx = run_program(&program);
    assert_eq!(r(&sfx, 0), 0x00AB);
    assert!(!sfx.registers().flag(sfr::R));
}

#[test]
fn multiply_variants() {
    // ibt r0,#-2 ; ibt r1,#3 ; mult r1 -> -6
    let sfx = run_program(&[0xA0, 0xFE, 0xA1, 0x03, 0x81, STOP, NOP]);
    assert_eq!(r(&sfx, 0), 0xFFFA);
    // ibt r0,#-2 ; ibt r1,#3 ; alt1 ; umult r1 -> 254 * 3
    let sfx = run_program(&[0xA0, 0xFE, 0xA1, 0x03, 0x3D, 0x81, STOP, NOP]);
    assert_eq!(r(&sfx, 0), 762);
    // iwt r0,#$4000 ; iwt r6,#$4000 ; alt1 ; lmult -> $10000000
    let sfx = run_program(&[0xF0, 0x00, 0x40, 0xF6, 0x00, 0x40, 0x3D, 0x9F, STOP, NOP]);
    assert_eq!(r(&sfx, 0), 0x1000);
    assert_eq!(r(&sfx, 4), 0x0000);
}

#[test]
fn div2_rounds_minus_one_to_zero() {
    // iwt r0,#$FFFF ; alt1 ; div2
    let sfx = run_program(&[0xF0, 0xFF, 0xFF, 0x3D, 0x96, STOP, NOP]);
    assert_eq!(r(&sfx, 0), 0);
    // iwt r0,#$FFFF ; asr
    let sfx = run_program(&[0xF0, 0xFF, 0xFF, 0x96, STOP, NOP]);
    assert_eq!(r(&sfx, 0), 0xFFFF);
}

#[test]
fn merge_flags() {
    // iwt r7,#$F0xx ; iwt r8,#$80xx ; merge -> $F080
    let sfx = run_program(&[0xF7, 0x00, 0xF0, 0xF8, 0x00, 0x80, 0x70, STOP, NOP]);
    assert_eq!(r(&sfx, 0), 0xF080);
    let regs = sfx.registers();
    assert!(regs.flag(sfr::S) && regs.flag(sfr::CY) && regs.flag(sfr::Z) && regs.flag(sfr::OV));
}

#[test]
fn plot_writes_planar_character_data() {
    // ibt r0,#3 ; color ; ibt r1,#0 ; ibt r2,#0 ; plot ; ibt r1,#9 ; plot ;
    // alt1 ; rpix (flushes the caches) ; stop
    let sfx = run_program(&[
        0xA0, 0x03, 0x4E, 0xA1, 0x00, 0xA2, 0x00, 0x4C, 0xA1, 0x09, 0x4C, 0x3D, 0x4C, STOP, NOP,
    ]);
    // 2bpp, 128-line mode: pixel (0,0) is bit 7 of char 0 planes 0/1,
    // pixel (9,0) is bit 6 of char 16 (x/8 * 16).
    assert_eq!(&sfx.ram()[0..2], &[0x80, 0x80]);
    assert_eq!(&sfx.ram()[16 * 16..16 * 16 + 2], &[0x40, 0x40]);
    // RPIX reads pixel (r1, r2) = (10, 0) after the second plot incremented R1.
    assert_eq!(r(&sfx, 1), 10);
    assert_eq!(r(&sfx, 0), 0);
}

#[test]
fn transparent_colour_is_not_plotted() {
    // sub r0 ; color ; plot ; alt1 ; rpix ; stop
    let sfx = run_program(&[0x60, 0x4E, 0x4C, 0x3D, 0x4C, STOP, NOP]);
    assert!(sfx.ram()[..32].iter().all(|&b| b == 0));
}

#[test]
fn stop_raises_irq_until_sfr_high_is_read() {
    let mut sfx = SuperFx::new(GsuRevision::Gsu1, rom_with(&[STOP, NOP]), 0x10000);
    start(&mut sfx, 0x00); // IRQ not masked
    run_to_stop(&mut sfx);
    assert!(sfx.irq_line());
    assert_ne!(sfx.read(0x3031) & 0x80, 0);
    assert!(!sfx.irq_line());
    assert_eq!(sfx.read(0x3031) & 0x80, 0);

    let mut sfx = SuperFx::new(GsuRevision::Gsu1, rom_with(&[STOP, NOP]), 0x10000);
    start(&mut sfx, 0x80); // masked
    run_to_stop(&mut sfx);
    assert!(!sfx.irq_line());
}

#[test]
fn cpu_sees_wram_vectors_while_gsu_owns_rom() {
    // A tight loop: bra -2 ; nop
    let mut rom = rom_with(&[0x05, 0xFE, NOP]);
    rom[0x7FEA] = 0x34;
    let mut sfx = SuperFx::new(GsuRevision::Gsu1, rom, 0x10000);
    assert_eq!(sfx.read(0x00FFEA), 0x34);
    start(&mut sfx, 0x80);
    sfx.run(1000);
    assert!(sfx.running());
    assert_eq!(sfx.read(0x00FFEA), 0x08); // NMI -> $0108
    assert_eq!(sfx.read(0x00FFEB), 0x01);
    assert_eq!(sfx.read(0x00FFEE), 0x0C); // IRQ -> $010C
                                          // RAM is not readable by the CPU while RAN is set.
    sfx.ram_mut()[0] = 0x55;
    assert_eq!(sfx.read(0x700000), 0);
    // Clearing GO through SFR stops the GSU and frees the buses.
    sfx.write(0x3030, 0);
    assert!(!sfx.running());
    assert_eq!(sfx.read(0x00FFEA), 0x34);
    assert_eq!(sfx.read(0x700000), 0x55);
}

#[test]
fn cache_instruction_fills_cache_visible_to_cpu() {
    // cache ; ibt r0,#$11 ; stop ; nop
    let sfx = run_program(&[0x02, 0xA0, 0x11, STOP, NOP]);
    let mut sfx = sfx;
    // CBR is $8000; the line holding the code is visible at $3100.
    assert_eq!(sfx.read(0x303E), 0x00);
    assert_eq!(sfx.read(0x303F), 0x80);
    assert_eq!(sfx.read(0x003101), 0xA0);
    assert_eq!(sfx.read(0x003102), 0x11);
}

#[test]
fn cpu_written_cache_line_is_executed() {
    // ROM holds "stop" at $8000; the CPU injects "ibt r0,#$77 ; stop ; nop"
    // into cache line 0 (CBR=0, PBR=0, executing from $0000).
    let mut sfx = SuperFx::new(GsuRevision::Gsu1, rom_with(&[STOP, NOP]), 0x10000);
    let code = [0xA0, 0x77, STOP, NOP];
    for i in 0..16u32 {
        sfx.write(0x3100 + i, *code.get(i as usize).unwrap_or(&NOP));
    }
    sfx.write(0x3039, 1);
    sfx.write(0x3037, 0x80);
    sfx.write(0x303A, 0x18);
    sfx.write(0x301E, 0x00);
    sfx.write(0x301F, 0x00);
    run_to_stop(&mut sfx);
    assert_eq!(r(&sfx, 0), 0x77);
}

#[test]
fn snes_memory_map() {
    let mut rom = vec![0u8; 0x20000];
    rom[0x0000] = 0x11; // $00:8000 and $40:0000
    rom[0x8000] = 0x22; // $01:8000 and $40:8000
    let mut sfx = SuperFx::new(GsuRevision::Gsu1, rom, 0x8000);
    assert_eq!(sfx.read(0x008000), 0x11);
    assert_eq!(sfx.read(0x018000), 0x22);
    assert_eq!(sfx.read(0x408000), 0x22);
    assert_eq!(sfx.read(0xC00000), 0x11);
    // RAM: $70:0000, mirrored at $00:6000 (8 KB window) and in $F0.
    sfx.write(0x700123, 0x99);
    assert_eq!(sfx.read(0x006123), 0x99);
    assert_eq!(sfx.read(0xF00123), 0x99);
    // 32 KB RAM mirrors through the 128 KB window.
    assert_eq!(sfx.read(0x708123), 0x99);
    assert!(sfx.maps_address(0x003000));
    assert!(sfx.maps_address(0x8034FF));
    assert!(!sfx.maps_address(0x003500));
    assert!(!sfx.maps_address(0x002200));
    assert!(!sfx.maps_address(0x7E0000));
    // No backup RAM on this board.
    assert!(!sfx.maps_address(0x780000));
}

#[test]
fn version_register_and_bank_registers() {
    let mut sfx = SuperFx::new(GsuRevision::Gsu2, rom_with(&[STOP]), 0x10000);
    assert_eq!(sfx.read(0x303B), 0x04);
    sfx.write(0x3034, 0xFF);
    assert_eq!(sfx.read(0x3034), 0x7F);
    // Register file mirrors every $400 bytes.
    sfx.write(0x3402, 0x5A);
    assert_eq!(sfx.read(0x3002), 0x5A);
}

#[test]
fn save_state_round_trip_keeps_rom() {
    let mut sfx = run_program(&[0xA0, 0x33, STOP, NOP]);
    let state = sfx.save_state().unwrap();
    let mut other = SuperFx::new(
        GsuRevision::Gsu1,
        rom_with(&[0xA0, 0x33, STOP, NOP]),
        0x10000,
    );
    other.load_state(&state).unwrap();
    assert_eq!(r(&other, 0), 0x33);
    assert_eq!(other.read(0x008000), 0xA0);
    sfx.reset();
    assert_eq!(r(&sfx, 0), 0);
}

#[test]
fn gsu_waits_for_rom_bus_until_ron_is_set() {
    // ibt r0,#7 ; stop
    let mut sfx = SuperFx::new(
        GsuRevision::Gsu1,
        rom_with(&[0xA0, 0x07, STOP, NOP]),
        0x10000,
    );
    sfx.write(0x3039, 1);
    sfx.write(0x3037, 0x80);
    sfx.write(0x303A, 0x08); // RAN only: the SNES CPU keeps the ROM bus
    sfx.write(0x301E, 0x00);
    sfx.write(0x301F, 0x80);

    for _ in 0..100 {
        sfx.run(100);
    }
    assert!(sfx.running(), "the GSU must wait for the ROM bus");
    assert_eq!(r(&sfx, 0), 0);

    sfx.write(0x303A, 0x18); // hand the ROM bus over
    run_to_stop(&mut sfx);
    assert_eq!(r(&sfx, 0), 7);
}

#[test]
fn gsu_waits_for_ram_bus_until_ran_is_set() {
    // iwt r1,#$1234 ; iwt r0,#$BEEF ; stw (r1) ; stop
    let program = [0xF1, 0x34, 0x12, 0xF0, 0xEF, 0xBE, 0x31, STOP, NOP];
    let mut sfx = SuperFx::new(GsuRevision::Gsu1, rom_with(&program), 0x10000);
    sfx.write(0x3039, 1);
    sfx.write(0x3037, 0x80);
    sfx.write(0x303A, 0x10); // RON only: the SNES CPU keeps the RAM bus
    sfx.write(0x301E, 0x00);
    sfx.write(0x301F, 0x80);

    for _ in 0..100 {
        sfx.run(100);
    }
    assert!(sfx.running(), "the GSU must wait for the RAM bus");
    assert_eq!(sfx.ram()[0x1234], 0x00);
    // The CPU owns the RAM meanwhile and reads it normally
    assert_eq!(sfx.read(0x70_1234), 0x00);
    assert_eq!(r(&sfx, 0), 0xBEEF);

    sfx.write(0x303A, 0x18); // hand the RAM bus over
    run_to_stop(&mut sfx);
    assert_eq!(&sfx.ram()[0x1234..0x1236], &[0xEF, 0xBE]);
}
