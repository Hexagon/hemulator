// The menu, and the controls while a game runs. The network, the picture and the sound are in
// C++ (src/main.cpp).
'use strict';

const DEFAULT_PORT = 47989;
const KEY = { back: 10009, done: 65376, cancel: 65385, escape: 27, enter: 13, left: 37, up: 38, right: 39, down: 40 };
// The colored buttons of the remote are keys that most systems use: Z, X, Shift and Enter
const REMOTE = { 403: 0x58, 404: 0x5a, 405: 0x10, 406: 0x0d };
const PICTURES = [
  { name: '720p', width: 1280, height: 720, kilobits: 15000 },
  { name: '1080p', width: 1920, height: 1080, kilobits: 30000 },
];

const $ = (id) => document.getElementById(id);
// The browser of a TV from 2022 is Chromium 85, which has no replaceChildren
const fill = (id, ...children) => {
  $(id).textContent = '';
  $(id).append(...children);
};

// ---- What is kept -------------------------------------------------------------------------

const store = {
  get(name, otherwise) {
    try {
      return JSON.parse(localStorage.getItem(name)) ?? otherwise;
    } catch {
      return otherwise;
    }
  },
  set(name, value) {
    localStorage.setItem(name, JSON.stringify(value));
  },
};
const servers = () => store.get('servers', []);
const save_server = (server) => {
  store.set('servers', [server, ...servers().filter((s) => s.id !== server.id)]);
};

// ---- C++ ----------------------------------------------------------------------------------

const waiting = new Map();
let requests = 0;

function native(name, ...values) {
  const types = values.map((value) => (typeof value === 'string' ? 'string' : 'number'));
  Module.ccall('hemu_' + name, null, types, values);
}

function request(name, ...values) {
  return new Promise((resolve, reject) => {
    waiting.set(++requests, { resolve, reject });
    native(name, requests, ...values);
  });
}

const hemulator = {
  ready: () => start(),
  answer(number, error, value) {
    const { resolve, reject } = waiting.get(number);
    waiting.delete(number);
    if (error) reject(new Error(error));
    else resolve(value);
  },
  ended: (reason) => leave(reason),
  rumble(index, slow, fast) {
    const motor = [...navigator.getGamepads()][pad_places[index]]?.vibrationActuator;
    if (!motor) return;
    if (slow || fast) {
      // Until the next one, which is at the latest when it stops
      const strength = { duration: 5000, strongMagnitude: slow / 65535, weakMagnitude: fast / 65535 };
      motor.playEffect('dual-rumble', strength).catch(() => {});
    } else {
      motor.reset().catch(() => {});
    }
  },
};
window.hemulator = hemulator;
window.Module = { locateFile: (name) => name };

// ---- The menu -----------------------------------------------------------------------------

let go_back = () => {};
let menu_number = 0;

// `items` are [text, action, small text]. Returns whether this menu is still the one that is
// shown, for answers that come later.
function menu({ title, note = '', error = false, items = [], back, help = 'Arrows: choose    OK: open    Back: go back' }) {
  const number = ++menu_number;
  $('title').textContent = title;
  tell(note, error);
  fill('items', ...items.map(([text, action, small]) => {
    const button = document.createElement('button');
    button.textContent = text;
    if (small) button.append(Object.assign(document.createElement('small'), { textContent: small }));
    button.addEventListener('click', action);
    return button;
  }));
  $('help').textContent = help;
  go_back = back ?? (() => {});
  $('items').firstElementChild?.focus();
  return () => number === menu_number;
}

function tell(text, error = false) {
  $('note').textContent = text;
  $('note').classList.toggle('error', error);
}

function server_menu(note = '', error = false) {
  menu({
    title: 'Hemulator',
    note: note || (servers().length ? 'Choose a server' : 'Start hemu-server on your computer, and add it here.'),
    error,
    items: [
      ...servers().map((server) => [server.name, () => open_server(server), address_of(server)]),
      ['Add a server', () => add_menu()],
    ],
    back: () => window.tizen?.application.getCurrentApplication().exit(),
    help: 'Arrows: choose    OK: open    Back: end',
  });
}

