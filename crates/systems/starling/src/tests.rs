use super::*;
use crate::compiler::compile;
use emu_core::types::Frame;
use emu_core::System;

/// A console with the text of a game in it
fn console(text: &str) -> StarlingSystem {
    let mut sys = StarlingSystem::new();
    sys.mount(CARTRIDGE, text.as_bytes()).unwrap();
    sys
}

fn step(sys: &mut StarlingSystem, frames: usize) -> Frame {
    (1..frames).for_each(|_| drop(sys.step_frame().unwrap()));
    sys.step_frame().unwrap()
}

/// A console that has run a game for some frames
fn run(text: &str, frames: usize) -> StarlingSystem {
    let mut sys = console(text);
    assert_eq!(sys.error(), None, "{text}");
    step(&mut sys, frames);
    sys
}

/// The letters on the screen, a line for each row of cells
fn letters(frame: &Frame) -> String {
    let dot = |x: usize, y: usize| frame.pixels[y * frame.width as usize + x];
    let letter = |column: usize, row: usize| {
        let mut found = 0u64;
        for n in 0..64 {
            // The left column of a letter is always empty.
            let y = row * 8 + n / 8;
            let is_set = dot(column * 8 + n % 8, y) != dot(column * 8, y);
            found = found << 1 | is_set as u64;
        }
        let n = video::FONT.iter().position(|font| font << 2 == found);
        n.map_or(' ', |n| (n as u8 + 32) as char)
    };
    let rows = (0..28).map(|row| (0..32).map(|n| letter(n, row)).collect::<String>());
    rows.map(|row| row.trim_end().to_string() + "\n").collect()
}

/// Run a program and give the numbers that it passed to `out`
fn values(text: &str) -> Vec<i32> {
    let sys = run(text, 150);
    let data = sys.cpu.bus.eeprom.data();
    let slots = data
        .chunks(8)
        .take_while(|slot| slot.iter().any(|byte| *byte != 0xFF));
    slots
        .map(|slot| i32::from_be_bytes(slot[..4].try_into().unwrap()))
        .collect()
}

/// `out` puts a number in the list of results.
fn check(program: &str, expected: &[i32]) {
    let text =
        format!("local slot = 0\nfunction out(n)\n  save(slot, n)\n  slot += 1\nend\n{program}");
    assert_eq!(values(&text), expected, "{program}");
}

