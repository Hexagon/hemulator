# Starling-16

A made-up 16-bit console. It never existed, so its games aren't machine
code: they're programs in a small, easy language in the style of Lua, kept in
plain text files ending in `.s16`. Open one in Hemulator and it runs.

- **Screen:** 256 × 224 pixels, 256 colors, 60 frames a second
- **Sprites:** 255 pictures of 16 × 16 pixels, drawn at any size, flipped
  and in any of 16 palette rows
- **Map:** 128 × 64 cells of sprites, for levels
- **Sound:** 4 voices with square, pulse, triangle, saw, sine and noise
  waves; sound effects and tunes
- **Pad:** up, down, left, right, A, B, X, Y, L, R, Start, Select

Without a cartridge the console starts a menu of its three built-in games:
*Star Blaster*, *Brick Bounce* and *Pip's Big Jump*. Their programs are in
[`src/games/`](src/games/), so you can read how they're made. In a built-in
game, Start + Select goes back to the menu.

## Your first game

Save this as `hello.s16` (it is also in [`carts/hello.s16`](carts/hello.s16)) and open it in Hemulator:

```lua
-- title: Hello
x, y = 120, 100

function update()
  if btn("left") then x -= 2 end
  if btn("right") then x += 2 end
  if btn("up") then y -= 2 end
  if btn("down") then y += 2 end
  if btnp("a") then sfx("jump") end
end

function draw()
  cls(1)
  print("Hello! Move me with the arrows", 40, 20, 7)
  spr(1, x, y)
end

@sprite 1
.....aaaaaa.....
...aaaaaaaaaa...
..aaa1aaaa1aaa..
..aaaaaaaaaaaa..
..aa8aaaaaa8aa..
...aa888888aa...
.....aaaaaa.....
```

The console runs the program from the top once, then `init()` if there is
one. After that, every frame it calls `update()` (move things) and then
`draw()` (draw them).

If the game has a mistake, the console shows what went wrong and on which
line. Fix the file, then open it again or press Start.

## Sprites and colors

A line `@sprite N` (N from 1 to 255) is followed by up to 16 rows of up to 16
pixels:

- `.` (or `0`) is see-through
- `1` to `9` and `a` to `f` are colors 1 to 15

Colors 0 to 15:

| 0 black | 1 navy | 2 purple | 3 dark green | 4 brown | 5 dark gray | 6 light gray | 7 white |
|---|---|---|---|---|---|---|---|
| **8 red** | **9 orange** | **a/10 yellow** | **b/11 green** | **c/12 blue** | **d/13 lavender** | **e/14 pink** | **f/15 peach** |

The palette has 16 rows of 16 colors (0–255):

- Row 1 (16–31) is the same colors darker.
- Row 2 is gray.
- Row 3 is lighter.
- The other rows shift the colors around the color wheel.

`spr(n, x, y, false, false, 1)` draws a sprite in row 1, for example for a
shadow. Change any color with `pal(n, 0xRRGGBB)`, or in the file:

```
@palette
1 102040
12 33aaff
```

## The language

```lua
-- a comment
local speed = 2            -- a variable (local: only in this block)
score = 0                  -- without local: seen everywhere
score += 10                -- also -=  *=  /=  ..=
name = "Pip" .. " " .. 3   -- .. joins text ("+" works too)

if score > 100 and not dead then
  ...
elseif score == 50 then    -- ~= or != means "not equal"
  ...
else
  ...
end

for i = 1, 10 do ... end           -- 1, 2, ... 10
for i = 10, 1, -1 do ... end       -- counting down
while x < 5 do ... end
repeat ... until x >= 5

enemies = {}                       -- a table (a list)
add(enemies, {x = 10, y = 20})     -- tables also have named fields
for i, e in ipairs(enemies) do     -- every item of a list
  e.x += 1
end
for key, value in pairs(t) do ... end
print(#enemies)                    -- # counts

function hit(a, b)
  return abs(a.x - b.x) < 8 and abs(a.y - b.y) < 8
end

player = {x = 0}
function player:move(dx)           -- self is the table
  self.x += dx
end
player:move(3)
```

Numbers:
- Math: `+ - * / // %` and `^`; `//` rounds down.
- Compare: `== ~= < <= > >=`.
- Logic: `and`, `or`, `not`. Only `nil` and `false` count as false.

## Functions

**Picture**

| | |
|---|---|
| `cls([c])` | fill the screen with a color (0 if none) |
| `pset(x, y, c)` / `pget(x, y)` | set / read a pixel |
| `line(x0, y0, x1, y1, c)` | a line |
| `rect(x, y, w, h, c)` / `rectfill(...)` | a box / a filled box |
| `circ(x, y, r, c)` / `circfill(...)` | a circle / a filled circle |
| `spr(n, x, y, [flipx], [flipy], [row], [size])` | a sprite; size 2 = twice as big |
| `print(text, x, y, [c], [size])` | text; gives back its width |
| `textwidth(text, [size])` | how wide text is |
| `camera([x], [y])` | move everything drawn after it (for scrolling) |
| `pal(n, 0xRRGGBB)` | change a color |
| `mset(x, y, n)` / `mget(x, y)` | set / read a map cell |
| `map([cx], [cy], [x], [y], [w], [h])` | draw part of the map |

**Buttons:** `btn("a")` is true while the button is held. `btnp("a")` is
true only in the frame it's pressed. The names are `up`, `down`, `left`,
`right`, `a`, `b`, `x`, `y`, `l`, `r`, `start` and `select`.

**Sound**

| | |
|---|---|
| `sfx(name, [voice])` | `jump`, `coin`, `shoot`, `laser`, `boom`, `hit`, `blip`, `select`, `powerup`, `die`, `bounce` |
| `tone(voice, note, [frames], [wave], [volume])` | one note: `"C4"`, `"F#5"`, `"Bb3"` or a pitch in Hz |
| `music(voice, notes, [speed], [wave], [volume], [loop])` | a tune, like `"C4 E4 G4 - . C5"`: `-` holds the note, `.` is a rest; speed is frames a note |
| `stop([voice])` | stop a voice (or all) |

The waves are `square`, `pulse`, `triangle`, `saw`, `sine` and `noise`. The
voices are 0 to 3.

**Numbers:**
- Rounding and limits: `flr`, `ceil`, `round`, `abs`, `sgn`, `min`, `max`,
  `mid(a, b, c)` (keeps b between a and c).
- Math: `sqrt`, `sin`, `cos`, `atan2(y, x)`, `pi`.
- Random: `rnd([n])` gives a random number from 0 up to n; `rndi(a, b)`
  gives a whole number from a to b.

**Text:** `str(x)`, `num(text)`, `sub(text, from, [to])`, `upper`, `lower`,
`type(x)`

**Tables:**
- `add(t, v)` adds to the end.
- `del(t, v)` removes the first item equal to v.
- `remove(t, [i])` removes the item at position i (the last if none).
- `insert(t, i, v)`, `count(t)`.
- `sort(t, [function(a, b) return a < b end])`.

**Limits:** a game that never finishes a frame stops with an error. So do more
than 200 functions that call each other, a text of more than 100,000 letters
and a table with more than 200,000 entries.

**Time:** `time()` gives the seconds since the game started; `frame()`
gives the number of frames.
