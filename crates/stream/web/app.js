// The menu, and a game that runs. The same page is the app for TVs, which has no server of
// its own and asks for the address.
'use strict';

const DEFAULT_PORT = 8640;
// The page is from a server, or an app: one that a browser installs (clients/web), or that of a TV
const IS_TV = !location.protocol.startsWith('http');
const IS_APP = IS_TV || Boolean(document.documentElement.dataset.app);
const HOME = IS_APP ? null : { host: location.hostname, port: Number(location.port || 80) };
// Where the other one is, for browsers that let it reach a server at home
const INSTALL = 'https://hemulator.56k.guru/play/';
const CAN_INSTALL = HOME && Number(/Chrome\/(\d+)/.exec(navigator.userAgent)?.[1]) >= 147;
const HAS_TOUCH = !IS_TV && navigator.maxTouchPoints > 0 && matchMedia('(pointer: coarse)').matches;
const MENU_KEYS = 'Ctrl+Alt+M, or Select and Start on a gamepad for a second, opens the menu.';

const help = (enter, back) => (HAS_TOUCH ? '' : `Arrows: choose    ${IS_TV ? 'OK' : 'Enter'}: ${enter}    ${IS_TV ? 'Back' : 'Esc'}: ${back}`);
const HELP = help('open', 'go back');

const $ = (id) => document.getElementById(id);
const fill = (id, ...children) => {
  $(id).textContent = '';
  $(id).append(...children);
};
const element = (kind, values) => Object.assign(document.createElement(kind), values);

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
const address_of = ({ host, port }) => `${host}:${port}`;
const servers = () => store.get('servers', []);
// The one with the same id is the same server, before it got another address
const is_same = (one, other) => address_of(one) === address_of(other) || Boolean(one.id && one.id === other.id);
const without = (server) => servers().filter((other) => !is_same(other, server));
const save_server = (server) => store.set('servers', [server, ...without(server)]);
const forget_server = (server) => store.set('servers', without(server));

// ---- The server ---------------------------------------------------------------------------

class Refused extends Error {}
// Milliseconds until a server that has answered this app before counts as gone
const PATIENCE = 5000;

async function request(server, path, body, signal) {
  let answer;
  const headers = server.token ? { Authorization: `Bearer ${server.token}` } : {};
  const options = body ? { method: 'POST', headers, body: JSON.stringify(body), signal } : { headers, signal };
  try {
    answer = await fetch(`http://${address_of(server)}/api/${path}`, options);
  } catch {
    throw new Error(IS_APP && !IS_TV ? 'The server does not answer. Is it on, and may this app reach devices in your local network?' : 'The server does not answer');
  }
  if (answer.status === 401) throw new Refused(await answer.text());
  if (!answer.ok) throw new Error(await answer.text());
  return answer;
}
const ask = async (...what) => (await request(...what)).json();

// What the server says about itself. A browser can wait for minutes at an address where nobody
// is. Only a known server has a limit, as the first time the player may have to allow it.
// Without the token, since it can be another server by now.
async function about({ host, port, id }) {
  const server = { host, port };
  if (!IS_APP || !id) return ask(server, 'server');
  const control = new AbortController();
  const timer = setTimeout(() => control.abort(), PATIENCE);
  try {
    return await ask(server, 'server', undefined, control.signal);
  } finally {
    clearTimeout(timer);
  }
}

// The pictures of the apps in the list, kept for as long as the page is open
const covers = new Map();
async function load_cover(server, { id, cover }) {
  const name = `${address_of(server)}/${id}`;
  const known = covers.get(name);
  if (known && known.cover === cover) return known.url;
  const url = URL.createObjectURL(await (await request(server, `cover/${id}`)).blob());
  if (known) URL.revokeObjectURL(known.url);
  covers.set(name, { cover, url });
  return url;
}

// ---- The menu -----------------------------------------------------------------------------

let go_back = () => {};
let menu_number = 0;

// Loads what is seen or nearly so
let seen = null;

// `items` are headings as text, and [text, action, small text, cover], where a cover has a letter until `load` has the
// address of an image. Returns whether this menu is still the one that is
// shown, for answers that come later.
function menu({ title, note = '', error = false, items = [], back, help = HELP }) {
  const number = ++menu_number;
  $('title').textContent = title;
  tell(note, error);
  if (seen) seen.disconnect();
  seen = new IntersectionObserver((entries) => {
    for (const { target, isIntersecting } of entries) {
      if (!isIntersecting) continue;
      seen.unobserve(target);
      target.load();
    }
  }, { root: $('items'), rootMargin: '50%' });
  fill('items', ...items.map((item) => {
    if (typeof item === 'string') return element('h2', { textContent: item });
    const [text, action, small, cover] = item;
    const button = element('button', { textContent: text });
    if (small) button.append(element('small', { textContent: small }));
    button.addEventListener('click', action);
    if (cover) add_cover(button, cover);
    return button;
  }));
  $('help').textContent = help;
  go_back = back || (() => {});
  const headings = [...$('items').querySelectorAll('h2')];
  // For a finger or a mouse. A remote has the arrows to the side.
  $('groups').hidden = IS_TV || !headings.length;
  fill('groups', ...headings.map((heading) => {
    const button = element('button', { textContent: heading.textContent, tabIndex: -1 });
    button.addEventListener('click', () => go_to(heading));
    return button;
  }));
  choices()[0]?.focus();
  $('items').scrollTop = 0;
  return () => number === menu_number;
}

