// Buttons, mouse and keyboard on a touch screen
'use strict';

// How far outside a button a finger still holds it, in parts of its size. Between two it
// holds both.
const REACH = 1.35;
const TAP = { time: 250, distance: 10 };
// Long enough for a computer that looks at its keyboard 50 times a second
const KEY_TIME = 50;
// What a press of these does is for the next key
const MODIFIERS = { Ctrl: 0x11, Alt: 0x12, Shift: 0x10, Win: 0x5b };
const KEYS = {
  Esc: 27, Tab: 9, ...MODIFIERS, Space: 32, Enter: 13, '◀': 37, '▲': 38, '▼': 40, '▶': 39,
  Del: 0x2e, Ins: 0x2d, Home: 0x24, End: 0x23, PgUp: 0x21, PgDn: 0x22,
};
for (let i = 0; i < 12; ++i) KEYS[`F${i + 1}`] = 0x70 + i;

// The keys of a US keyboard, without and with Shift, and where å, ä and ö are on a Swedish one
const TEXT = { '\n': [13], ' ': [32], '\t': [9], å: [0xdb], ä: [0xde], ö: [0xba] };
const pair = (code, plain, shifted) => {
  TEXT[plain] = [code];
  TEXT[shifted] = [code, true];
};
for (let i = 0; i < 26; ++i) pair(65 + i, String.fromCharCode(97 + i), String.fromCharCode(65 + i));
[...')!@#$%^&*('].forEach((sign, i) => pair(48 + i, String(i), sign));
[0xba, 0xbb, 0xbc, 0xbd, 0xbe, 0xbf, 0xc0, 0xdb, 0xdc, 0xdd, 0xde].forEach((code, i) => pair(code, ';=,-./`[\\]\''[i], ':+<_>?~{|}"'[i]));
for (const letter of 'åäö') TEXT[letter.toUpperCase()] = [TEXT[letter][0], true];

// The keys for a text, as [code, with Shift]
const keys_of = (text) => [...text].map((letter) => TEXT[letter]).filter(Boolean);

// What was typed, from what a field had and has now: how many letters are gone from its end,
// and the new ones. The keyboard of a phone changes words afterwards.
function typed(before, now) {
  let same = 0;
  while (same < before.length && before[same] === now[same]) ++same;
  return [before.length - same, now.slice(same)];
}

// Up, down, left and right from the middle of a cross, which has eight directions
function cross_values([x, y], radius) {
  if (Math.hypot(x, y) < radius * 0.2) return [0, 0, 0, 0];
  const near = Math.hypot(x, y) * Math.sin(Math.PI / 8);
  return [y < -near, y > near, x < -near, x > near].map(Number);
}

// The same from where the finger came down on a stick
function stick_values([x, y], radius) {
  const long = Math.max(radius, Math.hypot(x, y));
  const part = (value) => Math.round(Math.max(0, value / long) * 100) / 100;
  return [part(-y), part(y), part(-x), part(x)];
}

// How far a point is from a button, where 1 is its edge. One that is wider than high has
// round ends.
function distance({ left, top, width, height }, x, y) {
  const radius = Math.min(width, height) / 2;
  const beside = (value, start, size) => Math.max(0, Math.abs(value - start - size / 2) - size / 2 + radius);
  return Math.hypot(beside(x, left, width), beside(y, top, height)) / radius;
}

class Touch {
  // `root` is the element for all of it. `controls` gets the mouse and the keys.
  constructor(root, controls, open_menu) {
    this.root = root;
    this.controls = controls;
    this.fingers = new Map();
    this.sent = '{}';
    this.tapped = 0;
    // How large one is, when the page is wider than the screen
    this.pixel = 1;
    this.sticky = new Set();
    this.to_type = [];
    this.show({ groups: [], pointer: false, aim: false, keyboard: false });

    const on = (name, act) => root.addEventListener(name, (event) => {
      if (event.target.closest('#bar, #typed')) return;
      // Or the browser makes a mouse of it
      event.preventDefault();
      if (event.pointerType !== 'mouse') act(event);
    });
    on('pointerdown', (event) => this.down(event));
    on('pointermove', (event) => this.move(event));
    on('pointerup', (event) => this.up(event));
    on('pointercancel', (event) => this.up(event, true));
    root.querySelector('#to-menu').addEventListener('click', open_menu);
    root.querySelector('#to-type').addEventListener('click', () => this.type(!this.is_typing()));
    root.querySelector('#to-keypad').addEventListener('click', () => root.classList.toggle('keypad'));

    this.field = root.querySelector('#typed');
    this.empty_field();
    this.field.addEventListener('input', (event) => {
      const [gone, text] = typed(this.before, this.field.value);
      this.before = this.field.value;
      this.to_type.push(...Array(gone).fill([8]), ...keys_of(text));
      this.type_next();
      if (!event.isComposing) this.empty_field();
    });
    this.field.addEventListener('compositionend', () => this.empty_field());
  }

