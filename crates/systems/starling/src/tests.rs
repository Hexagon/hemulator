use super::*;
use crate::machine::Machine;
use crate::script::value::Value;

/// Run a program and give back the global `out`
fn run(src: &str) -> Result<Value, script::ScriptError> {
    let mut vm = Vm::new(Machine::new(7));
    api::register(&mut vm);
    vm.step_limit = 1_000_000;
    vm.run_main(script::compile(src)?)?;
    Ok(vm.global("out"))
}

fn num(src: &str) -> f64 {
    match run(src) {
        Ok(Value::Num(n)) => n,
        other => panic!("{src}: {other:?}"),
    }
}

fn text(src: &str) -> String {
    match run(src) {
        Ok(Value::Str(s)) => s.to_string(),
        other => panic!("{src}: {other:?}"),
    }
}

#[test]
fn arithmetic_and_precedence() {
    assert_eq!(num("out = 1 + 2 * 3"), 7.0);
    assert_eq!(num("out = (1 + 2) * 3"), 9.0);
    assert_eq!(num("out = -2 ^ 2"), -4.0);
    assert_eq!(num("out = 2 ^ 3 ^ 2"), 512.0);
    assert_eq!(num("out = 7 % 3 + -7 % 3"), 3.0);
    assert_eq!(num("out = 7 // 2"), 3.0);
    assert_eq!(num("out = 0x10 + 1.5"), 17.5);
    assert_eq!(num("x = 5 x += 3 x *= 2 out = x"), 16.0);
}

#[test]
fn text_and_comparisons() {
    assert_eq!(text("out = \"score \" .. 10"), "score 10");
    assert_eq!(text("out = \"a\" + 1.25"), "a1.25");
    assert_eq!(text("out = 1 < 2 and \"yes\" or \"no\""), "yes");
    assert_eq!(text("s = \"ab\" s ..= \"c\" out = sub(s, 2) .. #s"), "bc3");
    assert_eq!(text("out = str(1/3)"), "0.3333");
}

#[test]
fn control_flow_functions_and_closures() {
    assert_eq!(
        num("local t = 0 for i = 1, 10 do if i % 2 == 0 then t = t + i end end out = t"),
        30.0
    );
    assert_eq!(
        num("local i = 0 while true do i = i + 1 if i > 4 then break end end out = i"),
        5.0
    );
    assert_eq!(
        num("local i = 0 repeat i = i + 2 until i >= 7 out = i"),
        8.0
    );
    assert_eq!(
        num("function fib(n) if n < 2 then return n end return fib(n - 1) + fib(n - 2) end out = fib(15)"),
        610.0
    );
    // Each counter keeps its own variable
    assert_eq!(
        num(
            "local function counter() local n = 0 return function() n = n + 1 return n end end
             local a, b = counter(), counter()
             a() a() b()
             out = a() * 10 + b()"
        ),
        32.0
    );
    // A function in a loop sees that turn's variable
    assert_eq!(
        num("local fs = {} for i = 1, 3 do add(fs, function() return i end) end out = fs[1]() + fs[3]()"),
        4.0
    );
}

#[test]
fn tables_and_methods() {
    assert_eq!(
        num("local t = {10, 20, x = 5} add(t, 30) out = #t + t[3] + t.x"),
        38.0
    );
    assert_eq!(
        text("local t = {} for k, v in pairs({b = 2, a = 1, 9}) do add(t, str(k) .. v) end out = t[1] .. t[2] .. t[3]"),
        "19a1b2"
    );
    assert_eq!(
        num("local t = {5, 3, 8, 1} sort(t) local s = 0 for i, v in ipairs(t) do s = s * 10 + v end out = s"),
        1358.0
    );
    assert_eq!(
        num("local t = {3, 1, 2} sort(t, function(a, b) return a > b end) out = t[1]"),
        3.0
    );
    assert_eq!(
        num("local p = {x = 1} function p:move(d) self.x = self.x + d end p:move(4) out = p.x"),
        5.0
    );
    assert_eq!(
        num("local t = {1, 2, 3} del(t, 2) remove(t, 1) out = t[1] + #t"),
        4.0
    );
}

