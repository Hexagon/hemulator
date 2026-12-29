//! The functions the console gives every game.

use crate::audio::{note_frequency, Wave, VOICES};
use crate::machine::{button_bit, Request, BUTTONS};
use crate::script::value::{Shared, Table, Value};
use crate::script::vm::Vm;
use std::sync::Arc;

fn num(args: &[Value], i: usize, func: &str, what: &str) -> Result<f64, String> {
    match args.get(i) {
        Some(Value::Num(n)) => Ok(*n),
        Some(other) => Err(format!(
            "{func}: {what} must be a number, not {}",
            other.type_name()
        )),
        None => Err(format!("{func} needs {what}")),
    }
}

fn num_or(args: &[Value], i: usize, default: f64, func: &str, what: &str) -> Result<f64, String> {
    match args.get(i) {
        None | Some(Value::Nil) => Ok(default),
        _ => num(args, i, func, what),
    }
}

fn int(args: &[Value], i: usize, func: &str, what: &str) -> Result<i32, String> {
    Ok(whole(num(args, i, func, what)?))
}

/// A whole number, far enough from the limits to calculate with it. Colors have 24
/// bits.
fn whole(n: f64) -> i32 {
    n.floor().clamp(-1e8, 1e8) as i32
}

fn int_or(args: &[Value], i: usize, default: i32, func: &str, what: &str) -> Result<i32, String> {
    Ok(whole(num_or(args, i, default as f64, func, what)?))
}

fn color(args: &[Value], i: usize, default: u8, func: &str) -> Result<u8, String> {
    Ok(int_or(args, i, default as i32, func, "the color")?.rem_euclid(256) as u8)
}

fn flag(args: &[Value], i: usize) -> bool {
    args.get(i).is_some_and(Value::truthy)
}

fn text(args: &[Value], i: usize, func: &str, what: &str) -> Result<Arc<str>, String> {
    match args.get(i) {
        Some(Value::Str(s)) => Ok(s.clone()),
        Some(other) => Err(format!(
            "{func}: {what} must be a text, not {}",
            other.type_name()
        )),
        None => Err(format!("{func} needs {what}")),
    }
}

fn table(args: &[Value], i: usize, func: &str) -> Result<Arc<Shared<Table>>, String> {
    match args.get(i) {
        Some(Value::Table(t)) => Ok(t.clone()),
        Some(other) => Err(format!("{func} needs a table, not {}", other.type_name())),
        None => Err(format!("{func} needs a table")),
    }
}

fn voice(args: &[Value], i: usize, default: i32, func: &str) -> Result<usize, String> {
    let v = int_or(args, i, default, func, "the voice")?;
    if (0..VOICES as i32).contains(&v) {
        Ok(v as usize)
    } else {
        Err(format!("{func}: there are voices 0 to {}", VOICES - 1))
    }
}

fn button(args: &[Value], func: &str) -> Result<u16, String> {
    let name = text(args, 0, func, "a button name")?;
    button_bit(&name.to_lowercase()).ok_or_else(|| {
        format!(
            "{func}: there is no button `{name}`; the buttons are {}",
            BUTTONS.join(", ")
        )
    })
}

fn wave(args: &[Value], i: usize, func: &str) -> Result<Wave, String> {
    match args.get(i) {
        None | Some(Value::Nil) => Ok(Wave::Square),
        Some(Value::Str(name)) => Wave::from_name(name).ok_or_else(|| {
            format!("{func}: there is no wave `{name}`; try square, pulse, triangle, saw, sine or noise")
        }),
        Some(other) => Err(format!("{func}: the wave must be a name, not {}", other.type_name())),
    }
}

