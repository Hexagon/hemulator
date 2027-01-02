// Keys, mouse and gamepads
'use strict';

const KEY = { enter: 13, escape: 27, left: 37, up: 38, right: 39, down: 40, back: 10009 };
// The colored buttons of a remote are keys that most systems use: X, Z, Shift and Enter
const REMOTE = { 403: 0x58, 404: 0x5a, 405: 0x10, 406: 0x0d };
// Small remotes only have them in a panel on the screen of the TV. So play/pause and channel up
// and down do the same as red, green and yellow.
const SAME_AS = { 10252: 403, 427: 404, 428: 405 };
const remote_code = ({ keyCode }) => SAME_AS[keyCode] || keyCode;
// The keys by their place, with the numbers that they have on a US keyboard in Windows. A
// computer that is played on has a layout of its own.
const PLACES = {
  Backspace: 8, Tab: 9, Enter: 13, NumpadEnter: 13, ShiftLeft: 0x10, ControlLeft: 0x11, AltLeft: 0x12,
  Pause: 0x13, CapsLock: 0x14, Escape: 0x1b, Space: 0x20, PageUp: 0x21, PageDown: 0x22, End: 0x23, Home: 0x24,
  ArrowLeft: 0x25, ArrowUp: 0x26, ArrowRight: 0x27, ArrowDown: 0x28, PrintScreen: 0x2c, Insert: 0x2d, Delete: 0x2e,
  MetaLeft: 0x5b, MetaRight: 0x5c, ContextMenu: 0x5d, NumpadMultiply: 0x6a, NumpadAdd: 0x6b, NumpadSubtract: 0x6d,
  NumpadDecimal: 0x6e, NumpadDivide: 0x6f, NumLock: 0x90, ScrollLock: 0x91, ShiftRight: 0xa1, ControlRight: 0xa3,
  AltRight: 0xa5, Semicolon: 0xba, Equal: 0xbb, Comma: 0xbc, Minus: 0xbd, Period: 0xbe, Slash: 0xbf, Backquote: 0xc0,
  BracketLeft: 0xdb, Backslash: 0xdc, BracketRight: 0xdd, Quote: 0xde, IntlBackslash: 0xe2,
};
for (let i = 0; i < 26; ++i) PLACES[`Key${String.fromCharCode(65 + i)}`] = 65 + i;
for (let i = 0; i < 10; ++i) {
  PLACES[`Digit${i}`] = 48 + i;
  PLACES[`Numpad${i}`] = 0x60 + i;
}
for (let i = 0; i < 12; ++i) PLACES[`F${i + 1}`] = 0x70 + i;
// The bit of each button of a standard gamepad. The triggers are sent as values.
const PAD_BUTTONS = [0x1000, 0x2000, 0x4000, 0x8000, 0x100, 0x200, 0, 0, 0x20, 0x10, 0x40, 0x80, 1, 2, 4, 8, 0x400];
const PAD = { up: 1, down: 2, left: 4, right: 8, start: 0x10, back: 0x20, l1: 0x100, a: 0x1000, b: 0x2000, x: 0x4000, y: 0x8000 };

// What a TV makes of a gamepad while it takes it for a remote control: the keys, with the
// buttons and the direction of the left stick that they come from
const AS_REMOTE = {
  [KEY.enter]: [0], [KEY.back]: [1], [KEY.up]: [12, 1, -1], [KEY.down]: [13, 1, 1], [KEY.left]: [14, 0, -1], [KEY.right]: [15, 0, 1],
};
// Such a key can come a little after the button
const AS_REMOTE_MS = 250;

// A remote control has no places, only numbers
const key_number = (event) => REMOTE[remote_code(event)] || PLACES[event.code] || event.keyCode;

// What the server can read
const limit = (value) => Math.max(-32768, Math.min(32767, value));

class Controls {
  // `send` gets what the player does
  constructor(send) {
    this.send = send;
    this.held = new Set();
    this.buttons = new Set();
    // Which gamepad of the browser each player has
    this.places = [];
    // How the sticks of each were when it was first seen
    this.rest = [];
    // When each key of a remote was last held on a gamepad
    this.as_remote = {};
    this.sent = [];
    this.move = [0, 0];
    // Where the light gun or the pen points, and whether it is pressed
    this.aims = { at: null, down: false };
    this.sent_aim = JSON.stringify(this.aims);
  }

  key(event, down) {
    if (event.code) this.release_lost(event);
    const code = key_number(event);
    if (!(code > 0 && code < 256)) return false;
    // Also when it repeats, as the keyboard of a PC does
    return this.press(code, down);
  }

  // Returns whether there was something to do
  press(code, down) {
    if (down) this.held.add(code);
    else if (!this.held.delete(code)) return false;
    this.send({ kind: 'key', code, down });
    return true;
  }

