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
const Picture = vm.runInNewContext(`${code}; Picture`, { ImageData, performance, setTimeout });
const areas = [];
const canvas = {
  style: { setProperty() {} },
  getContext: () => ({ putImageData: (image, left, top, ...area) => areas.push(area) }),
};
const picture = new Picture(canvas);

async function main() {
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
    await picture.last;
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
