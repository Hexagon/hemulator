// Puts the apps of a server in groups, with the code of the page
'use strict';

const assert = require('assert');
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const code = fs.readFileSync(path.join(__dirname, '../web/library.js'), 'utf8');
const { grouped, short_title } = vm.runInNewContext(`${code}; ({ grouped, short_title })`);

const apps = (...groups) => groups.map((group, id) => ({ id, title: `Game ${id}`, group }));
const names = (list) => JSON.stringify(grouped(list)?.map(([name, { length }]) => [name, length]));

const ten = ['SNES', 'NES', 'NES', 'PC', 'PC', 'PC', 'PC', 'PC', 'PC', 'PC'];
assert.strictEqual(names(apps(...ten)), undefined);
assert.strictEqual(names(apps(...ten, 'NES')), '[["NES",3],["PC",7],["SNES",1]]');
// Numbers by their size, and what has no group last
assert.strictEqual(
  names(apps(...ten, 'Atari 7800', undefined, 'Atari 800', 'atari 2600')),
  '[["Atari 800",1],["atari 2600",1],["Atari 7800",1],["NES",2],["PC",7],["SNES",1],["Other",1]]',
);
// An older server, and a server for one system
assert.strictEqual(names(apps(...Array(30).fill(undefined))), undefined);
assert.strictEqual(names(apps(...Array(30).fill('NES'))), undefined);
// The order of the server stays within a group
const mixed = apps(...ten, 'NES');
assert.strictEqual(grouped(mixed)[0][1].map(({ id }) => id).join(), '1,2,10');

assert.strictEqual(short_title({ title: 'nes / Thwaite', group: 'NES' }), 'Thwaite');
assert.strictEqual(short_title({ title: 'NES / Shooters / Thwaite', group: 'NES' }), 'Shooters / Thwaite');
assert.strictEqual(short_title({ title: 'NES Open', group: 'NES' }), 'NES Open');
assert.strictEqual(short_title({ title: 'undefined / A' }), 'undefined / A');