const address_of = ({ host, port }) => (port === DEFAULT_PORT ? host : `${host}:${port}`);

function parse_address(text) {
  const [, host, port] = /^\s*([\w.-]+)(?::(\d+))?\s*$/.exec(text) ?? [];
  return host && { host, port: Number(port ?? DEFAULT_PORT) };
}

function add_menu(text = '', note = 'The address of the computer, such as 192.168.1.20', error = false) {
  menu({ title: 'Add a server', note, error, back: () => server_menu() });
  const input = Object.assign(document.createElement('input'), { value: text, placeholder: '192.168.1.20' });
  input.setAttribute('aria-label', 'Address');
  input.setAttribute('inputmode', 'decimal');
  const button = Object.assign(document.createElement('button'), { textContent: 'Connect' });
  const connect = async () => {
    const address = parse_address(input.value);
    if (!address) return tell('This is no address', true);
    const shown = menu({ title: 'Add a server', note: `Looking for ${address_of(address)}`, back: () => add_menu(input.value) });
    try {
      const info = await request('info', address.host, address.port);
      if (shown()) pair(address, info);
    } catch (problem) {
      if (shown()) add_menu(input.value, problem.message, true);
    }
  };
  input.addEventListener('keydown', (event) => {
    if (event.keyCode === KEY.enter || event.keyCode === KEY.done) connect();
  });
  button.addEventListener('click', connect);
  fill('items', input, button);
  input.focus();
}

async function pair(address, info) {
  const random = crypto.getRandomValues(new Uint32Array(1))[0];
  const pin = String(random % 10000).padStart(4, '0');
  const shown = menu({ title: info.name, back: () => server_menu() });
  fill('note',
    Object.assign(document.createElement('span'), { className: 'pin', textContent: pin }),
    `Type this PIN where hemu-server runs, or type there: hemu-server pin ${pin}`,
  );
  try {
    const certificate = await request('pair', address.host, address.port, pin);
    const server = { ...address, name: info.name, id: info.id, certificate };
    save_server(server);
    if (shown()) open_server(server);
  } catch (problem) {
    if (shown()) server_menu(problem.message, true);
  }
}

async function open_server(server, note = '', error = false) {
  const shown = menu({ title: server.name, note: 'Connecting', back: () => server_menu() });
  const { host, port, certificate } = server;
  try {
    const [info, games] = await Promise.all([request('info', host, port), request('apps', host, port, certificate)]);
    if (!shown()) return;
    const picture = store.get('picture', 0);
    const running = games.filter((game) => game.id === info.running);
    const row = (game, small) => [game.title, () => play(server, game), small];
    menu({
      title: server.name,
      note: note || (games.length ? '' : 'There are no packages in the folder of the server.'),
      error,
      items: [
        ...running.map((game) => row(game, 'Paused. Go on where you were.')),
        ...games.filter((game) => game.id !== info.running).map((game) => row(game)),
        [`Picture: ${PICTURES[picture].name}`, () => {
          store.set('picture', (picture + 1) % PICTURES.length);
          open_server(server);
        }, 'A sharper picture needs more from the server'],
        ['Forget this server', () => {
          store.set('servers', servers().filter((s) => s.id !== server.id));
          server_menu();
        }],
      ],
      back: () => server_menu(),
    });
  } catch (problem) {
    if (shown()) server_menu(problem.message, true);
  }
}

// ---- A game -------------------------------------------------------------------------------

let playing = null;
const paused = () => document.body.classList.contains('paused');

async function play(server, game) {
  const { host, port, certificate } = server;
  const picture = PICTURES[store.get('picture', 0)];
  const shown = menu({ title: game.title, note: 'Starting. The first time takes longer.', back: () => leave() });
  playing = { server, game };
  try {
    await request('play', host, port, certificate, game.id, picture.width, picture.height, picture.kilobits);
  } catch (problem) {
    return leave(problem.message);
  }
  if (!shown()) return;
  document.body.classList.add('playing');
  go_back = pause;
  window.webapis?.appcommon?.setScreenSaver(webapis.appcommon.AppCommonScreenSaverState.SCREEN_SAVER_OFF);
}