#[test]
fn mistakes_say_where_they_are() {
    let e = run("x = 1\ny = nil + 2").unwrap_err();
    assert_eq!(e.line, 2);
    assert!(e.message.contains("math"), "{}", e.message);
    let e = run("x = 1\n\nfoo()").unwrap_err();
    assert_eq!(e.line, 3);
    assert!(e.message.contains("foo"), "{}", e.message);
    let e = run("if x then\n  y = 1\n").unwrap_err();
    assert!(e.message.contains("end"), "{}", e.message);
    let e = run("while true do end").unwrap_err();
    assert!(e.message.contains("loop"), "{}", e.message);
    let e = run("function f() return f() end f()").unwrap_err();
    assert!(e.message.contains("deeply"), "{}", e.message);
    let e = run("spr()").unwrap_err();
    assert!(e.message.contains("spr"), "{}", e.message);
}

/// Hold some buttons now and then, as a player would
fn play(sys: &mut StarlingSystem, frames: usize) {
    for f in 0..frames {
        let mut b = 0;
        if f % 90 < 40 {
            b |= button_bit("right").unwrap();
        } else if f % 90 < 70 {
            b |= button_bit("left").unwrap();
        }
        if f % 23 < 3 {
            b |= button_bit("a").unwrap();
        }
        if f % 200 == 5 {
            b |= button_bit("start").unwrap();
        }
        sys.set_buttons(b);
        sys.step_frame().unwrap();
        assert_eq!(sys.error(), None, "frame {f}");
    }
}

#[test]
fn the_menu_and_every_built_in_game_run() {
    let mut sys = StarlingSystem::new();
    play(&mut sys, 120);
    for i in 0..GAMES.len() {
        sys.start(Program::BuiltIn(i));
        assert_eq!(sys.error(), None, "{}", GAMES[i].0);
        play(&mut sys, 1500);
        let samples = sys.generate_audio_samples(735);
        assert_eq!(samples.len(), 735);
    }
}

#[test]
fn the_menu_starts_a_game_and_start_select_comes_back() {
    let mut sys = StarlingSystem::new();
    sys.step_frame().unwrap();
    sys.set_buttons(button_bit("down").unwrap());
    sys.step_frame().unwrap();
    sys.set_buttons(0);
    sys.step_frame().unwrap();
    sys.set_buttons(button_bit("a").unwrap());
    sys.step_frame().unwrap();
    assert_eq!(sys.program, Program::BuiltIn(1));
    sys.set_buttons(0);
    sys.step_frame().unwrap();
    sys.set_buttons(button_bit("start").unwrap() | button_bit("select").unwrap());
    sys.step_frame().unwrap();
    assert_eq!(sys.program, Program::Menu);
}

#[test]
fn a_cartridge_runs_and_its_mistakes_are_shown() {
    let mut sys = StarlingSystem::new();
    let game = "x = 0\nfunction update() x = x + 1 end\nfunction draw() cls(8) spr(1, 0, 0) end\n@sprite 1\n7\n";
    sys.mount(CARTRIDGE, game.as_bytes()).unwrap();
    let frame = sys.step_frame().unwrap();
    assert_eq!(frame.pixels[0], 0xFF00_0000 | video::default_palette()[7]);
    assert_eq!(frame.pixels[1], 0xFF00_0000 | video::default_palette()[8]);

    sys.mount(CARTRIDGE, b"function update()\n  boom()\nend")
        .unwrap();
    sys.step_frame().unwrap();
    let error = sys.error().unwrap().to_string();
    assert!(error.starts_with("line 2"), "{error}");
    assert!(sys.mount(CARTRIDGE, &[0xFF, 0xFE, 0x00]).is_err());
    sys.unmount(CARTRIDGE).unwrap();
    assert_eq!(sys.error(), None);
}

#[test]
fn the_readme_example_runs() {
    let mut sys = StarlingSystem::new();
    sys.mount(CARTRIDGE, include_bytes!("../carts/hello.s16"))
        .unwrap();
    play(&mut sys, 120);
}