function add_cover(button, { letter, load }) {
  const words = element('span');
  words.append(...button.childNodes);
  const box = element('span', { className: 'cover', textContent: letter });
  box.setAttribute('aria-hidden', 'true');
  button.className = 'covered';
  button.append(box, words);
  if (!load) return;
  box.load = async () => {
    try {
      const image = element('img', { alt: '', src: await load() });
      await image.decode();
      box.textContent = '';
      box.append(image);
    } catch { /* The letter stays */ }
  };
  seen.observe(box);
}

function tell(text, error = false) {
  $('note').textContent = text;
  $('note').classList.toggle('error', error);
}

// A field and a button. `action` gets what was typed.
function question({ title, note, error, hint, button, back }, action) {
  menu({ title, note, error, back });
  const input = element('input', { placeholder: hint, autocomplete: 'off' });
  input.setAttribute('aria-label', hint);
  input.setAttribute('inputmode', 'decimal');
  input.addEventListener('keydown', (event) => {
    // The second is "Done" on the keyboard of a TV
    if (event.keyCode === KEY.enter || event.keyCode === 65376) action(input.value);
  });
  const go = element('button', { textContent: button });
  go.addEventListener('click', () => action(input.value));
  fill('items', input, go);
  input.focus();
}

function server_menu(note = '', error = false) {
  if (HOME) return open_server(servers().find((server) => address_of(server) === address_of(HOME)) || HOME, note, error);
  menu({
    title: 'Hemulator',
    note: note || (servers().length ? 'Choose a server' : 'Start hemu-server on your computer, and add it here.'),
    error,
    items: [
      ...servers().map((server) => [server.name, () => open_server(server), address_of(server)]),
      ['Add a server', () => add_menu()],
    ],
    back: () => window.tizen?.application.getCurrentApplication().exit(),
    help: IS_TV ? help('open', 'end') : HELP,
  });
}

function add_menu(note = 'The address that the server shows, such as 192.168.1.20', error = false) {
  question({ title: 'Add a server', note, error, hint: 'Address', button: 'Connect', back: () => server_menu() }, connect);
}

function connect(text) {
  const [, host, port] = /^\s*(?:http:\/\/)?([\w.-]+)(?::(\d+))?\/?\s*$/.exec(text) || [];
  if (!host) return tell('This is no address', true);
  const server = { host, port: Number(port || DEFAULT_PORT) };
  open_server(servers().find((other) => address_of(other) === address_of(server)) || server);
}

function pair_menu(server, name, note, error = false) {
  note = note || 'Type the code that the server shows.';
  const back = HOME ? undefined : () => server_menu();
  question({ title: name, note, error, hint: 'Code', button: 'Connect', back }, async (code) => {
    tell('Connecting');
    try {
      const { token } = await ask(server, 'pair', { code: code.replace(/\s/g, '') });
      const known = { ...server, name, token };
      save_server(known);
      open_server(known);
    } catch (problem) {
      pair_menu(server, name, problem.message, true);
    }
  });
}

