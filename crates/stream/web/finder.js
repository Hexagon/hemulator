// Finds a server again that the router has given another address. An app is a page, which cannot
// hear a server announce itself, so it asks the addresses beside the last one.
'use strict';

// At once. A browser has a limit for all of its connections, and a router may take many for
// an attack.
const ASKED = 32;
// Milliseconds. A server in the same house answers in a few, and Wi-Fi can hold that back.
const WAIT = 1500;

// The other addresses in the network of `host`, the nearest first. None for a name, and for an
// address that is not one of a network at home.
function neighbors(host) {
  const parts = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(host)?.slice(1).map(Number);
  if (!parts || parts.some((part) => part > 255)) return [];
  const [a, b, c, last] = parts;
  const is_home = a === 10 || (a === 192 && b === 168) || (a === 172 && b >= 16 && b < 32);
  if (!is_home) return [];
  const others = Array.from({ length: 254 }, (_, n) => n + 1).filter((n) => n !== last);
  others.sort((one, other) => Math.abs(one - last) - Math.abs(other - last));
  return others.map((n) => `${a}.${b}.${c}.${n}`);
}

// The address where the server with this `id` is now, or nothing. `ask` gets an address and a
// signal to give up, and gives what the server there says about itself. `is_wanted` tells
// whether somebody still waits for the answer.
async function find_server({ id, host }, ask, is_wanted = () => true) {
  if (!id) return undefined;
  const left = neighbors(host);
  const all = new AbortController();
  let found;
  const look = async () => {
    while (left.length && !found && is_wanted()) {
      const address = left.shift();
      const one = new AbortController();
      const stop = () => one.abort();
      all.signal.addEventListener('abort', stop);
      const timer = setTimeout(stop, WAIT);
      try {
        const answer = await ask(address, one.signal);
        if (answer?.id === id && !found) {
          found = address;
          all.abort();
        }
      } catch { /* Nobody is there, or something else */ }
      clearTimeout(timer);
      all.signal.removeEventListener('abort', stop);
    }
  };
  await Promise.all(Array.from({ length: ASKED }, look));
  return found;
}
