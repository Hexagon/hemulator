// Shows the picture. What the server sends is described in ../src/picture.rs.
'use strict';

const SIZE = 32;
// Red is lowest, and the highest byte says that it covers what is behind. Numbers with a sign
// are the fast ones.
const BLACK = 0xff000000 | 0;
// Milliseconds that a picture waits at most to be shown evenly. More would be felt.
const MOST_DELAY = 50;
// The share of the time in which that is enough
const MOSTLY = 0.8;
// More pieces of a video frame than this are drawn from a copy, as each may convert it anew
const FEW_PIECES = 4;

// Unpacks a JPEG image. ImageDecoder is the fastest on a TV, but not everywhere: a page from the
// server itself is not secure, which it asks for.
let has_decoder = typeof ImageDecoder !== 'undefined';
async function unpack(data) {
  const type = 'image/jpeg';
  if (has_decoder) {
    let decoder;
    try {
      decoder = new ImageDecoder({ data, type });
      const { image } = await decoder.decode();
      return image;
    } catch (error) {
      has_decoder = false;
      console.warn(`ImageDecoder: ${error}`);
    } finally {
      if (decoder) decoder.close();
    }
  }
  return createImageBitmap(new Blob([data], { type }));
}

class Picture {
  constructor(canvas, at_once = false) {
    this.canvas = canvas;
    // A phone would show pictures that are half drawn with `desynchronized`, but a TV answers
    // sooner with it
    this.context = canvas.getContext('2d', { alpha: false, desynchronized: at_once });
    this.width = 0;
    this.height = 0;
    this.recent = new Int32Array(64);
    // JPEG images are made ready at the same time, but shown in order
    this.last = Promise.resolve();
    this.shown = 0;
    this.milliseconds = 0;
    // Milliseconds for the JPEG images of each picture, for the numbers
    this.unpacked = [];
    this.delivery = new Delivery();
    this.delay = 0;
    this.arrived = 0;
    this.pause = 0;
  }

  // How long the picture should wait
  even_out(made) {
    const now = performance.now();
    if (this.arrived) this.pause = Math.max(this.pause, now - this.arrived);
    this.arrived = now;
    const late = this.delivery.arrive(made, now);
    // Slowly, as a jump would be seen too
    const delay = Math.min(MOST_DELAY, this.delivery.enough(MOSTLY));
    this.delay += Math.max(-0.1, Math.min(1, delay - this.delay));
    return this.delay - late;
  }

  // `ready` gets the number of the picture when it can be shown, and how many milliseconds its
  // JPEG images took. `failed` is called if it cannot.
  show(message, ready, failed) {
    const view = new DataView(message);
    const hasOffset = view.getUint8(1) === 1;
    const [width, height] = [view.getUint16(2, true), view.getUint16(4, true)];
    const aspect = view.getFloat32(6, true);
    const number = view.getUint32(10, true);
    const end = 18 + view.getUint32(14, true);

    const came = performance.now();
    const images = [];
    let at = end + 1;
    for (let left = view.getUint8(end); left > 0; --left) {
      const tiles = [];
      const count = view.getUint16(at, true);
      for (let i = 0; i < count; ++i) tiles.push(view.getUint16(at + 2 + i * 2, true));
      at += 2 + count * 2;
      const length = view.getUint32(at, true);
      const data = new Uint8Array(message, at + 4, length);
      at += 4 + length;
      images.push(unpack(data).then((bitmap) => ({ tiles, bitmap })));
    }
    // Older servers do not say when it was made
    const wait = at + 4 <= message.byteLength ? this.even_out(view.getUint32(at, true)) : 0;
    const bitmaps = Promise.all(images);
    bitmaps.then(() => {
      if (!images.length) return ready(number);
      const took = performance.now() - came;
      this.unpacked.push(took);
      return ready(number, Math.round(took * 10) / 10);
    }, () => {});
    const time = wait >= 1 ? new Promise((done) => { setTimeout(done, wait); }) : null;
    this.last = Promise.all([this.last, bitmaps, time]).then(([, bitmaps]) => {
      const start = performance.now();
      if (width !== this.width || height !== this.height) this.resize(width, height, aspect);
      // Not before, as the next picture is made from this one
      if (hasOffset) this.old.set(this.pixels);
      const data = new Uint8Array(message, 18, end - 18);
      for (const [x, y, w, h] of this.read(data, hasOffset ? this.old : this.pixels)) {
        this.context.putImageData(this.image, 0, 0, x, y, w, h);
      }
      for (const { tiles, bitmap } of bitmaps) this.draw(tiles, bitmap);
      ++this.shown;
      this.milliseconds += performance.now() - start;
    });
    this.last.catch(failed);
  }

  resize(width, height, aspect) {
    this.width = this.canvas.width = width;
    this.height = this.canvas.height = height;
    this.canvas.style.setProperty('--shape', (width * aspect) / height);
    this.image = new ImageData(width, height);
    this.pixels = new Int32Array(this.image.data.buffer);
    this.pixels.fill(BLACK);
    this.old = new Int32Array(this.pixels.length);
    this.columns = Math.ceil(width / SIZE);
  }

