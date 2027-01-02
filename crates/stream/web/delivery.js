// How unevenly the network delivers. Something that is made every 17 ms can arrive in bunches,
// above all over Wi-Fi. Waiting a little before it is shown or played evens that out.
'use strict';

// Milliseconds
const PART = 250;
const PARTS = 32;
// For `late`
const RECENT = 4;

class Delivery {
  constructor() {
    // The least and the most that the way has taken, for each of the last parts of the time
    this.parts = [];
  }

  // `made` is by the clock of the server and `now` by that of this device, so only differences
  // count. Returns how much later it is than one that came straight away.
  arrive(made, now) {
    const way = now - made;
    let part = this.parts[this.parts.length - 1];
    if (!part || now - part.start >= PART) {
      part = { start: now, least: way, most: way };
      this.parts.push(part);
      if (this.parts.length > PARTS) this.parts.shift();
    }
    part.least = Math.min(part.least, way);
    part.most = Math.max(part.most, way);
    this.least = Math.min(...this.parts.map(({ least }) => least));
    return way - this.least;
  }

  // How much later it is than the best in the last second. A network that was held up is as fast as
  // before soon after, but a machine that stood still or runs a little slow stays behind.
  late(way) {
    return way - Math.min(...this.parts.slice(-RECENT).map(({ least }) => least));
  }

  // What is enough in that share of the time
  enough(share) {
    if (!this.parts.length) return 0;
    const most = this.parts.map((part) => part.most - this.least).sort((a, b) => a - b);
    return most[Math.ceil(share * most.length) - 1];
  }
}
