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
// A picture that is due so soon after the screen is drawn is shown already
const EARLY = 4;
// More than this only wait when the page is hidden, as the screen is not drawn then
const MOST_PICTURES = 20;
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

// The first byte of a picture that is video
const VIDEO = 2;

// Whether this device unpacks H.264. Only a page with https and the TV app can.
async function has_video() {
  if (typeof VideoDecoder === 'undefined' || typeof EncodedVideoChunk === 'undefined') return false;
  try {
    const config = { codec: 'avc1.64002A', codedWidth: 1280, codedHeight: 960, optimizeForLatency: true };
    return (await VideoDecoder.isConfigSupported(config)).supported === true;
  } catch (error) {
    return false;
  }
}

// Unpacks H.264, where each picture needs the one before it
class Video {
  constructor() {
    this.decoder = null;
    this.codec = '';
    // By the number of the picture
    this.waiting = new Map();
  }

  // The name of the codec is in the part that says what comes: three bytes after 0 0 1 and 7
  static codec_of(data) {
    for (let i = 0; i + 6 < data.length; ++i) {
      if (!data[i] && !data[i + 1] && data[i + 2] === 1 && (data[i + 3] & 31) === 7) {
        return `avc1.${[4, 5, 6].map((at) => data[i + at].toString(16).padStart(2, '0')).join('')}`;
      }
    }
    return '';
  }

  open(codec) {
    this.close(new Error('There is a new video'));
    this.codec = codec;
    const fail = (error) => this.close(error);
    this.decoder = new VideoDecoder({
      output: (frame) => {
        const waits = this.waiting.get(frame.timestamp);
        this.waiting.delete(frame.timestamp);
        if (waits) waits.resolve(frame);
        else frame.close();
      },
      error: fail,
    });
    // Not all encoders say which colors these are, and a browser guesses by the size then
    const colorSpace = { primaries: 'bt709', transfer: 'bt709', matrix: 'bt709', fullRange: false };
    this.decoder.configure({ codec, optimizeForLatency: true, colorSpace });
  }

  close(error) {
    const { decoder, waiting } = this;
    this.decoder = null;
    this.codec = '';
    this.waiting = new Map();
    for (const { reject } of waiting.values()) reject(error);
    if (decoder && decoder.state !== 'closed') decoder.close();
  }

  unpack(data, number, is_whole) {
    return new Promise((resolve, reject) => {
      if (is_whole) {
        const codec = Video.codec_of(data) || this.codec;
        if (!this.decoder || codec !== this.codec) this.open(codec);
      }
      if (!this.decoder) throw new Error('The video has no beginning');
      this.waiting.set(number, { resolve, reject });
      this.decoder.decode(new EncodedVideoChunk({ type: is_whole ? 'key' : 'delta', timestamp: number, data }));
    });
  }
}

class Picture {
  // `lost` is called if this device cannot show video after all
  constructor(canvas, at_once = false, lost = () => {}) {
    this.canvas = canvas;
    this.lost = lost;
    this.has_lost = false;
    // A phone would show pictures that are half drawn with `desynchronized`, but a TV answers
    // sooner with it
    this.context = canvas.getContext('2d', { alpha: false, desynchronized: at_once });
    this.width = 0;
    this.height = 0;
    this.recent = new Int32Array(64);
    // JPEG images are made ready at the same time, but shown in order
    this.waiting = [];
    this.is_asked = false;
    this.shown = 0;
    this.milliseconds = 0;
    // Milliseconds for the JPEG images of each picture, for the numbers
    this.unpacked = [];
    // And to draw the last picture, for the server
    this.drawn = 0;
    this.video = new Video();
    this.delivery = new Delivery();
    this.delay = 0;
    this.arrived = 0;
    this.pause = 0;
  }

  // When a picture should be shown that is unpacked now. An uneven decoder is evened out just as
  // an uneven network.
  even_out(made) {
    const now = performance.now();
    const late = this.delivery.arrive(made, now);
    // Slowly, as a jump would be seen too
    const delay = Math.min(MOST_DELAY, this.delivery.enough(MOSTLY));
    this.delay += Math.max(-0.1, Math.min(1, delay - this.delay));
    return now + this.delay - late;
  }

