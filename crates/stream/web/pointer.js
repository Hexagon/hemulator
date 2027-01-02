// The mouse, a light gun or a pen for those who have no mouse: the arrows of a remote control
// or the stick of a gamepad move it
'use strict';

// In pictures per second across the screen: what an arrow starts with, and what it gets to
// when it is held for so many seconds
const SLOW = 0.1;
const FAST = 0.8;
const SPEED_UP = 1.2;
// For so many milliseconds OK is pressed before it goes on holding
const HOLD_MS = 600;
// How far a stick goes before it counts
const DEAD = 0.18;

// How fast a stick moves, from 0 to 1. Exact near the middle.
function stick_speed([x, y]) {
  const far = Math.min(1, Math.hypot(x, y));
  if (far < DEAD) return [0, 0];
  const speed = ((far - DEAD) / (1 - DEAD)) ** 2;
  return [x / far * speed, y / far * speed];
}

// How fast an arrow moves after it was held for so many seconds
const arrow_speed = (held) => SLOW + (FAST - SLOW) * Math.min(1, held / SPEED_UP) ** 2;

class Pointer {
  // `controls` gets the mouse. `cross` is the element that shows where a light gun points.
  constructor(controls, canvas, cross) {
    this.controls = controls;
    this.canvas = canvas;
    this.cross = cross;
    this.arrows = new Map();
    this.at = [0.5, 0.5];
    this.turned = 0;
    this.set(false);
  }

  // Whether the app has a light gun or a pen instead of a mouse
  set(aims) {
    this.aims = aims;
    this.at = [0.5, 0.5];
    this.show(false);
    this.let_go();
  }

  let_go() {
    this.arrows.clear();
    this.holds = new Set();
    clearTimeout(this.pressing);
    this.pressing = 0;
  }

  // An arrow key, as [x, y] with steps of -1, 0 or 1
  arrow(name, way, down) {
    if (!down) this.arrows.delete(name);
    else if (!this.arrows.has(name)) {
      this.arrows.set(name, { way, since: performance.now() });
      // A short press moves a little too
      this.move(way.map((step) => step * 0.004));
    }
  }

  // Called often, with the seconds since the last time and the stick of each gamepad
  look(seconds, sticks) {
    let speed = [0, 0];
    for (const stick of sticks) speed = speed.map((sum, i) => sum + stick_speed(stick)[i] * FAST);
    for (const { way, since } of this.arrows.values()) {
      const arrow = arrow_speed((performance.now() - since) / 1000);
      speed = speed.map((sum, i) => sum + way[i] * arrow);
    }
    if (speed[0] || speed[1]) this.move(speed.map((part) => part * seconds));
  }

  // In parts of the width of the picture
  move([x, y]) {
    const { width, clientWidth, clientHeight } = this.canvas();
    if (!this.aims) {
      // The server makes the steps of a mouse of today into half as many of an old one, and a
      // system with a small picture wants as many as one that is 640 wide
      const steps = Math.max(640, width) * 2;
      return this.controls.mouse_move({ movementX: x * steps, movementY: y * steps });
    }
    const inside = (value) => Math.max(0, Math.min(0.999, value));
    this.at = [inside(this.at[0] + x), inside(this.at[1] + y * clientWidth / clientHeight)];
    this.show(true);
    this.controls.aim(this.at);
  }

  // 0 is the left button, or the trigger. 2 is the right one.
  button(number, down) {
    if (down) this.holds.add(number);
    else this.holds.delete(number);
    if (!this.aims) return this.controls.mouse_button(number, down);
    if (number) return;
    this.show(true);
    this.controls.aim(this.at, down);
  }

  // The left button with OK. A remote has one key at a time, so after a long press the button
  // stays down for the arrows, until the next press. `held` is called then.
  press(down, held) {
    const was_pressing = this.pressing;
    clearTimeout(was_pressing);
    this.pressing = 0;
    if (!down) {
      if (was_pressing) this.button(0, false);
    } else if (this.holds.has(0)) {
      this.button(0, false);
    } else {
      this.button(0, true);
      this.pressing = setTimeout(() => {
        // With a keyboard both can be held, and then it ends with the key
        if (this.arrows.size) return;
        this.pressing = 0;
        held();
      }, HOLD_MS);
    }
  }

  // Hold the left button, or let go of it
  toggle() {
    this.button(0, !this.holds.has(0));
    return this.holds.has(0);
  }

  wheel(speed, seconds) {
    if (this.aims || Math.abs(speed) < 0.3) {
      this.turned = 0;
      return;
    }
    this.turned += speed * seconds * 12;
    const steps = Math.trunc(this.turned);
    this.turned -= steps;
    for (let i = 0; i < Math.abs(steps); ++i) this.controls.wheel({ deltaY: steps });
  }

  show(on) {
    this.cross.hidden = !on;
    if (!on) return;
    const { left, top, width, height } = this.canvas().getBoundingClientRect();
    this.cross.style.left = `${left + this.at[0] * width}px`;
    this.cross.style.top = `${top + this.at[1] * height}px`;
  }
}

// Where the mouse or a finger is in the picture, or null beside it
function place_in({ left, top, width, height }, x, y) {
  const at = [(x - left) / width, (y - top) / height];
  return at.every((part) => part >= 0 && part < 1) ? at : null;
}
