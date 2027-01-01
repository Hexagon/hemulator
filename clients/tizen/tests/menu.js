// Goes through the menu of the app in a browser, with a pretended C++ part.
//
//   node menu.js [folder for pictures]
//
// Needs Playwright and Chrome or Chromium.
'use strict';

const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');

let playwright;
try {
  playwright = require('playwright');
} catch {
  playwright = require('playwright-core');
}

const APP = path.join(__dirname, '..', 'app');
const TYPES = { '.html': 'text/html', '.css': 'text/css', '.js': 'text/javascript', '.png': 'image/png' };

// Takes the place of hemulator.js
const PRETENDED = `
  window.calls = [];
  const games = [{ id: 7, title: 'Test NES' }, { id: 8, title: 'PC / FreeDOS' }];
  let running = 0;
  const answers = {
    create_identity: () => ({ certificate: 'own', key: 'secret' }),
    info: (host) => { if (host !== '192.168.1.20') throw new Error('The server does not answer'); return { name: 'Attic', id: 'x1', running }; },
    pair: () => 'theirs',
    apps: () => games,
    play: (host, port, certificate, app) => { running = app; return null; },
    stop: () => null,
    quit: () => { running = 0; return null; },
  };
  Module.ccall = (name, _, types, values) => {
    name = name.slice(5);
    window.calls.push([name, ...values]);
    if (!answers[name]) return;
    const [number, ...rest] = values;
    setTimeout(() => {
      let error = '', value = null;
      try { value = answers[name](...rest); } catch (problem) { error = problem.message; }
      hemulator.answer(number, error, value);
    }, 20);
  };
  setTimeout(() => hemulator.ready(), 20);
`;

async function main() {
  const pictures = process.argv[2];
  const options = process.env.CI ? { channel: 'chrome' } : {};
  const browser = await playwright.chromium.launch(options);
  const page = await browser.newPage({ viewport: { width: 1920, height: 1080 } });
  const problems = [];
  page.on('pageerror', (error) => problems.push(error.message));
  await page.route('**/*', (route) => {
    const name = path.basename(new URL(route.request().url()).pathname) || 'index.html';
    if (name === 'hemulator.js') return route.fulfill({ contentType: 'text/javascript', body: PRETENDED });
    const file = path.join(APP, name);
    // webapis.js comes from the TV
    if (!fs.existsSync(file)) return route.fulfill({ status: 404 });
    return route.fulfill({ contentType: TYPES[path.extname(name)], body: fs.readFileSync(file) });
  });
  const title = (text) => page.waitForFunction((t) => document.getElementById('title').textContent === t, text);
  const note = (text) => page.waitForFunction((t) => document.getElementById('note').textContent.includes(t), text);
  const focused = () => page.evaluate(() => document.activeElement.firstChild?.textContent);
  const press = (...keys) => keys.reduce((done, key) => done.then(() => page.keyboard.press(key)), Promise.resolve());
  // Of the remote, which a browser has no name for
  const remote = (code, type = 'keydown') => page.evaluate(([c, t]) => {
    const event = new KeyboardEvent(t, { bubbles: true, cancelable: true });
    Object.defineProperty(event, 'keyCode', { value: c });
    document.body.dispatchEvent(event);
  }, [code, type]);
  const calls = (...names) => page.evaluate((n) => window.calls.filter(([name]) => n.includes(name)), names);
  const picture = (name) => pictures && page.screenshot({ path: path.join(pictures, name + '.png') });

  await page.goto('http://app.test/index.html');
  await note('add it here');
  await picture('1-empty');

  // A wrong address, a computer without a server, and then the right one
  await press('Enter');
  await title('Add a server');
  await page.keyboard.type('no address!');
  await press('Enter');
  await note('This is no address');
  await page.locator('input').fill('192.168.1.99');
  await press('Enter');
  await note('does not answer');
  await picture('2-add');
  await page.locator('input').fill('192.168.1.20');
  await press('ArrowDown', 'Enter');
  await title('Attic');
  const pin = (await calls('pair'))[0][4];
  assert.match(pin, /^\d{4}$/);

  await page.waitForFunction(() => document.querySelectorAll('#items button').length === 4);
  await picture('3-games');
  assert.equal(await focused(), 'Test NES');
  await press('ArrowDown', 'ArrowDown', 'Enter');
  await page.waitForFunction(() => document.body.textContent.includes('Picture: 1080p'));
  await press('ArrowDown', 'Enter');
  await page.waitForFunction(() => document.body.className === 'playing');
  const [play] = await calls('play');
  assert.deepEqual(play.slice(2), ['192.168.1.20', 47989, 'theirs', 8, 1920, 1080, 30000]);

  // Keys reach the game, also those of the remote
  await page.keyboard.down('ArrowLeft');
  await page.keyboard.up('ArrowLeft');
  await remote(404);
  await remote(404, 'keyup');
  await page.keyboard.down('a');
  assert.deepEqual(await calls('key'), [['key', 37, 1], ['key', 37, 0], ['key', 0x5a, 1], ['key', 0x5a, 0], ['key', 65, 1]]);

  // The menu lets go of what is held
  await remote(10009);
  await title('PC / FreeDOS');
  await picture('4-paused');
  assert.deepEqual((await calls('key')).pop(), ['key', 65, 0]);
  await remote(10009);
  assert.equal(await page.evaluate(() => document.body.className), 'playing');

  // A gamepad: A, and the left stick up
  await page.evaluate(() => {
    const buttons = Array.from({ length: 17 }, () => ({ pressed: false, value: 0 }));
    window.pad = { index: 2, axes: [0, -1, 0, 0], buttons };
    buttons[0] = { pressed: true, value: 1 };
    navigator.getGamepads = () => [null, null, window.pad, null];
  });
  await page.waitForFunction(() => window.calls.some(([name]) => name === 'pad'));
  assert.deepEqual((await calls('pad')).pop(), ['pad', 0, 1, 0x1000, 0, 0, 0, 32767, 0, 0]);
  await page.evaluate(() => { navigator.getGamepads = () => []; });
  await page.waitForFunction(() => window.calls.filter(([name]) => name === 'pad').pop()[2] === 0);

  // The server ends it, and the reason is shown
  await page.evaluate(() => hemulator.ended('The server ended the game'));
  await note('The server ended the game');
  await title('Attic');

  // It is remembered, and can be forgotten
  await press('Escape');
  await title('Hemulator');
  assert.equal(await focused(), 'Attic');
  await press('Enter');
  await page.waitForFunction(() => document.querySelectorAll('#items button').length === 4);
  await press('ArrowDown', 'ArrowDown', 'ArrowDown', 'Enter');
  await note('add it here');

  assert.deepEqual(problems, []);
  await browser.close();
  console.log('The menu works');
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