pub fn register(vm: &mut Vm) {
    vm.globals
        .insert("pi".into(), Value::Num(std::f64::consts::PI));

    // ---- Picture ----
    vm.define("cls", |vm, a| {
        let c = color(a, 0, 0, "cls")?;
        vm.machine.video.cls(c);
        Ok(Value::Nil)
    });
    vm.define("pset", |vm, a| {
        let (x, y) = (int(a, 0, "pset", "x")?, int(a, 1, "pset", "y")?);
        let c = color(a, 2, 7, "pset")?;
        vm.machine.video.pset(x, y, c);
        Ok(Value::Nil)
    });
    vm.define("pget", |vm, a| {
        let (x, y) = (int(a, 0, "pget", "x")?, int(a, 1, "pget", "y")?);
        Ok(Value::Num(vm.machine.video.pget(x, y) as f64))
    });
    vm.define("line", |vm, a| {
        let f = "line";
        let (x0, y0, x1, y1) = (
            int(a, 0, f, "x0")?,
            int(a, 1, f, "y0")?,
            int(a, 2, f, "x1")?,
            int(a, 3, f, "y1")?,
        );
        let c = color(a, 4, 7, f)?;
        vm.machine.video.line(x0, y0, x1, y1, c);
        Ok(Value::Nil)
    });
    vm.define("rect", |vm, a| {
        let f = "rect";
        let (x, y, w, h) = (
            int(a, 0, f, "x")?,
            int(a, 1, f, "y")?,
            int(a, 2, f, "the width")?,
            int(a, 3, f, "the height")?,
        );
        let c = color(a, 4, 7, f)?;
        vm.machine.video.rect(x, y, w, h, c);
        Ok(Value::Nil)
    });
    vm.define("rectfill", |vm, a| {
        let f = "rectfill";
        let (x, y, w, h) = (
            int(a, 0, f, "x")?,
            int(a, 1, f, "y")?,
            int(a, 2, f, "the width")?,
            int(a, 3, f, "the height")?,
        );
        let c = color(a, 4, 7, f)?;
        vm.machine.video.rectfill(x, y, w, h, c);
        Ok(Value::Nil)
    });
    vm.define("circ", |vm, a| {
        let f = "circ";
        let (x, y, r) = (
            int(a, 0, f, "x")?,
            int(a, 1, f, "y")?,
            int(a, 2, f, "the radius")?,
        );
        let c = color(a, 3, 7, f)?;
        vm.machine.video.circ(x, y, r, c, false);
        Ok(Value::Nil)
    });
    vm.define("circfill", |vm, a| {
        let f = "circfill";
        let (x, y, r) = (
            int(a, 0, f, "x")?,
            int(a, 1, f, "y")?,
            int(a, 2, f, "the radius")?,
        );
        let c = color(a, 3, 7, f)?;
        vm.machine.video.circ(x, y, r, c, true);
        Ok(Value::Nil)
    });
    vm.define("spr", |vm, a| {
        let f = "spr";
        let n = int(a, 0, f, "the sprite number")?;
        let (x, y) = (int(a, 1, f, "x")?, int(a, 2, f, "y")?);
        let bank = int_or(a, 5, 0, f, "the palette row")?;
        let scale = int_or(a, 6, 1, f, "the size")?;
        if n > 0 {
            vm.machine.video.spr(
                n as usize,
                x,
                y,
                flag(a, 3),
                flag(a, 4),
                bank.rem_euclid(16) as u8,
                scale,
            );
        }
        Ok(Value::Nil)
    });
    vm.define("print", |vm, a| {
        let s = a.first().map(Value::to_text).unwrap_or_default();
        let x = int_or(a, 1, 0, "print", "x")?;
        let y = int_or(a, 2, 0, "print", "y")?;
        let c = color(a, 3, 7, "print")?;
        let scale = int_or(a, 4, 1, "print", "the size")?;
        Ok(Value::Num(vm.machine.video.print(&s, x, y, c, scale) as f64))
    });
    vm.define("textwidth", |_, a| {
        let s = a.first().map(Value::to_text).unwrap_or_default();
        let scale = int_or(a, 1, 1, "textwidth", "the size")?.clamp(1, 8);
        let widest = s.split('\n').map(|l| l.chars().count()).max().unwrap_or(0);
        Ok(Value::Num(
            (widest as i32 * crate::video::CHAR_WIDTH * scale) as f64,
        ))
    });
    vm.define("camera", |vm, a| {
        let x = int_or(a, 0, 0, "camera", "x")?;
        let y = int_or(a, 1, 0, "camera", "y")?;
        vm.machine.video.camera = (x, y);
        Ok(Value::Nil)
    });
    vm.define("pal", |vm, a| {
        let i = int(a, 0, "pal", "the color number")?;
        let rgb = int(a, 1, "pal", "the color (like 0xff8800)")?;
        if !(0..256).contains(&i) {
            return Err("pal: colors are numbered 0 to 255".into());
        }
        vm.machine.video.palette[i as usize] = (rgb as u32) & 0xFF_FFFF;
        Ok(Value::Nil)
    });
    vm.define("mget", |vm, a| {
        let (x, y) = (int(a, 0, "mget", "x")?, int(a, 1, "mget", "y")?);
        Ok(Value::Num(vm.machine.video.mget(x, y) as f64))
    });
    vm.define("mset", |vm, a| {
        let (x, y) = (int(a, 0, "mset", "x")?, int(a, 1, "mset", "y")?);
        let n = int(a, 2, "mset", "the sprite number")?;
        vm.machine.video.mset(x, y, n.clamp(0, 255) as u8);
        Ok(Value::Nil)
    });
    vm.define("map", |vm, a| {
        let f = "map";
        let cx = int_or(a, 0, 0, f, "the cell x")?;
        let cy = int_or(a, 1, 0, f, "the cell y")?;
        let sx = int_or(a, 2, 0, f, "x")?;
        let sy = int_or(a, 3, 0, f, "y")?;
        let w = int_or(a, 4, 17, f, "the width")?;
        let h = int_or(a, 5, 15, f, "the height")?;
        vm.machine.video.draw_map(cx, cy, sx, sy, w, h);
        Ok(Value::Nil)
    });

    // ---- Buttons ----
    vm.define("btn", |vm, a| {
        let bit = button(a, "btn")?;
        Ok(Value::Bool(vm.machine.buttons & bit != 0))
    });
    vm.define("btnp", |vm, a| {
        let bit = button(a, "btnp")?;
        Ok(Value::Bool(
            vm.machine.buttons & !vm.machine.previous & bit != 0,
        ))
    });

    // ---- Sound ----
    vm.define("sfx", |vm, a| {
        let name = text(a, 0, "sfx", "a sound name")?;
        let v = voice(a, 1, 3, "sfx")?;
        vm.machine
            .audio
            .effect(v, &name)
            .map_err(|e| format!("sfx: {e}"))?;
        Ok(Value::Nil)
    });
    vm.define("tone", |vm, a| {
        let f = "tone";
        let v = voice(a, 0, 0, f)?;
        let freq = match a.get(1) {
            Some(Value::Str(n)) => {
                note_frequency(n).ok_or_else(|| format!("tone: `{n}` is not a note"))?
            }
            _ => num(a, 1, f, "the note or pitch")?,
        };
        let frames = num_or(a, 2, 10.0, f, "the length in frames")?;
        let w = wave(a, 3, f)?;
        let volume = num_or(a, 4, 0.5, f, "the volume")?;
        vm.machine
            .audio
            .play(v, w, freq, freq, frames / 60.0, volume, true);
        Ok(Value::Nil)
    });
    vm.define("music", |vm, a| {
        let f = "music";
        let v = voice(a, 0, 0, f)?;
        let notes = text(a, 1, f, "the notes")?;
        let speed = int_or(a, 2, 8, f, "the frames per note")?.max(1) as u32;
        let w = wave(a, 3, f)?;
        let volume = num_or(a, 4, 0.3, f, "the volume")?;
        let looping = a.get(5).is_none_or(Value::truthy);
        vm.machine
            .audio
            .music(v, &notes, speed, w, volume, looping)
            .map_err(|e| format!("music: {e}"))?;
        Ok(Value::Nil)
    });
    vm.define("stop", |vm, a| {
        let v = match a.first() {
            None | Some(Value::Nil) => None,
            _ => Some(voice(a, 0, 0, "stop")?),
        };
        vm.machine.audio.stop(v);
        Ok(Value::Nil)
    });

    // ---- Numbers ----
    vm.define("flr", |_, a| {
        Ok(Value::Num(num(a, 0, "flr", "a number")?.floor()))
    });
    vm.define("ceil", |_, a| {
        Ok(Value::Num(num(a, 0, "ceil", "a number")?.ceil()))
    });
    vm.define("round", |_, a| {
        Ok(Value::Num(num(a, 0, "round", "a number")?.round()))
    });
    vm.define("abs", |_, a| {
        Ok(Value::Num(num(a, 0, "abs", "a number")?.abs()))
    });
    vm.define("sqrt", |_, a| {
        Ok(Value::Num(num(a, 0, "sqrt", "a number")?.max(0.0).sqrt()))
    });
    vm.define("sin", |_, a| {
        Ok(Value::Num(num(a, 0, "sin", "an angle")?.sin()))
    });
    vm.define("cos", |_, a| {
        Ok(Value::Num(num(a, 0, "cos", "an angle")?.cos()))
    });
    vm.define("atan2", |_, a| {
        Ok(Value::Num(
            num(a, 0, "atan2", "y")?.atan2(num(a, 1, "atan2", "x")?),
        ))
    });
    vm.define("sgn", |_, a| {
        let n = num(a, 0, "sgn", "a number")?;
        Ok(Value::Num(if n > 0.0 {
            1.0
        } else if n < 0.0 {
            -1.0
        } else {
            0.0
        }))
    });
    vm.define("min", |_, a| {
        let mut m = num(a, 0, "min", "a number")?;
        for i in 1..a.len() {
            m = m.min(num(a, i, "min", "a number")?);
        }
        Ok(Value::Num(m))
    });
    vm.define("max", |_, a| {
        let mut m = num(a, 0, "max", "a number")?;
        for i in 1..a.len() {
            m = m.max(num(a, i, "max", "a number")?);
        }
        Ok(Value::Num(m))
    });
    vm.define("mid", |_, a| {
        let mut v = [
            num(a, 0, "mid", "a number")?,
            num(a, 1, "mid", "a number")?,
            num(a, 2, "mid", "a number")?,
        ];
        v.sort_by(f64::total_cmp);
        Ok(Value::Num(v[1]))
    });
    vm.define("rnd", |vm, a| {
        let n = num_or(a, 0, 1.0, "rnd", "the limit")?;
        Ok(Value::Num(vm.machine.random() * n))
    });
    vm.define("rndi", |vm, a| {
        let lo = int(a, 0, "rndi", "the smallest number")?;
        let hi = int(a, 1, "rndi", "the largest number")?;
        let (lo, hi) = (lo.min(hi), lo.max(hi));
        let n = lo as f64 + (vm.machine.random() * (hi - lo + 1) as f64).floor();
        Ok(Value::Num(n))
    });

    // ---- Text ----
    vm.define("str", |_, a| {
        Ok(Value::Str(
            a.first().map(Value::to_text).unwrap_or_default().into(),
        ))
    });
    vm.define("num", |_, a| {
        Ok(match a.first() {
            Some(Value::Num(n)) => Value::Num(*n),
            Some(Value::Str(s)) => s.trim().parse().map(Value::Num).unwrap_or(Value::Nil),
            _ => Value::Nil,
        })
    });
    vm.define("sub", |_, a| {
        let s = text(a, 0, "sub", "a text")?;
        let chars: Vec<char> = s.chars().collect();
        let len = chars.len() as i64;
        let pos = |n: f64| {
            let n = n as i64;
            if n < 0 {
                (len + n + 1).max(1)
            } else {
                n.max(1)
            }
        };
        let i = pos(num_or(a, 1, 1.0, "sub", "the first letter")?);
        let j = pos(num_or(a, 2, -1.0, "sub", "the last letter")?).min(len);
        let out: String = if i > j {
            String::new()
        } else {
            chars[(i - 1) as usize..j as usize].iter().collect()
        };
        Ok(Value::Str(out.into()))
    });
    vm.define("upper", |_, a| {
        Ok(Value::Str(
            text(a, 0, "upper", "a text")?.to_uppercase().into(),
        ))
    });
    vm.define("lower", |_, a| {
        Ok(Value::Str(
            text(a, 0, "lower", "a text")?.to_lowercase().into(),
        ))
    });
    vm.define("type", |_, a| {
        let name = match a.first().unwrap_or(&Value::Nil) {
            Value::Nil => "nil",
            Value::Bool(_) => "boolean",
            Value::Num(_) => "number",
            Value::Str(_) => "text",
            Value::Table(_) => "table",
            Value::Func(_) | Value::Native(_) => "function",
        };
        Ok(Value::Str(name.into()))
    });

    // ---- Tables ----
    vm.define("add", |_, a| {
        let t = table(a, 0, "add")?;
        let v = a.get(1).cloned().unwrap_or_default();
        let n = t.borrow().len();
        t.borrow_mut().set(Value::Num(n as f64 + 1.0), v.clone())?;
        Ok(v)
    });
    vm.define("del", |_, a| {
        let t = table(a, 0, "del")?;
        let v = a.get(1).cloned().unwrap_or_default();
        let mut t = t.borrow_mut();
        if let Some(i) = t.list.iter().position(|x| x.equals(&v)) {
            return Ok(t.list.remove(i));
        }
        Ok(Value::Nil)
    });
    vm.define("remove", |_, a| {
        let t = table(a, 0, "remove")?;
        let mut t = t.borrow_mut();
        let len = t.list.len();
        let i = num_or(a, 1, len as f64, "remove", "the position")? as usize;
        if i >= 1 && i <= len {
            Ok(t.list.remove(i - 1))
        } else {
            Ok(Value::Nil)
        }
    });
    vm.define("insert", |_, a| {
        let t = table(a, 0, "insert")?;
        let mut t = t.borrow_mut();
        let len = t.list.len();
        let i = num(a, 1, "insert", "the position")? as usize;
        if i < 1 || i > len + 1 {
            return Err(format!(
                "insert: the position must be from 1 to {}",
                len + 1
            ));
        }
        t.check_room()?;
        t.list.insert(i - 1, a.get(2).cloned().unwrap_or_default());
        Ok(Value::Nil)
    });
    vm.define("count", |_, a| {
        Ok(Value::Num(table(a, 0, "count")?.borrow().len() as f64))
    });
    vm.define("sort", |vm, a| {
        let t = table(a, 0, "sort")?;
        let mut list = std::mem::take(&mut t.borrow_mut().list);
        let cmp = a.get(1).cloned();
        let mut failure = None;
        // Insertion sort: the compare function may be a script function
        for i in 1..list.len() {
            let mut j = i;
            while j > 0 && failure.is_none() {
                if let Err(e) = vm.work(1) {
                    failure = Some(e.message);
                    break;
                }
                let before = match &cmp {
                    Some(f @ (Value::Func(_) | Value::Native(_))) => {
                        match vm.call(f, vec![list[j].clone(), list[j - 1].clone()]) {
                            Ok(v) => v.truthy(),
                            Err(e) => {
                                failure = Some(e.message);
                                false
                            }
                        }
                    }
                    _ => match (&list[j], &list[j - 1]) {
                        (Value::Num(x), Value::Num(y)) => x < y,
                        (Value::Str(x), Value::Str(y)) => x < y,
                        _ => false,
                    },
                };
                if !before {
                    break;
                }
                list.swap(j, j - 1);
                j -= 1;
            }
        }
        t.borrow_mut().list = list;
        match failure {
            Some(e) => Err(e),
            None => Ok(Value::Nil),
        }
    });

    // ---- Time and the console ----
    vm.define("time", |vm, _| {
        Ok(Value::Num(vm.machine.frame as f64 / 60.0))
    });
    vm.define("frame", |vm, _| Ok(Value::Num(vm.machine.frame as f64)));
    vm.define("games", |vm, _| {
        let mut t = Table::default();
        for name in &vm.machine.games {
            t.list.push(Value::Str(name.as_str().into()));
        }
        Ok(Value::new_table(t))
    });
    vm.define("play", |vm, a| {
        let n = int(a, 0, "play", "the game number")?;
        if n < 1 || n as usize > vm.machine.games.len() {
            return Err(format!(
                "play: there are games 1 to {}",
                vm.machine.games.len()
            ));
        }
        vm.machine.request = Some(Request::Play(n as usize - 1));
        Ok(Value::Nil)
    });
    vm.define("menu", |vm, _| {
        vm.machine.request = Some(Request::Menu);
        Ok(Value::Nil)
    });
}