async function open_server(server, note = '', error = false) {
  const shown = menu({ title: server.name || 'Hemulator', note: 'Connecting', back: HOME ? undefined : () => server_menu() });
  const again = (problem) => {
    if (!shown()) return;
    if (!HOME) return server_menu(problem.message, true);
    menu({ title: 'Hemulator', note: problem.message, error: true, items: [['Try again', () => open_server(server)]] });
  };
  let name;
  try {
    let id;
    try {
      ({ name, id } = await about(server));
    } catch (problem) {
      if (!IS_APP || !server.id || !shown()) throw problem;
      tell('The server does not answer. Looking for it at other addresses');
      const ask_at = (host, signal) => ask({ host, port: server.port }, 'server', undefined, signal);
      const host = await find_server(server, ask_at, shown);
      if (!host || !shown()) throw problem;
      server = { ...server, host };
      save_server(server);
      ({ name, id } = await about(server));
    }
    if (server.id !== id) {
      // Another server than the one before at this address, which must not get its token. It can
      // be one that is known from elsewhere, and after an update the same one with its first id.
      const known = id && servers().find((other) => other.id === id);
      const token = known ? known.token : server.id ? undefined : server.token;
      server = { host: server.host, port: server.port, token, id };
    }
    const { apps, running } = await ask(server, 'apps');
    if (!shown()) return;
    // One in the local network needs no code, but is worth keeping too
    if (IS_APP) save_server({ ...server, name });
    const has_covers = apps.some(({ cover }) => cover);
    const cover_of = (app) => has_covers && {
      letter: app.title.split(' / ').pop().slice(0, 1).toUpperCase(),
      load: app.cover && (() => load_cover(server, app)),
    };
    const row = (app, small, title = app.title) => [title, () => play(server, app), small, cover_of(app)];
    const others = apps.filter((app) => app.id !== running);
    const groups = grouped(others);
    menu({
      title: name,
      note: note || (apps.length ? '' : 'There are no packages in the folder of the server.'),
      error,
      items: [
        ...apps.filter((app) => app.id === running).map((app) => row(app, 'Paused. Go on where you were.')),
        ...(groups ? groups.flatMap(([group, members]) => [
          group, ...members.map((app) => row(app, undefined, short_title(app))),
        ]) : others.map((app) => row(app))),
        ...(groups && (CAN_INSTALL || !HOME) ? [IS_TV ? 'This server' : 'More'] : []),
        ...(CAN_INSTALL ? [['Install as an app', () => {
          location.href = `${INSTALL}?server=${address_of(HOME)}`;
        }, 'For this device']] : []),
        ...(HOME ? [] : [['Forget this server', () => {
          forget_server(server);
          server_menu();
        }]]),
      ],
      back: HOME ? undefined : () => server_menu(),
      help: HAS_TOUCH ? '' : `${IS_TV ? HELP : MENU_KEYS}${groups ? '    Left, right: next system' : ''}`,
    });
  } catch (problem) {
    if (problem instanceof Refused) {
      if (shown()) pair_menu(server, name);
    } else {
      again(problem);
    }
  }
}

// ---- A game -------------------------------------------------------------------------------

let game = null;
const can_show_video = has_video();
const sound = new Sound();
const controls = new Controls((input) => {
  if (game && game.socket.readyState === WebSocket.OPEN) game.socket.send(JSON.stringify(input));
});
const pointer = new Pointer(controls, () => $('screen'), $('cross'));
const keyboard = new Keyboard($('keyboard'), controls);
const in_game = () => document.body.classList.contains('playing');
const touch = new Touch($('touch'), controls, () => pause());
const uses_touch = () => document.documentElement.classList.contains('touch');
const use_touch = (on) => document.documentElement.classList.toggle('touch', on);
use_touch(HAS_TOUCH);

// A phone has no room for the rest of the browser. An installed app asks too, as Chrome shows
// the address there when a page with https talks to a server without.
let wants_full = HAS_TOUCH;
function fill_screen() {
  if (wants_full && !document.fullscreenElement) document.documentElement.requestFullscreen?.().catch(() => {});
}

