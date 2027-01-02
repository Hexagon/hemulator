// A keyboard on the screen for those who have none: a remote control or a gamepad walks over
// the keys. Phones have their own, see touch.js.
'use strict';

// Each row has keys as [name, code, width, name with Shift], and a width of 1 is left out
const key_row = (...keys) => keys.map(([name, code, width = 1, shifted]) => ({ name, code, width, shifted }));
const letters = (text) => [...text].map((letter) => [letter.toLowerCase(), letter.charCodeAt(0), 1, letter]);
const KEYBOARD = [
  key_row(['Esc', 27], ...Array.from({ length: 12 }, (_, i) => [`F${i + 1}`, 0x70 + i]), ['Ins', 0x2d], ['Del', 0x2e]),
  key_row(['`', 0xc0, 1, '~'], ...[...'1234567890'].map((digit, i) => [digit, digit.charCodeAt(0), 1, '!@#$%^&*()'[i]]), ['-', 0xbd, 1, '_'], ['=', 0xbb, 1, '+'], ['⌫', 8, 2]),
  key_row(['Tab', 9, 1.5], ...letters('QWERTYUIOP'), ['[', 0xdb, 1, '{'], [']', 0xdd, 1, '}'], ['\\', 0xdc, 1.5, '|']),
  key_row(['Caps', 0x14, 1.75], ...letters('ASDFGHJKL'), [';', 0xba, 1, ':'], ['\'', 0xde, 1, '"'], ['Enter', 13, 2.25]),
  key_row(['Shift', 0x10, 2], ...letters('ZXCVBNM'), [',', 0xbc, 1, '<'], ['.', 0xbe, 1, '>'], ['/', 0xbf, 1, '?'], ['Home', 0x24], ['▲', 38], ['End', 0x23]),
  key_row(['Ctrl', 0x11, 1.5], ['Win', 0x5b, 1.25], ['Alt', 0x12, 1.25], ['Space', 32, 6], ['PgUp', 0x21], ['PgDn', 0x22], ['◀', 37], ['▼', 40], ['▶', 39]),
];
// Ctrl, Win, Alt and Shift stay down until the next key
const STAYS = new Set([0x10, 0x11, 0x12, 0x5b]);
// Long enough for a computer that looks at its keyboard 50 times a second
const PRESS_TIME = 50;

// The place that is next to another one, as [row, key], with a step of -1, 0 or 1 each way.
// Up and down go to the key that is above or below the middle.
function next_key([row, key], [x, y]) {
  if (x) return [row, (key + x + KEYBOARD[row].length) % KEYBOARD[row].length];
  const before = KEYBOARD[row].slice(0, key).reduce((sum, { width }) => sum + width, 0);
  const middle = before + KEYBOARD[row][key].width / 2;
  const to = (row + y + KEYBOARD.length) % KEYBOARD.length;
  let end = 0;
  const found = KEYBOARD[to].findIndex(({ width }) => (end += width) > middle);
  return [to, found < 0 ? KEYBOARD[to].length - 1 : found];
}

class Keyboard {
  // `controls` gets the keys
  constructor(root, controls) {
    this.root = root;
    this.controls = controls;
    this.at = [2, 1];
    this.down = new Set();
    this.keys = KEYBOARD.map((row) => {
      const line = root.appendChild(document.createElement('div'));
      return row.map((key) => {
        const element = line.appendChild(document.createElement('span'));
        element.style.flexGrow = key.width;
        element.addEventListener('pointerdown', (event) => {
          event.preventDefault();
          this.press(key.code);
        });
        return { ...key, element };
      });
    });
    root.appendChild(document.createElement('p'));
  }

  is_open() {
    return document.documentElement.classList.contains('keyboard');
  }

  open(help) {
    document.documentElement.classList.add('keyboard');
    this.root.lastChild.textContent = help;
    this.draw();
  }

  close() {
    document.documentElement.classList.remove('keyboard');
    this.let_go();
  }

  let_go() {
    for (const code of this.down) this.controls.press(code, false);
    this.down.clear();
    this.draw();
  }

  walk(step) {
    this.at = next_key(this.at, step);
    this.draw();
  }

  press(code = this.keys[this.at[0]][this.at[1]].code) {
    if (STAYS.has(code)) {
      if (this.down.delete(code)) this.controls.press(code, false);
      else {
        this.down.add(code);
        this.controls.press(code, true);
      }
      return this.draw();
    }
    // The same one again, before it was released
    if (this.controls.held.has(code)) this.controls.press(code, false);
    this.controls.press(code, true);
    setTimeout(() => {
      this.controls.press(code, false);
      this.let_go();
    }, PRESS_TIME);
  }

  draw() {
    const shift = this.down.has(0x10);
    this.keys.forEach((row, y) => row.forEach(({ name, shifted, code, element }, x) => {
      element.textContent = shift && shifted ? shifted : name;
      element.classList.toggle('here', y === this.at[0] && x === this.at[1]);
      element.classList.toggle('held', this.down.has(code));
    }));
  }
}