  // What the server has for the app
  show({ groups, pointer, aim, keyboard }) {
    this.let_go();
    this.pointer = pointer;
    this.aims = aim;
    this.parts = [];
    for (const place of this.root.querySelectorAll('.place')) place.textContent = '';
    for (const { place, kind, rows } of groups) {
      const box = Object.assign(document.createElement('div'), { className: `group ${kind}` });
      box.style.setProperty('--columns', Math.max(...rows.map((row) => row.length)));
      const ids = rows.flat().map((button) => button && button.id);
      if (kind !== 'buttons') this.parts.push({ place, kind, ids, element: box });
      for (const button of rows.flat()) {
        const element = document.createElement('span');
        element.textContent = button ? button.label : '';
        if (!button) element.className = 'gap';
        else if (kind === 'buttons') this.parts.push({ place, kind, ids: [button.id], element });
        box.append(element);
      }
      if (kind === 'stick') box.append(document.createElement('i'));
      this.root.querySelector(`.place.${place}`).append(box);
    }
    this.root.querySelector('#to-type').hidden = !keyboard;
    this.root.querySelector('#to-keypad').hidden = !groups.some(({ place }) => place === 'keypad');
    this.root.classList.remove('keypad');
    this.root.classList.toggle('pointer', pointer);

    const keys = Object.entries(KEYS).map(([name, code]) => {
      const element = Object.assign(document.createElement('span'), { textContent: name });
      this.parts.push({ place: 'keys', kind: 'key', code, sticky: name in MODIFIERS, element });
      return element;
    });
    // The browser of older TVs has no replaceChildren
    const row = this.root.querySelector('#keys');
    row.textContent = '';
    row.append(...keys);
  }

  // The controls that a finger at this place is for, the nearest one first
  near(x, y) {
    const all = this.parts.map((part) => [distance(part.element.getBoundingClientRect(), x, y), part]);
    // What is not shown has no size
    return all.filter(([far]) => far <= REACH).sort((a, b) => a[0] - b[0]).map(([, part]) => part);
  }

  down({ pointerId, clientX: x, clientY: y }) {
    const [part] = this.near(x, y);
    const finger = { part, x, y, start: [x, y], since: Date.now(), values: {}, moved: false };
    if (part && part.kind === 'key') this.press(finger);
    else if (!part && this.aims) this.aim(finger);
    else if (!part && this.pointer) this.point(finger);
    this.fingers.set(pointerId, finger);
    this.follow(finger);
    this.tell();
  }

  move({ pointerId, clientX: x, clientY: y }) {
    const finger = this.fingers.get(pointerId);
    if (!finger) return;
    const moved = [x - finger.x, y - finger.y];
    [finger.x, finger.y] = [x, y];
    if (finger.points) this.drag(finger, moved);
    if (finger.aims) this.controls.aim(this.place(finger));
    this.follow(finger);
    this.tell();
  }

  up({ pointerId }, cancelled = false) {
    const finger = this.fingers.get(pointerId);
    if (!finger) return;
    this.fingers.delete(pointerId);
    if (finger.release) finger.release();
    if (finger.points) this.lift(finger, cancelled);
    if (finger.aims) this.stop_aiming(finger, cancelled);
    this.tell();
  }

  // What a finger holds where it is now
  follow(finger) {
    const { part, x, y, start } = finger;
    if (!part || part.kind === 'key') return;
    if (part.kind === 'buttons') {
      // It may slide to another one on the same side
      const held = this.near(x, y).filter(({ kind, place }) => kind === 'buttons' && place === part.place);
      finger.values = Object.fromEntries(held.map(({ ids: [id] }) => [id, 1]));
      return;
    }
    const { left, top, width } = part.element.getBoundingClientRect();
    const middle = part.kind === 'cross' ? [left + width / 2, top + width / 2] : start;
    const way = [x - middle[0], y - middle[1]];
    const values = part.kind === 'cross' ? cross_values(way, width / 2) : stick_values(way, width * 0.4);
    finger.values = Object.fromEntries(part.ids.map((id, i) => [id, values[i]]).filter(([, value]) => value));
  }

  // Send what all fingers hold, if it is something else than before
  tell() {
    const values = {};
    for (const finger of this.fingers.values()) {
      for (const [id, value] of Object.entries(finger.values)) values[id] = Math.max(value, values[id] || 0);
    }
    const text = JSON.stringify(values);
    if (text === this.sent) return;
    this.sent = text;
    this.controls.send({ kind: 'hold', values });
    for (const { kind, ids, element } of this.parts) {
      if (kind === 'key') continue;
      if (kind === 'buttons') element.classList.toggle('held', ids[0] in values);
      const [up, down, left, right] = ids.map((id) => values[id] || 0);
      if (kind === 'cross') [...element.children].forEach((child, i) => child.classList.toggle('held', ids[i] in values));
      if (kind === 'stick') element.lastChild.style.transform = `translate(${(right - left) * 60}%, ${(down - up) * 60}%)`;
    }
  }