  // The browser keeps some keys, such as Tab with Ctrl, and then does not tell when Ctrl is
  // released. Every event says which of these are down.
  release_lost(event) {
    const alt = event.altKey || event.getModifierState('AltGraph');
    const down = [[event.shiftKey, 0x10, 0xa1], [event.ctrlKey, 0x11, 0xa3], [alt, 0x12, 0xa5], [event.metaKey, 0x5b, 0x5c]];
    for (const [is_down, ...codes] of down) {
      for (const code of codes) {
        if (!is_down && this.held.delete(code)) this.send({ kind: 'key', code, down: false });
      }
    }
  }

  mouse_button(number, down) {
    if (number > 2) return;
    if (down) this.buttons.add(number);
    else if (!this.buttons.delete(number)) return;
    // Click where the pointer is now
    this.send_move();
    this.send({ kind: 'mouseButton', button: number + 1, down });
  }

  mouse_move(event) {
    this.move[0] += event.movementX || 0;
    this.move[1] += event.movementY || 0;
  }

  wheel(event) {
    if (event.deltaY) this.send({ kind: 'wheel', steps: event.deltaY < 0 ? 1 : -1 });
  }

  send_move() {
    const [x, y] = this.move.map(Math.trunc);
    if (!x && !y) return;
    this.move[0] -= x;
    this.move[1] -= y;
    this.send({ kind: 'mouseMove', x: limit(x), y: limit(y) });
  }

  // `at` is from 0 to 1 in the picture, or null beside it
  aim(at, down = this.aims.down) {
    const changed = down !== this.aims.down;
    this.aims = { at, down };
    // The rest is sent with `look`, as a mouse moves more often than anybody needs
    if (changed) this.send_aim();
  }

  send_aim() {
    const text = JSON.stringify(this.aims);
    if (text === this.sent_aim) return;
    this.sent_aim = text;
    this.send({ kind: 'aim', ...this.aims });
  }

  let_go() {
    for (const code of this.held) this.send({ kind: 'key', code, down: false });
    this.held.clear();
    for (const number of [...this.buttons]) this.mouse_button(number, false);
    this.move = [0, 0];
    this.aim(null, false);
    this.look(true);
  }

  pads() {
    // Some browsers only have gamepads on a page with https
    const all = navigator.getGamepads ? [...navigator.getGamepads()] : [];
    for (const pad of all) {
      if (!pad) continue;
      for (const [key, [button, axis, sign]] of Object.entries(AS_REMOTE)) {
        if (pad.buttons[button]?.pressed || pad.axes[axis] * sign > 0.4) this.as_remote[key] = performance.now();
      }
      // A player keeps the place when another gamepad is unplugged. One that nobody uses gets
      // none, as a device that is no gamepad can be among them.
      if (!this.places.includes(pad.index) && this.is_used(pad)) {
        const free = this.places.findIndex((place) => !all[place]);
        this.places[free < 0 ? this.places.length : free] = pad.index;
      }
    }
    return this.places.slice(0, 16).map((place) => all[place] || null);
  }

  is_used(pad) {
    const rest = this.rest[pad.index] ||= [...pad.axes];
    return pad.buttons.some((button) => button.pressed) || pad.axes.some((value, i) => Math.abs(value - rest[i]) > 0.5);
  }

  // Whether a key is from a gamepad, which is read on its own, and not from a remote control
  is_from_pad(event) {
    this.pads();
    return performance.now() - this.as_remote[event.keyCode] < AS_REMOTE_MS;
  }

  // Send what has changed. Called often, as gamepads do not tell. With `let_go` the game gets
  // none of what the gamepads hold.
  look(let_go = false) {
    this.send_move();
    this.send_aim();
    const pads = this.pads();
    const connected = pads.reduce((bits, pad, i) => bits | (pad ? 1 << i : 0), 0);
    pads.forEach((pad, index) => {
      if (!pad && !this.sent[index]) return;
      const state = { kind: 'pad', index, connected, buttons: 0, triggers: [0, 0], sticks: [[0, 0], [0, 0]] };
      if (pad && !let_go) {
        const stick = (i, sign) => limit(Math.round((pad.axes[i] || 0) * 32767 * sign));
        const trigger = (i) => Math.round((pad.buttons[i] ? pad.buttons[i].value : 0) * 255);
        state.buttons = pad_buttons(pad);
        state.triggers = [trigger(6), trigger(7)];
        state.sticks = [[stick(0, 1), stick(1, -1)], [stick(2, 1), stick(3, -1)]];
      }
      const text = JSON.stringify(state);
      if (this.sent[index] === text) return;
      this.sent[index] = pad ? text : null;
      this.send(state);
    });
  }

  rumble({ pad: index, slow, fast }) {
    const pad = this.pads()[index];
    const motor = pad && pad.vibrationActuator;
    if (!motor || !motor.playEffect) return;
    // Until the next one, which comes at the latest when it stops
    const duration = slow || fast ? 5000 : 1;
    const strength = { duration, strongMagnitude: slow / 65535, weakMagnitude: fast / 65535 };
    motor.playEffect('dual-rumble', strength).catch(() => {});
  }
}

function pad_buttons(pad) {
  return pad.buttons.reduce((all, button, i) => all | (button.pressed ? PAD_BUTTONS[i] || 0 : 0), 0);
}