async function play(server, app, takes_over = false) {
  // This is called by what the player did, which a browser wants for sound
  sound.open();
  // And for this too
  fill_screen();
  const shown = menu({ title: app.title, note: 'Starting. The first time takes longer.', back: () => open_server(server) });
  try {
    if (!takes_over) {
      const { apps, running, playing } = await ask(server, 'apps');
      if (!shown()) return;
      if (playing) {
        const other = apps.find(({ id }) => id === running)?.title || 'A game';
        const end = running === app.id ? 'You go on with it here.' : 'It ends there. What is not saved is lost.';
        menu({
          title: app.title,
          note: `${other} is being played on another device. ${end}`,
          items: [['Go back', () => open_server(server)], ['Play here instead', () => play(server, app, true)]],
          back: () => open_server(server),
        });
        return;
      }
    }
    await ask(server, 'start', { app: app.id });
  } catch (problem) {
    if (shown()) open_server(server, problem.message, true);
    return;
  }
  const video = await can_show_video;
  if (!shown()) return;
  const connect = (path) => {
    const socket = new WebSocket(`ws://${address_of(server)}/${path}`);
    socket.binaryType = 'arraybuffer';
    socket.addEventListener('open', () => socket.send(JSON.stringify({ token: server.token, video })));
    return socket;
  };
  // A new one each time, since a canvas keeps its picture
  const canvas = element('canvas', { id: 'screen', tabIndex: -1 });
  $('screen').replaceWith(canvas);
  const socket = connect('play');
  const picture = new Picture(canvas, IS_TV, (problem) => {
    if (game !== mine) return;
    report(problem);
    socket.send(JSON.stringify({ video: false }));
  });
  // `has` is what the app takes besides buttons, and `steers` whether arrows are for its mouse
  const mine = { server, app, socket, picture, bytes: 0, size: 0, has: {}, steers: false };
  game = mine;
  pointer.set(false);
  document.documentElement.classList.remove('aims');
  let listener;
  socket.addEventListener('message', ({ data }) => {
    if (typeof data === 'string') {
      const message = JSON.parse(data);
      if (message.kind === 'rumble') controls.rumble(message);
      if (message.kind === 'facts') mine.facts = message;
      if (message.kind === 'end') leave(message.reason);
      return;
    }
    if (game !== mine) return;
    if (!listener) {
      // The server has the game ready now
      listener = mine.listener = connect('sound');
      listener.addEventListener('message', (event) => {
        if (typeof event.data === 'string') sound.start(JSON.parse(event.data).rate);
        else sound.play(event.data);
      });
      document.body.className = 'playing';
      if (IS_TV) report(`The TV gives: ${devices()}`);
      canvas.focus();
      go_back = pause;
      ask(server, 'controls').then((has) => {
        if (game !== mine) return;
        mine.has = has;
        touch.show(has);
        pointer.set(has.aim);
        document.documentElement.classList.toggle('aims', Boolean(has.aim));
        // A computer is nothing without a mouse, and a TV has none
        const wants = IS_TV && has.pointer && !has.groups.length;
        mine.steers = store.get('steers', {})[`${address_of(server)}/${app.id}`] ?? wants;
        if (mine.steers) say(steer_help(), 8000);
      }).catch(() => {});
      // Only a page with https has this
      navigator.wakeLock?.request('screen').catch(() => {});
      try {
        window.webapis?.appcommon?.setScreenSaver(webapis.appcommon.AppCommonScreenSaverState.SCREEN_SAVER_OFF);
      } catch (problem) {
        report(problem);
      }
    }
    mine.bytes += data.byteLength;
    picture.show(data, (shown, unpacked, drawn) => {
      if (socket.readyState === WebSocket.OPEN) socket.send(JSON.stringify({ shown, unpacked, drawn }));
    }, (problem) => {
      if (game !== mine) return;
      report(problem);
      leave('This device could not show the picture');
    });
  });
  socket.addEventListener('close', () => {
    if (game === mine) leave('The connection to the server ended');
  });
}

// An error is for the log of the server, since a TV shows none. Each one once.
const reported = new Set();
function report(problem) {
  const text = `${problem?.name || ''} ${problem?.message || problem} ${problem?.stack || ''}`;
  if (reported.has(text) || game?.socket.readyState !== WebSocket.OPEN) return;
  reported.add(text);
  game.socket.send(JSON.stringify({ problem: text }));
}
window.addEventListener('error', (event) => report(event.error || event.message));
window.addEventListener('unhandledrejection', (event) => report(event.reason));

const go_on = () => {
  document.body.className = 'playing';
  fill_screen();
  $('screen').focus();
  go_back = pause;
};

const let_go = () => {
  touch.let_go();
  keyboard.let_go();
  pointer.let_go();
  controls.let_go();
};

// The game goes on behind this menu. It only pauses when the client leaves.
async function pause() {
  let_go();
  say('');
  touch.type(false);
  keyboard.close();
  if (document.pointerLockElement) document.exitPointerLock();
  document.body.className = 'paused';
  const mine = game;
  let choices = [];
  const show = () => menu({
    title: mine.app.title,
    items: [
      ['Go on', go_on],
      ...(uses_touch() ? [] : pointing_items(mine)),
      ...choices.map((choice) => pause_item(choice, show)),
      ...(!IS_TV && document.fullscreenEnabled ? [[document.fullscreenElement ? 'Leave full screen' : 'Full screen', () => {
        wants_full = !document.fullscreenElement;
        if (!wants_full) document.exitFullscreen();
        go_on();
      }]] : []),
      [$('facts').hidden ? 'Show numbers' : 'Hide numbers', () => {
        $('facts').hidden = !$('facts').hidden;
        go_on();
      }],
      ['Leave', () => leave(), 'The game pauses until you come back'],
      ['End the game', () => leave('', true)],
    ],
    back: go_on,
    help: IS_TV ? `${help('open', 'go on')}${mine.steers ? `\n\nIn the game\n${steer_help()}` : ''}` : HAS_TOUCH ? '' : MENU_KEYS,
  });
  const shown = show();
  try {
    ({ choices } = await ask(mine.server, 'menu'));
    // The player may have been faster
    if (game === mine && shown() && document.body.className === 'paused') show();
  } catch { /* The rest of the menu still works */ }
}

// ---- A mouse and a keyboard for those who have none


function steer_help() {
  const { aim, keyboard: types } = game.has;
  if (aim) return 'Arrows: aim    OK: press';
  const remote = `Arrows: move the mouse    OK: click, hold to drag    Play/Pause: right button${types ? '    Channel up: keyboard' : ''}`;
  const pad = `Left stick: move the mouse    A: click    B: right button${types ? '    Y: keyboard' : ''}`;
  if (!IS_TV) return pad;
  return controls.places.length ? `${remote}\n${pad}` : remote;
}