// The game goes on behind this menu. It only pauses when the client leaves.
function pause() {
  let_go();
  document.body.classList.replace('playing', 'paused');
  const go_on = () => {
    document.body.classList.replace('paused', 'playing');
    go_back = pause;
  };
  menu({
    title: playing.game.title,
    items: [
      ['Go on', go_on],
      ['Leave', () => leave(), 'The game pauses until you come back'],
      ['End the game', () => leave('', true)],
    ],
    back: go_on,
    help: 'Arrows: choose    OK: open    Back: go on',
  });
}

// The page is loaded again after a game, so that the player of the TV starts afresh
async function leave(problem = '', end = false) {
  if (!playing || playing.leaving) return;
  playing.leaving = true;
  const { server } = playing;
  await request('stop').catch(() => {});
  if (end) await request('quit', server.host, server.port, server.certificate).catch(() => {});
  sessionStorage.setItem('after', JSON.stringify({ id: server.id, problem }));
  location.reload();
}

// ---- Keys, mouse and gamepads -------------------------------------------------------------

const held = new Set();

function let_go() {
  for (const code of held) native('key', code, 0);
  held.clear();
  for (let button = 1; button <= 3; ++button) native('mouse_button', button, 0);
  send_pads(true);
}

const in_game = () => document.body.classList.contains('playing');

function move_focus(step) {
  const items = [...$('items').children];
  const next = items.indexOf(document.activeElement) + step;
  const item = items[Math.max(0, Math.min(items.length - 1, next))];
  item?.focus();
  item?.scrollIntoView({ block: 'nearest' });
}

window.addEventListener('keydown', (event) => {
  const code = event.keyCode;
  const typing = document.activeElement?.tagName === 'INPUT';
  if (code === KEY.back || (code === KEY.escape && !in_game())) {
    event.preventDefault();
    return go_back();
  }
  if (in_game()) {
    const key = REMOTE[code] ?? code;
    if (key > 0 && key < 256) {
      event.preventDefault();
      // Also when it repeats, as a keyboard of a PC does
      held.add(key);
      native('key', key, 1);
    }
  } else if (code === KEY.up || code === KEY.down) {
    event.preventDefault();
    move_focus(code === KEY.up ? -1 : 1);
  } else if (!typing && (code === KEY.left || code === KEY.right)) {
    event.preventDefault();
  }
});

window.addEventListener('keyup', (event) => {
  const key = REMOTE[event.keyCode] ?? event.keyCode;
  if (held.delete(key)) native('key', key, 0);
});

const MOUSE_BUTTONS = [1, 2, 3];
window.addEventListener('mousemove', (event) => {
  if (in_game() && (event.movementX || event.movementY)) native('mouse_move', event.movementX, event.movementY);
});
for (const [name, down] of [['mousedown', 1], ['mouseup', 0]]) {
  window.addEventListener(name, (event) => {
    if (in_game() && MOUSE_BUTTONS[event.button]) native('mouse_button', MOUSE_BUTTONS[event.button], down);
  });
}
window.addEventListener('wheel', (event) => {
  if (in_game() && event.deltaY) native('wheel', event.deltaY < 0 ? 120 : -120);
});
window.addEventListener('contextmenu', (event) => event.preventDefault());
document.addEventListener('visibilitychange', () => {
  // Another app is in front, and the TV has taken the player
  if (document.hidden) leave();
});

// The bit of each button of a standard gamepad. The triggers are sent as values.
const PAD_BUTTONS = [0x1000, 0x2000, 0x4000, 0x8000, 0x100, 0x200, 0, 0, 0x20, 0x10, 0x40, 0x80, 1, 2, 4, 8, 0x400];
const PAD_BACK = 0x20, PAD_START = 0x10;
// Which gamepad of the TV each player has
let pad_places = [];
let sent_pads = [];
let menu_buttons = 0;
let menu_since = 0;