/// None of these may take the emulator down with them. The stack is the one of a
/// machine in the frontend.
#[test]
fn hostile_games_only_get_an_error() {
    let nested =
        |open: &str, close: &str| format!("out = {}1{}", open.repeat(50_000), close.repeat(50_000));
    let programs = [
        nested("(", ")"),
        nested("-", ""),
        nested("2^", ""),
        nested("{", "}"),
        nested("1 + ", ""),
        nested("1 .. ", ""),
        format!("out = x{}", "[1]".repeat(50_000)),
        "do ".repeat(50_000),
        "s = \"ab\" while true do s ..= s end".to_string(),
        "t = {} while true do add(t, 1) end".to_string(),
        "function f(n) return f(n + 1) + 1 end f(1)".to_string(),
        "t = {} for i = 1, 5000 do add(t, -i) end sort(t)".to_string(),
        "while true do cls() end".to_string(),
        "note = 1 tone(0, \"C99999999\")".to_string(),
    ];
    let test = move || {
        for program in programs {
            let start: String = program.chars().take(40).collect();
            assert!(run(&program).is_err(), "{start}");
        }
        // Long chains go away without an error
        assert_eq!(
            num("t = {} for i = 1, 200000 do t = {t} end t = nil out = 1"),
            1.0
        );
        let functions = "f = nil for i = 1, 100000 do local g = f f = function() return g end end";
        assert_eq!(num(&format!("{functions} f = nil out = 1")), 1.0);
        // Far off the screen
        let edges = "camera(-1e300, 1e300) rect(1e300, 1e300, 1e300, 1e300) circ(1e9, 1, 1e9) \
                     line(-1e9, 0, 1e9, 5) spr(1, 1e300, 0) print(\"a\", 1e300, 1e300) out = 1";
        assert_eq!(num(edges), 1.0);
    };
    let thread = std::thread::Builder::new().stack_size(8 << 20);
    thread.spawn(test).unwrap().join().unwrap();
}

/// Mount a small game, the test ROM of the smoke tests
fn game(text: &str) -> StarlingSystem {
    let mut sys = StarlingSystem::new();
    sys.mount(CARTRIDGE, text.as_bytes()).unwrap();
    assert_eq!(sys.error(), None);
    sys
}

#[test]
fn smoke_graphics() {
    // Dark blue, a red box, a pixel in a color of its own and a sprite
    let mut sys = game(
        "pal(200, 0x123456)
function draw()
  cls(1)
  rectfill(16, 32, 64, 8, 8)
  pset(200, 100, 200)
  spr(1, 128, 160)
end
@sprite 1
a...............
",
    );
    let frame = sys.step_frame().unwrap();
    assert_eq!((frame.width, frame.height), (256, 224));
    let pixel = |x: usize, y: usize| frame.pixels[y * 256 + x] & 0xFF_FFFF;
    assert_eq!(pixel(0, 0), 0x1b1f3b);
    assert_eq!(pixel(255, 223), 0x1b1f3b);
    assert_eq!(pixel(16, 32), 0xe8344c);
    assert_eq!(pixel(79, 39), 0xe8344c);
    assert_eq!(pixel(15, 32), 0x1b1f3b);
    assert_eq!(pixel(80, 39), 0x1b1f3b);
    assert_eq!(pixel(200, 100), 0x123456);
    assert_eq!(pixel(128, 160), 0xfde74c);
    assert_eq!(pixel(129, 160), 0x1b1f3b);
}

#[test]
fn smoke_sound() {
    // One long A4 (440 Hz) on the first voice
    let mut sys = game("function init() tone(0, \"A4\", 600, \"square\") end");
    let mut sound = Vec::new();
    for _ in 0..30 {
        sys.step_frame().unwrap();
        sound.extend(sys.generate_audio_samples(735));
    }
    emu_core::sound_check::assert_tone(&sound, 1, 44_100, 440.0);
}

#[test]
fn smoke_controls() {
    // Every button lights its own square
    let mut sys = game(
        "names = {\"up\", \"down\", \"left\", \"right\", \"a\", \"b\", \"x\", \"y\", \"l\", \"r\", \"start\", \"select\"}
function draw()
  cls(0)
  for i = 1, #names do
    if btn(names[i]) then pset(i, 0, 7) end
  end
end",
    );
    let mut lit = |buttons: u16| -> Vec<usize> {
        sys.set_buttons(buttons);
        let frame = sys.step_frame().unwrap();
        (0..256)
            .filter(|&x| frame.pixels[x] & 0xFF_FFFF != 0)
            .collect()
    };
    assert!(lit(0).is_empty());
    for (i, name) in machine::BUTTONS.iter().enumerate() {
        assert_eq!(lit(button_bit(name).unwrap()), [i + 1], "{name}");
    }
    assert!(lit(0).is_empty());
}
