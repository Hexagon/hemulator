---
title: "Make a Starling-16 game"
seo_title: "Make Your First Game: Starling-16 in Hemulator"
description: "Make a game step by step for the Starling-16, a 16-bit console in Hemulator. All you need is Hemulator and a text editor such as Notepad."
parent: "Guides"
nav_order: 4
---

# Make a Starling-16 Game

The [Starling-16](../user/systems/starling-16.md) is a 16-bit console that never existed. You can make games for it with Hemulator and a text editor, such as Notepad. This guide makes a small game, step by step.

## 1. Something That Moves

Make a text file with the name `mygame.s16`, and put this in it:

```lua
-- title: My game
x, y = 120, 100

function init()
  cls(1)
  print("HELLO!", 8, 8, 7)
end

function update()
  if btn("left") then x -= 2 end
  if btn("right") then x += 2 end
  if btn("up") then y -= 2 end
  if btn("down") then y += 2 end
end

function draw()
  spr(1, x, y)
end

@sprite 1
................
..........111...
.........12221..
........1227221.
........12222aa.
...1111.1222211.
..12d2211222221.
.12222d22222d21.
1222d2222d22221.
.1122222222221..
...11d222d2211..
.....11111111...
......9...9.....
......9...9.....
.....99..99.....
................
```

Open the file in Hemulator, with **Ctrl+O** or by dropping it on the window. You can move the bird with the arrows.

What each part does:

- `x, y = 120, 100` gives two variables a value. They say where the bird is. The screen is 256 dots wide and 224 high, and 0, 0 is the corner at the top left.
- `init()` runs once, at the start. `cls(1)` erases the screen and makes it dark blue, and `print` writes text.
- `update()` runs 60 times a second. `btn("left")` is true while that button is held, and `x -= 2` makes `x` 2 smaller.
- `draw()` runs after it. `spr(1, x, y)` shows picture 1.
- `@sprite 1` is the picture: a letter for each dot. A `.` is see-through, and `1` to `f` are colors.

Try it: change some numbers or draw another picture, save the file, and open it again.

## 2. If Something Is Wrong

A mistake is shown on the screen of the console, with its line:

```
Oops! The game stopped

Line   10

there is no function 'btm': is it 'btn'?
```

Correct the line, save the file and open it again.

## 3. A Real Game

Now with stars to catch, points, music and an end:

```lua
-- title: Catch the stars
x, y = 120, 100
star = {x = 40, y = 60}
score = 0
left = 1800

function init()
  cls(1)
  show_score()
  music(0, tune, 8, "triangle", 0.5)
end

-- Text stays on the screen, so it is only drawn when it changes.
function show_score()
  rectfill(0, 0, 256, 16, 0)
  print("STARS " .. score, 8, 8, 10)
end

function update()
  if left == 0 then
    if btnp("start") then
      score = 0
      left = 1800
      init()
    end
    return
  end
  left -= 1
  if left == 0 then
    print("TIME IS UP", 48, 96, 7, 2)
    print("Press Start", 80, 128, 6)
    stop()
    sfx("die")
    return
  end

  if btn("left") then x -= 2 end
  if btn("right") then x += 2 end
  if btn("up") then y -= 2 end
  if btn("down") then y += 2 end
  x = mid(0, x, 240)
  y = mid(16, y, 208)

  if hit(x, y, 16, 16, star.x, star.y, 12, 8) then
    score += 1
    show_score()
    sfx("coin")
    star.x = rnd(240)
    star.y = 24 + rnd(180)
  end
end

function draw()
  spr(1, x, y)
  spr(2, star.x, star.y)
end

@tune tune
C4 E4 G4 E4 F4 A4 C5 A4 G4 B4 D5 B4 C5 - G4 -

@sprite 1
................
..........111...
.........12221..
........1227221.
........12222aa.
...1111.1222211.
..12d2211222221.
.12222d22222d21.
1222d2222d22221.
.1122222222221..
...11d222d2211..
.....11111111...
......9...9.....
......9...9.....
.....99..99.....
................

@sprite 2
.....aa.....
....aaaa....
aaaaaaaaaaaa
.aaaaaaaaaa.
..aaaaaaaa..
..aaa..aaa..
.aa......aa.
```

What is new:

- `star = {x = 40, y = 60}` is a table: things that belong together, with names. You use them as `star.x` and `star.y`.
- `hit` tells if two boxes touch. It gets the place and the size of both.
- `rnd(240)` is a random number from 0 up to 240.
- `"STARS " .. score` joins text and a number.
- `sfx` plays a sound, and `music` plays the notes below `@tune`.
- `btnp` is only true at the moment when the button is pressed.

## Drawing and Sprites

There are two kinds of pictures, and the difference is important:

- **Drawings stay.** What `print`, `rectfill`, `line` and the others draw stays on the screen until something is drawn over it. Draw it when it changes, and not in every frame: the console is not that fast.
- **Sprites and the map do not stay.** Show them with `spr` and `map` in every `draw()`. They are fast, so use them for everything that moves.

## More

- [Everything in the language](starling-16-lua.md)
- [How the console works, and how to program it in C](starling-16-machine.md)
- [The games that are built in](https://github.com/Hexagon/hemulator/tree/main/crates/systems/starling/src/games): a shooter, a game with bricks and one with jumping
