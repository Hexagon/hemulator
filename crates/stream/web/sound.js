// Plays the sound. Each part is played where the one before it ends, and the speed follows how
// much waits, since the clocks of the server and the sound card are never quite the same.
'use strict';

// Seconds that should wait. Less has gaps, and more is late. How much it is follows the network.
const LEAST_WAIT = 0.045;
const MOST_WAIT = 0.2;
const SPARE_WAIT = 0.02;
// Much more than it should be, which takes too long to play away
const TOO_MUCH = 0.15;

class Sound {
  constructor() {
    this.gaps = 0;
    this.start(0);
  }

  // A browser only plays sound after the player has done something, so this is called then
  open() {
    const Context = window.AudioContext || window.webkitAudioContext;
    if (!this.context) this.context = new Context({ latencyHint: 'interactive' });
    this.context.resume();
  }

  start(rate) {
    this.rate = rate;
    this.next = 0;
    this.wait = LEAST_WAIT;
    this.frames = 0;
    this.last_gap = -Infinity;
    this.delivery = new Delivery();
  }

  play(message) {
    const { context } = this;
    const samples = new Int16Array(message);
    const frames = samples.length >> 1;
    if (!frames || !this.rate) return;
    const [made, came] = [this.frames / this.rate * 1000, performance.now()];
    this.delivery.arrive(made, came);
    const late = this.delivery.late(came - made) / 1000;
    this.frames += frames;
    if (!context || context.state !== 'running') return;
    this.wait = Math.max(LEAST_WAIT, Math.min(MOST_WAIT, this.delivery.enough(1) / 1000 + SPARE_WAIT));

    const buffer = context.createBuffer(2, frames, this.rate);
    const [left, right] = [buffer.getChannelData(0), buffer.getChannelData(1)];
    for (let i = 0; i < frames; ++i) {
      left[i] = samples[i * 2] / 32768;
      right[i] = samples[i * 2 + 1] / 32768;
    }
    const now = context.currentTime;
    let waiting = this.next - now;
    if (waiting < 0.002) {
      // A gap. What was held up comes right after this, and is what should wait. If nothing
      // does, the server is too slow, and it is better to have few long gaps than many.
      const again = now - this.last_gap < 1;
      if (this.next) {
        ++this.gaps;
        this.last_gap = now;
      }
      waiting = again ? this.wait : Math.max(0.01, this.wait - late);
      this.next = now + waiting;
    } else if (waiting > this.wait + TOO_MUCH) {
      return;
    }
    const source = context.createBufferSource();
    source.buffer = buffer;
    // At most half a percent, which nobody hears, or a little more when it is far off. One that
    // is late finds less waiting, which is as it should be.
    const off = waiting + late - this.wait;
    const most = Math.abs(off) > 0.04 ? 0.012 : 0.005;
    const speed = 1 + Math.max(-most, Math.min(most, off * 0.25));
    source.playbackRate.value = speed;
    source.connect(context.destination);
    source.start(this.next);
    this.next += frames / this.rate / speed;
  }
}