#[test]
fn arithmetic() {
    check(
        "out(1 + 2 * 3) out((1 + 2) * 3) out(-2 ^ 2) out(7 % 3 + -7 % 3) out(7 // 2) out(-7 // 2)
         out(0x10 + 5) x = 5 x += 3 x *= 2 out(x) out(100000 * 300) out(-100000 // 7)
         out(-100000 % 7) y = 100000 z = -7 out(y // z) out(y % z) out(y * z) out(5 - 8)",
        &[
            7, 9, -4, 3, 3, -4, 21, 16, 30_000_000, -14286, 2, -14286, -2, -700_000, -3,
        ],
    );
}

#[test]
fn numbers_with_a_point() {
    check(
        "local a, b = 2.5, -1.25 out(a * 100) out(a * b * 1000) out(a / b * 100) out(1 / 3 * 1000)
         out(sqrt(2) * 1000) out(flr(-1.5)) out(ceil(1.2)) out(abs(b) * 100) out(min(a, 1) * 10)
         out(max(3, 1, 7)) out(mid(0, 50, 9)) out(sgn(-3)) out(7 / 2 * 10) c = 10 c /= 4 out(c * 100)
         out(sin(pi / 2) * 100 + 0.5) out(cos(pi) * 100) out(atan2(1, 1) * 100) out(a // 1) out(a % 1 * 100)",
        &[250, -3125, -200, 333, 1414, -2, 2, 125, 10, 7, 9, -1, 35, 250, 100, -100, 79, 2, 50],
    );
}

#[test]
fn control_flow() {
    check(
        "local t = 0 for i = 1, 10 do if i % 2 == 0 then t = t + i end end out(t)
         local i = 0 while true do i = i + 1 if i > 4 then break end end out(i)
         i = 0 repeat i = i + 2 until i >= 7 out(i)
         for n = 5, 1, -2 do out(n) end
         function fib(n) if n < 2 then return n end return fib(n - 1) + fib(n - 2) end out(fib(12))
         function nothing() end
         if not (1 > 2 or 3 < 2) and true then out(1) else out(0) end
         local big = t > 20 and 1 or 2 out(big)",
        &[30, 5, 8, 5, 3, 1, 144, 1, 1],
    );
}

#[test]
fn tables() {
    check(
        "local t = {10, 20} add(t, 30) out(#t + t[3])
         local p = {x = 1, y = 2.5} p.x += 4 out(p.x) out(p.y * 2)
         local l = {} for i = 1, 5 do add(l, {n = i, name = \"a\"}) end remove(l, 2) out(#l) out(l[2].n)
         local sum = 0 for i, e in ipairs(l) do sum += e.n * i end out(sum)
         local s = {5, 3, 8, 1} sort(s) for _, v in ipairs(s) do out(v) end
         if t[9] == nil then out(77) end
         p.next = nil if p.next == nil then out(78) end
         local r = {} for i = 1, 3 do r[i] = i * i end out(r[3])
         local g = {{1, 2}, {3, 4}} out(g[2][1])",
        &[33, 5, 5, 4, 3, 39, 1, 3, 5, 8, 77, 78, 9, 3],
    );
}

#[test]
fn texts() {
    check(
        "local s = \"score \" .. 10 out(#s) if s == \"score 10\" then out(1) end
         if \"a\" .. 1.25 == \"a1.25\" then out(2) end
         if sub(\"abcdef\", 2, 3) == \"bc\" then out(3) end
         if str(-5) .. str(true) == \"-5true\" then out(4) end
         if sub(\"abc\", 3) == \"c\" and \"x\" ~= \"y\" then out(5) end",
        &[8, 1, 2, 3, 4, 5],
    );
}

/// More objects than there is memory for
#[test]
fn memory_is_used_again() {
    check(
        "local keep = {} for i = 1, 50 do add(keep, {n = i, text = \"n\" .. i}) end
         local count = 0
         function update()
           if count < 20 then
             for i = 1, 60 do local junk = {n = i, text = \"junk\" .. i} count += junk.n - i end
             count += 1
             if count == 20 then
               local sum = 0 for _, e in ipairs(keep) do sum += e.n end
               out(sum) out(#keep[50].text)
             end
           end
         end",
        &[1275, 3],
    );
}

// --- Mistakes ---

#[test]
fn mistakes_in_a_game_have_their_line() {
    for (text, line, part) in [
        ("x = 1\n\nfoo()", 3, "foo"),
        ("if x then\n  y = 1\n", 2, "end"),
        ("x = 1\ny = x + \"a\"", 2, ".."),
        ("function draw()\n  rectfil(1, 2, 3, 4)\nend", 2, "rectfill"),
        ("t = {1}\nt = 5", 2, "number"),
        ("sfx(\"boing\")", 1, "jump"),
        ("music(0, 5)", 1, "text"),
        ("spr(1)", 1, "x"),
        (
            "local p\nfunction update()\n  p.x = 1\nend",
            3,
            "never gets a table",
        ),
        ("t = nil\nx = t[1]", 2, "never gets a table"),
        ("tone(0, \"H4\")", 1, "note"),
    ] {
        let error = compile(text).unwrap_err();
        assert_eq!(error.line, line, "{text}: {error}");
        assert!(error.message.contains(part), "{text}: {error}");
        let mut sys = console(text);
        assert_eq!(sys.error(), Some(&error));
        let screen = letters(&step(&mut sys, 60));
        assert!(
            screen.contains("Oops! The game stopped"),
            "{error}\n{screen}"
        );
        let line = format!("Line {line:>5}");
        assert!(screen.contains(&line), "{text}\n{screen}");
    }
}

#[test]
fn mistakes_while_a_game_runs_are_shown() {
    for (text, line, part) in [
        (
            "x = 0\nfunction update()\n  y = 5 // x\nend",
            3,
            "divided by 0",
        ),
        (
            "local p\nfunction update()\n  p.x = 1\n  if btn(\"a\") then p = {x = 1} end\nend",
            3,
            "nil",
        ),
        (
            "function f(n)\n  return f(n + 1) + 1\nend\nf(1)",
            1,
            "itself",
        ),
        ("local t = {}\nt[5] = 1", 2, "list"),
        ("x = 1\nfail(\"My own text\")", 2, "My own text"),
        ("x = 1\nsqrt(-x)", 2, "root"),
        (
            "function draw()\n  btn(\"a\")\n  music(9, \"C4\")\nend",
            3,
            "voice",
        ),
    ] {
        let mut sys = run(text, 60);
        let screen = letters(&step(&mut sys, 1));
        assert!(screen.contains("Oops!"), "{text}\n{screen}");
        let line = format!("Line {line:>5}");
        let message = screen.replace('\n', " ");
        assert!(
            message.contains(&line) && message.contains(part),
            "{text}\n{screen}"
        );
    }
}

#[test]
fn a_loop_without_an_end_is_found() {
    let mut sys = run(
        "x = 1\nfunction update()\n  while x > 0 do\n    x = 1\n  end\nend",
        330,
    );
    let screen = letters(&step(&mut sys, 30));
    assert!(screen.contains("never ends"), "{screen}");
    // Start begins again.
    sys.set_buttons(0, buttons::START);
    step(&mut sys, 5);
    sys.set_buttons(0, 0);
    let screen = letters(&step(&mut sys, 60));
    assert!(!screen.contains("Oops"), "{screen}");
}

// --- The console ---

const WALK: &str = "x, y = 100, 100
function init()
  cls(1)
  print(\"HELLO\", 8, 8)
end
function update()
  if btn(\"right\") then x += 1 end
  if btn(\"up\", 2) then y -= 1 end
  if btnp(\"a\") then sfx(\"coin\") end
end
function draw() spr(1, x, y) end
@sprite 1
888
888
888
";

/// Where the red sprite of [`WALK`] is
fn red_dot(frame: &Frame) -> Option<(usize, usize)> {
    let is_red = |dot: &u32| dot >> 16 & 0xFF > 180 && dot >> 8 & 0xFF < 100;
    let n = frame.pixels.iter().position(is_red)?;
    Some((n % frame.width as usize, n / frame.width as usize))
}

#[test]
fn smoke_graphics() {
    let mut sys = run(WALK, 30);
    let frame = step(&mut sys, 1);
    assert_eq!((frame.width, frame.height), (WIDTH, HEIGHT));
    assert!(letters(&frame).contains("HELLO"));
    assert_eq!(red_dot(&frame), Some((100, 100)));
}

#[test]
fn smoke_controls() {
    let mut sys = run(WALK, 30);
    sys.set_buttons(0, buttons::RIGHT);
    sys.set_buttons(1, buttons::UP);
    step(&mut sys, 20);
    sys.set_buttons(0, 0);
    sys.set_buttons(1, 0);
    let frame = step(&mut sys, 5);
    assert_eq!(red_dot(&frame), Some((120, 80)));
}

#[test]
fn smoke_sound() {
    let mut sys = run(WALK, 30);
    let loudest = |sys: &mut StarlingSystem, frames| {
        step(sys, frames);
        let samples = sys.get_audio_samples(735 * frames);
        samples.iter().map(|val| val.unsigned_abs()).max().unwrap()
    };
    loudest(&mut sys, 20);
    let quiet = loudest(&mut sys, 10);
    sys.set_buttons(0, buttons::A);
    let most = loudest(&mut sys, 10);
    assert!(most > quiet + 1000, "{quiet} and {most}");
}

#[test]
fn a_state_goes_on_at_the_same_place() {
    let mut sys = run(WALK, 30);
    sys.set_buttons(0, buttons::RIGHT);
    step(&mut sys, 7);
    let state = sys.save_state();
    let expected = step(&mut sys, 30).pixels;
    let mut other = console(WALK);
    other.set_buttons(0, buttons::RIGHT);
    other.load_state(&state).unwrap();
    assert!(step(&mut other, 30).pixels == expected);
    // Not in another game
    let mut other = console("-- title: Other\nx = 1");
    assert!(other.load_state(&state).is_err());
}

#[test]
fn saves_are_kept() {
    let game = "n = load(3) or 0\nsave(3, n + 1)\nprint(\"N\" .. n, 8, 8)";
    let mut sys = run(game, 60);
    assert!(letters(&step(&mut sys, 1)).contains("N0"));
    let saves = sys.modified_media(SAVES).unwrap().to_vec();
    sys.mark_media_saved(SAVES);
    assert!(sys.modified_media(SAVES).is_none());
    let mut sys = console(game);
    sys.mount(SAVES, &saves).unwrap();
    assert!(letters(&step(&mut sys, 60)).contains("N1"));
    // They stay after a reset.
    sys.reset();
    assert!(letters(&step(&mut sys, 60)).contains("N2"));
}

#[test]
fn drawing_can_be_read() {
    check(
        "cls(2) out(pget(3, 3)) rectfill(3, 3, 100, 50, 9) out(pget(3, 3)) out(pget(102, 52))
         out(pget(103, 52)) pset(255, 223, 0x35) out(pget(255, 223)) rectfill(5, 5, 9, 9, 0)
         out(pget(6, 6)) out(pget(14, 6)) mset(5, 6, 7) out(mget(5, 6)) out(mget(-1, 0))",
        &[0, 9, 9, 0, 0x35, 0, 9, 7, 0],
    );
}

// --- Games and the start screen ---

/// Stars can be over a letter for a moment.
fn wait_for(sys: &mut StarlingSystem, text: &str) {
    let mut screen = String::new();
    for _ in 0..30 {
        screen = letters(&step(sys, 5));
        if screen.contains(text) {
            return;
        }
    }
    panic!("{text} is not in\n{screen}");
}

#[test]
fn without_a_cartridge_there_is_a_start_screen() {
    let mut sys = StarlingSystem::new();
    wait_for(&mut sys, "Put in a cartridge");
    // A game replaces it, and it is back without the game.
    sys.mount(CARTRIDGE, include_bytes!("../examples/saves.s16"))
        .unwrap();
    wait_for(&mut sys, "Played 1 times");
    sys.unmount(CARTRIDGE).unwrap();
    wait_for(&mut sys, "Put in a cartridge");
}

#[test]
fn a_game_that_is_not_there_is_a_mistake() {
    for (page, part) in [(1, "not on this"), (15, "not on this"), (16, "0 to 15")] {
        let mut sys = run(&format!("x = 1\nplay({page})"), 60);
        let screen = letters(&step(&mut sys, 1)).replace('\n', " ");
        assert!(screen.contains(part), "{page}\n{screen}");
        assert!(screen.contains("Line     2"), "{page}\n{screen}");
    }
}

/// The programs of the guides at starling.56k.guru
#[test]
fn the_examples_run() {
    let examples = [
        include_str!("../examples/hello.s16"),
        include_str!("../examples/stars.s16"),
        include_str!("../examples/language.s16"),
        include_str!("../examples/sprites.s16"),
        include_str!("../examples/image.s16"),
        include_str!("../examples/map.s16"),
        include_str!("../examples/sea.s16"),
        include_str!("../examples/hills.s16"),
        include_str!("../examples/sound.s16"),
        include_str!("../examples/lists.s16"),
        include_str!("../examples/saves.s16"),
    ];
    for program in examples {
        let mut sys = console(program);
        for frame in 0..300 {
            sys.set_buttons(
                0,
                if frame % 40 < 20 {
                    buttons::RIGHT
                } else {
                    buttons::UP
                },
            );
            sys.step_frame().unwrap();
            assert_eq!(sys.error(), None, "{program}");
        }
        let screen = letters(&step(&mut sys, 1));
        assert!(!screen.contains("Oops"), "{program}\n{screen}");
    }
}

/// Call a function of the library. Gives its result and the clocks.
fn call(sys: &mut StarlingSystem, function: &str, values: &[i32]) -> (i32, u64) {
    use emu_core::cpu_68000::Bus68000;
    const BACK: u32 = 0xFC_0000;
    let cpu = &mut sys.cpu;
    cpu.regs.a[7] = 0xFF_FF00;
    let values = values.iter().map(|val| *val as u32);
    for (n, val) in std::iter::once(BACK).chain(values).enumerate() {
        let at = cpu.regs.a[7] + n as u32 * 4;
        cpu.bus.write_word(at, (val >> 16) as u16, 5);
        cpu.bus.write_word(at + 2, val as u16, 5);
    }
    let start = compiler::address_of(function);
    cpu.regs.prefetch = [cpu.bus.peek(start), cpu.bus.peek(start + 2)];
    cpu.regs.pc = start + 4;
    let kept = (cpu.regs.d, cpu.regs.a);
    let before = sys.get_total_cycles();
    while sys.cpu.regs.instruction_address() != BACK {
        sys.cpu.run_instruction();
    }
    let regs = &sys.cpu.regs;
    assert_eq!((&regs.d[2..], &regs.a[2..7]), (&kept.0[2..], &kept.1[2..7]));
    (regs.d[0] as i32, sys.get_total_cycles() - before)
}

/// Products and quotients with 16 bits behind the point are exact, for all sizes of
/// numbers.
#[test]
fn arithmetic_with_a_point_is_exact() {
    let mut sys = run("function update() end", 5);
    let mut seed = 0x1234_5678_u32;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        // From 1 to 32 bits, or beside a border
        let number = (seed as i32) >> (seed >> 5 & 31);
        match seed >> 10 & 15 {
            0 => number & !0xFFFF,
            1 => number | 0xFFFF,
            2 => 0x1_0000 - (number & 1),
            3 => -0x1_0000 - (number & 1),
            _ => number,
        }
    };
    for _ in 0..20_000 {
        let (x, y) = (random(), random());
        let product = (x as i64 * y as i64) >> 16;
        assert_eq!(
            call(&mut sys, "__mulf_c", &[x, y]).0,
            product as i32,
            "{x} * {y}"
        );
        if y != 0 {
            let quotient = ((x as i64) << 16) / y as i64;
            assert_eq!(
                call(&mut sys, "__divf_c", &[x, y]).0,
                quotient as i32,
                "{x} / {y}"
            );
        }
    }
}

/// What the arithmetic costs, in clocks
#[test]
fn arithmetic_with_a_point_is_fast() {
    let mut sys = run("function update() end", 5);
    let one = 0x1_0000;
    let mut clocks = |name, x, y| call(&mut sys, name, &[x, y]).1;
    let small = clocks("__mulf_c", 100 * one, one / 3);
    let below = clocks("__mulf_c", -one / 3, 100 * one);
    let product = clocks("__mulf_c", 100 * one, 3 * one / 2);
    let quotient = clocks("__divf_c", 100 * one, 3 * one / 2);
    println!("{small} {below} {product} {quotient}");
    assert!(small < 350 && below < 420 && product < 620 && quotient < 1300);
}

/// A map that moves across brings a column and a row into view at once.
#[test]
fn scrolling_across_loses_no_frame() {
    let row = "#..#.##.".repeat(16);
    let rows = format!("{row}\n").repeat(64);
    // How many frames the game made in 160 frames, moving and standing still
    let frames = |speed: i32| {
        let mut sys = console(&format!(
            "x = 0
function update()
  x += {speed}
  if btnp(\"a\") then print(frame() .. \" \" .. mget((x + 32) // 16, 3), 0, 8) end
end
function draw() camera(x, x) map() end
@tile # 1
@map level
{rows}
@sprite 1
8888
8888"
        ));
        step(&mut sys, 160);
        sys.set_buttons(0, buttons::A);
        let text = letters(&step(&mut sys, 5));
        text.split_whitespace()
            .next()
            .unwrap()
            .parse::<i32>()
            .unwrap()
    };
    assert_eq!(frames(4), frames(0));
}

/// A letter that is there already costs little, and any other drawing makes `print` draw
/// it again.
#[test]
fn text_is_only_drawn_where_it_changes() {
    let mut sys = run("function update() end", 20);
    const TEXT: u32 = 0xFC_1000;
    use emu_core::cpu_68000::Bus68000;
    for (at, word) in [(0, 0x4142), (2, 0x4344), (4, 0x4546), (6, 0x4748), (8, 0)] {
        sys.cpu.bus.write_word(TEXT + at, word, 5);
    }
    let picture = |sys: &StarlingSystem| sys.video_memory(0).unwrap().0.to_vec();
    for back in [i32::MIN, 1] {
        let text = [TEXT as i32, 16, 16, 7, 1, back];
        let first = call(&mut sys, "print", &text).1;
        let shown = picture(&sys);
        let again = call(&mut sys, "print", &text).1;
        println!("{first} {again}");
        assert!(again * 3 < first);
        assert!(shown == picture(&sys));
        for (function, values) in [
            ("rectfill", &[18, 18, 3, 3, 8][..]),
            ("rectfill", &[16, 16, 64, 8, 8]),
            ("pset", &[33, 20, 0]),
            ("cls", &[0]),
        ] {
            call(&mut sys, function, values);
            assert!(shown != picture(&sys), "{function} {values:?} {back}");
            call(&mut sys, "rectfill", &[16, 16, 64, 8, 0]);
            call(&mut sys, "print", &text);
            assert!(shown == picture(&sys), "{function}");
        }
    }
}

fn dot(frame: &Frame, x: usize, y: usize) -> u32 {
    frame.pixels[y * frame.width as usize + x]
}

/// A strip moves the drawings from its line on, and from no other. The program draws all
/// the time and is often late, which must not disturb the strips, nor they the drawings.
#[test]
fn strips_begin_at_their_line() {
    let program = |busy: &str, layers: &str| {
        format!(
            "function init() {layers} rectfill(100, 0, 1, 224, 7) rectfill(0, 90, 256, 1, 8) end
function draw()
  strip(200, 0)
  for line = 1, 40 do strip(line, line % 8) end
  strip(50, 10) strip(50, 20) strip(60, 0, 24) strip(0, -3)
  {busy}
end"
        )
    };
    let busy = "for n = 1, 30 do rectfill(160 + n % 3, 104, 60, 40, n % 15 + 1) end";
    for (text, frames) in [("", 1), (busy, 40)] {
        for layers in ["", "behind()"] {
            let text = program(text, layers);
            let mut sys = run(&text, 120);
            for _ in 0..frames {
                let frame = step(&mut sys, 1);
                let empty = dot(&frame, 10, 10);
                for y in (0..224).filter(|y| ![66, 90].contains(y)) {
                    let x = match y {
                        0 => 103,
                        1..=39 => 100 - y % 8,
                        40..=49 => 100,
                        50..=59 => 80,
                        _ => 100,
                    };
                    let is_empty = |x| dot(&frame, x, y) == empty;
                    assert!(
                        is_empty(x - 1) && !is_empty(x) && is_empty(x + 1),
                        "{y}: {text}"
                    );
                }
                assert_ne!(dot(&frame, 10, 66), empty, "{text}");
                assert_eq!(dot(&frame, 10, 90), empty, "{text}");
            }
        }
    }
}

/// There can be a strip for each line. With one for every second line, there is time
/// for a game as well.
#[test]
fn every_line_can_have_its_own_place() {
    for (step_by, spare) in [(1, 0), (2, 300)] {
        let mut sys = run(
            &format!(
                "function init() rectfill(100, 0, 1, 224, 7) end
function draw()
  for line = 0, 223, {step_by} do strip(line, line // {step_by} % 2) end
  local sum = 0
  for i = 1, {spare} do sum += i end
end"
            ),
            60,
        );
        for _ in 0..20 {
            let frame = step(&mut sys, 1);
            for y in 0..224 {
                let x = 100 - y / step_by % 2;
                assert_ne!(dot(&frame, x, y), dot(&frame, 50, y), "{y}");
            }
            assert_eq!(sys.cpu.bus.peek(compiler::layout::LATE), 0);
        }
    }
}

const LAYERS: &str = "
function update()
  if btnp(\"a\") then behind() paint() end
  if btnp(\"b\") then behind(false) paint() end
  if btnp(\"x\") then fail(\"Behind\") end
end
function paint() rectfill(0, 0, 40, 40, 7) end
function init() paint() end
function draw()
  map()
  spr(2, 32, 0)
  for n = 1, 70 do spr(2, 200, 100) end
  spr(2, 24, 8)
end
@tile # 1
@map level
.##
.#.
@sprite 1
8888888888888888
8888888888888888
8888888888888888
8888888888888888
@sprite 2
aaaaaaaa
aaaaaaaa";

/// The drawings are in front of the map, or behind it.
#[test]
fn drawings_can_be_behind_the_map() {
    let mut sys = run(LAYERS, 30);
    let mut look = |button: Option<u16>| {
        if let Some(button) = button {
            sys.set_buttons(0, button);
            step(&mut sys, 3);
            sys.set_buttons(0, 0);
            step(&mut sys, 40);
        }
        let frame = step(&mut sys, 1);
        // Only a drawing, a drawing and the map, the map alone, the first and the last
        // sprite over both, and one alone
        [(5, 5), (20, 1), (45, 1), (34, 1), (26, 9), (203, 101)].map(|(x, y)| dot(&frame, x, y))
    };
    let [paper, both, ground, first, last, sprite] = look(None);
    assert_eq!([both, first, last], [paper; 3]);
    assert_ne!(ground, paper);
    assert!(sprite != paper && sprite != ground);

    let behind = look(Some(buttons::A));
    assert_eq!(behind, [paper, ground, ground, sprite, sprite, sprite]);
    let front = look(Some(buttons::B));
    assert_eq!(front, [paper, paper, ground, paper, paper, sprite]);
    look(Some(buttons::A));
    sys.set_buttons(0, buttons::X);
    let text = letters(&step(&mut sys, 40));
    assert!(text.contains("Behind"), "{text}");
}

/// An image has a row of colors for each cell, on both chips, also while strips move it.
/// Drawings go on top of it.
#[test]
fn images_have_many_colors() {
    let dots = "1111111122222222";
    let program = |layers: &str| {
        format!(
            "function init() {layers} rectfill(0, 0, 40, 40, 5) image(\"two\", 10, 8)
  image(\"two\", 248, 220) image(\"two\", -8, 100) pset(9, 9, 19) end
function draw() for line = 60, 90 do strip(line, 0) end image(\"two\", 0, 160) end
@image two
{dots} 12
{}@palette
17 FF0000
34 00FF00
19 0000FF
2 FFFFFF
",
            format!("{dots}\n").repeat(7)
        )
    };
    for layers in ["", "behind()"] {
        let mut sys = run(&program(layers), 60);
        for _ in 0..20 {
            let frame = step(&mut sys, 1);
            let color = |x, y| dot(&frame, x, y) & 0xFF_FFFF;
            for (x, y) in [(8, 8), (15, 15), (248, 216), (0, 160)] {
                assert_eq!(color(x, y), 0xFF0000, "{x} {y} {layers}");
            }
            for (x, y) in [(16, 8), (23, 15), (0, 96), (15, 167)] {
                assert_eq!(color(x, y), 0x00FF00, "{x} {y} {layers}");
            }
            assert_eq!(color(9, 9), 0x0000FF, "{layers}");
            assert_eq!(color(7, 8), color(24, 8), "{layers}");
        }
    }
}

/// Layers are in front of the drawings and behind the map and the sprites, and the last one
/// is in front. They go around the screen, each at its own speed.
#[test]
fn layers_go_past_each_other() {
    let wide = |dots: &str| format!("{dots:.<256}\n").repeat(32);
    let text = format!(
        "at = 0
function init() rectfill(0, 0, 256, 224, 2) behind() rectfill(0, 0, 256, 224, 2) end
function update() at += 1 end
function draw()
  map() spr(1, 100, 100) spr(1, 0, 0)
  layer(\"far\", at, 90, 1) layer(\"near\", at * 2, 100)
  if at == 300 then behind(false) end
end
@tile # 2
@map m
{}................
#...............
@layer far
{}@layer near
{}@sprite 1
{}@sprite 2
{}@palette
2 000000
3 FF0000
20 00FF00
5 0000FF
6 FFFFFF
",
        "................\n".repeat(6),
        wide(&"4".repeat(64)),
        wide(&"3".repeat(32)),
        "5555555555555555\n".repeat(16),
        "6666666666666666\n".repeat(16),
    );
    let mut sys = run(&text, 60);
    let (mut seen, mut last) = ([false; 5], None);
    for _ in 0..200 {
        let frame = step(&mut sys, 1);
        let color = |x: usize, y| dot(&frame, x % 256, y) & 0xFF_FFFF;
        // The left edges of the two
        let edge = |y, own| (0..256).find(|x| color(*x, y) == own && color(x + 255, y) != own);
        let (far, near) = (edge(92, 0x00FF00).unwrap(), edge(130, 0xFF0000).unwrap());
        if let Some((old_far, old_near)) = last {
            let steps: usize = (old_far + 256 - far) % 256;
            assert_eq!((old_near + 256 - near) % 256, 2 * steps);
        }
        last = Some((far, near));
        for x in 0..256 {
            let is_near = (x + 256 - near) % 256 < 32;
            let is_far = (x + 256 - far) % 256 < 64;
            let (want, kind) = match (x, is_near, is_far) {
                (0..16, ..) => (0xFFFFFF, 0),
                (100..116, ..) => (0x0000FF, 1),
                (_, true, _) => (0xFF0000, 2),
                (_, _, true) => (0x00FF00, 3),
                _ => (0x000000, 4),
            };
            seen[kind] = true;
            assert_eq!(color(x, 114), want, "{x} {far} {near}");
        }
    }
    assert_eq!(seen, [true; 5]);
    // Without `behind` there are none.
    let frame = step(&mut sys, 200);
    assert!((0..256).all(|x| dot(&frame, x, 92) & 0xFF_FFFF != 0x00FF00));
}

/// A picture has its row of colors in a map, also when the map scrolls.
#[test]
fn pictures_of_a_map_have_their_colors() {
    let text = "function draw() camera(frame() // 4 % 16) map() end
@tile # 1 3
@tile + 2
@map level
########################
++++++++++++++++++++++++
@sprite 1
1111111111111111
@sprite 2
1111111111111111
@palette
1 00FF00
49 FF0000
";
    let mut sys = run(text, 30);
    for _ in 0..100 {
        let frame = step(&mut sys, 1);
        assert_eq!(dot(&frame, 100, 0) & 0xFF_FFFF, 0xFF0000);
        assert_eq!(dot(&frame, 100, 16) & 0xFF_FFFF, 0x00FF00);
    }
}

#[test]
fn dream_bus_clock_ram_and_gsu_irq() {
    use crate::bus::Hardware;
    use emu_core::cpu_68000::Bus68000;
    let mut bus = Hardware::new(std::sync::Arc::from([]));
    bus.idle(1);
    assert_eq!(bus.clock, 1);
    bus.idle(1);
    assert_eq!(bus.clock, 3);
    bus.idle(998);
    assert_eq!(bus.clock, 1500);
    assert_eq!(bus.cpu_cycles, 1000);
    bus.write_word(0xF80000, 0x1234, 0);
    bus.write_word(0xFC0000, 0xABCD, 0);
    assert_eq!(bus.read_word(0xF80000, 0), 0x1234);
    assert_eq!(bus.read_word(0xFC0000, 0), 0xABCD);
    assert_eq!(bus.read_word(0x400000, 0), 0xFFFF);
    // Native RAM-only GSU program: IBT R0,#7; STOP; NOP.
    for (i, byte) in [0xA0, 7, 0, 1].into_iter().enumerate() {
        bus.write_byte(0x610000 + i as u32, byte, 0);
    }
    bus.write_byte(0x600034, 0x70, 0);
    bus.write_byte(0x600039, 1, 0);
    bus.write_byte(0x60003A, 0x18, 0);
    bus.write_byte(0x60001E, 0, 0);
    bus.write_byte(0x60001F, 0, 0);
    bus.idle(1000);
    assert_eq!(bus.read_byte(0x600000, 0), 7);
    assert_eq!(bus.interrupt_level(), 3);
    // Only the high SFR byte acknowledges the level-3 interrupt.
    bus.read_byte(0x600030, 0);
    assert_eq!(bus.interrupt_level(), 3);
    bus.read_byte(0x600031, 0);
    assert_eq!(bus.interrupt_level(), 0);
}

#[test]
fn dream_tile_and_audio_driver() {
    let source = r#"
function init()
  cls(0)
  gsu_ram_write(0, 128)
  gsu_ram_write(1, 0)
  pal(1, 0xFF0000)
  gsu_tile(0, 8, 8)
  save(0, pget(8, 8))
  local ok = apu_init()
  if not ok then fail("APU INIT") end
  -- One looping BRR block: sample directory at $0400, wave at $0500.
  apu_ram(0x400, 0) apu_ram(0x401, 5)
  apu_ram(0x402, 0) apu_ram(0x403, 5)
  apu_ram(0x500, 0xC3)
  for i = 1, 4 do apu_ram(0x500 + i, 0x77) end
  for i = 5, 8 do apu_ram(0x500 + i, 0x99) end
  sample(0, 0, 0x1000, 100)
  save(1, 123)
end
"#;
    let mut sys = run(source, 80);
    let frame = step(&mut sys, 1);
    assert_eq!(dot(&frame, 8, 8) & 0xFFFFFF, 0xFF0000);
    assert_eq!(sys.cpu.bus.eeprom.data()[..4], 1i32.to_be_bytes());
    assert_eq!(sys.cpu.bus.eeprom.data()[8..12], 123i32.to_be_bytes());
    let samples = sys.get_audio_samples(735);
    assert!(
        samples.iter().any(|n| n.unsigned_abs() > 200),
        "SPC sample must be audible"
    );
    let state = sys.save_state();
    step(&mut sys, 4);
    let expected = sys.get_audio_samples(2940);
    sys.load_state(&state).unwrap();
    step(&mut sys, 4);
    assert_eq!(sys.get_audio_samples(2940), expected);
}

#[test]
fn dream_mouse_and_four_pads() {
    let source = r#"
function init() mouse_enable() end
function update()
  if btnp("a", 3) then save(0, 3) end
  if btnp("b", 4) then save(1, 4) end
  if mouse(0) ~= 0 then save(2, mouse(0)) end
  if mouse(1) ~= 0 then save(3, mouse(1)) end
end
"#;
    let mut sys = run(source, 30);
    assert!(sys.uses_mouse());
    sys.set_buttons(2, buttons::A);
    sys.set_buttons(3, buttons::B);
    sys.mouse(-12, 8, true, false);
    step(&mut sys, 30);
    for (i, n) in [3i32, 4, -12, 8].into_iter().enumerate() {
        assert_eq!(sys.cpu.bus.eeprom.data()[i * 8..i * 8 + 4], n.to_be_bytes());
    }
}

#[test]
fn dream_rom_header_rejects_unknown_requirements() {
    let mut rom = compile("function draw() end").unwrap();
    assert_eq!(&rom[0x108..0x10C], b"DRM1");
    rom[0x10C] = 0x80;
    let mut sys = StarlingSystem::new();
    assert!(matches!(
        sys.mount(CARTRIDGE, &rom),
        Err(StarlingError::UnsupportedHardware)
    ));
    // A ROM without the Dream header, such as a prior Starling preview, is accepted.
    rom[0x108..0x110].fill(0);
    sys.mount(CARTRIDGE, &rom).unwrap();
}

#[test]
fn dream_geometry_helpers() {
    check(
        r#"
function init()
  cls(0)
  triangle(8, 8, 24, 8, 8, 24, 9)
  out(pget(8, 8)) out(pget(12, 12)) out(pget(24, 24))
  triangle(-4, 30, 8, 30, 2, 30, 7)
  out(pget(0, 30)) out(pget(8, 30)) out(pget(9, 30))
  triangle(40, 40, 40, 40, 40, 40, 6)
  out(pget(40, 40))
  out(flr(rotate_x(8, 3, 0) + 0.01))
  out(flr(rotate_y(8, 3, 0) + 0.01))
  out(flr(rotate(8, 3, pi / 2, 0) + 0.5))
  out(flr(rotate(8, 3, pi / 2, 1) + 0.5))
end
"#,
        &[9, 9, 0, 7, 7, 0, 6, 8, 3, -3, 8],
    );
}

#[test]
fn dream_gsu_triangle_and_deferred_irq() {
    let source = r#"
local callbacks = 0
function irq3()
  callbacks += 1
  save(8, callbacks)
end
function init()
  cls(0)
  if not gsu_clear(40, 40) then fail("CLEAR") end
  if not gsu_triangle(0, 0, 31, 0, 0, 31, 9) then fail("TRIANGLE") end
  if not gsu_triangle(8, 8, 16, 8, 8, 16, 10) then fail("OVERLAP") end
  if not gsu_triangle(0, 0, 2, 0, 0, 2, 0) then fail("ERASE") end
  if not gsu_present(32, 32, 40, 40) then fail("PRESENT") end
  save(0, pget(32, 32))
  save(1, pget(36, 36))
  save(2, pget(41, 41))
  save(3, pget(63, 63))
  save(4, pget(63, 32))
  save(5, pget(32, 63))
  save(6, irq_count(3))
  if irq_native(4, 0) or irq_native(3, 1) then fail("IRQ VALIDATION") end
  save(7, irq_count(2))
end
"#;
    let mut sys = run(source, 100);
    let frame = step(&mut sys, 1);
    let data = sys.cpu.bus.eeprom.data();
    let actual = (0..9)
        .map(|i| i32::from_be_bytes(data[i * 8..i * 8 + 4].try_into().unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(actual, [0, 9, 10, 0, 9, 9, 3, 0, 1], "{}", letters(&frame));
    assert_ne!(
        dot(&frame, 36, 36) & 0xFFFFFF,
        dot(&frame, 63, 63) & 0xFFFFFF
    );
    assert!(compile("function irq3(a) end").is_err());
}

/// Test the generated SDK using a real freestanding 68000 toolchain. The ordinary
/// Rust test suite has no external toolchain dependency. Run with e.g.
/// STARLING_CROSS=m68k-linux-gnu- cargo test -p emu_starling --lib dream_c_kit -- --ignored
#[test]
#[ignore = "requires make and a 68000 GCC cross toolchain"]
fn dream_c_kit() {
    use crate::compiler::kit;
    use std::{fs, path::PathBuf, process::Command};

    struct KitDir(PathBuf);
    impl Drop for KitDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let dir = KitDir(std::env::temp_dir().join(format!("starling-c-kit-{}", std::process::id())));
    fs::create_dir(&dir.0).unwrap();
    let cross = std::env::var("STARLING_CROSS").unwrap_or_else(|_| "m68k-elf-".into());
    let build = |source: Option<&str>| {
        for (name, data) in kit::files() {
            fs::write(dir.0.join(name), data).unwrap();
        }
        if let Some(source) = source {
            fs::write(dir.0.join("main.c"), source).unwrap();
        }
        let art = fs::read_to_string(dir.0.join("art.s16")).unwrap();
        fs::write(dir.0.join("art.s"), kit::art(&art).unwrap()).unwrap();
        let output = Command::new("make")
            .current_dir(&dir.0)
            .arg("-B")
            // Supply art.s as already generated by the actual compiler.
            .args(["-o", "art.s"])
            .arg(format!("CROSS={cross}"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let mut sys = StarlingSystem::new();
        let rom = fs::read(dir.0.join("game.rom")).unwrap();
        sys.mount(CARTRIDGE, &rom).unwrap();
        sys
    };

    let mut starter = build(None);
    let frame = step(&mut starter, 100);
    assert!(
        letters(&frame).contains("CATCH THE STAR"),
        "{}",
        letters(&frame)
    );

    let mut sys = build(Some(
        r#"
#include "starling.h"
static volatile int immediate;
static volatile int numerator = -100000, denominator = 300;
static void native_irq(void) { immediate++; }
void irq3(void) { save(5, immediate); save(6, irq_count(3)); }
void init(void) {
    cls(0);
    save(0, numerator / denominator);
    save(1, numerator % denominator);
    triangle(8, 8, 24, 8, 8, 24, 9);
    save(2, pget(12, 12));
    save(3, rotate_x(FIXED(8), FIXED(3), 0) >> 16);
    if (!irq_native(3, native_irq)) fail("IRQ REGISTER");
    if (!gsu_clear(32, 32) || !gsu_triangle(0, 0, 31, 0, 0, 31, 10)
        || !gsu_present(32, 32, 32, 32, 0)) fail("GSU DRAW");
    save(4, pget(36, 36));
    if (!irq_native(3, 0)) fail("IRQ REMOVE");
    if (!gsu_triangle(16, 16, 24, 16, 16, 24, 12)) fail("IRQ AFTER REMOVE");
}
void update(void) {}
void draw(void) {}
"#,
    ));
    step(&mut sys, 100);
    let data = sys.cpu.bus.eeprom.data();
    let actual = (0..7)
        .map(|i| i32::from_be_bytes(data[i * 8..i * 8 + 4].try_into().unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(actual, [-333, -100, 9, 8, 10, 1, 2]);
}
