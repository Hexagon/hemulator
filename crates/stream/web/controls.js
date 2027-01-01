// Keys, mouse and gamepads
'use strict';

const KEY = { enter: 13, escape: 27, left: 37, up: 38, right: 39, down: 40, back: 10009 };
// The colored buttons of a remote are keys that most systems use: X, Z, Shift and Enter
const REMOTE = { 403: 0x58, 404: 0x5a, 405: 0x10, 406: 0x0d };
// Some browsers have numbers of their own for these
const OTHER_NUMBERS = { 59: 186, 61: 187, 173: 189, 224: 91, 93: 93 };
// The bit of each button of a standard gamepad. The triggers are sent as values.
const PAD_BUTTONS = [0x1000, 0x2000, 0x4000, 0x8000, 0x100, 0x200, 0, 0, 0x20, 0x10, 0x40, 0x80, 1, 2, 4, 8, 0x400];
const PAD = { up: 1, down: 2, start: 0x10, back: 0x20, a: 0x1000, b: 0x2000 };

// The number of a key as Windows has it, with left and right apart
function key_number(event) {
  const sides = { ShiftRight: 0xa1, ControlRight: 0xa3, AltRight: 0xa5, MetaRight: 0x5c };
  return sides[event.code] || REMOTE[event.keyCode] || OTHER_NUMBERS[event.keyCode] || event.keyCode;
}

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
    this.sent = [];
    this.move = [0, 0];
  }

  key(event, down) {
    const code = key_number(event);
    if (!(code > 0 && code < 256)) return false;
    // Also when it repeats, as the keyboard of a PC does
    if (down) this.held.add(code);
    else if (!this.held.delete(code)) return false;
    this.send({ kind: 'key', code, down });
    return true;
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

  let_go() {
    for (const code of this.held) this.send({ kind: 'key', code, down: false });
    this.held.clear();
    for (const number of [...this.buttons]) this.mouse_button(number, false);
    this.move = [0, 0];
    this.look(true);
  }

  pads() {
    // Some browsers only have gamepads on a page with https
    const all = navigator.getGamepads ? [...navigator.getGamepads()] : [];
    for (const pad of all) {
      // A player keeps the place when another gamepad is unplugged
      if (pad && !this.places.includes(pad.index)) {
        const free = this.places.findIndex((place) => !all[place]);
        this.places[free < 0 ? this.places.length : free] = pad.index;
      }
    }
    return this.places.slice(0, 16).map((place) => all[place] || null);
  }

  // Send what has changed. Called often, as gamepads do not tell.
  look(let_go = false) {
    this.send_move();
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