function pointing_items({ server, app, has, steers }) {
  const what = has.aim ? ['Aim with the arrows', 'Stop aiming with the arrows'] : ['Steer the mouse without a mouse', 'Stop steering the mouse'];
  const turn = () => {
    game.steers = !steers;
    store.set('steers', { ...store.get('steers', {}), [`${address_of(server)}/${app.id}`]: !steers });
    go_on();
    if (!steers) say(steer_help(), 8000);
  };
  const how = has.aim ? 'They are for the game again' : 'The arrows and the gamepad are for the game again';
  const ways = has.aim ? 'For a remote control. A gamepad has the right stick and the right trigger.' : 'With the arrows of a remote control, or a gamepad';
  return [
    ...(has.keyboard ? [['Keyboard', () => {
      go_on();
      open_keyboard();
    }, 'For a remote control or a gamepad']] : []),
    ...(has.pointer || has.aim ? [[what[Number(steers)], turn, steers ? how : ways]] : []),
  ];
}

function open_keyboard() {
  let_go();
  if (document.pointerLockElement) document.exitPointerLock();
  const remote = 'OK: press    Play/Pause: delete    Channel up: space    Channel down: Shift    Back: close';
  const pad = 'A: press    X: delete    Y: space    L1: Shift    Start: Enter    B: close';
  const ways = [...(IS_TV ? [remote] : []), ...(controls.places.length ? [pad] : [])];
  keyboard.open(ways.join('\n') || 'Arrows: choose    Enter: press    Esc: close');
  go_back = close_keyboard;
}

function close_keyboard() {
  keyboard.close();
  go_back = pause;
}

const ARROWS = { [KEY.left]: [-1, 0], [KEY.up]: [0, -1], [KEY.right]: [1, 0], [KEY.down]: [0, 1] };
// The colored buttons of a remote while the keyboard is there: delete, space, Shift and Enter
const TYPES = { 403: 8, 404: 32, 405: 0x10, 406: 13 };

// A key that is for the keyboard on the screen, or for the mouse. Returns whether it was.
function steer_key(event, down) {
  const { repeat } = event;
  const code = remote_code(event);
  const way = ARROWS[code];
  if (keyboard.is_open()) {
    if (!way && code !== KEY.enter && code !== KEY.escape && !TYPES[code]) return false;
    if (!down) return true;
    if (way) keyboard.walk(way);
    else if (code === KEY.escape) close_keyboard();
    else keyboard.press(TYPES[code]);
    return true;
  }
  if (!game.steers) return false;
  const { aim, keyboard: types } = game.has;
  if (way) pointer.arrow(code, way, down);
  else if (code === KEY.enter && aim) repeat || pointer.button(0, down);
  else if (code === KEY.enter) repeat || pointer.press(down, () => say('The button is held. Move with the arrows, and press OK to let go.', 5000));
  else if (aim) return false;
  else if (code === 403) repeat || pointer.button(2, down);
  else if (code === 404 && types) down && !repeat && open_keyboard();
  else if (code === 405) down && !repeat && say(pointer.toggle() ? 'The button is held' : 'The button is released');
  else return false;
  return true;
}

// The same for gamepads. `pressed`, `released` and `again` are bits of their buttons.
function type_with_pad({ held, pressed, again }) {
  const both = pressed | again;
  for (const [bit, way] of [[PAD.up, [0, -1]], [PAD.down, [0, 1]], [PAD.left, [-1, 0]], [PAD.right, [1, 0]]]) {
    if (both & bit) keyboard.walk(way);
  }
  if (pressed & PAD.a) keyboard.press();
  if (both & PAD.x) keyboard.press(8);
  if (pressed & PAD.y) keyboard.press(32);
  if (pressed & PAD.l1) keyboard.press(0x10);
  if (pressed & PAD.start && !(held & PAD.back)) keyboard.press(13);
  if (pressed & PAD.b) close_keyboard();
}

const PAD_KEYS = [[PAD.up, KEY.up], [PAD.down, KEY.down], [PAD.left, KEY.left], [PAD.right, KEY.right], [PAD.x, KEY.enter], [PAD.l1, KEY.escape]];

function steer_with_pad({ pressed, released }) {
  for (const [bit, code] of PAD_KEYS) {
    if (pressed & bit) controls.press(code, true);
    if (released & bit) controls.press(code, false);
  }
  for (const [bit, button] of [[PAD.a, 0], [PAD.b, 2]]) {
    if ((pressed | released) & bit) pointer.button(button, Boolean(pressed & bit));
  }
  if (pressed & PAD.y && game.has.keyboard) open_keyboard();
}

