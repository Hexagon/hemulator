// Looks for a server that has moved, in a network that only exists here
'use strict';

const assert = require('assert');
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const code = fs.readFileSync(path.join(__dirname, '../web/finder.js'), 'utf8');
// Time goes a hundred times as fast
const { neighbors, find_server } = vm.runInNewContext(`${code}; ({ neighbors, find_server })`, {
  AbortController,
  setTimeout: (work, time) => setTimeout(work, time / 100),
  clearTimeout,
});

const near = neighbors('192.168.0.79');
assert.strictEqual(near.length, 253);
assert.deepStrictEqual([...near.slice(0, 4)].sort(), ['192.168.0.77', '192.168.0.78', '192.168.0.80', '192.168.0.81']);
assert(!near.includes('192.168.0.79') && near.includes('192.168.0.1') && near.includes('192.168.0.254'));
assert.strictEqual(neighbors('10.1.2.3').length, 253);
assert.strictEqual(neighbors('172.16.0.1').length, 253);
// Names, the internet, and what is no address
for (const host of ['attic.local', '8.8.8.8', '172.32.0.1', '192.168.0.300', '192.168.0', '']) {
  assert.strictEqual(neighbors(host).length, 0, host);
}

// `there` has what answers at which address. All others are silent until they are given up.
function network(there) {
  const asked = [];
  let most = 0;
  let now = 0;
  const ask = (address, signal) => new Promise((resolve, reject) => {
    asked.push(address);
    most = Math.max(most, ++now);
    signal.addEventListener('abort', () => {
      --now;
      reject(new Error('Given up'));
    });
    if (address in there) {
      --now;
      if (there[address] instanceof Error) reject(there[address]);
      else resolve(there[address]);
    }
  });
  return { ask, asked, most: () => most };
}

(async () => {
  const server = { id: 'a1', host: '192.168.0.79' };
  const home = network({
    '192.168.0.1': new Error('A router, which answers something else'),
    '192.168.0.80': { name: 'Attic' },
    '192.168.0.78': { name: 'Attic', id: 'b2' },
    '192.168.0.12': { name: 'Attic', id: 'a1' },
    '192.168.0.13': null,
  });
  assert.strictEqual(await find_server(server, home.ask), '192.168.0.12');
  assert(home.most() <= 32, 'too many at once');

  const gone = network({ '192.168.0.80': { name: 'Attic', id: 'b2' } });
  assert.strictEqual(await find_server(server, gone.ask), undefined);
  assert.strictEqual(new Set(gone.asked).size, 253);

  // One from before servers had an id
  const old = network({ '192.168.0.80': { name: 'Attic' } });
  assert.strictEqual(await find_server({ host: server.host }, old.ask), undefined);
  assert.strictEqual(old.asked.length, 0);

  // The player has gone to another menu
  const left = network({});
  assert.strictEqual(await find_server(server, left.ask, () => left.asked.length < 40), undefined);
  assert(left.asked.length < 80);
})().catch((error) => {
  console.error(error);
  process.exit(1);
});
