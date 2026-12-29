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

// --- The games ---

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
fn built_in_games_start_from_the_menu() {
    for (title, text) in GAMES {
        compile(text).unwrap_or_else(|error| panic!("{title}: {error}"));
    }
    for n in 0..GAMES.len() {
        let mut sys = StarlingSystem::new();
        wait_for(&mut sys, "Star Blaster");
        for _ in 0..n {
            sys.set_buttons(0, buttons::DOWN);
            step(&mut sys, 3);
            sys.set_buttons(0, 0);
            step(&mut sys, 3);
        }
        sys.set_buttons(0, buttons::A);
        step(&mut sys, 5);
        sys.set_buttons(0, 0);
        wait_for(&mut sys, "PRESS START");
        // And back
        sys.set_buttons(0, buttons::START | buttons::SELECT);
        step(&mut sys, 5);
        sys.set_buttons(0, 0);
        wait_for(&mut sys, "Star Blaster");
    }
}

/// Somebody presses all kinds of buttons for a while.
#[test]
fn built_in_games_do_not_stop() {
    for (title, text) in GAMES {
        let mut sys = run(text, 60);
        let mut seed = 77u32;
        for n in 0..900 {
            if n % 12 == 0 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let all = buttons::RIGHT | buttons::LEFT | buttons::A | buttons::START;
                sys.set_buttons(0, (seed >> 8) as u16 & all);
            }
            sys.step_frame().unwrap();
        }
        let screen = letters(&step(&mut sys, 1));
        assert!(!screen.contains("Oops"), "{title}\n{screen}");
    }
}

/// Scratch: run a file and save pictures. TEMPORARY
/// The programs in a page of the documentation
fn programs_of(page: &str) -> Vec<&str> {
    let blocks = page.split("```lua\n").skip(1);
    blocks
        .map(|block| block.split("```").next().unwrap())
        .collect()
}

/// Everything that the guides and the examples show really works.
#[test]
fn programs_of_the_guides_run() {
    let first = include_str!("../../../../docs/src/guides/starling-16-first-game.md");
    let lua = include_str!("../../../../docs/src/guides/starling-16-lua.md");
    // Windows may have checked out the pages with other line ends.
    let (first, lua) = (first.replace("\r\n", "\n"), lua.replace("\r\n", "\n"));
    let mut programs = programs_of(&first);
    assert_eq!(
        programs,
        [
            include_str!("../examples/hello.s16"),
            include_str!("../examples/stars.s16")
        ]
    );
    programs.extend(programs_of(&lua));
    assert!(programs.len() > 6);
    for program in programs {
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
    }
}

/// The reference has every function of the language.
#[test]
fn the_reference_is_complete() {
    let lua = include_str!("../../../../docs/src/guides/starling-16-lua.md");
    // `play` is only for the menu.
    for builtin in compiler::builtins::BUILTINS
        .iter()
        .filter(|b| b.name != "play")
    {
        assert!(
            lua.contains(&format!("{}(", builtin.name)),
            "{} is missing",
            builtin.name
        );
    }
}