let pulled = false;
let looked = 0;
function steer(changes) {
  const seconds = Math.min(0.05, (performance.now() - looked) / 1000);
  looked = performance.now();
  const pads = controls.pads().filter(Boolean);
  const sticks = (first) => pads.map(({ axes }) => [axes[first] || 0, axes[first + 1] || 0]);
  if (keyboard.is_open()) type_with_pad(changes);
  else if (game.has.aim) {
    pointer.look(seconds, sticks(2));
    const pulls = pads.some(({ buttons }) => buttons[7] && buttons[7].pressed);
    if (pulls !== pulled) pointer.button(0, pulls);
    pulled = pulls;
  } else if (game.steers) {
    pointer.look(seconds, sticks(0));
    pointer.wheel(sticks(2).reduce((sum, [, y]) => sum + y, 0), seconds);
    steer_with_pad(changes);
  }
  // The game gets none of it
  controls.look(keyboard.is_open() || (game.steers && !game.has.aim));
}

// Something that the server can do with the game
function pause_item({ id, title, note, choices }, back) {
  const mine = game;
  if (choices.length) {
    const open = () => menu({ title, items: choices.map((choice) => pause_item(choice, open)), back });
    return [title, open, note];
  }
  return [title, async () => {
    try {
      const { text } = await ask(mine.server, 'choose', { id });
      if (game !== mine) return;
      go_on();
      say(text);
    } catch (problem) {
      if (game === mine) tell(problem.message, true);
    }
  }, note];
}

// For a moment, over the game
let says = 0;
function say(text, time = 3000) {
  clearTimeout(says);
  $('said').textContent = text;
  $('said').hidden = !text;
  // Not over the bar at the bottom of a desktop
  $('said').classList.toggle('long', time > 3000);
  says = setTimeout(() => { $('said').hidden = true; }, time);
}

async function leave(problem = '', end = false) {
  if (!game) return;
  const { server, socket, listener, picture } = game;
  let_go();
  touch.type(false);
  keyboard.close();
  game = null;
  socket.close();
  picture.close();
  if (listener) listener.close();
  if (document.pointerLockElement) document.exitPointerLock();
  document.body.className = '';
  if (end) await ask(server, 'quit', {}).catch(() => {});
  open_server(server, problem, Boolean(problem));
}

// The server wants to hear something, or it thinks that the client is gone
setInterval(() => {
  if (!game) return;
  if (game.socket.readyState === WebSocket.OPEN) {
    game.socket.send(JSON.stringify({ gaps: sound.gaps, wait: Math.round(sound.wait * 1000) }));
  }
  const { picture, bytes, facts } = game;
  const shown = Math.max(1, picture.shown);
  const ms = (time) => `${Math.round(time)} ms`;
  const jpeg = picture.unpacked.splice(0);
  // A picture that is skipped was held up, and one that is the same is not sent
  const others = facts ? ` (${facts.skipped} skipped, ${facts.same} the same${facts.video ? `, ${facts.video} H.264` : ''}${facts.rough ? `, ${facts.rough} rough` : ''})` : '';
  $('facts').textContent = [
    `${picture.canvas.width} x ${picture.canvas.height}`,
    `${picture.shown} pictures/s${others}`,
    `${(bytes * 8 / 1e6).toFixed(1)} Mbit/s`,
    `${(picture.milliseconds / shown).toFixed(1)} ms to show`,
    ...(jpeg.length ? [`Unpacking ${ms(jpeg.reduce((sum, time) => sum + time, 0) / jpeg.length)}, at most ${ms(Math.max(...jpeg))}`] : []),
    ...(facts && facts.pack !== undefined ? [`Server ${facts.pack} ms, sending ${facts.send} ms, ${facts.video ? 'H.264' : facts.quality ? `JPEG ${facts.quality}` : 'exact'}, ${Math.round(facts.budget / 1000)} KB, longest pause of the server ${ms(facts.pause)}${facts.speed === undefined ? '' : `, game at ${facts.speed} %`}`] : []),
    `Network ${facts ? `${ms(facts.trip)}, ` : ''}longest pause ${ms(picture.pause)}`,
    `Picture waits ${ms(picture.delay)}`,
    `Sound waits ${ms(sound.wait * 1000)}, ${sound.gaps} gaps`,
  ].join('   ');
  if (IS_TV) $('facts').textContent += `   ${devices()}`;
  game.bytes = picture.shown = picture.milliseconds = picture.pause = 0;
}, 1000);

// ---- Keys, mouse and gamepads -------------------------------------------------------------

const choices = () => [...$('items').querySelectorAll(':scope > :not(h2)')];