const buttons_of = (pad) => pad.buttons.reduce((all, button, i) => all | (button.pressed ? PAD_BUTTONS[i] ?? 0 : 0), 0);

function pad_state(pad, mask, neutral) {
  if (neutral) return [mask, 0, 0, 0, 0, 0, 0, 0];
  const stick = (value, sign) => Math.max(-32768, Math.min(32767, Math.round((value ?? 0) * 32767 * sign)));
  const trigger = (i) => Math.round((pad.buttons[i]?.value ?? 0) * 255);
  const [left_x, left_y, right_x, right_y] = pad.axes;
  return [mask, buttons_of(pad), trigger(6), trigger(7),
    stick(left_x, 1), stick(left_y, -1), stick(right_x, 1), stick(right_y, -1)];
}

function connected_pads() {
  const all = [...navigator.getGamepads()];
  // A player keeps the place when another gamepad is unplugged
  for (const pad of all) {
    if (pad && !pad_places.includes(pad.index)) {
      const free = pad_places.findIndex((place) => !all[place]);
      pad_places[free < 0 ? pad_places.length : free] = pad.index;
    }
  }
  return pad_places.slice(0, 16).map((place) => all[place] ?? null);
}

function send_pads(neutral = false) {
  const pads = connected_pads();
  const mask = pads.reduce((bits, pad, i) => bits | (pad ? 1 << i : 0), 0);
  pads.forEach((pad, i) => {
    if (!pad && !sent_pads[i]) return;
    const state = pad ? pad_state(pad, mask, neutral) : pad_state(null, mask, true);
    if (sent_pads[i]?.join() === state.join()) return;
    sent_pads[i] = pad ? state : null;
    native('pad', i, ...state);
  });
}

function steer_menu() {
  const pads = connected_pads().filter(Boolean);
  let buttons = 0;
  for (const pad of pads) {
    buttons |= buttons_of(pad);
    if (pad.axes[1] < -0.6) buttons |= 1;
    if (pad.axes[1] > 0.6) buttons |= 2;
  }
  const pressed = buttons & ~menu_buttons;
  menu_buttons = buttons;
  if (pressed & 1) move_focus(-1);
  if (pressed & 2) move_focus(1);
  if (pressed & 0x1000) document.activeElement?.click();
  if (pressed & 0x2000) go_back();
}

setInterval(() => {
  if (!in_game()) return steer_menu();
  send_pads();
  // Select and Start for a second open the menu
  const both = connected_pads().some((pad) => pad && (buttons_of(pad) & (PAD_BACK | PAD_START)) === (PAD_BACK | PAD_START));
  if (!both) menu_since = 0;
  else if (!menu_since) menu_since = Date.now();
  else if (Date.now() - menu_since > 1000) {
    menu_since = 0;
    // What is held now is not for the menu
    menu_buttons = ~0;
    pause();
  }
}, 4);

// ---- Start --------------------------------------------------------------------------------

async function start() {
  // The keys of the remote that an app has to ask for. Not all remotes have them.
  for (const key of ['ColorF0Red', 'ColorF1Green', 'ColorF2Yellow', 'ColorF3Blue']) {
    try {
      window.tizen?.tvinputdevice.registerKey(key);
    } catch { /* The others still work */ }
  }
  let identity = store.get('identity');
  if (!identity) {
    menu({ title: 'Hemulator', note: 'Getting ready. This is only needed once.' });
    try {
      identity = await request('create_identity');
    } catch (problem) {
      return tell(problem.message, true);
    }
    store.set('identity', identity);
  }
  native('set_identity', identity.certificate, identity.key);
  const after = JSON.parse(sessionStorage.getItem('after') ?? 'null');
  sessionStorage.removeItem('after');
  const server = after && servers().find((s) => s.id === after.id);
  if (server) open_server(server, after.problem, Boolean(after.problem));
  else server_menu();
}

menu({ title: 'Hemulator', note: 'Starting' });
