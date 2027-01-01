// Plays the sound. Each part is played where the one before it ends, and the speed follows how
// much waits, since the clocks of the server and the sound card are never quite the same.
'use strict';

// Seconds that should wait. Less has gaps, and more is late.
const WAIT = 0.045;
const MOST_WAIT = 0.15;

class Sound {
  constructor() {
    this.gaps = 0;
    this.next = 0;
    this.wait = WAIT;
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
    this.wait = WAIT;
  }

  play(message) {
    const { context } = this;
    if (!context || context.state !== 'running' || !this.rate) return;
    const samples = new Int16Array(message);
    const frames = samples.length >> 1;
    if (!frames) return;
    const buffer = context.createBuffer(2, frames, this.rate);
    const [left, right] = [buffer.getChannelData(0), buffer.getChannelData(1)];
    for (let i = 0; i < frames; ++i) {
      left[i] = samples[i * 2] / 32768;
      right[i] = samples[i * 2 + 1] / 32768;
    }
    const now = context.currentTime;
    let waiting = this.next - now;
    if (waiting < 0.002) {
      // A gap. If they come often, this network needs more.
      if (this.next) {
        ++this.gaps;
        this.wait = Math.min(this.wait + 0.01, MOST_WAIT - 0.04);
      }
      this.next = now + this.wait;
      waiting = this.wait;
    } else if (waiting > MOST_WAIT) {
      return;
    }
    const source = context.createBufferSource();
    source.buffer = buffer;
    // At most half a percent, which nobody hears
    const speed = 1 + Math.max(-0.005, Math.min(0.005, (waiting - this.wait) * 0.1));
    source.playbackRate.value = speed;
    source.connect(context.destination);
    source.start(this.next);
    this.next += frames / this.rate / speed;
  }
}