function go_to(heading) {
  heading.nextElementSibling?.focus({ preventScroll: true });
  // The heading itself can be held at the top, and then it is in view wherever its group is
  const first = heading.nextElementSibling || heading;
  $('items').scrollTop += first.getBoundingClientRect().top - $('items').getBoundingClientRect().top - heading.offsetHeight * 1.4;
}

// To the next group, or to the start of this one and then the one before it
function move_group(step) {
  const all = [...$('items').children];
  const at = all.indexOf(document.activeElement);
  const starts = all.flatMap((item, i) => (item.tagName === 'H2' ? [i] : []));
  if (!starts.length || at < 0) return false;
  const next = step > 0 ? starts.find((i) => i > at) : starts.filter((i) => i < at - 1).pop();
  if (next !== undefined) go_to(all[next]);
  else if (step < 0) move_focus(-all.length);
  return true;
}

function move_focus(step) {
  const items = choices();
  const next = items.indexOf(document.activeElement) + step;
  const item = items[Math.max(0, Math.min(items.length - 1, next))];
  if (!item) return;
  item.focus();
  item.scrollIntoView({ block: 'nearest' });
}

// The keyboard of a phone has no keys. What it types is read from the field.
const is_typed = (event) => event.target === touch.field && !event.code;

// What a TV gives the app. Shown with the numbers and in the log of the server, since TVs
// differ in what they do with a gamepad.
let last_key = '';
function devices() {
  if (!navigator.getGamepads) return `No gamepads in this app   ${last_key}`;
  const pads = [...navigator.getGamepads()].filter(Boolean).map((pad) => {
    const held = pad.buttons.flatMap((button, i) => (button.pressed ? [i] : []));
    const axes = pad.axes.map((value) => value.toFixed(1)).join(' ');
    return `Gamepad ${pad.index} "${pad.id}" ${pad.mapping || 'not standard'}, player ${controls.places.indexOf(pad.index) + 1 || '-'}, buttons ${held.join(' ') || '-'}, sticks ${axes}`;
  });
  return [...(pads.length ? pads : ['No gamepad']), last_key].join('   ');
}

window.addEventListener('keydown', (event) => {
  if (is_typed(event)) return;
  const code = event.keyCode;
  if (IS_TV) {
    const from_pad = controls.is_from_pad(event);
    last_key = `Key ${code} "${event.key}" "${event.code}"${from_pad ? ' from the gamepad' : ''}`;
    // Not what somebody writes on a keyboard
    if (!event.repeat && event.key.length !== 1) report(`The TV gives: ${last_key}`);
    if (from_pad) return event.preventDefault();
    // The button may be told after the key
    if (code === KEY.back && controls.places.length) {
      event.preventDefault();
      setTimeout(() => controls.is_from_pad(event) || go_back(), 80);
      return;
    }
  }
  const wants_menu = event.ctrlKey && event.altKey && event.code === 'KeyM';
  if (code === KEY.back || wants_menu || (code === KEY.escape && !in_game())) {
    event.preventDefault();
    if (!wants_menu || game) go_back();
  } else if (in_game()) {
    if (steer_key(event, true) || controls.key(event, true)) event.preventDefault();
  } else if (code === KEY.up || code === KEY.down) {
    event.preventDefault();
    move_focus(code === KEY.up ? -1 : 1);
  } else if (code === KEY.left || code === KEY.right) {
    if (move_group(code === KEY.left ? -1 : 1)) event.preventDefault();
  }
});
window.addEventListener('keyup', (event) => {
  if ((in_game() && steer_key(event, false)) || controls.key(event, false)) event.preventDefault();
});
window.addEventListener('blur', let_go);

// Some devices have both, and the one that is used last counts
window.addEventListener('pointerdown', (event) => {
  const is_touch = event.pointerType === 'touch';
  if (IS_TV || !in_game() || uses_touch() === is_touch) return;
  if (is_touch) event.preventDefault();
  use_touch(is_touch);
}, true);

// The button or gesture for going back is for the menu, and not for the page before this one
if (HAS_TOUCH) {
  history.pushState(null, '');
  window.addEventListener('popstate', () => {
    history.pushState(null, '');
    go_back();
  });
}

// The part of the window that the keyboard of a phone leaves
const fit = () => {
  const { style } = document.documentElement;
  style.setProperty('--height', `${visualViewport.height}px`);
  // Wider than the screen, when Chrome asks for the desktop version of a page
  const { width, height } = window.screen;
  const across = innerWidth > innerHeight ? Math.max(width, height) : Math.min(width, height);
  if (HAS_TOUCH) touch.pixel = Math.max(1, innerWidth / across);
  style.setProperty('--px', `${touch.pixel}px`);
};
if (window.visualViewport) {
  visualViewport.addEventListener('resize', fit);
  fit();
}

