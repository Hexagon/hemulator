// Plays sound with the code of the page over networks that deliver unevenly, without waiting
'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');

const code = ['delivery.js', 'sound.js']
  .map((file) => fs.readFileSync(path.join(__dirname, '../web', file), 'utf8')).join('\n');
const RATE = 48000;
const FRAMES = 800;
let now = 0;
const Sound = vm.runInNewContext(`${code}; Sound`, { performance: { now: () => now * 1000 } });

// `held` says how long the network holds back what is sent at a time, in seconds. Returns the
// gaps and how much waits, both after the first ten seconds.
function play(held, speed = 1) {
  const sound = new Sound();
  sound.context = {
    state: 'running',
    get currentTime() { return now; },
    createBuffer: () => ({ getChannelData: () => [] }),
    createBufferSource: () => ({ playbackRate: {}, connect() {}, start() {} }),
  };
  sound.start(RATE);
  const message = new Int16Array(FRAMES * 2).buffer;
  let before = 0;
  let last = 0;
  for (let i = 0; i < 1800; ++i) {
    const sent = i * FRAMES / RATE / speed;
    last = now = Math.max(last, sent + held(sent));
    sound.play(message);
    if (i === 600) before = sound.gaps;
  }
  return { gaps: sound.gaps - before, waits: sound.next - now };
}

function check(what, { gaps, waits }, most_gaps, most_waits) {
  console.log(what, gaps, 'gaps', waits.toFixed(3), 's wait');
  if (gaps > most_gaps || waits > most_waits) throw new Error(what);
}

check('An even network', play(() => 0.003), 0, 0.07);
// Every second it stands still for a while, and then all comes at once
const stands = (time) => (sent) => Math.max(0.003, time - sent % 1);
check('Short stops', play(stands(0.1)), 0, 0.15);
check('Stops that are too long', play(stands(0.3)), 21, 0.36);
check('A slow server', play(() => 0.003, 0.9), 30, 0.25);
// Once the network is fine again, the delay goes away
check('A stop long ago', play((sent) => (sent < 5 ? stands(0.15)(sent) : 0.003)), 0, 0.075);
// The machine itself stands still for a moment now and then, and does not make up for that. The
// network is uneven as always.
const uneven = (sent) => 0.003 + 0.012 * Math.abs(Math.sin(sent * 50));
const lost = (time) => (sent) => uneven(sent) + Math.floor(sent / 4) * time;
check('A machine that stops', play(lost(0.06)), 1, 0.12);
check('A machine that is a little slow', play(uneven, 0.99), 0, 0.12);