  // ---- A light gun or a pen: the finger is on the place

  place({ x, y }) {
    return place_in(document.getElementById('screen').getBoundingClientRect(), x, y);
  }

  aim(finger) {
    if ([...this.fingers.values()].some((other) => other.aims)) return;
    finger.aims = true;
    this.controls.aim(this.place(finger), true);
  }

  // It stays where it was, as a game looks at the place after the shot
  stop_aiming(finger, cancelled) {
    const stop = () => this.controls.aim(this.controls.aims.at, false);
    const wait = KEY_TIME - Date.now() + finger.since;
    if (cancelled || wait <= 0) stop();
    else setTimeout(stop, wait);
  }

  // ---- The mouse: the rest of the screen is like the pad of a laptop

  pointing() {
    return [...this.fingers.values()].filter((finger) => finger.points);
  }

  point(finger) {
    finger.points = true;
    const others = this.pointing();
    if (others.length) {
      // Two fingers are the other button, or turn the wheel
      for (const other of [finger, ...others]) other.pair = true;
      finger.second = true;
    } else if (finger.since - this.tapped < TAP.time) {
      // A tap and then a finger that stays drags, or clicks twice
      finger.drags = true;
      this.controls.mouse_button(0, true);
    }
  }

  drag(finger, [x, y]) {
    if (Math.hypot(finger.x - finger.start[0], finger.y - finger.start[1]) > TAP.distance * this.pixel) finger.moved = true;
    if (finger.pair) {
      if (!finger.second) return;
      finger.turned = (finger.turned || 0) + y;
      const steps = Math.trunc(finger.turned / (20 * this.pixel));
      finger.turned -= steps * 20 * this.pixel;
      for (let i = 0; i < Math.abs(steps); ++i) this.controls.wheel({ deltaY: -steps });
      return;
    }
    const screen = document.getElementById('screen');
    const scale = Math.max(1, screen.width / screen.clientWidth) * 1.3;
    this.controls.mouse_move({ movementX: x * scale, movementY: y * scale });
  }

  lift(finger, cancelled) {
    if (finger.drags) return this.controls.mouse_button(0, false);
    const is_tap = !cancelled && !finger.moved && Date.now() - finger.since < TAP.time;
    if (!is_tap || (finger.pair && !finger.second)) return;
    const button = finger.second ? 2 : 0;
    if (!finger.second) this.tapped = Date.now();
    this.controls.mouse_button(button, true);
    setTimeout(() => this.controls.mouse_button(button, false), KEY_TIME);
  }

  // ---- The keyboard

  is_typing() {
    return this.root.classList.contains('typing');
  }

  type(on) {
    this.root.classList.toggle('typing', on);
    if (on) this.field.focus({ preventScroll: true });
    else this.field.blur();
  }

  // Something has to be there, or the phone does not tell that the player deletes
  empty_field() {
    this.before = this.field.value = ' '.repeat(50);
    this.field.setSelectionRange(50, 50);
  }

  press(finger) {
    const { code, sticky, element } = finger.part;
    element.classList.add('held');
    if (sticky && this.sticky.delete(code)) {
      finger.release = () => {
        element.classList.remove('held');
        this.controls.press(code, false);
      };
      return;
    }
    this.controls.press(code, true);
    if (sticky) {
      this.sticky.add(code);
      return;
    }
    finger.release = () => {
      element.classList.remove('held');
      const wait = Math.max(0, KEY_TIME - Date.now() + finger.since);
      setTimeout(() => {
        this.controls.press(code, false);
        this.release_sticky();
      }, wait);
    };
  }

  release_sticky() {
    for (const code of this.sticky) this.controls.press(code, false);
    this.sticky.clear();
    for (const { sticky, element } of this.parts) if (sticky) element.classList.remove('held');
  }

  // One key after the other
  type_next() {
    if (this.types || !this.to_type.length) return;
    this.types = true;
    const [code, shift] = this.to_type.shift();
    if (shift) this.controls.press(0x10, true);
    this.controls.press(code, true);
    setTimeout(() => {
      this.controls.press(code, false);
      if (shift) this.controls.press(0x10, false);
      this.release_sticky();
      setTimeout(() => {
        this.types = false;
        this.type_next();
      }, KEY_TIME / 2);
    }, KEY_TIME);
  }

  let_go() {
    for (const pointerId of [...this.fingers.keys()]) this.up({ pointerId }, true);
    this.to_type = [];
    if (this.sticky.size) this.release_sticky();
  }
}
