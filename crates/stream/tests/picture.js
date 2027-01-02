// Decodes the messages from web.rs with the code of the page, and compares the pictures
'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');

const code = ['delivery.js', 'picture.js']
  .map((file) => fs.readFileSync(path.join(__dirname, '../web', file), 'utf8')).join('\n');
class ImageData {
  constructor(width, height) {
    this.data = new Uint8ClampedArray(width * height * 4);
  }
}
const Picture = vm.runInNewContext(`${code}; Picture`, {
  ImageData, performance, requestAnimationFrame: (draw) => setTimeout(draw, 1),
});
const areas = [];
const canvas = {
  style: { setProperty() {} },
  getContext: () => ({ putImageData: (image, left, top, ...area) => areas.push(area) }),
};
const picture = new Picture(canvas);

// Each tile of an image comes to its place once, in as few pieces as possible
function pieces(tiles, columns) {
  const drawn = [];
  const picture = new Picture(canvas);
  picture.columns = columns;
  picture.context.drawImage = (image, ...numbers) => drawn.push(numbers);
  const [width, height] = [columns * 32, Math.ceil(tiles.length / columns) * 32];
  picture.draw(tiles, { width, height, close() {} });
  const found = new Map();
  for (const [left, top, width, height, x, y] of drawn) {
    for (let down = 0; down < height; down += 32) {
      for (let right = 0; right < width; right += 32) {
        const from = (top + down) / 32 * columns + (left + right) / 32;
        if (found.has(from)) throw new Error(`Tile ${from} is drawn twice`);
        found.set(from, (y + down) / 32 * columns + (x + right) / 32);
      }
    }
  }
  if (found.size !== tiles.length) throw new Error('Tiles are missing');
  tiles.forEach((tile, i) => { if (found.get(i) !== tile) throw new Error(`Tile ${tile} is in the wrong place`); });
  return drawn.length;
}

// Two that are ready at once get a turn each, and one that is late does not hold up the next
function turns() {
  const picture = new Picture(canvas);
  let painted = [];
  const wait = (name, late) => picture.waiting.push({
    due: performance.now() - late, paint: () => painted.push(name),
  });
  const next = () => {
    painted = [];
    picture.next();
    return painted.join();
  };
  picture.ask = () => {};
  wait('a', 1);
  wait('b', -1000);
  picture.waiting.push({ due: Infinity, paint: null });
  if (next() !== 'a' || next() !== '') throw new Error('A picture is shown before its turn');
  picture.waiting[0].due = 0;
  if (next() !== 'b' || next() !== '') throw new Error('A picture is not shown, or before it is ready');
  picture.waiting.length = 0;
  wait('c', 20);
  wait('d', 3);
  wait('e', -2);
  // c is late, and d is made from it
  if (next() !== 'c,d' || next() !== 'e') throw new Error('Late pictures are not caught up with');
}

async function main() {
  turns();
  const all = Array.from({ length: 40 }, (_, i) => i);
  if (pieces(all, 8) !== 1) throw new Error('A whole picture is one piece');
  pieces(all.filter((i) => i % 7), 8);
  pieces(all.slice(3, 30), 8);
  const data = fs.readFileSync(0);
  let at = 0;
  let count = 0;
  const part = () => {
    const length = data.readUInt32LE(at);
    at += 4;
    return length;
  };
  while (at < data.length) {
    const length = part();
    // A message has a buffer of its own
    const message = new Uint8Array(data.subarray(at, at + length)).buffer;
    at += length;
    const shown = await new Promise((ready, failed) => { picture.show(message, ready, failed); });
    while (picture.waiting.length) await new Promise((done) => { setTimeout(done, 1); });
    if (shown !== new DataView(message).getUint32(10, true)) throw new Error('Wrong number');
    const pixels = part();
    if (pixels !== picture.pixels.length) throw new Error('Wrong size');
    for (let i = 0; i < pixels; ++i, at += 4) {
      const wanted = data[at + 2] | data[at + 1] << 8 | data[at] << 16 | 0xff000000;
      if (picture.pixels[i] !== wanted) throw new Error(`Picture ${count}, pixel ${i}`);
    }
    ++count;
  }
  if (!count || !areas.length) throw new Error('Nothing was shown');
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