  // The screen is drawn evenly, and pictures come unevenly. So now and then two are ready at
  // once, and then none. Each gets its own turn, unless the next one is late too.
  next() {
    const { waiting } = this;
    const now = performance.now();
    let count = 0;
    while (count < waiting.length && waiting[count].due <= now) ++count;
    if (!count && waiting.length && waiting[0].due <= now + EARLY) count = 1;
    // Each picture is made from the one before it, so none is left out
    for (const { paint } of waiting.splice(0, count)) paint();
    this.ask();
  }

  ask() {
    if (this.is_asked || !this.waiting.length) return;
    this.is_asked = true;
    requestAnimationFrame(() => {
      this.is_asked = false;
      this.next();
    });
  }

  // When the picture goes away
  close() {
    this.video.close(new Error('It is over'));
  }

  // `ready` gets the number of the picture when it can be shown, how many milliseconds its JPEG
  // images took, and how many it took to draw the one before. `failed` is called if it cannot.
  show(message, ready, failed) {
    const view = new DataView(message);
    if (view.getUint8(0) === VIDEO) {
      this.show_video(view, ready, failed);
      return;
    }
    const hasOffset = view.getUint8(1) === 1;
    const [width, height] = [view.getUint16(2, true), view.getUint16(4, true)];
    const aspect = view.getFloat32(6, true);
    const number = view.getUint32(10, true);
    const end = 18 + view.getUint32(14, true);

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
    const made = at + 4 <= message.byteLength ? view.getUint32(at, true) : null;
    const draw = (bitmaps) => {
      // Video may have left another size on the canvas
      if (width !== this.width || height !== this.height) this.resize(width, height, aspect);
      // Not before, as the next picture is made from this one
      if (hasOffset) this.old.set(this.pixels);
      const data = new Uint8Array(message, 18, end - 18);
      for (const [x, y, w, h] of this.read(data, hasOffset ? this.old : this.pixels)) {
        this.context.putImageData(this.image, 0, 0, x, y, w, h);
      }
      for (const { tiles, bitmap } of bitmaps) this.draw(tiles, bitmap);
    };
    this.queue(images, made, number, draw, ready, failed);
  }

  show_video(view, ready, failed) {
    const [width, height] = [view.getUint16(2, true), view.getUint16(4, true)];
    const aspect = view.getFloat32(6, true);
    const number = view.getUint32(10, true);
    const end = 18 + view.getUint32(14, true);
    const data = new Uint8Array(view.buffer, 18, end - 18);
    const draw = ([frame]) => {
      // The next exact picture begins from nothing
      this.width = this.height = 0;
      if (!frame) return;
      const { canvas } = this;
      if (canvas.width !== width || canvas.height !== height) {
        [canvas.width, canvas.height] = [width, height];
      }
      canvas.style.setProperty('--shape', (width * aspect) / height);
      this.context.drawImage(frame, 0, 0, width, height);
      frame.close();
    };
    const frame = this.video.unpack(data, number, view.getUint8(1) === 1).catch((problem) => {
      // The server goes on without video, and what is on its way is not shown
      if (!this.has_lost) this.lost(problem);
      this.has_lost = true;
      return null;
    });
    this.queue([frame], view.getUint32(end, true), number, draw, ready, failed);
  }

  // Draw a picture in its turn, when all that it needs is unpacked
  queue(images, made, number, draw, ready, failed) {
    const came = performance.now();
    if (this.arrived) this.pause = Math.max(this.pause, came - this.arrived);
    this.arrived = came;
    const turn = { due: Infinity, paint: null };
    this.waiting.push(turn);
    Promise.all(images).then((unpacked) => {
      const took = performance.now() - came;
      if (images.length) this.unpacked.push(took);
      turn.paint = () => {
        try {
          const start = performance.now();
          draw(unpacked);
          ++this.shown;
          this.drawn = performance.now() - start;
          this.milliseconds += this.drawn;
        } catch (problem) {
          failed(problem);
        }
      };
      turn.due = made === null ? 0 : this.even_out(made);
      const tenths = (time) => Math.round(time * 10) / 10;
      ready(number, images.length ? tenths(took) : undefined, tenths(this.drawn));
      while (this.waiting.length > MOST_PICTURES && this.waiting[0].paint) this.waiting.shift().paint();
      this.ask();
    }).catch(failed);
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
