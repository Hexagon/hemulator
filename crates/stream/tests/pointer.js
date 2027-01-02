// The mouse, the light gun and the keyboard for those who have none
'use strict';

const assert = require('assert');
const fs = require('fs');
const path = require('path');
const vm = require('vm');

let now = 1000;
let timer = null;
const read = (name) => fs.readFileSync(path.join(__dirname, '../web', name), 'utf8');
const names = 'Controls, Pointer, KEYBOARD, next_key, stick_speed, place_in, PLACES';
const all = vm.runInNewContext(`${read('controls.js')}\n${read('pointer.js')}\n${read('keyboard.js')}\n({ ${names} })`, {
  navigator: {}, performance: { now: () => now },
  setTimeout: (call) => { timer = call; return 1; }, clearTimeout: () => { timer = null; },
});
const check = (is, wanted) => assert.deepStrictEqual(JSON.parse(JSON.stringify(is)), wanted);

const sent = [];
const controls = new all.Controls((input) => sent.push(input));
const canvas = {
  width: 1000, height: 500, clientWidth: 2000, clientHeight: 1000,
  getBoundingClientRect: () => ({ left: 100, top: 0, width: 2000, height: 1000 }),
};
const cross = { style: {} };
const pointer = new all.Pointer(controls, () => canvas, cross);

// An arrow moves a little at once, and faster when it is held
const moved = (seconds) => {
  for (let i = 0; i < seconds * 250; ++i) {
    now += 4;
    pointer.look(0.004, []);
  }
  controls.send_move();
  return sent.splice(0).reduce((sum, { x }) => sum + x, 0);
};
pointer.arrow(39, [1, 0], true);
assert.strictEqual(moved(0), 8);
const [first, later] = [moved(0.25), moved(1) && moved(0.25)];
assert(first > 40 && first < 80 && later > 360 && later < 440, `${first} ${later}`);
pointer.arrow(39, [1, 0], false);
assert.strictEqual(moved(1), 0);

// A stick that rests a little beside the middle does nothing
check(all.stick_speed([0.1, -0.1]), [0, 0]);
check(all.stick_speed([0, -1]), [0, -1]);

// The button that is held for dragging
assert(pointer.toggle() && !pointer.toggle());
check(sent.splice(0).map(({ kind, button, down }) => [kind, button, down]), [['mouseButton', 1, true], ['mouseButton', 1, false]]);

// OK: a short press is a click. After a long one the button stays down until the next press.
const buttons = () => sent.splice(0).filter(({ kind }) => kind === 'mouseButton').map(({ down }) => down);
let said = 0;
const press = (down) => pointer.press(down, () => { ++said; });
press(true);
press(false);
assert.strictEqual(timer, null);
check(buttons(), [true, false]);
press(true);
timer();
press(false);
check([buttons(), said], [[true], 1]);
press(true);
press(false);
check(buttons(), [false]);
// With an arrow at the same time it ends with the key, as on a keyboard
press(true);
pointer.arrow(39, [1, 0], true);
timer();
press(false);
pointer.arrow(39, [1, 0], false);
check([buttons(), said], [[true, false], 1]);

// A light gun stays in the picture, and is sent when it is pressed
pointer.set(true);
pointer.move([0.25, -2]);
controls.send_aim();
controls.send_aim();
pointer.button(0, true);
pointer.button(2, true);
check(sent.splice(0), [{ kind: 'aim', at: [0.75, 0], down: false }, { kind: 'aim', at: [0.75, 0], down: true }]);
assert.strictEqual(cross.style.left, '1600px');
controls.let_go();
check(sent.splice(0), [{ kind: 'aim', at: null, down: false }]);

check(all.place_in(canvas.getBoundingClientRect(), 1100, 250), [0.5, 0.25]);
check(all.place_in(canvas.getBoundingClientRect(), 50, 250), null);

// The keyboard has every key of a real one but the number pad, once
const codes = all.KEYBOARD.flat().map(({ code }) => code);
assert.strictEqual(new Set(codes).size, codes.length);
const left_out = ['Numpad', 'NumLock', 'ScrollLock', 'Pause', 'PrintScreen', 'ContextMenu', 'IntlBackslash', 'Right'];
for (const [place, code] of Object.entries(all.PLACES)) {
  assert(codes.includes(code) || left_out.some((part) => place.includes(part)), place);
}
// From Q up to the digit above it, around the edges, and down to the space bar
const name = ([row, key]) => all.KEYBOARD[row][key].name;
const find = (wanted) => all.KEYBOARD.flatMap((row, y) => row.map(({ name: one }, x) => [one, [y, x]])).find(([one]) => one === wanted)[1];
assert.strictEqual(name(all.next_key(find('q'), [0, -1])), '2');
assert.strictEqual(name(all.next_key(find('a'), [0, 1])), 'z');
assert.strictEqual(name(all.next_key(find('b'), [0, 1])), 'Space');
assert.strictEqual(name(all.next_key(find('▶'), [1, 0])), 'Ctrl');
assert.strictEqual(name(all.next_key(find('▶'), [0, 1])), 'Del');