window.addEventListener('mousedown', (event) => {
  // A tap on a button over the picture is a click too
  if (!in_game() || uses_touch()) return;
  event.preventDefault();
  controls.release_lost(event);
  if (game.has.aim) {
    if (event.button === 0) aim_at(event, true);
  // The first click only gives the mouse to the game. Before the server has said what the game
  // has, it may have one.
  } else if (!IS_TV && !document.pointerLockElement) {
    if (game.has.pointer === false) return;
    const asked = document.documentElement.requestPointerLock?.();
    if (asked) asked.catch(() => {});
  } else {
    controls.mouse_button(event.button, true);
  }
});
window.addEventListener('mouseup', (event) => {
  if (controls.aims.down && event.button === 0 && !uses_touch()) aim_at(event, false);
  controls.mouse_button(event.button, false);
});
// The pointer itself shows where it is
function aim_at({ clientX, clientY }, down) {
  const at = place_in($('screen').getBoundingClientRect(), clientX, clientY);
  pointer.show(false);
  if (at) pointer.at = at;
  controls.aim(at, down);
}
window.addEventListener('mousemove', (event) => {
  if (in_game() && game.has.aim && !uses_touch()) aim_at(event);
  else if (in_game() && (document.pointerLockElement || IS_TV)) controls.mouse_move(event);
});
window.addEventListener('wheel', (event) => {
  if (in_game()) controls.wheel(event);
});
window.addEventListener('contextmenu', (event) => {
  if (in_game()) event.preventDefault();
});
document.addEventListener('visibilitychange', () => {
  // On a TV another app is in front. In a browser it is another tab.
  if (document.hidden) leave();
});

let pad_held = 0;
let pad_since = 0;
let menu_since = 0;

// What changed on all gamepads since the last time. `again` has what is held for so long that
// it repeats. The left stick counts as the cross, unless it is for something else.
function pad_changes(stick) {
  let held = 0;
  for (const pad of controls.pads()) {
    if (!pad) continue;
    held |= pad_buttons(pad);
    if (!stick) continue;
    for (const [axis, less, more] of [[0, PAD.left, PAD.right], [1, PAD.up, PAD.down]]) {
      if (pad.axes[axis] < -0.6) held |= less;
      if (pad.axes[axis] > 0.6) held |= more;
    }
  }
  const [pressed, released] = [held & ~pad_held, pad_held & ~held];
  const now = performance.now();
  let again = 0;
  if (held !== pad_held) pad_since = now + 400;
  else if (now > pad_since) {
    again = held;
    pad_since = now + 90;
  }
  pad_held = held;
  return { held, pressed, released, again };
}

function steer_menu({ pressed, again }) {
  if ((pressed | again) & PAD.up) move_focus(-1);
  if ((pressed | again) & PAD.down) move_focus(1);
  if ((pressed | again) & PAD.left) move_group(-1);
  if ((pressed | again) & PAD.right) move_group(1);
  if (pressed & PAD.a && document.activeElement) document.activeElement.click();
  if (pressed & PAD.b) go_back();
}

setInterval(() => {
  const is_game = in_game();
  const changes = pad_changes(!is_game || keyboard.is_open());
  if (!is_game) return steer_menu(changes);
  steer(changes);
  // With a gamepad the buttons are only in the way
  if (uses_touch() && controls.pads().some((pad) => pad && pad_buttons(pad))) use_touch(false);
  // Select and Start for a second open the menu
  const both = PAD.back | PAD.start;
  if (!controls.pads().some((pad) => pad && (pad_buttons(pad) & both) === both)) menu_since = 0;
  else if (!menu_since) menu_since = Date.now();
  else if (Date.now() - menu_since > 1000) {
    menu_since = 0;
    pause();
  }
}, 4);

// A TV may only give gamepads to an app that asks for these events
for (const kind of ['gamepadconnected', 'gamepaddisconnected']) {
  window.addEventListener(kind, () => IS_TV && report(`${kind}. The TV gives: ${devices()}`));
}

// The keys of a remote that an app has to ask for. Not all remotes have them.
for (const key of ['ColorF0Red', 'ColorF1Green', 'ColorF2Yellow', 'ColorF3Blue', 'MediaPlayPause', 'ChannelUp', 'ChannelDown']) {
  try {
    window.tizen?.tvinputdevice.registerKey(key);
  } catch { /* The others still work */ }
}

const wanted = new URLSearchParams(location.search).get('server');
if (IS_APP && wanted) {
  history.replaceState(history.state, '', location.pathname);
  connect(wanted);
} else {
  server_menu();
}
if (IS_APP && !IS_TV) {
  window.addEventListener('beforeinstallprompt', (event) => {
    event.preventDefault();
    $('install').hidden = false;
    $('install').onclick = () => {
      $('install').hidden = true;
      event.prompt();
    };
  });
  navigator.serviceWorker?.register('worker.js').catch(() => {});
}