  draw(tiles, bitmap) {
    // A video frame has its size under other names
    const width = bitmap.displayWidth || bitmap.width;
    const height = bitmap.displayHeight || bitmap.height;
    const columns = width / SIZE;
    const pieces = [];
    for (let i = 0; i < tiles.length;) {
      // Tiles beside each other at once
      const column = i % columns;
      let count = 1;
      while (column + count < columns && tiles[i + count] === tiles[i] + count
        && (tiles[i] % this.columns) + count < this.columns) ++count;
      const [x, y] = [(tiles[i] % this.columns) * SIZE, Math.floor(tiles[i] / this.columns) * SIZE];
      const [left, top] = [column * SIZE, Math.floor(i / columns) * SIZE];
      const before = pieces[pieces.length - 1];
      // And rows of them below each other
      if (before && before.x === x && before.left === left && before.width === count * SIZE
        && before.y + before.height === y && before.top + before.height === top) before.height += SIZE;
      else pieces.push({ left, top, x, y, width: count * SIZE, height: SIZE });
      i += count;
    }
    let from = bitmap;
    if (bitmap.displayWidth && pieces.length > FEW_PIECES) {
      if (!this.copy) this.copy = document.createElement('canvas').getContext('2d', { alpha: false });
      from = this.copy.canvas;
      if (from.width < width) from.width = width;
      if (from.height < height) from.height = height;
      this.copy.drawImage(bitmap, 0, 0);
    }
    for (const { left, top, x, y, width, height } of pieces) {
      this.context.drawImage(from, left, top, width, height, x, y, width, height);
    }
    bitmap.close();
  }

  // The tiles that are sent exactly. Returns where they are.
  read(data, old) {
    const { pixels, width, height, columns, recent } = this;
    const areas = [];
    recent.fill(BLACK);
    let at = 0;
    let moved = 0;
    for (let tile = 0; ;) {
      const kind = data[at++];
      if (kind === 0xff) return areas;
      if (kind <= 250) {
        tile += kind;
        continue;
      }
      if (kind === 0xfe) {
        const x = ((data[at] | data[at + 1] << 8) << 16) >> 16;
        const y = ((data[at + 2] | data[at + 3] << 8) << 16) >> 16;
        moved = y * width + x;
        at += 4;
      }
      const column = tile % columns;
      const [x, y] = [column * SIZE, (tile - column) / columns * SIZE];
      const [w, h] = [Math.min(SIZE, width - x), Math.min(SIZE, height - y)];
      const before = areas[areas.length - 1];
      if (before && before[1] === y && before[0] + before[2] === x) before[2] += w;
      else areas.push([x, y, w, h]);
      ++tile;

      let row = y * width + x;
      const bottom = row + h * width;
      if (kind === 0xfc) {
        for (; row < bottom; row += width) pixels.set(old.subarray(row + moved, row + moved + w), row);
        continue;
      }
      let place = row;
      let right = row + w;
      let last = BLACK;
      while (row < bottom) {
        const step = data[at++];
        if (step >= 0xc0 && step !== 0xfe) {
          let count;
          let most;
          if (step < 0xe0) [count, most] = [step - 0xbf, 32];
          else if (step < 0xf0) [count, most] = [step - 0xdf, 16];
          else [count, most] = [step - 0xef, 12];
          if (count === most) {
            const more = data[at++];
            if (more === 255) {
              count += data[at] | data[at + 1] << 8;
              at += 2;
            } else {
              count += more;
            }
          }
          // In the rows that the run goes through
          while (count > 0) {
            const now = Math.min(count, right - place);
            if (step < 0xe0) {
              for (let i = 0; i < now; ++i) pixels[place + i] = old[place + moved + i];
            } else if (step < 0xf0) {
              for (let i = 0; i < now; ++i) pixels[place + i] = last;
            } else {
              for (let i = 0; i < now; ++i) pixels[place + i] = pixels[place + i - width];
            }
            place += now;
            count -= now;
            last = pixels[place - 1];
            if (place === right) {
              row += width;
              place = row;
              right = row + w;
            }
          }
          continue;
        }
        if (step < 0x40) {
          last = recent[step];
        } else {
          let red;
          let green;
          let blue;
          if (step < 0x80) {
            red = last + (step >> 4 & 3) - 2;
            green = (last >> 8) + (step >> 2 & 3) - 2;
            blue = (last >> 16) + (step & 3) - 2;
          } else if (step < 0xc0) {
            const more = data[at++];
            const add = (step & 63) - 32;
            red = last + add + (more >> 4) - 8;
            green = (last >> 8) + add;
            blue = (last >> 16) + add + (more & 15) - 8;
          } else {
            red = data[at];
            green = data[at + 1];
            blue = data[at + 2];
            at += 3;
          }
          last = BLACK | (blue & 255) << 16 | (green & 255) << 8 | red & 255;
          recent[Math.imul(last & 0xffffff, 0x9e3779b1) >>> 26] = last;
        }
        pixels[place++] = last;
        if (place === right) {
          row += width;
          place = row;
          right = row + w;
        }
      }
    }
  }
}
