// What the page sends for keys on a Swedish keyboard, and when the browser keeps one
'use strict';

const assert = require('assert');
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const code = fs.readFileSync(path.join(__dirname, '../web/controls.js'), 'utf8');
const Controls = vm.runInNewContext(`${code}; Controls`, { navigator: {} });
const sent = [];
const controls = new Controls(({ code: number, down }) => sent.push([number, down]));
const press = (place, keyCode, down, modifiers = {}) => {
  const getModifierState = (name) => name === modifiers.state;
  controls.key({ code: place, keyCode, getModifierState, ...modifiers }, down);
};
const check = (...wanted) => assert.deepStrictEqual(sent.splice(0), wanted);

// The letters after P and L have other numbers in that layout
press('Semicolon', 192, true);
press('Semicolon', 192, false);
press('BracketLeft', 221, true);
press('BracketLeft', 221, false);
check([0xba, true], [0xba, false], [0xdb, true], [0xdb, false]);

// The red button of a remote control
press('', 403, true);
press('', 403, false);
check([0x58, true], [0x58, false]);

// The browser took Ctrl+Tab, and did not tell that Ctrl was released
press('ControlLeft', 17, true, { ctrlKey: true });
press('KeyA', 65, true);
press('KeyA', 65, false);
check([0x11, true], [0x11, false], [65, true], [65, false]);

// Alt Gr stays down, and the Ctrl that Windows adds to it does not
press('ControlLeft', 17, true, { ctrlKey: true });
press('AltRight', 18, true, { state: 'AltGraph' });
press('Digit2', 50, true, { state: 'AltGraph' });
press('Digit2', 50, false, { state: 'AltGraph' });
press('AltRight', 18, false);
check([0x11, true], [0x11, false], [0xa5, true], [50, true], [50, false], [0xa5, false]);
