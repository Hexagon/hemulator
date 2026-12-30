---
title: "Starling-16 Lua"
seo_title: "Starling-16 Lua Reference: All Functions and Examples"
description: "The language of Starling-16 games: variables, tables, pictures, maps, buttons, sounds, music and saves, with an example for each part."
parent: "Guides"
nav_order: 5
---

# Starling-16 Lua

Games for the [Starling-16](../user/systems/starling-16.md) are written in a small part of [Lua](https://www.lua.org). Hemulator makes code for the console's processor of them. If you have not made a game before, start with [the first game](starling-16-first-game.md).

## A Game

All parts of a game are in one text file with the extension `.s16`. The program begins at the top. After it, these functions are called, if the game has them:

| Function | When |
| --- | --- |
| `init()` | Once, at the start |
| `update()` | 60 times a second |
| `draw()` | After every `update()` |

If they take longer than a frame, the game gets slower. A game that does not finish a frame in five seconds is stopped.

## The Language

```lua
-- title: The language
-- This is a comment.
local speed = 2.5          -- a variable for this block or file
score = 0                  -- without `local`, the whole program sees it
score += 10                -- the same as score = score + 10
name = "Pip " .. score     -- text; .. joins it

if score > 100 then
  score = 0
elseif score == 10 and speed ~= 0 then
  score = 20
else
  score = 30
end

for i = 1, 10 do score += i end        -- 1, 2, 3 ... 10
for i = 10, 1, -2 do score += i end    -- 10, 8 ... 2
while score > 50 do score -= 7 end
repeat score += 1 until score > 60

function double(number)
  return number * 2
end

enemies = {}
add(enemies, {x = 10, y = 20})
add(enemies, {x = 30, y = 20})
for i, enemy in ipairs(enemies) do
  enemy.x += double(i)
end
print(enemies[2].x .. " " .. #enemies, 8, 8)
```

- **Numbers** are whole numbers, or have a fraction. Those with a fraction go from -32768 to 32767, with steps of 1/65536. Whole numbers go up to about 2 billion.
- **Math:** `+ - * / // % ^`. `//` divides and rounds down, and `%` is what is left. After `^` comes a whole number, as in `x ^ 2`.
- **Compare:** `== ~= < <= > >=`, and `and`, `or` and `not`.
- **Tables** are either lists, with numbers from 1, or records, with names. All values of a list have the same type.
- **`nil`** means that there is no value.

A variable always has the same type: a number cannot become a text later. If something does not fit, the console says so before the game starts.

### What Lua Has and This Has Not

Functions inside of functions, functions as values, methods with `:`, `pairs`, `goto`, more than one result of a function, and most of the library of Lua.

## Pictures

| Function | What it does |
| --- | --- |
| `cls([color])` | Erase all drawings, and give the background a color |
| `print(text, x, y, [color], [size], [back])` | Write text. Letters have places 8 dots apart, so 32 fit in a line. `back` is the color behind them. A number that changes needs it, or the old one stays visible |
| `textwidth(text, [size])` | How many dots wide a text is |
| `pset(x, y, [color])` | Draw a dot |
| `pget(x, y)` | The color of a dot that was drawn |
| `line(x1, y1, x2, y2, [color])` | A line |
| `rect(x, y, width, height, [color])` | A box |
| `rectfill(x, y, width, height, [color])` | A filled box |
| `circ(x, y, radius, [color])` | A circle |
| `circfill(x, y, radius, [color])` | A filled circle |

Drawings stay until something else is drawn there. Color 0 is see-through, so `rectfill` with color 0 erases.

The colors 0 to 15 are:

| 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| see-through | navy | purple | dark green | brown | dark gray | light gray | white |

| 8 | 9 | 10 (a) | 11 (b) | 12 (c) | 13 (d) | 14 (e) | 15 (f) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| red | orange | yellow | green | blue | lavender | pink | peach |

There are 16 rows with 16 colors each. Row 1, with the colors 16 to 31, is darker, row 2 is gray, row 3 is brighter, and the others have other hues. All 8 x 8 dots of a cell of the drawing have colors of the same row: the last one that was drawn there.

`pal(color, 0xRRGGBB)` changes a color. The console has 512 different ones and takes the nearest.

## Sprites

`spr(picture, x, y, [flipx], [flipy], [row], [width], [height])` shows a picture in this frame.

- `flipx` and `flipy` are `true` or `false`, and turn it around.
- `row` is the row of colors.
- `width` can be 1 or 2, and `height` 1, 2 or 4, for pictures that are bigger than 16 x 16 dots.

Sprites are in front of the map. A later sprite is in front of an earlier one. 128 fit on the screen, and about 16 beside each other.

`camera(x, y)` moves all sprites and maps that come after it, for games that are bigger than the screen. `camera()` puts it back.

Pictures are in the file, after the program:

```lua
-- title: Sprites
function draw()
  spr(1, 20, 20)
  spr(1, 50, 20, true)
  spr(1, 80, 20, false, false, 2)
  spr(2, 120, 20, false, false, 0, 2, 1)
end

@sprite 1
..88..
.8888.
888888
9.99.9

@sprite 2 32x16
bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
b..............................b
bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb

@palette
11 40C0FF
```

- `@sprite` has a number from 1 to 219, and up to 16 lines with up to 16 dots. A dot is `.` or a color from `1` to `f`.
- Behind the number there can be a size: `32x16`, `16x32`, `32x32`, `16x64` or `32x64`. The next numbers belong to such a picture too. Its number has to be a multiple of 2 for `32x16`, of 4 for a height of 32 and of 8 for a height of 64.
- `@palette` changes colors: a number and RRGGBB in each line. There are 256 colors, in 16 rows of 16. `row` of `spr` chooses the row, so each picture can have 15 colors of its own: with row 2, the dot `3` is color 2 × 16 + 3 = 35.

## Images

An image is a large picture for the drawings, such as a landscape. It is in the ROM and can have more than 15 colors.

`image(name, [x], [y])` draws it. `x` and `y` are rounded down to a multiple of 8.

```lua
-- title: Image
function init()
  image("hills")
  image("hills", 128, 64)
end

@image hills
1111111111111111 01
1111111111111111
1111111111122111
1111111111222211
1111111112222221
1112211122222222
1122221222222222
2222222222222222

@palette
1 4080FF
2 40A040
17 80C0FF
18 206020
```

- `@image` has lines of dots, all of the same width: a multiple of 8, up to 256. There can be up to 224 lines.
- In the lines 1, 9, 17 and so on, there can be a space and a letter or number for every 8 dots: the row of colors, from `0` to `f`, of that block of 8 x 8 dots.
- An image takes the place of what was there, also where its dots are `.`. One for the whole screen takes several frames, so draw it in `init`.
- A game in Lua has 192 KB for its program, pictures and images together. An image for the whole screen has 29 KB.

## Maps

A map is made of pictures, and up to 128 wide and 64 high. It is behind the drawings and the sprites.

| Function | What it does |
| --- | --- |
| `map([x], [y])` | Show the map in this frame, from this dot on |
| `mget(x, y)` | The number of the picture at a place of the map, from 0 |
| `mset(x, y, picture)` | Change it |
| `loadmap(name)` | Take another map of the file. The first one is there from the start |

```lua
-- title: Map
x = 0

function update()
  if btn("right") then x += 1 end
end

function draw()
  camera(x, 0)
  map()
  spr(2, 32, 32)
end

@tile # 1

@map level
....................
..#....#....#....#..
....................
####################

@sprite 1
bbbbbbbbbbbbbbbb
4444444444444444
4444444444444444
4444444444444444

@sprite 2
aaaa
aaaa
```

`@tile` says which picture a letter of the map is. `.` is empty. Any letter will do, also one such as `Ö` or `→`. Behind the picture there can be its row of colors in the map: `@tile # 1 3`. A row cannot begin with `--` or `@`.

## Layers and Strips

| Function | What it does |
| --- | --- |
| `behind([yes])` | Put the drawings behind the map, or in front of it again with `behind(false)`. Erases the drawings |
| `strip(line, x, [y])` | In this frame, move the drawings from this line of the screen on: `x` dots to the left and `y` dots up |
| `layer(name, x, y, [row])` | In this frame, show a layer from line `y` on, `x` dots to the left, with a row of colors. Needs `behind` |

Call `behind` in `init`, since it takes a few frames. After that, everything that you draw is a background, such as mountains and sky, with the map and all sprites over it. Text is a drawing too, so a map without holes covers it.

A strip goes on until the next one, and the drawings begin again on the other side of the screen. `strip(0, x)` moves all of them. With many strips you get:

- **Depth**: far mountains move slower than near ones.
- **Water, heat and waves**: each strip moves a little to the left or to the right.
- **Roads**: draw a straight road once, and bend it with the strips.
- **Mirrors**: with `y`, a line of the screen shows another line of the drawing.

`strip` does not move the map or the sprites, and `camera` does not move the drawings.

```lua
-- title: The Sea
wave = {}

function init()
  cls(1)
  behind()
  rectfill(0, 80, 256, 40, 2)
  circfill(128, 100, 45, 10)
  rectfill(0, 144, 256, 5, 12)
  for n = 1, 32 do wave[n] = flr(sin(n * pi / 16) * 4) end
end

function draw()
  -- Every second line of the sea shows a line from above it
  for line = 150, 222, 2 do
    strip(line, wave[(line + frame() // 2) % 32 + 1], 298 - 2 * line)
  end
end
```

### Layers in Front of Each Other

Strips never overlap. A `layer` does: it is in front of the drawings and behind the map and the sprites. It has holes, so you see a mountain between two trees, and the trees glide past it.

```lua
-- title: Two Hills
function init()
  cls(12)
  behind()
  circfill(128, 140, 60, 5)
  rectfill(0, 152, 256, 72, 3)
end

function draw()
  strip(0, frame() // 4)
  strip(152, frame())
  layer("bushes", frame(), 120)
end

@layer bushes
................................................................................................................................................................................................................................................................
.............3333333.........................................................3333333.........................................................3333333.........................................................3333333............................................
...........33333333333.....................................................33333333333.....................................................33333333333.....................................................33333333333..........................................
..........3333333333333...................................................3333333333333...................................................3333333333333...................................................3333333333333.........................................
.........333333333333333.................................................333333333333333.................................................333333333333333.................................................333333333333333........................................
........33333333333333333...............................................33333333333333333...............................................33333333333333333...............................................33333333333333333.......................................
.......3333333333333333333.............................................3333333333333333333.............................................3333333333333333333.............................................3333333333333333333......................................
.......3333333333333333333.............................................3333333333333333333.............................................3333333333333333333.............................................3333333333333333333......................................
......333333333333333333333...........................................333333333333333333333...........................................333333333333333333333...........................................333333333333333333333.....................................
.....33333333333333333333333.........................................33333333333333333333333.........................................33333333333333333333333.........................................33333333333333333333333....................................
.....33333333333333333333333.........................................33333333333333333333333.........................................33333333333333333333333.........................................33333333333333333333333....................................
....3333333333333333333333333.......................................3333333333333333333333333.......................................3333333333333333333333333.......................................3333333333333333333333333...................................
....3333333333333333333333333.......................................3333333333333333333333333.......................................3333333333333333333333333.......................................3333333333333333333333333...................................
....3333333333333333333333333.......................................3333333333333333333333333.......................................3333333333333333333333333.......................................3333333333333333333333333...................................
...333333333333333333333333333.....................................333333333333333333333333333.....................................333333333333333333333333333.....................................333333333333333333333333333..................................
...333333333333333333333333333.....................................333333333333333333333333333.....................................333333333333333333333333333.....................................333333333333333333333333333..................................
...333333333333333333333333333.....................................333333333333333333333333333.....................................333333333333333333333333333.....................................333333333333333333333333333..................................
..33333333333333333333333333333...................................33333333333333333333333333333...................................33333333333333333333333333333...................................33333333333333333333333333333.................................
..33333333333333333333333333333...................................33333333333333333333333333333...................................33333333333333333333333333333...................................33333333333333333333333333333.................................
..33333333333333333333333333333...................................33333333333333333333333333333...................................33333333333333333333333333333...................................33333333333333333333333333333.................................
..33333333333333333333333333333...................................33333333333333333333333333333...................................33333333333333333333333333333...................................33333333333333333333333333333.................................
.3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333................................
.3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333................................
.3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333................................
.3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333................................
.3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333................................
.3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333................................
.3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333................................
.3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333................................
.3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333................................
.3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333................................
.3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333.................................3333333333333333333333333333333................................
```

A layer has 256 to 512 dots in a line, in steps of 32, and up to 64 lines. It goes around the screen as a strip does. The last layer that you show is in front.

- For a landscape, make only the upper edge a layer. What is below it is a drawing, with a strip that has the same `x`.
- Layers are made of sprites, 32 dots wide each. There can be 64 in a frame, and 8 on a line, so leave at least one of these pieces empty if the layer is 256 dots wide and moves.
- A game that shows layers has 64 other sprites instead of 128.
- The pictures of a layer do not use numbers of `@sprite`.
- Layers hide drawings, also text. Write where there is no layer, or use the map or sprites.

## Buttons

- `btn(button, [player])` is true while the button is held.
- `btnp(button, [player])` is true in the frame when it is pressed.

The buttons are `"up"`, `"down"`, `"left"`, `"right"`, `"a"`, `"b"`, `"x"`, `"y"`, `"l"`, `"r"`, `"start"` and `"select"`. `player` is 1 or 2.

`hit(x1, y1, width1, height1, x2, y2, width2, height2)` is true if two boxes touch.

## Sound

There are six voices, from 0 to 5.

| Function | What it does |
| --- | --- |
| `sfx(sound, [voice])` | Play one of these: `"jump"`, `"coin"`, `"shoot"`, `"laser"`, `"boom"`, `"hit"`, `"blip"`, `"select"`, `"powerup"`, `"die"`, `"bounce"` |
| `tone(voice, note, [frames], [wave], [volume])` | Play a note, such as `"C4"`, `"F#5"` or `"Bb3"`, or a number of hertz |
| `music(voice, notes, [speed], [wave], [volume], [again])` | Play a tune, again and again if `again` is not `false`. `speed` is how many frames a note has |
| `stop([voice])` | Stop a voice, or all |
| `playing(voice)` | Whether a tune plays |

The waves are `"square"`, `"pulse"`, `"triangle"`, `"saw"`, `"sine"` and `"noise"`. Only the voices 4 and 5 have noise. The volume goes from 0 to 1.

In a tune, `-` holds the note before it and `.` is a pause. Tunes and waves can be in the file:

```lua
-- title: Sound
music(0, melody, 10, "organ")
music(1, "C3 . G2 .", 10, "triangle", 0.6)

@tune melody
C4 E4 G4 -
A4 G4 E4 .

@wave organ
16 24 30 31 28 22 18 18 22 26 27 24 18 12 9 10
13 14 11 6 3 3 6 9 9 5 1 0 3 9 14 16
```

A wave is 32 numbers from 0 to 31.

## Numbers and Text

| Function | What it gives |
| --- | --- |
| `flr(n)`, `ceil(n)` | Rounded down, or up |
| `abs(n)`, `sgn(n)` | Without its sign, or only the sign: -1, 0 or 1 |
| `min(a, b, ...)`, `max(a, b, ...)` | The smallest or the biggest |
| `mid(a, b, c)` | The one in the middle, to keep a number between two others |
| `sqrt(n)`, `sin(n)`, `cos(n)`, `atan2(y, x)`, `pi` | A turn has 2 * pi |
| `rnd([n])` | A random number from 0 up to n, or 1 |
| `str(value)` | The value as a text |
| `sub(text, first, [last])` | A part of a text |
| `frame()`, `time()` | Frames or seconds since the start |

## Lists

| Function | What it does |
| --- | --- |
| `add(list, value, [place])` | Put a value at the end, or at a place |
| `remove(list, [place])` | Take out the last one, or the one at a place, and give it back |
| `sort(list)` | Sort numbers, the smallest first |
| `#list` | How many there are |

To remove things from a list in a loop, go through it backwards:

```lua
-- title: Lists
shots = {}
for i = 1, 5 do add(shots, {y = i * 40}) end

function update()
  for i = #shots, 1, -1 do
    shots[i].y -= 2
    if shots[i].y < 0 then remove(shots, i) end
  end
end
```

## Saves

`save(slot, number)` keeps a whole number after the console is turned off, and `load(slot)` gets it back. There are 1024 slots, from 0. An empty slot is `nil`:

```lua
-- title: Saves
best = load(0) or 0
best += 1
save(0, best)
print("Played " .. best .. " times", 8, 8)
```

Do not save in every frame: it takes time, and a real chip wears out.

## If a Game Is Slow

The processor has about 179,000 clocks for a frame. These are rough numbers:

| What | Clocks |
| --- | --- |
| `a + b` | 50 |
| `a * b` with fractions, if one of them is between -1 and 1 | 250 to 400 |
| `a * b` with other fractions | 500 |
| `a / b` with fractions | 1,100 |
| `spr` | 1,100 |
| `strip` | 650, most of it while the screen is drawn |
| `layer` | 4,000. The first time 5,000 more for each 32x32 dots |
| `print` with 8 new letters | 22,000 to 29,000 |
| `print` with 8 letters that are there already | 3,000 |

What helps:

- Draw only what changes. `rectfill` over a large part of the screen takes several frames.
- Use a strip for every second line instead of every line.
- Multiply by `0.1` instead of dividing by 10.
- Copy a global variable to a `local` one before a long loop. The processor keeps those in its registers.

## Mistakes

| Message | What to do |
| --- | --- |
| This is nil: it has no value yet | Give the variable a value before you use it, or ask with `if thing ~= nil` |
| this never gets a table | The variable is used as a table, but nothing puts one into it: `enemies = {}` |
| this is a number, but it was text elsewhere | Use another variable, or `str(number)` |
| Nothing can be divided by 0 | Ask before you divide |
| This is too far behind the end of the list | New values come directly after the last one. Use `add` |
| This never ends | A `while` or `repeat` waits for something that does not happen |
| A function calls itself too often | It needs a condition that ends it |
| The memory is full | Too much is kept in tables. Use `remove` for what is gone |

`fail(text)` stops the game with a message of your own, which helps to find mistakes.
