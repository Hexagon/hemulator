// What fingers on the screen mean
'use strict';

const assert = require('assert');
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const code = fs.readFileSync(path.join(__dirname, '../web/touch.js'), 'utf8');
const { keys_of, typed, cross_values, stick_values, distance } = vm.runInNewContext(`${code}; ({ keys_of, typed, cross_values, stick_values, distance })`);
const check = (is, wanted) => assert.deepStrictEqual(JSON.parse(JSON.stringify(is)), wanted);

check(keys_of('aZ1!?ö€\n'), [[65], [90, true], [49], [49, true], [0xbf, true], [0xba], [13]]);

// The phone corrects "teh" and adds a space, and the player deletes
check(typed('  teh', '  the '), [2, 'he ']);
check(typed('  ', ' '), [1, '']);
check(typed('  ', '  '), [0, '']);

// Up, down, left and right
check(cross_values([0, -40], 50), [1, 0, 0, 0]);
check(cross_values([30, 30], 50), [0, 1, 0, 1]);
check(cross_values([3, 3], 50), [0, 0, 0, 0]);
check(stick_values([0, 0], 50), [0, 0, 0, 0]);
check(stick_values([-25, 0], 50), [0, 0, 0.5, 0]);
check(stick_values([0, -500], 50), [1, 0, 0, 0]);

// The middle between two round buttons is for both
const button = (left) => ({ left, top: 0, width: 50, height: 50 });
assert(distance(button(0), 53, 25) < 1.35 && distance(button(56), 53, 25) < 1.35);
assert(distance(button(0), 81, 25) > 1.35);
// A wide one
check(distance({ left: 0, top: 0, width: 100, height: 50 }, 90, 25), 0.6);
// One that is not shown
assert(!(distance({ left: 0, top: 0, width: 0, height: 0 }, 0, 0) <= 1.35));
